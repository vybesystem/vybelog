//! The status views were rewritten from a correlated `EXISTS` per row to one
//! grouped join per view, because Dolt took minutes over the first at the live
//! graph's size. The rewrite must keep the same rows, not only the same
//! counts: one row per node, whatever number of edges point at it, and the
//! same status, with voided edges counting for nothing on either path. This
//! builds the awkward cases and compares each view with the form it replaced.

mod common;

use std::collections::BTreeMap;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Decision, DecisionStatus, Question, Run,
};
use vybelog_graph::GraphStore;

const LIVE: &str = "`edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id";

/// The claim and decision status as the views computed it before the rewrite.
fn old_lifecycle(table: &str, alias: &str) -> String {
    format!(
        "SELECT {alias}.id, CASE
           WHEN EXISTS (SELECT 1 FROM {LIVE} WHERE e.etype = 'retracts' AND e.dst_id = {alias}.id AND e_v.edge_id IS NULL) THEN 'retracted'
           WHEN EXISTS (SELECT 1 FROM {LIVE} WHERE e.etype = 'supersedes' AND e.dst_id = {alias}.id AND e_v.edge_id IS NULL) THEN 'superseded'
           ELSE 'active' END AS effective_status
         FROM `{table}` {alias}"
    )
}

/// The question status as the view computed it before the rewrite.
const OLD_QUESTION: &str = "SELECT q.id, CASE WHEN EXISTS (
       SELECT 1 FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id
       WHERE e.etype = 'answers' AND e.dst_id = q.id AND e_v.edge_id IS NULL
         AND NOT EXISTS (SELECT 1 FROM `edge` x LEFT JOIN `edge_void` x_v ON x_v.edge_id = x.id
                          WHERE x.etype IN ('retracts', 'supersedes') AND x.dst_id = e.src_id
                            AND x_v.edge_id IS NULL)
     ) THEN 'answered' ELSE 'open' END AS effective_status
     FROM `question` q";

async fn claim(store: &GraphStore, cfg: &NodeId, text: &str) -> NodeId {
    store
        .put_claim(&Claim {
            text: format!("statusviews {text}"),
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
            text: format!("statusviews {text}"),
            rationale: "a case for the view test".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("write decision")
}

async fn question(store: &GraphStore, text: &str) -> NodeId {
    store
        .put_question(&Question {
            text: format!("statusviews {text}"),
        })
        .await
        .expect("write question")
}

async fn edge(store: &GraphStore, t: EdgeType, src: &NodeId, dst: &NodeId) {
    store.link(t, src, dst, Some("a case")).await.expect("link");
}

async fn void(store: &GraphStore, t: EdgeType, src: &NodeId, dst: &NodeId, by: &NodeId) {
    let n = store
        .void_edges(t, src, dst, "asserted by mistake", by)
        .await
        .expect("void");
    assert_eq!(n.len(), 1);
}

/// `(id, status)` for the ids given, and how many rows each id has.
async fn rows(store: &GraphStore, sql: &str, ids: &[&NodeId]) -> BTreeMap<String, Vec<String>> {
    let all: Vec<(String, String)> = sqlx::query_as(sql)
        .fetch_all(store.pool())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, status) in all {
        if ids.iter().any(|i| i.as_str() == id) {
            out.entry(id).or_default().push(status);
        }
    }
    out
}

#[tokio::test]
async fn the_joined_status_views_keep_the_rows_of_the_correlated_ones() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "statusviews").await;
    let by = store
        .put_run(&Run {
            started: "2026-10-29T09:00:00.000000+00:00".into(),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: "test-host-statusviews".into(),
            project: None,
            track: None,
            mark: None,
        })
        .await
        .expect("a run");

    // Claims (and the same for decisions): every combination the CASE orders.
    let plain = claim(&store, &cfg, "plain").await;
    let retracted = claim(&store, &cfg, "retracted").await;
    let twice = claim(&store, &cfg, "superseded twice").await;
    let both = claim(&store, &cfg, "retracted and superseded").await;
    let void_sup = claim(&store, &cfg, "superseded by a voided edge").await;
    let void_ret = claim(&store, &cfg, "retracted by a voided edge, superseded").await;
    let newer = claim(&store, &cfg, "newer").await;
    let newest = claim(&store, &cfg, "newest").await;
    edge(&store, EdgeType::Retracts, &newer, &retracted).await;
    edge(&store, EdgeType::Supersedes, &newer, &twice).await;
    edge(&store, EdgeType::Supersedes, &newest, &twice).await;
    edge(&store, EdgeType::Retracts, &newer, &both).await;
    edge(&store, EdgeType::Supersedes, &newest, &both).await;
    edge(&store, EdgeType::Supersedes, &newer, &void_sup).await;
    void(&store, EdgeType::Supersedes, &newer, &void_sup, &by).await;
    edge(&store, EdgeType::Retracts, &newer, &void_ret).await;
    void(&store, EdgeType::Retracts, &newer, &void_ret, &by).await;
    edge(&store, EdgeType::Supersedes, &newest, &void_ret).await;

    let d_plain = decision(&store, "plain").await;
    let d_twice = decision(&store, "superseded twice").await;
    let d_void = decision(&store, "superseded by a voided edge").await;
    let d_by_claim = decision(&store, "retracted by a claim").await;
    let d_newer = decision(&store, "newer").await;
    edge(&store, EdgeType::Supersedes, &d_newer, &d_twice).await;
    edge(&store, EdgeType::Supersedes, &newest, &d_twice).await;
    edge(&store, EdgeType::Supersedes, &d_newer, &d_void).await;
    void(&store, EdgeType::Supersedes, &d_newer, &d_void, &by).await;
    edge(&store, EdgeType::Retracts, &newer, &d_by_claim).await;

    // Questions: answered once, twice, by a fallen answer, by an answer whose
    // fall was voided, through a voided answer, and by one fallen and one not.
    let q_open = question(&store, "never answered").await;
    let q_once = question(&store, "answered once").await;
    let q_twice = question(&store, "answered twice").await;
    let q_fallen = question(&store, "answered by a superseded claim").await;
    let q_restored = question(&store, "answered by a claim whose superseding was voided").await;
    let q_voided = question(&store, "answered through a voided edge").await;
    let q_mixed = question(&store, "answered by a fallen and a standing answer").await;
    edge(&store, EdgeType::Answers, &plain, &q_once).await;
    edge(&store, EdgeType::Answers, &plain, &q_twice).await;
    edge(&store, EdgeType::Answers, &newest, &q_twice).await;
    edge(&store, EdgeType::Answers, &twice, &q_fallen).await;
    edge(&store, EdgeType::Answers, &void_sup, &q_restored).await;
    edge(&store, EdgeType::Answers, &plain, &q_voided).await;
    void(&store, EdgeType::Answers, &plain, &q_voided, &by).await;
    edge(&store, EdgeType::Answers, &retracted, &q_mixed).await;
    edge(&store, EdgeType::Answers, &d_plain, &q_mixed).await;

    let claims = [
        &plain, &retracted, &twice, &both, &void_sup, &void_ret, &newer, &newest,
    ];
    let decisions = [&d_plain, &d_twice, &d_void, &d_by_claim, &d_newer];
    let questions = [
        &q_open,
        &q_once,
        &q_twice,
        &q_fallen,
        &q_restored,
        &q_voided,
        &q_mixed,
    ];

    for (view, old, ids) in [
        ("claim_effective", old_lifecycle("claim", "c"), &claims[..]),
        (
            "decision_effective",
            old_lifecycle("decision", "d"),
            &decisions[..],
        ),
        (
            "question_effective",
            OLD_QUESTION.to_string(),
            &questions[..],
        ),
    ] {
        let new = rows(
            &store,
            &format!("SELECT id, effective_status FROM `{view}`"),
            ids,
        )
        .await;
        let was = rows(&store, &old, ids).await;
        assert_eq!(new.len(), ids.len(), "{view}: a node lost its row");
        assert!(
            new.values().all(|s| s.len() == 1),
            "{view}: a node has more than one row: {new:?}"
        );
        assert_eq!(new, was, "{view}: the rewrite changed a status");
    }

    // And the statuses are the ones the cases were built for.
    let status = |m: &BTreeMap<String, Vec<String>>, id: &NodeId| m[id.as_str()][0].clone();
    let c = rows(
        &store,
        "SELECT id, effective_status FROM `claim_effective`",
        &claims,
    )
    .await;
    for (id, want) in [
        (&plain, "active"),
        (&retracted, "retracted"),
        (&twice, "superseded"),
        (&both, "retracted"),
        (&void_sup, "active"),
        (&void_ret, "superseded"),
    ] {
        assert_eq!(status(&c, id), want, "{id}");
    }
    let q = rows(
        &store,
        "SELECT id, effective_status FROM `question_effective`",
        &questions,
    )
    .await;
    for (id, want) in [
        (&q_open, "open"),
        (&q_once, "answered"),
        (&q_twice, "answered"),
        (&q_fallen, "open"),
        (&q_restored, "answered"),
        (&q_voided, "open"),
        (&q_mixed, "answered"),
    ] {
        assert_eq!(status(&q, id), want, "{id}");
    }
}
