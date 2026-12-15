//! The edge types and their endpoint constraints.
//!
//! The table in [`RULES`] is the single source of truth for edge legality. The
//! Rust validator ([`EdgeType::accepts`]) and the SQL `CHECK` constraint that
//! `vybelog-graph` installs are both derived from it, so the database and the
//! application cannot drift apart — a drift test in `vybelog-graph` asserts the
//! generated DDL still matches this table.
//!
//! Endpoint constraints are what stop a nine-type schema drifting: a
//! `Measurement` must not be able to supersede an `Agent`. They are enforced at
//! write time, in the database, not by convention.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::VocabError;
use crate::node::{ClaimKind, NodeType};

/// The thirteen edge types.
///
/// Closed vocabulary: an open edge vocabulary degrades into string matching.
///
/// `JsonSchema` carries each variant's doc comment out as its description, for
/// the generated documentation (`tests/rules_snapshot.rs`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeType {
    // --- belief lifecycle ---
    /// This belief replaced that one.
    Supersedes,
    /// This belief was withdrawn by that one.
    Retracts,
    /// Two claims disagree and the disagreement is unresolved.
    Contradicts,
    /// A claim is qualified by a caveat.
    CaveatedBy,

    // --- evidence ---
    /// A claim rests on a measurement.
    MeasuredBy,
    /// A claim was computed from an artifact or measurement, or follows from
    /// the claim, decision or question it cites.
    DerivedFrom,
    /// An experiment produced a measurement.
    Yields,

    // --- structure ---
    /// A claim or decision answers an open question.
    Answers,
    /// A claim is an argument for a decision.
    Supports,
    /// An experiment probes a claim or question.
    Tests,

    // --- owed work (docs/07) ---
    /// A track's brief takes an owed item.
    Takes,
    /// An owed item waits on a question or on another owed item.
    WaitsOn,

    // --- provenance ---
    /// Anything can name the run that produced it.
    ProducedBy,
    /// A run was executed by an agent.
    RanAs,
    /// A claim or experiment holds under a configuration. Mandatory, so it is
    /// stored as a column rather than as an edge row.
    UnderConfig,
}

/// How an edge is physically stored.
///
/// Most edges are rows. `under-config` is not, and that is deliberate — see
/// [`EdgeStorage::Column`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeStorage {
    /// An ordinary row in the `edge` table.
    Table,

    /// Materialised from a `NOT NULL` column on the source node's own table,
    /// and surfaced as an edge through the `graph_edge` view.
    ///
    /// A `Claim` or `Experiment` written without its configuration must be
    /// rejected at the schema level. A separate edge row
    /// cannot deliver that: rows are inserted one at a time, so there is always
    /// a window in which the claim exists without its configuration, and nothing
    /// short of a deferred constraint closes it. A `NOT NULL` column with a
    /// foreign key closes it by construction — the claim cannot be written at
    /// all without naming a `Config` that exists.
    ///
    /// The `graph_edge` view unions these back in, so traversal still sees all
    /// thirteen edge types and the model stays honest.
    Column {
        /// Column on each source type's table, e.g. `config_id`.
        column: &'static str,
    },
}

/// One row of the endpoint-constraint table.
#[derive(Debug, Clone, Copy)]
pub struct EndpointRule {
    /// The edge this rule governs.
    pub edge: EdgeType,
    /// Node types legal as the source.
    pub src: &'static [NodeType],
    /// Node types legal as the destination.
    pub dst: &'static [NodeType],
    /// When set, a destination `Claim` must additionally have this kind.
    ///
    /// Only `caveated-by` uses this: its destination is
    /// `Claim(kind=caveat)`, which is a constraint on a column of the
    /// destination row rather than on its type.
    pub dst_claim_kind: Option<ClaimKind>,
    /// Whether a human-readable reason is mandatory on this edge.
    ///
    /// `supersedes`, `retracts` and `contradicts` edges are explicit and carry a
    /// reason, because the why is the valuable half. A supersession
    /// without a reason is the exact failure the graph exists to prevent, so it
    /// is rejected rather than accepted with an empty string.
    pub requires_reason: bool,
    /// How the edge is stored.
    pub storage: EdgeStorage,
    /// Whether an edge of this type, asserted by mistake, may be voided.
    ///
    /// Voiding is the recorded way out of a mistaken edge: a row in
    /// `edge_void` naming the edge, the reason, and the run that voided it,
    /// after which derived status ignores the edge and history still shows it.
    /// The provenance edges cannot be voided. They are written by the server,
    /// never asserted by a caller, and they are what says who voided
    /// something; a void that could unsay its own author would be an
    /// anonymous edit of history, the thing append-only exists to prevent.
    pub voidable: bool,
}

/// The endpoint-constraint table.
///
/// Order matches the document: lifecycle, evidence, structure, provenance.
pub static RULES: [EndpointRule; 15] = [
    // --- Belief lifecycle ---
    // `supersedes` and `retracts` accept Decision on both ends as well as
    // Claim, because decisions get overturned too: an agent reverses "land this
    // change" to "do not land this change" on new evidence, and a schema that can only supersede claims cannot record that.
    EndpointRule {
        edge: EdgeType::Supersedes,
        src: &[NodeType::Claim, NodeType::Decision],
        dst: &[NodeType::Claim, NodeType::Decision],
        dst_claim_kind: None,
        requires_reason: true,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::Retracts,
        src: &[NodeType::Claim, NodeType::Decision],
        dst: &[NodeType::Claim, NodeType::Decision],
        dst_claim_kind: None,
        requires_reason: true,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    // Claim-only, deliberately: two decisions do not contradict, one replaces
    // the other.
    EndpointRule {
        edge: EdgeType::Contradicts,
        src: &[NodeType::Claim],
        dst: &[NodeType::Claim],
        dst_claim_kind: None,
        requires_reason: true,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::CaveatedBy,
        src: &[NodeType::Claim],
        dst: &[NodeType::Claim],
        dst_claim_kind: Some(ClaimKind::Caveat),
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    // --- Evidence ---
    EndpointRule {
        edge: EdgeType::MeasuredBy,
        src: &[NodeType::Claim],
        dst: &[NodeType::Measurement],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::DerivedFrom,
        src: &[NodeType::Claim],
        // An owed item cites the claims, decisions and questions it came from
        // (docs/07 §2.2), and `evidence` then lists them.
        dst: &[
            NodeType::Artifact,
            NodeType::Measurement,
            NodeType::Claim,
            NodeType::Decision,
            NodeType::Question,
        ],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::Yields,
        src: &[NodeType::Experiment],
        dst: &[NodeType::Measurement],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    // --- Structure ---
    // A Decision answers too: the questions put to the user are answered by
    // the user's decisions, and when only a Claim could answer, every such
    // question stayed open, and on every session's briefing, for good.
    EndpointRule {
        edge: EdgeType::Answers,
        src: &[NodeType::Claim, NodeType::Decision],
        dst: &[NodeType::Question],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::Supports,
        src: &[NodeType::Claim],
        dst: &[NodeType::Decision],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::Tests,
        src: &[NodeType::Experiment],
        dst: &[NodeType::Claim, NodeType::Question],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    // --- Owed work (docs/07 §2.2) ---
    // The types are the database's to check; that the decision is a brief and
    // the claim an owed item is the store's, since neither is a node type.
    EndpointRule {
        edge: EdgeType::Takes,
        src: &[NodeType::Decision],
        dst: &[NodeType::Claim],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::WaitsOn,
        src: &[NodeType::Claim],
        dst: &[NodeType::Claim, NodeType::Question],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: true,
        storage: EdgeStorage::Table,
    },
    // --- Provenance ---
    // "any -> Run": every node type may name the run that produced it, which is
    // what closes the provenance chain.
    EndpointRule {
        edge: EdgeType::ProducedBy,
        src: &NodeType::ALL,
        dst: &[NodeType::Run],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: false,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::RanAs,
        src: &[NodeType::Run],
        dst: &[NodeType::Agent],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: false,
        storage: EdgeStorage::Table,
    },
    EndpointRule {
        edge: EdgeType::UnderConfig,
        src: &[NodeType::Claim, NodeType::Experiment],
        dst: &[NodeType::Config],
        dst_claim_kind: None,
        requires_reason: false,
        voidable: false,
        storage: EdgeStorage::Column {
            column: "config_id",
        },
    },
];

impl EdgeType {
    /// Every edge type, in the model's order.
    pub const ALL: [EdgeType; 15] = [
        EdgeType::Supersedes,
        EdgeType::Retracts,
        EdgeType::Contradicts,
        EdgeType::CaveatedBy,
        EdgeType::MeasuredBy,
        EdgeType::DerivedFrom,
        EdgeType::Yields,
        EdgeType::Answers,
        EdgeType::Supports,
        EdgeType::Tests,
        EdgeType::Takes,
        EdgeType::WaitsOn,
        EdgeType::ProducedBy,
        EdgeType::RanAs,
        EdgeType::UnderConfig,
    ];

    /// The wire/SQL spelling: kebab-case names.
    pub const fn as_str(self) -> &'static str {
        match self {
            EdgeType::Supersedes => "supersedes",
            EdgeType::Retracts => "retracts",
            EdgeType::Contradicts => "contradicts",
            EdgeType::CaveatedBy => "caveated-by",
            EdgeType::MeasuredBy => "measured-by",
            EdgeType::DerivedFrom => "derived-from",
            EdgeType::Yields => "yields",
            EdgeType::Answers => "answers",
            EdgeType::Supports => "supports",
            EdgeType::Tests => "tests",
            EdgeType::Takes => "takes",
            EdgeType::WaitsOn => "waits-on",
            EdgeType::ProducedBy => "produced-by",
            EdgeType::RanAs => "ran-as",
            EdgeType::UnderConfig => "under-config",
        }
    }

    /// This edge's rule from [`RULES`].
    pub fn rule(self) -> &'static EndpointRule {
        // RULES is indexed in ALL order; assert rather than search so a
        // mis-ordered edit fails loudly instead of silently mis-validating.
        let rule = &RULES[self as usize];
        debug_assert_eq!(rule.edge, self, "RULES is out of order with EdgeType");
        rule
    }

    /// Whether this edge is stored as a row in the `edge` table.
    ///
    /// `under-config` is not, so it is rejected if offered to the edge writer.
    pub fn is_row_stored(self) -> bool {
        matches!(self.rule().storage, EdgeStorage::Table)
    }

    /// Whether an edge of this type may be voided; see
    /// [`EndpointRule::voidable`].
    pub fn is_voidable(self) -> bool {
        self.rule().voidable
    }

    /// Whether `src -> dst` is a legal instance of this edge.
    ///
    /// This mirrors the SQL `CHECK`; it exists so a caller gets a precise error
    /// before touching the database, not so the database can be trusted less.
    pub fn accepts(self, src: NodeType, dst: NodeType) -> bool {
        let rule = self.rule();
        rule.src.contains(&src) && rule.dst.contains(&dst)
    }

    /// Validate an edge, returning a precise error naming the offending end.
    pub fn validate(
        self,
        src: NodeType,
        dst: NodeType,
        dst_kind: Option<ClaimKind>,
        reason: Option<&str>,
    ) -> Result<(), VocabError> {
        let rule = self.rule();
        if !rule.src.contains(&src) {
            return Err(VocabError::IllegalEndpoint {
                edge: self,
                end: "source",
                got: src,
                legal: rule.src,
            });
        }
        if !rule.dst.contains(&dst) {
            return Err(VocabError::IllegalEndpoint {
                edge: self,
                end: "destination",
                got: dst,
                legal: rule.dst,
            });
        }
        if let Some(required) = rule.dst_claim_kind
            && dst_kind != Some(required)
        {
            return Err(VocabError::WrongClaimKind {
                edge: self,
                required,
            });
        }
        if rule.requires_reason && reason.map(str::trim).is_none_or(str::is_empty) {
            return Err(VocabError::MissingReason { edge: self });
        }
        Ok(())
    }

    /// Node types this edge can touch, at either end.
    pub fn touches(self) -> impl Iterator<Item = NodeType> {
        let rule = self.rule();
        rule.src.iter().chain(rule.dst.iter()).copied()
    }
}

impl fmt::Display for EdgeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EdgeType {
    type Err = VocabError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        EdgeType::ALL
            .into_iter()
            .find(|e| e.as_str() == s)
            .ok_or_else(|| VocabError::UnknownEdgeType(s.to_owned()))
    }
}

/// Every edge type that can touch `ty`, at either end.
///
/// Backs the connectivity invariant: a test fails when any node type has no
/// legal edge, so the next type added cannot be orphaned silently.
pub fn edges_touching(ty: NodeType) -> Vec<EdgeType> {
    EdgeType::ALL
        .into_iter()
        .filter(|e| e.touches().any(|t| t == ty))
        .collect()
}

/// Node types no edge can reach. Must always be empty; see [`edges_touching`].
pub fn orphaned_node_types() -> Vec<NodeType> {
    NodeType::ALL
        .into_iter()
        .filter(|ty| edges_touching(*ty).is_empty())
        .collect()
}
