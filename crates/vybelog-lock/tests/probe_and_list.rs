//! The operator's view: what is going on right now, and who to go and ask.

use std::fs;

use vybelog_lock::{Acquire, LockManager, LockName, LockState};

#[test]
fn probing_a_name_nobody_has_ever_used_finds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    assert_eq!(locks.probe(&sim).unwrap(), None);
    assert!(!locks.is_held(&sim).unwrap());
    // Probing must not litter the directory with a lock file for every name asked
    // about, or `list` slowly fills with names that were only ever typos.
    assert!(!dir.path().join("sim.lock").exists());
}

#[test]
fn probing_does_not_disturb_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _guard = locks.acquire(&sim, Acquire::Refuse, "batch").unwrap();
    for _ in 0..20 {
        assert_eq!(locks.probe(&sim).unwrap().unwrap().state(), LockState::Held);
    }
    assert!(locks.is_held(&sim).unwrap());
}

#[test]
fn a_released_lock_probes_as_nothing_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    locks
        .acquire(&sim, Acquire::Refuse, "batch")
        .unwrap()
        .release()
        .unwrap();

    assert_eq!(
        locks.probe(&sim).unwrap(),
        None,
        "a released lock leaves no trace an operator has to interpret"
    );
}

#[test]
fn list_shows_what_is_held_and_what_is_merely_litter() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();

    let sim = LockName::new("sim").unwrap();
    let device = LockName::new("device:px4").unwrap();
    let gpu = LockName::new("gpu0").unwrap();

    let _sim = locks.acquire(&sim, Acquire::Refuse, "agent-alpha").unwrap();
    let _device = locks
        .acquire(&device, Acquire::Refuse, "agent-beta")
        .unwrap();
    // A lock that was used and released: its file remains, but it is free and must not
    // clutter the operator's view.
    locks
        .acquire(&gpu, Acquire::Refuse, "training")
        .unwrap()
        .release()
        .unwrap();
    // A holder that died hard, leaving only metadata behind.
    fs::write(dir.path().join("build.lock"), b"").unwrap();
    fs::write(
        dir.path().join("build.owner"),
        br#"{"v":1,"name":"build","pid":4194304,"start_time":1,"boot_id":null,
             "acquired_at":"2026-09-10T12:00:00Z","desc":"killed batch"}"#,
    )
    .unwrap();

    let listed = locks.list().unwrap();
    let names: Vec<&str> = listed.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        ["build", "device:px4", "sim"],
        "sorted, and gpu0 is free"
    );

    let build = &listed[0];
    assert_eq!(build.state(), LockState::StaleMetadata);
    assert!(build.is_stale());
    assert_eq!(build.holder_desc(), Some("killed batch"));

    assert_eq!(listed[1].state(), LockState::Held);
    assert_eq!(listed[2].state(), LockState::Held);
    assert_eq!(listed[2].holder_desc(), Some("agent-alpha"));
}

#[test]
fn list_ignores_files_it_did_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();
    let _guard = locks.acquire(&sim, Acquire::Refuse, "batch").unwrap();

    // An operator's notes, somebody else's lock file, and a scratch file from a write
    // that was interrupted. None of them are locks this crate knows about.
    fs::write(dir.path().join("README.txt"), b"hands off").unwrap();
    fs::write(dir.path().join("not a lock name.lock"), b"").unwrap();
    fs::write(dir.path().join("sim.owner.tmp.4194304"), b"{}").unwrap();
    fs::create_dir(dir.path().join("subdir.lock")).unwrap();

    let listed = locks.list().unwrap();
    assert_eq!(listed.len(), 1, "got {listed:?}");
    assert_eq!(listed[0].name.as_str(), "sim");
}

#[test]
fn the_lock_directory_is_created_and_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("deep/er/still");
    let locks = LockManager::with_dir(&nested).unwrap();
    assert_eq!(locks.dir(), nested);
    assert!(nested.is_dir());

    // Creating it twice is not an error: two agents starting at the same instant both
    // have to succeed.
    let again = LockManager::with_dir(&nested).unwrap();
    assert_eq!(again.dir(), nested);
}

#[test]
fn the_default_directory_is_the_users_state_directory() {
    // Per-user rather than one world-writable directory: a shared `/tmp/vybelog-locks`
    // belongs to whoever creates it first, needs world-writable lock files to work at
    // all, and cannot see another user's `/proc` entries under `hidepid=2`, which would
    // silently report every live holder as stale. Under the user's own state
    // directory rather than `/tmp`, so that the table edited there survives a reboot
    // (docs/08 §5.1).
    use std::ffi::OsStr;
    use std::path::PathBuf;
    let home = Some(OsStr::new("/home/u"));
    assert_eq!(
        LockManager::default_dir_from(Some(OsStr::new("/x/state")), home),
        PathBuf::from("/x/state/vybelog/locks")
    );
    for xdg in [
        None,
        Some(OsStr::new("")),
        Some(OsStr::new("relative/state")),
    ] {
        assert_eq!(
            LockManager::default_dir_from(xdg, home),
            PathBuf::from("/home/u/.local/state/vybelog/locks"),
            "{xdg:?}"
        );
    }
    // With no home at all, a per-uid directory in /tmp.
    let uid = format!("{}", rustix::process::getuid().as_raw());
    let fallback = LockManager::default_dir_from(None, None);
    assert!(fallback.starts_with("/tmp") && fallback.to_string_lossy().ends_with(&uid));
}

#[test]
fn the_owner_file_is_the_documented_json() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("device:px4").unwrap();

    let _guard = locks
        .acquire(&sim, Acquire::Refuse, "agent-alpha: aiding sweep")
        .unwrap();

    // An operator with `cat` and `jq` and no Rust must be able to answer "who holds
    // the sim?", the way `cat .batch.owner` used to answer it. That makes this file
    // an interface, so its shape is pinned here.
    let raw = fs::read_to_string(dir.path().join("device%3Apx4.owner")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&raw).unwrap();

    assert_eq!(json["v"], 1);
    assert_eq!(json["name"], "device:px4");
    assert_eq!(json["pid"], std::process::id());
    assert_eq!(json["desc"], "agent-alpha: aiding sweep");
    assert!(json["start_time"].as_u64().is_some_and(|t| t > 0));
    assert!(json["boot_id"].as_str().is_some());
    assert!(json["acquired_at"].as_str().is_some());

    // No leftover scratch file from the atomic write.
    let scratch: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp."))
        .collect();
    assert!(scratch.is_empty(), "left behind {scratch:?}");
}

#[test]
fn the_default_manager_opens_a_usable_directory() {
    // `LockManager::new()` is the constructor production code uses, so the hardening
    // it does to the default directory has to be exercised somewhere. This creates the
    // real per-user directory (and nothing inside it), which is harmless and idempotent.
    let locks = LockManager::new().expect("the default lock directory must be usable");

    match std::env::var_os(vybelog_lock::LOCK_DIR_ENV) {
        Some(dir) if !dir.is_empty() => {
            assert_eq!(
                locks.dir(),
                std::path::Path::new(&dir),
                "VYBELOG_LOCK_DIR wins"
            );
        }
        _ => {
            assert_eq!(locks.dir(), LockManager::default_dir());
            let meta = fs::symlink_metadata(locks.dir()).unwrap();
            assert!(
                meta.is_dir(),
                "never a symlink: it lives in a world-writable /tmp"
            );
            let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions());
            assert_eq!(
                mode & 0o077,
                0,
                "the default directory is private to its user"
            );
        }
    }
}
