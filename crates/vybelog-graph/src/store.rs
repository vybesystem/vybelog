//! The write path.
//!
//! Two lines of defence, deliberately redundant:
//!
//! 1. Rust validates against [`vybelog_core::RULES`] before a statement is sent,
//!    so the caller gets a message naming the offending endpoint.
//! 2. The database enforces the same rules independently ("Enforce them at
//!    write time, in the database, not by convention"). The Rust check is for
//!    diagnostics; the SQL check is the guarantee.
//!
//! Writes are idempotent. Identifiers are content hashes, so re-asserting the
//! same node is a no-op rather than a duplicate — which is what lets two agents
//! who independently reach the same finding converge on one node instead of two
//! rival ones.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use vybelog_core::edge::EdgeType;
use vybelog_core::id::{EdgeId, NodeId, VoidId};
use vybelog_core::node::{ClaimKind, NodeType};
use vybelog_core::nodes::{
    Agent, Artifact, Claim, Config, Decision, Experiment, Measurement, Question, Run,
};

use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};
use sqlx::{MySql, Transaction};

use crate::error::{GraphError, Result};
use crate::memo::Memo;
use crate::schema;

/// Email on every Dolt commit this crate makes. The author *name* is what
/// tells writers apart; one fixed address keeps `dolt_log` readable.
const AUTHOR_EMAIL: &str = "vybelog@localhost";

/// How long a call waits for a pooled connection before failing: `sqlx`'s
/// own default, kept explicit so a branch's pool waits as its parent's does.
const DEFAULT_WAIT: Duration = Duration::from_secs(30);

/// The branch every graph starts on, and the one a merge lands on.
pub const MAIN: &str = "main";

/// A connection to the Dolt-backed graph.
#[derive(Debug, Clone)]
pub struct GraphStore {
    pool: MySqlPool,
    /// How to open further connections to the same graph, which is what
    /// reaching a branch takes. Absent on a store wrapped around a caller's
    /// own pool.
    origin: Option<Arc<Origin>>,
    /// Answers kept until the graph changes, shared by every clone.
    memo: Arc<Memo>,
}

/// What [`GraphStore::connect`] was given, kept so a branch can be opened.
#[derive(Debug)]
struct Origin {
    options: MySqlConnectOptions,
    /// The database name, without any `/branch` suffix.
    database: String,
    author: Arc<str>,
    /// One store per branch already opened. Shared by every clone, so the
    /// per-request servers of a stateless transport reuse the same pools.
    branches: Mutex<HashMap<String, GraphStore>>,
}

/// A branch of the graph, as [`GraphStore::branches`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    /// Branch name.
    pub name: String,
    /// Dolt commits on the branch that `main` does not have; `0` means
    /// merged. One write is several commits (the node, its run, its edges),
    /// so this says whether there is anything to merge, not how much.
    /// `None` for a branch this crate did not name and will not interpolate.
    pub ahead: Option<i64>,
}

/// What [`GraphStore::merge_branch`] brought into `main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// Nodes `main` did not have before.
    pub nodes: i64,
    /// Edges `main` did not have before.
    pub edges: i64,
}

/// Check a branch name before it is used as one.
///
/// Stricter than Dolt's own rules because the name is interpolated into a
/// revision-database name (`vybelog/<branch>`), which cannot be a bound
/// parameter: lowercase letters, digits, `-` and `_`, starting with a letter
/// or digit, at most 64 characters, and not `main`.
pub fn branch_name(name: &str) -> Result<&str> {
    let name = name.trim();
    let ok = (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name != MAIN;
    if ok {
        Ok(name)
    } else {
        Err(GraphError::Branch(format!(
            "{name:?} is not a usable branch name: use 1-64 lowercase letters, digits, `-` or `_`, \
             starting with a letter or digit; `{MAIN}` is where merges land and cannot be named"
        )))
    }
}

impl GraphStore {
    /// Connect to a running `dolt sql-server`, writing as `author`.
    ///
    /// Dolt speaks the MySQL wire protocol, so this is an ordinary MySQL URL,
    /// e.g. `mysql://root@127.0.0.1:3306/vybelog`.
    ///
    /// Every connection has `@@dolt_transaction_commit` on, so each write
    /// transaction lands as its own Dolt commit authored by `author`. Rows carry
    /// no timestamp because "Dolt carries WHEN", and that only holds if
    /// something commits: before this, no write path did, and the live graph
    /// sat uncommitted in the working set with an empty `dolt_history`.
    /// Committing per transaction rather than calling `DOLT_COMMIT('-A')` after
    /// a write means a commit holds only its own transaction's rows, never
    /// another agent's in-flight ones. A write that changes nothing (an
    /// idempotent re-assertion) makes no commit.
    pub async fn connect(url: &str, author: &str) -> Result<Self> {
        Self::connect_waiting(url, author, DEFAULT_WAIT).await
    }

    /// [`GraphStore::connect`], with a call failing once it has waited
    /// `wait` for a connection, rather than the default thirty seconds.
    ///
    /// For a reader that would rather say the graph is unreachable and look
    /// again than sit blind: `vybelog watch` reports an outage within its own
    /// interval or so, instead of half a minute late.
    pub async fn connect_waiting(url: &str, author: &str, wait: Duration) -> Result<Self> {
        let options = MySqlConnectOptions::from_str(url)?;
        let database = options.get_database().unwrap_or_default().to_string();
        let author: Arc<str> = author.into();
        let pool = Self::open(options.clone(), Arc::clone(&author), 8, wait).await?;
        Ok(GraphStore {
            pool,
            origin: Some(Arc::new(Origin {
                options,
                database,
                author,
                branches: Mutex::new(HashMap::new()),
            })),
            memo: Arc::default(),
        })
    }

    /// Open a pool whose every connection commits each write transaction to
    /// Dolt as `author`.
    async fn open(
        options: MySqlConnectOptions,
        author: Arc<str>,
        max_connections: u32,
        wait: Duration,
    ) -> Result<MySqlPool> {
        let pool = MySqlPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(wait)
            .after_connect(move |conn, _meta| {
                let author = Arc::clone(&author);
                Box::pin(async move {
                    sqlx::query("SET @@dolt_transaction_commit = 1")
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("SET @@dolt_transaction_commit_message = ?")
                        .bind(format!("write by {author}"))
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("SET @@dolt_author_name = ?")
                        .bind(&*author)
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("SET @@dolt_author_email = ?")
                        .bind(AUTHOR_EMAIL)
                        .execute(&mut *conn)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(options)
            .await?;
        Ok(pool)
    }

    /// Connect, creating the database first if it does not exist.
    ///
    /// `dolt sql-server` serves databases that already exist; a fresh Dolt
    /// repository has none. Without this, first-run setup fails with a bare
    /// "database not found" that tells the operator nothing about what to do.
    pub async fn connect_creating(url: &str, author: &str) -> Result<Self> {
        // Split `mysql://host:port/dbname` into server and database.
        let (server, db) = match url.rfind('/') {
            Some(i) if i > "mysql://".len() => (&url[..i], &url[i + 1..]),
            _ => return Self::connect(url, author).await,
        };
        if db.is_empty() {
            return Self::connect(url, author).await;
        }
        // Reject anything that is not a plain identifier: the name is
        // interpolated into DDL, which cannot be parameterised.
        if !db
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(GraphError::NoSuchNode(format!(
                "{db:?} is not a usable database name (letters, digits, _ and - only)"
            )));
        }
        let admin = MySqlPoolOptions::new()
            .max_connections(1)
            .connect(server)
            .await?;
        sqlx::raw_sql(&format!("CREATE DATABASE IF NOT EXISTS `{db}`"))
            .execute(&admin)
            .await?;
        admin.close().await;
        Self::connect(url, author).await
    }

    /// Wrap an existing pool.
    ///
    /// Exists for callers that need session affinity — Dolt's branch procedures
    /// (`DOLT_CHECKOUT`, `DOLT_MERGE`) act on the *session*, so working on a
    /// branch requires a single-connection pool rather than the default eight.
    ///
    /// The pool is used as given, so writes are **not** committed
    /// automatically: a caller managing branches owns its own `DOLT_COMMIT`s.
    pub fn from_pool(pool: MySqlPool) -> Self {
        GraphStore {
            pool,
            origin: None,
            memo: Arc::default(),
        }
    }

    /// How this store was opened, or why it cannot reach a branch.
    fn origin(&self) -> Result<&Arc<Origin>> {
        self.origin.as_ref().ok_or_else(|| {
            GraphError::Branch(
                "this store wraps a caller's own pool, which manages its own branches".into(),
            )
        })
    }

    /// Whether a branch of that name exists.
    async fn has_branch(&self, name: &str) -> Result<bool> {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM dolt_branches WHERE name = ?")
            .bind(name)
            .fetch_one(&self.pool)
            .await?;
        Ok(count > 0)
    }

    /// The same graph on branch `name`.
    ///
    /// A branch is how a round of work keeps its findings to itself until they
    /// have been checked: writes land on the branch, readers of `main` do not
    /// see them, and [`GraphStore::merge_branch`] publishes them. A reader on
    /// the branch sees `main` as it was when the branch was made, plus the
    /// branch.
    ///
    /// With `create`, a missing branch is made from `main`; without it, a
    /// missing branch is an error, so that a read cannot conjure one.
    ///
    /// Dolt keeps a session's branch on the connection, so a branch gets a
    /// pool of its own, connected to the `database/branch` revision database,
    /// rather than a checkout on a pooled connection that the next statement
    /// might not land on.
    pub async fn on_branch(&self, name: &str, create: bool) -> Result<GraphStore> {
        let name = branch_name(name)?;
        let origin = self.origin()?;
        if let Some(store) = origin.branches.lock().expect("branch cache").get(name) {
            return Ok(store.clone());
        }

        if !self.has_branch(name).await? {
            if !create {
                return Err(GraphError::Branch(format!(
                    "no branch {name:?}. A branch is made by the first write that names it"
                )));
            }
            // Two first writes can race here; the loser's error is that the
            // branch now exists, which is what both wanted.
            let made = sqlx::query("CALL DOLT_BRANCH(?, ?)")
                .bind(name)
                .bind(MAIN)
                .execute(&self.pool)
                .await;
            if made.is_err() && !self.has_branch(name).await? {
                made?;
            }
        }

        let options = origin
            .options
            .clone()
            .database(&format!("{}/{name}", origin.database));
        let store = GraphStore {
            pool: Self::open(options, Arc::clone(&origin.author), 2, DEFAULT_WAIT).await?,
            // A branch store does not open branches of its own.
            origin: None,
            memo: Arc::default(),
        };
        Ok(origin
            .branches
            .lock()
            .expect("branch cache")
            .entry(name.to_string())
            .or_insert(store)
            .clone())
    }

    /// The graph as it was at `commit`, read only: the `database/<commit>`
    /// revision database, in a pool of its own.
    ///
    /// What the JSON API pages through (docs/08 §4.2): every page of a list is
    /// read at the commit the first was, so a write between two pages neither
    /// repeats nor drops a row. Not cached here; the caller keeps the few it
    /// pages through.
    pub async fn at_commit(&self, commit: &str) -> Result<GraphStore> {
        // Dolt's commit hashes are 32 characters of base32hex, lowercase.
        let plain = commit.len() == 32
            && commit
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b));
        if !plain {
            return Err(GraphError::Branch(format!("{commit:?} is not a commit")));
        }
        let origin = self.origin()?;
        let options = origin
            .options
            .clone()
            .database(&format!("{}/{commit}", origin.database));
        Ok(GraphStore {
            pool: Self::open(options, Arc::clone(&origin.author), 2, DEFAULT_WAIT).await?,
            origin: None,
            memo: Arc::default(),
        })
    }

    /// The commit the graph's head is at.
    pub async fn head_commit(&self) -> Result<String> {
        let (head,): (String,) = sqlx::query_as("SELECT HASHOF('HEAD')")
            .fetch_one(&self.pool)
            .await?;
        Ok(head)
    }

    /// Every branch other than `main`, with how far each is ahead of it.
    pub async fn branches(&self) -> Result<Vec<BranchInfo>> {
        let names: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM dolt_branches WHERE name <> ? ORDER BY name")
                .bind(MAIN)
                .fetch_all(&self.pool)
                .await?;
        let mut out = Vec::with_capacity(names.len());
        for (name,) in names {
            let ahead = match branch_name(&name) {
                Ok(name) => Some(self.ahead(name).await?),
                Err(_) => None,
            };
            out.push(BranchInfo { name, ahead });
        }
        Ok(out)
    }

    /// Commits on `name` that `main` does not have. `name` must already have
    /// passed [`branch_name`]: a table function's argument cannot be bound.
    async fn ahead(&self, name: &str) -> Result<i64> {
        let (ahead,): (i64,) =
            sqlx::query_as(&format!("SELECT COUNT(*) FROM dolt_log('{MAIN}..{name}')"))
                .fetch_one(&self.pool)
                .await?;
        Ok(ahead)
    }

    /// Merge branch `name` into `main`.
    ///
    /// Rows are content-addressed and carry no author or timestamp, so the
    /// same finding reached on two branches is the same row and merges without
    /// conflict — the property `tests/versioning.rs` exists to prove. A
    /// conflict therefore means two branches disagree about one row's
    /// contents, which only an `Agent`'s capabilities or a `Run`'s end can do;
    /// Dolt rolls such a merge back, and it is reported rather than forced.
    ///
    /// The branch is kept. Nothing in this store is deleted, and a merged
    /// branch is the record of what the round wrote.
    pub async fn merge_branch(&self, name: &str) -> Result<Merged> {
        let name = branch_name(name)?;
        let origin = self.origin()?;
        if !self.has_branch(name).await? {
            return Err(GraphError::Branch(format!("no branch {name:?}")));
        }

        // Counted before the merge, against the branch's own revision
        // database, because afterwards `main` has the rows too.
        let new_rows = |table: &str| {
            format!(
                "SELECT COUNT(*) FROM `{}/{name}`.`{table}` b \
                  WHERE NOT EXISTS (SELECT 1 FROM `{table}` m WHERE m.id = b.id)",
                origin.database
            )
        };
        let (nodes,): (i64,) = sqlx::query_as(&new_rows("node"))
            .fetch_one(&self.pool)
            .await?;
        let (edges,): (i64,) = sqlx::query_as(&new_rows("edge"))
            .fetch_one(&self.pool)
            .await?;

        if self.ahead(name).await? > 0 {
            sqlx::query("CALL DOLT_MERGE(?, '--no-ff', '-m', ?)")
                .bind(name)
                .bind(format!("merge {name} by {}", origin.author))
                .execute(&self.pool)
                .await
                .map_err(|e| {
                    GraphError::Branch(format!(
                        "{name} did not merge and `{MAIN}` is unchanged: {e}"
                    ))
                })?;
        }
        Ok(Merged { nodes, edges })
    }

    /// The underlying pool, for read queries.
    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// The answers this store keeps until the graph changes.
    pub(crate) fn memo(&self) -> &Memo {
        &self.memo
    }

    /// Apply the schema. Safe to run repeatedly.
    ///
    /// The upgrades an older database needs first, to the tables it has; then
    /// the tables it does not have yet, which may refer to what an upgrade
    /// added (`edge_void` refers to a key on `edge`); then the views, which
    /// may read any of it.
    pub async fn migrate(&self) -> Result<()> {
        for upgrade in schema::upgrades() {
            let (present,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM information_schema.tables \
                  WHERE table_schema = DATABASE() AND table_name = ?",
            )
            .bind(upgrade.table)
            .fetch_one(&self.pool)
            .await?;
            if present == 0 {
                continue;
            }
            let (applied,): (i64,) = sqlx::query_as(&upgrade.applied)
                .fetch_one(&self.pool)
                .await?;
            if applied != 0 {
                continue;
            }
            tracing::info!(upgrade = upgrade.what, "upgrading the schema");
            for stmt in &upgrade.ddl {
                sqlx::raw_sql(stmt).execute(&self.pool).await?;
            }
        }
        for stmt in schema::tables() {
            sqlx::raw_sql(&stmt).execute(&self.pool).await?;
        }
        for stmt in schema::views() {
            sqlx::raw_sql(&stmt).execute(&self.pool).await?;
        }
        Ok(())
    }

    /// Insert the spine row for a node inside an open transaction.
    async fn put_spine(tx: &mut Transaction<'_, MySql>, id: &NodeId, ty: NodeType) -> Result<()> {
        // `ON DUPLICATE KEY UPDATE id = id` is a no-op on re-assertion but,
        // unlike INSERT IGNORE, still surfaces foreign-key and CHECK failures
        // as errors rather than downgrading them to warnings.
        sqlx::query("INSERT INTO `node` (id, ntype) VALUES (?, ?) ON DUPLICATE KEY UPDATE id = id")
            .bind(id.as_str())
            .bind(ty.as_str())
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Write a `Config`.
    ///
    /// Configs must exist before the claims that cite them, which the mandatory
    /// foreign key enforces.
    pub async fn put_config(&self, cfg: &Config) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_config_in(&mut tx, cfg).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_config`] inside an open transaction.
    pub(crate) async fn put_config_in(
        tx: &mut Transaction<'_, MySql>,
        cfg: &Config,
    ) -> Result<NodeId> {
        let id = cfg.id();
        Self::put_spine(tx, &id, NodeType::Config).await?;
        sqlx::query(
            "INSERT INTO `config` (id, name) VALUES (?, ?) ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&cfg.name)
        .execute(&mut **tx)
        .await?;
        for (k, v) in &cfg.values {
            sqlx::query(
                "INSERT INTO `config_kv` (config_id, `k`, `v`) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE config_id = config_id",
            )
            .bind(id.as_str())
            .bind(k)
            .bind(v)
            .execute(&mut **tx)
            .await?;
        }
        Ok(id)
    }

    /// Write a `Claim`.
    ///
    /// Fails if `config_id` names no existing `Config` — that rejection is the
    /// mandatory `under-config` rule of the model doing its job.
    pub async fn put_claim(&self, claim: &Claim) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_claim_in(&mut tx, claim).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_claim`] inside an open transaction.
    pub(crate) async fn put_claim_in(
        tx: &mut Transaction<'_, MySql>,
        claim: &Claim,
    ) -> Result<NodeId> {
        claim.config_id.expect_type(NodeType::Config)?;
        let id = claim.id();
        let c = &claim.confidence;
        Self::put_spine(tx, &id, NodeType::Claim).await?;
        sqlx::query(
            "INSERT INTO `claim` (id, `text`, kind, status, config_id, n, metric, `value`, sigma, method) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&claim.text)
        .bind(claim.kind.as_str())
        .bind(claim.status.as_str())
        .bind(claim.config_id.as_str())
        .bind(c.n)
        .bind(c.metric.as_deref())
        .bind(c.value)
        .bind(c.sigma)
        .bind(c.method.as_deref())
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write a `Decision`.
    pub async fn put_decision(&self, d: &Decision) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_decision_in(&mut tx, d).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_decision`] inside an open transaction.
    pub(crate) async fn put_decision_in(
        tx: &mut Transaction<'_, MySql>,
        d: &Decision,
    ) -> Result<NodeId> {
        let id = d.id();
        Self::put_spine(tx, &id, NodeType::Decision).await?;
        sqlx::query(
            "INSERT INTO `decision` (id, `text`, rationale, status) VALUES (?, ?, ?, ?) \
             ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&d.text)
        .bind(&d.rationale)
        .bind(d.status.as_str())
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write a `Question`.
    pub async fn put_question(&self, q: &Question) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_question_in(&mut tx, q).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_question`] inside an open transaction.
    pub(crate) async fn put_question_in(
        tx: &mut Transaction<'_, MySql>,
        q: &Question,
    ) -> Result<NodeId> {
        let id = q.id();
        Self::put_spine(tx, &id, NodeType::Question).await?;
        sqlx::query(
            "INSERT INTO `question` (id, `text`) VALUES (?, ?) ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&q.text)
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write an `Experiment`. `under-config` is mandatory here too.
    pub async fn put_experiment(&self, e: &Experiment) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_experiment_in(&mut tx, e).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_experiment`] inside an open transaction.
    pub(crate) async fn put_experiment_in(
        tx: &mut Transaction<'_, MySql>,
        e: &Experiment,
    ) -> Result<NodeId> {
        e.config_id.expect_type(NodeType::Config)?;
        let id = e.id();
        Self::put_spine(tx, &id, NodeType::Experiment).await?;
        sqlx::query(
            "INSERT INTO `experiment` (id, name, protocol, status, config_id) VALUES (?, ?, ?, ?, ?) \
             ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&e.name)
        .bind(&e.protocol)
        .bind(e.status.as_str())
        .bind(e.config_id.as_str())
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write a `Measurement`.
    pub async fn put_measurement(&self, m: &Measurement) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_measurement_in(&mut tx, m).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_measurement`] inside an open transaction.
    pub(crate) async fn put_measurement_in(
        tx: &mut Transaction<'_, MySql>,
        m: &Measurement,
    ) -> Result<NodeId> {
        let id = m.id();
        Self::put_spine(tx, &id, NodeType::Measurement).await?;
        sqlx::query(
            "INSERT INTO `measurement` (id, metric, `value`, units, n, sigma) VALUES (?, ?, ?, ?, ?, ?) \
             ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&m.metric)
        .bind(m.value)
        .bind(&m.units)
        .bind(m.n)
        .bind(m.sigma)
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write an `Artifact`.
    pub async fn put_artifact(&self, a: &Artifact) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_artifact_in(&mut tx, a).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_artifact`] inside an open transaction.
    pub(crate) async fn put_artifact_in(
        tx: &mut Transaction<'_, MySql>,
        a: &Artifact,
    ) -> Result<NodeId> {
        let id = a.id();
        Self::put_spine(tx, &id, NodeType::Artifact).await?;
        sqlx::query(
            "INSERT INTO `artifact` (id, kind, path_or_sha) VALUES (?, ?, ?) \
             ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&a.kind)
        .bind(&a.path_or_sha)
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write an `Agent`.
    pub async fn put_agent(&self, a: &Agent) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_agent_in(&mut tx, a).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_agent`] inside an open transaction.
    pub(crate) async fn put_agent_in(tx: &mut Transaction<'_, MySql>, a: &Agent) -> Result<NodeId> {
        let id = a.id();
        let caps = a.capabilities.join(",");
        Self::put_spine(tx, &id, NodeType::Agent).await?;
        // Capabilities are not part of the id (§ see `Agent::id`), so unlike
        // every other table this one updates them: an agent that gains a
        // capability is the same agent.
        sqlx::query(
            "INSERT INTO `agent` (id, name, capabilities) VALUES (?, ?, ?) \
             ON DUPLICATE KEY UPDATE capabilities = VALUES(capabilities)",
        )
        .bind(id.as_str())
        .bind(&a.name)
        .bind(&caps)
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Write a `Run`.
    pub async fn put_run(&self, r: &Run) -> Result<NodeId> {
        let mut tx = self.pool.begin().await?;
        let id = Self::put_run_in(&mut tx, r).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::put_run`] inside an open transaction.
    pub(crate) async fn put_run_in(tx: &mut Transaction<'_, MySql>, r: &Run) -> Result<NodeId> {
        let id = r.id();
        Self::put_spine(tx, &id, NodeType::Run).await?;
        sqlx::query(
            "INSERT INTO `run` (id, started, ended, image, host, project, track, mark) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(&r.started)
        .bind(r.ended.as_deref())
        .bind(&r.image)
        .bind(&r.host)
        .bind(r.project.as_deref())
        .bind(r.track.as_deref())
        .bind(r.mark.map(|m| m.as_str()))
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Close a `Run`.
    ///
    /// The single permitted mutation in an otherwise insert-only store, and the
    /// reason `ended` is excluded from a Run's content hash: a run's identity
    /// must not change when it finishes, or every `produced-by` edge written
    /// mid-run would dangle. The model calls a Run "immutable once ended" — this is
    /// the write that makes it ended. It refuses to overwrite an existing value.
    pub async fn end_run(&self, id: &NodeId, ended_rfc3339: &str) -> Result<()> {
        id.expect_type(NodeType::Run)?;
        let res = sqlx::query("UPDATE `run` SET ended = ? WHERE id = ? AND ended IS NULL")
            .bind(ended_rfc3339)
            .bind(id.as_str())
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(GraphError::NoSuchNode(format!(
                "{id} (already ended, or does not exist)"
            )));
        }
        Ok(())
    }

    /// The `kind` of a Claim, needed to validate `caveated-by`.
    async fn claim_kind(tx: &mut Transaction<'_, MySql>, id: &NodeId) -> Result<ClaimKind> {
        let row: Option<(String,)> = sqlx::query_as("SELECT kind FROM `claim` WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(&mut **tx)
            .await?;
        let kind = row.ok_or_else(|| GraphError::NoSuchNode(id.to_string()))?.0;
        Ok(kind.parse()?)
    }

    /// Assert an edge.
    ///
    /// `reason` is mandatory on `supersedes`, `retracts` and `contradicts`
    /// ("the why is the valuable half"). Idempotent: the same edge with
    /// the same reason hashes to the same id.
    pub async fn link(
        &self,
        etype: EdgeType,
        src: &NodeId,
        dst: &NodeId,
        reason: Option<&str>,
    ) -> Result<EdgeId> {
        // In a transaction although it is one statement. Dolt leaves a
        // connection whose autocommit write was refused (an endpoint that does
        // not exist) reading an old snapshot, and the pool hands that
        // connection to the next caller, who then cannot see rows committed
        // since: a node written a moment ago fails its edge's foreign key. A
        // refused transaction is rolled back, which ends the snapshot.
        let mut tx = self.pool.begin().await?;
        let id = Self::link_in(&mut tx, etype, src, dst, reason).await?;
        tx.commit().await?;
        Ok(id)
    }

    /// [`GraphStore::link`] inside an open transaction.
    pub(crate) async fn link_in(
        tx: &mut Transaction<'_, MySql>,
        etype: EdgeType,
        src: &NodeId,
        dst: &NodeId,
        reason: Option<&str>,
    ) -> Result<EdgeId> {
        if !etype.is_row_stored() {
            return Err(GraphError::UnderConfigIsAColumn);
        }
        let (src_ty, dst_ty) = (src.node_type(), dst.node_type());

        // Only `caveated-by` constrains the destination's kind, so only it pays
        // for the extra round trip.
        let dst_kind = if etype.rule().dst_claim_kind.is_some() && dst_ty == NodeType::Claim {
            Some(Self::claim_kind(tx, dst).await?)
        } else {
            None
        };
        etype.validate(src_ty, dst_ty, dst_kind, reason)?;
        // The owed register's edges join roles the types cannot name: a brief,
        // an owed item (docs/07 §2.2).
        if matches!(etype, EdgeType::Takes | EdgeType::WaitsOn) {
            crate::graph::owed::check_roles(tx, etype, src, dst).await?;
        }

        let id = EdgeId::derive(etype, src, dst, reason);
        sqlx::query(
            "INSERT INTO `edge` (id, etype, src_id, src_type, dst_id, dst_type, dst_claim_kind, reason) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE id = id",
        )
        .bind(id.as_str())
        .bind(etype.as_str())
        .bind(src.as_str())
        .bind(src_ty.as_str())
        .bind(dst.as_str())
        .bind(dst_ty.as_str())
        .bind(dst_kind.map(|k| k.as_str()))
        .bind(reason)
        .execute(&mut **tx)
        .await?;
        Ok(id)
    }

    /// Void every `etype` edge from `src` to `dst`, as written by `run`.
    ///
    /// The recorded way out of an edge asserted by mistake. The edge is not
    /// deleted: a row in `edge_void` names it with the reason and the run
    /// that voided it, and derived status (a claim superseded, a question
    /// answered, a contradiction open) is computed as if it were absent.
    /// History still shows it, with its voiding.
    ///
    /// Every edge of that type between the two is voided, whatever reason
    /// each was asserted with: "this does not supersede that" is a statement
    /// about the pair. One transaction, so one Dolt commit.
    ///
    /// Refused when there is no such edge, when the type may not be voided
    /// (the provenance edges; see `EndpointRule::voidable`), or when the
    /// reason is blank. A voiding cannot itself be voided: it is not an edge.
    pub async fn void_edges(
        &self,
        etype: EdgeType,
        src: &NodeId,
        dst: &NodeId,
        reason: &str,
        run: &NodeId,
    ) -> Result<Vec<VoidId>> {
        run.expect_type(NodeType::Run)?;
        if !etype.is_row_stored() {
            return Err(GraphError::UnderConfigIsAColumn);
        }
        if !etype.is_voidable() {
            return Err(GraphError::Void(format!(
                "`{etype}` edges cannot be voided: provenance is written by the server, and it is \
                 what says who voided anything"
            )));
        }
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(GraphError::Void(
                "voiding an edge requires a reason: the edge stays in history, and the reason is \
                 what tells its next reader it was a mistake"
                    .into(),
            ));
        }

        let mut tx = self.pool.begin().await?;
        let edges: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM `edge` WHERE etype = ? AND src_id = ? AND dst_id = ? ORDER BY id",
        )
        .bind(etype.as_str())
        .bind(src.as_str())
        .bind(dst.as_str())
        .fetch_all(&mut *tx)
        .await?;
        if edges.is_empty() {
            return Err(GraphError::Void(format!(
                "there is no `{etype}` edge from {src} to {dst} to void"
            )));
        }
        let mut voided = Vec::with_capacity(edges.len());
        for (edge,) in edges {
            let edge = EdgeId::from_stored(edge);
            let id = VoidId::derive(&edge, reason, run);
            sqlx::query(
                "INSERT INTO `edge_void` (id, edge_id, etype, reason, run_id) VALUES (?, ?, ?, ?, ?) \
                 ON DUPLICATE KEY UPDATE id = id",
            )
            .bind(id.as_str())
            .bind(edge.as_str())
            .bind(etype.as_str())
            .bind(reason)
            .bind(run.as_str())
            .execute(&mut *tx)
            .await?;
            voided.push(id);
        }
        tx.commit().await?;
        Ok(voided)
    }

    /// How many `etype` edges run from `src` to `dst`, voided or not.
    pub async fn count_edges(&self, etype: EdgeType, src: &NodeId, dst: &NodeId) -> Result<i64> {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM `edge` WHERE etype = ? AND src_id = ? AND dst_id = ?",
        )
        .bind(etype.as_str())
        .bind(src.as_str())
        .bind(dst.as_str())
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    /// Why `edge` was voided, from its latest voiding; `None` if it never was.
    ///
    /// An edge's id is a hash of what it says, so asserting a voided edge
    /// again with the same reason lands on the same, still voided, row. The
    /// writer is told so here rather than left believing it took effect.
    pub async fn voiding_of(&self, edge: &EdgeId) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT v.reason FROM `edge_void` v JOIN `run` r ON r.id = v.run_id
              WHERE v.edge_id = ? ORDER BY r.started DESC LIMIT 1",
        )
        .bind(edge.as_str())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(reason,)| reason))
    }
}
