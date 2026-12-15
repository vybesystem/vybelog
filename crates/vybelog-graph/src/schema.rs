//! Dolt DDL, generated from [`vybelog_core::RULES`].
//!
//! The endpoint constraints of the model are enforced **in the database**, not by
//! convention, and the DDL that enforces them is generated from the same table
//! the Rust validator reads. A schema-drift test asserts the generated SQL still
//! names every edge type, so adding an edge to `RULES` without teaching the
//! database about it fails the build rather than silently permitting anything.
//!
//! ## How the constraints actually work
//!
//! Three mechanisms, all declarative, no triggers (Dolt does not support
//! `SIGNAL`, so a trigger cannot reject a write):
//!
//! 1. **A typed spine.** `node(id, ntype)` carries a `UNIQUE KEY (id, ntype)`.
//!    Every edge row stores its endpoints' *types* alongside their ids and holds
//!    a composite foreign key `(src_id, src_type) -> node(id, ntype)`. An edge
//!    therefore cannot lie about what it points at: claiming an `Agent` is a
//!    `Claim` fails the foreign key, not merely a convention.
//!
//! 2. **A generated `CHECK` over the type triple.** With truthful types
//!    guaranteed by (1), a plain row-local `CHECK` on
//!    `(etype, src_type, dst_type)` is enough to enforce every row-stored
//!    endpoint rule.
//!
//! 3. **`under-config` as a `NOT NULL` column.** See
//!    [`vybelog_core::EdgeStorage::Column`] — a separate edge row could always be
//!    forgotten, a `NOT NULL` foreign key cannot be.
//!
//! A fourth, narrower mechanism handles `caveated-by`, whose destination must be
//! a `Claim` *whose kind is `caveat`*: `claim` carries `UNIQUE KEY (id, kind)`
//! and the edge holds a nullable composite foreign key to it. NULL columns skip
//! foreign-key checks (MATCH SIMPLE), so the column is NULL for every other
//! edge type and `'caveat'` for this one — verified against Dolt 2.3.3.
//!
//! A fifth handles voiding. A mistaken edge is never deleted: an `edge_void`
//! row names it, and every view that derives a status skips an edge that has
//! one. Which edges may be voided is generated from [`RULES`] like everything
//! else, and the void row's composite foreign key `(edge_id, etype)` into
//! `edge (id, etype)` keeps the type it is checked against truthful, as the
//! spine does for nodes.
//!
//! A sixth is not a constraint on edges at all: `register_id`, the human ids a
//! project gives its owed items (docs/07 §2.1). Which prefix names which node
//! type is generated from [`vybelog_core::Register`], and the primary key is the
//! id itself, so two writers taking one number conflict on one row.

use vybelog_core::node::{ClaimKind, NodeType};
use vybelog_core::nodes::{ClaimStatus, DecisionStatus, ExperimentStatus, RunMark};
use vybelog_core::{EdgeStorage, EdgeType, RULES, Register};

/// Width of an identifier column. `clm-` + 12 hex is 16; 24 leaves headroom.
const ID_LEN: usize = 24;

/// Width of a track name; `TrackName::MAX_LEN`.
const TRACK_LEN: usize = vybelog_core::track::TrackName::MAX_LEN;

/// Width of a project name. Matches the longest name a `/mcp/<project>`
/// endpoint accepts.
pub const PROJECT_LEN: usize = 64;

/// Quote a list of string literals for an SQL `IN (...)`.
fn sql_in(values: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    values
        .into_iter()
        .map(|v| format!("'{}'", v.as_ref()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The `CHECK` expression enforcing every row-stored endpoint rule of the model.
///
/// `under-config` is deliberately absent: it is column-stored, so any attempt to
/// insert it as an edge row matches no branch and is rejected.
pub fn endpoint_check_expression() -> String {
    let mut branches = Vec::new();
    for rule in RULES.iter() {
        if !matches!(rule.storage, EdgeStorage::Table) {
            continue;
        }
        let src = sql_in(rule.src.iter().map(|t| t.as_str()));
        let dst = sql_in(rule.dst.iter().map(|t| t.as_str()));
        let kind = match rule.dst_claim_kind {
            Some(k) => format!("dst_claim_kind = '{}'", k.as_str()),
            None => "dst_claim_kind IS NULL".to_string(),
        };
        branches.push(format!(
            "    (etype = '{}' AND src_type IN ({src}) AND dst_type IN ({dst}) AND {kind})",
            rule.edge.as_str()
        ));
    }
    branches.join("\n    OR\n")
}

/// The `CHECK` expression naming the edge types a row may have: every
/// row-stored edge of [`EdgeType::ALL`].
pub fn etype_check_expression() -> String {
    format!(
        "etype IN ({})",
        sql_in(
            EdgeType::ALL
                .iter()
                .filter(|e| e.is_row_stored())
                .map(|e| e.as_str())
        )
    )
}

/// The `CHECK` expression pairing each register's prefix with the node type
/// its items are, from [`Register::ALL`].
pub fn register_check_expression() -> String {
    Register::ALL
        .iter()
        .map(|r| {
            format!(
                "(prefix = '{}' AND ntype = '{}')",
                r.prefix(),
                r.node_type().as_str()
            )
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// The `CHECK` expression requiring a reason on lifecycle edges.
pub fn reason_check_expression() -> String {
    let needs: Vec<_> = RULES
        .iter()
        .filter(|r| r.requires_reason)
        .map(|r| r.edge.as_str())
        .collect();
    format!(
        "etype NOT IN ({}) OR (reason IS NOT NULL AND TRIM(reason) <> '')",
        sql_in(needs)
    )
}

/// The `CHECK` expression naming the edges a voiding may name, from
/// [`vybelog_core::EndpointRule::voidable`].
pub fn void_check_expression() -> String {
    let voidable: Vec<_> = RULES
        .iter()
        .filter(|r| r.voidable && matches!(r.storage, EdgeStorage::Table))
        .map(|r| r.edge.as_str())
        .collect();
    format!("etype IN ({})", sql_in(voidable))
}

/// A `CHECK` clause with everything Dolt changes when it stores one taken
/// out: case, whitespace, backquotes and parentheses.
///
/// Dolt reports `a = 'x' AND b IN ('y')` back as
/// `((`a` = 'x') AND (`b` IN ('y')))`. What is left after this is the same
/// for both, so a generated constraint can be compared with the one a
/// database holds, which is how [`upgrades`] knows an endpoint rule changed.
pub fn normalize_check(clause: &str) -> String {
    clause
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '(' | ')' | '`') && !c.is_whitespace())
        .collect()
}

/// SQL applying [`normalize_check`] to the column `expr`.
fn normalize_check_sql(expr: &str) -> String {
    let mut sql = format!("LOWER({expr})");
    for gone in [
        "'('", "')'", "'`'", "' '", "CHAR(9)", "CHAR(10)", "CHAR(13)",
    ] {
        sql = format!("REPLACE({sql}, {gone}, '')");
    }
    sql
}

/// A node type's attribute table, with the constant-`ntype` trick that ties it
/// to the spine.
fn type_table(ty: NodeType, columns: &str, extra: &str) -> String {
    let name = ty.table();
    let tyname = ty.as_str();
    let extra = if extra.trim().is_empty() {
        String::new()
    } else {
        format!(",\n{extra}")
    };
    format!(
        "CREATE TABLE IF NOT EXISTS `{name}` (
  id      VARCHAR({ID_LEN}) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a {tyname}. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT '{tyname}',
{columns}
  CONSTRAINT ck_{name}_ntype CHECK (ntype = '{tyname}'),
  CONSTRAINT fk_{name}_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype){extra}
) ENGINE=InnoDB;"
    )
}

/// Every DDL statement, in dependency order.
///
/// Safe to run repeatedly: every statement is `IF NOT EXISTS` or `CREATE OR
/// REPLACE`. This is the schema of a *new* database; one created by an older
/// build also needs [`upgrades`], which [`crate::GraphStore::migrate`] applies
/// before the tables, so that a new table may refer to what one added.
pub fn statements() -> Vec<String> {
    let mut out = tables();
    out.extend(views());
    out
}

/// A change to a table that an older build already created.
///
/// `CREATE TABLE IF NOT EXISTS` leaves an existing table exactly as it was, so
/// a column that changed since has to be altered. Each upgrade carries its own
/// probe because the schema is applied on every start: it must cost one
/// catalogue read when there is nothing to do, and never a Dolt commit.
#[derive(Debug, Clone)]
pub struct Upgrade {
    /// What this brings up to date, for the log line.
    pub what: &'static str,
    /// The table it alters. A database without that table has nothing to
    /// upgrade: [`tables`] will create it as it is now.
    pub table: &'static str,
    /// A query returning one integer: non-zero when the upgrade is already in
    /// place.
    pub applied: String,
    /// The statements that apply it.
    pub ddl: Vec<String>,
}

/// Upgrades for databases created before the current [`tables`].
///
/// Every one is additive: a column widened or added, a key added, a
/// constraint replaced by one that accepts everything the old one did.
pub fn upgrades() -> Vec<Upgrade> {
    let column = |table: &str, column: &str, and: &str| {
        format!(
            "SELECT COUNT(*) FROM information_schema.columns \
              WHERE table_schema = DATABASE() AND table_name = '{table}' \
                AND column_name = '{column}'{and}"
        )
    };
    let endpoints = endpoint_check_expression();
    let etypes = etype_check_expression();
    let voidable = void_check_expression();
    vec![
        Upgrade {
            what: "claim.method is unbounded text",
            table: "claim",
            applied: column("claim", "method", " AND LOWER(data_type) = 'text'"),
            ddl: vec!["ALTER TABLE `claim` MODIFY COLUMN method TEXT NULL".into()],
        },
        Upgrade {
            what: "artifact.path_or_sha is unbounded text",
            table: "artifact",
            applied: column("artifact", "path_or_sha", " AND LOWER(data_type) = 'text'"),
            ddl: vec!["ALTER TABLE `artifact` MODIFY COLUMN path_or_sha TEXT NOT NULL".into()],
        },
        Upgrade {
            what: "run.project exists",
            table: "run",
            applied: column("run", "project", ""),
            ddl: vec![
                format!("ALTER TABLE `run` ADD COLUMN project VARCHAR({PROJECT_LEN}) NULL"),
                "ALTER TABLE `run` ADD KEY ix_run_project (project)".into(),
            ],
        },
        // docs/06 §2.1: the track a write belongs to, and the part it plays.
        Upgrade {
            what: "run.track exists",
            table: "run",
            applied: column("run", "track", ""),
            ddl: vec![
                format!("ALTER TABLE `run` ADD COLUMN track VARCHAR({TRACK_LEN}) NULL"),
                "ALTER TABLE `run` ADD KEY ix_run_track (track)".into(),
            ],
        },
        // Two upgrades, not one statement: Dolt cannot add a column and a
        // constraint on it together, and each has its own probe so that a
        // crash between them is finished by the next start.
        Upgrade {
            what: "run.mark exists",
            table: "run",
            applied: column("run", "mark", ""),
            ddl: vec!["ALTER TABLE `run` ADD COLUMN mark VARCHAR(12) NULL".into()],
        },
        Upgrade {
            what: "run.mark is checked",
            table: "run",
            applied: "SELECT COUNT(*) FROM information_schema.check_constraints \
                       WHERE constraint_schema = DATABASE() AND constraint_name = 'ck_run_mark'"
                .into(),
            ddl: vec![format!(
                "ALTER TABLE `run` ADD CONSTRAINT ck_run_mark \
                 CHECK (mark IS NULL OR mark IN ({}))",
                sql_in(RunMark::ALL.iter().map(|m| m.as_str()))
            )],
        },
        // The target of `edge_void`'s composite foreign key, which [`tables`]
        // creates after this has run.
        Upgrade {
            what: "edge has a unique key on (id, etype)",
            table: "edge",
            applied: "SELECT COUNT(*) FROM information_schema.statistics \
                       WHERE table_schema = DATABASE() AND table_name = 'edge' \
                         AND index_name = 'uk_edge_id_type'"
                .into(),
            ddl: vec!["ALTER TABLE `edge` ADD UNIQUE KEY uk_edge_id_type (id, etype)".into()],
        },
        // `CREATE TABLE IF NOT EXISTS` keeps the endpoint rules a table was
        // made with, so a rule added to `RULES` since (a Decision answering a
        // Question was the first) is refused by the database until this
        // replaces the constraint. Compared whole, so the next change to
        // `RULES` is applied by this same entry.
        Upgrade {
            what: "edge's endpoint rules match RULES",
            table: "edge",
            applied: format!(
                "SELECT COUNT(*) FROM information_schema.check_constraints \
                  WHERE constraint_schema = DATABASE() AND constraint_name = 'ck_edge_endpoints' \
                    AND {} = '{}'",
                normalize_check_sql("check_clause"),
                normalize_check(&endpoints).replace('\'', "''"),
            ),
            // One statement, so it is applied whole or not at all: as two, a
            // crash between them left no constraint, and every later start
            // failed trying to drop it again.
            ddl: vec![format!(
                "ALTER TABLE `edge` DROP CHECK ck_edge_endpoints, \
                 ADD CONSTRAINT ck_edge_endpoints CHECK (\n{endpoints}\n  )"
            )],
        },
        // The edge types and the voidable ones are kept whole the same way, so
        // the owed register's `takes` and `waits-on` (docs/07 §2.2), and the
        // next edge after them, are accepted by an older database.
        Upgrade {
            what: "edge's types match EdgeType",
            table: "edge",
            applied: check_is("ck_edge_etype", &etypes),
            ddl: vec![format!(
                "ALTER TABLE `edge` DROP CHECK ck_edge_etype, \
                 ADD CONSTRAINT ck_edge_etype CHECK ({etypes})"
            )],
        },
        Upgrade {
            what: "edge_void's types match the voidable edges",
            table: "edge_void",
            applied: check_is("ck_edge_void_etype", &voidable),
            ddl: vec![format!(
                "ALTER TABLE `edge_void` DROP CHECK ck_edge_void_etype, \
                 ADD CONSTRAINT ck_edge_void_etype CHECK ({voidable})"
            )],
        },
    ]
}

/// A probe for [`Upgrade::applied`]: non-zero when the constraint `name`
/// holds `expr`, compared whole as [`normalize_check`] leaves both.
fn check_is(name: &str, expr: &str) -> String {
    format!(
        "SELECT COUNT(*) FROM information_schema.check_constraints \
          WHERE constraint_schema = DATABASE() AND constraint_name = '{name}' \
            AND {} = '{}'",
        normalize_check_sql("check_clause"),
        normalize_check(expr).replace('\'', "''"),
    )
}

/// The tables, in dependency order.
pub fn tables() -> Vec<String> {
    let node_types = sql_in(NodeType::ALL.iter().map(|t| t.as_str()));
    let claim_kinds = sql_in(ClaimKind::ALL.iter().map(|k| k.as_str()));
    let claim_statuses = sql_in(ClaimStatus::ALL.iter().map(|s| s.as_str()));
    let decision_statuses = sql_in(DecisionStatus::ALL.iter().map(|s| s.as_str()));
    let experiment_statuses = sql_in(ExperimentStatus::ALL.iter().map(|s| s.as_str()));

    let mut out = Vec::new();

    // ---- The spine -------------------------------------------------------
    // Rows carry no created_at and no created_by: "edges carry WHY, Dolt
    // carries WHEN". Provenance is the `produced-by` edge, and omitting
    // per-row authorship is what lets two agents who reach the same finding on
    // two branches write a byte-identical row that merges without conflict.
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS `node` (
  id     VARCHAR({ID_LEN}) NOT NULL PRIMARY KEY,
  ntype  VARCHAR(16) NOT NULL,
  UNIQUE KEY uk_node_id_type (id, ntype),
  KEY ix_node_ntype (ntype),
  CONSTRAINT ck_node_ntype CHECK (ntype IN ({node_types}))
) ENGINE=InnoDB;"
    ));

    // ---- Attribute tables, config first (claim/experiment depend on it) ---
    out.push(type_table(
        NodeType::Config,
        "  name    VARCHAR(255) NOT NULL,",
        "",
    ));
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS `config_kv` (
  config_id VARCHAR({ID_LEN}) NOT NULL,
  `k`       VARCHAR(191) NOT NULL,
  `v`       TEXT NOT NULL,
  PRIMARY KEY (config_id, `k`),
  CONSTRAINT fk_config_kv_config FOREIGN KEY (config_id) REFERENCES `config` (id)
) ENGINE=InnoDB;"
    ));

    out.push(type_table(
        NodeType::Claim,
        &format!(
            "  `text`    TEXT NOT NULL,
  kind      VARCHAR(8) NOT NULL,
  -- Declared status: frozen at write time. Lifecycle truth is computed by the
  -- `claim_effective` view from the edges, because an append-only row can never
  -- be corrected and a stale `superseded` flag is exactly the defect of
  -- document-centric stores.
  status    VARCHAR(12) NOT NULL,
  -- `under-config` is MANDATORY. NOT NULL plus a foreign key is what
  -- makes that a schema-level rejection rather than a lint.
  config_id VARCHAR({ID_LEN}) NOT NULL,
  n         BIGINT NULL,
  metric    VARCHAR(191) NULL,
  `value`   DOUBLE NULL,
  sigma     DOUBLE NULL,
  -- Unbounded: agents write how a claim was established as a sentence, and at
  -- VARCHAR(191) one write in twelve was refused for it.
  method    TEXT NULL,
  -- Target for `caveated-by`'s composite foreign key.
  UNIQUE KEY uk_claim_id_kind (id, kind),
  KEY ix_claim_config (config_id),
  KEY ix_claim_n (n),"
        ),
        &format!(
            "  CONSTRAINT fk_claim_config FOREIGN KEY (config_id) REFERENCES `config` (id),
  CONSTRAINT ck_claim_kind CHECK (kind IN ({claim_kinds})),
  CONSTRAINT ck_claim_status CHECK (status IN ({claim_statuses})),
  CONSTRAINT ck_claim_n CHECK (n IS NULL OR n >= 0),
  CONSTRAINT ck_claim_sigma CHECK (sigma IS NULL OR sigma >= 0)"
        ),
    ));

    out.push(type_table(
        NodeType::Decision,
        "  `text`    TEXT NOT NULL,
  rationale TEXT NOT NULL,
  status    VARCHAR(12) NOT NULL,",
        &format!("  CONSTRAINT ck_decision_status CHECK (status IN ({decision_statuses}))"),
    ));

    out.push(type_table(
        NodeType::Question,
        "  `text` TEXT NOT NULL,",
        "",
    ));

    out.push(type_table(
        NodeType::Experiment,
        &format!(
            "  name      VARCHAR(191) NOT NULL,
  protocol  TEXT NOT NULL,
  status    VARCHAR(12) NOT NULL,
  -- Mandatory for the same reason as on `claim`.
  config_id VARCHAR({ID_LEN}) NOT NULL,
  KEY ix_experiment_config (config_id),"
        ),
        &format!(
            "  CONSTRAINT fk_experiment_config FOREIGN KEY (config_id) REFERENCES `config` (id),
  CONSTRAINT ck_experiment_status CHECK (status IN ({experiment_statuses}))"
        ),
    ));

    out.push(type_table(
        NodeType::Measurement,
        "  metric  VARCHAR(191) NOT NULL,
  `value` DOUBLE NOT NULL,
  units   VARCHAR(64) NOT NULL,
  n       BIGINT NULL,
  sigma   DOUBLE NULL,",
        "  CONSTRAINT ck_measurement_n CHECK (n IS NULL OR n >= 0),
  CONSTRAINT ck_measurement_sigma CHECK (sigma IS NULL OR sigma >= 0)",
    ));

    out.push(type_table(
        NodeType::Artifact,
        "  kind        VARCHAR(32) NOT NULL,
  path_or_sha TEXT NOT NULL,",
        "",
    ));

    out.push(type_table(
        NodeType::Agent,
        "  name         VARCHAR(191) NOT NULL,
  capabilities TEXT NOT NULL,",
        "",
    ));

    // A Run is "immutable once ended". `ended` is the single permitted
    // mutation and is excluded from the id hash so that `produced-by` edges
    // written mid-run do not dangle when the run finishes.
    //
    // `project` scopes reads. It sits on the Run rather than on each node so
    // that a finding two projects both reach is still one row with two
    // `produced-by` edges, and belongs to both.
    out.push(type_table(
        NodeType::Run,
        &format!(
            "  started VARCHAR(40) NOT NULL,
  ended   VARCHAR(40) NULL,
  image   VARCHAR(255) NOT NULL,
  host    VARCHAR(191) NOT NULL,
  project VARCHAR({PROJECT_LEN}) NULL,
  track   VARCHAR({TRACK_LEN}) NULL,
  mark    VARCHAR(12) NULL,
  KEY ix_run_project (project),
  KEY ix_run_track (track),"
        ),
        &format!(
            "  CONSTRAINT ck_run_mark CHECK (mark IS NULL OR mark IN ({}))",
            sql_in(RunMark::ALL.iter().map(|m| m.as_str()))
        ),
    ));

    // ---- Edges -----------------------------------------------------------
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS `edge` (
  id             VARCHAR({ID_LEN}) NOT NULL PRIMARY KEY,
  etype          VARCHAR(16) NOT NULL,
  src_id         VARCHAR({ID_LEN}) NOT NULL,
  src_type       VARCHAR(16) NOT NULL,
  dst_id         VARCHAR({ID_LEN}) NOT NULL,
  dst_type       VARCHAR(16) NOT NULL,
  -- Non-NULL only for `caveated-by`; NULL skips the foreign key below.
  dst_claim_kind VARCHAR(8) NULL,
  reason         TEXT NULL,
  -- Target of `edge_void`'s foreign key, which makes a voiding's copy of the
  -- type it voided truthful.
  UNIQUE KEY uk_edge_id_type (id, etype),
  KEY ix_edge_dst (etype, dst_id),
  KEY ix_edge_src (etype, src_id),
  -- These two make an endpoint's declared type unforgeable.
  CONSTRAINT fk_edge_src FOREIGN KEY (src_id, src_type) REFERENCES `node` (id, ntype),
  CONSTRAINT fk_edge_dst FOREIGN KEY (dst_id, dst_type) REFERENCES `node` (id, ntype),
  -- Forces `caveated-by` to land on a Claim whose kind really is `caveat`.
  CONSTRAINT fk_edge_dst_kind FOREIGN KEY (dst_id, dst_claim_kind) REFERENCES `claim` (id, kind),
  CONSTRAINT ck_edge_etype CHECK ({}),
  -- Nothing supersedes, contradicts or caveats itself.
  CONSTRAINT ck_edge_no_self_loop CHECK (src_id <> dst_id),
  CONSTRAINT ck_edge_endpoints CHECK (
{}
  ),
  CONSTRAINT ck_edge_reason CHECK ({})
) ENGINE=InnoDB;",
        etype_check_expression(),
        endpoint_check_expression(),
        reason_check_expression()
    ));

    // ---- Voidings --------------------------------------------------------
    // The recorded way out of an edge asserted by mistake. Nothing is deleted:
    // the edge stays, this row says it was wrong and why, and the views below
    // derive status as if the edge were absent.
    //
    // A voiding is not an edge. Edges join nodes, and this names an edge, so
    // nothing can point at a voiding and nothing can void one; the way back
    // from a mistaken voiding is to assert the edge again with a new reason.
    //
    // Unlike a node it carries its writer, as `run_id`: an edge says nothing
    // of who asserted it, but a voiding nobody wrote would be an anonymous
    // edit of history, so its provenance is mandatory, and mandatory is a
    // NOT NULL column here, as `under-config` is on a claim. The run is part
    // of its content hash, so two voidings never contend for one row.
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS `edge_void` (
  id      VARCHAR({ID_LEN}) NOT NULL PRIMARY KEY,
  edge_id VARCHAR({ID_LEN}) NOT NULL,
  -- The voided edge's type, for the CHECK below; the foreign key makes it true.
  etype   VARCHAR(16) NOT NULL,
  reason  TEXT NOT NULL,
  -- Who voided it and when: a Run, ran-as an Agent.
  run_id  VARCHAR({ID_LEN}) NOT NULL,
  KEY ix_edge_void_edge (edge_id, etype),
  CONSTRAINT fk_edge_void_edge FOREIGN KEY (edge_id, etype) REFERENCES `edge` (id, etype),
  CONSTRAINT fk_edge_void_run FOREIGN KEY (run_id) REFERENCES `run` (id),
  CONSTRAINT ck_edge_void_etype CHECK ({}),
  CONSTRAINT ck_edge_void_reason CHECK (TRIM(reason) <> '')
) ENGINE=InnoDB;",
        void_check_expression()
    ));

    // ---- Registers (docs/07 §2.1) ---------------------------------------
    // The human id a project gives an owed item: `OW-<n>` names node X in
    // project P. No timestamp and no author, as on every row: the node's
    // `produced-by` says who recorded it and when. The id is the primary key,
    // so two writers that take the same number conflict on this row, which
    // Dolt refuses (SQLSTATE 40001) and the store retries; nothing here is
    // ever updated or deleted, so a number is never given twice.
    out.push(format!(
        "CREATE TABLE IF NOT EXISTS `register_id` (
  project VARCHAR({PROJECT_LEN}) NOT NULL,
  prefix  VARCHAR(4) NOT NULL,
  n       INT UNSIGNED NOT NULL,
  node_id VARCHAR({ID_LEN}) NOT NULL,
  ntype   VARCHAR(16) NOT NULL,
  PRIMARY KEY (project, prefix, n),
  -- One node has one id in a register of a project.
  UNIQUE KEY uk_register_id_node (node_id, project, prefix),
  -- The node's declared type is truthful, as on every attribute table.
  CONSTRAINT fk_register_id_node FOREIGN KEY (node_id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT ck_register_id_n CHECK (n > 0),
  CONSTRAINT ck_register_id_prefix CHECK ({})
) ENGINE=InnoDB;",
        register_check_expression()
    ));

    out
}

/// The name of every view [`views`] creates, read out of the DDL itself.
///
/// Derived rather than listed so that a view added to [`views`] is covered by
/// the readiness probe automatically. A hand-kept list is how `node_label` came
/// to be missing from a live database while `/health` reported ready: the probe
/// checked one sentinel view, and a schema migrated before `node_label` existed
/// still had that one.
pub fn view_names() -> Vec<String> {
    const MARKER: &str = "CREATE OR REPLACE VIEW `";
    views()
        .iter()
        .filter_map(|stmt| {
            let rest = &stmt[stmt.find(MARKER)? + MARKER.len()..];
            Some(rest[..rest.find('`')?].to_string())
        })
        .collect()
}

/// `edge` aliased `alias`, joined to its voidings; with [`unvoided`] in the
/// `WHERE`, only the edges nobody voided.
///
/// An anti-join rather than `NOT EXISTS (SELECT ... FROM edge_void ...)`.
/// Measured on a copy of the live graph (4,681 nodes, 4,960 edges), Dolt took
/// 1.6 s to list active claims through the correlated form, against 0.41 s
/// before voidings existed, and 0.47 s through this one; the open
/// contradictions, which read claims twice, went from 0.41 s to 3.2 s and back.
fn live_edge(alias: &str) -> String {
    format!("`edge` {alias} LEFT JOIN `edge_void` {alias}_v ON {alias}_v.edge_id = {alias}.id")
}

/// The condition [`live_edge`]'s join needs: the edge has no voiding.
fn unvoided(alias: &str) -> String {
    format!("{alias}_v.edge_id IS NULL")
}

/// The ids of what an unvoided edge of type `etype` points at, one row each.
///
/// The status views join this rather than asking `EXISTS (...)` per row. On a
/// copy of the live graph at 7,946 nodes (2026-10-29, Dolt 2.3.3) the
/// correlated form took 100 to 190 s to list claims, and the open
/// contradictions, which read them twice, as long again; this one takes 0.04 s
/// for the same answer, however many claims there are.
fn standing(etype: &str) -> String {
    standing_any(&[etype])
}

/// [`standing`] for several edge types at once.
fn standing_any(etypes: &[&str]) -> String {
    let list = etypes
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT e.dst_id FROM {e} WHERE e.etype IN ({list}) AND {live} GROUP BY e.dst_id",
        e = live_edge("e"),
        live = unvoided("e")
    )
}

/// The derived views: the model's read surface.
pub fn views() -> Vec<String> {
    vec![
        // `under-config` is column-stored, so traversal would not see it. This
        // view unions it back in and keeps the edge model honest.
        "CREATE OR REPLACE VIEW `graph_edge` AS
  SELECT id, etype, src_id, src_type, dst_id, dst_type, reason FROM `edge`
  UNION ALL
  SELECT CONCAT('uc-', id), 'under-config', id, 'Claim', config_id, 'Config', NULL FROM `claim`
  UNION ALL
  SELECT CONCAT('uc-', id), 'under-config', id, 'Experiment', config_id, 'Config', NULL FROM `experiment`;"
            .to_string(),
        // Effective status, computed from edges so it cannot go stale.
        // `retracts` outranks `supersedes`: a withdrawn belief is withdrawn even
        // if something else also replaced it. A voided edge counts for
        // nothing, here and in every view below; the condition is spelled out
        // in each rather than read through a view of live edges, for the
        // reason `question_effective` gives, and as an anti-join joined once
        // per view (`standing`), for the reasons `live_edge` and `standing` give.
        format!(
            "CREATE OR REPLACE VIEW `claim_effective` AS
  SELECT c.id, c.`text`, c.kind, c.status AS declared_status,
         CASE
           WHEN r.dst_id IS NOT NULL THEN 'retracted'
           WHEN s.dst_id IS NOT NULL THEN 'superseded'
           ELSE 'active'
         END AS effective_status,
         c.config_id, c.n, c.metric, c.`value`, c.sigma, c.method
  FROM `claim` c
  LEFT JOIN ({r}) r ON r.dst_id = c.id
  LEFT JOIN ({s}) s ON s.dst_id = c.id;",
            r = standing("retracts"),
            s = standing("supersedes")
        ),
        format!(
            "CREATE OR REPLACE VIEW `decision_effective` AS
  SELECT d.id, d.`text`, d.rationale, d.status AS declared_status,
         CASE
           WHEN r.dst_id IS NOT NULL THEN 'retracted'
           WHEN s.dst_id IS NOT NULL THEN 'superseded'
           ELSE 'active'
         END AS effective_status
  FROM `decision` d
  LEFT JOIN ({r}) r ON r.dst_id = d.id
  LEFT JOIN ({s}) s ON s.dst_id = d.id;",
            r = standing("retracts"),
            s = standing("supersedes")
        ),
        // The model lists Question.status as open|answered; an inbound `answers`
        // edge is the only thing that can make it answered, so it is computed
        // rather than stored.
        //
        // "Answered" means by a claim or decision that still stands, and
        // standing is spelled out here as it is in `claim_effective` — nothing
        // retracts or supersedes the answer — rather than by joining that view.
        // Joined, the whole view was recomputed for every question: 5.8 s for
        // 73 questions over 688 claims, where this takes 0.2 s for the same
        // answer.
        format!(
            "CREATE OR REPLACE VIEW `question_effective` AS
  SELECT q.id, q.`text`,
         CASE WHEN a.dst_id IS NOT NULL THEN 'answered' ELSE 'open' END AS effective_status
  FROM `question` q
  LEFT JOIN (SELECT e.dst_id
               FROM {e}
               LEFT JOIN ({gone}) g ON g.dst_id = e.src_id
              WHERE e.etype = 'answers' AND {live_e} AND g.dst_id IS NULL
              GROUP BY e.dst_id) a ON a.dst_id = q.id;",
            e = live_edge("e"),
            gone = standing_any(&["retracts", "supersedes"]),
            live_e = unvoided("e")
        ),
        // One readable label per node, whatever its type. Backs the
        // neighbourhood read: every response is capped, and returns a summary
        // plus node ids to drill into, which needs a way to render an
        // arbitrary id as something a reader recognises.
        "CREATE OR REPLACE VIEW `node_label` AS
    SELECT id, 'Claim'       AS ntype, `text`                                        AS label FROM `claim`
    UNION ALL SELECT id, 'Decision',    `text`                                                FROM `decision`
    UNION ALL SELECT id, 'Question',    `text`                                                FROM `question`
    UNION ALL SELECT id, 'Experiment',  name                                                  FROM `experiment`
    UNION ALL SELECT id, 'Measurement', CONCAT(metric, ' = ', `value`, ' ', units)            FROM `measurement`
    UNION ALL SELECT id, 'Artifact',    CONCAT(kind, ': ', path_or_sha)                       FROM `artifact`
    UNION ALL SELECT id, 'Agent',       name                                                  FROM `agent`
    UNION ALL SELECT id, 'Run',         CONCAT(image, ' on ', host, ' started ', started)     FROM `run`
    UNION ALL SELECT id, 'Config',      name                                                  FROM `config`;"
            .to_string(),
        // "Dolt carries WHEN" is true of rows, but `dolt_history_*` is
        // too slow to sort a read by. Every node written over MCP has a
        // `produced-by` edge to a Run that carries a start time, so that is
        // the clock: the latest run to assert a node is when it was last
        // written. Nodes with no provenance have no row here.
        "CREATE OR REPLACE VIEW `node_written` AS
  SELECT pb.src_id AS id, MAX(r.started) AS written
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by'
   GROUP BY pb.src_id;"
            .to_string(),
        // Which projects a node belongs to: every project one of its runs was
        // tagged with. A node no tagged run produced belongs to none, and is
        // seen only by an unscoped read.
        "CREATE OR REPLACE VIEW `node_project` AS
  SELECT DISTINCT pb.src_id AS id, r.project
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by' AND r.project IS NOT NULL;"
            .to_string(),
        // docs/06 §2.1: what a node is in a track, from the Run that wrote it.
        "CREATE OR REPLACE VIEW `node_track` AS
  SELECT pb.src_id AS id, r.track, r.mark, r.project, r.started AS written
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by' AND r.track IS NOT NULL;"
            .to_string(),
        // The model requires "what is contradicted but unresolved?" to be one hop.
        // Unresolved means both sides are still standing, and the
        // contradiction itself was not voided. The live contradictions are
        // selected first, in a derived table: joined to the voidings beside
        // the two claim views, the same read took four times as long.
        format!(
            "CREATE OR REPLACE VIEW `open_contradiction` AS
  SELECT e.id AS edge_id, e.reason,
         a.id AS claim_a, a.`text` AS text_a, a.config_id AS config_a, a.n AS n_a,
         b.id AS claim_b, b.`text` AS text_b, b.config_id AS config_b, b.n AS n_b
  FROM (SELECT e.id, e.src_id, e.dst_id, e.reason FROM {e}
         WHERE e.etype = 'contradicts' AND {live}) e
  JOIN `claim_effective` a ON a.id = e.src_id
  JOIN `claim_effective` b ON b.id = e.dst_id
  WHERE a.effective_status = 'active'
    AND b.effective_status = 'active';",
            e = live_edge("e"),
            live = unvoided("e")
        ),
    ]
}
