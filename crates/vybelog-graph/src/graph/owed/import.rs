//! Importing a register file (docs/07 §8): a Markdown register of owed work,
//! one table or list per section, its rows numbered `OW-<n>` by hand.
//!
//! The importer knows the format and nothing of any project. Sections are
//! `## <n>. <title>` lines; a row is a table line whose first cell is
//! `OW-<n>`, under a header row that names its columns, or a list item
//! `- OW-<n>, ...`. A section's title sets the default state; the last status
//! phrase of a row's prose decides, where it has one, because such a file
//! appends. A row the rules cannot settle is reported by id, never guessed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use vybelog_core::id::NodeId;
use vybelog_core::nodes::{
    Agent, Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Question, Run,
};
use vybelog_core::{ClaimKind, EdgeType, NodeType, Register, RegisterId};

use super::OwedDraft;
use crate::error::{GraphError, Result};
use crate::project::project_name;
use crate::store::GraphStore;

/// One row of a register file.
#[derive(Debug, Clone)]
pub struct RegisterRow {
    /// `n` of `OW-<n>`.
    pub n: u32,
    /// The section's title, without its number.
    pub section: String,
    /// The cells by their header's name, lowercased; a list item has `what`.
    pub cells: BTreeMap<String, String>,
    /// A list item rather than a table row.
    pub bullet: bool,
}

/// A register file, read.
#[derive(Debug, Clone, Default)]
pub struct RegisterFile {
    /// The rows with an id, in file order.
    pub rows: Vec<RegisterRow>,
    /// List items in a section of rows that carry no id: the section and the
    /// item's first words. Not items; reported.
    pub without_id: Vec<String>,
}

/// Split a table line into cells on `|` outside backtick code spans.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut code = false;
    for ch in line.chars() {
        match ch {
            '`' => {
                code = !code;
                cur.push(ch);
            }
            '|' if !code => out.push(std::mem::take(&mut cur).trim().to_owned()),
            _ => cur.push(ch),
        }
    }
    out.push(cur.trim().to_owned());
    out
}

/// `n` when `cell` is exactly `OW-<n>`.
fn owed_number(cell: &str) -> Option<u32> {
    RegisterId::parse(cell.trim())
        .filter(|r| r.project.is_none() && r.register == Register::Owed)
        .map(|r| r.n)
}

/// Read a register file's sections and rows.
pub fn read_register(text: &str) -> RegisterFile {
    let mut out = RegisterFile::default();
    let mut section: Option<String> = None;
    let mut header: Option<Vec<String>> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            // `## 4. Title`: the title, without its number.
            let title = rest
                .split_once(". ")
                .filter(|(num, _)| num.chars().all(|c| c.is_ascii_digit()))
                .map_or(rest, |(_, t)| t);
            section = Some(title.trim().to_owned());
            header = None;
            continue;
        }
        let Some(sec) = &section else { continue };
        let trimmed = line.trim();
        if trimmed.starts_with('|') {
            let cs = cells(trimmed);
            if cs.first().is_some_and(|c| c.eq_ignore_ascii_case("id")) {
                header = Some(cs.iter().map(|c| c.to_lowercase()).collect());
                continue;
            }
            let (Some(n), Some(h)) = (cs.first().and_then(|c| owed_number(c)), &header) else {
                continue;
            };
            // A row with more cells than its header has pipes in its text: the
            // extra cells belong to the widest column, `what`.
            let cs = if cs.len() > h.len() && h.len() >= 2 {
                let extra = cs.len() - h.len();
                let what_at = h.iter().position(|c| c == "what").unwrap_or(1);
                let mut joined = cs[..what_at].to_vec();
                joined.push(cs[what_at..=what_at + extra].join(" | "));
                joined.extend_from_slice(&cs[what_at + extra + 1..]);
                joined
            } else {
                cs
            };
            let row_cells = h.iter().cloned().zip(cs).skip(1).collect();
            out.rows.push(RegisterRow {
                n,
                section: sec.clone(),
                cells: row_cells,
                bullet: false,
            });
        } else if let Some(item) = trimmed.strip_prefix("- ") {
            let first = item.split([',', ' ']).next().unwrap_or("");
            match owed_number(first) {
                Some(n) => {
                    let what = item[first.len()..]
                        .trim_start_matches([',', ' '])
                        .to_owned();
                    out.rows.push(RegisterRow {
                        n,
                        section: sec.clone(),
                        cells: BTreeMap::from([("what".to_owned(), what)]),
                        bullet: true,
                    });
                }
                None if heading(sec) == Heading::Closed => {
                    let words: String = item.chars().take(60).collect();
                    out.without_id.push(format!("{sec}: {words}"));
                }
                None => {}
            }
        }
    }
    out
}

/// What a section's title says of its rows (docs/07 §8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Heading {
    Closed,
    WaitingUser,
    WaitingLive,
    WaitingItem(Option<u32>),
    BuildWork(String),
    ByCell,
    Unknown,
}

fn heading(title: &str) -> Heading {
    let t = title.to_lowercase();
    if t.contains("closed") {
        Heading::Closed
    } else if t.contains("waiting on") {
        Heading::WaitingUser
    } else if t.contains("unverified") || t.contains("live answer") {
        Heading::WaitingLive
    } else if t.contains("in production at") {
        let id = title.split(['(', ')', ' ', ',']).find_map(owed_number);
        Heading::WaitingItem(id)
    } else if let Some(at) = t.find("build work for ") {
        Heading::BuildWork(title[at + "build work for ".len()..].trim().to_owned())
    } else if t.contains("track") {
        Heading::ByCell
    } else {
        Heading::Unknown
    }
}

/// A row's state, as the register had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imported {
    /// Open, its placement its trigger.
    Open,
    /// Put on a track or run that recorded no outcome.
    Returned {
        /// The track or run.
        track: String,
    },
    /// Taken, by what the row says.
    Taken {
        /// The clause naming who took it.
        by: String,
    },
    /// Waiting on the user.
    WaitingUser,
    /// Waiting on other items.
    WaitingOn(Vec<u32>),
    /// Done.
    Done {
        /// The clause that says so.
        clause: String,
    },
    /// Closed without a build.
    Closed {
        /// Why.
        reason: String,
    },
    /// The rules could not settle it.
    Unclassified {
        /// The phrase that stopped them.
        phrase: String,
    },
}

impl Imported {
    /// The state's word, as reports count it.
    pub fn word(&self) -> &'static str {
        match self {
            Imported::Open => "open",
            Imported::Returned { .. } => "returned",
            Imported::Taken { .. } => "taken",
            Imported::WaitingUser | Imported::WaitingOn(_) => "waiting",
            Imported::Done { .. } => "done",
            Imported::Closed { .. } => "closed",
            Imported::Unclassified { .. } => "unclassified",
        }
    }
}

/// A row read and classified.
#[derive(Debug, Clone)]
pub struct Classified {
    /// `n` of `OW-<n>`.
    pub n: u32,
    /// The state the rules found.
    pub state: Imported,
    /// What is owed: the `What` cell.
    pub text: String,
    /// The prose its state was read from: the `Track` cell, or the rest of
    /// the row in a section without one.
    pub status: String,
    /// The trigger: where it was put, when that is not a track.
    pub trigger: Option<String>,
    /// Node ids its `Source` cell cites.
    pub sources: Vec<String>,
    /// The areas a `Repos` cell names.
    pub areas: Vec<String>,
}

/// The status phrases, each with the state it means (docs/07 §8.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Said {
    Done,
    Open,
    Taken,
    Closed,
    Partial,
    Built,
}

/// The last status phrase in `cell`: where it starts, what it says, and the
/// phrase itself.
fn last_said(cell: &str) -> Option<(usize, Said, String)> {
    let mut best: Option<(usize, Said, String)> = None;
    let mut note = |at: usize, said: Said, phrase: &str| {
        if best.as_ref().is_none_or(|(b, _, _)| at >= *b) {
            best = Some((at, said, phrase.to_owned()));
        }
    };
    // Bold phrases.
    let mut rest = cell;
    let mut offset = 0;
    while let Some(start) = rest.find("**") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("**") else { break };
        let phrase = &after[..end];
        let at = offset + start;
        let lower = phrase.to_lowercase();
        let said = if lower.starts_with("done for ") {
            Some(Said::Partial)
        } else if lower == "done"
            || lower.starts_with("done:")
            || lower.starts_with("done at")
            || lower.starts_with("done,")
            || lower.starts_with("done ")
            || lower == "met"
            || lower.ends_with("check met")
        {
            Some(Said::Done)
        } else if matches!(
            lower.as_str(),
            "stays open"
                | "stay open"
                | "open"
                | "still owed under this row"
                | "narrowed"
                | "trigger now"
                | "its trigger fired"
        ) {
            Some(Said::Open)
        } else if lower == "taken" {
            Some(Said::Taken)
        } else if matches!(
            lower.as_str(),
            "dropped" | "kept" | "closed" | "closed as moot" | "set aside as met"
        ) {
            Some(Said::Closed)
        } else if lower == "built" {
            Some(Said::Built)
        } else {
            None
        };
        if let Some(s) = said {
            note(at, s, &format!("**{phrase}**"));
        }
        offset = at + 2 + end + 2;
        rest = &cell[offset..];
    }
    // Plain phrases.
    let words =
        |pattern: &str| -> Vec<usize> { cell.match_indices(pattern).map(|(i, _)| i).collect() };
    for verb in ["in", "at", "on", "by", "with"] {
        for at in words(&format!("Done {verb} ")) {
            // Only where a clause starts: at the start, or after `;`, `.` or `:`.
            let before = cell[..at].trim_end();
            if before.is_empty() || before.ends_with([';', '.', ':']) {
                note(at, Said::Done, &format!("Done {verb}"));
            }
        }
    }
    for p in ["the rest done in ", "both halves done in "] {
        for at in words(p) {
            note(at, Said::Done, p.trim());
        }
    }
    for p in [
        "Half done in ",
        "half done in ",
        "parts done in ",
        "part done in ",
    ] {
        for at in words(p) {
            note(at, Said::Partial, p.trim());
        }
    }
    for at in words("Taken by ") {
        note(at, Said::Taken, "Taken by");
    }
    for at in words("Not scheduled") {
        note(at, Said::Open, "Not scheduled");
    }
    best
}

/// Whether `cell` begins with a track's or a lane's name: a word with a
/// hyphen and a digit (`W6-3`, `R-20`), or `track X`, `lane X`.
fn track_led(cell: &str) -> Option<String> {
    let first: String = cell
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '-')
        .collect();
    // An item's own id is not a track: the cell names an item it goes with.
    if RegisterId::parse(&first).is_some() {
        return None;
    }
    let mut chars = first.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && first.contains('-')
        && first.chars().any(|c| c.is_ascii_digit());
    if ok {
        return Some(first);
    }
    for lead in ["track ", "Track ", "lane ", "Lane "] {
        if let Some(rest) = cell.strip_prefix(lead) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '-')
                .collect();
            if !name.is_empty() {
                return Some(format!("{}{name}", lead.to_lowercase()));
            }
        }
    }
    None
}

/// Node ids cited in `text`.
fn node_ids(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if word.len() == 16 && NodeId::parse(word).is_ok() && !out.iter().any(|o| o == word) {
            out.push(word.to_owned());
        }
    }
    out
}

/// The text up to the first top-level `;`, trimmed.
fn first_clause(cell: &str) -> &str {
    cell.split(';').next().unwrap_or(cell).trim()
}

/// Classify a row: its section's default, then its last status phrase.
pub fn classify(row: &RegisterRow) -> Classified {
    let cell = |k: &str| row.cells.get(k).map(String::as_str).unwrap_or("");
    let head = heading(&row.section);
    let text = cell("what").trim().to_owned();
    let (areas, repos_status) = match row.cells.get("repos") {
        Some(r) => {
            let (names, status) = r.split_once(';').unwrap_or((r.as_str(), ""));
            let names = names
                .split(',')
                .filter_map(|n| {
                    let n = n.split('(').next().unwrap_or("").trim();
                    n.split_whitespace().next().map(str::to_owned)
                })
                .collect();
            (names, Some(status.trim().to_owned()))
        }
        None => (Vec::new(), None),
    };
    let status = match (&head, &repos_status) {
        (Heading::WaitingUser | Heading::WaitingItem(_), _) => {
            [cell("what"), cell("unblocks"), cell("source")]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" | ")
        }
        (_, Some(s)) => s.clone(),
        _ => cell("track").to_owned(),
    };
    let plain = status.replace('`', "");
    let said = last_said(&plain);
    let tail = |at: usize| plain[at..].replace("**", "").trim().to_owned();
    let state = if head == Heading::Closed {
        Imported::Closed {
            reason: if row.bullet {
                text.clone()
            } else {
                status.clone()
            },
        }
    } else {
        match &said {
            Some((at, Said::Done, _)) => Imported::Done { clause: tail(*at) },
            Some((at, Said::Closed, _)) => Imported::Closed { reason: tail(*at) },
            Some((at, Said::Taken, _)) => Imported::Taken { by: tail(*at) },
            Some((_, Said::Open, _)) => Imported::Open,
            Some((_, Said::Partial | Said::Built, phrase)) => Imported::Unclassified {
                phrase: phrase.clone(),
            },
            None => match &head {
                Heading::WaitingUser => Imported::WaitingUser,
                Heading::WaitingLive => {
                    let ids: Vec<u32> = cell("needs")
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                        .filter_map(owed_number)
                        .collect();
                    if ids.is_empty() {
                        Imported::WaitingUser
                    } else {
                        Imported::WaitingOn(ids)
                    }
                }
                Heading::WaitingItem(Some(id)) => Imported::WaitingOn(vec![*id]),
                Heading::WaitingItem(None) => Imported::Unclassified {
                    phrase: "a production section that names no item".into(),
                },
                Heading::BuildWork(run) => Imported::Returned { track: run.clone() },
                Heading::ByCell => match track_led(&plain) {
                    Some(t) => Imported::Returned { track: t },
                    None => Imported::Open,
                },
                Heading::Unknown => Imported::Unclassified {
                    phrase: format!("a section the rules do not know: {}", row.section),
                },
                Heading::Closed => unreachable!("handled above"),
            },
        }
    };
    let placement = first_clause(cell("track"));
    let trigger = match &state {
        Imported::Open | Imported::Unclassified { .. }
            if !placement.is_empty() && track_led(placement).is_none() =>
        {
            Some(placement.to_owned())
        }
        _ => None,
    };
    Classified {
        n: row.n,
        state,
        text,
        status,
        trigger,
        sources: node_ids(cell("source")),
        areas,
    }
}

/// How an import runs.
#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// The project the items are numbered in.
    pub project: String,
    /// The file's name, kept on each item.
    pub file_name: String,
    /// Area names to find as words in each row (`--areas`, `--areas-from`).
    pub areas: Vec<String>,
    /// Import unclassified rows as open, flagged, instead of refusing.
    pub unclassified_open: bool,
    /// Report only; write nothing.
    pub dry_run: bool,
}

/// What an import did, or would do.
#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    /// Rows per state word.
    pub counts: BTreeMap<String, usize>,
    /// Unclassified rows, with the phrase that stopped the rules.
    pub unclassified: Vec<(u32, String)>,
    /// List items with no id.
    pub without_id: Vec<String>,
    /// Ids that appear twice in the file.
    pub repeated: Vec<u32>,
    /// Cited sources found in the graph.
    pub sources_found: usize,
    /// Cited sources not in the graph.
    pub sources_missing: Vec<String>,
    /// Rows with at least one area.
    pub with_areas: usize,
    /// Items numbered by this run.
    pub written: usize,
    /// Items already imported, as they are.
    pub unchanged: usize,
    /// Ids already taken by another item: not written.
    pub differs: Vec<u32>,
    /// Why nothing was written, when the run refused.
    pub refused: Option<String>,
    /// Rows in all.
    pub rows: usize,
}

impl ImportReport {
    /// Rows in state `word`.
    pub fn count(&self, word: &str) -> usize {
        self.counts.get(word).copied().unwrap_or(0)
    }

    /// The report as the CLI prints it.
    pub fn text(&self) -> String {
        let mut out = format!("{} rows with an id\n", self.rows);
        for (word, n) in &self.counts {
            out.push_str(&format!("  {word}: {n}\n"));
        }
        if !self.unclassified.is_empty() {
            out.push_str(&format!("unclassified ({}):\n", self.unclassified.len()));
            for (n, phrase) in &self.unclassified {
                out.push_str(&format!("  OW-{n}: {phrase}\n"));
            }
        }
        if !self.without_id.is_empty() {
            out.push_str(&format!(
                "rows with no id, not imported ({}):\n",
                self.without_id.len()
            ));
            for w in &self.without_id {
                out.push_str(&format!("  {w}\n"));
            }
        }
        if !self.repeated.is_empty() {
            out.push_str(&format!("ids repeated in the file: {:?}\n", self.repeated));
        }
        out.push_str(&format!(
            "sources: {} found in the graph, {} not\n",
            self.sources_found,
            self.sources_missing.len()
        ));
        out.push_str(&format!(
            "rows with an area: {} of {}\n",
            self.with_areas, self.rows
        ));
        if let Some(r) = &self.refused {
            out.push_str(&format!("REFUSED, nothing written: {r}\n"));
        } else {
            out.push_str(&format!(
                "written: {}; already imported as they are: {}\n",
                self.written, self.unchanged
            ));
        }
        if !self.differs.is_empty() {
            out.push_str(&format!(
                "ids already naming another item, not written ({}): {}\n",
                self.differs.len(),
                self.differs
                    .iter()
                    .map(|n| format!("OW-{n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        out
    }
}

/// Whether `name` occurs in `text` as a whole word.
fn names(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    text.match_indices(name).any(|(at, _)| {
        text[..at].chars().next_back().is_none_or(|c| !part(c))
            && text[at + name.len()..]
                .chars()
                .next()
                .is_none_or(|c| !part(c))
    })
}

/// The repositories directly inside `dir`: the post-commit hook's rule for
/// what a project's directory holds.
pub fn areas_in(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.path().join(".git").exists()
            && let Some(name) = entry.file_name().to_str()
        {
            out.push(name.to_owned());
        }
    }
    out.sort();
    Ok(out)
}

impl GraphStore {
    /// Import a register file (docs/07 §8.4): each row an item with the
    /// file's own number, its state written as the edges that derive it.
    ///
    /// The dry run writes nothing. The real run refuses while any row is
    /// unclassified unless told to import those as open. A row whose number
    /// already names the same item is left as it is; one whose number names
    /// another is reported and not written. Every write is content-addressed,
    /// so importing the same file again writes nothing.
    pub async fn owed_import(&self, text: &str, opts: &ImportOptions) -> Result<ImportReport> {
        project_name(&opts.project)?;
        let file = read_register(text);
        let mut report = ImportReport {
            without_id: file.without_id.clone(),
            rows: file.rows.len(),
            ..ImportReport::default()
        };
        let mut seen = BTreeSet::new();
        for r in &file.rows {
            if !seen.insert(r.n) {
                report.repeated.push(r.n);
            }
        }
        let rows: Vec<Classified> = file.rows.iter().map(classify).collect();
        let mut drafts = Vec::with_capacity(rows.len());
        for c in &rows {
            *report.counts.entry(c.state.word().to_owned()).or_default() += 1;
            if let Imported::Unclassified { phrase } = &c.state {
                report.unclassified.push((c.n, phrase.clone()));
            }
            let row = file.rows.iter().find(|r| r.n == c.n).expect("the row");
            let all: String = row.cells.values().cloned().collect::<Vec<_>>().join(" ");
            let mut areas = c.areas.clone();
            for a in &opts.areas {
                if names(&all, a) && !areas.contains(a) {
                    areas.push(a.clone());
                }
            }
            if !areas.is_empty() {
                report.with_areas += 1;
            }
            drafts.push((c, areas));
        }
        // The sources each row cites, found or not.
        let cited: BTreeSet<&String> = rows.iter().flat_map(|c| &c.sources).collect();
        let mut present = HashMap::new();
        for id in &cited {
            let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM `node` WHERE id = ?")
                .bind(id.as_str())
                .fetch_one(self.pool())
                .await?;
            present.insert((*id).clone(), n > 0);
        }
        report.sources_found = present.values().filter(|p| **p).count();
        report.sources_missing = present
            .iter()
            .filter(|(_, p)| !**p)
            .map(|(id, _)| id.clone())
            .collect();
        report.sources_missing.sort();

        if opts.dry_run {
            return Ok(report);
        }
        if !report.unclassified.is_empty() && !opts.unclassified_open {
            report.refused = Some(format!(
                "{} rows are unclassified; settle them in the file, or pass --unclassified open to \
                 import them as open, flagged register-state: unclassified",
                report.unclassified.len()
            ));
            return Ok(report);
        }
        if !report.repeated.is_empty() {
            report.refused = Some("ids repeat in the file; an id names one item".into());
            return Ok(report);
        }

        // Which rows still need writing: their number is not yet theirs.
        let mut to_write = Vec::new();
        for (c, areas) in &drafts {
            let draft = item_draft(c, areas, &opts.file_name);
            let claim = claim_of(&draft, self.put_config(&draft.config()).await?);
            match self.owed_by_number(&opts.project, c.n).await? {
                Some(id) if id == claim.id() => report.unchanged += 1,
                Some(_) => report.differs.push(c.n),
                None => to_write.push((*c, claim)),
            }
        }
        if !to_write.is_empty() {
            let run = self.import_run(&opts.project).await?;
            for (c, claim) in &to_write {
                self.import_row(&opts.project, c, claim, &run).await?;
                report.written += 1;
            }
        }
        // Edges between items and to sources; each an idempotent write, so a
        // second run writes none.
        for (c, _) in &drafts {
            let Some(item) = self.owed_by_number(&opts.project, c.n).await? else {
                continue;
            };
            if let Imported::WaitingOn(ids) = &c.state {
                for n in ids {
                    if let Some(on) = self.owed_by_number(&opts.project, *n).await? {
                        self.link(EdgeType::WaitsOn, &item, &on, None).await?;
                    }
                }
            }
            for s in &c.sources {
                if present.get(s).copied().unwrap_or(false) {
                    let to = NodeId::parse(s)?;
                    if to != item {
                        match self.link(EdgeType::DerivedFrom, &item, &to, None).await {
                            Ok(_) | Err(GraphError::Vocab(_)) => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        }
        Ok(report)
    }

    /// The run an import writes as: agent `vybelog-import`, in the project.
    async fn import_run(&self, project: &str) -> Result<NodeId> {
        let agent = self
            .put_agent(&Agent {
                name: "vybelog-import".into(),
                capabilities: vec!["role:register-importer".into()],
            })
            .await?;
        let run = self
            .put_run(&Run {
                started: chrono::Utc::now().to_rfc3339(),
                ended: None,
                image: concat!("vybelog owed import ", env!("CARGO_PKG_VERSION")).into(),
                host: std::fs::read_to_string("/proc/sys/kernel/hostname")
                    .map(|h| h.trim().to_owned())
                    .unwrap_or_else(|_| "unknown-host".into()),
                project: Some(project.to_owned()),
                track: None,
                mark: None,
            })
            .await?;
        self.link(EdgeType::RanAs, &run, &agent, None).await?;
        Ok(run)
    }

    /// One row, in one transaction: the item and its number, and what its
    /// state needs: a discharge, a closing, or a question it waits on.
    async fn import_row(
        &self,
        project: &str,
        c: &Classified,
        claim: &Claim,
        run: &NodeId,
    ) -> Result<()> {
        let mut tx = self.pool().begin().await?;
        let id = Self::put_claim_in(&mut tx, claim).await?;
        sqlx::query(
            "INSERT INTO `register_id` (project, prefix, n, node_id, ntype) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(project)
        .bind(Register::Owed.prefix())
        .bind(c.n)
        .bind(id.as_str())
        .bind(NodeType::Claim.as_str())
        .execute(&mut *tx)
        .await?;
        let mut written = vec![id.clone()];
        let label = RegisterId::new(Register::Owed, c.n);
        match &c.state {
            Imported::Done { clause } => {
                let cfg = Self::put_config_in(
                    &mut tx,
                    &Config {
                        name: crate::owed::DONE_CONFIG.into(),
                        values: Vec::new(),
                    },
                )
                .await?;
                let done = Self::put_claim_in(
                    &mut tx,
                    &Claim {
                        text: format!("{label} done, as the register had it: {}", clause.trim()),
                        kind: ClaimKind::Finding,
                        status: ClaimStatus::Active,
                        config_id: cfg,
                        confidence: Confidence::default(),
                    },
                )
                .await?;
                Self::link_in(
                    &mut tx,
                    EdgeType::Supersedes,
                    &done,
                    &id,
                    Some("done, as the register had it"),
                )
                .await?;
                written.push(done);
            }
            Imported::Closed { reason } => {
                let reason = reason.trim();
                let d = Self::put_decision_in(
                    &mut tx,
                    &Decision {
                        text: format!("{label} closed without a build, as the register had it"),
                        rationale: if reason.is_empty() {
                            "as the register had it".into()
                        } else {
                            reason.to_owned()
                        },
                        status: DecisionStatus::Accepted,
                    },
                )
                .await?;
                Self::link_in(
                    &mut tx,
                    EdgeType::Retracts,
                    &d,
                    &id,
                    Some("closed, as the register had it"),
                )
                .await?;
                written.push(d);
            }
            Imported::WaitingUser => {
                let q = Self::put_question_in(
                    &mut tx,
                    &Question {
                        text: format!("{label}, waiting on the user: {}", c.status.trim()),
                    },
                )
                .await?;
                Self::link_in(&mut tx, EdgeType::WaitsOn, &id, &q, None).await?;
                written.push(q);
            }
            _ => {}
        }
        for node in &written {
            Self::link_in(&mut tx, EdgeType::ProducedBy, node, run, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// The item a row is: its `What`, then the prose its state was read from; its
/// areas and trigger; and what the file said of it, kept as provenance.
fn item_draft(c: &Classified, areas: &[String], file: &str) -> OwedDraft {
    let text = if c.status.trim().is_empty() || c.status.trim() == c.text {
        c.text.clone()
    } else {
        format!("{}\n\nAs the register had it: {}", c.text, c.status.trim())
    };
    let mut extra = vec![
        ("register".to_owned(), file.to_owned()),
        ("register-state".to_owned(), c.state.word().to_owned()),
    ];
    match &c.state {
        Imported::Returned { track } => extra.push(("register-track".into(), track.clone())),
        Imported::Taken { by } => extra.push(("register-track".into(), cut(by, 200))),
        _ => {}
    }
    OwedDraft {
        text,
        areas: areas.to_vec(),
        trigger: c.trigger.clone(),
        extra,
    }
}

/// The claim a draft is, under `config_id`.
fn claim_of(draft: &OwedDraft, config_id: NodeId) -> Claim {
    Claim {
        text: draft.text.trim().to_owned(),
        kind: ClaimKind::Finding,
        status: ClaimStatus::Active,
        config_id,
        confidence: Confidence::default(),
    }
}

fn cut(text: &str, n: usize) -> String {
    if text.len() <= n {
        return text.to_owned();
    }
    let mut at = n;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    text[..at].to_owned()
}
