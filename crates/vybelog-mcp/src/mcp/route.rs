//! `remember` kind `outcome` and `recall(query="route")` (docs/06 §8).
//!
//! The rule table, the routing and the recording are `vybelog_graph::routing`;
//! this only reads the request and words the reply.

use vybelog_graph::Budget;
use vybelog_graph::resume::unbriefed;
use vybelog_graph::routing::TableRouter;

use super::{Env, Reply};
use crate::render;
use crate::tools::{RecallRequest, RememberRequest};

/// The reply of `recall(query="route")` is at most this many tokens.
const ROUTE_TOKENS: usize = 600;

fn value<'a>(req: &'a RememberRequest, key: &str) -> Option<&'a str> {
    req.config_values
        .get(key)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
}

/// The table router the server was built with, or the default one.
fn table_of(env: &Env<'_>) -> TableRouter {
    env.router
        .and_then(|r| r.table())
        .cloned()
        .unwrap_or_else(TableRouter::from_env)
}

/// Record how a finished step went.
///
/// `config_values` carries `harness` and `model` (and `effort` where there was
/// one); `rule` there names the rule that routed the step, where it is not the
/// track's current one. `measures` are the step's numbers, and `text` its
/// one-line verdict. Everything that can be refused is refused before the
/// first insert.
pub async fn write_outcome(env: &Env<'_>, req: &RememberRequest) -> Reply {
    let Some(track) = env.caller.track.clone() else {
        return Err(
            "an outcome is how a step of a track went, and no track was found: pass `track`, or \
             write as the spawn an open track's brief names. recall(query=\"tracks\") \
             lists the open ones."
                .to_string(),
        );
    };
    let (Some(harness), Some(model)) = (value(req, "harness"), value(req, "model")) else {
        return Err(
            "an outcome needs `config_values` harness and model (and effort, where the step had \
             one): the configuration the step ran under. Nothing was written."
                .to_string(),
        );
    };
    if !req.links.is_empty() {
        return Err(
            "an outcome takes no `links`: it is linked to its step, its configuration \
                    and its rule's claim by itself"
                .to_string(),
        );
    }
    let verdict = req.text.trim();
    let (recorded, rule) = table_of(env)
        .record_outcome(
            env.store,
            env.scope,
            &track,
            &env.caller.agent,
            harness,
            model,
            value(req, "effort"),
            verdict,
            &req.measures,
            value(req, "rule"),
        )
        .await?;

    let mut out = String::new();
    if env.project.is_none() {
        out.push_str(
            "NOT IN ANY PROJECT: this write has no project, so project-scoped reads will not \
             find it. Use the project's endpoint (/mcp/<project>).\n",
        );
    }
    out.push_str(&format!(
        "{}  outcome {} for the step of track {track} ({})\n",
        recorded.experiment,
        if recorded.added_to_step {
            "added"
        } else {
            "written"
        },
        env.caller.track_source.as_str(),
    ));
    out.push_str(&format!(
        "  under {} ({harness} / {model}{})\n",
        recorded.config,
        value(req, "effort")
            .map(|e| format!(" / {e}"))
            .unwrap_or_default()
    ));
    for (metric, id) in &recorded.measurements {
        out.push_str(&format!("  yields {id} ({metric}, n=1)\n"));
    }
    out.push_str(&format!(
        "  tests {}: rule {rule} now measures {} step(s), {} passed first time\n",
        recorded.claim, recorded.n, recorded.passed
    ));
    if let Some(old) = &recorded.superseded {
        out.push_str(&format!("  superseded {old}\n"));
    }
    if recorded.n < 5 {
        out.push_str(
            "  the rule still rests on fewer than 5 runs: recall(query=\"weak\") lists it\n",
        );
    }
    Ok(out)
}

/// `recall(query="route")`: the route of the track's next step.
pub async fn route(env: &Env<'_>, req: &RecallRequest) -> Reply {
    let Some(track) = env.caller.track.clone() else {
        return Err(
            "route is for a track's next step and none was found: pass `track`, or \
                    write as the spawn an open track's brief names. \
                    recall(query=\"tracks\") lists the open ones."
                .to_string(),
        );
    };
    let _ = req;
    let route = match env.router.filter(|r| r.table().is_none()) {
        Some(other) => other.route(env.store, env.scope, &track).await,
        None => {
            table_of(env)
                .route_track(env.store, env.scope, &track)
                .await
        }
    }
    .map_err(|e| e.to_string())?;
    let Some(route) = route else {
        return Err(unbriefed(env.store, env.scope, &track).await);
    };
    Ok(render::clamp(route.text(&track), Budget::new(ROUTE_TOKENS)))
}
