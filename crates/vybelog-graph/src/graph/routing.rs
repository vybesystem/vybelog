//! Routing each step, and measuring it (docs/06 §8).
//!
//! The rule table is configuration (`table`): the defaults compiled in, and an
//! optional project file beneath them. A step's profile is the brief's or
//! handoff's `## profile` section (`profile`). [`TableRouter`] turns the two
//! and what the graph and git already hold into a [`Route`]; how steps went is
//! written and read back by `outcomes`, and `transcript` reads a finished
//! subagent for the numbers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use vybelog_core::id::NodeId;
use vybelog_core::track::TrackName;

use crate::error::{GraphError, Result};
use crate::queries::Scope;
use crate::store::GraphStore;
use crate::tracks::sections;

pub mod outcomes;
pub mod profile;
pub mod table;
pub mod transcript;

use outcomes::{LastStep, Outcome, Recorded};
use profile::Profile;
use table::{Defaults, ProjectTable, Rule, Target, When};

/// A recommended model, effort and harness for a track's next step.
#[derive(Debug, Clone)]
pub struct Route {
    /// The harness: `claude-code`, `agy`, ...
    pub harness: String,
    /// The model.
    pub model: String,
    /// The effort, where the harness has one.
    pub effort: Option<String>,
    /// Flags to start the harness with.
    pub flags: Option<String>,
    /// The rule that chose it: a rule's id, or `pin`.
    pub rule: String,
    /// Why, one line each.
    pub reasons: Vec<String>,
    /// A review to schedule after the step.
    pub review: Option<String>,
    /// Past outcomes behind it: (agreeing, total).
    pub sample: Option<(u32, u32)>,
    /// What the coordinator checks before merging this step.
    pub gate: Vec<String>,
    /// Whether the table's route was moved up a tier.
    pub escalated: bool,
    /// The route that finishes the step if its harness stops early.
    pub finish: Option<String>,
}

impl Route {
    /// The one line `resume` prints: harness / model / effort, and the rule.
    pub fn headline(&self) -> String {
        let mut s = format!("{} / {}", self.harness, self.model);
        if let Some(e) = &self.effort {
            s.push_str(&format!(" / {e}"));
        }
        s.push_str(&format!(": {}", self.rule));
        s
    }

    /// The full reply of `recall(query="route")`, one fact to a line.
    pub fn text(&self, track: &TrackName) -> String {
        let mut s = format!(
            "route for the next step of track {track}\n  {}\n",
            self.headline()
        );
        if let Some(f) = &self.flags {
            s.push_str(&format!("  flags: {f}\n"));
        }
        if let Some((p, n)) = self.sample {
            s.push_str(&format!(
                "  past outcomes: {p} of {n} steps passed first time{}\n",
                if n < 5 {
                    " (fewer than 5 runs: weak)"
                } else {
                    ""
                }
            ));
        }
        if let Some(r) = &self.review {
            s.push_str(&format!("  then review: {r}\n"));
        }
        if let Some(f) = &self.finish {
            s.push_str(&format!("  if the harness stops early, finish with: {f}\n"));
        }
        for g in &self.gate {
            s.push_str(&format!("  gate: {g}\n"));
        }
        s.push_str("because:\n");
        for r in &self.reasons {
            s.push_str(&format!("  - {r}\n"));
        }
        s
    }
}

/// Something that can route a track's next step.
#[async_trait::async_trait]
pub trait Router: Send + Sync {
    /// The route for `t`, or `None` when this router has no opinion.
    async fn route(
        &self,
        store: &GraphStore,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<Option<Route>>;

    /// The table router behind this one, for the calls that record outcomes.
    fn table(&self) -> Option<&TableRouter> {
        None
    }
}

/// The router that has no opinion.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoRouter;

#[async_trait::async_trait]
impl Router for NoRouter {
    async fn route(&self, _: &GraphStore, _: &Scope, _: &TrackName) -> Result<Option<Route>> {
        Ok(None)
    }
}

/// Where a project's repository is, for reading a step's commits.
pub type RepoOf = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;

/// What `decide` needs besides the tables.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The step's profile.
    pub profile: Profile,
    /// The track.
    pub track: Option<TrackName>,
    /// The track's last recorded step.
    pub last: Option<LastStep>,
    /// Questions that call for escalation: id and text.
    pub questions: Vec<(NodeId, String)>,
    /// Commits outside the brief's scope: commit and file.
    pub strays: Vec<(String, String)>,
}

fn overlaps(want: &[String], have: &[String]) -> bool {
    want.iter().any(|w| have.contains(w))
}

fn under(track: &TrackName, listed: &str) -> bool {
    let t = track.as_str();
    t == listed
        || t.strip_prefix(listed)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn matches(w: &When, p: &Profile, track: Option<&TrackName>) -> bool {
    (w.kind.is_empty() || overlaps(&w.kind, &p.kind))
        && (w.risk.is_empty() || overlaps(&w.risk, &p.risk))
        && (w.novelty.is_empty() || overlaps(&w.novelty, &p.novelty))
        && (w.size.is_empty() || overlaps(&w.size, &p.size))
        && (w.track.is_empty()
            || track.is_some_and(|t| w.track.iter().any(|listed| under(t, listed))))
}

fn describe(t: &Target) -> String {
    let mut s = format!("{} / {}", t.harness, t.model);
    if let Some(e) = &t.effort {
        s.push_str(&format!(" / {e}"));
    }
    s
}

fn tier(d: &Defaults, harness: &str, model: &str) -> Option<usize> {
    if harness != d.tiers.harness {
        return None;
    }
    d.tiers.models.iter().position(|m| m == model)
}

/// Whether a route is below the top tier. A model of another harness, or one
/// the tiers do not list, counts as below.
fn below_top(d: &Defaults, harness: &str, model: &str) -> bool {
    tier(d, harness, model).is_none_or(|i| i + 1 < d.tiers.models.len())
}

fn missing_fields(p: &Profile) -> Vec<&'static str> {
    let mut m = Vec::new();
    if p.kind.is_empty() {
        m.push("kind");
    }
    if p.novelty.is_empty() {
        m.push("novelty");
    }
    m
}

/// Route a step from the tables and the facts alone.
///
/// The six steps of the defaults' header: profile, rule, pin, escalation,
/// review, gate. `sample` is left for the caller, which reads the graph.
pub fn decide(d: &Defaults, project: Option<&ProjectTable>, f: &Facts) -> Route {
    let p = &f.profile;
    let mut reasons = vec![if p.found {
        format!("profile: {}", p.line())
    } else {
        "profile: no ## profile section in the brief or the handoff".to_string()
    }];
    reasons.extend(p.notes.iter().cloned());
    if let Some(u) = &p.unknowns {
        reasons.push(format!("unknowns: {u}"));
    }

    // 2. The first rule that matches, the project's before the defaults'.
    let own = project.map(|t| t.rules.as_slice()).unwrap_or(&[]);
    let (rule, is_default): (&Rule, bool) = own
        .iter()
        .map(|r| (r, false))
        .chain(d.rules.iter().map(|r| (r, true)))
        .find(|(r, _)| {
            r.when
                .as_ref()
                .is_none_or(|w| matches(w, p, f.track.as_ref()))
        })
        .expect("the defaults end in a rule that matches every step");
    let mut rule_id = rule.id.clone();
    let mut target = rule.route.clone();
    let source = if is_default { "default" } else { "project" };
    reasons.push(format!(
        "rule {} ({source}): {}",
        rule.id,
        first_sentence(&rule.because)
    ));
    if rule.id == "fallback" && is_default {
        let m = missing_fields(p);
        if !m.is_empty() {
            reasons.push(format!(
                "no rule matched: the profile lacks {}",
                m.join(" and ")
            ));
        }
    }
    let mut finish = rule.finish.as_ref().map(describe);

    // 3. A pin replaces the route of a default rule, except for some kinds.
    if let Some(pin) = project.and_then(|t| t.pin.as_ref())
        && is_default
        && !overlaps(&pin.except, &p.kind)
    {
        reasons.push(format!(
            "pinned to {} / {} by the project: {} (rule {} would have routed to {})",
            pin.harness,
            pin.model,
            first_sentence(&pin.because),
            rule.id,
            target.model
        ));
        target = Target {
            harness: pin.harness.clone(),
            model: pin.model.clone(),
            effort: pin.effort.clone(),
            flags: None,
        };
        rule_id = "pin".to_string();
    } else if let Some(pin) = project.and_then(|t| t.pin.as_ref())
        && is_default
    {
        reasons.push(format!(
            "the project's pin to {} / {} excepts kind {}, so the default route stands",
            pin.harness,
            pin.model,
            p.kind.join("+")
        ));
    }

    // 4. Escalation, on the track's last step when it ran below the top.
    let mut escalated = false;
    if let Some(last) = &f.last {
        let ran_below = below_top(
            d,
            last.harness.as_deref().unwrap_or(""),
            last.model.as_deref().unwrap_or(""),
        );
        let e = &d.escalate;
        if ran_below {
            let mut why = Vec::new();
            let fails = last.measures.get("exit_failures").copied().unwrap_or(0.0);
            if e.exit_failures > 0 && fails >= f64::from(e.exit_failures) {
                why.push(format!(
                    "the last step ({}) recorded exit_failures {fails} (threshold {})",
                    last.experiment, e.exit_failures
                ));
            }
            if e.question != "off"
                && let Some((id, text)) = f.questions.first()
            {
                why.push(format!(
                    "the last step opened question {id}{}: {}",
                    if e.question == "unanswered" {
                        ", still unanswered"
                    } else {
                        ""
                    },
                    cut(text, 80)
                ));
            }
            if e.outside_scope
                && let Some((commit, file)) = f.strays.first()
            {
                why.push(format!(
                    "commit {commit} touches {file}, outside the brief's ## scope{}",
                    if f.strays.len() > 1 {
                        format!(" (and {} more)", f.strays.len() - 1)
                    } else {
                        String::new()
                    }
                ));
            }
            if !why.is_empty() {
                let at = tier(d, &target.harness, &target.model);
                let top = d.tiers.models.len() - 1;
                let next = at.map_or(top, |i| (i + 1).min(top));
                let model = d.tiers.models[next].clone();
                if at != Some(top) {
                    reasons.push(format!(
                        "escalated from {} to {model}: {}",
                        target.model,
                        why.join("; ")
                    ));
                    target = Target {
                        harness: d.tiers.harness.clone(),
                        model,
                        effort: Some(d.tiers.effort.clone()),
                        flags: None,
                    };
                    escalated = true;
                    finish = None;
                } else {
                    reasons.push(format!(
                        "escalation called for ({}) but the route is at the top tier already",
                        why.join("; ")
                    ));
                }
            }
        }
    }

    // 5. The review: the rule's own, else the table's.
    let (rev, rev_is_rule) = match &rule.review {
        Some(r) => (r, true),
        None => (&d.review, false),
    };
    let below = below_top(d, &target.harness, &target.model);
    let searching = p.kind.iter().any(|k| k == "search");
    let wanted = rev.always
        || (below
            && !searching
            && (overlaps(&rev.when_risk, &p.risk) || overlaps(&rev.when_novelty, &p.novelty)));
    let review = wanted.then(|| format!("{}: {}", describe(&rev.route), rev.what));
    if wanted {
        let because = rev.because.as_deref().map_or_else(
            || {
                if rev_is_rule {
                    "the rule's own review".to_string()
                } else {
                    String::new()
                }
            },
            first_sentence,
        );
        reasons.push(format!(
            "ends in a review by {}: {}{}",
            describe(&rev.route),
            if rev.always {
                "the rule asks for it on every step".to_string()
            } else {
                let mut why = Vec::new();
                for r in p.risk.iter().filter(|r| rev.when_risk.contains(r)) {
                    why.push(format!("risk {r}"));
                }
                for n in p.novelty.iter().filter(|n| rev.when_novelty.contains(n)) {
                    why.push(format!("novelty {n}"));
                }
                format!("{} on a route below the top tier", why.join(", "))
            },
            if because.is_empty() {
                String::new()
            } else {
                format!(" ({because})")
            }
        ));
    }

    // 6. The gate, for every step that commits, on any model.
    let gated = overlaps(&d.gate.kinds, &p.kind);
    if gated {
        reasons.push(format!(
            "the coordinator's gate applies ({} are committing kinds): {}",
            p.kind.join("+"),
            first_sentence(&d.gate.because)
        ));
    }

    Route {
        harness: target.harness,
        model: target.model,
        effort: target.effort,
        flags: target.flags,
        rule: rule_id,
        reasons,
        review,
        sample: None,
        gate: if gated {
            d.gate.checks.clone()
        } else {
            Vec::new()
        },
        escalated,
        finish,
    }
}

fn cut(s: &str, n: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= n {
        flat
    } else {
        format!("{}...", flat.chars().take(n).collect::<String>())
    }
}

fn first_sentence(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.find(". ") {
        Some(i) => flat[..=i].to_string(),
        None => flat,
    }
}

/// Entries of a `## scope` section: paths, one or more to a line.
fn scope_entries(brief: &str) -> Vec<String> {
    let Some(s) = sections(brief)
        .into_iter()
        .find(|s| s.name.as_deref() == Some("scope"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in s.body.lines() {
        let line = line.trim().trim_start_matches(['-', '*', ' ']);
        for tok in line.split(|c: char| c.is_whitespace() || c == ',') {
            let tok = tok
                .trim_matches(|c: char| c == '`' || c == '(' || c == ')' || c == ';' || c == ':')
                .trim_end_matches("**")
                .trim_end_matches('*');
            if tok.contains('/') || tok.contains('.') {
                out.push(tok.trim_start_matches("./").to_string());
            }
        }
    }
    out
}

fn in_scope(file: &str, entries: &[String]) -> bool {
    entries.iter().any(|e| {
        let e = e.trim_end_matches('/');
        file == e || file.strip_prefix(e).is_some_and(|r| r.starts_with('/'))
    })
}

/// Commits of a handoff's `## commits` section, with the repository a line
/// names (an absolute path on the line), at most `max` of them.
fn commits_of(handoff: &str, max: usize) -> Vec<(Option<PathBuf>, String)> {
    let Some(s) = sections(handoff)
        .into_iter()
        .find(|s| s.name.as_deref() == Some("commits"))
    else {
        return Vec::new();
    };
    let mut repo: Option<PathBuf> = None;
    let mut out = Vec::new();
    for line in s.body.lines() {
        for tok in line.split(|c: char| c.is_whitespace() || c == ',' || c == '`' || c == '@') {
            if tok.starts_with('/') {
                repo = Some(PathBuf::from(tok.trim_end_matches([':', ';'])));
            } else if crate::git::valid_commit(tok) && tok.len() >= 7 {
                out.push((repo.clone(), tok.to_string()));
                break;
            }
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

/// Files a commit touches, by `git diff-tree`, with a deadline.
fn files_of(repo: &Path, commit: &str, deadline: Instant) -> Option<Vec<String>> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = crate::git::command(repo)
        .args([
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            "--root",
            commit,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    loop {
        match child.try_wait().ok()? {
            Some(st) if st.success() => break,
            Some(_) => return None,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    let text = reader.join().ok()?;
    Some(text.lines().map(str::to_string).collect())
}

/// The router that reads the rule table: the defaults, and a project's file.
#[derive(Clone, Default)]
pub struct TableRouter {
    dir: Option<PathBuf>,
    repo_of: Option<RepoOf>,
}

impl std::fmt::Debug for TableRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableRouter")
            .field("dir", &self.dir)
            .finish()
    }
}

impl TableRouter {
    /// Project files in `$VYBELOG_ROUTE_DIR`, else `~/.config/vybelog/route`.
    pub fn from_env() -> Self {
        Self {
            dir: table::default_dir(),
            repo_of: None,
        }
    }

    /// Project files in `dir`.
    pub fn with_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            repo_of: None,
        }
    }

    /// How to find a project's repository, for reading a step's commits.
    pub fn with_repos(mut self, repo_of: RepoOf) -> Self {
        self.repo_of = Some(repo_of);
        self
    }

    /// The project's table, if it has a file.
    pub fn project_table(&self, project: Option<&str>) -> Result<Option<ProjectTable>> {
        match (&self.dir, project) {
            (Some(dir), Some(p)) => table::load_project(dir, p).map_err(GraphError::Project),
            _ => Ok(None),
        }
    }

    /// The facts that route a track's next step, and the step's anchor (the
    /// newest handoff, else the brief); `None` when the track was never briefed.
    ///
    /// `escalation` says whether to read what escalation looks at: the last
    /// step, its questions and the files of its commits (`git diff-tree`).
    /// Escalation moves the model of a route and never its rule, so recording
    /// an outcome, which needs only the rule, leaves them out.
    async fn facts(
        &self,
        store: &GraphStore,
        scope: &Scope,
        t: &TrackName,
        d: &Defaults,
        escalation: bool,
    ) -> Result<Option<(Facts, NodeId)>> {
        let Some(notes) = store.track_notes(scope, t).await? else {
            return Ok(None);
        };
        let newest = notes.handoffs.first();
        let profile = [newest, notes.brief.as_ref()]
            .into_iter()
            .flatten()
            .map(|n| profile::parse(&n.text, &d.profile))
            .find(|p| p.found)
            .unwrap_or_default();
        let anchor = newest
            .or(notes.brief.as_ref())
            .or(notes.closed_by.as_ref())
            .map(|n| n.id.clone());
        let Some(anchor) = anchor else {
            return Ok(None);
        };
        let mut f = Facts {
            profile,
            track: Some(t.clone()),
            ..Facts::default()
        };
        if !escalation {
            return Ok(Some((f, anchor)));
        }
        f.last = outcomes::last_step(store, scope, t).await?;
        if let Some(last) = &f.last
            && below_top(
                d,
                last.harness.as_deref().unwrap_or(""),
                last.model.as_deref().unwrap_or(""),
            )
        {
            let e = &d.escalate;
            if e.question != "off" {
                f.questions = outcomes::questions(
                    store,
                    scope,
                    t,
                    e.question == "any",
                    last.previous_at.as_deref(),
                )
                .await?;
            }
            if e.outside_scope
                && let (Some(brief), Some(handoff)) = (&notes.brief, newest)
            {
                let entries = scope_entries(&brief.text);
                let commits = commits_of(&handoff.text, e.max_commits as usize);
                if !entries.is_empty() && !commits.is_empty() {
                    let fallback = scope
                        .project_name()
                        .and_then(|p| self.repo_of.as_ref().and_then(|r| r(p)));
                    let deadline = Instant::now() + Duration::from_secs(3);
                    let found = tokio::task::spawn_blocking(move || {
                        let mut strays = Vec::new();
                        for (repo, commit) in commits {
                            let Some(repo) = repo.or_else(|| fallback.clone()) else {
                                continue;
                            };
                            if let Some(files) = files_of(&repo, &commit, deadline) {
                                for file in files {
                                    if !in_scope(&file, &entries) {
                                        strays.push((commit.clone(), file));
                                    }
                                }
                            }
                        }
                        strays
                    })
                    .await
                    .unwrap_or_default();
                    f.strays = found;
                }
            }
        }
        Ok(Some((f, anchor)))
    }

    /// The route for `t`'s next step, with the outcomes behind its rule;
    /// `None` when the track was never briefed.
    pub async fn route_track(
        &self,
        store: &GraphStore,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<Option<Route>> {
        let d = table::defaults();
        let project = self.project_table(scope.project_name())?;
        let Some((facts, _)) = self.facts(store, scope, t, d, true).await? else {
            return Ok(None);
        };
        let mut route = decide(d, project.as_ref(), &facts);
        match outcomes::rule_record(store, scope, &route.rule).await? {
            Some(r) => {
                route.sample = Some((r.passed, r.n));
                route.reasons.push(format!(
                    "outcomes behind rule {}: {} of {} steps passed first time ({}){}",
                    route.rule,
                    r.passed,
                    r.n,
                    r.claim,
                    if r.n < 5 {
                        "; fewer than 5 runs, so weak"
                    } else {
                        ""
                    }
                ));
            }
            None => route.reasons.push(format!(
                "outcomes behind rule {}: none recorded yet",
                route.rule
            )),
        }
        Ok(Some(route))
    }

    /// Record how `t`'s last step went, against the rule that routes it.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_outcome(
        &self,
        store: &GraphStore,
        scope: &Scope,
        t: &TrackName,
        agent: &str,
        harness: &str,
        model: &str,
        effort: Option<&str>,
        verdict: &str,
        measures: &BTreeMap<String, f64>,
        rule: Option<&str>,
    ) -> std::result::Result<(Recorded, String), String> {
        self.record_outcome_by(
            store, scope, t, agent, harness, model, effort, verdict, measures, rule, None,
        )
        .await
    }

    /// [`TableRouter::record_outcome`] for a caller with a deadline: the wait
    /// for the rule's lock is cut to what is left of it, and a lock not got by
    /// then writes nothing and fails (see `outcomes::RuleLock`).
    #[allow(clippy::too_many_arguments)]
    pub async fn record_outcome_by(
        &self,
        store: &GraphStore,
        scope: &Scope,
        t: &TrackName,
        agent: &str,
        harness: &str,
        model: &str,
        effort: Option<&str>,
        verdict: &str,
        measures: &BTreeMap<String, f64>,
        rule: Option<&str>,
        deadline: Option<Instant>,
    ) -> std::result::Result<(Recorded, String), String> {
        outcomes::check_measures(measures)?;
        let d = table::defaults();
        let project = self
            .project_table(scope.project_name())
            .map_err(|e| e.to_string())?;
        let rule = rule.map(str::trim).filter(|r| !r.is_empty());
        if let Some(r) = rule {
            let known = known_rules(d, project.as_ref());
            if !known.iter().any(|k| k == r) {
                return Err(format!(
                    "rule {r:?} is in no routing table. Known rules: {}. Nothing was written.",
                    known.join(", ")
                ));
            }
        }
        let Some((facts, anchor)) = self
            .facts(store, scope, t, d, false)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Err(format!(
                "no track {t} has been briefed, so there is no step to record. A brief opens it."
            ));
        };
        let route = decide(d, project.as_ref(), &facts);
        let rule_id = rule.map_or(route.rule.clone(), str::to_string);
        let (because, version) = because_of(d, project.as_ref(), &rule_id);
        let recorded = outcomes::record(
            store,
            &Outcome {
                track: t,
                project: scope.project_name(),
                agent,
                harness,
                model,
                effort,
                verdict,
                measures,
                rule: &rule_id,
                because: &because,
                version,
                anchor: &anchor,
                deadline,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok((recorded, rule_id))
    }

    /// Write the first claim of every rule that has none in `scope`: the
    /// defaults' rules, and the project's own. Returns what was written.
    pub async fn seed_claims(
        &self,
        store: &GraphStore,
        project: Option<&str>,
        agent: &str,
    ) -> Result<Vec<(String, Option<NodeId>)>> {
        let d = table::defaults();
        let own = self.project_table(project)?;
        let mut rules: Vec<(String, String, u32)> = d
            .rules
            .iter()
            .map(|r| (r.id.clone(), r.because.clone(), d.version))
            .collect();
        if let Some(t) = &own {
            rules.extend(
                t.rules
                    .iter()
                    .map(|r| (r.id.clone(), r.because.clone(), t.version)),
            );
            if let Some(p) = &t.pin {
                rules.push(("pin".to_string(), p.because.clone(), t.version));
            }
        }
        let mut out = Vec::new();
        for (id, because, version) in rules {
            let claim = outcomes::seed_claim(store, project, &id, &because, version, agent).await?;
            out.push((id, claim));
        }
        Ok(out)
    }
}

/// The ids of the rules a project can route by: its own, the defaults', and
/// `pin` where it has one.
fn known_rules(d: &Defaults, p: Option<&ProjectTable>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Some(t) = p {
        ids.extend(t.rules.iter().map(|r| r.id.clone()));
        if t.pin.is_some() {
            ids.push("pin".to_string());
        }
    }
    for r in &d.rules {
        if !ids.contains(&r.id) {
            ids.push(r.id.clone());
        }
    }
    ids
}

/// The reason a rule gives, and the version of the table it is from.
fn because_of(d: &Defaults, p: Option<&ProjectTable>, id: &str) -> (String, u32) {
    if id == "pin"
        && let Some(t) = p
        && let Some(pin) = &t.pin
    {
        return (pin.because.clone(), t.version);
    }
    if let Some(t) = p
        && let Some(r) = t.rules.iter().find(|r| r.id == id)
    {
        return (r.because.clone(), t.version);
    }
    match d.rules.iter().find(|r| r.id == id) {
        Some(r) => (r.because.clone(), d.version),
        None => ("not in the routing table.".to_string(), d.version),
    }
}

#[async_trait::async_trait]
impl Router for TableRouter {
    async fn route(
        &self,
        store: &GraphStore,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<Option<Route>> {
        self.route_track(store, scope, t).await
    }

    fn table(&self) -> Option<&TableRouter> {
        Some(self)
    }
}

/// What a search of the open tracks for one spawn found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpawnSearch {
    /// The one open track that names the spawn.
    pub track: Option<TrackName>,
    /// Two or more open tracks name it, so none is chosen.
    pub ambiguous: bool,
    /// The read hit its bound (1,000 open tracks, or the 1,000 newest briefs
    /// of them, or the 1,000 newest handoffs of them): some open track was
    /// not looked at, so no choice among them can be trusted.
    pub cut: bool,
}

/// The spawn each open track of `scope` names: the one open track whose
/// newest handoff with a `## profile`, else its brief, has a `spawn:` line
/// for which `is_it` holds. Two queries read every open track's notes and
/// the choice is made in memory.
pub async fn find_spawn(
    store: &GraphStore,
    scope: &Scope,
    is_it: impl Fn(&str) -> bool,
) -> Result<SpawnSearch> {
    let vocab = &table::defaults().profile;
    let (tracks, cut) = store.open_track_notes(scope).await?;
    let mut found: Option<TrackName> = None;
    for (t, notes) in tracks {
        // Read in the order `route` reads a profile: the newest handoff that
        // has a `## profile`, else the brief's.
        let profile = [notes.handoffs.first(), notes.brief.as_ref()]
            .into_iter()
            .flatten()
            .map(|n| profile::parse(&n.text, vocab))
            .find(|p| p.found);
        if profile
            .and_then(|p| p.spawn)
            .is_some_and(|spawn| is_it(&spawn))
        {
            if found.is_some() {
                return Ok(SpawnSearch {
                    track: None,
                    ambiguous: true,
                    cut,
                });
            }
            found = Some(t);
        }
    }
    Ok(SpawnSearch {
        track: found,
        ambiguous: false,
        cut,
    })
}

/// The track a search found, or an error when it was cut: a choice among a
/// partial list of open tracks could be the wrong one, so a caller binds
/// nothing and the hook records nothing.
fn uncut(found: SpawnSearch) -> Result<Option<TrackName>> {
    if found.cut {
        return Err(GraphError::Project(
            "too many open tracks to read them all, so no spawn is chosen from a partial list"
                .to_string(),
        ));
    }
    Ok(found.track)
}

/// A description as two of them are compared: trimmed, runs of whitespace
/// as one space, case ignored. Nothing is cut and no punctuation is dropped.
fn same_description(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The step a subagent's stop records, or `None`, for a caller that has only
/// the subagent's role: its description folded as an agent's name is (case and
/// punctuation, cut at 60 characters), which is all of it a name carries.
///
/// Of the open tracks of `scope`, the one whose `spawn:` line, in the newest
/// handoff's `## profile` or else the brief's, folds to `role`. A track that
/// names no spawn, a spawn no track names, and a spawn two open tracks name
/// all give `None`; a list of open tracks that was cut (more than the read bound)
/// is an error, not a choice. Two descriptions alike in their first 60 folded characters
/// are one role here; the hook has the whole description and uses
/// [`track_of_description`].
pub async fn track_of_spawn(
    store: &GraphStore,
    scope: &Scope,
    role: &str,
) -> Result<Option<TrackName>> {
    if role.is_empty() {
        return Ok(None);
    }
    uncut(find_spawn(store, scope, |spawn| crate::hook::slug(spawn) == role).await?)
}

/// [`track_of_spawn`] for a caller that has the whole description (the hook
/// reads it from the subagent's metadata): the `spawn:` line must be the same
/// description, trimmed, with runs of whitespace as one space, case ignored.
/// There is no length cut, so a spawn should be distinctive: a generic
/// `spawn: review` takes any subagent described exactly "review".
pub async fn track_of_description(
    store: &GraphStore,
    scope: &Scope,
    description: &str,
) -> Result<Option<TrackName>> {
    let want = same_description(description);
    if want.is_empty() {
        return Ok(None);
    }
    uncut(find_spawn(store, scope, |spawn| same_description(spawn) == want).await?)
}

/// `SubagentStop`: read the subagent's transcript and record the step.
///
/// Given up after two seconds, and silent on any failure: the hook must never
/// block a session. The project is the one registered for the directory the
/// subagent ran in, or for the main checkout of the git worktree it ran in;
/// with none, nothing is read or written. The step is the open track of that
/// project whose brief names this subagent as its spawn
/// ([`track_of_description`], on the whole description in the subagent's
/// metadata); a subagent no brief names is not recorded. The outcome has the model,
/// steps, final context and wall time, and no effort, so a coordinator's
/// `remember(kind="outcome")` that also omits `effort` adds its exit failures
/// and review rounds to the same Experiment. It is written in one
/// transaction, so a hook that is cut off leaves nothing half-written.
///
/// With the graph down the write fails at once (a refused connection is not
/// waited out), and it reads no escalation facts, so nothing spawns `git`.
pub fn on_subagent_stop(input: &Value) {
    let registry = crate::project::Registry::default_path().map(crate::project::Registry::new);
    let url = std::env::var("VYBELOG_DOLT_URL")
        .unwrap_or_else(|_| "mysql://root@127.0.0.1:3399/vybelog".to_string());
    if let Some(registry) = registry {
        stop_recording(input, &registry, &url);
    }
}

/// Whether something accepts a connection at the address `url` names, within
/// `within`. A refused connection answers at once.
fn reachable(url: &str, within: Duration) -> bool {
    use sqlx::mysql::MySqlConnectOptions;
    use std::net::ToSocketAddrs;
    use std::str::FromStr;
    let Ok(o) = MySqlConnectOptions::from_str(url) else {
        return false;
    };
    let Ok(addrs) = (o.get_host(), o.get_port()).to_socket_addrs() else {
        return false;
    };
    addrs
        .into_iter()
        .any(|a| std::net::TcpStream::connect_timeout(&a, within).is_ok())
}

/// A finished step, as a harness reports it: what [`stop_recording`] writes.
struct Ended {
    summary: transcript::Summary,
    agent: String,
    description: String,
    project: String,
    harness: &'static str,
    method: &'static str,
}

/// A Claude Code subagent's step, read from its transcript and metadata.
fn claude_code_step(
    input: &Value,
    registry: &crate::project::Registry,
    deadline: Instant,
) -> Option<Ended> {
    let path = transcript::agent_transcript(input)?;
    let summary = transcript::summarize(&path, deadline)?;
    let role = crate::hook::role(input)?;
    let agent = crate::hook::agent_name(input, Some(&role))?;
    let description = crate::hook::description(input)?;
    let project = input
        .get("cwd")
        .and_then(Value::as_str)
        .and_then(|c| crate::project::project_at(registry, Path::new(c)))?;
    Some(Ended {
        summary,
        agent,
        description,
        project,
        harness: "claude-code",
        method: "recorded by the SubagentStop hook from the subagent's transcript",
    })
}

/// An opencode child session's step (docs/08 §3.4). opencode keeps no
/// transcript on disk; its plugin sends the step's summary, the description the
/// session was spawned with, and the project it registered for the location.
/// The writer is `<role>@<session id>`, the role the description's slug, as the
/// plugin named its writes. Without a summary nothing is recorded: there is
/// nothing to read.
fn opencode_step(input: &Value, registry: &crate::project::Registry) -> Option<Ended> {
    let text = |k: &str| {
        input
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let session = text("agent_id")?;
    let description = text("description")?.to_owned();
    let s = input.get("summary")?;
    let summary = transcript::Summary {
        model: s.get("model").and_then(Value::as_str)?.to_owned(),
        steps: u32::try_from(s.get("steps").and_then(Value::as_u64)?).ok()?,
        context_tokens: s.get("context_tokens").and_then(Value::as_u64).unwrap_or(0),
        wall_min: s.get("wall_min").and_then(Value::as_f64).unwrap_or(0.0),
    };
    let project = match text("project") {
        Some(p) => crate::project::project_name(p).ok()?.to_string(),
        None => text("cwd").and_then(|c| crate::project::project_at(registry, Path::new(c)))?,
    };
    Some(Ended {
        summary,
        agent: format!("{}@{session}", crate::hook::slug(&description)),
        description,
        project,
        harness: "opencode",
        method: "recorded by the opencode plugin at the end of the child session",
    })
}

/// [`on_subagent_stop`] with the project registry and the graph's URL given.
pub fn stop_recording(input: &Value, registry: &crate::project::Registry, url: &str) {
    let started = Instant::now();
    let deadline = started + transcript::READ_FOR;
    let ended = match input.get("harness").and_then(Value::as_str) {
        Some("opencode") => opencode_step(input, registry),
        _ => claude_code_step(input, registry, deadline),
    };
    let Some(Ended {
        summary,
        agent,
        description,
        project,
        harness,
        method,
    }) = ended
    else {
        return;
    };
    // The graph down is known at once: a refused connection fails here, not
    // after the deadline, and an address that answers nothing after 300 ms.
    if !reachable(url, Duration::from_millis(300)) {
        return;
    }
    let url = url.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let done = rt.block_on(async move {
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(500));
            let store = GraphStore::connect_waiting(&url, "vybelog hook subagent-stop", wait)
                .await
                .ok()?;
            let scope = Scope::project(project);
            let track = track_of_description(&store, &scope, &description)
                .await
                .ok()??;
            let measures: BTreeMap<String, f64> = [
                ("steps".to_string(), f64::from(summary.steps)),
                ("context_tokens".to_string(), summary.context_tokens as f64),
                ("wall_min".to_string(), summary.wall_min),
            ]
            .into();
            TableRouter::from_env()
                .record_outcome_by(
                    &store,
                    &scope,
                    &track,
                    &agent,
                    harness,
                    &transcript::tier_of(&summary.model),
                    None,
                    method,
                    &measures,
                    None,
                    Some(deadline),
                )
                .await
                .ok()
        });
        let _ = tx.send(done.is_some());
    });
    let left = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(500));
    let _ = rx.recv_timeout(left);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::table::{defaults, parse_project};

    fn facts(text: &str) -> Facts {
        Facts {
            profile: profile::parse(text, &defaults().profile),
            track: Some(TrackName::parse("wave/part-a").expect("track")),
            ..Facts::default()
        }
    }

    fn route_of(kind: &str, extra: &str) -> Route {
        decide(
            defaults(),
            None,
            &facts(&format!("## profile\nkind: {kind}\n{extra}")),
        )
    }

    #[test]
    fn every_step_kind_routes_with_its_reasons() {
        let cases = [
            ("search", "novelty: settled", "haiku", "search"),
            ("survey", "novelty: settled", "opus", "design"),
            ("design", "novelty: settled", "opus", "design"),
            ("build", "novelty: open", "opus", "open"),
            (
                "verify",
                "risk: security\nnovelty: settled",
                "opus",
                "verify-risky",
            ),
            (
                "verify",
                "risk: shared-main\nnovelty: settled",
                "sonnet",
                "build-settled",
            ),
            ("mechanical", "size: large", "sonnet", "mechanical-large"),
            ("mechanical", "size: small", "haiku", "mechanical"),
            ("build", "novelty: settled", "sonnet", "build-settled"),
            ("docs", "novelty: settled", "sonnet", "build-settled"),
            ("build", "", "sonnet", "fallback"),
        ];
        for (kind, extra, model, rule) in cases {
            let r = route_of(kind, extra);
            assert_eq!(
                (r.model.as_str(), r.rule.as_str()),
                (model, rule),
                "{kind} {extra}"
            );
            assert!(r.reasons.len() >= 2, "{kind}: {:?}", r.reasons);
            assert!(
                r.reasons.iter().any(|l| l.starts_with("rule ")),
                "{:?}",
                r.reasons
            );
        }
    }

    #[test]
    fn a_fallback_names_what_the_profile_lacks() {
        let r = decide(defaults(), None, &facts("no profile here"));
        assert_eq!(r.rule, "fallback");
        assert!(
            r.reasons
                .iter()
                .any(|l| l.contains("lacks kind and novelty")),
            "{:?}",
            r.reasons
        );
    }

    #[test]
    fn review_and_gate_follow_the_route() {
        let r = route_of("build", "risk: money\nnovelty: settled");
        assert!(r.review.as_deref().is_some_and(|v| v.contains("opus")));
        assert!(!r.gate.is_empty());
        let r = route_of("build", "novelty: new-pattern");
        assert!(r.review.is_some());
        let r = route_of("build", "novelty: settled");
        assert!(r.review.is_none());
        let r = route_of("search", "risk: money\nnovelty: settled");
        assert!(r.review.is_none() && r.gate.is_empty());
        let r = route_of("design", "risk: money\nnovelty: settled");
        assert!(r.review.is_none(), "an Opus step needs no review");
    }

    fn last(model: &str, fails: f64) -> LastStep {
        LastStep {
            experiment: NodeId::parse(&format!("exp-{}", "a".repeat(12))).expect("id"),
            harness: Some("claude-code".into()),
            model: Some(model.into()),
            measures: [("exit_failures".to_string(), fails)].into(),
            previous_at: None,
        }
    }

    #[test]
    fn escalation_fires_on_the_second_exit_failure_only() {
        let mut f = facts("## profile\nkind: build\nnovelty: settled");
        f.last = Some(last("sonnet", 1.0));
        let r = decide(defaults(), None, &f);
        assert_eq!((r.model.as_str(), r.escalated), ("sonnet", false));

        f.last = Some(last("sonnet", 2.0));
        let r = decide(defaults(), None, &f);
        assert_eq!((r.model.as_str(), r.escalated), ("opus", true));
        assert!(
            r.reasons
                .iter()
                .any(|l| l.contains("exit_failures 2") && l.contains("exp-")),
            "{:?}",
            r.reasons
        );

        f.last = Some(last("opus", 3.0));
        let r = decide(defaults(), None, &f);
        assert!(!r.escalated, "the top tier does not escalate");

        let mut f = facts("## profile\nkind: mechanical\nsize: small");
        f.last = Some(last("haiku", 2.0));
        assert_eq!(decide(defaults(), None, &f).model, "sonnet");
    }

    #[test]
    fn a_question_or_a_stray_commit_escalates_too() {
        let mut f = facts("## profile\nkind: build\nnovelty: settled");
        f.last = Some(last("sonnet", 0.0));
        f.questions = vec![(
            NodeId::parse(&format!("qst-{}", "b".repeat(12))).expect("id"),
            "which store?".into(),
        )];
        let r = decide(defaults(), None, &f);
        assert!(r.escalated && r.reasons.iter().any(|l| l.contains("qst-")));
        f.questions.clear();
        f.strays = vec![("abc1234".into(), "other/file.rs".into())];
        let r = decide(defaults(), None, &f);
        assert!(r.escalated && r.reasons.iter().any(|l| l.contains("other/file.rs")));
    }

    #[test]
    fn a_pinned_project_routes_to_its_pin_except_its_kinds() {
        let pin = parse_project(
            "version = 1\n[pin]\nharness=\"claude-code\"\nmodel=\"opus\"\neffort=\"high\"\n\
             except=[\"search\",\"mechanical\"]\nbecause=\"dec-pin\"\n",
        )
        .expect("project");
        for kind in ["build", "docs", "verify", "design"] {
            let r = decide(
                defaults(),
                Some(&pin),
                &facts(&format!("## profile\nkind: {kind}\nnovelty: settled")),
            );
            assert_eq!(
                (r.model.as_str(), r.rule.as_str()),
                ("opus", "pin"),
                "{kind}"
            );
        }
        let r = decide(
            defaults(),
            Some(&pin),
            &facts("## profile\nkind: search\nnovelty: settled"),
        );
        assert_eq!((r.model.as_str(), r.rule.as_str()), ("haiku", "search"));
    }

    #[test]
    fn a_project_rule_comes_first_and_is_not_pinned() {
        let t = parse_project(
            "version = 1\n[pin]\nharness=\"claude-code\"\nmodel=\"opus\"\nbecause=\"b\"\n\
             [[rule]]\nid=\"wave5\"\nwhen={ track=[\"wave\"], kind=[\"build\"] }\n\
             route={ harness=\"agy\", model=\"m2\", flags=\"--model m2\" }\nbecause=\"trial.\"\n\
             review={ always=true, route={ harness=\"claude-code\", model=\"opus\" }, what=\"tests\" }\n",
        )
        .expect("project");
        let r = decide(
            defaults(),
            Some(&t),
            &facts("## profile\nkind: build\nnovelty: settled"),
        );
        assert_eq!((r.harness.as_str(), r.rule.as_str()), ("agy", "wave5"));
        assert_eq!(r.flags.as_deref(), Some("--model m2"));
        assert!(r.review.is_some());
    }

    #[test]
    fn scope_and_commit_sections_are_read() {
        let entries = scope_entries("## scope\n- `crates/a/src/x.rs`\n- crates/b/ (all of it)\n");
        assert!(in_scope("crates/a/src/x.rs", &entries));
        assert!(in_scope("crates/b/src/y.rs", &entries));
        assert!(!in_scope("crates/c/z.rs", &entries));
        let c = commits_of("## commits\n/tmp/repo 3b1f6df fixed it\n- abcdef0\n", 10);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].0.as_deref(), Some(Path::new("/tmp/repo")));
        assert_eq!(c[1].1, "abcdef0");
    }
}
