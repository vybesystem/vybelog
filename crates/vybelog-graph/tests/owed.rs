//! The owed register, recorded and resolved (docs/07).
//!
//! Each test works in a project of its own, so the numbering of one never
//! meets another's in the shared test database.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use vybelog_core::id::NodeId;
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Question, Run, RunMark,
};
use vybelog_core::{ClaimKind, EdgeType};
use vybelog_graph::owed::{self, OwedDraft, OwedState};
use vybelog_graph::pushes::PushState;
use vybelog_graph::{Budget, GraphError, GraphStore};

fn draft(text: &str) -> OwedDraft {
    OwedDraft {
        text: text.into(),
        areas: vec!["crate-a".into()],
        trigger: None,
        extra: Vec::new(),
    }
}

/// A run of `project`, at `started`, optionally in `track` with `mark`.
async fn run(
    store: &GraphStore,
    project: &str,
    track: Option<&str>,
    mark: Option<RunMark>,
    started: &str,
) -> NodeId {
    store
        .put_run(&Run {
            started: started.into(),
            ended: None,
            image: "owed-test".into(),
            host: "host".into(),
            project: Some(project.into()),
            track: track.map(str::to_owned),
            mark,
        })
        .await
        .unwrap()
}

/// A decision written as `mark` of `track` in `project`: a brief or a close.
async fn note(
    store: &GraphStore,
    project: &str,
    track: &str,
    mark: RunMark,
    text: &str,
    started: &str,
) -> NodeId {
    let id = store
        .put_decision(&Decision {
            text: text.into(),
            rationale: "owed test".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let r = run(store, project, Some(track), Some(mark), started).await;
    store
        .link(EdgeType::ProducedBy, &id, &r, None)
        .await
        .unwrap();
    id
}

async fn claim(store: &GraphStore, text: &str, values: Vec<(String, String)>) -> NodeId {
    let config_id = store
        .put_config(&Config {
            name: "owed test".into(),
            values,
        })
        .await
        .unwrap();
    store
        .put_claim(&Claim {
            text: text.into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id,
            confidence: Confidence::default(),
        })
        .await
        .unwrap()
}

async fn state(store: &GraphStore, project: &str, n: u32) -> OwedState {
    store
        .owed_item(project, n, false)
        .await
        .unwrap()
        .expect("the item exists")
        .state
}

/// Two writers at once get two different, consecutive numbers, and each
/// number names the item its writer recorded.
///
/// Each writer's first attempt at a number is held open for a moment, so the
/// two overlap and one of them must lose the race to Dolt and be tried again;
/// the count of races lost shows that it happened, rather than leaving it to
/// timing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_writers_get_distinct_consecutive_ids() {
    let project = "owed-race";
    let lost_before = owed::races_lost();
    owed::hold_numbering_for_tests(150);
    let start = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    // Collected, so both are spawned before either is awaited.
    let writers: Vec<_> = (0..2)
        .map(|w| {
            let start = start.clone();
            tokio::spawn(async move {
                let store = common::store().await;
                start.wait().await;
                let mut got = Vec::new();
                for i in 0..6 {
                    let rec = store
                        .record_owed(project, &draft(&format!("race: writer {w}, item {i}")))
                        .await
                        .expect("recorded");
                    got.push((rec.n, rec.id));
                }
                got
            })
        })
        .collect();
    let mut all = Vec::new();
    for w in writers {
        all.extend(w.await.unwrap());
    }
    owed::hold_numbering_for_tests(0);
    let mut numbers: Vec<u32> = all.iter().map(|(n, _)| *n).collect();
    numbers.sort_unstable();
    assert_eq!(
        numbers,
        (1..=12).collect::<Vec<_>>(),
        "not distinct and consecutive"
    );
    assert!(
        owed::races_lost() > lost_before,
        "the writers never collided, so the retry was not exercised"
    );
    let store = common::store().await;
    for (n, id) in &all {
        let found = store
            .resolve_owed(Some(project), &format!("OW-{n}"))
            .await
            .unwrap();
        assert_eq!(&found, id, "OW-{n} names another item");
    }
}

/// Recording the same item again is the same claim, and keeps its number.
#[tokio::test]
async fn the_same_item_recorded_again_keeps_its_id() {
    let store = common::store().await;
    let project = "owed-again";
    let first = store
        .record_owed(project, &draft("again: one gap"))
        .await
        .unwrap();
    let other = store
        .record_owed(project, &draft("again: another gap"))
        .await
        .unwrap();
    let again = store
        .record_owed(project, &draft("again: one gap"))
        .await
        .unwrap();
    assert!(first.new && other.new);
    assert!(!again.new, "the second recording was numbered anew");
    assert_eq!((again.n, again.id), (first.n, first.id));
    assert_eq!(other.n, first.n + 1);
    assert_eq!(
        store.owed_number(project, &other.id).await.unwrap(),
        Some(other.n)
    );
}

/// An id resolves bare in its project, or qualified from anywhere; an id that
/// names nothing is refused, saying so.
#[tokio::test]
async fn an_id_resolves_bare_or_qualified() {
    let store = common::store().await;
    let rec = store
        .record_owed("owed-resolve", &draft("resolve: a gap"))
        .await
        .unwrap();
    let id = format!("OW-{}", rec.n);
    assert_eq!(
        store.resolve_owed(Some("owed-resolve"), &id).await.unwrap(),
        rec.id
    );
    assert_eq!(
        store
            .resolve_owed(None, &format!("owed-resolve:{id}"))
            .await
            .unwrap(),
        rec.id
    );
    assert_eq!(
        store
            .resolve_owed(Some("owed-resolve"), rec.id.as_str())
            .await
            .unwrap(),
        rec.id
    );
    let missing = store.resolve_owed(Some("owed-resolve"), "OW-999").await;
    assert!(matches!(missing, Err(GraphError::Owed(_))), "{missing:?}");
}

/// An item is recorded on `main` only: a number taken on a branch would
/// conflict with `main`'s at the merge, and lose the branch's other writes.
#[tokio::test]
async fn an_item_is_not_recorded_on_a_branch() {
    let store = common::store().await;
    let branch = store.on_branch("owed-round", true).await.unwrap();
    let refused = branch
        .record_owed("owed-branch", &draft("branch: a gap"))
        .await;
    match refused {
        Err(GraphError::Owed(why)) => assert!(why.contains("main"), "{why}"),
        other => panic!("recorded on a branch: {other:?}"),
    }
}

/// A brief takes an item: it shows on the track. The track closes without
/// discharging it: it shows as returned, and open, naming the track.
#[tokio::test]
async fn an_item_taken_by_a_brief_is_returned_when_its_track_closes() {
    let store = common::store().await;
    let project = "owed-take";
    let rec = store
        .record_owed(project, &draft("take: a gap"))
        .await
        .unwrap();
    assert_eq!(state(&store, project, rec.n).await, OwedState::Open);

    let brief = note(
        &store,
        project,
        "take-t",
        RunMark::Brief,
        "take: brief",
        "2026-01-01T00:00:00Z",
    )
    .await;
    store
        .link(EdgeType::Takes, &brief, &rec.id, None)
        .await
        .expect("a brief takes it");
    assert_eq!(
        state(&store, project, rec.n).await,
        OwedState::OnTrack {
            tracks: vec!["take-t".into()]
        }
    );

    note(
        &store,
        project,
        "take-t",
        RunMark::Close,
        "take: closed",
        "2026-01-02T00:00:00Z",
    )
    .await;
    let item = store
        .owed_item(project, rec.n, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        item.state,
        OwedState::Returned {
            track: "take-t".into()
        }
    );
    assert!(item.state.is_open(), "a returned item is open");
}

/// A discharge naming a commit is done, and pushed or not as git says.
#[tokio::test]
async fn a_discharge_naming_a_commit_is_done_and_pushed_as_git_says() {
    let store = common::store().await;
    let project = "owed-done";
    let rec = store
        .record_owed(project, &draft("done: a gap"))
        .await
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let work = repo(root.path(), "crate-a");
    let sha = commit(&work, "the fix");
    let done = claim(
        &store,
        "done: fixed in crate-a",
        vec![
            ("repo".into(), work.to_string_lossy().into_owned()),
            ("branch".into(), "main".into()),
            ("commit".into(), sha.clone()),
        ],
    )
    .await;
    store
        .link(
            EdgeType::Supersedes,
            &done,
            &rec.id,
            Some("done in the fix"),
        )
        .await
        .unwrap();
    let pushed = |s: OwedState| match s {
        OwedState::Done { by, commit, pushed } => {
            assert_eq!(by, done);
            assert_eq!(commit.map(|c| c.commit), Some(sha.clone()));
            pushed
        }
        other => panic!("not done: {other:?}"),
    };
    let item = store
        .owed_item(project, rec.n, true)
        .await
        .unwrap()
        .unwrap();
    assert!(!item.state.is_open(), "a done item is not open");
    assert_eq!(pushed(item.state), Some(PushState::Pending));

    git(&work, &["push", "-q", "origin", "main"]);
    let item = store
        .owed_item(project, rec.n, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pushed(item.state), Some(PushState::Pushed));
    // Git is read only when asked.
    let item = store
        .owed_item(project, rec.n, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pushed(item.state), None);
}

/// Voiding a discharge reopens the item, and its history keeps the discharge.
#[tokio::test]
async fn voiding_the_discharge_reopens_the_item_with_its_history() {
    let store = common::store().await;
    let project = "owed-void";
    let rec = store
        .record_owed(project, &draft("void: a gap"))
        .await
        .unwrap();
    let done = claim(&store, "void: done, it seemed", Vec::new()).await;
    store
        .link(
            EdgeType::Supersedes,
            &done,
            &rec.id,
            Some("done, by mistake"),
        )
        .await
        .unwrap();
    assert!(matches!(
        state(&store, project, rec.n).await,
        OwedState::Done { .. }
    ));

    let r = run(&store, project, None, None, "2026-01-03T00:00:00Z").await;
    store
        .void_edges(EdgeType::Supersedes, &done, &rec.id, "it was not done", &r)
        .await
        .unwrap();
    assert_eq!(state(&store, project, rec.n).await, OwedState::Open);
    let history = store.history_of(&rec.id, Budget::default()).await.unwrap();
    let step = history
        .items
        .iter()
        .find(|s| s.newer_id == done.as_str())
        .expect("the discharge is still in the history");
    assert_eq!(step.voided.len(), 1, "the voiding is shown with it");
}

/// A closing decision and a replacement each show as such, and neither item is
/// on the open list any more.
#[tokio::test]
async fn a_closing_and_a_replacement_leave_the_open_list() {
    let store = common::store().await;
    let project = "owed-close";
    let closed = store
        .record_owed(project, &draft("close: a gap kept"))
        .await
        .unwrap();
    let merged = store
        .record_owed(project, &draft("close: a gap merged"))
        .await
        .unwrap();
    let stays = store
        .record_owed(project, &draft("close: a gap left open"))
        .await
        .unwrap();

    let decision = store
        .put_decision(&Decision {
            text: "close: kept as built".into(),
            rationale: "the user kept the gap".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    store
        .link(
            EdgeType::Retracts,
            &decision,
            &closed.id,
            Some("closed without a build"),
        )
        .await
        .unwrap();
    let by = store
        .record_owed(project, &draft("close: the merged gap, with more"))
        .await
        .unwrap();
    store
        .link(
            EdgeType::Supersedes,
            &by.id,
            &merged.id,
            Some("merged into the wider item"),
        )
        .await
        .unwrap();

    match state(&store, project, closed.n).await {
        OwedState::Closed { by, reason } => {
            assert_eq!(by, decision);
            assert_eq!(reason.as_deref(), Some("closed without a build"));
        }
        other => panic!("not closed: {other:?}"),
    }
    match state(&store, project, merged.n).await {
        OwedState::Replaced { by: into, .. } => assert_eq!(into, vec![by.n]),
        other => panic!("not replaced: {other:?}"),
    }
    let open: Vec<u32> = store
        .owed_items(project, false)
        .await
        .unwrap()
        .into_iter()
        .filter(|i| i.state.is_open())
        .map(|i| i.n)
        .collect();
    assert_eq!(open, vec![stays.n, by.n]);
}

/// An item waits while the question it waits on is open, and while the item it
/// waits on is not done; each wait lifts when its target resolves.
#[tokio::test]
async fn an_item_waits_until_what_it_waits_on_resolves() {
    let store = common::store().await;
    let project = "owed-wait";
    let first = store
        .record_owed(project, &draft("wait: the account"))
        .await
        .unwrap();
    let second = store
        .record_owed(project, &draft("wait: the live answer"))
        .await
        .unwrap();
    let question = store
        .put_question(&Question {
            text: "wait: will the user open the account?".into(),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::WaitsOn, &first.id, &question, None)
        .await
        .unwrap();
    store
        .link(EdgeType::WaitsOn, &second.id, &first.id, None)
        .await
        .unwrap();
    assert!(matches!(
        state(&store, project, first.n).await,
        OwedState::Waiting { .. }
    ));
    match state(&store, project, second.n).await {
        OwedState::Waiting { on } => assert_eq!(on, vec![format!("OW-{}", first.n)]),
        other => panic!("not waiting: {other:?}"),
    }

    let answer = claim(&store, "wait: the user opened it", Vec::new()).await;
    store
        .link(EdgeType::Answers, &answer, &question, None)
        .await
        .unwrap();
    assert_eq!(state(&store, project, first.n).await, OwedState::Open);
    assert!(matches!(
        state(&store, project, second.n).await,
        OwedState::Waiting { .. }
    ));

    let done = claim(&store, "wait: the account is in use", Vec::new()).await;
    store
        .link(EdgeType::Supersedes, &done, &first.id, Some("done"))
        .await
        .unwrap();
    assert_eq!(state(&store, project, second.n).await, OwedState::Open);
}

/// `takes` comes from a brief and goes to an owed item; `waits-on` comes from
/// an owed item. The database types the ends; the store checks the roles.
#[tokio::test]
async fn takes_and_waits_on_join_only_briefs_and_owed_items() {
    let store = common::store().await;
    let project = "owed-roles";
    let rec = store
        .record_owed(project, &draft("roles: a gap"))
        .await
        .unwrap();
    let plain = claim(&store, "roles: a plain finding", Vec::new()).await;
    let brief = note(
        &store,
        project,
        "roles-t",
        RunMark::Brief,
        "roles: brief",
        "2026-01-01T00:00:00Z",
    )
    .await;
    let decision = store
        .put_decision(&Decision {
            text: "roles: not a brief".into(),
            rationale: "a decision of no track".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let question = store
        .put_question(&Question {
            text: "roles: a question".into(),
        })
        .await
        .unwrap();

    for (etype, src, dst, what) in [
        (
            EdgeType::Takes,
            &decision,
            &rec.id,
            "a decision that is not a brief took an item",
        ),
        (
            EdgeType::Takes,
            &brief,
            &plain,
            "a brief took a claim that is not owed",
        ),
        (
            EdgeType::WaitsOn,
            &plain,
            &question,
            "a claim that is not owed waited",
        ),
    ] {
        match store.link(etype, src, dst, None).await {
            Err(GraphError::Owed(_)) => {}
            other => panic!("{what}: {other:?}"),
        }
    }
    store
        .link(EdgeType::Takes, &brief, &rec.id, None)
        .await
        .expect("a brief takes an item");
    store
        .link(EdgeType::WaitsOn, &rec.id, &question, None)
        .await
        .expect("an item waits");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository on `main` with one commit pushed to a bare upstream.
fn repo(root: &Path, name: &str) -> PathBuf {
    let bare = root.join(format!("{name}.git"));
    let work = root.join(name);
    std::fs::create_dir_all(&work).unwrap();
    git(
        root,
        &[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            bare.to_str().unwrap(),
        ],
    );
    git(&work, &["init", "-q", "--initial-branch=main"]);
    commit(&work, "base");
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    work.canonicalize().unwrap()
}

/// A new commit; its full hash.
fn commit(work: &Path, what: &str) -> String {
    std::fs::write(work.join("f.txt"), format!("{what}\n")).unwrap();
    git(work, &["add", "f.txt"]);
    git(work, &["commit", "-q", "-m", what]);
    git(work, &["rev-parse", "HEAD"])
}

/// Items with the same scope share one configuration; each still shows its
/// areas and trigger (the bulk read once gave them to the first item only).
#[tokio::test]
async fn items_with_the_same_scope_each_show_it() {
    let store = common::store().await;
    let project = "owed-shared-scope";
    let scope = |text: &str| OwedDraft {
        text: text.into(),
        areas: vec!["crate-a".into()],
        trigger: Some("with the next schema change".into()),
        extra: Vec::new(),
    };
    store
        .record_owed(project, &scope("shared: one"))
        .await
        .unwrap();
    store
        .record_owed(project, &scope("shared: two"))
        .await
        .unwrap();
    for item in store.owed_items(project, false).await.unwrap() {
        assert_eq!(item.areas, vec!["crate-a".to_owned()], "OW-{}", item.n);
        assert_eq!(
            item.trigger.as_deref(),
            Some("with the next schema change"),
            "OW-{}",
            item.n
        );
    }
}

/// Owed items and the register's discharges are not measurements: `weak`,
/// which lists claims on a thin sample or none, leaves them out.
#[tokio::test]
async fn weak_leaves_owed_work_out() {
    let store = common::store().await;
    let project = "owed-weak";
    let rec = store
        .record_owed(project, &draft("weak: a gap"))
        .await
        .unwrap();
    let cfg = store
        .put_config(&Config {
            name: vybelog_graph::owed::DONE_CONFIG.into(),
            values: Vec::new(),
        })
        .await
        .unwrap();
    let done = store
        .put_claim(&Claim {
            text: "weak: the gap, done".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg,
            confidence: Confidence::default(),
        })
        .await
        .unwrap();
    let weak = store
        .weak_claims(5, &vybelog_graph::Scope::all(), Budget::new(20_000))
        .await
        .unwrap();
    let ids: Vec<&str> = weak.items.iter().map(|c| c.id.as_str()).collect();
    assert!(
        !ids.contains(&rec.id.as_str()),
        "an owed item is listed as weak"
    );
    assert!(
        !ids.contains(&done.as_str()),
        "a discharge is listed as weak"
    );
}

/// `show` names the other items whose text cites the item, as a register's
/// rows cite each other in prose.
#[tokio::test]
async fn show_names_the_items_whose_text_cites_it() {
    let store = common::store().await;
    let project = "owed-cited";
    let a = store
        .record_owed(project, &draft("cited: the account"))
        .await
        .unwrap();
    let b = store
        .record_owed(
            project,
            &draft(&format!("cited: the live answer, once OW-{} is open", a.n)),
        )
        .await
        .unwrap();
    let c = store
        .record_owed(
            project,
            &draft(&format!("cited: the probe, after OW-{}0", a.n)),
        )
        .await
        .unwrap();
    let shown = store.owed_show_text(project, a.n).await.unwrap().unwrap();
    assert!(
        shown.contains(&format!("named in the text of: OW-{}", b.n)),
        "{shown}"
    );
    assert!(
        !shown.contains(&format!("OW-{}\n", c.n)) && !shown.contains(&format!("OW-{},", c.n)),
        "OW-{}0 is not OW-{}:\n{shown}",
        a.n,
        a.n
    );
}
