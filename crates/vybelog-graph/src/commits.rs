//! Deriving graph nodes from git commit messages.
//!
//! The model's write policy: "Commit messages auto-seed `Claim`, `Decision` and
//! `Artifact` nodes [...] This is drawn directly from the motivating session,
//! where commit messages were the **actual** working channel — they carried full
//! reasoning, measurements and retractions while the messaging layer delivered
//! nothing at all. Build the commit parser first; it captures most of the value
//! at near-zero extra discipline."
//!
//! ## Two modes, and why the default is the strict one
//!
//! [`Mode::Trailers`] (default) reads only explicit `Key: value` trailers. It
//! never guesses, so it cannot invent a belief nobody asserted.
//!
//! [`Mode::Infer`] additionally treats the subject line as a claim and lifts an
//! `n=<int>` prefix into the sample size. That is opt-in because a graph whose
//! job is to record what is believed must not silently manufacture beliefs — a
//! false claim with real provenance is worse than a missing one.
//!
//! Inference is nevertheless worth having, because real subject lines in the
//! motivating repository already read as claims with confidence attached:
//!
//! ```text
//! n=2: the command roughness is lateral-dominant, not broad
//! The SCHED_FIFO denial is policy, not a missing permission
//! ```

use std::collections::BTreeMap;

use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::{
    Artifact, Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Question,
};

use vybelog_core::{Register, RegisterId};

use crate::error::{GraphError, Result};
use crate::owed::OwedDraft;
use crate::store::GraphStore;

/// How aggressively to read a commit message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Only explicit trailers. Never invents a claim.
    #[default]
    Trailers,
    /// Also treat the subject line as a claim, and lift an `n=` prefix.
    Infer,
}

/// One commit, as handed to the parser.
#[derive(Debug, Clone)]
pub struct CommitRecord {
    /// Full or abbreviated SHA.
    pub sha: String,
    /// Subject line.
    pub subject: String,
    /// Message body, trailers included.
    pub body: String,
}

/// A lifecycle assertion lifted from a trailer.
#[derive(Debug, Clone, PartialEq)]
pub struct LifecycleRef {
    /// Which edge.
    pub edge: EdgeType,
    /// The node being superseded, retracted or contradicted.
    pub target: String,
    /// Why. Mandatory on these edges.
    pub reason: Option<String>,
}

/// A claim lifted from a commit, before it has been written.
#[derive(Debug, Clone, PartialEq)]
pub struct DraftClaim {
    /// The belief.
    pub text: String,
    /// Finding or caveat.
    pub kind: ClaimKind,
    /// Structured confidence.
    pub confidence: Confidence,
}

/// Everything a commit message asserted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedCommit {
    /// Claims asserted.
    pub claims: Vec<DraftClaim>,
    /// Decisions recorded.
    pub decisions: Vec<(String, String)>,
    /// Questions opened.
    pub questions: Vec<String>,
    /// Lifecycle edges asserted against existing nodes.
    pub lifecycle: Vec<LifecycleRef>,
    /// Configuration name, if the commit named one.
    pub config_name: Option<String>,
    /// Configuration key/values, if the commit spelled them out.
    pub config_values: Vec<(String, String)>,
    /// Owed items this commit discharges (`Owed-Done:`), as written.
    pub owed_done: Vec<String>,
    /// Owed items this commit records (`Owed:` and its `Owed-*`).
    pub owed: Vec<DraftOwed>,
}

/// An owed item a commit records, before it is written (docs/07 §6.1).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DraftOwed {
    /// What is owed (`Owed:`).
    pub text: String,
    /// Its areas (`Owed-area:`, repeatable, or separated by commas).
    pub areas: Vec<String>,
    /// Its trigger (`Owed-trigger:`).
    pub trigger: Option<String>,
    /// What it waits on (`Owed-waits:`), as written.
    pub waits: Vec<String>,
}

/// The ids or names in a trailer's value: separated by commas or spaces.
fn listed(value: &str) -> impl Iterator<Item = String> + '_ {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

impl ParsedCommit {
    /// Whether the commit said anything worth recording.
    pub fn is_empty(&self) -> bool {
        self.claims.is_empty()
            && self.decisions.is_empty()
            && self.questions.is_empty()
            && self.lifecycle.is_empty()
            && self.owed_done.is_empty()
            && self.owed.is_empty()
    }
}

/// Split a raw commit message (`git log --format=%B`) into subject and body.
///
/// Git only treats text as a body when a blank line separates it from the
/// subject. Without that blank line it folds the whole message into `%s` and
/// returns an empty `%b`, so asking git for the two fields loses every trailer
/// with no error at all. Splitting here instead means a forgotten blank line
/// costs nothing — silent loss of what a commit asserted is precisely the
/// failure this graph exists to prevent.
pub fn split_message(raw: &str) -> (&str, &str) {
    let message = raw.trim_start_matches('\n');
    match message.split_once('\n') {
        Some((subject, body)) => (subject.trim(), body),
        None => (message.trim(), ""),
    }
}

/// Split a line into a git-style trailer, if it is one.
///
/// Deliberately strict: the key must be a single token of letters and dashes.
/// Prose regularly contains colons ("The symptom was not an error: it was...")
/// and treating those as trailers would fabricate claims out of sentences.
fn trailer(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    if key.is_empty()
        || key.len() > 32
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        || !key.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return None;
    }
    Some((key.to_ascii_lowercase(), value.trim().to_string()))
}

/// Lift a leading `n=<int>:` from a subject line.
fn split_n_prefix(subject: &str) -> (Option<i64>, &str) {
    let Some(rest) = subject.strip_prefix("n=") else {
        return (None, subject);
    };
    let Some((digits, tail)) = rest.split_once(':') else {
        return (None, subject);
    };
    match digits.trim().parse::<i64>() {
        Ok(n) => (Some(n), tail.trim()),
        Err(_) => (None, subject),
    }
}

/// Parse a commit message.
pub fn parse(commit: &CommitRecord, mode: Mode) -> ParsedCommit {
    let mut out = ParsedCommit::default();
    let mut pending: BTreeMap<String, String> = BTreeMap::new();

    // A `Claim-*` trailer modifies the claim most recently opened, so a commit
    // can carry several claims each with its own confidence.
    let flush = |out: &mut ParsedCommit, pending: &mut BTreeMap<String, String>| {
        let Some(text) = pending.remove("claim") else {
            pending.clear();
            return;
        };
        let kind = pending
            .remove("claim-kind")
            .and_then(|k| k.parse().ok())
            .unwrap_or(ClaimKind::Finding);
        out.claims.push(DraftClaim {
            text,
            kind,
            confidence: Confidence {
                n: pending
                    .remove("claim-n")
                    .and_then(|v| v.trim().parse().ok()),
                metric: pending.remove("claim-metric"),
                value: pending
                    .remove("claim-value")
                    .and_then(|v| v.trim().parse().ok()),
                sigma: pending
                    .remove("claim-sigma")
                    .and_then(|v| v.trim().parse().ok()),
                method: pending.remove("claim-method"),
            },
        });
        pending.clear();
    };

    for line in commit.body.lines() {
        let Some((key, value)) = trailer(line) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "claim" => {
                flush(&mut out, &mut pending);
                pending.insert("claim".into(), value);
            }
            k if k.starts_with("claim-") => {
                pending.insert(k.to_string(), value);
            }
            "decision" => {
                pending.insert("decision".into(), value);
            }
            "decision-rationale" => {
                let text = pending.remove("decision").unwrap_or_default();
                if !text.is_empty() {
                    out.decisions.push((text, value));
                }
            }
            "question" => out.questions.push(value),
            "config" => out.config_name = Some(value),
            "config-value" => {
                if let Some((k, v)) = value.split_once('=') {
                    out.config_values.push((k.trim().into(), v.trim().into()));
                }
            }
            "supersedes" | "retracts" | "contradicts" => {
                let edge = match key.as_str() {
                    "supersedes" => EdgeType::Supersedes,
                    "retracts" => EdgeType::Retracts,
                    _ => EdgeType::Contradicts,
                };
                out.lifecycle.push(LifecycleRef {
                    edge,
                    target: value,
                    reason: None,
                });
            }
            "supersedes-reason" | "retracts-reason" | "contradicts-reason" => {
                if let Some(last) = out.lifecycle.last_mut() {
                    last.reason = Some(value);
                }
            }
            // The owed register (docs/07 §6.1). An `Owed-*` before any
            // `Owed:` has no item to apply to, and is dropped as a stray
            // `Claim-*` is.
            "owed-done" => out.owed_done.extend(listed(&value)),
            "owed" => out.owed.push(DraftOwed {
                text: value,
                ..DraftOwed::default()
            }),
            "owed-area" => {
                if let Some(o) = out.owed.last_mut() {
                    o.areas.extend(listed(&value));
                }
            }
            "owed-trigger" => {
                if let Some(o) = out.owed.last_mut() {
                    o.trigger = Some(value);
                }
            }
            "owed-waits" => {
                if let Some(o) = out.owed.last_mut() {
                    o.waits.extend(listed(&value));
                }
            }
            _ => {}
        }
    }
    flush(&mut out, &mut pending);

    // A decision with no rationale trailer still deserves recording; the body
    // is the rationale a human would read.
    if let Some(text) = pending.remove("decision") {
        out.decisions.push((text, commit.body.trim().to_string()));
    }

    if mode == Mode::Infer && out.claims.is_empty() {
        let (n, text) = split_n_prefix(commit.subject.trim());
        if !text.is_empty() {
            out.claims.push(DraftClaim {
                text: text.to_string(),
                kind: ClaimKind::Finding,
                confidence: Confidence {
                    n,
                    ..Confidence::default()
                },
            });
        }
    }

    out
}

/// Where a seeded commit was made: what a discharge names, so whether it is
/// pushed can be read from git.
#[derive(Debug, Clone)]
pub struct CommitPlace {
    /// The repository's top, an absolute path.
    pub repo: String,
    /// The branch checked out when it was seeded.
    pub branch: String,
}

/// What a commit's owed trailers produced.
#[derive(Debug, Clone, Default)]
pub struct OwedIngested {
    /// Items discharged, `OW-<n>`.
    pub discharged: Vec<String>,
    /// Items recorded, `OW-<n>`.
    pub recorded: Vec<String>,
    /// Trailers not applied, with why.
    pub skipped: Vec<String>,
}

/// What an ingest produced.
#[derive(Debug, Clone, Default)]
pub struct Ingested {
    /// The `Artifact` node for the commit itself.
    pub artifact: Option<NodeId>,
    /// Claims written.
    pub claims: Vec<NodeId>,
    /// Decisions written.
    pub decisions: Vec<NodeId>,
    /// Questions written.
    pub questions: Vec<NodeId>,
    /// Lifecycle edges that could not be applied, with the reason.
    pub skipped: Vec<String>,
}

impl GraphStore {
    /// Write everything a commit asserted into the graph.
    ///
    /// Every claim gets a `derived-from` edge to the commit `Artifact`, so the
    /// evidence chain runs back to something `git show` can display — the
    /// motivating session's durable record was exactly that.
    ///
    /// `config` is required because a `Claim` cannot exist without one. The
    /// commit may name its own via a `Config:` trailer; otherwise the caller's
    /// default is used. There is deliberately no "general" fallback.
    ///
    /// With `run`, every node written is `produced-by` it. That is what dates
    /// a seeded node and places it in a project; without it the node is
    /// reachable by id and by an unscoped read only.
    pub async fn ingest_commit(
        &self,
        commit: &CommitRecord,
        parsed: &ParsedCommit,
        default_config: Option<&NodeId>,
        run: Option<&NodeId>,
    ) -> Result<Ingested> {
        let mut out = Ingested::default();
        if parsed.is_empty() {
            return Ok(out);
        }

        let artifact = self
            .put_artifact(&Artifact {
                kind: "commit".into(),
                path_or_sha: commit.sha.clone(),
            })
            .await?;
        out.artifact = Some(artifact.clone());

        // Resolve the configuration these claims hold under.
        let config = match (&parsed.config_name, default_config) {
            (Some(name), _) => Some(
                self.put_config(&Config {
                    name: name.clone(),
                    values: parsed.config_values.clone(),
                })
                .await?,
            ),
            (None, Some(c)) => Some(c.clone()),
            (None, None) => None,
        };

        for draft in &parsed.claims {
            let Some(config_id) = config.clone() else {
                out.skipped.push(format!(
                    "claim {:?} skipped: no configuration. Add a `Config:` trailer or pass a default — \
                     a claim without its configuration is not incomplete, it is misleading.",
                    draft.text
                ));
                continue;
            };
            let id = self
                .put_claim(&Claim {
                    text: draft.text.clone(),
                    kind: draft.kind,
                    status: ClaimStatus::Active,
                    config_id,
                    confidence: draft.confidence.clone(),
                })
                .await?;
            self.link(EdgeType::DerivedFrom, &id, &artifact, None)
                .await?;
            out.claims.push(id);
        }

        for (text, rationale) in &parsed.decisions {
            let id = self
                .put_decision(&Decision {
                    text: text.clone(),
                    rationale: rationale.clone(),
                    status: DecisionStatus::Accepted,
                })
                .await?;
            out.decisions.push(id);
        }

        for text in &parsed.questions {
            let id = self.put_question(&Question { text: text.clone() }).await?;
            out.questions.push(id);
        }

        // Lifecycle edges are asserted from the claims this commit introduced.
        // A commit that supersedes something without asserting a replacement has
        // nothing to hang the edge on, and is recorded as skipped rather than
        // silently dropped.
        for life in &parsed.lifecycle {
            let Ok(target) = NodeId::parse(&life.target) else {
                out.skipped.push(format!(
                    "{} target {:?} is not a node id",
                    life.edge, life.target
                ));
                continue;
            };
            let Some(src) = out.claims.first().cloned() else {
                out.skipped.push(format!(
                    "{} {} skipped: the commit asserted no claim to hang it on",
                    life.edge, life.target
                ));
                continue;
            };
            match self
                .link(life.edge, &src, &target, life.reason.as_deref())
                .await
            {
                Ok(_) => {}
                Err(GraphError::Vocab(e)) => out.skipped.push(format!("{}: {e}", life.edge)),
                Err(e) => return Err(e),
            }
        }

        if let Some(run) = run {
            let written = out
                .artifact
                .iter()
                .chain(&out.claims)
                .chain(&out.decisions)
                .chain(&out.questions);
            for id in written {
                self.link(EdgeType::ProducedBy, id, run, None).await?;
            }
        }

        Ok(out)
    }

    /// Apply a commit's owed trailers (docs/07 §6.2), after
    /// [`GraphStore::ingest_commit`] wrote its `artifact`.
    ///
    /// `Owed-Done: OW-<n>` writes a claim that the item was done in this
    /// commit, under the configuration of `place` (so pushed is read from
    /// git), derived from the commit, superseding the item. `Owed:` records an
    /// item, derived from the commit. An id that names no item of `project`,
    /// or any of it with no project, is reported in `skipped` and nothing is
    /// written for it. Seeding a commit again writes the same rows: nothing.
    pub async fn ingest_owed(
        &self,
        commit: &CommitRecord,
        parsed: &ParsedCommit,
        artifact: &NodeId,
        place: Option<&CommitPlace>,
        project: Option<&str>,
        run: Option<&NodeId>,
    ) -> Result<OwedIngested> {
        let mut out = OwedIngested::default();
        if parsed.owed_done.is_empty() && parsed.owed.is_empty() {
            return Ok(out);
        }
        let Some(project) = project else {
            for raw in &parsed.owed_done {
                out.skipped.push(format!(
                    "Owed-Done {raw}: no project, so no owed item to discharge (pass --project-dir)"
                ));
            }
            for o in &parsed.owed {
                out.skipped.push(format!(
                    "Owed {:?}: no project to number it in (pass --project-dir)",
                    o.text
                ));
            }
            return Ok(out);
        };
        let short = &commit.sha[..commit.sha.len().min(7)];
        let produced = |id: NodeId| async move {
            if let Some(run) = run {
                self.link(EdgeType::ProducedBy, &id, run, None).await?;
            }
            Ok::<_, GraphError>(())
        };
        for raw in &parsed.owed_done {
            if RegisterId::parse(raw).is_none() {
                out.skipped
                    .push(format!("Owed-Done {raw}: not an owed id (OW-<n>)"));
                continue;
            }
            let id = match self.resolve_owed(Some(project), raw).await {
                Ok(id) => id,
                Err(GraphError::Owed(_) | GraphError::Vocab(_)) => {
                    out.skipped.push(format!(
                        "Owed-Done {raw}: no owed item {raw} in project {project}"
                    ));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let Some(n) = self.owed_number(project, &id).await? else {
                out.skipped.push(format!(
                    "Owed-Done {raw}: no owed item {raw} in project {project}"
                ));
                continue;
            };
            let label = RegisterId::new(Register::Owed, n).to_string();
            let already = self
                .owed_item(project, n, false)
                .await?
                .is_some_and(|i| i.state.is_discharged());
            let (values, where_) = match place {
                Some(p) => (
                    vec![
                        ("repo".to_owned(), p.repo.clone()),
                        ("branch".to_owned(), p.branch.clone()),
                        ("commit".to_owned(), commit.sha.clone()),
                    ],
                    format!(
                        " in {} {short}",
                        std::path::Path::new(&p.repo)
                            .file_name()
                            .map_or_else(|| p.repo.clone(), |f| f.to_string_lossy().into_owned())
                    ),
                ),
                None => (Vec::new(), format!(" in {short}")),
            };
            let config_id = self
                .put_config(&Config {
                    name: crate::owed::DONE_CONFIG.into(),
                    values,
                })
                .await?;
            let done = self
                .put_claim(&Claim {
                    text: format!("{label} done{where_}: {}", commit.subject.trim()),
                    kind: ClaimKind::Finding,
                    status: ClaimStatus::Active,
                    config_id,
                    confidence: Confidence::default(),
                })
                .await?;
            self.link(EdgeType::DerivedFrom, &done, artifact, None)
                .await?;
            self.link(
                EdgeType::Supersedes,
                &done,
                &id,
                Some(&format!("Owed-Done trailer of commit {short}")),
            )
            .await?;
            produced(done).await?;
            out.discharged.push(if already {
                format!("{label} (already discharged; this discharge is recorded too)")
            } else {
                label
            });
        }
        for o in &parsed.owed {
            let rec = self
                .record_owed(
                    project,
                    &OwedDraft {
                        text: o.text.clone(),
                        areas: o.areas.clone(),
                        trigger: o.trigger.clone(),
                        extra: Vec::new(),
                    },
                )
                .await?;
            let label = RegisterId::new(Register::Owed, rec.n).to_string();
            self.link(EdgeType::DerivedFrom, &rec.id, artifact, None)
                .await?;
            for raw in &o.waits {
                match self.resolve_owed(Some(project), raw).await {
                    Ok(to) => match self.link(EdgeType::WaitsOn, &rec.id, &to, None).await {
                        Ok(_) => {}
                        Err(e @ (GraphError::Owed(_) | GraphError::Vocab(_))) => {
                            out.skipped.push(format!("Owed-waits {raw}: {e}"));
                        }
                        Err(e) => return Err(e),
                    },
                    Err(_) => out.skipped.push(format!(
                        "Owed-waits {raw}: no such node or owed item in project {project}"
                    )),
                }
            }
            produced(rec.id.clone()).await?;
            out.recorded.push(label);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real subject line from the motivating repository.
    #[test]
    fn infers_n_from_a_real_subject_line() {
        let c = CommitRecord {
            sha: "abc1234".into(),
            subject: "n=2: the command roughness is lateral-dominant, not broad".into(),
            body: String::new(),
        };
        let p = parse(&c, Mode::Infer);
        assert_eq!(p.claims.len(), 1);
        assert_eq!(p.claims[0].confidence.n, Some(2));
        assert_eq!(
            p.claims[0].text,
            "the command roughness is lateral-dominant, not broad"
        );
    }

    /// The owed trailers (docs/07 §6.1): discharges listed with commas or
    /// spaces, and an item with its areas, trigger and waits; an `Owed-*` with
    /// no `Owed:` before it is dropped.
    #[test]
    fn owed_trailers_are_read() {
        let c = CommitRecord {
            sha: "abc1234".into(),
            subject: "Keep the receipt".into(),
            body: "Owed-area: stray\n\
                   Owed-Done: OW-12, OW-13\n\
                   Owed-Done: OW-14\n\
                   Owed: drop the shim\n\
                   Owed-area: crate-a, crate-b\n\
                   Owed-trigger: with the next generator change\n\
                   Owed-waits: OW-12 qst-3f2a9b1c4d5e\n"
                .into(),
        };
        let p = parse(&c, Mode::Trailers);
        assert!(!p.is_empty());
        assert_eq!(p.owed_done, vec!["OW-12", "OW-13", "OW-14"]);
        assert_eq!(
            p.owed,
            vec![DraftOwed {
                text: "drop the shim".into(),
                areas: vec!["crate-a".into(), "crate-b".into()],
                trigger: Some("with the next generator change".into()),
                waits: vec!["OW-12".into(), "qst-3f2a9b1c4d5e".into()],
            }]
        );
        assert!(p.claims.is_empty(), "an owed trailer is not a claim");
    }

    /// The strict default must not manufacture a claim from a subject line.
    #[test]
    fn trailer_mode_never_invents_a_claim() {
        let c = CommitRecord {
            sha: "abc1234".into(),
            subject: "The SCHED_FIFO denial is policy, not a missing permission".into(),
            body: "Some prose explaining the reasoning at length.".into(),
        };
        assert!(parse(&c, Mode::Trailers).is_empty());
        assert!(!parse(&c, Mode::Infer).is_empty());
    }

    /// Prose containing colons must not be mistaken for trailers.
    ///
    /// Real commit bodies are full of them — "Line 606 says it outright: ..." —
    /// and a loose parser would turn half a paragraph into claims.
    #[test]
    fn prose_colons_are_not_trailers() {
        let c = CommitRecord {
            sha: "abc1234".into(),
            subject: "s".into(),
            body: "Logged verbatim: Could not set SCHED_FIFO: Permission denied.\n\
                   The symptom was not an error: it was one batch archiving the other's logs.\n\
                   http://example.invalid/x: a url\n"
                .into(),
        };
        let p = parse(&c, Mode::Trailers);
        assert!(p.is_empty(), "prose was parsed as trailers: {p:?}");
    }

    /// Several claims in one commit, each keeping its own confidence.
    #[test]
    fn multiple_claims_keep_their_own_confidence() {
        let c = CommitRecord {
            sha: "abc1234".into(),
            subject: "two findings".into(),
            body: "Claim: lateral axis is 99.7% above the corner\n\
                   Claim-n: 2\n\
                   Claim-metric: pct_above_corner\n\
                   Claim-value: 99.7\n\
                   Claim: vertical does not survive resampling\n\
                   Claim-n: 1\n\
                   Claim-kind: caveat\n\
                   Config: ekf2-rung3\n"
                .into(),
        };
        let p = parse(&c, Mode::Trailers);
        assert_eq!(p.claims.len(), 2);
        assert_eq!(p.claims[0].confidence.n, Some(2));
        assert_eq!(p.claims[0].confidence.value, Some(99.7));
        assert_eq!(p.claims[1].confidence.n, Some(1));
        assert_eq!(p.claims[1].kind, ClaimKind::Caveat);
        assert_eq!(p.config_name.as_deref(), Some("ekf2-rung3"));
    }

    /// Supersession keeps its reason, which is the half that matters.
    #[test]
    fn supersession_carries_its_reason() {
        let c = CommitRecord {
            sha: "abc1234".into(),
            subject: "correction".into(),
            body: "Claim: carry-forward seeding converges 166% slower\n\
                   Claim-n: 5\n\
                   Config: ekf2-pinned\n\
                   Supersedes: clm-0123456789ab\n\
                   Supersedes-reason: the 13% result was measured under a wandering declination\n"
                .into(),
        };
        let p = parse(&c, Mode::Trailers);
        assert_eq!(p.lifecycle.len(), 1);
        assert_eq!(p.lifecycle[0].edge, EdgeType::Supersedes);
        assert_eq!(p.lifecycle[0].target, "clm-0123456789ab");
        assert!(
            p.lifecycle[0]
                .reason
                .as_deref()
                .unwrap()
                .contains("wandering declination")
        );
    }

    /// A commit whose author forgot the blank line still yields its trailers.
    #[test]
    fn trailers_survive_a_missing_blank_line() {
        // Exactly what `git log --format=%B` returns for such a commit.
        let raw =
            "Test finding\nClaim: the hook ingests explicit trailers\nClaim-n: 1\nConfig: t\n";
        let (subject, body) = split_message(raw);
        assert_eq!(subject, "Test finding");
        let c = CommitRecord {
            sha: "abc".into(),
            subject: subject.into(),
            body: body.into(),
        };
        let p = parse(&c, Mode::Trailers);
        assert_eq!(
            p.claims.len(),
            1,
            "a missing blank line swallowed the trailers"
        );
        assert_eq!(p.claims[0].confidence.n, Some(1));
        assert_eq!(p.config_name.as_deref(), Some("t"));
    }

    /// The well-formed case is unchanged.
    #[test]
    fn a_conventional_message_splits_as_expected() {
        let raw = "Subject line\n\nSome prose.\n\nClaim: a finding\nConfig: c\n";
        let (subject, body) = split_message(raw);
        assert_eq!(subject, "Subject line");
        let c = CommitRecord {
            sha: "abc".into(),
            subject: subject.into(),
            body: body.into(),
        };
        assert_eq!(parse(&c, Mode::Trailers).claims.len(), 1);
    }

    #[test]
    fn n_prefix_parsing_is_not_fooled() {
        assert_eq!(split_n_prefix("n=5: a claim"), (Some(5), "a claim"));
        assert_eq!(split_n_prefix("n=: a claim").0, None);
        assert_eq!(split_n_prefix("nothing here").0, None);
        assert_eq!(split_n_prefix("n=abc: a claim").0, None);
    }
}
