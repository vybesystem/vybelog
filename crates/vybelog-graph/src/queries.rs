//! The seven read queries: the questions a memory for agents has to answer.
//! The schema is built so all of them are cheap, and each is a test.
//!
//! Every one is bounded by a [`Budget`] — the model requires a hard token cap on
//! reads, for the same reason Part 1 tiers `inbox_status` before `inbox`.
//!
//! All of them read the `*_effective` views rather than the stored `status`
//! columns, so an answer can never be stale with respect to the edges.
//!
//! Reads that list nodes take a [`Scope`], because one graph serves every
//! project on the machine. Reads that are handed an id do not: an id is an
//! explicit handle, cited in code comments and commit messages, and it has to
//! resolve wherever it is read from.

use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::mysql::MySqlArguments;
use vybelog_core::id::NodeId;
use vybelog_core::node::NodeType;
use vybelog_core::track::{TrackName, role_matches};

use crate::budget::{Bounded, Budget};
use crate::error::Result;
use crate::store::GraphStore;

/// Which nodes a listing read may return.
///
/// A node belongs to every project one of its runs was tagged with (the
/// `node_project` view). Unscoped, a read sees the whole graph, including
/// nodes no tagged run produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    project: Option<String>,
}

impl Scope {
    /// Every project.
    pub fn all() -> Self {
        Scope::default()
    }

    /// One project.
    pub fn project(name: impl Into<String>) -> Self {
        Scope {
            project: Some(name.into()),
        }
    }

    /// The project this is limited to, if any.
    pub fn project_name(&self) -> Option<&str> {
        self.project.as_deref()
    }

    /// SQL limiting the node whose id is `id_expr` to this scope, with one
    /// placeholder for [`Scope::bind`] to fill; empty when unscoped.
    ///
    /// An uncorrelated `IN`, not `EXISTS (... WHERE np.id = {id_expr} ...)`:
    /// Dolt plans the correlated form as one lookup through the view per row.
    /// On a copy of the live graph at 7,968 nodes (2026-10-29, Dolt 2.3.3) a
    /// project's weak claims took 7.7 to 9.8 s that way and 0.07 s this way,
    /// the same 1,211 rows; its active decisions 6.0 s against 0.07 s. The
    /// subquery's ids are never NULL, so `IN` and `EXISTS` keep the same rows.
    pub(crate) fn clause(&self, id_expr: &str) -> String {
        match self.project {
            Some(_) => format!(
                " AND {id_expr} IN (SELECT np.id FROM `node_project` np WHERE np.project = ?)"
            ),
            None => String::new(),
        }
    }

    /// Bind the placeholder [`Scope::clause`] left, if it left one.
    fn bind<'q>(&'q self, query: Query<'q>) -> Query<'q> {
        match &self.project {
            Some(p) => query.bind(p),
            None => query,
        }
    }
}

type Query<'q> = sqlx::query::Query<'q, sqlx::MySql, MySqlArguments>;

/// Claims joined to when they were last written, the base of every claim
/// listing. Newest first is the default order: `n` is a sample size on a
/// measurement and a count of whatever was checked everywhere else, so
/// ordering by it surfaced the same handful of rows for good.
const CLAIMS: &str = "SELECT ce.*, w.written FROM `claim_effective` ce \
     LEFT JOIN `node_written` w ON w.id = ce.id";

/// Newest first, undated rows last, and a total order so a capped read
/// withholds the same rows each time.
const NEWEST: &str = "(w.written IS NULL), w.written DESC";

/// The day of an RFC 3339 timestamp.
fn day(written: Option<&str>) -> &str {
    written.and_then(|w| w.get(..10)).unwrap_or("undated")
}

/// A claim as returned by a read, with its computed lifecycle status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimRow {
    /// Node id.
    pub id: String,
    /// The belief.
    pub text: String,
    /// `finding` or `caveat`.
    pub kind: String,
    /// Computed from the edges: `active`, `superseded` or `retracted`.
    pub effective_status: String,
    /// The configuration it holds under. Never null.
    pub config_id: String,
    /// Sample size.
    pub n: Option<i64>,
    /// What was measured.
    pub metric: Option<String>,
    /// The value.
    pub value: Option<f64>,
    /// Spread.
    pub sigma: Option<f64>,
    /// How it was established.
    pub method: Option<String>,
    /// When a run last asserted it (RFC 3339), if any run did.
    pub written: Option<String>,
}

impl ClaimRow {
    fn from_row(row: &sqlx::mysql::MySqlRow) -> Self {
        ClaimRow {
            written: row.try_get("written").unwrap_or(None),
            id: row.get("id"),
            text: row.get("text"),
            kind: row.get("kind"),
            effective_status: row.get("effective_status"),
            config_id: row.get("config_id"),
            n: row.try_get("n").unwrap_or(None),
            metric: row.try_get("metric").unwrap_or(None),
            value: row.try_get("value").unwrap_or(None),
            sigma: row.try_get("sigma").unwrap_or(None),
            method: row.try_get("method").unwrap_or(None),
        }
    }

    /// Rendered size, for budgeting.
    ///
    /// Measured from the rendering rather than estimated. The estimate this
    /// replaces left `method` out, and on a graph where `method` is a sentence
    /// that was enough to overrun the cap on most large reads.
    fn size(&self) -> usize {
        self.summary().len() + 1
    }

    /// A one-line rendering: the belief, then its strength.
    ///
    /// The model keeps confidence structured precisely so this line can exist —
    /// "13% better (n=3, ~1.5σ)" versus "166% worse (n=5, t=3.95)" is the
    /// difference that decided whether a change shipped.
    pub fn summary(&self) -> String {
        let mut s = format!("[{}] {}", self.id, self.text);
        let mut bits = Vec::new();
        if let Some(n) = self.n {
            bits.push(format!("n={n}"));
        }
        if let Some(sigma) = self.sigma {
            bits.push(format!("sigma={sigma}"));
        }
        if let Some(m) = &self.method {
            bits.push(m.clone());
        }
        if !bits.is_empty() {
            s.push_str(&format!(" ({})", bits.join(", ")));
        }
        if self.effective_status != "active" {
            s.push_str(&format!(" — {}", self.effective_status));
        }
        s
    }
}

/// One step in a supersession chain: what replaced what, and why.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryStep {
    /// How far back from the starting claim.
    pub depth: i32,
    /// The edge: `supersedes` or `retracts`.
    pub etype: String,
    /// The newer belief.
    pub newer_id: String,
    /// The older belief it displaced.
    pub older_id: String,
    /// The older belief's text.
    pub older_text: String,
    /// Why it was displaced. Never empty on these edge types.
    pub reason: String,
    /// The edge's voidings, oldest first, when it was asserted by mistake.
    /// A voided step no longer displaces anything; it is shown so the
    /// history stays whole.
    pub voided: Vec<Voiding>,
}

/// A record that an edge was asserted by mistake.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Voiding {
    /// Why the edge was wrong.
    pub reason: String,
    /// The agent whose run voided it, if the run names one.
    pub by: Option<String>,
    /// When (RFC 3339): the voiding run's start.
    pub at: String,
}

impl Voiding {
    /// One clause: `VOIDED <when> by <who>: <why>`.
    pub fn summary(&self) -> String {
        let mut s = format!("VOIDED {}", self.at);
        if let Some(by) = &self.by {
            s.push_str(&format!(" by {by}"));
        }
        s.push_str(&format!(": {}", self.reason));
        s
    }
}

impl HistoryStep {
    /// What was displaced, by what and why, then what it used to say.
    ///
    /// In that order because a reply is cut from the end when it overruns its
    /// budget: the old belief can run to thousands of characters, and it is
    /// the text a reader can best afford to lose. A voiding goes before the
    /// old text for the same reason: it says the step does not count.
    pub fn summary(&self) -> String {
        let verb = match self.etype.as_str() {
            "retracts" => "retracted",
            _ => "superseded",
        };
        let mut s = format!(
            "[{}] {verb} by [{}]: {}",
            self.older_id, self.newer_id, self.reason
        );
        for v in &self.voided {
            s.push_str(&format!("\n     {}", v.summary()));
        }
        s.push_str(&format!("\n     was: {}", self.older_text));
        s
    }
}

/// Evidence under a claim.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceRow {
    /// `measured-by` or `derived-from`.
    pub via: String,
    /// The evidence node.
    pub id: String,
    /// Its type.
    pub node_type: String,
    /// Human-readable description.
    pub detail: String,
}

impl EvidenceRow {
    /// A one-line rendering.
    pub fn summary(&self) -> String {
        format!(
            "[{}] {} via {}: {}",
            self.id, self.node_type, self.via, self.detail
        )
    }
}

/// An unresolved contradiction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContradictionRow {
    /// One side.
    pub claim_a: String,
    /// Its text.
    pub text_a: String,
    /// Its configuration.
    pub config_a: String,
    /// The other side.
    pub claim_b: String,
    /// Its text.
    pub text_b: String,
    /// Its configuration.
    pub config_b: String,
    /// Why they were recorded as contradicting.
    pub reason: Option<String>,
    /// Whether the two sides sit under different configurations.
    ///
    /// When true the configuration is the first thing to suspect: one
    /// experiment can give opposite answers under two configurations.
    pub cross_config: bool,
}

impl ContradictionRow {
    /// Both sides, the recorded reason, and the cross-configuration flag.
    ///
    /// The motivating case was one experiment giving opposite answers under
    /// two estimator configurations, so when the two sides differ there, the
    /// configuration is the first thing to suspect. Saying so costs a line and
    /// saves the reader comparing two opaque ids.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "[{}] {}\n  >< [{}] {}",
            self.claim_a, self.text_a, self.claim_b, self.text_b
        );
        if let Some(r) = &self.reason {
            s.push_str(&format!("\n  why: {r}"));
        }
        if self.cross_config {
            s.push_str(&format!(
                "\n  CROSS-CONFIG: {} vs {} — suspect the configuration before the claims",
                self.config_a, self.config_b
            ));
        }
        s
    }
}

/// Something currently held: an active claim or decision, or an open question.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Belief {
    /// Node id.
    pub id: String,
    /// `Claim`, `Decision` or `Question`.
    pub node_type: String,
    /// What it says.
    pub text: String,
    /// `finding` or `caveat`, on a claim.
    pub kind: Option<String>,
    /// Why, on a decision.
    pub rationale: Option<String>,
    /// Sample size, on a claim.
    pub n: Option<i64>,
    /// Spread, on a claim.
    pub sigma: Option<f64>,
    /// How it was established, on a claim.
    pub method: Option<String>,
    /// When a run last asserted it (RFC 3339), if any run did.
    pub written: Option<String>,
}

impl Belief {
    fn size(&self) -> usize {
        self.summary().len() + 1
    }

    /// A rendering that says what kind of node this is and how recent, since a
    /// search across three kinds is no use if the reader cannot tell a
    /// decision from the claim that argued for it.
    pub fn summary(&self) -> String {
        let label = match (self.node_type.as_str(), self.kind.as_deref()) {
            ("Claim", Some("caveat")) => "Caveat",
            ("Question", _) => "Question (open)",
            (other, _) => other,
        };
        let mut s = format!(
            "[{}] {label} {} — {}",
            self.id,
            day(self.written.as_deref()),
            self.text
        );
        let mut bits = Vec::new();
        if let Some(n) = self.n {
            bits.push(format!("n={n}"));
        }
        if let Some(sigma) = self.sigma {
            bits.push(format!("sigma={sigma}"));
        }
        if let Some(m) = &self.method {
            bits.push(m.clone());
        }
        if !bits.is_empty() {
            s.push_str(&format!(" ({})", bits.join(", ")));
        }
        if let Some(r) = &self.rationale {
            s.push_str(&format!("\n     because: {r}"));
        }
        s
    }
}

/// An open question.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionRow {
    /// Node id.
    pub id: String,
    /// The question.
    pub text: String,
    /// When a run last asserted it (RFC 3339), if any run did.
    pub written: Option<String>,
}

impl QuestionRow {
    /// A one-line rendering.
    pub fn summary(&self) -> String {
        format!(
            "[{}] {} — {}",
            self.id,
            day(self.written.as_deref()),
            self.text
        )
    }
}

/// Escape `LIKE` wildcards in a user-supplied search term.
///
/// Without this, searching for a claim containing "166%" matches everything
/// after the digits, and "n_5" matches any character in that position. A search
/// that quietly returns the wrong beliefs is precisely the failure mode this
/// store exists to prevent.
fn escape_like(needle: &str) -> String {
    let mut out = String::with_capacity(needle.len() + 8);
    for ch in needle.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The `LIKE` patterns a subject turns into: one per word, each of which a
/// match must contain.
///
/// A subject used to be one substring, so "payout rejection" found only that
/// exact phrase, and agents learned to search one word at a time (five in six
/// searches on the live graph were a single word). Lowercased because the
/// match is made case-insensitive in SQL rather than left to the collation.
fn patterns(subject: &str) -> Vec<String> {
    subject
        .split_whitespace()
        .map(|w| format!("%{}%", escape_like(&w.to_lowercase())))
        .collect()
}

/// SQL matching the agent name in `column` against what an asker has for an
/// agent, and the values to bind to it, in order.
///
/// The whole name; the id half of a `role@id` name; then the role, alone or
/// as leading words, with or without an id after it, folded as the hook folds
/// it ([`crate::hook::slug`]). A role that folds to nothing (the asker typed
/// only punctuation) has no patterns to match. See
/// [`GraphStore::concluded_by`] for why each form is accepted.
pub(crate) fn agent_matches(column: &str, agent: &str) -> (String, Vec<String>) {
    let id = escape_like(&agent.trim().to_lowercase());
    let mut binds = vec![agent.to_string(), format!("%@{id}")];
    let mut sql = format!("({column} = ? OR LOWER({column}) LIKE ?");
    let role = escape_like(&crate::hook::slug(agent));
    if !role.is_empty() {
        sql.push_str(&format!(
            " OR LOWER({column}) = ? OR LOWER({column}) LIKE ? OR LOWER({column}) LIKE ?"
        ));
        binds.extend([role.clone(), format!("{role}@%"), format!("{role}-%")]);
    }
    sql.push(')');
    (sql, binds)
}

/// Most writer names `by_agent` takes a role to match.
const MAX_ROLE_NAMES: usize = 100;

/// ` AND ...` leaving out of a claims read the owed items (`register_id`)
/// and the discharges written for the register (configuration
/// [`crate::owed::DONE_CONFIG`]): work and its bookkeeping, not beliefs or
/// measurements (docs/07 §7). `alias` is the claim row's.
fn not_owed(alias: &str) -> String {
    format!(
        " AND {alias}.id NOT IN (SELECT node_id FROM `register_id`) \
          AND {alias}.config_id NOT IN (SELECT id FROM `config` WHERE name = '{}')",
        crate::owed::DONE_CONFIG
    )
}

/// SQL requiring `expr` to match every one of `count` patterns.
fn matching(expr: &str, count: usize) -> String {
    format!(" AND LOWER({expr}) LIKE ?").repeat(count)
}

impl GraphStore {
    /// **Q1 — What do we currently believe about X?**
    ///
    /// Active claims and decisions and open questions that mention every word
    /// of `needle`, newest first. Superseded and retracted beliefs are
    /// excluded by the views, not by a status column somebody had to remember
    /// to update.
    ///
    /// All three kinds, because that is where the beliefs are. A decision
    /// records what was chosen and a question what is still unknown; on the
    /// live graph five in six searches named something a decision or question
    /// also held, and a search over claims alone returned none of them.
    pub async fn believe_about(
        &self,
        needle: &str,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<Belief>> {
        self.believe_about_track(needle, scope, None, budget).await
    }

    /// [`GraphStore::believe_about`], narrowed to the nodes written under
    /// `track` (the Run that wrote them carries it, docs/06 §2.1). A note that
    /// merely mentions the track in its text is not in it.
    pub async fn believe_about_track(
        &self,
        needle: &str,
        scope: &Scope,
        track: Option<&TrackName>,
        budget: Budget,
    ) -> Result<Bounded<Belief>> {
        let in_track = |id: &str| match track {
            Some(_) => format!(
                " AND EXISTS (SELECT 1 FROM `node_track` nt WHERE nt.id = {id} AND nt.track = ?)"
            ),
            None => String::new(),
        };
        let limit = budget.row_limit(160);
        let patterns = patterns(needle);
        let words = patterns.len();

        // One query per kind, merged here. A UNION would do it in one round
        // trip, but Dolt cannot type a placeholder inside one (see
        // `neighbourhood`), and three indexed reads are cheap.
        let kinds = [
            format!(
                "SELECT c.id, 'Claim' AS ntype, c.`text`, c.kind, NULL AS rationale, \
                        c.n, c.sigma, c.method, w.written \
                   FROM `claim_effective` c LEFT JOIN `node_written` w ON w.id = c.id \
                  WHERE c.effective_status = 'active'{}{}{} \
                  ORDER BY {NEWEST}, c.id LIMIT ?",
                not_owed("c"),
                matching("c.`text`", words),
                scope.clause("c.id") + &in_track("c.id"),
            ),
            format!(
                "SELECT d.id, 'Decision' AS ntype, d.`text`, NULL AS kind, d.rationale, \
                        NULL AS n, NULL AS sigma, NULL AS method, w.written \
                   FROM `decision_effective` d LEFT JOIN `node_written` w ON w.id = d.id \
                  WHERE d.effective_status = 'active'{}{} \
                  ORDER BY {NEWEST}, d.id LIMIT ?",
                matching("CONCAT(d.`text`, ' ', d.rationale)", words),
                scope.clause("d.id") + &in_track("d.id"),
            ),
            format!(
                "SELECT q.id, 'Question' AS ntype, q.`text`, NULL AS kind, NULL AS rationale, \
                        NULL AS n, NULL AS sigma, NULL AS method, w.written \
                   FROM `question_effective` q LEFT JOIN `node_written` w ON w.id = q.id \
                  WHERE q.effective_status = 'open'{}{} \
                  ORDER BY {NEWEST}, q.id LIMIT ?",
                matching("q.`text`", words),
                scope.clause("q.id") + &in_track("q.id"),
            ),
        ];

        let mut items = Vec::new();
        for sql in &kinds {
            let mut query = sqlx::query(sql);
            for pattern in &patterns {
                query = query.bind(pattern);
            }
            query = scope.bind(query);
            if let Some(t) = track {
                query = query.bind(t.as_str());
            }
            let rows = query.bind(limit + 1).fetch_all(self.pool()).await?;
            items.extend(rows.iter().map(|r| Belief {
                id: r.get("id"),
                node_type: r.get("ntype"),
                text: r.get("text"),
                kind: r.try_get("kind").unwrap_or(None),
                rationale: r.try_get("rationale").unwrap_or(None),
                n: r.try_get("n").unwrap_or(None),
                sigma: r.try_get("sigma").unwrap_or(None),
                method: r.try_get("method").unwrap_or(None),
                written: r.try_get("written").unwrap_or(None),
            }));
        }
        // `Some` sorts above `None`, so undated rows fall to the end.
        items.sort_by(|a, b| b.written.cmp(&a.written).then_with(|| a.id.cmp(&b.id)));

        Ok(Bounded::fit(
            items,
            budget,
            limit as usize,
            Belief::size,
            |b| b.id.clone(),
        ))
    }

    /// **Q2 — What did we believe before, and what changed it, and why?**
    ///
    /// Walks `supersedes`/`retracts` both ways from the node: first what
    /// displaced it, newest first, then what it displaced in turn. The
    /// `reason` column is the point: Dolt's history can say what a row looked
    /// like before, but only the edge says *why* it was displaced.
    ///
    /// Both ways, because the node a reader holds is as often the one that was
    /// replaced as the one that did the replacing: an id cited in a code
    /// comment stays put while the belief moves on. Walking only backwards
    /// answered "nothing has displaced that node" for a superseded one.
    pub async fn history_of(&self, node: &NodeId, budget: Budget) -> Result<Bounded<HistoryStep>> {
        let limit = budget.row_limit(200);
        // `anchor` is the column the walk starts from and `next` the one it
        // follows: towards newer beliefs, or towards older ones.
        let walk = |anchor: &str, next: &str| {
            format!(
                "WITH RECURSIVE chain (depth, edge_id, etype, newer_id, older_id, reason) AS (
                   SELECT 1, e.id, e.etype, e.src_id, e.dst_id, e.reason
                     FROM `edge` e
                    WHERE e.{anchor} = ? AND e.etype IN ('supersedes', 'retracts')
                   UNION ALL
                   SELECT c.depth + 1, e.id, e.etype, e.src_id, e.dst_id, e.reason
                     FROM chain c
                     JOIN `edge` e ON e.{anchor} = c.{next} AND e.etype IN ('supersedes', 'retracts')
                    WHERE c.depth < 16
                 )
                 SELECT c.depth, c.edge_id, c.etype, c.newer_id, c.older_id, c.reason,
                        l.label AS older_text
                   FROM chain c LEFT JOIN `node_label` l ON l.id = c.older_id
                  ORDER BY c.depth LIMIT {}",
                limit + 1
            )
        };
        let step = |r: &sqlx::mysql::MySqlRow, sign: i32| HistoryStep {
            voided: Vec::new(),
            depth: sign * r.get::<i32, _>("depth"),
            etype: r.get("etype"),
            newer_id: r.get("newer_id"),
            older_id: r.get("older_id"),
            older_text: r.try_get("older_text").unwrap_or_default(),
            reason: r.try_get("reason").unwrap_or_default(),
        };

        let newer = sqlx::query(&walk("dst_id", "newer_id"))
            .bind(node.as_str())
            .fetch_all(self.pool())
            .await?;
        let older = sqlx::query(&walk("src_id", "older_id"))
            .bind(node.as_str())
            .fetch_all(self.pool())
            .await?;

        // Newest displacement first, down through the node to the oldest.
        let mut items: Vec<HistoryStep> = newer.iter().rev().map(|r| step(r, -1)).collect();
        items.extend(older.iter().map(|r| step(r, 1)));
        let edge_ids: Vec<String> = newer
            .iter()
            .rev()
            .chain(older.iter())
            .map(|r| r.get("edge_id"))
            .collect();
        let mut voidings = self.voidings(&edge_ids).await?;
        for (item, edge) in items.iter_mut().zip(&edge_ids) {
            item.voided = voidings.remove(edge).unwrap_or_default();
        }

        Ok(Bounded::fit(
            items,
            budget,
            limit as usize,
            |h| h.summary().len() + 1,
            |h| h.older_id.clone(),
        ))
    }

    /// The voidings of each of `edges`, oldest first, keyed by edge id.
    ///
    /// The edges come from a read the budget has already bounded, so this is
    /// as bounded as they are.
    pub(crate) async fn voidings(
        &self,
        edges: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<Voiding>>> {
        let mut out: std::collections::HashMap<String, Vec<Voiding>> = Default::default();
        if edges.is_empty() {
            return Ok(out);
        }
        let marks = vec!["?"; edges.len()].join(", ");
        let sql = format!(
            "SELECT v.edge_id, v.reason, r.started, a.name
               FROM `edge_void` v
               JOIN `run` r ON r.id = v.run_id
               LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id
               LEFT JOIN `agent` a ON a.id = ra.dst_id
              WHERE v.edge_id IN ({marks})
              ORDER BY r.started, v.id"
        );
        let mut query = sqlx::query(&sql);
        for edge in edges {
            query = query.bind(edge);
        }
        for row in query.fetch_all(self.pool()).await? {
            out.entry(row.get("edge_id")).or_default().push(Voiding {
                reason: row.get("reason"),
                at: row.get("started"),
                by: row.try_get("name").unwrap_or(None),
            });
        }
        Ok(out)
    }

    /// **Q3 — What evidence supports this, and how strong is it?**
    ///
    /// Follows `measured-by` and `derived-from` one hop. A voided edge is no
    /// evidence, so it is not followed.
    pub async fn evidence_for(
        &self,
        claim: &NodeId,
        budget: Budget,
    ) -> Result<Bounded<EvidenceRow>> {
        claim.expect_type(NodeType::Claim)?;
        let rows = sqlx::query(
            "SELECT e.etype AS via, e.dst_id AS id, e.dst_type AS node_type,
                    COALESCE(
                      CONCAT(m.metric, ' = ', m.`value`, ' ', m.units,
                             COALESCE(CONCAT(' (n=', m.n, ')'), '')),
                      CONCAT(a.kind, ': ', a.path_or_sha)
                    ) AS detail
               FROM `edge` e
               LEFT JOIN `measurement` m ON m.id = e.dst_id
               LEFT JOIN `artifact`    a ON a.id = e.dst_id
              WHERE e.src_id = ? AND e.etype IN ('measured-by', 'derived-from')
                AND NOT EXISTS (SELECT 1 FROM `edge_void` v WHERE v.edge_id = e.id)
              LIMIT ?",
        )
        .bind(claim.as_str())
        .bind(budget.row_limit(120) + 1)
        .fetch_all(self.pool())
        .await?;
        let items: Vec<EvidenceRow> = rows
            .iter()
            .map(|r| EvidenceRow {
                via: r.get("via"),
                id: r.get("id"),
                node_type: r.get("node_type"),
                detail: r.try_get("detail").unwrap_or_default(),
            })
            .collect();
        Ok(Bounded::fit(
            items,
            budget,
            budget.row_limit(120) as usize,
            |e| e.summary().len() + 1,
            |e| e.id.clone(),
        ))
    }

    /// **Q4 — What is contradicted but not yet resolved?**
    ///
    /// One hop over the `open_contradiction` view, as the model demands: "Keep
    /// `what is contradicted but unresolved?` a one-hop traversal, not a
    /// revision diff." A contradiction is in scope when either side is.
    pub async fn open_contradictions(
        &self,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<ContradictionRow>> {
        let in_scope = match scope.project_name() {
            Some(_) => {
                " WHERE EXISTS (SELECT 1 FROM `node_project` np \
                   WHERE np.id IN (oc.claim_a, oc.claim_b) AND np.project = ?)"
            }
            None => "",
        };
        let sql = format!(
            "SELECT oc.* FROM `open_contradiction` oc{in_scope} ORDER BY oc.edge_id LIMIT ?"
        );
        let rows = scope
            .bind(sqlx::query(&sql))
            .bind(budget.row_limit(220) + 1)
            .fetch_all(self.pool())
            .await?;
        let items: Vec<ContradictionRow> = rows
            .iter()
            .map(|r| {
                let config_a: String = r.get("config_a");
                let config_b: String = r.get("config_b");
                ContradictionRow {
                    claim_a: r.get("claim_a"),
                    text_a: r.get("text_a"),
                    claim_b: r.get("claim_b"),
                    text_b: r.get("text_b"),
                    reason: r.try_get("reason").unwrap_or(None),
                    cross_config: config_a != config_b,
                    config_a,
                    config_b,
                }
            })
            .collect();
        Ok(Bounded::fit(
            items,
            budget,
            budget.row_limit(220) as usize,
            |c| c.summary().len() + 1,
            |c| c.claim_a.clone(),
        ))
    }

    /// **Q5 — Every active claim with n below a threshold.**
    ///
    /// This is why confidence is columns rather than prose. A claim with
    /// no `n` at all is included: an unquantified belief is weaker than a
    /// measured one, not stronger, and hiding it would be the wrong default.
    /// Weakest first, and newest first among equals. Owed work is left out
    /// (docs/07 §7): an owed item or a discharge of one is not a measurement.
    pub async fn weak_claims(
        &self,
        n_below: i64,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<ClaimRow>> {
        let sql = format!(
            "{CLAIMS} WHERE ce.effective_status = 'active' AND (ce.n IS NULL OR ce.n < ?){}{} \
             ORDER BY (ce.n IS NOT NULL), ce.n ASC, {NEWEST}, ce.id LIMIT ?",
            not_owed("ce"),
            scope.clause("ce.id"),
        );
        self.claims(scope.bind(sqlx::query(&sql).bind(n_below)), budget)
            .await
    }

    /// Active *measurements* resting on a small sample: claims that state a
    /// metric and a value with `n` below the threshold, newest first.
    ///
    /// Narrower than [`GraphStore::weak_claims`] on purpose, for the session
    /// briefing. `n` means a sample size only where something was measured; on
    /// a claim established by reading code it is a count of files or tests, or
    /// absent, and flagging those as thin evidence flagged most of the graph.
    pub async fn thin_measurements(
        &self,
        n_below: i64,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<ClaimRow>> {
        let sql = format!(
            "{CLAIMS} WHERE ce.effective_status = 'active' \
               AND ce.metric IS NOT NULL AND ce.`value` IS NOT NULL \
               AND (ce.n IS NULL OR ce.n < ?){} \
             ORDER BY {NEWEST}, ce.id LIMIT ?",
            scope.clause("ce.id"),
        );
        self.claims(scope.bind(sqlx::query(&sql).bind(n_below)), budget)
            .await
    }

    /// Open questions, newest first.
    ///
    /// Not one of the model's seven, but the briefing needs it: a question nobody
    /// has answered is the plainest kind of unresolved, and most of the open
    /// ones on the live graph were addressed to the user.
    pub async fn open_questions(
        &self,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<QuestionRow>> {
        let sql = format!(
            "SELECT q.id, q.`text`, w.written \
               FROM `question_effective` q LEFT JOIN `node_written` w ON w.id = q.id \
              WHERE q.effective_status = 'open'{} \
              ORDER BY {NEWEST}, q.id LIMIT ?",
            scope.clause("q.id"),
        );
        let limit = budget.row_limit(160);
        let rows = scope
            .bind(sqlx::query(&sql))
            .bind(limit + 1)
            .fetch_all(self.pool())
            .await?;
        let items: Vec<QuestionRow> = rows
            .iter()
            .map(|r| QuestionRow {
                id: r.get("id"),
                text: r.get("text"),
                written: r.try_get("written").unwrap_or(None),
            })
            .collect();
        Ok(Bounded::fit(
            items,
            budget,
            limit as usize,
            |q| q.summary().len() + 1,
            |q| q.id.clone(),
        ))
    }

    /// **Q6a — What holds under configuration C?**
    ///
    /// Not scoped: the caller named the configuration, and a configuration is
    /// already narrower than a project.
    pub async fn holds_under(&self, config: &NodeId, budget: Budget) -> Result<Bounded<ClaimRow>> {
        config.expect_type(NodeType::Config)?;
        let sql = format!(
            "{CLAIMS} WHERE ce.effective_status = 'active' AND ce.config_id = ? \
             ORDER BY {NEWEST}, ce.id LIMIT ?"
        );
        self.claims(sqlx::query(&sql).bind(config.as_str()), budget)
            .await
    }

    /// **Q6b — What does not carry across configurations?**
    ///
    /// Two signals, unioned: contradictions whose sides sit under different
    /// configurations, and metrics asserted under more than one configuration.
    /// The first is the motivating case exactly: the same experiment giving
    /// *opposite* answers under two configurations.
    pub async fn config_divergence(
        &self,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<ContradictionRow>> {
        let all = self.open_contradictions(scope, Budget::new(20_000)).await?;
        let items: Vec<_> = all.items.into_iter().filter(|c| c.cross_config).collect();
        let limit = items.len();
        Ok(Bounded::fit(
            items,
            budget,
            limit,
            |c| c.summary().len() + 1,
            |c| c.claim_a.clone(),
        ))
    }

    /// **Q7 — What did the other agent conclude while I was busy?**
    ///
    /// Walks the provenance chain in reverse:
    /// `Claim --produced-by--> Run --ran-as--> Agent`.
    ///
    /// `since` filters on the `Run`'s own `started` field rather than on row
    /// timestamps, because rows deliberately carry none. Scoped by the run's
    /// own project: two projects may each have an agent called `verifier`.
    ///
    /// `agent_name` matches a whole name, or either half of a `role@id` name,
    /// which is what a write is attributed to when its caller gave none (see
    /// [`crate::hook::agent_name`]). The half is what an asker actually has: a
    /// parent holds the id of the subagent it spawned and the description it
    /// spawned it with, not the name those were made into.
    ///
    /// A role is matched as the hook spelled it ([`crate::hook::slug`]), so an
    /// orchestrator can ask with the very words it used: `Verify dispatch`
    /// finds `verify-dispatch@...`. It is also matched by its leading words,
    /// because "what did the verifiers conclude" is a question about every
    /// role that starts `verify-`. Leading *words*: `verif` is nobody.
    pub async fn concluded_by(
        &self,
        agent_name: &str,
        since_rfc3339: Option<&str>,
        scope: &Scope,
        budget: Budget,
    ) -> Result<Bounded<ClaimRow>> {
        Ok(self
            .concluded_by_noted(agent_name, since_rfc3339, scope, budget)
            .await?
            .0)
    }

    /// [`GraphStore::concluded_by`], and a note when more writers' names
    /// matched `agent_name` by role than one read searches
    /// ([`MAX_ROLE_NAMES`]): the rest were not searched.
    pub async fn concluded_by_noted(
        &self,
        agent_name: &str,
        since_rfc3339: Option<&str>,
        scope: &Scope,
        budget: Budget,
    ) -> Result<(Bounded<ClaimRow>, Option<String>)> {
        let in_scope = match scope.project_name() {
            Some(_) => " AND r.project = ?",
            None => "",
        };
        let (mut by_agent, mut names) = agent_matches("a.name", agent_name);
        // A role is also matched as a track is matched to one (docs/06 §2.2):
        // by compact key, ending on a word boundary of the writer's role, so
        // `schema-sc5c-1` finds `schema-sc5c1-erasure-keys@a96`, which the
        // spelling-bound patterns above cannot.
        let (by_key, more_names) = self.agents_by_role_key(agent_name).await?;
        if !by_key.is_empty() {
            let marks = vec!["?"; by_key.len()].join(", ");
            by_agent = format!("({by_agent} OR a.name IN ({marks}))");
            names.extend(by_key);
        }
        let sql = format!(
            "SELECT ce.*, r.started AS written FROM `claim_effective` ce
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = ce.id
               JOIN `run`  r  ON r.id = pb.dst_id
               JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id
               JOIN `agent` a ON a.id = ra.dst_id
              WHERE {by_agent}
                AND (? IS NULL OR r.started >= ?){in_scope}
              ORDER BY r.started DESC, ce.id LIMIT ?"
        );
        let limit = budget.row_limit(160);
        let mut query = sqlx::query(&sql);
        for name in names {
            query = query.bind(name);
        }
        let rows = scope
            .bind(query.bind(since_rfc3339).bind(since_rfc3339))
            .bind(limit + 1)
            .fetch_all(self.pool())
            .await?;
        // A claim the agent asserted in several runs comes back once per run;
        // the first is the newest, so that is the one kept.
        let mut seen = std::collections::HashSet::new();
        let items: Vec<_> = rows
            .iter()
            .map(ClaimRow::from_row)
            .filter(|c| seen.insert(c.id.clone()))
            .collect();
        let note = more_names.then(|| {
            format!(
                "more than {MAX_ROLE_NAMES} writer names match that role, so only the first \
                 {MAX_ROLE_NAMES} were searched; name the writer more exactly (`role@id`)"
            )
        });
        Ok((
            Bounded::fit(items, budget, limit as usize, ClaimRow::size, |c| {
                c.id.clone()
            }),
            note,
        ))
    }

    /// The names of the agents whose role `asked` matches by compact key
    /// ([`role_matches`]): `asked` read as a track name, the role being what
    /// precedes the `@` of a hook-made name.
    async fn agents_by_role_key(&self, asked: &str) -> Result<(Vec<String>, bool)> {
        let Ok(track) = TrackName::parse(&crate::hook::slug(asked)) else {
            return Ok((Vec::new(), false));
        };
        let names: Vec<(String,)> = sqlx::query_as("SELECT DISTINCT name FROM `agent`")
            .fetch_all(self.pool())
            .await?;
        let mut matched: Vec<String> = names
            .into_iter()
            .map(|(n,)| n)
            .filter(|n| role_matches(&track, n.split('@').next().unwrap_or(n)))
            .take(MAX_ROLE_NAMES + 1)
            .collect();
        let more = matched.len() > MAX_ROLE_NAMES;
        matched.truncate(MAX_ROLE_NAMES);
        Ok((matched, more))
    }

    /// Run a claim listing whose last placeholder is its row limit.
    async fn claims(&self, query: Query<'_>, budget: Budget) -> Result<Bounded<ClaimRow>> {
        let limit = budget.row_limit(160);
        let rows = query.bind(limit + 1).fetch_all(self.pool()).await?;
        let items: Vec<_> = rows.iter().map(ClaimRow::from_row).collect();
        Ok(Bounded::fit(
            items,
            budget,
            limit as usize,
            ClaimRow::size,
            |c| c.id.clone(),
        ))
    }
}

/// One node, rendered for a reader who only has its id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeBrief {
    /// The id.
    pub id: String,
    /// Which of the nine types it is.
    pub node_type: String,
    /// A human-readable label, whatever the type.
    pub label: String,
    /// The node's state in a few words each: lifecycle status, a claim's
    /// confidence, and who last wrote it.
    ///
    /// Status is here rather than left to the edges below it. Ids are cited in
    /// code and commit messages, where nothing marks one as retired, so the
    /// reader who follows a citation has to be told on the first line they
    /// read; an inbound `supersedes` edge can be withheld by the budget.
    pub state: Vec<String>,
    /// What else the label leaves out, at whatever length it was written: a
    /// decision's rationale, a claim's method.
    pub detail: Vec<String>,
}

impl NodeBrief {
    /// The node as text: its state, then its label, then the detail.
    ///
    /// State leads because a reply is cut from the end when it overruns its
    /// budget, and a label can be longer than the budget on its own.
    pub fn summary(&self) -> String {
        let mut s = format!("[{}] {}", self.id, self.node_type);
        if !self.state.is_empty() {
            s.push_str(&format!(" — {}", self.state.join("; ")));
        }
        s.push_str("\n  ");
        s.push_str(&self.label);
        for line in &self.detail {
            s.push_str("\n  ");
            s.push_str(line);
        }
        s
    }
}

/// One edge touching a node, with the far end already resolved to a label.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeighbourRow {
    /// `out` when the node is the source, `in` when it is the destination.
    pub direction: &'static str,
    /// Which of the edges.
    pub etype: String,
    /// The node at the other end.
    pub other: NodeBrief,
    /// Why, on the lifecycle edges that carry a reason.
    pub reason: Option<String>,
    /// Why it was voided, when it was asserted by mistake. A voided edge is
    /// still listed, so the record stays whole, but it counts for nothing.
    pub voided: Option<String>,
}

impl NeighbourRow {
    fn size(&self) -> usize {
        self.summary().len() + 3
    }

    /// Where this edge sorts in a neighbourhood: what changes how the node
    /// should be read comes first, bookkeeping last, so that when the budget
    /// withholds something it is not the edge that retired the node.
    fn rank(&self) -> u8 {
        match self.etype.as_str() {
            "supersedes" | "retracts" | "contradicts" => 0,
            "caveated-by" => 1,
            "produced-by" | "ran-as" => 3,
            _ => 2,
        }
    }

    /// A one-line rendering.
    pub fn summary(&self) -> String {
        let arrow = if self.direction == "out" { "->" } else { "<-" };
        let mut s = format!(
            "{arrow} {:<13} [{}] {}",
            self.etype, self.other.id, self.other.label
        );
        if let Some(r) = &self.reason {
            s.push_str(&format!("\n     because: {r}"));
        }
        if let Some(v) = &self.voided {
            s.push_str(&format!("\n     VOIDED: {v}"));
        }
        s
    }
}

impl GraphStore {
    /// Resolve a bare id to something a reader recognises.
    pub async fn node_brief(&self, id: &NodeId) -> Result<Option<NodeBrief>> {
        let row = sqlx::query("SELECT id, ntype, label FROM `node_label` WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(self.pool())
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let (state, detail) = self.facts(id).await?;
        Ok(Some(NodeBrief {
            id: row.get("id"),
            node_type: row.get("ntype"),
            label: row.try_get("label").unwrap_or_default(),
            state,
            detail,
        }))
    }

    /// The nodes whose id begins with `prefix`, lowest id first, at most `limit`,
    /// and whether there were more: the finder's "by id or prefix" (docs/08 §7.2).
    /// Type and label only; a reader opens the one it wants with [`Self::node_brief`].
    pub async fn nodes_with_prefix(
        &self,
        prefix: &str,
        scope: &Scope,
        limit: usize,
    ) -> Result<(Vec<NodeBrief>, bool)> {
        let sql = format!(
            "SELECT id, ntype, label FROM `node_label` WHERE id LIKE ?{} ORDER BY id LIMIT ?",
            scope.clause("id")
        );
        let query = sqlx::query(&sql).bind(format!("{}%", escape_like(prefix)));
        let rows = scope
            .bind(query)
            .bind(limit as i64 + 1)
            .fetch_all(self.pool())
            .await?;
        let more = rows.len() > limit;
        let nodes = rows
            .into_iter()
            .take(limit)
            .map(|row| NodeBrief {
                id: row.get("id"),
                node_type: row.get("ntype"),
                label: row.try_get("label").unwrap_or_default(),
                state: Vec::new(),
                detail: Vec::new(),
            })
            .collect();
        Ok((nodes, more))
    }

    /// What a node's label does not say about it: its [`NodeBrief::state`]
    /// and its [`NodeBrief::detail`].
    async fn facts(&self, id: &NodeId) -> Result<(Vec<String>, Vec<String>)> {
        let (mut state, mut detail) = (Vec::new(), Vec::new());
        match id.node_type() {
            NodeType::Claim => {
                let row = sqlx::query("SELECT * FROM `claim_effective` WHERE id = ?")
                    .bind(id.as_str())
                    .fetch_optional(self.pool())
                    .await?;
                if let Some(row) = row {
                    let c = ClaimRow::from_row(&row);
                    let mut line = format!("{}, {}", c.kind, c.effective_status);
                    if let Some(n) = c.n {
                        line.push_str(&format!("; n={n}"));
                    }
                    if let Some(sigma) = c.sigma {
                        line.push_str(&format!("; sigma={sigma}"));
                    }
                    if let (Some(metric), Some(value)) = (&c.metric, c.value) {
                        line.push_str(&format!("; {metric} = {value}"));
                    }
                    state.push(line);
                    if let Some(method) = c.method {
                        detail.push(format!("method: {method}"));
                    }
                }
            }
            NodeType::Decision => {
                let row: Option<(String, String)> = sqlx::query_as(
                    "SELECT effective_status, rationale FROM `decision_effective` WHERE id = ?",
                )
                .bind(id.as_str())
                .fetch_optional(self.pool())
                .await?;
                if let Some((status, rationale)) = row {
                    state.push(status);
                    detail.push(format!("because: {rationale}"));
                }
            }
            NodeType::Question => {
                let row: Option<(String,)> = sqlx::query_as(
                    "SELECT effective_status FROM `question_effective` WHERE id = ?",
                )
                .bind(id.as_str())
                .fetch_optional(self.pool())
                .await?;
                if let Some((status,)) = row {
                    state.push(status);
                }
            }
            _ => {}
        }

        let run: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT r.started, r.project, a.name
               FROM `edge` pb
               JOIN `run` r ON r.id = pb.dst_id
               LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id
               LEFT JOIN `agent` a ON a.id = ra.dst_id
              WHERE pb.etype = 'produced-by' AND pb.src_id = ?
              ORDER BY r.started DESC LIMIT 1",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;
        if let Some((started, project, agent)) = run {
            let mut line = format!("written {started}");
            if let Some(agent) = agent {
                line.push_str(&format!(" by {agent}"));
            }
            if let Some(project) = project {
                line.push_str(&format!(" ({project})"));
            }
            state.push(line);
        }
        Ok((state, detail))
    }

    /// A node and every edge touching it, summarised and bounded.
    ///
    /// This is the "drill into" half of the model's retrieval rule. Every other read
    /// here returns `elided_ids` when it hits its budget; without a query that
    /// accepts one of those ids, they would be a list of things the reader is
    /// told about and cannot look at.
    ///
    /// The node itself is what was asked for, so it is paid for first and the
    /// edges share what is left of the budget.
    ///
    /// Reads `graph_edge` rather than `edge`, so `under-config` appears too —
    /// a claim whose neighbourhood omitted its configuration would be exactly
    /// the misleading half-answer the model forbids.
    pub async fn neighbourhood(
        &self,
        id: &NodeId,
        budget: Budget,
    ) -> Result<(Option<NodeBrief>, Bounded<NeighbourRow>)> {
        let brief = self.node_brief(id).await?;
        // Fetched generously and trimmed after sorting: a limit applied before
        // the sort could drop the one edge that says the node was superseded.
        let limit: u32 = 500;
        // The row limit is interpolated rather than bound: Dolt cannot infer the
        // type of a `LIMIT ?` placeholder inside a UNION and fails the query
        // with "decoding parameter value failed". It is a constant, never
        // caller text, so there is nothing to inject.
        // The latest voiding's reason, if the edge has any. `under-config`
        // rows have ids no voiding can name, so for them this is NULL.
        let voided = "(SELECT v.reason FROM `edge_void` v JOIN `run` r ON r.id = v.run_id \
                        WHERE v.edge_id = e.id ORDER BY r.started DESC LIMIT 1)";
        let sql = format!(
            "SELECT 'out' AS direction, e.etype, e.dst_id AS other_id, e.dst_type AS other_type,
                    l.label AS other_label, e.reason, {voided} AS voided
               FROM `graph_edge` e LEFT JOIN `node_label` l ON l.id = e.dst_id
              WHERE e.src_id = ?
             UNION ALL
             SELECT 'in', e.etype, e.src_id, e.src_type, l.label, e.reason, {voided}
               FROM `graph_edge` e LEFT JOIN `node_label` l ON l.id = e.src_id
              WHERE e.dst_id = ?
             LIMIT {}",
            limit + 1
        );
        let rows = sqlx::query(&sql)
            .bind(id.as_str())
            .bind(id.as_str())
            .fetch_all(self.pool())
            .await?;

        let mut items: Vec<NeighbourRow> = rows
            .iter()
            .map(|r| {
                let dir: String = r.get("direction");
                NeighbourRow {
                    direction: if dir == "out" { "out" } else { "in" },
                    etype: r.get("etype"),
                    other: NodeBrief {
                        id: r.get("other_id"),
                        node_type: r.get("other_type"),
                        label: r.try_get("other_label").unwrap_or_default(),
                        state: Vec::new(),
                        detail: Vec::new(),
                    },
                    reason: r.try_get("reason").unwrap_or(None),
                    voided: r.try_get("voided").unwrap_or(None),
                }
            })
            .collect();
        // Stable, so edges of one rank keep the order the database gave them.
        items.sort_by_key(NeighbourRow::rank);

        let spent = brief.as_ref().map_or(0, |b| b.summary().len() + 1);
        Ok((
            brief,
            Bounded::fit_chars(
                items,
                budget.max_chars().saturating_sub(spent),
                budget.note_reserve(),
                limit as usize,
                NeighbourRow::size,
                |n| n.other.id.clone(),
            ),
        ))
    }
}
