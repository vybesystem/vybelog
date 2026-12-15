//! The explorer's deeper reads (docs/08 §4.4, §7.2): several hops out, a
//! shortest path and impact, each one recursive query bounded by depth, node cap
//! and time; a track's story in order; and an edge with its voidings.

use std::str::FromStr;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use vybelog_core::edge::EdgeType;
use vybelog_graph::Scope;
use vybelog_graph::traverse::{self, Direction, NODE_CAP, Traversal};

use super::ApiState;
use super::model::*;

#[derive(Debug, Default, Deserialize)]
pub struct TraverseQuery {
    pub project: Option<String>,
    pub depth: Option<u32>,
    /// Edge types to walk, comma separated; default every walked type.
    pub etypes: Option<String>,
    /// `out`, `in` or `both` (the default).
    pub direction: Option<String>,
    /// At most this many nodes; default and most 200.
    pub cap: Option<usize>,
}

fn depth(asked: Option<u32>, default: u32, most: u32) -> Result<u32, ApiError> {
    let d = asked.unwrap_or(default);
    if d == 0 || d > most {
        return Err(ApiError::bad(format!("depth is from 1 to {most}, not {d}")));
    }
    Ok(d)
}

fn cap(asked: Option<usize>) -> usize {
    asked.unwrap_or(NODE_CAP).clamp(1, NODE_CAP)
}

fn dto(t: Traversal, depth: u32, cap: usize) -> TraversalDto {
    TraversalDto {
        nodes: t
            .nodes
            .into_iter()
            .map(|n| ReachedDto {
                id: n.id,
                node_type: n.node_type,
                label: n.label,
                depth: n.depth,
                written: n.written,
            })
            .collect(),
        edges: t
            .edges
            .into_iter()
            .map(|e| WalkedDto {
                src: e.src,
                dst: e.dst,
                etype: e.etype,
            })
            .collect(),
        reached: t.reached,
        cut: t.cut,
        timed_out: t.timed_out,
        depth,
        cap,
    }
}

/// The nodes within `depth` (at most 3) of a node.
pub async fn hops(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<TraverseQuery>,
) -> Result<Json<TraversalDto>, ApiError> {
    let id = s.store.resolve_owed(q.project.as_deref(), &raw).await?;
    let depth = depth(q.depth, 2, traverse::HOPS_MAX)?;
    let etypes: Vec<EdgeType> = match q.etypes.as_deref().filter(|e| !e.trim().is_empty()) {
        None => traverse::WALKED.to_vec(),
        Some(list) => list
            .split(',')
            .map(|e| {
                let t = EdgeType::from_str(e.trim())
                    .map_err(|_| ApiError::bad(format!("not an edge type: {e}")))?;
                if traverse::WALKED.contains(&t) {
                    Ok(t)
                } else {
                    Err(ApiError::bad(format!(
                        "{t} is provenance, and is not walked"
                    )))
                }
            })
            .collect::<Result<_, _>>()?,
    };
    let direction = match q.direction.as_deref().unwrap_or("both") {
        "out" => Direction::Out,
        "in" => Direction::In,
        "both" => Direction::Both,
        other => {
            return Err(ApiError::bad(format!(
                "direction is out, in or both, not {other}"
            )));
        }
    };
    let cap = cap(q.cap);
    let t = s.store.hops(&id, depth, &etypes, direction, cap).await?;
    Ok(Json(dto(t, depth, cap)))
}

/// What rests on a node, within `depth` (at most 4).
pub async fn impact(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<TraverseQuery>,
) -> Result<Json<TraversalDto>, ApiError> {
    let id = s.store.resolve_owed(q.project.as_deref(), &raw).await?;
    let depth = depth(q.depth, traverse::IMPACT_MAX, traverse::IMPACT_MAX)?;
    let cap = cap(q.cap);
    let t = s.store.impact(&id, depth, cap).await?;
    Ok(Json(dto(t, depth, cap)))
}

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    pub project: Option<String>,
    pub from: String,
    pub to: String,
    pub max_depth: Option<u32>,
}

/// The shortest path between two nodes, within `max_depth` (at most 6).
pub async fn path(
    State(s): State<ApiState>,
    Query(q): Query<PathQuery>,
) -> Result<Json<PathDto>, ApiError> {
    let project = q.project.as_deref();
    let from = s.store.resolve_owed(project, &q.from).await?;
    let to = s.store.resolve_owed(project, &q.to).await?;
    let max_depth = depth(q.max_depth, traverse::PATH_MAX, traverse::PATH_MAX)?;
    let start = s
        .store
        .node_brief(&from)
        .await?
        .ok_or_else(|| ApiError::missing(format!("no node {from}")))?;
    let p = s.store.path(&from, &to, max_depth).await?;
    let steps = p.steps.unwrap_or_default();
    let found = !steps.is_empty() || (from == to && !p.timed_out);
    let ids: Vec<String> = steps.iter().map(|x| x.id.clone()).collect();
    let labels = s.store.labels(&ids).await?;
    Ok(Json(PathDto {
        from: start.into(),
        found,
        steps: steps
            .into_iter()
            .map(|x| {
                let (node_type, label, _) = labels.get(&x.id).cloned().unwrap_or_default();
                PathStepDto {
                    id: x.id,
                    node_type,
                    label,
                    etype: x.etype,
                    forward: x.forward,
                }
            })
            .collect(),
        max_depth,
        timed_out: p.timed_out,
    }))
}

#[derive(Debug, Default, Deserialize)]
pub struct StoryQuery {
    pub project: Option<String>,
    pub limit: Option<usize>,
}

/// A track's nodes, oldest first: its brief, findings, decisions, questions and
/// handoffs, at most `limit` (default 200, at most 500).
pub async fn story(
    State(s): State<ApiState>,
    Path(name): Path<String>,
    Query(q): Query<StoryQuery>,
) -> Result<Json<StoryDto>, ApiError> {
    let scope = q.project.clone().map_or_else(Scope::all, Scope::project);
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    let (items, more) = s.store.track_story(&scope, &name, limit).await?;
    Ok(Json(StoryDto {
        track: name,
        items: items
            .into_iter()
            .map(|i| StoryItemDto {
                id: i.id,
                node_type: i.node_type,
                label: i.label,
                mark: i.mark,
                written: i.written,
            })
            .collect(),
        more,
    }))
}

#[derive(Debug, Deserialize)]
pub struct EdgeQuery {
    pub project: Option<String>,
    pub src: String,
    pub dst: String,
    pub etype: Option<String>,
}

/// The edges from one node to another, voided ones too, each with its reason
/// and its voidings.
pub async fn edges(
    State(s): State<ApiState>,
    Query(q): Query<EdgeQuery>,
) -> Result<Json<Vec<EdgeDto>>, ApiError> {
    let project = q.project.as_deref();
    let src = s.store.resolve_owed(project, &q.src).await?;
    let dst = s.store.resolve_owed(project, &q.dst).await?;
    let found = s
        .store
        .edges_between(&src, &dst, q.etype.as_deref())
        .await?;
    Ok(Json(
        found
            .into_iter()
            .map(|e| EdgeDto {
                etype: e.etype,
                src: e.src,
                dst: e.dst,
                reason: e.reason,
                voidings: e.voidings.into_iter().map(Into::into).collect(),
            })
            .collect(),
    ))
}
