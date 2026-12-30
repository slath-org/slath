// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Every top-level problem code the server can send is documented: the
//! codes the error constructors use, collected from the source, each
//! appear in the API description's list, and every conflict code in the
//! catalog of the guide on writing an agent.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::Path;

use slath_service::ConflictCode;

fn sources(dir: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(std::fs::read_to_string(&p).unwrap());
        }
    }
}

/// The codes the constructors of `AppError` are called with: the string
/// literal after the status in `with_code(…)` and `Self::new(…)`.
fn constructed() -> BTreeSet<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let mut codes = BTreeSet::new();
    for s in &files {
        for start in ["with_code(", "Self::new("] {
            for (i, _) in s.match_indices(start) {
                let rest = &s[i + start.len()..];
                let Some(comma) = rest.find(',') else {
                    continue;
                };
                let rest = rest[comma + 1..].trim_start();
                if let Some(lit) = rest.strip_prefix('"') {
                    let end = lit.find('"').unwrap();
                    codes.insert(lit[..end].to_owned());
                }
            }
        }
    }
    codes.extend(ConflictCode::ALL.iter().map(|c| c.as_str().to_owned()));
    codes
}

#[test]
fn conf_api_09_every_code_the_server_sends_is_documented() {
    let codes = constructed();
    // The scan finds the constructors at all.
    for known in ["not_found", "idempotency_key_reused", "head_moved", "busy"] {
        assert!(codes.contains(known), "{known} not found in {codes:?}");
    }
    let doc = serde_json::to_value(slath_http::api::openapi()).unwrap();
    let described = doc["components"]["schemas"]["Problem"]["properties"]["code"]["description"]
        .as_str()
        .unwrap();
    let missing: Vec<_> = codes
        .iter()
        .filter(|c| !described.contains(&format!("`{c}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "codes the API description doesn't list: {missing:?}"
    );

    let guide = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user/agent-api.md"),
    )
    .unwrap();
    for c in ConflictCode::ALL {
        if c != ConflictCode::Conflict {
            assert!(
                guide.contains(&format!("| `{}` |", c.as_str())),
                "the guide's catalog of conflicts lacks {}",
                c.as_str()
            );
        }
    }
}
