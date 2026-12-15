//! The API's traversals and the explorer's other reads (docs/08 §4.4, §7.2): hops
//! out, a shortest path and impact, each one recursive query, kept to its depth
//! and node cap and saying what it left out; voided and bookkeeping edges are not
//! walked. A track's story in order, an edge with its voidings, and the tracks a
//! node was written on. Every test has a project of its own.

mod common;

use std::collections::BTreeSet;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn base() -> String {
    let store = common::store().await;
    common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await
}

async fn get(base: &str, path: &str) -> (u16, Value) {
    let r = reqwest::get(format!("{base}{path}")).await.expect("GET");
    let status = r.status().as_u16();
    (
        status,
        serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null),
    )
}

async fn ok(c: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(c, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

async fn claim(c: &Client, text: &str, links: Value) -> String {
    let out = ok(
        c,
        "remember",
        json!({"text": text, "config_name": "trav-cfg", "config_values": {"repo": "trav"}, "agent": "trav", "links": links}),
    )
    .await;
    common::id_in(&out, "clm")
}

async fn decision(c: &Client, text: &str, links: Value) -> String {
    let out = ok(
        c,
        "remember",
        json!({"kind": "decision", "text": text, "rationale": "r", "agent": "trav", "links": links}),
    )
    .await;
    common::id_in(&out, "dec")
}

/// The ids a traversal reached, with their depths.
fn reached(v: &Value) -> BTreeSet<(String, u64)> {
    v["nodes"]
        .as_array()
        .unwrap_or_else(|| panic!("no nodes in {v}"))
        .iter()
        .map(|n| {
            (
                n["id"].as_str().unwrap().to_owned(),
                n["depth"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// A small graph: a supports d; b derived-from a; q answered by d; e supports d,
/// then that edge voided; f contradicts b.
struct G {
    a: String,
    b: String,
    d: String,
    q: String,
    e: String,
    f: String,
}

async fn graph(c: &Client) -> G {
    let q = common::id_in(
        &ok(
            c,
            "remember",
            json!({"kind": "question", "text": "trav: which port?", "agent": "trav"}),
        )
        .await,
        "qst",
    );
    let a = claim(c, "trav: a, the stub listens on 9200", json!([])).await;
    let d = decision(
        c,
        "trav: d, use 9200",
        json!([{"edge": "answers", "to": q}]),
    )
    .await;
    ok(c, "link", json!({"edge": "supports", "from": a, "to": d})).await;
    let b = claim(
        c,
        "trav: b, the client dials 9200",
        json!([{"edge": "derived-from", "to": a}]),
    )
    .await;
    let e = claim(
        c,
        "trav: e, a mistaken support",
        json!([{"edge": "supports", "to": d}]),
    )
    .await;
    ok(
        c,
        "link",
        json!({"edge": "supports", "from": e, "to": d, "void": true, "reason": "asserted by mistake"}),
    )
    .await;
    let f = claim(
        c,
        "trav: f, the client dials 9100",
        json!([{"edge": "contradicts", "to": b, "reason": "they disagree"}]),
    )
    .await;
    G { a, b, d, q, e, f }
}

#[tokio::test]
async fn hops_keep_to_their_depth_and_cap_and_walk_neither_voided_nor_bookkeeping_edges() {
    let base = base().await;
    let p = "api-trav-hops";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    let g = graph(&c).await;

    let (status, one) = get(&base, &format!("/api/v1/nodes/{}/hops?depth=1", g.a)).await;
    assert_eq!(status, 200, "{one}");
    assert_eq!(
        reached(&one),
        BTreeSet::from([(g.a.clone(), 0), (g.d.clone(), 1), (g.b.clone(), 1)])
    );
    // No run or agent: produced-by and ran-as are bookkeeping.
    assert!(one["nodes"].to_string().find("run-").is_none(), "{one}");
    assert_eq!(one["cut"], false);

    let (_, two) = get(&base, &format!("/api/v1/nodes/{}/hops?depth=2", g.a)).await;
    let ids: BTreeSet<String> = reached(&two).into_iter().map(|(i, _)| i).collect();
    assert!(ids.contains(&g.q) && ids.contains(&g.f), "{two}");
    // e's support of d was voided: e is not reached through it.
    assert!(!ids.contains(&g.e), "{two}");
    // The edges among what was reached, for drawing it.
    assert!(
        two["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["src"] == g.f.as_str()
                && e["dst"] == g.b.as_str()
                && e["etype"] == "contradicts"),
        "{two}"
    );
    let labelled = two["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == g.d.as_str())
        .unwrap();
    assert_eq!(labelled["node_type"], "Decision");
    assert!(labelled["written"].as_str().is_some(), "{labelled}");

    // Out only, by type.
    let (_, out) = get(
        &base,
        &format!(
            "/api/v1/nodes/{}/hops?depth=2&direction=out&etypes=supports,answers",
            g.a
        ),
    )
    .await;
    assert_eq!(
        reached(&out),
        BTreeSet::from([(g.a.clone(), 0), (g.d.clone(), 1), (g.q.clone(), 2)])
    );

    // The cap keeps the nearest, and says how many there were.
    let (_, capped) = get(&base, &format!("/api/v1/nodes/{}/hops?depth=2&cap=2", g.a)).await;
    assert_eq!(capped["cut"], true, "{capped}");
    assert_eq!(capped["nodes"].as_array().unwrap().len(), 2);
    assert!(capped["reached"].as_u64().unwrap() > 2, "{capped}");

    // Bounded: depth past 3 is refused.
    let (status, _) = get(&base, &format!("/api/v1/nodes/{}/hops?depth=4", g.a)).await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_path_is_the_shortest_within_its_depth_and_impact_is_what_rests_on_a_node() {
    let base = base().await;
    let p = "api-trav-path";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    let g = graph(&c).await;

    // f contradicts b, b derived-from a, a supports d: three steps.
    let (status, path) = get(&base, &format!("/api/v1/path?from={}&to={}", g.f, g.d)).await;
    assert_eq!(status, 200, "{path}");
    assert_eq!(path["found"], true, "{path}");
    let steps: Vec<(String, String, bool)> = path["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["id"].as_str().unwrap().to_owned(),
                s["etype"].as_str().unwrap().to_owned(),
                s["forward"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        steps,
        vec![
            (g.b.clone(), "contradicts".into(), true),
            (g.a.clone(), "derived-from".into(), true),
            (g.d.clone(), "supports".into(), true),
        ]
    );
    let (_, short) = get(
        &base,
        &format!("/api/v1/path?from={}&to={}&max_depth=2", g.f, g.d),
    )
    .await;
    assert_eq!(short["found"], false, "{short}");
    // Only through the voided edge: no path.
    let (_, none) = get(
        &base,
        &format!("/api/v1/path?from={}&to={}&max_depth=1", g.e, g.d),
    )
    .await;
    assert_eq!(none["found"], false, "{none}");
    let (status, _) = get(
        &base,
        &format!("/api/v1/path?from={}&to={}&max_depth=7", g.f, g.d),
    )
    .await;
    assert_eq!(status, 400);

    // What rests on a: d, which it supports; b, derived from it; then q, which d answers.
    let (status, imp) = get(&base, &format!("/api/v1/nodes/{}/impact", g.a)).await;
    assert_eq!(status, 200, "{imp}");
    let r = reached(&imp);
    assert!(
        r.contains(&(g.d.clone(), 1))
            && r.contains(&(g.b.clone(), 1))
            && r.contains(&(g.q.clone(), 2)),
        "{imp}"
    );
    // f contradicts b, which is no resting on it.
    assert!(!r.iter().any(|(i, _)| *i == g.f), "{imp}");
    let (_, near) = get(&base, &format!("/api/v1/nodes/{}/impact?depth=1", g.a)).await;
    assert!(!reached(&near).iter().any(|(i, _)| *i == g.q), "{near}");
}

#[tokio::test]
async fn a_track_s_story_an_edge_s_voidings_and_a_node_s_tracks() {
    let base = base().await;
    let p = "api-trav-story";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "trav-track", "text": "## order\nDo it.", "rationale": "planned", "agent": "lead"}),
    )
    .await;
    let found = common::id_in(
        &ok(
            &c,
            "remember",
            json!({"text": "trav: found on the track", "config_name": "trav-cfg", "config_values": {"repo": "trav"},
                   "track": "trav-track", "agent": "worker"}),
        )
        .await,
        "clm",
    );
    ok(
        &c,
        "remember",
        json!({"kind": "handoff", "track": "trav-track", "text": "done; next: ship it", "config_name": "trav-cfg",
               "config_values": {"repo": "trav"}, "agent": "worker"}),
    )
    .await;
    let (status, story) = get(&base, &format!("/api/v1/story/trav-track?project={p}")).await;
    assert_eq!(status, 200, "{story}");
    let marks: Vec<String> = story["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            format!(
                "{}:{}",
                i["node_type"].as_str().unwrap(),
                i["mark"].as_str().unwrap_or("-")
            )
        })
        .collect();
    assert_eq!(
        marks,
        vec!["Decision:brief", "Claim:-", "Claim:handoff"],
        "{story}"
    );

    let (_, view) = get(&base, &format!("/api/v1/nodes/{found}?project={p}")).await;
    assert_eq!(view["tracks"], json!(["trav-track"]), "{view}");

    let g = graph(&c).await;
    let (status, edges) = get(
        &base,
        &format!("/api/v1/edges?src={}&dst={}&etype=supports", g.e, g.d),
    )
    .await;
    assert_eq!(status, 200, "{edges}");
    let e = &edges[0];
    assert_eq!(e["etype"], "supports");
    assert_eq!(e["voidings"][0]["reason"], "asserted by mistake", "{edges}");
    assert!(e["voidings"][0]["by"].as_str().is_some(), "{edges}");
    let (_, why) = get(
        &base,
        &format!("/api/v1/edges?src={}&dst={}&etype=contradicts", g.f, g.b),
    )
    .await;
    assert_eq!(why[0]["reason"], "they disagree", "{why}");
    assert_eq!(why[0]["voidings"], json!([]));
}
