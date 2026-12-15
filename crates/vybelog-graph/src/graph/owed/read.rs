//! The owed register's reads (docs/07 §5.4, §7): a bounded list, the counts,
//! one item in full, and the lines `resume` and `believe` show.
//!
//! Outside the register's own reads an item is one line that names it and
//! says how to read it, `[OW-12 open] recall(query="node", node_id="OW-12")`,
//! with none of its text: the reader learns which items
//! bear on its work, and reads the ones it needs.

use std::collections::BTreeSet;

use vybelog_core::id::NodeId;
use vybelog_core::track::TrackName;
use vybelog_core::{Register, RegisterId};

use super::{OwedItem, OwedState};
use crate::budget::{Bounded, Budget};
use crate::error::Result;
use crate::graph::pushes::PushState;
use crate::graph::tracks::sections;
use crate::queries::Scope;
use crate::store::GraphStore;

/// The longest list line.
const LINE: usize = 160;

/// A section of the export: its title, and the states it holds.
type Group = (&'static str, fn(&OwedState) -> bool);

/// A state a read asks for, by the word that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Open, returned included.
    Open,
    /// Waiting on a question or an item.
    Waiting,
    /// On a track.
    Taken,
    /// Returned by a track.
    Returned,
    /// Done.
    Done,
    /// Done in a commit not yet on its upstream (git is read).
    Unpushed,
    /// Closed without a build.
    Closed,
    /// Replaced.
    Replaced,
    /// Imported open because the importer's rules could not settle it.
    Unclassified,
    /// Every item.
    All,
}

impl Want {
    /// The word that names it in `recall(query="owed")`'s `subject`.
    fn from_word(word: &str) -> Option<Self> {
        Some(match word {
            "open" => Want::Open,
            "waiting" => Want::Waiting,
            "taken" => Want::Taken,
            "returned" => Want::Returned,
            "done" => Want::Done,
            "unpushed" => Want::Unpushed,
            "closed" => Want::Closed,
            "replaced" => Want::Replaced,
            "unclassified" => Want::Unclassified,
            "all" => Want::All,
            _ => return None,
        })
    }

    fn wants(self, item: &OwedItem) -> bool {
        let s = &item.state;
        match self {
            Want::Open => s.is_open(),
            Want::Waiting => matches!(s, OwedState::Waiting { .. }),
            Want::Taken => matches!(s, OwedState::OnTrack { .. }),
            Want::Returned => matches!(s, OwedState::Returned { .. }),
            Want::Done => matches!(s, OwedState::Done { .. }),
            Want::Unpushed => matches!(
                s,
                OwedState::Done {
                    pushed: Some(PushState::Pending | PushState::Moved { .. }),
                    ..
                }
            ),
            Want::Closed => matches!(s, OwedState::Closed { .. }),
            Want::Replaced => matches!(s, OwedState::Replaced { .. }),
            Want::Unclassified => item.imported.as_deref() == Some("unclassified"),
            Want::All => true,
        }
    }
}

/// What a read of the register asks for: from `recall(query="owed")`'s
/// `subject`, or the CLI's arguments.
#[derive(Debug, Clone, Default)]
pub struct OwedQuery {
    /// The states wanted; none means every item not yet discharged.
    pub states: Vec<Want>,
    /// Words that must all appear in the item's text, areas or trigger.
    pub words: Vec<String>,
    /// The counts, instead of a list.
    pub counts: bool,
}

impl OwedQuery {
    /// Read a `subject`: the state words and `counts` choose, every other word
    /// must appear in the item, case aside.
    pub fn parse(subject: Option<&str>) -> Self {
        let mut q = OwedQuery::default();
        for word in subject.unwrap_or("").split_whitespace() {
            let word = word.to_lowercase();
            if word == "counts" {
                q.counts = true;
            } else if let Some(want) = Want::from_word(&word) {
                q.states.push(want);
            } else {
                q.words.push(word);
            }
        }
        q
    }

    /// Whether `item` is one the read asks for.
    pub fn matches(&self, item: &OwedItem) -> bool {
        let state_ok = if self.states.is_empty() {
            !item.state.is_discharged()
        } else {
            self.states.iter().any(|w| w.wants(item))
        };
        if !state_ok {
            return false;
        }
        if self.words.is_empty() {
            return true;
        }
        let hay = format!(
            "{} {} {}",
            item.text,
            item.areas.join(" "),
            item.trigger.as_deref().unwrap_or("")
        )
        .to_lowercase();
        self.words.iter().all(|w| hay.contains(w.as_str()))
    }

    /// Whether git must be asked, because a state the read wants depends on it.
    fn needs_git(&self) -> bool {
        self.states
            .iter()
            .any(|w| matches!(w, Want::Done | Want::Unpushed | Want::All))
    }
}

/// How many items of a project are in each state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwedCounts {
    /// Open, returned included.
    pub open: usize,
    /// Of the open, those a track let go.
    pub returned: usize,
    /// Waiting.
    pub waiting: usize,
    /// On a track.
    pub on_track: usize,
    /// Done.
    pub done: usize,
    /// Closed without a build.
    pub closed: usize,
    /// Replaced.
    pub replaced: usize,
}

impl OwedCounts {
    /// Every item counted.
    pub fn total(&self) -> usize {
        self.open + self.waiting + self.on_track + self.done + self.closed + self.replaced
    }

    /// One line: `owed in project p: 591 open (73 returned), 28 waiting, ...`.
    pub fn line(&self, project: &str) -> String {
        let returned = if self.returned > 0 {
            format!(" ({} returned)", self.returned)
        } else {
            String::new()
        };
        format!(
            "owed in project {project}: {} open{returned}, {} waiting, {} on a track, {} done, \
             {} closed, {} replaced",
            self.open, self.waiting, self.on_track, self.done, self.closed, self.replaced
        )
    }
}

/// The state as a list line's brackets say it.
pub fn detail(state: &OwedState) -> String {
    match state {
        OwedState::Open => "open".into(),
        OwedState::Returned { track } => format!("open, returned by {track}"),
        OwedState::OnTrack { tracks } => format!("on track {}", tracks.join(", ")),
        OwedState::Waiting { on } => format!("waiting on {}", on.join(", ")),
        OwedState::Done { pushed, .. } => match pushed {
            Some(PushState::Pushed) => "done, pushed".into(),
            Some(PushState::Pending) => "done, not pushed".into(),
            Some(PushState::Moved { .. }) => "done, not pushed (its branch moved on)".into(),
            Some(PushState::Unknown(_)) => "done, pushed unknown".into(),
            None => "done".into(),
        },
        OwedState::Closed { .. } => "closed".into(),
        OwedState::Replaced { by, .. } => format!(
            "replaced by {}",
            by.iter()
                .map(|n| RegisterId::new(Register::Owed, *n).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `OW-12 [open] the item's first words... (areas a, b; trigger ...)`, at most
/// [`LINE`] characters.
pub fn list_line(item: &OwedItem) -> String {
    let mut scope = Vec::new();
    if !item.areas.is_empty() {
        scope.push(format!("areas {}", item.areas.join(", ")));
    }
    if let Some(t) = &item.trigger {
        scope.push(format!("trigger: {t}"));
    }
    let scope = if scope.is_empty() {
        String::new()
    } else {
        format!(" ({})", scope.join("; "))
    };
    let head = format!("{} [{}] ", item.label(), detail(&item.state));
    let text: String = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let room = LINE.saturating_sub(head.len() + scope.len());
    format!("{head}{}{scope}", cut(&text, room.max(20)))
}

/// `[OW-12 open] recall(query="node", node_id="OW-12")`: an item named, with
/// how to read it, and none of its text.
pub fn id_line(label: &str, what: &str) -> String {
    format!("[{label} {what}] recall(query=\"node\", node_id=\"{label}\")")
}

/// `text` cut to at most `n` bytes at a character boundary, with `...`.
fn cut(text: &str, n: usize) -> String {
    if text.len() <= n {
        return text.to_string();
    }
    let mut at = n.saturating_sub(3);
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    format!("{}...", &text[..at])
}

/// Whether `name` occurs in `text` as a whole word: not inside a longer name
/// of letters, digits, `-`, `_` or `.`.
fn names(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    let (text, name) = (text.to_lowercase(), name.to_lowercase());
    text.match_indices(&name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        // A `.` that ends a sentence is not part of a name.
        let after_ok = match after {
            None => true,
            Some('.') => text[at + name.len() + 1..]
                .chars()
                .next()
                .is_none_or(|c| !part(c)),
            Some(c) => !part(c),
        };
        before.is_none_or(|c| !part(c)) && after_ok
    })
}

impl GraphStore {
    /// How many of `project`'s items are in each state. Git is not read.
    pub async fn owed_counts(&self, project: &str) -> Result<OwedCounts> {
        let mut c = OwedCounts::default();
        for item in self.owed_items(project, false).await? {
            match item.state {
                OwedState::Open => c.open += 1,
                OwedState::Returned { .. } => {
                    c.open += 1;
                    c.returned += 1;
                }
                OwedState::Waiting { .. } => c.waiting += 1,
                OwedState::OnTrack { .. } => c.on_track += 1,
                OwedState::Done { .. } => c.done += 1,
                OwedState::Closed { .. } => c.closed += 1,
                OwedState::Replaced { .. } => c.replaced += 1,
            }
        }
        Ok(c)
    }

    /// The areas a track works in: the `areas:` line of its brief's `## scope`
    /// section when there is one; otherwise every area of `known` its brief
    /// names as a word. Empty for a track with no standing brief.
    pub async fn track_areas(
        &self,
        project: &str,
        track: &TrackName,
        known: &BTreeSet<String>,
    ) -> Result<Vec<String>> {
        let Some(notes) = self
            .track_notes(&Scope::project(project.to_owned()), track)
            .await?
        else {
            return Ok(Vec::new());
        };
        let Some(brief) = notes.brief else {
            return Ok(Vec::new());
        };
        for s in sections(&brief.text) {
            if s.name.as_deref() != Some("scope") {
                continue;
            }
            for line in s.body.lines() {
                let line = line.trim().trim_start_matches(['-', '*']).trim();
                if let Some(rest) = line
                    .strip_prefix("areas:")
                    .or_else(|| line.strip_prefix("Areas:"))
                {
                    return Ok(rest
                        .split(',')
                        .map(|a| a.trim().to_owned())
                        .filter(|a| !a.is_empty())
                        .collect());
                }
            }
        }
        Ok(known
            .iter()
            .filter(|a| names(&brief.text, a))
            .cloned()
            .collect())
    }

    /// The items a read of `track` shows, each with why: taken by the track,
    /// recorded by it, or open in one of its areas.
    async fn for_track(
        &self,
        project: &str,
        track: &TrackName,
        items: Vec<OwedItem>,
    ) -> Result<Vec<(OwedItem, String)>> {
        let known: BTreeSet<String> = items.iter().flat_map(|i| i.areas.clone()).collect();
        let areas = self.track_areas(project, track, &known).await?;
        let t = track.as_str();
        Ok(items
            .into_iter()
            .filter_map(|i| {
                let why = if i.tracks.iter().any(|x| x == t) {
                    "taken by this track".to_owned()
                } else if i.left_by.as_deref() == Some(t) {
                    "left by this track".to_owned()
                } else if i.state.is_open() || matches!(i.state, OwedState::Waiting { .. }) {
                    let area = i
                        .areas
                        .iter()
                        .find(|a| areas.iter().any(|b| b.eq_ignore_ascii_case(a)));
                    let trig = i
                        .trigger
                        .as_deref()
                        .and_then(|tr| areas.iter().find(|b| names(tr, b)));
                    format!("area {}", area.or(trig)?)
                } else {
                    return None;
                };
                Some((i, why))
            })
            .collect())
    }

    /// The register's list read (`recall(query="owed")`, `vybelog owed
    /// list`): one line per item, newest first, within `budget`, the rest
    /// counted and named. With `track`, the items that track takes, recorded,
    /// or could reach by its areas.
    pub async fn owed_list_text(
        &self,
        project: &str,
        q: &OwedQuery,
        track: Option<&TrackName>,
        budget: Budget,
    ) -> Result<String> {
        let items = self.owed_items(project, q.needs_git()).await?;
        if q.counts {
            let mut c = OwedCounts::default();
            let all = OwedQuery {
                states: vec![Want::All],
                ..q.clone()
            };
            for i in items.iter().filter(|i| all.matches(i)) {
                match &i.state {
                    OwedState::Open => c.open += 1,
                    OwedState::Returned { .. } => {
                        c.open += 1;
                        c.returned += 1;
                    }
                    OwedState::Waiting { .. } => c.waiting += 1,
                    OwedState::OnTrack { .. } => c.on_track += 1,
                    OwedState::Done { .. } => c.done += 1,
                    OwedState::Closed { .. } => c.closed += 1,
                    OwedState::Replaced { .. } => c.replaced += 1,
                }
            }
            return Ok(format!("{}\n", c.line(project)));
        }
        let total = items.len();
        let mut rows: Vec<(OwedItem, Option<String>)> = match track {
            Some(t) => self
                .for_track(project, t, items)
                .await?
                .into_iter()
                .map(|(i, why)| (i, Some(why)))
                .collect(),
            None => items.into_iter().map(|i| (i, None)).collect(),
        };
        rows.retain(|(i, _)| q.matches(i));
        rows.sort_by_key(|r| std::cmp::Reverse(r.0.n));
        let matched = rows.len();
        let line = |(i, why): &(OwedItem, Option<String>)| match why {
            Some(w) => cut(&format!("{} ({w})", list_line(i)), LINE + 30),
            None => list_line(i),
        };
        let head = match track {
            Some(t) => {
                format!("owed in project {project} for track {t}: {matched} of {total} items\n")
            }
            None => format!("owed in project {project}: {matched} of {total} items match\n"),
        };
        if rows.is_empty() {
            return Ok(format!(
                "{head}none: `all` lists every state, `counts` counts them\n"
            ));
        }
        let limit = budget.row_limit(LINE) as usize;
        let cap = budget.max_chars().saturating_sub(head.len());
        let fitted = Bounded::fit_chars(
            rows,
            cap,
            budget.note_reserve(),
            limit,
            |r| line(r).len() + 1,
            |r| r.0.label(),
        );
        let mut out = head;
        for r in &fitted.items {
            out.push_str(&line(r));
            out.push('\n');
        }
        if let Some(note) = fitted.note() {
            // The note and the ids share the reserve the rows left for them.
            const READ_ONE: &str = "; recall(query=\"node\", node_id=...) reads one\n";
            let room = budget
                .note_reserve()
                .saturating_sub(note.len() + 1 + READ_ONE.len())
                .max(40);
            out.push_str(&format!("{note}\n"));
            if let Some(ids) = fitted.withheld_line(room) {
                out.push_str(&format!("{ids}{READ_ONE}"));
            }
        }
        Ok(out)
    }

    /// One item in full (`vybelog owed show`, and the head of a `node` read of
    /// an owed item): its id, state, scope and text.
    pub async fn owed_show_text(&self, project: &str, n: u32) -> Result<Option<String>> {
        let Some(item) = self.owed_item(project, n, true).await? else {
            return Ok(None);
        };
        let mut out = format!(
            "{} {} in project {project} [{}]\n",
            item.label(),
            item.id,
            detail(&item.state)
        );
        if !item.areas.is_empty() {
            out.push_str(&format!("  areas: {}\n", item.areas.join(", ")));
        }
        if let Some(t) = &item.trigger {
            out.push_str(&format!("  trigger: {t}\n"));
        }
        if let Some(t) = &item.left_by {
            out.push_str(&format!("  left by track {t}\n"));
        }
        if !item.tracks.is_empty() {
            out.push_str(&format!("  taken by track {}\n", item.tracks.join(", ")));
        }
        match &item.state {
            OwedState::Done { by, commit, pushed } => {
                out.push_str(&format!("  done by {by}"));
                if let Some(c) = commit {
                    out.push_str(&format!(" in {} {} ({})", c.repo, c.commit, c.branch));
                }
                if let Some(PushState::Unknown(why)) = pushed {
                    out.push_str(&format!("; pushed unknown: {why}"));
                }
                out.push('\n');
            }
            OwedState::Closed { by, reason } => out.push_str(&format!(
                "  closed by {by}: {}\n",
                reason.as_deref().unwrap_or("no reason given")
            )),
            OwedState::Replaced {
                reason: Some(r), ..
            } => {
                out.push_str(&format!("  why: {r}\n"));
            }
            _ => {}
        }
        if item.also > 0 {
            out.push_str(&format!(
                "  and {} other discharge{} stand; recall(query=\"history\") lists them\n",
                item.also,
                if item.also == 1 { "" } else { "s" }
            ));
        }
        // What cites it in prose: the other items whose text names it (a
        // register's rows cite each other so), at most ten named.
        let label = item.label();
        let rows: Vec<(u32, String)> = sqlx::query_as(
            "SELECT r.n, c.`text` FROM `register_id` r JOIN `claim` c ON c.id = r.node_id \
              WHERE r.project = ? AND r.prefix = ? AND r.n <> ? AND c.`text` LIKE ? ORDER BY r.n",
        )
        .bind(project)
        .bind(Register::Owed.prefix())
        .bind(n)
        .bind(format!("%{label}%"))
        .fetch_all(self.pool())
        .await?;
        let citing: Vec<String> = rows
            .into_iter()
            .filter(|(_, text)| {
                text.match_indices(&label).any(|(at, _)| {
                    !text[at + label.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_digit())
                })
            })
            .map(|(m, _)| RegisterId::new(Register::Owed, m).to_string())
            .collect();
        if !citing.is_empty() {
            let more = citing.len().saturating_sub(10);
            out.push_str(&format!(
                "  named in the text of: {}{}\n",
                citing[..citing.len().min(10)].join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            ));
        }
        out.push_str(&format!("\n{}\n", item.text));
        Ok(Some(out))
    }

    /// The `[OW-12 open] recall(...)` lines for `resume`'s owed part: every
    /// item the track takes, then the open items in its areas, newest first,
    /// within `max_chars`; and how many did not fit.
    pub async fn owed_resume_lines(
        &self,
        project: &str,
        track: &TrackName,
        max_chars: usize,
    ) -> Result<(String, usize)> {
        let items = self.owed_items(project, false).await?;
        let mut rows = self.for_track(project, track, items).await?;
        // Taken first, then the rest; newest first within each.
        rows.sort_by(|a, b| {
            let ta = a.1.starts_with("taken");
            let tb = b.1.starts_with("taken");
            tb.cmp(&ta).then_with(|| b.0.n.cmp(&a.0.n))
        });
        let mut out = String::new();
        let mut left = 0;
        for (item, why) in rows {
            let what = if why.starts_with("taken") {
                match &item.state {
                    OwedState::OnTrack { .. } => why,
                    other => format!("{why}, {}", detail(other)),
                }
            } else {
                format!("{}, {why}", detail(&item.state))
            };
            let line = format!("{}\n", id_line(&item.label(), &what));
            if out.len() + line.len() > max_chars {
                left += 1;
                continue;
            }
            out.push_str(&line);
        }
        Ok((out, left))
    }

    /// The items `believe` names: those of `scope` not yet
    /// discharged whose text, areas or trigger hold every word of `subject`,
    /// newest first, as `(label, state)`. Labels are qualified by project when
    /// the scope is every project.
    pub async fn owed_matching(
        &self,
        scope: &Scope,
        subject: &str,
    ) -> Result<Vec<(String, String)>> {
        let projects: Vec<String> = match scope.project_name() {
            Some(p) => vec![p.to_owned()],
            None => sqlx::query_as::<_, (String,)>(
                "SELECT DISTINCT project FROM `register_id` ORDER BY project",
            )
            .fetch_all(self.pool())
            .await?
            .into_iter()
            .map(|r| r.0)
            .collect(),
        };
        let q = OwedQuery {
            words: subject.split_whitespace().map(str::to_lowercase).collect(),
            ..OwedQuery::default()
        };
        let mut out = Vec::new();
        for p in &projects {
            let mut items: Vec<OwedItem> = self
                .owed_items(p, false)
                .await?
                .into_iter()
                .filter(|i| q.matches(i))
                .collect();
            items.sort_by_key(|i| std::cmp::Reverse(i.n));
            for i in items {
                let label = match scope.project_name() {
                    Some(_) => i.label(),
                    None => format!("{p}:{}", i.label()),
                };
                out.push((label, detail(&i.state)));
            }
        }
        Ok(out)
    }

    /// The projects and numbers `id` has in any project's owed register.
    pub async fn owed_names(&self, id: &NodeId) -> Result<Vec<(String, u32)>> {
        Ok(sqlx::query_as(
            "SELECT project, n FROM `register_id` WHERE node_id = ? AND prefix = ? ORDER BY project",
        )
        .bind(id.as_str())
        .bind(Register::Owed.prefix())
        .fetch_all(self.pool())
        .await?)
    }
}

impl GraphStore {
    /// The whole register as Markdown, grouped by derived state (docs/07 §9):
    /// a table per state, every item in full, ids in order. A file, not a
    /// read for a model, so it has no budget. With `git`, done items say
    /// whether their commit is pushed.
    pub async fn owed_export_markdown(&self, project: &str, git: bool) -> Result<String> {
        let items = self.owed_items(project, git).await?;
        // The nodes each item derives from: its sources.
        let mut sources: std::collections::HashMap<String, Vec<String>> = Default::default();
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT e.src_id, e.dst_id FROM `edge` e \
               LEFT JOIN `edge_void` v ON v.edge_id = e.id \
               JOIN `register_id` r ON r.node_id = e.src_id AND r.project = ? AND r.prefix = ? \
              WHERE e.etype = 'derived-from' AND v.edge_id IS NULL ORDER BY e.dst_id",
        )
        .bind(project)
        .bind(Register::Owed.prefix())
        .fetch_all(self.pool())
        .await?;
        for (src, dst) in rows {
            sources.entry(src).or_default().push(dst);
        }
        let groups: [Group; 7] = [
            ("On a track", |s| matches!(s, OwedState::OnTrack { .. })),
            ("Waiting", |s| matches!(s, OwedState::Waiting { .. })),
            ("Open", |s| matches!(s, OwedState::Open)),
            ("Returned", |s| matches!(s, OwedState::Returned { .. })),
            ("Done", |s| matches!(s, OwedState::Done { .. })),
            ("Closed without a build", |s| {
                matches!(s, OwedState::Closed { .. })
            }),
            ("Replaced", |s| matches!(s, OwedState::Replaced { .. })),
        ];
        let cell = |t: &str| {
            t.trim()
                .replace('|', "\\|")
                .replace("\r\n", "\n")
                .replace('\n', "<br>")
        };
        let mut out = format!(
            "# Owed register of project {project}\n\nGenerated by `vybelog owed export --markdown`; \
             the graph is the register, and this file a snapshot of it. {}.\n",
            self.owed_counts(project).await?.line(project)
        );
        for (title, wants) in groups {
            let mut group: Vec<&OwedItem> = items.iter().filter(|i| wants(&i.state)).collect();
            if group.is_empty() {
                continue;
            }
            group.sort_by_key(|i| i.n);
            out.push_str(&format!(
                "\n## {title}\n\n| Id | What | Areas | Trigger or wait | Source | State |\n|---|---|---|---|---|---|\n"
            ));
            for i in group {
                let wait = match &i.state {
                    OwedState::Waiting { on } => format!("waits on {}", on.join(", ")),
                    _ => i.trigger.clone().unwrap_or_default(),
                };
                let state = match &i.state {
                    OwedState::Done { by, commit, .. } => match commit {
                        Some(c) => {
                            format!("{} by {by} ({} {})", detail(&i.state), c.repo, c.commit)
                        }
                        None => format!("{} by {by}", detail(&i.state)),
                    },
                    OwedState::Closed { by, reason } => {
                        format!("closed by {by}: {}", reason.as_deref().unwrap_or(""))
                    }
                    other => detail(other),
                };
                out.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} |\n",
                    i.label(),
                    cell(&i.text),
                    cell(&i.areas.join(", ")),
                    cell(&wait),
                    cell(
                        &sources
                            .get(i.id.as_str())
                            .map(|s| s.join(", "))
                            .unwrap_or_default()
                    ),
                    cell(&state),
                ));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_as_a_whole_word() {
        assert!(names(
            "fix the parser in crate-x, and nothing else",
            "crate-x"
        ));
        assert!(names("crate-x.", "crate-x"));
        assert!(names("Crate-X's parser", "crate-x"));
        assert!(!names("crate-xy", "crate-x"));
        assert!(!names("my-crate-x", "crate-x"));
        assert!(!names("crate-x.rs", "crate-x"));
    }

    #[test]
    fn a_subject_chooses_states_and_words() {
        let q = OwedQuery::parse(Some("Done reconciliation counts"));
        assert_eq!(q.states, vec![Want::Done]);
        assert_eq!(q.words, vec!["reconciliation".to_owned()]);
        assert!(q.counts);
        assert!(OwedQuery::parse(None).states.is_empty());
    }

    #[test]
    fn an_id_line_names_the_item_and_how_to_read_it() {
        assert_eq!(
            id_line("OW-12", "open"),
            "[OW-12 open] recall(query=\"node\", node_id=\"OW-12\")"
        );
    }
}
