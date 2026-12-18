//! `/api/v1/status`, the read behind the mod's band: its counts are kept
//! between writes, and still follow every write at once, as does the track it
//! names for an agent and the directives standing for that track.

mod common;

use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

async fn get(base: &str, path: &str) -> Value {
    let r = reqwest::get(format!("{base}{path}")).await.expect("GET");
    assert_eq!(r.status().as_u16(), 200);
    serde_json::from_slice(&r.bytes().await.expect("a body")).expect("a JSON body")
}

#[tokio::test]
async fn the_status_follows_each_write() {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await;
    let c = common::client(&format!("{base}/mcp/api-status")).await;
    let remember = |args: Value| {
        let c = &c;
        async move {
            let (out, failed) = common::call(c, "remember", args).await;
            assert!(!failed, "{out}");
            out
        }
    };
    let status = |agent: &'static str| {
        let base = base.clone();
        async move {
            get(
                &base,
                &format!("/api/v1/status?project=api-status&agent={agent}"),
            )
            .await
        }
    };

    let s = status("nobody").await;
    assert_eq!(
        (&s["open_questions"], &s["contradictions"], &s["owed_open"]),
        (&json!(0), &json!(0), &json!(0)),
        "{s}"
    );
    // Asked again with nothing written, the same answer.
    assert_eq!(status("nobody").await, s);

    let args = json!({"kind": "question", "text": "apistatus: which port?", "agent": "a1"});
    remember(args).await;
    let s = status("nobody").await;
    assert_eq!(s["open_questions"], 1, "{s}");

    let args = json!({"text": "apistatus: the cache helps", "config_name": "api-status",
                      "config_values": {"repo": "api"}, "agent": "a1"});
    let a = common::id_in(&remember(args).await, "clm");
    let args = json!({"text": "apistatus: the cache does not help", "config_name": "api-status",
                      "config_values": {"repo": "api"}, "agent": "a2",
                      "links": [{"edge": "contradicts", "to": a, "reason": "measured otherwise"}]});
    remember(args).await;
    let s = status("nobody").await;
    assert_eq!(s["contradictions"], 1, "{s}");

    let args = json!({"kind": "owed", "text": "apistatus: measure it again",
                      "config_values": {"areas": "api"}, "agent": "a1"});
    remember(args).await;
    let s = status("nobody").await;
    assert_eq!(s["owed_open"], 1, "{s}");

    // An agent whose role a brief names as its spawn is in that track, and
    // sees a directive to it until a handoff answers it.
    let args = json!({"kind": "brief", "track": "api-status-t", "agent": "coordinator",
                      "text": "Brief.\n\n## profile\nspawn: status worker\n", "rationale": "the plan"});
    remember(args).await;
    let s = status("status-worker@w1").await;
    assert_eq!(
        (&s["track"], &s["directives"]),
        (&json!("api-status-t"), &json!(0)),
        "{s}"
    );
    let args = json!({"kind": "directive", "track": "api-status-t", "agent": "coordinator",
                      "text": "apistatus: pause", "rationale": "the plan changed"});
    remember(args).await;
    let s = status("status-worker@w1").await;
    assert_eq!(s["directives"], 1, "{s}");
    let args = json!({"kind": "handoff", "track": "api-status-t", "agent": "status-worker@w1",
                      "text": "STATE: paused", "config_name": "api-status",
                      "config_values": {"repo": "api"}});
    remember(args).await;
    let s = status("status-worker@w1").await;
    assert_eq!(s["directives"], 0, "{s}");
}
