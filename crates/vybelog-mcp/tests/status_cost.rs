//! What `/api/v1/status` costs on a graph shaped like the busiest project on
//! the machine it was first measured on: 120 tracks, 116 of them open and most
//! long finished; 1,230 owed items, half of them done; about 13,000 nodes and
//! 16,000 edges, 2,100 of them supersedes or retracts, seeded in a second or
//! two.
//!
//! The status test runs with the suite. It asserts what the mod's band needs:
//! an answer within its 2 s cold (just after a write), and a quick one warm
//! (nothing written since). The other compares the read of the open tracks
//! that status paid on almost every call, as it was written then (a correlated
//! `NOT EXISTS` in its select list, which Dolt ran once per row), with the read
//! now. The old read takes seconds, so that one is run by hand, alone, with
//! every number printed:
//!
//! `cargo test -p vybelog-mcp --test status_cost -- --include-ignored --nocapture --test-threads=1`
//!
//! The graph has a few voided edges and Dolt's table statistics, as a live one
//! does. Without them Dolt plans the old read's subquery as an index lookup, a
//! millisecond a row; with them, as a merge join over every edge, 20 to 30 ms
//! a row, which is what the live graph paid.

mod common;

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::mysql::MySqlPool;
use tokio::sync::OnceCell;
use vybelog_core::nodes::RunMark;
use vybelog_graph::GraphStore;
use vybelog_graph::tracks::{fetch_cap_rows, marked_sql};
use vybelog_mcp::GraphServer;

const PROJECT: &str = "status-cost";
const TRACKS: usize = 120;
const CLOSED: usize = 4;
const OWED: usize = 1230;
const FILLER: usize = 3500;
const QUESTIONS: usize = 600;

/// The rows of a seed, as SQL literals, table by table in the order the
/// foreign keys need.
#[derive(Default)]
struct Seed {
    tables: Vec<(&'static str, &'static str, Vec<String>)>,
    next: u64,
    runs: u64,
    last_run: String,
}

fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

impl Seed {
    fn rows(&mut self, table: &'static str, columns: &'static str) -> &mut Vec<String> {
        if let Some(i) = self.tables.iter().position(|(t, _, _)| *t == table) {
            return &mut self.tables[i].2;
        }
        self.tables.push((table, columns, Vec::new()));
        &mut self.tables.last_mut().unwrap().2
    }

    fn id(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}-{:012x}", self.next)
    }

    fn node(&mut self, prefix: &str, ntype: &str) -> String {
        let id = self.id(prefix);
        self.rows("node", "id, ntype")
            .push(format!("({}, {})", lit(&id), lit(ntype)));
        id
    }

    fn edge(
        &mut self,
        etype: &str,
        src: (&str, &str),
        dst: (&str, &str),
        reason: Option<&str>,
    ) -> String {
        let id = self.id("edg");
        let reason = reason.map_or("NULL".to_owned(), lit);
        self.rows(
            "edge",
            "id, etype, src_id, src_type, dst_id, dst_type, reason",
        )
        .push(format!(
            "({}, {}, {}, {}, {}, {}, {reason})",
            lit(&id),
            lit(etype),
            lit(src.0),
            lit(src.1),
            lit(dst.0),
            lit(dst.1)
        ));
        id
    }

    /// Void `edge`, of type `etype`, as the last Run.
    fn void(&mut self, edge: &str, etype: &str) {
        let id = self.id("vod");
        let run = self.last_run.clone();
        self.rows("edge_void", "id, edge_id, etype, reason, run_id")
            .push(format!(
                "({}, {}, {}, 'asserted by mistake', {})",
                lit(&id),
                lit(edge),
                lit(etype),
                lit(&run)
            ));
    }

    /// The Run that wrote a node, one second after the last, ran as one of
    /// twenty agents.
    fn written(&mut self, node: (&str, &str), track: Option<&str>, mark: Option<RunMark>) {
        self.runs += 1;
        let s = self.runs;
        let started = format!(
            "2026-11-{:02}T{:02}:{:02}:{:02}.000000000+00:00",
            1 + s / 86_400,
            s / 3600 % 24,
            s / 60 % 60,
            s % 60
        );
        let run = self.node("run", "Run");
        let opt = |v: Option<&str>| v.map_or("NULL".to_owned(), lit);
        self.rows("run", "id, started, image, host, project, track, mark")
            .push(format!(
                "({}, {}, 'tests', 'tests', {}, {}, {})",
                lit(&run),
                lit(&started),
                lit(PROJECT),
                opt(track),
                opt(mark.map(|m| m.as_str()))
            ));
        self.edge("produced-by", node, (&run, "Run"), None);
        let agent = format!("agt-{:012x}", 1 + s % 20);
        self.edge("ran-as", (&run, "Run"), (&agent, "Agent"), None);
        self.last_run = run;
    }

    fn claim(
        &mut self,
        text: &str,
        config: &str,
        track: Option<&str>,
        mark: Option<RunMark>,
    ) -> String {
        let id = self.node("clm", "Claim");
        self.rows("claim", "id, `text`, kind, status, config_id")
            .push(format!(
                "({}, {}, 'finding', 'active', {})",
                lit(&id),
                lit(text),
                lit(config)
            ));
        self.written((&id, "Claim"), track, mark);
        id
    }

    fn decision(&mut self, text: &str, track: Option<&str>, mark: Option<RunMark>) -> String {
        let id = self.node("dec", "Decision");
        self.rows("decision", "id, `text`, rationale, status")
            .push(format!(
                "({}, {}, 'the plan', 'accepted')",
                lit(&id),
                lit(text)
            ));
        self.written((&id, "Decision"), track, mark);
        id
    }

    fn question(&mut self, text: &str) -> String {
        let id = self.node("qst", "Question");
        self.rows("question", "id, `text`")
            .push(format!("({}, {})", lit(&id), lit(text)));
        self.written((&id, "Question"), None, None);
        id
    }

    fn config(&mut self, name: &str, k: &str, v: &str) -> String {
        let id = self.node("cfg", "Config");
        self.rows("config", "id, name")
            .push(format!("({}, {})", lit(&id), lit(name)));
        self.rows("config_kv", "config_id, `k`, `v`").push(format!(
            "({}, {}, {})",
            lit(&id),
            lit(k),
            lit(v)
        ));
        id
    }

    /// Everything, in one transaction: one Dolt commit.
    async fn write(self, pool: &MySqlPool) {
        let mut tx = pool.begin().await.unwrap();
        // The spine first, then what refers to it, then the edges.
        let order = [
            "node",
            "agent",
            "config",
            "config_kv",
            "run",
            "claim",
            "decision",
            "question",
            "edge",
            "edge_void",
            "register_id",
        ];
        for table in order {
            let Some((_, columns, rows)) = self.tables.iter().find(|(t, _, _)| *t == table) else {
                continue;
            };
            for chunk in rows.chunks(1000) {
                let sql = format!(
                    "INSERT INTO `{table}` ({columns}) VALUES {}",
                    chunk.join(", ")
                );
                sqlx::raw_sql(&sql).execute(&mut *tx).await.unwrap();
            }
        }
        tx.commit().await.unwrap();
        // The statistics a live server collects as it goes.
        sqlx::raw_sql(&format!(
            "ANALYZE TABLE {}",
            order.map(|t| format!("`{t}`")).join(", ")
        ))
        .execute(pool)
        .await
        .unwrap();
    }
}

/// The graph: briefs with a spawn each, some rebriefed; a chain of handoffs
/// per track, each superseding the last; directives, some answered; a few
/// tracks closed. Owed items, about 45% done, some closed, some waiting on an
/// open question; and findings and questions besides, a third of the findings
/// superseded, a few of those supersedes voided, and most questions answered.
fn seed() -> Seed {
    let mut s = Seed::default();
    for i in 1..=20 {
        let id = format!("agt-{i:012x}");
        s.rows("node", "id, ntype")
            .push(format!("({}, 'Agent')", lit(&id)));
        s.rows("agent", "id, name, capabilities")
            .push(format!("({}, 'worker-{i}', '')", lit(&id)));
    }
    s.next = 100;
    let cfg = s.config("status-cost", "repo", "demo");
    let owed_cfg = s.config("owed", "areas", "demo");

    for t in 0..TRACKS {
        let track = format!("lane-{t:03}");
        let tr = Some(track.as_str());
        let brief = s.decision(
            &format!("{track}: brief\n\n## profile\nspawn: lane {t:03} worker\n"),
            tr,
            Some(RunMark::Brief),
        );
        if t % 4 == 0 {
            let again = s.decision(
                &format!("{track}: rebrief\n\n## profile\nspawn: lane {t:03} worker\n"),
                tr,
                Some(RunMark::Brief),
            );
            s.edge(
                "supersedes",
                (&again, "Decision"),
                (&brief, "Decision"),
                Some("rebriefed"),
            );
        }
        let mut last: Option<String> = None;
        for h in 0..4 {
            if h == 2 && t % 3 == 0 {
                s.decision(
                    &format!("{track}: re-read the brief"),
                    tr,
                    Some(RunMark::Directive),
                );
            }
            let id = s.claim(
                &format!("{track}: STATE {h}"),
                &cfg,
                tr,
                Some(RunMark::Handoff),
            );
            if let Some(prev) = last.replace(id.clone()) {
                s.edge(
                    "supersedes",
                    (&id, "Claim"),
                    (&prev, "Claim"),
                    Some("next step"),
                );
            }
        }
        if t % 5 == 0 {
            s.decision(&format!("{track}: pause"), tr, Some(RunMark::Directive));
        }
        if t >= TRACKS - CLOSED {
            s.decision(&format!("{track}: done"), tr, Some(RunMark::Close));
        }
    }

    let mut questions = Vec::new();
    for q in 0..QUESTIONS {
        questions.push(s.question(&format!("question {q}?")));
    }
    let mut filler: Vec<String> = Vec::new();
    for f in 0..FILLER {
        let id = s.claim(&format!("finding {f}"), &cfg, None, None);
        if f % 3 == 2 {
            let e = s.edge(
                "supersedes",
                (&id, "Claim"),
                (&filler[f - 1], "Claim"),
                Some("measured again"),
            );
            if f % 195 == 2 {
                s.void(&e, "supersedes");
            }
        }
        if f < QUESTIONS * 9 / 10 {
            s.edge("answers", (&id, "Claim"), (&questions[f], "Question"), None);
        }
        filler.push(id);
    }

    for n in 1..=OWED {
        let id = s.claim(
            &format!("owed item {n}: do the thing"),
            &owed_cfg,
            None,
            None,
        );
        s.rows("register_id", "project, prefix, n, node_id, ntype")
            .push(format!(
                "({}, 'OW', {n}, {}, 'Claim')",
                lit(PROJECT),
                lit(&id)
            ));
        if n % 9 < 4 {
            let done = s.claim(&format!("owed item {n}: done"), &cfg, None, None);
            s.edge("supersedes", (&done, "Claim"), (&id, "Claim"), Some("done"));
        } else if n % 112 == 0 {
            let no = s.decision(&format!("owed item {n}: not needed"), None, None);
            s.edge(
                "retracts",
                (&no, "Decision"),
                (&id, "Claim"),
                Some("not needed"),
            );
        } else if n % 44 == 1 {
            let q = &questions[QUESTIONS - 1 - n % 50];
            s.edge("waits-on", (&id, "Claim"), (q, "Question"), None);
        }
    }
    s
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn mean(times: &[Duration]) -> f64 {
    times.iter().map(|d| ms(*d)).sum::<f64>() / times.len() as f64
}

/// The read of the open tracks as it was before it joined the displaced
/// notes: the correlated form, in the select list and the `WHERE`.
fn correlated_open_tracks() -> String {
    let standing = "NOT EXISTS (SELECT 1 FROM `edge` se LEFT JOIN `edge_void` sv ON sv.edge_id = se.id \
         WHERE se.etype IN ('retracts', 'supersedes') AND se.dst_id = n.id \
         AND sv.edge_id IS NULL)";
    format!(
        "SELECT n.id, r.track, r.mark, r.started AS written, n.`text`, a.name AS writer, \
                CASE WHEN {standing} THEN 'standing' ELSE 'displaced' END AS state \
           FROM `decision` n \
           JOIN `edge` pb ON pb.etype = 'produced-by' AND pb.src_id = n.id \
           JOIN `run` r ON r.id = pb.dst_id \
           LEFT JOIN `edge` ra ON ra.etype = 'ran-as' AND ra.src_id = r.id \
           LEFT JOIN `agent` a ON a.id = ra.dst_id \
          WHERE r.track IS NOT NULL AND r.mark IN ('brief', 'close') AND r.project = ? \
            AND {standing} \
          ORDER BY r.started DESC, n.id LIMIT {}",
        fetch_cap_rows() + 1
    )
}

async fn timed(pool: &MySqlPool, sql: &str) -> (Duration, Vec<(String, String)>) {
    let began = Instant::now();
    let rows: Vec<(String, String)> = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
        ),
    >(sql)
    .bind(PROJECT)
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.0, r.6))
    .collect();
    (began.elapsed(), rows)
}

async fn status(base: &str, agent: &str) -> (Duration, Value) {
    let began = Instant::now();
    let r = reqwest::get(format!(
        "{base}/api/v1/status?project={PROJECT}&agent={agent}"
    ))
    .await
    .expect("GET");
    assert_eq!(r.status().as_u16(), 200);
    let body = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
    (began.elapsed(), body)
}

/// The test database, seeded once per run, with how long seeding took and
/// the nodes and edges it holds.
async fn seeded() -> (GraphStore, (f64, i64, i64)) {
    static SEEDED: OnceCell<(f64, i64, i64)> = OnceCell::const_new();
    let store = common::store().await;
    let facts = *SEEDED
        .get_or_init(|| async {
            let began = Instant::now();
            seed().write(store.pool()).await;
            let took = began.elapsed().as_secs_f64();
            let count = |table: &'static str| {
                let pool = store.pool().clone();
                async move {
                    let (n,): (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM `{table}`"))
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                    n
                }
            };
            (took, count("node").await, count("edge").await)
        })
        .await;
    (store, facts)
}

/// Status as the band reads it: cold, after each of a few writes; warm, with
/// nothing written since; and for a subagent whose role names an open track.
struct StatusCosts {
    cold: Vec<Duration>,
    warm: Vec<Duration>,
    worker: Vec<Duration>,
}

async fn status_costs(base: &str) -> StatusCosts {
    let c = common::client(&format!("{base}/mcp/{PROJECT}")).await;
    let (first, s) = status(base, "main").await;
    // Open: not done, closed or waiting, by the rules `seed` follows.
    let open = (1..=OWED)
        .filter(|n| n % 9 >= 4 && n % 112 != 0 && n % 44 != 1)
        .count();
    assert_eq!(s["owed_open"], json!(open), "{s}");
    let mut cold = vec![first];
    for i in 0..4 {
        let (out, failed) = common::call(
            &c,
            "remember",
            json!({"text": format!("a write between two reads, {i}"), "agent": "measure",
                   "config_name": "status-cost", "config_values": {"repo": "demo"}}),
        )
        .await;
        assert!(!failed, "{out}");
        cold.push(status(base, "main").await.0);
    }
    // The role looked up within the last few seconds, as on most of the
    // band's reads.
    let mut warm = Vec::new();
    for _ in 0..20 {
        warm.push(status(base, "main").await.0);
    }
    let (_, s) = status(base, "lane-007-worker@x1").await;
    assert_eq!(s["track"], "lane-007", "{s}");
    let mut worker = Vec::new();
    for _ in 0..10 {
        worker.push(status(base, "lane-007-worker@x1").await.0);
    }
    StatusCosts { cold, warm, worker }
}

async fn serve(store: &GraphStore) -> String {
    common::serve(
        store.clone(),
        GraphServer::new(store.clone(), "status-cost"),
    )
    .await
}

#[tokio::test]
async fn status_answers_within_the_bands_bound_at_scale() {
    let (store, (took, nodes, edges)) = seeded().await;
    let c = status_costs(&serve(&store).await).await;
    println!(
        "\nseeded {nodes} nodes and {edges} edges in {took:.1} s\n\
         /api/v1/status, cold (after a write): {:.0} ms, worst {:.0} ms\n\
         /api/v1/status, warm:                 {:.1} ms\n\
         /api/v1/status, a subagent in a track, warm: {:.1} ms",
        mean(&c.cold),
        c.cold.iter().map(|d| ms(*d)).fold(0.0, f64::max),
        mean(&c.warm),
        mean(&c.worker),
    );
    assert!(
        c.cold.iter().all(|d| ms(*d) < 2000.0),
        "status must answer within the band's 2 s"
    );
    assert!(mean(&c.warm) < 300.0, "warm status must be quick");
    assert!(mean(&c.worker) < 300.0, "warm status must be quick");
}

#[tokio::test]
#[ignore = "a measurement, run by hand"]
async fn the_open_tracks_cost_a_fraction_of_what_they_did() {
    let (store, _) = seeded().await;
    let joined = marked_sql(
        "decision",
        &[RunMark::Brief, RunMark::Close],
        false,
        true,
        true,
    );
    let (before, old_rows) = timed(store.pool(), &correlated_open_tracks()).await;
    let mut after = Vec::new();
    let mut new_rows = Vec::new();
    for _ in 0..5 {
        let (took, rows) = timed(store.pool(), &joined).await;
        after.push(took);
        new_rows = rows;
    }
    assert_eq!(new_rows, old_rows, "the same rows, in the same order");

    // The band reads every 5 s, and looks a role up again after 5 s.
    let base = serve(&store).await;
    status(&base, "main").await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let (lapsed, _) = status(&base, "main").await;

    println!(
        "\nthe open tracks, as read before: {:.0} ms ({} rows)\n\
         the open tracks, as read now:    {:.1} ms\n\
         /api/v1/status, nothing written, the role looked up again: {:.1} ms",
        ms(before),
        old_rows.len(),
        mean(&after),
        ms(lapsed),
    );
    assert!(
        mean(&after) * 10.0 < ms(before),
        "the read must stay far cheaper than the correlated form"
    );
}
