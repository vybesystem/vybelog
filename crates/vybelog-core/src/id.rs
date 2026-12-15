//! Content-addressed identifiers.
//!
//! Ids are hashes, so two agents on two branches never collide. This module goes
//! one step further than collision avoidance and makes ids a pure function of a
//! node's semantic content, which buys a property several agents need badly.
//!
//! **Rows carry no timestamp and no author.** Two agents who independently
//! reach the same finding, on two branches, write a *byte-identical* row; Dolt
//! merges it without a conflict, and the two `produced-by` edges record that it
//! was found twice, independently. That is the separation the model keeps —
//! edges carry why, Dolt carries when — so `created_at`/`created_by` columns
//! would be both redundant and a merge hazard.
//!
//! That matters because the motivating session had "the same bug independently
//! reintroduced by both agents on the same day". Under content addressing that
//! convergence is visible in the graph instead of producing two rival nodes.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::VocabError;
use crate::node::NodeType;

/// Hex characters of BLAKE3 output kept in an identifier.
///
/// 12 hex chars is 48 bits. At a million nodes the birthday collision
/// probability is about 2e-3... which is why this is 12 and not 4: four hex
/// characters collide at a few hundred nodes.
pub const ID_HASH_LEN: usize = 12;

/// A node identifier: `<3-letter type prefix>-<12 hex chars>`, e.g. `clm-3f2a9b1c4d5e`.
///
/// The prefix makes a bare id self-describing in a log line or an error, and
/// lets [`NodeId::node_type`] recover the type without a database round trip.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(String);

impl NodeId {
    /// Wrap a string that is already a well-formed id.
    pub fn parse(s: &str) -> Result<Self, VocabError> {
        let (prefix, hash) = s
            .split_once('-')
            .ok_or_else(|| VocabError::MalformedId(s.to_owned()))?;
        let known_prefix = NodeType::from_prefix(prefix).is_some();
        let well_formed_hash = hash.len() == ID_HASH_LEN
            && hash
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
        if !known_prefix || !well_formed_hash {
            return Err(VocabError::MalformedId(s.to_owned()));
        }
        Ok(NodeId(s.to_owned()))
    }

    /// The node type this id refers to, recovered from its prefix.
    pub fn node_type(&self) -> NodeType {
        let prefix = self.0.split('-').next().unwrap_or_default();
        // parse() rejected unknown prefixes, so this cannot fail for a
        // constructed NodeId.
        NodeType::from_prefix(prefix).expect("NodeId invariant: prefix is a known node type")
    }

    /// Check that this id names the expected type.
    pub fn expect_type(&self, expected: NodeType) -> Result<(), VocabError> {
        let actual = self.node_type();
        if actual == expected {
            Ok(())
        } else {
            Err(VocabError::WrongIdType {
                id: self.0.clone(),
                actual,
                expected,
            })
        }
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for NodeId {
    type Err = VocabError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        NodeId::parse(s)
    }
}

/// Builds a content-addressed [`NodeId`] from a node's semantic fields.
///
/// Fields are length-prefixed before hashing so that `("ab", "c")` and
/// `("a", "bc")` cannot produce the same digest — without that, two different
/// claims could collapse into one node.
#[derive(Debug)]
pub struct ContentHasher {
    hasher: blake3::Hasher,
    ty: NodeType,
}

impl ContentHasher {
    /// Start hashing a node of the given type.
    ///
    /// The type is mixed into the digest, so the same text used as a `Claim`
    /// and as a `Question` yields unrelated ids.
    pub fn new(ty: NodeType) -> Self {
        let mut hasher = blake3::Hasher::new();
        // Not a name, and not to be brought up to date with one: this string
        // is part of every id ever derived. It is the project's first name,
        // and changing it would give every node already written a different
        // id than the same content gets tomorrow.
        hasher.update(b"abus/node/v1\x00");
        hasher.update(ty.as_str().as_bytes());
        hasher.update(b"\x00");
        ContentHasher { hasher, ty }
    }

    /// Mix in one semantic field.
    pub fn field(&mut self, value: &str) -> &mut Self {
        self.hasher.update(&(value.len() as u64).to_le_bytes());
        self.hasher.update(value.as_bytes());
        self
    }

    /// Mix in an optional field, distinguishing `None` from `Some("")`.
    pub fn opt(&mut self, value: Option<&str>) -> &mut Self {
        match value {
            Some(v) => {
                self.hasher.update(b"\x01");
                self.field(v)
            }
            None => {
                self.hasher.update(b"\x00");
                self
            }
        }
    }

    /// Mix in a numeric field.
    ///
    /// Formatted rather than hashed as raw bytes so that `1.0` written as an
    /// integer and as a float agree — an agent writing `n=3` should not create
    /// a second node because a different call site typed it as `3.0`.
    pub fn num(&mut self, value: Option<f64>) -> &mut Self {
        match value {
            Some(v) => {
                self.hasher.update(b"\x01");
                self.field(&format_num(v))
            }
            None => {
                self.hasher.update(b"\x00");
                self
            }
        }
    }

    /// Finish, producing the identifier.
    pub fn finish(&self) -> NodeId {
        let digest = self.hasher.finalize();
        let hex = digest.to_hex();
        NodeId(format!("{}-{}", self.ty.prefix(), &hex[..ID_HASH_LEN]))
    }
}

/// Canonical numeric formatting for content addressing.
fn format_num(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{:.0}", v)
    } else {
        // {:?} on f64 is the shortest representation that round-trips.
        format!("{:?}", v)
    }
}

/// An edge identifier.
///
/// Content-addressed over `(edge type, source, destination, reason)`, so
/// asserting the same edge twice is idempotent and merges cleanly, while
/// superseding the same claim for two *different* reasons correctly produces
/// two distinct edges.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EdgeId(String);

impl EdgeId {
    /// Derive an edge id from its content.
    pub fn derive(
        edge: crate::edge::EdgeType,
        src: &NodeId,
        dst: &NodeId,
        reason: Option<&str>,
    ) -> Self {
        let mut hasher = blake3::Hasher::new();
        // Frozen for the same reason as the node domain in `ContentHasher`.
        hasher.update(b"abus/edge/v1\x00");
        for part in [edge.as_str(), src.as_str(), dst.as_str()] {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part.as_bytes());
        }
        match reason {
            Some(r) => {
                hasher.update(b"\x01");
                hasher.update(&(r.len() as u64).to_le_bytes());
                hasher.update(r.as_bytes());
            }
            None => {
                hasher.update(b"\x00");
            }
        }
        let hex = hasher.finalize().to_hex();
        EdgeId(format!("edg-{}", &hex[..ID_HASH_LEN]))
    }

    /// Wrap an id read back from the `edge` table, which only ever holds ids
    /// [`EdgeId::derive`] made.
    pub fn from_stored(id: String) -> Self {
        EdgeId(id)
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EdgeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A voiding's identifier: `vod-<12 hex>`.
///
/// A voiding is a record that one edge was asserted by mistake. It is not an
/// edge, so nothing can point at it and nothing can void it: the way back from
/// a mistaken voiding is to assert the edge again, with a reason that says so.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VoidId(String);

impl VoidId {
    /// Derive a voiding's id from the edge, the reason and the run that wrote
    /// it.
    ///
    /// The run is part of the identity because a voiding is an act, not a
    /// finding: two agents voiding one edge are two records, and on two
    /// branches they merge as two rows rather than conflicting over one.
    pub fn derive(edge: &EdgeId, reason: &str, run: &NodeId) -> Self {
        let mut hasher = blake3::Hasher::new();
        // A third domain beside the two above, spelled the same way for the
        // same reason: it is part of every id derived from it.
        hasher.update(b"abus/void/v1\x00");
        for part in [edge.as_str(), reason, run.as_str()] {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part.as_bytes());
        }
        let hex = hasher.finalize().to_hex();
        VoidId(format!("vod-{}", &hex[..ID_HASH_LEN]))
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VoidId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
