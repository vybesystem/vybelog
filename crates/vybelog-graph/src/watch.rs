//! What was written since a point, and whether a question has been answered.
//!
//! Together these make the graph usable as the channel between a coordinator
//! and an agent of any harness, without making it a message queue. Nothing
//! here is stored: both are reads of the append-only graph. A question and its
//! answer are knowledge and are written as nodes; what was missing was a way
//! to learn of them while they were being written. On 2026-10-18 a coordinator
//! learned of an agent's notes by polling Dolt's tables every 30 s, bypassing
//! the bounds and the project scoping of every read here.
//!
//! ## The cursor is a Dolt commit
//!
//! Every write is its own Dolt commit (see [`GraphStore::connect`]), and a node
//! is written once its `produced-by` edge is. So "written since C" is exactly
//! the `produced-by` rows added between commit C and the head, which Dolt
//! computes by diffing two commits — cheaply, in time proportional to what
//! changed. A clock would do worse: a write stamps its run's start before it
//! commits, so a reader cursoring on start times skips a write that was still
//! in flight when a later one landed.
//!
//! When a window holds more than one reply can carry, the cursor pins the
//! window and counts what was delivered (`<from>..<to>+<n>`), so the next call
//! reads the same window from where this one stopped, and only then moves on.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::Row;
use vybelog_core::id::NodeId;
use vybelog_core::node::NodeType;

use crate::budget::Budget;
use crate::error::{GraphError, Result};
use crate::queries::{Scope, agent_matches};
use crate::store::GraphStore;

/// Characters of a node's text one watched line carries.
pub const LINE_TEXT: usize = 200;

/// Where a watch resumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cursor {
    /// Everything up to and including this commit has been delivered.
    At(String),
    /// The writes between two commits, of which the first `delivered` (in
    /// the order a watch returns them, under the same filters) have been.
    Within {
        /// The commit the window starts after.
        from: String,
        /// The commit it ends at.
        to: String,
        /// How many of its writes were already returned.
        delivered: usize,
    },
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cursor::At(c) => f.write_str(c),
            Cursor::Within {
                from,
                to,
                delivered,
            } => write!(f, "{from}..{to}+{delivered}"),
        }
    }
}

impl FromStr for Cursor {
    type Err = GraphError;

    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        let bad = || {
            GraphError::Watch(format!(
                "{s:?} is not a watch cursor: pass back exactly the cursor a watch returned, or an \
                 RFC 3339 time such as 2026-10-18T05:00:00Z"
            ))
        };
        let Some((from, rest)) = s.split_once("..") else {
            return commit_hash(s)
                .map(|c| Cursor::At(c.to_string()))
                .ok_or_else(bad);
        };
        let (to, delivered) = rest.split_once('+').ok_or_else(bad)?;
        Ok(Cursor::Within {
            from: commit_hash(from).ok_or_else(bad)?.to_string(),
            to: commit_hash(to).ok_or_else(bad)?.to_string(),
            delivered: delivered.parse().map_err(|_| bad())?,
        })
    }
}

/// `s`, if it is a Dolt commit hash: 32 characters of base-32 `0-9a-v`.
///
/// Checked strictly because it is interpolated into `dolt_diff(...)`, whose
/// arguments must be literals.
fn commit_hash(s: &str) -> Option<&str> {
    let ok = s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b));
    ok.then_some(s)
}

/// Which writes a watch reports.
#[derive(Debug, Clone, Default)]
pub struct WatchFilter {
    /// Only nodes written by this agent, matched as `by_agent` matches.
    pub agent: Option<String>,
    /// Only nodes of this kind: `claim`, `caveat`, `decision`, `question` or
    /// `artifact`.
    pub kind: Option<String>,
    /// Only nodes written under this track (the `track` of the Run that wrote
    /// them, docs/06 §2.1).
    pub track: Option<String>,
}

/// One node as a watch reports it: a single bounded line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Watched {
    /// Node id.
    pub id: String,
    /// `claim`, `caveat`, `decision`, `question`, `artifact`, or the node
    /// type in lower case.
    pub kind: String,
    /// The agent whose run wrote it, if the run names one.
    pub writer: Option<String>,
    /// The project the writing run was tagged with.
    pub project: Option<String>,
    /// When the writing run started (RFC 3339).
    pub written: String,
    /// The first [`LINE_TEXT`] characters of its text, on one line.
    pub text: String,
}

impl Watched {
    /// `<id> <kind> by <writer> (<project>) <time>: <text>` on one line.
    pub fn summary(&self) -> String {
        let mut s = format!("{} {}", self.id, self.kind);
        if let Some(writer) = &self.writer {
            s.push_str(&format!(" by {writer}"));
        }
        if let Some(project) = &self.project {
            s.push_str(&format!(" ({project})"));
        }
        // To the second: the fraction is noise on a line meant to be read.
        let at = self.written.get(..19).unwrap_or(&self.written);
        s.push_str(&format!(" {at}: {}", self.text));
        s
    }
}

/// What a watch returns.
#[derive(Debug, Clone)]
pub struct WatchPage {
    /// The writes, oldest first.
    pub items: Vec<Watched>,
    /// Where to resume.
    pub cursor: Cursor,
    /// Whether the window holds more than was returned; the cursor resumes it.
    pub more: bool,
}

/// What a follower needs beside a watched node (docs/08 §4.6): the track and
/// the part its writing run played in it, and the edges it asserted that change
/// how another node is read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatchedContext {
    /// The track its writing run belongs to.
    pub track: Option<String>,
    /// `brief`, `handoff`, `close`, `directive`, `push` or `outcome`.
    pub mark: Option<String>,
    /// `(etype, destination)` of its `answers`, `supersedes`, `retracts` and
    /// `contradicts` edges that stand (none voided).
    pub edges: Vec<(String, String)>,
}

/// The edge types a follower reacts to.
const LIFECYCLE: &str = "('answers', 'supersedes', 'retracts', 'contradicts')";

impl GraphStore {
    /// [`WatchedContext`] for each of `ids` that has any; at most 500 ids.
    pub async fn watched_context(
        &self,
        ids: &[String],
    ) -> Result<std::collections::HashMap<String, WatchedContext>> {
        let mut out: std::collections::HashMap<String, WatchedContext> =
            std::collections::HashMap::new();
        let ids = &ids[..ids.len().min(500)];
        if ids.is_empty() {
            return Ok(out);
        }
        let marks = vec!["?"; ids.len()].join(", ");
        let sql = format!("SELECT id, track, mark FROM `node_track` WHERE id IN ({marks})");
        let mut q = sqlx::query(&sql);
        for id in ids {
            q = q.bind(id);
        }
        for r in q.fetch_all(self.pool()).await? {
            let c = out.entry(r.get::<String, _>("id")).or_default();
            c.track = r.try_get("track").ok();
            c.mark = r.try_get("mark").ok();
        }
        let sql = format!(
            "SELECT e.src_id, e.etype, e.dst_id FROM `edge` e
              WHERE e.src_id IN ({marks}) AND e.etype IN {LIFECYCLE}
                AND NOT EXISTS (SELECT 1 FROM `edge_void` v WHERE v.edge_id = e.id)
              ORDER BY e.src_id, e.etype, e.dst_id"
        );
        let mut q = sqlx::query(&sql);
        for id in ids {
            q = q.bind(id);
        }
        for r in q.fetch_all(self.pool()).await? {
            out.entry(r.get::<String, _>("src_id"))
                .or_default()
                .edges
                .push((r.get("etype"), r.get("dst_id")));
        }
        Ok(out)
    }
}

/// The most answers [`GraphStore::answers_to`] returns.
pub const ANSWERS_SHOWN: usize = 20;

/// A question's standing answers, newest first.
#[derive(Debug, Clone)]
pub struct Answers {
    /// At most [`ANSWERS_SHOWN`] of them.
    pub items: Vec<Answer>,
    /// Whether there were more than that.
    pub more: bool,
}

/// One standing answer to a question.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    /// The answering node, or the one that displaced the question.
    pub id: String,
    /// `answers`, or the edge that displaced the question.
    pub via: String,
    /// Its text.
    pub text: String,
    /// The agent whose run last wrote it, if known.
    pub writer: Option<String>,
    /// When (RFC 3339), if known.
    pub written: Option<String>,
}

/// Fold a node's text onto one line of at most `max` characters.
fn one_line(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}

impl GraphStore {
    /// The commit at the head of this store's branch: a cursor from which a
    /// watch reports only what is written from now on.
    pub async fn watch_head(&self) -> Result<Cursor> {
        let (head,): (String,) = sqlx::query_as("SELECT HASHOF('HEAD')")
            .fetch_one(self.pool())
            .await?;
        Ok(Cursor::At(head))
    }

    /// The last commit at or before `rfc3339`, so a watch can start from a
    /// time: everything written after it is reported.
    pub async fn watch_from_time(&self, rfc3339: &str) -> Result<Cursor> {
        let at = chrono_like(rfc3339).ok_or_else(|| {
            GraphError::Watch(format!(
                "{rfc3339:?} is neither a watch cursor nor an RFC 3339 time"
            ))
        })?;
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT commit_hash FROM dolt_log WHERE date <= ? ORDER BY date DESC LIMIT 1",
        )
        .bind(at)
        .fetch_optional(self.pool())
        .await?;
        match row {
            Some((c,)) => Ok(Cursor::At(c)),
            None => Err(GraphError::Watch(format!(
                "nothing was committed at or before {rfc3339}"
            ))),
        }
    }

    /// The nodes written after `since`, oldest first, bounded by `budget`.
    ///
    /// Scoped by the project of the run that wrote each one. Filters apply
    /// before the budget, so a cursor that pins a window must be passed back
    /// with the same filters.
    pub async fn watch(
        &self,
        since: &Cursor,
        scope: &Scope,
        filter: &WatchFilter,
        budget: Budget,
    ) -> Result<WatchPage> {
        let (from, to, delivered) = match since {
            Cursor::At(from) => {
                let Cursor::At(head) = self.watch_head().await? else {
                    unreachable!("the head is a commit");
                };
                if &head == from {
                    return Ok(WatchPage {
                        items: Vec::new(),
                        cursor: since.clone(),
                        more: false,
                    });
                }
                (from.clone(), head, 0)
            }
            Cursor::Within {
                from,
                to,
                delivered,
            } => (from.clone(), to.clone(), *delivered),
        };
        // Both were checked by `commit_hash` when the cursor was made or come
        // from `HASHOF`, and `dolt_diff` takes literals only.
        let (from, to) = (
            commit_hash(&from).ok_or_else(|| GraphError::Watch(format!("bad commit {from}")))?,
            commit_hash(&to).ok_or_else(|| GraphError::Watch(format!("bad commit {to}")))?,
        );

        let mut clauses = String::new();
        let mut binds: Vec<String> = Vec::new();
        if let Some(project) = scope.project_name() {
            clauses.push_str(" AND r.project = ?");
            binds.push(project.to_string());
        }
        if let Some(agent) = filter
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let (sql, names) = agent_matches("a.name", agent);
            clauses.push_str(&format!(" AND {sql}"));
            binds.extend(names);
        }
        if let Some(track) = filter.track.as_deref() {
            clauses.push_str(" AND r.track = ?");
            binds.push(track.to_string());
        }
        if let Some(kind) = filter.kind.as_deref() {
            let (ty, claim_kind) = match kind.trim().to_lowercase().as_str() {
                "claim" | "finding" => (NodeType::Claim, Some("finding")),
                "caveat" => (NodeType::Claim, Some("caveat")),
                "decision" => (NodeType::Decision, None),
                "question" => (NodeType::Question, None),
                "artifact" => (NodeType::Artifact, None),
                other => {
                    return Err(GraphError::Watch(format!(
                        "{other:?} is not a kind a watch reports: use claim, caveat, decision, \
                         question or artifact"
                    )));
                }
            };
            clauses.push_str(" AND d.to_src_type = ?");
            binds.push(ty.as_str().to_string());
            if let Some(k) = claim_kind {
                clauses.push_str(" AND c.kind = ?");
                binds.push(k.to_string());
            }
        }

        let limit = budget.row_limit(LINE_TEXT + 80) as usize;
        let sql = format!(
            "SELECT d.to_src_id AS id, d.to_src_type AS ntype, c.kind AS claim_kind,
                    r.started, r.project, a.name AS writer, l.label AS text
               FROM dolt_diff('{from}', '{to}', 'edge') d
               JOIN `run` r ON r.id = d.to_dst_id
               LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id
               LEFT JOIN `agent` a ON a.id = ra.dst_id
               LEFT JOIN `claim` c ON c.id = d.to_src_id
               LEFT JOIN `node_label` l ON l.id = d.to_src_id
              WHERE d.diff_type = 'added' AND d.to_etype = 'produced-by'{clauses}
              ORDER BY r.started, d.to_src_id
              LIMIT {} OFFSET {delivered}",
            limit + 1
        );
        let mut query = sqlx::query(&sql);
        for b in &binds {
            query = query.bind(b);
        }
        let rows = match query.fetch_all(self.pool()).await {
            Ok(rows) => rows,
            // A cursor from another graph, or naming a commit this one does
            // not have, is the caller's to fix, not an outage to wait out.
            Err(e) => {
                for commit in [from, to] {
                    if !self.has_commit(commit).await? {
                        return Err(GraphError::Watch(format!(
                            "this graph has no commit {commit}: the cursor came from another graph or \
                             branch. Start again without one, or from a time"
                        )));
                    }
                }
                return Err(e.into());
            }
        };

        let mut items: Vec<Watched> = rows
            .iter()
            .map(|r| {
                let ntype: String = r.get("ntype");
                let kind = match r.try_get::<Option<String>, _>("claim_kind").unwrap_or(None) {
                    Some(k) if k == "caveat" => "caveat".to_string(),
                    Some(_) => "claim".to_string(),
                    None => ntype.to_lowercase(),
                };
                Watched {
                    id: r.get("id"),
                    kind,
                    writer: r.try_get("writer").unwrap_or(None),
                    project: r.try_get("project").unwrap_or(None),
                    written: r.get("started"),
                    text: one_line(
                        &r.try_get::<Option<String>, _>("text")
                            .unwrap_or(None)
                            .unwrap_or_default(),
                        LINE_TEXT,
                    ),
                }
            })
            .collect();

        // The rows that fit the budget, not merely the row limit: a line is
        // bounded, so this only trims when the budget is very small.
        let mut spent = budget.note_reserve();
        let mut fits = 0;
        for item in &items {
            let size = item.summary().len() + 1;
            if fits > 0 && spent + size > budget.max_chars() {
                break;
            }
            spent += size;
            fits += 1;
        }
        let more = items.len() > fits.min(limit);
        items.truncate(fits.min(limit));
        let cursor = if more {
            Cursor::Within {
                from: from.to_string(),
                to: to.to_string(),
                delivered: delivered + items.len(),
            }
        } else {
            Cursor::At(to.to_string())
        };
        Ok(WatchPage {
            items,
            cursor,
            more,
        })
    }

    /// Whether this graph holds `commit`, on any branch.
    async fn has_commit(&self, commit: &str) -> Result<bool> {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM dolt_commits WHERE commit_hash = ?")
                .bind(commit)
                .fetch_one(self.pool())
                .await?;
        Ok(count > 0)
    }

    /// The standing answers to `question`, newest first: claims and decisions
    /// that `answers` it and that nothing has retracted or superseded, and any
    /// node that displaced the question itself. Voided edges count for
    /// nothing. `None` when there is no such question.
    ///
    /// One short read with no transaction held, so it can be repeated by a
    /// caller that waits. At most [`ANSWERS_SHOWN`] are returned, with
    /// whether there were more.
    pub async fn answers_to(&self, question: &NodeId) -> Result<Option<Answers>> {
        question.expect_type(NodeType::Question)?;
        let exists: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM `question` WHERE id = ?")
            .bind(question.as_str())
            .fetch_optional(self.pool())
            .await?;
        if exists.is_none() {
            return Ok(None);
        }
        // Mirrors `question_effective`, and also accepts a lifecycle edge
        // aimed at the question itself, should the rules ever allow one.
        let rows = sqlx::query(
            "SELECT e.src_id AS id, e.etype AS via, l.label AS text, w.written,
                    (SELECT a.name FROM `edge` pb
                       JOIN `run` r ON r.id = pb.dst_id
                       JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id
                       JOIN `agent` a ON a.id = ra.dst_id
                      WHERE pb.etype = 'produced-by' AND pb.src_id = e.src_id
                      ORDER BY r.started DESC LIMIT 1) AS writer
               FROM `edge` e
               LEFT JOIN `edge_void` ev ON ev.edge_id = e.id
               LEFT JOIN `node_label` l ON l.id = e.src_id
               LEFT JOIN `node_written` w ON w.id = e.src_id
              WHERE e.dst_id = ? AND e.etype IN ('answers', 'supersedes', 'retracts')
                AND ev.edge_id IS NULL
                AND NOT EXISTS (SELECT 1 FROM `edge` x LEFT JOIN `edge_void` xv ON xv.edge_id = x.id
                                 WHERE x.etype IN ('retracts', 'supersedes') AND x.dst_id = e.src_id
                                   AND xv.edge_id IS NULL)
              ORDER BY (w.written IS NULL), w.written DESC, e.src_id
              LIMIT ?",
        )
        .bind(question.as_str())
        .bind(ANSWERS_SHOWN as u32 + 1)
        .fetch_all(self.pool())
        .await?;
        Ok(Some(Answers {
            more: rows.len() > ANSWERS_SHOWN,
            items: rows
                .iter()
                .take(ANSWERS_SHOWN)
                .map(|r| Answer {
                    id: r.get("id"),
                    via: r.get("via"),
                    text: r
                        .try_get::<Option<String>, _>("text")
                        .unwrap_or(None)
                        .unwrap_or_default(),
                    writer: r.try_get("writer").unwrap_or(None),
                    written: r.try_get("written").unwrap_or(None),
                })
                .collect(),
        }))
    }
}

/// What [`follow`] reports.
#[derive(Debug)]
pub enum Followed<'a> {
    /// A node was written.
    Node(&'a Watched),
    /// Everything up to here has been reported; a restart may resume from it.
    Cursor(&'a Cursor),
    /// The graph could not be read. Reported once per outage; the watch goes
    /// on trying.
    Unreachable(&'a GraphError),
    /// The graph can be read again.
    Reachable,
}

/// Report every node written after `cursor`, oldest first, looking again
/// every `interval`, until `emit` fails — which is how a caller whose reader
/// has gone away stops it.
///
/// What `vybelog watch` runs. A window larger than one look's budget is read
/// to the end before waiting. An unreachable graph is reported once and
/// retried at the same interval, from the same cursor, so nothing written
/// during the outage is missed.
pub async fn follow<F>(
    store: &GraphStore,
    mut cursor: Cursor,
    scope: &Scope,
    filter: &WatchFilter,
    interval: std::time::Duration,
    mut emit: F,
) -> Result<()>
where
    F: FnMut(Followed<'_>) -> std::io::Result<()>,
{
    let mut down = false;
    loop {
        match store
            .watch(&cursor, scope, filter, Budget::new(20_000))
            .await
        {
            Ok(page) => {
                let mut events = Vec::with_capacity(page.items.len() + 2);
                if down {
                    down = false;
                    events.push(Followed::Reachable);
                }
                events.extend(page.items.iter().map(Followed::Node));
                if !page.items.is_empty() {
                    events.push(Followed::Cursor(&page.cursor));
                }
                for event in events {
                    if emit(event).is_err() {
                        return Ok(());
                    }
                }
                cursor = page.cursor;
                if page.more {
                    continue;
                }
            }
            // A cursor or filter that cannot be used will not become usable
            // by waiting.
            Err(e @ GraphError::Watch(_)) => return Err(e),
            Err(e) => {
                if !down {
                    down = true;
                    if emit(Followed::Unreachable(&e)).is_err() {
                        return Ok(());
                    }
                }
            }
        }
        tokio::time::sleep(interval).await;
    }
}

/// `s` as Dolt compares commit dates, if it is an RFC 3339 time: UTC, to the
/// second or finer, without the zone suffix.
fn chrono_like(s: &str) -> Option<String> {
    let s = s.trim();
    let b = s.as_bytes();
    let shaped = b.len() >= 19
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && b[16] == b':'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|&i| b[i].is_ascii_digit());
    if !shaped {
        return None;
    }
    let zone = &s[19..];
    let utc = zone.is_empty()
        || zone.ends_with('Z')
        || zone.ends_with("+00:00")
        || zone.ends_with("-00:00");
    if !utc {
        // An offset other than UTC would need converting; a caller has a
        // cursor for anything that needs precision.
        return None;
    }
    let fraction: String = zone
        .strip_prefix('.')
        .map(|f| f.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    let mut out = format!("{} {}", &s[..10], &s[11..19]);
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(&fraction);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "fesdc5fbmlq7o41n0vdl0snjros1knlb";
    const B: &str = "9bensn9qbri3gdg1qt1ti1k3d2cfgo8j";

    #[test]
    fn a_cursor_round_trips_and_nothing_else_parses() {
        for c in [
            Cursor::At(A.into()),
            Cursor::Within {
                from: A.into(),
                to: B.into(),
                delivered: 40,
            },
        ] {
            assert_eq!(c.to_string().parse::<Cursor>().unwrap(), c);
        }
        for bad in [
            "",
            "HEAD",
            "fesdc5fbmlq7o41n0vdl0snjros1knlz",
            "fesdc5fbmlq7o41n0vdl0snjros1knl",
            &format!("{A}..{B}"),
            &format!("{A}..{B}+x"),
            &format!("{A}'); DROP TABLE edge; --"),
        ] {
            assert!(bad.parse::<Cursor>().is_err(), "{bad:?} parsed");
        }
    }

    #[test]
    fn a_time_is_read_as_utc_or_not_at_all() {
        assert_eq!(
            chrono_like("2026-10-18T05:49:00Z").as_deref(),
            Some("2026-10-18 05:49:00")
        );
        assert_eq!(
            chrono_like("2026-10-18T05:49:00.123456+00:00").as_deref(),
            Some("2026-10-18 05:49:00.123456")
        );
        assert_eq!(chrono_like("2026-10-18T05:49:00+02:00"), None);
        assert_eq!(chrono_like("yesterday"), None);
    }

    #[test]
    fn a_line_is_one_line_and_bounded() {
        assert_eq!(one_line("a\n  b\tc", 10), "a b c");
        let long = "x".repeat(500);
        let cut = one_line(&long, LINE_TEXT);
        assert_eq!(cut.chars().count(), LINE_TEXT);
        assert!(cut.ends_with('…'));
    }
}
