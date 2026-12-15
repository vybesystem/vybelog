//! Paging (docs/08 §4.2). A list is read whole, at most its read's window, at
//! the commit its first page was read at, and handed out a page at a time. The
//! cursor names that commit and the offset, so every page of one list reads the
//! same graph: a write between two pages neither repeats a row nor drops one.
//! The end of a window says what the window could not hold, as [`Bounded`] does:
//! `more_available`, and the ids fetched but withheld.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};

use vybelog_graph::GraphStore;
use vybelog_graph::budget::Bounded;

use super::ApiState;
use super::model::{ApiError, Page};

/// The most pinned commits kept open: each is a pool of two connections.
const KEPT: usize = 4;

/// Stores of pinned commits, newest last.
#[derive(Clone, Default)]
pub struct Pinned(Arc<Mutex<VecDeque<(String, GraphStore)>>>);

impl Pinned {
    /// The store of `commit`, opened once and kept among the last few.
    pub async fn store(&self, main: &GraphStore, commit: &str) -> Result<GraphStore, ApiError> {
        if let Some(s) = self
            .0
            .lock()
            .expect("pinned")
            .iter()
            .find(|(c, _)| c == commit)
        {
            return Ok(s.1.clone());
        }
        let store = main.at_commit(commit).await.map_err(ApiError::from)?;
        let mut kept = self.0.lock().expect("pinned");
        kept.push_back((commit.to_owned(), store.clone()));
        while kept.len() > KEPT {
            kept.pop_front();
        }
        Ok(store)
    }
}

/// `<commit>.<offset>`.
fn decode(cursor: &str) -> Result<(String, usize), ApiError> {
    let bad = || ApiError::bad(format!("{cursor:?} is not a cursor this API gave"));
    let (commit, offset) = cursor.split_once('.').ok_or_else(bad)?;
    Ok((commit.to_owned(), offset.parse().map_err(|_| bad())?))
}

/// The most rows a page holds.
pub const MAX_LIMIT: usize = 200;

/// One page of the list `read` returns, read at the cursor's commit, or at the
/// head for a first page.
pub async fn page<T, F, Fut>(
    state: &ApiState,
    cursor: Option<&str>,
    limit: Option<usize>,
    read: F,
) -> Result<Page<T>, ApiError>
where
    F: FnOnce(GraphStore) -> Fut,
    Fut: Future<Output = vybelog_graph::Result<Bounded<T>>>,
{
    let limit = limit.unwrap_or(100).clamp(1, MAX_LIMIT);
    let (commit, offset) = match cursor {
        Some(c) => decode(c)?,
        None => (state.store.head_commit().await?, 0),
    };
    let store = state.pinned.store(&state.store, &commit).await?;
    let all = read(store).await?;
    let total = all.items.len();
    let end = (offset + limit).min(total);
    let last = end >= total;
    Ok(Page {
        items: all.items.into_iter().skip(offset).take(limit).collect(),
        next: (!last).then(|| format!("{commit}.{end}")),
        more_available: last && (all.more_available || !all.elided_ids.is_empty()),
        withheld: if last { all.elided_ids } else { Vec::new() },
        at: commit,
    })
}

/// A whole list, already read, as a [`Bounded`] that withholds nothing.
pub fn whole<T>(items: Vec<T>) -> Bounded<T> {
    Bounded {
        items,
        elided_ids: Vec::new(),
        more_available: false,
    }
}
