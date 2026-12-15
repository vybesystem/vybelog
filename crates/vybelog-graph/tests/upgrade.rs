//! `migrate` brings a database made by an earlier build up to date.
//!
//! `CREATE TABLE IF NOT EXISTS` leaves an existing table as it was, so a column
//! that changed since needs an upgrade step, and the live graph is exactly such
//! a database: it predates `run.project` and has `method` at `VARCHAR(191)`.
//!
//! One test in this binary on purpose, as in `history.rs`: it rewinds the
//! schema and counts commits, so nothing else may be using the database.

mod common;

use vybelog_core::EdgeType;

/// A database made by an earlier build is brought up to date by `migrate`,
/// and running it again changes nothing.
#[tokio::test]
async fn migrate_upgrades_an_older_schema_once() {
    let store = common::store().await;
    // The endpoint rules as a build before Decision could answer made them.
    let answers_now = "(etype = 'answers' AND src_type IN ('Claim', 'Decision')";
    let endpoints = vybelog_graph::schema::endpoint_check_expression();
    assert!(endpoints.contains(answers_now), "{endpoints}");
    let older_endpoints =
        endpoints.replace(answers_now, "(etype = 'answers' AND src_type IN ('Claim')");
    // The edge types as a build before the owed register made them (docs/07 §2.2):
    // no `takes`, no `waits-on`, and `derived-from` to evidence only.
    let owed_edges = [EdgeType::Takes, EdgeType::WaitsOn];
    let older_endpoints = older_endpoints
        .split("\n    OR\n")
        .filter(|l| {
            !owed_edges
                .iter()
                .any(|e| l.contains(&format!("etype = '{e}'")))
        })
        .map(|l| {
            l.replace(
                "'Artifact', 'Measurement', 'Claim', 'Decision', 'Question'",
                "'Artifact', 'Measurement'",
            )
        })
        .collect::<Vec<_>>()
        .join("\n    OR\n");
    let older_types = |voidable: bool| {
        EdgeType::ALL
            .into_iter()
            .filter(|e| e.is_row_stored() && !owed_edges.contains(e))
            .filter(|e| !voidable || e.is_voidable())
            .map(|e| format!("'{e}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // An older run, written before tracks, and its id.
    let older = vybelog_core::nodes::Run {
        started: "2026-01-01T00:00:00Z".into(),
        ended: None,
        image: "older-build".into(),
        host: "host".into(),
        project: None,
        track: None,
        mark: None,
    };
    let older_id = store.put_run(&older).await.unwrap();
    // Put the columns back the way an older build made them.
    for stmt in [
        "DROP VIEW `node_project`".to_string(),
        // docs/06 §2.1: a build before tracks had neither column, key, check nor view.
        "DROP VIEW `node_track`".into(),
        "ALTER TABLE `run` DROP CHECK ck_run_mark".into(),
        "ALTER TABLE `run` DROP COLUMN mark".into(),
        "ALTER TABLE `run` DROP KEY ix_run_track".into(),
        "ALTER TABLE `run` DROP COLUMN track".into(),
        "ALTER TABLE `run` DROP KEY ix_run_project".into(),
        "ALTER TABLE `run` DROP COLUMN project".into(),
        "ALTER TABLE `artifact` MODIFY COLUMN path_or_sha VARCHAR(512) NOT NULL".into(),
        // No voidings, no key for them to refer to, and the older rules.
        "DROP TABLE `edge_void`".into(),
        "ALTER TABLE `edge` DROP INDEX uk_edge_id_type".into(),
        "ALTER TABLE `edge` DROP CHECK ck_edge_endpoints".into(),
        format!("ALTER TABLE `edge` ADD CONSTRAINT ck_edge_endpoints CHECK ({older_endpoints})"),
        "ALTER TABLE `edge` DROP CHECK ck_edge_etype".into(),
        format!(
            "ALTER TABLE `edge` ADD CONSTRAINT ck_edge_etype CHECK (etype IN ({}))",
            older_types(false)
        ),
        // No register of owed work.
        "DROP TABLE `register_id`".into(),
    ] {
        sqlx::raw_sql(&stmt)
            .execute(store.pool())
            .await
            .unwrap_or_else(|e| panic!("{stmt}: {e}"));
    }
    // The older rules really are in force: the probe sees the difference.
    let endpoint_upgrade = vybelog_graph::schema::upgrades()
        .into_iter()
        .find(|u| u.what.contains("endpoint rules"))
        .expect("an upgrade for the endpoint rules");
    let (applied,): (i64,) = sqlx::query_as(&endpoint_upgrade.applied)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(applied, 0, "the probe did not notice the older rules");

    store.migrate().await.expect("upgrade");
    let column = |table: &'static str, column: &'static str| {
        let store = store.clone();
        async move {
            let row: Option<(String,)> = sqlx::query_as(
                "SELECT LOWER(data_type) FROM information_schema.columns \
                  WHERE table_schema = DATABASE() AND table_name = ? AND column_name = ?",
            )
            .bind(table)
            .bind(column)
            .fetch_optional(store.pool())
            .await
            .unwrap();
            row.map(|r| r.0)
        }
    };
    assert_eq!(column("run", "project").await.as_deref(), Some("varchar"));
    assert_eq!(column("run", "track").await.as_deref(), Some("varchar"));
    assert_eq!(column("run", "mark").await.as_deref(), Some("varchar"));

    // The older run is untouched, with no track and no mark, and still has its id.
    let (track, mark): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT track, mark FROM `run` WHERE id = ?")
            .bind(older_id.as_str())
            .fetch_one(store.pool())
            .await
            .expect("the older run survived the upgrade");
    assert_eq!((track, mark), (None, None));
    assert_eq!(older.id(), older_id);
    // The new constraint is in force, and the view reads the new columns.
    let tagged = vybelog_core::nodes::Run {
        track: Some("schema/sc5c1".into()),
        mark: Some(vybelog_core::nodes::RunMark::Handoff),
        ..older.clone()
    };
    assert_ne!(tagged.id(), older_id, "a tagged run is a different run");
    store.put_run(&tagged).await.expect("a tagged run");
    let refused = sqlx::query("UPDATE `run` SET mark = 'bogus' WHERE id = ?")
        .bind(older_id.as_str())
        .execute(store.pool())
        .await;
    assert!(refused.is_err(), "ck_run_mark accepted an unknown mark");
    sqlx::query("SELECT id, track, mark, project, written FROM `node_track`")
        .fetch_all(store.pool())
        .await
        .expect("node_track is readable");
    assert_eq!(
        column("artifact", "path_or_sha").await.as_deref(),
        Some("text")
    );
    assert_eq!(column("claim", "method").await.as_deref(), Some("text"));
    assert_eq!(
        column("edge_void", "run_id").await.as_deref(),
        Some("varchar")
    );

    // The widened rule is in force: a decision may now answer a question.
    let question = store
        .put_question(&vybelog_core::nodes::Question {
            text: "upgrade test: is the rule widened?".into(),
        })
        .await
        .unwrap();
    let decision = store
        .put_decision(&vybelog_core::nodes::Decision {
            text: "upgrade test: widen it".into(),
            rationale: "a decision answers the user's questions".into(),
            status: vybelog_core::nodes::DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type) \
         VALUES ('edg-00000000000a', 'answers', ?, 'Decision', ?, 'Question')",
    )
    .bind(decision.as_str())
    .bind(question.as_str())
    .execute(store.pool())
    .await
    .expect("the database still refuses a decision answering a question");

    // The owed register's edges are in force (docs/07 §2.2): a brief takes an
    // item, the item waits on a question and derives from a decision, and its
    // id has a table.
    let owed_cfg = common::fresh_config(&store, "upgrade-owed").await;
    let item = store
        .put_claim(&vybelog_core::nodes::Claim {
            text: "upgrade test: an owed item".into(),
            kind: vybelog_core::ClaimKind::Finding,
            status: vybelog_core::nodes::ClaimStatus::Active,
            config_id: owed_cfg,
            confidence: Default::default(),
        })
        .await
        .unwrap();
    for (id, etype, src, src_type, dst, dst_type) in [
        (
            "edg-00000000000b",
            "takes",
            &decision,
            "Decision",
            &item,
            "Claim",
        ),
        (
            "edg-00000000000c",
            "waits-on",
            &item,
            "Claim",
            &question,
            "Question",
        ),
        (
            "edg-00000000000d",
            "derived-from",
            &item,
            "Claim",
            &decision,
            "Decision",
        ),
    ] {
        sqlx::query(
            "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(etype)
        .bind(src.as_str())
        .bind(src_type)
        .bind(dst.as_str())
        .bind(dst_type)
        .execute(store.pool())
        .await
        .unwrap_or_else(|e| panic!("the upgraded database refuses `{etype}`: {e}"));
    }
    sqlx::query(
        "INSERT INTO `register_id` (project, prefix, n, node_id, ntype) VALUES ('p', 'OW', 1, ?, 'Claim')",
    )
    .bind(item.as_str())
    .execute(store.pool())
    .await
    .expect("register_id exists after the upgrade");

    // A voiding table made before the register, with the older voidable types,
    // is brought up to date too: a mistaken `takes` can be voided.
    for stmt in [
        "ALTER TABLE `edge_void` DROP CHECK ck_edge_void_etype".to_string(),
        format!(
            "ALTER TABLE `edge_void` ADD CONSTRAINT ck_edge_void_etype CHECK (etype IN ({}))",
            older_types(true)
        ),
    ] {
        sqlx::raw_sql(&stmt)
            .execute(store.pool())
            .await
            .unwrap_or_else(|e| panic!("{stmt}: {e}"));
    }
    let void_upgrade = vybelog_graph::schema::upgrades()
        .into_iter()
        .find(|u| u.table == "edge_void")
        .expect("an upgrade for the voidable edge types");
    let (applied,): (i64,) = sqlx::query_as(&void_upgrade.applied)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        applied, 0,
        "the probe did not notice the older voidable types"
    );
    store.migrate().await.expect("upgrade the voidings");
    let run = store.put_run(&older).await.unwrap();
    store
        .void_edges(
            EdgeType::Takes,
            &decision,
            &item,
            "upgrade test: taken by mistake",
            &run,
        )
        .await
        .expect("a `takes` can be voided after the upgrade");

    // Applied on every server start, so once is enough: each upgrade's own
    // probe now reports it in place, and a second pass has nothing to alter.
    for upgrade in vybelog_graph::schema::upgrades() {
        let (applied,): (i64,) = sqlx::query_as(&upgrade.applied)
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_ne!(applied, 0, "`{}` would be applied again", upgrade.what);
    }
    store.migrate().await.expect("second migrate");
}
