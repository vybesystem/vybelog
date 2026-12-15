//! Tracks and handoffs as first-class (docs/06 §3), seen by a client with no
//! hooks. The two failures that began it are the first two tests: a search
//! for one track's STATE note returned another track's, and a role spelt a
//! little differently was not found.
//!
//! Every test uses a project of its own, because the tests share a database.

mod common;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn project(name: &str) -> Client {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await;
    common::client(&format!("{base}/mcp/{name}")).await
}

/// A call that must succeed.
async fn ok(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

/// A call that must be refused.
async fn refused(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(failed, "{tool} was not refused: {out}");
    out
}

async fn brief(client: &Client, track: &str, text: &str) -> String {
    let out = ok(
        client,
        "remember",
        json!({"kind": "brief", "track": track, "text": text, "rationale": "the plan",
               "agent": "coordinator"}),
    )
    .await;
    common::id_in(&out, "dec")
}

/// A brief whose `## profile` names the one subagent that works the track.
async fn brief_spawning(client: &Client, track: &str, spawn: &str) -> String {
    brief(
        client,
        track,
        &format!("Brief for {track}.\n\n## profile\nspawn: {spawn}\n"),
    )
    .await
}

fn handoff_args(agent: &str, track: Option<&str>, text: &str) -> Value {
    let mut args = json!({"kind": "handoff", "text": text, "agent": agent,
        "config_name": "repo-main", "config_values": {"repo": "demo", "commit": "abc123"}});
    if let Some(t) = track {
        args["track"] = json!(t);
    }
    args
}

async fn handoff(
    client: &Client,
    agent: &str,
    track: Option<&str>,
    text: &str,
) -> (String, String) {
    let out = ok(client, "remember", handoff_args(agent, track, text)).await;
    (common::id_in(&out, "clm"), out)
}

async fn tracks(client: &Client, track: Option<&str>) -> String {
    let mut args = json!({"query": "tracks"});
    if let Some(t) = track {
        args["track"] = json!(t);
    }
    ok(client, "recall", args).await
}

/// `believe("STATE SC-5c-4")` finds the note of the track that merely mentions
/// SC-5c-4, ahead of the track's own; the track-keyed reads cannot.
#[tokio::test]
async fn one_tracks_state_note_is_not_taken_for_anothers() {
    let c = project("tracks-wrong-note").await;
    brief_spawning(&c, "schema/sc5c4", "schema-sc5c4-erasure").await;
    brief_spawning(&c, "schema/sc5c5", "schema-sc5c5-wipe").await;
    let (h4, _) = handoff(
        &c,
        "schema-sc5c4-erasure@a1",
        None,
        "STATE SC-5c-4: the erasure keys are done and tested",
    )
    .await;
    // Written later, and it quotes the other track's name.
    let (h5, _) = handoff(
        &c,
        "schema-sc5c5-wipe@a2",
        None,
        "STATE SC-5c-5: starts from STATE SC-5c-4 as it stands, wipe not done",
    )
    .await;

    // The old read, by text: the wrong track's note comes first.
    let by_text = ok(
        &c,
        "recall",
        json!({"query": "believe", "subject": "STATE SC-5c-4"}),
    )
    .await;
    let first = by_text.lines().next().unwrap();
    assert!(
        first.contains(&h5),
        "the old failure is gone from the text search: {by_text}"
    );
    assert!(by_text.contains(&h4));

    // Narrowed to the track: only its own.
    let narrowed = ok(
        &c,
        "recall",
        json!({"query": "believe", "subject": "STATE SC-5c-4", "track": "schema/sc5c4"}),
    )
    .await;
    assert!(
        narrowed.contains(&h4) && !narrowed.contains(&h5),
        "{narrowed}"
    );

    // And the track's own history never holds the other's.
    let history = tracks(&c, Some("schema/sc5c4")).await;
    assert!(history.contains(&h4) && !history.contains(&h5), "{history}");
    assert!(history.contains(&format!("handoff {h4}")), "{history}");
}

/// An agent whose description is spelt differently from its track still
/// writes to it, is listed in it, and is found by `by_agent`.
#[tokio::test]
async fn a_role_spelt_differently_still_belongs_to_its_track() {
    let c = project("tracks-role-name").await;
    brief_spawning(&c, "schema-sc5c-1", "Schema: SC5c1 erasure keys").await;
    let (h, out) = handoff(
        &c,
        "schema-sc5c1-erasure-keys@a96",
        None,
        "STATE: erasure keys wrapped, tests green",
    )
    .await;
    assert!(
        out.contains("track schema-sc5c-1 (matched to your role)"),
        "{out}"
    );

    let history = tracks(&c, Some("schema-sc5c-1")).await;
    assert!(history.contains(&h), "{history}");

    let found = ok(
        &c,
        "recall",
        json!({"query": "by_agent", "agent": "schema-sc5c-1"}),
    )
    .await;
    assert!(found.contains(&h), "by_agent missed the role: {found}");

    // Not the spawn the brief names: another agent, in no track unless it says.
    let out = refused(
        &c,
        "remember",
        handoff_args("schema-sc5c1b-remove@a97", None, "STATE: other"),
    )
    .await;
    assert!(out.contains("pass `track`"), "{out}");
    let (other, _) = handoff(
        &c,
        "schema-sc5c1b-remove@a97",
        Some("schema-sc5c-1"),
        "STATE: other",
    )
    .await;
    let found = ok(
        &c,
        "recall",
        json!({"query": "by_agent", "agent": "schema-sc5c-1"}),
    )
    .await;
    assert!(!found.contains(&other), "{found}");
}

#[tokio::test]
async fn the_second_handoff_supersedes_the_first_and_voiding_makes_both_stand() {
    let c = project("tracks-handoffs").await;
    brief_spawning(&c, "pay", "pay work").await;
    let (h1, _) = handoff(&c, "pay-work@a1", None, "STATE round one: parser done").await;
    let (h2, out) = handoff(&c, "pay-work@a2", None, "STATE round two: writer done").await;
    assert!(
        out.contains(&format!("superseded {h1} (next handoff: track pay)")),
        "{out}"
    );

    let believed = ok(
        &c,
        "recall",
        json!({"query": "believe", "subject": "STATE round"}),
    )
    .await;
    assert!(
        believed.contains(&h2) && !believed.contains(&h1),
        "{believed}"
    );

    let listing = tracks(&c, None).await;
    assert!(
        listing.contains(&format!("handoff {h2}")) && !listing.contains("fork"),
        "{listing}"
    );

    ok(
        &c,
        "link",
        json!({"edge": "supersedes", "from": h2, "to": h1, "void": true,
               "reason": "the first was not replaced", "agent": "coordinator"}),
    )
    .await;
    let listing = tracks(&c, None).await;
    assert!(listing.contains("2 handoffs stand"), "{listing}");
    let history = tracks(&c, Some("pay")).await;
    assert!(history.contains("2 handoffs stand"), "{history}");
}

#[tokio::test]
async fn rebrief_close_and_reopen() {
    let c = project("tracks-lifecycle").await;
    let b1 = brief(&c, "ops", "First brief.").await;
    let out = ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "ops", "text": "Second brief.", "rationale": "scope grew",
               "agent": "coordinator"}),
    )
    .await;
    let b2 = common::id_in(&out, "dec");
    assert!(
        out.contains(&format!("superseded {b1} (rebriefed: track ops)")),
        "{out}"
    );
    assert!(tracks(&c, None).await.contains(&format!("brief {b2}")));

    // A close needs its reason, and the track to be open.
    let out = refused(
        &c,
        "remember",
        json!({"kind": "close", "track": "ops", "text": "done"}),
    )
    .await;
    assert!(out.contains("rationale"), "{out}");
    let out = ok(
        &c,
        "remember",
        json!({"kind": "close", "track": "ops", "text": "Track done.", "rationale": "shipped",
               "agent": "coordinator"}),
    )
    .await;
    let close = common::id_in(&out, "dec");
    assert!(
        !tracks(&c, None).await.contains("ops"),
        "a closed track is listed as open"
    );
    assert!(tracks(&c, Some("ops")).await.contains("closed by"));

    // A handoff to a closed track is refused, naming the closing.
    let out = refused(
        &c,
        "remember",
        handoff_args("ops-x@a1", Some("ops"), "STATE late"),
    )
    .await;
    assert!(out.contains(&close) && out.contains("brief"), "{out}");
    let out = refused(
        &c,
        "remember",
        json!({"kind": "close", "track": "ops", "text": "again", "rationale": "r"}),
    )
    .await;
    assert!(out.contains("closed"), "{out}");

    // A brief reopens it.
    let out = ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "ops", "text": "Third brief.", "rationale": "reopened",
               "agent": "coordinator"}),
    )
    .await;
    assert!(out.contains("reopens"), "{out}");
    assert!(tracks(&c, None).await.contains("ops"));
    ok(
        &c,
        "remember",
        handoff_args("ops-x@a1", Some("ops"), "STATE again"),
    )
    .await;
}

#[tokio::test]
async fn a_handoff_needs_a_briefed_track_a_configuration_and_a_track() {
    let c = project("tracks-refusals").await;
    let out = refused(
        &c,
        "remember",
        handoff_args("x@a1", Some("never-briefed"), "STATE"),
    )
    .await;
    assert!(
        out.contains("never-briefed") && out.contains("brief"),
        "{out}"
    );

    brief(&c, "known", "Brief.").await;
    let out = refused(
        &c,
        "remember",
        json!({"kind": "handoff", "track": "known", "text": "STATE", "agent": "x@a1"}),
    )
    .await;
    assert!(out.contains("configuration"), "{out}");

    // A main session is never matched to a track by its role.
    let out = refused(&c, "remember", handoff_args("main@abc", None, "STATE main")).await;
    assert!(out.contains("pass `track`"), "{out}");

    // A brief names its track.
    let out = refused(
        &c,
        "remember",
        json!({"kind": "brief", "text": "no track", "rationale": "r", "agent": "main@abc"}),
    )
    .await;
    assert!(out.contains("pass `track`"), "{out}");
}

/// Every caller that names no one shares the server's name, so a track named
/// like the server took in every anonymous write; and the id half of
/// `<role>@<id>` could finish a track's key that the role alone does not.
#[tokio::test]
async fn neither_the_servers_name_nor_an_id_is_a_role() {
    let c = project("tracks-anonymous").await;
    brief(&c, "mcp-tests", "Named like the server.").await;
    let mut anonymous = handoff_args("x", None, "STATE anonymous");
    anonymous.as_object_mut().unwrap().remove("agent");
    let out = refused(&c, "remember", anonymous).await;
    assert!(out.contains("pass `track`"), "{out}");

    brief(&c, "ab-c1", "A key the id would complete.").await;
    let out = refused(&c, "remember", handoff_args("ab@c1", None, "STATE id")).await;
    assert!(out.contains("pass `track`"), "{out}");
    let (_, out) = handoff(&c, "ab-c1@z9", None, "STATE role").await;
    assert!(out.contains("track ab-c1 (matched to your role)"), "{out}");
}

/// A role binding to the open track whose name it starts with would let a short
/// generic track name take in unrelated subagents' writes, so a role binds to the track whose brief names it as the spawn, or whose name it is.
#[tokio::test]
async fn a_role_binds_only_to_the_spawn_a_brief_names_or_the_tracks_own_name() {
    let c = project("tracks-exact").await;
    brief(&c, "review", "A generic name.").await;
    brief(&c, "docs", "Another.").await;
    brief_spawning(&c, "schema/sc5c1", "schema-sc5c1-erasure-keys").await;
    brief_spawning(&c, "schema", "schema-parent").await;

    // Starting with a track's name is not enough, in a role or in a spawn.
    for agent in ["review-the-parser@a1", "docs-update@a2", "schema-other@a3"] {
        let out = refused(&c, "remember", handoff_args(agent, None, "STATE x")).await;
        assert!(out.contains("pass `track`"), "{agent}: {out}");
    }
    // The track's own name, and the spawn the brief names.
    let (_, out) = handoff(&c, "review@a4", None, "STATE own name").await;
    assert!(out.contains("track review (matched to your role)"), "{out}");
    let (_, out) = handoff(&c, "schema-sc5c1-erasure-keys@a5", None, "STATE spawn").await;
    assert!(
        out.contains("track schema/sc5c1 (matched to your role)"),
        "{out}"
    );
    let (_, out) = handoff(&c, "schema-parent@a6", None, "STATE parent").await;
    assert!(out.contains("track schema (matched to your role)"), "{out}");

    // A spawn that two open tracks name belongs to neither.
    brief_spawning(&c, "twin-one", "twin worker").await;
    brief_spawning(&c, "twin-two", "twin worker").await;
    let out = refused(
        &c,
        "remember",
        handoff_args("twin-worker@a7", None, "STATE"),
    )
    .await;
    assert!(out.contains("pass `track`"), "{out}");
}

/// A role's answer is kept for seconds, so opening or closing a track through
/// the server must clear it, or an agent would be told "no track" after its
/// track opened, and "track X" after it closed. Likewise a binding made by
/// `resume` ends with its track.
#[tokio::test]
async fn opening_or_closing_a_track_is_seen_at_once() {
    let c = project("tracks-cache").await;
    // Asked before the track exists: the answer "none" is remembered.
    let out = refused(&c, "remember", handoff_args("late@a1", None, "STATE")).await;
    assert!(out.contains("pass `track`"), "{out}");
    brief(&c, "late", "Opened now.").await;
    let (_, out) = handoff(&c, "late@a1", None, "STATE after the opening").await;
    assert!(out.contains("track late (matched to your role)"), "{out}");

    // An agent that resumed a track is bound to it, whatever it is called.
    brief(&c, "bound", "Bound.").await;
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "bound", "agent": "stray@b1"}),
    )
    .await;
    assert!(out.contains("you are bound to track bound"), "{out}");
    let (_, out) = handoff(&c, "stray@b1", None, "STATE bound").await;
    assert!(out.contains("track bound (bound by resume)"), "{out}");

    for track in ["late", "bound"] {
        ok(
            &c,
            "remember",
            json!({"kind": "close", "track": track, "text": "Done.", "rationale": "shipped",
                   "agent": "coordinator"}),
        )
        .await;
    }
    // Neither the role's answer nor the binding survives the close: the
    // writes find no track, rather than a closed one.
    for agent in ["late@a1", "stray@b1"] {
        let out = refused(&c, "remember", handoff_args(agent, None, "STATE after")).await;
        assert!(out.contains("pass `track`"), "{agent}: {out}");
    }
}

#[tokio::test]
async fn marked_sections_are_named_and_a_listing_is_bounded() {
    let c = project("tracks-listing").await;
    let b = brief(
        &c,
        "alpha",
        "Do the thing.\n## Constraints\nno force push\n## Order\n1. a\n## Not yours\nthe other crate",
    )
    .await;
    let history = tracks(&c, Some("alpha")).await;
    assert!(
        history.contains(&format!(
            "brief {b} (sections: constraints, order, not-yours)"
        )),
        "{history}"
    );

    for i in 0..12 {
        let t = format!("listing-track-{i:02}");
        brief(&c, &t, &format!("Brief {i}. {}", "x".repeat(200))).await;
        handoff(
            &c,
            "someone@a1",
            Some(&t),
            &format!("STATE {i}: {}", "y".repeat(150)),
        )
        .await;
    }
    let all = tracks(&c, None).await;
    assert!(all.contains("13 open track(s)"), "{all}");
    let small = ok(&c, "recall", json!({"query": "tracks", "max_tokens": 100})).await;
    assert!(
        small.contains("withheld"),
        "a cut listing names what it left out: {small}"
    );
    assert!(small.contains("listing-track-"), "{small}");
}

#[tokio::test]
async fn watch_can_be_narrowed_to_a_track() {
    let c = project("tracks-watch").await;
    let start = ok(&c, "recall", json!({"query": "watch"})).await;
    let cursor = start.lines().next().unwrap()["cursor ".len()..].to_string();
    brief_spawning(&c, "west", "west a").await;
    brief_spawning(&c, "east", "east a").await;
    let (hw, _) = handoff(&c, "west-a@a1", None, "STATE west side").await;
    let (he, _) = handoff(&c, "east-a@a1", None, "STATE east side").await;
    let out = ok(
        &c,
        "recall",
        json!({"query": "watch", "since": cursor, "track": "west"}),
    )
    .await;
    assert!(out.contains(&hw) && !out.contains(&he), "{out}");
}
