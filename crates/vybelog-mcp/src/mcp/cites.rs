//! Noticing a cited node id that no write returned (docs/06 §9.4).
//!
//! The coordinator twice cited an id before writing the node. An id is known
//! only from the write that returned it, so a `remember` whose text cites one
//! that does not resolve says so, as it does for a clock time. The write still
//! happens: a warning, not a refusal, because the node may be written next.

use vybelog_core::id::{ID_HASH_LEN, NodeId};
use vybelog_graph::GraphStore;

/// The most ids looked up for one write.
const MAX_CHECKED: usize = 12;

/// Every well-formed node id in `text` (a known prefix, a dash, 12 lowercase
/// hex digits, on word boundaries), once each, in order.
pub fn ids_in(text: &str) -> Vec<NodeId> {
    let bytes = text.as_bytes();
    let mut found: Vec<NodeId> = Vec::new();
    let mut i = 0;
    while i + 4 + ID_HASH_LEN <= bytes.len() {
        let before_ok = i == 0 || !is_word(bytes[i - 1]);
        if before_ok && bytes[i + 3] == b'-' && bytes[i..i + 3].iter().all(u8::is_ascii_lowercase) {
            let end = i + 4 + ID_HASH_LEN;
            let after_ok = end == bytes.len() || !is_word(bytes[end]);
            if after_ok
                && let Some(raw) = text.get(i..end)
                && let Ok(id) = NodeId::parse(raw)
            {
                if !found.contains(&id) {
                    found.push(id);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    found
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// The ids cited in `texts` that name no node, as a note to append to the
/// write's reply; empty when all resolve or the lookup could not be made.
pub async fn unresolved_note(store: &GraphStore, texts: &[&str], own: Option<&NodeId>) -> String {
    let mut cited: Vec<NodeId> = Vec::new();
    for text in texts {
        for id in ids_in(text) {
            if Some(&id) != own && !cited.contains(&id) {
                cited.push(id);
            }
        }
    }
    cited.truncate(MAX_CHECKED);
    let mut missing: Vec<String> = Vec::new();
    for id in &cited {
        let row: Result<Option<(i64,)>, _> = sqlx::query_as("SELECT 1 FROM `node` WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(store.pool())
            .await;
        match row {
            Ok(None) => missing.push(id.to_string()),
            Ok(Some(_)) => {}
            // A failed lookup is not evidence of a guess.
            Err(_) => return String::new(),
        }
    }
    if missing.is_empty() {
        return String::new();
    }
    format!(
        "  note: {} cited here, but no node has that id. An id is known only from the write \
         that returned it, so one cited before its node is written is a guess. Write the node \
         first and cite what it returned, or correct the text (the node is already written; \
         write the corrected text and supersede it).\n",
        missing.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_ids_on_word_boundaries_only() {
        let text = "see dec-0123456789ab and (clm-abcdef012345), not xdec-0123456789ab, \
                    nor dec-0123456789abc, nor foo-0123456789ab; again dec-0123456789ab";
        let ids: Vec<String> = ids_in(text).iter().map(ToString::to_string).collect();
        assert_eq!(ids, ["dec-0123456789ab", "clm-abcdef012345"]);
    }
}
