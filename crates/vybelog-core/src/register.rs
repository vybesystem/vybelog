//! Registers: the human ids a project gives some of its nodes (docs/07 §3).
//!
//! An owed item is a claim, with a content-hash id like every node, and the
//! register also names it `OW-<n>`: a sequence per project, never reused,
//! which people and commit trailers can type. The name is not the identity:
//! it lives in a table of its own (`register_id`), and the node keeps its hash.

use std::fmt;

use crate::node::NodeType;

/// A register: a prefix, and the node type its items are. The `CHECK` on
/// `register_id` is generated from [`Register::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Register {
    /// Owed work: what a step leaves that no running step will do.
    Owed,
}

impl Register {
    /// Every register, for schema generation.
    pub const ALL: [Register; 1] = [Register::Owed];

    /// The prefix its ids are written with.
    pub const fn prefix(self) -> &'static str {
        match self {
            Register::Owed => "OW",
        }
    }

    /// The node type of its items.
    pub const fn node_type(self) -> NodeType {
        match self {
            Register::Owed => NodeType::Claim,
        }
    }
}

/// `OW-<n>`, optionally qualified by its project as `<project>:OW-<n>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RegisterId {
    /// The project, when the id was written qualified.
    pub project: Option<String>,
    /// Which register.
    pub register: Register,
    /// The number, from 1.
    pub n: u32,
}

impl RegisterId {
    /// An unqualified id.
    pub fn new(register: Register, n: u32) -> Self {
        Self {
            project: None,
            register,
            n,
        }
    }

    /// Read `OW-12` or `project:OW-12`; `None` when `raw` is not written as a
    /// register id at all, so a caller can try it as a node id next.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (project, id) = match raw.split_once(':') {
            Some((p, id)) => (Some(p), id),
            None => (None, raw),
        };
        // A project as the server names one (lowercase letters, digits, `-`
        // and `_`, starting with a letter or digit, at most 64 characters).
        if let Some(p) = project {
            let ok = (1..=64).contains(&p.len())
                && p.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                })
                && p.as_bytes()[0].is_ascii_alphanumeric();
            if !ok {
                return None;
            }
        }
        Register::ALL.into_iter().find_map(|register| {
            let digits = id.strip_prefix(register.prefix())?.strip_prefix('-')?;
            // One spelling per number: no sign, no leading zero, no zero.
            if digits.is_empty()
                || digits.starts_with('0')
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            Some(Self {
                project: project.map(str::to_owned),
                register,
                n: digits.parse().ok()?,
            })
        })
    }

    /// `project:OW-12`, or `OW-12` when no project is known.
    pub fn qualified(&self) -> String {
        match &self.project {
            Some(p) => format!("{p}:{self}"),
            None => self.to_string(),
        }
    }
}

impl fmt::Display for RegisterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.register.prefix(), self.n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owed_id_reads_and_prints() {
        let id = RegisterId::parse("OW-12").expect("an owed id");
        assert_eq!(id, RegisterId::new(Register::Owed, 12));
        assert_eq!(id.to_string(), "OW-12");
        assert_eq!(id.qualified(), "OW-12");
        assert_eq!(RegisterId::parse("  OW-1242 ").map(|i| i.n), Some(1242));
    }

    #[test]
    fn a_qualified_id_names_its_project() {
        let id = RegisterId::parse("vybelog:OW-7").expect("a qualified id");
        assert_eq!(id.project.as_deref(), Some("vybelog"));
        assert_eq!(id.n, 7);
        assert_eq!(id.to_string(), "OW-7");
        assert_eq!(id.qualified(), "vybelog:OW-7");
    }

    /// Anything else is not a register id, and is left to be read as a node id.
    #[test]
    fn other_text_is_not_a_register_id() {
        for raw in [
            "clm-3f2a9b1c4d5e",
            "OW-0",
            "OW-",
            "OW-x",
            "ow-12",
            "OW-12a",
            "OW-012",
            "OW-99999999999",
            ":OW-3",
            "Bad Project:OW-3",
            "OW 12",
        ] {
            assert_eq!(RegisterId::parse(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn the_owed_register_holds_claims() {
        assert_eq!(Register::Owed.prefix(), "OW");
        assert_eq!(Register::Owed.node_type(), NodeType::Claim);
        assert_eq!(Register::ALL, [Register::Owed]);
    }
}
