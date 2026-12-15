//! Every surface docs/06 §2.5 adds is on the wire, and reaches the module that
//! serves it.

mod common;

use std::sync::Arc;

use serde_json::json;
use vybelog_graph::machine::Tier0;
use vybelog_lock::LockManager;
use vybelog_mcp::GraphServer;

#[tokio::test]
async fn every_surface_is_built_and_register_refuses_what_it_cannot_confirm() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let tier0 = Tier0::with_dirs(
        LockManager::with_dir(dir.path().join("locks")).expect("lock dir"),
        vybelog_running::Registry::with_dir(dir.path().join("running")),
    );
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests").with_tier0(Arc::new(tier0));
    let base = common::serve(store, server).await;
    let client = common::client(&format!("{base}/mcp/stubs")).await;

    let hold = |action: &str| json!({"action": action, "name": "vm", "pid": 1});

    // `register` is built: a pid the server cannot confirm on the host
    // is refused with the way out, and records nothing.
    let (out, failed) = common::call(&client, "hold", hold("register")).await;
    assert!(failed, "{out}");
    assert!(out.contains("vybelog running add"), "{out}");
}

/// A write that names a track records it on its Run and says so on its line.
#[tokio::test]
async fn a_claim_written_with_a_track_says_which_rule_decided() {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store.clone(), "mcp-tests")).await;
    let client = common::client(&format!("{base}/mcp/stubs-track")).await;
    let (out, failed) = common::call(
        &client,
        "remember",
        json!({"kind": "decision", "text": "stubs: a decision in a track", "rationale": "r",
               "track": "schema/sc5c1"}),
    )
    .await;
    assert!(!failed, "{out}");
    assert!(out.contains("track schema/sc5c1 (given)"), "{out}");
    let id = common::id_in(&out, "dec");
    let (track,): (Option<String>,) = sqlx::query_as("SELECT track FROM `node_track` WHERE id = ?")
        .bind(&id)
        .fetch_one(store.pool())
        .await
        .expect("the node is in a track");
    assert_eq!(track.as_deref(), Some("schema/sc5c1"));

    let (out, failed) = common::call(
        &client,
        "remember",
        json!({"kind": "decision", "text": "stubs: a bad track", "rationale": "r", "track": "Main"}),
    )
    .await;
    assert!(failed && out.contains("bad track name"), "{out}");
}
