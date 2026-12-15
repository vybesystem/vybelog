//! Behaviour the first real project to use the graph showed was missing.
//!
//! The acceptance tests reconstruct the incident the graph was designed for.
//! These reconstruct how it was then actually used: one orchestrator and many
//! subagents, several projects in one graph, decisions as the unit of handoff,
//! and ids cited from code long after the belief behind them had moved on.
//! Each test names the observation it guards against.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Agent, Claim, ClaimStatus, Confidence, Decision, DecisionStatus, Question, Run,
};
use vybelog_graph::{Budget, GraphStore, Scope};

/// A budget no fixture here can exhaust.
fn wide() -> Budget {
    Budget::new(20_000)
}

async fn claim(store: &GraphStore, cfg: &NodeId, text: &str, confidence: Confidence) -> NodeId {
    store
        .put_claim(&Claim {
            text: text.into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg.clone(),
            confidence,
        })
        .await
        .expect("write claim")
}

async fn decision(store: &GraphStore, text: &str, rationale: &str) -> NodeId {
    store
        .put_decision(&Decision {
            text: text.into(),
            rationale: rationale.into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .expect("write decision")
}

/// Record that `agent` wrote `nodes` at `started`, for `project`.
async fn written(
    store: &GraphStore,
    nodes: &[&NodeId],
    agent: &str,
    started: &str,
    project: Option<&str>,
) {
    let agent = store
        .put_agent(&Agent {
            name: agent.into(),
            capabilities: vec![],
        })
        .await
        .expect("write agent");
    let run = store
        .put_run(&Run {
            started: started.into(),
            ended: None,
            image: "usage-test".into(),
            host: "localhost".into(),
            project: project.map(str::to_owned),
            track: None,
            mark: None,
        })
        .await
        .expect("write run");
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .expect("ran-as");
    for node in nodes {
        store
            .link(EdgeType::ProducedBy, node, &run, None)
            .await
            .expect("produced-by");
    }
}

fn ids<T>(items: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
    items.iter().map(|i| id(i).to_string()).collect()
}

/// Decisions and questions were reachable only by id: `believe` matched claim
/// text alone, so a search for something only a decision recorded came back
/// empty while the decision sat in the graph.
#[tokio::test]
async fn believe_finds_decisions_and_open_questions_too() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "kinds").await;
    let c = claim(
        &store,
        &cfg,
        "kindsprobe: the payout queue drains in order",
        Confidence::default(),
    )
    .await;
    let d = decision(
        &store,
        "kindsprobe: every write goes through console-api",
        "the user's answer to Q1 of the survey",
    )
    .await;
    let q = store
        .put_question(&Question {
            text: "kindsprobe: which entity is the data controller?".into(),
        })
        .await
        .unwrap();

    let found = store
        .believe_about("kindsprobe", &Scope::all(), wide())
        .await
        .unwrap();
    let got = ids(&found.items, |b| &b.id);
    for (id, what) in [(&c, "claim"), (&d, "decision"), (&q, "question")] {
        assert!(got.contains(&id.to_string()), "the {what} was not found");
    }

    // A decision is found by its rationale as well as its text.
    let by_rationale = store
        .believe_about("kindsprobe survey", &Scope::all(), wide())
        .await
        .unwrap();
    assert_eq!(ids(&by_rationale.items, |b| &b.id), vec![d.to_string()]);

    // An answered question is no longer something to be told about.
    store
        .link(EdgeType::Answers, &c, &q, None)
        .await
        .expect("answers");
    let after = store
        .believe_about("kindsprobe controller", &Scope::all(), wide())
        .await
        .unwrap();
    assert!(
        after.items.is_empty(),
        "an answered question was still listed"
    );
}

/// A subject was one substring, so two words found only that exact phrase, and
/// the match followed the column's collation rather than the reader's intent.
#[tokio::test]
async fn believe_matches_every_word_in_any_case() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "words").await;
    let both = claim(
        &store,
        &cfg,
        "wordsprobe: a rejected Payout keeps its reason on the profile",
        Confidence::default(),
    )
    .await;
    claim(
        &store,
        &cfg,
        "wordsprobe: the payout queue drains in order",
        Confidence::default(),
    )
    .await;

    // The words are apart in the text, in another order and another case.
    let found = store
        .believe_about("WORDSPROBE reason payout", &Scope::all(), wide())
        .await
        .unwrap();
    assert_eq!(ids(&found.items, |b| &b.id), vec![both.to_string()]);
}

/// Results were ordered by `n`, which put the same rows first for good; the
/// reader wanted what had been written last.
#[tokio::test]
async fn believe_returns_the_newest_first() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "newest").await;
    let old = claim(&store, &cfg, "newestprobe one", Confidence::default()).await;
    let new = decision(&store, "newestprobe two", "decided later").await;
    let undated = claim(
        &store,
        &cfg,
        "newestprobe three, with a large n",
        Confidence {
            n: Some(1_000_000),
            ..Confidence::default()
        },
    )
    .await;
    written(&store, &[&old], "a", "2026-10-01T10:00:00+00:00", None).await;
    written(&store, &[&new], "a", "2026-10-08T10:00:00+00:00", None).await;

    let found = store
        .believe_about("newestprobe", &Scope::all(), wide())
        .await
        .unwrap();
    assert_eq!(
        ids(&found.items, |b| &b.id),
        vec![new.to_string(), old.to_string(), undated.to_string()],
        "expected newest first with the undated node last, whatever its n"
    );
    assert!(found.items[0].summary().contains("2026-10-08"));
}

/// One graph served three projects and a session in one was briefed with
/// another's beliefs.
#[tokio::test]
async fn a_scoped_read_sees_only_its_own_project() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "scope").await;
    let ours = claim(&store, &cfg, "scopeprobe ours", Confidence::default()).await;
    let theirs = claim(&store, &cfg, "scopeprobe theirs", Confidence::default()).await;
    let shared = claim(&store, &cfg, "scopeprobe shared", Confidence::default()).await;
    let untagged = claim(&store, &cfg, "scopeprobe untagged", Confidence::default()).await;
    written(
        &store,
        &[&ours, &shared],
        "a",
        "2026-10-02T00:00:00+00:00",
        Some("ours"),
    )
    .await;
    written(
        &store,
        &[&theirs, &shared],
        "b",
        "2026-10-03T00:00:00+00:00",
        Some("theirs"),
    )
    .await;
    written(&store, &[&untagged], "c", "2026-10-04T00:00:00+00:00", None).await;

    let scoped = store
        .believe_about("scopeprobe", &Scope::project("ours"), wide())
        .await
        .unwrap();
    let mut got = ids(&scoped.items, |b| &b.id);
    got.sort();
    let mut want = vec![ours.to_string(), shared.to_string()];
    want.sort();
    assert_eq!(got, want, "a finding two projects reached belongs to both");

    let everything = store
        .believe_about("scopeprobe", &Scope::all(), wide())
        .await
        .unwrap();
    assert_eq!(everything.items.len(), 4);

    // The weak read filters through the same clause (an uncorrelated `IN`
    // since the scoped form took seconds at the live graph's size): the same
    // rows, a shared node in both projects, an untagged one in neither.
    let weak = store
        .weak_claims(5, &Scope::project("ours"), wide())
        .await
        .unwrap();
    let mut got: Vec<String> = ids(&weak.items, |c| &c.id)
        .into_iter()
        .filter(|id| {
            [&ours, &theirs, &shared, &untagged]
                .iter()
                .any(|n| n.to_string() == *id)
        })
        .collect();
    got.sort();
    assert_eq!(got, want, "the weak read keeps to the project too");

    // The same boundary holds for "what did that agent conclude".
    let by_agent = store
        .concluded_by("b", None, &Scope::project("ours"), wide())
        .await
        .unwrap();
    assert!(
        by_agent.items.is_empty(),
        "another project's agent of the same name leaked into a scoped read"
    );
    let by_agent = store
        .concluded_by("b", None, &Scope::project("theirs"), wide())
        .await
        .unwrap();
    assert_eq!(by_agent.items.len(), 2);
}

/// `history` walked only backwards, so it answered "nothing has displaced that
/// node" for a node that had been displaced, which is the node a reader
/// following a citation is holding. It also joined on `claim`, so a decision's
/// history was always empty.
#[tokio::test]
async fn history_reads_both_ways_and_for_decisions() {
    let store = common::store().await;
    let first = decision(&store, "historyprobe: retain for 30 days", "initial").await;
    let second = decision(&store, "historyprobe: retain for 14 days", "regulation").await;
    let third = decision(&store, "historyprobe: retain for 7 days", "the user").await;
    store
        .link(
            EdgeType::Supersedes,
            &second,
            &first,
            Some("reg. 12 says 14"),
        )
        .await
        .unwrap();
    store
        .link(
            EdgeType::Supersedes,
            &third,
            &second,
            Some("the user chose 7"),
        )
        .await
        .unwrap();

    // From the oldest: everything that displaced it, newest displacement first.
    let from_first = store.history_of(&first, wide()).await.unwrap();
    let steps: Vec<_> = from_first
        .items
        .iter()
        .map(|h| (h.newer_id.clone(), h.older_id.clone()))
        .collect();
    assert_eq!(
        steps,
        vec![
            (third.to_string(), second.to_string()),
            (second.to_string(), first.to_string()),
        ]
    );
    assert!(from_first.items[1].older_text.contains("30 days"));
    assert_eq!(from_first.items[0].reason, "the user chose 7");

    // From the middle: what displaced it, then what it displaced.
    let from_second = store.history_of(&second, wide()).await.unwrap();
    assert_eq!(from_second.items.len(), 2);
    assert_eq!(from_second.items[0].newer_id, third.to_string());
    assert_eq!(from_second.items[1].older_id, first.to_string());

    // What displaced it and why come before what it used to say, which is the
    // part a tight budget can cut.
    let rendered = from_second.items[0].summary();
    assert!(
        rendered.starts_with(&format!(
            "[{second}] superseded by [{third}]: the user chose 7"
        )),
        "{rendered}"
    );
}

/// Ids are cited from code and commit messages, where nothing marks one as
/// retired: 26 of the ids cited in the first project's files had been
/// superseded. Whoever follows a citation must be told on the node itself.
#[tokio::test]
async fn a_node_says_what_state_it_is_in() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "state").await;
    let old = decision(&store, "stateprobe: ops approve payouts", "first pass").await;
    let new = decision(&store, "stateprobe: ops approve both", "user answer").await;
    store
        .link(EdgeType::Supersedes, &new, &old, Some("scope widened"))
        .await
        .unwrap();
    written(
        &store,
        &[&old],
        "planner",
        "2026-10-04T09:00:00+00:00",
        Some("state"),
    )
    .await;

    let (brief, hood) = store.neighbourhood(&old, wide()).await.unwrap();
    let brief = brief.expect("the node exists");
    assert_eq!(brief.state[0], "superseded");
    assert!(
        brief.state[1].contains("by planner") && brief.state[1].contains("(state)"),
        "{:?}",
        brief.state
    );
    assert_eq!(
        brief.detail,
        vec!["because: first pass".to_string()],
        "a decision's rationale was not shown"
    );
    // The state is on the first line, ahead of the label: a reply is cut from
    // the end, and a label can outrun the whole budget.
    let rendered = brief.summary();
    let first = rendered.lines().next().unwrap();
    assert!(first.contains("superseded"), "{first}");
    assert!(
        !first.contains("ops approve"),
        "the label led the state: {first}"
    );
    // The edge that retired it leads, ahead of the bookkeeping.
    assert_eq!(hood.items[0].etype, "supersedes");
    assert_eq!(hood.items.last().unwrap().etype, "produced-by");

    let c = claim(
        &store,
        &cfg,
        "stateprobe: p95 is 9.7 ms",
        Confidence {
            n: Some(1221),
            metric: Some("commit_to_client_p95_ms".into()),
            value: Some(9.7),
            sigma: None,
            method: Some("loadtest".into()),
        },
    )
    .await;
    let brief = store.node_brief(&c).await.unwrap().unwrap();
    assert_eq!(
        brief.state,
        vec!["finding, active; n=1221; commit_to_client_p95_ms = 9.7".to_string()]
    );
    assert_eq!(brief.detail, vec!["method: loadtest".to_string()]);
}

/// A neighbourhood never loses the edge that retired its node to the budget,
/// however many supporting claims crowd in beside it.
#[tokio::test]
async fn a_tight_budget_keeps_the_lifecycle_edge() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "tight").await;
    let old = decision(&store, "tightprobe old", "r").await;
    for i in 0..12 {
        let c = claim(
            &store,
            &cfg,
            &format!("tightprobe support {i}: {}", "padding ".repeat(60)),
            Confidence::default(),
        )
        .await;
        store
            .link(EdgeType::Supports, &c, &old, None)
            .await
            .unwrap();
    }
    let new = decision(&store, "tightprobe new", "r").await;
    store
        .link(EdgeType::Supersedes, &new, &old, Some("replaced"))
        .await
        .unwrap();

    let (_, hood) = store.neighbourhood(&old, Budget::new(300)).await.unwrap();
    assert_eq!(hood.items[0].etype, "supersedes");
    assert!(
        !hood.elided_ids.is_empty(),
        "the fixture was meant to overflow the budget"
    );
}

/// `n` is a sample size only where something was measured. The briefing
/// flagged every claim with a small or absent `n` as thin evidence, which was
/// most of the graph: claims established by reading code have no sample.
#[tokio::test]
async fn only_measurements_can_be_thin() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "thin").await;
    let unmeasured = claim(
        &store,
        &cfg,
        "thinprobe: cp is aliased to cp -i",
        Confidence {
            n: Some(1),
            method: Some("observed once".into()),
            ..Confidence::default()
        },
    )
    .await;
    let measured = |n| Confidence {
        n: Some(n),
        metric: Some("render_ms".into()),
        value: Some(23.1),
        sigma: None,
        method: None,
    };
    let thin = claim(&store, &cfg, "thinprobe: render is 23 ms", measured(3)).await;
    let solid = claim(
        &store,
        &cfg,
        "thinprobe: render is 23 ms, again",
        measured(40),
    )
    .await;
    written(
        &store,
        &[&unmeasured, &thin, &solid],
        "a",
        "2026-10-05T00:00:00+00:00",
        Some("thin"),
    )
    .await;

    let found = store
        .thin_measurements(5, &Scope::project("thin"), wide())
        .await
        .unwrap();
    assert_eq!(ids(&found.items, |c| &c.id), vec![thin.to_string()]);

    // The query itself is unchanged: an unquantified belief is still weak.
    let weak = store
        .weak_claims(5, &Scope::project("thin"), wide())
        .await
        .unwrap();
    let mut got = ids(&weak.items, |c| &c.id);
    got.sort();
    let mut want = vec![unmeasured.to_string(), thin.to_string()];
    want.sort();
    assert_eq!(got, want);
}

/// Forty-two questions were open and the briefing never mentioned one.
#[tokio::test]
async fn open_questions_are_listed_newest_first() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "questions").await;
    let ask = |text: &str| Question { text: text.into() };
    let older = store
        .put_question(&ask("questionprobe older?"))
        .await
        .unwrap();
    let newer = store
        .put_question(&ask("questionprobe newer?"))
        .await
        .unwrap();
    let answered = store
        .put_question(&ask("questionprobe answered?"))
        .await
        .unwrap();
    written(
        &store,
        &[&older, &answered],
        "a",
        "2026-10-01T00:00:00+00:00",
        Some("questions"),
    )
    .await;
    written(
        &store,
        &[&newer],
        "a",
        "2026-10-02T00:00:00+00:00",
        Some("questions"),
    )
    .await;
    let answer = claim(&store, &cfg, "questionprobe: yes", Confidence::default()).await;
    store
        .link(EdgeType::Answers, &answer, &answered, None)
        .await
        .unwrap();

    let open = store
        .open_questions(&Scope::project("questions"), wide())
        .await
        .unwrap();
    assert_eq!(
        ids(&open.items, |q| &q.id),
        vec![newer.to_string(), older.to_string()]
    );
}

/// At `VARCHAR(191)` one write in twelve was refused: agents describe how a
/// claim was established in a sentence, sometimes several.
#[tokio::test]
async fn a_method_may_be_a_paragraph() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "method").await;
    let method = "full suite, scratch mutants, live probes; ".repeat(40);
    let id = claim(
        &store,
        &cfg,
        "methodprobe",
        Confidence {
            method: Some(method.clone()),
            ..Confidence::default()
        },
    )
    .await;
    let (stored,): (String,) = sqlx::query_as("SELECT method FROM `claim` WHERE id = ?")
        .bind(id.as_str())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(stored, method);
}

/// A question is answered only while a claim that answers it still stands.
///
/// The view that decides this was rewritten to read the edges directly, so
/// the rule it shares with `claim_effective` is pinned here: a superseded or
/// retracted answer reopens the question, and one standing answer among
/// several keeps it closed.
#[tokio::test]
async fn a_question_reopens_when_its_only_answer_falls() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "reopen").await;
    let status = |q: NodeId| {
        let store = store.clone();
        async move {
            let (status,): (String,) =
                sqlx::query_as("SELECT effective_status FROM `question_effective` WHERE id = ?")
                    .bind(q.as_str())
                    .fetch_one(store.pool())
                    .await
                    .unwrap();
            status
        }
    };
    let q = store
        .put_question(&Question {
            text: "reopenprobe: does the pin hold?".into(),
        })
        .await
        .unwrap();
    assert_eq!(status(q.clone()).await, "open");

    let yes = claim(&store, &cfg, "reopenprobe: yes", Confidence::default()).await;
    store.link(EdgeType::Answers, &yes, &q, None).await.unwrap();
    assert_eq!(status(q.clone()).await, "answered");

    // The answer is superseded by a claim that does not answer the question.
    let unsure = claim(&store, &cfg, "reopenprobe: unclear", Confidence::default()).await;
    store
        .link(
            EdgeType::Supersedes,
            &unsure,
            &yes,
            Some("the run was mislabelled"),
        )
        .await
        .unwrap();
    assert_eq!(status(q.clone()).await, "open");

    // Two answers, one retracted: still answered by the one that stands.
    let no = claim(&store, &cfg, "reopenprobe: no", Confidence::default()).await;
    let also_no = claim(
        &store,
        &cfg,
        "reopenprobe: no, repeated",
        Confidence::default(),
    )
    .await;
    store.link(EdgeType::Answers, &no, &q, None).await.unwrap();
    store
        .link(EdgeType::Answers, &also_no, &q, None)
        .await
        .unwrap();
    store
        .link(EdgeType::Retracts, &unsure, &also_no, Some("duplicate run"))
        .await
        .unwrap();
    assert_eq!(status(q.clone()).await, "answered");
}

/// `by_agent` returned nothing for every name a model tried, because the name
/// it needed was one it had no way to know. A write is now attributed to
/// `<role>@<id>`, and the asker has one half or the other: a parent holds the
/// id of the subagent it spawned and the description it spawned it with, and
/// "what did the verifiers conclude" names the words every such role starts
/// with.
#[tokio::test]
async fn by_agent_matches_either_half_of_a_name() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "halves").await;
    let mut written_by = Vec::new();
    for (agent, when) in [
        ("verifier@a11aa11aa11aa11a1", "2026-10-06T10:00:00+00:00"),
        ("verifier@b22bb22bb22bb22b2", "2026-10-06T11:00:00+00:00"),
        ("implementer@c33cc33cc33cc33c3", "2026-10-06T12:00:00+00:00"),
        // A role name an orchestrator chose, with no id half at all.
        ("halvesprobe-planner", "2026-10-06T13:00:00+00:00"),
        // Roles as the identity hook spells a spawn's description.
        (
            "verify-dispatch@d44dd44dd44dd44d4",
            "2026-10-06T14:00:00+00:00",
        ),
        (
            "verify-release-3@e55ee55ee55ee55e5",
            "2026-10-06T15:00:00+00:00",
        ),
    ] {
        let id = claim(
            &store,
            &cfg,
            &format!("halvesprobe: written by {agent}"),
            Confidence::default(),
        )
        .await;
        written(&store, &[&id], agent, when, Some("halves")).await;
        written_by.push(id.to_string());
    }
    let scope = Scope::project("halves");
    let by = |who: &'static str| {
        let (store, scope) = (store.clone(), scope.clone());
        async move {
            let found = store.concluded_by(who, None, &scope, wide()).await.unwrap();
            ids(&found.items, |c| &c.id)
        }
    };

    // The id alone: one subagent.
    assert_eq!(by("b22bb22bb22bb22b2").await, vec![written_by[1].clone()]);
    // The type alone: every agent of that type, newest first.
    assert_eq!(
        by("verifier").await,
        vec![written_by[1].clone(), written_by[0].clone()]
    );
    // The whole name, and a plain role name, still match exactly.
    assert_eq!(
        by("implementer@c33cc33cc33cc33c3").await,
        vec![written_by[2].clone()]
    );
    assert_eq!(by("halvesprobe-planner").await, vec![written_by[3].clone()]);
    // A role is found by the words it was spawned with, however they were
    // punctuated, and by its leading words.
    assert_eq!(by("Verify dispatch").await, vec![written_by[4].clone()]);
    assert_eq!(by("verify:release 3").await, vec![written_by[5].clone()]);
    assert_eq!(
        by("verify").await,
        vec![written_by[5].clone(), written_by[4].clone()],
        "leading words should find every role that starts with them, and not `verifier`"
    );
    assert_eq!(by("halvesprobe").await, vec![written_by[3].clone()]);
    // Leading *words*: a fragment of one is nobody, and nor is half an id.
    assert!(by("verif").await.is_empty());
    assert!(by("a11aa11").await.is_empty());
    // And `%` in the asker's text is a character, not a wildcard.
    assert!(by("%").await.is_empty());
}
