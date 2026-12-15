//! The lock an outcome takes on its rule respects the caller's deadline, and
//! no connection goes back to the pool still holding it (docs/06 §8.4).

mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Decision, DecisionStatus};
use vybelog_core::track::TrackName;
use vybelog_graph::GraphStore;
use vybelog_graph::routing::outcomes::{
    Outcome, PANIC_HOLDING_LOCK, lock_name, record, rule_record,
};

/// The tests share a process-wide switch and a database: one at a time.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn anchor(store: &GraphStore) -> NodeId {
    store
        .put_decision(&Decision {
            text: "outcome-lock: a brief".to_string(),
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
    deadline: Option<Instant>,
) -> Outcome<'a> {
    Outcome {
        track,
        project: Some("lockproj"),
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
        deadline,
    }
}

async fn used_by(store: &GraphStore, name: &str) -> Option<i64> {
    let row: (Option<i64>,) = sqlx::query_as("SELECT IS_USED_LOCK(?)")
        .bind(name)
        .fetch_one(store.pool())
        .await
        .expect("is_used_lock");
    row.0
}

#[tokio::test]
async fn a_held_lock_gives_up_at_the_deadline_and_writes_nothing() {
    let _turn = TURN.lock().await;
    let store = common::store().await;
    let anchor = anchor(&store).await;
    let track = TrackName::parse("lock-held").unwrap();
    let measures: BTreeMap<String, f64> = [("steps".to_string(), 3.0)].into();
    let rule = "lock-held-rule";
    let name = lock_name(Some("lockproj"), rule);
    // Another connection holds the rule's lock.
    let mut holder = store.pool().acquire().await.expect("a connection");
    let got: (Option<i64>,) = sqlx::query_as("SELECT GET_LOCK(?, 0)")
        .bind(&name)
        .fetch_one(&mut *holder)
        .await
        .expect("held");
    assert_eq!(got.0, Some(1));

    let started = Instant::now();
    let o = outcome(
        &track,
        &measures,
        &anchor,
        rule,
        Some(started + Duration::from_millis(700)),
    );
    let err = record(&store, &o).await.expect_err("no lock, no write");
    let took = started.elapsed();
    eprintln!("outcome with a held lock and 700 ms: {took:?}: {err}");
    assert!(
        took < Duration::from_millis(1500),
        "waited {took:?} on a 700 ms deadline"
    );
    assert!(
        rule_record(&store, &vybelog_graph::Scope::project("lockproj"), rule)
            .await
            .expect("a read")
            .is_none(),
        "the outcome wrote a claim without the lock"
    );
    let steps: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `experiment` WHERE name = ?")
        .bind(format!("step {track}"))
        .fetch_one(store.pool())
        .await
        .expect("a count");
    assert_eq!(steps.0, 0, "an experiment was written");

    // Let go, and the same outcome is recorded.
    let _ = sqlx::query("SELECT RELEASE_LOCK(?)")
        .bind(&name)
        .fetch_one(&mut *holder)
        .await;
    drop(holder);
    record(&store, &outcome(&track, &measures, &anchor, rule, None))
        .await
        .expect("the lock is free again");
}

#[tokio::test]
async fn a_failure_between_the_lock_and_its_release_leaves_no_lock_held() {
    let _turn = TURN.lock().await;
    let store = common::store().await;
    let anchor = anchor(&store).await;
    let track = TrackName::parse("lock-panic").unwrap();
    let measures: BTreeMap<String, f64> = [("steps".to_string(), 3.0)].into();
    let rule = "lock-panic-rule";
    let name = lock_name(Some("lockproj"), rule);

    PANIC_HOLDING_LOCK.store(true, std::sync::atomic::Ordering::Relaxed);
    let s = store.clone();
    let (t, m, a) = (track.clone(), measures.clone(), anchor.clone());
    let joined = tokio::spawn(async move {
        let o = outcome(&t, &m, &a, "lock-panic-rule", None);
        record(&s, &o).await
    })
    .await;
    PANIC_HOLDING_LOCK.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(
        joined.is_err_and(|e| e.is_panic()),
        "the write did not panic"
    );

    // The server lets go when it notices the closed connection: a moment.
    let until = Instant::now() + Duration::from_secs(3);
    while used_by(&store, &name).await.is_some() && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        used_by(&store, &name).await,
        None,
        "a pooled connection still holds the rule's lock"
    );
    // And the rule can be written at once.
    let started = Instant::now();
    record(
        &store,
        &outcome(
            &track,
            &measures,
            &anchor,
            rule,
            Some(started + Duration::from_millis(700)),
        ),
    )
    .await
    .expect("the lock is free");
}
