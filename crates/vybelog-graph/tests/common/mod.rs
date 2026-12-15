//! Shared test harness.
#![allow(dead_code)] // each integration-test binary uses a different subset
//!
//! Tests run against a real `dolt sql-server`, not a mock. The whole point of
//! The point is that constraints are enforced *by the database*; a mock would test
//! the one thing that is explicitly not trusted.

use std::sync::OnceLock;

use sqlx::mysql::MySqlPool;
use tokio::sync::OnceCell;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::Config;
use vybelog_graph::GraphStore;

/// Base URL of the test server, without a database.
pub fn base_url() -> String {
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

/// One database per test binary.
///
/// Content-addressed ids are stable across runs, so a shared database would let
/// one run's nodes leak into the next and make tests pass or fail depending on
/// history. Each binary gets its own database, dropped and recreated on entry.
fn test_db() -> String {
    format!("vybelog_test_{}", env!("CARGO_CRATE_NAME"))
}

static MIGRATED: OnceCell<()> = OnceCell::const_new();

/// The Dolt commit author every [`store`] writes as.
pub const AUTHOR: &str = "vybelog-graph tests";

fn hint() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| {
        format!(
            "\n\nThese tests need a live Dolt server. Start one with:\n    \
             ./scripts/dolt-bootstrap.sh start\n\
             (or set VYBELOG_TEST_MYSQL_URL; currently {})\n",
            base_url()
        )
    })
}

/// A migrated store pointed at the shared test database.
pub async fn store() -> GraphStore {
    MIGRATED
        .get_or_init(|| async {
            let admin = MySqlPool::connect(&base_url())
                .await
                .unwrap_or_else(|e| panic!("cannot reach dolt: {e}{}", hint()));
            let db = test_db();
            sqlx::raw_sql(&format!("DROP DATABASE IF EXISTS `{db}`"))
                .execute(&admin)
                .await
                .expect("drop stale test database");
            sqlx::raw_sql(&format!("CREATE DATABASE `{db}`"))
                .execute(&admin)
                .await
                .expect("create test database");
            let s = GraphStore::connect(&format!("{}/{db}", base_url()), AUTHOR)
                .await
                .expect("connect to test database");
            s.migrate().await.expect("migrate");
        })
        .await;

    GraphStore::connect(&format!("{}/{}", base_url(), test_db()), AUTHOR)
        .await
        .unwrap_or_else(|e| panic!("cannot reach dolt: {e}{}", hint()))
}

/// A `Config` unique to one test, so content-addressed ids never collide
/// between tests running in parallel.
pub async fn fresh_config(store: &GraphStore, tag: &str) -> NodeId {
    let cfg = Config {
        name: format!("cfg-{tag}"),
        values: vec![
            ("suite".into(), tag.to_string()),
            ("estimator".into(), "ekf2".into()),
        ],
    };
    store.put_config(&cfg).await.expect("write config")
}
