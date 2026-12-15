//! The single-track reads (history, resume, directives) stop at the same fetch
//! cap as the overview, and say so. This binary lowers the cap (it is
//! process-wide) so that a handful of notes reaches it.

mod common;

use serde_json::json;
use vybelog_core::EdgeType;
use vybelog_core::nodes::{Agent, Decision, DecisionStatus, Run, RunMark};
use vybelog_core::track::TrackName;
use vybelog_graph::{GraphStore, Scope};
use vybelog_mcp::GraphServer;

type Client = rmcp::service::RunningService<rmcp::RoleClient, ()>;

async fn rebrief(c: &Client, track: &str, i: usize) {
    let (out, failed) = common::call(
        c,
        "remember",
        json!({"kind": "brief", "track": track, "text": format!("Brief {i}."),
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    assert!(!failed, "{out}");
}

async fn directive(store: &GraphStore, project: &str, track: &str, text: &str) {
    let agent = store
        .put_agent(&Agent {
            name: "coordinator".to_string(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: "test".to_string(),
            host: "test".to_string(),
            project: Some(project.to_string()),
            track: Some(track.to_string()),
            mark: Some(RunMark::Directive),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .unwrap();
    let id = store
        .put_decision(&Decision {
            text: text.to_string(),
            rationale: "the coordinator says so".to_string(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_single_track_read_that_stopped_at_the_cap_says_so() {
    vybelog_graph::tracks::set_fetch_cap_for_tests(4);
    let store = common::store().await;
    let base = common::serve(
        store.clone(),
        GraphServer::new(store.clone(), "single-cap-tests"),
    )
    .await;
    let project = "single-cap";
    let c = common::client(&format!("{base}/mcp/{project}")).await;

    // Three briefs are within the cap: nothing is flagged.
    for i in 0..3 {
        rebrief(&c, "capped", i).await;
    }
    let (history, _) =
        common::call(&c, "recall", json!({"query": "tracks", "track": "capped"})).await;
    assert!(history.starts_with("track capped: open"), "{history}");
    assert!(
        !history.contains("incomplete"),
        "complete, yet flagged: {history}"
    );
    let (resume, _) =
        common::call(&c, "recall", json!({"query": "resume", "track": "capped"})).await;
    assert!(
        !resume.contains("incomplete"),
        "complete, yet flagged: {resume}"
    );

    // Past it, the history and the resume say what they did not read.
    for i in 3..6 {
        rebrief(&c, "capped", i).await;
    }
    let (history, _) =
        common::call(&c, "recall", json!({"query": "tracks", "track": "capped"})).await;
    assert!(
        history.contains("-- incomplete: more than 4 briefs, handoffs, directives or closings"),
        "{history}"
    );
    let (resume, _) =
        common::call(&c, "recall", json!({"query": "resume", "track": "capped"})).await;
    assert!(
        resume
            .contains("withheld: incomplete: more than 4 briefs, handoffs, directives or closings"),
        "{resume}"
    );

    // Directives: four are within the cap, five are not.
    let scope = Scope::project(project);
    let track = TrackName::parse("capped").unwrap();
    for i in 0..4 {
        directive(&store, project, "capped", &format!("Directive {i}.")).await;
    }
    let (found, capped) = store
        .standing_directives_capped(&scope, &track)
        .await
        .unwrap();
    assert_eq!((found.len(), capped), (4, false));
    directive(&store, project, "capped", "Directive 4.").await;
    let (found, capped) = store
        .standing_directives_capped(&scope, &track)
        .await
        .unwrap();
    assert_eq!((found.len(), capped), (4, true));
}
