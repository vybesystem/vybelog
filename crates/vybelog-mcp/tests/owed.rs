//! The owed register over MCP (docs/07 §4.1): `remember(kind="owed")` records
//! an item and returns its `OW-<n>`, and that id works wherever a node id does.

mod common;

use serde_json::json;
use vybelog_mcp::GraphServer;

struct World {
    client: rmcp::service::RunningService<rmcp::RoleClient, ()>,
}

async fn world(path: &str) -> World {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "owed-tests")).await;
    World {
        client: common::client(&format!("{base}{path}")).await,
    }
}

impl World {
    async fn call(&self, tool: &'static str, args: serde_json::Value) -> (String, bool) {
        common::call(&self.client, tool, args).await
    }

    /// Record an item; its `OW-<n>`.
    async fn owed(&self, text: &str, values: serde_json::Value) -> String {
        let (out, failed) = self
            .call(
                "remember",
                json!({"kind": "owed", "text": text, "config_values": values}),
            )
            .await;
        assert!(!failed, "{out}");
        let at = out.find("OW-").expect("the reply names the id");
        out[at..]
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .next()
            .unwrap()
            .to_owned()
    }
}

#[tokio::test]
async fn remember_records_an_owed_item_and_returns_its_id() {
    let w = world("/mcp/owed-mcp").await;
    let first = w
        .owed(
            "mcp: the reconciliation keeps a contradicted receipt",
            json!({"areas": "crate-a, crate-b", "trigger": "with the next schema change"}),
        )
        .await;
    let second = w
        .owed("mcp: a second gap", json!({"areas": "crate-a"}))
        .await;
    assert_ne!(first, second);
    let again = w
        .owed(
            "mcp: the reconciliation keeps a contradicted receipt",
            json!({"areas": "crate-b, crate-a", "trigger": "with the next schema change"}),
        )
        .await;
    assert_eq!(
        again, first,
        "the same item, its areas in another order, kept its id"
    );

    // The id is read wherever a node id is.
    let (node, failed) = w
        .call("recall", json!({"query": "node", "node_id": first}))
        .await;
    assert!(!failed, "{node}");
    assert!(node.contains("contradicted receipt"), "{node}");
    let (node, failed) = w
        .call(
            "recall",
            json!({"query": "node", "node_id": format!("owed-mcp:{second}")}),
        )
        .await;
    assert!(!failed && node.contains("a second gap"), "{node}");
}

#[tokio::test]
async fn an_item_is_closed_replaced_and_waits_through_links_naming_its_id() {
    let w = world("/mcp/owed-links").await;
    let kept = w.owed("links: a gap the user keeps", json!({})).await;
    let narrow = w.owed("links: a narrow gap", json!({})).await;
    let account = w.owed("links: the account", json!({})).await;

    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "decision", "text": "links: kept as built", "rationale": "the user's word",
                   "links": [{"edge": "retracts", "to": kept, "reason": "closed without a build"}]}),
        )
        .await;
    assert!(!failed && out.contains("linked:"), "{out}");

    let wide = w.owed("links: the wider gap", json!({})).await;
    let (out, failed) = w
        .call(
            "link",
            json!({"edge": "supersedes", "from": wide, "to": narrow, "reason": "merged into the wider item"}),
        )
        .await;
    assert!(!failed, "{out}");

    let (out, failed) = w
        .call(
            "link",
            json!({"edge": "waits-on", "from": wide, "to": account}),
        )
        .await;
    assert!(!failed, "{out}");

    // A waits-on from something that is not owed work is refused, saying why.
    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "claim", "text": "links: a plain finding", "config_name": "links",
                   "config_values": {"repo": "r"},
                   "links": [{"edge": "waits-on", "to": account}]}),
        )
        .await;
    assert!(!failed, "the claim itself is written: {out}");
    assert!(
        out.contains("link refused") && out.contains("owed item"),
        "{out}"
    );

    // An id that names nothing is refused, saying so.
    let (out, failed) = w
        .call(
            "link",
            json!({"edge": "waits-on", "from": wide, "to": "OW-9999"}),
        )
        .await;
    assert!(failed && out.contains("OW-9999"), "{out}");
}

#[tokio::test]
async fn an_owed_item_needs_a_project_and_main() {
    let w = world("/mcp").await;
    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "owed", "text": "nowhere: a gap"}),
        )
        .await;
    assert!(failed && out.contains("/mcp/<project>"), "{out}");

    let w = world("/mcp/owed-branch").await;
    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "owed", "text": "branch: a gap", "branch": "owed-round-mcp"}),
        )
        .await;
    assert!(failed && out.contains("main"), "{out}");

    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "owed", "text": "keys: a gap", "config_values": {"repo": "x"}}),
        )
        .await;
    assert!(failed && out.contains("areas"), "{out}");
}

/// `recall(query="owed")` lists, counts and shows; a `node` read of an item
/// names it and its state first.
#[tokio::test]
async fn recall_lists_counts_and_shows_owed_items() {
    let w = world("/mcp/owed-recall").await;
    let first = w
        .owed("recall: the first gap", json!({"areas": "crate-a"}))
        .await;
    let second = w.owed("recall: the second gap", json!({})).await;
    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "decision", "text": "recall: kept", "rationale": "the user's word",
                   "links": [{"edge": "retracts", "to": second, "reason": "kept as built"}]}),
        )
        .await;
    assert!(!failed, "{out}");

    let (list, failed) = w.call("recall", json!({"query": "owed"})).await;
    assert!(!failed, "{list}");
    assert!(list.contains(&format!("{first} [open]")), "{list}");
    assert!(
        !list.contains(&format!("{second} [")),
        "a closed item is not owed:\n{list}"
    );

    let (closed, _) = w
        .call("recall", json!({"query": "owed", "subject": "closed"}))
        .await;
    assert!(closed.contains(&format!("{second} [closed]")), "{closed}");

    let (counts, _) = w
        .call("recall", json!({"query": "owed", "subject": "counts"}))
        .await;
    assert!(
        counts.contains("1 open") && counts.contains("1 closed"),
        "{counts}"
    );

    let (one, failed) = w
        .call("recall", json!({"query": "owed", "node_id": first}))
        .await;
    assert!(
        !failed && one.contains("recall: the first gap") && one.contains("areas: crate-a"),
        "{one}"
    );

    let (node, failed) = w
        .call("recall", json!({"query": "node", "node_id": second}))
        .await;
    assert!(!failed, "{node}");
    assert!(
        node.starts_with(&format!("{second} [closed]"))
            || node.contains(&format!("\n{second} [closed]")),
        "{node}"
    );
}

/// `believe` names the owed items that match, one line each with the read that
/// shows it, and none of their text; the beliefs keep their own rows.
#[tokio::test]
async fn believe_names_matching_owed_items_by_id() {
    let w = world("/mcp/owed-believe").await;
    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "claim", "text": "believe: the reconciliation posts once a day",
                   "config_name": "owed-believe", "config_values": {"repo": "r"}}),
        )
        .await;
    assert!(!failed, "{out}");
    let item = w
        .owed(
            "believe: the reconciliation cannot name the receipt",
            json!({}),
        )
        .await;
    let (out, failed) = w
        .call(
            "recall",
            json!({"query": "believe", "subject": "reconciliation"}),
        )
        .await;
    assert!(!failed, "{out}");
    assert!(out.contains("posts once a day"), "the belief:\n{out}");
    assert!(
        out.contains(&format!(
            "[{item} open] recall(query=\"node\", node_id=\"{item}\")"
        )),
        "the owed item by id:\n{out}"
    );
    assert!(
        !out.contains("cannot name the receipt"),
        "no owed text in believe:\n{out}"
    );

    // A discharge written for the register is bookkeeping, not a belief: it
    // is not among believe's rows either.
    let (out, failed) = w
        .call(
            "remember",
            json!({"kind": "claim", "text": "believe: OW done, the reconciliation names the receipt",
                   "config_name": "owed done", "config_values": {},
                   "links": [{"edge": "supersedes", "to": item, "reason": "done"}]}),
        )
        .await;
    assert!(!failed, "{out}");
    let (out, _) = w
        .call(
            "recall",
            json!({"query": "believe", "subject": "reconciliation"}),
        )
        .await;
    assert!(out.contains("posts once a day"), "{out}");
    assert!(
        !out.contains("names the receipt"),
        "a discharge among the beliefs:\n{out}"
    );
}
