//! The API's reads (docs/08 §4.2): each calls the read its tool calls, with the
//! widest budget, and returns its rows.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use vybelog_core::id::NodeId;
use vybelog_core::track::TrackName;
use vybelog_graph::owed::OwedState;
use vybelog_graph::tracks::sections;
use vybelog_graph::{Budget, GraphStore, Scope};

use super::ApiState;
use super::model::*;
use super::page::{page, whole};
use crate::caller::{Caller, Offered};

/// The widest budget a read takes: its whole window, bounded by its rows.
fn wide() -> Budget {
    Budget::new(20_000)
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    pub project: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub q: Option<String>,
    #[serde(default)]
    pub all_projects: bool,
    pub track: Option<String>,
    pub agent: Option<String>,
    pub state: Option<String>,
    pub area: Option<String>,
    pub n_below: Option<i64>,
    pub since: Option<String>,
    pub cross_config: Option<bool>,
    pub prefix: Option<String>,
}

impl ListQuery {
    fn scope(&self) -> Scope {
        match (&self.project, self.all_projects) {
            (Some(p), false) => Scope::project(p.clone()),
            _ => Scope::all(),
        }
    }
    fn project(&self) -> Result<&str, ApiError> {
        self.project
            .as_deref()
            .ok_or_else(|| ApiError::bad("this read needs `project`"))
    }
}

fn track_name(raw: &str) -> Result<TrackName, ApiError> {
    TrackName::parse(raw).map_err(|e| ApiError::bad(e.to_string()))
}

/// A node id, or an `OW-<n>` of the project, as `recall(query="node")` takes it.
async fn node_id(store: &GraphStore, project: Option<&str>, raw: &str) -> Result<NodeId, ApiError> {
    Ok(store.resolve_owed(project, raw).await?)
}

/// The mod's band asks this every few seconds and gives up after two, so its
/// reads run together rather than in turn, and the counts, which depend on
/// nothing but the graph, are kept until the graph changes.
pub async fn status(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<StatusDto>, ApiError> {
    let scope = q.scope();
    let at = async { Ok::<_, ApiError>(s.store.head_commit().await?) };
    let counts = async {
        let key = format!("status {:?} {:?}", scope.project_name(), q.project);
        Ok::<_, ApiError>(
            s.store
                .remembered(key, || counts(&s.store, &scope, q.project.as_deref()))
                .await?,
        )
    };
    let caller = async {
        let Some(agent) = q.agent.as_deref() else {
            return Ok((None, 0));
        };
        let caller = resolve(&s, agent, &scope).await?;
        let n = match &caller.track {
            Some(t) => s.store.standing_directives(&scope, t).await?.len(),
            None => 0,
        };
        Ok::<_, ApiError>((caller.track.map(|t| t.as_str().to_owned()), n))
    };
    let (at, (open_questions, contradictions, owed_open), (track, directives)) =
        tokio::try_join!(at, counts, caller)?;
    let holds = match (q.agent.as_deref(), s.tier0.as_deref()) {
        (Some(agent), Some(t0)) => super::machine::held_by(t0.locks.dir(), agent),
        _ => Vec::new(),
    };
    Ok(Json(StatusDto {
        project: q.project.clone(),
        ready: true,
        at,
        open_questions,
        contradictions,
        owed_open,
        agent: q.agent.clone(),
        track,
        directives,
        holds,
    }))
}

/// What the status line counts: the open questions and the unresolved
/// contradictions of `scope`, and the open owed items of `project`.
async fn counts(
    store: &GraphStore,
    scope: &Scope,
    project: Option<&str>,
) -> vybelog_graph::Result<(usize, usize, Option<usize>)> {
    let owed = async {
        Ok(match project {
            Some(p) => {
                let c = store.owed_counts(p).await?;
                Some(c.open + c.returned)
            }
            None => None,
        })
    };
    let (questions, contradictions, owed_open) = tokio::try_join!(
        store.open_questions(scope, wide()),
        store.open_contradictions(scope, wide()),
        owed,
    )?;
    Ok((
        questions.items.len() + questions.elided_ids.len(),
        contradictions.items.len() + contradictions.elided_ids.len(),
        owed_open,
    ))
}

pub async fn search(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<BeliefDto>>, ApiError> {
    let needle = q.q.clone().unwrap_or_default();
    if needle.trim().is_empty() {
        return Err(ApiError::bad("search needs `q`"));
    }
    let scope = q.scope();
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        st.believe_about(&needle, &scope, wide()).await
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn node(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<NodeView>, ApiError> {
    let id = node_id(&s.store, q.project.as_deref(), &raw).await?;
    let at = s.store.head_commit().await?;
    let (brief, edges) = s.store.neighbourhood(&id, wide()).await?;
    let brief = brief.ok_or_else(|| ApiError::missing(format!("no node {id}")))?;
    let mut groups: Vec<EdgeGroup> = Vec::new();
    let mut at_group: BTreeMap<(String, String), usize> = BTreeMap::new();
    for row in edges.items {
        let key = (row.etype.clone(), row.direction.to_owned());
        let i = *at_group.entry(key).or_insert_with(|| {
            groups.push(EdgeGroup {
                etype: row.etype.clone(),
                direction: row.direction.to_owned(),
                count: 0,
                items: Vec::new(),
            });
            groups.len() - 1
        });
        let g = &mut groups[i];
        g.count += 1;
        if g.items.len() < GROUP_SHOWN {
            g.items.push(row.into());
        }
    }
    let tracks = s.store.tracks_of(&id).await?;
    Ok(Json(NodeView {
        node: brief.into(),
        groups,
        more_available: edges.more_available || !edges.elided_ids.is_empty(),
        withheld: edges.elided_ids,
        at,
        tracks,
    }))
}

/// The nodes whose id begins with `prefix`: the finder's "by id or prefix".
/// One page, of `limit` rows (default 20, at most 100), saying whether there were
/// more; a longer prefix narrows it.
pub async fn nodes(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<NodeDto>>, ApiError> {
    let prefix = q.prefix.as_deref().map(str::trim).unwrap_or_default();
    if prefix.is_empty() {
        return Err(ApiError::bad("this read needs `prefix`"));
    }
    let at = s.store.head_commit().await?;
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let (nodes, more) = s.store.nodes_with_prefix(prefix, &q.scope(), limit).await?;
    Ok(Json(Page {
        items: nodes.into_iter().map(Into::into).collect(),
        next: None,
        more_available: more,
        withheld: Vec::new(),
        at,
    }))
}

pub async fn history(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<HistoryStepDto>>, ApiError> {
    let id = node_id(&s.store, q.project.as_deref(), &raw).await?;
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        st.history_of(&id, wide()).await
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn evidence(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<EvidenceDto>>, ApiError> {
    let id = node_id(&s.store, q.project.as_deref(), &raw).await?;
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        st.evidence_for(&id, wide()).await
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn inbox(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<InboxDto>, ApiError> {
    let scope = q.scope();
    let limit = Some(q.limit.unwrap_or(50));
    let sq = scope.clone();
    let questions = page(&s, None, limit, |st| async move {
        st.open_questions(&sq, wide()).await
    })
    .await?;
    let sc = scope.clone();
    let contradictions = page(&s, None, limit, |st| async move {
        st.open_contradictions(&sc, wide()).await
    })
    .await?;
    let tracks = match q.track.as_deref() {
        Some(t) => vec![track_name(t)?],
        None => s.store.open_tracks(&scope).await?,
    };
    let mut directives = Vec::new();
    for t in &tracks {
        for (id, text) in s.store.standing_directives(&scope, t).await? {
            directives.push(DirectiveDto {
                id: id.to_string(),
                track: t.as_str().to_owned(),
                text,
            });
        }
    }
    let track = q.track.as_deref().map(track_name).transpose()?;
    let pushes = s.store.push_report(&scope, track.as_ref(), wide()).await?;
    Ok(Json(InboxDto {
        questions: map_page(questions),
        contradictions: map_page(contradictions),
        directives,
        pushes: pushes.pending.items.into_iter().map(Into::into).collect(),
    }))
}

pub async fn weak(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<ClaimDto>>, ApiError> {
    let scope = q.scope();
    let n = q.n_below.unwrap_or(5);
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        st.weak_claims(n, &scope, wide()).await
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn under_config(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<ClaimDto>>, ApiError> {
    let id = NodeId::parse(&raw).map_err(|e| ApiError::bad(e.to_string()))?;
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        st.holds_under(&id, wide()).await
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn by_agent(
    State(s): State<ApiState>,
    Path(agent): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<ClaimDto>>, ApiError> {
    let scope = q.scope();
    let since = q.since.clone();
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        st.concluded_by(&agent, since.as_deref(), &scope, wide())
            .await
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn contradictions(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<ContradictionDto>>, ApiError> {
    let scope = q.scope();
    let cross = q.cross_config.unwrap_or(false);
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        if cross {
            st.config_divergence(&scope, wide()).await
        } else {
            st.open_contradictions(&scope, wide()).await
        }
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn tracks(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<TrackSummaryDto>>, ApiError> {
    let scope = q.scope();
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        let rows = st.tracks_overview(&scope).await?;
        Ok(whole(
            rows.into_iter()
                .map(|r| TrackSummaryDto {
                    name: r.name.as_str().to_owned(),
                    brief: r.brief.map(|b| b.to_string()),
                    last_handoff: r.handoff.as_ref().map(|(id, _)| id.to_string()),
                    last_handoff_at: r.handoff.map(|(_, at)| at),
                    handoffs: r.handoffs,
                    open_questions: r.open_questions,
                    last_write: r.last_write,
                })
                .collect(),
        ))
    })
    .await?;
    Ok(Json(p))
}

pub async fn track(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<TrackDto>, ApiError> {
    let scope = q.scope();
    let name = track_name(&raw)?;
    let notes = s
        .store
        .track_notes(&scope, &name)
        .await?
        .ok_or_else(|| ApiError::missing(format!("no track {name}")))?;
    let directives = s
        .store
        .standing_directives(&scope, &name)
        .await?
        .into_iter()
        .map(|(id, text)| DirectiveDto {
            id: id.to_string(),
            track: name.as_str().to_owned(),
            text,
        })
        .collect();
    Ok(Json(TrackDto {
        name: name.as_str().to_owned(),
        open: notes.open,
        sections: notes
            .brief
            .as_ref()
            .map(|b| sections(&b.text).into_iter().map(Into::into).collect())
            .unwrap_or_default(),
        brief: notes.brief.map(Into::into),
        handoffs: notes.handoffs.into_iter().map(Into::into).collect(),
        closed_by: notes.closed_by.map(Into::into),
        directives,
    }))
}

/// An owed item's state, as the register names it, and what that state names.
fn owed_state(state: &OwedState) -> (&'static str, Vec<String>) {
    match state {
        OwedState::Open => ("open", vec![]),
        OwedState::Returned { track } => ("returned", vec![track.clone()]),
        OwedState::OnTrack { tracks } => ("on-track", tracks.clone()),
        OwedState::Waiting { on } => ("waiting", on.clone()),
        OwedState::Done { by, commit, .. } => (
            "done",
            std::iter::once(by.to_string())
                .chain(commit.iter().map(|c| c.commit.clone()))
                .collect(),
        ),
        OwedState::Closed { by, reason } => (
            "closed",
            std::iter::once(by.to_string())
                .chain(reason.clone())
                .collect(),
        ),
        OwedState::Replaced { by, reason } => (
            "replaced",
            by.iter()
                .map(|n| format!("OW-{n}"))
                .chain(reason.clone())
                .collect(),
        ),
    }
}

fn owed_dto(i: vybelog_graph::owed::OwedItem) -> OwedDto {
    let (state, state_detail) = owed_state(&i.state);
    OwedDto {
        n: i.n,
        ow: format!("OW-{}", i.n),
        id: i.id.to_string(),
        text: i.text,
        areas: i.areas,
        trigger: i.trigger,
        state: state.to_owned(),
        state_detail,
        tracks: i.tracks,
        left_by: i.left_by,
    }
}

pub async fn owed(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<OwedDto>>, ApiError> {
    let project = q.project()?.to_owned();
    let (state, track, area) = (q.state.clone(), q.track.clone(), q.area.clone());
    let words: Vec<String> =
        q.q.as_deref()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        let items = st.owed_items(&project, false).await?;
        Ok(whole(
            items
                .into_iter()
                .map(owed_dto)
                .filter(|o| state.as_deref().is_none_or(|w| o.state == w))
                .filter(|o| {
                    track
                        .as_deref()
                        .is_none_or(|t| o.tracks.iter().any(|x| x == t))
                })
                .filter(|o| {
                    area.as_deref()
                        .is_none_or(|a| o.areas.iter().any(|x| x == a))
                })
                .filter(|o| {
                    let text = o.text.to_lowercase();
                    words.iter().all(|w| text.contains(w))
                })
                .collect(),
        ))
    })
    .await?;
    Ok(Json(p))
}

pub async fn owed_item(
    State(s): State<ApiState>,
    Path(raw): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<OwedDto>, ApiError> {
    let project = q.project()?;
    let n: u32 = raw
        .trim_start_matches("OW-")
        .parse()
        .map_err(|_| ApiError::bad(format!("{raw:?} is not an owed item's number")))?;
    let item = s
        .store
        .owed_item(project, n, false)
        .await?
        .ok_or_else(|| ApiError::missing(format!("no OW-{n} in {project}")))?;
    Ok(Json(owed_dto(item)))
}

pub async fn pushes(
    State(s): State<ApiState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Page<PushDto>>, ApiError> {
    let scope = q.scope();
    let track = q.track.as_deref().map(track_name).transpose()?;
    let p = page(&s, q.cursor.as_deref(), q.limit, |st| async move {
        Ok(st
            .push_report(&scope, track.as_ref(), wide())
            .await?
            .pending)
    })
    .await?;
    Ok(Json(map_page(p)))
}

pub async fn branches(State(s): State<ApiState>) -> Result<Json<Vec<BranchDto>>, ApiError> {
    Ok(Json(
        s.store
            .branches()
            .await?
            .into_iter()
            .map(|b| BranchDto {
                name: b.name,
                ahead: b.ahead,
            })
            .collect(),
    ))
}

/// The caller `agent` would resolve to on a write, in `scope`.
async fn resolve(s: &ApiState, agent: &str, scope: &Scope) -> Result<Caller, ApiError> {
    let offered = Offered {
        agent: Some(agent),
        track: None,
        parts: None,
        session: None,
        server_agent: &s.server_agent,
    };
    Caller::resolve(offered, &s.store, scope, &s.bindings)
        .await
        .map_err(ApiError::bad)
}

pub async fn agent_track(
    State(s): State<ApiState>,
    Path(agent): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<AgentTrackDto>, ApiError> {
    let caller = resolve(&s, &agent, &q.scope()).await?;
    Ok(Json(AgentTrackDto {
        agent: caller.agent,
        role: caller.role,
        track: caller.track.map(|t| t.as_str().to_owned()),
        source: caller.track_source.as_str().to_owned(),
    }))
}

/// A page of rows as a page of their contract types.
fn map_page<T, U: From<T>>(p: Page<T>) -> Page<U> {
    Page {
        items: p.items.into_iter().map(Into::into).collect(),
        next: p.next,
        more_available: p.more_available,
        withheld: p.withheld,
        at: p.at,
    }
}
