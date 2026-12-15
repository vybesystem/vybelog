//! The nine node types.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::VocabError;

/// The nine node types.
///
/// This vocabulary is **closed**: an open vocabulary degrades into string
/// matching, and the same argument applies to node types, so
/// adding one is a deliberate edit here rather than a new string at a call site.
///
/// `JsonSchema` carries each variant's doc comment out as its description, so the
/// documentation's table of node types is generated (`tests/rules_snapshot.rs`)
/// rather than copied.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "PascalCase")]
pub enum NodeType {
    /// A choice made.
    Decision,
    /// A belief held.
    Claim,
    /// An open unknown.
    Question,
    /// A procedure, planned or executed.
    Experiment,
    /// One number with units.
    Measurement,
    /// A commit, trace, log or fixture.
    Artifact,
    /// A durable identity.
    Agent,
    /// One container/session instance; immutable once ended.
    Run,
    /// A configuration that claims hold under.
    Config,
}

impl NodeType {
    /// Every node type, in declaration order.
    pub const ALL: [NodeType; 9] = [
        NodeType::Decision,
        NodeType::Claim,
        NodeType::Question,
        NodeType::Experiment,
        NodeType::Measurement,
        NodeType::Artifact,
        NodeType::Agent,
        NodeType::Run,
        NodeType::Config,
    ];

    /// The wire/SQL spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            NodeType::Decision => "Decision",
            NodeType::Claim => "Claim",
            NodeType::Question => "Question",
            NodeType::Experiment => "Experiment",
            NodeType::Measurement => "Measurement",
            NodeType::Artifact => "Artifact",
            NodeType::Agent => "Agent",
            NodeType::Run => "Run",
            NodeType::Config => "Config",
        }
    }

    /// Three-letter identifier prefix, so a bare id says what it points at.
    pub const fn prefix(self) -> &'static str {
        match self {
            NodeType::Decision => "dec",
            NodeType::Claim => "clm",
            NodeType::Question => "qst",
            NodeType::Experiment => "exp",
            NodeType::Measurement => "msr",
            NodeType::Artifact => "art",
            NodeType::Agent => "agt",
            NodeType::Run => "run",
            NodeType::Config => "cfg",
        }
    }

    /// The SQL table holding this type's typed attributes.
    pub const fn table(self) -> &'static str {
        match self {
            NodeType::Decision => "decision",
            NodeType::Claim => "claim",
            NodeType::Question => "question",
            NodeType::Experiment => "experiment",
            NodeType::Measurement => "measurement",
            NodeType::Artifact => "artifact",
            NodeType::Agent => "agent",
            NodeType::Run => "run",
            NodeType::Config => "config",
        }
    }

    /// Recover a type from an identifier prefix.
    pub fn from_prefix(prefix: &str) -> Option<Self> {
        NodeType::ALL.into_iter().find(|t| t.prefix() == prefix)
    }
}

impl fmt::Display for NodeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for NodeType {
    type Err = VocabError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        NodeType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| VocabError::UnknownNodeType(s.to_owned()))
    }
}

/// `Claim.kind` — a Claim has exactly two kinds.
///
/// This is a discriminator rather than a separate node type because
/// `caveated-by` must be able to require that its destination is a caveat, and
/// that is enforceable as a typed foreign key only if the kind lives on the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClaimKind {
    /// A positive assertion about the world.
    Finding,
    /// A limitation that qualifies other claims.
    Caveat,
}

impl ClaimKind {
    /// Both kinds, for schema generation.
    pub const ALL: [ClaimKind; 2] = [ClaimKind::Finding, ClaimKind::Caveat];

    /// The wire/SQL spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            ClaimKind::Finding => "finding",
            ClaimKind::Caveat => "caveat",
        }
    }
}

impl fmt::Display for ClaimKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ClaimKind {
    type Err = VocabError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ClaimKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| VocabError::UnknownClaimKind(s.to_owned()))
    }
}
