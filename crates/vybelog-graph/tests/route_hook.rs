//! The SubagentStop hook records a finished subagent's step (docs/06 §8.4):
//! a captured transcript gives the right numbers, a malformed one records
//! nothing, only the spawn a brief names records, and only in the project the
//! subagent's directory belongs to.

mod common;

use std::path::{Path, PathBuf};

use serde_json::json;
use vybelog_core::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Run, RunMark,
};
use vybelog_core::track::TrackName;
use vybelog_graph::project::Registry;
use vybelog_graph::routing::outcomes::last_step;
use vybelog_graph::{GraphStore, Scope};

async fn mark(
    store: &GraphStore,
    project: &str,
    track: &str,
    mark: RunMark,
    id: &vybelog_core::id::NodeId,
) {
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: "tests".to_string(),
            host: "tests".to_string(),
            project: Some(project.to_string()),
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

/// Open `track` with a brief whose `## profile` is `profile`.
async fn brief(store: &GraphStore, project: &str, track: &str, profile: &str) {
    let id = store
        .put_decision(&Decision {
            text: format!(
                "{track}: a brief\n\n## profile\nkind: build\nnovelty: settled\n{profile}"
            ),
            rationale: "opens the track".to_string(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("a brief");
    mark(store, project, track, RunMark::Brief, &id).await;
}

/// A handoff of `track` with the text given.
async fn handoff(store: &GraphStore, project: &str, track: &str, text: &str) {
    let config = store
        .put_config(&Config {
            name: "tests".to_string(),
            values: vec![("project".to_string(), project.to_string())],
        })
        .await
        .expect("a config");
    let id = store
        .put_claim(&Claim {
            text: text.to_string(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: config,
            confidence: Confidence {
                n: None,
                metric: None,
                value: None,
                sigma: None,
                method: None,
            },
        })
        .await
        .expect("a handoff");
    mark(store, project, track, RunMark::Handoff, &id).await;
}

/// The hook input of the subagent `id`, described as `role`, run in `cwd`.
fn subagent(root: &Path, id: &str, role: &str, transcript: &str, cwd: &Path) -> serde_json::Value {
    let dir = root.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("agent-{id}.meta.json")),
        json!({"description": role}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join(format!("agent-{id}.jsonl")), transcript).unwrap();
    json!({"transcript_path": root.join("s1.jsonl"), "agent_id": id, "agent_type": "general-purpose",
           "cwd": cwd, "hook_event_name": "SubagentStop"})
}

const GOOD: &str = concat!(
    r#"{"type":"user","timestamp":"2026-10-20T10:00:00Z","message":{"role":"user","content":"go"}}"#,
    "\n",
    r#"{"type":"assistant","timestamp":"2026-10-20T10:01:00Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":10,"cache_read_input_tokens":1000,"cache_creation_input_tokens":90},"content":[{"type":"tool_use","name":"Bash"},{"type":"tool_use","name":"Read"}]}}"#,
    "\n",
    r#"{"type":"assistant","timestamp":"2026-10-20T10:12:30Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":20,"cache_read_input_tokens":2000,"cache_creation_input_tokens":80},"content":[{"type":"tool_use","name":"Edit"}]}}"#,
    "\n"
);

/// The hook, run as a stop would run it.
async fn stop(input: serde_json::Value, registry: &Registry, url: &str) {
    let (registry, url) = (registry.clone(), url.to_string());
    tokio::task::spawn_blocking(move || {
        vybelog_graph::routing::stop_recording(&input, &registry, &url);
    })
    .await
    .expect("the hook returns");
}

async fn recorded(store: &GraphStore, project: &str, track: &str) -> bool {
    let t = TrackName::parse(track).unwrap();
    last_step(store, &Scope::project(project), &t)
        .await
        .expect("a read")
        .is_some()
}

/// A main checkout `<root>/<name>`, and a linked worktree of it outside it.
fn checkout_and_worktree(root: &Path, name: &str) -> (PathBuf, PathBuf) {
    let main = root.join(name);
    let admin = main.join(".git").join("worktrees").join("wt");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::create_dir_all(main.join("crates").join("x")).unwrap();
    let wt = root.join("trees").join(format!("{name}-wt"));
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    (main, wt)
}

#[tokio::test]
async fn the_hook_records_the_spawn_a_brief_names_in_the_project_of_its_directory() {
    let store = common::store().await;
    let url = format!("{}/vybelog_test_route_hook", common::base_url());
    let root = tempfile::tempdir().expect("a directory");
    let (main, wt) = checkout_and_worktree(root.path(), "hookproj");
    let (other, _) = checkout_and_worktree(root.path(), "otherproj");
    std::fs::create_dir_all(root.path().join("unregistered")).unwrap();
    let registry_file = root.path().join("claude.json");
    let entry = |p: &str| json!({"mcpServers": {"vybelog": {"url": format!("http://127.0.0.1:8377/mcp/{p}")}}});
    std::fs::write(
        &registry_file,
        json!({"projects": {
            main.to_str().unwrap(): entry("hookproj"),
            other.to_str().unwrap(): entry("otherproj"),
        }})
        .to_string(),
    )
    .unwrap();
    let registry = Registry::new(&registry_file);

    // hook-a names its spawn; hook-b does too, but its transcript is bad;
    // hook-c names none; hook-d and hook-e name the same one; hook-f names one
    // in a brief and another in a newer handoff.
    brief(
        &store,
        "hookproj",
        "hook-a",
        "spawn: Hook A: build the thing\n",
    )
    .await;
    brief(&store, "hookproj", "hook-b", "spawn: hook-b build\n").await;
    brief(&store, "hookproj", "hook-c", "").await;
    brief(&store, "hookproj", "hook-d", "spawn: twice named\n").await;
    brief(&store, "hookproj", "hook-e", "spawn: twice named\n").await;
    brief(&store, "hookproj", "hook-f", "spawn: old spawn\n").await;
    handoff(
        &store,
        "hookproj",
        "hook-f",
        "hook-f: handed off\n\n## profile\nkind: build\nnovelty: settled\nspawn: new spawn\n",
    )
    .await;
    // The same track name and spawn in another project must stay untouched.
    brief(
        &store,
        "otherproj",
        "hook-a",
        "spawn: Hook A: build the thing\n",
    )
    .await;

    let r = root.path();
    let n = |i: u32| format!("ab{i:02}");

    // The spawn it names, from the main checkout: recorded, with the numbers.
    stop(
        subagent(r, &n(1), "Hook A:  build the THING", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    let a = TrackName::parse("hook-a").unwrap();
    let step = last_step(&store, &Scope::project("hookproj"), &a)
        .await
        .expect("a read")
        .expect("the step was recorded");
    assert_eq!(step.model.as_deref(), Some("sonnet"));
    assert_eq!(step.harness.as_deref(), Some("claude-code"));
    assert_eq!(step.measures.get("steps"), Some(&3.0));
    assert_eq!(step.measures.get("context_tokens"), Some(&2100.0));
    assert_eq!(step.measures.get("wall_min"), Some(&12.5));
    assert!(
        !recorded(&store, "otherproj", "hook-a").await,
        "another project's track of the same name is not touched"
    );

    // A malformed transcript records nothing.
    stop(
        subagent(r, &n(2), "hook-b build", "{{{ not a transcript\n", &main),
        &registry,
        &url,
    )
    .await;
    assert!(!recorded(&store, "hookproj", "hook-b").await);

    // A role that merely starts with a track's name, a helper of the step,
    // and a track whose brief names no spawn: nothing.
    for (i, role) in [
        (3, "hook-a helper: read the logs"),
        (4, "hook-a"),
        (5, "hook-c build"),
        (6, "hook-c"),
    ] {
        stop(subagent(r, &n(i), role, GOOD, &main), &registry, &url).await;
    }
    assert!(!recorded(&store, "hookproj", "hook-c").await);

    // A spawn two open tracks name is ambiguous: nothing.
    stop(
        subagent(r, &n(7), "twice named", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(!recorded(&store, "hookproj", "hook-d").await);
    assert!(!recorded(&store, "hookproj", "hook-e").await);

    // A newer handoff's spawn replaces the brief's.
    stop(
        subagent(r, &n(8), "old spawn", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(!recorded(&store, "hookproj", "hook-f").await);
    stop(subagent(r, &n(9), "New spawn", GOOD, &wt), &registry, &url).await;
    assert!(recorded(&store, "hookproj", "hook-f").await);

    // The directory decides the project, not its last component: a git
    // worktree kept elsewhere, a subdirectory, the checkout itself.
    for (i, track, cwd) in [
        (10, "hook-g", wt.clone()),
        (11, "hook-h", main.join("crates").join("x")),
        (12, "hook-i", main.clone()),
    ] {
        brief(
            &store,
            "hookproj",
            track,
            &format!("spawn: {track} spawn\n"),
        )
        .await;
        stop(
            subagent(r, &n(i), &format!("{track} spawn"), GOOD, &cwd),
            &registry,
            &url,
        )
        .await;
        assert!(
            recorded(&store, "hookproj", track).await,
            "{}",
            cwd.display()
        );
    }

    // A directory no registered one holds records nothing, and does not read
    // a project from its name: `unregistered` and `trees` name no project.
    brief(&store, "hookproj", "hook-j", "spawn: hook-j spawn\n").await;
    for (i, cwd) in [
        (13, r.join("unregistered")),
        (14, r.join("trees")),
        (15, PathBuf::from("/")),
        (16, PathBuf::from("hookproj")),
    ] {
        stop(
            subagent(r, &n(i), "hook-j spawn", GOOD, &cwd),
            &registry,
            &url,
        )
        .await;
    }
    assert!(!recorded(&store, "hookproj", "hook-j").await);
    // With no project, no scope: the track is not found in any other either.
    assert!(!recorded(&store, "otherproj", "hook-j").await);
}

/// A registry with the one project `name`, checked out at `<root>/<name>`.
fn one_project(root: &Path, name: &str) -> (Registry, PathBuf) {
    let (main, _) = checkout_and_worktree(root, name);
    let file = root.join(format!("{name}.json"));
    std::fs::write(
        &file,
        json!({"projects": {main.to_str().unwrap(): {"mcpServers": {"vybelog": {
            "url": format!("http://127.0.0.1:8377/mcp/{name}")}}}}})
        .to_string(),
    )
    .unwrap();
    (Registry::new(file), main)
}

#[tokio::test]
async fn the_whole_description_is_matched_not_its_fold() {
    let store = common::store().await;
    let url = format!("{}/vybelog_test_route_hook", common::base_url());
    let root = tempfile::tempdir().expect("a directory");
    let (registry, main) = one_project(root.path(), "descproj");
    let r = root.path();

    // Two descriptions alike in their first 60 folded characters.
    let long = "read the whole report and then write down every finding with its file and line";
    brief(
        &store,
        "descproj",
        "desc-a",
        &format!("spawn: {long} for module one\n"),
    )
    .await;
    brief(
        &store,
        "descproj",
        "desc-b",
        &format!("spawn: {long} for module two\n"),
    )
    .await;
    brief(&store, "descproj", "desc-c", "spawn: `Desc  C: Build`\n").await;
    brief(&store, "descproj", "desc-d", "spawn: desc-d: build\n").await;

    // The whole description tells them apart.
    stop(
        subagent(r, "cd01", &format!("{long} for module two"), GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(recorded(&store, "descproj", "desc-b").await);
    assert!(!recorded(&store, "descproj", "desc-a").await);

    // Whitespace runs and case do not matter.
    stop(
        subagent(r, "cd02", "  desc   c:\tBUILD ", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(recorded(&store, "descproj", "desc-c").await);

    // Punctuation does: the fold that used to match them is gone.
    stop(
        subagent(r, "cd03", "desc d build", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(!recorded(&store, "descproj", "desc-d").await);
    stop(
        subagent(r, "cd04", "desc-d: build and more", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(!recorded(&store, "descproj", "desc-d").await);
}

#[tokio::test]
async fn a_graph_that_is_down_fails_at_once() {
    let root = tempfile::tempdir().expect("a directory");
    let (registry, main) = one_project(root.path(), "downproj");
    // A port nothing listens on: bound, then let go.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let url = format!("mysql://root@127.0.0.1:{port}/vybelog");
    let started = std::time::Instant::now();
    stop(
        subagent(root.path(), "dn01", "down spawn", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    let took = started.elapsed();
    eprintln!("hook with the graph down: {took:?}");
    assert!(
        took < std::time::Duration::from_secs(2),
        "waited {took:?} on a refused connection"
    );
}

#[tokio::test]
async fn a_spawn_is_found_among_more_than_sixty_open_tracks() {
    use vybelog_graph::routing::{track_of_description, track_of_spawn};
    let store = common::store().await;
    for i in 0..75 {
        brief(
            &store,
            "manyproj",
            &format!("many-{i:02}"),
            &format!("spawn: Many Spawn {i:02}\n"),
        )
        .await;
    }
    let scope = Scope::project("manyproj");
    let started = std::time::Instant::now();
    let found = track_of_description(&store, &scope, "many spawn 74")
        .await
        .expect("a read");
    eprintln!(
        "track_of_description among 75 open tracks: {:?}",
        started.elapsed()
    );
    assert_eq!(found.map(|t| t.to_string()).as_deref(), Some("many-74"));
    // The signature a role-matching caller uses finds it too, by the fold.
    let found = track_of_spawn(&store, &scope, "many-spawn-70")
        .await
        .expect("a read");
    assert_eq!(found.map(|t| t.to_string()).as_deref(), Some("many-70"));
    // And a spawn nobody names is none.
    assert!(
        track_of_description(&store, &scope, "many spawn 99")
            .await
            .expect("a read")
            .is_none()
    );
}

#[tokio::test]
async fn a_hook_that_finds_its_rules_lock_held_gives_up_inside_its_deadline() {
    use vybelog_graph::routing::outcomes::lock_name;
    let store = common::store().await;
    let url = format!("{}/vybelog_test_route_hook", common::base_url());
    let root = tempfile::tempdir().expect("a directory");
    let (registry, main) = one_project(root.path(), "contproj");
    brief(&store, "contproj", "cont-a", "spawn: cont a\n").await;
    brief(&store, "contproj", "cont-b", "spawn: cont b\n").await;
    // The first stop is uncontended: it records, and shows which rule it was.
    stop(
        subagent(root.path(), "co01", "cont a", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    assert!(recorded(&store, "contproj", "cont-a").await);
    let (text,): (String,) = sqlx::query_as(
        "SELECT c.`text` FROM `claim` c \
           JOIN `edge` e ON e.src_id = c.id AND e.etype = 'produced-by' \
           JOIN `run` r ON r.id = e.dst_id \
          WHERE r.project = 'contproj' AND r.mark = 'outcome' AND c.`text` LIKE 'rule %' LIMIT 1",
    )
    .fetch_one(store.pool())
    .await
    .expect("the rule's claim");
    let rule = text
        .strip_prefix("rule ")
        .and_then(|t| t.split(':').next())
        .expect("a rule id")
        .to_string();

    // A peer holds the rule's lock; the second stop gives up inside its two
    // seconds and writes nothing.
    let mut peer = store.pool().acquire().await.expect("a connection");
    let got: (Option<i64>,) = sqlx::query_as("SELECT GET_LOCK(?, 0)")
        .bind(lock_name(Some("contproj"), &rule))
        .fetch_one(&mut *peer)
        .await
        .expect("held");
    assert_eq!(got.0, Some(1));
    let started = std::time::Instant::now();
    stop(
        subagent(root.path(), "co02", "cont b", GOOD, &main),
        &registry,
        &url,
    )
    .await;
    let took = started.elapsed();
    eprintln!("hook with the rule's lock held: {took:?}");
    assert!(
        took < std::time::Duration::from_millis(2600),
        "the hook took {took:?} against a held lock"
    );
    assert!(!recorded(&store, "contproj", "cont-b").await);
    drop(peer);
}

/// docs/08 §3.3: the opencode plugin's text for a child session names the open
/// track whose brief names the child's description as its spawn, and only that.
#[tokio::test]
async fn the_opencode_subagent_text_names_the_track_its_spawn_belongs_to() {
    let store = common::store().await;
    let url = format!("{}/vybelog_test_route_hook", common::base_url());
    brief(&store, "occtx", "oc-ctx", "spawn: audit the lock table\n").await;
    let text = |role: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_vybelog"))
            .args([
                "--dolt-url",
                &url,
                "hook",
                "subagent-context",
                "--harness",
                "opencode",
            ])
            .args(["--role", role, "--project", "occtx"])
            .output()
            .expect("run the hook");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let spawned = text("audit the lock table");
    assert!(spawned.contains("vybelog_recall"), "{spawned}");
    assert!(spawned.contains("track oc-ctx"), "{spawned}");
    let other = text("write the release notes");
    assert!(other.contains("vybelog_recall"), "{other}");
    assert!(!other.contains("oc-ctx"), "{other}");
}

/// docs/08 §3.4: opencode has no transcript to read. Its plugin ends a child
/// session with the step's summary in the JSON, names the project it
/// registered, and is the `<description>@<session>` the brief's spawn names.
#[tokio::test]
async fn an_opencode_session_end_records_its_step_from_the_summary_it_carries() {
    let store = common::store().await;
    let url = format!("{}/vybelog_test_route_hook", common::base_url());
    let root = tempfile::tempdir().expect("a directory");
    // The registry knows nothing of this project: the JSON names it.
    let (registry, _) = one_project(root.path(), "unregistered-elsewhere");
    let cwd = root.path().join("oc-checkout");
    std::fs::create_dir_all(&cwd).unwrap();
    brief(&store, "ocproj", "oc-step", "spawn: review the parser\n").await;

    let end = |description: &str, id: &str| {
        json!({"agent_id": id, "harness": "opencode", "cwd": cwd.to_str().unwrap(),
               "project": "ocproj", "description": description,
               "summary": {"model": "anthropic/claude-sonnet-5-5", "steps": 7,
                           "context_tokens": 41000, "wall_min": 3.5}})
    };
    stop(end("review the parser", "ses_oc5end"), &registry, &url).await;
    let t = TrackName::parse("oc-step").unwrap();
    let step = last_step(&store, &Scope::project("ocproj"), &t)
        .await
        .expect("a read")
        .expect("the step is recorded");
    assert_eq!(step.harness.as_deref(), Some("opencode"));
    assert_eq!(step.model.as_deref(), Some("sonnet"));
    assert_eq!(step.measures.get("steps"), Some(&7.0));
    assert_eq!(step.measures.get("context_tokens"), Some(&41000.0));

    // A description no brief names records nothing, and neither does a JSON
    // without a summary (it is not a Claude Code hook either: no transcript).
    brief(&store, "ocproj", "oc-other", "spawn: write the docs\n").await;
    stop(
        end("something else entirely", "ses_oc6end"),
        &registry,
        &url,
    )
    .await;
    let mut bare = end("write the docs", "ses_oc7end");
    bare.as_object_mut().unwrap().remove("summary");
    stop(bare, &registry, &url).await;
    assert!(!recorded(&store, "ocproj", "oc-other").await);
}
