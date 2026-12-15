//! Core vocabulary for the vybelog graph.
//!
//! This crate owns the closed node and edge vocabulary of the graph,
//! the endpoint-constraint table that governs which edges may join which node
//! types, and the content-addressed identifier scheme.
//!
//! It deliberately knows nothing about storage. `vybelog-graph` derives its SQL
//! DDL from [`edge::RULES`], so the constraints enforced by the database are
//! generated from the same table the Rust validator reads — they cannot drift.
//!
//! ## Design commitments
//!
//! * The vocabulary is **closed**: an open vocabulary degrades into string
//!   matching.
//! * Endpoint constraints are enforced **at write time, in the database** — the
//!   Rust checks here exist to produce good error messages, not to be the only
//!   line of defence.
//! * `under-config` is **mandatory** on `Claim` and `Experiment`, and is stored
//!   as a `NOT NULL` column precisely so it cannot be omitted (see
//!   [`edge::EdgeStorage::Column`]).
//! * Rows carry no timestamps or authorship: edges carry why, Dolt carries
//!   when. See [`id`] for why that also makes merges clean.

#![deny(missing_docs)]

pub mod edge;
pub mod error;
pub mod id;
pub mod node;
pub mod nodes;
pub mod register;
pub mod track;

pub use edge::{EdgeStorage, EdgeType, EndpointRule, RULES, edges_touching, orphaned_node_types};
pub use error::VocabError;
pub use id::{EdgeId, NodeId, VoidId};
pub use node::{ClaimKind, NodeType};
pub use register::{Register, RegisterId};

#[cfg(test)]
mod tests {
    use super::*;

    /// Ids are a function of content alone, and must stay one.
    ///
    /// These three were derived before the project was renamed. They are cited
    /// from code comments, commit messages and other graphs' edges, and a live
    /// graph holds thousands like them, so any change that moves them — a
    /// renamed hash domain most of all — breaks every one of those references
    /// while passing every other test.
    #[test]
    fn ids_derived_before_the_rename_are_derived_still() {
        use crate::id::{EdgeId, NodeId};
        use crate::nodes::{Config, Question};

        let question = Question {
            text: "is the pin stable?".into(),
        };
        assert_eq!(question.id().as_str(), "qst-b487cb166993");

        let config = Config {
            name: "ekf2-decl-pinned".into(),
            values: vec![("estimator".into(), "ekf2".into())],
        };
        assert_eq!(config.id().as_str(), "cfg-601dd135eeb7");

        let newer = NodeId::parse("clm-3f2a9b1c4d5e").unwrap();
        let older = NodeId::parse("clm-0123456789ab").unwrap();
        let edge = EdgeId::derive(EdgeType::Supersedes, &newer, &older, Some("measured again"));
        assert_eq!(edge.as_str(), "edg-1b414564da65");
    }

    /// The connectivity invariant.
    ///
    /// "An earlier draft of this schema left `Decision`, `Question` and
    /// `Experiment` as islands — rich node types with no edge touching them —
    /// and nothing in the design would have caught it. Write a test that fails
    /// when any node type has no legal edge, so the next type added cannot be
    /// orphaned silently."
    #[test]
    fn every_node_type_is_reachable() {
        let orphans = orphaned_node_types();
        assert!(
            orphans.is_empty(),
            "these node types have no legal edge and are unreachable islands: {:?}. \
             Either give the type an edge in RULES or remove the type.",
            orphans.iter().map(|t| t.as_str()).collect::<Vec<_>>()
        );
    }

    /// The documented connectivity table, asserted entry by entry.
    #[test]
    fn connectivity_matches_the_documented_table() {
        let expected: &[(NodeType, &[EdgeType])] = &[
            (
                NodeType::Decision,
                &[
                    EdgeType::Supersedes,
                    EdgeType::Retracts,
                    EdgeType::DerivedFrom,
                    EdgeType::Answers,
                    EdgeType::Supports,
                    EdgeType::Takes,
                    EdgeType::ProducedBy,
                ],
            ),
            (
                NodeType::Claim,
                &[
                    EdgeType::Supersedes,
                    EdgeType::Retracts,
                    EdgeType::Contradicts,
                    EdgeType::CaveatedBy,
                    EdgeType::MeasuredBy,
                    EdgeType::DerivedFrom,
                    EdgeType::Answers,
                    EdgeType::Supports,
                    EdgeType::Tests,
                    EdgeType::Takes,
                    EdgeType::WaitsOn,
                    EdgeType::ProducedBy,
                    EdgeType::UnderConfig,
                ],
            ),
            (
                NodeType::Question,
                &[
                    EdgeType::DerivedFrom,
                    EdgeType::Answers,
                    EdgeType::Tests,
                    EdgeType::WaitsOn,
                    EdgeType::ProducedBy,
                ],
            ),
            (
                NodeType::Experiment,
                &[
                    EdgeType::Yields,
                    EdgeType::Tests,
                    EdgeType::ProducedBy,
                    EdgeType::UnderConfig,
                ],
            ),
            (
                NodeType::Measurement,
                &[
                    EdgeType::MeasuredBy,
                    EdgeType::DerivedFrom,
                    EdgeType::Yields,
                    EdgeType::ProducedBy,
                ],
            ),
            (
                NodeType::Artifact,
                &[EdgeType::DerivedFrom, EdgeType::ProducedBy],
            ),
            (NodeType::Agent, &[EdgeType::ProducedBy, EdgeType::RanAs]),
            (NodeType::Run, &[EdgeType::ProducedBy, EdgeType::RanAs]),
            (
                NodeType::Config,
                &[EdgeType::ProducedBy, EdgeType::UnderConfig],
            ),
        ];

        for (ty, want) in expected {
            let got = edges_touching(*ty);
            assert_eq!(
                got,
                want.to_vec(),
                "connectivity for {ty} drifted from the documented table"
            );
        }
    }

    /// A `Measurement` must not be able to supersede an `Agent`.
    #[test]
    fn endpoint_constraints_reject_nonsense() {
        assert!(!EdgeType::Supersedes.accepts(NodeType::Measurement, NodeType::Agent));
        assert!(!EdgeType::Contradicts.accepts(NodeType::Decision, NodeType::Decision));
        assert!(!EdgeType::RanAs.accepts(NodeType::Agent, NodeType::Run));
        assert!(!EdgeType::MeasuredBy.accepts(NodeType::Measurement, NodeType::Claim));

        // ...and accept what the model says they must.
        assert!(EdgeType::Supersedes.accepts(NodeType::Claim, NodeType::Claim));
        assert!(EdgeType::Supersedes.accepts(NodeType::Decision, NodeType::Decision));
        assert!(EdgeType::Supersedes.accepts(NodeType::Claim, NodeType::Decision));
        assert!(EdgeType::RanAs.accepts(NodeType::Run, NodeType::Agent));
        assert!(EdgeType::Tests.accepts(NodeType::Experiment, NodeType::Question));
    }

    /// A decision answers a question as a claim does: the questions put to the
    /// user are answered by the user's decisions.
    #[test]
    fn a_decision_answers_a_question() {
        assert!(EdgeType::Answers.accepts(NodeType::Claim, NodeType::Question));
        assert!(EdgeType::Answers.accepts(NodeType::Decision, NodeType::Question));
        assert!(!EdgeType::Answers.accepts(NodeType::Question, NodeType::Question));
    }

    /// The owed register's two relations (docs/07 §2.2): a brief takes an owed
    /// item, and an owed item waits on a question or on another item. The
    /// database types the endpoints; that the decision is a brief and the claim
    /// an owed item is the store's check, not the vocabulary's.
    #[test]
    fn a_brief_takes_owed_work_and_owed_work_waits() {
        assert!(EdgeType::Takes.accepts(NodeType::Decision, NodeType::Claim));
        assert!(!EdgeType::Takes.accepts(NodeType::Claim, NodeType::Claim));
        assert!(!EdgeType::Takes.accepts(NodeType::Decision, NodeType::Question));
        assert!(EdgeType::WaitsOn.accepts(NodeType::Claim, NodeType::Claim));
        assert!(EdgeType::WaitsOn.accepts(NodeType::Claim, NodeType::Question));
        assert!(!EdgeType::WaitsOn.accepts(NodeType::Decision, NodeType::Claim));
        assert!(!EdgeType::WaitsOn.accepts(NodeType::Claim, NodeType::Decision));
        for edge in [EdgeType::Takes, EdgeType::WaitsOn] {
            assert!(edge.is_row_stored() && edge.is_voidable(), "{edge}");
        }
        // Neither needs a reason: undoing one is a voiding, which has its own.
        assert!(
            EdgeType::Takes
                .validate(NodeType::Decision, NodeType::Claim, None, None)
                .is_ok()
        );
        assert!(
            EdgeType::WaitsOn
                .validate(NodeType::Claim, NodeType::Question, None, None)
                .is_ok()
        );
        assert_eq!("waits-on".parse::<EdgeType>().unwrap(), EdgeType::WaitsOn);
    }

    /// An item follows from the nodes it cites: `derived-from` reaches a
    /// claim, a decision or a question as well as evidence (docs/07 §2.2).
    #[test]
    fn a_claim_derives_from_what_it_cites() {
        for dst in [
            NodeType::Artifact,
            NodeType::Measurement,
            NodeType::Claim,
            NodeType::Decision,
            NodeType::Question,
        ] {
            assert!(EdgeType::DerivedFrom.accepts(NodeType::Claim, dst), "{dst}");
        }
        assert!(!EdgeType::DerivedFrom.accepts(NodeType::Decision, NodeType::Claim));
        assert!(!EdgeType::DerivedFrom.accepts(NodeType::Claim, NodeType::Run));
    }

    /// Every edge a caller asserts may be voided; the provenance a voiding
    /// relies on to say who voided it may not.
    #[test]
    fn only_asserted_edges_are_voidable() {
        for edge in EdgeType::ALL {
            let provenance = matches!(
                edge,
                EdgeType::ProducedBy | EdgeType::RanAs | EdgeType::UnderConfig
            );
            assert_eq!(edge.is_voidable(), !provenance, "{edge}");
        }
    }

    /// A voiding's id is a function of the edge, the reason and the run, and
    /// says by its prefix that it is no node and no edge.
    #[test]
    fn a_voiding_is_content_addressed() {
        use crate::id::{EdgeId, NodeId, VoidId};
        let a = NodeId::parse("clm-3f2a9b1c4d5e").unwrap();
        let b = NodeId::parse("clm-0123456789ab").unwrap();
        let run = NodeId::parse("run-0123456789ab").unwrap();
        let other = NodeId::parse("run-ba9876543210").unwrap();
        let edge = EdgeId::derive(EdgeType::Supersedes, &a, &b, Some("measured again"));
        let void = VoidId::derive(&edge, "wrong claim", &run);
        assert!(void.as_str().starts_with("vod-"));
        assert_eq!(void, VoidId::derive(&edge, "wrong claim", &run));
        assert_ne!(void, VoidId::derive(&edge, "wrong claim", &other));
        assert_ne!(void, VoidId::derive(&edge, "another reason", &run));
        assert!(NodeId::parse(void.as_str()).is_err());
    }

    /// `produced-by` accepts every node type as a source, closing the provenance chain.
    #[test]
    fn produced_by_accepts_every_source_type() {
        for ty in NodeType::ALL {
            assert!(
                EdgeType::ProducedBy.accepts(ty, NodeType::Run),
                "{ty} cannot name the Run that produced it"
            );
        }
    }

    /// Lifecycle edges demand a reason; the rest do not.
    #[test]
    fn lifecycle_edges_require_a_reason() {
        use ClaimKind::Finding;
        for edge in [
            EdgeType::Supersedes,
            EdgeType::Retracts,
            EdgeType::Contradicts,
        ] {
            let err = edge
                .validate(NodeType::Claim, NodeType::Claim, Some(Finding), None)
                .unwrap_err();
            assert!(
                matches!(err, VocabError::MissingReason { .. }),
                "{edge} accepted a missing reason"
            );
            // Whitespace is not a reason.
            assert!(
                edge.validate(NodeType::Claim, NodeType::Claim, Some(Finding), Some("   "))
                    .is_err(),
                "{edge} accepted blank whitespace as a reason"
            );
            assert!(
                edge.validate(
                    NodeType::Claim,
                    NodeType::Claim,
                    Some(Finding),
                    Some("measured under a wandering declination")
                )
                .is_ok()
            );
        }
        // Evidence edges do not need one.
        assert!(
            EdgeType::MeasuredBy
                .validate(NodeType::Claim, NodeType::Measurement, None, None)
                .is_ok()
        );
    }

    /// `caveated-by` must point at a Claim whose kind is `caveat`.
    #[test]
    fn caveated_by_requires_a_caveat_destination() {
        let err = EdgeType::CaveatedBy
            .validate(
                NodeType::Claim,
                NodeType::Claim,
                Some(ClaimKind::Finding),
                None,
            )
            .unwrap_err();
        assert!(matches!(err, VocabError::WrongClaimKind { .. }));
        assert!(
            EdgeType::CaveatedBy
                .validate(
                    NodeType::Claim,
                    NodeType::Claim,
                    Some(ClaimKind::Caveat),
                    None
                )
                .is_ok()
        );
    }

    /// Exactly one edge is column-stored, and it is `under-config`.
    #[test]
    fn only_under_config_is_column_stored() {
        let column_stored: Vec<_> = EdgeType::ALL
            .into_iter()
            .filter(|e| !e.is_row_stored())
            .collect();
        assert_eq!(column_stored, vec![EdgeType::UnderConfig]);
    }

    /// `RULES` must stay index-aligned with `EdgeType::ALL`; `rule()` relies on it.
    #[test]
    fn rules_are_index_aligned() {
        for (i, edge) in EdgeType::ALL.into_iter().enumerate() {
            assert_eq!(RULES[i].edge, edge, "RULES[{i}] is not {edge}");
            assert_eq!(edge as usize, i);
        }
    }

    /// Round-trip every vocabulary member through its string spelling.
    #[test]
    fn vocabulary_round_trips_through_strings() {
        for ty in NodeType::ALL {
            assert_eq!(ty.as_str().parse::<NodeType>().unwrap(), ty);
            assert_eq!(NodeType::from_prefix(ty.prefix()), Some(ty));
        }
        for edge in EdgeType::ALL {
            assert_eq!(edge.as_str().parse::<EdgeType>().unwrap(), edge);
        }
        // Prefixes must be unique or NodeId::node_type() is ambiguous.
        let mut prefixes: Vec<_> = NodeType::ALL.iter().map(|t| t.prefix()).collect();
        prefixes.sort_unstable();
        let before = prefixes.len();
        prefixes.dedup();
        assert_eq!(prefixes.len(), before, "node type prefixes are not unique");
    }
}
