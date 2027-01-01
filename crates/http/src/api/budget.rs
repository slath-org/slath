// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `max_bytes` on the agent reads (the iteration and the two state reads):
//! the body as sent fits the budget. This runs as a layer after content
//! trust and the hidden-character marks, so it cuts the body exactly as it
//! leaves. The core is never cut; the rest fills what's left in a fixed
//! order, by whole items, and every cut is listed in `omitted` with the
//! endpoint that returns all of it. Text inside an item is never
//! shortened.

use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::error::{AppError, FieldError};

/// The smallest budget a client may ask for.
pub const MIN_BYTES: u64 = 1024;

const ITERATION: &str = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/iteration";
const MR_STATE: &str = "/api/v1/repos/{ns}/{repo}/merge-requests/{number}/state";
const ORDER_STATE: &str = "/api/v1/repos/{ns}/{repo}/work-orders/{number}/state";

/// The kinds of a state read that a budget cuts, in the order they get
/// what's left. Every other kind is core.
const STATE_ORDER: [&str; 7] = [
    "plan",
    "status",
    "failed_job",
    "approval",
    "verdict",
    "open_thread",
    "change_version",
];

/// `max_bytes` of a query string: `None` without it, `Err` when it isn't
/// an integer of at least [`MIN_BYTES`].
pub fn max_bytes(query: Option<&str>) -> Result<Option<u64>, AppError> {
    let Some(v) = query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .find_map(|kv| kv.strip_prefix("max_bytes="))
    else {
        return Ok(None);
    };
    match v.parse::<u64>() {
        Ok(n) if n >= MIN_BYTES => Ok(Some(n)),
        _ => Err(AppError::validation(vec![FieldError {
            field: "max_bytes".to_owned(),
            code: "invalid".to_owned(),
            message: format!("Use an integer of at least {MIN_BYTES}."),
        }])),
    }
}

/// Cuts the response of an agent read to its `max_bytes`.
pub async fn byte_budget(req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned());
    let kind = match route.as_deref() {
        Some(ITERATION) => Kind::Iteration,
        Some(MR_STATE | ORDER_STATE) => Kind::State,
        _ => return next.run(req).await,
    };
    let Ok(Some(budget)) = max_bytes(req.uri().query()) else {
        // Without a budget, or with one the handler refuses.
        return next.run(req).await;
    };
    let path = req.uri().path().to_owned();
    let res = next.run(req).await;
    if res.status() != StatusCode::OK {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return AppError::internal(&"reading a response failed").into_response();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return AppError::internal(&"an agent read isn't JSON").into_response();
    };
    // A merge request that content trust withholds is a placeholder with
    // nothing to cut; filling in empty parts would make it look read.
    if v.get("withheld") == Some(&Value::Bool(true)) {
        return Response::from_parts(parts, Body::from(bytes));
    }
    let model = match kind {
        Kind::Iteration => Model::iteration(v, path.trim_end_matches("/iteration")),
        Kind::State => Model::state(v),
    };
    match model.fit(budget) {
        Ok(out) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::ETAG);
            Response::from_parts(parts, Body::from(out))
        }
        Err(required) => {
            let mut e = AppError::validation(vec![FieldError {
                field: "max_bytes".to_owned(),
                code: "too_small".to_owned(),
                message: format!("The parts that are never cut need {required} bytes."),
            }]);
            e.0.members
                .insert("required_bytes".to_owned(), json!(required));
            e.into_response()
        }
    }
}

enum Kind {
    Iteration,
    State,
}

/// A part a budget may cut: a list's items, or one text.
struct Part {
    /// What `omitted` names it by: `section` in the iteration, `kind`
    /// and `merge_request` in the state reads.
    names: Map<String, Value>,
    next: String,
    /// `None` for a text, which has no count.
    total: Option<usize>,
}

/// One element of a list in the body.
struct Element {
    value: Value,
    /// The part it belongs to; `None` for core elements.
    part: Option<usize>,
}

/// A body taken apart: its lists (by JSON pointer), the text that may be
/// cut, and the parts in the order they fill the budget.
struct Model {
    body: Value,
    lists: Vec<(&'static str, Vec<Element>)>,
    /// The interdiff's text and its part.
    text: Option<(Value, usize)>,
    parts: Vec<Part>,
}

impl Model {
    fn iteration(mut body: Value, base: &str) -> Self {
        let mut parts = Vec::new();
        let mut lists = Vec::new();
        let head = body["revision"]["head_oid"].as_str().unwrap_or_default();
        let repo = base.split("/merge-requests/").next().unwrap_or_default();
        for (field, next) in [
            ("/failing_checks", format!("{repo}/commits/{head}/statuses")),
            ("/failed_jobs", format!("{repo}/commits/{head}/failed-jobs")),
            ("/threads", format!("{base}/threads?resolved=false")),
            ("/ci_changes", format!("{base}/ci-changes")),
        ] {
            let items = take_array(&mut body, field);
            parts.push(Part {
                names: named("section", &field[1..]),
                next,
                total: Some(items.len()),
            });
            let p = parts.len() - 1;
            lists.push((
                field,
                items
                    .into_iter()
                    .map(|value| Element {
                        value,
                        part: Some(p),
                    })
                    .collect(),
            ));
        }
        let mut text = None;
        if let Some(d) = body.get_mut("interdiff").filter(|d| d["text"].is_string()) {
            let from = d["from"].as_i64().unwrap_or_default();
            parts.push(Part {
                names: named("section", "interdiff"),
                next: format!("{base}/interdiff?from={from}"),
                total: None,
            });
            text = Some((d["text"].take(), parts.len() - 1));
        }
        // The scoped tree's paths come last: an agent with a checkout has
        // them anyway.
        if body["scope_tree"]["paths"].is_array() {
            let order = body["work_order"]["number"].as_i64().unwrap_or_default();
            let commit = body["scope_tree"]["commit"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let items = take_array(&mut body, "/scope_tree/paths");
            parts.push(Part {
                names: named("section", "scope_tree"),
                next: format!("{repo}/work-orders/{order}/tree?ref={commit}"),
                total: Some(items.len()),
            });
            let p = parts.len() - 1;
            lists.push((
                "/scope_tree/paths",
                items
                    .into_iter()
                    .map(|value| Element {
                        value,
                        part: Some(p),
                    })
                    .collect(),
            ));
        }
        Self {
            body,
            lists,
            text,
            parts,
        }
    }

    fn state(mut body: Value) -> Self {
        let items = take_array(&mut body, "/items");
        // Each item's key: its kind's rank in the fill order, the merge
        // request it belongs to (the items of one follow its
        // `merge_request` item), and its record.
        let mut mr: Option<i64> = None;
        let item_keys: Vec<Option<Key>> = items
            .iter()
            .map(|it| {
                let kind = it["kind"].as_str().unwrap_or_default();
                if kind == "merge_request" {
                    mr = it["value"]["number"].as_i64();
                }
                let rank = STATE_ORDER.iter().position(|k| *k == kind)?;
                // An order's plans belong to no merge request.
                let of = (kind != "plan").then_some(mr).flatten();
                let record = it["record"].as_str().unwrap_or_default().to_owned();
                Some((rank, of, record))
            })
            .collect();
        // Parts by kind in the fill order, then in the order they appear.
        let mut keys: Vec<Key> = Vec::new();
        for k in item_keys.iter().flatten() {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        keys.sort_by_key(|(rank, _, _)| *rank);
        let mut parts: Vec<Part> = keys
            .iter()
            .map(|(rank, of, record)| {
                let kind = STATE_ORDER[*rank];
                let mut names = named("kind", kind);
                names.insert("merge_request".to_owned(), json!(of));
                Part {
                    names,
                    next: if kind == "open_thread" {
                        format!("{record}?resolved=false")
                    } else {
                        record.clone()
                    },
                    total: Some(0),
                }
            })
            .collect();
        let elements = items
            .into_iter()
            .zip(item_keys)
            .map(|(value, key)| {
                let part = key.and_then(|k| keys.iter().position(|x| *x == k));
                if let Some(p) = part {
                    parts[p].total = parts[p].total.map(|t| t + 1);
                }
                Element { value, part }
            })
            .collect();
        Self {
            body,
            lists: vec![("/items", elements)],
            text: None,
            parts,
        }
    }

    /// The body within `budget` bytes, or the bytes its core needs.
    fn fit(self, budget: u64) -> Result<Vec<u8>, u64> {
        let budget = usize::try_from(budget).unwrap_or(usize::MAX);
        let Self {
            mut body,
            lists,
            text,
            parts,
        } = self;
        let fixed: Vec<Value> = body["omitted"].as_array().cloned().unwrap_or_default();
        let mut returned = vec![0usize; parts.len()];
        let mut text_kept = false;
        let omitted = |returned: &[usize], text_kept: bool| -> Value {
            let mut out = fixed.clone();
            for (i, p) in parts.iter().enumerate() {
                let whole = match p.total {
                    Some(t) => returned[i] == t,
                    None => text_kept,
                };
                if whole {
                    continue;
                }
                let mut o = p.names.clone();
                if let Some(t) = p.total {
                    o.insert("returned".to_owned(), json!(returned[i]));
                    o.insert("total".to_owned(), json!(t));
                }
                o.insert("reason".to_owned(), json!("budget"));
                o.insert("next".to_owned(), json!(p.next));
                out.push(Value::Object(o));
            }
            Value::Array(out)
        };
        let len = |v: &Value| serde_json::to_vec(v).map_or(0, |b| b.len());

        // The skeleton: core elements only, no text, everything listed.
        let mut keep: Vec<Vec<bool>> = lists
            .iter()
            .map(|(_, els)| els.iter().map(|e| e.part.is_none()).collect())
            .collect();
        let render = |body: &mut Value, keep: &[Vec<bool>], text_kept: bool, omitted: Value| {
            for ((field, els), k) in lists.iter().zip(keep) {
                let kept: Vec<Value> = els
                    .iter()
                    .zip(k)
                    .filter(|(_, k)| **k)
                    .map(|(e, _)| e.value.clone())
                    .collect();
                if let Some(slot) = body.pointer_mut(field) {
                    *slot = Value::Array(kept);
                }
            }
            if let Some((t, _)) = &text {
                body["interdiff"]["text"] = if text_kept { t.clone() } else { Value::Null };
            }
            body["omitted"] = omitted;
        };
        let mut om = omitted(&returned, text_kept);
        let mut om_len = len(&om);
        render(&mut body, &keep, false, om.clone());
        let mut size = len(&body);
        if size > budget {
            return Err(size as u64);
        }
        let mut nonempty: Vec<bool> = keep.iter().map(|k| k.iter().any(|x| *x)).collect();

        // Each part in order takes a prefix of its items while they fit.
        for p in 0..parts.len() {
            if let Some((t, tp)) = &text
                && *tp == p
            {
                let next_om = omitted(&returned, true);
                let grown = size + len(t) - len(&Value::Null) + len(&next_om) - om_len;
                if grown <= budget {
                    text_kept = true;
                    size = grown;
                    om_len = len(&next_om);
                    om = next_om;
                }
                continue;
            }
            'items: for (l, (_, els)) in lists.iter().enumerate() {
                for (i, e) in els.iter().enumerate() {
                    if e.part != Some(p) {
                        continue;
                    }
                    returned[p] += 1;
                    let next_om = omitted(&returned, text_kept);
                    let grown =
                        size + len(&e.value) + usize::from(nonempty[l]) + len(&next_om) - om_len;
                    if grown > budget {
                        returned[p] -= 1;
                        break 'items;
                    }
                    keep[l][i] = true;
                    nonempty[l] = true;
                    size = grown;
                    om_len = len(&next_om);
                    om = next_om;
                }
            }
        }
        render(&mut body, &keep, text_kept, om);
        let out = serde_json::to_vec(&body).unwrap_or_default();
        debug_assert_eq!(out.len(), size, "the budget’s size accounting is off");
        if out.len() > budget {
            return Err(out.len() as u64);
        }
        Ok(out)
    }
}

/// A state item's part: its kind's rank, its merge request, its record.
type Key = (usize, Option<i64>, String);

fn named(name: &str, value: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(name.to_owned(), json!(value));
    m
}

/// Takes the array at the JSON pointer `field` out of `body`, leaving an
/// empty one (none if it has none).
fn take_array(body: &mut Value, field: &str) -> Vec<Value> {
    match body
        .pointer_mut(field)
        .map(|v| std::mem::replace(v, Value::Array(Vec::new())))
    {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(n: usize, words: usize) -> Value {
        json!({"id": n, "body": "word ".repeat(words), "untrusted_content": true})
    }

    fn iteration(threads: usize, checks: usize, interdiff: usize) -> Value {
        json!({
            "revision": {"seq": 3, "head_oid": "a".repeat(40)},
            "mergeability": {"mergeable": false, "requirements": []},
            "work_order": null,
            "instructions": {"files": []},
            "failed_jobs": (0..checks).map(|i| json!({"run": i, "log": "line ".repeat(i)})).collect::<Vec<_>>(),
            "ci_changes": (0..checks).map(|i| json!({"path": format!("{i}.yml")})).collect::<Vec<_>>(),
            "failing_checks": (0..checks).map(|i| json!({"context": format!("ci/{i}"), "state": "failure"})).collect::<Vec<_>>(),
            "threads": (0..threads).map(|i| thread(i, 20 + i)).collect::<Vec<_>>(),
            "interdiff": {"from": 1, "to": 3, "text": "x".repeat(interdiff), "too_large": false},
            "omitted": [],
        })
    }

    fn fit(v: Value, base: &str, budget: u64) -> Result<Value, u64> {
        Model::iteration(v, base)
            .fit(budget)
            .map(|b| serde_json::from_slice(&b).unwrap())
    }

    #[test]
    fn every_budget_is_kept_and_cuts_are_listed() {
        let full = iteration(30, 5, 4000);
        let size = serde_json::to_vec(&full).unwrap().len() as u64;
        let base = "/api/v1/repos/a/b/merge-requests/7";
        for budget in (1024..=size + 10).step_by(97) {
            let Ok(out) = fit(full.clone(), base, budget) else {
                continue;
            };
            let n = serde_json::to_vec(&out).unwrap().len() as u64;
            assert!(n <= budget, "{n} > {budget}");
            // Prefixes, in order, and the core is whole.
            let threads = out["threads"].as_array().unwrap();
            assert_eq!(
                threads[..],
                full["threads"].as_array().unwrap()[..threads.len()]
            );
            assert_eq!(out["revision"], full["revision"]);
            let listed: Vec<&str> = out["omitted"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["section"].as_str().unwrap())
                .collect();
            assert_eq!(listed.contains(&"threads"), threads.len() < 30, "{budget}");
            assert_eq!(
                listed.contains(&"interdiff"),
                out["interdiff"]["text"].is_null()
            );
            for o in out["omitted"].as_array().unwrap() {
                assert_eq!(o["reason"], "budget");
            }
        }
        // The whole body fits a budget of its size, with nothing omitted.
        let out = fit(full.clone(), base, size).unwrap();
        assert_eq!(out, full);
    }

    #[test]
    fn checks_fill_before_threads_and_the_interdiff_comes_last() {
        let full = iteration(3, 2, 3000);
        let base = "/api/v1/repos/a/b/merge-requests/7";
        let out = fit(full, base, 1400).unwrap();
        assert_eq!(out["failing_checks"].as_array().unwrap().len(), 2);
        assert!(out["interdiff"]["text"].is_null());
        let o = &out["omitted"];
        let interdiff = o
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["section"] == "interdiff")
            .unwrap();
        assert_eq!(interdiff["next"], format!("{base}/interdiff?from=1"));
        assert!(interdiff.get("total").is_none());
    }

    #[test]
    fn the_scoped_tree_fills_after_the_interdiff() {
        let mut full = iteration(1, 1, 200);
        full["work_order"] = json!({"number": 4});
        let paths: Vec<String> = (0..200).map(|i| format!("apps/web/f{i:03}.ts")).collect();
        full["scope_tree"] = json!({"ref": "h", "commit": "h", "scope": ["apps/web/**"],
                                    "paths": paths, "total": 200, "cut": false});
        let base = "/api/v1/repos/a/b/merge-requests/7";
        let out = fit(full.clone(), base, 2000).unwrap();
        // Everything before it is whole; the paths are a prefix.
        assert_eq!(out["threads"], full["threads"]);
        assert!(out["interdiff"]["text"].is_string());
        let kept = out["scope_tree"]["paths"].as_array().unwrap();
        assert!(!kept.is_empty() && kept.len() < 200);
        assert_eq!(
            kept[..],
            full["scope_tree"]["paths"].as_array().unwrap()[..kept.len()]
        );
        let o = &out["omitted"][0];
        assert_eq!(o["section"], "scope_tree");
        assert_eq!(
            (o["returned"].as_u64(), o["total"].as_u64()),
            (Some(kept.len() as u64), Some(200))
        );
        assert_eq!(o["next"], "/api/v1/repos/a/b/work-orders/4/tree?ref=h");
        // Without it, nothing changes shape.
        let out = fit(iteration(1, 1, 10), base, 100_000).unwrap();
        assert!(out.get("scope_tree").is_none());
    }

    #[test]
    fn a_core_that_doesnt_fit_says_what_it_needs() {
        let mut full = iteration(0, 0, 0);
        full["instructions"] = json!({"files": [{"text": "y".repeat(3000)}]});
        let need = fit(full.clone(), "/x/merge-requests/1", 1024).unwrap_err();
        assert!(need > 3000);
        assert!(fit(full, "/x/merge-requests/1", need).is_ok());
    }

    #[test]
    fn state_reads_cut_by_kind_and_keep_the_order_of_items() {
        let item = |kind: &str, record: &str, size: usize| json!({"kind": kind, "record": record, "evidence": "observed", "value": "v".repeat(size)});
        let full = json!({"items": [
            item("goal", "/o", 100),
            json!({"kind": "merge_request", "record": "/m/1", "evidence": "observed", "value": {"number": 1}}),
            item("plan", "/o/plans", 100),
            item("change_version", "/m/1/stack", 300),
            item("status", "/c/1/statuses", 200),
            item("open_thread", "/m/1/threads", 200),
            item("instructions", "/m/1/instructions", 100),
            item("merge_blocker", "/m/1/mergeability", 50),
        ], "omitted": []});
        let out: Value =
            serde_json::from_slice(&Model::state(full.clone()).fit(1500).unwrap()).unwrap();
        let kinds: Vec<&str> = out["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["kind"].as_str().unwrap())
            .collect();
        // Core kinds stay; plan, then status, then threads fill; the
        // change versions come last and are cut.
        assert_eq!(
            kinds,
            [
                "goal",
                "merge_request",
                "plan",
                "status",
                "open_thread",
                "instructions",
                "merge_blocker"
            ]
        );
        let o = &out["omitted"][0];
        assert_eq!(o["kind"], "change_version");
        assert_eq!(o["merge_request"], 1);
        assert_eq!(
            (o["returned"].as_u64(), o["total"].as_u64()),
            (Some(0), Some(1))
        );
        assert_eq!(o["next"], "/m/1/stack");
        // Threads point at the open ones.
        let out: Value = serde_json::from_slice(&Model::state(full).fit(1100).unwrap()).unwrap();
        let thread = out["omitted"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["kind"] == "open_thread")
            .unwrap()
            .clone();
        assert_eq!(thread["next"], "/m/1/threads?resolved=false");
    }

    #[test]
    fn max_bytes_is_an_integer_of_at_least_1024() {
        assert_eq!(max_bytes(None).unwrap(), None);
        assert_eq!(max_bytes(Some("since=2")).unwrap(), None);
        assert_eq!(
            max_bytes(Some("since=2&max_bytes=4096")).unwrap(),
            Some(4096)
        );
        assert!(max_bytes(Some("max_bytes=1023")).is_err());
        assert!(max_bytes(Some("max_bytes=lots")).is_err());
    }
}
