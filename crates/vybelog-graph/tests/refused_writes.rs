//! A write the database refuses leaves nothing behind, not even on its
//! connection.
//!
//! Dolt leaves a connection whose autocommit write was refused reading an old
//! snapshot, and the pool hands that connection to the next caller. Before
//! `link` wrote in a transaction, an edge to a node that did not exist was
//! enough: the next edge, to a node written a moment later, failed its
//! foreign key against a row that was there.
//!
//! The refused write and the next one are made through a store with a single
//! connection, so the second is certain to land on the connection the first
//! left behind; the nodes it joins are written through another.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{Agent, Claim, ClaimStatus, Confidence, Run};

#[tokio::test]
async fn a_refused_edge_does_not_blind_the_next_write() {
    let store = common::store().await;
    let single = vybelog_graph::GraphStore::from_pool(
        sqlx::mysql::MySqlPoolOptions::new()
            .max_connections(1)
            .connect(&format!(
                "{}/vybelog_test_{}",
                common::base_url(),
                env!("CARGO_CRATE_NAME")
            ))
            .await
            .expect("a one-connection pool"),
    );
    let cfg = common::fresh_config(&store, "refused").await;
    let claim = store
        .put_claim(&Claim {
            text: "refused writes: a claim".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg,
            confidence: Confidence::default(),
        })
        .await
        .unwrap();
    let missing = NodeId::parse("clm-0000000000ff").unwrap();
    assert!(
        single
            .link(EdgeType::Supersedes, &claim, &missing, Some("no such node"))
            .await
            .is_err(),
        "the database accepted an edge to a node that does not exist"
    );

    let run = store
        .put_run(&Run {
            started: "2026-10-18T09:00:00Z".into(),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: "refused".into(),
            project: None,
            track: None,
            mark: None,
        })
        .await
        .unwrap();
    let agent = store
        .put_agent(&Agent {
            name: "refused-writes".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    single
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .expect("an edge between two nodes that exist was refused");
}
