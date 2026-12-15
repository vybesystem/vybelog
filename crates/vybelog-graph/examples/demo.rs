//! A narrated end-to-end proof, replaying the incident that motivated the design.
//!
//! Run with a Dolt server up:
//!
//! ```text
//! ./scripts/dolt-bootstrap.sh start
//! cargo run -p vybelog-graph --features cli --example demo
//! ```
//!
//! Uses the ordinary library API — the same surface the MCP server and the CLI
//! use — so what you see here is what a caller actually gets, including the
//! rejections.

use vybelog_core::edge::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::*;
use vybelog_graph::{Budget, GraphStore, Scope};

const RULE: &str = "────────────────────────────────────────────────────────────";

fn head(title: &str) {
    println!("\n{RULE}\n{title}\n{RULE}");
}

/// Print whether an operation was refused, and what it said.
fn refused<T>(label: &str, result: vybelog_graph::Result<T>) {
    match result {
        Err(e) => println!("  REFUSED  {label}\n           {e}"),
        Ok(_) => println!("  !! ACCEPTED {label} — that is a bug"),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::var("VYBELOG_DEMO_URL")
        .unwrap_or_else(|_| "mysql://root@127.0.0.1:3399/vybelog_demo".to_string());

    let store = GraphStore::connect_creating(&url, "vybelog demo").await?;
    store.migrate().await?;
    println!("connected to {url}");

    // ---------------------------------------------------------------------
    head("1. Two configurations — the thing the whole design turns on");
    let wandering = store
        .put_config(&Config {
            name: "ekf2-declination-wandering".into(),
            values: vec![("mag_declination".into(), "auto".into())],
        })
        .await?;
    let pinned = store
        .put_config(&Config {
            name: "ekf2-declination-pinned".into(),
            values: vec![("mag_declination".into(), "pinned".into())],
        })
        .await?;
    println!("  {wandering}  ekf2-declination-wandering");
    println!("  {pinned}  ekf2-declination-pinned");

    // ---------------------------------------------------------------------
    head("2. Agent A's finding, under the wandering declination (n=3)");
    let better13 = store
        .put_claim(&Claim {
            text: "carry-forward seeding converges 13% faster".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: wandering.clone(),
            confidence: Confidence {
                n: Some(3),
                metric: Some("convergence_time".into()),
                value: Some(-13.0),
                sigma: Some(1.5),
                method: Some("A/B batch, 3 runs".into()),
            },
        })
        .await?;
    println!("  {better13}  \"carry-forward seeding converges 13% faster\" (n=3, sigma=1.5)");

    head("3. Agent B's finding, under the pinned declination (n=5)");
    let worse166 = store
        .put_claim(&Claim {
            text: "carry-forward seeding converges 166% slower".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: pinned.clone(),
            confidence: Confidence {
                n: Some(5),
                metric: Some("convergence_time".into()),
                value: Some(166.0),
                sigma: Some(0.4),
                method: Some("A/B batch, t=3.95, complete separation".into()),
            },
        })
        .await?;
    println!("  {worse166}  \"carry-forward seeding converges 166% slower\" (n=5, sigma=0.4)");

    // ---------------------------------------------------------------------
    head("4. The supersession — and the reason, which is the half that matters");
    store
        .link(
            EdgeType::Supersedes,
            &worse166,
            &better13,
            Some("the 13% result was measured under a configuration with a wandering magnetometer declination"),
        )
        .await?;
    println!("  linked: {worse166} --supersedes--> {better13}");

    head("5. What the schema refuses");
    refused(
        "a supersession with no reason",
        store
            .link(EdgeType::Supersedes, &better13, &worse166, None)
            .await,
    );

    let measurement = store
        .put_measurement(&Measurement {
            metric: "loop_rate".into(),
            value: 13.0,
            units: "Hz".into(),
            n: Some(5),
            sigma: None,
        })
        .await?;
    let agent = store
        .put_agent(&Agent {
            name: "demo-agent".into(),
            capabilities: vec!["role:estimator".into()],
        })
        .await?;
    refused(
        "a Measurement superseding an Agent",
        store
            .link(EdgeType::Supersedes, &measurement, &agent, Some("nonsense"))
            .await,
    );
    refused(
        "under-config written as an edge",
        store
            .link(EdgeType::UnderConfig, &worse166, &pinned, None)
            .await,
    );

    let no_config = store
        .put_claim(&Claim {
            text: "a claim that names no real configuration".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: vybelog_core::id::NodeId::parse("cfg-000000000000").unwrap(),
            confidence: Confidence::default(),
        })
        .await;
    refused("a Claim citing a Config that does not exist", no_config);

    // ---------------------------------------------------------------------
    head("Q1  What do we currently believe about carry-forward seeding?");
    for c in store
        .believe_about("carry-forward", &Scope::all(), Budget::default())
        .await?
        .items
    {
        println!("  {}", c.summary());
    }
    println!("  (the 13% claim is absent — displaced by an edge, not by an edit)");

    head("Q2  What did we believe before, and WHY did it change?");
    for h in store.history_of(&worse166, Budget::default()).await?.items {
        println!("  displaced: {}", h.older_text);
        println!("  because:   {}", h.reason);
    }

    head("Q3  What evidence supports it, and how strong is it?");
    store
        .link(EdgeType::MeasuredBy, &worse166, &measurement, None)
        .await?;
    let commit = store
        .put_artifact(&Artifact {
            kind: "commit".into(),
            path_or_sha: "eddb57f".into(),
        })
        .await?;
    store
        .link(EdgeType::DerivedFrom, &worse166, &commit, None)
        .await?;
    for e in store
        .evidence_for(&worse166, Budget::default())
        .await?
        .items
    {
        println!("  {:<13} {}", e.via, e.detail);
    }

    head("Q4  What is contradicted but unresolved?");
    let a = store
        .put_claim(&Claim {
            text: "the control loop runs at 20 Hz".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: pinned.clone(),
            confidence: Confidence {
                n: Some(4),
                ..Confidence::default()
            },
        })
        .await?;
    let b = store
        .put_claim(&Claim {
            text: "the control loop runs at 13 Hz".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: wandering.clone(),
            confidence: Confidence {
                n: Some(4),
                ..Confidence::default()
            },
        })
        .await?;
    store
        .link(
            EdgeType::Contradicts,
            &a,
            &b,
            Some("same metric, incompatible rates"),
        )
        .await?;
    for c in store
        .open_contradictions(&Scope::all(), Budget::default())
        .await?
        .items
    {
        println!("  {}\n    vs {}", c.text_a, c.text_b);
        if c.cross_config {
            println!("    ^ DIFFERENT CONFIGURATIONS — suspect the config before the claims");
        }
    }

    head("Q5  Every active claim with n < 5");
    for c in store
        .weak_claims(5, &Scope::all(), Budget::new(4000))
        .await?
        .items
    {
        println!("  {}", c.summary());
    }

    head("Q6  What holds under each configuration?");
    for (name, cfg) in [("wandering", &wandering), ("pinned", &pinned)] {
        println!("  {name}:");
        for c in store.holds_under(cfg, Budget::new(4000)).await?.items {
            println!("    - {}", c.text);
        }
    }

    head("Q7  Provenance: what did the other agent conclude?");
    let run = store
        .put_run(&Run {
            started: "2026-09-10T14:00:00Z".into(),
            ended: None,
            image: "demo".into(),
            host: "localhost".into(),
            project: None,
            track: None,
            mark: None,
        })
        .await?;
    store.link(EdgeType::RanAs, &run, &agent, None).await?;
    store
        .link(EdgeType::ProducedBy, &worse166, &run, None)
        .await?;
    for c in store
        .concluded_by("demo-agent", None, &Scope::all(), Budget::new(4000))
        .await?
        .items
    {
        println!("  demo-agent concluded: {}", c.text);
    }

    head("Bounded reads — an LLM cannot read and discard");
    let tight = store
        .believe_about("", &Scope::all(), Budget::new(100))
        .await?;
    println!(
        "  returned {} rows under a 100-token budget",
        tight.items.len()
    );
    if let Some(note) = tight.note() {
        println!("  note: {note}");
    }

    println!("\n{RULE}");
    println!("done. Re-running is safe: identifiers are content hashes, so this");
    println!("writes the same nodes again rather than duplicating them.");
    Ok(())
}
