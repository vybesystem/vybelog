//! `vybelog watch --track`: the watch narrowed to the
//! notes written under one track, as the MCP `watch` with `track` narrows it.
//! Its own binary, so its own database: a watch sees every write to it.

mod common;

use tokio::process::Command;
use vybelog_core::edge::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Agent, Question, Run};
use vybelog_graph::GraphStore;

async fn ask(store: &GraphStore, text: &str, track: Option<&str>) -> NodeId {
    let id = store
        .put_question(&Question { text: text.into() })
        .await
        .unwrap();
    let agent = store
        .put_agent(&Agent {
            name: "scripted-agent".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: format!("2026-10-18T10:00:00.{:06}+00:00", text.len()),
            ended: None,
            image: "vybelog-graph tests".into(),
            host: format!("watch-track-{text}"),
            project: Some("atlas".into()),
            track: track.map(str::to_owned),
            mark: None,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
    id
}

async fn watch_once(url: &str, since: &str, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["--dolt-url", url, "watch", "--once", "--since", since])
        .args(extra)
        .output()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_watch_can_be_narrowed_to_one_track() {
    let store = common::store().await;
    let url = format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    );
    let head = store.watch_head().await.unwrap().to_string();
    let west = ask(&store, "west side question", Some("west/step-1")).await;
    let east = ask(&store, "east side question and a longer text", Some("east")).await;
    let none = ask(&store, "a question under no track at all", None).await;

    // Unnarrowed, all three.
    let all = watch_once(&url, &head, &[]).await;
    assert!(all.status.success(), "{all:?}");
    let all = String::from_utf8(all.stdout).unwrap();
    for id in [&west, &east, &none] {
        assert!(all.contains(&id.to_string()), "{all}");
    }

    // Narrowed, only the track's own.
    let only = watch_once(&url, &head, &["--track", "west/step-1"]).await;
    assert!(only.status.success(), "{only:?}");
    let only = String::from_utf8(only.stdout).unwrap();
    assert_eq!(only.lines().count(), 1, "{only}");
    assert!(only.starts_with(&west.to_string()), "{only}");

    // A name that is not a track name is refused, not read as "no filter".
    let bad = watch_once(&url, &head, &["--track", "Not A Track"]).await;
    assert!(!bad.status.success(), "{bad:?}");
}
