// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The MCP tool list: every read tool is a `GET` operation of the API,
//! every write tool a `POST` one, and the committed
//! `docs/api/mcp-tools.json` matches the code. Regenerate with
//! `SLATH_UPDATE_SNAPSHOTS=1 just api-check`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use slath_http::api::mcp::{TOOL_DEFS, TOOLS, WRITE_TOOLS};

#[test]
fn conf_agent_04_every_tool_is_an_api_read() {
    let built: Vec<_> = TOOL_DEFS.iter().map(|t| t.name).collect();
    let wanted: Vec<_> = TOOLS
        .iter()
        .map(|(n, _)| *n)
        .chain(WRITE_TOOLS.iter().map(|(n, _, _)| *n))
        .collect();
    assert_eq!(
        built, wanted,
        "a tool's operation is missing or has another method"
    );
    for t in TOOL_DEFS.iter() {
        let d = &t.definition;
        let write = WRITE_TOOLS.iter().any(|(n, _, _)| *n == t.name);
        assert!(
            !d["description"].as_str().unwrap().starts_with('\n'),
            "{}: its operation has no summary",
            t.name
        );
        assert_eq!(d["annotations"]["readOnlyHint"], !write, "{}", t.name);
        assert_eq!(d["inputSchema"]["additionalProperties"], false);
        for (name, schema) in d["inputSchema"]["properties"].as_object().unwrap() {
            let ty = schema["type"].as_str();
            if write && name == "body" {
                assert_eq!(ty, Some("object"), "{}.body", t.name);
                continue;
            }
            assert!(
                matches!(ty, Some("string" | "integer" | "boolean")),
                "{}.{name}: unexpected schema {schema}",
                t.name
            );
        }
    }
}

#[test]
fn conf_agent_26_write_tools_send_a_body_where_their_operation_takes_one() {
    for t in TOOL_DEFS
        .iter()
        .filter(|t| WRITE_TOOLS.iter().any(|(n, _, _)| *n == t.name))
    {
        let d = &t.definition;
        let method = WRITE_TOOLS
            .iter()
            .find(|(n, _, _)| *n == t.name)
            .map(|(_, _, m)| m.clone())
            .unwrap();
        let required: Vec<_> = d["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let has_body = d["inputSchema"]["properties"].get("body").is_some();
        assert_eq!(has_body, t.name != "claim_work_order", "{}", t.name);
        assert_eq!(required.contains(&"body"), has_body, "{}", t.name);
        // Retries are safe with a key; without one they write again.
        let key = &d["inputSchema"]["properties"]["idempotency_key"];
        assert_eq!(key["type"], "string", "{}", t.name);
        assert_eq!(key["maxLength"], 128, "{}", t.name);
        assert!(!required.contains(&"idempotency_key"), "{}", t.name);
        assert_eq!(d["annotations"]["openWorldHint"], false, "{}", t.name);
        // Only updating a merge request's fields gives the same result twice.
        assert_eq!(
            d["annotations"]["idempotentHint"],
            method == axum::http::Method::PATCH,
            "{}",
            t.name
        );
        assert_eq!(
            d["annotations"]["destructiveHint"],
            t.name == "claim_work_order",
            "{}",
            t.name
        );
        assert!(
            d["description"]
                .as_str()
                .unwrap()
                .contains(&format!("Runs `{method} /api/v1/")),
            "{}",
            t.name
        );
    }
    // Reads take no key: they are safe to repeat as they are.
    for t in TOOL_DEFS
        .iter()
        .filter(|t| !WRITE_TOOLS.iter().any(|(n, _, _)| *n == t.name))
    {
        let props = &t.definition["inputSchema"]["properties"];
        assert!(props.get("idempotency_key").is_none(), "{}", t.name);
    }
    // The record's body is the published schema, so agents can build one.
    let upload = TOOL_DEFS
        .iter()
        .find(|t| t.name == "upload_context_record")
        .unwrap();
    let body = &upload.definition["inputSchema"]["properties"]["body"];
    assert_eq!(body["properties"]["schema"]["const"], "slath-context/1");
    assert!(body.get("$id").is_none() && body.get("$schema").is_none());
}

#[test]
fn conf_agent_04_committed_tool_schemas_are_current() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/mcp-tools.json");
    let tools: Vec<_> = TOOL_DEFS.iter().map(|t| t.definition.clone()).collect();
    let json = serde_json::to_string_pretty(&serde_json::json!({ "tools": tools })).unwrap() + "\n";
    if std::env::var_os("SLATH_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, &json).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == json,
        "docs/api/mcp-tools.json is out of date; run `SLATH_UPDATE_SNAPSHOTS=1 just api-check`"
    );
}
