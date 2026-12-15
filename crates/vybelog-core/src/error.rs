//! Errors raised while validating the graph vocabulary.

use crate::edge::EdgeType;
use crate::node::{ClaimKind, NodeType};

/// A violation of the closed node/edge vocabulary or of an endpoint constraint.
#[derive(Debug, thiserror::Error)]
pub enum VocabError {
    /// A string did not name one of the nine node types.
    #[error("unknown node type {0:?}; the vocabulary is closed and has nine members")]
    UnknownNodeType(String),

    /// A string did not name one of the thirteen edge types.
    #[error("unknown edge type {0:?}; the vocabulary is closed and has thirteen members")]
    UnknownEdgeType(String),

    /// A string did not name a claim kind.
    #[error("unknown claim kind {0:?}; expected `finding` or `caveat`")]
    UnknownClaimKind(String),

    /// An edge was offered an endpoint its rule forbids.
    #[error(
        "`{edge}` rejects {got} as its {end}; legal {end} types are {}",
        crate::error::join_types(legal)
    )]
    IllegalEndpoint {
        /// The edge type being written.
        edge: EdgeType,
        /// Which end was wrong: `"source"` or `"destination"`.
        end: &'static str,
        /// The type that was offered.
        got: NodeType,
        /// The types the rule permits.
        legal: &'static [NodeType],
    },

    /// `caveated-by` pointed at a Claim that is not a caveat.
    #[error("`{edge}` requires its destination Claim to have kind `{required}`")]
    WrongClaimKind {
        /// The edge type being written.
        edge: EdgeType,
        /// The kind the rule demands.
        required: ClaimKind,
    },

    /// A lifecycle edge was written without a reason.
    ///
    /// The reason is the valuable half: Dolt's history can say what a
    /// row looked like before, but never why it changed.
    #[error(
        "`{edge}` requires a non-empty reason: the why is the half Dolt's history cannot recover"
    )]
    MissingReason {
        /// The edge type being written.
        edge: EdgeType,
    },

    /// A track name did not meet the rules of docs/06 §2.2.
    #[error("bad track name {name:?}: {why}")]
    BadTrackName {
        /// What was offered.
        name: String,
        /// Which rule it broke.
        why: String,
    },

    /// An identifier was not well formed.
    #[error("malformed id {0:?}: expected `<3-letter-type-prefix>-<12 hex chars>`")]
    MalformedId(String),

    /// An identifier's prefix disagreed with the type it was used as.
    #[error("id {id:?} is a {actual} but was used where a {expected} was required")]
    WrongIdType {
        /// The offending identifier.
        id: String,
        /// The type its prefix declares.
        actual: NodeType,
        /// The type the call site required.
        expected: NodeType,
    },
}

/// Render a list of node types for an error message.
pub(crate) fn join_types(types: &[NodeType]) -> String {
    types
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>()
        .join("|")
}
