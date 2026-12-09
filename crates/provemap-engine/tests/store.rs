//! Storage contracts (docs/architecture.md §2, §5, §11) and acceptance A4 (a) and (c) with in-process readers.

use provemap_engine::data_dir::{self, Lease};
use provemap_engine::model::{
    Anchor, Edge, EdgeKind, FileFacts, Reason, Site, SiteKey, Span, Status,
};
use provemap_engine::store::{self, MinVersion, Reader, Writer};
use std::time::{Duration, Instant};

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
    assert_eq!(Reason::ALL.len(), 19);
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
