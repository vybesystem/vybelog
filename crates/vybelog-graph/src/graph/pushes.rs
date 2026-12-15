//! Ready-to-push entries (docs/06 §7).
//!
//! An entry is a claim whose Run is marked `push`, under a configuration with
//! `repo`, `branch`, `commit` and optionally `after`. Whether it is pushed is
//! never stored: it is read from git (`git.rs`) when asked.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sqlx::Row;
use vybelog_core::id::NodeId;
use vybelog_core::track::TrackName;

use super::git;
use crate::budget::{Bounded, Budget};
use crate::error::Result;
use crate::queries::Scope;
use crate::store::GraphStore;

/// Most entries listed in one read.
pub const MAX_LISTED: usize = 20;
/// Most standing entries looked at in one read.
const MAX_EXAMINED: usize = 200;
/// Git time for one entry, and for the whole read.
const PER_ENTRY: Duration = Duration::from_secs(2);
const IN_ALL: Duration = Duration::from_secs(5);

/// Where an entry's commit is, read from git when asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushState {
    /// Not yet on its upstream.
    Pending,
    /// On its upstream.
    Pushed,
    /// The branch has moved on, `beyond` commits past the entry's commit.
    Moved {
        /// How many commits past.
        beyond: u32,
    },
    /// Git could not say, and why.
    Unknown(String),
}

/// One ready-to-push entry.
#[derive(Debug, Clone)]
pub struct PushRow {
    /// The entry's node.
    pub id: NodeId,
    /// The repository's path.
    pub repo: PathBuf,
    /// The branch.
    pub branch: String,
    /// The commit.
    pub commit: String,
    /// What ran and passed.
    pub checks: String,
    /// Repositories (or entry ids) to push first.
    pub after: Vec<String>,
    /// Where it stands now.
    pub state: PushState,
    /// Who wrote the entry.
    pub writer: String,
    /// The track it belongs to.
    pub track: Option<String>,
    /// The `after` names that still have a pending entry.
    pub waits: Vec<String>,
    /// Whether the entry is part of, or waits on, a cycle in `after`.
    pub cycle: bool,
}

impl PushRow {
    /// The one line this entry is listed as.
    pub fn line(&self) -> String {
        let short: String = self.commit.chars().take(7).collect();
        let mut s = format!(
            "{}  {} {} @{short}  by {}",
            self.id,
            self.repo.display(),
            self.branch,
            self.writer
        );
        if let Some(t) = &self.track {
            s.push_str(&format!(" on {t}"));
        }
        if self.checks.is_empty() {
            s.push_str("  checks: none recorded");
        } else {
            let mut c: String = self.checks.chars().take(240).collect();
            if c.len() < self.checks.len() {
                c.push_str("...");
            }
            s.push_str(&format!("  checks: {c}"));
        }
        if !self.after.is_empty() {
            let parts: Vec<String> = self
                .after
                .iter()
                .map(|a| {
                    let st = if self.waits.contains(a) {
                        "pending"
                    } else {
                        "clear"
                    };
                    format!("{a} ({st})")
                })
                .collect();
            s.push_str(&format!("  after: {}", parts.join(", ")));
        }
        match &self.state {
            PushState::Moved { beyond } => {
                s.push_str(&format!(
                    "  MOVED: {} has {beyond} newer commit(s) past it",
                    self.branch
                ));
            }
            PushState::Unknown(why) => s.push_str(&format!("  UNKNOWN: {why}")),
            PushState::Pending | PushState::Pushed => {}
        }
        if self.cycle {
            s.push_str("  CYCLE in `after`: not ordered");
        }
        s
    }
}

/// What a `pushes` read found.
#[derive(Debug, Clone)]
pub struct PushReport {
    /// Entries not yet on their upstream, safe order, bounded.
    pub pending: Bounded<PushRow>,
    /// Standing entries already on their upstream, left out.
    pub pushed: usize,
}

struct Entry {
    row: PushRow,
    written: String,
}

impl GraphStore {
    /// Entries not yet on their upstream, in a safe order.
    pub async fn pending_pushes(
        &self,
        scope: &Scope,
        track: Option<&TrackName>,
        b: Budget,
    ) -> Result<Bounded<PushRow>> {
        Ok(self.push_report(scope, track, b).await?.pending)
    }

    /// [`GraphStore::pending_pushes`], with the count of those already pushed.
    pub async fn push_report(
        &self,
        scope: &Scope,
        track: Option<&TrackName>,
        b: Budget,
    ) -> Result<PushReport> {
        let mut sql = String::from(
            "SELECT ce.id, ce.method, r.track, r.started, a.name AS writer, \
                    kr.v AS repo, kb.v AS branch, kc.v AS commit_id, ka.v AS after_v \
               FROM claim_effective ce \
               JOIN `edge` pb ON pb.src_id = ce.id AND pb.etype = 'produced-by' \
               JOIN `run` r ON r.id = pb.dst_id AND r.`mark` = 'push' \
               LEFT JOIN `edge` ra ON ra.src_id = r.id AND ra.etype = 'ran-as' \
               LEFT JOIN `agent` a ON a.id = ra.dst_id \
               LEFT JOIN config_kv kr ON kr.config_id = ce.config_id AND kr.`k` = 'repo' \
               LEFT JOIN config_kv kb ON kb.config_id = ce.config_id AND kb.`k` = 'branch' \
               LEFT JOIN config_kv kc ON kc.config_id = ce.config_id AND kc.`k` = 'commit' \
               LEFT JOIN config_kv ka ON ka.config_id = ce.config_id AND ka.`k` = 'after' \
              WHERE ce.effective_status = 'active'",
        );
        sql.push_str(&scope.clause("ce.id"));
        if track.is_some() {
            sql.push_str(" AND r.track = ?");
        }
        sql.push_str(&format!(
            " ORDER BY r.started, ce.id LIMIT {}",
            MAX_EXAMINED + 1
        ));
        let mut q = sqlx::query(&sql);
        if let Some(p) = scope.project_name() {
            q = q.bind(p.to_owned());
        }
        if let Some(t) = track {
            q = q.bind(t.as_str().to_owned());
        }
        let rows = q.fetch_all(self.pool()).await?;
        let mut more = rows.len() > MAX_EXAMINED;

        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        let mut malformed = Vec::new();
        for r in rows.iter().take(MAX_EXAMINED) {
            let id: String = r.get("id");
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(node) = NodeId::parse(&id) else {
                continue;
            };
            let opt = |c: &str| r.try_get::<Option<String>, _>(c).ok().flatten();
            let after = opt("after_v")
                .map(|a| {
                    a.split([',', ' ', '\n'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let row = PushRow {
                id: node,
                repo: PathBuf::from(opt("repo").unwrap_or_default()),
                branch: opt("branch").unwrap_or_default(),
                commit: opt("commit_id").unwrap_or_default(),
                checks: opt("method").unwrap_or_default(),
                after,
                state: PushState::Pending,
                writer: opt("writer").unwrap_or_else(|| "unknown".to_owned()),
                track: opt("track"),
                waits: Vec::new(),
                cycle: false,
            };
            if row.repo.as_os_str().is_empty() || row.branch.is_empty() || row.commit.is_empty() {
                malformed.push(row);
                continue;
            }
            entries.push(Entry {
                written: r.try_get::<String, _>("started").unwrap_or_default(),
                row,
            });
        }

        // Git, off the async threads: each entry gets two seconds, the read five.
        let probes: Vec<(PathBuf, String, String)> = entries
            .iter()
            .map(|e| {
                (
                    e.row.repo.clone(),
                    e.row.branch.clone(),
                    e.row.commit.clone(),
                )
            })
            .collect();
        let states = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let all = start + IN_ALL;
            probes
                .iter()
                .map(|(repo, branch, commit)| {
                    let now = Instant::now();
                    if now >= all {
                        return PushState::Unknown(
                            "git read time for this call (5 s) was spent before this entry".into(),
                        );
                    }
                    git::state(repo, branch, commit, all.min(now + PER_ENTRY))
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();

        let mut pushed = 0usize;
        let mut pending: Vec<Entry> = Vec::new();
        for (mut e, st) in entries.into_iter().zip(states) {
            if st == PushState::Pushed {
                pushed += 1;
                continue;
            }
            e.row.state = st;
            pending.push(e);
        }
        for mut row in malformed {
            row.state = PushState::Unknown("the entry lacks repo, branch or commit".to_owned());
            pending.push(Entry {
                written: String::new(),
                row,
            });
        }
        let ordered = order(pending);
        let limit = MAX_LISTED;
        if ordered.len() > MAX_EXAMINED {
            more = true;
        }
        let mut list = Bounded::fit(
            ordered,
            b,
            limit,
            |r: &PushRow| r.line().len() + 1,
            |r: &PushRow| r.id.to_string(),
        );
        list.more_available |= more;
        Ok(PushReport {
            pending: list,
            pushed,
        })
    }
}

/// Does `token` (a repository path, a repository's directory name, or an entry
/// id) name this entry?
fn names(token: &str, e: &PushRow) -> bool {
    if token == e.id.as_str() {
        return true;
    }
    let t = token.trim_end_matches('/');
    let repo = e.repo.to_string_lossy();
    t == repo.trim_end_matches('/')
        || (!t.contains('/') && Path::new(&*repo).file_name().is_some_and(|n| n == t))
}

/// Topological by `after`, then oldest first; whatever sits on a cycle comes
/// last, flagged, in age order.
fn order(entries: Vec<Entry>) -> Vec<PushRow> {
    let n = entries.len();
    // deps[i]: the entries i must wait for.
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut waits: Vec<Vec<String>> = vec![Vec::new(); n];
    for i in 0..n {
        for tok in &entries[i].row.after {
            let mut hit = false;
            for (j, other) in entries.iter().enumerate() {
                if j != i && names(tok, &other.row) {
                    hit = true;
                    if !deps[i].contains(&j) {
                        deps[i].push(j);
                    }
                }
            }
            if hit {
                waits[i].push(tok.clone());
            }
        }
    }
    let mut by_age: Vec<usize> = (0..n).collect();
    by_age.sort_by(|&a, &b| {
        (&entries[a].written, entries[a].row.id.as_str())
            .cmp(&(&entries[b].written, entries[b].row.id.as_str()))
    });
    let mut done = vec![false; n];
    let mut out_idx = Vec::with_capacity(n);
    loop {
        let next = by_age
            .iter()
            .copied()
            .find(|&i| !done[i] && deps[i].iter().all(|&d| done[d]));
        match next {
            Some(i) => {
                done[i] = true;
                out_idx.push(i);
            }
            None => break,
        }
    }
    let stuck: Vec<usize> = by_age.iter().copied().filter(|&i| !done[i]).collect();
    let mut cyc = vec![false; n];
    for &i in &stuck {
        cyc[i] = true;
    }
    out_idx.extend(stuck);
    let mut rows: Vec<Option<Entry>> = entries.into_iter().map(Some).collect();
    out_idx
        .into_iter()
        .map(|i| {
            let mut row = rows[i].take().expect("each once").row;
            row.waits = std::mem::take(&mut waits[i]);
            row.cycle = cyc[i];
            row
        })
        .collect()
}

/// Characters the withheld ids of a `pushes` reply may take.
const WITHHELD_IDS_ROOM: usize = 400;

/// The reply of `recall(query="pushes")` and `vybelog pushes`.
pub fn render(report: &PushReport, track: Option<&TrackName>) -> String {
    let p = &report.pending;
    let scope = track.map_or(String::new(), |t| format!(" on track {t}"));
    let mut out = String::new();
    if p.items.is_empty() && p.elided_ids.is_empty() {
        out.push_str(&format!("nothing is waiting to be pushed{scope}"));
    } else {
        out.push_str(&format!(
            "{} ready to push{scope}, safe order (first is first to push):",
            p.items.len() + p.elided_ids.len()
        ));
    }
    if report.pushed > 0 {
        out.push_str(&format!(
            " ({} already on their upstream, left out)",
            report.pushed
        ));
    }
    out.push('\n');
    for r in &p.items {
        out.push_str(&r.line());
        out.push('\n');
    }
    if !p.elided_ids.is_empty() {
        // Named up to a line's worth, then counted: a long backlog's ids are
        // not the reply.
        out.push_str(&format!(
            "withheld, {} not shown (recall(query=\"node\", node_id=...)); {}\n",
            p.elided_ids.len(),
            p.withheld_line(WITHHELD_IDS_ROOM).unwrap_or_default()
        ));
    }
    if p.more_available {
        out.push_str(
            "more standing entries exist than one read examines; retract the stale ones\n",
        );
    }
    if p.items.iter().any(|r| r.cycle) {
        out.push_str("a cycle in `after` is reported, not resolved: decide which goes first\n");
    }
    out.push_str(
        "state is read from git here; remote-tracking refs are as fresh as the last fetch or push \
         from this machine. vybelog never pushes\n",
    );
    out
}

/// A name for tests and callers: the repository's directory name.
pub fn repo_name(repo: &Path) -> String {
    repo.file_name().map_or_else(
        || repo.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
