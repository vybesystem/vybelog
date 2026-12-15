//! The track an agent bound itself to by calling `resume`
//! (docs/06 §4.2), and a short memory of which track a role belongs to.
//!
//! The server is rebuilt per request, so this lives behind an `Arc` in the
//! shared server state.
//!
//! A binding is keyed by the caller's name and the harness process it called
//! from, where one is known, so two clients that declare the same name do not
//! share one. It ends when its track is closed through this server, and after
//! [`BIND_IDLE`] without a call. The role cache holds the answer "which open
//! track does this role belong to" for [`ROLE_TTL`], including "none", so a
//! subagent's every call does not read the open tracks; a track opened, closed
//! or rewritten through this server clears it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use vybelog_core::track::TrackName;
use vybelog_lock::ProcIdentity;

/// How long a binding lives without a call that used it.
pub const BIND_IDLE: Duration = Duration::from_secs(6 * 60 * 60);
/// How long an answer about a role is believed.
pub const ROLE_TTL: Duration = Duration::from_secs(5);
/// Most bindings kept; the longest idle go first.
const MAX_BOUND: usize = 1_024;
/// Most role answers kept.
const MAX_ROLES: usize = 256;

/// A harness process, by the part of its identity that does not change.
type Harness = Option<(i32, u64)>;

fn harness_key(harness: Option<&ProcIdentity>) -> Harness {
    harness.map(|h| (h.pid, h.start_time))
}

#[derive(Debug)]
struct Bound {
    track: TrackName,
    used: Instant,
}

#[derive(Debug, Default)]
struct Inner {
    bound: HashMap<(String, Harness), Bound>,
    /// (project, role) to the track it was found to belong to, and when.
    roles: HashMap<(Option<String>, String), (Option<TrackName>, Instant)>,
}

/// Caller to bound track, and role to track.
#[derive(Debug, Default)]
pub struct Bindings {
    inner: Mutex<Inner>,
}

impl Bindings {
    /// Bind `agent`, calling from `harness`, to `track`, replacing any earlier
    /// binding of the same pair.
    pub fn bind(&self, agent: &str, harness: Option<&ProcIdentity>, track: TrackName) {
        self.bind_at(agent, harness_key(harness), track, Instant::now());
    }

    /// The track `agent` is bound to, which counts as a use.
    ///
    /// A caller whose harness is unknown matches the binding of that name made
    /// from any harness; a known harness matches its own, or one made while
    /// the harness was unknown.
    pub fn get(&self, agent: &str, harness: Option<&ProcIdentity>) -> Option<TrackName> {
        self.get_at(agent, harness_key(harness), Instant::now())
    }

    fn bind_at(&self, agent: &str, harness: Harness, track: TrackName, now: Instant) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner
            .bound
            .retain(|_, b| now.saturating_duration_since(b.used) < BIND_IDLE);
        if inner.bound.len() >= MAX_BOUND
            && let Some(oldest) = inner
                .bound
                .iter()
                .min_by_key(|(_, b)| b.used)
                .map(|(k, _)| k.clone())
        {
            inner.bound.remove(&oldest);
        }
        inner
            .bound
            .insert((agent.to_owned(), harness), Bound { track, used: now });
    }

    fn get_at(&self, agent: &str, harness: Harness, now: Instant) -> Option<TrackName> {
        let mut inner = self.inner.lock().ok()?;
        let key = match harness {
            Some(_) if inner.bound.contains_key(&(agent.to_owned(), harness)) => {
                (agent.to_owned(), harness)
            }
            Some(_) => (agent.to_owned(), None),
            None => inner
                .bound
                .iter()
                .filter(|((a, _), _)| a == agent)
                .max_by_key(|(_, b)| b.used)
                .map(|(k, _)| k.clone())?,
        };
        let bound = inner.bound.get_mut(&key)?;
        if now.saturating_duration_since(bound.used) >= BIND_IDLE {
            inner.bound.remove(&key);
            return None;
        }
        bound.used = now;
        Some(bound.track.clone())
    }

    /// A track was closed through this server: nobody stays bound to it, and
    /// no role answer is believed.
    pub fn track_closed(&self, track: &TrackName) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.bound.retain(|_, b| &b.track != track);
            inner.roles.clear();
        }
    }

    /// A track was opened or rewritten through this server: no role answer is
    /// believed.
    pub fn track_changed(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.roles.clear();
        }
    }

    /// What was found for `role` in `project` within [`ROLE_TTL`]: `Some(None)`
    /// is a remembered "no track".
    pub fn role_track(&self, project: Option<&str>, role: &str) -> Option<Option<TrackName>> {
        self.role_track_at(project, role, Instant::now())
    }

    /// Remember what was found for `role`.
    pub fn remember_role(&self, project: Option<&str>, role: &str, track: Option<TrackName>) {
        self.remember_role_at(project, role, track, Instant::now());
    }

    fn role_track_at(
        &self,
        project: Option<&str>,
        role: &str,
        now: Instant,
    ) -> Option<Option<TrackName>> {
        let inner = self.inner.lock().ok()?;
        let (track, at) = inner
            .roles
            .get(&(project.map(str::to_owned), role.to_owned()))?;
        (now.saturating_duration_since(*at) < ROLE_TTL).then(|| track.clone())
    }

    fn remember_role_at(
        &self,
        project: Option<&str>,
        role: &str,
        track: Option<TrackName>,
        now: Instant,
    ) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.roles.len() >= MAX_ROLES {
                inner.roles.clear();
            }
            inner
                .roles
                .insert((project.map(str::to_owned), role.to_owned()), (track, now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> TrackName {
        TrackName::parse(s).unwrap()
    }

    #[test]
    fn a_binding_belongs_to_its_name_and_its_harness() {
        let b = Bindings::default();
        let now = Instant::now();
        b.bind_at("a@1", Some((10, 1)), t("one"), now);
        assert_eq!(b.get_at("a@1", Some((10, 1)), now), Some(t("one")));
        assert_eq!(
            b.get_at("a@1", Some((11, 5)), now),
            None,
            "another client with the same name shares a binding"
        );
        // A caller whose harness cannot be found is the same name.
        assert_eq!(b.get_at("a@1", None, now), Some(t("one")));
        // One bound while the harness was unknown still serves a known one.
        b.bind_at("b@2", None, t("two"), now);
        assert_eq!(b.get_at("b@2", Some((10, 1)), now), Some(t("two")));
    }

    #[test]
    fn a_binding_ends_when_its_track_closes_and_when_it_goes_unused() {
        let b = Bindings::default();
        let now = Instant::now();
        b.bind_at("a@1", None, t("one"), now);
        b.bind_at("b@2", None, t("two"), now);
        b.track_closed(&t("one"));
        assert_eq!(b.get_at("a@1", None, now), None);
        assert_eq!(b.get_at("b@2", None, now), Some(t("two")));

        // Used, it lasts; unused for the idle time, it is gone.
        let almost = now + BIND_IDLE - Duration::from_secs(1);
        assert_eq!(b.get_at("b@2", None, almost), Some(t("two")));
        let later = almost + BIND_IDLE - Duration::from_secs(1);
        assert_eq!(b.get_at("b@2", None, later), Some(t("two")));
        let gone = later + BIND_IDLE;
        assert_eq!(b.get_at("b@2", None, gone), None);
    }

    #[test]
    fn a_role_answer_is_short_lived_and_cleared_by_a_track_change() {
        let b = Bindings::default();
        let now = Instant::now();
        b.remember_role_at(Some("p"), "review", None, now);
        b.remember_role_at(Some("p"), "docs", Some(t("docs")), now);
        assert_eq!(b.role_track_at(Some("p"), "review", now), Some(None));
        assert_eq!(b.role_track_at(Some("q"), "review", now), None);
        let soon = now + ROLE_TTL - Duration::from_millis(1);
        assert_eq!(
            b.role_track_at(Some("p"), "docs", soon),
            Some(Some(t("docs")))
        );
        assert_eq!(b.role_track_at(Some("p"), "docs", now + ROLE_TTL), None);
        b.track_changed();
        assert_eq!(b.role_track_at(Some("p"), "review", now), None);
    }
}
