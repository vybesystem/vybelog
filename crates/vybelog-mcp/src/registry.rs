//! Which project a client's directory belongs to.
//!
//! A write through the bare `/mcp` endpoint names no project, and once landed
//! in no project silently: an agent of another harness, configured with the
//! machine-wide endpoint, wrote its notes where no project-scoped read could
//! find them. When such a client offers MCP roots, the project can be derived
//! from them instead — as `scripts/register-project.sh` registered it.
//!
//! That script registers a project by giving its directory a `local`-scope MCP
//! entry, in `~/.claude.json`, whose URL names `/mcp/<project>`. So that file
//! is the registry: this reads `projects.<dir>.mcpServers.vybelog.url` and
//! nothing else, and never writes it.
//!
//! Not `vybelog project-name`: that names a directory by its own name, so
//! `.../acme/platform` would be `platform`, not the `acme` its parent was
//! registered as. The longest registered directory that holds the root wins.

use std::path::PathBuf;

pub use vybelog_graph::project::Registry;

/// The local directory a `file://` root URI names, percent-decoded.
pub fn root_dir(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file://localhost/x` and `file:///x` both name `/x`.
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = path
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn registry(json: &str) -> (tempfile::TempDir, Registry) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude.json");
        std::fs::write(&path, json).unwrap();
        (dir, Registry::new(path))
    }

    const CONFIG: &str = r#"{
      "mcpServers": {"vybelog": {"type": "http", "url": "http://127.0.0.1:8377/mcp"}},
      "projects": {
        "/home/u/src/Atlas": {"mcpServers": {"vybelog": {"type": "http", "url": "http://127.0.0.1:8377/mcp/atlas"}}},
        "/home/u/src/Atlas/vendor/Vendored": {"mcpServers": {"vybelog": {"url": "http://127.0.0.1:8377/mcp/vendored/"}}},
        "/home/u/src/Other": {"mcpServers": {"something-else": {"url": "http://x/mcp/other"}}},
        "/home/u/src/Bad": {"mcpServers": {"vybelog": {"url": "http://127.0.0.1:8377/mcp/Not_A_Name"}}}
      }
    }"#;

    /// A root inside a registered directory takes that directory's project,
    /// and the longest registered directory wins.
    #[test]
    fn a_root_takes_the_project_of_the_longest_registered_directory() {
        let (_dir, reg) = registry(CONFIG);
        let project = |dir: &str| reg.project_for(Path::new(dir)).map(|(p, _)| p);
        assert_eq!(project("/home/u/src/Atlas").as_deref(), Some("atlas"));
        assert_eq!(
            project("/home/u/src/Atlas/platform").as_deref(),
            Some("atlas")
        );
        assert_eq!(
            project("/home/u/src/Atlas/vendor/Vendored/src").as_deref(),
            Some("vendored")
        );
        // Not by its own name, and not by a prefix of a name.
        assert_eq!(project("/home/u/src/AtlasTwo"), None);
        assert_eq!(project("/home/u/src/Other"), None);
        assert_eq!(project("/home/u/src/Bad"), None);
        assert_eq!(project("/elsewhere"), None);
    }

    #[test]
    fn a_missing_or_malformed_registry_registers_nothing() {
        let (_dir, reg) = registry("not json");
        assert!(reg.projects().is_empty());
        assert!(
            Registry::new("/nonexistent/claude.json")
                .projects()
                .is_empty()
        );
    }

    #[test]
    fn a_file_root_names_a_directory() {
        assert_eq!(
            root_dir("file:///home/u/src/My%20Atlas"),
            Some(PathBuf::from("/home/u/src/My Atlas"))
        );
        assert_eq!(
            root_dir("file://localhost/home/u"),
            Some(PathBuf::from("/home/u"))
        );
        assert_eq!(root_dir("https://example.com/x"), None);
        assert_eq!(root_dir("file://host/x"), None);
    }
}
