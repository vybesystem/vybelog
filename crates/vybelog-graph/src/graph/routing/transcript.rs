//! A finished subagent's transcript, read for the numbers an outcome records
//! (docs/06 §8.4): its model, tool calls, final context and wall time.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Longest the hook spends reading.
pub const READ_FOR: Duration = Duration::from_secs(2);

/// What a transcript says of a step.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// The model of the last assistant turn, as the harness names it.
    pub model: String,
    /// Tool calls.
    pub steps: u32,
    /// Input and cache tokens of the last assistant turn.
    pub context_tokens: u64,
    /// Minutes from the first line to the last.
    pub wall_min: f64,
}

/// The model, as the tiers name it: `claude-sonnet-5-5` is `sonnet`.
pub fn tier_of(model: &str) -> String {
    let m = model.to_lowercase();
    for tier in ["haiku", "sonnet", "opus"] {
        if m.contains(tier) {
            return tier.to_string();
        }
    }
    model.to_string()
}

/// The subagent's own transcript: `agent_transcript_path` where the hook input
/// has it, else `subagents/agent-<id>.jsonl` beside the session's.
pub fn agent_transcript(input: &Value) -> Option<PathBuf> {
    let text = |k: &str| {
        input
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if let Some(p) = text("agent_transcript_path") {
        return Some(PathBuf::from(p));
    }
    let id = text("agent_id")?;
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let session = Path::new(text("transcript_path")?);
    Some(
        session
            .with_extension("")
            .join("subagents")
            .join(format!("agent-{id}.jsonl")),
    )
}

/// Read a transcript. `None` when it is missing, has no assistant turn, or
/// takes longer than `deadline` allows: a step is then simply not recorded.
pub fn summarize(path: &Path, deadline: Instant) -> Option<Summary> {
    let file = std::fs::File::open(path).ok()?;
    let mut steps = 0u32;
    let mut model: Option<String> = None;
    let mut context = 0u64;
    let (mut first, mut last) = (None, None);
    for (i, line) in BufReader::new(file).lines().enumerate() {
        if i % 64 == 0 && Instant::now() >= deadline {
            return None;
        }
        let Ok(line) = line else { return None };
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(t) = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        {
            first.get_or_insert(t);
            last = Some(t);
        }
        let Some(msg) = v.get("message").filter(|_| v["type"] == "assistant") else {
            continue;
        };
        if let Some(parts) = msg.get("content").and_then(Value::as_array) {
            steps += parts.iter().filter(|p| p["type"] == "tool_use").count() as u32;
        }
        if let Some(m) = msg.get("model").and_then(Value::as_str)
            && !m.starts_with('<')
        {
            model = Some(m.to_string());
        }
        if let Some(u) = msg.get("usage") {
            let at = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            context = at("input_tokens")
                + at("cache_read_input_tokens")
                + at("cache_creation_input_tokens");
        }
    }
    let wall_min = match (first, last) {
        (Some(a), Some(b)) => (b - a).num_milliseconds().max(0) as f64 / 60_000.0,
        _ => 0.0,
    };
    Some(Summary {
        model: model?,
        steps,
        context_tokens: context,
        wall_min: (wall_min * 10.0).round() / 10.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("dir");
        let lines = [
            r#"{"type":"user","timestamp":"2026-10-20T10:00:00Z","message":{"role":"user","content":"go"}}"#,
            r#"{"type":"assistant","timestamp":"2026-10-20T10:01:00Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":10,"cache_read_input_tokens":1000,"cache_creation_input_tokens":90},"content":[{"type":"text","text":"x"},{"type":"tool_use","name":"Bash"},{"type":"tool_use","name":"Read"}]}}"#,
            "not json at all",
            r#"{"type":"assistant","timestamp":"2026-10-20T10:12:30Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":20,"cache_read_input_tokens":2000,"cache_creation_input_tokens":80},"content":[{"type":"tool_use","name":"Edit"}]}}"#,
        ];
        std::fs::write(dir.path().join("t.jsonl"), lines.join("\n")).expect("write");
        dir
    }

    #[test]
    fn a_transcript_gives_its_numbers() {
        let dir = fixture();
        let s = summarize(
            &dir.path().join("t.jsonl"),
            Instant::now() + Duration::from_secs(5),
        )
        .expect("a summary");
        assert_eq!(s.model, "claude-sonnet-5-5");
        assert_eq!(tier_of(&s.model), "sonnet");
        assert_eq!(s.steps, 3);
        assert_eq!(s.context_tokens, 2100);
        assert_eq!(s.wall_min, 12.5);
    }

    #[test]
    fn a_malformed_transcript_gives_nothing_and_a_spent_deadline_gives_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("bad.jsonl");
        std::fs::write(&p, "{{{\n\u{0}\u{0}\nnope\n").expect("write");
        assert_eq!(summarize(&p, Instant::now() + Duration::from_secs(5)), None);
        assert_eq!(summarize(&dir.path().join("missing"), Instant::now()), None);
        let good = fixture();
        assert_eq!(
            summarize(&good.path().join("t.jsonl"), Instant::now()),
            None
        );
    }

    #[test]
    fn the_subagents_file_is_found_beside_the_session() {
        let input = serde_json::json!({"agent_id": "ab12", "transcript_path": "/x/s1.jsonl"});
        assert_eq!(
            agent_transcript(&input),
            Some(PathBuf::from("/x/s1/subagents/agent-ab12.jsonl"))
        );
        let bad = serde_json::json!({"agent_id": "../x", "transcript_path": "/x/s1.jsonl"});
        assert_eq!(agent_transcript(&bad), None);
    }
}
