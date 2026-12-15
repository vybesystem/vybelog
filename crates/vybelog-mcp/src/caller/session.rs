//! The opencode session a request names (docs/08 §3.2).
//!
//! opencode sends every MCP call with `_meta["ai.opencode/sessionID"]`, distinct
//! for a session and each of its subagents. Its plugin names the writer itself,
//! as the Claude Code identity hook does; this is the fallback for a write it
//! did not see, so that an opencode agent's node is never attributed to the
//! server's own name. An id that is not a plain token is ignored: it ends up in
//! a name, and the lock directory's owner files are named from names.

use rmcp::model::JsonObject;

/// The `_meta` key opencode names the session under.
pub const SESSION_META: &str = "ai.opencode/sessionID";

/// The longest session id taken.
const MAX_LEN: usize = 64;

/// The session `meta` names, if it is a plain token.
pub fn opencode_session(meta: &JsonObject) -> Option<&str> {
    let id = meta.get(SESSION_META)?.as_str()?.trim();
    let plain = !id.is_empty()
        && id.len() <= MAX_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    plain.then_some(id)
}

/// The writer a session's call is attributed to: `opencode@<session>`.
pub fn agent_name(session: &str) -> String {
    format!("opencode@{session}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(v: serde_json::Value) -> JsonObject {
        let serde_json::Value::Object(m) = json!({ SESSION_META: v }) else {
            unreachable!()
        };
        m
    }

    #[test]
    fn a_plain_session_id_is_taken_and_anything_else_is_not() {
        assert_eq!(
            opencode_session(&meta(json!("ses_d945df87bffepAtJqYPYwhvEtA"))),
            Some("ses_d945df87bffepAtJqYPYwhvEtA")
        );
        for bad in [
            json!(""),
            json!("ses bad"),
            json!("a/../b"),
            json!(7),
            json!("x".repeat(65)),
        ] {
            assert_eq!(opencode_session(&meta(bad.clone())), None, "{bad}");
        }
        assert_eq!(opencode_session(&JsonObject::new()), None);
    }
}
