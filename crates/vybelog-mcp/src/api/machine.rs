//! The machine, and the lock table (docs/08 §5.3).
//!
//! These read tier-0 where it lives, so they answer with the graph down. The one
//! write here changes machine policy, so it is recorded before it is made: the
//! table is checked by the lock crate's own parser, refused when the file changed
//! after the writer read it, written to a scratch file, recorded in the graph as a
//! decision with the old and new tables and the reason, and only then renamed
//! into place, whole. With the graph down the edit is refused and nothing is
//! written; a hand edit, or `vybelog lock check`, still works without it.

use std::path::Path;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use vybelog_core::nodes::{Decision, DecisionStatus};
use vybelog_graph::machine::{Owner, Tier0, locks, running};
use vybelog_lock::cpu::{self, CPU};
use vybelog_lock::hold::{self, HoldState, Row, Status};
use vybelog_lock::{RESOURCES_FILE, Resources};

use super::ApiState;
use super::model::*;

fn tier0(s: &ApiState) -> Result<&Tier0, ApiError> {
    s.tier0.as_deref().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no lock directory".to_owned(),
        )
    })
}

/// The content hash a write names; `none` for no file.
fn hash(text: Option<&str>) -> String {
    text.map_or_else(
        || "none".to_owned(),
        |t| blake3::hash(t.as_bytes()).to_hex().to_string(),
    )
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Waiting => "waiting",
        Status::Held => "held",
        Status::Dead => "dead",
        Status::Orphaned => "orphaned",
        Status::Unknown => "unknown",
    }
}

fn hold_dto(r: &Row, rows: &[Row]) -> HoldDto {
    let rec = &r.record;
    HoldDto {
        name: rec.name.clone(),
        holder: rec.holder.clone(),
        agent: rec.agent.clone(),
        track: rec.track.clone(),
        purpose: rec.purpose.clone(),
        weight: rec.weight,
        state: match rec.state {
            HoldState::Held => "held",
            _ => "waiting",
        }
        .to_owned(),
        status: status_word(r.status).to_owned(),
        since: rec.granted_at.unwrap_or(rec.requested_at).to_rfc3339(),
        expect_min: rec.expect_min,
        note: rec.note.clone(),
        flags: r.flags(rows),
    }
}

/// Each declared resource, with its use now.
fn resource_dtos(res: &Resources, rows: &[Row]) -> Vec<ResourceDto> {
    res.entries()
        .map(|(name, r)| {
            let held = hold::held_weight(rows, name);
            let live = |row: &&Row| row.record.name == name && row.status != Status::Dead;
            ResourceDto {
                name: name.to_owned(),
                capacity: r.capacity,
                unit: r.unit.clone(),
                check_available: r.check_available,
                reserve: r.reserve,
                held,
                free: r.capacity.saturating_sub(held),
                over: held.saturating_sub(r.capacity),
                queued: rows
                    .iter()
                    .filter(live)
                    .filter(|row| row.record.state != HoldState::Held)
                    .count(),
                holders: rows
                    .iter()
                    .filter(live)
                    .filter(|row| row.record.state == HoldState::Held)
                    .map(|row| row.record.agent.clone())
                    .collect(),
            }
        })
        .collect()
}

fn cpu_dto(res: &Resources) -> Option<CpuDto> {
    let r = res.get(CPU)?;
    Some(CpuDto {
        pool: r.cpus.clone(),
        reserved: r.reserved.clone(),
        cores: r
            .topology
            .as_ref()
            .map(|t| t.cores().to_vec())
            .unwrap_or_default(),
        max_temp_c: r.max_temp_c,
        temp_c: cpu::package_temp_c(),
    })
}

/// What `new` would do to the holds and requests in `rows`.
fn effect(new: &Resources, rows: &[Row]) -> Vec<EffectDto> {
    let mut names: Vec<String> = new.entries().map(|(n, _)| n.to_owned()).collect();
    for r in rows {
        if r.status != Status::Dead && !names.contains(&r.record.name) {
            names.push(r.record.name.clone());
        }
    }
    let mut out = Vec::new();
    for name in names {
        // A name the new table does not declare is exclusive: a capacity of one.
        let capacity = new.get(&name).map_or(1, |r| r.capacity);
        let held = hold::held_weight(rows, &name);
        let (mut could, mut never) = (Vec::new(), Vec::new());
        for r in rows.iter().filter(|r| {
            r.record.name == name && r.record.state != HoldState::Held && r.status != Status::Dead
        }) {
            let who = format!("{} ({} of {})", r.record.agent, r.record.weight, name);
            if hold::validate_range(new, &name, r.record.min, r.record.weight).is_err() {
                never.push(who);
            } else if r.record.weight <= capacity.saturating_sub(held) {
                could.push(who);
            }
        }
        let over = held.saturating_sub(capacity);
        if over > 0 || !could.is_empty() || !never.is_empty() {
            out.push(EffectDto {
                name,
                held,
                capacity,
                over,
                could_grant: could,
                never,
            });
        }
    }
    out
}

pub async fn machine(State(s): State<ApiState>) -> Result<Json<MachineDto>, ApiError> {
    let t0 = tier0(&s)?.clone();
    let dto = tokio::task::spawn_blocking(move || {
        let dir = t0.locks.dir().to_path_buf();
        let rows = hold::rows(&dir);
        let owner = Owner::default();
        let res = Resources::load(&dir).unwrap_or_default();
        let summaries = res
            .entries()
            .filter(|(n, _)| *n != CPU)
            .filter_map(|(n, _)| locks::summary(&dir, n))
            .collect();
        MachineDto {
            holds: rows.iter().map(|r| hold_dto(r, &rows)).collect(),
            lines: locks::lines(&t0, &owner)
                .into_iter()
                .map(|l| l.text)
                .collect(),
            running: running::lines(&t0, &owner, &|_| true)
                .into_iter()
                .map(|l| l.text)
                .collect(),
            summaries,
            lock_dir: dir.display().to_string(),
            running_dir: Some(t0.running.dir().display().to_string()),
        }
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(dto))
}

pub async fn resources(State(s): State<ApiState>) -> Result<Json<ResourcesDto>, ApiError> {
    let t0 = tier0(&s)?;
    let dir = t0.locks.dir();
    let path = dir.join(RESOURCES_FILE);
    let text = std::fs::read_to_string(&path).ok();
    let (res, problem) = match Resources::load(dir) {
        Ok(r) => (r, None),
        Err(why) => (Resources::default(), Some(why)),
    };
    let rows = hold::rows(dir);
    Ok(Json(ResourcesDto {
        source: if text.is_some() { "file" } else { "built-in" }.to_owned(),
        path: path.display().to_string(),
        hash: hash(text.as_deref()),
        text,
        builtin_text: vybelog_lock::BUILTIN_TOML.to_owned(),
        problem,
        resources: resource_dtos(&res, &rows),
        cpu: cpu_dto(&res),
        described: res.describe(),
        lock_dir: dir.display().to_string(),
        running_dir: Some(t0.running.dir().display().to_string()),
    }))
}

#[derive(Debug, Deserialize)]
pub struct CheckBody {
    pub text: String,
}

fn parse(text: &str) -> Result<Resources, ApiError> {
    Resources::parse(text).map_err(|why| ApiError(StatusCode::UNPROCESSABLE_ENTITY, why))
}

pub async fn check(
    State(s): State<ApiState>,
    Json(body): Json<CheckBody>,
) -> Result<Json<CheckDto>, ApiError> {
    let t0 = tier0(&s)?;
    let new = parse(&body.text)?;
    let rows = hold::rows(t0.locks.dir());
    Ok(Json(CheckDto {
        resources: resource_dtos(&new, &rows),
        cpu: cpu_dto(&new),
        described: new.describe(),
        effect: effect(&new, &rows),
    }))
}

#[derive(Debug, Deserialize)]
pub struct WriteBody {
    pub text: String,
    /// The hash the table was read at.
    pub if_match: String,
    pub reason: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct WriteQuery {
    pub project: Option<String>,
}

pub async fn write(
    State(s): State<ApiState>,
    Query(q): Query<WriteQuery>,
    headers: HeaderMap,
    Json(body): Json<WriteBody>,
) -> Result<Json<WriteDto>, ApiError> {
    let t0 = tier0(&s)?;
    let dir = t0.locks.dir();
    let path = dir.join(RESOURCES_FILE);
    let current = std::fs::read_to_string(&path).ok();
    if body.if_match != hash(current.as_deref()) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the lock table changed after it was read: read it again".to_owned(),
        ));
    }
    let new = parse(&body.text)?;
    let reason = body.reason.trim();
    if reason.is_empty() {
        return Err(ApiError::bad("an edit to the lock table needs a reason"));
    }
    let rows = hold::rows(dir);
    let effect = effect(&new, &rows);

    // The scratch file first, so that the edit recorded is one that can be made.
    let scratch = dir.join(format!("{RESOURCES_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&scratch, &body.text).map_err(|e| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("writing {}: {e}", scratch.display()),
        )
    })?;
    let record = recorded_edit(
        &s,
        current.as_deref(),
        &body.text,
        reason,
        &effect,
        q.project.as_deref(),
        &headers,
    )
    .await;
    let decision = match record {
        Ok(id) => id,
        Err(e) => {
            let _ = std::fs::remove_file(&scratch);
            return Err(e);
        }
    };
    std::fs::rename(&scratch, &path).map_err(|e| {
        let _ = std::fs::remove_file(&scratch);
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{decision} records the edit, but the table was not replaced: {e}"),
        )
    })?;
    Ok(Json(WriteDto {
        decision,
        hash: hash(Some(&body.text)),
        effect,
    }))
}

/// The edit as a decision: the old and new tables, the reason,
/// and its effect when it was made, attributed to the person the request names.
async fn recorded_edit(
    s: &ApiState,
    old: Option<&str>,
    new: &str,
    reason: &str,
    effect: &[EffectDto],
    project: Option<&str>,
    headers: &HeaderMap,
) -> Result<String, ApiError> {
    let mut text = format!(
        "resources.toml changed: {reason}\n\nwas:\n{}\nnow:\n{}",
        old.unwrap_or("(no file: the built-in table)\n"),
        new
    );
    for e in effect {
        text.push_str(&format!(
            "\n{}: {} held against a capacity of {}{}{}{}",
            e.name,
            e.held,
            e.capacity,
            if e.over > 0 {
                format!(", {} over", e.over)
            } else {
                String::new()
            },
            if e.could_grant.is_empty() {
                String::new()
            } else {
                format!("; grants {}", e.could_grant.join(", "))
            },
            if e.never.is_empty() {
                String::new()
            } else {
                format!("; ends {}", e.never.join(", "))
            },
        ));
    }
    let id = s
        .store
        .put_decision(&Decision {
            text,
            rationale: reason.to_owned(),
            status: DecisionStatus::Accepted,
        })
        .await
        .map_err(|e| {
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("an edit to the lock table is recorded in the graph first, and the graph refused it: {e}"),
            )
        })?;
    let agent = headers
        .get(crate::caller::declared::AGENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .unwrap_or(&s.server_agent)
        .to_owned();
    let _ = s
        .server
        .record_provenance(&s.store, &id, &agent, project, None, None)
        .await;
    Ok(id.to_string())
}

/// The agent's holdings now, by name, for the status item.
pub fn held_by(dir: &Path, agent: &str) -> Vec<String> {
    hold::rows(dir)
        .into_iter()
        .filter(|r| {
            r.record.agent == agent && r.record.state == HoldState::Held && r.status != Status::Dead
        })
        .map(|r| r.record.name)
        .collect()
}
