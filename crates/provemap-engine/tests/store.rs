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

#[test]
fn queue_v3_refuses_unlabelled_legacy_artifacts() {
    for artifact in ["graph.db", "graph.db-wal", "graph.db-shm", "graph.db.reset"] {
        let d = dir(&format!("legacy_{artifact}"));
        let path = d.join(artifact);
        std::fs::write(&path, b"").unwrap();
        assert!(Writer::open(&d).is_err(), "opened with {artifact}");
        assert!(Reader::open(&d).is_err(), "reader opened with {artifact}");
        assert_eq!(std::fs::read(path).unwrap(), b"");
        assert!(!d.join("store-format").exists());
    }
}

#[test]
fn queue_v3_writer_labels_the_compiled_format_without_touching_unrelated_files() {
    let d = dir("format_v3");
    let unrelated = d.join("notes");
    std::fs::write(&unrelated, b"keep").unwrap();
    assert!(Reader::open(&d).is_err());
    assert!(!d.join("store-format").exists());
    Writer::open(&d).unwrap().unwrap();
    assert_eq!(
        std::fs::read(d.join("store-format")).unwrap(),
        b"provemap-store-format-v1\nschema=4"
    );
    assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
}

#[test]
fn queue_v3_minimum_read_does_not_reach_during_recovery() {
    let d = dir("minimum_recovery");
    let mut w = Writer::open(&d).unwrap().unwrap();
    commit_version(&mut w);
    let min = MinVersion {
        db_epoch: w.db_epoch().unwrap(),
        graph_version: 2,
    };
    let mut tx = w.begin().unwrap();
    tx.set_meta("watch_recovery_pending", "true").unwrap();
    tx.commit().unwrap();
    let mut r = Reader::open(&d).unwrap();
    assert_eq!(
        r.read_min(&min, Duration::ZERO, |_| Ok(()))
            .unwrap()
            .reached,
        Some(false)
    );
    assert_eq!(r.read(|_| Ok(())).unwrap().graph_version, 2);
}

const LABEL_V4: &[u8] = b"provemap-store-format-v1\nschema=4";

fn incompatible<T>(position: store::Result<T>) {
    assert!(matches!(position, Err(store::StoreError::Incompatible(_))));
}

#[test]
fn queue_v3_admission_preserves_incompatible_and_unverifiable_store_bytes() {
    for (case, label) in [
        ("invalid", &b"broken provenance"[..]),
        ("foreign", &b"provemap-store-format-v1\nschema=2"[..]),
        ("oversized", &vec![b'x'; 4097][..]),
    ] {
        let d = dir(case);
        std::fs::write(d.join("store-format"), label).unwrap();
        incompatible(Reader::open(&d));
        incompatible(Writer::open(&d));
        let damage = [0x5a; 4096];
        std::fs::write(d.join("graph.db"), damage).unwrap();
        std::fs::write(d.join("graph.db.reset"), b"reset").unwrap();
        incompatible(Reader::open(&d));
        incompatible(Writer::open(&d));
        assert_eq!(std::fs::read(d.join("graph.db")).unwrap(), damage);
        assert_eq!(std::fs::read(d.join("graph.db.reset")).unwrap(), b"reset");
        assert_eq!(std::fs::read(d.join("store-format")).unwrap(), label);
    }

    let d = dir("artifact_is_directory");
    std::fs::create_dir(d.join("graph.db-wal")).unwrap();
    incompatible(Reader::open(&d));
    incompatible(Writer::open(&d));
    assert!(d.join("graph.db-wal").is_dir());
    assert!(!d.join("store-format").exists());
}

#[test]
fn queue_v3_writer_resumes_each_label_publication_stage() {
    for case in [
        "temporary",
        "label",
        "label_shm",
        "zero",
        "pre_meta",
        "pre_meta_wal",
        "pre_meta_unpaired_wal",
        "reset",
    ] {
        let d = dir(&format!("format_{case}"));
        let temporary = d.join("store-format.interrupted.tmp");
        std::fs::write(&temporary, b"partial bytes").unwrap();
        if case != "temporary" {
            std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
        }
        match case {
            "zero" => std::fs::write(d.join("graph.db"), b"").unwrap(),
            "label_shm" => std::fs::write(d.join("graph.db-shm"), b"stale coordination").unwrap(),
            "pre_meta" | "pre_meta_wal" => {
                let conn = rusqlite::Connection::open(d.join("graph.db")).unwrap();
                conn.pragma_update(None, "user_version", 1).unwrap();
                if case == "pre_meta_wal" {
                    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
                }
            }
            "pre_meta_unpaired_wal" => {
                let source = d.join("generated.db");
                let conn = rusqlite::Connection::open(&source).unwrap();
                conn.pragma_update(None, "journal_mode", "WAL").unwrap();
                conn.pragma_update(None, "user_version", 1).unwrap();
                std::fs::copy(source, d.join("graph.db")).unwrap();
                assert!(
                    std::fs::copy(d.join("generated.db-wal"), d.join("graph.db-wal")).unwrap() > 32
                );
            }
            "reset" => {
                std::fs::write(d.join("graph.db.reset"), b"").unwrap();
                std::fs::write(d.join("graph.db-wal"), b"").unwrap();
            }
            _ => {}
        }
        if case == "reset" {
            let before = sqlite_artifacts(&d);
            assert!(matches!(
                Reader::open(&d),
                Err(store::StoreError::Corrupt(_))
            ));
            assert!(sqlite_artifacts(&d) == before);
        } else {
            let artifacts = || -> std::collections::BTreeMap<_, _> {
                std::fs::read_dir(&d)
                    .unwrap()
                    .map(|entry| {
                        let entry = entry.unwrap();
                        (entry.file_name(), std::fs::read(entry.path()).unwrap())
                    })
                    .collect()
            };
            let mut before = artifacts();
            let outcome = Reader::open(&d).err();
            assert!(
                matches!(outcome, Some(store::StoreError::NotInitialized)),
                "{case}: {outcome:?}"
            );
            let mut after = artifacts();
            if before.contains_key(std::ffi::OsStr::new("graph.db")) {
                let shm = std::ffi::OsStr::new("graph.db-shm");
                before.remove(shm);
                after.remove(shm);
                let wal = std::ffi::OsStr::new("graph.db-wal");
                if !before.contains_key(wal) {
                    after.remove(wal);
                }
            }
            assert!(after == before, "{case}: a reader changed store artifacts");
        }
        if case == "temporary" {
            assert!(!d.join("store-format").exists());
        }
        let w = Writer::open(&d).unwrap().unwrap();
        assert_eq!(w.graph_version().unwrap(), 0);
        assert_eq!(std::fs::read(d.join("store-format")).unwrap(), LABEL_V4);
        assert_eq!(std::fs::read(temporary).unwrap(), b"partial bytes");
        assert!(!d.join("graph.db.reset").exists());
        assert_eq!(
            Reader::open(&d)
                .unwrap()
                .read(|_| Ok(()))
                .unwrap()
                .graph_version,
            0
        );
    }
}

#[test]
fn queue_v3_readable_component_mismatch_outweighs_reset() {
    for missing in [false, true] {
        let d = dir(if missing {
            "format_missing_components"
        } else {
            "format_old_components"
        });
        std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
        let conn = rusqlite::Connection::open(d.join("graph.db")).unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value);")
            .unwrap();
        if !missing {
            conn.execute_batch("INSERT INTO meta VALUES ('components', 'schema=2');")
                .unwrap();
        }
        drop(conn);
        let original = std::fs::read(d.join("graph.db")).unwrap();
        std::fs::write(d.join("graph.db.reset"), b"keep").unwrap();
        incompatible(Reader::open(&d));
        incompatible(Writer::open(&d));
        assert_eq!(std::fs::read(d.join("graph.db")).unwrap(), original);
        assert_eq!(std::fs::read(d.join("graph.db.reset")).unwrap(), b"keep");
    }
}

#[test]
fn queue_v3_default_path_leaves_schema_two_and_its_hash_unchanged() {
    let d = dir("format_schema_separation");
    let base = d.join("cache");
    let root = r"C:\Example\Root";
    let old = data_dir::data_dir(&base, root, &data_dir::engine_id(&[("schema", 2)]));
    let current = data_dir::data_dir(&base, root, &data_dir::engine_id(data_dir::COMPONENTS));
    assert_ne!(old, current);
    std::fs::create_dir_all(&old).unwrap();
    let conn = rusqlite::Connection::open(old.join("graph.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value);
                        INSERT INTO meta VALUES ('components', 'schema=2');",
    )
    .unwrap();
    drop(conn);
    let bytes = std::fs::read(old.join("graph.db")).unwrap();
    incompatible(Writer::open(&old));
    incompatible(Reader::open(&old));
    Writer::open(&current).unwrap().unwrap();
    assert_eq!(std::fs::read(old.join("graph.db")).unwrap(), bytes);
    assert!(!old.join("store-format").exists());
}

#[cfg(windows)]
#[test]
fn queue_v3_unavailable_label_or_database_is_never_reset() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = dir("format_unavailable");
    drop(Writer::open(&d).unwrap().unwrap());
    let label = d.join("store-format");
    let db = d.join("graph.db");
    let bytes = std::fs::read(&db).unwrap();
    for path in [&label, &db] {
        let exclusive = std::fs::File::options()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap();
        for error in [
            Reader::open(&d).err().unwrap(),
            Writer::open(&d).err().unwrap(),
        ] {
            assert!(!store::is_corrupt(&error), "{error}");
            assert!(
                !matches!(error, store::StoreError::Incompatible(_)),
                "{error}"
            );
        }
        assert!(!d.join("graph.db.reset").exists());
        drop(exclusive);
    }
    assert_eq!(std::fs::read(db).unwrap(), bytes);
    assert_eq!(std::fs::read(label).unwrap(), LABEL_V4);
}

#[test]
fn queue_v3_sqlite_busy_does_not_authorize_an_interrupted_reset() {
    let d = dir("format_sqlite_busy");
    drop(Writer::open(&d).unwrap().unwrap());
    let conn = rusqlite::Connection::open(d.join("graph.db")).unwrap();
    conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
    let original = std::fs::read(d.join("graph.db")).unwrap();
    conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
    std::fs::write(d.join("graph.db.reset"), b"keep").unwrap();
    let error = Writer::open(&d).err().unwrap();
    assert!(!store::is_corrupt(&error), "{error}");
    assert!(matches!(error, store::StoreError::Sqlite(error)
        if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)));
    assert_eq!(std::fs::read(d.join("graph.db.reset")).unwrap(), b"keep");
    conn.execute_batch("ROLLBACK").unwrap();
    drop(conn);
    assert_eq!(std::fs::read(d.join("graph.db")).unwrap(), original);
}

#[test]
fn conflicting_or_nocase_components_cannot_authorize_reset() {
    for (case, schema) in [
        ("nocase", "CREATE TABLE meta (key TEXT, value TEXT COLLATE NOCASE);
                    INSERT INTO meta VALUES ('components', 'SCHEMA=4');"),
        ("duplicate", "CREATE TABLE meta (key TEXT, value TEXT);
                       INSERT INTO meta VALUES ('components', 'schema=4'), ('components', 'schema=2');"),
        ("collated_key", "CREATE TABLE meta (key TEXT COLLATE NOCASE, value TEXT);
                         INSERT INTO meta VALUES ('COMPONENTS', 'schema=4');"),
    ] {
        for reset in [false, true] {
            let d = dir(&format!("format_components_{case}_{reset}"));
            std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
            let db = d.join("graph.db");
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch(schema).unwrap();
            drop(conn);
            let original = std::fs::read(&db).unwrap();
            if reset {
                std::fs::write(d.join("graph.db.reset"), b"keep").unwrap();
            }
            incompatible(Reader::open(&d));
            incompatible(Writer::open(&d));
            assert!(std::fs::read(db).unwrap() == original, "{case}");
            if reset {
                assert_eq!(std::fs::read(d.join("graph.db.reset")).unwrap(), b"keep");
            }
        }
    }
}

#[test]
fn rtrim_components_conflict_cannot_authorize_reset() {
    let d = dir("format_components_rtrim_reset");
    std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
    let conn = rusqlite::Connection::open(d.join("graph.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT COLLATE RTRIM, value TEXT);
         INSERT INTO meta VALUES ('components', 'schema=4'), ('components ', 'schema=2');",
    )
    .unwrap();
    let matches: i64 = conn
        .query_row(
            "SELECT count(*) FROM meta WHERE key = 'components'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(matches, 2);
    drop(conn);
    std::fs::write(d.join("graph.db.reset"), b"keep").unwrap();
    std::fs::copy(d.join("graph.db"), d.join("original.db")).unwrap();
    let before = sqlite_artifacts(&d);
    let reader = Reader::open(&d).err();
    let writer = Writer::open(&d).err();
    assert!(
        matches!(reader, Some(store::StoreError::Incompatible(_)))
            && matches!(writer, Some(store::StoreError::Incompatible(_))),
        "ambiguous component lookup admitted: reader {reader:?}, writer {writer:?}"
    );
    assert!(
        sqlite_artifacts(&d) == before,
        "admission changed the store"
    );
}

fn sqlite_artifacts(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    [
        "graph.db",
        "graph.db-wal",
        "graph.db-shm",
        "graph.db-journal",
        "graph.db.reset",
        "store-format",
    ]
    .into_iter()
    .filter_map(|name| match std::fs::read(dir.join(name)) {
        Ok(bytes) => Some((name.to_string(), bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{name}: {error}"),
    })
    .collect()
}

#[test]
fn wal_store_admission_rejects_readable_foreign_components_without_changing_persistent_files() {
    let mut issues = Vec::new();
    for writer in [false, true] {
        for reset in [false, true] {
            let d = dir(&format!("format_foreign_closed_wal_{writer}_{reset}"));
            std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
            let conn = rusqlite::Connection::open(d.join("graph.db")).unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value);
                                INSERT INTO meta VALUES ('components', 'schema=2');",
            )
            .unwrap();
            drop(conn);
            assert!(!d.join("graph.db-wal").exists());
            assert!(!d.join("graph.db-shm").exists());
            if reset {
                std::fs::write(d.join("graph.db.reset"), b"keep").unwrap();
            }
            let unrelated = d.join("notes");
            std::fs::write(&unrelated, b"unrelated data").unwrap();
            let before = persistent_artifacts(&d);
            let error = if writer {
                Writer::open(&d).err()
            } else {
                Reader::open(&d).err()
            };
            let mut after = persistent_artifacts(&d);
            // The WAL was absent before admission; SQLite may need to create it.
            after.retain(|(name, _)| name != "graph.db-wal");
            if !matches!(error, Some(store::StoreError::Incompatible(_))) || after != before {
                issues.push((writer, reset, error));
            }
            assert_eq!(std::fs::read(unrelated).unwrap(), b"unrelated data");
        }
    }
    assert!(
        issues.is_empty(),
        "artifact or incompatibility changed: {issues:?}"
    );
}

#[test]
fn crashed_pre_meta_pair_keeps_its_existing_wal_and_main_during_reader_admission() {
    let d = dir("format_crashed_paired_wal");
    std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
    let src = d.join("generated.db");
    let conn = rusqlite::Connection::open(src).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "user_version", 7).unwrap();
    for suffix in ["", "-wal", "-shm"] {
        std::fs::copy(
            d.join(format!("generated.db{suffix}")),
            d.join(format!("graph.db{suffix}")),
        )
        .unwrap();
    }
    drop(conn);
    let unrelated = d.join("notes");
    std::fs::write(&unrelated, b"unrelated data").unwrap();
    let before = persistent_artifacts(&d);
    assert_eq!(before.len(), 3);
    assert!(matches!(
        Reader::open(&d),
        Err(store::StoreError::NotInitialized)
    ));
    assert!(
        persistent_artifacts(&d) == before,
        "reader changed the crashed store"
    );
    assert_eq!(std::fs::read(unrelated).unwrap(), b"unrelated data");
    let writer = Writer::open(&d).unwrap().unwrap();
    assert_eq!(writer.graph_version().unwrap(), 0);
}

#[test]
fn revision14_refuses_orphan_wal_and_rollback_journals_before_sqlite() {
    let source = dir("format_revision14_wal_source");
    let db = rusqlite::Connection::open(source.join("graph.db")).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute_batch("CREATE TABLE sample (value); INSERT INTO sample VALUES ('committed');")
        .unwrap();
    let wal = std::fs::read(source.join("graph.db-wal")).unwrap();
    assert!(wal.len() > 32);
    drop(db);

    let layouts = [
        ("legacy_journal", false, false, false, true, false),
        ("missing_journal", true, false, false, true, false),
        ("reset_missing_journal", true, false, true, true, true),
        ("zero_journal", true, true, false, true, false),
        ("reset_zero_journal", true, true, false, true, true),
        ("missing_wal", true, false, true, false, false),
        ("zero_empty_wal", true, true, true, false, false),
        ("zero_wal", true, true, true, false, false),
        ("reset_zero_wal", true, true, true, false, true),
    ];
    let mut issues = Vec::new();
    for (case, labelled, zero, with_wal, journal, reset) in layouts {
        for writer in [false, true] {
            let d = dir(&format!("format_rev14_{case}_{writer}"));
            if labelled {
                std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
            }
            if zero {
                std::fs::write(d.join("graph.db"), b"").unwrap();
            }
            if with_wal {
                let contents = if case == "zero_empty_wal" {
                    &[]
                } else {
                    wal.as_slice()
                };
                std::fs::write(d.join("graph.db-wal"), contents).unwrap();
            }
            if journal {
                std::fs::write(d.join("graph.db-journal"), b"preserve journal").unwrap();
            }
            if reset {
                std::fs::write(d.join("graph.db.reset"), b"preserve reset").unwrap();
            }
            let before = sqlite_artifacts(&d);
            let error = if writer {
                Writer::open(&d).err()
            } else {
                Reader::open(&d).err()
            };
            if !matches!(error, Some(store::StoreError::Incompatible(_)))
                || sqlite_artifacts(&d) != before
                || d.join("writer.lock").exists()
            {
                issues.push((case, writer, error));
            }
        }
    }
    assert!(
        issues.is_empty(),
        "unverifiable artifact layout entered admission: {issues:?}"
    );
}

fn persistent_artifacts(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    sqlite_artifacts(dir)
        .into_iter()
        .filter(|(name, _)| name != "graph.db-shm")
        .collect()
}

#[test]
fn revision14_applies_foreign_committed_wal_over_matching_checkpointed_components() {
    let source = dir("format_revision14_foreign_wal_source");
    let raw = rusqlite::Connection::open(source.join("graph.db")).unwrap();
    raw.pragma_update(None, "journal_mode", "WAL").unwrap();
    raw.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value);
                       INSERT INTO meta VALUES ('components', 'schema=4');",
    )
    .unwrap();
    raw.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    raw.execute_batch("UPDATE meta SET value = 'schema=2' WHERE key = 'components'")
        .unwrap();
    let main = std::fs::read(source.join("graph.db")).unwrap();
    let wal = std::fs::read(source.join("graph.db-wal")).unwrap();
    assert!(wal.len() > 32);
    let checkpoint = source.join("checkpoint.db");
    std::fs::write(&checkpoint, &main).unwrap();
    let checkpoint = rusqlite::Connection::open(checkpoint).unwrap();
    assert_eq!(
        checkpoint
            .query_row(
                "SELECT value FROM meta WHERE key = 'components'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "schema=4",
        "the main-file-only view must look compatible"
    );
    assert_eq!(
        raw.query_row(
            "SELECT value FROM meta WHERE key = 'components'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "schema=2",
        "only committed WAL replaces the checkpointed components"
    );
    drop(checkpoint);
    drop(raw);

    let mut issues = Vec::new();
    for writer in [false, true] {
        for reset in [false, true] {
            let d = dir(&format!(
                "format_rev14_committed_foreign_wal_{writer}_{reset}"
            ));
            std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
            std::fs::write(d.join("graph.db"), &main).unwrap();
            std::fs::write(d.join("graph.db-wal"), &wal).unwrap();
            if reset {
                std::fs::write(d.join("graph.db.reset"), b"keep").unwrap();
            }
            let before = persistent_artifacts(&d);
            let error = if writer {
                Writer::open(&d).err()
            } else {
                Reader::open(&d).err()
            };
            if !matches!(error, Some(store::StoreError::Incompatible(_)))
                || persistent_artifacts(&d) != before
            {
                issues.push((writer, reset, error));
            }
        }
    }
    assert!(
        issues.is_empty(),
        "committed WAL or component result changed: {issues:?}"
    );
}

#[test]
fn revision14_writer_does_not_recover_a_hot_rollback_journal_before_admission() {
    let source = dir("format_revision14_hot_journal_source");
    let raw = rusqlite::Connection::open(source.join("graph.db")).unwrap();
    raw.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value);
         INSERT INTO meta VALUES ('components', 'schema=2');
         CREATE TABLE padding (payload);
         WITH RECURSIVE x(n) AS (VALUES (1) UNION ALL SELECT n+1 FROM x WHERE n<32)
         INSERT INTO padding SELECT zeroblob(4096) FROM x;
         PRAGMA synchronous = FULL;
         PRAGMA cache_size = 3;
         BEGIN IMMEDIATE;
         UPDATE padding SET payload = randomblob(4096);",
    )
    .unwrap();
    let main = std::fs::read(source.join("graph.db")).unwrap();
    let journal = std::fs::read(source.join("graph.db-journal")).unwrap();
    assert_eq!(
        &journal[..8],
        &[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]
    );
    drop(raw);
    std::fs::write(source.join("hot-main.input"), &main).unwrap();
    std::fs::write(source.join("hot-journal.input"), &journal).unwrap();
    std::fs::write(
        source.join("hot-input-blake3.txt"),
        format!(
            "{}  hot-main.input\n{}  hot-journal.input\n",
            blake3::hash(&main).to_hex(),
            blake3::hash(&journal).to_hex(),
        ),
    )
    .unwrap();

    let d = dir("format_revision14_hot_journal");
    std::fs::write(d.join("store-format"), LABEL_V4).unwrap();
    std::fs::write(d.join("graph.db"), &main).unwrap();
    std::fs::write(d.join("graph.db-journal"), &journal).unwrap();
    let before = sqlite_artifacts(&d);
    let result = Writer::open(&d).err();
    assert!(
        matches!(result, Some(store::StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
        if error.extended_code == rusqlite::ffi::SQLITE_READONLY_ROLLBACK),
        "{result:?}"
    );
    assert!(
        sqlite_artifacts(&d) == before,
        "admission recovered the rollback journal"
    );
}

#[test]
fn revision14_healthy_writers_and_readers_coexist_in_both_opening_orders() {
    for reader_first in [false, true] {
        let d = dir(&format!("format_revision14_opening_order_{reader_first}"));
        drop(Writer::open(&d).unwrap().unwrap());
        let (mut writer, mut reader) = if reader_first {
            let reader = Reader::open(&d).unwrap();
            (Writer::open(&d).unwrap().unwrap(), reader)
        } else {
            let writer = Writer::open(&d).unwrap().unwrap();
            (writer, Reader::open(&d).unwrap())
        };
        let epoch = writer.db_epoch().unwrap();
        assert!(
            !reader
                .read(|conn| {
                    Ok(conn
                        .db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE)?)
                })
                .unwrap()
                .value
        );
        let previous = reader.read(facts_version).unwrap();
        commit_version(&mut writer);
        let next = reader.read(facts_version).unwrap();
        assert_eq!(next.value, 1);
        assert_eq!(next.graph_version, previous.graph_version + 1);
        assert_eq!(next.db_epoch, epoch);
    }
}

#[cfg(windows)]
#[test]
fn revision14_readonly_main_does_not_admit_a_writer() {
    use std::os::windows::fs::MetadataExt;

    let d = dir("format_revision14_readonly_main");
    let writer = Writer::open(&d).unwrap().unwrap();
    let epoch = writer.db_epoch().unwrap();
    drop(writer);

    let main = d.join("graph.db");
    let writable = std::fs::metadata(&main).unwrap().permissions();
    let mut readonly = writable.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&main, readonly).unwrap();
    let input = std::fs::metadata(&main).unwrap();
    assert!(input.permissions().readonly());
    std::fs::copy(&main, d.join("input-main.db")).unwrap();
    std::fs::set_permissions(d.join("input-main.db"), writable.clone()).unwrap();
    std::fs::write(
        d.join("input-attributes.txt"),
        format!(
            "Windows file attributes while opening: {:#x}\n",
            input.file_attributes()
        ),
    )
    .unwrap();

    let mut reader = Reader::open(&d).unwrap();
    let previous = reader.read(facts_version).unwrap();
    let before = persistent_artifacts(&d);
    let error = Writer::open(&d).err();
    let unchanged = persistent_artifacts(&d) == before;
    std::fs::set_permissions(&main, writable).unwrap();

    assert!(
        matches!(error, Some(store::StoreError::Io(ref error))
        if error.kind() == std::io::ErrorKind::PermissionDenied),
        "{error:?}"
    );
    assert!(unchanged, "failed admission changed persistent artifacts");
    assert_eq!(reader.read(facts_version).unwrap(), previous);
    assert!(!d.join("graph.db.reset").exists());
    let mut writer = Writer::open(&d).unwrap().expect("writer lease released");
    assert_eq!(writer.db_epoch().unwrap(), epoch);
    commit_version(&mut writer);
    let next = reader.read(facts_version).unwrap();
    assert_eq!(next.graph_version, previous.graph_version + 1);
    assert_eq!(next.value, 1);
}

/// A literal schema-3 store: its format label and a database whose components name schema 3.
fn revision15_schema_three_store(d: &std::path::Path) {
    std::fs::write(
        d.join("store-format"),
        b"provemap-store-format-v1\nschema=3",
    )
    .unwrap();
    let conn = rusqlite::Connection::open(d.join("graph.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value);
         INSERT INTO meta VALUES ('components', 'schema=3');",
    )
    .unwrap();
    drop(conn);
}

/// Every entry name in a directory with its bytes (directories as empty), sorted.
fn revision15_entries(d: &std::path::Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    let mut entries: Vec<_> = std::fs::read_dir(d)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let bytes = if entry.file_type().unwrap().is_file() {
                std::fs::read(entry.path()).unwrap()
            } else {
                Vec::new()
            };
            (entry.file_name(), bytes)
        })
        .collect();
    entries.sort();
    entries
}

#[test]
fn revision15_schema_three_directory_is_refused_before_sqlite_byte_for_byte() {
    for (case, extra) in [
        ("main", None),
        ("wal", Some(("graph.db-wal", &b"retained WAL bytes"[..]))),
        ("reset", Some(("graph.db.reset", &b"reset"[..]))),
    ] {
        let d = dir(&format!("r15_schema_three_{case}"));
        revision15_schema_three_store(&d);
        if let Some((name, bytes)) = extra {
            std::fs::write(d.join(name), bytes).unwrap();
        }
        let before = revision15_entries(&d);
        assert!(
            matches!(Writer::open(&d), Err(store::StoreError::Incompatible(_))),
            "{case}"
        );
        assert!(
            matches!(Reader::open(&d), Err(store::StoreError::Incompatible(_))),
            "{case}"
        );
        assert_eq!(revision15_entries(&d), before, "{case}");
    }
}

#[test]
fn revision15_writer_labels_schema_four_in_a_new_engine_directory() {
    let d = dir("r15_format_v4");
    Writer::open(&d).unwrap().unwrap();
    assert_eq!(
        std::fs::read(d.join("store-format")).unwrap(),
        b"provemap-store-format-v1\nschema=4"
    );
    assert_eq!(
        data_dir::engine_id(data_dir::COMPONENTS),
        data_dir::engine_id(&[("schema", 4)])
    );
    assert_ne!(
        data_dir::engine_id(data_dir::COMPONENTS),
        data_dir::engine_id(&[("schema", 3)])
    );
}

#[test]
fn revision15_default_path_leaves_schema_three_and_its_hash_unchanged() {
    let d = dir("r15_format_schema_three_separation");
    let base = d.join("cache");
    let root = r"C:\Example\Root";
    let old = data_dir::data_dir(&base, root, &data_dir::engine_id(&[("schema", 3)]));
    let current = data_dir::data_dir(&base, root, &data_dir::engine_id(data_dir::COMPONENTS));
    assert_ne!(old, current);
    std::fs::create_dir_all(&old).unwrap();
    revision15_schema_three_store(&old);
    let before = revision15_entries(&old);
    incompatible(Writer::open(&old));
    incompatible(Reader::open(&old));
    Writer::open(&current).unwrap().unwrap();
    assert_eq!(revision15_entries(&old), before);
}
