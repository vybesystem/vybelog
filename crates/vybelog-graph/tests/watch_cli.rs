//! `vybelog watch`, the binary, as a coordinator's Monitor runs it.
//!
//! It must print one line per node within an interval of its writing, flushed
//! as it goes, and keep going through the database going away: a write made
//! during the outage is printed once the database is back.
//!
//! The binary reaches Dolt through a proxy this test can stop and restart,
//! which is how "briefly unreachable" is staged without touching the server.
//! One test in this binary: a watch sees every write to the database.

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::task::JoinHandle;
use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Agent, Question, Run};
use vybelog_graph::GraphStore;

/// A TCP proxy to Dolt that can be taken down, connections and all.
struct Proxy {
    accept: JoinHandle<()>,
    conns: std::sync::Arc<std::sync::Mutex<Vec<JoinHandle<()>>>>,
}

impl Proxy {
    async fn start(listen: SocketAddr, upstream: SocketAddr) -> Proxy {
        let listener = TcpListener::bind(listen).await.expect("bind the proxy");
        let conns = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = conns.clone();
        let accept = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let conn = tokio::spawn(async move {
                    if let Ok(mut server) = TcpStream::connect(upstream).await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                    }
                });
                held.lock().unwrap().push(conn);
            }
        });
        Proxy { accept, conns }
    }

    fn stop(self) {
        self.accept.abort();
        for conn in self.conns.lock().unwrap().drain(..) {
            conn.abort();
        }
    }
}

fn upstream() -> SocketAddr {
    let base = common::base_url();
    let host = base.rsplit('@').next().unwrap().trim_end_matches('/');
    host.parse()
        .expect("VYBELOG_TEST_MYSQL_URL names host:port")
}

/// A free loopback port, released for the proxy to take.
async fn free_port() -> SocketAddr {
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    probe.local_addr().unwrap()
}

async fn ask(store: &GraphStore, text: &str) -> NodeId {
    let id = store
        .put_question(&Question { text: text.into() })
        .await
        .unwrap();
    let agent = store
        .put_agent(&Agent {
            name: "scripted-agent".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: format!("2026-10-18T10:00:00.{:06}+00:00", text.len()),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: format!("watch-cli-{}", text.len()),
            project: Some("atlas".into()),
            track: None,
            mark: None,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn the_watch_prints_each_write_and_outlasts_an_outage() {
    let store = common::store().await;
    let listen = free_port().await;
    let proxy = Proxy::start(listen, upstream()).await;
    let url = format!(
        "mysql://root@{listen}/vybelog_test_{}",
        env!("CARGO_CRATE_NAME")
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["--dolt-url", &url, "watch", "--interval", "1"])
        .args(["--project", "atlas", "--kind", "question"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("run vybelog watch");
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err = BufReader::new(child.stderr.take().unwrap()).lines();

    // It says where it starts before it reports anything.
    let first = tokio::time::timeout(Duration::from_secs(20), err.next_line())
        .await
        .expect("no start line")
        .unwrap()
        .unwrap();
    assert!(first.starts_with("watch: from cursor "), "{first}");

    // One line per write, within an interval.
    let q1 = ask(&store, "watch cli test: is this printed?").await;
    let line = tokio::time::timeout(Duration::from_secs(20), out.next_line())
        .await
        .expect("not printed within an interval")
        .unwrap()
        .unwrap();
    assert!(
        line.starts_with(&format!("{q1} question by scripted-agent (atlas)")),
        "{line}"
    );

    // The database goes away; a write lands meanwhile; it comes back.
    proxy.stop();
    let q2 = ask(&store, "watch cli test: written while the watch was blind").await;
    let down = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let line = err.next_line().await.unwrap().unwrap();
            if line.contains("cannot be read") {
                return line;
            }
        }
    })
    .await
    .expect("the outage was not reported");
    assert!(
        down.starts_with("watch: the graph cannot be read"),
        "{down}"
    );
    let proxy = Proxy::start(listen, upstream()).await;

    let line = tokio::time::timeout(Duration::from_secs(60), out.next_line())
        .await
        .expect("the write made during the outage was never printed")
        .unwrap()
        .unwrap();
    assert!(line.starts_with(&format!("{q2} question")), "{line}");
    assert!(child.try_wait().unwrap().is_none(), "the watch exited");
    child.kill().await.unwrap();

    // `--once` prints what is there since a cursor and exits.
    let head = store.watch_head().await.unwrap();
    let q3 = ask(&store, "watch cli test: once").await;
    let once = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args([
            "--dolt-url",
            &url,
            "watch",
            "--once",
            "--since",
            &head.to_string(),
        ])
        .output()
        .await
        .unwrap();
    assert!(once.status.success(), "{once:?}");
    let printed = String::from_utf8(once.stdout).unwrap();
    assert_eq!(printed.lines().count(), 1, "{printed}");
    assert!(printed.starts_with(&q3.to_string()), "{printed}");
    proxy.stop();
}
