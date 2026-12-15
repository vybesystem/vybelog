//! What the Claude Code hooks say on a session's behalf.
//!
//! The graph was meant to be used without being explained, and the first
//! project to use it showed where that failed: the orchestrator's own session
//! worked the tools out from their descriptions, and then had to explain them
//! to every subagent it spawned — 122 of the 168 subagents that touched the
//! graph were told how in their prompt, down to how to load the tools. Two
//! hooks take that off the prompt:
//!
//! * **identity** — before a `remember` call is sent, fill in who is writing;
//!   before a subagent's `recall`, who is asking (`caller`, never `agent`).
//!   The server is shared by every agent on the machine and cannot tell them
//!   apart; the harness can, and tells a hook.
//! * **subagent context** — when a subagent starts, tell it the graph exists.
//!
//! Nothing here touches the database or the network, and the wiring in
//! `hooks/` stays a few lines of shell that cannot block a session: no output
//! means "leave it as it was".
//!
//! ## Where a role comes from
//!
//! An orchestrator already names every agent it starts: the Agent tool takes a
//! short `description`, a workflow gives each agent a label, and those read as
//! roles — `verify dispatch`, `research:commerce`. Nothing has to be added to
//! a prompt to get one. But the hook input carries only the agent's id and
//! type, and the type is no role at all for the most common kind: every
//! workflow agent is a `workflow-subagent`.
//!
//! Claude Code writes the description to a small file beside the session
//! transcript, `subagents/agent-<id>.meta.json` (under
//! `subagents/workflows/<run>/` for a workflow agent), and by the time an
//! agent makes its first tool call the file is there. That is where the role
//! is read from. **It is not a documented interface.** So the read is treated
//! as something that will one day stop working:
//!
//! * a name is always produced — without a role it falls back to the type,
//!   which is less useful but never wrong;
//! * every lookup records whether it found a role ([`record`]), and
//!   [`status`] turns "the latest ones did not" into a line the next session
//!   is shown, so the fallback is noticed instead of discovered months later;
//! * the shape of the file is pinned by a test, so a reader of this module
//!   knows exactly what was relied on.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Longest name the `agent` table holds.
const NAME_MAX: usize = 191;

/// Longest role half. A description is a few words; this only stops a
/// paragraph pasted into one from becoming a name.
const ROLE_MAX: usize = 60;

/// How long a missed lookup stays worth mentioning.
const STALE_AFTER_SECS: u64 = 14 * 24 * 60 * 60;

/// A trimmed, non-empty string field of the hook input.
fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// A role as it appears in a name: lowercase letters and digits, every run of
/// anything else folded to one `-`.
///
/// One spelling, so that the name written and the name asked for meet:
/// `Verify dispatch`, `verify:dispatch` and `verify-dispatch` are one role.
/// `recall(query="by_agent")` folds what it is asked the same way.
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out = out.trim_end_matches('-').to_string();
    if out.len() > ROLE_MAX {
        // Cut at a word, so a long description loses its tail, not half a word.
        let cut = out[..ROLE_MAX].rfind('-').unwrap_or(ROLE_MAX);
        out.truncate(cut);
    }
    out
}

/// The files that may hold a subagent's description, likeliest first.
///
/// `transcript` is the session's transcript, which is what a hook is given
/// even when it fires inside a subagent. Checked against Claude Code 2.1.291:
/// an agent started with the Agent tool has its file directly under
/// `subagents/`, a workflow agent under `subagents/workflows/<run>/`.
fn role_files(transcript: &Path, agent_id: &str) -> Vec<PathBuf> {
    // The id becomes part of a path; anything but a plain id is not one.
    let plain = !agent_id.is_empty()
        && agent_id.len() <= 64
        && agent_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !plain {
        return Vec::new();
    }
    let file = format!("agent-{agent_id}.meta.json");
    let subagents = transcript.with_extension("").join("subagents");
    let mut files = vec![subagents.join(&file)];
    if let Ok(runs) = std::fs::read_dir(subagents.join("workflows")) {
        files.extend(runs.flatten().map(|run| run.path().join(&file)));
    }
    files
}

/// The description in one metadata file, as written.
fn description_in(file: &Path) -> Option<String> {
    // A description is a line. A file much larger than that is not the file
    // this was written against, and is not read on the way to every write.
    if std::fs::metadata(file).ok()?.len() > 64 * 1024 {
        return None;
    }
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    Some(text(&meta, "description")?.to_owned()).filter(|d| !d.trim().is_empty())
}

/// The role in one metadata file: the slug of its `description`.
fn role_in(file: &Path) -> Option<String> {
    Some(slug(&description_in(file)?)).filter(|role| !role.is_empty())
}

/// The description the parent gave this subagent, as written and not folded
/// into a role, if Claude Code's record of it can be found.
pub fn description(input: &Value) -> Option<String> {
    let transcript = Path::new(text(input, "transcript_path")?);
    role_files(transcript, text(input, "agent_id")?)
        .iter()
        .find_map(|file| description_in(file))
}

/// The role the parent gave this subagent, if Claude Code's record of it can
/// be found. See the module docs for why this is allowed to fail.
pub fn role(input: &Value) -> Option<String> {
    let transcript = Path::new(text(input, "transcript_path")?);
    role_files(transcript, text(input, "agent_id")?)
        .iter()
        .find_map(|file| role_in(file))
}

/// The name a write is attributed to: `<role>@<id>`.
///
/// Inside a subagent the id is the one its parent was handed back when it
/// spawned it, and the role is the description its parent gave it, or failing
/// that its type. The main session has neither, and is `main@` plus the start
/// of its session id, which keeps two sessions in one project apart.
///
/// The two halves are separate on purpose: `recall(query="by_agent")` matches
/// either one alone as well as the whole name, because a half is what an asker
/// has.
pub fn agent_name(input: &Value, role: Option<&str>) -> Option<String> {
    let (role, id) = match text(input, "agent_id") {
        Some(id) => {
            let role = role
                .map(str::to_owned)
                .or_else(|| text(input, "agent_type").map(slug))
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| "agent".to_owned());
            (role, id)
        }
        None => ("main".to_owned(), text(input, "session_id")?.get(..8)?),
    };
    // A name over the column's width would turn a write that needed no name
    // into a refused one; the role is the half that can be spared.
    let room = NAME_MAX.saturating_sub(id.chars().count() + 1);
    let role: String = role.chars().take(room).collect();
    Some(format!("{role}@{id}"))
}

/// Whether a tool name is this graph's `remember`, however the server was
/// registered (a plugin prefixes the server name).
fn is_remember(tool: &str) -> bool {
    tool.starts_with("mcp__") && tool.ends_with("vybelog__remember")
}

/// Whether a tool name is this graph's `hold` (docs/06 §2.5): a lock is tied
/// to the agent that took it, so it is named like a write.
fn is_hold(tool: &str) -> bool {
    tool.starts_with("mcp__") && tool.ends_with("vybelog__hold")
}

/// Whether a tool name is this graph's `recall`. A read has no author, but it
/// has an asker.
fn is_recall(tool: &str) -> bool {
    tool.starts_with("mcp__") && tool.ends_with("vybelog__recall")
}

/// Whether a call writes something its author is recorded on: a `remember`,
/// a `hold`, or a `link` that voids an edge. A plain `link` records no author,
/// so it is left exactly as it was made.
fn is_attributed(tool: &str, arguments: &serde_json::Map<String, Value>) -> bool {
    let voids = arguments.get("void").and_then(Value::as_bool) == Some(true);
    is_remember(tool)
        || is_hold(tool)
        || (voids && tool.starts_with("mcp__") && tool.ends_with("vybelog__link"))
}

/// The `PreToolUse` reply that fills in `agent`, or `None` to leave the call
/// exactly as the model made it.
///
/// On `recall` it is `caller` that is filled, never `agent`: there `agent`
/// names whose notes to read, and `caller` names who is asking, so the server
/// can resume the asker's track and show it its directives. Only inside a
/// subagent: a main session's `recall` is left as it was made.
///
/// A name the caller chose is kept: an orchestrator that assigns one knows
/// better than a description does. No permission decision is returned, so the
/// call goes through whatever approval it would have gone through anyway.
///
/// `state` is where the outcome of the role lookup is noted for [`status`];
/// it is written only for a subagent's write, the one case with a role to find.
pub fn identity(input: &Value, state: Option<&Path>) -> Option<Value> {
    let tool = input.get("tool_name")?.as_str()?;
    let mut arguments = input.get("tool_input")?.as_object()?.clone();
    let key = if is_recall(tool) {
        // Only a subagent's read is named. A main session is not bound to a
        // track it resumes (docs/06 §4.2): a coordinator that resumes a
        // worker's track to read it must not have its own later writes attach
        // there, nor its reads open with that track's directives. Its `recall`
        // stays anonymous, as before `caller` existed.
        text(input, "agent_id")?;
        // A name the model chose for itself as `agent` is kept: the server asks as `caller` first, so a `caller` beside it
        // would override the choice. Where `agent` is the subject of the read
        // (`by_agent`, `watch`) it is not a choice about who is asking.
        let subject = matches!(
            arguments.get("query").and_then(Value::as_str),
            Some("by_agent" | "watch")
        );
        let chose = arguments
            .get("agent")
            .and_then(Value::as_str)
            .is_some_and(|a| !a.trim().is_empty());
        if chose && !subject {
            return None;
        }
        "caller"
    } else if is_attributed(tool, &arguments) {
        "agent"
    } else {
        return None;
    };
    let named = arguments
        .get(key)
        .and_then(Value::as_str)
        .is_some_and(|a| !a.trim().is_empty());
    if named {
        return None;
    }

    let role = role(input);
    // A read is the most frequent call and records nothing: a write's lookup
    // is the sample `status` judges the role lookup by.
    if let (Some(state), Some(_), false) = (state, text(input, "agent_id"), key == "caller") {
        record(state, role.is_some(), text(input, "transcript_path"), now());
    }

    let name = agent_name(input, role.as_deref())?;
    arguments.insert(key.into(), Value::String(name));
    Some(json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": arguments,
        }
    }))
}

/// The `SubagentStart` reply: what a subagent is told about the graph.
///
/// Every subagent on the machine pays for this, including the many that never
/// touch the graph, so it says only what a subagent cannot work out and its
/// parent would otherwise have to paste: that the tools exist and how to load
/// them, what to do with a node id in its task, and that it need not say who
/// it is.
///
/// It does not say what its name will be. The description that name is built
/// from is not on disk yet when a subagent starts — it is by the first tool
/// call — and a name quoted here would be the fallback, contradicted by every
/// write that followed.
pub fn subagent_context(input: &Value) -> Option<Value> {
    text(input, "agent_id")?;
    Some(json!({
        "hookSpecificOutput": {
            "hookEventName": "SubagentStart",
            "additionalContext":
                "vybelog is this machine's shared graph memory, reached through the MCP tools \
                 mcp__vybelog__recall, mcp__vybelog__remember and mcp__vybelog__link (load \
                 them with ToolSearch if they are not loaded). If your task cites a node id \
                 (dec-..., clm-..., qst-...), read it with recall(query=\"node\", node_id=...) \
                 before you start. If your task asks you to record a result, or you establish \
                 something the next agent would otherwise have to rediscover, write it with \
                 remember; a claim must name the configuration it holds under (repository, \
                 branch, commit). Your writes are attributed to you automatically, so do not \
                 pass `agent`. If your task names a track, make recall(query=\"resume\", \
                 track=...) your first call; it also names the owed work for that track.",
        }
    }))
}

/// What the opencode plugin puts in a child session's instructions
/// (docs/08 §3.3): [`subagent_context`]'s text, with opencode's tool names,
/// and, when the child is the spawn an open track's brief names, that track.
///
/// opencode registers vybelog with Code Mode off, so its tools are the direct
/// `vybelog_<tool>`, and there is nothing to load first.
pub fn opencode_subagent_text(track: Option<&str>) -> String {
    let mut text = String::from(
        "vybelog is this machine's shared graph memory, reached through the tools \
         vybelog_recall, vybelog_remember, vybelog_link and vybelog_hold. If your task cites a \
         node id (dec-..., clm-..., qst-...), read it with recall(query=\"node\", node_id=...) \
         before you start. If your task asks you to record a result, or you establish something \
         the next agent would otherwise have to rediscover, write it with remember; a claim must \
         name the configuration it holds under (repository, branch, commit). Your writes are \
         attributed to you automatically, so do not pass `agent`.",
    );
    match track {
        Some(t) => text.push_str(&format!(
            " You were spawned for track {t}: make recall(query=\"resume\", track=\"{t}\") your \
             first call; it also names the owed work for that track."
        )),
        None => text.push_str(
            " If your task names a track, make recall(query=\"resume\", track=...) your first \
             call; it also names the owed work for that track.",
        ),
    }
    text
}

/// Where a commit was made, and the project directory it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostCommit {
    /// The repositories whose HEAD just moved, each once.
    pub repos: Vec<PathBuf>,
    /// The project directory the seeded nodes belong to.
    pub project_dir: PathBuf,
}

/// How recently a repository's HEAD must have moved to have taken the commit.
const COMMIT_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);

/// Which repositories a just-run command committed to (docs/08 §3.5), or
/// `None` when the command made no commit.
///
/// The input is Claude Code's `PostToolUse` JSON (`tool_name`, `tool_input.command`,
/// `cwd`) or the opencode plugin's (`command`, `cwd`, `project_dir`). Claude Code
/// names the project directory in the environment, so it is passed in.
///
/// The command is not parsed: a commit can be made from any repository, with `cd`,
/// `git -C` or a script. The evidence is looked for instead, a HEAD whose reflog
/// moved in the last two minutes, among where the command ran, the project
/// directory, and the repositories directly inside it (a workspace can be a plain
/// folder holding a repository per component). Each repository is named once. This
/// is what `hooks/vybelog-post-commit.sh` did in bash.
pub fn commit_repos(
    input: &Value,
    env_project_dir: Option<&Path>,
    now: SystemTime,
) -> Option<PostCommit> {
    let command = match text(input, "tool_name") {
        Some("Bash") => input
            .get("tool_input")
            .and_then(|t| t.get("command"))
            .and_then(Value::as_str),
        Some(_) => return None,
        None => text(input, "command"),
    }?;
    // A cheap filter, as the script's: `git commit --dry-run` passes it, and the
    // seeder is idempotent, so a spurious run costs one read.
    if !command.contains("git commit") {
        return None;
    }
    let cwd = text(input, "cwd").map(PathBuf::from);
    let project_dir = text(input, "project_dir")
        .map(PathBuf::from)
        .or_else(|| env_project_dir.map(Path::to_path_buf))
        .or_else(|| cwd.clone())?;

    let mut candidates: Vec<PathBuf> = cwd.into_iter().collect();
    candidates.push(project_dir.clone());
    if let Ok(entries) = std::fs::read_dir(&project_dir) {
        // As the script's `"$PROJECT_DIR"/*/`: directories, not hidden ones, in order.
        let mut inside: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        inside.sort();
        candidates.extend(inside);
    }

    let mut seen: Vec<PathBuf> = Vec::new();
    let mut repos = Vec::new();
    for dir in candidates {
        let Some(top) = git_out(&dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from) else {
            continue;
        };
        if seen.contains(&top) {
            continue;
        }
        seen.push(top.clone());
        let Some(log) = git_out(&top, &["rev-parse", "--git-path", "logs/HEAD"]) else {
            continue;
        };
        let log = top.join(log);
        let Ok(moved) = std::fs::metadata(&log).and_then(|m| m.modified()) else {
            continue;
        };
        // A HEAD stamped after `now` moved just now, as the script's arithmetic had it.
        if now
            .duration_since(moved)
            .map_or(true, |ago| ago <= COMMIT_WINDOW)
        {
            repos.push(top);
        }
    }
    Some(PostCommit { repos, project_dir })
}

/// A `git -C dir` command's trimmed output, or `None` when it fails.
fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    let s = s.trim();
    (out.status.success() && !s.is_empty()).then(|| s.to_owned())
}

// ---------------------------------------------------------------------------
// Noticing when roles stop being found.
//
// The role is read from a file Claude Code does not promise to keep writing.
// When it moves, nothing fails: names quietly become `workflow-subagent@...`
// again. These two functions are the difference between that being noticed at
// the next session and being found in the graph a month later.
// ---------------------------------------------------------------------------

/// Seconds since the epoch.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Where the outcome of role lookups is kept: one small file per user.
pub fn state_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(base.join("vybelog").join("identity.json"))
}

/// Note whether a subagent's role was found, and where it was looked for.
///
/// Best effort and never an error: this runs in front of a write, and a note
/// that cannot be saved must not be what stops one.
pub fn record(state: &Path, found: bool, transcript: Option<&str>, at: u64) {
    // Only the latest outcome is kept, as an outcome. Two timestamps compared
    // would have to order a find and a miss in the same second, and several
    // agents writing at once put them there.
    let noted = if found {
        json!({"last": "found", "at": at})
    } else {
        json!({"last": "missed", "at": at, "looked_beside": transcript})
    };
    if let Some(dir) = state.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Written beside and renamed, so two agents writing at once leave one
    // whole file, not half of each.
    let scratch = state.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&scratch, noted.to_string()).is_ok() {
        let _ = std::fs::rename(&scratch, state);
    }
}

/// A line for the next session when subagents are being named by type, or
/// `None` when roles are being found (or nothing has been tried lately).
///
/// It speaks only while the most recent lookup was a miss: one subagent whose
/// file was slow to appear is forgotten as soon as another's is found.
pub fn status(state: &Path, at: u64) -> Option<String> {
    let noted: Value = serde_json::from_str(&std::fs::read_to_string(state).ok()?).ok()?;
    let missed = noted.get("at")?.as_u64()?;
    if noted.get("last")?.as_str()? != "missed" || at.saturating_sub(missed) > STALE_AFTER_SECS {
        return None;
    }
    let days = at.saturating_sub(missed) / (24 * 60 * 60);
    let when = match days {
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        n => format!("{n} days ago"),
    };
    let beside = noted
        .get("looked_beside")
        .and_then(Value::as_str)
        .unwrap_or("the session transcript");
    Some(format!(
        "vybelog: subagent writes are being named by agent type, not by role. The identity hook \
         last looked for a subagent's description {when} and did not find it \
         (subagents/agent-<id>.meta.json beside {beside}). Claude Code may have moved it; see \
         \"The two hooks that replace telling\" in docs/03-operations.md of vybelog."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_opencode_subagent_text_names_opencodes_tools_and_its_track() {
        let text = opencode_subagent_text(None);
        for tool in ["vybelog_recall", "vybelog_remember", "vybelog_link"] {
            assert!(text.contains(tool), "{tool} missing: {text}");
        }
        assert!(!text.contains("mcp__vybelog__"), "{text}");
        assert!(!text.contains("ToolSearch"), "{text}");
        assert!(!text.contains("track oc-t"), "{text}");

        let text = opencode_subagent_text(Some("oc-t"));
        assert!(text.contains("track oc-t"), "{text}");
        assert!(
            text.contains("recall(query=\"resume\", track=\"oc-t\")"),
            "{text}"
        );
    }

    /// A scratch directory removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("vybelog-hook-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Scratch(dir)
        }

        /// A session transcript path here, with nothing written beside it yet.
        fn transcript(&self) -> PathBuf {
            self.0.join("11111111-2222-4333-8444-555555555555.jsonl")
        }

        /// Write a subagent's metadata file where Claude Code would.
        fn meta(&self, under: &str, agent_id: &str, body: &str) {
            let dir = self.transcript().with_extension("").join(under);
            std::fs::create_dir_all(&dir).expect("subagents directory");
            std::fs::write(dir.join(format!("agent-{agent_id}.meta.json")), body).expect("meta");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const ID: &str = "a2b9bf56791a90b57";

    // The shapes below are what Claude Code 2.1.291 sent a capturing hook.
    fn from_main(transcript: &Path) -> Value {
        json!({
            "session_id": "11111111-2222-4333-8444-555555555555",
            "transcript_path": transcript,
            "cwd": "/home/n/src/Atlas",
            "permission_mode": "default",
            "hook_event_name": "PreToolUse",
            "tool_name": "mcp__vybelog__remember",
            "tool_input": {"kind": "question", "text": "is the pin stable?"},
            "tool_use_id": "toolu_01",
            "mcp_server": {"name": "vybelog", "source": "dynamic"}
        })
    }

    fn from_subagent(transcript: &Path, agent_type: &str) -> Value {
        let mut input = from_main(transcript);
        input["agent_id"] = json!(ID);
        input["agent_type"] = json!(agent_type);
        input
    }

    fn agent(reply: &Value) -> &str {
        reply["hookSpecificOutput"]["updatedInput"]["agent"]
            .as_str()
            .expect("an agent was filled in")
    }

    /// The two files below are copied from a live session, key for key. They
    /// are the whole of what this module relies on that Claude Code does not
    /// document: where the file is, and that it has a `description`.
    #[test]
    fn a_subagent_is_named_for_the_description_its_parent_gave_it() {
        let scratch = Scratch::new("agent-tool");
        scratch.meta(
            "subagents",
            ID,
            r#"{"agentType":"general-purpose","description":"Verify probe round","toolUseId":"toolu_01TP1csoiVn7Epj1DgDKHqka","spawnDepth":1,"requestShape":"foreground","requestNonInteractive":true}"#,
        );
        let input = from_subagent(&scratch.transcript(), "general-purpose");
        let reply = identity(&input, None).expect("a reply");
        assert_eq!(agent(&reply), format!("verify-probe-round@{ID}"));
    }

    /// A workflow agent's type is the same for every one of them, so the label
    /// its workflow gave it is the only thing that tells two apart by role.
    /// Its file is one directory deeper, under the run it belongs to.
    #[test]
    fn a_workflow_agent_is_named_for_its_label() {
        let scratch = Scratch::new("workflow");
        scratch.meta(
            "subagents/workflows/wf_9633a072-abb",
            ID,
            r#"{"agentType":"workflow-subagent","description":"verify:probe","workflowPhase":"Probe","spawnDepth":1,"requestShape":"foreground","requestNonInteractive":true}"#,
        );
        let input = from_subagent(&scratch.transcript(), "workflow-subagent");
        let reply = identity(&input, None).expect("a reply");
        assert_eq!(agent(&reply), format!("verify-probe@{ID}"));
    }

    /// The day the file is not where it was: a name is still produced, from
    /// the type, and it is still a true one.
    #[test]
    fn without_a_description_the_type_is_the_role() {
        let scratch = Scratch::new("fallback");
        let transcript = scratch.transcript();
        let named = |input: &Value| agent(&identity(input, None).expect("a reply")).to_owned();

        // No file at all.
        let input = from_subagent(&transcript, "feature-dev:code-reviewer");
        assert_eq!(named(&input), format!("feature-dev-code-reviewer@{ID}"));

        // A file that is not what was expected, in each way it might not be.
        for body in [
            "not json",
            "[]",
            r#"{"agentType":"Explore"}"#,
            r#"{"description":42}"#,
            r#"{"description":"   "}"#,
            r#"{"description":"???"}"#,
        ] {
            scratch.meta("subagents", ID, body);
            let input = from_subagent(&transcript, "Explore");
            assert_eq!(named(&input), format!("explore@{ID}"), "for {body}");
        }

        // No transcript path in the input.
        let mut input = from_subagent(&transcript, "Explore");
        input.as_object_mut().unwrap().remove("transcript_path");
        assert_eq!(named(&input), format!("explore@{ID}"));
    }

    /// The id goes into a path. One that is not a plain id reads nothing.
    #[test]
    fn an_id_that_is_not_an_id_is_never_used_as_a_path() {
        let scratch = Scratch::new("traversal");
        std::fs::write(
            scratch.0.join("agent-x.meta.json"),
            r#"{"description":"planted"}"#,
        )
        .unwrap();
        for id in ["../../agent-x", "a/b", "", &"a".repeat(65)] {
            assert!(
                role_files(&scratch.transcript(), id).is_empty(),
                "{id:?} was accepted"
            );
        }
        let mut input = from_subagent(&scratch.transcript(), "Explore");
        input["agent_id"] = json!("../../x");
        assert_eq!(role(&input), None);
    }

    #[test]
    fn the_main_sessions_write_is_named_for_its_session() {
        let scratch = Scratch::new("main");
        let reply = identity(&from_main(&scratch.transcript()), None).expect("a reply");
        assert_eq!(agent(&reply), "main@11111111");
    }

    #[test]
    fn a_role_is_spelled_one_way() {
        assert_eq!(slug("Verify dispatch"), "verify-dispatch");
        assert_eq!(slug("verify:dispatch"), "verify-dispatch");
        assert_eq!(
            slug("  Apps round: web client + mobile "),
            "apps-round-web-client-mobile"
        );
        assert_eq!(
            slug("QA-18 sandbox replay prep"),
            "qa-18-sandbox-replay-prep"
        );
        assert_eq!(slug("général"), "g-n-ral");
        assert_eq!(slug("@@@"), "");

        let long = slug(&"word ".repeat(40));
        assert!(long.len() <= ROLE_MAX);
        assert!(long.ends_with("word"), "cut mid-word: {long}");
    }

    /// The rest of the call must arrive as the model wrote it: the reply
    /// replaces the whole input, so anything left out would be dropped.
    #[test]
    fn every_other_argument_is_passed_through() {
        let scratch = Scratch::new("passthrough");
        let mut input = from_subagent(&scratch.transcript(), "general-purpose");
        input["tool_input"] = json!({
            "kind": "claim", "text": "t", "config_name": "c",
            "config_values": {"repo": "api-server"}, "n": 3,
            "links": [{"edge": "supports", "to": "dec-0123456789ab"}]
        });
        let reply = identity(&input, None).expect("a reply");
        let mut sent = reply["hookSpecificOutput"]["updatedInput"].clone();
        sent.as_object_mut().unwrap().remove("agent");
        assert_eq!(sent, input["tool_input"]);
    }

    #[test]
    fn a_name_the_caller_chose_is_left_alone() {
        let scratch = Scratch::new("chosen");
        let mut input = from_subagent(&scratch.transcript(), "general-purpose");
        input["tool_input"]["agent"] = json!("verify-payments");
        assert_eq!(identity(&input, None), None);

        // An empty name is not a choice.
        input["tool_input"]["agent"] = json!("  ");
        assert!(identity(&input, None).is_some());
    }

    /// No decision is made for the user: the reply changes the input and says
    /// nothing about whether the call may run.
    #[test]
    fn the_reply_grants_no_permission() {
        let scratch = Scratch::new("permission");
        let reply = identity(&from_main(&scratch.transcript()), None).expect("a reply");
        assert!(
            reply["hookSpecificOutput"]
                .get("permissionDecision")
                .is_none()
        );
        assert!(reply.get("decision").is_none());
    }

    #[test]
    fn other_tools_and_malformed_input_are_ignored() {
        let scratch = Scratch::new("ignored");
        for tool in ["mcp__vybelog__link", "mcp__other__remember", "Bash"] {
            let mut input = from_main(&scratch.transcript());
            input["tool_name"] = json!(tool);
            assert_eq!(identity(&input, None), None, "{tool} was rewritten");
        }
        assert_eq!(identity(&json!({}), None), None);
        assert_eq!(
            identity(&json!({"tool_name": "mcp__vybelog__remember"}), None),
            None
        );
        assert_eq!(
            identity(
                &json!({"tool_name": "mcp__vybelog__remember", "tool_input": {}}),
                None
            ),
            None,
            "nothing identifies the caller, so nothing is filled in"
        );

        // A plugin registers the server under a prefixed name.
        let mut input = from_main(&scratch.transcript());
        input["tool_name"] = json!("mcp__plugin_tools__vybelog__remember");
        assert!(identity(&input, None).is_some());
    }

    fn recall_with(args: Value) -> Value {
        let scratch = Scratch::new("recall");
        let mut input = from_subagent(&scratch.transcript(), "general-purpose");
        input["tool_name"] = json!("mcp__vybelog__recall");
        input["tool_input"] = args;
        input
    }

    #[test]
    fn a_recall_is_given_a_caller_and_its_agent_is_left_alone() {
        let input = recall_with(json!({"query": "by_agent", "agent": "the-subject"}));
        let reply = identity(&input, None).expect("a recall names its caller");
        let sent = &reply["hookSpecificOutput"]["updatedInput"];
        assert_eq!(sent["agent"], "the-subject", "the subject was touched");
        assert!(sent["caller"].as_str().unwrap().ends_with(ID));
        assert_eq!(sent["query"], "by_agent");

        let bare = identity(&recall_with(json!({"query": "tracks"})), None).expect("a reply");
        let sent = &bare["hookSpecificOutput"]["updatedInput"];
        assert!(
            sent.get("agent").is_none(),
            "agent was invented on a recall"
        );
        assert!(sent["caller"].is_string());
    }

    /// A main session's read is left as it was made. Named, a coordinator
    /// that resumed a worker's track to read it would be bound there (only a
    /// main session is not, docs/06 §4.2): its later writes without `track`
    /// would attach to the worker's track, and its reads open with that
    /// track's directives.
    /// The server asks as `caller` before `agent`, so a `caller`
    /// filled beside a name the model chose as `agent` would override it.
    #[test]
    fn a_name_chosen_as_agent_on_a_recall_is_kept() {
        let chosen = recall_with(json!({"query": "resume", "agent": "verify-payments"}));
        assert_eq!(identity(&chosen, None), None);
        // A blank one is not a choice.
        let blank = recall_with(json!({"query": "resume", "agent": " "}));
        assert!(identity(&blank, None).is_some());
        // On `by_agent` and `watch` it is the subject, and the asker is named.
        for query in ["by_agent", "watch"] {
            let input = recall_with(json!({"query": query, "agent": "the-subject"}));
            let reply = identity(&input, None).expect("the asker is still named");
            let sent = &reply["hookSpecificOutput"]["updatedInput"];
            assert_eq!(sent["agent"], "the-subject");
            assert!(sent["caller"].is_string(), "{query}");
        }
    }

    #[test]
    fn a_main_sessions_recall_is_left_anonymous() {
        let scratch = Scratch::new("recall-main");
        let mut input = from_main(&scratch.transcript());
        input["tool_name"] = json!("mcp__vybelog__recall");
        input["tool_input"] = json!({"query": "resume", "track": "side"});
        assert_eq!(identity(&input, None), None);
        // Its writes are still named for its session.
        input["tool_name"] = json!("mcp__vybelog__remember");
        assert!(identity(&input, None).is_some());
    }

    #[test]
    fn a_caller_that_was_named_is_kept_and_a_recall_leaves_no_trace_in_the_state() {
        let named = recall_with(json!({"query": "resume", "caller": "b2-argon"}));
        assert_eq!(identity(&named, None), None);
        let blank = recall_with(json!({"query": "resume", "caller": " "}));
        assert!(identity(&blank, None).is_some());

        let scratch = Scratch::new("recall-state");
        let state = scratch.0.join("identity.json");
        let mut input = from_subagent(&scratch.transcript(), "general-purpose");
        input["tool_name"] = json!("mcp__plugin_x__vybelog__recall");
        input["tool_input"] = json!({"query": "resume"});
        assert!(identity(&input, Some(&state)).is_some());
        assert!(!state.exists(), "a read recorded a role lookup");
    }

    #[test]
    fn a_hold_is_named_like_a_write() {
        let scratch = Scratch::new("hold");
        let mut input = from_subagent(&scratch.transcript(), "general-purpose");
        input["tool_name"] = json!("mcp__vybelog__hold");
        input["tool_input"] = json!({"action": "acquire", "name": "vm"});
        let reply = identity(&input, None).expect("a hold is named");
        assert_eq!(agent(&reply), format!("general-purpose@{ID}"));
        assert_eq!(
            reply["hookSpecificOutput"]["updatedInput"]["name"],
            json!("vm")
        );
        // A name the caller chose is kept, as for `remember`.
        input["tool_input"]["agent"] = json!("merge-train");
        assert_eq!(identity(&input, None), None);
    }

    #[test]
    fn a_voiding_link_is_named_and_a_plain_one_is_not() {
        let scratch = Scratch::new("void");
        let mut input = from_subagent(&scratch.transcript(), "general-purpose");
        input["tool_name"] = json!("mcp__vybelog__link");
        input["tool_input"] = json!({
            "edge": "supersedes", "from": "clm-3f2a9b1c4d5e", "to": "clm-0123456789ab",
            "reason": "superseded the wrong brief", "void": true
        });
        let reply = identity(&input, None).expect("a voiding is named");
        assert_eq!(agent(&reply), format!("general-purpose@{ID}"));
        assert_eq!(
            reply["hookSpecificOutput"]["updatedInput"]["void"],
            json!(true)
        );

        input["tool_input"]["void"] = json!(false);
        assert_eq!(identity(&input, None), None, "a plain link was rewritten");
    }

    #[test]
    fn a_name_never_exceeds_the_column() {
        let input = json!({"agent_id": ID, "agent_type": "general-purpose"});
        let name = agent_name(&input, Some(&"x".repeat(400))).unwrap();
        assert_eq!(name.chars().count(), NAME_MAX);
        assert!(
            name.ends_with(&format!("@{ID}")),
            "the id is the half that is kept"
        );
    }

    /// A subagent is told the graph exists and that it need not name itself.
    /// It is not told a name: at this point the only one available would be
    /// the fallback, and its writes would then carry a different one.
    #[test]
    fn a_subagent_is_told_the_graph_exists_and_no_name() {
        let input = json!({
            "session_id": "11111111-2222-4333-8444-555555555555",
            "agent_id": ID,
            "agent_type": "general-purpose",
            "hook_event_name": "SubagentStart"
        });
        let reply = subagent_context(&input).expect("a reply");
        assert_eq!(
            reply["hookSpecificOutput"]["hookEventName"],
            "SubagentStart"
        );
        let text = reply["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(text.contains("mcp__vybelog__recall"));
        assert!(
            !text.contains(ID) && !text.contains("general-purpose"),
            "{text}"
        );
        // Every subagent pays for this text whether or not it uses the graph.
        assert!(text.contains("resume"), "{text}");
        assert!(text.len() < 900, "{} bytes of standing context", text.len());

        assert_eq!(subagent_context(&json!({"session_id": "x"})), None);
    }

    /// docs/06 §4.4 and D8 (a): the input a capture of `SubagentStart` showed
    /// holds the ids, the type and the transcript path, and no prompt or
    /// description, so the hook cannot know a track. It points to `resume`,
    /// the same for every subagent, and reads nothing else of the input: a
    /// prompt that happened to be there would not be mined for a track, since
    /// parallel spawns make any guess the wrong track's state.
    #[test]
    fn the_hook_points_to_resume_and_never_guesses_a_track() {
        let plain = json!({"session_id": "s", "agent_id": ID, "agent_type": "general-purpose",
            "transcript_path": "/x/s.jsonl", "hook_event_name": "SubagentStart"});
        let mut with_prompt = plain.clone();
        with_prompt["prompt"] = json!("track: schema/sc5c1\nDo the thing.");
        with_prompt["description"] = json!("schema-sc5c1-erasure-keys");
        assert_eq!(subagent_context(&plain), subagent_context(&with_prompt));
        let reply = subagent_context(&plain).expect("a reply");
        let text = reply["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(
            text.contains("If your task names a track, make recall(query=\"resume\", track=...)"),
            "{text}"
        );
        assert!(!text.contains("schema"), "{text}");
    }

    /// The reason for `record` and `status`: when the file moves, names revert
    /// to types and nothing else changes. The next session has to be told.
    #[test]
    fn a_run_of_missed_roles_is_reported_until_one_is_found() {
        let scratch = Scratch::new("status");
        let state = scratch.0.join("state").join("identity.json");
        let day = 24 * 60 * 60;
        let t0 = 1_800_000_000;
        assert_eq!(status(&state, t0), None, "nothing tried, nothing to say");

        // Roles are being found.
        scratch.meta("subagents", ID, r#"{"description":"Verify probe round"}"#);
        let found = from_subagent(&scratch.transcript(), "general-purpose");
        identity(&found, Some(&state)).expect("a reply");
        assert_eq!(status(&state, now()), None);

        // Then the file is no longer where it was.
        record(&state, false, Some("/t/session.jsonl"), t0);
        let line = status(&state, t0 + 100).expect("the miss is reported");
        assert!(
            line.contains("named by agent type") && line.contains("today"),
            "{line}"
        );
        assert!(line.contains("/t/session.jsonl"), "{line}");
        assert!(status(&state, t0 + 3 * day).unwrap().contains("3 days ago"));

        // An old miss is not news.
        assert_eq!(status(&state, t0 + STALE_AFTER_SECS + 1), None);

        // And one found role ends it.
        record(&state, true, None, t0 + 200);
        assert_eq!(status(&state, t0 + 300), None);

        // Order is what counts, not the clock: a miss in the same second as a
        // find is still the latest thing that happened.
        record(&state, true, None, t0 + 400);
        record(&state, false, Some("/t/session.jsonl"), t0 + 400);
        assert!(status(&state, t0 + 400).is_some());
        record(&state, true, None, t0 + 400);
        assert_eq!(status(&state, t0 + 400), None);
    }

    /// A main session's write has no role to find, so it must not count as a
    /// miss; and a state file that cannot be written stops nothing.
    #[test]
    fn only_a_subagents_lookup_is_recorded() {
        let scratch = Scratch::new("record");
        let state = scratch.0.join("identity.json");
        identity(&from_main(&scratch.transcript()), Some(&state)).expect("a reply");
        assert!(!state.exists(), "a main session's write was recorded");

        let missing = from_subagent(&scratch.transcript(), "Explore");
        identity(&missing, Some(&state)).expect("a reply");
        assert!(status(&state, now()).is_some());

        let unwritable = Path::new("/proc/vybelog-no-such-dir/identity.json");
        assert!(identity(&missing, Some(unwritable)).is_some());
    }
}
