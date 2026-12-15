//! Take a named lock and hold it, so exclusion can be watched in two terminals.
//!
//! ```text
//! # terminal 1 — hold the simulator for 60 seconds
//! cargo run -p vybelog-lock --example hold -- sim 60
//!
//! # terminal 2 — refuse immediately, and say who holds it
//! cargo run -p vybelog-lock --example hold -- sim 0
//!
//! # terminal 2 — or queue behind it, like the bench script did
//! cargo run -p vybelog-lock --example hold -- sim 30 --wait 120
//!
//! # terminal 2 — a different resource is not blocked at all
//! cargo run -p vybelog-lock --example hold -- gpu0 5
//! ```
//!
//! The two policies are the two that existed in the motivating repository, and
//! both were right in context: the batch harness refused immediately, because
//! two harnesses corrupt each other silently; the bench script waited, because
//! queueing behind a batch is the normal case.

use std::time::Duration;

use vybelog_lock::{Acquire, LockManager, LockName};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!(
            "usage: hold <name> <seconds> [--wait <timeout-seconds>]\n\
             \n\
             <name>     resource to lock, e.g. sim, gpu0, device:px4, build\n\
             <seconds>  how long to hold it; 0 acquires and releases at once\n\
             --wait N   queue for up to N seconds instead of refusing"
        );
        std::process::exit(2);
    }
    let name = LockName::new(&args[1])?;
    let hold_secs: u64 = args[2].parse().unwrap_or(0);
    let policy = match args.iter().position(|a| a == "--wait") {
        Some(i) => {
            let secs: u64 = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(60);
            Acquire::Wait {
                timeout: Duration::from_secs(secs),
            }
        }
        None => Acquire::Refuse,
    };

    let desc = format!("example hold, pid {}", std::process::id());
    println!("acquiring `{name}` ({policy:?})...");

    let guard = match LockManager::new()?.acquire(&name, policy, &desc) {
        Ok(g) => g,
        Err(e) => {
            // The refusal is supposed to tell you who to go and look at, and
            // whether that holder is actually still alive — the motivating
            // session's lock reported `<unknown>` and sent people hunting for a
            // process that had exited hours earlier.
            eprintln!("could not acquire `{name}`: {e}");
            std::process::exit(8);
        }
    };

    let waited = guard.waited_for();
    if waited > Duration::from_millis(1) {
        println!("acquired after waiting {:.1}s", waited.as_secs_f64());
    } else {
        println!("acquired immediately");
    }

    if hold_secs > 0 {
        println!("holding for {hold_secs}s — try another terminal now");
        std::thread::sleep(Duration::from_secs(hold_secs));
    }

    // Dropping the guard releases the lock and removes the owner file. Killing
    // this process instead is also safe: the kernel drops the flock, and the
    // stale owner file is detected rather than believed.
    drop(guard);
    println!("released `{name}`");
    Ok(())
}
