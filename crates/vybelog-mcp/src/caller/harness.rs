//! The harness process at the other end of the connection (docs/06 §2.3 and §5.3).
//!
//! A locks held for an agent end when its harness ends, so the server has to
//! know which process that is. The connection is on loopback: the client's
//! socket is in `/proc/net/tcp` with the client's port as its local address,
//! and the process that owns it is the one whose `/proc/<pid>/fd` has a link to
//! that socket's inode.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::request::Parts;
use vybelog_lock::ProcIdentity;

/// The process on the other end of this request's loopback connection, where the
/// request carries its peer address (the server is served with connect info) and
/// the peer is on this machine. `None` otherwise: a hold is then bound to the
/// `SubagentStop` hook alone.
///
/// The lookup reads `/proc` (the socket table, and on a miss the descriptors of
/// every process), so it runs off the async executor.
pub async fn peer_process(parts: &Parts) -> Option<ProcIdentity> {
    let ConnectInfo(addr) = parts.extensions.get::<ConnectInfo<SocketAddr>>()?;
    let addr = *addr;
    tokio::task::spawn_blocking(move || find_peer(addr))
        .await
        .ok()
        .flatten()
}

/// How long a socket whose owner was not found is not looked for again. A scan
/// of every process's descriptors is the expensive part, and a client the server
/// cannot see (another user's, another network namespace's) is not found by
/// scanning again a moment later.
const MISS_TTL: Duration = Duration::from_secs(5);

/// The most sockets either cache remembers before it starts over.
const CACHE_MAX: usize = 256;

/// What is known about client sockets, keyed by the socket's inode: a client
/// port is reused by the next connection, an inode is not.
#[derive(Default)]
struct PeerCache {
    found: HashMap<u64, ProcIdentity>,
    missed: HashMap<u64, Instant>,
}

fn cache() -> &'static Mutex<PeerCache> {
    static CACHE: OnceLock<Mutex<PeerCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(PeerCache::default()))
}

/// The owner of socket `inode`: remembered while it lives, and a miss is
/// remembered for [`MISS_TTL`]. `scan` finds the owner and is not called under
/// the lock.
fn lookup(
    cache: &Mutex<PeerCache>,
    inode: u64,
    now: Instant,
    scan: impl FnOnce(u64) -> Option<ProcIdentity>,
) -> Option<ProcIdentity> {
    if let Ok(known) = cache.lock() {
        if let Some(id) = known.found.get(&inode)
            && id.is_live()
        {
            return Some(id.clone());
        }
        if known
            .missed
            .get(&inode)
            .is_some_and(|at| now.saturating_duration_since(*at) < MISS_TTL)
        {
            return None;
        }
    }
    let found = scan(inode);
    if let Ok(mut known) = cache.lock() {
        if known.found.len() > CACHE_MAX {
            known.found.clear();
        }
        if known.missed.len() > CACHE_MAX {
            known.missed.clear();
        }
        match &found {
            Some(id) => {
                known.missed.remove(&inode);
                known.found.insert(inode, id.clone());
            }
            None => {
                known.missed.insert(inode, now);
            }
        }
    }
    found
}

/// The live process that owns the client socket whose local address is `addr`.
/// Blocking: reads `/proc`.
pub fn find_peer(addr: SocketAddr) -> Option<ProcIdentity> {
    if !addr.ip().is_loopback() {
        return None;
    }
    let inode = socket_inode(addr)?;
    lookup(cache(), inode, Instant::now(), owner_of)
}

/// `/proc/net/tcp` writes an address as the native-endian words of its bytes.
fn hex_addr(addr: SocketAddr) -> (&'static str, String) {
    let port = addr.port();
    match addr.ip() {
        IpAddr::V4(v4) => (
            "/proc/net/tcp",
            format!("{:08X}:{port:04X}", u32::from_ne_bytes(v4.octets())),
        ),
        IpAddr::V6(v6) => {
            let words: String = v6
                .octets()
                .chunks(4)
                .map(|c| format!("{:08X}", u32::from_ne_bytes([c[0], c[1], c[2], c[3]])))
                .collect();
            ("/proc/net/tcp6", format!("{words}:{port:04X}"))
        }
    }
}

/// The inode of the client's socket: the one in the table with local address
/// `addr` whose other end is a socket this very process holds. A client's
/// ephemeral port is also the local port of the server's own connections out
/// (to the database, say), which differ in their remote address; only the
/// client's connection is answered by a socket of ours bound to the server's
/// address.
fn socket_inode(addr: SocketAddr) -> Option<u64> {
    let (file, wanted) = hex_addr(addr);
    let table = std::fs::read_to_string(file).ok()?;
    let own = std::cell::OnceCell::new();
    client_inode_in(&table, &wanted, |inode| {
        own.get_or_init(own_socket_inodes).contains(&inode)
    })
}

/// The inodes of the sockets this process holds open.
fn own_socket_inodes() -> HashSet<u64> {
    let Ok(fds) = std::fs::read_dir("/proc/self/fd") else {
        return HashSet::new();
    };
    fds.flatten()
        .filter_map(|fd| {
            let link = std::fs::read_link(fd.path()).ok()?;
            link.to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')?
                .parse()
                .ok()
        })
        .collect()
}

/// The lines of a `/proc/net/tcp` as (local address, remote address, inode).
fn rows(table: &str) -> Vec<(&str, &str, u64)> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            // sl local rem st tx:rx tr:when retrnsmt uid timeout inode
            let mut f = line.split_whitespace();
            let local = f.nth(1)?;
            let remote = f.next()?;
            let inode = f.nth(6)?.parse().ok()?;
            Some((local, remote, inode))
        })
        .collect()
}

/// The inode of the socket whose local address is `wanted` and whose peer (the
/// socket with the two addresses the other way round) is one `ours` accepts.
fn client_inode_in(table: &str, wanted: &str, ours: impl Fn(u64) -> bool) -> Option<u64> {
    let all = rows(table);
    all.iter()
        .filter(|(local, _, inode)| *local == wanted && *inode != 0)
        .find(|(_, remote, _)| {
            all.iter()
                .any(|(l, r, inode)| l == remote && *r == wanted && *inode != 0 && ours(*inode))
        })
        .map(|(_, _, inode)| *inode)
}

fn owner_of(inode: u64) -> Option<ProcIdentity> {
    let target = format!("socket:[{inode}]");
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        let holds = fds
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|l| l.to_str() == Some(&target)));
        if holds {
            return ProcIdentity::of(pid);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    fn row(local: &str, remote: &str, inode: u64) -> String {
        format!(
            "   0: {local} {remote} 01 00000000:00000000 00:00000000 00000000  1000        0 {inode} 1 0000000000000000 100 0 0 10 0\n"
        )
    }

    #[test]
    fn finds_the_inode_of_a_loopback_socket_in_the_table() {
        // Client 0100007F:C350 (50000) talks to the server at 0100007F:1F79.
        let table = format!(
            "{HEADER}{}{}",
            row("0100007F:C350", "0100007F:1F79", 987_654),
            row("0100007F:1F79", "0100007F:C350", 987_655)
        );
        let ours = |i: u64| i == 987_655;
        assert_eq!(
            client_inode_in(&table, "0100007F:C350", ours),
            Some(987_654)
        );
        assert_eq!(client_inode_in(&table, "0100007F:C351", ours), None);
        let (file, hex) = hex_addr("127.0.0.1:50000".parse().expect("addr"));
        assert_eq!((file, hex.as_str()), ("/proc/net/tcp", "0100007F:C350"));
    }

    /// The server's own connection to the database can have the client's port
    /// as its local port; it is not the client's socket, and the table's order
    /// must not decide which is taken.
    #[test]
    fn the_servers_own_connection_on_the_same_port_is_not_the_clients() {
        let theirs = row("0100007F:C350", "0100007F:0D3B", 111); // server -> database
        let db_end = row("0100007F:0D3B", "0100007F:C350", 112); // the database's end
        let client = row("0100007F:C350", "0100007F:1F79", 222); // client -> server
        let server_end = row("0100007F:1F79", "0100007F:C350", 223); // the server's end
        let ours = |i: u64| i == 111 || i == 223;
        for table in [
            format!("{HEADER}{theirs}{db_end}{client}{server_end}"),
            format!("{HEADER}{client}{server_end}{theirs}{db_end}"),
        ] {
            assert_eq!(
                client_inode_in(&table, "0100007F:C350", ours),
                Some(222),
                "{table}"
            );
        }
        // With only the server's connection out, there is no client to find.
        let table = format!("{HEADER}{theirs}{db_end}");
        assert_eq!(client_inode_in(&table, "0100007F:C350", ours), None);
    }

    #[test]
    fn a_miss_is_remembered_briefly_and_a_hit_by_inode() {
        let cache = Mutex::new(PeerCache::default());
        let t0 = Instant::now();
        let scans = std::cell::Cell::new(0);
        let none = |_: u64| {
            scans.set(scans.get() + 1);
            None
        };
        assert!(lookup(&cache, 7, t0, none).is_none());
        assert!(lookup(&cache, 7, t0 + Duration::from_secs(1), none).is_none());
        assert_eq!(scans.get(), 1, "a second look within the TTL scanned again");
        // Another socket is its own question.
        assert!(lookup(&cache, 8, t0, none).is_none());
        assert_eq!(scans.get(), 2);
        // After the TTL it is looked for again, and found this time.
        let me = ProcIdentity::of(i32::try_from(std::process::id()).expect("pid")).expect("self");
        let found = |_: u64| {
            scans.set(scans.get() + 1);
            Some(me.clone())
        };
        let later = t0 + MISS_TTL + Duration::from_millis(1);
        assert_eq!(lookup(&cache, 7, later, found).map(|i| i.pid), Some(me.pid));
        assert_eq!(scans.get(), 3);
        // And a live hit is not scanned for again.
        assert_eq!(lookup(&cache, 7, later, none).map(|i| i.pid), Some(me.pid));
        assert_eq!(scans.get(), 3);
    }

    #[test]
    fn finds_the_process_that_owns_a_client_socket() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let script = format!(
            "import socket,time,sys\ns=socket.create_connection(('127.0.0.1',{port}))\n\
             print(s.getsockname()[1],flush=True)\ntime.sleep(30)"
        );
        let Ok(mut child) = Command::new("python3")
            .args(["-c", &script])
            .stdout(Stdio::piped())
            .spawn()
        else {
            return; // no python here; the table parsing is covered above
        };
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("port");
        let client: u16 = line.trim().parse().expect("client port");
        // The server end must be accepted to be a socket this process holds.
        let (_accepted, _) = listener.accept().expect("accept");
        let found = find_peer(SocketAddr::from(([127, 0, 0, 1], client)));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(
            found.map(|f| f.pid),
            Some(i32::try_from(child.id()).expect("pid"))
        );
    }

    #[test]
    fn a_remote_peer_is_not_looked_for() {
        assert!(find_peer("10.0.0.1:5000".parse().expect("addr")).is_none());
    }
}
