//! Routing (docs/06 §8): an outcome's
//! `rule` must be in a table, and `vybelog resume` shows the route line the
//! MCP `resume` shows.

mod common;

use std::collections::BTreeMap;
use std::process::Command;

use vybelog_core::EdgeType;
use vybelog_core::nodes::{Decision, DecisionStatus, Run, RunMark};
use vybelog_core::track::TrackName;
use vybelog_graph::routing::TableRouter;
use vybelog_graph::routing::outcomes::last_step;
use vybelog_graph::{GraphStore, Scope};

/// Open `track` of `project` with a brief whose profile is `build`, `settled`.
async fn brief(store: &GraphStore, project: &str, track: &str) {
    let id = store
        .put_decision(&Decision {
            text: format!("{track}: a brief\n\n## profile\nkind: build\nnovelty: settled\n"),
            rationale: "opens the track".to_string(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("a brief");
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: "tests".to_string(),
            host: "tests".to_string(),
            project: Some(project.to_string()),
            track: Some(track.to_string()),
            mark: Some(RunMark::Brief),
        })
        .await
        .expect("a run");
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .expect("attached");
}

async fn record(
    router: &TableRouter,
    store: &GraphStore,
    project: &str,
    track: &str,
    rule: Option<&str>,
) -> Result<String, String> {
    let measures: BTreeMap<String, f64> = [("steps".to_string(), 4.0)].into();
    router
        .record_outcome(
            store,
            &Scope::project(project),
            &TrackName::parse(track).unwrap(),
            "tester@1",
            "claude-code",
            "sonnet",
            None,
            "went fine",
            &measures,
            rule,
        )
        .await
        .map(|(_, rule)| rule)
}

#[tokio::test]
async fn an_outcome_names_a_rule_that_a_table_holds() {
    let store = common::store().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("ruleproj.toml"),
        "version = 1\n[[rule]]\nid = \"mine\"\n\
         when = { track = [\"rule\"], kind = [\"build\"] }\n\
         route = { harness = \"claude-code\", model = \"sonnet\" }\nbecause = \"trial.\"\n",
    )
    .unwrap();
    let router = TableRouter::with_dir(dir.path());
    brief(&store, "ruleproj", "rule/a").await;
    brief(&store, "ruleproj", "rule/b").await;

    let said = record(&router, &store, "ruleproj", "rule/a", Some("made-up"))
        .await
        .expect_err("a rule in no table is refused");
    assert!(
        said.contains("made-up") && said.contains("mine") && said.contains("build-settled"),
        "{said}"
    );
    assert!(said.len() < 400, "a model-facing refusal is short: {said}");
    let t = TrackName::parse("rule/a").unwrap();
    assert!(
        last_step(&store, &Scope::project("ruleproj"), &t)
            .await
            .unwrap()
            .is_none(),
        "a refused outcome writes nothing"
    );

    // The project's own rule, a default one, and none (the track's own).
    assert_eq!(
        record(&router, &store, "ruleproj", "rule/a", Some("mine"))
            .await
            .unwrap(),
        "mine"
    );
    assert_eq!(
        record(
            &router,
            &store,
            "ruleproj",
            "rule/b",
            Some(" build-settled ")
        )
        .await
        .unwrap(),
        "build-settled"
    );
    assert_eq!(
        record(&router, &store, "ruleproj", "rule/a", None)
            .await
            .unwrap(),
        "mine"
    );
}

#[tokio::test]
async fn the_resume_cli_shows_the_route_line() {
    let store = common::store().await;
    brief(&store, "resproj", "res-a").await;
    let dirs = tempfile::tempdir().unwrap();
    let sub = |d: &str| {
        let p = dirs.path().join(d);
        std::fs::create_dir_all(&p).unwrap();
        p
    };
    let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["resume", "--track", "res-a", "--project", "resproj"])
        .env(
            "VYBELOG_DOLT_URL",
            format!(
                "{}/vybelog_test_{}",
                common::base_url(),
                env!("CARGO_CRATE_NAME")
            ),
        )
        .env("VYBELOG_ROUTE_DIR", sub("route"))
        .env("VYBELOG_LOCK_DIR", sub("lock"))
        .env("VYBELOG_RUNNING_DIR", sub("running"))
        .output()
        .expect("run vybelog");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("next step: claude-code / sonnet / high: build-settled"),
        "{text}"
    );
}

/// `--help` on a subcommand that parses its own arguments is help, printed on
/// stdout with success, as on every other subcommand: `route`, `tracks` and
/// `resume` printed it as an error and failed. A usage error still fails.
#[test]
fn help_on_every_forwarded_subcommand_succeeds() {
    for args in [
        &["route", "--help"][..],
        &["route", "outcome", "--help"],
        &["tracks", "--help"],
        &["resume", "--help"],
        &["pushes", "--help"],
        &["lock", "--help"],
        &["running", "--help"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
            .args(args)
            .env("VYBELOG_DOLT_URL", "mysql://root@127.0.0.1:1/none")
            .output()
            .expect("run vybelog");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(stdout.contains("Usage: "), "{args:?}: {stdout}");
        assert!(!stdout.starts_with("Error"), "{args:?}: {stdout}");
    }
    let wrong = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["route", "--no-such-flag"])
        .env("VYBELOG_DOLT_URL", "mysql://root@127.0.0.1:1/none")
        .output()
        .expect("run vybelog");
    assert!(!wrong.status.success());
}
