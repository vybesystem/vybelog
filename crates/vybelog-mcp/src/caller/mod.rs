//! Who is calling, and which track they are in (docs/06 §2.3).
//!
//! Every tool call resolves one [`Caller`]. The parts that find things out are
//! [`declared`] (what the request itself declares), [`binding`] (a track the
//! caller bound by calling `resume`) and [`harness`] (the process at the other
//! end of the connection); this file composes them in the order the design
//! fixes.

use axum::http::request::Parts;
use vybelog_core::track::TrackName;
use vybelog_graph::routing::track_of_spawn;
use vybelog_graph::{GraphStore, Scope};
use vybelog_lock::ProcIdentity;

pub mod binding;
pub mod declared;
pub mod harness;
pub mod session;

pub use binding::Bindings;

/// Which rule decided the caller's track; written on the result line of every
/// write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSource {
    /// A `track` argument.
    Explicit,
    /// The request declares one (URL or header).
    Declared,
    /// The caller bound itself to one by calling `resume`.
    Bound,
    /// The caller's role is the spawn an open track's brief names, or the
    /// track's own name.
    Role,
    /// None.
    None,
}

impl TrackSource {
    /// The words the result line uses.
    pub fn as_str(self) -> &'static str {
        match self {
            TrackSource::Explicit => "given",
            TrackSource::Declared => "declared by the request",
            TrackSource::Bound => "bound by resume",
            TrackSource::Role => "matched to your role",
            TrackSource::None => "none",
        }
    }
}

/// The resolved caller.
#[derive(Debug, Clone)]
pub struct Caller {
    /// Who is writing.
    pub agent: String,
    /// The description the agent was spawned with, which is what a track is
    /// matched against: the half of `agent` before an `@`.
    pub role: String,
    /// Its track.
    pub track: Option<TrackName>,
    /// How the track was decided.
    pub track_source: TrackSource,
    /// The harness process at the other end of the connection, where found.
    pub harness: Option<ProcIdentity>,
}

/// What a call offers, before it is resolved.
#[derive(Debug, Clone, Copy)]
pub struct Offered<'a> {
    /// An explicit `agent` argument.
    pub agent: Option<&'a str>,
    /// An explicit `track` argument.
    pub track: Option<&'a str>,
    /// The request, where the transport gave it.
    pub parts: Option<&'a Parts>,
    /// The opencode session the request names in its `_meta`
    /// ([`session::opencode_session`]), offered by writes only: a read stays
    /// anonymous, as a Claude Code main session's does.
    pub session: Option<&'a str>,
    /// The server's `--agent-name`, the last resort.
    pub server_agent: &'a str,
}

impl Caller {
    /// Resolve the caller.
    ///
    /// The agent: an explicit argument, then what the request declares, then
    /// `opencode@<session>` where a write names an opencode session, then the
    /// server's name. The track: an explicit argument, then what the request
    /// declares, then the track the agent bound itself to, then the open track
    /// of this scope whose brief names the role as its spawn or that the role
    /// names exactly ([`track_of_role`]), then none. An explicit track that is
    /// not a valid name is refused, with the rule it broke.
    pub async fn resolve(
        offered: Offered<'_>,
        store: &GraphStore,
        scope: &Scope,
        bindings: &Bindings,
    ) -> Result<Caller, String> {
        let (declared_agent, declared_track) = match offered.parts {
            Some(parts) => declared::declared(parts),
            None => (None, None),
        };
        let nonblank = |v: Option<&str>| {
            v.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let named = nonblank(offered.agent).or_else(|| nonblank(declared_agent.as_deref()));
        let by_session = named.is_none() && offered.session.is_some();
        let agent = named
            .or_else(|| offered.session.map(session::agent_name))
            .unwrap_or_else(|| offered.server_agent.to_owned());
        // The role is the half before the id: `<role>@<id>` names its role
        // first, and an id's letters must not complete a track's key.
        let role = agent
            .rsplit_once('@')
            .map_or(agent.as_str(), |(role, _)| role)
            .to_owned();
        // Every caller that declared nothing shares the server's name, so that
        // name has no role to match: an open track `vybelog-mcp` (or
        // `vybelog`) would otherwise take in every anonymous call. A name made
        // from an opencode session is the same: its role, `opencode`, says
        // nothing about which track the session's agent works on.
        let anonymous = agent == offered.server_agent || by_session;

        let harness = match offered.parts {
            Some(parts) => harness::peer_process(parts).await,
            None => None,
        };
        let parse = |raw: &str| TrackName::parse(raw).map_err(|e| e.to_string());
        let (track, track_source) = if let Some(raw) = nonblank(offered.track) {
            (Some(parse(&raw)?), TrackSource::Explicit)
        } else if let Some(raw) = nonblank(declared_track.as_deref()) {
            (Some(parse(&raw)?), TrackSource::Declared)
        } else if let Some(bound) = bindings.get(&agent, harness.as_ref()) {
            (Some(bound), TrackSource::Bound)
        } else if anonymous {
            (None, TrackSource::None)
        } else {
            match track_of_role(store, scope, bindings, &role).await {
                Some(t) => (Some(t), TrackSource::Role),
                None => (None, TrackSource::None),
            }
        };
        Ok(Caller {
            agent,
            role,
            track,
            track_source,
            harness,
        })
    }
}

/// The open track of `scope` a role belongs to, or none.
///
/// A role belongs to a track when it is the one spawn the track's brief names
/// (`spawn:` in its `## profile`, docs/03 §3.12) or the track's own name,
/// exactly. A name that merely starts with a track's name does not: a short
/// generic track (`review`, `docs`) would take in every unrelated subagent
/// whose description began that way. The answer, including "none", is kept for
/// a few seconds ([`binding::ROLE_TTL`]); a failed read is not a failed call and
/// is not kept.
pub async fn track_of_role(
    store: &GraphStore,
    scope: &Scope,
    bindings: &Bindings,
    role: &str,
) -> Option<TrackName> {
    if role.is_empty() {
        return None;
    }
    let project = scope.project_name();
    if let Some(known) = bindings.role_track(project, role) {
        return known;
    }
    let found = match track_of_spawn(store, scope, role).await {
        Ok(Some(t)) => Some(t),
        Ok(None) => match store.open_tracks(scope).await {
            Ok(open) => open.into_iter().find(|t| t.as_str() == role),
            Err(_) => return None,
        },
        Err(_) => return None,
    };
    bindings.remember_role(project, role, found.clone());
    found
}
