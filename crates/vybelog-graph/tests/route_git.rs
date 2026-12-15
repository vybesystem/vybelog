//! Routing's `git diff-tree`: it runs in the
//! environment the push reads use, and recording an outcome, which needs no
//! escalation facts, runs no `git` at all (so the SubagentStop hook cannot be
//! held up by one).
//!
//! A `git` that only writes down how it was run stands in for the real one;
//! `PATH` is set once, before anything else runs, so this file is one test.

mod common;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;

use vybelog_core::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Run, RunMark,
};
use vybelog_core::track::TrackName;
use vybelog_graph::routing::TableRouter;
use vybelog_graph::{GraphStore, Scope};

async fn note(store: &GraphStore, track: &str, mark: RunMark, id: &vybelog_core::id::NodeId) {
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: "tests".to_string(),
            host: "tests".to_string(),
            project: Some("gitproj".to_string()),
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

#[test]
fn diff_tree_runs_in_the_push_environment_and_an_outcome_runs_no_git() {
    let shims = tempfile::tempdir().unwrap();
    let log = shims.path().join("log");
    std::fs::write(
        shims.path().join("git"),
        format!(
            "#!/bin/sh\necho \"opt=$GIT_OPTIONAL_LOCKS prompt=$GIT_TERMINAL_PROMPT \
             lazy=$GIT_NO_LAZY_FETCH $*\" >> {}\necho stray/file.rs\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        shims.path().join("git"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        shims.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // SAFETY: set before the runtime below starts any thread of its own.
    unsafe { std::env::set_var("PATH", path) };

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let store = common::store().await;
            let id = store
                .put_decision(&Decision {
                    text: "git-a: a brief\n\n## profile\nkind: build\nnovelty: settled\n\n\
                           ## scope\n- crates/a/\n"
                        .to_string(),
                    rationale: "opens the track".to_string(),
                    status: DecisionStatus::Accepted,
                })
                .await
                .unwrap();
            note(&store, "git-a", RunMark::Brief, &id).await;
            let cfg = store
                .put_config(&Config {
                    name: "tests".to_string(),
                    values: vec![],
                })
                .await
                .unwrap();
            let handoff = store
                .put_claim(&Claim {
                    text: "git-a: done\n\n## commits\n/shim/repo deadbeef1 a change\n".to_string(),
                    kind: ClaimKind::Finding,
                    status: ClaimStatus::Active,
                    config_id: cfg,
                    confidence: Confidence {
                        n: None,
                        metric: None,
                        value: None,
                        sigma: None,
                        method: None,
                    },
                })
                .await
                .unwrap();
            note(&store, "git-a", RunMark::Handoff, &handoff).await;

            let router = TableRouter::with_dir(shims.path().join("none"));
            let scope = Scope::project("gitproj");
            let t = TrackName::parse("git-a").unwrap();
            let measures: BTreeMap<String, f64> = [("steps".to_string(), 3.0)].into();
            let record = || async {
                router
                    .record_outcome(
                        &store,
                        &scope,
                        &t,
                        "tester@1",
                        "claude-code",
                        "sonnet",
                        None,
                        "went fine",
                        &measures,
                        None,
                    )
                    .await
                    .expect("an outcome")
            };

            // Recording reads no escalation facts: no git, however slow.
            record().await;
            record().await;
            assert!(
                !log.exists(),
                "recording an outcome ran git: {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );

            // Routing does read them, in the environment the push reads use.
            let route = router
                .route_track(&store, &scope, &t)
                .await
                .unwrap()
                .expect("a route");
            let ran = std::fs::read_to_string(&log).expect("routing ran git");
            assert!(
                ran.contains("opt=0 prompt=0 lazy=1 -C /shim/repo diff-tree"),
                "{ran}"
            );
            assert!(
                route.reasons.iter().any(|l| l.contains("stray/file.rs")),
                "{:?}",
                route.reasons
            );
        });
}
