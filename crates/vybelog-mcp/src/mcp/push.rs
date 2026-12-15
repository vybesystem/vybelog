//! `remember` kind `push` and `recall(query="pushes")` (docs/06 §7).
//!
//! An entry is a claim under a configuration naming the repository, branch and
//! commit; its Run carries `RunMark::Push`. Whether it has been pushed is read
//! from git when asked, never stored, and nothing here pushes.

use std::path::Path;

use vybelog_core::edge::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{Claim, ClaimStatus, Confidence, Config, RunMark};
use vybelog_core::track::TrackName;
use vybelog_graph::{git, pushes};

use super::{Env, Reply};
use crate::server::new_run;
use crate::tools::{RecallRequest, RememberRequest};

fn value<'a>(req: &'a RememberRequest, key: &str) -> Option<&'a str> {
    req.config_values
        .get(key)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
}

/// Write a ready-to-push entry.
pub async fn write(env: &Env<'_>, req: &RememberRequest) -> Reply {
    let need = |k: &str| {
        value(req, k).ok_or_else(|| {
            format!(
                "a push entry needs `config_values` repo (an absolute path), branch and commit; \
                 `{k}` is missing. Nothing was written."
            )
        })
    };
    let (repo, branch, commit) = (need("repo")?, need("branch")?, need("commit")?);
    if !req.links.is_empty() {
        return Err(
            "a push entry takes no `links`; retract it with `link` when it is not to be pushed"
                .into(),
        );
    }
    // Blocking git, a few milliseconds; checked before the first insert.
    let (repo_s, branch_s, commit_s) = (repo.to_owned(), branch.to_owned(), commit.to_owned());
    let checked =
        tokio::task::spawn_blocking(move || git::check(Path::new(&repo_s), &branch_s, &commit_s))
            .await
            .map_err(|e| format!("git check failed: {e}"))??;
    let after = value(req, "after").unwrap_or("");

    let cfg = Config {
        name: format!("push {}", pushes::repo_name(Path::new(&checked.top))),
        values: [
            ("repo", checked.top.as_str()),
            ("branch", branch),
            ("commit", checked.commit.as_str()),
            ("after", after),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
    };
    let cfg_id = env
        .store
        .put_config(&cfg)
        .await
        .map_err(|e| e.to_string())?;
    let id = env
        .store
        .put_claim(&Claim {
            text: req.text.trim().to_owned(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg_id.clone(),
            confidence: Confidence {
                n: req.n,
                metric: req.metric.clone(),
                value: req.value,
                sigma: req.sigma,
                method: req.method.clone(),
            },
        })
        .await
        .map_err(|e| e.to_string())?;
    let track = env.caller.track.as_ref().map(TrackName::as_str);
    let agent = env.caller.agent.as_str();
    let mut out = format!("{id}  push written under {cfg_id}\n");
    match new_run(env.store, agent, env.project, track, Some(RunMark::Push)).await {
        Ok(run) => match env.store.link(EdgeType::ProducedBy, &id, &run, None).await {
            Ok(_) => out.push_str(&format!("  produced-by {run} ({agent})\n")),
            Err(e) => out.push_str(&format!(
                "  warning: provenance not linked ({e}); this entry will not be listed\n"
            )),
        },
        Err(e) => out.push_str(&format!(
            "  warning: provenance not written ({e}); this entry will not be listed\n"
        )),
    }
    if let Some(t) = track {
        out.push_str(&format!(
            "  track {t} ({})\n",
            env.caller.track_source.as_str()
        ));
    }
    let short: String = checked.commit.chars().take(7).collect();
    if checked.commit != checked.tip {
        let tip: String = checked.tip.chars().take(7).collect();
        out.push_str(&format!(
            "  warning: {short} is not the tip of {branch} ({tip}); {}\n",
            if checked.on_branch {
                "pushing the branch will push it, and what follows it"
            } else {
                "it is not reachable from the branch at all"
            }
        ));
    }
    if req.method.as_deref().is_none_or(|m| m.trim().is_empty()) {
        out.push_str("  note: no `method`: the entry records no checks\n");
    }
    out.push_str(
        "  pushed or not is read from git by recall(query=\"pushes\"); vybelog never pushes\n",
    );
    Ok(out)
}

/// `recall(query="pushes")`.
pub async fn pushes(env: &Env<'_>, req: &RecallRequest) -> Reply {
    let track = req
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| TrackName::parse(t).map_err(|e| format!("`track`: {e}")))
        .transpose()?;
    let report = env
        .store
        .push_report(env.scope, track.as_ref(), env.budget)
        .await
        .map_err(|e| e.to_string())?;
    Ok(pushes::render(&report, track.as_ref()))
}
