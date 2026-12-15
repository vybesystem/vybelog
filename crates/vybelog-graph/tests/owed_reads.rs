//! The owed register's reads (docs/07 §5.4, §7; Step 3's acceptance): a list
//! within its budget, the counts, and `resume` showing a track the items
//! that touch the repositories its brief names.

mod common;

use std::sync::Arc;

use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Decision, DecisionStatus, Run, RunMark};
use vybelog_core::track::TrackName;
use vybelog_graph::machine::{Machine, NoMachine};
use vybelog_graph::owed::{OwedDraft, OwedQuery};
use vybelog_graph::{Budget, GraphStore, Scope};

fn draft(text: &str, areas: &[&str]) -> OwedDraft {
    OwedDraft {
        text: text.into(),
        areas: areas.iter().map(|a| (*a).to_owned()).collect(),
        trigger: None,
        extra: Vec::new(),
    }
}

/// A brief of `track` in `project`, written at `started`.
async fn brief(
    store: &GraphStore,
    project: &str,
    track: &str,
    text: &str,
    started: &str,
) -> NodeId {
    let id = store
        .put_decision(&Decision {
            text: text.into(),
            rationale: "owed reads test".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: started.into(),
            ended: None,
            image: "owed-reads-test".into(),
            host: "host".into(),
            project: Some(project.into()),
            track: Some(track.into()),
            mark: Some(RunMark::Brief),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
    id
}

/// A list of more items than the budget allows returns the first page, the
/// count withheld, and the ids to drill into.
#[tokio::test]
async fn a_list_over_budget_is_a_page_with_the_rest_counted_and_named() {
    let store = common::store().await;
    let project = "owed-page";
    for i in 1..=60 {
        store
            .record_owed(
                project,
                &draft(
                    &format!("page: item {i}, a gap described at some length so lines cost what real ones do"),
                    &["crate-a"],
                ),
            )
            .await
            .unwrap();
    }
    let out = store
        .owed_list_text(project, &OwedQuery::parse(None), None, Budget::new(400))
        .await
        .unwrap();
    assert!(out.len() <= 400 * 4, "over budget: {} chars", out.len());
    assert!(out.contains("OW-60 [open]"), "newest first:\n{out}");
    assert!(
        !out.contains("OW-1 [open]"),
        "the oldest did not fit:\n{out}"
    );
    assert!(out.contains("withheld"), "{out}");
    assert!(
        out.contains("withheld ids: OW-"),
        "the withheld ids are named:\n{out}"
    );

    // A text filter narrows it; a whole page then fits.
    let one = store
        .owed_list_text(
            project,
            &OwedQuery::parse(Some("item 42,")),
            None,
            Budget::new(400),
        )
        .await
        .unwrap();
    assert!(one.contains("OW-42") && !one.contains("withheld"), "{one}");
}

/// The counts, one line per state; and a list by state word.
#[tokio::test]
async fn counts_and_states_are_read_by_word() {
    let store = common::store().await;
    let project = "owed-counts";
    let a = store
        .record_owed(project, &draft("counts: open", &[]))
        .await
        .unwrap();
    let b = store
        .record_owed(project, &draft("counts: done", &[]))
        .await
        .unwrap();
    let c = store
        .record_owed(project, &draft("counts: closed", &[]))
        .await
        .unwrap();
    let d = store
        .put_decision(&Decision {
            text: "counts: kept".into(),
            rationale: "kept".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::Retracts, &d, &c.id, Some("kept"))
        .await
        .unwrap();
    let done = store
        .record_owed(project, &draft("counts: the replacement", &[]))
        .await
        .unwrap();
    store
        .link(EdgeType::Supersedes, &done.id, &b.id, Some("folded in"))
        .await
        .unwrap();

    let counts = store.owed_counts(project).await.unwrap();
    assert_eq!(
        (counts.open, counts.closed, counts.replaced, counts.done),
        (2, 1, 1, 0)
    );
    let line = counts.line(project);
    assert!(
        line.contains("2 open") && line.contains("1 closed"),
        "{line}"
    );

    let closed = store
        .owed_list_text(
            project,
            &OwedQuery::parse(Some("closed")),
            None,
            Budget::default(),
        )
        .await
        .unwrap();
    assert!(closed.contains(&format!("OW-{}", c.n)), "{closed}");
    assert!(!closed.contains(&format!("OW-{} ", a.n)), "{closed}");
    let owed = store
        .owed_list_text(project, &OwedQuery::parse(None), None, Budget::default())
        .await
        .unwrap();
    assert!(
        owed.contains(&format!("OW-{}", a.n)) && !owed.contains(&format!("OW-{} ", c.n)),
        "{owed}"
    );
}

/// `resume` on a track whose brief names repository X shows the open items
/// that touch X, and not those that touch only Y; and every item its brief
/// takes, whatever it touches.
#[tokio::test]
async fn resume_shows_the_items_in_the_areas_its_brief_names() {
    let store = common::store().await;
    let project = "owed-resume";
    let x = store
        .record_owed(project, &draft("resume: in crate-x", &["crate-x"]))
        .await
        .unwrap();
    let y = store
        .record_owed(project, &draft("resume: in crate-y only", &["crate-y"]))
        .await
        .unwrap();
    let both = store
        .record_owed(project, &draft("resume: in both", &["crate-x", "crate-y"]))
        .await
        .unwrap();
    let taken = store
        .record_owed(project, &draft("resume: taken", &["crate-z"]))
        .await
        .unwrap();
    let b = brief(
        &store,
        project,
        "res-t",
        "BRIEF: fix the parser in crate-x, and nothing else.\n\n## constraints\n- tests first",
        "2026-01-01T00:00:00Z",
    )
    .await;
    store
        .link(EdgeType::Takes, &b, &taken.id, None)
        .await
        .unwrap();

    let machine: Arc<dyn Machine> = Arc::new(NoMachine);
    let scope = Scope::project(project.to_owned());
    let t = TrackName::parse("res-t").unwrap();
    let out = vybelog_graph::resume::resume(&store, &scope, &t, &machine, None, Budget::new(4000))
        .await
        .unwrap();
    let has = |n: u32| out.contains(&format!("[OW-{n} "));
    assert!(has(taken.n), "the taken item:\n{out}");
    assert!(
        has(x.n) && has(both.n),
        "the items touching crate-x:\n{out}"
    );
    assert!(!has(y.n), "an item touching only crate-y:\n{out}");
    assert!(
        out.contains(&format!("recall(query=\"node\", node_id=\"OW-{}\")", x.n)),
        "each line says how to read the item:\n{out}"
    );

    // The same, through the register's own read narrowed to the track.
    let listed = store
        .owed_list_text(
            project,
            &OwedQuery::parse(None),
            Some(&t),
            Budget::default(),
        )
        .await
        .unwrap();
    for n in [x.n, both.n, taken.n] {
        assert!(listed.contains(&format!("OW-{n} ")), "OW-{n}:\n{listed}");
    }
    assert!(!listed.contains(&format!("OW-{} ", y.n)), "{listed}");

    // A brief may name its areas outright, in its scope section.
    let t2 = TrackName::parse("res-u").unwrap();
    brief(
        &store,
        project,
        "res-u",
        "BRIEF: the reconciliation, which touches crate-x in passing.\n\n## scope\nareas: crate-y",
        "2026-01-01T00:00:00Z",
    )
    .await;
    let out = vybelog_graph::resume::resume(&store, &scope, &t2, &machine, None, Budget::new(4000))
        .await
        .unwrap();
    assert!(has_in(&out, y.n) && has_in(&out, both.n), "{out}");
    assert!(
        !has_in(&out, x.n),
        "the scope's areas replace the words of the brief:\n{out}"
    );
}

fn has_in(out: &str, n: u32) -> bool {
    out.contains(&format!("[OW-{n} "))
}
