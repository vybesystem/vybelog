//! An outcome is written in one transaction, and what it writes does not grow
//! with the steps the rule already has.

mod common;

use std::collections::BTreeMap;

use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Decision, DecisionStatus};
use vybelog_core::track::TrackName;
use vybelog_graph::GraphStore;
use vybelog_graph::Scope;
use vybelog_graph::routing::outcomes::{Outcome, record, record_stopping_after, rule_record};

/// The tests share one database and count its rows, so they take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn rows(store: &GraphStore) -> (i64, i64, i64) {
    let one = |table: &'static str| async move {
        let n: (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM `{table}`"))
            .fetch_one(store.pool())
            .await
            .expect("a count");
        n.0
    };
    (one("node").await, one("edge").await, one("config_kv").await)
}

async fn anchor(store: &GraphStore) -> NodeId {
    store
        .put_decision(&Decision {
            text: "outcomes-tx: a brief".to_string(),
            rationale: "an anchor".to_string(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("an anchor")
}

fn outcome<'a>(
    track: &'a TrackName,
    measures: &'a BTreeMap<String, f64>,
    anchor: &'a NodeId,
    rule: &'a str,
    project: &'a str,
) -> Outcome<'a> {
    Outcome {
        track,
        project: Some(project),
        agent: "tester@1",
        harness: "claude-code",
        model: "sonnet",
        effort: None,
        verdict: "went fine",
        measures,
        rule,
        because: "A test rule. It has a second sentence.",
        version: 1,
        anchor,
        deadline: None,
    }
}

#[tokio::test]
async fn a_write_cut_short_at_any_point_leaves_nothing() {
    let _turn = TURN.lock().await;
    let store = common::store().await;
    let anchor = anchor(&store).await;
    let track = TrackName::parse("cut-short").unwrap();
    let measures: BTreeMap<String, f64> = [
        ("steps".to_string(), 7.0),
        ("wall_min".to_string(), 3.5),
        ("context_tokens".to_string(), 900.0),
    ]
    .into();
    let o = outcome(&track, &measures, &anchor, "cut-rule", "cutproj");
    // A first outcome, so the cut writes have an earlier claim to link to too.
    let first_track = TrackName::parse("cut-first").unwrap();
    let first = outcome(&first_track, &measures, &anchor, "cut-rule", "cutproj");
    record(&store, &first).await.expect("the first outcome");

    let before = rows(&store).await;
    let mut cut = 0;
    loop {
        match record_stopping_after(&store, &o, cut).await {
            Err(_) => {
                assert_eq!(
                    rows(&store).await,
                    before,
                    "a write stopped after {cut} writes left rows behind"
                );
                cut += 1;
            }
            Ok(_) => break,
        }
        assert!(cut < 100, "the write never finished");
    }
    // It has more than a handful of writes, and the whole of it did land.
    assert!(cut >= 10, "only {cut} writes");
    let after = rows(&store).await;
    assert!(
        after.0 > before.0 && after.1 > before.1,
        "{before:?} {after:?}"
    );
}

#[tokio::test]
async fn edges_added_do_not_grow_with_the_steps_before() {
    let _turn = TURN.lock().await;
    let store = common::store().await;
    let anchor = anchor(&store).await;
    let measures_of = |i: usize| -> BTreeMap<String, f64> {
        [
            ("steps".to_string(), 10.0 + i as f64),
            ("exit_failures".to_string(), (i % 3) as f64),
            ("wall_min".to_string(), 1.0 + i as f64),
        ]
        .into()
    };
    let mut added = Vec::new();
    let mut last = None;
    for i in 1..=30 {
        let track = TrackName::parse(&format!("grow-{i}")).unwrap();
        let measures = measures_of(i);
        let before = rows(&store).await;
        let started = std::time::Instant::now();
        let r = record(
            &store,
            &outcome(&track, &measures, &anchor, "grow-rule", "growproj"),
        )
        .await
        .expect("an outcome");
        let took = started.elapsed();
        // The time is reported, not asserted: it depends on the machine, and what
        // this test pins is the edges an outcome adds.
        println!("outcome {i}: {took:?}");
        let after = rows(&store).await;
        added.push((after.0 - before.0, after.1 - before.1));
        assert_eq!(r.n, i as u32, "n counts the steps of the rule");
        last = Some(r);
    }
    // Edges only: a Measurement with a value an earlier step had is the same
    // node, so the nodes added can differ by that.
    let edges: Vec<i64> = added.iter().map(|a| a.1).collect();
    assert_eq!(
        edges[1], edges[29],
        "the 30th outcome adds the edges the 2nd did, not more: {edges:?}"
    );
    assert!(edges[1..].iter().all(|e| *e == edges[1]), "{edges:?}");
    // `n` and the share that passed come out as the steps say: the steps with
    // no exit failure (i % 3 == 0) passed first time.
    let last = last.unwrap();
    assert_eq!(last.n, 30);
    assert_eq!(last.passed, 10);
    let record = rule_record(&store, &Scope::project("growproj"), "grow-rule")
        .await
        .expect("a read")
        .expect("the rule has a claim");
    assert_eq!((record.n, record.passed), (30, 10));
}

/// How many claims of `rule` are active in `project`.
async fn active_claims(store: &GraphStore, rule: &str, project: &str) -> i64 {
    let n: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM `claim_effective` ce WHERE ce.effective_status = 'active' \
          AND ce.`text` LIKE ? AND EXISTS (SELECT 1 FROM `edge` pb \
             JOIN `run` r ON r.id = pb.dst_id WHERE pb.etype = 'produced-by' \
              AND pb.src_id = ce.id AND r.project = ?)",
    )
    .bind(format!("rule {rule}:%"))
    .bind(project)
    .fetch_one(store.pool())
    .await
    .expect("a count");
    n.0
}

#[tokio::test]
async fn outcomes_recorded_at_once_for_one_rule_leave_one_active_claim() {
    let _turn = TURN.lock().await;
    let store = common::store().await;
    let anchor = anchor(&store).await;
    let writers = 6;
    for round in 0..2usize {
        let mut tasks = Vec::new();
        for i in 0..writers {
            let (store, anchor) = (store.clone(), anchor.clone());
            tasks.push(tokio::spawn(async move {
                let track = TrackName::parse(&format!("race-{round}-{i}")).unwrap();
                let measures: BTreeMap<String, f64> =
                    [("steps".to_string(), 3.0 + i as f64)].into();
                record(
                    &store,
                    &outcome(&track, &measures, &anchor, "race-rule", "raceproj"),
                )
                .await
                .expect("an outcome")
            }));
        }
        for t in tasks {
            t.await.expect("a writer");
        }
        assert_eq!(
            active_claims(&store, "race-rule", "raceproj").await,
            1,
            "round {round}: concurrent outcomes left more than one active claim"
        );
        let now = rule_record(&store, &Scope::project("raceproj"), "race-rule")
            .await
            .expect("a read")
            .expect("a claim");
        assert_eq!(
            now.n as usize,
            writers * (round + 1),
            "n counts every step, in either round"
        );
    }
}

#[tokio::test]
async fn an_outcome_ends_every_active_claim_a_race_left() {
    use vybelog_core::edge::EdgeType;
    use vybelog_core::node::ClaimKind;
    use vybelog_core::nodes::{Claim, ClaimStatus, Confidence, Config, Run};
    let _turn = TURN.lock().await;
    let store = common::store().await;
    let anchor = anchor(&store).await;
    // Two active claims of one rule, as two unlocked writers would leave.
    let cfg = store
        .put_config(&Config {
            name: "routing rule table".to_string(),
            values: vec![
                ("version".to_string(), "1".to_string()),
                ("project".to_string(), "healproj".to_string()),
            ],
        })
        .await
        .unwrap();
    for text in ["rule heal-rule: one.", "rule heal-rule: two."] {
        let id = store
            .put_claim(&Claim {
                text: text.to_string(),
                kind: ClaimKind::Finding,
                status: ClaimStatus::Active,
                config_id: cfg.clone(),
                confidence: Confidence {
                    n: Some(1),
                    metric: None,
                    value: Some(1.0),
                    sigma: None,
                    method: None,
                },
            })
            .await
            .unwrap();
        let run = store
            .put_run(&Run {
                started: chrono::Utc::now().to_rfc3339(),
                ended: None,
                image: "tests".to_string(),
                host: "tests".to_string(),
                project: Some("healproj".to_string()),
                track: None,
                mark: None,
            })
            .await
            .unwrap();
        store
            .link(EdgeType::ProducedBy, &id, &run, None)
            .await
            .unwrap();
    }
    assert_eq!(active_claims(&store, "heal-rule", "healproj").await, 2);
    let track = TrackName::parse("heal-1").unwrap();
    let measures: BTreeMap<String, f64> = [("steps".to_string(), 1.0)].into();
    record(
        &store,
        &outcome(&track, &measures, &anchor, "heal-rule", "healproj"),
    )
    .await
    .expect("an outcome");
    assert_eq!(active_claims(&store, "heal-rule", "healproj").await, 1);
}
