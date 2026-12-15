//! Turning bounded result sets into the text a model actually reads.
//!
//! "Every read returns at most N tokens. Beyond the cap, return a summary
//! plus node ids to drill into. [...] **an LLM cannot read and discard.** A
//! memory that blows the context it was meant to save is worse than no memory."
//!
//! Two rules follow, and both are enforced here rather than at each call site,
//! because a call site is exactly the place a rule gets forgotten:
//!
//! 1. **Lines, not JSON.** A JSON dump of `ClaimRow` spends about half its
//!    characters on repeated key names and nulls. `ClaimRow::summary()` already
//!    renders the line the motivating session argued over — *"166% worse (n=5,
//!    sigma=0.4, ...)"* — so the reader gets the belief and its strength for
//!    the price of the belief.
//! 2. **Truncation is never silent.** When [`Bounded`] withheld anything, the
//!    reply says so *and* lists the ids withheld. A result that looks complete
//!    but is not is the failure vybelog exists to prevent: beliefs that were
//!    confidently wrong.

use vybelog_graph::Budget;
use vybelog_graph::budget::Bounded;

/// Appended where a single row had to be cut to fit.
const CUT: &str = "\n-- cut: longer than the token budget; raise max_tokens to read the rest\n";

/// Render a bounded result as one line per row, plus the truncation note.
///
/// `empty` is used when nothing matched, because an empty string reads as a
/// broken tool while "no active claims mention that" reads as an answer.
pub fn lines<T>(
    result: &Bounded<T>,
    budget: Budget,
    empty: &str,
    line: impl Fn(&T) -> String,
) -> String {
    if result.items.is_empty() && result.elided_ids.is_empty() {
        return empty.to_owned();
    }

    let mut out = String::new();
    for item in &result.items {
        out.push_str(&line(item));
        out.push('\n');
    }
    finish(out, result, budget)
}

/// Close a reply: the rows already rendered, then the note for what was
/// withheld, the whole within the budget.
///
/// The note is laid out first and the rows are given what is left, never the
/// other way round. Rows that did not fit are named in the note; a note that
/// did not fit named nothing, and that is how one capped read in nine on the
/// live graph came back cut mid-sentence with no ids to ask for.
pub fn finish<T>(rows: String, result: &Bounded<T>, budget: Budget) -> String {
    let note = note(result, budget);
    let mut out = cut(rows, budget.max_chars().saturating_sub(note.len()));
    out.push_str(&note);
    out
}

/// The truncation note, or nothing when the result is complete.
///
/// `Bounded::note` is `None` exactly when the result is complete, so this is
/// the one place that decides whether the caller is told it is seeing
/// everything. Do not make it conditional on anything else.
fn note<T>(result: &Bounded<T>, budget: Budget) -> String {
    let Some(summary) = result.note() else {
        return String::new();
    };
    let mut out = format!("-- {summary}\n");
    // The model asks for "a summary plus node ids to drill into"; the summary
    // gives the count, these give the handles.
    let room = budget.note_reserve().saturating_sub(out.len() + 4).max(48);
    if let Some(ids) = result.withheld_line(room) {
        out.push_str(&format!("-- {ids}\n"));
    }
    out
}

/// Cut `text` to at most `cap` bytes, saying so if anything was lost.
fn cut(mut text: String, cap: usize) -> String {
    if text.len() <= cap {
        return text;
    }
    // Cut on a char boundary; ids and reasons are UTF-8 and a byte-sliced
    // reply would be a panic, not a truncation.
    let mut at = cap.saturating_sub(CUT.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    text.truncate(at);
    text.push_str(CUT);
    text
}

/// Clamp an already-short reply to a budget.
///
/// Write confirmations are bounded by construction — one id and a line per
/// link — but the rule is bounded outputs from **every** tool, and
/// a rule with an exemption for the outputs that happen to be small today is
/// not a rule. A caller who asks `remember` to assert fifty links gets the
/// same treatment as a caller who asks `recall` for the whole graph.
pub fn clamp(text: String, budget: Budget) -> String {
    cut(text, budget.max_chars())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize, width: usize) -> Vec<(String, String)> {
        (0..n)
            .map(|i| (format!("clm-{i:012x}"), "x".repeat(width)))
            .collect()
    }

    fn fit(items: Vec<(String, String)>, budget: Budget) -> Bounded<(String, String)> {
        let limit = items.len();
        Bounded::fit(
            items,
            budget,
            limit,
            |r| r.0.len() + r.1.len() + 4,
            |r| r.0.clone(),
        )
    }

    fn render(result: &Bounded<(String, String)>, budget: Budget) -> String {
        lines(result, budget, "nothing", |r| format!("[{}] {}", r.0, r.1))
    }

    /// The regression this module was rewritten for: rows a little wider than
    /// the old estimate pushed the note past the cap, and the cap cut it off.
    #[test]
    fn a_capped_reply_still_names_what_it_withheld() {
        let budget = Budget::new(300);
        let result = fit(rows(12, 240), budget);
        assert!(!result.elided_ids.is_empty(), "the fixture must overflow");

        let out = render(&result, budget);
        assert!(
            out.len() <= budget.max_chars(),
            "{} over the cap",
            out.len()
        );
        assert!(out.contains("-- showing"), "no truncation note:\n{out}");
        let first_withheld = &result.elided_ids[0];
        assert!(
            out.contains(first_withheld.as_str()),
            "the first withheld id is not in the reply:\n{out}"
        );
    }

    /// One row larger than the whole budget is cut, and says so, rather than
    /// being returned whole or dropped.
    #[test]
    fn a_row_larger_than_the_budget_is_cut_and_flagged() {
        let budget = Budget::new(100);
        let result = fit(rows(2, 2_000), budget);
        let out = render(&result, budget);
        assert!(out.len() <= budget.max_chars());
        assert!(out.contains("-- cut:"), "{out}");
        assert!(out.contains(result.elided_ids[0].as_str()), "{out}");
    }

    /// More ids than fit are counted, not silently dropped.
    #[test]
    fn withheld_ids_that_do_not_fit_are_counted() {
        let budget = Budget::new(100);
        let result = fit(rows(200, 300), budget);
        let out = render(&result, budget);
        assert!(out.len() <= budget.max_chars());
        assert!(out.contains("more)"), "{out}");
    }

    #[test]
    fn a_complete_reply_carries_no_note() {
        let budget = Budget::new(1_000);
        let out = render(&fit(rows(3, 40), budget), budget);
        assert!(!out.contains("--"), "{out}");
        assert_eq!(out.lines().count(), 3);
    }
}
