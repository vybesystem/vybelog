//! Writes the generated DDL to `docs/generated/schema.sql` and checks it is
//! complete.
//!
//! The schema in the documentation is emitted from [`vybelog_graph::schema`], not
//! transcribed by hand. A hand-copied schema drifts from the code silently, and
//! a value in a committed file is not a value in a running process.

use std::fmt::Write as _;

use vybelog_core::edge::EdgeType;
use vybelog_core::node::NodeType;

/// `/health` decides readiness from `view_names`, so a view it fails to parse
/// out of the DDL is a view whose absence would go unreported.
#[test]
fn every_view_is_named() {
    let names = vybelog_graph::schema::view_names();
    assert_eq!(
        names.len(),
        vybelog_graph::schema::views().len(),
        "view_names() missed a view: {names:?}"
    );
    assert!(names.iter().any(|n| n == "node_label"), "{names:?}");
}

#[test]
fn generated_schema_is_complete_and_written_to_docs() {
    let stmts = vybelog_graph::schema::statements();

    let mut sql = String::new();
    sql.push_str(
        "-- GENERATED FILE - do not edit.\n\
         -- Emitted by `cargo test -p vybelog-graph --test schema_snapshot`\n\
         -- from crates/vybelog-graph/src/schema.rs, which derives the endpoint\n\
         -- constraints from vybelog_core::RULES.\n\n",
    );
    for s in &stmts {
        let _ = writeln!(sql, "{s}\n");
    }

    // Every node type must have a table, or a write path silently has nowhere
    // to go.
    for ty in NodeType::ALL {
        assert!(
            sql.contains(&format!("CREATE TABLE IF NOT EXISTS `{}`", ty.table())),
            "no table generated for node type {ty}"
        );
        assert!(
            sql.contains(&format!("'{}'", ty.as_str())),
            "node type {ty} never appears in the generated DDL"
        );
    }

    // Every row-stored edge must appear in the endpoint CHECK, or it would be
    // rejected at runtime despite being a legal part of the model.
    let check = vybelog_graph::schema::endpoint_check_expression();
    for edge in EdgeType::ALL {
        if edge.is_row_stored() {
            assert!(
                check.contains(&format!("etype = '{}'", edge.as_str())),
                "edge {edge} is row-stored but has no branch in the endpoint CHECK"
            );
        } else {
            assert!(
                !check.contains(&format!("etype = '{}'", edge.as_str())),
                "column-stored edge {edge} leaked into the edge table's CHECK, \
                 creating a second source of truth for a mandatory constraint"
            );
        }
    }

    // The lifecycle edges must be the ones demanding a reason.
    let reason = vybelog_graph::schema::reason_check_expression();
    for edge in [
        EdgeType::Supersedes,
        EdgeType::Retracts,
        EdgeType::Contradicts,
    ] {
        assert!(
            reason.contains(edge.as_str()),
            "{edge} does not require a reason in SQL"
        );
    }

    // A decision answers a question as a claim does.
    assert!(
        check.contains("(etype = 'answers' AND src_type IN ('Claim', 'Decision')"),
        "the endpoint CHECK does not let a Decision answer a Question"
    );

    // Voiding names exactly the edges RULES calls voidable, and the table
    // that holds voidings checks against that list.
    let void = vybelog_graph::schema::void_check_expression();
    for edge in EdgeType::ALL {
        assert_eq!(
            void.contains(&format!("'{}'", edge.as_str())),
            edge.is_voidable(),
            "{edge} is wrongly {} the voidable list: {void}",
            if edge.is_voidable() {
                "absent from"
            } else {
                "in"
            }
        );
    }
    assert!(sql.contains("CREATE TABLE IF NOT EXISTS `edge_void`"));
    assert!(sql.contains(&format!("CONSTRAINT ck_edge_void_etype CHECK ({void})")));

    // An upgrade's probe compares a stored CHECK with the generated one after
    // normalising both; the normal form must survive Dolt's rewriting.
    assert_eq!(
        vybelog_graph::schema::normalize_check(
            "((`etype` = 'answers') AND (`src_type` IN ('Claim', 'Decision')))"
        ),
        vybelog_graph::schema::normalize_check(
            "etype = 'answers' AND src_type IN ('Claim','Decision')"
        ),
    );

    let out = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/generated/schema.sql"
    );
    let dir = std::path::Path::new(out).parent().unwrap();
    std::fs::create_dir_all(dir).expect("create docs/generated");
    std::fs::write(out, &sql).expect("write schema.sql");
}
