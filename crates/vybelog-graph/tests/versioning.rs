//! The graph as a version-controlled database.
//!
//! vybelog chose Dolt so the memory can be branched, diffed and merged as a
//! database, and the model needs two agents to be able to hold divergent beliefs without one
//! clobbering the other. This is the test that the choice actually buys that —
//! without it, Dolt is just a heavier SQLite.
//!
//! It also demonstrates why identifiers are content hashes and why rows carry
//! no timestamp or author: two agents who reach the *same* finding on two
//! branches write a byte-identical row, which merges with no conflict at all.

use sqlx::mysql::MySqlPoolOptions;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{Claim, ClaimStatus, Confidence, Config};
use vybelog_graph::GraphStore;

fn base_url() -> String {
    std::env::var("VYBELOG_TEST_MYSQL_URL").unwrap_or_else(|_| {
        // 3399 is the live graph on this machine. These tests DROP and
        // recreate databases, so there is no fallback: name a private Dolt.
        panic!(
            "VYBELOG_TEST_MYSQL_URL is not set. These tests drop and recreate databases, so \
             they never default to the live graph on 127.0.0.1:3399. Start a private Dolt, e.g.
  \
             VYBELOG_DOLT_DIR=$HOME/.local/share/vybelog-test/dolt VYBELOG_DOLT_PORT=3500 \
             ./scripts/dolt-bootstrap.sh start
  \
             export VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500"
        )
    })
}

/// A store pinned to ONE connection, so Dolt branch state is stable across calls.
///
/// Each test gets its own database: these tests check out and merge branches,
/// which is session state on a shared database, so sharing one would make them
/// race against each other.
async fn branch_store(tag: &str) -> GraphStore {
    let db = format!("vybelog_test_versioning_{tag}");
    let admin = MySqlPoolOptions::new()
        .max_connections(1)
        .connect(&base_url())
        .await
        .expect("dolt not reachable; run ./scripts/dolt-bootstrap.sh start");
    sqlx::raw_sql(&format!("DROP DATABASE IF EXISTS `{db}`"))
        .execute(&admin)
        .await
        .expect("drop versioning database");
    sqlx::raw_sql(&format!("CREATE DATABASE `{db}`"))
        .execute(&admin)
        .await
        .expect("create versioning database");

    let pool = MySqlPoolOptions::new()
        .max_connections(1)
        .connect(&format!("{}/{db}", base_url()))
        .await
        .expect("connect to versioning database");
    GraphStore::from_pool(pool)
}

async fn call(store: &GraphStore, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(store.pool())
        .await
        .unwrap_or_else(|e| panic!("{sql} failed: {e}"));
}

async fn write_claim(
    store: &GraphStore,
    cfg: &vybelog_core::id::NodeId,
    text: &str,
    n: i64,
) -> vybelog_core::id::NodeId {
    store
        .put_claim(&Claim {
            text: text.into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg.clone(),
            confidence: Confidence {
                n: Some(n),
                ..Confidence::default()
            },
        })
        .await
        .expect("write claim")
}

async fn claim_exists(store: &GraphStore, id: &vybelog_core::id::NodeId) -> bool {
    let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `claim` WHERE id = ?")
        .bind(id.as_str())
        .fetch_one(store.pool())
        .await
        .unwrap();
    row.0 == 1
}

/// Two agents, two branches, no clobbering — then a clean merge of both.
///
/// The motivating session had one agent's `git add` sweep the other's
/// uncommitted change into its commit. Branch-per-agent is the same fix for
/// memory that a worktree-per-agent is for the working tree.
#[tokio::test]
async fn two_agents_on_two_branches_both_survive_the_merge() {
    let store = branch_store("merge").await;
    store.migrate().await.expect("migrate");

    let cfg = store
        .put_config(&Config {
            name: "ekf2-branching".into(),
            values: vec![("estimator".into(), "ekf2".into())],
        })
        .await
        .expect("config");

    call(&store, "CALL DOLT_COMMIT('-Am', 'schema and base config');").await;

    // Agent A works on its own branch.
    call(&store, "CALL DOLT_CHECKOUT('-b', 'agent-a');").await;
    let a_claim = write_claim(
        &store,
        &cfg,
        "magnetometer declination wanders during flight",
        4,
    )
    .await;
    call(&store, "CALL DOLT_COMMIT('-Am', 'agent-a finding');").await;

    // Agent B works on its own, from main, in ignorance of A.
    call(&store, "CALL DOLT_CHECKOUT('main');").await;
    call(&store, "CALL DOLT_CHECKOUT('-b', 'agent-b');").await;
    let b_claim = write_claim(&store, &cfg, "the health gate rejects valid EV updates", 6).await;
    call(&store, "CALL DOLT_COMMIT('-Am', 'agent-b finding');").await;

    // Neither branch can see the other's work yet.
    assert!(claim_exists(&store, &b_claim).await);
    assert!(
        !claim_exists(&store, &a_claim).await,
        "agent-b could see agent-a's uncommitted-to-main claim; the branches are not isolated"
    );

    // Merge both into main.
    call(&store, "CALL DOLT_CHECKOUT('main');").await;
    call(&store, "CALL DOLT_MERGE('agent-a');").await;
    call(&store, "CALL DOLT_MERGE('agent-b');").await;

    assert!(
        claim_exists(&store, &a_claim).await,
        "agent-a's finding was lost in the merge"
    );
    assert!(
        claim_exists(&store, &b_claim).await,
        "agent-b's finding was lost in the merge"
    );
}

/// The same finding, reached independently on two branches, merges cleanly.
///
/// This is the content-addressing payoff. Two agents can reach the same finding
/// on their own on the same day; here the two
/// agents converge on one node instead of producing two rival ones, and the
/// merge has nothing to conflict over because the rows are byte-identical.
#[tokio::test]
async fn independent_rediscovery_merges_without_conflict() {
    let store = branch_store("rediscovery").await;
    store.migrate().await.expect("migrate");
    let cfg = store
        .put_config(&Config {
            name: "ekf2-rediscovery".into(),
            values: vec![("estimator".into(), "ekf2".into())],
        })
        .await
        .expect("config");
    call(&store, "CALL DOLT_COMMIT('-Am', 'base');").await;

    let text = "frame handedness is inverted in the throwaway analysis script";

    call(&store, "CALL DOLT_CHECKOUT('-b', 'agent-a');").await;
    let from_a = write_claim(&store, &cfg, text, 3).await;
    call(&store, "CALL DOLT_COMMIT('-Am', 'agent-a found it');").await;

    call(&store, "CALL DOLT_CHECKOUT('main');").await;
    call(&store, "CALL DOLT_CHECKOUT('-b', 'agent-b');").await;
    let from_b = write_claim(&store, &cfg, text, 3).await;
    call(&store, "CALL DOLT_COMMIT('-Am', 'agent-b found it too');").await;

    assert_eq!(
        from_a, from_b,
        "independent rediscovery produced two different node ids"
    );

    call(&store, "CALL DOLT_CHECKOUT('main');").await;
    call(&store, "CALL DOLT_MERGE('agent-a');").await;
    // The second merge must not conflict: the row is identical.
    call(&store, "CALL DOLT_MERGE('agent-b');").await;

    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `claim` WHERE `text` = ?")
        .bind(text)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        count.0, 1,
        "rediscovery created rival nodes instead of converging"
    );
}

/// Dolt's history answers "when", which is why rows carry no timestamp.
///
/// The commits here are made by hand because a branch store manages its own.
/// `tests/history.rs` checks that the ordinary write path commits by itself.
#[tokio::test]
async fn dolt_history_supplies_the_when() {
    let store = branch_store("history").await;
    store.migrate().await.expect("migrate");
    let cfg = store
        .put_config(&Config {
            name: "ekf2-history".into(),
            values: vec![],
        })
        .await
        .expect("config");
    call(&store, "CALL DOLT_COMMIT('-Am', 'base');").await;
    let c = write_claim(&store, &cfg, "a claim whose age we want to know", 1).await;
    call(&store, "CALL DOLT_COMMIT('-Am', 'record a claim');").await;

    // dolt_history_<table> exposes the commit each row version came from.
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT commit_hash, CAST(commit_date AS CHAR) FROM `dolt_history_claim` WHERE id = ?",
    )
    .bind(c.as_str())
    .fetch_all(store.pool())
    .await
    .expect("dolt_history_claim should be queryable");
    assert!(
        !rows.is_empty(),
        "the graph has no history; Dolt is not earning its keep"
    );
}
