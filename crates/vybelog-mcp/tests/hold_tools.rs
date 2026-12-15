//! The `hold` tool end to end (docs/06 §5): a real client, the real router served
//! with connect info, and holder processes that are this package's own binary
//! re-executed. The lock directory is private to each test.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use serde_json::json;
use vybelog_graph::machine::Tier0;
use vybelog_lock::LockManager;
use vybelog_mcp::GraphServer;

/// Serve with connect info, as `main` does, so the harness is found.
async fn serve_with_peers(server: GraphServer, store: vybelog_graph::GraphStore) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = vybelog_mcp::router(store, server, StreamableHttpServerConfig::default());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn two_agents_are_serialised_through_the_tool_and_holders_are_listed() {
    // The holder is this package's own binary, re-executed with `__hold`.
    // SAFETY: set before any thread of this test reads the environment.
    unsafe { std::env::set_var("VYBELOG_HOLDER_EXE", env!("CARGO_BIN_EXE_vybelog-mcp")) };
    let dir = tempfile::tempdir().expect("tempdir");
    let locks = dir.path().join("locks");
    std::fs::create_dir_all(&locks).expect("locks");
    std::fs::write(
        locks.join("resources.toml"),
        "[memory]\ncapacity = 48\nunit = \"GB\"\n",
    )
    .expect("resources");
    let tier0 = Tier0::with_dirs(
        LockManager::with_dir(&locks).expect("lock dir"),
        vybelog_running::Registry::with_dir(dir.path().join("running")),
    );
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests").with_tier0(Arc::new(tier0));
    let base = serve_with_peers(server, store).await;
    let a = common::client(&format!("{base}/mcp/holds")).await;
    let b = common::client(&format!("{base}/mcp/holds")).await;

    let ask = |agent: &str, weight: u32, wait_s: u64| {
        json!({"action": "acquire", "name": "memory", "weight": weight, "wait_s": wait_s,
               "purpose": "W6 VM exit", "agent": agent})
    };

    let (out, failed) = common::call(&a, "hold", ask("alpha@a1", 26, 3)).await;
    assert!(!failed, "{out}");
    assert!(
        out.starts_with("held memory 26 of 48 GB, released when you end"),
        "{out}"
    );

    // The second agent asks for more than is left: it waits, and is told who holds.
    let (out, failed) = common::call(&b, "hold", ask("beta@b1", 26, 1)).await;
    assert!(!failed, "{out}");
    assert!(out.starts_with("waiting: memory 26 of 48 GB"), "{out}");
    assert!(
        out.contains("alpha@a1") && out.contains("W6 VM exit"),
        "{out}"
    );
    assert!(out.ends_with("call again to keep your place"), "{out}");

    let (out, _) = common::call(&a, "hold", json!({"action": "list", "name": "memory"})).await;
    assert!(
        out.starts_with("memory: 26 of 48 GB held, 22 free"),
        "{out}"
    );
    assert!(out.contains("waiting") && out.contains("beta@b1"), "{out}");

    // A releases only its own; B, calling again, is granted.
    let (out, _) = common::call(
        &b,
        "hold",
        json!({"action": "release", "name": "build", "agent": "beta@b1"}),
    )
    .await;
    assert_eq!(out, "you hold nothing named build");
    let (out, _) = common::call(
        &b,
        "hold",
        json!({"action": "release", "agent": "gamma@g1"}),
    )
    .await;
    assert_eq!(
        out, "you hold nothing",
        "another agent's release cannot touch A's"
    );
    let (out, _) = common::call(
        &a,
        "hold",
        json!({"action": "release", "agent": "alpha@a1"}),
    )
    .await;
    assert_eq!(out, "released memory 26 of 48 GB");
    let started = Instant::now();
    let (out, failed) = common::call(&b, "hold", ask("beta@b1", 26, 5)).await;
    assert!(
        !failed && out.starts_with("held memory 26 of 48 GB"),
        "{out}"
    );
    // Granted within the 5 s it asked to wait; the time is reported only.
    println!("granted after {:?}", started.elapsed());

    // wait_s 0 refuses at once and keeps nothing.
    let (out, _) = common::call(&a, "hold", ask("alpha@a1", 26, 0)).await;
    assert!(out.starts_with("not granted: memory 26 of 48 GB"), "{out}");
    assert!(out.contains("pass wait_s"), "{out}");
    let (out, failed) = common::call(&a, "hold", ask("alpha@a1", 60, 0)).await;
    assert!(failed && out.contains("capacity 48"), "{out}");

    let (out, _) = common::call(&b, "hold", json!({"action": "release", "agent": "beta@b1"})).await;
    assert_eq!(out, "released memory 26 of 48 GB");
    let (out, _) = common::call(&a, "hold", json!({"action": "list"})).await;
    assert_eq!(out, "nothing is held, and no process is recorded");
}

#[tokio::test]
async fn the_harness_is_found_from_the_connection() {
    unsafe { std::env::set_var("VYBELOG_HOLDER_EXE", env!("CARGO_BIN_EXE_vybelog-mcp")) };
    let dir = tempfile::tempdir().expect("tempdir");
    let tier0 = Tier0::with_dirs(
        LockManager::with_dir(dir.path().join("locks")).expect("lock dir"),
        vybelog_running::Registry::with_dir(dir.path().join("running")),
    );
    let locks = tier0.locks.clone();
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests").with_tier0(Arc::new(tier0));
    let base = serve_with_peers(server, store).await;
    let c = common::client(&format!("{base}/mcp/harness")).await;
    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "build", "agent": "alpha@a1", "wait_s": 3}),
    )
    .await;
    assert!(
        !failed && out.starts_with("held build, released when you end"),
        "{out}"
    );
    let rows = vybelog_lock::hold::rows(locks.dir());
    assert_eq!(rows.len(), 1);
    // The client is this very process, and the record says the holding is bound to it.
    let me = i32::try_from(std::process::id()).expect("pid");
    assert_eq!(rows[0].record.harness.as_ref().map(|h| h.pid), Some(me));
    common::call(
        &c,
        "hold",
        json!({"action": "release", "agent": "alpha@a1"}),
    )
    .await;

    // Two callers that name no one are one name on one harness: the second
    // would be handed the first's holding. So an unnamed acquire takes nothing.
    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "build", "wait_s": 1}),
    )
    .await;
    assert!(failed && out.contains("names no agent"), "{out}");
    assert!(vybelog_lock::hold::rows(locks.dir()).is_empty());
}

/// A server over a private tier-0 pair; its base URL.
async fn tier0_server(dir: &std::path::Path) -> (Tier0, String) {
    let tier0 = Tier0::with_dirs(
        LockManager::with_dir(dir.join("locks")).expect("lock dir"),
        vybelog_running::Registry::with_dir(dir.join("running")),
    );
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests").with_tier0(Arc::new(tier0.clone()));
    let base = serve_with_peers(server, store.clone()).await;
    (tier0, base)
}

/// `hold` stored the `track` argument as typed. The parsed name is what is kept,
/// and a text that is not a track name is refused.
#[tokio::test]
async fn a_hold_stores_the_parsed_track_and_refuses_a_malformed_one() {
    unsafe { std::env::set_var("VYBELOG_HOLDER_EXE", env!("CARGO_BIN_EXE_vybelog-mcp")) };
    let dir = tempfile::tempdir().expect("tempdir");
    let (tier0, base) = tier0_server(dir.path()).await;
    let c = common::client(&format!("{base}/mcp/holds")).await;

    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "build", "agent": "alpha@a1", "wait_s": 3,
               "track": "  schema/sc5c1  "}),
    )
    .await;
    assert!(!failed, "{out}");
    let rows = vybelog_lock::hold::rows(tier0.locks.dir());
    assert_eq!(rows[0].record.track.as_deref(), Some("schema/sc5c1"));
    common::call(
        &c,
        "hold",
        json!({"action": "release", "agent": "alpha@a1"}),
    )
    .await;

    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "build", "agent": "alpha@a1", "track": "Not A Track"}),
    )
    .await;
    assert!(failed && out.contains("track"), "{out}");
    assert!(vybelog_lock::hold::rows(tier0.locks.dir()).is_empty());
}

/// `list` said how many entries it withheld but not which.
#[tokio::test]
async fn list_names_the_ids_it_withholds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (tier0, base) = tier0_server(dir.path()).await;
    let c = common::client(&format!("{base}/mcp/holds")).await;
    let mut ids = Vec::new();
    for i in 0..40 {
        let e = tier0
            .running
            .add(vybelog_running::NewEntry {
                identity: None,
                purpose: format!("held scratch directory {i}"),
                stop: format!("rmdir /tmp/scratch-{i}"),
                ..Default::default()
            })
            .expect("add");
        ids.push(e.id);
    }
    let (out, failed) = common::call(&c, "hold", json!({"action": "list"})).await;
    assert!(!failed, "{out}");
    let last = out.lines().last().expect("a line");
    assert!(last.starts_with("+16 more withheld: prc-"), "{last}");
    // Bounded: ten ids, and the count of the rest.
    assert_eq!(last.matches("prc-").count(), 10, "{last}");
    assert!(last.ends_with("and 6 more"), "{last}");
    let shown: Vec<&str> = out.lines().filter(|l| l.contains("prc-")).collect();
    assert_eq!(shown.len(), 24 + 1);
    // Every id named is a real one that was not shown.
    for id in last.split_whitespace().filter(|w| w.starts_with("prc-")) {
        assert!(ids.iter().any(|i| i == id), "{id}");
        assert!(!out.lines().take(24).any(|l| l.contains(id)), "{id} shown");
    }
}

/// `register` over MCP: a process of the caller's harness is recorded with that
/// harness; one that does not descend from it (started detached, or another
/// session's) is refused.
#[tokio::test]
async fn register_requires_the_callers_harness_and_stores_it() {
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().expect("tempdir");
    let (tier0, base) = tier0_server(dir.path()).await;
    let c = common::client(&format!("{base}/mcp/holds")).await;
    let me = i32::try_from(std::process::id()).expect("pid");

    // A child of this process, which is the harness the server finds.
    let mut mine = Command::new("sleep").arg("307").spawn().expect("sleep");
    // A process detached from it: its parent is gone.
    let out = Command::new("sh")
        .args(["-c", "sleep 308 >/dev/null 2>&1 & echo $!"])
        .stdout(Stdio::piped())
        .output()
        .expect("sh");
    let detached: i32 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("pid");
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !(vybelog_running::procs::cmdline(mine.id() as i32).is_some_and(|c| c.contains("307"))
        && vybelog_running::procs::cmdline(detached).is_some_and(|c| c.contains("308")))
    {
        assert!(std::time::Instant::now() < until, "sleepers never showed");
        std::thread::sleep(Duration::from_millis(5));
    }

    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "register", "agent": "worker@w1", "pid": detached,
               "command": "sleep 308", "purpose": "someone else's"}),
    )
    .await;
    assert!(failed && out.contains("does not descend"), "{out}");
    assert!(tier0.running.list().is_empty());

    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "register", "agent": "worker@w1", "pid": mine.id(),
               "command": "sleep 307", "purpose": "my dev server"}),
    )
    .await;
    assert!(!failed, "{out}");
    let entries = tier0.running.list();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].harness.as_ref().map(|h| h.pid), Some(me));

    let _ = mine.kill();
    let _ = mine.wait();
    let _ = Command::new("kill").arg(detached.to_string()).status();
}

/// While an agent holds `heavy` through the tool, every call it makes starts with a line
/// saying so and asking it to release the lock when its step ends; another agent's calls
/// do not. Past the minutes it expected the line says OVERDUE, and once its processes have
/// used little CPU for minutes while another waits, IDLE (dec-b3f49d2c0350).
#[tokio::test]
async fn a_heavy_holders_every_call_starts_with_a_reminder() {
    unsafe { std::env::set_var("VYBELOG_HOLDER_EXE", env!("CARGO_BIN_EXE_vybelog-mcp")) };
    let dir = tempfile::tempdir().expect("tempdir");
    let (tier0, base) = tier0_server(dir.path()).await;
    let c = common::client(&format!("{base}/mcp/holds")).await;
    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "heavy", "agent": "alpha@a1", "wait_s": 5,
               "expect_min": 10, "purpose": "the release build"}),
    )
    .await;
    assert!(!failed && out.contains("held heavy"), "{out}");
    assert!(
        out.contains("Release it when this step ends")
            && out.contains("`vybelog lock run --lock heavy -- <command>`"),
        "{out}"
    );
    let rows = vybelog_lock::hold::rows(tier0.locks.dir());
    let rec = rows[0].record.clone();
    assert_eq!(rec.expect_min, Some(10));

    let (out, _) = common::call(
        &c,
        "recall",
        json!({"query": "believe", "subject": "nothing of the kind", "caller": "alpha@a1"}),
    )
    .await;
    let first = out.lines().next().unwrap_or("");
    assert!(
        first.starts_with("HOLDING heavy")
            && first.contains("the release build")
            && first.contains("hold(action=\"release\", name=\"heavy\")"),
        "{out}"
    );
    let (out, _) = common::call(&c, "hold", json!({"action": "list", "agent": "beta@b1"})).await;
    assert!(
        !out.contains("HOLDING"),
        "another agent was reminded: {out}"
    );

    // Past the ten minutes it expected.
    let path = std::fs::read_dir(tier0.locks.dir())
        .expect("dir")
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.to_string_lossy()
                .ends_with(&format!(".owner.{}", rec.holder))
        })
        .expect("record");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    json["granted_at"] = (chrono::Utc::now() - chrono::Duration::minutes(12))
        .to_rfc3339()
        .into();
    std::fs::write(&path, serde_json::to_vec(&json).expect("json")).expect("age");
    let (out, _) = common::call(&c, "hold", json!({"action": "list", "agent": "alpha@a1"})).await;
    assert!(
        out.starts_with("OVERDUE HOLD: you have held heavy 12m, past the 10m you expected"),
        "{out}"
    );

    // Idle for six minutes, and beta waits: the sharpest line.
    let live = tier0.locks.dir().join(format!("heavy.live.{}", rec.holder));
    let then = chrono::Utc::now() - chrono::Duration::minutes(6);
    std::fs::write(&live, format!("busy_at {}\n", then.to_rfc3339())).expect("idle");
    let (out, _) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "heavy", "agent": "beta@b1", "wait_s": 1}),
    )
    .await;
    assert!(
        out.contains("waiting: heavy") && out.contains("IDLE"),
        "{out}"
    );
    let (out, _) = common::call(&c, "hold", json!({"action": "list", "agent": "alpha@a1"})).await;
    assert!(
        out.starts_with(
            "IDLE HOLD: you hold heavy and your processes have used little CPU for 6m while 1 wait"
        ),
        "{out}"
    );
    for agent in ["alpha@a1", "beta@b1"] {
        common::call(&c, "hold", json!({"action": "release", "agent": agent})).await;
    }
}
