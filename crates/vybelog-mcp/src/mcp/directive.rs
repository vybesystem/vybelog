//! `remember` kind `directive` (docs/06 §9.2): a decision addressed to a track.
//!
//! "Pause", "re-read your brief" and the like are recorded, not mailed: the
//! durable record of what each agent was told is the point. Delivery is not
//! here. The server shows a standing directive on every call of a track agent
//! ([`lines_for`]) until the track writes its next handoff, and `resume` shows
//! it too. Superseding or retracting the directive lifts it.

use vybelog_core::EdgeType;
use vybelog_core::nodes::{Decision, DecisionStatus, RunMark};
use vybelog_core::track::TrackName;
use vybelog_graph::{GraphStore, Scope};

use super::{Env, Reply};
use crate::caller::TrackSource;
use crate::clock;
use crate::server::new_run;
use crate::tools::RememberRequest;

/// Most directives named on a call.
const MAX_SHOWN: usize = 2;
/// Most further directives named by id on the line after them.
const MAX_NAMED: usize = 3;
/// The longest a directive is quoted on a call.
const QUOTE_CHARS: usize = 200;

/// Write an instruction addressed to a track.
///
/// The track must be named by the call (`track`): a directive follows the
/// track it is addressed to, and a coordinator whose own role happens to match
/// a track would otherwise address itself. Everything that can be refused is
/// refused before the first insert.
pub async fn write(env: &Env<'_>, req: &RememberRequest) -> Reply {
    let text = req.text.trim();
    if text.is_empty() {
        return Err("`text` is empty: there is nothing to say to the track.".to_string());
    }
    let rationale = req
        .rationale
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| {
            "a directive is a decision and needs `rationale`: why the track is told this."
                .to_string()
        })?;
    let (Some(track), TrackSource::Explicit) = (env.caller.track.clone(), env.caller.track_source)
    else {
        return Err(
            "a directive is addressed to a track and none was named: pass `track` (the track the \
             instruction is for). recall(query=\"tracks\") lists the open ones."
                .to_string(),
        );
    };
    let notes = env
        .store
        .track_notes(env.scope, &track)
        .await
        .map_err(|e| e.to_string())?;
    let Some(notes) = notes else {
        return Err(format!(
            "no track {track} has been briefed here, so nobody would read a directive to it. \
             Check the name: recall(query=\"tracks\") lists the open ones."
        ));
    };
    // Nobody reads a closed track's directives (docs/06 §3.2): refused before
    // anything is written, naming the closing.
    if !notes.open {
        let by = notes
            .closed_by
            .as_ref()
            .map(|c| format!(" by {}", c.id))
            .unwrap_or_default();
        return Err(format!(
            "track {track} is closed{by}, so a directive to it is refused: no agent of it \
             would read one. A new brief reopens it: remember(kind=\"brief\", track=\"{track}\", \
             ...). If the closing was a mistake, retract it."
        ));
    }

    let run = new_run(
        env.store,
        &env.caller.agent,
        env.project,
        Some(track.as_str()),
        Some(RunMark::Directive),
    )
    .await
    .map_err(|e| format!("nothing was written: {e}"))?;
    let id = env
        .store
        .put_decision(&Decision {
            text: text.to_owned(),
            rationale: rationale.to_owned(),
            status: DecisionStatus::Accepted,
        })
        .await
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

    let mut out = String::new();
    if env.project.is_none() {
        out.push_str(
            "NOT IN ANY PROJECT: this write has no project, so project-scoped reads of tracks will \
             not find it. Use the project's endpoint (/mcp/<project>).\n",
        );
    }
    out.push_str(&format!("{id}  directive written\n"));
    out.push_str(&format!("  produced-by {run} ({})\n", env.caller.agent));
    out.push_str(&format!(
        "  addressed to track {track}: its agents see it on each call until their next handoff; \
         supersede or retract {id} to lift it sooner\n"
    ));
    if let Some(time) = [Some(text), Some(rationale)]
        .into_iter()
        .flatten()
        .find_map(clock::clock_time)
    {
        out.push_str(&format!(
            "  note: \"{time}\" reads as a clock time; the server records when each node is \
             written. Say how long, or cite the node.\n"
        ));
    }
    Ok(out)
}

/// The lines every call of an agent in `track` starts with while a directive
/// stands: at most two, each the id and the first 200 characters. Empty when
/// none stands, and when the read fails, which is not a failed call.
pub async fn lines_for(store: &GraphStore, scope: &Scope, track: &TrackName) -> String {
    let (standing, capped) = store
        .standing_directives_capped(scope, track)
        .await
        .unwrap_or_default();
    let mut out = String::new();
    for (id, text) in standing.iter().take(MAX_SHOWN) {
        out.push_str(&format!(
            "DIRECTIVE {id} for track {track}, until your next handoff: {}\n",
            first_chars(text)
        ));
    }
    if standing.len() > MAX_SHOWN {
        // The third and later directives are named, not quoted: one line, a
        // few ids, then how many more.
        let rest = &standing[MAX_SHOWN..];
        let ids: Vec<String> = rest
            .iter()
            .take(MAX_NAMED)
            .map(|d| d.0.to_string())
            .collect();
        out.push_str(&format!("  and also {}", ids.join(", ")));
        if rest.len() > MAX_NAMED {
            out.push_str(&format!(" (+{} more)", rest.len() - MAX_NAMED));
        }
        out.push('\n');
    }
    if capped {
        out.push_str(&vybelog_graph::tracks::capped_note("directives"));
    }
    out
}

/// The first line of `text`, cut to the quote length.
fn first_chars(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= QUOTE_CHARS {
        return line.to_owned();
    }
    let head: String = line.chars().take(QUOTE_CHARS - 3).collect();
    format!("{head}...")
}
