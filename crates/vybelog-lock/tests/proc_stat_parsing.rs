//! `/proc/<pid>/stat` parsing, and why it is not a whitespace split.
//!
//! Field 2 (`comm`) is the executable name in parentheses and it is not escaped. A
//! process is free to call itself `weird ) name`, so `split_whitespace().nth(21)`
//! silently returns the wrong field. Every field after `comm` is a number or a single
//! character, so the last `)` in the file is unambiguously where `comm` ends.

use vybelog_lock::proc_stat::{self, parse_stat};

/// A `stat` line whose `comm` contains both spaces and a closing parenthesis.
/// Field 22 (`starttime`) is `987654`.
const WEIRD: &str = "1234 (weird ) name) S 1 1234 1234 0 -1 4194560 \
                     0 0 0 0 0 0 0 0 20 0 1 0 987654 8404992 512 18446744073709551615";

/// The field index a naive parser would use: field 22 is at index 21, zero-based.
fn naive_start_time(line: &str) -> Option<u64> {
    line.split_ascii_whitespace().nth(21)?.parse().ok()
}

#[test]
fn comm_may_contain_spaces_and_a_closing_paren() {
    let stat = parse_stat(WEIRD).expect("well formed");
    assert_eq!(stat.pid, 1234);
    assert_eq!(stat.state, 'S');
    assert_eq!(stat.start_time, 987_654);
}

#[test]
fn the_naive_whitespace_split_really_does_get_it_wrong() {
    // If this ever stops disagreeing, the test above has stopped testing anything.
    assert_ne!(
        naive_start_time(WEIRD),
        Some(987_654),
        "the last-`)` rule is what makes the parser correct; prove it still matters"
    );
}

#[test]
fn comm_may_contain_an_opening_paren_too() {
    let line = "77 ((odd) R 1 77 77 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 42 0 0";
    let stat = parse_stat(line).expect("well formed");
    assert_eq!(stat.pid, 77);
    assert_eq!(stat.state, 'R');
    assert_eq!(stat.start_time, 42);
}

#[test]
fn a_simple_comm_agrees_with_the_naive_parser() {
    // Cross-check against an independent implementation on the easy case, so the
    // field *index* is pinned as well as the delimiter rule.
    let line = "1 (systemd) S 0 1 1 0 -1 4194560 58727 94981698 188 11425 2000 924 \
                4453130 691301 20 0 1 0 19 27688960 3815 18446744073709551615";
    assert_eq!(parse_stat(line).unwrap().start_time, 19);
    assert_eq!(naive_start_time(line), Some(19));
}

#[test]
fn a_real_process_parses_and_is_live() {
    let me = i32::try_from(std::process::id()).unwrap();
    let stat = proc_stat::read_stat(me).expect("/proc is mounted");
    assert_eq!(stat.pid, me);
    assert!(stat.start_time > 0);
    assert!(!stat.is_zombie());

    assert!(proc_stat::is_live(me, stat.start_time));
    assert!(
        !proc_stat::is_live(me, stat.start_time + 1),
        "a live pid with the wrong start time is somebody else"
    );
}

#[test]
fn a_pid_that_cannot_exist_is_not_live() {
    let pid_max: i32 = std::fs::read_to_string("/proc/sys/kernel/pid_max")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(proc_stat::read_stat(pid_max).is_none());
    assert!(!proc_stat::is_live(pid_max, 0));
    // Nonsense pids must not panic or read some other file.
    assert!(proc_stat::read_stat(0).is_none());
    assert!(proc_stat::read_stat(-1).is_none());
}

#[test]
fn truncated_and_malformed_lines_are_rejected_rather_than_misread() {
    assert!(parse_stat("").is_none());
    assert!(parse_stat("1234 (sh) S 1 2 3").is_none(), "too few fields");
    assert!(parse_stat("no parens here at all").is_none());
    assert!(parse_stat(") (backwards(").is_none());
    assert!(
        parse_stat("notapid (sh) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0").is_none(),
        "a non-numeric pid is not a stat line"
    );
}

#[test]
fn the_boot_id_is_readable() {
    let id = proc_stat::boot_id().expect("/proc/sys/kernel/random/boot_id exists on Linux");
    assert_eq!(id.len(), 36, "expected a UUID, got {id:?}");
}
