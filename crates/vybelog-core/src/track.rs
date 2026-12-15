//! Track names, and matching an agent's role to one (docs/06 §2.2).
//!
//! A track is a named thread of work: `schema`, or `schema/sc5c1` for a step of
//! it. These are pure functions with no database, because the graph, the MCP
//! server and the hooks all use them and must agree.

use crate::error::VocabError;

/// A validated track name: lowercase letters, digits and `-`, in segments
/// separated by `/`, at most [`TrackName::MAX_LEN`] characters, and not `main`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackName(String);

impl TrackName {
    /// Longest track name, in characters; the width of `run.track`.
    pub const MAX_LEN: usize = 96;

    /// Validate `raw`.
    pub fn parse(raw: &str) -> Result<Self, VocabError> {
        let bad = |why: &str| VocabError::BadTrackName {
            name: raw.to_string(),
            why: why.to_string(),
        };
        if raw.is_empty() {
            return Err(bad("it is empty"));
        }
        if raw.len() > Self::MAX_LEN {
            return Err(bad("it is longer than 96 characters"));
        }
        if raw == "main" {
            return Err(bad("`main` is the graph's branch, not a track"));
        }
        for segment in raw.split('/') {
            if segment.is_empty() {
                return Err(bad("a segment between `/` is empty"));
            }
            if !segment
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(bad("only lowercase letters, digits and `-` are allowed"));
            }
        }
        Ok(Self(raw.to_string()))
    }

    /// The name as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The track this is a step of: `schema` for `schema/sc5c1`.
    pub fn parent(&self) -> Option<TrackName> {
        self.0.rfind('/').map(|at| Self(self.0[..at].to_string()))
    }

    /// The compact key: lowercase letters and digits only.
    pub fn key(&self) -> String {
        compact(&self.0)
    }
}

impl std::fmt::Display for TrackName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn compact(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The compact key of a free-text role, and the offsets in it where a word of
/// the role ends. Words are runs of letters and digits.
fn role_key(role: &str) -> (String, Vec<usize>) {
    let mut key = String::new();
    let mut ends = Vec::new();
    for word in role.split(|c: char| !c.is_ascii_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        key.push_str(&word.to_ascii_lowercase());
        ends.push(key.len());
    }
    (key, ends)
}

/// Whether `role` (the description an agent was spawned with) belongs to
/// `track`: the track's compact key is a prefix of the role's compact key that
/// ends where one of the role's words ends.
pub fn role_matches(track: &TrackName, role: &str) -> bool {
    let tk = track.key();
    if tk.is_empty() {
        return false;
    }
    let (rk, ends) = role_key(role);
    rk.starts_with(&tk) && ends.contains(&tk.len())
}

/// Of the `open` tracks, the one `role` matches; the longest key wins, and the
/// first of equals.
pub fn best_match<'a>(open: &'a [TrackName], role: &str) -> Option<&'a TrackName> {
    let mut best: Option<(&TrackName, usize)> = None;
    for t in open {
        if role_matches(t, role) {
            let len = t.key().len();
            if best.is_none_or(|(_, l)| len > l) {
                best = Some((t, len));
            }
        }
    }
    best.map(|(t, _)| t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> TrackName {
        TrackName::parse(s).unwrap()
    }

    #[test]
    fn names_are_validated() {
        for ok in ["schema", "schema/sc5c1", "w6-3", "a/b/c", "7"] {
            assert!(TrackName::parse(ok).is_ok(), "{ok}");
        }
        for bad in ["", "main", "Schema", "a b", "/a", "a/", "a//b", "a_b", "é"] {
            assert!(TrackName::parse(bad).is_err(), "{bad:?}");
        }
        assert!(TrackName::parse(&"a".repeat(96)).is_ok());
        assert!(TrackName::parse(&"a".repeat(97)).is_err());
        assert!(TrackName::parse("main/x").is_ok());
    }

    #[test]
    fn parent_and_key() {
        assert_eq!(t("schema/sc5c-1").parent(), Some(t("schema")));
        assert_eq!(t("schema").parent(), None);
        assert_eq!(t("schema/sc5c-1").key(), "schemasc5c1");
    }

    #[test]
    fn the_table_of_section_2_2() {
        assert!(role_matches(
            &t("schema-sc5c-1"),
            "schema-sc5c1-erasure-keys"
        ));
        assert!(!role_matches(&t("schema-sc5c1"), "schema-sc5c1b-remove"));
        assert!(!role_matches(&t("w6-3"), "w6-3a-run"));

        let open = [t("schema"), t("schema-sc5c1")];
        assert_eq!(
            best_match(&open, "schema-sc5c1-erasure-keys"),
            Some(&open[1])
        );
        assert_eq!(best_match(&open, "schema-other"), Some(&open[0]));
        assert_eq!(best_match(&open, "payments"), None);
    }

    #[test]
    fn matching_ignores_case_and_spacing() {
        assert!(role_matches(&t("w6-3"), "W6 3 run the thing"));
        assert!(role_matches(&t("schema/sc5c1"), "Schema SC5c1 erasure"));
        assert!(role_matches(&t("schema"), "schema"));
        assert!(!role_matches(&t("schema"), "schemas"));
        assert!(!role_matches(&t("schema"), ""));
    }

    #[test]
    fn a_tie_goes_to_the_first() {
        let open = [t("a-b"), t("a/b")];
        assert_eq!(best_match(&open, "a b c"), Some(&open[0]));
    }
}
