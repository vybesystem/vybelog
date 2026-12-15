//! The `resume` read (docs/06 §4), which the MCP query and the CLI
//! (and so the `SubagentStart` hook) both call.
//!
//! One bounded read that starts a fresh agent on a track: the brief's marked
//! sections, the parent's constraints, the standing directives, the latest
//! handoff, the open questions with their answers, and what the machine holds
//! for the track. It stores nothing. Each part has a share of the budget, a
//! part that needs less hands what it did not use to the next, and everything
//! left out is named with the id to read it by.

use std::sync::Arc;

use sqlx::Row;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::RunMark;
use vybelog_core::track::TrackName;

use crate::budget::Budget;
use crate::error::Result;
use crate::graph::routing::Router;
use crate::graph::tracks::{Note, sections};
use crate::machine::Machine;
use crate::queries::Scope;
use crate::store::GraphStore;

/// The shares of a 4,000-token read, in tokens (docs/06 §4.3). They sum to a
/// little under the whole; the rest is the withheld note's reserve.
const HEADER: usize = 80;
const BRIEF: usize = 1_500;
const PARENT: usize = 300;
const DIRECTIVES: usize = 150;
const HANDOFF: usize = 800;
const QUESTIONS: usize = 500;
const MACHINE: usize = 300;
/// The track's pending push entries.
const PUSHES: usize = 150;
/// The owed work the track takes, and the open items in its areas (docs/07 §7),
/// one id line each: 100 tokens from the handoff and 100 from the questions.
const OWED: usize = 200;
const SHARES: usize =
    HEADER + BRIEF + PARENT + DIRECTIVES + HANDOFF + QUESTIONS + MACHINE + PUSHES + OWED;

/// Brief sections `resume` quotes, in this order (docs/06 §2.4).
const BRIEF_SECTIONS: [&str; 5] = ["constraints", "order", "not-yours", "scope", "exit"];
/// Handoff sections quoted, in this order, when the whole does not fit.
const HANDOFF_SECTIONS: [&str; 4] = ["next", "running", "commits", "done"];

/// Most questions shown, open and answered together.
const MAX_QUESTIONS: usize = 8;
/// Most open questions one `resume` reads, and answered ones.
const OPEN_READ: u32 = 40;
const ANSWERED_READ: usize = 100;
/// Most earlier handoffs named.
const MAX_EARLIER: usize = 5;
/// The longest a directive is quoted.
const DIRECTIVE_CHARS: usize = 200;
/// The longest a question or an answer is quoted.
const QUESTION_CHARS: usize = 200;

/// The room each part may use: its share, scaled to the budget, plus what the
/// parts before it left over.
struct Room {
    scale: f64,
    carry: usize,
}

impl Room {
    fn allow(&mut self, tokens: usize) -> usize {
        let own = (tokens as f64 * 4.0 * self.scale) as usize;
        own + std::mem::take(&mut self.carry)
    }

    fn spent(&mut self, allowed: usize, used: usize) {
        self.carry = allowed.saturating_sub(used);
    }
}

/// `text` cut to at most `n` bytes at a character boundary, with `…` when cut.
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

/// The first line of `text`, cut to `n` bytes.
fn first_line(text: &str, n: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    cut(line, n)
}

/// The minute of an RFC 3339 time.
fn minute(t: &str) -> &str {
    t.get(..16).unwrap_or(t)
}

/// Most ids one entry of the withheld note lists.
const MAX_IDS: usize = 8;

/// `ids` as the withheld note lists them: the first [`MAX_IDS`], then how many
/// more there are. A list of every id of a long backlog would be the read it
/// summarises.
fn id_list<S: AsRef<str>>(ids: &[S]) -> String {
    let shown: Vec<&str> = ids.iter().take(MAX_IDS).map(AsRef::as_ref).collect();
    let mut out = shown.join(", ");
    if ids.len() > MAX_IDS {
        out.push_str(&format!(" (+{} more)", ids.len() - MAX_IDS));
    }
    out
}

/// A count with its unit, for the withheld note.
fn chars(n: usize) -> String {
    format!("{n} chars")
}

/// The sections of `text` named `names`, in the order of `names`; each name's
/// sections are joined. Also the names of the sections not wanted, with their
/// sizes.
type Picked = (Vec<(String, String)>, Vec<(String, usize)>);

fn pick(text: &str, names: &[&str]) -> Picked {
    let all = sections(text);
    let mut wanted = Vec::new();
    for want in names {
        let body = all
            .iter()
            .filter(|s| s.name.as_deref() == Some(*want))
            .map(|s| s.body.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        if !body.is_empty() {
            wanted.push((want.to_string(), body));
        }
    }
    let mut rest: Vec<(String, usize)> = Vec::new();
    for s in &all {
        let name = s.name.clone().unwrap_or_else(|| "(unmarked)".to_string());
        if s.name
            .as_deref()
            .is_some_and(|n| names.contains(&n) && !s.body.is_empty())
        {
            continue;
        }
        if s.body.is_empty() {
            continue;
        }
        match rest.iter_mut().find(|(n, _)| *n == name) {
            Some((_, size)) => *size += s.body.len(),
            None => rest.push((name, s.body.len())),
        }
    }
    (wanted, rest)
}

/// Lay `wanted` sections into `room` bytes. Returns the text and the names
/// (with sizes) of those that did not fit whole; the first that does not fit
/// whole is cut when at least 200 bytes remain for it.
fn lay(wanted: &[(String, String)], mut room: usize) -> (String, Vec<(String, usize)>) {
    let mut out = String::new();
    let mut left = Vec::new();
    let mut full = false;
    for (name, body) in wanted {
        let piece = format!("## {name}\n{body}\n");
        if !full && piece.len() <= room {
            room -= piece.len();
            out.push_str(&piece);
            continue;
        }
        if !full && room >= 200 {
            let head = format!("## {name}\n");
            let body = cut(body, room.saturating_sub(head.len() + 1));
            out.push_str(&format!("{head}{body}\n"));
            left.push((format!("{name} (the rest)"), piece.len()));
        } else {
            left.push((name.clone(), piece.len()));
        }
        full = true;
        room = 0;
    }
    (out, left)
}

/// What the withheld note says of leftover sections.
fn names_of(left: &[(String, usize)]) -> String {
    left.iter()
        .map(|(n, size)| format!("{n} ({})", chars(*size)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A question of the track, with its answer when it has one.
struct Asked {
    id: NodeId,
    text: String,
    answer: Option<Answer>,
}

struct Answer {
    id: NodeId,
    label: String,
    writer: String,
}

impl GraphStore {
    /// Questions of `t` answered after `since` (or at any time when `since` is
    /// `None`), newest answer first, each with the answering node.
    async fn answered_questions(
        &self,
        scope: &Scope,
        t: &TrackName,
        since: Option<&str>,
    ) -> Result<(Vec<Asked>, bool)> {
        let project = if scope.project_name().is_some() {
            " AND r.project = ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT q.id AS qid, q.`text` AS qtext, e.src_id AS aid, nl.label AS alabel, \
                    ar.started AS awritten, ag.name AS writer \
               FROM `question_effective` q \
               JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = q.id \
               JOIN `run` r ON r.id = pb.dst_id \
               JOIN `edge` e ON e.etype = 'answers' AND e.dst_id = q.id \
               LEFT JOIN `edge_void` ev ON ev.edge_id = e.id \
               JOIN `node` an ON an.id = e.src_id \
               JOIN `node_label` nl ON nl.id = e.src_id \
               LEFT JOIN `edge` apb ON apb.etype = 'produced-by' AND apb.src_id = e.src_id \
               LEFT JOIN `run` ar ON ar.id = apb.dst_id \
               LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = ar.id \
               LEFT JOIN `agent` ag ON ag.id = ra.dst_id \
              WHERE q.effective_status = 'answered' AND r.track = ?{project} \
                AND ev.edge_id IS NULL \
                AND NOT EXISTS (SELECT 1 FROM `edge` se LEFT JOIN `edge_void` sv \
                                  ON sv.edge_id = se.id \
                                 WHERE se.etype IN ('retracts', 'supersedes') \
                                   AND se.dst_id = an.id AND sv.edge_id IS NULL) \
              ORDER BY awritten DESC, q.id LIMIT {fetch}",
            fetch = ANSWERED_READ + 1,
        );
        let mut query = sqlx::query(&sql).bind(t.as_str());
        if let Some(p) = scope.project_name() {
            query = query.bind(p);
        }
        let rows = query.fetch_all(self.pool()).await?;
        let capped = rows.len() > ANSWERED_READ;
        let mut out: Vec<Asked> = Vec::new();
        for r in rows.iter().take(ANSWERED_READ) {
            let written: Option<String> = r.try_get("awritten").unwrap_or(None);
            if let (Some(since), Some(w)) = (since, written.as_deref())
                && w <= since
            {
                continue;
            }
            let qid = NodeId::parse(&r.get::<String, _>("qid"))?;
            if out.iter().any(|a| a.id == qid) {
                continue;
            }
            out.push(Asked {
                id: qid,
                text: r.get("qtext"),
                answer: Some(Answer {
                    id: NodeId::parse(&r.get::<String, _>("aid"))?,
                    label: r.get("alabel"),
                    writer: r
                        .try_get::<Option<String>, _>("writer")
                        .unwrap_or(None)
                        .unwrap_or_default(),
                }),
            });
        }
        Ok((out, capped))
    }
}

/// A track's brief, handoff, open questions and what the machine holds for it,
/// within `b`. A track never briefed in `scope` gets a line saying so.
pub async fn resume(
    store: &GraphStore,
    scope: &Scope,
    t: &TrackName,
    machine: &Arc<dyn Machine>,
    router: Option<&dyn Router>,
    b: Budget,
) -> Result<String> {
    match resume_track(store, scope, t, machine, router, b).await? {
        Some(text) => Ok(text),
        None => Ok(unbriefed(store, scope, t).await),
    }
}

/// What to say of a track nobody has briefed: the open tracks there are.
pub async fn unbriefed(store: &GraphStore, scope: &Scope, t: &TrackName) -> String {
    let open = store.open_tracks(scope).await.unwrap_or_default();
    let names: Vec<String> = open.iter().take(20).map(ToString::to_string).collect();
    let mut out = format!(
        "no track {t} has been briefed in {}. A brief opens it: remember(kind=\"brief\", \
         track=\"{t}\", text, rationale).",
        crate::tracks::scope_words(scope)
    );
    if names.is_empty() {
        out.push_str(" There are no open tracks.");
    } else {
        out.push_str(&format!(" Open tracks: {}.", names.join(", ")));
    }
    out
}

/// [`resume`], or `None` when `t` has never been briefed in `scope`.
pub async fn resume_track(
    store: &GraphStore,
    scope: &Scope,
    t: &TrackName,
    machine: &Arc<dyn Machine>,
    router: Option<&dyn Router>,
    b: Budget,
) -> Result<Option<String>> {
    let (notes, cut_notes) = store.track_notes_capped(scope, t).await?;
    let Some(notes) = notes else {
        return Ok(None);
    };
    let reserve = b.note_reserve();
    let cap = b.max_chars().saturating_sub(reserve);
    let mut room = Room {
        scale: cap as f64 / (SHARES * 4) as f64,
        carry: 0,
    };
    let mut out = String::new();
    let mut withheld: Vec<String> = Vec::new();

    // Header.
    let allowed = room.allow(HEADER);
    let (history, cut_history) = store
        .track_history_capped(scope, t, Budget::new(20_000))
        .await?;
    let rebriefs = history
        .items
        .iter()
        .filter(|e| e.mark == RunMark::Brief)
        .count()
        .saturating_sub(1);
    let mut head = format!("track {t}");
    if let Some(p) = scope.project_name() {
        head.push_str(&format!(" ({p})"));
    }
    if notes.open {
        head.push_str(" open");
    } else {
        head.push_str(" CLOSED");
        if let Some(c) = &notes.closed_by {
            head.push_str(&format!(" by {} ({})", c.id, c.writer));
        }
    }
    match &notes.brief {
        Some(brief) => {
            head.push_str(&format!(" · brief {}", brief.id));
            match rebriefs {
                0 => {}
                1 => head.push_str(" (rebriefed once)"),
                n => head.push_str(&format!(" (rebriefed {n} times)")),
            }
        }
        None => head.push_str(" · no brief stands"),
    }
    let parent = t.parent();
    if let Some(p) = &parent {
        head.push_str(&format!(" · parent {p}"));
    }
    out.push_str(&head);
    out.push('\n');
    if notes.open
        && let Some(router) = router
        && let Some(route) = router.route(store, scope, t).await?
    {
        let mut line = format!("next step: {} / {}", route.harness, route.model);
        if let Some(effort) = &route.effort {
            line.push_str(&format!(" / {effort}"));
        }
        line.push_str(&format!(": {}", route.rule));
        out.push_str(&cut(&line, 240));
        out.push('\n');
    }
    room.spent(allowed, out.len());

    // Brief.
    let allowed = room.allow(BRIEF);
    let mut used = 0;
    if let Some(brief) = &notes.brief {
        let part = brief_part(brief, allowed, &mut withheld);
        used = part.len();
        out.push_str(&part);
    }
    room.spent(allowed, used);

    // The parent's constraints.
    let allowed = room.allow(PARENT);
    let mut used = 0;
    if let Some(p) = &parent
        && let Some(pn) = store.track_notes(scope, p).await?
        && let Some(pb) = &pn.brief
    {
        let (wanted, _) = pick(&pb.text, &["constraints"]);
        if let Some((_, body)) = wanted.first() {
            let head = format!("PARENT {p} constraints (brief {}):\n", pb.id);
            let body = cut(body, allowed.saturating_sub(head.len() + 1));
            let part = format!("{head}{body}\n");
            if body.ends_with("...") {
                withheld.push(format!("parent constraints cut, whole in {}", pb.id));
            }
            used = part.len();
            out.push_str(&part);
        } else if !pb.text.is_empty() {
            withheld.push(format!(
                "parent {p} brief {} has no `## constraints` section",
                pb.id
            ));
        }
    }
    room.spent(allowed, used);

    // Directives.
    let allowed = room.allow(DIRECTIVES);
    let mut used = 0;
    let (directives, cut_directives) = store.standing_directives_capped(scope, t).await?;
    let mut shown = 0;
    for (id, text) in &directives {
        let line = format!(
            "DIRECTIVE {id} standing until your next handoff: {}\n",
            first_line(text, DIRECTIVE_CHARS)
        );
        if shown > 0 && used + line.len() > allowed {
            break;
        }
        used += line.len();
        out.push_str(&line);
        shown += 1;
    }
    if shown < directives.len() {
        let ids: Vec<String> = directives[shown..]
            .iter()
            .map(|d| d.0.to_string())
            .collect();
        withheld.push(format!("directives {}", id_list(&ids)));
    }
    room.spent(allowed, used);

    // The current handoff.
    let allowed = room.allow(HANDOFF);
    let mut used = 0;
    if let Some(current) = notes.handoffs.first() {
        let part = handoff_part(&notes.handoffs, current, allowed, &mut withheld);
        used = part.len();
        out.push_str(&part);
    } else if notes.open {
        out.push_str("HANDOFF none yet: the brief is all there is.\n");
    }
    room.spent(allowed, used);

    // Questions and their answers.
    let allowed = room.allow(QUESTIONS);
    let since = notes.handoffs.first().map(|h| h.written.clone());
    let (open_raw, open_capped) = store.track_questions_capped(scope, t, OPEN_READ).await?;
    let open_qs: Vec<Asked> = open_raw
        .into_iter()
        .map(|(id, text)| Asked {
            id,
            text,
            answer: None,
        })
        .collect();
    let (answered, answered_capped) = store.answered_questions(scope, t, since.as_deref()).await?;
    // Open ones lead, but answers are what a fresh agent would otherwise ask
    // again: up to three keep a place.
    let take_answered = answered.len().min(3);
    let take_open = open_qs.len().min(MAX_QUESTIONS - take_answered);
    let take_answered = answered.len().min(MAX_QUESTIONS - take_open);
    let mut asked: Vec<Asked> = Vec::new();
    let mut over: Vec<Asked> = Vec::new();
    for (i, q) in open_qs.into_iter().enumerate() {
        if i < take_open {
            asked.push(q);
        } else {
            over.push(q);
        }
    }
    for (i, q) in answered.into_iter().enumerate() {
        if i < take_answered {
            asked.push(q);
        } else {
            over.push(q);
        }
    }
    let mut q_out = String::new();
    let mut shown = 0;
    let mut left: Vec<String> = Vec::new();
    for q in &asked {
        let line = match &q.answer {
            None => format!("{} open: {}", q.id, first_line(&q.text, QUESTION_CHARS)),
            Some(a) => format!(
                "{} answered by {}{}: {} / {}",
                q.id,
                a.id,
                if a.writer.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", a.writer)
                },
                first_line(&q.text, QUESTION_CHARS / 2),
                first_line(&a.label, QUESTION_CHARS)
            ),
        };
        let sep = if q_out.is_empty() { 0 } else { 3 };
        if shown > 0 && q_out.len() + sep + line.len() > allowed {
            left.push(q.id.to_string());
            continue;
        }
        if !q_out.is_empty() {
            q_out.push_str(" · ");
        }
        q_out.push_str(&line);
        shown += 1;
    }
    left.extend(over.iter().map(|q| q.id.to_string()));
    let mut used = 0;
    if shown > 0 {
        let part = format!("QUESTIONS: {q_out}\n");
        used = part.len();
        out.push_str(&part);
    }
    if !left.is_empty() {
        withheld.push(format!("questions {}", id_list(&left)));
    }
    // The reads behind the part stop at a number: say so, as the part does
    // for what it left out of what it read.
    if open_capped {
        withheld.push(format!(
            "open questions older than the newest {OPEN_READ} (more are open; \
             recall(query=\"believe\", subject=..., track=\"{t}\") searches them)"
        ));
    }
    if answered_capped {
        withheld.push(format!(
            "answered questions older than the newest {ANSWERED_READ} read"
        ));
    }
    room.spent(allowed, used);

    // On the machine.
    let allowed = room.allow(MACHINE);
    let open: Vec<String> = store
        .open_tracks(scope)
        .await?
        .iter()
        .map(ToString::to_string)
        .collect();
    let mut lines = crate::machine::track_lines(machine, t.as_str(), open).await;
    // What needs a reader first.
    lines.sort_by_key(|l| !l.attention);
    let mut used = 0;
    if !lines.is_empty() {
        let head = "ON THE MACHINE:\n";
        used = head.len();
        out.push_str(head);
        let mut hidden = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let line = format!("  {}\n", l.text);
            if i > 0 && used + line.len() > allowed {
                hidden.push(l.id.clone());
                continue;
            }
            used += line.len();
            out.push_str(&line);
        }
        if !hidden.is_empty() {
            withheld.push(format!(
                "machine lines {} (vybelog lock list, vybelog running list)",
                id_list(&hidden)
            ));
        }
    }
    room.spent(allowed, used);

    // Pushes the track has ready (docs/06 §7).
    let allowed = room.allow(PUSHES);
    let mut used = 0;
    match store
        .pending_pushes(scope, Some(t), Budget::new(2_000))
        .await
    {
        Ok(pending) => {
            let mut hidden: Vec<String> = Vec::new();
            for (i, row) in pending.items.iter().enumerate() {
                let lead = if i == 0 { "PUSHES: " } else { "  " };
                let line = format!("{lead}{}\n", row.line());
                let line = if i == 0 {
                    cut(&line, allowed.max(80))
                } else {
                    line
                };
                if i > 0 && used + line.len() > allowed {
                    hidden.push(row.id.to_string());
                    continue;
                }
                let line = if line.ends_with('\n') {
                    line
                } else {
                    format!("{line}\n")
                };
                used += line.len();
                out.push_str(&line);
            }
            hidden.extend(pending.elided_ids.iter().cloned());
            if !hidden.is_empty() || pending.more_available {
                let mut note = format!("pushes {}", id_list(&hidden));
                if pending.more_available {
                    note.push_str(" and more (recall(query=\"pushes\") lists them)");
                }
                withheld.push(note);
            }
        }
        Err(e) => withheld.push(format!(
            "pushes could not be read ({e}); recall(query=\"pushes\") tries again"
        )),
    }
    room.spent(allowed, used);

    // Owed work (docs/07 §7): what the track's brief takes, then what is open
    // in the areas it works in, each as one line naming the item and how to
    // read it. Items are numbered per project, so a read with none has none.
    if let Some(project) = scope.project_name() {
        let allowed = room.allow(OWED);
        let mut used = 0;
        const HEAD: &str = "OWED:\n";
        match store
            .owed_resume_lines(project, t, allowed.saturating_sub(HEAD.len()))
            .await
        {
            Ok((lines, left)) => {
                if !lines.is_empty() {
                    used = HEAD.len() + lines.len();
                    out.push_str(HEAD);
                    out.push_str(&lines);
                }
                if left > 0 {
                    withheld.push(format!(
                        "owed items {left} more (recall(query=\"owed\", track=\"{t}\") lists them)"
                    ));
                }
            }
            Err(e) => withheld.push(format!(
                "owed work could not be read ({e}); recall(query=\"owed\", track=\"{t}\") tries again"
            )),
        }
        room.spent(allowed, used);
    }

    // What was left out, by name.
    if cut_notes || cut_history || cut_directives {
        let cap = crate::tracks::fetch_cap_rows();
        withheld.insert(
            0,
            format!(
                "incomplete: more than {cap} briefs, handoffs, directives or closings are \
                 recorded under the track and only the newest {cap} of each were read, so \
                 older ones may be missing"
            ),
        );
    }
    if !withheld.is_empty() {
        let note = format!("withheld: {}\n", withheld.join("; "));
        let room_left = b.max_chars().saturating_sub(out.len());
        out.push_str(&cut(&note, room_left.max(120)));
    }
    Ok(Some(clamp(out, b)))
}

/// A hard stop, in case the parts added up to more than the budget.
fn clamp(mut out: String, b: Budget) -> String {
    let max = b.max_chars();
    if out.len() > max {
        let mut at = max.saturating_sub(60);
        while at > 0 && !out.is_char_boundary(at) {
            at -= 1;
        }
        out.truncate(at);
        out.push_str("\n-- cut: longer than the token budget; raise max_tokens\n");
    }
    out
}

/// The brief as `resume` quotes it.
fn brief_part(brief: &Note, allowed: usize, withheld: &mut Vec<String>) -> String {
    let (wanted, rest) = pick(&brief.text, &BRIEF_SECTIONS);
    let total = brief.text.len();
    if wanted.is_empty() {
        // No marks that matter: the start of the text.
        let head = format!(
            "BRIEF {} (unmarked, first part of {}):\n",
            brief.id,
            chars(total)
        );
        let body = cut(brief.text.trim(), allowed.saturating_sub(head.len() + 1));
        if body.len() < brief.text.trim().len() {
            withheld.push(format!(
                "the rest of the brief ({}) in {}",
                chars(brief.text.trim().len().saturating_sub(body.len())),
                brief.id
            ));
        }
        return format!("{head}{body}\n");
    }
    let names: Vec<&str> = wanted.iter().map(|(n, _)| n.as_str()).collect();
    let head_len = 60 + brief.id.as_str().len() + names.join(", ").len() + 24;
    let (body, left) = lay(&wanted, allowed.saturating_sub(head_len));
    let shown = body.len();
    let mut out = format!(
        "BRIEF {}, sections {} ({} of {}):\n{body}",
        brief.id,
        names.join(", "),
        shown,
        chars(total)
    );
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let mut unread = left;
    unread.extend(rest);
    if !unread.is_empty() {
        withheld.push(format!(
            "brief sections {} in {}",
            names_of(&unread),
            brief.id
        ));
    }
    out
}

/// The current handoff, whole when it fits, else its marked sections.
fn handoff_part(
    all: &[Note],
    current: &Note,
    allowed: usize,
    withheld: &mut Vec<String>,
) -> String {
    let mut head = format!(
        "HANDOFF {} by {}, {} (current",
        current.id,
        if current.writer.is_empty() {
            "unknown"
        } else {
            &current.writer
        },
        minute(&current.written)
    );
    let earlier: Vec<String> = all[1..].iter().map(|h| h.id.to_string()).collect();
    if !earlier.is_empty() {
        let n = earlier.len().min(MAX_EARLIER);
        head.push_str(&format!("; earlier {}", earlier[..n].join(", ")));
        if earlier.len() > n {
            head.push_str(&format!(" and {} more", earlier.len() - n));
            withheld.push(format!("earlier handoffs {}", id_list(&earlier[n..])));
        }
        head.push_str("; more than one stands, so the track forked");
    }
    head.push_str("):\n");
    let text = current.text.trim();
    if head.len() + text.len() < allowed {
        return format!("{head}{text}\n");
    }
    let (wanted, rest) = pick(text, &HANDOFF_SECTIONS);
    if wanted.is_empty() {
        let body = cut(text, allowed.saturating_sub(head.len() + 1));
        withheld.push(format!(
            "the rest of handoff {} ({} cut)",
            current.id,
            chars(text.len().saturating_sub(body.len()))
        ));
        return format!("{head}{body}\n");
    }
    let (body, left) = lay(&wanted, allowed.saturating_sub(head.len()));
    let mut unread = left;
    unread.extend(rest);
    if !unread.is_empty() {
        withheld.push(format!(
            "handoff sections {} in {}",
            names_of(&unread),
            current.id
        ));
    }
    format!("{head}{body}")
}
