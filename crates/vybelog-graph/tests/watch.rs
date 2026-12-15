//! What was written since a cursor, and whether a question has an answer.
//!
//! Nodes are written here as the server writes them — the node, then a run
//! that ran as an agent, then the node's `produced-by` edge — because a watch
//! reports exactly the `produced-by` edges added since its cursor.
//!
//! One test in this binary on purpose: a watch sees every write to the
//! database, so another test writing at the same time would show up in it.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Agent, Decision, DecisionStatus, Question, Run};
use vybelog_graph::{Budget, Cursor, GraphStore, Scope, WatchFilter};

/// Give `node` provenance: a run in `project`, ran-as `agent`.
async fn produced(store: &GraphStore, node: &NodeId, agent: &str, project: &str) {
    let agent = store
        .put_agent(&Agent {
            name: agent.into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: chrono_now(),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: format!("watch-{node}"),
            project: Some(project.into()),
            track: None,
            mark: None,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, node, &run, None)
        .await
        .unwrap();
}

/// An RFC 3339 time that sorts in write order, without a clock crate.
fn chrono_now() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("2026-10-18T09:{:02}:{:02}.000000+00:00", n / 60, n % 60)
}

async fn question(store: &GraphStore, text: &str, agent: &str, project: &str) -> NodeId {
    let id = store
        .put_question(&Question { text: text.into() })
        .await
        .unwrap();
    produced(store, &id, agent, project).await;
    id
}

async fn decision(store: &GraphStore, text: &str, agent: &str, project: &str) -> NodeId {
    let id = store
        .put_decision(&Decision {
            text: text.into(),
            rationale: "the coordinator decided".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    produced(store, &id, agent, project).await;
    id
}

fn ids(page: &vybelog_graph::watch::WatchPage) -> Vec<String> {
    page.items.iter().map(|w| w.id.clone()).collect()
}

#[tokio::test]
async fn a_watch_reports_each_write_once_in_order_and_an_answer_is_found() {
    let store = common::store().await;
    let all = WatchFilter::default();
    let big = Budget::new(20_000);

    // From the head, nothing yet.
    let start = store.watch_head().await.unwrap();
    let page = store.watch(&start, &Scope::all(), &all, big).await.unwrap();
    assert!(page.items.is_empty() && !page.more);
    assert_eq!(page.cursor, start);

    // Three writes by two agents in two projects.
    let q1 = question(&store, "watch test: which image?", "argon@b2", "atlas").await;
    let d1 = decision(&store, "watch test: the CI image", "coordinator", "atlas").await;
    let q2 = question(&store, "watch test: elsewhere?", "argon@b2", "other").await;

    let page = store.watch(&start, &Scope::all(), &all, big).await.unwrap();
    assert_eq!(
        ids(&page),
        vec![q1.to_string(), d1.to_string(), q2.to_string()]
    );
    let line = page.items[0].summary();
    assert!(
        line.starts_with(&format!("{q1} question by argon@b2 (atlas) 2026-10-18T09:")),
        "{line}"
    );
    assert!(line.ends_with(": watch test: which image?"), "{line}");
    let after = page.cursor.clone();
    assert!(matches!(after, Cursor::At(_)));

    // The cursor moves on: nothing is reported twice.
    let again = store.watch(&after, &Scope::all(), &all, big).await.unwrap();
    assert!(again.items.is_empty(), "{:?}", ids(&again));

    // Scoped by the writing run's project, and filtered by kind and writer,
    // the writer matched as `by_agent` matches it.
    let atlas = store
        .watch(&start, &Scope::project("atlas"), &all, big)
        .await
        .unwrap();
    assert_eq!(ids(&atlas), vec![q1.to_string(), d1.to_string()]);
    let questions = WatchFilter {
        kind: Some("question".into()),
        ..Default::default()
    };
    let page = store
        .watch(&start, &Scope::all(), &questions, big)
        .await
        .unwrap();
    assert_eq!(ids(&page), vec![q1.to_string(), q2.to_string()]);
    let by_argon = WatchFilter {
        agent: Some("Argon".into()),
        ..Default::default()
    };
    let page = store
        .watch(&start, &Scope::all(), &by_argon, big)
        .await
        .unwrap();
    assert_eq!(ids(&page), vec![q1.to_string(), q2.to_string()]);
    assert!(
        store
            .watch(
                &start,
                &Scope::all(),
                &WatchFilter {
                    kind: Some("message".into()),
                    ..Default::default()
                },
                big
            )
            .await
            .is_err()
    );

    // A reply too small for the window pins it and resumes where it stopped:
    // every write once, in order, then the head.
    let tiny = Budget::new(100);
    let mut cursor = start.clone();
    let mut seen = Vec::new();
    for _ in 0..10 {
        let page = store
            .watch(&cursor, &Scope::all(), &all, tiny)
            .await
            .unwrap();
        seen.extend(ids(&page));
        cursor = page.cursor;
        if !page.more {
            break;
        }
        assert!(matches!(cursor, Cursor::Within { .. }), "{cursor}");
    }
    assert_eq!(seen, vec![q1.to_string(), d1.to_string(), q2.to_string()]);
    assert_eq!(cursor, after);

    // A cursor round-trips through its text.
    let text = cursor.to_string();
    assert_eq!(text.parse::<Cursor>().unwrap(), cursor);

    // An answer: none yet, then the coordinator's decision, which a voiding
    // takes away again.
    assert_eq!(store.answers_to(&q1).await.unwrap().unwrap().items.len(), 0);
    store.link(EdgeType::Answers, &d1, &q1, None).await.unwrap();
    let answers = store.answers_to(&q1).await.unwrap().unwrap().items;
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].id, d1.to_string());
    assert_eq!(answers[0].via, "answers");
    assert_eq!(answers[0].text, "watch test: the CI image");
    assert_eq!(answers[0].writer.as_deref(), Some("coordinator"));
    let run = store
        .put_run(&Run {
            started: chrono_now(),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: "watch-void".into(),
            project: None,
            track: None,
            mark: None,
        })
        .await
        .unwrap();
    store
        .void_edges(
            EdgeType::Answers,
            &d1,
            &q1,
            "answers the other question",
            &run,
        )
        .await
        .unwrap();
    assert_eq!(store.answers_to(&q1).await.unwrap().unwrap().items.len(), 0);
    let missing = NodeId::parse("qst-0000000000ff").unwrap();
    assert!(store.answers_to(&missing).await.unwrap().is_none());

    // At most twenty answers come back, and the reader is told there were more.
    let busy = question(
        &store,
        "watch test: asked of everyone?",
        "argon@b2",
        "atlas",
    )
    .await;
    for n in 0..22 {
        let d = decision(
            &store,
            &format!("watch test: answer {n}"),
            "coordinator",
            "atlas",
        )
        .await;
        store
            .link(EdgeType::Answers, &d, &busy, None)
            .await
            .unwrap();
    }
    let answers = store.answers_to(&busy).await.unwrap().unwrap();
    assert_eq!(answers.items.len(), vybelog_graph::watch::ANSWERS_SHOWN);
    assert!(answers.more);

    // A cursor naming a commit this graph lacks is refused as a cursor, not
    // waited out as an outage: `follow` stops at once with the reason.
    let foreign: Cursor = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".parse().unwrap();
    let refused = store.watch(&foreign, &Scope::all(), &all, big).await;
    assert!(
        matches!(refused, Err(vybelog_graph::GraphError::Watch(ref m)) if m.contains("no commit")),
        "{refused:?}"
    );
    let followed = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        vybelog_graph::watch::follow(
            &store,
            foreign,
            &Scope::all(),
            &all,
            std::time::Duration::from_millis(100),
            |_| Ok(()),
        ),
    )
    .await
    .expect("follow kept retrying a cursor that can never work");
    assert!(followed.is_err());

    // A watch can start from a time: the last commit at or before it.
    let from_time = store
        .watch_from_time("2000-01-01T00:00:00Z")
        .await
        .err()
        .map(|e| e.to_string());
    assert!(from_time.is_some(), "nothing was committed in 2000");
    let far = store.watch_from_time("2999-01-01T00:00:00Z").await.unwrap();
    let page = store.watch(&far, &Scope::all(), &all, big).await.unwrap();
    assert!(page.items.is_empty(), "{:?}", ids(&page));
}
