// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Signed tokens with which CI jobs prove to other services what they are,
//! and the instance's keys for them. No IO.
//!
//! Tokens are JSON Web Tokens signed with RS256, the one algorithm that
//! every service checks.

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::KeySize;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{self, RsaKeyPair, RsaPublicKeyComponents};
use serde::Serialize;
use slath_core::Secret;

const DAY: i64 = 24 * 60 * 60;

/// How old the newest key gets before there's another one.
const RENEW_AFTER: i64 = 90 * DAY;

/// How long a key is published before it signs, and how long the one before
/// is afterwards. Services keep the list of keys for hours at most.
const OVERLAP: i64 = DAY;

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("no key could be made")]
    Generate,
    #[error("the key can't be read")]
    Key,
    #[error("the token can't be signed")]
    Sign,
    #[error("the claims aren't valid JSON")]
    Claims(#[from] serde_json::Error),
}

/// A private key and what it's called.
pub struct SigningKey {
    id: String,
    pair: RsaKeyPair,
}

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SigningKey({})", self.id)
    }
}

/// The public half of a key, as a JSON Web Key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublicKey {
    kty: &'static str,
    #[serde(rename = "use")]
    use_: &'static str,
    alg: &'static str,
    kid: String,
    n: String,
    e: String,
}

#[derive(Serialize)]
struct Header<'a> {
    alg: &'static str,
    kid: &'a str,
    typ: &'static str,
}

/// A new private key as PKCS#8, to be stored encrypted.
pub fn new_key() -> Result<Secret<Vec<u8>>, IdentityError> {
    let failed = |_| IdentityError::Generate;
    let pair = aws_lc_rs::rsa::KeyPair::generate(KeySize::Rsa2048).map_err(failed)?;
    let der: Pkcs8V1Der<'_> = pair.as_der().map_err(failed)?;
    Ok(Secret::new(der.as_ref().to_vec()))
}

impl SigningKey {
    /// A key as [`new_key`] made it.
    pub fn read(id: &str, pkcs8: &Secret<Vec<u8>>) -> Result<Self, IdentityError> {
        let pair = RsaKeyPair::from_pkcs8(pkcs8.expose()).map_err(|_| IdentityError::Key)?;
        let id = id.to_owned();
        Ok(Self { id, pair })
    }

    #[must_use]
    pub fn public(&self) -> PublicKey {
        let public: RsaPublicKeyComponents<Vec<u8>> = self.pair.public().into();
        PublicKey {
            kty: "RSA",
            use_: "sig",
            alg: "RS256",
            kid: self.id.clone(),
            n: URL_SAFE_NO_PAD.encode(public.n),
            e: URL_SAFE_NO_PAD.encode(public.e),
        }
    }

    /// A token that says this.
    pub fn sign(&self, claims: &impl Serialize) -> Result<Secret<String>, IdentityError> {
        let header = Header {
            alg: "RS256",
            kid: &self.id,
            typ: "JWT",
        };
        let mut token = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?);
        token.push('.');
        URL_SAFE_NO_PAD.encode_string(serde_json::to_vec(claims)?, &mut token);
        let mut signed = vec![0; self.pair.public().modulus_len()];
        let random = ring::rand::SystemRandom::new();
        let padding = &signature::RSA_PKCS1_SHA256;
        let done = self
            .pair
            .sign(padding, &random, token.as_bytes(), &mut signed);
        done.map_err(|_| IdentityError::Sign)?;
        token.push('.');
        URL_SAFE_NO_PAD.encode_string(&signed, &mut token);
        Ok(Secret::new(token))
    }
}

/// What to do with the keys there are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duty {
    /// The position of the key that signs; none if there are none.
    pub signs: Option<usize>,
    /// Whether it's time for a new one.
    pub is_new_due: bool,
    /// The positions of those that can go.
    pub is_over: Vec<usize>,
}

/// Which key signs, and which are over, follows only from when they were
/// made, in Unix time. All that aren't over are published.
#[must_use]
pub fn duty(made: &[i64], now: i64) -> Duty {
    let by_age = |&(_, made): &(usize, &i64)| *made;
    let keys = || made.iter().enumerate();
    let known = keys().filter(|(_, made)| **made <= now - OVERLAP);
    // The first one has nobody to wait for.
    let signs = known
        .max_by_key(by_age)
        .or_else(|| keys().min_by_key(by_age));
    let is_over = signs.map_or_else(Vec::new, |(_, signs)| {
        let is_known = *signs <= now - 2 * OVERLAP;
        let before = keys().filter(|(_, made)| is_known && *made < signs);
        before.map(|(at, _)| at).collect()
    });
    Duty {
        signs: signs.map(|(at, _)| at),
        is_new_due: made.iter().all(|made| *made <= now - RENEW_AFTER),
        is_over,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::oidc::{Expect, Jwks, TokenError, validate};

    fn published(keys: &[&SigningKey]) -> Jwks {
        let keys: Vec<_> = keys.iter().map(|key| key.public()).collect();
        serde_json::from_value(json!({"keys": keys})).unwrap()
    }

    #[test]
    fn conf_ci_16_tokens_verify_against_the_published_keys() {
        let key = SigningKey::read("one", &new_key().unwrap()).unwrap();
        let other = SigningKey::read("two", &new_key().unwrap()).unwrap();
        let now = 1_800_000_000;
        let claims = json!({
            "iss": "https://slath.example", "sub": "repo:a@1/b@2:pull_request",
            "aud": "sigstore", "iat": now, "exp": now + 300, "nonce": "n",
        });
        let token = key.sign(&claims).unwrap();
        let expect = Expect {
            issuer: "https://slath.example",
            client_id: "sigstore",
            nonce: "n",
            now,
        };
        let check = |token: &str, keys: &[&SigningKey]| validate(token, &published(keys), &expect);
        let read = check(token.expose(), &[&other, &key]).unwrap();
        assert_eq!(read.subject, "repo:a@1/b@2:pull_request");
        // Another key, also under this one's name, didn't sign it.
        assert_eq!(
            check(token.expose(), &[&other]),
            Err(TokenError::UnknownKey)
        );
        let same_name = SigningKey::read("one", &new_key().unwrap()).unwrap();
        assert_eq!(
            check(token.expose(), &[&same_name]),
            Err(TokenError::Signature)
        );
        // What it says can't be changed.
        let mut parts: Vec<&str> = token.expose().split('.').collect();
        let changed = claims.to_string().replace("a@1", "c@3");
        let changed = URL_SAFE_NO_PAD.encode(changed);
        parts[1] = &changed;
        assert_eq!(check(&parts.join("."), &[&key]), Err(TokenError::Signature));
    }

    #[test]
    fn the_published_half_says_nothing_about_the_other() {
        let private = new_key().unwrap();
        let key = SigningKey::read("one", &private).unwrap();
        let public = serde_json::to_value(key.public()).unwrap();
        let names: Vec<&String> = public.as_object().unwrap().keys().collect();
        assert_eq!(names, ["alg", "e", "kid", "kty", "n", "use"]);
        assert_eq!(public["e"], "AQAB");
        assert_eq!(public["n"].as_str().unwrap().len(), 342, "2048 bits");
        assert_eq!(format!("{key:?}"), "SigningKey(one)");
        assert_ne!(private.expose(), new_key().unwrap().expose());
        let cut = Secret::new(private.expose()[..100].to_vec());
        assert!(matches!(
            SigningKey::read("one", &cut),
            Err(IdentityError::Key)
        ));
        let header = key.sign(&json!({})).unwrap();
        let header = header.expose().split('.').next().unwrap();
        let header = URL_SAFE_NO_PAD.decode(header).unwrap();
        let header: Value = serde_json::from_slice(&header).unwrap();
        assert_eq!(header, json!({"alg": "RS256", "kid": "one", "typ": "JWT"}));
    }

    #[test]
    fn the_first_key_signs_at_once() {
        let first = Duty {
            signs: None,
            is_new_due: true,
            is_over: vec![],
        };
        assert_eq!(duty(&[], 0), first);
        let made = Duty {
            signs: Some(0),
            is_new_due: false,
            is_over: vec![],
        };
        assert_eq!(duty(&[1000], 1000), made);
        // Also if the clock was wrong when it was made.
        assert_eq!(duty(&[5000], 1000), made);
    }

    /// Two years with a look every six hours: each key that signs has been
    /// published for a day, and stays so for a day afterwards.
    #[test]
    fn conf_ci_16_a_new_key_is_known_before_it_signs() {
        let step = DAY / 4;
        let mut made: Vec<i64> = Vec::new();
        let mut signed_last: Vec<(i64, i64)> = Vec::new();
        let mut count = 0;
        for now in (0..730 * DAY).step_by(usize::try_from(step).unwrap()) {
            let todo = duty(&made, now);
            for (at, key) in made.clone().iter().enumerate() {
                if todo.is_over.contains(&at) {
                    let last = signed_last.iter().find(|(k, _)| k == key).unwrap().1;
                    assert!(now - last >= DAY, "{key} at {now}, last {last}");
                }
            }
            let signs = todo.signs.map(|at| made[at]);
            let is_over = |key: &i64| todo.is_over.iter().any(|at| made[*at] == *key);
            let mut left: Vec<i64> = made.iter().copied().filter(|key| !is_over(key)).collect();
            if todo.is_new_due {
                left.push(now);
                count += 1;
            }
            made = left;
            assert!((1..=2).contains(&made.len()), "{made:?} at {now}");
            if let Some(signs) = signs {
                assert!(made.contains(&signs));
                assert!(count == 1 || now - signs >= DAY, "{signs} at {now}");
                signed_last.retain(|(key, _)| *key != signs);
                signed_last.push((signs, now));
            }
        }
        assert_eq!(count, 9);
    }
}
