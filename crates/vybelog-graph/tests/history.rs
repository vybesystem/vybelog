//! The ordinary write path leaves Dolt history behind.
//!
//! Rows carry no timestamp because "Dolt carries WHEN". That is only
//! true if something makes Dolt commits, and for a while nothing did: the live
//! graph accumulated a hundred-odd nodes in the uncommitted working set with an
//! empty `dolt_history`, while `versioning.rs` stayed green because it calls
//! `DOLT_COMMIT` by hand. This test goes through [`GraphStore::connect`], the
//! way `vybelog-mcp` and `vybelog seed` do, and calls nothing Dolt-specific itself.
//!
//! One test in this binary on purpose: it counts commits, so no other test may
//! be writing to the same database while it runs.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{Claim, ClaimStatus, Confidence};
use vybelog_graph::GraphStore;

fn claim(cfg: &vybelog_core::id::NodeId, text: &str) -> Claim {
    Claim {
        text: text.into(),
        kind: ClaimKind::Finding,
        status: ClaimStatus::Active,
        config_id: cfg.clone(),
        confidence: Confidence::default(),
    }
}

async fn count(store: &GraphStore, sql: &str, id: &str) -> i64 {
    let row: (i64,) = sqlx::query_as(sql)
        .bind(id)
        .fetch_one(store.pool())
        .await
        .unwrap_or_else(|e| panic!("{sql} failed: {e}"));
    row.0
}

async fn commits(store: &GraphStore) -> i64 {
    let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM dolt_log")
        .fetch_one(store.pool())
        .await
        .expect("dolt_log should be queryable");
    row.0
}

#[tokio::test]
async fn every_write_is_a_dolt_commit() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "history").await;
    let old = store
        .put_claim(&claim(&cfg, "the history test's first belief"))
        .await
        .expect("write claim");
    let new = store
        .put_claim(&claim(&cfg, "the history test's second belief"))
        .await
        .expect("write claim");
    let edge = store
        .link(EdgeType::Supersedes, &new, &old, Some("measured again"))
        .await
        .expect("link");

    // Nothing written is left sitting in the working set.
    let dirty: Vec<(String,)> = sqlx::query_as("SELECT table_name FROM dolt_status")
        .fetch_all(store.pool())
        .await
        .expect("dolt_status should be queryable");
    assert!(
        dirty.is_empty(),
        "writes were left uncommitted in the working set: {dirty:?}"
    );

    // Nodes and edges alike are in HEAD, not only in the working set.
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM `claim` AS OF 'HEAD' WHERE id = ?",
            old.as_str()
        )
        .await,
        1,
        "the claim is not in any Dolt commit"
    );
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM `edge` AS OF 'HEAD' WHERE id = ?",
            edge.as_str()
        )
        .await,
        1,
        "the edge is not in any Dolt commit"
    );

    // The commit that added the claim says who wrote it, which is what makes
    // `dolt_log` useful when several agents share one graph.
    let (author,): (String,) = sqlx::query_as(
        "SELECT l.author FROM dolt_diff_claim d JOIN dolt_log l ON l.commit_hash = d.to_commit \
          WHERE d.to_id = ? AND d.diff_type = 'added'",
    )
    .bind(old.as_str())
    .fetch_one(store.pool())
    .await
    .expect("no commit added the claim");
    assert_eq!(author, common::AUTHOR);

    // Re-asserting a node is a no-op, and must not be an empty commit either:
    // a writer that re-remembers what it already knows would otherwise bury
    // the real history in noise.
    let before = commits(&store).await;
    store
        .put_claim(&claim(&cfg, "the history test's first belief"))
        .await
        .expect("re-assert claim");
    assert_eq!(
        commits(&store).await,
        before,
        "an idempotent re-write made a commit"
    );
}
