//! The tracks listing reads at most so many briefs and
//! handoffs; past that it says so. This binary lowers the cap (it is
//! process-wide) so that a handful of tracks reaches it.

mod common;

use serde_json::json;
use vybelog_mcp::GraphServer;

async fn brief(c: &common_client::Client, i: usize) {
    let (out, failed) = common::call(
        c,
        "remember",
        json!({"kind": "brief", "track": format!("cap-{i}"), "text": "Brief.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    assert!(!failed, "{out}");
}

mod common_client {
    pub type Client = rmcp::service::RunningService<rmcp::RoleClient, ()>;
}

#[tokio::test]
async fn a_listing_that_stopped_at_the_cap_says_so() {
    vybelog_graph::tracks::set_fetch_cap_for_tests(4);
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "cap-tests")).await;
    let c = common::client(&format!("{base}/mcp/fetch-cap")).await;
    for i in 0..3 {
        brief(&c, i).await;
    }
    let (out, _) = common::call(&c, "recall", json!({"query": "tracks"})).await;
    assert!(out.starts_with("3 open track(s)"), "{out}");
    assert!(!out.contains("incomplete"), "complete, yet flagged: {out}");

    for i in 3..7 {
        brief(&c, i).await;
    }
    let (out, _) = common::call(&c, "recall", json!({"query": "tracks"})).await;
    assert!(
        out.contains("-- incomplete: more than 4 briefs, handoffs or closings"),
        "{out}"
    );
}
