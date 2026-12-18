//! Answers kept until the graph changes: kept while nothing is written, and
//! read again after any write, a write that makes no Dolt commit included.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use sqlx::mysql::MySqlPool;
use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Decision, DecisionStatus, Run, RunMark};
use vybelog_core::track::TrackName;
use vybelog_graph::{GraphStore, Scope};

/// One test at a time: each writes, and a write moves the version every test
/// here reads.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn decision(store: &GraphStore, project: &str, track: &str, mark: RunMark, text: &str) {
    let id: NodeId = store
        .put_decision(&Decision {
            text: text.into(),
            rationale: "the plan".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let run = store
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
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
}

fn names(open: &[TrackName]) -> Vec<&str> {
    open.iter().map(TrackName::as_str).collect()
}

#[tokio::test]
async fn an_answer_is_kept_until_a_write() {
    let _one = ONE_AT_A_TIME.lock().await;
    let store = common::store().await;
    let asked = AtomicUsize::new(0);
    let ask = || async {
        asked.fetch_add(1, Ordering::SeqCst);
        Ok(42)
    };
    assert_eq!(store.remembered("k".into(), ask).await.unwrap(), 42);
    assert_eq!(store.remembered("k".into(), ask).await.unwrap(), 42);
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "kept while nothing changed"
    );

    decision(&store, "memo-kept", "kept", RunMark::Brief, "kept: brief").await;
    store.remembered("k".into(), ask).await.unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 2, "asked again after a write");
}

#[tokio::test]
async fn the_open_tracks_follow_each_write() {
    let _one = ONE_AT_A_TIME.lock().await;
    let store = common::store().await;
    let scope = Scope::project("memo-open".to_owned());
    decision(&store, "memo-open", "first", RunMark::Brief, "first: brief").await;
    assert_eq!(names(&store.open_tracks(&scope).await.unwrap()), ["first"]);
    // A clone shares what is kept.
    let clone = store.clone();
    decision(
        &clone,
        "memo-open",
        "second",
        RunMark::Brief,
        "second: brief",
    )
    .await;
    assert_eq!(
        names(&store.open_tracks(&scope).await.unwrap()),
        ["first", "second"]
    );
    decision(&store, "memo-open", "first", RunMark::Close, "first: done").await;
    assert_eq!(names(&clone.open_tracks(&scope).await.unwrap()), ["second"]);
    let (notes, _) = store.open_track_notes(&scope).await.unwrap();
    assert_eq!(
        notes.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        ["second"]
    );
}

/// A store over a caller's own pool commits nothing to Dolt, so the head does
/// not move; what it writes is still seen, because what is kept is keyed by the
/// working set.
#[tokio::test]
async fn a_write_with_no_dolt_commit_is_seen() {
    let _one = ONE_AT_A_TIME.lock().await;
    // Made and migrated by the shared store, then written through a pool of
    // our own.
    common::store().await;
    let url = format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    );
    let own = GraphStore::from_pool(MySqlPool::connect(&url).await.unwrap());
    let scope = Scope::project("memo-uncommitted".to_owned());
    decision(&own, "memo-uncommitted", "a", RunMark::Brief, "a: brief").await;
    assert_eq!(names(&own.open_tracks(&scope).await.unwrap()), ["a"]);

    let head = own.head_commit().await.unwrap();
    decision(&own, "memo-uncommitted", "b", RunMark::Brief, "b: brief").await;
    assert_eq!(own.head_commit().await.unwrap(), head, "no Dolt commit");
    assert_eq!(names(&own.open_tracks(&scope).await.unwrap()), ["a", "b"]);
}
