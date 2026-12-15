//! Bounded retrieval.
//!
//! "Every read returns at most N tokens. Beyond the cap, return a summary
//! plus node ids to drill into. This is the same tiering as `inbox_status` →
//! preview → `get_message` in Part 1, for the same reason: **an LLM cannot read
//! and discard.** A memory that blows the context it was meant to save is worse
//! than no memory."

use serde::{Deserialize, Serialize};

/// Characters per token, approximately, for English prose and identifiers.
///
/// Deliberately conservative. Undercounting the budget truncates a little early;
/// overcounting blows the context the cap exists to protect.
const CHARS_PER_TOKEN: usize = 4;

/// A token budget for one read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    max_tokens: usize,
}

impl Default for Budget {
    /// 1,500 tokens: enough for roughly two dozen claims with their confidence,
    /// small enough that a careless query cannot dominate a session's context.
    fn default() -> Self {
        Budget { max_tokens: 1_500 }
    }
}

impl Budget {
    /// A budget of `max_tokens`, clamped to a sane range.
    pub fn new(max_tokens: usize) -> Self {
        Budget {
            max_tokens: max_tokens.clamp(100, 20_000),
        }
    }

    /// The cap, in tokens.
    pub fn max_tokens(self) -> usize {
        self.max_tokens
    }

    /// The cap, in characters.
    pub fn max_chars(self) -> usize {
        self.max_tokens * CHARS_PER_TOKEN
    }

    /// Characters held back for the truncation note when rows are withheld.
    ///
    /// The note and the withheld ids are the half of a capped reply that tells
    /// the reader what to ask for next, so they are budgeted for rather than
    /// appended and hoped for. On the live graph one read in nine was cut
    /// through the middle of them, leaving a reply that ended mid-sentence and
    /// named nothing to drill into.
    pub fn note_reserve(self) -> usize {
        (self.max_chars() / 3).min(400)
    }

    /// Row limit to request from SQL, given an expected row width.
    ///
    /// Bounding in the query as well as in the formatter keeps a runaway result
    /// set from being fetched at all, rather than fetched and then discarded.
    pub fn row_limit(self, approx_chars_per_row: usize) -> u32 {
        let rows = self.max_chars() / approx_chars_per_row.max(1);
        rows.clamp(1, 500) as u32
    }
}

/// A result set trimmed to fit a [`Budget`].
///
/// Deliberately reports no grand total. Two separate things cut a result short
/// — the SQL `LIMIT` and the character budget — and a "total" that counted only
/// what was fetched would be a confident, wrong number. The model's whole subject is
/// beliefs that were confidently wrong, so this type says exactly what it knows:
/// what it is returning, what it saw and dropped, and whether more exist beyond
/// the horizon it looked at.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bounded<T> {
    /// The rows that fitted.
    pub items: Vec<T>,
    /// Ids of rows that were fetched but not returned, because they did not
    /// fit the character budget or fell past the row limit, so the caller can
    /// drill into them deliberately.
    pub elided_ids: Vec<String>,
    /// Whether the query hit its row limit, meaning further matches exist that
    /// were never fetched and whose ids are therefore unknown.
    pub more_available: bool,
}

impl<T> Bounded<T> {
    /// Trim `items` to the budget.
    ///
    /// `row_limit` is the limit that was applied in SQL; callers should fetch
    /// `row_limit + 1` rows so that overflow is detectable rather than assumed.
    pub fn fit(
        items: Vec<T>,
        budget: Budget,
        row_limit: usize,
        render: impl FnMut(&T) -> usize,
        id_of: impl FnMut(&T) -> String,
    ) -> Self {
        Self::fit_chars(
            items,
            budget.max_chars(),
            budget.note_reserve(),
            row_limit,
            render,
            id_of,
        )
    }

    /// [`Bounded::fit`] against a character cap, for a caller that has already
    /// spent part of its budget on something else.
    ///
    /// `render` must return the rendered size of a row, not an estimate of it:
    /// the cap is only as good as the sizes it adds up.
    pub fn fit_chars(
        mut items: Vec<T>,
        cap: usize,
        note_reserve: usize,
        row_limit: usize,
        mut render: impl FnMut(&T) -> usize,
        mut id_of: impl FnMut(&T) -> String,
    ) -> Self {
        let more_available = items.len() > row_limit;
        // Rows past the limit were still fetched, so their ids are known and
        // are reported with the rest. A read that merges several queries can
        // hold many of these; dropping them would withhold rows by name
        // unknown when the names were in hand.
        let overflow = if more_available {
            items.split_off(row_limit)
        } else {
            Vec::new()
        };

        // A complete result needs no note, so it may use the whole cap. Only a
        // result that will carry one gives up the reserve.
        let sizes: Vec<usize> = items.iter().map(&mut render).collect();
        let complete = !more_available && sizes.iter().sum::<usize>() <= cap;
        let cap = if complete {
            cap
        } else {
            cap.saturating_sub(note_reserve)
        };

        let mut used = 0usize;
        let mut kept = Vec::new();
        let mut elided = Vec::new();
        for (item, size) in items.into_iter().zip(sizes) {
            // Always keep at least one row: a budget too small for even a
            // single result should still answer the question, not return
            // nothing and look like "no matches".
            if !kept.is_empty() && used + size > cap {
                elided.push(id_of(&item));
            } else {
                used += size;
                kept.push(item);
            }
        }
        elided.extend(overflow.iter().map(&mut id_of));
        Bounded {
            items: kept,
            elided_ids: elided,
            more_available,
        }
    }

    /// Whether anything was withheld, by either mechanism.
    pub fn truncated(&self) -> bool {
        !self.elided_ids.is_empty() || self.more_available
    }

    /// A one-line note for a model reading this result, or `None` if complete.
    pub fn note(&self) -> Option<String> {
        if !self.truncated() {
            return None;
        }
        let mut s = format!("showing {}", self.items.len());
        if !self.elided_ids.is_empty() {
            s.push_str(&format!(
                "; {} more fetched but withheld by the budget",
                self.elided_ids.len()
            ));
        }
        if self.more_available {
            s.push_str("; further matches exist beyond the row limit — narrow the query or raise the budget");
        }
        Some(s)
    }

    /// The withheld ids as one line of at most `max_chars`, or `None` when
    /// every fetched row was shown.
    ///
    /// When the ids themselves do not fit, the line says how many were left
    /// off: a list that silently stopped would be the same defect as a result
    /// that silently stopped.
    pub fn withheld_line(&self, max_chars: usize) -> Option<String> {
        if self.elided_ids.is_empty() {
            return None;
        }
        const HEAD: &str = "withheld ids:";
        // Room for the longest tail this can end with.
        let tail_room = format!(" (+{} more)", self.elided_ids.len()).len();
        let mut line = String::from(HEAD);
        let mut shown = 0usize;
        for id in &self.elided_ids {
            if shown > 0 && line.len() + 1 + id.len() + tail_room > max_chars {
                break;
            }
            line.push(' ');
            line.push_str(id);
            shown += 1;
        }
        let left = self.elided_ids.len() - shown;
        if left > 0 {
            line.push_str(&format!(" (+{left} more)"));
        }
        Some(line)
    }
}
