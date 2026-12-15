//! How steps went: outcomes written as Experiments and Measurements, the
//! routing claims they measure, and the reads escalation and `route` make of
//! them (docs/06 §8.1 and §8.4).
//!
//! A step as executed is an `Experiment` under the configuration
//! `{harness, model, effort}`. It yields `Measurement`s (each with `n` = 1,
//! the one step) and tests the claim of the rule that chose it. A rule's claim
//! is "rule <id>: ...", one per rule and project; a new outcome writes a new
//! one that supersedes the last, `measured-by` the measurements of the step
//! just recorded (the `supersedes` chain carries the earlier steps'), with `n`
//! the steps measured. An outcome is written in one transaction, after every
//! read it needs, so a write that is cut short leaves nothing.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::Row;
use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Agent, Claim, ClaimStatus, Confidence, Config, Experiment, ExperimentStatus, Measurement, Run,
    RunMark,
};
use vybelog_core::track::TrackName;

use crate::error::{GraphError, Result};
use crate::queries::Scope;
use crate::store::GraphStore;

/// The metric that claims of a rule state: the share of its steps that passed
/// first time (no exit failure, one review round at most, no defect).
pub const PASS_METRIC: &str = "first_pass";

/// Most rows read to find the steps of one rule.
const STEPS_MAX: i64 = 500;

/// Everything one recorded outcome says.
#[derive(Debug, Clone)]
pub struct Outcome<'a> {
    /// The track the step belongs to.
    pub track: &'a TrackName,
    /// The project the write is tagged with.
    pub project: Option<&'a str>,
    /// Who records it.
    pub agent: &'a str,
    /// The harness the step ran on.
    pub harness: &'a str,
    /// The model it ran on.
    pub model: &'a str,
    /// Its effort, where it had one.
    pub effort: Option<&'a str>,
    /// A one-line verdict.
    pub verdict: &'a str,
    /// Metric to number.
    pub measures: &'a BTreeMap<String, f64>,
    /// The rule that routed it; the track's current route when absent.
    pub rule: &'a str,
    /// Why the rule has this claim, for the first claim of a rule.
    pub because: &'a str,
    /// The table's version, for the first claim of a rule.
    pub version: u32,
    /// What the step is anchored to: the newest handoff, else the brief.
    pub anchor: &'a NodeId,
    /// When the caller gives up. `None`: wait up to [`LOCK_WAIT_SECS`] for the
    /// rule's lock and then write without it. `Some`: wait for the lock no
    /// longer than what is left, and if it is not got by then write nothing
    /// and fail (see [`RuleLock`]).
    pub deadline: Option<std::time::Instant>,
}

/// What recording an outcome wrote.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// The step's Experiment.
    pub experiment: NodeId,
    /// Its configuration.
    pub config: NodeId,
    /// The Measurements it yields.
    pub measurements: Vec<(String, NodeId)>,
    /// The rule's claim after this outcome.
    pub claim: NodeId,
    /// The claim it superseded, if any.
    pub superseded: Option<NodeId>,
    /// Steps measured by the claim.
    pub n: u32,
    /// Of which passed first time.
    pub passed: u32,
    /// Whether the Experiment was already recorded (this outcome added to it).
    pub added_to_step: bool,
}

/// How a rule has done, read from its current claim.
#[derive(Debug, Clone)]
pub struct RuleRecord {
    /// The claim.
    pub claim: NodeId,
    /// Steps measured.
    pub n: u32,
    /// Of which passed first time.
    pub passed: u32,
}

/// The track's last recorded step.
#[derive(Debug, Clone)]
pub struct LastStep {
    /// Its Experiment.
    pub experiment: NodeId,
    /// The harness it ran on.
    pub harness: Option<String>,
    /// The model it ran on.
    pub model: Option<String>,
    /// Its measurements, the largest value of each metric.
    pub measures: BTreeMap<String, f64>,
    /// When the step before it was recorded, if there was one.
    pub previous_at: Option<String>,
}

fn unit(metric: &str) -> &'static str {
    match metric {
        "steps" => "steps",
        "context_tokens" => "tokens",
        "wall_min" => "min",
        "exit_failures" => "failures",
        "review_rounds" => "rounds",
        "defects" => "defects",
        _ => "count",
    }
}

fn host_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "localhost".to_string())
}

const LIVE: &str = "NOT EXISTS (SELECT 1 FROM `edge_void` v WHERE v.edge_id = e.id)";

fn id_of(s: String) -> Result<NodeId> {
    Ok(NodeId::parse(&s)?)
}

/// Measurements of one Experiment: the largest value of each metric.
async fn measures_of(store: &GraphStore, experiment: &str) -> Result<BTreeMap<String, f64>> {
    let rows = sqlx::query(&format!(
        "SELECT m.metric, MAX(m.`value`) AS v FROM `edge` e JOIN `measurement` m ON m.id = e.dst_id \
          WHERE e.etype = 'yields' AND e.src_id = ? AND {LIVE} GROUP BY m.metric"
    ))
    .bind(experiment)
    .fetch_all(store.pool())
    .await?;
    Ok(rows
        .iter()
        .map(|r| (r.get::<String, _>("metric"), r.get::<f64, _>("v")))
        .collect())
}

/// The value of one key of an Experiment's configuration.
async fn config_value(store: &GraphStore, experiment: &str, key: &str) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT k.v FROM `experiment` x JOIN `config_kv` k ON k.config_id = x.config_id \
          WHERE x.id = ? AND k.k = ?",
    )
    .bind(experiment)
    .bind(key)
    .fetch_optional(store.pool())
    .await?;
    Ok(row.map(|r| r.0))
}

fn passed(m: &BTreeMap<String, f64>) -> bool {
    let at = |k: &str| m.get(k).copied().unwrap_or(0.0);
    at("exit_failures") < 1.0 && at("review_rounds") <= 1.0 && at("defects") < 1.0
}

/// One active claim of a rule: id, configuration, `n`, and the pass share.
type ClaimRow = (NodeId, NodeId, i64, Option<f64>);

/// Every active claim of a rule in `scope`, the one with the most steps first.
/// A rule has one, unless writers raced without the lock of [`RuleLock`].
async fn current_claims(store: &GraphStore, scope: &Scope, rule: &str) -> Result<Vec<ClaimRow>> {
    let project = scope.clause("ce.id");
    let sql = format!(
        "SELECT ce.id, ce.config_id, ce.n, ce.`value`, ce.`text` FROM `claim_effective` ce \
          WHERE ce.effective_status = 'active' AND ce.`text` LIKE ?{project} \
          ORDER BY ce.n DESC, ce.id LIMIT 20"
    );
    let prefix = format!("rule {rule}:");
    let mut q = sqlx::query(&sql).bind(format!("{prefix}%"));
    if let Some(p) = scope.project_name() {
        q = q.bind(p);
    }
    let mut out = Vec::new();
    for r in q.fetch_all(store.pool()).await? {
        let text: String = r.get("text");
        if text.starts_with(&prefix) {
            out.push((
                id_of(r.get("id"))?,
                id_of(r.get("config_id"))?,
                r.try_get::<Option<i64>, _>("n")
                    .unwrap_or(None)
                    .unwrap_or(0),
                r.try_get::<Option<f64>, _>("value").unwrap_or(None),
            ));
        }
    }
    Ok(out)
}

/// The active claim of a rule in `scope`, with the steps it measures.
async fn current_claim(store: &GraphStore, scope: &Scope, rule: &str) -> Result<Option<ClaimRow>> {
    Ok(current_claims(store, scope, rule).await?.into_iter().next())
}

/// Most outcomes one process writes at once: each holds a connection for its
/// lock, so the pool of eight is never all spoken for by waiters.
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// How long a writer without a deadline waits for the rule's lock before
/// writing without it.
const LOCK_WAIT_SECS: u32 = 5;

/// A database-wide lock on one rule of one project, held on one connection
/// while an outcome reads the rule's claim and writes the next.
///
/// Two outcomes for one rule recorded at once would otherwise both read the
/// same active claim, both supersede it and both stay active. The lock makes
/// the second read what the first committed. It is a `GET_LOCK` of the
/// server, so it is also let go when the connection dies.
///
/// What a writer does when the wait runs out depends on the caller. With no
/// deadline (the MCP tool and the CLI) it waits [`LOCK_WAIT_SECS`] and then
/// writes without the lock, so an outcome is not lost for a stuck peer; the
/// next outcome of the rule supersedes every active claim it finds, which
/// mends the pair. With a deadline (the `SubagentStop` hook) it waits for
/// what is left of the deadline and, if the lock is still not its own, writes
/// nothing and fails, because the hook is abandoned at its deadline and must
/// not be left mid-write.
///
/// The connection is held in a guard: if the write is cut off or panics
/// between the lock and its release, or the release fails, the connection is
/// closed rather than returned to the pool still holding the lock.
struct RuleLock {
    name: String,
    held: bool,
    conn: Option<sqlx::pool::PoolConnection<sqlx::MySql>>,
}

/// The name of the lock on `rule` of `project`.
#[doc(hidden)]
#[must_use]
pub fn lock_name(project: Option<&str>, rule: &str) -> String {
    let id = Config {
        name: "outcome lock".to_string(),
        values: vec![
            ("project".to_string(), project.unwrap_or("none").to_string()),
            ("rule".to_string(), rule.to_string()),
        ],
    }
    .id();
    format!("vybelog-outcome-{id}")
}

impl RuleLock {
    async fn take(
        conn: sqlx::pool::PoolConnection<sqlx::MySql>,
        project: Option<&str>,
        rule: &str,
        until: Option<std::time::Instant>,
    ) -> Self {
        let mut this = Self {
            name: lock_name(project, rule),
            // Held from the moment the statement is sent: a cut-off wait may
            // have been granted the lock, so the guard closes the connection.
            held: true,
            conn: Some(conn),
        };
        let name = this.name.clone();
        let mut got;
        loop {
            // The server's wait is whole seconds (a fraction is rounded up),
            // so a caller with a deadline polls with no wait instead.
            got = sqlx::query_as::<_, (Option<i64>,)>("SELECT GET_LOCK(?, ?)")
                .bind(&name)
                .bind(if until.is_some() { 0 } else { LOCK_WAIT_SECS })
                .fetch_one(this.conn())
                .await;
            let Some(until) = until else { break };
            let left = until.saturating_duration_since(std::time::Instant::now());
            if matches!(got, Ok((Some(1),)) | Err(_)) || left.is_zero() {
                break;
            }
            tokio::time::sleep(left.min(std::time::Duration::from_millis(40))).await;
        }
        this.held = matches!(got, Ok((Some(1),)));
        if got.is_err() {
            // The statement failed: the connection's state is not known.
            this.close();
        }
        this
    }

    fn conn(&mut self) -> &mut sqlx::MySqlConnection {
        self.conn.as_mut().expect("the connection is held")
    }

    /// Close the connection instead of returning it to the pool.
    fn close(&mut self) {
        if let Some(c) = self.conn.take() {
            drop(c.detach());
        }
    }

    /// Let the lock go and the connection back to the pool. If the release
    /// does not succeed the connection is closed instead.
    async fn release(mut self) {
        if self.held {
            let name = self.name.clone();
            let gone = sqlx::query_as::<_, (Option<i64>,)>("SELECT RELEASE_LOCK(?)")
                .bind(name)
                .fetch_one(self.conn())
                .await;
            if matches!(gone, Ok((Some(1),))) {
                self.held = false;
            }
        }
    }
}

impl Drop for RuleLock {
    fn drop(&mut self) {
        // Reached still holding the lock only when the write was cut off or
        // panicked, or the release failed: never return that connection.
        if self.held {
            self.close();
        }
    }
}

/// How a rule has done: its active claim's `n` and the share that passed.
pub async fn rule_record(
    store: &GraphStore,
    scope: &Scope,
    rule: &str,
) -> Result<Option<RuleRecord>> {
    Ok(current_claim(store, scope, rule)
        .await?
        .map(|(claim, _, n, value)| RuleRecord {
            claim,
            n: n.max(0) as u32,
            passed: (value.unwrap_or(0.0) * n as f64).round().max(0.0) as u32,
        }))
}

/// The Experiments that test any claim of `rule` under the configuration
/// `cfg`: the claims of one rule's chain share the configuration of the first,
/// so one read finds every step, however long the chain.
async fn steps_of(store: &GraphStore, cfg: &NodeId, rule: &str) -> Result<BTreeSet<String>> {
    let prefix = format!("rule {rule}:");
    let rows = sqlx::query(&format!(
        "SELECT DISTINCT e.src_id, c.`text` FROM `edge` e JOIN `claim` c ON c.id = e.dst_id \
          WHERE e.etype = 'tests' AND e.src_type = 'Experiment' AND c.config_id = ? \
            AND c.`text` LIKE ? AND {LIVE} LIMIT {STEPS_MAX}"
    ))
    .bind(cfg.as_str())
    .bind(format!("{prefix}%"))
    .fetch_all(store.pool())
    .await?;
    Ok(rows
        .iter()
        .filter(|r| r.get::<String, _>("text").starts_with(&prefix))
        .map(|r| r.get::<String, _>("src_id"))
        .collect())
}

/// The Measurements of an Experiment.
async fn measurement_ids(store: &GraphStore, experiment: &str) -> Result<Vec<NodeId>> {
    let rows: Vec<(String,)> = sqlx::query_as(&format!(
        "SELECT e.dst_id FROM `edge` e WHERE e.etype = 'yields' AND e.src_id = ? AND {LIVE}"
    ))
    .bind(experiment)
    .fetch_all(store.pool())
    .await?;
    rows.into_iter().map(|r| id_of(r.0)).collect()
}

/// Ids per query: the placeholders of one `IN` list.
const BATCH: usize = 200;

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// For each of `steps`, the largest value of each metric it yields, in
/// batches: one read per [`BATCH`] steps, not three per step.
async fn measures_of_all(
    store: &GraphStore,
    steps: &[String],
) -> Result<BTreeMap<String, BTreeMap<String, f64>>> {
    let mut out: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for chunk in steps.chunks(BATCH) {
        let sql = format!(
            "SELECT e.src_id, m.metric, MAX(m.`value`) AS v FROM `edge` e \
               JOIN `measurement` m ON m.id = e.dst_id \
              WHERE e.etype = 'yields' AND e.src_id IN ({}) AND {LIVE} \
              GROUP BY e.src_id, m.metric",
            marks(chunk.len())
        );
        let mut q = sqlx::query(&sql);
        for s in chunk {
            q = q.bind(s);
        }
        for r in q.fetch_all(store.pool()).await? {
            out.entry(r.get("src_id"))
                .or_default()
                .insert(r.get("metric"), r.get("v"));
        }
    }
    Ok(out)
}

/// The `model` of each of `steps`' configurations, in batches.
async fn models_of_all(store: &GraphStore, steps: &[String]) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for chunk in steps.chunks(BATCH) {
        let sql = format!(
            "SELECT x.id, k.v FROM `experiment` x JOIN `config_kv` k ON k.config_id = x.config_id \
              WHERE k.k = 'model' AND x.id IN ({})",
            marks(chunk.len())
        );
        let mut q = sqlx::query(&sql);
        for s in chunk {
            q = q.bind(s);
        }
        for r in q.fetch_all(store.pool()).await? {
            out.insert(r.get::<String, _>("id"), r.get::<String, _>("v"));
        }
    }
    Ok(out)
}

fn first_sentence(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.find(". ") {
        Some(i) => flat[..=i].to_string(),
        None => flat,
    }
}

/// One database transaction, counting its writes so a test can stop it
/// part-way, as a killed process would. Dropped without `commit`, it rolls
/// back and nothing it wrote is left.
struct Writer<'c> {
    tx: sqlx::Transaction<'c, sqlx::MySql>,
    writes: usize,
    stop_after: Option<usize>,
}

impl Writer<'_> {
    fn tick(&mut self) -> Result<()> {
        if self.stop_after == Some(self.writes) {
            return Err(GraphError::Project(
                "the write was interrupted before it finished".to_string(),
            ));
        }
        self.writes += 1;
        Ok(())
    }

    async fn link(
        &mut self,
        etype: EdgeType,
        src: &NodeId,
        dst: &NodeId,
        reason: Option<&str>,
    ) -> Result<()> {
        self.tick()?;
        GraphStore::link_in(&mut self.tx, etype, src, dst, reason).await?;
        Ok(())
    }
}

/// Record how a step went. See the module docs for what is written.
///
/// Everything is read first, then everything is written in one transaction:
/// a process that is killed part-way leaves nothing.
pub async fn record(store: &GraphStore, o: &Outcome<'_>) -> Result<Recorded> {
    record_with(store, o, None).await
}

/// [`record`], failing after `stop_after` writes without committing: what a
/// killed process leaves behind. For tests.
#[doc(hidden)]
pub async fn record_stopping_after(
    store: &GraphStore,
    o: &Outcome<'_>,
    stop_after: usize,
) -> Result<Recorded> {
    record_with(store, o, Some(stop_after)).await
}

async fn record_with(
    store: &GraphStore,
    o: &Outcome<'_>,
    stop_after: Option<usize>,
) -> Result<Recorded> {
    let scope = o
        .project
        .map_or_else(Scope::all, |p| Scope::project(p.to_owned()));
    // One writer of a rule at a time: what it reads of the rule's claim is
    // what the one before it committed (see `RuleLock`).
    let _slot = SLOTS.acquire().await;
    let conn = store.pool().acquire().await?;
    let mut lock = RuleLock::take(conn, o.project, o.rule, o.deadline).await;
    if lock.conn.is_none() {
        // The lock could not be asked for and its connection was closed.
        if o.deadline.is_some() {
            return Err(GraphError::Project(
                "the rule's lock could not be asked for; nothing was written".to_string(),
            ));
        }
        lock.conn = Some(store.pool().acquire().await?);
    }
    if !lock.held && o.deadline.is_some() {
        return Err(GraphError::Project(
            "another outcome of this rule held its lock until the deadline; nothing was written"
                .to_string(),
        ));
    }
    if PANIC_HOLDING_LOCK.load(std::sync::atomic::Ordering::Relaxed) {
        panic!("a panic while the rule's lock is held");
    }
    let done = write_locked(store, lock.conn(), &scope, o, stop_after).await;
    lock.release().await;
    done
}

/// A test makes outcomes panic while they hold the rule's lock.
#[doc(hidden)]
pub static PANIC_HOLDING_LOCK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

async fn write_locked(
    store: &GraphStore,
    conn: &mut sqlx::MySqlConnection,
    scope: &Scope,
    o: &Outcome<'_>,
    stop_after: Option<usize>,
) -> Result<Recorded> {
    let scope = scope.clone();

    // The nodes, built; their ids are their content hashes, so nothing is
    // written to know them.
    let mut values = vec![
        ("harness".to_string(), o.harness.to_string()),
        ("model".to_string(), o.model.to_string()),
    ];
    if let Some(e) = o.effort {
        values.push(("effort".to_string(), e.to_string()));
    }
    let config = Config {
        name: format!(
            "route {} {}{}",
            o.harness,
            o.model,
            o.effort.map(|e| format!(" {e}")).unwrap_or_default()
        ),
        values,
    };
    let config_id = config.id();
    let agent = Agent {
        name: o.agent.to_string(),
        capabilities: vec!["role:graph-writer".to_string()],
    };
    let run = Run {
        started: chrono::Utc::now().to_rfc3339(),
        ended: None,
        image: concat!("vybelog-graph ", env!("CARGO_PKG_VERSION")).to_string(),
        host: host_name(),
        project: o.project.map(str::to_owned),
        track: Some(o.track.as_str().to_string()),
        mark: Some(RunMark::Outcome),
    };
    let exp = Experiment {
        name: format!("step {}", o.track),
        protocol: format!(
            "A step of track {} as executed, after {}: run under its routed configuration and \
             measured when it ended.",
            o.track, o.anchor
        ),
        status: ExperimentStatus::Done,
        config_id: config_id.clone(),
    };
    let experiment = exp.id();
    let measurements: Vec<(String, Measurement)> = o
        .measures
        .iter()
        .map(|(metric, value)| {
            (
                metric.clone(),
                Measurement {
                    metric: metric.clone(),
                    value: *value,
                    units: unit(metric).to_string(),
                    n: Some(1),
                    sigma: None,
                },
            )
        })
        .collect();

    // Reads, all of them, before the first write.
    let added_to_step = {
        let found: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM `experiment` WHERE id = ?")
            .bind(experiment.as_str())
            .fetch_optional(store.pool())
            .await?;
        found.is_some()
    };
    let mut active = current_claims(store, &scope, o.rule).await?.into_iter();
    let old = active.next();
    // More than one active claim is what a race left: this one ends them all.
    let also: Vec<NodeId> = active.map(|c| c.0).collect();
    let rule_config = Config {
        name: "routing rule table".to_string(),
        values: vec![
            ("version".to_string(), o.version.to_string()),
            (
                "project".to_string(),
                o.project.unwrap_or("none").to_string(),
            ),
        ],
    };
    let cfg = match &old {
        Some((_, cfg, _, _)) => cfg.clone(),
        None => rule_config.id(),
    };
    let mut steps = match &old {
        Some(_) => steps_of(store, &cfg, o.rule).await?,
        None => BTreeSet::new(),
    };
    steps.insert(experiment.to_string());
    let step_ids: Vec<String> = steps.iter().cloned().collect();
    let mut measured = measures_of_all(store, &step_ids).await?;
    let mut models = models_of_all(store, &step_ids).await?;
    // This step as it will stand: what it had, and what this outcome adds.
    {
        let own = measured.entry(experiment.to_string()).or_default();
        for (metric, value) in o.measures {
            let v = own.entry(metric.clone()).or_insert(*value);
            *v = v.max(*value);
        }
        models.insert(experiment.to_string(), o.model.to_string());
    }
    let (mut n, mut ok) = (0u32, 0u32);
    let mut mix: BTreeMap<String, u32> = BTreeMap::new();
    for s in &steps {
        n += 1;
        if measured.get(s).is_some_and(passed) {
            ok += 1;
        }
        let model = models.get(s).cloned().unwrap_or_else(|| "?".to_string());
        *mix.entry(model).or_default() += 1;
    }
    let mix = mix
        .iter()
        .map(|(m, c)| format!("{m} {c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let claim = Claim {
        text: format!(
            "rule {}: {} Recorded: {ok} of {n} steps passed first time ({mix}).",
            o.rule,
            first_sentence(o.because)
        ),
        kind: ClaimKind::Finding,
        status: ClaimStatus::Active,
        config_id: cfg.clone(),
        confidence: Confidence {
            n: Some(i64::from(n)),
            metric: Some(PASS_METRIC.to_string()),
            value: Some(f64::from(ok) / f64::from(n)),
            sigma: None,
            method: Some(
                "steps recorded with remember(kind=\"outcome\"): first time = no exit \
                 failure, at most one review round, no defect found later"
                    .to_string(),
            ),
        },
    };
    let claim_id = claim.id();
    // The new claim is measured by this step's Measurements alone: the
    // `supersedes` chain between a rule's claims carries the earlier steps'.
    let mut evidence: BTreeSet<String> = measurement_ids(store, experiment.as_str())
        .await?
        .into_iter()
        .map(|m| m.to_string())
        .collect();
    evidence.extend(measurements.iter().map(|(_, m)| m.id().to_string()));

    // Writes, in one transaction.
    let mut w = Writer {
        tx: sqlx::Connection::begin(&mut *conn).await?,
        writes: 0,
        stop_after,
    };
    w.tick()?;
    GraphStore::put_config_in(&mut w.tx, &config).await?;
    w.tick()?;
    let agent = GraphStore::put_agent_in(&mut w.tx, &agent).await?;
    w.tick()?;
    let run = GraphStore::put_run_in(&mut w.tx, &run).await?;
    w.link(EdgeType::RanAs, &run, &agent, None).await?;
    w.tick()?;
    GraphStore::put_experiment_in(&mut w.tx, &exp).await?;
    w.link(EdgeType::ProducedBy, &experiment, &run, None)
        .await?;
    let mut recorded_measurements = Vec::new();
    for (metric, m) in &measurements {
        w.tick()?;
        let m = GraphStore::put_measurement_in(&mut w.tx, m).await?;
        w.link(EdgeType::Yields, &experiment, &m, None).await?;
        recorded_measurements.push((metric.clone(), m));
    }
    if old.is_none() {
        w.tick()?;
        GraphStore::put_config_in(&mut w.tx, &rule_config).await?;
    }
    if let Some((old_id, ..)) = &old {
        w.link(EdgeType::Tests, &experiment, old_id, Some(o.verdict))
            .await?;
    }
    w.tick()?;
    GraphStore::put_claim_in(&mut w.tx, &claim).await?;
    w.link(EdgeType::ProducedBy, &claim_id, &run, None).await?;
    for m in &evidence {
        w.link(EdgeType::MeasuredBy, &claim_id, &id_of(m.clone())?, None)
            .await?;
    }
    let mut superseded = None;
    if let Some((old_id, ..)) = &old
        && *old_id != claim_id
    {
        w.link(
            EdgeType::Supersedes,
            &claim_id,
            old_id,
            Some(&format!(
                "a step of track {} was recorded under rule {}",
                o.track, o.rule
            )),
        )
        .await?;
        superseded = Some(old_id.clone());
    }
    for other in also.iter().filter(|c| **c != claim_id) {
        w.link(
            EdgeType::Supersedes,
            &claim_id,
            other,
            Some(&format!(
                "rule {} had more than one active claim: recorded at the same moment",
                o.rule
            )),
        )
        .await?;
    }
    w.link(EdgeType::Tests, &experiment, &claim_id, Some(o.verdict))
        .await?;
    w.tx.commit().await?;
    Ok(Recorded {
        experiment,
        config: config_id,
        measurements: recorded_measurements,
        claim: claim_id,
        superseded,
        n,
        passed: ok,
        added_to_step,
    })
}

/// Write the first claim of a rule, which nothing has measured yet: the
/// table's own reason, `n` 0, so `recall(weak)` lists it until five steps have
/// been recorded. Returns `None` when the rule already has a claim in scope.
pub async fn seed_claim(
    store: &GraphStore,
    project: Option<&str>,
    rule: &str,
    because: &str,
    version: u32,
    agent: &str,
) -> Result<Option<NodeId>> {
    let scope = project.map_or_else(Scope::all, |p| Scope::project(p.to_owned()));
    if current_claim(store, &scope, rule).await?.is_some() {
        return Ok(None);
    }
    let cfg = store
        .put_config(&Config {
            name: "routing rule table".to_string(),
            values: vec![
                ("version".to_string(), version.to_string()),
                ("project".to_string(), project.unwrap_or("none").to_string()),
            ],
        })
        .await?;
    let claim = store
        .put_claim(&Claim {
            text: format!("rule {rule}: {}", first_sentence(because)),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg,
            confidence: Confidence {
                n: Some(0),
                metric: None,
                value: None,
                sigma: None,
                method: Some("the table's own reason; no step recorded yet".to_string()),
            },
        })
        .await?;
    let a = store
        .put_agent(&Agent {
            name: agent.to_string(),
            capabilities: vec!["role:graph-writer".to_string()],
        })
        .await?;
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: concat!("vybelog-graph ", env!("CARGO_PKG_VERSION")).to_string(),
            host: host_name(),
            project: project.map(str::to_owned),
            track: None,
            mark: None,
        })
        .await?;
    store.link(EdgeType::RanAs, &run, &a, None).await?;
    store.link(EdgeType::ProducedBy, &claim, &run, None).await?;
    Ok(Some(claim))
}

/// The track's last recorded step, for escalation.
pub async fn last_step(
    store: &GraphStore,
    scope: &Scope,
    track: &TrackName,
) -> Result<Option<LastStep>> {
    let project = if scope.project_name().is_some() {
        " AND nt.project = ?"
    } else {
        ""
    };
    let sql = format!(
        "SELECT nt.id, nt.written FROM `node_track` nt JOIN `experiment` x ON x.id = nt.id \
          WHERE nt.track = ? AND nt.mark = 'outcome'{project} \
          ORDER BY nt.written DESC, nt.id LIMIT 50"
    );
    let mut q = sqlx::query(&sql).bind(track.as_str());
    if let Some(p) = scope.project_name() {
        q = q.bind(p);
    }
    let rows = q.fetch_all(store.pool()).await?;
    // An Experiment can be written to again: its newest write counts once.
    let mut seen = BTreeSet::new();
    let mut steps: Vec<(String, String)> = Vec::new();
    for r in &rows {
        let id: String = r.get("id");
        if seen.insert(id.clone()) {
            steps.push((id, r.get("written")));
        }
    }
    let Some((id, _)) = steps.first() else {
        return Ok(None);
    };
    Ok(Some(LastStep {
        experiment: id_of(id.clone())?,
        harness: config_value(store, id, "harness").await?,
        model: config_value(store, id, "model").await?,
        measures: measures_of(store, id).await?,
        previous_at: steps.get(1).map(|s| s.1.clone()),
    }))
}

/// Questions asked under `track`: the open ones, or with `any` every one
/// written after `since`. Id and text, newest first.
pub async fn questions(
    store: &GraphStore,
    scope: &Scope,
    track: &TrackName,
    any: bool,
    since: Option<&str>,
) -> Result<Vec<(NodeId, String)>> {
    if !any {
        return store.track_questions(scope, track, 20).await;
    }
    let project = if scope.project_name().is_some() {
        " AND r.project = ?"
    } else {
        ""
    };
    let sql = format!(
        "SELECT q.id, q.`text` FROM `question` q \
           JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = q.id \
           JOIN `run` r ON r.id = pb.dst_id \
          WHERE r.track = ?{project} AND r.started > ? \
          GROUP BY q.id, q.`text` ORDER BY MAX(r.started) DESC, q.id LIMIT 20"
    );
    let mut q = sqlx::query(&sql).bind(track.as_str());
    if let Some(p) = scope.project_name() {
        q = q.bind(p);
    }
    let rows = q.bind(since.unwrap_or("")).fetch_all(store.pool()).await?;
    rows.iter()
        .map(|r| Ok((id_of(r.get("id"))?, r.get("text"))))
        .collect()
}

/// Refuse a measure no number can stand for.
pub fn check_measures(m: &BTreeMap<String, f64>) -> std::result::Result<(), String> {
    for (k, v) in m {
        let ok_name = !k.is_empty()
            && k.len() <= 40
            && k.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !ok_name {
            return Err(format!(
                "measure {k:?}: use lowercase letters, digits and `_` (steps, context_tokens, \
                 wall_min, exit_failures, review_rounds, defects)"
            ));
        }
        if !v.is_finite() || *v < 0.0 {
            return Err(format!("measure {k}: {v} is not a count or a duration"));
        }
    }
    Ok(())
}

impl From<String> for crate::error::GraphError {
    fn from(s: String) -> Self {
        GraphError::Project(s)
    }
}
