//! Answers kept until the graph changes.
//!
//! A few reads cost tens to hundreds of milliseconds and are asked far more
//! often than the graph is written: the open tracks and their notes, which
//! every call that works out its caller's track reads, and the counts
//! `/api/v1/status` gives the mod's band every few seconds. Their answers
//! depend on nothing but the graph, so each is kept under the graph's version
//! and given again until the version changes.
//!
//! The version is `DOLT_HASHOF_DB()`, the hash of the working set a read
//! sees. Every write changes it, committed or not and from whatever process
//! wrote it, so a write invalidates everything kept without telling anyone;
//! and it is a hash of the content, so an answer kept under it is the answer
//! the read would give now. Nothing here is stored in the graph.

use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use crate::error::Result;
use crate::store::GraphStore;

/// The answers kept for one store, all under one version of the graph.
#[derive(Default)]
pub(crate) struct Memo {
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    version: String,
    answers: HashMap<String, Arc<dyn Any + Send + Sync>>,
}

impl std::fmt::Debug for Memo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memo").finish_non_exhaustive()
    }
}

impl Memo {
    /// The answer kept under `key` at `version`, if there is one of type `T`.
    fn get<T: Clone + 'static>(&self, version: &str, key: &str) -> Option<T> {
        let kept = self.kept.lock().expect("memo");
        if kept.version != version {
            return None;
        }
        kept.answers.get(key)?.downcast_ref::<T>().cloned()
    }

    /// Keep `answer` under `key` at `version`; what was kept under another
    /// version is dropped.
    fn put<T: Send + Sync + 'static>(&self, version: &str, key: String, answer: T) {
        let mut kept = self.kept.lock().expect("memo");
        if kept.version != version {
            kept.version = version.to_owned();
            kept.answers.clear();
        }
        kept.answers.insert(key, Arc::new(answer));
    }
}

impl GraphStore {
    /// The graph's version: a hash of everything a read sees, which every
    /// write changes.
    pub async fn version(&self) -> Result<String> {
        let (version,): (String,) = sqlx::query_as("SELECT DOLT_HASHOF_DB()")
            .fetch_one(self.pool())
            .await?;
        Ok(version)
    }

    /// What `read` answers, kept under `key` until the graph changes. `key`
    /// names the read and everything it was asked with; `read` must depend
    /// on nothing but the graph.
    pub async fn remembered<T, F, Fut>(&self, key: String, read: F) -> Result<T>
    where
        T: Clone + Send + Sync + 'static,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let version = self.version().await?;
        if let Some(answer) = self.memo().get(&version, &key) {
            return Ok(answer);
        }
        let answer = read().await?;
        // Kept only when nothing was written while it was read: an answer
        // read across a write is the answer of neither version.
        if self.version().await? == version {
            self.memo().put(&version, key, answer.clone());
        }
        Ok(answer)
    }
}
