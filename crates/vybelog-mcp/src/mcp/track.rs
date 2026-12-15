//! `remember` kinds `brief`, `handoff`, `close`, and the `resume` and
//! `tracks` reads (docs/06 §3 and §4).
//!
//! A write here makes its Run with `crate::server::new_run`, passing the
//! caller's track and the matching `RunMark`: the Run is where a note's track
//! lives. The server writes the `supersedes` edges that keep one brief and one
//! handoff standing; the reads that find them are `vybelog_graph::tracks`.

use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::{ClaimKind, NodeType};
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, RunMark,
};
use vybelog_core::track::TrackName;
use vybelog_graph::resume::{resume_track, unbriefed};
use vybelog_graph::tracks::{scope_words, tracks_text};
use vybelog_graph::{Budget, GraphStore};

use super::{Env, Reply};
use crate::clock;
use crate::server::new_run;
use crate::tools::{RecallRequest, RememberRequest, Remembered};

/// What a handoff or a brief of a track is called in a refusal.
fn mark_of(kind: Remembered) -> Option<RunMark> {
    match kind {
        Remembered::Brief => Some(RunMark::Brief),
        Remembered::Handoff => Some(RunMark::Handoff),
        Remembered::Close => Some(RunMark::Close),
        _ => None,
    }
}

/// Write a brief, a handoff or a close.
///
/// Everything that can be refused is refused before the first insert: a note
/// written and then found to belong to nothing could not be taken back.
pub async fn write(env: &Env<'_>, kind: Remembered, req: &RememberRequest) -> Reply {
    let Some(mark) = mark_of(kind) else {
        return Err("served by its own module".to_string());
    };
    let text = req.text.trim();
    if text.is_empty() {
        return Err("`text` is empty: there is nothing to remember.".to_string());
    }
    let caller = env.caller;
    let Some(track) = caller.track.clone() else {
        return Err(format!(
            "a {} belongs to a track and none was found: pass `track` (lowercase letters, digits \
             and `-`, with `/` for a step of a larger track), or write it as the spawn an open \
             track's brief names. recall(query=\"tracks\") lists the open ones.",
            kind.as_str()
        ));
    };
    let rationale = req
        .rationale
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    if matches!(kind, Remembered::Brief | Remembered::Close) && rationale.is_none() {
        return Err(format!(
            "a {} is a decision and needs `rationale`: what it opens or closes, and why.",
            kind.as_str()
        ));
    }

    let notes = env
        .store
        .track_notes(env.scope, &track)
        .await
        .map_err(|e| e.to_string())?;
    match (kind, &notes) {
        (Remembered::Handoff | Remembered::Close, None) => {
            return Err(format!(
                "no track {track} has been briefed in {}, so there is nothing to {}. A brief opens \
                 it: remember(kind=\"brief\", track=\"{track}\", text, rationale).",
                scope_words(env.scope),
                if kind == Remembered::Close {
                    "close"
                } else {
                    "hand off"
                },
            ));
        }
        (Remembered::Handoff | Remembered::Close, Some(n)) if !n.open => {
            let by = n.closed_by.as_ref().map(|c| c.id.to_string());
            return Err(format!(
                "track {track} is closed{}. {}",
                by.map(|b| format!(" by {b}")).unwrap_or_default(),
                if kind == Remembered::Handoff {
                    "A handoff to a closed track is refused; a new brief reopens it: \
                     remember(kind=\"brief\", ...). If the closing was a mistake, retract it."
                } else {
                    "There is nothing left to close."
                }
            ));
        }
        _ => {}
    }
    let config_id = if kind == Remembered::Handoff {
        Some(resolve_config(env.store, req).await?)
    } else {
        None
    };

    // The Run first: a Run no note points to is harmless, a note without its
    // Run belongs to no track.
    let run = new_run(
        env.store,
        &caller.agent,
        env.project,
        Some(track.as_str()),
        Some(mark),
    )
    .await
    .map_err(|e| format!("nothing was written: {e}"))?;

    let id = match kind {
        Remembered::Handoff => {
            env.store
                .put_claim(&Claim {
                    text: text.to_owned(),
                    kind: ClaimKind::Finding,
                    status: ClaimStatus::Active,
                    config_id: config_id.clone().expect("a handoff has a configuration"),
                    confidence: Confidence {
                        n: req.n,
                        metric: req.metric.clone(),
                        value: req.value,
                        sigma: req.sigma,
                        method: req.method.clone(),
                    },
                })
                .await
        }
        _ => {
            env.store
                .put_decision(&Decision {
                    text: text.to_owned(),
                    rationale: rationale.unwrap_or_default().to_owned(),
                    status: DecisionStatus::Accepted,
                })
                .await
        }
    }
    .map_err(|e| e.to_string())?;
    env.store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .map_err(|e| {
            format!(
                "{id} was written but could not be attached to track {track}: {e}. Write the \
                 same text again to retry; the same text is the same node."
            )
        })?;

    // The track's state changed: what the server remembers about roles and
    // bindings is stale (a close ends every binding to it).
    if kind == Remembered::Close {
        env.bindings.track_closed(&track);
    } else {
        env.bindings.track_changed();
    }

    let mut out = String::new();
    if env.project.is_none() {
        out.push_str(
            "NOT IN ANY PROJECT: this write has no project, so project-scoped reads of tracks will \
             not find it. Use the project's endpoint (/mcp/<project>).\n",
        );
    }
    out.push_str(&format!("{id}  {} written", kind.as_str()));
    if let Some(cfg) = &config_id {
        out.push_str(&format!(" under {cfg}"));
    }
    out.push('\n');
    out.push_str(&format!("  produced-by {run} ({})\n", caller.agent));
    out.push_str(&format!(
        "  track {track} ({})\n",
        caller.track_source.as_str()
    ));

    // What this note replaces.
    let (replaced, reason): (Vec<NodeId>, String) = match (kind, &notes) {
        (Remembered::Brief, Some(n)) => {
            out.push_str(if n.open {
                "  rebrief: the track was open\n"
            } else {
                "  the track was closed, and this brief reopens it\n"
            });
            (
                n.brief.iter().map(|b| b.id.clone()).collect(),
                format!("rebriefed: track {track}"),
            )
        }
        (Remembered::Brief, None) => {
            out.push_str("  opened track\n");
            (Vec::new(), String::new())
        }
        (Remembered::Handoff, Some(n)) => (
            n.handoffs.iter().map(|h| h.id.clone()).collect(),
            format!("next handoff: track {track}"),
        ),
        _ => (Vec::new(), String::new()),
    };
    for old in replaced {
        if old == id {
            out.push_str(&format!(
                "  {old} is this very text, already standing: nothing superseded\n"
            ));
            continue;
        }
        match env
            .store
            .link(EdgeType::Supersedes, &id, &old, Some(&reason))
            .await
        {
            Ok(_) => out.push_str(&format!("  superseded {old} ({reason})\n")),
            Err(e) => out.push_str(&format!(
                "  could not supersede {old}: {e}. Both stand until you link them.\n"
            )),
        }
    }
    if kind == Remembered::Close {
        out.push_str("  closed; a new brief reopens it\n");
    }
    if let Some(time) = [Some(text), rationale, req.method.as_deref()]
        .into_iter()
        .flatten()
        .find_map(clock::clock_time)
    {
        out.push_str(&format!(
            "  note: \"{time}\" reads as a clock time. The server records when each node is \
             written and reads show it; a time in the text is a guess that goes stale. Say how \
             long, or cite the node.\n"
        ));
    }
    for spec in &req.links {
        let line = match env.store.resolve_owed(env.project, &spec.to).await {
            Err(e) => format!("link refused: {e}"),
            Ok(to) => {
                let etype = spec.edge.into();
                match env
                    .store
                    .link(etype, &id, &to, spec.reason.as_deref().map(str::trim))
                    .await
                {
                    Ok(_) => format!("linked: {id} --{etype}--> {to}"),
                    Err(e) => format!("link refused: {e}"),
                }
            }
        };
        out.push_str(&format!("  {line}\n"));
    }
    Ok(out)
}

/// The configuration a handoff holds under, as `remember` resolves one.
async fn resolve_config(store: &GraphStore, req: &RememberRequest) -> Result<NodeId, String> {
    fn given(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    if let Some(raw) = given(&req.config_id) {
        let id = NodeId::parse(raw).map_err(|e| e.to_string())?;
        id.expect_type(NodeType::Config)
            .map_err(|e| e.to_string())?;
        let found: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM `node` WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(store.pool())
            .await
            .map_err(|e| e.to_string())?;
        if found.is_none() {
            return Err(format!(
                "no Config {id} exists. Pass `config_name` and `config_values` to create one."
            ));
        }
        return Ok(id);
    }
    let Some(name) = given(&req.config_name) else {
        return Err(
            "a handoff states what holds now, so it needs the configuration it holds under \
             (repository, branch, commit): pass `config_id` for an existing Config, or \
             `config_name` and `config_values` to create one."
                .to_string(),
        );
    };
    store
        .put_config(&Config {
            name: name.to_owned(),
            values: req
                .config_values
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
        .await
        .map_err(|e| e.to_string())
}

/// `recall(query="resume")`: where to start on a track (docs/06 §4).
///
/// The track is the caller's, so an explicit `track` wins. With none,
/// the open tracks are listed, so an agent told nothing can see what it could
/// resume. A caller that is not a main session is bound to the track it
/// resumed, for as long as the server runs: its later writes without `track`
/// attach there.
pub async fn resume(env: &Env<'_>, req: &RecallRequest) -> Reply {
    let budget = req
        .max_tokens
        .map_or(Budget::new(4_000), |n| Budget::new(n.clamp(1_000, 8_000)));
    let Some(track) = env.caller.track.clone() else {
        let list = tracks_text(env.store, env.scope, None, env.machine, budget)
            .await
            .map_err(|e| e.to_string())?;
        return Ok(format!(
            "You are in no track: pass `track`, or write as the spawn an open \
             track's brief names.\n{list}"
        ));
    };
    let text = resume_track(
        env.store,
        env.scope,
        &track,
        env.machine,
        env.router,
        budget,
    )
    .await
    .map_err(|e| e.to_string())?;
    let Some(text) = text else {
        // A track nobody briefed is most likely a mistyped name: not bound.
        return Err(unbriefed(env.store, env.scope, &track).await);
    };
    // A caller that declared nothing carries the server's own name, shared by
    // every such session: only a name of its own (a hook's `role@id`, or an
    // identity declared in the URL) is one agent.
    if env.caller.agent != env.server_agent {
        env.bindings.bind(
            &env.caller.agent,
            env.caller.harness.as_ref(),
            track.clone(),
        );
        return Ok(format!(
            "{text}you are bound to track {track}: your writes without `track` attach there.\n"
        ));
    }
    Ok(text)
}

/// `recall(query="tracks")`: the open tracks of the project, or with `track`
/// that track's history.
pub async fn tracks(env: &Env<'_>, req: &RecallRequest) -> Reply {
    let asked = req
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let track = match asked {
        Some(raw) => Some(TrackName::parse(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    tracks_text(
        env.store,
        env.scope,
        track.as_ref(),
        env.machine,
        env.budget,
    )
    .await
    .map_err(|e| e.to_string())
}
