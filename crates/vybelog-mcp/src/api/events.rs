//! The event stream (docs/08 §4.6): each node written to a project, as a
//! server-sent `node` event, with the track and the part its writing run played
//! and the lifecycle edges it asserted.
//!
//! Each event's `id` is the watch cursor just past it (docs/03 §3.10): a Dolt
//! commit, or a window between two and how many of its writes were sent. A
//! client that reconnects with `Last-Event-ID` therefore resumes exactly there,
//! losing nothing and receiving nothing twice. Without one, the stream starts at
//! the head: it reports what is written from now on.

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures::Stream;
use serde::Deserialize;
use vybelog_graph::{Budget, Cursor, GraphStore, Scope, WatchFilter};
use vybelog_lock::hold::{self, HoldState, Status};

use super::ApiState;
use super::model::{EdgeRef, EventDto, LockEventDto};

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    pub project: Option<String>,
    pub track: Option<String>,
    /// A cursor to start after, when no `Last-Event-ID` is sent.
    pub since: Option<String>,
    /// Milliseconds between looks at the graph; default 2,000.
    pub poll_ms: Option<u64>,
}

enum Item {
    Node(Cursor, EventDto),
    Lock(LockEventDto),
}

struct Follow {
    store: GraphStore,
    scope: Scope,
    filter: WatchFilter,
    cursor: Option<Cursor>,
    ready: VecDeque<Item>,
    poll: Duration,
    /// The lock directory, and the holds as last seen, by holder.
    locks: Option<PathBuf>,
    holds: Option<BTreeMap<String, LockEventDto>>,
}

/// The live holds and requests in `dir`, by holder.
fn holds_in(dir: &Path) -> BTreeMap<String, LockEventDto> {
    hold::rows(dir)
        .into_iter()
        .filter(|r| r.status != Status::Dead)
        .map(|r| {
            let rec = r.record;
            let state = if rec.state == HoldState::Held {
                "held"
            } else {
                "waiting"
            };
            (
                rec.holder.clone(),
                LockEventDto {
                    name: rec.name,
                    holder: rec.holder,
                    agent: rec.agent,
                    purpose: rec.purpose,
                    weight: rec.weight,
                    state: state.to_owned(),
                },
            )
        })
        .collect()
}

/// What changed between two looks at the holds: each began, changed or ended.
fn lock_changes(
    before: &BTreeMap<String, LockEventDto>,
    now: &BTreeMap<String, LockEventDto>,
) -> Vec<LockEventDto> {
    let mut out = Vec::new();
    for (holder, h) in now {
        if before.get(holder).is_none_or(|b| b.state != h.state) {
            out.push(LockEventDto { ..h.clone() });
        }
    }
    for (holder, b) in before {
        if !now.contains_key(holder) {
            out.push(LockEventDto {
                state: "released".to_owned(),
                ..b.clone()
            });
        }
    }
    out
}

pub async fn events(
    State(s): State<ApiState>,
    Query(q): Query<EventsQuery>,
    headers: HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let start = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or(q.since.clone())
        .and_then(|c| Cursor::from_str(&c).ok());
    let follow = Follow {
        store: s.store.clone(),
        scope: q.project.clone().map_or_else(Scope::all, Scope::project),
        filter: WatchFilter {
            track: q.track.clone(),
            ..WatchFilter::default()
        },
        cursor: start,
        ready: VecDeque::new(),
        poll: Duration::from_millis(q.poll_ms.unwrap_or(2_000).clamp(100, 10_000)),
        locks: s.tier0.as_ref().map(|t| t.locks.dir().to_path_buf()),
        holds: None,
    };
    let stream = futures::stream::unfold(follow, |mut f| async move {
        loop {
            match f.ready.pop_front() {
                Some(Item::Node(cursor, dto)) => {
                    let event = Event::default()
                        .id(cursor.to_string())
                        .event("node")
                        .json_data(&dto)
                        .unwrap_or_else(|_| Event::default().comment("unserialisable node"));
                    return Some((Ok(event), f));
                }
                // No id: a lock event is not replayed on reconnecting, since the
                // locks are read where they are, and the client reads them again.
                Some(Item::Lock(dto)) => {
                    let event = Event::default()
                        .event("lock")
                        .json_data(&dto)
                        .unwrap_or_else(|_| Event::default().comment("unserialisable lock"));
                    return Some((Ok(event), f));
                }
                None => {}
            }
            if let Some(dir) = &f.locks {
                let now = holds_in(dir);
                if let Some(before) = &f.holds {
                    f.ready
                        .extend(lock_changes(before, &now).into_iter().map(Item::Lock));
                }
                f.holds = Some(now);
                if !f.ready.is_empty() {
                    continue;
                }
            }
            if f.cursor.is_none() {
                match f.store.watch_head().await {
                    Ok(head) => f.cursor = Some(head),
                    Err(_) => {
                        tokio::time::sleep(f.poll).await;
                        continue;
                    }
                }
            }
            let since = f.cursor.clone().expect("set above");
            match next_events(&f, &since).await {
                Ok((events, after)) => {
                    let quiet = events.is_empty();
                    f.ready
                        .extend(events.into_iter().map(|(c, e)| Item::Node(c, e)));
                    f.cursor = Some(after);
                    if quiet {
                        tokio::time::sleep(f.poll).await;
                    }
                }
                // The graph down: wait, and look again from the same place.
                Err(_) => tokio::time::sleep(f.poll).await,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// The nodes written after `since`, each with the cursor just past it, and the
/// cursor past them all.
async fn next_events(
    f: &Follow,
    since: &Cursor,
) -> vybelog_graph::Result<(Vec<(Cursor, EventDto)>, Cursor)> {
    let page = f
        .store
        .watch(since, &f.scope, &f.filter, Budget::new(20_000))
        .await?;
    if page.items.is_empty() {
        return Ok((Vec::new(), page.cursor));
    }
    let ids: Vec<String> = page.items.iter().map(|w| w.id.clone()).collect();
    let mut context = f.store.watched_context(&ids).await?;
    let (from, base) = match since {
        Cursor::At(from) => (from.clone(), 0),
        Cursor::Within {
            from, delivered, ..
        } => (from.clone(), *delivered),
    };
    let to = match &page.cursor {
        Cursor::At(to) | Cursor::Within { to, .. } => to.clone(),
    };
    let n = page.items.len();
    let events = page
        .items
        .into_iter()
        .enumerate()
        .map(|(i, w)| {
            let c = context.remove(&w.id).unwrap_or_default();
            let cursor = if i + 1 == n {
                page.cursor.clone()
            } else {
                Cursor::Within {
                    from: from.clone(),
                    to: to.clone(),
                    delivered: base + i + 1,
                }
            };
            let dto = EventDto {
                id: w.id,
                kind: w.kind,
                writer: w.writer,
                project: w.project,
                written: w.written,
                text: w.text,
                track: c.track,
                mark: c.mark,
                edges: c
                    .edges
                    .into_iter()
                    .map(|(etype, to)| EdgeRef { etype, to })
                    .collect(),
            };
            (cursor, dto)
        })
        .collect();
    Ok((events, page.cursor))
}
