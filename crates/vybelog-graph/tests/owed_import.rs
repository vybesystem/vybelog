//! Importing a register file and exporting the register (docs/07 §8, §9), on a
//! synthetic file in the register's format
//! (`fixtures/owed_register.md`) that has one row for each section shape and
//! each status phrasing the importer reads.

mod common;

use vybelog_graph::GraphStore;
use vybelog_graph::owed::OwedState;
use vybelog_graph::owed::import::{ImportOptions, Imported, classify, read_register};

const FIXTURE: &str = include_str!("fixtures/owed_register.md");

fn options(project: &str) -> ImportOptions {
    ImportOptions {
        project: project.into(),
        file_name: "owed_register.md".into(),
        areas: vec![
            "crate-a".into(),
            "crate-b".into(),
            "crate-c".into(),
            "crate-d".into(),
        ],
        unclassified_open: true,
        dry_run: false,
    }
}

/// Every row's state, as the importer reads it from its prose and section.
#[test]
fn the_rules_classify_every_shape_and_name_what_they_cannot() {
    let file = read_register(FIXTURE);
    assert_eq!(file.rows.len(), 32);
    assert_eq!(file.without_id.len(), 1, "{:?}", file.without_id);
    let state = |n: u32| {
        let row = file
            .rows
            .iter()
            .find(|r| r.n == n)
            .unwrap_or_else(|| panic!("OW-{n}"));
        classify(row).state
    };
    let word = |n: u32| state(n).word();
    for n in [1, 2, 10, 21, 22, 31, 40] {
        assert_eq!(word(n), "done", "OW-{n}: {:?}", state(n));
    }
    for n in [3, 11, 12, 13, 14, 15, 20, 25] {
        assert_eq!(word(n), "open", "OW-{n}: {:?}", state(n));
    }
    for n in [5, 6, 7, 8, 9, 60] {
        assert_eq!(word(n), "closed", "OW-{n}: {:?}", state(n));
    }
    for n in [16, 17, 18, 23] {
        assert_eq!(word(n), "unclassified", "OW-{n}: {:?}", state(n));
    }
    assert_eq!(word(4), "taken");
    assert_eq!(
        state(19),
        Imported::Returned {
            track: "R-20".into()
        }
    );
    assert_eq!(
        state(41),
        Imported::Returned {
            track: "the release run".into()
        }
    );
    assert_eq!(state(30), Imported::WaitingUser);
    assert_eq!(state(32), Imported::WaitingOn(vec![30]));
    assert_eq!(state(33), Imported::WaitingOn(vec![32]));
    assert_eq!(state(50), Imported::WaitingOn(vec![20]));

    // An item's id at the head of a cell is not a track.
    let row = vybelog_graph::owed::import::RegisterRow {
        n: 99,
        section: "Put on a track".into(),
        cells: [
            ("what".to_owned(), "A gap that goes with another".to_owned()),
            ("track".to_owned(), "OW-20's next change".to_owned()),
        ]
        .into_iter()
        .collect(),
        bullet: false,
    };
    assert_eq!(classify(&row).state, Imported::Open);
    assert_eq!(
        classify(&row).trigger.as_deref(),
        Some("OW-20's next change")
    );

    // The pipes inside a code span are not cells.
    let row = classify(file.rows.iter().find(|r| r.n == 22).unwrap());
    assert_eq!(row.text, "The command's flags `run|stop|status`");
    // A trigger is kept from the placement; a Repos cell gives areas.
    assert_eq!(
        classify(file.rows.iter().find(|r| r.n == 20).unwrap())
            .trigger
            .as_deref(),
        Some("The next crate-c change")
    );
    assert_eq!(
        classify(file.rows.iter().find(|r| r.n == 40).unwrap()).areas,
        vec!["crate-a".to_owned(), "crate-b".to_owned()]
    );
}

/// The dry run counts each state and names every row it could not classify;
/// it writes nothing.
#[tokio::test]
async fn the_dry_run_reports_and_writes_nothing() {
    let store = common::store().await;
    let mut opts = options("owed-import-dry");
    opts.dry_run = true;
    let report = store.owed_import(FIXTURE, &opts).await.unwrap();
    assert_eq!(report.count("open"), 8);
    assert_eq!(report.count("done"), 7);
    assert_eq!(report.count("closed"), 6);
    assert_eq!(report.count("returned"), 2);
    assert_eq!(report.count("taken"), 1);
    assert_eq!(report.count("waiting"), 4);
    assert_eq!(
        report
            .unclassified
            .iter()
            .map(|(n, _)| *n)
            .collect::<Vec<_>>(),
        vec![16, 17, 18, 23]
    );
    assert_eq!(report.without_id.len(), 1);
    assert_eq!(report.written, 0);
    assert!(
        store
            .owed_items("owed-import-dry", false)
            .await
            .unwrap()
            .is_empty()
    );
    let text = report.text();
    assert!(
        text.contains("OW-16") && text.contains("unclassified"),
        "{text}"
    );
}

/// The real run refuses while a row is unclassified, unless told to import it
/// as open; nothing is guessed silently.
#[tokio::test]
async fn the_real_run_refuses_unclassified_rows_unless_told() {
    let store = common::store().await;
    let mut opts = options("owed-import-refused");
    opts.unclassified_open = false;
    let report = store.owed_import(FIXTURE, &opts).await.unwrap();
    assert!(
        report
            .refused
            .as_deref()
            .is_some_and(|r| r.contains("--unclassified open")),
        "{:?}",
        report.refused
    );
    assert_eq!(report.written, 0);
    assert!(
        store
            .owed_items("owed-import-refused", false)
            .await
            .unwrap()
            .is_empty()
    );
}

/// The file imports with its ids kept and each item under its state;
/// importing it again writes nothing; the export lists every item under the
/// state it has.
#[tokio::test]
async fn the_import_keeps_ids_and_states_and_twice_writes_nothing() {
    let store = common::store().await;
    let project = "owed-import";
    let report = store.owed_import(FIXTURE, &options(project)).await.unwrap();
    assert_eq!(report.written, 32, "{}", report.text());
    let items = store.owed_items(project, false).await.unwrap();
    let mut ids: Vec<u32> = items.iter().map(|i| i.n).collect();
    ids.sort_unstable();
    let mut want: Vec<u32> = (1..=23)
        .chain([25, 30, 31, 32, 33, 40, 41, 50, 60])
        .collect();
    want.sort_unstable();
    assert_eq!(ids, want, "the file's ids, gaps kept");

    let state = |n: u32| items.iter().find(|i| i.n == n).unwrap().state.clone();
    assert!(matches!(state(1), OwedState::Done { .. }));
    assert!(matches!(state(5), OwedState::Closed { .. }));
    assert!(matches!(state(60), OwedState::Closed { .. }));
    assert_eq!(
        state(19),
        OwedState::Returned {
            track: "R-20".into()
        }
    );
    assert!(
        matches!(state(4), OwedState::Returned { .. }),
        "taken in the register: {:?}",
        state(4)
    );
    assert!(matches!(state(30), OwedState::Waiting { .. }));
    assert_eq!(
        state(32),
        OwedState::Waiting {
            on: vec!["OW-30".into()]
        }
    );
    assert_eq!(state(16), OwedState::Open, "unclassified, imported open");
    assert_eq!(state(3), OwedState::Open);
    // A cited source that exists is linked; one that does not is reported.
    assert!(
        report
            .sources_missing
            .iter()
            .any(|s| s == "clm-000000000001"),
        "{:?}",
        report.sources_missing
    );
    // A new item numbers after the file's highest id.
    let next = store
        .record_owed(
            project,
            &vybelog_graph::owed::OwedDraft {
                text: "import: after".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(next.n, 61);

    // Twice: nothing is written, and Dolt makes no commit.
    // The rows imported open because the rules could not settle them are
    // listed by the word `unclassified`, to be settled by hand.
    let unclassified = store
        .owed_list_text(
            project,
            &vybelog_graph::owed::OwedQuery::parse(Some("unclassified")),
            None,
            vybelog_graph::Budget::default(),
        )
        .await
        .unwrap();
    for n in [16, 17, 18, 23] {
        assert!(
            unclassified.contains(&format!("OW-{n} [")),
            "OW-{n}:\n{unclassified}"
        );
    }
    assert!(unclassified.contains("4 of"), "{unclassified}");

    let commits = dolt_commits(&store).await;
    let again = store.owed_import(FIXTURE, &options(project)).await.unwrap();
    assert_eq!(again.written, 0, "{}", again.text());
    assert_eq!(again.unchanged, 32);
    assert_eq!(
        dolt_commits(&store).await,
        commits,
        "the second import committed something"
    );

    // The export lists every item under its state.
    let md = store.owed_export_markdown(project, false).await.unwrap();
    for item in store.owed_items(project, false).await.unwrap() {
        let heading = match &item.state {
            OwedState::Open => "## Open",
            OwedState::Returned { .. } => "## Returned",
            OwedState::OnTrack { .. } => "## On a track",
            OwedState::Waiting { .. } => "## Waiting",
            OwedState::Done { .. } => "## Done",
            OwedState::Closed { .. } => "## Closed without a build",
            OwedState::Replaced { .. } => "## Replaced",
        };
        let section_start = md
            .find(heading)
            .unwrap_or_else(|| panic!("no {heading}:\n{md}"));
        let section = &md[section_start..];
        let section = &section[..section[3..].find("\n## ").map_or(section.len(), |e| e + 3)];
        assert!(
            section.contains(&format!("| OW-{} |", item.n)),
            "OW-{} not under {heading}",
            item.n
        );
    }
    assert!(
        md.contains("`run\\|stop\\|status`"),
        "a pipe in a cell is escaped"
    );
}

async fn dolt_commits(store: &GraphStore) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM dolt_log")
        .fetch_one(store.pool())
        .await
        .unwrap();
    n
}
