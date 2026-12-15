//! Write-time enforcement, proved against a real Dolt server.
//!
//! Every test here bypasses the Rust validator and issues raw SQL. That is
//! deliberate: the constraints are enforced at write time, in the database, not
//! by convention, so a test that only exercised the Rust checks
//! would prove nothing about the property actually claimed.

mod common;

use vybelog_core::edge::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{Claim, ClaimStatus, Confidence, Measurement};
use vybelog_graph::{Budget, GraphError, Scope};

/// Write a claim, returning its id.
async fn claim(
    store: &vybelog_graph::GraphStore,
    cfg: &vybelog_core::id::NodeId,
    text: &str,
    kind: ClaimKind,
) -> vybelog_core::id::NodeId {
    store
        .put_claim(&Claim {
            text: text.into(),
            kind,
            status: ClaimStatus::Active,
            config_id: cfg.clone(),
            confidence: Confidence::default(),
        })
        .await
        .expect("write claim")
}

/// "A `Claim` or `Experiment` written without an `under-config` edge is
/// rejected at the schema level [...] No exceptions, no default config, no
/// 'general' escape hatch."
///
/// Three ways to try to dodge it, all of which must fail.
#[tokio::test]
async fn under_config_is_mandatory() {
    let store = common::store().await;

    // 1. Omit the column entirely: NOT NULL with no default rejects it.
    let omitted = sqlx::raw_sql(
        "INSERT INTO `node` (id, ntype) VALUES ('clm-ffff00000001', 'Claim');
         INSERT INTO `claim` (id, `text`, kind, status) \
           VALUES ('clm-ffff00000001', 'no config', 'finding', 'active');",
    )
    .execute(store.pool())
    .await;
    assert!(
        omitted.is_err(),
        "a Claim was accepted with no config_id — the mandatory under-config rule is not enforced"
    );

    // 2. Name a Config that does not exist: the foreign key rejects it.
    let dangling = sqlx::raw_sql(
        "INSERT INTO `claim` (id, `text`, kind, status, config_id) \
           VALUES ('clm-ffff00000002', 'dangling config', 'finding', 'active', 'cfg-000000000000');",
    )
    .execute(store.pool())
    .await;
    assert!(
        dangling.is_err(),
        "a Claim cited a Config that does not exist"
    );

    // 3. Point config_id at a node that exists but is not a Config.
    let cfg = common::fresh_config(&store, "mandatory").await;
    let victim = claim(&store, &cfg, "an ordinary claim", ClaimKind::Finding).await;
    let wrong_type = sqlx::query(
        "INSERT INTO `claim` (id, `text`, kind, status, config_id) \
           VALUES ('clm-ffff00000003', 'config is a claim', 'finding', 'active', ?)",
    )
    .bind(victim.as_str())
    .execute(store.pool())
    .await;
    assert!(
        wrong_type.is_err(),
        "a Claim used another Claim as its Config; the FK to `config` is not doing its job"
    );
}

/// The same rule for `Experiment`, which the model binds identically.
#[tokio::test]
async fn under_config_is_mandatory_for_experiments() {
    let store = common::store().await;
    let omitted = sqlx::raw_sql(
        "INSERT INTO `node` (id, ntype) VALUES ('exp-ffff00000001', 'Experiment');
         INSERT INTO `experiment` (id, name, protocol, status) \
           VALUES ('exp-ffff00000001', 'e', 'p', 'planned');",
    )
    .execute(store.pool())
    .await;
    assert!(
        omitted.is_err(),
        "an Experiment was accepted with no config_id"
    );
}

/// A `Measurement` must not be able to supersede an `Agent`, and the
/// database — not the application — is what stops it.
#[tokio::test]
async fn database_rejects_illegal_endpoints() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "endpoints").await;
    let c = claim(&store, &cfg, "endpoint subject", ClaimKind::Finding).await;

    let m = store
        .put_measurement(&Measurement {
            metric: "rate".into(),
            value: 13.0,
            units: "Hz".into(),
            n: Some(5),
            sigma: None,
        })
        .await
        .unwrap();
    let agent = store
        .put_agent(&vybelog_core::nodes::Agent {
            name: "endpoint-probe-agent".into(),
            capabilities: vec!["role:reviewer".into()],
        })
        .await
        .unwrap();

    // Measurement --supersedes--> Agent : forbidden by ck_edge_endpoints.
    let bad = sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, reason) \
         VALUES ('edg-ffff00000001', 'supersedes', ?, 'Measurement', ?, 'Agent', 'nonsense')",
    )
    .bind(m.as_str())
    .bind(agent.as_str())
    .execute(store.pool())
    .await;
    assert!(bad.is_err(), "a Measurement superseded an Agent");

    // contradicts is Claim-only: "two decisions do not contradict".
    let d = store
        .put_decision(&vybelog_core::nodes::Decision {
            text: "land the change".into(),
            rationale: "it measured better".into(),
            status: vybelog_core::nodes::DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let bad2 = sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, reason) \
         VALUES ('edg-ffff00000002', 'contradicts', ?, 'Claim', ?, 'Decision', 'r')",
    )
    .bind(c.as_str())
    .bind(d.as_str())
    .execute(store.pool())
    .await;
    assert!(bad2.is_err(), "a Claim contradicted a Decision");

    // ...but a Claim may supersede a Decision, because decisions get overturned.
    store
        .link(
            EdgeType::Supersedes,
            &c,
            &d,
            Some("new evidence reversed it"),
        )
        .await
        .expect("Claim should be able to supersede a Decision");
}

/// The owed register's edges and ids are typed by the database (docs/07 §2).
///
/// A brief takes a claim, and only a decision can take; an owed item waits on
/// a claim or a question, never on a decision. An `OW` id names a claim, is
/// never zero, and is one row per project and number.
#[tokio::test]
async fn owed_edges_and_ids_are_checked_in_the_database() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "owed-constraints").await;
    let item = claim(
        &store,
        &cfg,
        "owed constraints: an item",
        ClaimKind::Finding,
    )
    .await;
    let other = claim(
        &store,
        &cfg,
        "owed constraints: another",
        ClaimKind::Finding,
    )
    .await;
    let d = store
        .put_decision(&vybelog_core::nodes::Decision {
            text: "owed constraints: a brief".into(),
            rationale: "it takes the item".into(),
            status: vybelog_core::nodes::DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let edge = |id: &'static str,
                etype: &'static str,
                src: String,
                st: &'static str,
                dst: String,
                dt: &'static str| {
        let pool = store.pool().clone();
        async move {
            sqlx::query(
                "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(etype)
            .bind(src)
            .bind(st)
            .bind(dst)
            .bind(dt)
            .execute(&pool)
            .await
        }
    };
    let (i, o, dd) = (item.to_string(), other.to_string(), d.to_string());
    assert!(
        edge(
            "edg-0eed00000001",
            "takes",
            o.clone(),
            "Claim",
            i.clone(),
            "Claim"
        )
        .await
        .is_err(),
        "a claim took an item"
    );
    assert!(
        edge(
            "edg-0eed00000002",
            "waits-on",
            i.clone(),
            "Claim",
            dd.clone(),
            "Decision"
        )
        .await
        .is_err(),
        "an item waited on a decision"
    );
    assert!(
        edge(
            "edg-0eed00000003",
            "waits-on",
            dd.clone(),
            "Decision",
            i.clone(),
            "Claim"
        )
        .await
        .is_err(),
        "a decision waited"
    );
    edge(
        "edg-0eed00000004",
        "takes",
        dd.clone(),
        "Decision",
        i.clone(),
        "Claim",
    )
    .await
    .expect("a decision takes a claim");
    edge(
        "edg-0eed00000005",
        "waits-on",
        i.clone(),
        "Claim",
        o.clone(),
        "Claim",
    )
    .await
    .expect("a claim waits on a claim");

    let id_row = |project: &'static str,
                  prefix: &'static str,
                  n: i64,
                  node: String,
                  ntype: &'static str| {
        let pool = store.pool().clone();
        async move {
            sqlx::query("INSERT INTO `register_id` (project, prefix, n, node_id, ntype) VALUES (?, ?, ?, ?, ?)")
                .bind(project)
                .bind(prefix)
                .bind(n)
                .bind(node)
                .bind(ntype)
                .execute(&pool)
                .await
        }
    };
    id_row("owed-constraints", "OW", 1, i.clone(), "Claim")
        .await
        .expect("OW-1 names a claim");
    assert!(
        id_row("owed-constraints", "OW", 1, o.clone(), "Claim")
            .await
            .is_err(),
        "OW-1 named twice"
    );
    assert!(
        id_row("owed-constraints", "OW", 2, i.clone(), "Claim")
            .await
            .is_err(),
        "one item, two numbers"
    );
    assert!(
        id_row("owed-constraints", "OW", 0, o.clone(), "Claim")
            .await
            .is_err(),
        "OW-0"
    );
    assert!(
        id_row("owed-constraints", "RF", 3, o.clone(), "Claim")
            .await
            .is_err(),
        "a register that does not exist"
    );
    assert!(
        id_row("owed-constraints", "OW", 4, dd.clone(), "Decision")
            .await
            .is_err(),
        "an OW id on a decision"
    );
    assert!(
        id_row("owed-constraints", "OW", 5, o.clone(), "Decision")
            .await
            .is_err(),
        "a claim declared a decision"
    );
    // Another project numbers from 1 too.
    id_row("owed-other", "OW", 1, o.clone(), "Claim")
        .await
        .expect("OW-1 of another project");
}

/// An edge cannot lie about the type of what it points at.
///
/// This is the composite foreign key `(src_id, src_type) -> node(id, ntype)`
/// doing the work that makes the endpoint `CHECK` trustworthy: without it, a
/// row could satisfy the CHECK by simply misdeclaring its endpoints' types.
#[tokio::test]
async fn endpoint_types_cannot_be_forged() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "forge").await;
    let c = claim(&store, &cfg, "forge subject", ClaimKind::Finding).await;
    let agent = store
        .put_agent(&vybelog_core::nodes::Agent {
            name: "forge-probe-agent".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();

    // The Agent is described as a Claim so the CHECK would pass. The FK must
    // reject it, because node(agt-..., 'Claim') does not exist.
    let forged = sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, reason) \
         VALUES ('edg-ffff00000003', 'supersedes', ?, 'Claim', ?, 'Claim', 'forged')",
    )
    .bind(c.as_str())
    .bind(agent.as_str())
    .execute(store.pool())
    .await;
    assert!(
        forged.is_err(),
        "an edge declared an Agent to be a Claim and the database believed it"
    );
}

/// `under-config` is column-stored and must not be forgeable as an edge row,
/// or there would be two sources of truth for the one mandatory constraint.
#[tokio::test]
async fn under_config_cannot_be_written_as_an_edge() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "ucedge").await;
    let c = claim(
        &store,
        &cfg,
        "under-config edge subject",
        ClaimKind::Finding,
    )
    .await;

    // Through the API: a typed error that says where it actually belongs.
    let err = store
        .link(EdgeType::UnderConfig, &c, &cfg, None)
        .await
        .expect_err("under-config must not be writable as an edge");
    assert!(
        matches!(err, GraphError::UnderConfigIsAColumn),
        "got {err:?}"
    );

    // Through raw SQL: ck_edge_etype has no branch for it.
    let raw = sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type) \
         VALUES ('edg-ffff00000004', 'under-config', ?, 'Claim', ?, 'Config')",
    )
    .bind(c.as_str())
    .bind(cfg.as_str())
    .execute(store.pool())
    .await;
    assert!(
        raw.is_err(),
        "raw SQL smuggled an under-config edge into the edge table"
    );
}

/// The lifecycle edges carry a reason, and "the why is the valuable half".
#[tokio::test]
async fn lifecycle_edges_require_a_reason_in_the_database() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "reason").await;
    let a = claim(
        &store,
        &cfg,
        "carry-forward seeding is 13% better",
        ClaimKind::Finding,
    )
    .await;
    let b = claim(
        &store,
        &cfg,
        "carry-forward seeding is 166% worse",
        ClaimKind::Finding,
    )
    .await;

    for (etype, blank) in [
        ("supersedes", "NULL"),
        ("retracts", "''"),
        ("contradicts", "'   '"),
    ] {
        let sql = format!(
            "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, reason) \
             VALUES (CONCAT('edg-reason', '{etype}'), '{etype}', ?, 'Claim', ?, 'Claim', {blank})"
        );
        let res = sqlx::query(&sql)
            .bind(b.as_str())
            .bind(a.as_str())
            .execute(store.pool())
            .await;
        assert!(res.is_err(), "`{etype}` was accepted with reason = {blank}");
    }

    // With a real reason it lands — and the reason is what a later reader needs.
    store
        .link(
            EdgeType::Supersedes,
            &b,
            &a,
            Some("the 13% result was measured under a wandering magnetometer declination"),
        )
        .await
        .expect("supersedes with a reason must be accepted");
}

/// `caveated-by` must land on a Claim whose kind really is `caveat`.
#[tokio::test]
async fn caveated_by_requires_a_caveat_destination() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "caveat").await;
    let finding = claim(&store, &cfg, "the dead time is ~0 s", ClaimKind::Finding).await;
    let other = claim(&store, &cfg, "an unrelated finding", ClaimKind::Finding).await;
    let caveat = claim(
        &store,
        &cfg,
        "dead time cannot be identified from closed-loop data",
        ClaimKind::Caveat,
    )
    .await;

    // Pointing at a finding must fail, even via raw SQL claiming it is a caveat.
    let forged = sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, dst_claim_kind) \
         VALUES ('edg-ffff00000005', 'caveated-by', ?, 'Claim', ?, 'Claim', 'caveat')",
    )
    .bind(finding.as_str())
    .bind(other.as_str())
    .execute(store.pool())
    .await;
    assert!(
        forged.is_err(),
        "caveated-by landed on a Claim that is not a caveat"
    );

    // The API refuses it too, with a precise error.
    let err = store
        .link(EdgeType::CaveatedBy, &finding, &other, None)
        .await
        .expect_err("caveated-by must reject a finding as its destination");
    assert!(err.to_string().contains("caveat"), "unhelpful error: {err}");

    // A real caveat is accepted.
    store
        .link(EdgeType::CaveatedBy, &finding, &caveat, None)
        .await
        .expect("caveated-by should accept a caveat");
}

/// Nothing supersedes, contradicts or caveats itself.
#[tokio::test]
async fn self_loops_are_rejected() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "selfloop").await;
    let c = claim(&store, &cfg, "a self-referential claim", ClaimKind::Finding).await;
    let res = sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, reason) \
         VALUES ('edg-ffff00000006', 'supersedes', ?, 'Claim', ?, 'Claim', 'itself')",
    )
    .bind(c.as_str())
    .bind(c.as_str())
    .execute(store.pool())
    .await;
    assert!(res.is_err(), "a claim superseded itself");
}

/// All thirteen edge types are visible through the traversal view, including
/// the column-stored one. Without this, the model would be a fiction.
#[tokio::test]
async fn graph_edge_view_exposes_under_config() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "view").await;
    let c = claim(
        &store,
        &cfg,
        "a claim that must expose its config",
        ClaimKind::Finding,
    )
    .await;

    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM `graph_edge` WHERE etype = 'under-config' AND src_id = ? AND dst_id = ?",
    )
    .bind(c.as_str())
    .bind(cfg.as_str())
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        row.0, 1,
        "under-config is not traversable through graph_edge"
    );
}

/// A `Run` is "immutable once ended": the one permitted mutation cannot
/// be applied twice.
#[tokio::test]
async fn a_run_can_only_be_ended_once() {
    let store = common::store().await;
    let run = store
        .put_run(&vybelog_core::nodes::Run {
            started: "2026-09-12T01:00:00Z".into(),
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
        .end_run(&run, "2026-09-12T02:00:00Z")
        .await
        .expect("first end");
    let second = store.end_run(&run, "2026-09-12T03:00:00Z").await;
    assert!(
        second.is_err(),
        "a Run was re-ended; it is supposed to be immutable once ended"
    );
}

/// Content addressing makes writes idempotent: the same finding reached twice
/// converges on one node rather than two rivals.
#[tokio::test]
async fn identical_claims_converge_on_one_node() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "converge").await;
    let make = || Claim {
        text: "frame handedness is inverted in the analysis script".into(),
        kind: ClaimKind::Finding,
        status: ClaimStatus::Active,
        config_id: cfg.clone(),
        confidence: Confidence {
            n: Some(2),
            metric: Some("sign".into()),
            ..Confidence::default()
        },
    };
    let first = store.put_claim(&make()).await.unwrap();
    let second = store.put_claim(&make()).await.unwrap();
    assert_eq!(first, second, "the same claim produced two different nodes");

    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `claim` WHERE id = ?")
        .bind(first.as_str())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count.0, 1);
}

/// The same sentence under two configurations is two claims, not one.
///
/// This is the constraint earning its keep: the motivating case is one
/// experiment giving opposite answers under two estimator configurations.
#[tokio::test]
async fn the_same_sentence_under_two_configs_is_two_claims() {
    let store = common::store().await;
    let cfg_a = common::fresh_config(&store, "split-a").await;
    let cfg_b = common::fresh_config(&store, "split-b").await;
    let text = "carry-forward seeding improves convergence";
    let a = claim(&store, &cfg_a, text, ClaimKind::Finding).await;
    let b = claim(&store, &cfg_b, text, ClaimKind::Finding).await;
    assert_ne!(a, b, "a claim's identity ignored its configuration");
}

/// Bounded reads: every read is capped, because a model cannot read a reply and discard it.
#[tokio::test]
async fn reads_are_bounded_and_report_what_was_elided() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "budget").await;
    for i in 0..40 {
        claim(
            &store,
            &cfg,
            &format!("budget probe claim number {i} with enough text to occupy the budget"),
            ClaimKind::Finding,
        )
        .await;
    }
    let tight = store.holds_under(&cfg, Budget::new(100)).await.unwrap();
    assert!(tight.items.len() < 40, "a tight budget returned everything");
    assert!(tight.truncated(), "truncation was not reported");
    assert!(
        tight.more_available,
        "the row limit was hit but the result did not say further matches exist"
    );
    assert!(
        tight.note().is_some_and(|n| n.contains("further matches")),
        "a truncated read must carry a note telling the reader what it is not seeing"
    );

    // A generous budget sees everything and says so.
    let wide = store.holds_under(&cfg, Budget::new(20_000)).await.unwrap();
    assert_eq!(
        wide.items.len(),
        40,
        "a generous budget should return every match"
    );
    assert!(!wide.truncated(), "a complete read claimed to be truncated");
    assert!(wide.note().is_none());
}

/// Concurrent writers must not corrupt each other or lose writes.
///
/// The motivating session had two harnesses "each destroy the other's runs",
/// and the symptom "was not an error". A store whose failure mode is silent
/// loss is exactly what this project exists to replace, so the assertion is on
/// the count, not on the absence of an exception.
#[tokio::test]
async fn concurrent_writers_all_land() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "concurrent").await;

    let mut tasks = Vec::new();
    for i in 0..24 {
        let store = store.clone();
        let cfg = cfg.clone();
        tasks.push(tokio::spawn(async move {
            store
                .put_claim(&Claim {
                    text: format!("concurrent finding {i}"),
                    kind: ClaimKind::Finding,
                    status: ClaimStatus::Active,
                    config_id: cfg,
                    confidence: Confidence {
                        n: Some(i as i64),
                        ..Confidence::default()
                    },
                })
                .await
        }));
    }

    let mut ids = Vec::new();
    for t in tasks {
        ids.push(
            t.await
                .expect("task panicked")
                .expect("concurrent write failed"),
        );
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 24, "concurrent writers collided on identifiers");

    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM `claim` WHERE config_id = ? AND `text` LIKE 'concurrent finding %'",
    )
    .bind(cfg.as_str())
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(count.0, 24, "a concurrent write was silently lost");
}

/// The same node written concurrently by many writers converges, and every
/// writer succeeds rather than one racing to a duplicate-key error.
#[tokio::test]
async fn concurrent_rediscovery_is_not_an_error() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "race").await;

    let mut tasks = Vec::new();
    for _ in 0..12 {
        let store = store.clone();
        let cfg = cfg.clone();
        tasks.push(tokio::spawn(async move {
            store
                .put_claim(&Claim {
                    text: "a finding two agents reach at the same instant".into(),
                    kind: ClaimKind::Finding,
                    status: ClaimStatus::Active,
                    config_id: cfg,
                    confidence: Confidence::default(),
                })
                .await
        }));
    }
    let mut ids = Vec::new();
    for t in tasks {
        ids.push(
            t.await
                .expect("task panicked")
                .expect("a concurrent re-assertion errored"),
        );
    }
    assert!(
        ids.windows(2).all(|w| w[0] == w[1]),
        "concurrent rediscovery diverged"
    );
}

/// A restart loses nothing.
///
/// A crash or restart must lose nothing. The graph owns history: if the
/// machine reboots and the supervisor is lost, no knowledge may be lost with it.
///
/// Simulated by dropping every connection and reconnecting, which is what a
/// client crash looks like from the server's side.
#[tokio::test]
async fn a_restart_loses_nothing() {
    let cfg_id;
    let claim_id;
    {
        let store = common::store().await;
        cfg_id = common::fresh_config(&store, "restart").await;
        claim_id = claim(
            &store,
            &cfg_id,
            "a belief that must survive a restart",
            ClaimKind::Finding,
        )
        .await;
        let caveat = claim(
            &store,
            &cfg_id,
            "measured on one run only",
            ClaimKind::Caveat,
        )
        .await;
        store
            .link(EdgeType::CaveatedBy, &claim_id, &caveat, None)
            .await
            .unwrap();
        store.pool().close().await;
    }

    // Everything above is gone: new pool, new connections.
    let store = common::store().await;
    let found = store
        .believe_about("must survive a restart", &Scope::all(), Budget::default())
        .await
        .unwrap();
    assert!(
        found.items.iter().any(|c| c.id == claim_id.as_str()),
        "a claim did not survive a reconnect"
    );

    let edges: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `edge` WHERE src_id = ?")
        .bind(claim_id.as_str())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert!(edges.0 >= 1, "edges did not survive a reconnect");

    // The mandatory configuration survived with it; a claim whose config was
    // lost would be exactly the misleading artefact the model forbids.
    let cfg: (String,) = sqlx::query_as("SELECT config_id FROM `claim` WHERE id = ?")
        .bind(claim_id.as_str())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(cfg.0, cfg_id.as_str());
}

/// A search term containing SQL wildcards must not widen the search.
///
/// Uses markers unique to this test: `believe_about` searches every claim in the
/// database, so a term another test might also write would make this pass or
/// fail depending on execution order.
#[tokio::test]
async fn like_wildcards_in_a_search_term_are_escaped() {
    let store = common::store().await;
    let cfg = common::fresh_config(&store, "like").await;
    claim(
        &store,
        &cfg,
        "wildcardprobe alpha and some distance later wildcardprobe beta",
        ClaimKind::Finding,
    )
    .await;

    // Unescaped, "%" is "any run of characters", so `alpha%beta` would match the
    // claim above. Escaped, it is a literal that appears in no claim.
    let widened = store
        .believe_about(
            "wildcardprobe alpha%wildcardprobe beta",
            &Scope::all(),
            Budget::default(),
        )
        .await
        .unwrap();
    assert!(
        widened.items.is_empty(),
        "a `%` in the search term was treated as a wildcard and widened the match to {} claims",
        widened.items.len()
    );

    // `_` is "any single character" and must also be literal.
    let underscore = store
        .believe_about("wildcardprobe_alpha", &Scope::all(), Budget::default())
        .await
        .unwrap();
    assert!(underscore.items.is_empty(), "`_` was treated as a wildcard");

    // A genuine literal search still works.
    let hit = store
        .believe_about("wildcardprobe alpha", &Scope::all(), Budget::default())
        .await
        .unwrap();
    assert_eq!(
        hit.items.len(),
        1,
        "escaping broke a legitimate literal match"
    );
}
