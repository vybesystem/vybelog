//! What a subagent's role-to-track lookup costs, measured on a
//! project of forty open tracks and a few hundred nodes. Run by hand, since
//! it prints numbers and asserts only that the cache helps:
//!
//! `cargo test -p vybelog-mcp --test lookup_cost -- --ignored --nocapture`

mod common;

use std::time::{Duration, Instant};

use serde_json::json;
use vybelog_core::track::best_match;
use vybelog_graph::Scope;
use vybelog_mcp::GraphServer;
use vybelog_mcp::caller::{Bindings, track_of_role};

const TRACKS: usize = 40;
const CLAIMS: usize = 260;

fn mean(times: &[Duration]) -> f64 {
    times.iter().map(Duration::as_secs_f64).sum::<f64>() / times.len() as f64 * 1000.0
}

#[tokio::test]
#[ignore = "a measurement, run by hand"]
async fn a_cached_role_lookup_costs_nothing_and_a_cold_one_is_measured() {
    let store = common::store().await;
    let base = common::serve(
        store.clone(),
        GraphServer::new(store.clone(), "lookup-tests"),
    )
    .await;
    let c = common::client(&format!("{base}/mcp/lookup-cost")).await;
    for i in 0..TRACKS {
        let (out, failed) = common::call(
            &c,
            "remember",
            json!({"kind": "brief", "track": format!("lane-{i:02}"), "agent": "coordinator",
                   "text": format!("Brief {i}.\n\n## profile\nspawn: lane {i:02} worker\n"),
                   "rationale": "the plan"}),
        )
        .await;
        assert!(!failed, "{out}");
        let (out, failed) = common::call(
            &c,
            "remember",
            json!({"kind": "handoff", "track": format!("lane-{i:02}"),
                   "agent": format!("lane-{i:02}-worker@a{i}"), "text": format!("STATE {i}"),
                   "config_name": "repo-main", "config_values": {"repo": "demo"}}),
        )
        .await;
        assert!(!failed, "{out}");
    }
    for i in 0..CLAIMS {
        let (out, failed) = common::call(
            &c,
            "remember",
            json!({"kind": "claim", "text": format!("Finding {i} about the parser"),
                   "agent": format!("lane-{:02}-worker@a1", i % TRACKS),
                   "config_name": "repo-main", "config_values": {"repo": "demo"}}),
        )
        .await;
        assert!(!failed, "{out}");
    }
    let scope = Scope::project("lookup-cost".to_owned());

    // Before: every resolve read the open tracks and took the longest prefix.
    let mut before = Vec::new();
    for i in 0..20 {
        let role = format!("lane-{:02}-worker", i % TRACKS);
        let began = Instant::now();
        let open = store.open_tracks(&scope).await.unwrap();
        assert!(best_match(&open, &role).is_some());
        before.push(began.elapsed());
    }

    // After, cold: a role not seen in the last few seconds.
    let mut cold = Vec::new();
    for i in 0..20 {
        let bindings = Bindings::default();
        let role = format!("lane {:02} worker", i % TRACKS);
        let began = Instant::now();
        let found =
            track_of_role(&store, &scope, &bindings, &vybelog_graph::hook::slug(&role)).await;
        cold.push(began.elapsed());
        assert!(found.is_some(), "{role}");
    }

    // After, warm: the same role again.
    let bindings = Bindings::default();
    let role = vybelog_graph::hook::slug("lane 07 worker");
    track_of_role(&store, &scope, &bindings, &role).await;
    let mut warm = Vec::new();
    for _ in 0..200 {
        let began = Instant::now();
        track_of_role(&store, &scope, &bindings, &role).await;
        warm.push(began.elapsed());
    }

    // Over the wire, a cheap read asked as a subagent: anonymous, then a role
    // never seen, then the same role again.
    let ask = |caller: Option<String>| {
        let c = &c;
        async move {
            let mut args = json!({"query": "contradictions"});
            if let Some(who) = caller {
                args["caller"] = json!(who);
            }
            let began = Instant::now();
            let (_, failed) = common::call(c, "recall", args).await;
            assert!(!failed);
            began.elapsed()
        }
    };
    let mut anonymous = Vec::new();
    let mut wire_cold = Vec::new();
    let mut wire_warm = Vec::new();
    for i in 0..20 {
        anonymous.push(ask(None).await);
        wire_cold.push(ask(Some(format!("lane-{:02}-worker@x{i}", i % TRACKS))).await);
    }
    ask(Some("lane-07-worker@x1".to_owned())).await;
    for _ in 0..20 {
        wire_warm.push(ask(Some("lane-07-worker@x1".to_owned())).await);
    }

    println!(
        "\n{TRACKS} open tracks, {CLAIMS} claims\n\
         per resolve, before (open_tracks + prefix match): {:.1} ms\n\
         per resolve, after, cold (spawn + name lookup):   {:.1} ms\n\
         per resolve, after, cached:                       {:.4} ms\n\
         a cheap recall over the wire: anonymous {:.1} ms, role cold {:.1} ms, role cached {:.1} ms",
        mean(&before),
        mean(&cold),
        mean(&warm),
        mean(&anonymous),
        mean(&wire_cold),
        mean(&wire_warm),
    );
    assert!(mean(&warm) * 20.0 < mean(&cold));
}
