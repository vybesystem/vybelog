//! Noticing a clock time written into a node's text.
//!
//! The server records when every node is written: its `Run` carries the start
//! time, and every read shows it. Agents wrote the time into the text anyway —
//! "window until 01:45", "started 05:49 UTC" — and several were hours out,
//! because a model has no clock and guesses one. A guessed time that reads as
//! a fact is worse than none. So `remember` says so when it sees one, and
//! shows the time the server is about to record instead.
//!
//! A warning, never a refusal: a time quoted from a log line is evidence, and
//! the writer is the one who can tell the difference.

/// The first time of day in `text`, as it was written: `01:45`, `at 5:49`,
/// `3 pm`, `11a.m.`.
///
/// Not a date (`2026-10-18`), a version (`v0.169.0`), a duration (`15 min`,
/// `2h`, `1:35 wall`), or a source location (`store.rs:120:5`, where the
/// digits follow a colon or a letter).
pub fn clock_time(text: &str) -> Option<&str> {
    colon_time(text).or_else(|| meridiem_time(text))
}

/// `H:MM` or `HH:MM`, with an hour that is an hour and minutes that are
/// minutes, standing on its own or after the `T` of an ISO 8601 timestamp.
///
/// An unpadded one-digit hour is also how a duration is written, minutes and
/// seconds: agents wrote `2:47 wall`, `in 1:35`, `76 passed (1:48)`, and were
/// warned about each. So `9:30` counts only when something marks it as a time
/// of day; `09:30` always does.
fn colon_time(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    for colon in memchr_all(b, b':') {
        let start = digits_before(b, colon);
        let hour_len = colon - start;
        if !(1..=2).contains(&hour_len) {
            continue;
        }
        let minutes = &b[colon + 1..];
        if minutes.len() < 2 || !minutes[0].is_ascii_digit() || !minutes[1].is_ascii_digit() {
            continue;
        }
        if minutes.get(2).is_some_and(u8::is_ascii_digit) {
            continue;
        }
        if start > 0 && !stands_alone(b, start) {
            continue;
        }
        let hour: u32 = text[start..colon].parse().ok()?;
        let minute: u32 = text[colon + 1..colon + 3].parse().ok()?;
        if hour > 23 || minute > 59 {
            continue;
        }
        let end = colon + 3;
        if hour_len == 1 && !marked_as_time(&text[..start], &text[end..]) {
            continue;
        }
        return Some(&text[start..end]);
    }
    None
}

/// The words before a bare `9:30` that make it a time of day.
const BEFORE_A_TIME: [&str; 11] = [
    "at", "until", "till", "by", "from", "since", "before", "after", "around", "about", "between",
];

/// Whether what surrounds an unpadded `H:MM` says it is a time of day: a
/// preposition before it (`at 9:30`, `until ~7:10`), or a zone or meridiem
/// after it (`9:30 UTC`, `5:49Z`, `6:45 CET`, `3:40 pm`, `8:15 local`).
fn marked_as_time(before: &str, after: &str) -> bool {
    let before = before.trim_end_matches([' ', '~']);
    // Byte-wise: a non-ASCII byte is not a letter, and the last byte of a
    // character is followed by a character boundary.
    let word = &before[before
        .bytes()
        .rposition(|c| !c.is_ascii_alphabetic())
        .map_or(0, |i| i + 1)..];
    if BEFORE_A_TIME.iter().any(|w| word.eq_ignore_ascii_case(w)) {
        return true;
    }
    if after.starts_with('Z') {
        return word_ends(after, 1);
    }
    let after = after.strip_prefix(' ').unwrap_or(after);
    let named = ["utc", "gmt", "local", "am", "pm", "a.m.", "p.m."]
        .iter()
        .any(|w| {
            after
                .as_bytes()
                .get(..w.len())
                .is_some_and(|a| a.eq_ignore_ascii_case(w.as_bytes()))
                && word_ends(after, w.len())
        });
    // A zone's abbreviation, in capitals as zones are written: `CET`, `CEST`.
    let caps = after.bytes().take_while(u8::is_ascii_uppercase).count();
    named
        || ((3..=5).contains(&caps) && after.as_bytes()[caps - 1] == b'T' && word_ends(after, caps))
}

/// Whether the word that runs to byte `i` of `s` ends there.
fn word_ends(s: &str, i: usize) -> bool {
    s.as_bytes()
        .get(i)
        .is_none_or(|c| !c.is_ascii_alphanumeric())
}

/// Whether the number starting at `start` (not the first byte) begins a
/// token: after a space or punctuation, or after the `T` that joins an
/// ISO 8601 date to its time. Not after a colon or a dot (`file.rs:12:34`,
/// `v1.12:30`), or glued to a word.
fn stands_alone(b: &[u8], start: usize) -> bool {
    match b[start - 1] {
        b'T' => start >= 2 && b[start - 2].is_ascii_digit(),
        b':' | b'.' => false,
        c => !c.is_ascii_alphanumeric(),
    }
}

/// `3 pm`, `3pm`, `11 a.m.`: an hour from 1 to 12 with a meridiem after it.
fn meridiem_time(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() || (i > 0 && !stands_alone_word(b[i - 1])) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let Ok(hour) = text[start..i].parse::<u32>() else {
            continue;
        };
        if !(1..=12).contains(&hour) || i - start > 2 {
            continue;
        }
        let after = if b.get(i) == Some(&b' ') { i + 1 } else { i };
        for meridiem in ["am", "pm", "a.m.", "p.m."] {
            let end = after + meridiem.len();
            let matches = b
                .get(after..end)
                .is_some_and(|w| w.eq_ignore_ascii_case(meridiem.as_bytes()));
            // `3 amps`, `5 pmol`: a word that merely starts like a meridiem.
            let word_ends = b.get(end).is_none_or(|c| !c.is_ascii_alphanumeric());
            if matches && word_ends {
                return Some(&text[start..end]);
            }
        }
    }
    None
}

/// Whether a number after `c` starts a word of its own.
fn stands_alone_word(c: u8) -> bool {
    !c.is_ascii_alphanumeric() && c != b'.' && c != b':'
}

/// How far back from `end` the run of ASCII digits ending there starts.
fn digits_before(b: &[u8], end: usize) -> usize {
    let mut start = end;
    while start > 0 && b[start - 1].is_ascii_digit() {
        start -= 1;
    }
    start
}

/// Every index of `needle` in `haystack`.
fn memchr_all(haystack: &[u8], needle: u8) -> impl Iterator<Item = usize> + '_ {
    haystack
        .iter()
        .enumerate()
        .filter(move |(_, c)| **c == needle)
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::clock_time;

    /// What agents actually wrote, and the ordinary ways of saying a time.
    #[test]
    fn a_time_of_day_is_noticed() {
        for (text, time) in [
            ("ANNOUNCE: the VM window is mine until 01:45", "01:45"),
            ("started 05:49 UTC, done by 7:10", "05:49"),
            ("merge at 3 pm after the suite", "3 pm"),
            ("merge at 3pm", "3pm"),
            ("back at 11 a.m. tomorrow", "11 a.m."),
            ("12:00-13:30 is the quiet hour", "12:00"),
            ("the run began 2026-10-18T05:49:12Z", "05:49"),
            ("(23:59)", "23:59"),
            ("done by 7:10", "7:10"),
            ("my window runs until ~9:05, then it is yours", "9:05"),
            ("RESUMED, about 8:15 local", "8:15"),
            ("the job runs daily at 2:30", "2:30"),
            ("the window opens 9:30 UTC", "9:30"),
            ("started 5:49Z", "5:49"),
            ("erasure at 6:45 CET on day 6", "6:45"),
            ("merge 3:40 pm", "3:40"),
        ] {
            assert_eq!(clock_time(text), Some(time), "{text}");
        }
    }

    /// Dates, versions, durations and source locations are not times of day,
    /// and the writer is not told they are.
    #[test]
    fn dates_versions_and_durations_are_not() {
        for text in [
            "decided 2026-10-18 after the review",
            "pinned to v0.169.0, then 1.12.3",
            "the suite takes 15 min, the VM boot 2h, a retry 90 s",
            "see crates/vybelog-graph/src/store.rs:120:5 and server.rs:45",
            "ratio 16:9 and 4:3",
            "a 24:00 boundary and 7:75 are not times",
            "3 amps on the bench, 5 pmol in the sample",
            "IPv6 ::1 and fe80::12:34ab",
            "",
        ] {
            assert_eq!(clock_time(text), None, "{text}");
        }
    }

    /// Minutes and seconds, as agents reported how long a run took; each of
    /// these drew the warning before an unpadded hour needed a marker.
    #[test]
    fn a_run_timed_in_minutes_and_seconds_is_not() {
        for text in [
            "build 8 s, stack and days 158 s, 2:47 wall.",
            "the consumers, four commits and annotated tags, in 1:35.",
            "driver 21 files, 143 passed (1:44); rider 13 files, 76 passed (1:48).",
            "check_platform passed, 1:39 each.",
            "check-sync.sh rust+dart 1:17; models lint",
            "86 passed, 0 failed (5:41 with the build)",
            "failing runs taking ~1:58 instead of ~0:32",
            "a 3:40 wait — then 2:05 more",
        ] {
            assert_eq!(clock_time(text), None, "{text}");
        }
    }
}
