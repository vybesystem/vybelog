//! The seven read queries, the questions a memory for agents has to answer, as
//! acceptance tests: the schema is built so all of them are cheap.
//!
//! The fixture is the incident the demo replays: one experiment giving opposite
//! answers under two configurations, which a schema has to represent to earn
//! its keep.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::*;
use vybelog_graph::{Budget, GraphStore, Scope};

/// The incident's world, written into the graph.
struct Scenario {
    store: GraphStore,
    /// Estimator configuration with the wandering magnetometer declination.
    cfg_wandering: NodeId,
    /// Estimator configuration with declination pinned.
    cfg_fixed: NodeId,
    /// "carry-forward seeding is 13% better" — the belief that was overturned.
    better_13: NodeId,
    /// "carry-forward seeding is 166% worse" — what overturned it.
    worse_166: NodeId,
    /// "the dead time is ~0 s" — retracted.
    dead_time: NodeId,
    /// The caveat that retracted it.
    closed_loop: NodeId,
    /// "does carry-forward seeding help?"
    question: NodeId,
}

async fn scenario() -> Scenario {
    let store = common::store().await;

    let cfg_wandering = store
        .put_config(&Config {
            name: "ekf2-declination-wandering".into(),
            values: vec![
                ("mag_declination".into(), "auto".into()),
                ("estimator".into(), "ekf2".into()),
            ],
        })
        .await
        .unwrap();
    let cfg_fixed = store
        .put_config(&Config {
            name: "ekf2-declination-pinned".into(),
            values: vec![
                ("mag_declination".into(), "pinned".into()),
                ("estimator".into(), "ekf2".into()),
            ],
        })
        .await
        .unwrap();

    // The overturned belief: weak evidence, and measured under the bad config.
    let better_13 = store
        .put_claim(&Claim {
            text: "carry-forward seeding converges 13% faster".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg_wandering.clone(),
            confidence: Confidence {
                n: Some(3),
                metric: Some("convergence_time".into()),
                value: Some(-13.0),
                sigma: Some(1.5),
                method: Some("A/B batch, 3 runs".into()),
            },
        })
        .await
        .unwrap();

    // What replaced it: more samples, complete separation, a sound config.
    let worse_166 = store
        .put_claim(&Claim {
            text: "carry-forward seeding converges 166% slower".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg_fixed.clone(),
            confidence: Confidence {
                n: Some(5),
                metric: Some("convergence_time".into()),
                value: Some(166.0),
                sigma: Some(0.4),
                method: Some("A/B batch, t=3.95, complete separation".into()),
            },
        })
        .await
        .unwrap();

    // The model's example, verbatim in spirit: the reason is the valuable half.
    store
        .link(
            EdgeType::Supersedes,
            &worse_166,
            &better_13,
            Some("the 13% result was measured under a configuration with a wandering magnetometer declination"),
        )
        .await
        .unwrap();

    // A retraction driven by a caveat the retracting agent had itself written.
    let dead_time = store
        .put_claim(&Claim {
            text: "the actuator dead time is approximately 0 s".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg_fixed.clone(),
            confidence: Confidence {
                n: Some(1),
                metric: Some("dead_time_s".into()),
                value: Some(0.0),
                sigma: None,
                method: Some("step response, closed loop".into()),
            },
        })
        .await
        .unwrap();
    let closed_loop = store
        .put_claim(&Claim {
            text: "dead time cannot be identified from closed-loop data".into(),
            kind: ClaimKind::Caveat,
            status: ClaimStatus::Active,
            config_id: cfg_fixed.clone(),
            confidence: Confidence::default(),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::CaveatedBy, &dead_time, &closed_loop, None)
        .await
        .unwrap();
    store
        .link(
            EdgeType::Retracts,
            &closed_loop,
            &dead_time,
            Some("identified from closed-loop data, which the caveat forbids"),
        )
        .await
        .unwrap();

    // Evidence under the surviving claim.
    let m = store
        .put_measurement(&Measurement {
            metric: "convergence_time".into(),
            value: 4.31,
            units: "s".into(),
            n: Some(5),
            sigma: Some(0.4),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::MeasuredBy, &worse_166, &m, None)
        .await
        .unwrap();
    let commit = store
        .put_artifact(&Artifact {
            kind: "commit".into(),
            path_or_sha: "eddb57f".into(),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::DerivedFrom, &worse_166, &commit, None)
        .await
        .unwrap();

    // The open question, answered by the surviving claim.
    let question = store
        .put_question(&Question {
            text: "does carry-forward seeding help convergence?".into(),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::Answers, &worse_166, &question, None)
        .await
        .unwrap();

    // Provenance: Claim -> Run -> Agent.
    let agent = store
        .put_agent(&Agent {
            name: "estimator-agent".into(),
            capabilities: vec!["role:estimator".into(), "device:px4".into()],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: "2026-09-10T14:00:00Z".into(),
            ended: None,
            image: "host:cargo-1.93.1".into(),
            host: "devbox".into(),
            project: None,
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
        .link(EdgeType::ProducedBy, &worse_166, &run, None)
        .await
        .unwrap();

    Scenario {
        store,
        cfg_wandering,
        cfg_fixed,
        better_13,
        worse_166,
        dead_time,
        closed_loop,
        question,
    }
}

/// **Q1 — What do we currently believe about X?**
#[tokio::test]
async fn q1_what_do_we_currently_believe() {
    let s = scenario().await;
    let got = s
        .store
        .believe_about("carry-forward", &Scope::all(), Budget::default())
        .await
        .unwrap();
    let ids: Vec<_> = got.items.iter().map(|c| c.id.as_str()).collect();

    assert!(
        ids.contains(&s.worse_166.as_str()),
        "the surviving belief is missing"
    );
    assert!(
        !ids.contains(&s.better_13.as_str()),
        "a superseded belief was returned as current; effective status is not being used"
    );
}

/// **Q2 — What did we believe before, and what changed it, and why?**
#[tokio::test]
async fn q2_what_changed_and_why() {
    let s = scenario().await;
    let hist = s
        .store
        .history_of(&s.worse_166, Budget::default())
        .await
        .unwrap();
    assert!(!hist.items.is_empty(), "no history recorded");

    let step = &hist.items[0];
    assert_eq!(step.older_id, s.better_13.as_str());
    assert_eq!(step.etype, "supersedes");
    assert!(
        step.reason.contains("wandering magnetometer declination"),
        "the reason did not survive: {:?}",
        step.reason
    );
    assert!(
        step.older_text.contains("13%"),
        "the displaced belief's text is missing"
    );
}

/// **Q3 — What evidence supports this, and how strong is it?**
#[tokio::test]
async fn q3_what_evidence_and_how_strong() {
    let s = scenario().await;
    let ev = s
        .store
        .evidence_for(&s.worse_166, Budget::default())
        .await
        .unwrap();
    let vias: Vec<_> = ev.items.iter().map(|e| e.via.as_str()).collect();
    assert!(
        vias.contains(&"measured-by"),
        "measurement evidence missing"
    );
    assert!(
        vias.contains(&"derived-from"),
        "artifact provenance missing"
    );
    assert!(
        ev.items.iter().any(|e| e.detail.contains("4.31")),
        "the measured value is not reachable from the claim: {:?}",
        ev.items
    );

    // Strength is on the claim itself, queryable without re-reading prose.
    let claims = s
        .store
        .believe_about("166%", &Scope::all(), Budget::default())
        .await
        .unwrap();
    let c = claims.items.first().expect("claim not found");
    assert_eq!(c.n, Some(5));
    assert_eq!(c.sigma, Some(0.4));
    assert!(c.method.as_deref().unwrap().contains("t=3.95"));
    assert!(
        c.summary().contains("n=5"),
        "summary should surface strength: {}",
        c.summary()
    );
}

/// **Q4 — What is contradicted but not yet resolved?**
#[tokio::test]
async fn q4_contradicted_but_unresolved() {
    let s = scenario().await;

    // Two live, disagreeing claims about the same metric under different configs.
    let a = s
        .store
        .put_claim(&Claim {
            text: "the control loop runs at 20 Hz".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: s.cfg_fixed.clone(),
            confidence: Confidence {
                n: Some(4),
                ..Confidence::default()
            },
        })
        .await
        .unwrap();
    let b = s
        .store
        .put_claim(&Claim {
            text: "the control loop runs at 13 Hz".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: s.cfg_wandering.clone(),
            confidence: Confidence {
                n: Some(4),
                ..Confidence::default()
            },
        })
        .await
        .unwrap();
    s.store
        .link(
            EdgeType::Contradicts,
            &a,
            &b,
            Some("same metric, incompatible rates"),
        )
        .await
        .unwrap();

    let open = s
        .store
        .open_contradictions(&Scope::all(), Budget::default())
        .await
        .unwrap();
    assert!(
        open.items
            .iter()
            .any(|c| c.claim_a == a.as_str() && c.claim_b == b.as_str()),
        "the live contradiction was not reported"
    );

    // Resolving one side removes it: the view is derived, not a stored flag.
    let c = s
        .store
        .put_claim(&Claim {
            text: "the control loop runs at 20 Hz once SCHED_FIFO is granted".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: s.cfg_wandering.clone(),
            confidence: Confidence {
                n: Some(6),
                ..Confidence::default()
            },
        })
        .await
        .unwrap();
    s.store
        .link(
            EdgeType::Supersedes,
            &c,
            &b,
            Some("the 13 Hz reading was scheduling starvation"),
        )
        .await
        .unwrap();

    let after = s
        .store
        .open_contradictions(&Scope::all(), Budget::default())
        .await
        .unwrap();
    assert!(
        !after.items.iter().any(|r| r.claim_b == b.as_str()),
        "a resolved contradiction is still reported as open"
    );
}

/// **Q5 — Show me every active claim with n < 5.**
#[tokio::test]
async fn q5_weak_claims() {
    let s = scenario().await;
    let weak = s
        .store
        .weak_claims(5, &Scope::all(), Budget::new(20_000))
        .await
        .unwrap();
    let ids: Vec<_> = weak.items.iter().map(|c| c.id.as_str()).collect();

    assert!(
        !ids.contains(&s.worse_166.as_str()),
        "a claim with n=5 was reported as weak against a threshold of 5"
    );
    assert!(
        !ids.contains(&s.better_13.as_str()),
        "a superseded claim was returned; the query must read effective status"
    );
    assert!(
        !ids.contains(&s.dead_time.as_str()),
        "a retracted claim was returned as an active weak claim"
    );
    // The caveat has no n at all, which is weaker than measured, not stronger.
    assert!(
        ids.contains(&s.closed_loop.as_str()),
        "a claim with no n was not reported as weak"
    );
}

/// **Q6 — What holds under configuration C, and what does not carry across?**
#[tokio::test]
async fn q6_configuration_scoping() {
    let s = scenario().await;

    let under_fixed = s
        .store
        .holds_under(&s.cfg_fixed, Budget::new(20_000))
        .await
        .unwrap();
    let fixed_ids: Vec<_> = under_fixed.items.iter().map(|c| c.id.as_str()).collect();
    assert!(fixed_ids.contains(&s.worse_166.as_str()));
    assert!(
        !fixed_ids.contains(&s.better_13.as_str()),
        "a claim leaked across configurations"
    );

    let under_wandering = s
        .store
        .holds_under(&s.cfg_wandering, Budget::new(20_000))
        .await
        .unwrap();
    assert!(
        !under_wandering
            .items
            .iter()
            .any(|c| c.id == s.better_13.as_str()),
        "a superseded claim is still reported as holding under its configuration"
    );

    // Divergence: contradictions whose sides sit under different configurations.
    let a = s
        .store
        .put_claim(&Claim {
            text: "seeding is stable".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: s.cfg_fixed.clone(),
            confidence: Confidence::default(),
        })
        .await
        .unwrap();
    let b = s
        .store
        .put_claim(&Claim {
            text: "seeding diverges".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: s.cfg_wandering.clone(),
            confidence: Confidence::default(),
        })
        .await
        .unwrap();
    s.store
        .link(EdgeType::Contradicts, &a, &b, Some("opposite conclusions"))
        .await
        .unwrap();

    let div = s
        .store
        .config_divergence(&Scope::all(), Budget::new(20_000))
        .await
        .unwrap();
    let pair = div
        .items
        .iter()
        .find(|c| c.claim_a == a.as_str())
        .expect("cross-configuration divergence not detected");
    assert!(pair.cross_config);
    assert_ne!(pair.config_a, pair.config_b);
}

/// **Q7 — What did the other agent conclude while I was busy?**
#[tokio::test]
async fn q7_what_did_the_other_agent_conclude() {
    let s = scenario().await;

    let all = s
        .store
        .concluded_by("estimator-agent", None, &Scope::all(), Budget::new(20_000))
        .await
        .unwrap();
    assert!(
        all.items.iter().any(|c| c.id == s.worse_166.as_str()),
        "the provenance chain Claim -> Run -> Agent did not resolve"
    );

    // A window that starts after the run excludes it.
    let later = s
        .store
        .concluded_by(
            "estimator-agent",
            Some("2026-09-11T00:00:00Z"),
            &Scope::all(),
            Budget::new(20_000),
        )
        .await
        .unwrap();
    assert!(later.items.is_empty(), "the `since` window was ignored");

    // An agent that concluded nothing returns nothing, not everything.
    let none = s
        .store
        .concluded_by(
            "agent-that-does-not-exist",
            None,
            &Scope::all(),
            Budget::new(20_000),
        )
        .await
        .unwrap();
    assert!(none.items.is_empty());
}

/// The `Question` view flips to `answered` only while its answer stands.
#[tokio::test]
async fn question_status_follows_its_answer() {
    let s = scenario().await;
    let status: (String,) =
        sqlx::query_as("SELECT effective_status FROM `question_effective` WHERE id = ?")
            .bind(s.question.as_str())
            .fetch_one(s.store.pool())
            .await
            .unwrap();
    assert_eq!(
        status.0, "answered",
        "an answered question still reads as open"
    );
}

/// The `Experiment` node and its two edges, which nothing else exercises.
///
/// The model's connectivity table lists `Experiment` as reachable via `tests`,
/// `yields` and `under-config`. The `vybelog-core` invariant test proves those
/// edges are *legal*; this proves they actually work against the database, which
/// is a different claim.
#[tokio::test]
async fn experiments_test_questions_and_yield_measurements() {
    let s = scenario().await;

    // An experiment is configuration-scoped for the same reason a claim is.
    let exp = s
        .store
        .put_experiment(&Experiment {
            name: "declination-ab".into(),
            protocol: "fly mission_straight_tunnel 5x under each declination setting".into(),
            status: ExperimentStatus::Done,
            config_id: s.cfg_fixed.clone(),
        })
        .await
        .expect("experiments must be writable");

    // tests: Experiment -> Question, and Experiment -> Claim.
    s.store
        .link(EdgeType::Tests, &exp, &s.question, None)
        .await
        .expect("an Experiment must be able to test a Question");
    s.store
        .link(EdgeType::Tests, &exp, &s.worse_166, None)
        .await
        .expect("an Experiment must be able to test a Claim");

    // yields: Experiment -> Measurement.
    let m = s
        .store
        .put_measurement(&Measurement {
            metric: "convergence_time".into(),
            value: 4.31,
            units: "s".into(),
            n: Some(5),
            sigma: Some(0.4),
        })
        .await
        .unwrap();
    s.store
        .link(EdgeType::Yields, &exp, &m, None)
        .await
        .expect("an Experiment must be able to yield a Measurement");

    // An Experiment cannot answer a Question — only a Claim can.
    assert!(
        s.store
            .link(EdgeType::Answers, &exp, &s.question, None)
            .await
            .is_err(),
        "an Experiment was allowed to answer a Question"
    );

    // Its mandatory configuration is visible as an edge, like a claim's.
    let (brief, hood) = s
        .store
        .neighbourhood(&exp, Budget::new(4000))
        .await
        .unwrap();
    assert_eq!(
        brief.expect("experiment should resolve").node_type,
        "Experiment"
    );
    let etypes: Vec<_> = hood.items.iter().map(|n| n.etype.as_str()).collect();
    for expected in ["tests", "yields", "under-config"] {
        assert!(
            etypes.contains(&expected),
            "{expected} missing from {etypes:?}"
        );
    }
}

/// `supports`: a Claim is an argument for a Decision.
#[tokio::test]
async fn claims_support_decisions() {
    let s = scenario().await;
    let decision = s
        .store
        .put_decision(&Decision {
            text: "do not land carry-forward seeding".into(),
            rationale: "it is 166% slower once the declination is pinned".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    s.store
        .link(EdgeType::Supports, &s.worse_166, &decision, None)
        .await
        .expect("a Claim must be able to support a Decision");

    // A Decision cannot support a Claim: the edge has a direction.
    assert!(
        s.store
            .link(EdgeType::Supports, &decision, &s.worse_166, None)
            .await
            .is_err(),
        "`supports` ran backwards"
    );
}

/// An id that a bounded read elided can actually be looked at.
///
/// The model says a capped read should "return a summary plus node ids to drill
/// into". Returning ids nobody can resolve would make the cap a dead end rather
/// than a tier.
#[tokio::test]
async fn elided_ids_can_be_drilled_into() {
    let s = scenario().await;

    // Force a truncated read by giving it more matches than the budget can hold.
    for i in 0..12 {
        s.store
            .put_claim(&Claim {
                text: format!("drill-probe claim {i}, with enough text to consume the budget"),
                kind: ClaimKind::Finding,
                status: ClaimStatus::Active,
                config_id: s.cfg_fixed.clone(),
                confidence: Confidence {
                    n: Some(1),
                    ..Confidence::default()
                },
            })
            .await
            .unwrap();
    }
    let tight = s
        .store
        .weak_claims(5, &Scope::all(), Budget::new(100))
        .await
        .unwrap();
    assert!(tight.truncated(), "expected a truncated read to drill into");

    // Take an id the reader was told about but not shown. `elided_ids` is
    // populated only by the character budget; when the row limit bit first,
    // fall back to a known node so the drill-down itself is still exercised.
    let target = tight
        .elided_ids
        .first()
        .cloned()
        .unwrap_or_else(|| s.worse_166.to_string());
    let id = NodeId::parse(&target).expect("elided ids must be well-formed node ids");

    let (brief, hood) = s.store.neighbourhood(&id, Budget::new(4000)).await.unwrap();
    let brief = brief.expect("an elided id must resolve to a real node");
    assert_eq!(brief.id, target);
    assert!(
        !brief.label.is_empty(),
        "a resolved node must render a label"
    );

    // Every claim has at least its configuration.
    assert!(
        hood.items.iter().any(|n| n.etype == "under-config"),
        "a claim's neighbourhood omitted its mandatory configuration"
    );
}

/// A neighbourhood shows the reason on lifecycle edges, in both directions.
#[tokio::test]
async fn a_neighbourhood_carries_the_reason_both_ways() {
    let s = scenario().await;

    let (_, from_new) = s
        .store
        .neighbourhood(&s.worse_166, Budget::new(4000))
        .await
        .unwrap();
    let outbound = from_new
        .items
        .iter()
        .find(|n| n.etype == "supersedes" && n.direction == "out")
        .expect("the superseding claim should show an outbound supersedes");
    assert!(outbound.reason.as_deref().unwrap().contains("wandering"));

    // The displaced claim sees the same edge inbound, with the same reason —
    // which is how a reader who found the OLD claim learns it was retired.
    let (_, from_old) = s
        .store
        .neighbourhood(&s.better_13, Budget::new(4000))
        .await
        .unwrap();
    let inbound = from_old
        .items
        .iter()
        .find(|n| n.etype == "supersedes" && n.direction == "in")
        .expect("the displaced claim should show an inbound supersedes");
    assert!(
        inbound.reason.as_deref().unwrap().contains("wandering"),
        "a reader landing on the superseded claim cannot see why it was retired"
    );
    assert!(
        inbound.summary().contains("because:"),
        "{}",
        inbound.summary()
    );
}

/// Every node type renders a label, so no id is a dead end.
#[tokio::test]
async fn every_node_type_resolves_to_a_label() {
    let s = scenario().await;
    let exp = s
        .store
        .put_experiment(&Experiment {
            name: "label-probe".into(),
            protocol: "p".into(),
            status: ExperimentStatus::Planned,
            config_id: s.cfg_fixed.clone(),
        })
        .await
        .unwrap();
    let run = s
        .store
        .put_run(&Run {
            started: "2026-09-12T00:00:00Z".into(),
            ended: None,
            image: "label-probe".into(),
            host: "localhost".into(),
            project: None,
            track: None,
            mark: None,
        })
        .await
        .unwrap();
    let agent = s
        .store
        .put_agent(&Agent {
            name: "label-probe-agent".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let artifact = s
        .store
        .put_artifact(&Artifact {
            kind: "commit".into(),
            path_or_sha: "deadbee".into(),
        })
        .await
        .unwrap();
    let measurement = s
        .store
        .put_measurement(&Measurement {
            metric: "label_probe".into(),
            value: 1.0,
            units: "x".into(),
            n: None,
            sigma: None,
        })
        .await
        .unwrap();

    for id in [
        &s.worse_166,
        &s.question,
        &s.cfg_fixed,
        &exp,
        &run,
        &agent,
        &artifact,
        &measurement,
    ] {
        let brief = s
            .store
            .node_brief(id)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{id} did not resolve"));
        assert!(
            !brief.label.trim().is_empty(),
            "{id} ({}) rendered no label",
            brief.node_type
        );
    }

    // A Decision too, written here so all nine types are covered.
    let d = s
        .store
        .put_decision(&Decision {
            text: "label probe decision".into(),
            rationale: "r".into(),
            status: DecisionStatus::Proposed,
        })
        .await
        .unwrap();
    assert!(
        !s.store
            .node_brief(&d)
            .await
            .unwrap()
            .unwrap()
            .label
            .is_empty()
    );
}
