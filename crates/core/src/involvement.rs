// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI involvement as people and tools claim it: the trailers of commit
//! messages that say an agent took part, the maintained list of agent
//! identities, and the levels of a merge request's disclosure.
//!
//! Everything here is a claim. A trailer is text in a commit message that
//! anyone can write or leave out, so it never counts as evidence; what
//! Slath itself saw (a bot's push, a work order) is recorded elsewhere.
//! Agent identities are matched by address, never by name, since a name
//! is free text.

/// The trailer keys that say an agent took part, as they're shown.
/// `Co-authored-by` counts only with a known agent's address.
pub const KEYS: &[&str] = &[
    "Assisted-by",
    "Generated-by",
    "AI-used-for",
    "Agent-Logs-Url",
    "Entire-Checkpoint",
    "Agent-Session",
    "Made-with",
    "Co-authored-by",
];

/// Agents that sign as co-author with an address of their own: an exact
/// address, or a whole domain (`@aider.chat`).
const ADDRESSES: &[(&str, &str)] = &[
    ("noreply@anthropic.com", "Claude"),
    ("cursoragent@cursor.com", "Cursor Agent"),
    ("@aider.chat", "aider"),
];

/// Agents that sign with a GitHub no-reply address,
/// `<id>+<login>@users.noreply.github.com`, by login.
const GITHUB_LOGINS: &[(&str, &str)] = &[
    ("copilot", "GitHub Copilot"),
    ("devin-ai-integration[bot]", "Devin"),
    ("google-labs-jules[bot]", "Jules"),
];

/// The agent an address belongs to, by the maintained list.
#[must_use]
pub fn agent_of(address: &str) -> Option<&'static str> {
    let a = address.trim().to_lowercase();
    for (pattern, agent) in ADDRESSES {
        let hit = if pattern.starts_with('@') {
            a.ends_with(pattern) && a.len() > pattern.len()
        } else {
            a == *pattern
        };
        if hit {
            return Some(agent);
        }
    }
    let local = a.strip_suffix("@users.noreply.github.com")?;
    let login = local.split_once('+').map_or(local, |(_, l)| l);
    GITHUB_LOGINS
        .iter()
        .find(|(l, _)| *l == login)
        .map(|(_, agent)| *agent)
}

/// One trailer that says an agent took part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trailer {
    /// The key as [`KEYS`] spells it.
    pub key: &'static str,
    pub value: String,
    /// The agent of a `Co-authored-by` address.
    pub agent: Option<&'static str>,
    /// The value when it's one absolute `http`/`https` URL. It's only ever
    /// shown as a link; nothing fetches it.
    pub url: Option<String>,
}

/// The value as a URL, when it's exactly one absolute `http`/`https` URL.
fn url_of(value: &str) -> Option<String> {
    let v = value.trim();
    let rest = v
        .strip_prefix("https://")
        .or_else(|| v.strip_prefix("http://"))?;
    let ok = !rest.is_empty()
        && !rest.starts_with('/')
        && !v.chars().any(|c| c.is_whitespace() || c.is_control());
    ok.then(|| v.to_owned())
}

/// The address between `<` and `>` in a trailer value.
fn address_in(value: &str) -> Option<&str> {
    let start = value.rfind('<')?;
    let len = value[start + 1..].find('>')?;
    Some(value[start + 1..start + 1 + len].trim())
}

/// The trailers of a commit message's last paragraph that say an agent
/// took part, in order, each key and value once.
#[must_use]
pub fn trailers(message: &str) -> Vec<Trailer> {
    let trimmed = message.trim_end();
    // A message that's only a subject has no trailers.
    let Some((_, last)) = trimmed.rsplit_once("\n\n") else {
        return Vec::new();
    };
    let mut out: Vec<Trailer> = Vec::new();
    for line in last.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let Some(key) = KEYS.iter().find(|k| k.eq_ignore_ascii_case(key.trim())) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() || value.chars().count() > 1000 {
            continue;
        }
        let agent = if *key == "Co-authored-by" {
            match address_in(value).and_then(agent_of) {
                Some(a) => Some(a),
                None => continue,
            }
        } else {
            None
        };
        if out.iter().any(|t| t.key == *key && t.value == value) {
            continue;
        }
        out.push(Trailer {
            key,
            value: value.to_owned(),
            agent,
            url: url_of(value),
        });
    }
    out
}

/// How much AI did in one area of a merge request, as its disclosure says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    None,
    Assisted,
    Generated,
}

impl Level {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "assisted" => Some(Self::Assisted),
            "generated" => Some(Self::Generated),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Assisted => "assisted",
            Self::Generated => "generated",
        }
    }
}

/// The areas a disclosure covers, as API keys.
pub const AREAS: [&str; 4] = ["code", "tests", "docs", "review"];

/// The most characters a disclosure's `tools` has.
pub const TOOLS_MAX: usize = 200;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_known_by_address_only() {
        assert_eq!(agent_of("noreply@anthropic.com"), Some("Claude"));
        assert_eq!(agent_of(" NoReply@Anthropic.com "), Some("Claude"));
        assert_eq!(agent_of("cursoragent@cursor.com"), Some("Cursor Agent"));
        assert_eq!(agent_of("aider@aider.chat"), Some("aider"));
        assert_eq!(agent_of("@aider.chat"), None);
        assert_eq!(
            agent_of("198982749+Copilot@users.noreply.github.com"),
            Some("GitHub Copilot")
        );
        assert_eq!(
            agent_of("158243242+devin-ai-integration[bot]@users.noreply.github.com"),
            Some("Devin")
        );
        assert_eq!(agent_of("123+alice@users.noreply.github.com"), None);
        assert_eq!(agent_of("someone@anthropic.com"), None);
        assert_eq!(agent_of("claude@example.com"), None);
    }

    #[test]
    fn trailers_come_from_the_last_paragraph() {
        let m = "Fix it\n\nAssisted-by: in the body\n\n\
                 Co-authored-by: Claude <noreply@anthropic.com>\n\
                 Co-authored-by: Bob <bob@example.com>\n\
                 co-authored-by: Claude <noreply@anthropic.com>\n\
                 generated-by: Some Tool 2\n\
                 Agent-Logs-Url: https://agents.example/run/7\n\
                 Agent-Session: not a url https://x\n\
                 Signed-off-by: Alice <alice@example.com>\n";
        let t = trailers(m);
        assert_eq!(t.len(), 4, "{t:?}");
        assert_eq!(t[0].key, "Co-authored-by");
        assert_eq!(t[0].agent, Some("Claude"));
        assert_eq!(t[0].url, None);
        assert_eq!(
            (t[1].key, t[1].value.as_str()),
            ("Generated-by", "Some Tool 2")
        );
        assert_eq!(t[2].url.as_deref(), Some("https://agents.example/run/7"));
        assert_eq!(t[3].key, "Agent-Session");
        assert_eq!(t[3].url, None);
        assert!(trailers("Assisted-by: only a subject").is_empty());
    }

    #[test]
    fn only_absolute_web_urls_are_links() {
        assert_eq!(
            url_of("https://a.example/x").as_deref(),
            Some("https://a.example/x")
        );
        assert_eq!(
            url_of("http://a.example").as_deref(),
            Some("http://a.example")
        );
        for v in [
            "javascript:alert(1)",
            "https://",
            "https:///x",
            "ftp://a",
            "https://a b",
        ] {
            assert_eq!(url_of(v), None, "{v}");
        }
    }

    #[test]
    fn levels_round_trip() {
        for s in ["none", "assisted", "generated"] {
            assert_eq!(Level::parse(s).map(Level::as_str), Some(s));
        }
        assert_eq!(Level::parse("some"), None);
    }
}
