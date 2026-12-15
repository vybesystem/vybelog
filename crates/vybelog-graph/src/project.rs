//! Project names.
//!
//! One graph serves every project on the machine, and a project is told apart
//! by a name: the `<project>` in an `/mcp/<project>` endpoint, the `project`
//! on a `Run`, and the `--project` a hook passes. The three have to agree
//! without anyone typing the name twice, so there is one rule for what a name
//! is and one way to derive it from a directory.

use std::path::{Component, Path, PathBuf};

use crate::error::{GraphError, Result};
use crate::schema::PROJECT_LEN;

/// Check a project name: lowercase letters, digits, `-` and `_`, starting
/// with a letter or digit, at most [`PROJECT_LEN`] characters.
///
/// Narrow on purpose. The name arrives in a URL path, and a path segment that
/// is anything else is more likely a mistyped endpoint than a project.
pub fn project_name(name: &str) -> Result<&str> {
    let ok = (1..=PROJECT_LEN).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && name.as_bytes()[0].is_ascii_alphanumeric();
    if ok {
        Ok(name)
    } else {
        Err(GraphError::Project(format!(
            "{name:?} is not a project name: use 1-{PROJECT_LEN} lowercase letters, digits, `-` or \
             `_`, starting with a letter or digit"
        )))
    }
}

/// The project name for a directory: its last component, lowercased, with
/// every run of other characters turned into one `-`.
///
/// `~/src/Atlas` is `atlas`; `~/src/My App (v2)` is `my-app-v2`. `None` when
/// nothing usable is left, as for `/`.
pub fn project_of(dir: &Path) -> Option<String> {
    let base = dir.file_name()?.to_string_lossy().to_lowercase();
    let mut name = String::with_capacity(base.len());
    for ch in base.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
            name.push(ch);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name: String = name
        .trim_matches(['-', '_'])
        .chars()
        .take(PROJECT_LEN)
        .collect();
    let name = name.trim_end_matches('-').to_string();
    project_name(&name).is_ok().then_some(name)
}

/// The registered projects, read from a Claude Code configuration file.
#[derive(Debug, Clone)]
pub struct Registry {
    path: PathBuf,
}

impl Registry {
    /// The registry in this file.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Registry { path: path.into() }
    }

    /// `~/.claude.json`, where `register-project.sh` registers projects.
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude.json"))
    }

    /// Every registered directory and its project.
    ///
    /// Read afresh on each call: it is consulted only for a write that
    /// arrived with no project, and a registration made a minute ago should
    /// count. An unreadable or malformed file registers nothing.
    pub fn projects(&self) -> Vec<(PathBuf, String)> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let Ok(config) = serde_json::from_str::<serde_json::Value>(&text) else {
            tracing::warn!(path = %self.path.display(), "the project registry is not JSON");
            return Vec::new();
        };
        let Some(projects) = config
            .get("projects")
            .and_then(serde_json::Value::as_object)
        else {
            return Vec::new();
        };
        projects
            .iter()
            .filter_map(|(dir, entry)| {
                let url = entry
                    .pointer("/mcpServers/vybelog/url")
                    .and_then(serde_json::Value::as_str)?;
                Some((PathBuf::from(dir), project_in_url(url)?))
            })
            .collect()
    }

    /// The project registered for the longest directory holding `dir`, and
    /// that directory.
    pub fn project_for(&self, dir: &Path) -> Option<(String, PathBuf)> {
        self.projects()
            .into_iter()
            .filter(|(root, _)| dir.starts_with(root))
            .max_by_key(|(root, _)| root.components().count())
            .map(|(root, project)| (project, root))
    }
}

/// The project a registered URL's path names: `http://host/mcp/<project>`.
fn project_in_url(url: &str) -> Option<String> {
    let path = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = &path[path.find('/')?..];
    let name = path.trim_end_matches('/').strip_prefix("/mcp/")?;
    project_name(name).ok().map(str::to_owned)
}

/// The directory a linked git worktree belongs to, or `dir`'s own checkout.
///
/// Walks up from `dir` to the first `.git`. A directory there is a checkout
/// and is returned. A file there is `gitdir: <path>`, which for a linked
/// worktree is `<main>/.git/worktrees/<name>`; its `commondir` file (or, where
/// it has none, that shape) leads to `<main>/.git`, and the parent of that is
/// the main checkout. Only files are read: nothing is spawned, so this is as
/// fast as a hook needs.
pub fn main_checkout(dir: &Path) -> Option<PathBuf> {
    let at = dir.ancestors().find(|a| a.join(".git").exists())?;
    let dot_git = at.join(".git");
    if dot_git.is_dir() {
        return Some(at.to_path_buf());
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let gitdir = normal(&at.join(gitdir));
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(rel) => normal(&gitdir.join(rel.trim())),
        Err(_) => match gitdir.parent() {
            Some(w) if w.file_name().is_some_and(|n| n == "worktrees") => w.parent()?.to_path_buf(),
            // A submodule or other separate git directory: its own checkout.
            _ => return Some(at.to_path_buf()),
        },
    };
    if common.file_name().is_some_and(|n| n == ".git") {
        common.parent().map(Path::to_path_buf)
    } else {
        // A bare repository's worktrees have no main checkout of their own.
        Some(at.to_path_buf())
    }
}

/// A path with its `.` and `..` folded away, without touching the disk.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The project a session in `cwd` belongs to, the way the server decides it:
/// the registered directory at or above `cwd`; failing that, the one at or
/// above the main checkout of the git worktree `cwd` is in. `None` when no
/// registered directory holds either: a caller then reads and writes nothing,
/// rather than guess a project from a directory's name.
pub fn project_at(registry: &Registry, cwd: &Path) -> Option<String> {
    if !cwd.is_absolute() {
        return None;
    }
    // `Path::starts_with` compares components, and `..` is one: unfolded,
    // `<registered>/../elsewhere` would be taken for the registered directory.
    let cwd = normal(cwd);
    registry
        .project_for(&cwd)
        .or_else(|| registry.project_for(&main_checkout(&cwd)?))
        .map(|(project, _)| project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_names_its_project() {
        assert_eq!(
            project_of(Path::new("/home/n/src/Atlas")).as_deref(),
            Some("atlas")
        );
        assert_eq!(
            project_of(Path::new("/src/My App (v2)/")).as_deref(),
            Some("my-app-v2")
        );
        assert_eq!(
            project_of(Path::new("/src/my_tool")).as_deref(),
            Some("my_tool")
        );
        assert_eq!(project_of(Path::new("/")), None);
        assert_eq!(project_of(Path::new("/src/---")), None);
    }

    /// Whatever a directory derives must be accepted as an endpoint's project,
    /// or a hook and its server would disagree about where a session is.
    #[test]
    fn every_derived_name_is_a_valid_name() {
        for dir in [
            "/a/Atlas",
            "/a/x.y.z",
            "/a/9lives",
            "/a/_private",
            &format!("/a/{}", "w".repeat(200)),
        ] {
            let name = project_of(Path::new(dir)).expect("a name");
            assert!(project_name(&name).is_ok(), "{dir} derived {name:?}");
        }
    }

    #[test]
    fn names_that_are_not_projects_are_refused() {
        for bad in ["", "Atlas", "a/b", "-x", "a b", "mcp.json", &"w".repeat(65)] {
            assert!(project_name(bad).is_err(), "{bad:?} was accepted");
        }
    }

    /// A registry registering `main` as `atlas`.
    fn registry_of(dir: &Path, main: &Path) -> Registry {
        let file = dir.join("claude.json");
        let json = serde_json::json!({"projects": {main.to_str().unwrap(): {"mcpServers": {
            "vybelog": {"url": "http://127.0.0.1:8377/mcp/atlas"}}}}});
        std::fs::write(&file, json.to_string()).unwrap();
        Registry::new(file)
    }

    /// A main checkout, and a linked worktree of it kept elsewhere, as
    /// `git worktree add ../wt` leaves them.
    fn worktree(root: &Path, with_commondir: bool) -> (PathBuf, PathBuf) {
        let main = root.join("src").join("Atlas");
        let admin = main.join(".git").join("worktrees").join("wt");
        std::fs::create_dir_all(&admin).unwrap();
        let wt = root.join("elsewhere").join("wt");
        std::fs::create_dir_all(wt.join("deep").join("er")).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        if with_commondir {
            std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        }
        (main, wt)
    }

    #[test]
    fn a_worktree_belongs_to_its_main_checkouts_project() {
        for with_commondir in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let (main, wt) = worktree(root.path(), with_commondir);
            let reg = registry_of(root.path(), &main);
            assert_eq!(main_checkout(&wt).as_deref(), Some(main.as_path()));
            // The worktree, a directory inside it, the main checkout, a
            // directory inside that: one project.
            for cwd in [
                wt.clone(),
                wt.join("deep").join("er"),
                main.clone(),
                main.join("crates"),
            ] {
                assert_eq!(
                    project_at(&reg, &cwd).as_deref(),
                    Some("atlas"),
                    "{} (commondir {with_commondir})",
                    cwd.display()
                );
            }
        }
    }

    #[test]
    fn a_worktree_inside_the_registered_directory_needs_no_git_at_all() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("Atlas");
        let wt = main.join(".claude").join("worktrees").join("agent-ab12");
        std::fs::create_dir_all(&wt).unwrap();
        let reg = registry_of(root.path(), &main);
        assert_eq!(project_at(&reg, &wt).as_deref(), Some("atlas"));
    }

    #[test]
    fn a_directory_no_registered_one_holds_has_no_project() {
        let root = tempfile::tempdir().unwrap();
        let (main, _) = worktree(root.path(), true);
        let reg = registry_of(root.path(), &main);
        let stray = root.path().join("stray");
        std::fs::create_dir_all(&stray).unwrap();
        assert_eq!(project_at(&reg, &stray), None);
        // A worktree of a checkout nobody registered.
        let other = tempfile::tempdir().unwrap();
        let (_, other_wt) = worktree(other.path(), true);
        assert_eq!(project_at(&reg, &other_wt), None);
        // Not named by its own name, even where that is a valid project name.
        assert_eq!(project_at(&reg, Path::new("atlas")), None);
        assert_eq!(project_at(&reg, Path::new("/")), None);
        // A path that leaves the registered directory by `..` is not in it.
        assert_eq!(
            project_at(&reg, &main.join("..").join("..").join("stray")),
            None
        );
        assert_eq!(
            project_at(&reg, &main.join("crates").join("..").join("docs")).as_deref(),
            Some("atlas")
        );
    }
}
