// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identities of CI jobs, and the keys that sign them.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use slath_tests::server::TestServer;

use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

/// The published keys, as anyone gets them.
fn published(s: &TestServer) -> Value {
    let r = s.client().get("/.well-known/jwks.json");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("public, max-age=3600"));
    r.json()
}

fn names(keys: &Value) -> BTreeSet<String> {
    let keys = keys["keys"].as_array().unwrap().iter();
    keys.map(|key| key["kid"].as_str().unwrap().to_owned())
        .collect()
}

/// Lets all keys be this much older.
fn wait_days(s: &TestServer, days: u32) {
    s.db.execute(&format!(
        "UPDATE ci_identity_keys SET created_at = created_at - interval '{days} days'"
    ));
}

#[test]
fn conf_ci_16_anyone_can_read_who_signs_and_with_which_keys() {
    let w = World::start_with(CONFIG);
    let r = w.s.client().get("/.well-known/openid-configuration");
    assert_eq!(r.status, 200, "{}", r.body);
    let about = r.json();
    let base = w.s.base();
    assert_eq!(about["issuer"], json!(base.trim_end_matches('/')));
    assert_eq!(
        about["jwks_uri"],
        json!(format!(
            "{}/.well-known/jwks.json",
            base.trim_end_matches('/')
        ))
    );
    assert_eq!(
        about["id_token_signing_alg_values_supported"],
        json!(["RS256"])
    );
    // The first one who asks makes the first key, and all others get it.
    let keys = published(&w.s);
    assert_eq!(keys, published(&w.s));
    let key = keys["keys"][0].as_object().unwrap();
    let members: Vec<&String> = key.keys().collect();
    assert_eq!(members, ["alg", "e", "kid", "kty", "n", "use"]);
    assert_eq!(names(&keys).len(), 1);
}

#[test]
fn conf_ci_16_keys_renew_themselves() {
    let w = World::start_with(CONFIG);
    let first = names(&published(&w.s));
    wait_days(&w.s, 89);
    assert_eq!(names(&published(&w.s)), first);
    wait_days(&w.s, 1);
    // The new one is published at once, and the old one stays.
    let both = names(&published(&w.s));
    assert_eq!(both.len(), 2);
    assert!(both.is_superset(&first));
    wait_days(&w.s, 1);
    assert_eq!(names(&published(&w.s)), both, "the new one signs now");
    wait_days(&w.s, 1);
    let left = names(&published(&w.s));
    assert_eq!(left.len(), 1);
    assert!(left.is_disjoint(&first));
}

#[test]
fn conf_ci_16_keys_can_be_replaced_at_once() {
    let w = World::start_with(CONFIG);
    published(&w.s);
    wait_days(&w.s, 90);
    let both = names(&published(&w.s));
    assert_eq!(both.len(), 2);
    let replace = ["admin", "replace-identity-keys", "--output", "json"];
    let (is_ok, out, err) = w.s.slath(&replace, None);
    assert!(is_ok, "{err}");
    let said: Value = serde_json::from_str(&out).unwrap();
    let left = names(&published(&w.s));
    assert_eq!(json!(left), json!([said["key"]]));
    assert!(left.is_disjoint(&both));
}

#[test]
fn conf_ci_16_an_instance_without_ci_publishes_no_keys() {
    let w = World::start_with("[ci]\nenabled = false\n");
    for path in ["openid-configuration", "jwks.json"] {
        let r = w.s.client().get(&format!("/.well-known/{path}"));
        assert_eq!(r.status, 404, "{path}");
    }
}
