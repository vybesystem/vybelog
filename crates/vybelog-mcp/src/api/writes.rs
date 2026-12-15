//! The API's writes (docs/08 §4.3): what a person does from the interface.
//!
//! Each graph write runs the code of the tool that would make it, `remember`,
//! `link` or `branch`, on a call that names the project's endpoint and the
//! person, so it is that tool's write: the same nodes and edges, the same
//! attribution through a run, and the same refusals in the same words. The
//! owed register's writes are the tool writes docs/07 names for them: a brief's
//! `takes` link, a claim that supersedes the item, a decision that retracts it.
//!
//! Lock release and break act on the lock directory as `vybelog lock` does.
//! Every write names its writer in `X-Vybelog-Agent`; the guard has already
//! refused one that a web page could send.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};
use vybelog_core::track::TrackName;
use vybelog_graph::Scope;
use vybelog_graph::machine::locks;
use vybelog_lock::hold;

use super::ApiState;
use super::model::*;
use crate::caller::declared::AGENT_HEADER;
use crate::server::Call;
use crate::tools::{BranchAction, BranchRequest, LinkRequest, RememberRequest};

#[derive(Debug, Default, Deserialize)]
pub struct WriteQuery {
    pub project: Option<String>,
}

/// The person a write is attributed to: the request must name one.
fn person(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get(AGENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            ApiError::bad(format!(
                "a write from the interface names its writer in {AGENT_HEADER}"
            ))
        })
}

/// The request a tool call to the project's endpoint, by `person`, would be.
fn parts(project: Option<&str>, person: &str) -> Result<Parts, ApiError> {
    let uri = match project {
        Some(p) => format!("/mcp/{p}"),
        None => "/mcp".to_owned(),
    };
    let (parts, ()) = axum::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header(AGENT_HEADER, person)
        .body(())
        .map_err(|e| ApiError::bad(format!("not a project name: {e}")))?
        .into_parts();
    Ok(parts)
}

/// A tool request from the API's body, with the person as its writer.
fn request<T: serde::de::DeserializeOwned>(mut args: Value, person: &str) -> Result<T, ApiError> {
    if let Value::Object(map) = &mut args {
        map.insert("agent".to_owned(), json!(person));
    }
    serde_json::from_value(args).map_err(|e| ApiError::bad(e.to_string()))
}

/// A tool's answer as the API's: its text and the node it wrote, or its
/// refusal, word for word.
fn answer(result: Result<CallToolResult, McpError>) -> Result<Json<WrittenDto>, ApiError> {
    let result = result.map_err(|e| {
        let status = if e.code == ErrorCode::INVALID_PARAMS {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        ApiError(status, e.message.to_string())
    })?;
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    if result.is_error == Some(true) {
        return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, text));
    }
    let id = first_id(&text);
    Ok(Json(WrittenDto { id, text }))
}

/// The first node id in a tool's text: the node the write made.
fn first_id(text: &str) -> Option<String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .find(|w| {
            w.len() == 16
                && w.as_bytes()[3] == b'-'
                && w[..3].bytes().all(|b| b.is_ascii_lowercase())
                && w[4..]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        .map(str::to_owned)
}

async fn remember(
    s: &ApiState,
    project: Option<&str>,
    person: &str,
    args: Value,
) -> Result<Json<WrittenDto>, ApiError> {
    let req: RememberRequest = request(args, person)?;
    let parts = parts(project, person)?;
    answer(s.server.remember_in(req, &Call::api(&parts)).await)
}

async fn link(
    s: &ApiState,
    project: Option<&str>,
    person: &str,
    args: Value,
) -> Result<Json<WrittenDto>, ApiError> {
    let req: LinkRequest = request(args, person)?;
    let parts = parts(project, person)?;
    answer(s.server.link_in(req, &Call::api(&parts)).await)
}

#[derive(Debug, Deserialize)]
pub struct AnswerBody {
    pub question: String,
    pub text: String,
    /// `decision` (the default) or `claim`.
    pub kind: Option<String>,
    pub rationale: Option<String>,
    pub config_name: Option<String>,
    #[serde(default)]
    pub config_values: BTreeMap<String, String>,
}

/// An answer to a question: `remember` with an `answers` link.
pub async fn answer_question(
    State(s): State<ApiState>,
    Query(q): Query<WriteQuery>,
    headers: HeaderMap,
    Json(b): Json<AnswerBody>,
) -> Result<Json<WrittenDto>, ApiError> {
    let person = person(&headers)?;
    let mut args = json!({
        "kind": b.kind.as_deref().unwrap_or("decision"),
        "text": b.text,
        "links": [{"edge": "answers", "to": b.question}],
    });
    if let Some(r) = b.rationale {
        args["rationale"] = json!(r);
    }
    if let Some(n) = b.config_name {
        args["config_name"] = json!(n);
        args["config_values"] = json!(b.config_values);
    }
    remember(&s, q.project.as_deref(), &person, args).await
}

#[derive(Debug, Deserialize)]
pub struct DirectiveBody {
    pub track: String,
    pub text: String,
    pub rationale: String,
}

/// A directive to a track's agents: `remember(kind="directive")`.
pub async fn directive(
    State(s): State<ApiState>,
    Query(q): Query<WriteQuery>,
    headers: HeaderMap,
    Json(b): Json<DirectiveBody>,
) -> Result<Json<WrittenDto>, ApiError> {
    let person = person(&headers)?;
    let args =
        json!({"kind": "directive", "track": b.track, "text": b.text, "rationale": b.rationale});
    remember(&s, q.project.as_deref(), &person, args).await
}

/// A node, with its configuration and its links: `remember`, as the tool takes it.
pub async fn node(
    State(s): State<ApiState>,
    Query(q): Query<WriteQuery>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> Result<Json<WrittenDto>, ApiError> {
    let person = person(&headers)?;
    remember(&s, q.project.as_deref(), &person, args).await
}

/// An edge, or the voiding of one: `link`, as the tool takes it.
pub async fn edge(
    State(s): State<ApiState>,
    Query(q): Query<WriteQuery>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> Result<Json<WrittenDto>, ApiError> {
    let person = person(&headers)?;
    link(&s, q.project.as_deref(), &person, args).await
}

#[derive(Debug, Default, Deserialize)]
pub struct OwedBody {
    /// `take`: the track whose standing brief takes the item.
    pub track: Option<String>,
    /// `done`: what was done.
    pub note: Option<String>,
    /// `done`: a claim already written that records the work.
    pub claim: Option<String>,
    /// `done`: the commit that did it.
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub commit: Option<String>,
    /// `close`: why it is closed without a build.
    pub reason: Option<String>,
}

/// The owed register's writes (docs/07), as the tools make them:
/// - `take`: the track's standing brief `takes` the item;
/// - `done`: a claim, or the one named, `supersedes` it;
/// - `close`: a decision `retracts` it, with the reason.
pub async fn owed(
    State(s): State<ApiState>,
    Path((item, action)): Path<(String, String)>,
    Query(q): Query<WriteQuery>,
    headers: HeaderMap,
    Json(b): Json<OwedBody>,
) -> Result<Json<WrittenDto>, ApiError> {
    let person = person(&headers)?;
    let project = q.project.as_deref();
    // The item first: an `OW-` number of no item is refused before anything is written.
    let id = s
        .store
        .resolve_owed(project, &item)
        .await
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    let label = if item.to_ascii_uppercase().starts_with("OW-") {
        item.to_ascii_uppercase()
    } else {
        id.to_string()
    };
    match action.as_str() {
        "take" => {
            let track = b.track.as_deref().map(str::trim).unwrap_or_default();
            let name = TrackName::parse(track)
                .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("track: {e}")))?;
            let scope = project.map_or_else(Scope::all, |p| Scope::project(p.to_owned()));
            let notes = s.store.track_notes(&scope, &name).await?;
            let brief = match notes {
                None => {
                    return Err(unprocessable(format!(
                        "no track {track} has been briefed here"
                    )));
                }
                Some(n) if !n.open => {
                    return Err(unprocessable(format!(
                        "track {track} is closed: a new brief reopens it, and can take the item"
                    )));
                }
                Some(n) => n.brief.ok_or_else(|| {
                    unprocessable(format!(
                        "track {track} has no standing brief to take the item"
                    ))
                })?,
            };
            link(
                &s,
                project,
                &person,
                json!({"edge": "takes", "from": brief.id.to_string(), "to": id.to_string()}),
            )
            .await
        }
        "done" => {
            let note = b.note.as_deref().map(str::trim).unwrap_or_default();
            let reason = if note.is_empty() {
                "done".to_owned()
            } else {
                format!("done: {note}")
            };
            if let Some(claim) = b.claim.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                return link(
                    &s,
                    project,
                    &person,
                    json!({"edge": "supersedes", "from": claim, "to": id.to_string(), "reason": reason}),
                )
                .await;
            }
            let mut values = BTreeMap::new();
            for (k, v) in [
                ("repo", &b.repo),
                ("branch", &b.branch),
                ("commit", &b.commit),
            ] {
                if let Some(v) = v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                    values.insert(k, v);
                }
            }
            let text = if note.is_empty() {
                format!("{label} done")
            } else {
                format!("{label} done: {note}")
            };
            remember(
                &s,
                project,
                &person,
                json!({"text": text, "config_name": vybelog_graph::owed::DONE_CONFIG, "config_values": values,
                       "links": [{"edge": "supersedes", "to": id.to_string(), "reason": reason}]}),
            )
            .await
        }
        "close" => {
            let reason = b.reason.as_deref().map(str::trim).unwrap_or_default();
            remember(
                &s,
                project,
                &person,
                json!({"kind": "decision", "text": format!("{label} closed without a build"), "rationale": reason,
                       "links": [{"edge": "retracts", "to": id.to_string(), "reason": reason}]}),
            )
            .await
        }
        other => Err(ApiError::missing(format!(
            "no owed action {other}: take, done or close"
        ))),
    }
}

fn unprocessable(why: String) -> ApiError {
    ApiError(StatusCode::UNPROCESSABLE_ENTITY, why)
}

/// A branch's writes brought into main: the `branch` tool's merge.
pub async fn merge(
    State(s): State<ApiState>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Json<WrittenDto>, ApiError> {
    person(&headers)?;
    answer(
        s.server
            .branch_in(BranchRequest {
                action: BranchAction::Merge,
                name: Some(name),
            })
            .await,
    )
}

#[derive(Debug, Default, Deserialize)]
pub struct ReleaseBody {
    pub name: Option<String>,
    pub holder: Option<String>,
    pub pid: Option<i32>,
    pub agent: Option<String>,
}

/// Holdings ended, as `vybelog lock release` ends them: those the body names.
pub async fn release(
    State(s): State<ApiState>,
    headers: HeaderMap,
    Json(b): Json<ReleaseBody>,
) -> Result<Json<ReleasedDto>, ApiError> {
    person(&headers)?;
    let t0 = s.tier0.clone().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no lock directory".to_owned(),
        )
    })?;
    if b.name.is_none() && b.holder.is_none() && b.pid.is_none() && b.agent.is_none() {
        return Err(ApiError::bad(
            "say what to release: a name, a holder, a pid or an agent",
        ));
    }
    let gone = tokio::task::spawn_blocking(move || {
        hold::release(t0.locks.dir(), |r| {
            b.name.as_ref().is_none_or(|n| &r.name == n)
                && b.holder.as_ref().is_none_or(|h| &r.holder == h)
                && b.pid.is_none_or(|p| r.pid() == p)
                && b.agent.as_ref().is_none_or(|g| &r.agent == g)
        })
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(ReleasedDto {
        released: gone.iter().map(|r| r.describe()).collect(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct BreakBody {
    pub name: String,
    #[serde(default)]
    pub force: bool,
}

/// A lock's holders cut off, as `vybelog lock break` cuts them off. Without
/// `force` it only says whom it would cut off, so the interface can ask first.
pub async fn break_lock(
    State(s): State<ApiState>,
    headers: HeaderMap,
    Json(b): Json<BreakBody>,
) -> Result<Json<BrokenDto>, ApiError> {
    person(&headers)?;
    let t0 = s.tier0.clone().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no lock directory".to_owned(),
        )
    })?;
    let broken =
        tokio::task::spawn_blocking(move || locks::break_lock(&t0.locks, &b.name, b.force))
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(BrokenDto {
        lines: broken.lines,
        refused: broken.refused,
        left_alone: broken.left_alone,
    }))
}
