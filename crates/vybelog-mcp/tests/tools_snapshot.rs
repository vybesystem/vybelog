//! Writes what an agent is given, the tool list and the server's instructions,
//! to `docs/generated/tools.json`.
//!
//! The documentation's reference for the tools is drawn from this file, so it says
//! what `tools/list` and `initialize` say, word for word, and changes when they do.

use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

#[test]
fn tools_are_written_to_docs() {
    let mut tools: Vec<Value> = GraphServer::tool_manifest()
        .into_iter()
        .map(|tool| serde_json::to_value(tool).expect("a tool serialises"))
        .collect();
    // The router's order is not part of the contract; the file's must not churn.
    tools.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    assert_eq!(tools.len(), 5, "the reference expects the five tools");

    let doc = json!({
        "generated": "by `cargo test -p vybelog-mcp --test tools_snapshot`; do not edit",
        "instructions": GraphServer::instructions(),
        "tools": tools,
    });
    let out = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/generated/tools.json"
    );
    std::fs::write(out, serde_json::to_string_pretty(&doc).unwrap() + "\n")
        .expect("write tools.json");
}
