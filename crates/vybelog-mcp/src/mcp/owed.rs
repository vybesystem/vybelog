//! The owed register's write (docs/07 §4.1): `remember(kind="owed")` records
//! an item in the caller's project and returns its `OW-<n>`.
//!
//! The item is a claim under a configuration the server makes for it, named
//! `owed`, from `config_values` `areas` and `trigger`. Its number is taken in
//! the same transaction as the claim (`GraphStore::record_owed`). Its links
//! are asserted after it, each reporting its own outcome, as `remember`'s are:
//! `derived-from` its sources, `waits-on` what it waits on, and `supersedes`
//! the items it replaces.

use vybelog_core::track::TrackName;
use vybelog_core::{EdgeType, Register, RegisterId};
use vybelog_graph::owed::{OwedDraft, OwedQuery};

use super::{Env, Reply};
use crate::render;
use crate::server::new_run;
use crate::tools::{RecallRequest, RememberRequest};

/// The `config_values` an owed item takes.
const KEYS: [&str; 2] = ["areas", "trigger"];

/// Record the item, then its provenance, then its links.
pub async fn write(env: &Env<'_>, req: &RememberRequest) -> Reply {
    let Some(project) = env.project else {
        return Err(
            "an owed item is numbered in its project, and this call names none: use the project's \
             endpoint, /mcp/<project>. Nothing was written."
                .into(),
        );
    };
    if req.config_id.is_some() || req.config_name.is_some() {
        return Err(
            "an owed item's configuration is made for it: pass `config_values` areas (the \
             repositories or areas it touches) and trigger, not `config_id` or `config_name`. \
             Nothing was written."
                .into(),
        );
    }
    if let Some(key) = req
        .config_values
        .keys()
        .find(|k| !KEYS.contains(&k.as_str()))
    {
        return Err(format!(
            "an owed item takes `config_values` areas and trigger only, not `{key}`. What it waits \
             on is a `waits-on` link; where it came from, a `derived-from` link. Nothing was \
             written."
        ));
    }
    let draft = OwedDraft {
        text: req.text.trim().to_owned(),
        areas: req
            .config_values
            .get("areas")
            .map(|a| a.split(',').map(str::to_owned).collect())
            .unwrap_or_default(),
        trigger: req.config_values.get("trigger").cloned(),
        extra: Vec::new(),
    };
    let rec = env
        .store
        .record_owed(project, &draft)
        .await
        .map_err(|e| format!("nothing was written: {e}"))?;
    let label = RegisterId::new(Register::Owed, rec.n);
    let mut out = if rec.new {
        format!(
            "{label}  {}  owed item recorded in project {project}\n",
            rec.id
        )
    } else {
        format!(
            "{label}  {}  already recorded in project {project}: the same text and scope are the \
             same item, and keep its id\n",
            rec.id
        )
    };

    let track = env.caller.track.as_ref().map(TrackName::as_str);
    let agent = env.caller.agent.as_str();
    match new_run(env.store, agent, Some(project), track, None).await {
        Ok(run) => match env
            .store
            .link(EdgeType::ProducedBy, &rec.id, &run, None)
            .await
        {
            Ok(_) => out.push_str(&format!("  produced-by {run} ({agent})\n")),
            Err(e) => out.push_str(&format!("  warning: provenance not linked ({e})\n")),
        },
        Err(e) => out.push_str(&format!("  warning: provenance not written ({e})\n")),
    }
    if let Some(t) = track {
        out.push_str(&format!(
            "  track {t} ({}): what this track left owed\n",
            env.caller.track_source.as_str()
        ));
    }

    for spec in &req.links {
        let etype: EdgeType = spec.edge.into();
        let line = match env.store.resolve_owed(Some(project), &spec.to).await {
            Err(e) => format!("link refused: {e}"),
            Ok(to) => match env
                .store
                .link(etype, &rec.id, &to, spec.reason.as_deref().map(str::trim))
                .await
            {
                Ok(_) => format!("linked: {label} --{etype}--> {}", spec.to.trim()),
                Err(e) => format!("link refused: {e}"),
            },
        };
        out.push_str(&format!("  {line}\n"));
    }
    Ok(out)
}

/// `recall(query="owed")` (docs/07 §5.4): one item in full by `node_id`, the
/// counts, or the list by `subject` and `track`, in the caller's project.
pub async fn read(env: &Env<'_>, req: &RecallRequest) -> Reply {
    let given = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if let Some(raw) = given(&req.node_id) {
        // A qualified id names its own project.
        let project = RegisterId::parse(&raw)
            .and_then(|r| r.project)
            .or_else(|| env.project.map(str::to_owned))
            .ok_or_else(no_project)?;
        let id = env
            .store
            .resolve_owed(Some(&project), &raw)
            .await
            .map_err(|e| e.to_string())?;
        let Some(n) = env
            .store
            .owed_number(&project, &id)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Err(format!(
                "{raw} is not an owed item of project {project}: recall(query=\"node\") reads any node"
            ));
        };
        let text = env
            .store
            .owed_show_text(&project, n)
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        return Ok(render::clamp(text, env.budget));
    }
    let project = env.project.ok_or_else(no_project)?;
    let track = match given(&req.track) {
        Some(t) => Some(TrackName::parse(&t).map_err(|e| e.to_string())?),
        None => None,
    };
    let q = OwedQuery::parse(req.subject.as_deref());
    env.store
        .owed_list_text(project, &q, track.as_ref(), env.budget)
        .await
        .map_err(|e| e.to_string())
}

fn no_project() -> String {
    "owed items are numbered per project, and this read names none: use the project's endpoint, \
     /mcp/<project>, or name the item as <project>:OW-<n>"
        .into()
}
