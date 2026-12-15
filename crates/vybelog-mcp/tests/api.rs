//! The JSON API beside `/mcp` (docs/08 §4): its reads return what the tools'
//! reads return, as rows; its lists page through one pinned commit, so a write
//! between two pages neither repeats nor drops a row; it refuses a request whose
//! `Host` is not loopback and any request a web page makes; and its event stream
//! resumes from `Last-Event-ID`, losing and repeating nothing. Every test has a
//! project of its own.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn base() -> String {
    let store = common::store().await;
    common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await
}

async fn ok(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

async fn claim(c: &Client, text: &str) -> String {
    let out = ok(
        c,
        "remember",
        json!({"text": text, "config_name": "api-cfg", "config_values": {"repo": "api"}, "agent": "api-tests"}),
    )
    .await;
    common::id_in(&out, "clm")
}

async fn get(base: &str, path: &str) -> (u16, Value) {
    let r = reqwest::get(format!("{base}{path}")).await.expect("GET");
    let status = r.status().as_u16();
    let body = r.bytes().await.expect("a body");
    (
        status,
        serde_json::from_slice(&body).unwrap_or_else(|_| json!(String::from_utf8_lossy(&body))),
    )
}

/// Every `xxx-<12 hex>` id in a tool's text.
fn ids_in(text: &str) -> BTreeSet<String> {
    let b = text.as_bytes();
    let mut out = BTreeSet::new();
    for i in 0..b.len().saturating_sub(15) {
        let s = &b[i..i + 16];
        let edge = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let after = b.get(i + 16).is_none_or(|c| !c.is_ascii_alphanumeric());
        if edge
            && after
            && s[..3].iter().all(u8::is_ascii_lowercase)
            && s[3] == b'-'
            && s[4..]
                .iter()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
        {
            out.insert(String::from_utf8_lossy(s).into_owned());
        }
    }
    out
}

fn item_ids(page: &Value, key: &str) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("no items in {page}"))
        .iter()
        .map(|i| i[key].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn search_reads_what_believe_reads_and_pages_through_a_write_without_repeats() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-search")).await;
    for n in 0..7 {
        claim(&c, &format!("apisearch finding number {n}")).await;
    }
    let told = ok(
        &c,
        "recall",
        json!({"query": "believe", "subject": "apisearch", "max_tokens": 20000}),
    )
    .await;
    let told = ids_in(&told);
    assert_eq!(told.len(), 7, "{told:?}");

    let (status, first) = get(
        &base,
        "/api/v1/search?project=api-search&q=apisearch&limit=3",
    )
    .await;
    assert_eq!(status, 200, "{first}");
    let mut seen = item_ids(&first, "id");
    assert_eq!(seen.len(), 3);
    // A write between two pages: the pages are of the commit the first was read at.
    let late = claim(&c, "apisearch finding written between pages").await;
    let mut next = first["next"].as_str().map(str::to_owned);
    while let Some(cursor) = next {
        let (status, page) = get(
            &base,
            &format!("/api/v1/search?project=api-search&q=apisearch&limit=3&cursor={cursor}"),
        )
        .await;
        assert_eq!(status, 200, "{page}");
        seen.extend(item_ids(&page, "id"));
        next = page["next"].as_str().map(str::to_owned);
        assert_eq!(page["at"], first["at"], "every page reads the same commit");
    }
    let unique: BTreeSet<String> = seen.iter().cloned().collect();
    assert_eq!(unique.len(), seen.len(), "a row was repeated: {seen:?}");
    assert_eq!(unique, told, "the pages hold exactly what believe told");
    assert!(!unique.contains(&late));

    let (_, fresh) = get(
        &base,
        "/api/v1/search?project=api-search&q=apisearch&limit=50",
    )
    .await;
    assert_eq!(item_ids(&fresh, "id").len(), 8);
    assert!(fresh["next"].is_null());
}

#[tokio::test]
async fn a_node_reads_what_recall_node_reads_grouped_by_edge() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-node")).await;
    let old = claim(&c, "apinode: the stub listens on 9100").await;
    let new = ok(
        &c,
        "remember",
        json!({"text": "apinode: the stub listens on 9200", "config_name": "api-cfg",
               "config_values": {"repo": "api"}, "agent": "api-tests",
               "links": [{"edge": "supersedes", "to": old, "reason": "moved"}]}),
    )
    .await;
    let new = common::id_in(&new, "clm");
    let dec = ok(
        &c,
        "remember",
        json!({"kind": "decision", "text": "apinode: use 9200", "rationale": "it is free", "agent": "api-tests"}),
    )
    .await;
    let dec = common::id_in(&dec, "dec");
    // `supports` runs claim -> decision.
    ok(
        &c,
        "link",
        json!({"edge": "supports", "from": new, "to": dec}),
    )
    .await;
    let told = ok(
        &c,
        "recall",
        json!({"query": "node", "node_id": new, "max_tokens": 20000}),
    )
    .await;

    let (status, node) = get(&base, &format!("/api/v1/nodes/{new}?project=api-node")).await;
    assert_eq!(status, 200, "{node}");
    assert_eq!(node["node"]["id"], new);
    let mut listed = BTreeSet::new();
    for g in node["groups"].as_array().unwrap() {
        let items = g["items"].as_array().unwrap();
        assert_eq!(g["count"].as_u64().unwrap() as usize, items.len(), "{g}");
        for i in items {
            listed.insert(i["other"]["id"].as_str().unwrap().to_owned());
        }
    }
    let mut told = ids_in(&told);
    told.remove(&new);
    assert_eq!(listed, told, "{node}");
    let supersedes = node["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["etype"] == "supersedes" && g["direction"] == "out")
        .expect("a supersedes group");
    assert_eq!(supersedes["items"][0]["reason"], "moved");

    let (status, history) = get(&base, &format!("/api/v1/nodes/{old}/history")).await;
    assert_eq!(status, 200, "{history}");
    assert_eq!(history["items"][0]["newer_id"], new);
    assert_eq!(history["items"][0]["older_id"], old);
}

#[tokio::test]
async fn an_ow_number_resolves_as_recall_resolves_it() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-owed")).await;
    let out = ok(
        &c,
        "remember",
        json!({"kind": "owed", "text": "apiowed: drop the shim", "config_values": {"areas": "api"},
               "agent": "api-tests"}),
    )
    .await;
    let ow = out
        .split_whitespace()
        .find(|w| w.starts_with("OW-"))
        .expect("an OW id")
        .to_owned();
    let (status, node) = get(&base, &format!("/api/v1/nodes/{ow}?project=api-owed")).await;
    assert_eq!(status, 200, "{node}");
    assert!(
        node["node"]["id"].as_str().unwrap().starts_with("clm-"),
        "{node}"
    );
    let (status, owed) = get(&base, "/api/v1/owed?project=api-owed").await;
    assert_eq!(status, 200, "{owed}");
    assert_eq!(owed["items"][0]["text"], "apiowed: drop the shim");
    assert_eq!(owed["items"][0]["state"], "open");
}

#[tokio::test]
async fn an_id_prefix_finds_the_nodes_it_begins() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-prefix")).await;
    let id = claim(&c, "apiprefix: a node the finder looks for").await;
    let other = common::client(&format!("{base}/mcp/api-prefix-other")).await;
    let elsewhere = claim(&other, "apiprefix: a node of another project").await;

    // Six characters of a 16-character id, as a person types them.
    let (status, found) = get(
        &base,
        &format!("/api/v1/nodes?project=api-prefix&prefix={}", &id[..6]),
    )
    .await;
    assert_eq!(status, 200, "{found}");
    let ids = item_ids(&found, "id");
    assert!(ids.contains(&id), "{found}");
    assert!(!ids.contains(&elsewhere), "the project bounds it: {found}");
    assert!(ids.iter().all(|i| i.starts_with(&id[..6])), "{found}");
    let mine = &found["items"][ids.iter().position(|i| *i == id).unwrap()];
    assert_eq!(mine["node_type"], "Claim");
    assert!(
        mine["label"].as_str().unwrap().contains("apiprefix"),
        "{mine}"
    );

    // The whole id finds exactly it; a wildcard is a character, not a pattern.
    let (_, exact) = get(&base, &format!("/api/v1/nodes?prefix={id}")).await;
    assert_eq!(item_ids(&exact, "id"), vec![id.clone()]);
    let (status, none) = get(&base, "/api/v1/nodes?prefix=clm-%25").await;
    assert_eq!(status, 200, "{none}");
    assert!(item_ids(&none, "id").is_empty(), "{none}");

    // Bounded: `limit` rows, and it says there are more.
    let (_, one) = get(&base, "/api/v1/nodes?prefix=clm-&limit=1").await;
    assert_eq!(item_ids(&one, "id").len(), 1);
    assert_eq!(one["more_available"], true, "{one}");

    let (status, _) = get(&base, "/api/v1/nodes?prefix=").await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn the_inbox_holds_what_needs_a_person() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-inbox")).await;
    ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "api-inbox-t", "text": "## constraints\nStay in scope.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    let open = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "apiinbox: which port?", "agent": "a1"}),
    )
    .await;
    let open = common::id_in(&open, "qst");
    let shut = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "apiinbox: which host?", "agent": "a1"}),
    )
    .await;
    let shut = common::id_in(&shut, "qst");
    ok(
        &c,
        "remember",
        json!({"kind": "decision", "text": "apiinbox: localhost", "rationale": "loopback only",
               "agent": "coordinator", "links": [{"edge": "answers", "to": shut}]}),
    )
    .await;
    let directive = ok(
        &c,
        "remember",
        json!({"kind": "directive", "track": "api-inbox-t", "text": "apiinbox: pause and re-read the brief",
               "rationale": "the plan changed", "agent": "coordinator"}),
    )
    .await;
    let directive = common::id_in(&directive, "dec");

    let (status, inbox) = get(&base, "/api/v1/inbox?project=api-inbox").await;
    assert_eq!(status, 200, "{inbox}");
    let questions = item_ids(&inbox["questions"], "id");
    assert!(questions.contains(&open), "{inbox}");
    assert!(
        !questions.contains(&shut),
        "an answered question is not open: {inbox}"
    );
    let directives = inbox["directives"].as_array().unwrap();
    assert!(
        directives
            .iter()
            .any(|d| d["id"] == directive && d["track"] == "api-inbox-t"),
        "{inbox}"
    );

    let (_, status_line) = get(&base, "/api/v1/status?project=api-inbox").await;
    assert_eq!(status_line["open_questions"], 1, "{status_line}");
    assert_eq!(status_line["ready"], true, "{status_line}");
}

#[tokio::test]
async fn tracks_read_their_brief_handoffs_and_directives() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-tracks")).await;
    ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "api-tracks-t", "text": "## constraints\nStay in scope.\n\n## profile\nspawn: apitracks build the parser",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    ok(
        &c,
        "remember",
        json!({"kind": "handoff", "track": "api-tracks-t", "text": "apitracks: parser half done",
               "config_name": "repo-main", "config_values": {"repo": "demo", "commit": "abc123"}, "agent": "w1"}),
    )
    .await;
    let (status, tracks) = get(&base, "/api/v1/tracks?project=api-tracks").await;
    assert_eq!(status, 200, "{tracks}");
    assert!(
        item_ids(&tracks, "name").contains(&"api-tracks-t".to_owned()),
        "{tracks}"
    );
    let (status, track) = get(&base, "/api/v1/tracks/api-tracks-t?project=api-tracks").await;
    assert_eq!(status, 200, "{track}");
    assert_eq!(track["open"], true);
    assert_eq!(track["handoffs"][0]["text"], "apitracks: parser half done");
    assert!(
        track["sections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "constraints"),
        "{track}"
    );

    // An agent's track resolves as a write's would: by the spawn its brief names.
    let (status, who) = get(
        &base,
        "/api/v1/agents/apitracks-build-the-parser@ses_x1/track?project=api-tracks",
    )
    .await;
    assert_eq!(status, 200, "{who}");
    assert_eq!(who["track"], "api-tracks-t", "{who}");
    let (_, nobody) = get(
        &base,
        "/api/v1/agents/somebody-else@ses_x2/track?project=api-tracks",
    )
    .await;
    assert!(nobody["track"].is_null(), "{nobody}");
}

/// A raw HTTP/1.1 request, so that `Host` is exactly what the test says.
async fn raw(base: &str, request: &str) -> u16 {
    let addr = base.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(addr).await.expect("connect");
    s.write_all(request.as_bytes()).await.unwrap();
    let mut buf = vec![0; 64];
    let n = s.read(&mut buf).await.unwrap();
    let line = String::from_utf8_lossy(&buf[..n]);
    line.split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0)
}

#[tokio::test]
async fn a_foreign_host_and_any_web_page_are_refused() {
    let base = base().await;
    let ok_req = "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    assert_eq!(raw(&base, ok_req).await, 200);
    for path in ["/api/v1/status", "/health"] {
        let rebound =
            format!("GET {path} HTTP/1.1\r\nHost: evil.example:8377\r\nConnection: close\r\n\r\n");
        assert_eq!(
            raw(&base, &rebound).await,
            403,
            "{path} with a foreign Host"
        );
    }
    for origin in ["https://evil.example", "http://127.0.0.1:3000", "null"] {
        for path in ["/api/v1/status", "/mcp"] {
            let page = format!(
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\nConnection: close\r\n\r\n"
            );
            assert_eq!(raw(&base, &page).await, 403, "{path} from {origin}");
        }
    }
}

/// The SSE frames read so far: (id, event, data).
fn frames(text: &str) -> Vec<(Option<String>, String, Value)> {
    text.split("\n\n")
        .filter_map(|f| {
            let mut id = None;
            let mut event = "message".to_owned();
            let mut data = String::new();
            for line in f.lines() {
                if let Some(v) = line.strip_prefix("id:") {
                    id = Some(v.trim().to_owned());
                } else if let Some(v) = line.strip_prefix("event:") {
                    event = v.trim().to_owned();
                } else if let Some(v) = line.strip_prefix("data:") {
                    data.push_str(v.trim());
                }
            }
            (!data.is_empty()).then(|| {
                (
                    id,
                    event,
                    serde_json::from_str(&data).unwrap_or(Value::Null),
                )
            })
        })
        .collect()
}

/// Read the stream until `want` node events have arrived, or 10 s pass.
async fn read_nodes(
    base: &str,
    query: &str,
    last: Option<&str>,
    want: usize,
) -> Vec<(Option<String>, String, Value)> {
    let client = reqwest::Client::new();
    let mut req = client.get(format!("{base}/api/v1/events?{query}"));
    if let Some(id) = last {
        req = req.header("Last-Event-ID", id);
    }
    let mut res = req.send().await.expect("connect to the stream");
    assert_eq!(res.status().as_u16(), 200);
    let mut text = String::new();
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let got: Vec<_> = frames(&text)
            .into_iter()
            .filter(|f| f.1 == "node")
            .collect();
        if got.len() >= want {
            return got;
        }
        match tokio::time::timeout_at(end, res.chunk()).await {
            Ok(Ok(Some(bytes))) => text.push_str(&String::from_utf8_lossy(&bytes)),
            _ => return got,
        }
    }
}

#[tokio::test]
async fn the_event_stream_resumes_from_last_event_id_and_carries_marks_and_edges() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/api-events")).await;
    ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "api-events-t", "text": "## constraints\nStay in scope.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    // The stream starts at the head: open it at a known point, from the brief's write.
    let (_, start) = get(&base, "/api/v1/status?project=api-events").await;
    let since = start["at"]
        .as_str()
        .expect("status names the head")
        .to_owned();
    let q = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "apievents: which port?", "agent": "w1"}),
    )
    .await;
    let q = common::id_in(&q, "qst");
    let a = ok(
        &c,
        "remember",
        json!({"kind": "decision", "text": "apievents: 9200", "rationale": "free",
               "agent": "coordinator", "links": [{"edge": "answers", "to": q}]}),
    )
    .await;
    let a = common::id_in(&a, "dec");

    let query = "project=api-events&poll_ms=100";
    let first = read_nodes(&base, query, Some(&since), 2).await;
    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(first[0].2["id"], q);
    assert_eq!(first[1].2["id"], a);
    assert!(
        first[1].2["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["etype"] == "answers" && e["to"] == q),
        "{:?}",
        first[1]
    );
    // Stopped after the first: the rest, and only the rest, comes on resuming.
    let after_q = first[0].0.clone().expect("every node event has an id");
    let directive = ok(
        &c,
        "remember",
        json!({"kind": "directive", "track": "api-events-t", "text": "apievents: pause",
               "rationale": "the plan changed", "agent": "coordinator"}),
    )
    .await;
    let directive = common::id_in(&directive, "dec");
    let rest = read_nodes(&base, query, Some(&after_q), 2).await;
    let ids: Vec<_> = rest
        .iter()
        .map(|f| f.2["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, vec![a.clone(), directive.clone()], "{rest:?}");
    assert_eq!(rest[1].2["mark"], "directive");
    assert_eq!(rest[1].2["track"], "api-events-t");
}
