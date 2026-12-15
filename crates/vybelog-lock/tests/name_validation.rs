//! Lock names reach the filesystem, so they are validated before they get there.

use vybelog_lock::{LockError, LockManager, LockName};

#[test]
fn accepts_the_names_the_fleet_actually_uses() {
    for name in [
        "sim",
        "gpu0",
        "device:px4",
        "build",
        "machine",
        "repo.example",
        "agent_alpha-1",
        "a",
        &"x".repeat(LockName::MAX_LEN),
    ] {
        LockName::new(name).unwrap_or_else(|e| panic!("`{name}` should be valid: {e}"));
    }
}

#[test]
fn rejects_anything_that_could_escape_the_lock_directory() {
    for bad in [
        "../escape",
        "a/b",
        "/absolute",
        "",
        ".",
        "..",
        "has space",
        "nul\0byte",
        "shell$injection",
        "star*",
        "tilde~",
        "percent%3A",
        "Ünicode",
        &"x".repeat(LockName::MAX_LEN + 1),
    ] {
        let Err(err) = LockName::new(bad) else {
            panic!("`{bad}` must be rejected before it ever becomes a filename");
        };
        assert!(
            matches!(err, LockError::InvalidName(_)),
            "`{bad}` gave {err}"
        );
        // The message has to say what is wrong; an agent operator sees it, not a stack.
        assert!(!err.to_string().is_empty());
    }
}

#[test]
fn percent_is_reserved_so_the_filename_encoding_stays_reversible() {
    // `:` is written as `%3A` on disk. If `%` were an allowed character, the file
    // `a%3Ab.lock` could have come from either `a:b` or `a%3Ab`, and `list` would have
    // to guess which lock it was looking at.
    assert!(LockName::new("a%3Ab").is_err());
    assert_eq!(
        LockName::new("a:b").unwrap().as_str(),
        "a:b",
        "the name itself is never mangled, only its filename"
    );
}

#[test]
fn undeclared_work_falls_back_to_the_machine_lock() {
    assert_eq!(
        LockName::declared_or_machine(None).unwrap(),
        LockName::machine()
    );
    assert_eq!(
        LockName::declared_or_machine(Some("sim")).unwrap().as_str(),
        "sim"
    );
    // An *invalid* declaration is an error, not a silent fallback: quietly turning a
    // typo into the machine lock would serialise the whole fleet and nothing in the
    // output would say why.
    assert!(LockName::declared_or_machine(Some("sim/x")).is_err());
}

#[test]
fn parses_and_round_trips_through_the_usual_conversions() {
    use std::str::FromStr;

    assert_eq!(LockName::from_str("gpu0").unwrap().as_str(), "gpu0");
    assert_eq!(LockName::try_from("gpu0").unwrap().as_str(), "gpu0");
    assert_eq!(
        LockName::try_from(String::from("device:px4"))
            .unwrap()
            .to_string(),
        "device:px4"
    );
    assert!(LockName::from_str("../nope").is_err());

    let json = serde_json::to_string(&LockName::new("device:px4").unwrap()).unwrap();
    assert_eq!(json, "\"device:px4\"");
    assert_eq!(
        serde_json::from_str::<LockName>(&json).unwrap().as_str(),
        "device:px4"
    );
    // Validation applies on the way in, too: a name from a config file or an MCP
    // request is no more trustworthy than one typed by hand.
    assert!(serde_json::from_str::<LockName>("\"../escape\"").is_err());
}

#[test]
fn a_valid_name_always_produces_a_usable_filename() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();

    for name in ["device:px4", "repo.example", "agent_alpha-1", "machine"] {
        let name = LockName::new(name).unwrap();
        let _guard = locks
            .acquire(&name, vybelog_lock::Acquire::Refuse, "smoke")
            .unwrap_or_else(|e| panic!("`{name}` should be lockable: {e}"));
    }
}
