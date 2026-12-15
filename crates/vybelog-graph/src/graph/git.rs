//! Reading a repository's state from git (docs/06 §7.3).
//!
//! Read-only by construction: the only subcommands run are `rev-parse`,
//! `merge-base --is-ancestor` and `rev-list --count`, so nothing here can
//! fetch, push, or write to a repository. Remote-tracking refs are as fresh as
//! the last fetch or push from this machine; nothing here refreshes them.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::pushes::PushState;

/// Why one git call gave no answer.
#[derive(Debug)]
enum Fail {
    /// Git ran and said no (exit code, trimmed stderr).
    Said(Option<i32>, String),
    /// It could not be run, or ran out of time.
    Broken(String),
}

/// `git -C repo`, in the environment every read of a repository here uses:
/// never wait for a lock or a prompt, never rewrite the index's stat cache, and
/// never fetch a missing object from the remote of a partial clone. Routing's
/// `git diff-tree` is built on this too (docs/06 §8.3).
pub(crate) fn command(repo: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(repo)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1");
    c
}

/// Run `git -C repo <args>` with a deadline; the stdout on success.
fn git(repo: &Path, args: &[&str], deadline: Instant) -> Result<String, Fail> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(Fail::Broken("git read time spent".to_owned()));
    }
    let mut child = command(repo)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Fail::Broken(format!("cannot run git: {e}")))?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let (mut out, mut err) = (String::new(), String::new());
                if let Some(mut s) = child.stdout.take() {
                    let _ = s.read_to_string(&mut out);
                }
                if let Some(mut s) = child.stderr.take() {
                    let _ = s.read_to_string(&mut err);
                }
                return if status.success() {
                    Ok(out.trim().to_owned())
                } else {
                    Err(Fail::Said(status.code(), err.trim().to_owned()))
                };
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fail::Broken("git did not answer in time".to_owned()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(Fail::Broken(format!("cannot wait for git: {e}"))),
        }
    }
}

fn why(f: Fail) -> String {
    match f {
        Fail::Said(_, msg) if !msg.is_empty() => msg.lines().next().unwrap_or("").to_owned(),
        Fail::Said(code, _) => format!(
            "git exited {}",
            code.map_or("by signal".into(), |c| c.to_string())
        ),
        Fail::Broken(m) => m,
    }
}

/// A commit name git is safe to be given: hex only, so it can never be read
/// as an option.
pub fn valid_commit(c: &str) -> bool {
    (4..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A branch name safe to put after `refs/heads/`.
pub fn valid_branch(b: &str) -> bool {
    !b.is_empty()
        && !b.starts_with('-')
        && !b.starts_with('/')
        && !b.contains("..")
        && !b
            .bytes()
            .any(|c| c.is_ascii_control() || b" ~^:?*[\\{".contains(&c))
}

/// What a write needs to know about the commit it is recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The repository's top-level directory.
    pub top: String,
    /// The full commit hash.
    pub commit: String,
    /// The branch's tip.
    pub tip: String,
    /// Whether the commit is reachable from the branch.
    pub on_branch: bool,
}

/// Check at write time: a repository, an existing branch, a commit that resolves.
pub fn check(repo: &Path, branch: &str, commit: &str) -> Result<Checked, String> {
    if !valid_commit(commit) {
        return Err(format!("`commit` {commit:?} is not a hex commit id"));
    }
    if !valid_branch(branch) {
        return Err(format!("`branch` {branch:?} is not a usable branch name"));
    }
    if !repo.is_absolute() {
        return Err(format!(
            "`repo` {} must be an absolute path",
            repo.display()
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let top = git(repo, &["rev-parse", "--show-toplevel"], deadline).map_err(|f| {
        format!(
            "`repo` {} is not a git repository: {}",
            repo.display(),
            why(f)
        )
    })?;
    let tip = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
        deadline,
    )
    .map_err(|_| format!("branch {branch} does not exist in {}", repo.display()))?;
    let full = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{commit}^{{commit}}"),
        ],
        deadline,
    )
    .map_err(|_| format!("commit {commit} does not resolve in {}", repo.display()))?;
    let on_branch = full == tip
        || git(
            repo,
            &["merge-base", "--is-ancestor", &full, &tip],
            deadline,
        )
        .is_ok();
    Ok(Checked {
        top,
        commit: full,
        tip,
        on_branch,
    })
}

/// Where `commit` of `branch` stands against the branch's upstream, with a
/// deadline for all the calls it takes.
pub fn state(repo: &Path, branch: &str, commit: &str, deadline: Instant) -> PushState {
    let unknown = |s: String| PushState::Unknown(s);
    if !valid_commit(commit) || !valid_branch(branch) {
        return unknown("the entry's branch or commit is malformed".to_owned());
    }
    if let Err(f) = git(repo, &["rev-parse", "--git-dir"], deadline) {
        return unknown(format!("cannot read {}: {}", repo.display(), why(f)));
    }
    let tip = match git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
        deadline,
    ) {
        Ok(t) => t,
        Err(Fail::Said(..)) => return unknown(format!("branch {branch} no longer exists")),
        Err(f) => return unknown(why(f)),
    };
    let full = match git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{commit}^{{commit}}"),
        ],
        deadline,
    ) {
        Ok(c) => c,
        Err(Fail::Said(..)) => return unknown(format!("commit {commit} is not in the repository")),
        Err(f) => return unknown(why(f)),
    };
    let upstream = match git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{branch}@{{upstream}}^{{commit}}"),
        ],
        deadline,
    ) {
        Ok(u) => u,
        Err(Fail::Said(..)) => {
            return unknown(format!(
                "{branch} has no upstream (none configured, or its remote-tracking ref is absent)"
            ));
        }
        Err(f) => return unknown(why(f)),
    };
    match git(
        repo,
        &["merge-base", "--is-ancestor", &full, &upstream],
        deadline,
    ) {
        Ok(_) => return PushState::Pushed,
        Err(Fail::Said(Some(1), _)) => {}
        Err(f) => return unknown(why(f)),
    }
    if full == tip {
        return PushState::Pending;
    }
    match git(
        repo,
        &["merge-base", "--is-ancestor", &full, &tip],
        deadline,
    ) {
        Ok(_) => {}
        Err(Fail::Said(Some(1), _)) => {
            return unknown(format!(
                "commit is no longer on {branch} (rewritten or reset), and not on its upstream"
            ));
        }
        Err(f) => return unknown(why(f)),
    }
    match git(
        repo,
        &["rev-list", "--count", &format!("{full}..{tip}")],
        deadline,
    ) {
        Ok(n) => match n.parse::<u32>() {
            Ok(beyond) if beyond > 0 => PushState::Moved { beyond },
            _ => PushState::Pending,
        },
        Err(f) => unknown(why(f)),
    }
}
