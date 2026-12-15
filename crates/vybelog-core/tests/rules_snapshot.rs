//! Writes the node types and the edge rules to `docs/generated/rules.json`.
//!
//! The documentation's table of which edges each node type may start is drawn
//! from this file. A table copied from [`RULES`] by hand stops matching what the
//! database enforces the first time `RULES` changes, and nothing would say so.

use std::collections::BTreeMap;

use schemars::schema_for;
use serde_json::{Value, json};
use vybelog_core::{EdgeStorage, EdgeType, NodeType, RULES};

/// Each variant's doc comment, by its wire spelling, read from the derived schema.
fn descriptions(schema: Value) -> BTreeMap<String, String> {
    schema["oneOf"]
        .as_array()
        .expect("an enum whose variants are documented")
        .iter()
        .map(|variant| {
            let name = variant["const"].as_str().expect("a unit variant");
            let description = variant["description"]
                .as_str()
                .unwrap_or_else(|| panic!("{name} has no doc comment"));
            // A doc comment wrapped over two lines is one sentence.
            let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
            (name.to_owned(), description)
        })
        .collect()
}

#[test]
fn rules_are_written_to_docs() {
    let nodes = descriptions(serde_json::to_value(schema_for!(NodeType)).unwrap());
    let edges = descriptions(serde_json::to_value(schema_for!(EdgeType)).unwrap());

    let node_types: Vec<Value> = NodeType::ALL
        .iter()
        .map(|ty| json!({ "name": ty.as_str(), "description": nodes[ty.as_str()] }))
        .collect();

    let rules: Vec<Value> = RULES
        .iter()
        .map(|rule| {
            let names = |types: &[NodeType]| types.iter().map(|t| t.as_str()).collect::<Vec<_>>();
            json!({
                "edge": rule.edge.as_str(),
                "description": edges[rule.edge.as_str()],
                "src": names(rule.src),
                "dst": names(rule.dst),
                "dst_claim_kind": rule.dst_claim_kind,
                "requires_reason": rule.requires_reason,
                "voidable": rule.voidable,
                "column": match rule.storage {
                    EdgeStorage::Table => None,
                    EdgeStorage::Column { column } => Some(column),
                },
            })
        })
        .collect();

    // One rule per edge type, as the validator and the generated CHECK assume.
    assert_eq!(rules.len(), EdgeType::ALL.len());
    for edge in EdgeType::ALL {
        assert_eq!(
            RULES.iter().filter(|rule| rule.edge == edge).count(),
            1,
            "{edge} needs exactly one rule"
        );
    }

    let doc = json!({
        "generated": "by `cargo test -p vybelog-core --test rules_snapshot`; do not edit",
        "node_types": node_types,
        "edges": rules,
    });
    let out = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/generated/rules.json"
    );
    std::fs::write(out, serde_json::to_string_pretty(&doc).unwrap() + "\n")
        .expect("write rules.json");
}
