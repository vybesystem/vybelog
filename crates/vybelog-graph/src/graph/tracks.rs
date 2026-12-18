//! Tracks, briefs and handoffs (docs/06 §3).
//!
//! A track is not a node. It is the `track` column of the Runs that wrote its
//! notes (docs/06 §2.1), and everything about it is derived from the standing
//! notes under those Runs:
//!
//! * the **brief** is the newest standing decision marked `brief`;
//! * the **handoff** is the newest standing claim marked `handoff` (more than
//!   one is a fork, and the reads say so);
//! * a track is **open** unless the newest standing node marked `brief` or
//!   `close` is a `close`.
//!
//! "Standing" is the ordinary rule: nothing standing retracts or supersedes
//! the node, and a voided edge counts for nothing. The write side (which
//! writes the `supersedes` edges that keep one brief and one handoff standing)
//! is `vybelog-mcp`'s `mcp::track`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use sqlx::Row;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::RunMark;
use vybelog_core::track::TrackName;

use crate::budget::{Bounded, Budget};
use crate::error::Result;
use crate::machine::{Machine, Owner};
use crate::queries::Scope;
use crate::store::GraphStore;

/// Characters of a note one history line or overview carries.
pub const TITLE: usize = 100;

/// Most rows any one track read fetches from the database.
const FETCH: u32 = 1000;

static FETCH_CAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(FETCH);

/// The cap in force: [`FETCH`] unless a test lowered it.
fn fetch_cap() -> u32 {
    FETCH_CAP.load(std::sync::atomic::Ordering::Relaxed)
}

/// The line a read of one track ends with when it stopped at the fetch cap:
/// `what` names what was recorded in more than the cap's number.
#[must_use]
pub fn capped_note(what: &str) -> String {
    format!(
        "-- incomplete: more than {cap} {what} are recorded under this track and only the \
         newest {cap} were read, so older ones may be missing\n",
        cap = fetch_cap()
    )
}

/// The cap in force, for a note that names it.
#[must_use]
pub fn fetch_cap_rows() -> u32 {
    fetch_cap()
}

/// Lower the cap on rows one track read fetches, so a test can reach it
/// without writing a thousand notes. Process-wide: for a test binary of its own.
#[doc(hidden)]
pub fn set_fetch_cap_for_tests(cap: u32) {
    FETCH_CAP.store(cap, std::sync::atomic::Ordering::Relaxed);
}

/// A track as the graph derives it from the notes written under it.
#[derive(Debug, Clone)]
pub struct TrackState {
    /// Its name.
    pub name: TrackName,
    /// Whether it is open: briefed and not closed.
    pub open: bool,
    /// The brief that stands.
    pub brief: Option<NodeId>,
    /// Standing handoffs, newest first; more than one is a fork.
    pub handoffs: Vec<NodeId>,
    /// The close that ended it.
    pub closed_by: Option<NodeId>,
}

/// One note in a track's history.
#[derive(Debug, Clone)]
pub struct TrackEvent {
    /// The note.
    pub id: NodeId,
    /// The part it plays.
    pub mark: RunMark,
    /// Who wrote it.
    pub writer: String,
    /// When, RFC 3339.
    pub written: String,
    /// A one-line label: its first line, cut, and `(displaced)` when it no
    /// longer stands.
    pub label: String,
}

/// A note of a track with its whole text, for the reads that quote it.
#[derive(Debug, Clone)]
pub struct Note {
    /// The node.
    pub id: NodeId,
    /// The text as written.
    pub text: String,
    /// When it was written, RFC 3339.
    pub written: String,
    /// Who wrote it.
    pub writer: String,
}

/// The notes that decide a track's state, in full.
#[derive(Debug, Clone)]
pub struct TrackNotes {
    /// Whether the track is open.
    pub open: bool,
    /// The standing brief.
    pub brief: Option<Note>,
    /// Standing handoffs, newest first.
    pub handoffs: Vec<Note>,
    /// The closing that ended the track, while it stands.
    pub closed_by: Option<Note>,
}

/// One open track in the list `recall(query="tracks")` gives.
#[derive(Debug, Clone)]
pub struct TrackOverview {
    /// Its name.
    pub name: TrackName,
    /// The standing brief.
    pub brief: Option<NodeId>,
    /// The newest standing handoff, with its first [`TITLE`] characters.
    pub handoff: Option<(NodeId, String)>,
    /// How many handoffs stand; more than one is a fork.
    pub handoffs: usize,
    /// Open questions asked under the track.
    pub open_questions: usize,
    /// When the track was last written to, RFC 3339.
    pub last_write: Option<String>,
}

/// One section of a brief or a handoff (docs/06 §2.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The folded name (`not-yours` for `## Not yours`), or `None` for the
    /// text before the first mark.
    pub name: Option<String>,
    /// The text of the section, without its heading line, trimmed.
    pub body: String,
}

/// Split a text at its `## <name>` lines. A text with no marks is one unnamed
/// section. A name is matched case-insensitively with spaces folded to `-`.
/// A name that occurs twice gives two sections, in order.
pub fn sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut name: Option<String> = None;
    let mut body = String::new();
    let flush = |name: &Option<String>, body: &mut String, out: &mut Vec<Section>| {
        let trimmed = body.trim();
        if name.is_some() || !trimmed.is_empty() {
            out.push(Section {
                name: name.clone(),
                body: trimmed.to_string(),
            });
        }
        body.clear();
    };
    for line in text.lines() {
        match mark_name(line) {
            Some(n) => {
                flush(&name, &mut body, &mut out);
                name = Some(n);
            }
            None => {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    flush(&name, &mut body, &mut out);
    out
}

/// The folded name of a `## name` line, if `line` is one.
fn mark_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("## ")?;
    let folded = rest
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-");
    (!folded.is_empty()).then_some(folded)
}

/// The first line of `text`, cut to [`TITLE`] characters.
fn title(text: &str) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out: String = first.chars().take(TITLE).collect();
    if first.chars().count() > TITLE {
        out.push_str("...");
    }
    out
}

/// SQL true when nothing standing retracts or supersedes `alias`.
///
/// For a `WHERE` only, where Dolt turns it into an anti-join. In a select list
/// it is run once per row: see [`DISPLACED`].
fn standing(alias: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM `edge` se LEFT JOIN `edge_void` sv ON sv.edge_id = se.id \
         WHERE se.etype IN ('retracts', 'supersedes') AND se.dst_id = {alias}.id \
         AND sv.edge_id IS NULL)"
    )
}

/// The ids an unvoided `retracts` or `supersedes` points at, one row each: a
/// note joined to this and found here does not stand.
///
/// Joined once, where the reads used to ask [`standing`] in the select list as
/// well as in the `WHERE`. Dolt ran that copy once per row, at about 100 ms a
/// row on a copy of the live graph (Dolt 2.3.3, 22,850 edges, 2,251 of them
/// retracts or supersedes): 10 to 16 s for one project's 120 standing briefs
/// and closes, which `/api/v1/status` read on every call, and 3.1 to 3.6 s for
/// one track's history. Joined, each took about 0.06 s, for the same rows.
const DISPLACED: &str = "SELECT e.dst_id FROM `edge` e \
     LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id \
     WHERE e.etype IN ('retracts', 'supersedes') AND e_v.edge_id IS NULL GROUP BY e.dst_id";

/// The query [`GraphStore::marked_capped`] sends: the notes in `table` whose
/// Run has one of `marks` and a track, newest first, one row past the cap.
/// The track is bound first when `track` is set, then the project when
/// `project` is. Public so that a test can hold it against the query it
/// replaced.
#[doc(hidden)]
pub fn marked_sql(
    table: &str,
    marks: &[RunMark],
    track: bool,
    project: bool,
    standing_only: bool,
) -> String {
    let marks = marks
        .iter()
        .map(|m| format!("'{}'", m.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut clauses = String::new();
    if track {
        clauses.push_str(" AND r.track = ?");
    }
    if project {
        clauses.push_str(" AND r.project = ?");
    }
    if standing_only {
        clauses.push_str(" AND d.dst_id IS NULL");
    }
    format!(
        "SELECT n.id, r.track, r.mark, r.started AS written, n.`text`, a.name AS writer, \
                CASE WHEN d.dst_id IS NULL THEN 'standing' ELSE 'displaced' END AS state \
           FROM `{table}` n \
           JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = n.id \
           JOIN `run` r ON r.id = pb.dst_id \
           LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id \
           LEFT JOIN `agent` a ON a.id = ra.dst_id \
           LEFT JOIN ({DISPLACED}) d ON d.dst_id = n.id \
          WHERE r.track IS NOT NULL AND r.mark IN ({marks}){clauses} \
          ORDER BY r.started DESC, n.id LIMIT {limit}",
        limit = fetch_cap() + 1,
    )
}

/// What a track read is kept under until the graph changes: the read, what it
/// was asked, and the cap it read to.
fn memo_key(read: &str, scope: &Scope, track: Option<&TrackName>) -> String {
    format!(
        "{read} {:?} {:?} {}",
        scope.project_name(),
        track.map(TrackName::as_str),
        fetch_cap()
    )
}

/// A node written under a track, as the reads fetch it.
struct Marked {
    id: String,
    track: String,
    mark: RunMark,
    written: String,
    writer: String,
    text: String,
    standing: bool,
}

/// A track's notes from its rows, newest first: the briefs and closes that
/// stand (`decided`) and its standing handoffs.
fn assemble(decided: &[&Marked], handoffs: &[&Marked]) -> Result<Option<TrackNotes>> {
    let Some(newest) = decided.first() else {
        return Ok(None);
    };
    let tie_close = decided
        .iter()
        .take_while(|r| r.written == newest.written)
        .find(|r| r.mark == RunMark::Close);
    let closed_by = match (newest.mark, tie_close) {
        (RunMark::Close, _) => Some(*newest),
        (_, Some(c)) => Some(*c),
        _ => None,
    };
    let brief = decided.iter().find(|r| r.mark == RunMark::Brief);
    let note = |m: &Marked| -> Result<Note> {
        Ok(Note {
            id: NodeId::parse(&m.id)?,
            text: m.text.clone(),
            written: m.written.clone(),
            writer: m.writer.clone(),
        })
    };
    Ok(Some(TrackNotes {
        open: closed_by.is_none(),
        brief: brief.map(|b| note(b)).transpose()?,
        handoffs: handoffs.iter().map(|h| note(h)).collect::<Result<_>>()?,
        closed_by: closed_by.map(note).transpose()?,
    }))
}

/// The notes the rows are, each once per track, and whether there were more
/// than the cap (the extra row is not returned).
fn marked_rows(rows: &[sqlx::mysql::MySqlRow]) -> (Vec<Marked>, bool) {
    let capped = rows.len() > fetch_cap() as usize;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for r in rows.iter().take(fetch_cap() as usize) {
        let id: String = r.get("id");
        let track: String = r.get("track");
        // The same text written under two tracks is one node in both.
        if !seen.insert((id.clone(), track.clone())) {
            continue;
        }
        let mark: String = r.get("mark");
        let Ok(mark) = mark.parse::<RunMark>() else {
            continue;
        };
        out.push(Marked {
            id,
            track,
            mark,
            written: r.get("written"),
            writer: r
                .try_get::<Option<String>, _>("writer")
                .unwrap_or(None)
                .unwrap_or_default(),
            text: r.get("text"),
            standing: r.get::<String, _>("state") == "standing",
        });
    }
    (out, capped)
}

impl GraphStore {
    /// The notes in `table` (`decision` or `claim`) whose Run has one of
    /// `marks` and a track, newest first, each once.
    async fn marked(
        &self,
        scope: &Scope,
        table: &str,
        marks: &[RunMark],
        track: Option<&TrackName>,
        standing_only: bool,
    ) -> Result<Vec<Marked>> {
        Ok(self
            .marked_capped(scope, table, marks, track, standing_only)
            .await?
            .0)
    }

    /// [`GraphStore::marked`], and whether more than [`FETCH`] rows matched, so
    /// that the oldest were not read.
    async fn marked_capped(
        &self,
        scope: &Scope,
        table: &str,
        marks: &[RunMark],
        track: Option<&TrackName>,
        standing_only: bool,
    ) -> Result<(Vec<Marked>, bool)> {
        let sql = marked_sql(
            table,
            marks,
            track.is_some(),
            scope.project_name().is_some(),
            standing_only,
        );
        let mut query = sqlx::query(&sql);
        if let Some(t) = track {
            query = query.bind(t.as_str());
        }
        if let Some(p) = scope.project_name() {
            query = query.bind(p);
        }
        let rows = query.fetch_all(self.pool()).await?;
        Ok(marked_rows(&rows))
    }

    /// The standing notes in `table` (`decision` or `claim`) whose Run has
    /// `mark` and is under one of `tracks`, newest first, each once; and
    /// whether more than the cap matched.
    async fn marked_in_tracks(
        &self,
        scope: &Scope,
        table: &str,
        mark: RunMark,
        tracks: &[String],
    ) -> Result<(Vec<Marked>, bool)> {
        if tracks.is_empty() {
            return Ok((Vec::new(), false));
        }
        let project = if scope.project_name().is_some() {
            " AND r.project = ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT n.id, r.track, r.mark, r.started AS written, n.`text`, a.name AS writer, \
                    'standing' AS state \
               FROM `{table}` n \
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = n.id \
               JOIN `run` r ON r.id = pb.dst_id \
               LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id \
               LEFT JOIN `agent` a ON a.id = ra.dst_id \
              WHERE r.mark = '{mark}' AND r.track IN ({marks}){project} AND {st} \
              ORDER BY r.started DESC, n.id LIMIT {limit}",
            mark = mark.as_str(),
            marks = vec!["?"; tracks.len()].join(", "),
            st = standing("n"),
            limit = fetch_cap() + 1,
        );
        let mut query = sqlx::query(&sql);
        for t in tracks {
            query = query.bind(t);
        }
        if let Some(p) = scope.project_name() {
            query = query.bind(p);
        }
        let rows = query.fetch_all(self.pool()).await?;
        Ok(marked_rows(&rows))
    }

    /// The names of the open tracks in `scope` (the newest standing brief or
    /// close of each is a brief), newest first, and whether there are more
    /// than the cap. One row per open track: a closed track, however many
    /// notes it has, is not read.
    async fn open_track_names(&self, scope: &Scope) -> Result<(Vec<String>, bool)> {
        let project = if scope.project_name().is_some() {
            " AND r.project = ?"
        } else {
            ""
        };
        // Open: no close, or every close older than the newest note. A close
        // written at the same moment as the newest brief closes the track.
        let sql = format!(
            "SELECT r.track FROM `decision` n \
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = n.id \
               JOIN `run` r ON r.id = pb.dst_id \
              WHERE r.track IS NOT NULL AND r.mark IN ('brief', 'close'){project} AND {st} \
              GROUP BY r.track \
             HAVING MAX(CASE WHEN r.mark = 'close' THEN r.started END) IS NULL \
                 OR MAX(CASE WHEN r.mark = 'close' THEN r.started END) < MAX(r.started) \
              ORDER BY MAX(r.started) DESC, r.track LIMIT {limit}",
            st = standing("n"),
            limit = fetch_cap() + 1,
        );
        let mut query = sqlx::query(&sql);
        if let Some(p) = scope.project_name() {
            query = query.bind(p);
        }
        let rows = query.fetch_all(self.pool()).await?;
        let cut = rows.len() > fetch_cap() as usize;
        let names = rows
            .iter()
            .take(fetch_cap() as usize)
            .map(|r| r.get::<String, _>("track"))
            .collect();
        Ok((names, cut))
    }

    /// The open tracks visible in `scope`, by name.
    pub async fn open_tracks(&self, scope: &Scope) -> Result<Vec<TrackName>> {
        Ok(self.open_tracks_capped(scope).await?.0)
    }

    /// [`GraphStore::open_tracks`], and whether more briefs and closings
    /// exist than one read examines (the oldest are then not read, and a track
    /// last briefed before them is missing). Kept until the graph changes.
    pub async fn open_tracks_capped(&self, scope: &Scope) -> Result<(Vec<TrackName>, bool)> {
        self.remembered(memo_key("open-tracks", scope, None), || {
            self.read_open_tracks(scope)
        })
        .await
    }

    async fn read_open_tracks(&self, scope: &Scope) -> Result<(Vec<TrackName>, bool)> {
        let (rows, capped) = self
            .marked_capped(
                scope,
                "decision",
                &[RunMark::Brief, RunMark::Close],
                None,
                true,
            )
            .await?;
        // Newest first: the first row of a track decides it, and a close wins
        // a tie in time.
        let mut decided: HashMap<&str, (&str, bool)> = HashMap::new();
        for r in &rows {
            let close = r.mark == RunMark::Close;
            match decided.get_mut(r.track.as_str()) {
                None => {
                    decided.insert(r.track.as_str(), (r.written.as_str(), close));
                }
                Some((at, closed)) => {
                    if *at == r.written && close {
                        *closed = true;
                    }
                }
            }
        }
        let open: BTreeSet<&str> = decided
            .into_iter()
            .filter(|(_, (_, closed))| !closed)
            .map(|(t, _)| t)
            .collect();
        Ok((
            open.into_iter()
                .filter_map(|t| TrackName::parse(t).ok())
                .collect(),
            capped,
        ))
    }

    /// The notes that decide one track, in full; `None` when no brief or
    /// close stands under it.
    pub async fn track_notes(&self, scope: &Scope, t: &TrackName) -> Result<Option<TrackNotes>> {
        Ok(self.track_notes_capped(scope, t).await?.0)
    }

    /// [`GraphStore::track_notes`], and whether either read hit the row cap, so
    /// that the oldest briefs, closings or handoffs were not read.
    pub async fn track_notes_capped(
        &self,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<(Option<TrackNotes>, bool)> {
        let (decided, cut_decided) = self
            .marked_capped(
                scope,
                "decision",
                &[RunMark::Brief, RunMark::Close],
                Some(t),
                true,
            )
            .await?;
        let (handoffs, cut_handoffs) = self
            .marked_capped(scope, "claim", &[RunMark::Handoff], Some(t), true)
            .await?;
        let notes = assemble(
            &decided.iter().collect::<Vec<_>>(),
            &handoffs.iter().collect::<Vec<_>>(),
        )?;
        Ok((notes, cut_decided || cut_handoffs))
    }

    /// The notes of every open track in `scope`: the standing brief and the
    /// standing handoffs of each, which is what the spawn lookup reads. Closed
    /// tracks are excluded in SQL, so what is read grows with the open
    /// tracks, not with history. Three queries: the names of the open tracks,
    /// their briefs, their handoffs. The second value is true when any of
    /// them hit the row bound, so some open track was not read. Kept until the
    /// graph changes.
    pub async fn open_track_notes(
        &self,
        scope: &Scope,
    ) -> Result<(Vec<(TrackName, TrackNotes)>, bool)> {
        self.remembered(memo_key("open-track-notes", scope, None), || {
            self.read_open_track_notes(scope)
        })
        .await
    }

    async fn read_open_track_notes(
        &self,
        scope: &Scope,
    ) -> Result<(Vec<(TrackName, TrackNotes)>, bool)> {
        let (names, cut_names) = self.open_track_names(scope).await?;
        let (briefs, cut_briefs) = self
            .marked_in_tracks(scope, "decision", RunMark::Brief, &names)
            .await?;
        let (handoffs, cut_handoffs) = self
            .marked_in_tracks(scope, "claim", RunMark::Handoff, &names)
            .await?;
        let mut by_track: BTreeMap<&str, Vec<&Marked>> = BTreeMap::new();
        for d in &briefs {
            by_track.entry(d.track.as_str()).or_default().push(d);
        }
        let mut handoffs_of: HashMap<&str, Vec<&Marked>> = HashMap::new();
        for h in &handoffs {
            handoffs_of.entry(h.track.as_str()).or_default().push(h);
        }
        let mut out = Vec::new();
        for (track, decided) in by_track {
            let Ok(name) = TrackName::parse(track) else {
                continue;
            };
            let own = handoffs_of.remove(track).unwrap_or_default();
            if let Some(notes) = assemble(&decided, &own)? {
                out.push((name, notes));
            }
        }
        Ok((out, cut_names || cut_briefs || cut_handoffs))
    }

    /// The state of one track; `None` when it was never briefed.
    pub async fn track_state(&self, scope: &Scope, t: &TrackName) -> Result<Option<TrackState>> {
        Ok(self.track_notes(scope, t).await?.map(|n| TrackState {
            name: t.clone(),
            open: n.open,
            brief: n.brief.map(|b| b.id),
            handoffs: n.handoffs.into_iter().map(|h| h.id).collect(),
            closed_by: n.closed_by.map(|c| c.id),
        }))
    }

    /// A track's briefs, handoffs, directives and closings, oldest first. When
    /// the budget cuts it the newest are kept and the older are withheld by id.
    pub async fn track_history(
        &self,
        scope: &Scope,
        t: &TrackName,
        b: Budget,
    ) -> Result<Bounded<TrackEvent>> {
        Ok(self.track_history_capped(scope, t, b).await?.0)
    }

    /// [`GraphStore::track_history`], and whether either read hit the row cap,
    /// so that the oldest events were not read.
    pub async fn track_history_capped(
        &self,
        scope: &Scope,
        t: &TrackName,
        b: Budget,
    ) -> Result<(Bounded<TrackEvent>, bool)> {
        let (mut rows, cut_decided) = self
            .marked_capped(
                scope,
                "decision",
                &[RunMark::Brief, RunMark::Close, RunMark::Directive],
                Some(t),
                false,
            )
            .await?;
        let (claims, cut_claims) = self
            .marked_capped(scope, "claim", &[RunMark::Handoff], Some(t), false)
            .await?;
        rows.extend(claims);
        rows.sort_by(|a, b| b.written.cmp(&a.written).then_with(|| a.id.cmp(&b.id)));
        let mut events = Vec::with_capacity(rows.len());
        for r in rows {
            let mut label = title(&r.text);
            if !r.standing {
                label.push_str(" (displaced)");
            }
            events.push(TrackEvent {
                id: NodeId::parse(&r.id)?,
                mark: r.mark,
                writer: r.writer,
                written: r.written,
                label,
            });
        }
        let mut fitted = Bounded::fit(
            events,
            b,
            b.row_limit(160) as usize,
            |e| e.label.len() + e.writer.len() + e.id.as_str().len() + 48,
            |e| e.id.to_string(),
        );
        fitted.items.reverse();
        Ok((fitted, cut_decided || cut_claims))
    }

    /// Directives addressed to a track that no handoff has yet answered, with
    /// their text, newest first. A directive stands until a handoff is written
    /// after it, or until something supersedes or retracts it.
    pub async fn standing_directives(
        &self,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<Vec<(NodeId, String)>> {
        Ok(self.standing_directives_capped(scope, t).await?.0)
    }

    /// [`GraphStore::standing_directives`], and whether the directives read hit
    /// the row cap, so that the oldest were not read. Kept until the graph
    /// changes: `await_answer` asks it every second while it waits.
    pub async fn standing_directives_capped(
        &self,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<(Vec<(NodeId, String)>, bool)> {
        self.remembered(memo_key("standing-directives", scope, Some(t)), || {
            self.read_standing_directives(scope, t)
        })
        .await
    }

    async fn read_standing_directives(
        &self,
        scope: &Scope,
        t: &TrackName,
    ) -> Result<(Vec<(NodeId, String)>, bool)> {
        let handoff_at = self
            .marked(scope, "claim", &[RunMark::Handoff], Some(t), true)
            .await?
            .first()
            .map(|h| h.written.clone());
        let (directives, capped) = self
            .marked_capped(scope, "decision", &[RunMark::Directive], Some(t), true)
            .await?;
        let standing = directives
            .into_iter()
            .filter(|d| handoff_at.as_ref().is_none_or(|h| d.written > *h))
            .map(|d| Ok((NodeId::parse(&d.id)?, d.text)))
            .collect::<Result<_>>()?;
        Ok((standing, capped))
    }

    /// Open questions asked under a track, newest first: id and text.
    pub async fn track_questions(
        &self,
        scope: &Scope,
        t: &TrackName,
        limit: u32,
    ) -> Result<Vec<(NodeId, String)>> {
        Ok(self.track_questions_capped(scope, t, limit).await?.0)
    }

    /// [`GraphStore::track_questions`], and whether more than `limit` are
    /// open (the oldest are then not read).
    pub async fn track_questions_capped(
        &self,
        scope: &Scope,
        t: &TrackName,
        limit: u32,
    ) -> Result<(Vec<(NodeId, String)>, bool)> {
        let project = if scope.project_name().is_some() {
            " AND r.project = ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT q.id, q.`text`, MAX(r.started) AS written \
               FROM `question_effective` q \
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = q.id \
               JOIN `run` r ON r.id = pb.dst_id \
              WHERE q.effective_status = 'open' AND r.track = ?{project} \
              GROUP BY q.id, q.`text` ORDER BY written DESC, q.id LIMIT {fetch}",
            fetch = limit + 1,
        );
        let mut query = sqlx::query(&sql).bind(t.as_str());
        if let Some(p) = scope.project_name() {
            query = query.bind(p);
        }
        let rows = query.fetch_all(self.pool()).await?;
        let capped = rows.len() > limit as usize;
        let questions = rows
            .iter()
            .take(limit as usize)
            .map(|r| Ok((NodeId::parse(&r.get::<String, _>("id"))?, r.get("text"))))
            .collect::<Result<_>>()?;
        Ok((questions, capped))
    }

    /// Every open track of `scope`, with what the `tracks` read shows of each.
    pub async fn tracks_overview(&self, scope: &Scope) -> Result<Vec<TrackOverview>> {
        Ok(self.tracks_overview_capped(scope).await?.0)
    }

    /// [`GraphStore::tracks_overview`], and whether any of the reads behind it
    /// stopped at the most notes one read examines, so that a track or a
    /// handoff may be missing.
    pub async fn tracks_overview_capped(
        &self,
        scope: &Scope,
    ) -> Result<(Vec<TrackOverview>, bool)> {
        let (open, mut capped) = self.open_tracks_capped(scope).await?;
        let project = if scope.project_name().is_some() {
            " AND r.project = ?"
        } else {
            ""
        };
        let q_sql = format!(
            "SELECT r.track, COUNT(DISTINCT q.id) AS n \
               FROM `question_effective` q \
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = q.id \
               JOIN `run` r ON r.id = pb.dst_id \
              WHERE q.effective_status = 'open' AND r.track IS NOT NULL{project} \
              GROUP BY r.track"
        );
        let a_sql = format!(
            "SELECT r.track, MAX(r.started) AS written FROM `run` r \
              WHERE r.track IS NOT NULL{project} GROUP BY r.track"
        );
        let mut q = sqlx::query(&q_sql);
        let mut a = sqlx::query(&a_sql);
        if let Some(p) = scope.project_name() {
            q = q.bind(p);
            a = a.bind(p);
        }
        let questions: BTreeMap<String, usize> = q
            .fetch_all(self.pool())
            .await?
            .iter()
            .map(|r| (r.get("track"), r.get::<i64, _>("n") as usize))
            .collect();
        let activity: BTreeMap<String, String> = a
            .fetch_all(self.pool())
            .await?
            .iter()
            .map(|r| (r.get("track"), r.get("written")))
            .collect();
        // One read of every standing brief and handoff, rather than one per
        // track.
        let (briefs, briefs_capped) = self
            .marked_capped(scope, "decision", &[RunMark::Brief], None, true)
            .await?;
        let (handoffs, handoffs_capped) = self
            .marked_capped(scope, "claim", &[RunMark::Handoff], None, true)
            .await?;
        capped |= briefs_capped || handoffs_capped;
        let mut out = Vec::with_capacity(open.len());
        for name in open {
            let n = name.as_str();
            let handoff_rows: Vec<&Marked> = handoffs.iter().filter(|h| h.track == n).collect();
            out.push(TrackOverview {
                brief: briefs
                    .iter()
                    .find(|b| b.track == n)
                    .and_then(|b| NodeId::parse(&b.id).ok()),
                handoff: match handoff_rows.first() {
                    Some(h) => Some((NodeId::parse(&h.id)?, title(&h.text))),
                    None => None,
                },
                handoffs: handoff_rows.len(),
                open_questions: questions.get(n).copied().unwrap_or(0),
                last_write: activity.get(n).cloned(),
                name,
            });
        }
        Ok((out, capped))
    }
}

/// What a project is called in a reply.
pub fn scope_words(scope: &Scope) -> String {
    match scope.project_name() {
        Some(p) => format!("project {p}"),
        None => "any project".to_string(),
    }
}

/// `recall(query="tracks")` and `vybelog tracks`: the open tracks of `scope`,
/// or with `track` that track's history, rendered within `b`.
pub async fn tracks_text(
    store: &GraphStore,
    scope: &Scope,
    track: Option<&TrackName>,
    machine: &Arc<dyn Machine>,
    b: Budget,
) -> Result<String> {
    match track {
        Some(t) => history(store, scope, t, b).await,
        None => overview(store, scope, machine, b).await,
    }
}

/// Close a listing: the rows, then what was withheld, by name.
fn finish<T>(rows: String, result: &Bounded<T>, b: Budget) -> String {
    let mut note = String::new();
    if let Some(summary) = result.note() {
        note = format!("-- {summary}\n");
        let room = b.note_reserve().saturating_sub(note.len() + 4).max(48);
        if let Some(ids) = result.withheld_line(room) {
            note.push_str(&format!("-- {ids}\n"));
        }
    }
    let mut out = rows;
    let cap = b.max_chars().saturating_sub(note.len());
    if out.len() > cap {
        let mut at = cap;
        while at > 0 && !out.is_char_boundary(at) {
            at -= 1;
        }
        out.truncate(at);
        out.push_str("\n-- cut: longer than the token budget; raise max_tokens\n");
    }
    out.push_str(&note);
    out
}

/// The first `n` characters of an RFC 3339 time: the minute.
fn minute(t: &str) -> &str {
    t.get(..16).unwrap_or(t)
}

async fn overview(
    store: &GraphStore,
    scope: &Scope,
    machine: &Arc<dyn Machine>,
    b: Budget,
) -> Result<String> {
    let (mut rows, capped) = store.tracks_overview_capped(scope).await?;
    if rows.is_empty() {
        return Ok(format!(
            "no open tracks in {}. A brief opens one: remember(kind=\"brief\", track=..., text, \
             rationale).",
            scope_words(scope)
        ));
    }
    rows.sort_by(|a, b| b.last_write.cmp(&a.last_write).then(a.name.cmp(&b.name)));
    let open: Vec<String> = rows.iter().map(|r| r.name.to_string()).collect();
    // The machine reads sweep and fsync the running registry: off the executor.
    let (rows, lines) = {
        let machine = Arc::clone(machine);
        tokio::task::spawn_blocking(move || {
            let is_open = |t: &str| open.iter().any(|o| o == t);
            let lines: Vec<String> = rows
                .iter()
                .map(|r| overview_line(machine.as_ref(), r, &is_open))
                .collect();
            (rows, lines)
        })
        .await
        .expect("the machine read panicked")
    };
    let limit = b.row_limit(240) as usize;
    let bounded = Bounded::fit(
        rows.iter().zip(lines).collect::<Vec<_>>(),
        b,
        limit,
        |(_, l)| l.len() + 1,
        |(r, _)| r.name.to_string(),
    );
    let mut out = format!("{} open track(s) in {}\n", rows.len(), scope_words(scope));
    for (_, line) in &bounded.items {
        out.push_str(line);
        out.push('\n');
    }
    // Withheld tracks are named, up to a line's worth.
    if let Some(names) = bounded.withheld_line(b.note_reserve().max(200)) {
        out.push_str(&format!(
            "-- {} track(s) withheld by the budget (recall(query=\"tracks\", track=...) reads one)\n-- {names}\n",
            bounded.elided_ids.len()
        ));
    }
    if capped {
        out.push_str(&format!(
            "-- incomplete: more than {cap} briefs, handoffs or closings are recorded and only \
             the newest {cap} of each were read, so an older track or handoff may be missing\n",
            cap = fetch_cap()
        ));
    }
    Ok(out)
}

fn overview_line(
    machine: &dyn Machine,
    r: &TrackOverview,
    is_open: &dyn Fn(&str) -> bool,
) -> String {
    let mut s = format!("  {}", r.name);
    match &r.brief {
        Some(b) => s.push_str(&format!("  brief {b}")),
        None => s.push_str("  no brief"),
    }
    match &r.handoff {
        Some((h, title)) => {
            s.push_str(&format!("  handoff {h} \"{title}\""));
            if r.handoffs > 1 {
                s.push_str(&format!(" ({} handoffs stand: a fork)", r.handoffs));
            }
        }
        None => s.push_str("  no handoff yet"),
    }
    if r.open_questions > 0 {
        s.push_str(&format!("  {} open question(s)", r.open_questions));
    }
    let owner = Owner {
        track: Some(r.name.as_str()),
        agent: None,
    };
    let locks = machine.locks(&owner).len();
    let running = machine.running(&owner, is_open).len();
    if locks > 0 {
        s.push_str(&format!("  {locks} lock(s)"));
    }
    if running > 0 {
        s.push_str(&format!("  {running} process(es) recorded"));
    }
    if let Some(w) = &r.last_write {
        s.push_str(&format!("  last write {}", minute(w)));
    }
    s
}

async fn history(
    store: &GraphStore,
    scope: &Scope,
    track: &TrackName,
    b: Budget,
) -> Result<String> {
    let (notes, cut_notes): (Option<TrackNotes>, bool) =
        store.track_notes_capped(scope, track).await?;
    let Some(notes) = notes else {
        return Ok(format!(
            "no track {track} has been briefed in {}. recall(query=\"tracks\") lists the open \
             ones.",
            scope_words(scope)
        ));
    };
    let (events, cut_events) = store.track_history_capped(scope, track, b).await?;
    let mut out = format!(
        "track {track}: {}",
        if notes.open { "open" } else { "closed" }
    );
    if let Some(c) = &notes.closed_by {
        out.push_str(&format!(" by {}", c.id));
    }
    if let Some(b) = &notes.brief {
        out.push_str(&format!("; brief {}", b.id));
        let names: Vec<String> = sections(&b.text)
            .into_iter()
            .filter_map(|s| s.name)
            .collect();
        if !names.is_empty() {
            out.push_str(&format!(" (sections: {})", names.join(", ")));
        }
    }
    match notes.handoffs.len() {
        0 => out.push_str("; no handoff yet"),
        1 => out.push_str(&format!("; handoff {}", notes.handoffs[0].id)),
        n => {
            let ids: Vec<String> = notes.handoffs.iter().map(|h| h.id.to_string()).collect();
            out.push_str(&format!(
                "; {n} handoffs stand (two written at once, or a supersedes edge was voided): {}",
                ids.join(", ")
            ));
        }
    }
    out.push('\n');
    let mut lines = String::new();
    for e in &events.items {
        lines.push_str(&format!(
            "  {} {} {} {}: {}\n",
            minute(&e.written),
            e.mark.as_str(),
            e.id,
            e.writer,
            e.label
        ));
    }
    let questions = store.track_questions(scope, track, 10).await?;
    for (id, q) in &questions {
        let first = q.lines().next().unwrap_or("");
        let first: String = first.chars().take(100).collect();
        lines.push_str(&format!("  open question {id}: {first}\n"));
    }
    out.push_str(&finish(lines, &events, b));
    if cut_notes || cut_events {
        out.push_str(&capped_note("briefs, handoffs, directives or closings"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_without_marks_is_one_unnamed_section() {
        let s = sections("just prose\nmore");
        assert_eq!(
            s,
            vec![Section {
                name: None,
                body: "just prose\nmore".into()
            }]
        );
        assert!(sections("  \n").is_empty());
    }

    #[test]
    fn marks_split_a_text_and_fold_their_names() {
        let s = sections(
            "intro\n## Constraints\nno force push\n## Not yours\nthe other crate\n\n## order\n1. a\n",
        );
        let names: Vec<_> = s.iter().map(|s| s.name.as_deref()).collect();
        assert_eq!(
            names,
            [None, Some("constraints"), Some("not-yours"), Some("order")]
        );
        assert_eq!(s[2].body, "the other crate");
        assert_eq!(s[3].body, "1. a");
    }

    #[test]
    fn a_deeper_heading_or_an_indented_one_is_not_a_mark() {
        let s = sections("## constraints\n### detail\n  ## indented\n");
        assert_eq!(s.len(), 1);
        assert!(s[0].body.contains("### detail") && s[0].body.contains("## indented"));
    }

    #[test]
    fn a_title_is_the_first_line_cut() {
        assert_eq!(title("\n  first line\nsecond"), "first line");
        assert!(title(&"x".repeat(300)).len() <= TITLE + 3);
    }
}
