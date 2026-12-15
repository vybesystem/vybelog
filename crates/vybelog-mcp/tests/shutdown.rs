//! `systemctl stop` sends SIGTERM, which the server
//! used to ignore until systemd killed it, cutting every call in flight. It
//! stops like SIGINT: no new connections, in-flight calls given a bounded
//! time well under the unit's `TimeoutStopSec=10`, then exit with success.
//!
//! These run the real binary, against a database of their own.

mod common;

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

/// The unit's `TimeoutStopSec`.
const TIMEOUT_STOP: Duration = Duration::from_secs(10);

struct Server {
    child: Child,
    port: u16,
    log: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Server {
    async fn start(db: &str) -> Server {
        // A free port: bind to 0, note it, let go.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        let child = Command::new(env!("CARGO_BIN_EXE_vybelog-mcp"))
            .args(["--bind", &format!("127.0.0.1:{port}"), "--migrate"])
            .args(["--dolt-url", &format!("{}/{db}", common::base_url())])
            .env("VYBELOG_REGISTRY", dir.path().join("none.json"))
            .env("VYBELOG_LOCK_DIR", dir.path().join("locks"))
            .env("VYBELOG_RUNNING_DIR", dir.path().join("running"))
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("the server starts");
        let mut server = Server {
            child,
            port,
            log,
            _dir: dir,
        };
        let began = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            if let Some(status) = server.child.try_wait().unwrap() {
                panic!("the server exited early ({status}):\n{}", server.logs());
            }
            assert!(began.elapsed() < Duration::from_secs(60), "never listened");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        server
    }

    fn logs(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn term(&self) {
        let status = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .expect("kill runs");
        assert!(status.success());
    }

    /// How long the process takes to exit, and how.
    async fn exits_within(&mut self, limit: Duration) -> (Duration, std::process::ExitStatus) {
        let began = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return (began.elapsed(), status);
            }
            assert!(
                began.elapsed() < limit,
                "still running {limit:?} after SIGTERM:\n{}",
                self.logs()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An idle server leaves at once, with success, not by being killed.
#[tokio::test]
async fn sigterm_stops_an_idle_server_at_once() {
    let mut server = Server::start("vybelog_test_mcp_shutdown_idle").await;
    server.term();
    let (took, status) = server.exits_within(Duration::from_secs(4)).await;
    assert!(status.success(), "{status}:\n{}", server.logs());
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(server.logs().contains("shutting down"), "{}", server.logs());
}

/// A call that does not end by itself (a wait for an answer) holds the drain
/// open; the server leaves when the grace period ends, under the unit's
/// timeout, still with success.
#[tokio::test]
async fn sigterm_gives_a_call_in_flight_a_bounded_time() {
    let mut server = Server::start("vybelog_test_mcp_shutdown_busy").await;
    let c = common::client(&format!("http://127.0.0.1:{}/mcp/shutdown", server.port)).await;
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "question", "text": "will anyone answer?", "agent": "asker@1"}),
    )
    .await;
    assert!(!failed, "{out}");
    let qst = common::id_in(&out, "qst");
    let waiting = tokio::spawn(async move {
        common::call(
            &c,
            "recall",
            json!({"query": "await_answer", "node_id": qst, "timeout_s": 55}),
        )
        .await
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!waiting.is_finished(), "the wait ended on its own");

    server.term();
    let (took, status) = server
        .exits_within(TIMEOUT_STOP - Duration::from_secs(1))
        .await;
    assert!(status.success(), "{status}:\n{}", server.logs());
    assert!(took < TIMEOUT_STOP - Duration::from_secs(1), "{took:?}");
    assert!(
        server.logs().contains("exiting"),
        "the cut was not logged:\n{}",
        server.logs()
    );
}

/// A `hold` that waits for a lock runs on a blocking thread for up to 45 s.
/// The runtime waits for its blocking threads when it is dropped, so a wait in
/// flight held the exit past the grace period, and past `TimeoutStopSec`, until
/// systemd killed the process.
#[tokio::test]
async fn sigterm_is_not_held_up_by_a_lock_wait_in_flight() {
    let mut server = Server::start("vybelog_test_mcp_shutdown_hold").await;
    let url = format!("http://127.0.0.1:{}/mcp/shutdown", server.port);
    let first = common::client(&url).await;
    let second = common::client(&url).await;
    let (out, failed) = common::call(
        &first,
        "hold",
        json!({"action": "acquire", "name": "shutdown-test", "agent": "first@1", "purpose": "holds it"}),
    )
    .await;
    assert!(!failed && out.starts_with("held shutdown-test"), "{out}");
    let waiting = tokio::spawn(async move {
        common::call(
            &second,
            "hold",
            json!({"action": "acquire", "name": "shutdown-test", "agent": "second@2", "wait_s": 40,
                   "purpose": "waits for it"}),
        )
        .await
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    if waiting.is_finished() {
        panic!("the wait ended on its own: {:?}", waiting.await);
    }

    server.term();
    let (took, status) = server
        .exits_within(TIMEOUT_STOP - Duration::from_secs(1))
        .await;
    assert!(status.success(), "{status}:\n{}", server.logs());
    assert!(took < TIMEOUT_STOP - Duration::from_secs(1), "{took:?}");
}
