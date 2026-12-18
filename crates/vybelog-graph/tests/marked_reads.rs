//! The track reads ask whether a note stands by joining the ids something
//! displaced, where they used to ask a correlated `NOT EXISTS` in the select
//! list, once per row. These tests hold the new query against the old one, word
//! for word, on a graph with every way a note can be displaced or restored, and
//! assert the same rows in the same order, at the usual cap and at one the
//! graph exceeds.
//!
//! One test: it lowers the process-wide cap part way through.

mod common;

use sqlx::Row;
use sqlx::mysql::MySqlPool;
use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Agent, Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Run, RunMark,
};
use vybelog_graph::GraphStore;
use vybelog_graph::tracks::{fetch_cap_rows, marked_sql, set_fetch_cap_for_tests};

/// The query the reads sent before, as it was: whether a note stands asked in
/// the select list, and again in the `WHERE` for standing notes only.
fn correlated_sql(
    table: &str,
    marks: &[RunMark],
    track: bool,
    project: bool,
    standing_only: bool,
) -> String {
    let standing = "NOT EXISTS (SELECT 1 FROM `edge` se LEFT JOIN `edge_void` sv ON sv.edge_id = se.id \
         WHERE se.etype IN ('retracts', 'supersedes') AND se.dst_id = n.id \
         AND sv.edge_id IS NULL)";
    let marks = marks
        .iter()
        .map(|m| format!("'{}'", m.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut clauses = String::new();
    if track {
        clauses.push_str(" AND r.track = ?");
    }
    if project {
        clauses.push_str(" AND r.project = ?");
    }
    if standing_only {
        clauses.push_str(&format!(" AND {standing}"));
    }
    format!(
        "SELECT n.id, r.track, r.mark, r.started AS written, n.`text`, a.name AS writer, \
                CASE WHEN {standing} THEN 'standing' ELSE 'displaced' END AS state \
           FROM `{table}` n \
           JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = n.id \
           JOIN `run` r ON r.id = pb.dst_id \
           LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id \
           LEFT JOIN `agent` a ON a.id = ra.dst_id \
          WHERE r.track IS NOT NULL AND r.mark IN ({marks}){clauses} \
          ORDER BY r.started DESC, n.id LIMIT {limit}",
        limit = fetch_cap_rows() + 1,
    )
}

type Rows = Vec<Vec<Option<String>>>;

async fn rows(pool: &MySqlPool, sql: &str, track: Option<&str>, project: Option<&str>) -> Rows {
    let mut q = sqlx::query(sql);
    if let Some(t) = track {
        q = q.bind(t);
    }
    if let Some(p) = project {
        q = q.bind(p);
    }
    q.fetch_all(pool)
        .await
        .unwrap_or_else(|e| panic!("{e}: {sql}"))
        .iter()
        .map(|r| {
            (0..7)
                .map(|i| r.try_get::<Option<String>, _>(i).expect("a text column"))
                .collect()
        })
        .collect()
}

/// A note of `track`: a decision, or a claim when `claim`, written by a Run
/// with `mark`, ran as `agent` when one is given.
async fn note(
    store: &GraphStore,
    claim: bool,
    text: &str,
    project: &str,
    track: &str,
    mark: RunMark,
    agent: Option<&NodeId>,
) -> NodeId {
    let id = if claim {
        let config = store
            .put_config(&Config {
                name: "marked-reads".into(),
                values: vec![("repo".into(), "demo".into())],
            })
            .await
            .unwrap();
        store
            .put_claim(&Claim {
                text: text.into(),
                kind: ClaimKind::Finding,
                status: ClaimStatus::Active,
                config_id: config,
                confidence: Confidence {
                    n: None,
                    metric: None,
                    value: None,
                    sigma: None,
                    method: None,
                },
            })
            .await
            .unwrap()
    } else {
        store
            .put_decision(&Decision {
                text: text.into(),
                rationale: "the plan".into(),
                status: DecisionStatus::Accepted,
            })
            .await
            .unwrap()
    };
    let run = run(store, project, track, mark).await;
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
    if let Some(a) = agent {
        store.link(EdgeType::RanAs, &run, a, None).await.unwrap();
    }
    id
}

async fn run(store: &GraphStore, project: &str, track: &str, mark: RunMark) -> NodeId {
    store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            ended: None,
            image: "tests".into(),
            host: "tests".into(),
            project: Some(project.into()),
            track: Some(track.into()),
            mark: Some(mark),
        })
        .await
        .unwrap()
}

/// Every way a note of a track can stand or not: superseded, retracted, both,
/// superseded by an edge since voided, written under two tracks, written twice
/// in one, with and without a writer; a closed track, a reopened one, and one
/// in another project.
async fn seed(store: &GraphStore) {
    use RunMark::{Brief, Close, Directive, Handoff};
    let who = store
        .put_agent(&Agent {
            name: "alpha-worker".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let a = Some(&who);
    let (claim, decision) = (true, false);

    let b1 = note(
        store,
        decision,
        "alpha: first brief",
        "p",
        "alpha",
        Brief,
        a,
    )
    .await;
    let h1 = note(store, claim, "alpha: handoff one", "p", "alpha", Handoff, a).await;
    let h2 = note(store, claim, "alpha: handoff two", "p", "alpha", Handoff, a).await;
    store
        .link(EdgeType::Supersedes, &h2, &h1, Some("next step"))
        .await
        .unwrap();
    let b2 = note(store, decision, "alpha: rebrief", "p", "alpha", Brief, a).await;
    store
        .link(EdgeType::Supersedes, &b2, &b1, Some("rebriefed"))
        .await
        .unwrap();
    note(
        store,
        decision,
        "alpha: stop and re-read",
        "p",
        "alpha",
        Directive,
        a,
    )
    .await;
    let h3 = note(
        store,
        claim,
        "alpha: handoff three",
        "p",
        "alpha",
        Handoff,
        None,
    )
    .await;
    store
        .link(EdgeType::Supersedes, &h3, &h2, Some("next step"))
        .await
        .unwrap();
    note(store, decision, "alpha: pause", "p", "alpha", Directive, a).await;
    let d3 = note(
        store,
        decision,
        "alpha: wrong directive",
        "p",
        "alpha",
        Directive,
        a,
    )
    .await;
    let withdraw = note(
        store,
        decision,
        "alpha: withdrawn",
        "p",
        "alpha",
        Directive,
        a,
    )
    .await;
    store
        .link(EdgeType::Retracts, &withdraw, &d3, Some("sent in error"))
        .await
        .unwrap();
    // Both retracted and superseded.
    store
        .link(EdgeType::Supersedes, &withdraw, &b1, Some("also replaced"))
        .await
        .unwrap();
    // A supersedes voided: handoff three stands again, beside four.
    let h4 = note(
        store,
        claim,
        "alpha: handoff four",
        "p",
        "alpha",
        Handoff,
        a,
    )
    .await;
    store
        .link(EdgeType::Supersedes, &h4, &h3, Some("next step"))
        .await
        .unwrap();
    let voider = run(store, "p", "alpha", Handoff).await;
    store
        .void_edges(EdgeType::Supersedes, &h4, &h3, "not a successor", &voider)
        .await
        .unwrap();
    // Written again in the same track, and under a second track.
    note(
        store,
        claim,
        "alpha: handoff four",
        "p",
        "alpha",
        Handoff,
        a,
    )
    .await;
    note(
        store,
        claim,
        "alpha: handoff four",
        "p",
        "beta",
        Handoff,
        None,
    )
    .await;

    note(store, decision, "beta: brief", "p", "beta", Brief, None).await;
    note(store, decision, "beta: done", "p", "beta", Close, a).await;

    note(store, decision, "gamma: brief", "p", "gamma", Brief, a).await;
    note(store, decision, "gamma: closed", "p", "gamma", Close, a).await;
    note(store, decision, "gamma: reopened", "p", "gamma", Brief, a).await;
    note(store, claim, "gamma: handoff", "p", "gamma", Handoff, None).await;

    note(store, decision, "delta: brief", "q", "delta", Brief, a).await;
    note(store, claim, "delta: handoff", "q", "delta", Handoff, a).await;
}

#[tokio::test]
async fn the_joined_reads_give_the_rows_the_correlated_ones_gave() {
    let store = common::store().await;
    seed(&store).await;
    // The test database `common::store` made, read as plain SQL.
    let pool = MySqlPool::connect(&format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    ))
    .await
    .unwrap();

    // What the reads ask for: the briefs and closes that decide a track, its
    // briefs, handoffs and directives, and its whole history.
    let reads: [(&str, &[RunMark]); 5] = [
        ("decision", &[RunMark::Brief, RunMark::Close]),
        ("decision", &[RunMark::Brief]),
        ("claim", &[RunMark::Handoff]),
        ("decision", &[RunMark::Directive]),
        (
            "decision",
            &[RunMark::Brief, RunMark::Close, RunMark::Directive],
        ),
    ];
    let tracks = [
        None,
        Some("alpha"),
        Some("beta"),
        Some("gamma"),
        Some("none"),
    ];
    let projects = [None, Some("p")];

    for cap in [fetch_cap_rows(), 2] {
        set_fetch_cap_for_tests(cap);
        let (mut compared, mut displaced, mut cut) = (0, 0, 0);
        for (table, marks) in reads {
            for track in tracks {
                for project in projects {
                    for standing_only in [true, false] {
                        let (t, p) = (track.is_some(), project.is_some());
                        let new = rows(
                            &pool,
                            &marked_sql(table, marks, t, p, standing_only),
                            track,
                            project,
                        )
                        .await;
                        let old = rows(
                            &pool,
                            &correlated_sql(table, marks, t, p, standing_only),
                            track,
                            project,
                        )
                        .await;
                        assert_eq!(
                            new, old,
                            "{table} {marks:?} track {track:?} project {project:?} \
                             standing only {standing_only} at cap {cap}"
                        );
                        compared += 1;
                        displaced += new
                            .iter()
                            .filter(|r| r[6].as_deref() == Some("displaced"))
                            .count();
                        cut += usize::from(new.len() > cap as usize);
                    }
                }
            }
        }
        assert_eq!(compared, 100);
        // The comparison is not vacuous: displaced notes were read, and at the
        // lowered cap some reads were cut.
        assert!(displaced > 0, "no displaced note was read at cap {cap}");
        if cap == 2 {
            assert!(cut > 0, "no read was cut at cap 2");
        }
    }
}
