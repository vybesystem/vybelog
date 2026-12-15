//! The spawn lookup reads open tracks only, so closed tracks' notes do not
//! count toward the read bound, and a lookup that was cut chooses nothing
//! (docs/06 §2.3, §8.4).
//!
//! One test in this binary on purpose: it lowers the process-wide read bound.

mod common;

use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Run, RunMark,
};
use vybelog_graph::routing::{find_spawn, track_of_description, track_of_spawn};
use vybelog_graph::tracks::set_fetch_cap_for_tests;
use vybelog_graph::{GraphStore, Scope};

async fn mark(store: &GraphStore, track: &str, mark: RunMark, id: &NodeId) {
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: "tests".to_string(),
            host: "tests".to_string(),
            project: Some("cutproj".to_string()),
            track: Some(track.to_string()),
            mark: Some(mark),
        })
        .await
        .expect("a run");
    store
        .link(EdgeType::ProducedBy, id, &run, None)
        .await
        .expect("attached");
}

async fn decision(store: &GraphStore, track: &str, kind: RunMark, text: &str) {
    let id = store
        .put_decision(&Decision {
            text: text.to_string(),
            rationale: "a test".to_string(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("a decision");
    mark(store, track, kind, &id).await;
}

async fn brief(store: &GraphStore, track: &str, spawn: &str) {
    decision(
        store,
        track,
        RunMark::Brief,
        &format!("{track}: a brief\n\n## profile\nkind: build\nnovelty: settled\nspawn: {spawn}\n"),
    )
    .await;
}

async fn handoff(store: &GraphStore, track: &str, n: usize) {
    let config = store
        .put_config(&Config {
            name: "tests".to_string(),
            values: vec![("project".to_string(), "cutproj".to_string())],
        })
        .await
        .expect("a config");
    let id = store
        .put_claim(&Claim {
            text: format!("{track}: handoff {n}"),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: config,
            confidence: Confidence::default(),
        })
        .await
        .expect("a handoff");
    mark(store, track, RunMark::Handoff, &id).await;
}

#[tokio::test]
async fn closed_tracks_do_not_count_toward_the_bound_and_a_cut_chooses_nothing() {
    let store = common::store().await;
    let scope = Scope::project("cutproj");
    set_fetch_cap_for_tests(5);

    // The oldest notes are an open track's. After them: many closed tracks,
    // each with a brief, handoffs and a close, far more rows than the bound.
    brief(&store, "oldest-open", "Oldest Open Spawn").await;
    for i in 0..8 {
        let t = format!("done-{i}");
        brief(&store, &t, &format!("Done Spawn {i}")).await;
        for n in 0..3 {
            handoff(&store, &t, n).await;
        }
        decision(&store, &t, RunMark::Close, &format!("{t}: closed")).await;
    }
    brief(&store, "newer-open", "Newer Open Spawn").await;

    let found = find_spawn(&store, &scope, |s| s == "Oldest Open Spawn")
        .await
        .expect("a read");
    assert!(
        !found.cut,
        "closed tracks' notes were counted toward the bound"
    );
    assert_eq!(
        found.track.map(|t| t.to_string()).as_deref(),
        Some("oldest-open")
    );
    // A closed track's spawn names nothing.
    assert!(
        track_of_description(&store, &scope, "done spawn 3")
            .await
            .expect("a read")
            .is_none()
    );

    // Past the bound in open tracks: the lookup is cut, and says so with an
    // error rather than choosing from a partial list.
    for i in 0..5 {
        brief(&store, &format!("open-{i}"), &format!("Open Spawn {i}")).await;
    }
    let found = find_spawn(&store, &scope, |s| s == "Open Spawn 4")
        .await
        .expect("a read");
    assert!(found.cut, "7 open tracks, a bound of 5, and no cut");
    assert!(
        track_of_description(&store, &scope, "open spawn 4")
            .await
            .is_err(),
        "a cut lookup chose a track"
    );
    assert!(
        track_of_spawn(&store, &scope, "open-spawn-4")
            .await
            .is_err(),
        "a cut lookup chose a track"
    );
    set_fetch_cap_for_tests(1000);
}
