//! Two ways out of a state the graph used to have no way out of.
//!
//! A question answered by a decision stayed open: `answers` took a Claim only,
//! and the questions put to the user are answered by the user's decisions. And
//! an edge asserted by mistake was permanent: a wrong `supersedes` hid a live
//! brief, and restating what it hid took two extra nodes each time. Both are
//! read back here as the views derive them, not as a status anybody stored.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Decision, DecisionStatus, Measurement, Question, Run,
};
use vybelog_graph::{Budget, GraphError, GraphStore, Scope};

async fn claim(store: &GraphStore, cfg: &NodeId, text: &str) -> NodeId {
    store
        .put_claim(&Claim {
            text: text.into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg.clone(),
            confidence: Confidence::default(),
        })
        .await
        .expect("write claim")
}

async fn decision(store: &GraphStore, text: &str) -> NodeId {
    store
        .put_decision(&Decision {
            text: text.into(),
            rationale: "the user said so".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("write decision")
}

/// A run, as the server writes one per call, to stand as a voiding's writer.
async fn run(store: &GraphStore, tag: &str) -> NodeId {
    store
        .put_run(&Run {
            started: "2026-10-18T09:00:00.000000+00:00".into(),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: format!("test-host-{tag}"),
            project: None,
            track: None,
            mark: None,
        })
        .await
        .expect("write run")
}

async fn status(store: &GraphStore, view: &str, id: &NodeId) -> String {
    let (status,): (String,) = sqlx::query_as(&format!(
        "SELECT effective_status FROM `{view}` WHERE id = ?"
    ))
    .bind(id.as_str())
    .fetch_one(store.pool())
    .await
    .unwrap_or_else(|e| panic!("{view} has no row for {id}: {e}"));
    status
}

async fn is_open(store: &GraphStore, question: &NodeId) -> bool {
    let open = store
        .open_questions(&Scope::all(), Budget::new(20_000))
        .await
        .expect("open questions");
    open.items.iter().any(|q| q.id == question.as_str())
}

async fn contradicted(store: &GraphStore, claim: &NodeId) -> bool {
    store
        .open_contradictions(&Scope::all(), Budget::new(20_000))
        .await
        .expect("open contradictions")
        .items
        .iter()
        .any(|c| c.claim_a == claim.as_str())
}

/// The briefing lists open questions, and a decision that answers one takes
/// it off — until something displaces the decision, when it is open again.
#[tokio::test]
async fn a_decision_answering_a_question_takes_it_off_the_open_list() {
    let store = common::store().await;
    let question = store
        .put_question(&Question {
            text: "voids test: may the brief be split into two tracks?".into(),
        })
        .await
        .expect("write question");
    assert!(is_open(&store, &question).await);

    let answer = decision(&store, "voids test: split the brief into two tracks").await;
    store
        .link(EdgeType::Answers, &answer, &question, None)
        .await
        .expect("a decision may answer a question");

    assert_eq!(
        status(&store, "question_effective", &question).await,
        "answered"
    );
    assert!(
        !is_open(&store, &question).await,
        "an answered question is still on the open list"
    );
    let brief = store.node_brief(&question).await.unwrap().unwrap();
    assert!(brief.state.contains(&"answered".to_string()), "{brief:?}");

    // An answer counts while it stands, for a decision as for a claim.
    let reversal = decision(&store, "voids test: keep the brief as one track").await;
    store
        .link(
            EdgeType::Supersedes,
            &reversal,
            &answer,
            Some("the split doubled the handoffs"),
        )
        .await
        .expect("supersede the answer");
    assert!(
        is_open(&store, &question).await,
        "a question whose only answer was superseded reads as answered"
    );
}

/// The failure that took two extra nodes each time: a live brief wrongly
/// superseded, read as gone. Voiding the edge brings it back, and history
/// keeps both the edge and its voiding.
#[tokio::test]
async fn a_wrongly_superseded_node_is_active_again_once_the_edge_is_voided() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "voids-brief").await;
    let brief = claim(&store, &cfg, "voids test: the track brief for wave five").await;
    let other = claim(&store, &cfg, "voids test: the track brief for wave six").await;
    let edge = store
        .link(
            EdgeType::Supersedes,
            &other,
            &brief,
            Some("wave six replaces it"),
        )
        .await
        .expect("the mistaken edge");
    assert_eq!(
        status(&store, "claim_effective", &brief).await,
        "superseded"
    );

    let by = run(&store, "voids-brief").await;
    let voided = store
        .void_edges(
            EdgeType::Supersedes,
            &other,
            &brief,
            "wave six is a different track; it replaced nothing",
            &by,
        )
        .await
        .expect("void the edge");
    assert_eq!(voided.len(), 1);

    assert_eq!(status(&store, "claim_effective", &brief).await, "active");
    let believed = store
        .believe_about(
            "voids test track brief wave five",
            &Scope::all(),
            Budget::new(20_000),
        )
        .await
        .expect("believe");
    assert!(
        believed.items.iter().any(|b| b.id == brief.as_str()),
        "the restored brief is not believed"
    );

    // Nothing was deleted: the edge is still there, and history shows it with
    // its voiding, from either end.
    let (edges,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `edge` WHERE id = ?")
        .bind(edge.as_str())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(edges, 1, "voiding deleted the edge");
    for end in [&brief, &other] {
        let history = store.history_of(end, Budget::new(20_000)).await.unwrap();
        assert_eq!(history.items.len(), 1, "{end}: {:?}", history.items);
        let step = history.items[0].summary();
        assert!(step.contains("wave six replaces it"), "{step}");
        assert!(
            step.contains("VOIDED") && step.contains("it replaced nothing"),
            "{step}"
        );
    }
    assert_eq!(
        store.voiding_of(&edge).await.unwrap().as_deref(),
        Some("wave six is a different track; it replaced nothing")
    );

    // The neighbourhood still lists the edge, marked.
    let (_, hood) = store
        .neighbourhood(&brief, Budget::new(20_000))
        .await
        .unwrap();
    let row = hood
        .items
        .iter()
        .find(|n| n.etype == "supersedes")
        .expect("the voided edge is still listed");
    assert!(row.summary().contains("VOIDED"), "{}", row.summary());
}

/// Every view that derives a status skips a voided edge, not only the claim
/// view: an answer, a contradiction and a piece of evidence alike.
#[tokio::test]
async fn every_derived_read_ignores_a_voided_edge() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "voids-views").await;
    let by = run(&store, "voids-views").await;

    // A voided answer leaves its question open.
    let question = store
        .put_question(&Question {
            text: "voids test: which emulator image?".into(),
        })
        .await
        .unwrap();
    let wrong = claim(&store, &cfg, "voids test: the image is the one in CI").await;
    store
        .link(EdgeType::Answers, &wrong, &question, None)
        .await
        .unwrap();
    assert!(!is_open(&store, &question).await);
    store
        .void_edges(
            EdgeType::Answers,
            &wrong,
            &question,
            "it answers a different question",
            &by,
        )
        .await
        .unwrap();
    assert!(is_open(&store, &question).await);

    // A voided contradiction is no longer open.
    let a = claim(&store, &cfg, "voids test: the suite takes 9 minutes").await;
    let b = claim(&store, &cfg, "voids test: the suite takes 9 minutes cold").await;
    store
        .link(EdgeType::Contradicts, &a, &b, Some("they disagree"))
        .await
        .unwrap();
    assert!(contradicted(&store, &a).await);
    store
        .void_edges(
            EdgeType::Contradicts,
            &a,
            &b,
            "they agree; one adds a condition",
            &by,
        )
        .await
        .unwrap();
    assert!(!contradicted(&store, &a).await);

    // A voided measurement is no evidence.
    let m = store
        .put_measurement(&Measurement {
            metric: "voids_suite_minutes".into(),
            value: 9.0,
            units: "min".into(),
            n: Some(1),
            sigma: None,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::MeasuredBy, &a, &m, None)
        .await
        .unwrap();
    store
        .void_edges(
            EdgeType::MeasuredBy,
            &a,
            &m,
            "measured on the other branch",
            &by,
        )
        .await
        .unwrap();
    let evidence = store.evidence_for(&a, Budget::new(20_000)).await.unwrap();
    assert!(evidence.items.is_empty(), "{:?}", evidence.items);
}

/// What cannot be voided is refused, by the store and by the database alike:
/// a voiding (it is not an edge), provenance, an edge that is not there, and
/// a voiding without a reason or a writer.
#[tokio::test]
async fn what_cannot_be_voided_is_refused() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "voids-refused").await;
    let by = run(&store, "voids-refused").await;
    let a = claim(&store, &cfg, "voids test: refused, newer").await;
    let b = claim(&store, &cfg, "voids test: refused, older").await;
    let edge = store
        .link(EdgeType::Supersedes, &a, &b, Some("newer"))
        .await
        .unwrap();
    let voided = store
        .void_edges(EdgeType::Supersedes, &a, &b, "not newer", &by)
        .await
        .unwrap();

    // Through the store.
    let refused = |r: Result<Vec<vybelog_core::VoidId>, GraphError>| match r {
        Err(GraphError::Void(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let m = refused(
        store
            .void_edges(EdgeType::Supersedes, &b, &a, "the other way round", &by)
            .await,
    );
    assert!(m.contains("no `supersedes` edge"), "{m}");
    let m = refused(
        store
            .void_edges(EdgeType::ProducedBy, &a, &by, "wrong run", &by)
            .await,
    );
    assert!(m.contains("cannot be voided"), "{m}");
    let m = refused(
        store
            .void_edges(EdgeType::Supersedes, &a, &b, "   ", &by)
            .await,
    );
    assert!(m.contains("requires a reason"), "{m}");

    // In the database, whatever the caller. A voiding is not an edge, so one
    // naming a voiding has nothing to point at.
    let insert = |id: &'static str, edge_id: String, etype: &'static str, reason: &'static str| {
        let store = store.clone();
        let run = by.clone();
        async move {
            sqlx::query(
                "INSERT INTO `edge_void` (id, edge_id, etype, reason, run_id) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(edge_id)
            .bind(etype)
            .bind(reason)
            .bind(run.as_str())
            .execute(store.pool())
            .await
        }
    };
    assert!(
        insert(
            "vod-000000000001",
            voided[0].to_string(),
            "supersedes",
            "void the voiding"
        )
        .await
        .is_err(),
        "a voiding was voided"
    );
    // Provenance, even when the caller lies about the type it is voiding.
    let agent = store
        .put_agent(&vybelog_core::nodes::Agent {
            name: "voids-refused".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let ran_as = store
        .link(EdgeType::RanAs, &by, &agent, None)
        .await
        .unwrap();
    for etype in ["ran-as", "supersedes"] {
        assert!(
            insert("vod-000000000002", ran_as.to_string(), etype, "wrong")
                .await
                .is_err(),
            "provenance was voided as {etype}"
        );
    }
    // Lying about the voided edge's type is refused too.
    assert!(
        insert("vod-000000000003", edge.to_string(), "answers", "lie")
            .await
            .is_err(),
        "a voiding lied about the edge's type"
    );
    // And a blank reason.
    assert!(
        insert("vod-000000000004", edge.to_string(), "supersedes", "  ")
            .await
            .is_err(),
        "a voiding had no reason"
    );
}
