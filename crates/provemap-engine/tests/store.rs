//! Storage contracts (docs/architecture.md §2, §5, §11) and acceptance A4 (a) and (c) with in-process readers.

use provemap_engine::data_dir::{self, COMPONENTS, Lease};
use provemap_engine::model::{
    Anchor, Edge, EdgeKind, FileFacts, Reason, Site, SiteKey, Span, Status,
};
use provemap_engine::store::{self, MinVersion, Reader, Writer};
use std::time::{Duration, Instant};

mod common;
mod store_support;
use store_support::{
    FILES, SITE, check_answer, commit_version, dir, facts_version, file, key, resolved, run_a4,
    symbol, version_facts,
};

#[test]
fn a4a_readers_never_see_mixed_versions_while_the_writer_commits_2000_versions() {
    run_a4(&dir("a4a"), |_| {});
}

#[test]
fn answers_check_their_own_version_inside_one_read_transaction() {
    let d = dir("one_txn");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut r = Reader::open(&d).unwrap();
    let a = r.read(|c| check_answer(c, 1)).unwrap();
    assert_eq!((a.graph_version, a.reached), (1, None));
    commit_version(&mut w);
    assert_eq!(r.read(|c| check_answer(c, 2)).unwrap().graph_version, 2);
}

#[test]
fn min_version_waits_for_the_writer_and_reports_reached() {
    let d = dir("min_version");
    let mut w = Writer::open(&d).unwrap().unwrap();
    let epoch = w.db_epoch().unwrap();
    let mut r = Reader::open(&d).unwrap();
    let min = MinVersion {
        db_epoch: epoch.clone(),
        graph_version: 1,
    };
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        commit_version(&mut w);
        w
    });
    let a = r
        .read_min(&min, Duration::from_millis(1500), |_| Ok(()))
        .unwrap();
    assert_eq!((a.graph_version, a.reached), (1, Some(true)));
    let _w = writer.join().unwrap();

    let started = Instant::now();
    let later = MinVersion {
        db_epoch: epoch,
        graph_version: 5,
    };
    let a = r
        .read_min(&later, Duration::from_millis(100), |_| Ok(()))
        .unwrap();
    assert_eq!((a.graph_version, a.reached), (1, Some(false)));
    assert!(started.elapsed() >= Duration::from_millis(100));

    // wait_ms is capped at 2 s
    let started = Instant::now();
    let a = r
        .read_min(&later, Duration::from_secs(60), |_| Ok(()))
        .unwrap();
    assert_eq!(a.reached, Some(false));
    assert!(started.elapsed() < Duration::from_secs(3));

    // a version of another db_epoch is never reached and is not waited for
    let started = Instant::now();
    let other = MinVersion {
        db_epoch: "0000000000000000".into(),
        graph_version: 0,
    };
    assert_eq!(
        r.read_min(&other, Duration::from_secs(2), |_| Ok(()))
            .unwrap()
            .reached,
        Some(false)
    );
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[test]
fn a4c_different_engine_ids_use_separate_directories_and_never_touch_each_other() {
    let base = dir("a4c");
    let root = r"D:\Work\저장소";
    let (id1, id2) = (
        data_dir::engine_id(&[("schema", 1)]),
        data_dir::engine_id(&[("schema", 1), ("rust", 2)]),
    );
    assert_ne!(id1, id2);
    assert_eq!(id1.len(), 16);
    assert_eq!(id1, data_dir::engine_id(&[("schema", 1)]));
    let (d1, d2) = (
        data_dir::data_dir(&base, root, &id1),
        data_dir::data_dir(&base, root, &id2),
    );
    assert_ne!(d1, d2);
    assert_eq!(d1.parent(), d2.parent(), "one repo directory per root");

    // both builds hold their own lease at the same time
    let mut w1 = Writer::open(&d1).unwrap().expect("lease 1");
    let mut w2 = Writer::open(&d2).unwrap().expect("lease 2");
    let (e1, e2) = (w1.db_epoch().unwrap(), w2.db_epoch().unwrap());
    assert_ne!(e1, e2);
    commit_version(&mut w1);
    commit_version(&mut w1);
    commit_version(&mut w2);
    let dump1 = Reader::open(&d1).unwrap().read(store::dump).unwrap();
    drop((w1, w2));

    // reopening one build leaves the other's graph as it was
    let mut w2 = Writer::open(&d2).unwrap().unwrap();
    assert_eq!(
        (w2.db_epoch().unwrap(), w2.graph_version().unwrap()),
        (e2.clone(), 1)
    );
    commit_version(&mut w2);
    let w1 = Writer::open(&d1).unwrap().unwrap();
    assert_eq!(
        (w1.db_epoch().unwrap(), w1.graph_version().unwrap()),
        (e1, 2)
    );
    assert_eq!(
        Reader::open(&d1).unwrap().read(store::dump).unwrap().value,
        dump1.value
    );
}

#[test]
fn repo_id_folds_case_on_windows_only() {
    let (a, b) = (
        data_dir::repo_id(r"D:\Work\Ärger"),
        data_dir::repo_id(r"d:\work\ärger"),
    );
    assert_eq!(a.len(), 16);
    assert_eq!(a == b, cfg!(windows));
    assert_ne!(
        data_dir::repo_id(r"D:\Work\a"),
        data_dir::repo_id(r"D:\Work\b")
    );
}

#[test]
fn the_writer_lease_is_exclusive_and_released_with_its_holder() {
    let d = dir("lease");
    let mut w = Writer::open(&d).unwrap().expect("first writer");
    let epoch = w.db_epoch().unwrap();
    commit_version(&mut w);
    assert!(
        Writer::open(&d).unwrap().is_none(),
        "a second writer must not get the lease"
    );
    assert!(Lease::try_acquire(&d).unwrap().is_none());
    drop(w);
    let w = Writer::open(&d).unwrap().expect("lease after release");
    assert_eq!(
        (w.db_epoch().unwrap(), w.graph_version().unwrap()),
        (epoch, 1),
        "versions continue in the same db_epoch"
    );
}

#[test]
fn reader_connections_reject_writes() {
    let d = dir("readonly");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut r = Reader::open(&d).unwrap();
    for sql in [
        "DELETE FROM symbols",
        "UPDATE meta SET value = 9 WHERE key = 'graph_version'",
        "CREATE TABLE x (y)",
    ] {
        let e = r.read(|c| Ok(c.execute(sql, [])?)).unwrap_err();
        assert!(matches!(e, store::StoreError::Sqlite(_)), "{sql}: {e}");
    }
    assert_eq!(r.read(|c| check_answer(c, 1)).unwrap().graph_version, 1);
}

#[test]
fn a_failed_or_abandoned_transaction_leaves_the_previous_version_intact() {
    let d = dir("rollback");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut r = Reader::open(&d).unwrap();
    let before = r.read(store::dump).unwrap();

    // a site without an edge fails the commit
    let mut tx = w.begin().unwrap();
    tx.replace_file(&version_facts("src/a.rs", 9)).unwrap();
    let e = tx.commit().unwrap_err();
    assert!(e.to_string().contains("sites without an edge"), "{e}");

    // an edge left pointing at a removed symbol fails the commit
    let mut tx = w.begin().unwrap();
    tx.remove_file("src/b.rs").unwrap();
    let mut facts = version_facts("src/c.rs", 1);
    facts.sites[0].name = "s1_0".into();
    tx.replace_file(&facts).unwrap();
    tx.set_edge(&resolved("src/c.rs", SITE, key("src/c.rs", "s1_0", 0)))
        .unwrap();
    tx.commit().unwrap(); // nothing points into b.rs: fine
    let v = w.graph_version().unwrap();
    let mut tx = w.begin().unwrap();
    tx.set_edge(&resolved("src/c.rs", SITE, key("src/a.rs", "s1_0", 0)))
        .unwrap();
    tx.commit().unwrap();
    let mut tx = w.begin().unwrap();
    tx.remove_file("src/a.rs").unwrap();
    let e = tx.commit().unwrap_err();
    assert!(e.to_string().contains("edges to removed symbols"), "{e}");
    assert_eq!(w.graph_version().unwrap(), v + 1);

    // dropped without commit
    let mut tx = w.begin().unwrap();
    tx.remove_file("docs/한글.md").unwrap();
    drop(tx);
    let after = r.read(store::dump).unwrap();
    assert_eq!(after.graph_version, v + 1);
    assert!(after.value.contains("docs/한글.md"));
    assert_ne!(after.value, before.value);
}

#[test]
fn edges_follow_the_status_rules_and_point_at_existing_symbols() {
    let d = dir("edges");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut tx = w.begin().unwrap();
    let mut bad = resolved("src/a.rs", SITE, key("src/a.rs", "nope", 0));
    assert!(
        tx.set_edge(&bad)
            .unwrap_err()
            .to_string()
            .contains("not a symbol")
    );
    bad.targets.clear();
    assert!(
        tx.set_edge(&bad).is_err(),
        "resolved needs exactly one target"
    );
    let missing_site = resolved(
        "src/a.rs",
        Span { start: 1, end: 2 },
        key("src/a.rs", "s1_0", 0),
    );
    assert!(
        tx.set_edge(&missing_site)
            .unwrap_err()
            .to_string()
            .contains("missing site")
    );
    let mut e = bad.clone();
    e.status = Status::Unresolved;
    assert!(tx.set_edge(&e).is_err(), "unresolved needs a reason");
    e.reason = Some(Reason::AmbiguousName);
    assert!(tx.set_edge(&e).is_err(), "ambiguous_name keeps the count");
    e.count = Some(12);
    tx.set_edge(&e).unwrap();
    e.status = Status::Candidate;
    e.reason = None;
    e.count = None;
    e.targets = vec![key("src/a.rs", "s1_0", 0); 11];
    assert!(
        tx.set_edge(&e).is_err(),
        "candidate sets hold at most 10 targets"
    );
    for r in Reason::ALL {
        assert_eq!(Reason::parse(r.as_str()), Some(*r));
    }
    assert_eq!(Reason::parse("input_pending"), Some(Reason::InputPending));
    assert_eq!(Reason::ALL.len(), 20);
    assert_eq!(EdgeKind::ALL.len(), 14);
}

#[test]
fn ordinals_follow_source_order_and_the_dump_ignores_insertion_order() {
    let build = |order: &[usize], name: &str| {
        let d = dir(name);
        let mut w = Writer::open(&d).unwrap().unwrap();
        let mut facts = FileFacts {
            file: file("src/x.rs", "00"),
            // two same-named definitions, listed out of source order, the later one nested in a module
            symbols: vec![symbol("dup", 50), symbol("dup", 10), symbol("modx", 40)],
            sites: vec![Site {
                span: SITE,
                kind: "call".into(),
                name: "dup".into(),
                qualifier: Some("m".into()),
            }],
            anchors: vec![Anchor {
                anchor: "제목".into(),
                span: Span { start: 0, end: 5 },
                explicit: false,
                text: Some("제목".into()),
            }],
        };
        facts.symbols[2].kind = "module".into();
        facts.symbols[0].parent = Some(2);
        let other = version_facts("src/y.rs", 1);
        let all = [facts, other];
        let mut tx = w.begin().unwrap();
        for &i in order {
            tx.replace_file(&all[i]).unwrap();
        }
        tx.set_edge(&Edge {
            site: SiteKey {
                path: "src/x.rs".into(),
                span: SITE,
                kind: "call".into(),
            },
            kind: EdgeKind::Calls,
            status: Status::Candidate,
            reason: None,
            decider: "test".into(),
            count: None,
            targets: vec![key("src/x.rs", "dup", 1), key("src/x.rs", "dup", 0)],
        })
        .unwrap();
        tx.set_edge(&resolved("src/y.rs", SITE, key("src/y.rs", "s1_0", 0)))
            .unwrap();
        tx.commit().unwrap();
        Reader::open(&d).unwrap().read(store::dump).unwrap().value
    };
    let (a, b) = (build(&[0, 1], "dump_a"), build(&[1, 0], "dump_b"));
    assert_eq!(a, b);
    // the definition at byte 10 is ordinal 0; the one at byte 50 is ordinal 1 and has the module as parent
    assert!(a.contains("\"m::dup\"\t0\t\"dup\"\t13..16\t10..30"), "{a}");
    assert!(
        a.contains(
            "\"m::dup\"\t1\t\"dup\"\t53..56\t50..70\tnull\t\"pub\"\t[]\t[\"module\",\"m::modx\",0]"
        ),
        "{a}"
    );
    assert!(
        a.contains(
            "[[\"src/x.rs\",\"function\",\"m::dup\",0],[\"src/x.rs\",\"function\",\"m::dup\",1]]"
        ),
        "{a}"
    );
    assert!(a.contains("anchor\t\"src/x.rs\"\t\"제목\""), "{a}");
}

#[test]
fn names_are_searchable_by_trigram_and_leave_with_their_file() {
    let d = dir("fts");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut r = Reader::open(&d).unwrap();
    let find = |r: &mut Reader, q: &str| -> Vec<String> {
        r.read(|c| {
            let mut s = c.prepare(
                "SELECT DISTINCT n.path FROM names_fts JOIN names n ON n.id = names_fts.rowid
                 WHERE names_fts MATCH ?1 ORDER BY n.path",
            )?;
            Ok(s.query_map([q], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?)
        })
        .unwrap()
        .value
    };
    assert_eq!(
        find(&mut r, "\"m::s1_0\""),
        FILES
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .tap_sort()
    );
    // trigrams need three characters
    assert!(find(&mut r, "\"한글\"").is_empty());
    assert_eq!(
        find(&mut r, "\"한글.md\""),
        vec!["docs/한글.md".to_string()]
    );
    let mut tx = w.begin().unwrap();
    tx.remove_file("docs/한글.md").unwrap();
    tx.commit().unwrap();
    assert!(find(&mut r, "\"한글.md\"").is_empty());
}

trait TapSort {
    fn tap_sort(self) -> Self;
}

impl TapSort for Vec<String> {
    fn tap_sort(mut self) -> Self {
        self.sort();
        self
    }
}

#[test]
fn a_failed_step_keeps_the_transaction_from_committing() {
    let d = dir("failed_step");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut tx = w.begin().unwrap();
    let mut facts = version_facts("src/a.rs", 2);
    facts.sites[0].span = Span { start: 9, end: 1 };
    // the old facts are already deleted when the bad span is found
    assert!(tx.replace_file(&facts).is_err());
    let e = tx.commit().unwrap_err();
    assert!(e.to_string().contains("rolled back"), "{e}");
    assert_eq!(w.graph_version().unwrap(), 1);
    let mut r = Reader::open(&d).unwrap();
    assert_eq!(r.read(facts_version).unwrap().value, 1);
}

#[test]
fn damage_past_the_first_pages_is_found_and_rebuilt() {
    let d = dir("deep_corrupt");
    let mut w = Writer::open(&d).unwrap().unwrap();
    let epoch = w.db_epoch().unwrap();
    for _ in 0..50 {
        commit_version(&mut w);
    }
    // damage only the root page of `symbols`, past the schema and `meta`
    let (page, size) = Reader::open(&d)
        .unwrap()
        .read(|c| {
            let page: i64 = c.query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name = 'symbols'",
                [],
                |r| r.get(0),
            )?;
            let size: i64 = c.query_row("PRAGMA page_size", [], |r| r.get(0))?;
            Ok((page as usize, size as usize))
        })
        .unwrap()
        .value;
    drop(w); // the last connection checkpoints and removes the WAL
    let mut bytes = std::fs::read(d.join("graph.db")).unwrap();
    assert!(page > 2 && bytes.len() >= page * size);
    bytes[(page - 1) * size..page * size].fill(0x5a);
    std::fs::write(d.join("graph.db"), bytes).unwrap();
    let w = Writer::open(&d).unwrap().unwrap();
    assert_ne!(w.db_epoch().unwrap(), epoch);
    assert_eq!(w.graph_version().unwrap(), 0);

    // a writer that meets damage later rebuilds in place, keeping the lease
    let mut w = w;
    let epoch = w.db_epoch().unwrap();
    w.rebuild().unwrap();
    assert_ne!(w.db_epoch().unwrap(), epoch);
    assert!(Writer::open(&d).unwrap().is_none());
    assert!(store::is_corrupt(&store::StoreError::Corrupt("x".into())));
}

#[test]
fn a_corrupt_database_is_rebuilt_with_a_new_db_epoch() {
    let d = dir("corrupt");
    let mut w = Writer::open(&d).unwrap().unwrap();
    let epoch = w.db_epoch().unwrap();
    commit_version(&mut w);
    drop(w);
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(d.join(format!("graph.db{suffix}")));
    }
    std::fs::write(d.join("graph.db"), vec![0x5a; 8192]).unwrap();
    let w = Writer::open(&d).unwrap().unwrap();
    assert_ne!(w.db_epoch().unwrap(), epoch);
    assert_eq!(w.graph_version().unwrap(), 0);
}

#[test]
fn a_damaged_database_is_reset_while_readers_hold_it_open() {
    let d = dir("reset_with_readers");
    let mut w = Writer::open(&d).unwrap().unwrap();
    let epoch = w.db_epoch().unwrap();
    for _ in 0..20 {
        commit_version(&mut w);
    }
    let (page, size) = Reader::open(&d)
        .unwrap()
        .read(|c| {
            let page: i64 = c.query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name = 'symbols'",
                [],
                |r| r.get(0),
            )?;
            let size: i64 = c.query_row("PRAGMA page_size", [], |r| r.get(0))?;
            Ok((page as usize, size as usize))
        })
        .unwrap()
        .value;
    drop(w);
    let mut bytes = std::fs::read(d.join("graph.db")).unwrap();
    bytes[(page - 1) * size..page * size].fill(0x5a);
    std::fs::write(d.join("graph.db"), bytes).unwrap();

    // a reader holds the file open (on Windows this blocks deleting it)
    let mut r = Reader::open(&d).unwrap();
    assert_eq!(r.read(|_| Ok(())).unwrap().db_epoch, epoch);
    let mut w = Writer::open(&d).unwrap().expect("reset in place");
    let fresh = w.db_epoch().unwrap();
    assert_ne!(fresh, epoch);
    let a = r.read(facts_version).unwrap();
    assert_eq!(
        (a.db_epoch, a.graph_version, a.value),
        (fresh.clone(), 0, 0)
    );
    commit_version(&mut w);
    assert_eq!(r.read(facts_version).unwrap().value, 1);

    // and again through rebuild, with the reader still open
    w.rebuild().unwrap();
    let a = r.read(facts_version).unwrap();
    assert_ne!(a.db_epoch, fresh);
    assert_eq!((a.graph_version, a.value), (0, 0));
}

/// Windows only: elsewhere deleting an open file succeeds and the reader is not asked to let go (see `replace_db`).
#[cfg(windows)]
#[test]
fn a_damaged_schema_page_is_replaced_once_readers_let_go() {
    let d = dir("schema_page");
    let mut w = Writer::open(&d).unwrap().unwrap();
    let epoch = w.db_epoch().unwrap();
    for _ in 0..5 {
        commit_version(&mut w);
    }
    drop(w);
    let mut r = Reader::open(&d).unwrap();
    assert_eq!(r.read(facts_version).unwrap().value, 5);
    // damage the schema b-tree on page 1, past the 100-byte header, while the reader holds the file open
    let mut bytes = std::fs::read(d.join("graph.db")).unwrap();
    bytes[100..4096].fill(0x5a);
    std::fs::write(d.join("graph.db"), bytes).unwrap();
    // the reader does not notice: its page cache still holds the schema
    assert_eq!(r.read(facts_version).unwrap().value, 5);

    // the schema cannot be reset and the open file cannot be deleted: the writer marks the file and gives up
    let started = Instant::now();
    let Err(e) = Writer::open(&d) else {
        panic!("the writer must not open while the reader holds the damaged file");
    };
    assert!(started.elapsed() < Duration::from_secs(4), "{e}");
    assert!(d.join("graph.db.reset").exists());

    // the reader sees the mark, lets go and answers with a corruption error
    let e = r.read(facts_version).unwrap_err();
    assert!(store::is_corrupt(&e), "{e}");

    // the next writer finishes the replacement; the reader then reads the new database
    let mut w = Writer::open(&d).unwrap().expect("replaced");
    assert!(!d.join("graph.db.reset").exists());
    let fresh = w.db_epoch().unwrap();
    assert_ne!(fresh, epoch);
    commit_version(&mut w);
    let a = r.read(facts_version).unwrap();
    assert_eq!((a.db_epoch, a.graph_version, a.value), (fresh, 1, 1));
}

// ---- S4 PR 1: language columns and engine identity (docs/architecture.md §2, §5, §11) ----

/// Every `name=version` line of the identity. A limit or a version that changes shows here, so the change is deliberate.
const IDENTITY: &str = "schema=7
detector=1
extractor.rust=3
resolver.rust=1
extractor.typescript=3
resolver.typescript=3
extractor.go=1
resolver.go=1
extractor.java=1
resolver.java=1
extractor.javascript=1
resolver.javascript=1
extractor.python=1
resolver.python=1
extractor.markdown=2
resolver.markdown=2
graph.markdown.max_candidates=10
graph.inputs.max_file_bytes=4194304
graph.inputs.binary_probe_bytes=8192
graph.inputs.exclude_text_bytes=65536
graph.detect.head_bytes=4096
graph.parse_timeout_ms=10000
graph.rust.extract_depth=128
graph.rust.extract_max_links=32
graph.rust.resolve_max_work=4096
graph.rust.resolve_max_nesting=64
graph.rust.max_candidates=10
graph.rust.crate_context_steps=64
graph.rust.module_visibility_steps=64
graph.rust.macro_scope_steps=64
graph.typescript.ignore_text_bytes=65536
graph.typescript.extendable_json_bytes=65536
graph.typescript.extract_depth=128
graph.typescript.receiver_chain_segments=16
graph.typescript.max_declarations=64
graph.typescript.resolve_max_work=4096
graph.typescript.resolve_max_nesting=64
graph.typescript.max_candidates=10
graph.typescript.receiver_unknown_max_candidates=6
graph.typescript.extends_max_depth=64
graph.typescript.project_reference_max_configs=64
graph.typescript.ambient_max_entries=1000000
graph.typescript.ambient_max_files=200000
graph.typescript.ambient_max_bytes=1073741824
graph.typescript.ambient_max_file_bytes=33554432
graph.typescript.ambient_timeout_ms=30000
";

#[test]
fn identity_lists_every_graph_limit() {
    assert_eq!(data_dir::components_text_of(COMPONENTS), IDENTITY);
    let mut names: Vec<&str> = COMPONENTS.iter().map(|c| c.0).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), COMPONENTS.len(), "a component is listed twice");
}

fn table_columns(c: &rusqlite::Connection, table: &str) -> Vec<(String, bool)> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT name, \"notnull\" FROM pragma_table_info('{table}')"
        ))
        .unwrap();
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn schema3_has_language_columns() {
    let d = dir("language_columns");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let mut r = Reader::open(&d).unwrap();
    let a = r
        .read(|c| {
            let language = |table| {
                table_columns(c, table)
                    .into_iter()
                    .find(|(n, _)| n == "language")
                    .map(|(_, not_null)| not_null)
            };
            // every file has a language (S5-1: a path-only file carries the detector's); symbols and sites always do
            assert_eq!(language("files"), Some(true));
            assert_eq!(language("symbols"), Some(true));
            assert_eq!(language("sites"), Some(true));
            assert_eq!(language("edges"), None);
            assert_eq!(language("edge_targets"), None);
            let rows: i64 = c.query_row(
                "SELECT count(*) FROM symbols s JOIN files f ON f.path = s.path WHERE s.language = f.language",
                [],
                |r| r.get(0),
            )?;
            let all: i64 = c.query_row("SELECT count(*) FROM symbols", [], |r| r.get(0))?;
            assert!(all > 0 && rows == all, "a symbol takes its file's language");
            let sites: i64 = c.query_row(
                "SELECT count(*) FROM sites s JOIN files f ON f.path = s.path WHERE s.language = f.language",
                [],
                |r| r.get(0),
            )?;
            let all: i64 = c.query_row("SELECT count(*) FROM sites", [], |r| r.get(0))?;
            assert!(all > 0 && sites == all, "a site takes its file's language");
            Ok(())
        })
        .unwrap();
    assert_eq!(a.graph_version, 1);
}

/// T11 (design S5-1): the store refuses symbols, sites and anchors of a file no partition owns, so tier 0 is "no facts" by
/// construction; such a file is stored with the language the detector gave it.
#[test]
fn store_refuses_facts_of_a_file_that_is_not_owned() {
    use provemap_engine::model::{Anchor, Span};
    let d = dir("language_none");
    let mut w = Writer::open(&d).unwrap().unwrap();
    let mut facts = version_facts("notes.txt", 1);
    facts.file.language = "text".into();
    facts.file.owned = false;
    for (what, symbols, sites, anchors) in [
        ("symbols and sites", true, true, false),
        ("symbols", true, false, false),
        ("sites", false, true, false),
        ("anchors", false, false, true),
    ] {
        let mut f = facts.clone();
        if !symbols {
            f.symbols.clear();
        }
        if !sites {
            f.sites.clear();
        }
        if anchors {
            f.anchors.push(Anchor {
                anchor: "a".into(),
                span: Span { start: 0, end: 1 },
                explicit: false,
                text: None,
            });
        }
        let mut tx = w.begin().unwrap();
        let e = tx.replace_file(&f).unwrap_err();
        assert!(
            matches!(e, store::StoreError::Invalid(_)) && e.to_string().contains("not owned"),
            "{what}: {e}"
        );
        drop(tx);
        let rows: i64 = Reader::open(&d)
            .map(|mut r| {
                r.read(|c| Ok(c.query_row("SELECT count(*) FROM files", [], |r| r.get(0))?))
            })
            .ok()
            .and_then(|r| r.ok())
            .map_or(0, |a| a.value);
        assert_eq!(rows, 0, "{what}: nothing is written");
    }
    // a file without facts is fine, and carries its detected language
    facts.symbols.clear();
    facts.sites.clear();
    let mut tx = w.begin().unwrap();
    tx.replace_file(&facts).unwrap();
    tx.commit().unwrap();
    let dump = Reader::open(&d).unwrap().read(store::dump).unwrap().value;
    assert!(
        dump.lines()
            .any(|l| l.starts_with("file\t\"notes.txt\"") && l.ends_with("\t\"text\"")),
        "{dump}"
    );
    // an owned file with facts is accepted (the transaction is dropped: its sites have no edges yet)
    let mut tx = w.begin().unwrap();
    tx.replace_file(&version_facts("src/a.rs", 1)).unwrap();
}

#[test]
fn dump_carries_language() {
    let d = dir("dump_language");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let dump = Reader::open(&d).unwrap().read(store::dump).unwrap().value;
    for kind in ["file", "symbol", "site"] {
        let lines: Vec<&str> = dump
            .lines()
            .filter(|l| l.starts_with(&format!("{kind}\t")))
            .collect();
        assert!(!lines.is_empty(), "{kind}: {dump}");
        for l in lines {
            assert!(
                l.ends_with("\t\"rust\""),
                "{kind} line without its language: {l}"
            );
        }
    }
}

/// graph.db bytes and the names of the files beside it, ignoring the sidecars SQLite adds while it reads.
fn db_state(d: &std::path::Path) -> (Vec<u8>, Vec<String>) {
    let mut names: Vec<String> = std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm"))
        .collect();
    names.sort();
    (std::fs::read(d.join("graph.db")).unwrap(), names)
}

#[test]
fn components_mismatch_is_refused_not_reset() {
    let d = dir("components_mismatch");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    commit_version(&mut w);
    drop(w);
    // the database as an older build left it
    let old = "schema=2\n";
    {
        let c = rusqlite::Connection::open(d.join("graph.db")).unwrap();
        c.execute("UPDATE meta SET value = ?1 WHERE key = 'components'", [old])
            .unwrap();
    }
    let before = db_state(&d);
    for _ in 0..2 {
        let e = Writer::open(&d).err().expect("the writer refuses");
        assert!(matches!(e, store::StoreError::Invalid(_)), "{e}");
        assert!(e.to_string().contains("untouched"), "{e}");
        let e = Reader::open(&d).err().expect("the reader refuses");
        assert!(matches!(e, store::StoreError::Invalid(_)), "{e}");
    }
    assert_eq!(
        db_state(&d),
        before,
        "neither open changed or reset the file"
    );
    let c = rusqlite::Connection::open_with_flags(
        d.join("graph.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (components, version): (String, i64) = c
        .query_row(
            "SELECT (SELECT value FROM meta WHERE key = 'components'), (SELECT value FROM meta WHERE key = 'graph_version')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((components.as_str(), version), (old, 2));
}

fn write_tree(root: &std::path::Path) {
    use common::put;
    put(
        root,
        "Cargo.toml",
        "[package]\nname = \"guard\"\nedition = \"2021\"\n",
    );
    put(
        root,
        "src/lib.rs",
        "pub mod a;\npub fn run() { a::helper(); }\n",
    );
    put(
        root,
        "src/a.rs",
        "pub fn helper() {}\npub struct S;\nimpl S { pub fn m(&self) { helper(); } }\n",
    );
    put(
        root,
        "web/tsconfig.json",
        "{\"compilerOptions\": {\"strict\": true}}\n",
    );
    put(
        root,
        "web/a.ts",
        "export function helper(): number { return 1; }\nexport class K { m() { return helper(); } }\n",
    );
    put(
        root,
        "web/b.ts",
        "import { helper, K } from './a';\nexport const x = helper() + new K().m();\n",
    );
    put(root, "docs/readme.txt", "plain\n");
    // files no partition owns carry the detector's label in the dump (S5-1)
    put(root, "tools/run.py", "print(1)\n");
    put(root, "tools/api.h", "class A {};\n");
}

/// O-8: the output of the extractors and binders for the same bytes changes only with a version bump. The history file
/// lists one dump hash for each components text this crate has had; a changed output under an unchanged identity, or a
/// new identity with no line, fails here.
#[test]
fn version_guard() {
    let base = common::tmp("version_guard");
    let root = base.join("root");
    write_tree(&root);
    let mut dumps = vec![];
    for (name, dump) in [
        ("rust", common::rust_full_dump(&root, &base.join("rust"))),
        ("ts", common::ts_full_dump(&root, &base.join("ts"))),
    ] {
        assert!(
            dump.contains("\n") && dump.contains("symbol\t"),
            "{name} built nothing"
        );
        dumps.push(dump);
    }
    // Preserve the Rust and TS witnesses above and exercise the document partition in its mixed view.
    common::put(
        &root,
        "docs/guide.md",
        "# Guide\n\n[here](#guide) [line](readme.txt:1) [gone](absent.md) `guard::a::helper` `helper()` `missing()`\n",
    );
    let md = base.join("markdown");
    common::indexer_with(&root, &md, provemap_engine::markdown::mixed())
        .sweep()
        .unwrap();
    let graph = common::dump(&md);
    assert!(
        graph.contains("anchor\t") && graph.contains("md.mention") && graph.contains("\tsilent")
    );
    dumps.push(graph);
    let hash = |text: &str| blake3::hash(text.as_bytes()).to_hex().to_string();
    let components = hash(&data_dir::components_text_of(COMPONENTS));
    let output = hash(&dumps.join("\n--\n"));
    let history = include_str!("identity_history.txt");
    let known: Vec<&str> = history
        .lines()
        .filter_map(|l| l.strip_prefix(components.as_str()))
        .collect();
    let line = format!("{components} {output}");
    match known.as_slice() {
        [] => panic!("a new identity: append this line to tests/identity_history.txt\n{line}"),
        [rest] if rest.trim() == output => {}
        _ => panic!(
            "the output changed under an unchanged identity: bump the extractor or resolver version\nhistory: {known:?}\nnow:     {line}"
        ),
    }
}

/// A copy of a store whose foreign identity sits only in its WAL (the writer that made it still holds its connection, so
/// nothing was checkpointed): a hand-copied or crash-left file.
fn foreign_identity_in_wal(name: &str) -> (std::path::PathBuf, rusqlite::Connection) {
    let source = dir(&format!("{name}_source"));
    drop(Writer::open(&source).unwrap().unwrap());
    let c = rusqlite::Connection::open(source.join("graph.db")).unwrap();
    c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    c.execute(
        "UPDATE meta SET value = 'schema=2' WHERE key = 'components'",
        [],
    )
    .unwrap();
    let copy = dir(name);
    for n in ["graph.db", "graph.db-wal", "writer.lock"] {
        std::fs::copy(source.join(n), copy.join(n)).unwrap();
    }
    (copy, c)
}

/// Review 172 F2: refusing a store must not write its main file; a read/write connection that closes checkpoints the WAL.
#[test]
fn components_mismatch_with_a_pending_wal_leaves_graph_db_untouched() {
    let (reader_copy, _held_1) = foreign_identity_in_wal("wal_reader");
    let before = std::fs::read(reader_copy.join("graph.db")).unwrap();
    assert!(matches!(
        Reader::open(&reader_copy),
        Err(store::StoreError::Invalid(_))
    ));
    assert_eq!(
        std::fs::read(reader_copy.join("graph.db")).unwrap(),
        before,
        "the reader"
    );
    let (writer_copy, _held_2) = foreign_identity_in_wal("wal_writer");
    let before = std::fs::read(writer_copy.join("graph.db")).unwrap();
    assert!(matches!(
        Writer::open(&writer_copy),
        Err(store::StoreError::Invalid(_))
    ));
    assert_eq!(
        std::fs::read(writer_copy.join("graph.db")).unwrap(),
        before,
        "the writer"
    );
}

/// Review 172 F1: an interrupted-reset marker completes a reset of a damaged database, never of a readable one with another
/// identity.
#[test]
fn components_mismatch_beats_a_pending_reset_marker() {
    let d = dir("mismatch_reset_marker");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    drop(w);
    {
        let c = rusqlite::Connection::open(d.join("graph.db")).unwrap();
        c.execute(
            "UPDATE meta SET value = 'schema=2' WHERE key = 'components'",
            [],
        )
        .unwrap();
    }
    std::fs::write(d.join("graph.db.reset"), b"").unwrap();
    let before = db_state(&d);
    let e = Writer::open(&d).err().expect("the writer refuses");
    assert!(matches!(e, store::StoreError::Invalid(_)), "{e}");
    assert_eq!(
        db_state(&d),
        before,
        "database, sidecars and the marker are as found"
    );
    assert!(d.join("graph.db.reset").exists());
}

#[test]
fn reserved_document_targets_are_checked_on_write_and_commit() {
    let d = dir("document_keys");
    let mut writer = Writer::open(&d).unwrap().unwrap();
    let mut source = version_facts("source.md", 1);
    source.file.language = "markdown".into();
    source.symbols.clear();
    source.sites[0].kind = "link".into();
    let mut destination = version_facts("target.md", 1);
    destination.file.language = "markdown".into();
    destination.symbols.clear();
    destination.sites.clear();
    destination.anchors.push(Anchor {
        anchor: "intro".into(),
        span: Span { start: 0, end: 5 },
        explicit: false,
        text: Some("Intro".into()),
    });
    let mut edge = resolved("source.md", SITE, key("target.md", "intro", 0));
    edge.kind = EdgeKind::DocLink;
    edge.site.kind = "link".into();
    edge.targets[0].kind = "@anchor".into();
    edge.targets[0].qualified_name = "intro".into();
    let mut t = writer.begin().unwrap();
    t.replace_file(&source).unwrap();
    t.replace_file(&destination).unwrap();
    t.set_edge(&edge).unwrap();
    t.commit().unwrap();
    for (kind, name, ordinal) in [
        ("@file", "other.md", 0),
        ("@line", "target.md", 0),
        ("@line", "target.md", 2),
        ("@anchor", "intro", 1),
        ("@anchor", "absent", 0),
    ] {
        let mut bad = edge.clone();
        let target = &mut bad.targets[0];
        target.kind = kind.into();
        target.qualified_name = name.into();
        target.ordinal = ordinal;
        let mut t = writer.begin().unwrap();
        assert!(t.set_edge(&bad).is_err());
        assert!(t.commit().is_err());
    }
    let mut bad = edge.clone();
    bad.kind = EdgeKind::Calls;
    assert!(writer.begin().unwrap().set_edge(&bad).is_err());
    let mut t = writer.begin().unwrap();
    destination.anchors.clear();
    t.replace_file(&destination).unwrap();
    assert!(t.commit().is_err());
    let mut t = writer.begin().unwrap();
    t.remove_file("target.md").unwrap();
    assert!(t.commit().is_err());
}
