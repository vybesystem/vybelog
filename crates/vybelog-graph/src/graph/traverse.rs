//! Traversals (docs/08 §4.4): several hops out, a shortest path, and impact, each
//! one recursive query, and the reads that draw what they reach.
//!
//! The edge types walked are named in an `IN` list, so Dolt uses the
//! `(etype, src_id)` and `(etype, dst_id)` indexes. A voided edge is not walked.
//! Bookkeeping edges (`produced-by`, `ran-as`) never are, and neither is
//! `under-config`, which is column-stored and joins every claim of a
//! configuration: walking it would make each configuration a hub that reaches
//! everything measured under it.
//!
//! Each read is bounded three ways: its depth (asked for, and capped here), its
//! node cap, applied after the recursion to keep the nearest, and a time limit.
//! Dolt accepts `max_execution_time` and does not honour it (measured: a query
//! ran 16.7 s under a 300 ms limit), so the limit is the caller's: [`TIME_LIMIT`].
//! Every answer says what it left out.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use sqlx::Row;
use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;

use crate::queries::{Scope, Voiding};
use crate::{GraphStore, Result};

/// The longest a traversal may take before it answers "cut".
pub const TIME_LIMIT: Duration = Duration::from_secs(2);
/// Several hops out: at most this deep.
pub const HOPS_MAX: u32 = 3;
/// A path: at most this long.
pub const PATH_MAX: u32 = 6;
/// Impact: at most this deep.
pub const IMPACT_MAX: u32 = 4;
/// The most nodes a traversal answers with.
pub const NODE_CAP: usize = 200;

/// The edge types a traversal may walk: every type but provenance.
pub const WALKED: [EdgeType; 12] = [
    EdgeType::Supersedes,
    EdgeType::Retracts,
    EdgeType::Contradicts,
    EdgeType::CaveatedBy,
    EdgeType::MeasuredBy,
    EdgeType::DerivedFrom,
    EdgeType::Yields,
    EdgeType::Answers,
    EdgeType::Supports,
    EdgeType::Tests,
    EdgeType::Takes,
    EdgeType::WaitsOn,
];

/// Which way a hop goes along an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Source to destination.
    Out,
    /// Destination to source.
    In,
    /// Either.
    Both,
}

/// A node a traversal reached.
#[derive(Debug, Clone)]
pub struct Reached {
    /// The node.
    pub id: String,
    /// `Claim`, `Decision`, ...
    pub node_type: String,
    /// What a reader recognises it by.
    pub label: String,
    /// Hops from the start: its least.
    pub depth: u32,
    /// When it was last written, where its provenance says.
    pub written: Option<String>,
}

/// An edge between two nodes a traversal reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walked {
    /// The source.
    pub src: String,
    /// The destination.
    pub dst: String,
    /// The edge's type.
    pub etype: String,
}

/// What a traversal reached, nearest first, and what it left out.
#[derive(Debug, Clone, Default)]
pub struct Traversal {
    /// What was reached, nearest first, at most the cap.
    pub nodes: Vec<Reached>,
    /// The edges among them.
    pub edges: Vec<Walked>,
    /// How many nodes it reached before the cap: more than `nodes` when cut.
    pub reached: usize,
    /// The node cap left some out.
    pub cut: bool,
    /// The time limit cut the query: nothing was read.
    pub timed_out: bool,
}

/// One step of a path: the node stepped to, along which edge, and which way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The node stepped to.
    pub id: String,
    /// The edge stepped along.
    pub etype: String,
    /// Along the edge, source to destination; false is against it.
    pub forward: bool,
}

/// A shortest path, or none within its depth.
#[derive(Debug, Clone, Default)]
pub struct Path {
    /// The steps from the start, without it; `None` when there is no path within the depth.
    pub steps: Option<Vec<Step>>,
    /// The time limit cut the query.
    pub timed_out: bool,
}

/// A node of a track's story.
#[derive(Debug, Clone)]
pub struct StoryItem {
    /// The node.
    pub id: String,
    /// `Claim`, `Decision`, ...
    pub node_type: String,
    /// What a reader recognises it by.
    pub label: String,
    /// `brief`, `handoff`, `close`, `directive`, `push` or `outcome`, where the run says.
    pub mark: Option<String>,
    /// When it was first written on the track.
    pub written: String,
}

/// An edge, with its reason and its voidings.
#[derive(Debug, Clone)]
pub struct EdgeDetail {
    /// The edge.
    pub id: String,
    /// Its type.
    pub etype: String,
    /// Its source.
    pub src: String,
    /// Its destination.
    pub dst: String,
    /// Why it was asserted, where its writer said.
    pub reason: Option<String>,
    /// Each time it was voided as a mistake: none while it stands.
    pub voidings: Vec<Voiding>,
}

const LIVE: &str = "NOT EXISTS (SELECT 1 FROM `edge_void` v WHERE v.edge_id = e.id)";

fn in_list(etypes: &[EdgeType]) -> String {
    let quoted: Vec<String> = etypes.iter().map(|e| format!("'{e}'")).collect();
    format!("({})", quoted.join(", "))
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// `fut`, or `None` once [`TIME_LIMIT`] has passed.
async fn limited<T>(fut: impl std::future::Future<Output = Result<T>>) -> Result<Option<T>> {
    match tokio::time::timeout(TIME_LIMIT, fut).await {
        Ok(r) => r.map(Some),
        Err(_) => Ok(None),
    }
}

impl GraphStore {
    /// The nodes within `depth` hops of `start` along `etypes`, nearest first, at
    /// most `cap` of them, with the edges among them.
    pub async fn hops(
        &self,
        start: &NodeId,
        depth: u32,
        etypes: &[EdgeType],
        direction: Direction,
        cap: usize,
    ) -> Result<Traversal> {
        let types = in_list(etypes);
        let out = format!(
            "SELECT e.dst_id, h.depth + 1 FROM hop h JOIN `edge` e ON e.src_id = h.id \
              WHERE h.depth < ? AND e.etype IN {types} AND {LIVE}"
        );
        let inward = format!(
            "SELECT e.src_id, h.depth + 1 FROM hop h JOIN `edge` e ON e.dst_id = h.id \
              WHERE h.depth < ? AND e.etype IN {types} AND {LIVE}"
        );
        let branches: Vec<&str> = match direction {
            Direction::Out => vec![&out],
            Direction::In => vec![&inward],
            Direction::Both => vec![&out, &inward],
        };
        let sql = format!(
            "WITH RECURSIVE hop (id, depth) AS (SELECT CAST(? AS CHAR(64)), 0 UNION {}) \
             SELECT id, MIN(depth) AS depth FROM hop GROUP BY id ORDER BY depth, id",
            branches.join(" UNION ")
        );
        self.reach(&sql, start, depth, branches.len(), etypes, cap)
            .await
    }

    /// What rests on `start`, within `depth`: what it `supports` or `answers`,
    /// onwards, and what is `derived-from` it.
    pub async fn impact(&self, start: &NodeId, depth: u32, cap: usize) -> Result<Traversal> {
        let sql = format!(
            "WITH RECURSIVE hop (id, depth) AS (SELECT CAST(? AS CHAR(64)), 0 \
             UNION SELECT e.dst_id, h.depth + 1 FROM hop h JOIN `edge` e ON e.src_id = h.id \
                    WHERE h.depth < ? AND e.etype IN ('supports', 'answers') AND {LIVE} \
             UNION SELECT e.src_id, h.depth + 1 FROM hop h JOIN `edge` e ON e.dst_id = h.id \
                    WHERE h.depth < ? AND e.etype IN ('derived-from') AND {LIVE}) \
             SELECT id, MIN(depth) AS depth FROM hop GROUP BY id ORDER BY depth, id"
        );
        let walked = [EdgeType::Supports, EdgeType::Answers, EdgeType::DerivedFrom];
        self.reach(&sql, start, depth, 2, &walked, cap).await
    }

    async fn reach(
        &self,
        sql: &str,
        start: &NodeId,
        depth: u32,
        branches: usize,
        etypes: &[EdgeType],
        cap: usize,
    ) -> Result<Traversal> {
        let query = async {
            let mut q = sqlx::query(sql).bind(start.as_str());
            for _ in 0..branches {
                q = q.bind(depth);
            }
            Ok(q.fetch_all(self.pool()).await?)
        };
        let Some(rows) = limited(query).await? else {
            return Ok(Traversal {
                timed_out: true,
                ..Traversal::default()
            });
        };
        let reached = rows.len();
        let kept: Vec<(String, u32)> = rows
            .iter()
            .take(cap)
            .map(|r| {
                let d: i64 = r.try_get("depth").unwrap_or_default();
                (r.get::<String, _>("id"), d as u32)
            })
            .collect();
        let ids: Vec<String> = kept.iter().map(|(i, _)| i.clone()).collect();
        let labels = self.labels(&ids).await?;
        let nodes = kept
            .into_iter()
            .filter_map(|(id, depth)| {
                let (node_type, label, written) = labels.get(&id)?.clone();
                Some(Reached {
                    id,
                    node_type,
                    label,
                    depth,
                    written,
                })
            })
            .collect::<Vec<_>>();
        let edges = self.edges_among(&ids, etypes).await?;
        Ok(Traversal {
            cut: reached > nodes.len(),
            nodes,
            edges,
            reached,
            timed_out: false,
        })
    }

    /// Each id's type, label, and when it was last written.
    pub async fn labels(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, (String, String, Option<String>)>> {
        let mut out = HashMap::new();
        if ids.is_empty() {
            return Ok(out);
        }
        let m = marks(ids.len());
        let sql = format!(
            "SELECT nl.id, nl.ntype, nl.label, w.written
               FROM `node_label` nl
               LEFT JOIN (SELECT pb.src_id AS id, MAX(r.started) AS written
                            FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
                           WHERE pb.etype = 'produced-by' AND pb.src_id IN ({m})
                           GROUP BY pb.src_id) w ON w.id = nl.id
              WHERE nl.id IN ({m})"
        );
        let mut q = sqlx::query(&sql);
        for id in ids.iter().chain(ids) {
            q = q.bind(id);
        }
        for row in q.fetch_all(self.pool()).await? {
            out.insert(
                row.get::<String, _>("id"),
                (
                    row.get("ntype"),
                    row.try_get("label").unwrap_or_default(),
                    row.try_get("written").unwrap_or(None),
                ),
            );
        }
        Ok(out)
    }

    /// The live edges of `etypes` between two of `ids`.
    ///
    /// Read by source alone, the destination kept here: with both ends in an
    /// `IN` list Dolt chose a plan six times slower (262 ms against 42 ms for
    /// 175 nodes, measured on a copy of the live graph).
    async fn edges_among(&self, ids: &[String], etypes: &[EdgeType]) -> Result<Vec<Walked>> {
        if ids.len() < 2 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT e.src_id, e.dst_id, e.etype FROM `edge` e
              WHERE e.etype IN {} AND e.src_id IN ({}) AND {LIVE}
              ORDER BY e.src_id, e.dst_id, e.etype",
            in_list(etypes),
            marks(ids.len())
        );
        let mut q = sqlx::query(&sql);
        for id in ids {
            q = q.bind(id);
        }
        let within: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        Ok(q.fetch_all(self.pool())
            .await?
            .into_iter()
            .map(|r| Walked {
                src: r.get("src_id"),
                dst: r.get("dst_id"),
                etype: r.get("etype"),
            })
            .filter(|w| within.contains(w.dst.as_str()))
            .collect())
    }

    /// The shortest path from `from` to `to` within `max_depth` steps, along
    /// either direction of any walked edge, by simple-path enumeration with a
    /// cycle check.
    pub async fn path(&self, from: &NodeId, to: &NodeId, max_depth: u32) -> Result<Path> {
        let types = in_list(&WALKED);
        let sql = format!(
            "WITH RECURSIVE p (id, depth, seen, steps) AS (
               SELECT CAST(? AS CHAR(64)), 0, CAST(? AS CHAR(4000)), CAST('' AS CHAR(8000))
               UNION ALL
               SELECT e.dst_id, p.depth + 1, CONCAT(p.seen, ',', e.dst_id), CONCAT(p.steps, ';', e.etype, '>', e.dst_id)
                 FROM p JOIN `edge` e ON e.src_id = p.id
                WHERE p.depth < ? AND p.id <> ? AND FIND_IN_SET(e.dst_id, p.seen) = 0
                  AND e.etype IN {types} AND {LIVE}
               UNION ALL
               SELECT e.src_id, p.depth + 1, CONCAT(p.seen, ',', e.src_id), CONCAT(p.steps, ';', e.etype, '<', e.src_id)
                 FROM p JOIN `edge` e ON e.dst_id = p.id
                WHERE p.depth < ? AND p.id <> ? AND FIND_IN_SET(e.src_id, p.seen) = 0
                  AND e.etype IN {types} AND {LIVE}
             )
             SELECT steps FROM p WHERE id = ? ORDER BY depth LIMIT 1"
        );
        let query = async {
            Ok(sqlx::query(&sql)
                .bind(from.as_str())
                .bind(from.as_str())
                .bind(max_depth)
                .bind(to.as_str())
                .bind(max_depth)
                .bind(to.as_str())
                .bind(to.as_str())
                .fetch_optional(self.pool())
                .await?)
        };
        let Some(row) = limited(query).await? else {
            return Ok(Path {
                steps: None,
                timed_out: true,
            });
        };
        let steps = row.map(|r| {
            let text: String = r.get("steps");
            text.split(';')
                .filter(|s| !s.is_empty())
                .filter_map(|s| {
                    let (at, forward) = match (s.find('>'), s.find('<')) {
                        (Some(i), _) => (i, true),
                        (None, Some(i)) => (i, false),
                        _ => return None,
                    };
                    Some(Step {
                        etype: s[..at].to_owned(),
                        id: s[at + 1..].to_owned(),
                        forward,
                    })
                })
                .collect()
        });
        Ok(Path {
            steps,
            timed_out: false,
        })
    }

    /// The nodes written on `track`, oldest first, at most `limit`, and whether
    /// there were more: its brief, claims, decisions, questions and handoffs.
    pub async fn track_story(
        &self,
        scope: &Scope,
        track: &str,
        limit: usize,
    ) -> Result<(Vec<StoryItem>, bool)> {
        let project = if scope.project_name().is_some() {
            " AND nt.project = ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT nt.id, nl.ntype, nl.label, MAX(nt.mark) AS mark, MIN(nt.written) AS written
               FROM `node_track` nt JOIN `node_label` nl ON nl.id = nt.id
              WHERE nt.track = ?{project}
                AND nl.ntype IN ('Claim', 'Decision', 'Question', 'Experiment', 'Measurement', 'Artifact')
              GROUP BY nt.id, nl.ntype, nl.label
              ORDER BY written, nt.id
              LIMIT ?"
        );
        let mut q = sqlx::query(&sql).bind(track);
        if let Some(p) = scope.project_name() {
            q = q.bind(p);
        }
        let rows = q.bind(limit as i64 + 1).fetch_all(self.pool()).await?;
        let more = rows.len() > limit;
        Ok((
            rows.into_iter()
                .take(limit)
                .map(|r| StoryItem {
                    id: r.get("id"),
                    node_type: r.get("ntype"),
                    label: r.try_get("label").unwrap_or_default(),
                    mark: r.try_get("mark").unwrap_or(None),
                    written: r.try_get("written").unwrap_or_default(),
                })
                .collect(),
            more,
        ))
    }

    /// The tracks a node was written on.
    pub async fn tracks_of(&self, id: &NodeId) -> Result<Vec<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT DISTINCT track FROM `node_track` WHERE id = ? ORDER BY track")
                .bind(id.as_str())
                .fetch_all(self.pool())
                .await?;
        Ok(rows.into_iter().map(|(t,)| t).collect())
    }

    /// The edges from `src` to `dst`, of `etype` where given, voided ones too,
    /// each with its reason and its voidings.
    pub async fn edges_between(
        &self,
        src: &NodeId,
        dst: &NodeId,
        etype: Option<&str>,
    ) -> Result<Vec<EdgeDetail>> {
        let rows = sqlx::query(
            "SELECT id, etype, src_id, dst_id, reason FROM `edge`
              WHERE src_id = ? AND dst_id = ? AND (? IS NULL OR etype = ?)
              ORDER BY etype, id",
        )
        .bind(src.as_str())
        .bind(dst.as_str())
        .bind(etype)
        .bind(etype)
        .fetch_all(self.pool())
        .await?;
        let ids: Vec<String> = rows.iter().map(|r| r.get("id")).collect();
        let mut voided: BTreeMap<String, Vec<Voiding>> =
            self.voidings(&ids).await?.into_iter().collect();
        Ok(rows
            .into_iter()
            .map(|r| {
                let id: String = r.get("id");
                EdgeDetail {
                    voidings: voided.remove(&id).unwrap_or_default(),
                    etype: r.get("etype"),
                    src: r.get("src_id"),
                    dst: r.get("dst_id"),
                    reason: r.try_get("reason").unwrap_or(None),
                    id,
                }
            })
            .collect())
    }
}
