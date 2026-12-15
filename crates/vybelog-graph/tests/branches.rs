//! A round of work on its own branch.
//!
//! `versioning.rs` proves Dolt can branch and merge the graph, by hand, on one
//! pinned connection. After a month of real use the live graph had four
//! thousand commits and one branch: nothing a writer could reach ever used it.
//! These tests go through the path a writer does reach — [`GraphStore::connect`]
//! and its pool, the way `vybelog-mcp` runs — where a branch is a second store and
//! a merge is one call.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{Agent, Claim, ClaimStatus, Confidence, Run};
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

async fn believed(store: &GraphStore, subject: &str) -> Vec<String> {
    store
        .believe_about(subject, &Scope::all(), Budget::new(20_000))
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|b| b.id)
        .collect()
}

async fn ahead(store: &GraphStore, name: &str) -> Option<i64> {
    store
        .branches()
        .await
        .unwrap()
        .into_iter()
        .find(|b| b.name == name)
        .and_then(|b| b.ahead)
}

/// What a round writes stays out of what everyone else reads, until merged.
#[tokio::test]
async fn a_rounds_findings_are_private_until_merged() {
    let main = common::store().await;
    let cfg = common::fresh_config(&main, "round").await;
    let before = claim(&main, &cfg, "roundprobe: known before the round").await;

    let round = main.on_branch("round-private", true).await.expect("branch");
    let finding = claim(&round, &cfg, "roundprobe: found during the round").await;

    // The round reads main as it was, plus its own work.
    let mut on_round = believed(&round, "roundprobe").await;
    on_round.sort();
    let mut both = vec![before.to_string(), finding.to_string()];
    both.sort();
    assert_eq!(on_round, both);
    // Main does not see the round.
    assert_eq!(
        believed(&main, "roundprobe").await,
        vec![before.to_string()]
    );
    assert!(ahead(&main, "round-private").await.unwrap() > 0);

    let merged = main.merge_branch("round-private").await.expect("merge");
    assert_eq!(merged.nodes, 1, "one claim was new to main");
    let mut on_main = believed(&main, "roundprobe").await;
    on_main.sort();
    assert_eq!(on_main, both);
    assert_eq!(ahead(&main, "round-private").await, Some(0));

    // Merging again is not an error and brings nothing.
    let again = main.merge_branch("round-private").await.expect("re-merge");
    assert_eq!((again.nodes, again.edges), (0, 0));
}

/// The same finding reached on two rounds is one node, and both rounds keep
/// their claim to it: the property content addressing was chosen for, now on
/// the path writers use.
#[tokio::test]
async fn two_rounds_reaching_one_finding_merge_cleanly() {
    let main = common::store().await;
    let cfg = common::fresh_config(&main, "twice").await;
    let text = "twiceprobe: the frame handedness is inverted";

    let mut runs = Vec::new();
    for (branch, agent) in [("round-twice-a", "impl-a"), ("round-twice-b", "impl-b")] {
        let round = main.on_branch(branch, true).await.expect("branch");
        let id = claim(&round, &cfg, text).await;
        let agent_id = round
            .put_agent(&Agent {
                name: agent.into(),
                capabilities: vec![],
            })
            .await
            .unwrap();
        let run = round
            .put_run(&Run {
                started: format!("2026-10-09T10:00:00+00:00 {agent}"),
                ended: None,
                image: "branches-test".into(),
                host: "localhost".into(),
                project: None,
                track: None,
                mark: None,
            })
            .await
            .unwrap();
        round
            .link(EdgeType::RanAs, &run, &agent_id, None)
            .await
            .unwrap();
        round
            .link(EdgeType::ProducedBy, &id, &run, None)
            .await
            .unwrap();
        runs.push((id, run));
    }
    assert_eq!(runs[0].0, runs[1].0, "the two rounds wrote different nodes");

    main.merge_branch("round-twice-a")
        .await
        .expect("first merge");
    main.merge_branch("round-twice-b")
        .await
        .expect("second merge");

    assert_eq!(believed(&main, "twiceprobe").await.len(), 1);
    let (provenance,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM `edge` WHERE etype = 'produced-by' AND src_id = ?")
            .bind(runs[0].0.as_str())
            .fetch_one(main.pool())
            .await
            .unwrap();
    assert_eq!(
        provenance, 2,
        "one round's provenance was lost in the merge"
    );
}

/// A read must not make a branch, and a name must not be able to reach
/// another database.
#[tokio::test]
async fn branches_are_made_only_by_writes_and_only_with_plain_names() {
    let main = common::store().await;

    let missing = main.on_branch("round-never-written", false).await;
    assert!(
        matches!(&missing, Err(GraphError::Branch(m)) if m.contains("no branch")),
        "reading a missing branch should be refused, got {missing:?}"
    );
    assert_eq!(ahead(&main, "round-never-written").await, None);

    for bad in [
        "main",
        "",
        "Round-1",
        "a/b",
        "x`; DROP",
        "r 1",
        &"r".repeat(65),
    ] {
        let got = main.on_branch(bad, true).await;
        assert!(
            matches!(got, Err(GraphError::Branch(_))),
            "{bad:?} was accepted as a branch name"
        );
    }
    assert!(matches!(
        main.merge_branch("round-never-written").await,
        Err(GraphError::Branch(_))
    ));
}
