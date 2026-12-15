//! The owed register (docs/07): owed work as claims with `OW-<n>` ids, and the
//! states every read derives for them.
//!
//! An item is a claim under a configuration named `owed` (its areas and its
//! trigger), and `register_id` gives it its number. Nothing here stores a
//! state. Each read derives it from the edges that bear on the item:
//!
//! - a `supersedes` from another owed item: *replaced*;
//! - a `retracts`, or a `supersedes` from a decision: *closed without a build*;
//! - a `supersedes` from any other claim: *done*, and pushed or not as git says;
//! - a `waits-on` to a question still open or a claim still active: *waiting*;
//! - a `takes` from a brief of an open track: *on a track*;
//! - a `takes` from a track since closed, or one voided: *returned*, which is
//!   open, naming the track that let it go;
//! - none of these: *open*.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sqlx::mysql::{MySqlArguments, MySqlDatabaseError};
use sqlx::query::Query;
use sqlx::{MySql, Row, Transaction};
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Claim, ClaimStatus, Confidence, Config};
use vybelog_core::{ClaimKind, EdgeType, NodeType, Register, RegisterId};

use crate::error::{GraphError, Result};
use crate::graph::git;
use crate::graph::pushes::PushState;
use crate::project::project_name;
use crate::queries::Scope;
use crate::store::GraphStore;

pub mod import;
mod read;
pub use read::{OwedCounts, OwedQuery, Want, detail, id_line, list_line};

/// The name of every owed item's configuration.
pub const CONFIG_NAME: &str = "owed";

/// The name of the configuration a discharge written for the register holds
/// under: bookkeeping, which `believe` leaves out of its rows (docs/07 §7).
pub const DONE_CONFIG: &str = "owed done";

/// The register this module keeps.
const OWED: Register = Register::Owed;

/// How many times a write that lost the race for a number is tried again.
const ATTEMPTS: u32 = 5;

/// Tests only: how long a first attempt holds its transaction open before it
/// commits, so that two writers overlap. Zero, always, outside tests.
static HOLD_MS: AtomicU64 = AtomicU64::new(0);

/// How many numbering transactions lost a race and were tried again.
static RACES_LOST: AtomicU32 = AtomicU32::new(0);

/// Tests only: hold each first attempt to number an item open for `ms` before
/// it commits, so that two writers started together must conflict.
#[doc(hidden)]
pub fn hold_numbering_for_tests(ms: u64) {
    HOLD_MS.store(ms, Ordering::Relaxed);
}

/// How many attempts to number an item lost a race to another writer and were
/// tried again, since this process started.
pub fn races_lost() -> u32 {
    RACES_LOST.load(Ordering::Relaxed)
}

/// Git is given this long for one repository, and this long in all.
const GIT_EACH: Duration = Duration::from_secs(2);
const GIT_ALL: Duration = Duration::from_secs(5);

/// What an owed item says, before it is written.
#[derive(Debug, Clone, Default)]
pub struct OwedDraft {
    /// What is owed.
    pub text: String,
    /// The repositories or areas it touches.
    pub areas: Vec<String>,
    /// Its trigger or condition ("with the next generator change").
    pub trigger: Option<String>,
    /// Further configuration values: what an importer keeps of the file.
    pub extra: Vec<(String, String)>,
}

impl OwedDraft {
    /// The configuration it holds under: `owed`, with its areas (sorted, one
    /// value) and its trigger.
    pub fn config(&self) -> Config {
        let mut areas: Vec<&str> = self
            .areas
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .collect();
        areas.sort_unstable();
        areas.dedup();
        let mut values = Vec::new();
        if !areas.is_empty() {
            values.push(("areas".to_owned(), areas.join(", ")));
        }
        if let Some(t) = self
            .trigger
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            values.push(("trigger".to_owned(), t.to_owned()));
        }
        values.extend(self.extra.iter().cloned());
        Config {
            name: CONFIG_NAME.to_owned(),
            values,
        }
    }
}

/// An item as recorded: its number, its node, and whether this write gave it
/// the number (`false` when the same item was recorded before).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// `n` of `OW-<n>`.
    pub n: u32,
    /// The claim.
    pub id: NodeId,
    /// Numbered by this write.
    pub new: bool,
}

/// The commit a done item's discharge names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Commit {
    /// The repository, an absolute path.
    pub repo: String,
    /// The branch whose upstream decides pushed.
    pub branch: String,
    /// The commit.
    pub commit: String,
}

/// An item's state, derived when it is read (docs/07 §5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwedState {
    /// Nothing bears on it.
    Open,
    /// A track took it and let it go, by closing or by voiding the taking.
    Returned {
        /// The track that let it go.
        track: String,
    },
    /// The brief of an open track takes it.
    OnTrack {
        /// Every open track that takes it.
        tracks: Vec<String>,
    },
    /// It waits on a question still open or an item not yet discharged.
    Waiting {
        /// What it waits on: `OW-<n>` for an item, the node id otherwise.
        on: Vec<String>,
    },
    /// A claim superseded it.
    Done {
        /// The claim that discharged it.
        by: NodeId,
        /// The commit that claim's configuration names, if any.
        commit: Option<Commit>,
        /// Where that commit stands, when git was asked.
        pushed: Option<PushState>,
    },
    /// A decision closed it without a build, or a claim retracted it.
    Closed {
        /// The decision (or claim).
        by: NodeId,
        /// The edge's reason.
        reason: Option<String>,
    },
    /// Later owed items superseded it.
    Replaced {
        /// Their numbers.
        by: Vec<u32>,
        /// The newest edge's reason.
        reason: Option<String>,
    },
}

impl OwedState {
    /// Open, returned included: what the open list shows.
    pub fn is_open(&self) -> bool {
        matches!(self, OwedState::Open | OwedState::Returned { .. })
    }

    /// Done, closed or replaced: nothing more is owed under this id.
    pub fn is_discharged(&self) -> bool {
        matches!(
            self,
            OwedState::Done { .. } | OwedState::Closed { .. } | OwedState::Replaced { .. }
        )
    }

    /// The state in a word or two, as reads print it.
    pub fn word(&self) -> &'static str {
        match self {
            OwedState::Open => "open",
            OwedState::Returned { .. } => "returned",
            OwedState::OnTrack { .. } => "on a track",
            OwedState::Waiting { .. } => "waiting",
            OwedState::Done { .. } => "done",
            OwedState::Closed { .. } => "closed",
            OwedState::Replaced { .. } => "replaced",
        }
    }
}

/// One item and its derived state.
#[derive(Debug, Clone)]
pub struct OwedItem {
    /// `n` of `OW-<n>`.
    pub n: u32,
    /// The claim.
    pub id: NodeId,
    /// What is owed.
    pub text: String,
    /// The areas it touches.
    pub areas: Vec<String>,
    /// Its trigger, if it has one.
    pub trigger: Option<String>,
    /// Its state.
    pub state: OwedState,
    /// How many other discharges also stand, besides the one that decided.
    pub also: usize,
    /// The open tracks whose briefs take it, whatever its state.
    pub tracks: Vec<String>,
    /// The track whose write recorded it, when one did: what that track left.
    pub left_by: Option<String>,
    /// The state an imported register gave it (`register-state`), if imported.
    pub imported: Option<String>,
}

impl OwedItem {
    /// `OW-<n>`.
    pub fn label(&self) -> String {
        RegisterId::new(OWED, self.n).to_string()
    }
}

/// Whether a database error is a transaction that lost a race and may simply
/// be tried again: Dolt's serialization failure (SQLSTATE 40001, error 1213)
/// when two writers commit one row, or a duplicate number seen at insert.
fn lost_a_race(e: &GraphError) -> bool {
    let GraphError::Db(sqlx::Error::Database(db)) = e else {
        return false;
    };
    if db.code().as_deref() == Some("40001") {
        return true;
    }
    match db.try_downcast_ref::<MySqlDatabaseError>() {
        Some(m) => matches!(m.number(), 1213 | 1062),
        None => db.message().contains("serialization failure"),
    }
}

/// A short wait before trying again, different for each writer.
fn jitter(attempt: u32) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    Duration::from_millis(10 * u64::from(attempt) + u64::from(nanos % 40))
}

/// `?, ?, ?` for `n` values.
fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

impl GraphStore {
    /// Record an owed item in `project` and give it its number: the next one
    /// free, in the same transaction as the claim. Recording the same item
    /// again (the same text and scope) returns the number it has.
    ///
    /// Two writers that take one number at once conflict on that row, and
    /// Dolt refuses the second commit; it is tried again, up to five times,
    /// and reads the new highest number. Refused on any branch but `main`
    /// (docs/07 §3.3): a number taken on a branch conflicts with `main`'s at
    /// the merge, and the whole merge is lost.
    pub async fn record_owed(&self, project: &str, draft: &OwedDraft) -> Result<Recorded> {
        project_name(project)?;
        if draft.text.trim().is_empty() {
            return Err(GraphError::Owed(
                "an owed item needs `text`: what is owed".into(),
            ));
        }
        self.refuse_off_main().await?;
        let config_id = self.put_config(&draft.config()).await?;
        let claim = Claim {
            text: draft.text.trim().to_owned(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id,
            confidence: Confidence::default(),
        };
        let mut attempt = 1;
        loop {
            match self.record_once(project, &claim, attempt).await {
                Err(e) if attempt < ATTEMPTS && lost_a_race(&e) => {
                    RACES_LOST.fetch_add(1, Ordering::Relaxed);
                    tokio::time::sleep(jitter(attempt)).await;
                    attempt += 1;
                }
                done => return done,
            }
        }
    }

    /// One attempt of [`GraphStore::record_owed`]: one transaction, so one
    /// Dolt commit, holding the claim and its number together.
    async fn record_once(&self, project: &str, claim: &Claim, attempt: u32) -> Result<Recorded> {
        let mut tx = self.pool().begin().await?;
        let id = Self::put_claim_in(&mut tx, claim).await?;
        if let Some(n) = number_in(&mut tx, project, &id).await? {
            tx.commit().await?;
            return Ok(Recorded { n, id, new: false });
        }
        sqlx::query(
            "INSERT INTO `register_id` (project, prefix, n, node_id, ntype) \
             SELECT ?, ?, COALESCE(MAX(n), 0) + 1, ?, ? FROM `register_id` \
              WHERE project = ? AND prefix = ?",
        )
        .bind(project)
        .bind(OWED.prefix())
        .bind(id.as_str())
        .bind(OWED.node_type().as_str())
        .bind(project)
        .bind(OWED.prefix())
        .execute(&mut *tx)
        .await?;
        let n = number_in(&mut tx, project, &id)
            .await?
            .ok_or_else(|| GraphError::Owed(format!("{id} was numbered and the number is gone")))?;
        let hold = HOLD_MS.load(Ordering::Relaxed);
        if hold > 0 && attempt == 1 {
            tokio::time::sleep(Duration::from_millis(hold)).await;
        }
        tx.commit().await?;
        Ok(Recorded { n, id, new: true })
    }

    /// Refuse a write that gives a number anywhere but on `main`.
    async fn refuse_off_main(&self) -> Result<()> {
        let (branch,): (String,) = sqlx::query_as("SELECT active_branch()")
            .fetch_one(self.pool())
            .await?;
        if branch == "main" {
            return Ok(());
        }
        Err(GraphError::Owed(format!(
            "owed items are recorded on `main` only, and this write is on branch {branch}: a number \
             taken on a branch would conflict with `main`'s at the merge, which would lose the \
             branch's other writes too. Record the item without `branch`; taking, discharging and \
             closing it work on a branch."
        )))
    }

    /// The number `id` has in `project`'s register, if any.
    pub async fn owed_number(&self, project: &str, id: &NodeId) -> Result<Option<u32>> {
        let row: Option<(u32,)> = sqlx::query_as(
            "SELECT n FROM `register_id` WHERE project = ? AND prefix = ? AND node_id = ?",
        )
        .bind(project)
        .bind(OWED.prefix())
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|r| r.0))
    }

    /// The item `OW-<n>` of `project`, if it exists.
    pub async fn owed_by_number(&self, project: &str, n: u32) -> Result<Option<NodeId>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT node_id FROM `register_id` WHERE project = ? AND prefix = ? AND n = ?",
        )
        .bind(project)
        .bind(OWED.prefix())
        .bind(n)
        .fetch_optional(self.pool())
        .await?;
        row.map(|r| NodeId::parse(&r.0).map_err(GraphError::from))
            .transpose()
    }

    /// Read `raw` as a node: a node id as it stands, `OW-<n>` in `project`, or
    /// `<project>:OW-<n>` in the project it names. With no project, a bare
    /// `OW-<n>` resolves when one project has it, and is refused, naming the
    /// projects, when several do.
    pub async fn resolve_owed(&self, project: Option<&str>, raw: &str) -> Result<NodeId> {
        let Some(rid) = RegisterId::parse(raw) else {
            return Ok(NodeId::parse(raw.trim())?);
        };
        if let Some(p) = rid.project.as_deref().or(project) {
            return self.owed_by_number(p, rid.n).await?.ok_or_else(|| {
                GraphError::Owed(format!(
                    "no owed item {rid} in project {p}: `vybelog owed list` or \
                     recall(query=\"owed\") lists them"
                ))
            });
        }
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT project, node_id FROM `register_id` WHERE prefix = ? AND n = ? \
             ORDER BY project LIMIT 6",
        )
        .bind(rid.register.prefix())
        .bind(rid.n)
        .fetch_all(self.pool())
        .await?;
        match rows.as_slice() {
            [] => Err(GraphError::Owed(format!(
                "no owed item {rid} in any project"
            ))),
            [(_, id)] => Ok(NodeId::parse(id)?),
            many => Err(GraphError::Owed(format!(
                "{rid} names an item in several projects ({}): write it as <project>:{rid}",
                many.iter()
                    .map(|(p, _)| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// Every item of `project` with its state, in number order. Git is asked
    /// where a done item's commit stands only when `git` is set.
    pub async fn owed_items(&self, project: &str, git: bool) -> Result<Vec<OwedItem>> {
        self.owed_where(project, None, git).await
    }

    /// The item `OW-<n>` of `project` with its state.
    pub async fn owed_item(&self, project: &str, n: u32, git: bool) -> Result<Option<OwedItem>> {
        Ok(self.owed_where(project, Some(n), git).await?.pop())
    }

    /// [`GraphStore::owed_items`], or the one item `n`.
    async fn owed_where(&self, project: &str, n: Option<u32>, git: bool) -> Result<Vec<OwedItem>> {
        // The items' claims, as a subquery each read below repeats, with the
        // same arguments bound.
        let only_n = if n.is_some() { " AND r.n = ?" } else { "" };
        let items_of = format!(
            "SELECT r.node_id FROM `register_id` r WHERE r.project = ? AND r.prefix = ?{only_n}"
        );

        let sql = format!(
            "SELECT r.n, c.id, c.`text`, c.config_id FROM `register_id` r \
               JOIN `claim` c ON c.id = r.node_id \
              WHERE r.project = ? AND r.prefix = ?{only_n} ORDER BY r.n"
        );
        let rows = bind_items(sqlx::query(&sql), project, n)
            .fetch_all(self.pool())
            .await?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        struct Base {
            n: u32,
            id: String,
            text: String,
            config_id: String,
        }
        let base: Vec<Base> = rows
            .iter()
            .map(|r| Base {
                n: r.get("n"),
                id: r.get("id"),
                text: r.get("text"),
                config_id: r.get("config_id"),
            })
            .collect();

        // Areas and trigger, from each item's configuration.
        let sql = format!(
            "SELECT kv.config_id, kv.k, kv.v FROM `config_kv` kv \
              WHERE kv.k IN ('areas', 'trigger', 'register-state', 'register-track') \
                AND kv.config_id IN \
                    (SELECT c.config_id FROM `claim` c WHERE c.id IN ({items_of}))"
        );
        let mut scope: HashMap<String, (Vec<String>, Option<String>)> = HashMap::new();
        // What an imported register said of an item: its state and track there.
        let mut register: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
        for r in bind_items(sqlx::query(&sql), project, n)
            .fetch_all(self.pool())
            .await?
        {
            let config_id: String = r.get("config_id");
            let v: String = r.get("v");
            match r.get::<String, _>("k").as_str() {
                "areas" => {
                    scope.entry(config_id).or_default().0 =
                        v.split(',').map(|a| a.trim().to_owned()).collect();
                }
                "trigger" => scope.entry(config_id).or_default().1 = Some(v),
                "register-state" => register.entry(config_id).or_default().0 = Some(v),
                _ => register.entry(config_id).or_default().1 = Some(v),
            }
        }

        // What displaced each item: unvoided `supersedes` and `retracts`, with
        // the source's type, its number if it is an owed item of this project,
        // and when it was written.
        struct Displacer {
            etype: String,
            src: String,
            src_type: String,
            reason: Option<String>,
            src_n: Option<u32>,
            written: Option<String>,
        }
        let sql = format!(
            "SELECT e.dst_id, e.etype, e.src_id, e.src_type, e.reason, ro.n AS src_n, w.written \
               FROM `edge` e \
               LEFT JOIN `edge_void` v ON v.edge_id = e.id \
               LEFT JOIN `register_id` ro ON ro.node_id = e.src_id AND ro.project = ? AND ro.prefix = ? \
               LEFT JOIN `node_written` w ON w.id = e.src_id \
              WHERE e.etype IN ('supersedes', 'retracts') AND v.edge_id IS NULL \
                AND e.dst_id IN ({items_of})"
        );
        let q = sqlx::query(&sql).bind(project).bind(OWED.prefix());
        let mut displaced: HashMap<String, Vec<Displacer>> = HashMap::new();
        for r in bind_items(q, project, n).fetch_all(self.pool()).await? {
            displaced
                .entry(r.get("dst_id"))
                .or_default()
                .push(Displacer {
                    etype: r.get("etype"),
                    src: r.get("src_id"),
                    src_type: r.get("src_type"),
                    reason: r.get("reason"),
                    src_n: r.get("src_n"),
                    written: r.get("written"),
                });
        }
        for ds in displaced.values_mut() {
            // Newest first; an undated displacer after the dated ones.
            ds.sort_by(|a, b| b.written.cmp(&a.written).then_with(|| a.src.cmp(&b.src)));
        }

        // What each item waits on, and which of those are still unresolved: a
        // question with no standing answer, or a claim nothing displaced.
        let sql = format!(
            "SELECT e.src_id, e.dst_id, e.dst_type FROM `edge` e \
               LEFT JOIN `edge_void` v ON v.edge_id = e.id \
              WHERE e.etype = 'waits-on' AND v.edge_id IS NULL AND e.src_id IN ({items_of})"
        );
        let mut waits: HashMap<String, Vec<String>> = HashMap::new();
        let (mut questions, mut claims) = (BTreeSet::new(), BTreeSet::new());
        for r in bind_items(sqlx::query(&sql), project, n)
            .fetch_all(self.pool())
            .await?
        {
            let dst: String = r.get("dst_id");
            match r.get::<String, _>("dst_type").as_str() {
                "Question" => questions.insert(dst.clone()),
                _ => claims.insert(dst.clone()),
            };
            waits.entry(r.get("src_id")).or_default().push(dst);
        }
        let unresolved = self.unresolved(&questions, &claims).await?;
        let numbers = self.numbers_of(project, &claims).await?;

        // The briefs that take each item, with their tracks.
        struct Taking {
            track: String,
            started: String,
            voided: bool,
        }
        let sql = format!(
            "SELECT e.dst_id, r.track, r.started, (v.edge_id IS NOT NULL) AS voided \
               FROM `edge` e \
               LEFT JOIN `edge_void` v ON v.edge_id = e.id \
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = e.src_id \
               JOIN `run` r ON r.id = pb.dst_id AND r.mark = 'brief' AND r.track IS NOT NULL \
              WHERE e.etype = 'takes' AND e.dst_id IN ({items_of})"
        );
        let mut takings: HashMap<String, Vec<Taking>> = HashMap::new();
        for r in bind_items(sqlx::query(&sql), project, n)
            .fetch_all(self.pool())
            .await?
        {
            takings.entry(r.get("dst_id")).or_default().push(Taking {
                track: r.get("track"),
                started: r.get("started"),
                voided: r.get::<i64, _>("voided") != 0,
            });
        }
        let open_tracks: HashSet<String> = if takings.is_empty() {
            HashSet::new()
        } else {
            self.open_tracks(&Scope::project(project.to_owned()))
                .await?
                .into_iter()
                .map(|t| t.as_str().to_owned())
                .collect()
        };

        // The track each item was recorded in, from the run that wrote it.
        let sql = format!(
            "SELECT pb.src_id, r.track FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id \
              WHERE pb.etype = 'produced-by' AND r.track IS NOT NULL AND pb.src_id IN ({items_of}) \
              ORDER BY r.started"
        );
        let mut left_by: HashMap<String, String> = HashMap::new();
        for r in bind_items(sqlx::query(&sql), project, n)
            .fetch_all(self.pool())
            .await?
        {
            // The first track to record it; a later recording does not move it.
            left_by
                .entry(r.get("src_id"))
                .or_insert_with(|| r.get("track"));
        }

        // The commits the deciding discharges name.
        let deciding: BTreeSet<String> = displaced
            .values()
            .filter_map(|ds| ds.first())
            .filter(|d| d.etype == "supersedes" && d.src_n.is_none() && d.src_type == "Claim")
            .map(|d| d.src.clone())
            .collect();
        let commits = self.commits_of(&deciding).await?;
        let pushed = if git {
            push_states(commits.values().cloned().collect()).await
        } else {
            HashMap::new()
        };

        let mut out = Vec::with_capacity(base.len());
        for b in base {
            // Read, not taken: items with the same scope share one configuration.
            let (areas, trigger) = scope.get(&b.config_id).cloned().unwrap_or_default();
            let (was, was_track) = register.get(&b.config_id).cloned().unwrap_or_default();
            let ds = displaced.remove(&b.id).unwrap_or_default();
            let also = ds.len().saturating_sub(1);
            let ts = takings.remove(&b.id).unwrap_or_default();
            let mut tracks: Vec<String> = ts
                .iter()
                .filter(|t| !t.voided && open_tracks.contains(&t.track))
                .map(|t| t.track.clone())
                .collect();
            tracks.sort();
            tracks.dedup();
            let state = if let Some(top) = ds.first() {
                if top.etype == "supersedes" && top.src_n.is_some() {
                    let mut by: Vec<u32> = ds
                        .iter()
                        .filter(|d| d.etype == "supersedes")
                        .filter_map(|d| d.src_n)
                        .collect();
                    by.sort_unstable();
                    by.dedup();
                    OwedState::Replaced {
                        by,
                        reason: top.reason.clone(),
                    }
                } else if top.etype == "retracts" || top.src_type == NodeType::Decision.as_str() {
                    OwedState::Closed {
                        by: NodeId::parse(&top.src)?,
                        reason: top.reason.clone(),
                    }
                } else {
                    let commit = commits.get(&top.src).cloned();
                    let pushed = commit.as_ref().and_then(|c| pushed.get(c).cloned());
                    OwedState::Done {
                        by: NodeId::parse(&top.src)?,
                        commit,
                        pushed,
                    }
                }
            } else {
                let mut on: Vec<String> = waits
                    .remove(&b.id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|t| unresolved.contains(t))
                    .map(|t| match numbers.get(&t) {
                        Some(n) => RegisterId::new(OWED, *n).to_string(),
                        None => t,
                    })
                    .collect();
                if !on.is_empty() {
                    on.sort();
                    on.dedup();
                    OwedState::Waiting { on }
                } else if !tracks.is_empty() {
                    OwedState::OnTrack {
                        tracks: tracks.clone(),
                    }
                } else if let Some(t) = ts.iter().max_by(|a, b| a.started.cmp(&b.started)) {
                    OwedState::Returned {
                        track: t.track.clone(),
                    }
                } else {
                    // An imported item the register had put on a track that is
                    // not one in the graph (docs/07 §5.1).
                    match (was.as_deref(), was_track) {
                        (Some("returned"), Some(t)) => OwedState::Returned { track: t },
                        (Some("taken"), Some(t)) => OwedState::Returned {
                            track: format!("{t}, taken in the register"),
                        },
                        _ => OwedState::Open,
                    }
                }
            };
            out.push(OwedItem {
                n: b.n,
                id: NodeId::parse(&b.id)?,
                text: b.text,
                areas,
                trigger,
                state,
                also,
                tracks,
                left_by: left_by.remove(&b.id),
                imported: was,
            });
        }
        Ok(out)
    }

    /// Of `questions` and `claims`, the ones not yet resolved: a question no
    /// standing claim or decision answers, a claim nothing displaced.
    async fn unresolved(
        &self,
        questions: &BTreeSet<String>,
        claims: &BTreeSet<String>,
    ) -> Result<HashSet<String>> {
        let mut out = HashSet::new();
        for (view, status, ids) in [
            ("question_effective", "open", questions),
            ("claim_effective", "active", claims),
        ] {
            if ids.is_empty() {
                continue;
            }
            let sql = format!(
                "SELECT id FROM `{view}` WHERE effective_status = '{status}' AND id IN ({})",
                marks(ids.len())
            );
            let mut q = sqlx::query_as::<_, (String,)>(&sql);
            for id in ids {
                q = q.bind(id);
            }
            out.extend(q.fetch_all(self.pool()).await?.into_iter().map(|r| r.0));
        }
        Ok(out)
    }

    /// The numbers `ids` have in `project`'s register.
    async fn numbers_of(
        &self,
        project: &str,
        ids: &BTreeSet<String>,
    ) -> Result<HashMap<String, u32>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let sql = format!(
            "SELECT node_id, n FROM `register_id` WHERE project = ? AND prefix = ? AND node_id IN ({})",
            marks(ids.len())
        );
        let mut q = sqlx::query_as::<_, (String, u32)>(&sql)
            .bind(project)
            .bind(OWED.prefix());
        for id in ids {
            q = q.bind(id);
        }
        Ok(q.fetch_all(self.pool()).await?.into_iter().collect())
    }

    /// The commit each of `claims` names in its configuration (`repo`,
    /// `branch` and `commit`, all three), keyed by the claim.
    async fn commits_of(&self, claims: &BTreeSet<String>) -> Result<HashMap<String, Commit>> {
        if claims.is_empty() {
            return Ok(HashMap::new());
        }
        let sql = format!(
            "SELECT c.id, kv.k, kv.v FROM `claim` c JOIN `config_kv` kv ON kv.config_id = c.config_id \
              WHERE kv.k IN ('repo', 'branch', 'commit') AND c.id IN ({})",
            marks(claims.len())
        );
        let mut q = sqlx::query_as::<_, (String, String, String)>(&sql);
        for id in claims {
            q = q.bind(id);
        }
        let mut parts: HashMap<String, HashMap<String, String>> = HashMap::new();
        for (id, k, v) in q.fetch_all(self.pool()).await? {
            parts.entry(id).or_default().insert(k, v);
        }
        Ok(parts
            .into_iter()
            .filter_map(|(id, mut kv)| {
                Some((
                    id,
                    Commit {
                        repo: kv.remove("repo")?,
                        branch: kv.remove("branch")?,
                        commit: kv.remove("commit")?,
                    },
                ))
            })
            .collect())
    }
}

/// The number `id` has in `project`'s register, inside a transaction.
async fn number_in(
    tx: &mut Transaction<'_, MySql>,
    project: &str,
    id: &NodeId,
) -> Result<Option<u32>> {
    let row: Option<(u32,)> = sqlx::query_as(
        "SELECT n FROM `register_id` WHERE project = ? AND prefix = ? AND node_id = ?",
    )
    .bind(project)
    .bind(OWED.prefix())
    .bind(id.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| r.0))
}

/// The roles `takes` and `waits-on` need, which the database's endpoint rules
/// cannot see (docs/07 §2.2): `takes` comes from a track's brief and goes to
/// an owed item, and `waits-on` comes from an owed item.
pub(crate) async fn check_roles(
    tx: &mut Transaction<'_, MySql>,
    etype: EdgeType,
    src: &NodeId,
    dst: &NodeId,
) -> Result<()> {
    match etype {
        EdgeType::Takes => {
            let (briefs,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id \
                  WHERE pb.etype = 'produced-by' AND pb.src_id = ? AND r.mark = 'brief'",
            )
            .bind(src.as_str())
            .fetch_one(&mut **tx)
            .await?;
            if briefs == 0 {
                return Err(GraphError::Owed(format!(
                    "`takes` comes from a track's brief, and {src} is not one: link from the \
                     track's brief, or write the brief with this link"
                )));
            }
            if !is_owed(tx, dst).await? {
                return Err(GraphError::Owed(format!(
                    "`takes` goes to an owed item, and {dst} has no OW id: record the work with \
                     remember(kind=\"owed\") first"
                )));
            }
        }
        EdgeType::WaitsOn if !is_owed(tx, src).await? => {
            return Err(GraphError::Owed(format!(
                "`waits-on` comes from an owed item, and {src} has no OW id: what waits is owed \
                 work, recorded with remember(kind=\"owed\")"
            )));
        }
        _ => {}
    }
    Ok(())
}

/// Whether `id` has a number in any project's owed register.
async fn is_owed(tx: &mut Transaction<'_, MySql>, id: &NodeId) -> Result<bool> {
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM `register_id` WHERE node_id = ? AND prefix = ?")
            .bind(id.as_str())
            .bind(OWED.prefix())
            .fetch_one(&mut **tx)
            .await?;
    Ok(count > 0)
}

/// Where each commit stands against its branch's upstream, as git says, within
/// [`GIT_EACH`] for one and [`GIT_ALL`] for all.
async fn push_states(commits: Vec<Commit>) -> HashMap<Commit, PushState> {
    tokio::task::spawn_blocking(move || {
        let all = Instant::now() + GIT_ALL;
        let mut out = HashMap::new();
        for c in commits {
            if out.contains_key(&c) {
                continue;
            }
            let now = Instant::now();
            let state = if now >= all {
                PushState::Unknown(
                    "git was given five seconds for every commit, and they ran out".into(),
                )
            } else {
                git::state(
                    Path::new(&c.repo),
                    &c.branch,
                    &c.commit,
                    all.min(now + GIT_EACH),
                )
            };
            out.insert(c, state);
        }
        out
    })
    .await
    .unwrap_or_default()
}

/// Bind the arguments of the items subquery the reads above repeat: the
/// project, the prefix, and the one number when only one item is read.
fn bind_items<'q>(
    q: Query<'q, MySql, MySqlArguments>,
    project: &'q str,
    n: Option<u32>,
) -> Query<'q, MySql, MySqlArguments> {
    let q = q.bind(project).bind(OWED.prefix());
    match n {
        Some(n) => q.bind(n),
        None => q,
    }
}
