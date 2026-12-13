//! O-5 failure isolation (architecture §13).

mod common;

use common::{dump as complete_dump, full_dump, indexer, put, raw_dump, tmp};
use provemap_engine::confine::Root;
use provemap_engine::index::{Extraction, ExtractionError, Extractor, Indexer, SiteRow};
use provemap_engine::model::Edge;
use provemap_engine::store::{
    self, Completion, InputFailure, Reader, RehashOwed, StoreError, Writer,
};
use provemap_engine::toy::Toy;
use rusqlite::Connection;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn completion(data: &Path) -> Completion {
    Reader::open(data)
        .unwrap()
        .read(store::completion)
        .unwrap()
        .value
}

fn reopen<E: Extractor>(root: &Path, data: &Path, extractor: E) -> Indexer<E> {
    Indexer::new(
        Root::new(root).unwrap(),
        Writer::open(data).unwrap().unwrap(),
        extractor,
    )
}

fn db(data: &Path) -> Connection {
    Connection::open(data.join("graph.db")).unwrap()
}

fn busy() -> StoreError {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None)
        .into()
}

fn assert_withdrawn(data: &Path) {
    Reader::open(data).unwrap().read(|conn| {
        let (sites, withheld, targets): (i64, i64, i64) = conn.query_row(
            "SELECT (SELECT count(*) FROM sites),
                    (SELECT count(*) FROM edges WHERE status = 'unresolved' AND reason = 'input_pending'),
                    (SELECT count(*) FROM edge_targets)",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert!(sites > 0);
        assert_eq!(withheld, sites);
        assert_eq!(targets, 0);
        Ok(())
    }).unwrap();
}

#[test]
fn o5_empty_first_sweep_publishes_completion() {
    let base = tmp("o5_empty");
    let (root, data) = (base.join("root"), base.join("data"));
    std::fs::create_dir(&root).unwrap();
    let mut ix = indexer(&root, &data);
    assert!(ix.sweep().unwrap().version.is_some());
    assert_eq!(
        ix.writer().meta("full_sweep_seen").unwrap().as_deref(),
        Some("true")
    );
    assert_eq!(completion(&data).index_state(), "ready");
}

#[cfg(windows)]
fn lock(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn o5_unreadable_inputs_isolate_healthy_changes() {
    let base = tmp("o5_read");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let old_hash = ix.writer().files().unwrap()["a.toy"].hash.clone();
    let old = lock(&root.join("a.toy"));
    put(&root, "c.toy", "def y\n");
    let new = lock(&root.join("c.toy"));
    put(&root, "healthy.toy", "def z\n");
    let report = ix
        .update(&["A.TOY".into(), "c.toy".into(), "healthy.toy".into()])
        .unwrap();
    assert_eq!(report.changed, ["healthy.toy"]);
    let files = ix.writer().files().unwrap();
    assert_eq!(files["a.toy"].hash, old_hash);
    assert!(!files.contains_key("c.toy"));
    assert_withdrawn(&data);
    drop((old, new));
    ix.sweep().unwrap();
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[cfg(windows)]
#[test]
fn o5_unreadable_case_only_rename_retains_the_previous_spelling_until_recovery() {
    use common::{ts_full_dump, ts_indexer};

    let base = tmp("o5_unreadable_case_rename");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from './a';\nf();\n");
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let hash = ix.writer().files().unwrap()["a.ts"].hash.clone();
    for (prior, current, sweep) in [("a.ts", "A.ts", true), ("A.ts", "a.ts", false)] {
        let holding_name = root.join("renaming.ts");
        std::fs::rename(root.join(prior), &holding_name).unwrap();
        std::fs::rename(holding_name, root.join(current)).unwrap();
        let held = lock(&root.join(current));
        let report = if sweep {
            ix.sweep()
        } else {
            ix.update(&[current.into()])
        }
        .unwrap();
        assert_eq!(report.failed_inputs[current], InputFailure::IoError);
        let files = ix.writer().files().unwrap();
        assert_eq!(files[prior].hash, hash);
        assert!(!files.contains_key(current));
        assert!(raw_dump(&data).contains(&format!("symbol\t\"{prior}\"\t\"function\"\t\"f\"")));
        assert_eq!(completion(&data).index_state(), "building");
        assert_withdrawn(&data);
        drop(held);
        ix.sweep().unwrap();
        assert!(ix.writer().files().unwrap().contains_key(current));
        assert!(!ix.writer().files().unwrap().contains_key(prior));
        assert_eq!(
            complete_dump(&data),
            ts_full_dump(&root, &base.join("full"))
        );
    }
}

#[cfg(windows)]
#[test]
fn o5_locked_rules_hold_later_publication() {
    let base = tmp("o5_rules");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".gitignore", "excluded.toy\n");
    put(&root, "excluded.toy", "def x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let before = complete_dump(&data);
    let rules = lock(&root.join(".gitignore"));
    put(&root, "healthy.toy", "def y\n");
    assert!(ix.update(&[".gitignore".into()]).unwrap().version.is_none());
    assert!(
        ix.update(&["healthy.toy".into()])
            .unwrap()
            .version
            .is_none()
    );
    assert_eq!(raw_dump(&data), before);
    drop(rules);
    ix.sweep().unwrap();
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[cfg(windows)]
#[test]
fn o5_fresh_unreadable_is_pending_even_without_a_file_row() {
    use provemap_engine::{confine::Root, fresh::read_fresh, store::Reader};
    use std::time::Duration;

    let base = tmp("o5_fresh");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "healthy.toy", "def x\n");
    indexer(&root, &data).sweep().unwrap();
    put(&root, "new.toy", "def y\n");
    let held = lock(&root.join("new.toy"));
    let root_handle = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let paths = ["healthy.toy".into(), "NEW.TOY".into(), "NUL".into()];
    let (answer, freshness) = read_fresh(
        &mut reader,
        &root_handle,
        &paths,
        None,
        Duration::ZERO,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(answer.reached, Some(false));
    assert_eq!(freshness.pending, ["new.toy"]);
    assert_eq!(freshness.skipped.len(), 1);
    drop(held);
    indexer(&root, &data).sweep().unwrap();
    let (answer, _) = read_fresh(
        &mut reader,
        &root_handle,
        &paths,
        None,
        Duration::ZERO,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(answer.reached, Some(true));
}

#[derive(Clone, Default)]
struct Faults {
    extraction: Arc<AtomicBool>,
    resolve_busy: Arc<AtomicBool>,
    pause_on_busy: std::time::Duration,
    resets: Arc<AtomicUsize>,
}

impl Extractor for Faults {
    fn name(&self) -> &'static str {
        "toy"
    }

    fn language(&self, path: &str) -> Option<&'static str> {
        Toy.language(path)
    }

    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        let facts = Toy.extract(language, path, text)?;
        if self.extraction.load(Ordering::Relaxed) {
            match path {
                "timeout.toy" => return Err(ExtractionError::Timeout),
                "error.toy" => return Err(ExtractionError::Failed),
                "panic.toy" => panic!("ordinary extraction unwind"),
                "grammar.toy" => {
                    return Err(ExtractionError::Grammar(
                        tree_sitter::LanguageError::Version(0),
                    ));
                }
                _ => {}
            }
        }
        Ok(facts)
    }

    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        let edge = Toy.resolve(conn, site)?;
        if self.resolve_busy.swap(false, Ordering::Relaxed) {
            std::thread::sleep(self.pause_on_busy);
            return Err(busy());
        }
        Ok(edge)
    }

    fn reset_resolution_cache(&self) {
        self.resets.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn o5_extraction_outcomes_discard_partial_results_and_retry_the_same_bytes() {
    let base = tmp("o5_parse");
    let (root, data) = (base.join("root"), base.join("data"));
    let failures = [
        ("timeout.toy", "parse_timeout", InputFailure::ParseTimeout),
        ("error.toy", "parse_error", InputFailure::ParseError),
        ("panic.toy", "parse_panic", InputFailure::ParsePanic),
    ];
    for (path, _, _) in failures {
        put(&root, path, "def prior\nuse prior\n");
    }
    put(&root, "empty.toy", "");
    put(&root, "healthy.toy", "def x\nuse x\n");
    let faults = Faults::default();
    let mut ix = reopen(&root, &data, faults.clone());
    ix.sweep().unwrap();
    faults.extraction.store(true, Ordering::Relaxed);
    let changed = "def partial\nuse partial\n";
    let paths = failures.map(|(path, _, _)| {
        put(&root, path, changed);
        path.to_string()
    });
    let failed = ix.update(&paths).unwrap();
    for (path, status, reason) in failures {
        assert_eq!(failed.failed_inputs[path], reason);
        let file = &ix.writer().files().unwrap()[path];
        assert_eq!(file.parse_status, status);
        assert_eq!(file.hash, provemap_engine::index::hash(changed.as_bytes()));
    }
    assert_eq!(ix.writer().files().unwrap()["empty.toy"].parse_status, "ok");
    assert_withdrawn(&data);
    let graph = raw_dump(&data);
    assert!(!graph.contains("\"prior\""));
    assert!(!graph.contains("\"partial\""));
    assert_eq!(completion(&data).retryable_parses.len(), 3);
    assert!(completion(&data).require_ready().is_err());
    assert!(ix.update(&paths).unwrap().version.is_none());

    put(&root, "grammar.toy", "def invalid\n");
    let stopped = ix.update(&["grammar.toy".into()]).unwrap_err();
    assert!(stopped.to_string().contains("parser grammar setup failed"));
    assert_eq!(raw_dump(&data), graph);
    assert!(completion(&data).queued.iter().any(|p| p == "grammar.toy"));

    drop(ix);
    let mut ix = reopen(&root, &data, Toy);
    ix.sweep().unwrap();
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn o5_queue_survives_restart_and_busy_rollback_without_claiming_failure() {
    let base = tmp("o5_transaction");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\nuse x\n");
    let mut ix = indexer(&root, &data);
    let initial = ix.sweep().unwrap().version.unwrap();
    let old = complete_dump(&data);
    let paths = ["a.toy".into()];
    ix.writer().set_queue(&paths).unwrap();
    drop(ix);
    let faults = Faults::default();
    let mut ix = reopen(&root, &data, faults.clone());
    assert_eq!(completion(&data).queued, paths);
    assert!(completion(&data).failed_inputs.is_empty());
    assert_eq!(raw_dump(&data), old);
    assert!(completion(&data).require_ready().is_err());

    put(&root, "a.toy", "def y\nuse y\n");
    faults.resolve_busy.store(true, Ordering::Relaxed);
    let Err(StoreError::Sqlite(error)) = ix.update(&paths) else {
        panic!("expected the injected resolver BUSY");
    };
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    assert_eq!(faults.resets.load(Ordering::Relaxed), 1);
    assert_eq!(ix.writer().graph_version().unwrap(), initial);
    assert_eq!(completion(&data).queued, [".git/HEAD", "a.toy"]);
    assert_eq!(raw_dump(&data), old);

    faults.resolve_busy.store(false, Ordering::Relaxed);
    assert_eq!(ix.sweep().unwrap().version, Some(initial + 1));
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn o5_typescript_world_rebinds_after_rollback_at_the_same_total_changes() {
    use provemap_engine::typescript::TypeScript;
    use std::sync::Mutex;

    struct TsFault<'a> {
        typescript: &'a TypeScript,
        fail: &'a AtomicBool,
        attempted: &'a Mutex<Option<(SiteRow, u64)>>,
    }

    impl Extractor for TsFault<'_> {
        fn name(&self) -> &'static str {
            "typescript"
        }

        fn language(&self, path: &str) -> Option<&'static str> {
            self.typescript.language(path)
        }

        fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
            self.typescript.extract(language, path, text)
        }

        fn resolution_input(&self, path: &str) -> bool {
            self.typescript.resolution_input(path)
        }

        fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
            let edge = self.typescript.resolve(conn, site)?;
            if self.fail.load(Ordering::Relaxed) {
                assert_eq!(edge.targets[0].path, "b.ts");
                *self.attempted.lock().unwrap() = Some((site.clone(), conn.total_changes()));
                return Err(busy());
            }
            Ok(edge)
        }

        fn reset_resolution_cache(&self) {
            self.typescript.reset_resolution_cache();
        }
    }

    let base = tmp("o5_ts_world");
    let (root, data) = (base.join("root"), base.join("data"));
    let config =
        |module: &str| format!(r#"{{"compilerOptions":{{"paths":{{"x":["./{module}.ts"]}}}}}}"#);
    put(&root, "tsconfig.json", config("a"));
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "b.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    let typescript = TypeScript::default();
    let fail = AtomicBool::new(false);
    let attempted = Mutex::new(None);
    let mut ix = reopen(
        &root,
        &data,
        TsFault {
            typescript: &typescript,
            fail: &fail,
            attempted: &attempted,
        },
    );
    ix.sweep().unwrap();
    let before = complete_dump(&data);
    put(&root, "tsconfig.json", config("b"));
    fail.store(true, Ordering::Relaxed);
    assert!(matches!(
        ix.update(&["tsconfig.json".into()]),
        Err(StoreError::Sqlite(_))
    ));
    let (site, stamp) = attempted.lock().unwrap().take().unwrap();
    assert_eq!(raw_dump(&data), before);
    assert_eq!(completion(&data).queued, [".git/HEAD", "tsconfig.json"]);
    {
        let probe = ix.writer().begin().unwrap();
        assert_eq!(probe.conn().total_changes(), stamp);
        let edge = typescript.resolve(probe.conn(), &site).unwrap();
        assert_eq!(edge.targets[0].path, "a.ts");
    }
    fail.store(false, Ordering::Relaxed);
    ix.sweep().unwrap();
    assert_eq!(
        complete_dump(&data),
        common::ts_full_dump(&root, &base.join("full"))
    );
}

#[cfg(windows)]
#[test]
fn o5_missing_and_permanent_refusal_clear_owed_work() {
    let base = tmp("o5_remove");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    for (path, too_large) in [("a.toy", true), ("new.toy", false)] {
        if !too_large {
            put(&root, path, "def absent\n");
        }
        let held = lock(&root.join(path));
        let paths = [path.to_string()];
        let report = ix.update(&paths).unwrap();
        assert_eq!(report.failed_inputs[path], InputFailure::IoError);
        assert_withdrawn(&data);
        drop(held);
        if too_large {
            std::fs::OpenOptions::new()
                .write(true)
                .open(root.join(path))
                .unwrap()
                .set_len(provemap_engine::confine::MAX_FILE + 1)
                .unwrap();
        } else {
            std::fs::remove_file(root.join(path)).unwrap();
        }
        let report = ix.update(&paths).unwrap();
        assert_eq!(report.changed.is_empty(), !too_large);
        assert!(report.version.is_some());
        assert!(report.failed_inputs.is_empty());
        assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
    }
}

#[cfg(windows)]
#[test]
fn o5_exclude_or_nested_marker_holds_publication_even_after_a_failed_recovery_commit() {
    use provemap_engine::fresh::read_fresh;
    use std::time::Duration;

    for (case, rule, content) in [
        ("o5_exclude", ".git/info/exclude", "nested/\n"),
        ("o5_marker", "nested/.git", "gitdir: ../ignored\n"),
    ] {
        let base = tmp(case);
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, "nested/a.toy", "def x\n");
        put(&root, "stay.toy", "use x\n");
        let mut ix = indexer(&root, &data);
        let published = ix.sweep().unwrap().version.unwrap();
        let old = complete_dump(&data);
        put(&root, rule, content);
        let held = lock(&root.join(rule));
        let root_handle = Root::new(&root).unwrap();
        let mut reader = Reader::open(&data).unwrap();
        let (answer, observed) = read_fresh(
            &mut reader,
            &root_handle,
            &["nested/a.toy".into()],
            None,
            Duration::ZERO,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(answer.reached, Some(false));
        assert!(observed.discovery_pending);
        assert!(!observed.completion.discovery_pending);
        assert!(!completion(&data).discovery_pending);

        if case == "o5_exclude" {
            let (answer, observed) =
                read_fresh(&mut reader, &root_handle, &[], None, Duration::ZERO, |_| {
                    Ok(())
                })
                .unwrap();
            assert_eq!(answer.reached, Some(false));
            assert!(observed.discovery_pending);
            assert!(!observed.completion.discovery_pending);
            assert!(ix.update(&[]).unwrap().discovery_pending);
        }

        assert!(ix.update(&[rule.into()]).unwrap().discovery_pending);
        put(&root, "stay.toy", "def y\nuse y\n");
        assert!(ix.update(&["stay.toy".into()]).unwrap().discovery_pending);
        assert_eq!(raw_dump(&data), old);
        drop(held);

        let inject = db(&data);
        inject.execute_batch(
            "CREATE TRIGGER abort_publication BEFORE UPDATE ON meta WHEN OLD.key = 'graph_version'
             BEGIN SELECT RAISE(ABORT, 'publication aborted for test'); END;",
        ).unwrap();
        assert!(ix.sweep().is_err());
        assert_eq!(ix.writer().graph_version().unwrap(), published);
        assert!(completion(&data).discovery_pending);
        assert_eq!(raw_dump(&data), old);
        inject
            .execute_batch("DROP TRIGGER abort_publication")
            .unwrap();

        assert!(ix.sweep().unwrap().version.is_some());
        assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
    }
}

#[cfg(windows)]
#[test]
fn o5_head_debt_allows_consecutive_unrelated_edits_without_rehashing() {
    let base = tmp("o5_head_debt");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "old\n");
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    put(&root, "sentinel.toy", "def sentinel\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let locked_head = lock(&root.join(".git/HEAD"));
    put(&root, "healthy.toy", "def healthy\n");
    let report = ix.update(&["healthy.toy".into()]).unwrap();
    assert_eq!(report.rehash_owed, Some(RehashOwed::Unavailable));
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
    assert!(report.failed_inputs.is_empty());
    assert_withdrawn(&data);
    drop(locked_head);

    put(&root, ".git/HEAD", "new\n");
    let locked_source = lock(&root.join("a.toy"));
    let report = ix.update(&[".git/HEAD".into()]).unwrap();
    let owed = Some(RehashOwed::Target(Some("new".into())));
    assert_eq!(report.rehash_owed, owed);
    assert_eq!(report.failed_inputs["a.toy"], InputFailure::IoError);
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
    drop(ix);
    let mut ix = reopen(&root, &data, Toy);
    let sentinel = lock(&root.join("sentinel.toy"));
    for text in ["def first\n", "def second\n"] {
        put(&root, "healthy.toy", text);
        let report = ix.update(&["healthy.toy".into()]).unwrap();
        assert_eq!(report.changed, ["healthy.toy"]);
        assert_eq!(report.rehash_owed, owed);
        assert_eq!(report.failed_inputs.len(), 1);
        assert_eq!(report.failed_inputs["a.toy"], InputFailure::IoError);
        assert_withdrawn(&data);
    }
    drop((locked_source, sentinel));
    ix.update(&[".git/HEAD".into()]).unwrap();
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("new"));
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[cfg(windows)]
#[test]
fn o5_discovery_recovery_rehashes_even_when_the_recorded_head_matches_again() {
    for (case, head_unavailable) in [
        ("o5_admit_head_changed", false),
        ("o5_admit_head_locked", true),
    ] {
        let base = tmp(case);
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, ".git/HEAD", "old\n");
        put(&root, ".gitignore", "");
        put(&root, "a.toy", "def x\n");
        put(&root, "b.toy", "use x\n");
        let mut ix = indexer(&root, &data);
        ix.sweep().unwrap();
        let before = complete_dump(&data);

        let rules = lock(&root.join(".gitignore"));
        let head = if head_unavailable {
            Some(lock(&root.join(".git/HEAD")))
        } else {
            put(&root, ".git/HEAD", "new\n");
            None
        };
        common::rewrite_keeping_stats(&root.join("a.toy"), "def y\n");
        let report = ix.update(&[".git/HEAD".into()]).unwrap();
        assert!(report.discovery_pending);
        assert!(report.version.is_none());
        assert_eq!(raw_dump(&data), before);
        assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
        drop((ix, rules, head));
        put(&root, ".git/HEAD", "old\n");

        let mut ix = reopen(&root, &data, Toy);
        assert!(completion(&data).discovery_pending);
        assert!(ix.sweep().unwrap().changed.contains(&"a.toy".into()));
        assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
        assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
    }
}

#[cfg(windows)]
#[test]
fn o5_head_observed_before_a_busy_commit_owes_hashing_after_restart() {
    use std::sync::Mutex;
    use std::time::Duration;

    struct TakeWriter<'a> {
        data: &'a Path,
        block: &'a AtomicBool,
        held: &'a Mutex<Option<Connection>>,
    }

    impl Extractor for TakeWriter<'_> {
        fn name(&self) -> &'static str {
            "toy"
        }

        fn language(&self, path: &str) -> Option<&'static str> {
            Toy.language(path)
        }

        fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
            if path == "healthy.toy" && self.block.swap(false, Ordering::Relaxed) {
                let conn = db(self.data);
                let queued: bool = conn
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM queue WHERE path = 'healthy.toy')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert!(queued);
                conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                *self.held.lock().unwrap() = Some(conn);
            }
            Toy.extract(language, path, text)
        }

        fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
            Toy.resolve(conn, site)
        }
    }

    let base = tmp("o5_head_busy_restart");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "old\n");
    put(&root, "a.toy", "def x\n");
    put(&root, "healthy.toy", "use x\n");
    let block = AtomicBool::new(false);
    let held = Mutex::new(None);
    let mut ix = reopen(
        &root,
        &data,
        TakeWriter {
            data: &data,
            block: &block,
            held: &held,
        },
    );
    ix.sweep().unwrap();
    let before = complete_dump(&data);
    {
        let tx = ix.writer().begin().unwrap();
        tx.conn().busy_timeout(Duration::ZERO).unwrap();
    }
    let head = lock(&root.join(".git/HEAD"));
    common::rewrite_keeping_stats(&root.join("a.toy"), "def y\n");
    put(&root, "healthy.toy", "use y\n");
    block.store(true, Ordering::Relaxed);
    let Err(StoreError::Sqlite(error)) = ix.update(&["healthy.toy".into()]) else {
        panic!("the second SQLite writer did not block publication");
    };
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    held.lock()
        .unwrap()
        .take()
        .unwrap()
        .execute_batch("ROLLBACK")
        .unwrap();
    assert_eq!(raw_dump(&data), before);
    let pending = completion(&data);
    assert!(pending.rehash_owed.is_none());
    assert_eq!(pending.queued, [".git/HEAD", "healthy.toy"]);
    drop((ix, head));

    let mut ix = reopen(&root, &data, Toy);
    assert!(ix.sweep().unwrap().changed.contains(&"a.toy".into()));
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[cfg(windows)]
#[test]
fn o5_permanently_refused_head_is_skipped_without_erasing_history_or_owing_retries() {
    let base = tmp("o5_refused_head");
    let (root, data) = (base.join("root"), base.join("data"));
    let head = root.join(".git").join("HEAD");
    let make_oversized = || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&head)
            .unwrap()
            .set_len(provemap_engine::confine::MAX_FILE + 1)
            .unwrap();
    };
    put(&root, ".git/HEAD", "old\n");
    put(&root, "a.toy", "def x\nuse x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let before = complete_dump(&data);

    make_oversized();
    let refused = ix.sweep().unwrap();
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
    assert_eq!(refused.skipped, [(".git/HEAD".into(), "too_large".into())]);
    assert!(refused.rehash_owed.is_none() && refused.version.is_none());
    assert_eq!(complete_dump(&data), before);

    put(&root, ".git/HEAD", "old\n");
    let held = lock(&head);
    assert_eq!(
        ix.sweep().unwrap().rehash_owed,
        Some(RehashOwed::Unavailable)
    );
    common::rewrite_keeping_stats(&root.join("a.toy"), "def y\nuse y\n");
    drop(held);
    make_oversized();

    let recovered = ix.sweep().unwrap();
    assert_eq!(recovered.skipped, refused.skipped);
    assert!(recovered.rehash_owed.is_none());
    assert_eq!(recovered.changed, ["a.toy"]);
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));

    common::rewrite_keeping_stats(&root.join("a.toy"), "def z\nuse z\n");
    assert_eq!(ix.rehash().unwrap().changed, ["a.toy"]);
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));

    let target = base.join("outside");
    std::fs::create_dir(&target).unwrap();
    std::fs::remove_file(&head).unwrap();
    let command = std::process::Command::new("cmd.exe")
        .args(["/c", "mklink", "/J"])
        .arg(&head)
        .arg(&target)
        .output()
        .unwrap();
    assert!(command.status.success(), "mklink /J failed: {command:?}");
    let refused_link = ix.sweep().unwrap();
    assert_eq!(
        refused_link.skipped,
        [(".git/HEAD".into(), "reparse_point".into())]
    );
    assert!(refused_link.rehash_owed.is_none() && refused_link.version.is_none());
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
}

#[cfg(windows)]
#[test]
fn o5_fresh_latches_unavailable_before_a_same_snapshot_recovery() {
    use provemap_engine::fresh::read_fresh;
    use std::time::{Duration, Instant};

    let base = tmp("o5_fresh_latch");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "healthy.toy", "def x\n");
    put(&root, "other.toy", "def unrelated\n");
    put(&root, "invalid.toy", [0xff]);
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let unrelated = lock(&root.join("other.toy"));
    ix.update(&["other.toy".into()]).unwrap();
    let root_handle = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let (answer, observed) = read_fresh(
        &mut reader,
        &root_handle,
        &["HEALTHY.TOY".into(), "invalid.toy".into()],
        None,
        Duration::ZERO,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(answer.reached, Some(true));
    assert_eq!(
        observed.skipped,
        [("invalid.toy".into(), "unsupported_encoding".into())]
    );
    assert_eq!(observed.completion.index_state(), "building");

    put(&root, "추가.toy", "def y\n");
    let held = lock(&root.join("추가.toy"));
    let paths = ["healthy.toy".into(), "추가.TOY".into(), "NUL".into()];
    let failed = ix.update(&["추가.TOY".into()]).unwrap();
    let start = Instant::now();
    let (answer, observed) = read_fresh(
        &mut reader,
        &root_handle,
        &paths,
        None,
        Duration::from_secs(2),
        |conn| {
            drop((held, unrelated));
            ix.sweep()?;
            let old: i64 = conn.query_row(
                "SELECT count(*) FROM files WHERE path = '추가.toy'",
                [],
                |row| row.get(0),
            )?;
            Ok(old)
        },
    )
    .unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(answer.reached, Some(false));
    assert_eq!(answer.graph_version, failed.version.unwrap());
    assert_eq!(answer.value, 0);
    assert_eq!(observed.pending, ["추가.toy"]);
    assert_eq!(observed.completion.failed_inputs.len(), 2);
    let (answer, observed) = read_fresh(
        &mut reader,
        &root_handle,
        &paths,
        None,
        Duration::ZERO,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(answer.reached, Some(true));
    assert_eq!(observed.completion.index_state(), "ready");
}

#[cfg(windows)]
#[test]
fn o5_typescript_proof_gate_includes_json_javascript_and_path_only_inputs() {
    use common::{ts_full_dump, ts_indexer};

    for (case, config) in [
        (
            "o5_ts_allow_js",
            r#"{"compilerOptions":{"allowJs":true},"extends":"./base.json"}"#,
        ),
        ("o5_ts_unknown_allow_js", r#"{"extends":"./unknown.json"}"#),
    ] {
        let base = tmp(case);
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, "main.ts", "import { f } from './a';\nf();\n");
        put(&root, "a.ts", "export function f() {}\n");
        put(&root, "b.tsx", "export const b = <div/>;\n");
        put(&root, "tsconfig.json", config);
        put(&root, "base.json", "{}");
        put(&root, "a.js", "export const js = 1;\n");
        put(&root, "notes.dat", "path only\n");
        let mut ix = ts_indexer(&root, &data);
        ix.sweep().unwrap();
        let original = complete_dump(&data);
        if case == "o5_ts_allow_js" {
            assert!(original.contains("\"resolved\""));
        }
        for path in ["base.json", "new.json", "a.js", "notes.dat", "b.tsx"] {
            if path == "new.json" {
                put(&root, path, "{}");
            }
            let held = lock(&root.join(path));
            let paths = [path.to_string()];
            let report = ix.update(&paths).unwrap();
            assert_eq!(report.failed_inputs[path], InputFailure::IoError);
            assert_withdrawn(&data);
            if path == "new.json" {
                assert!(!ix.writer().files().unwrap().contains_key(path));
            }
            drop(held);
            ix.sweep().unwrap();
            assert_eq!(
                complete_dump(&data),
                ts_full_dump(&root, &base.join("full"))
            );
        }
    }
}

#[test]
fn o5_unsupported_encoding_skip_does_not_create_scan_inputs_or_versions() {
    use common::ts_indexer;

    let base = tmp("o5_unsupported_scan");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from './a';\nf();\n");
    let path = "latin1.d.ts";
    put(&root, path, b"// Caf\xe9\n");
    let mut ix = ts_indexer(&root, &data);
    let built = ix.sweep().unwrap();
    assert_eq!(
        built.skipped,
        [(path.into(), "unsupported_encoding".into())]
    );
    assert_eq!(
        ix.writer().files().unwrap()[path].parse_status,
        "unsupported_encoding"
    );
    let inputs = ix.writer().meta("walk_inputs").unwrap().unwrap();
    assert!(
        !inputs.contains(path),
        "the permanent file outcome created a scan input: {inputs}"
    );
    let graph = complete_dump(&data);

    assert!(ix.sweep().unwrap().version.is_none());
    let unchanged = ix.update(&[path.into()]).unwrap();
    assert_eq!(
        unchanged.skipped,
        [(path.into(), "unsupported_encoding".into())]
    );
    assert!(unchanged.version.is_none());
    assert_eq!(complete_dump(&data), graph);
}

#[cfg(windows)]
#[test]
fn o5_locked_rust_and_cargo_withdraw_even_cfg_unknown_proofs() {
    use common::{rust_full_dump, rust_indexer};

    let base = tmp("o5_rust_scope");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = 'example'\nversion = '0.1.0'\n",
    );
    put(
        &root,
        "src/lib.rs",
        "mod helpers;\npub fn main() { helpers::f(); }\n#[cfg(special)] fn g() { main(); }\n",
    );
    put(&root, "src/helpers.rs", "pub fn f() {}\n");
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    let original = complete_dump(&data);
    assert!(original.contains("\"cfg_unknown\""));
    assert!(original.contains("\"resolved\""));
    for path in ["Cargo.toml", "src/helpers.rs"] {
        let held = lock(&root.join(path));
        let report = ix.update(&[path.into()]).unwrap();
        assert_eq!(report.failed_inputs[path], InputFailure::IoError);
        assert_withdrawn(&data);
        drop(held);
        ix.sweep().unwrap();
        assert_eq!(complete_dump(&data), original);
    }
    assert_eq!(original, rust_full_dump(&root, &base.join("full")));
}

#[cfg(windows)]
#[test]
fn o5_package_scan_locks_retry_without_a_file_or_package_event() {
    use common::{ts_full_dump, ts_indexer};

    for (case, ancestor, scan) in [
        ("o5_local_scan", false, "node_modules"),
        ("o5_ancestor_scan", true, "../node_modules"),
    ] {
        let base = tmp(case);
        let (parent, data) = (base.join("parent"), base.join("data"));
        let root = parent.join("root");
        let package_root = if ancestor { &parent } else { &root };
        put(
            &root,
            "tsconfig.json",
            r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
        );
        put(&root, "main.ts", "import { f } from 'x';\nf();\n");
        put(&root, "a.ts", "export function f() {}\n");
        let mut ix = ts_indexer(&root, &data);
        ix.sweep().unwrap();
        let original = complete_dump(&data);
        assert!(original.contains("\"resolved\""));

        let declaration = "node_modules/lib/index.d.ts";
        put(
            package_root,
            declaration,
            "export {};\ndeclare module 'x' {}\n",
        );
        let held = lock(&package_root.join(declaration));
        let fault = ix.sweep().unwrap();
        assert_eq!(fault.failed_inputs[scan], InputFailure::ScanIoError);
        assert!(completion(&data).queued.is_empty());
        assert_withdrawn(&data);
        drop(held);

        ix.sweep().unwrap();
        assert_eq!(complete_dump(&data), original);
        assert_eq!(original, ts_full_dump(&root, &base.join("full")));
    }
}

#[cfg(windows)]
#[test]
fn o5_periodic_retry_runs_during_continuous_unrelated_events() {
    use notify::{Event, EventKind};
    use provemap_engine::watch::{Timing, run};
    use std::time::{Duration, Instant};

    let base = tmp("o5_watch_retry");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let held = lock(&root.join("a.toy"));
    ix.update(&["a.toy".into()]).unwrap();
    assert_withdrawn(&data);

    let (send, events) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let timing = Timing {
        quick: Duration::from_secs(3),
        quiet: Duration::from_secs(3),
        max_delay: Duration::from_secs(3),
        sweep_every: Duration::from_millis(125),
        ..Timing::default()
    };
    let worker = std::thread::spawn(move || run(&mut ix, &events, &timing, &worker_stop));
    let unrelated = root.join("b.toy");
    let start = Instant::now();
    let mut held = Some(held);
    while start.elapsed() < Duration::from_secs(2) && !completion(&data).queued.is_empty() {
        let mut event = Event::new(EventKind::Any);
        event.paths.push(unrelated.clone());
        send.send(Ok(event)).unwrap();
        if start.elapsed() >= Duration::from_millis(200) {
            drop(held.take());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn o5_watch_defers_busy_work_until_the_periodic_deadline() {
    use provemap_engine::watch::{Timing, run};
    use std::time::{Duration, Instant};

    let base = tmp("o5_watch_busy");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\nuse x\n");
    let faults = Faults::default();
    faults.resolve_busy.store(true, Ordering::Relaxed);
    let mut ix = reopen(&root, &data, faults.clone());
    let (_send, events) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let timing = Timing {
        sweep_every: Duration::from_millis(300),
        ..Timing::default()
    };
    let worker = std::thread::spawn(move || run(&mut ix, &events, &timing, &worker_stop));
    let start = Instant::now();
    while faults.resets.load(Ordering::Relaxed) == 0 && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let first = faults.resets.load(Ordering::Relaxed);
    let queued = completion(&data).queued;
    faults.resolve_busy.store(false, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(75));
    let still_unpublished = !completion(&data).full_sweep_seen;
    while !completion(&data).full_sweep_seen && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert_eq!(first, 1);
    assert_eq!(queued, [".git/HEAD", "a.toy"]);
    assert!(still_unpublished);
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline() {
    use notify::{Event, EventKind};
    use provemap_engine::watch::{Timing, run};
    use std::time::{Duration, Instant};

    let base = tmp("o5_watch_busy_deadline");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\nuse x\n");
    let faults = Faults {
        pause_on_busy: Duration::from_millis(1_500),
        ..Faults::default()
    };
    let mut ix = reopen(&root, &data, faults.clone());
    let (send, events) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let timing = Timing {
        quick: Duration::ZERO,
        sweep_every: Duration::from_millis(1_200),
        ..Timing::default()
    };
    let worker = std::thread::spawn(move || run(&mut ix, &events, &timing, &worker_stop));
    let startup = Instant::now();
    while !completion(&data).full_sweep_seen && startup.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(5));
    }

    put(&root, "waiting.toy", "def missed_event\n");
    put(&root, "a.toy", "def y\nuse y\n");
    faults.resolve_busy.store(true, Ordering::Relaxed);
    send.send(Ok(Event::new(EventKind::Any).add_path(root.join("a.toy"))))
        .unwrap();
    let event = Instant::now();
    while faults.resets.load(Ordering::Relaxed) == 0 && event.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let rolled_back = faults.resets.load(Ordering::Relaxed) == 1;
    let after_busy = Instant::now();
    let mut caught_up = false;
    while after_busy.elapsed() < Duration::from_millis(550) {
        caught_up = Reader::open(&data)
            .unwrap()
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM files WHERE path = 'waiting.toy')",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
            .value;
        if caught_up {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert!(rolled_back);
    assert!(
        caught_up,
        "the elapsed periodic deadline was moved after ordinary BUSY"
    );
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn o5_busy_recovery_preserves_snapshot_and_matches_full() {
    type Projection = (
        Vec<String>,
        Vec<(String, String, String)>,
        Vec<String>,
        &'static str,
    );

    // files, symbols, queue and readiness as one read transaction sees them
    fn project(conn: &Connection) -> store::Result<Projection> {
        let files: Vec<String> = conn
            .prepare("SELECT path FROM files ORDER BY path")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let symbols: Vec<(String, String, String)> = conn
            .prepare("SELECT path, kind, name FROM symbols ORDER BY path, kind, name")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let state = store::completion(conn)?;
        let ready = state.index_state();
        Ok((files, symbols, state.queued, ready))
    }

    fn def(path: &str, name: &str) -> (String, String, String) {
        (path.into(), "toy_def".into(), name.into())
    }

    let base = tmp("o5_busy_recovery_snapshot");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\nuse x\n");
    let faults = Faults::default();
    let mut ix = reopen(&root, &data, faults.clone());
    let initial = ix.sweep().unwrap().version.unwrap();
    let old = complete_dump(&data);
    let epoch = Reader::open(&data)
        .unwrap()
        .read(store::completion)
        .unwrap()
        .db_epoch;

    put(&root, "a.toy", "def y\nuse y\n");
    put(&root, "waiting.toy", "def missed_event\n");
    faults.resolve_busy.store(true, Ordering::Relaxed);
    let Err(StoreError::Sqlite(error)) = ix.update(&["a.toy".into()]) else {
        panic!("expected the injected resolver BUSY");
    };
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    assert_eq!(faults.resets.load(Ordering::Relaxed), 1);
    assert_eq!(ix.writer().graph_version().unwrap(), initial);
    assert_eq!(completion(&data).queued, [".git/HEAD", "a.toy"]);
    assert!(completion(&data).require_ready().is_err());
    assert_eq!(raw_dump(&data), old);

    let queued = vec![".git/HEAD".to_string(), "a.toy".to_string()];
    let old_view: Projection = (
        vec!["a.toy".into()],
        vec![def("a.toy", "x")],
        queued,
        "building",
    );
    let mut reader = Reader::open(&data).unwrap();
    let during = reader
        .read(|conn| {
            assert_eq!(project(conn)?, old_view);
            // the separate writer publishes while this read transaction stays open
            assert_eq!(ix.sweep().unwrap().version, Some(initial + 1));
            assert_eq!(project(conn)?, old_view);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        (during.db_epoch.as_str(), during.graph_version),
        (epoch.as_str(), initial)
    );

    // the same Reader sees the recovery in its next transaction
    let after = reader.read(project).unwrap();
    assert_eq!(
        (after.db_epoch.as_str(), after.graph_version),
        (epoch.as_str(), initial + 1)
    );
    assert_eq!(
        after.value,
        (
            vec!["a.toy".to_string(), "waiting.toy".into()],
            vec![def("a.toy", "y"), def("waiting.toy", "missed_event")],
            vec![],
            "ready",
        )
    );
    assert_eq!(faults.resets.load(Ordering::Relaxed), 1);
    drop((reader, ix));
    assert_eq!(complete_dump(&data), full_dump(&root, &base.join("full")));
}

// Task 264, phase A: fabricated evidence records for the O5 observation of
// o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline (design 263). Nothing
// here runs the watch loop, a store or a thread; times are a real Instant base plus
// fixed offsets. judge() is the one acceptance/report path. Its verdict is, for now,
// only the legacy judgment projected from the records.
mod o5_evidence {
    use std::time::{Duration, Instant};

    /// The unmodified periodic interval of the threaded test.
    pub const T: Duration = Duration::from_millis(1_200);

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Kind {
        Startup,
        InjectedBefore,
        InjectedAfter,
        Recovery,
    }

    /// One worker marker: X, B0, B1 or R of design 263 section 3.
    pub struct Entry {
        pub kind: Kind,
        pub name: &'static str,
        pub resets: usize,
        pub at: Instant,
    }

    /// One admitted observer iteration.
    pub struct Poll {
        pub epoch_ok: bool,
        pub version: u64,
        pub present: bool,
    }

    #[derive(Debug, PartialEq)]
    pub struct Final {
        pub version: u64,
        pub present: bool,
        pub ready: bool,
    }

    pub struct Evidence {
        pub entries: Vec<Entry>,
        pub sampled_resets: usize,
        pub polls: Vec<Poll>,
        pub joined: bool,
        pub final_resets: usize,
        pub final_state: Final,
        /// None: the complete-versus-full comparison was not reached.
        pub equality: Option<bool>,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Reason {
        Accepted,
        WorkerFailed,
        NotRolledBack,
        Miss,
        EqualityFailed,
        OrdinaryUnproved,
        NoPoll,
    }

    /// The old assertion message's causal claim.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Attribution {
        DeadlineMoved,
    }

    pub struct Report {
        /// The old judgment alone, kept beside the stricter one.
        pub legacy: Reason,
        pub reason: Reason,
        pub attribution: Option<Attribution>,
        /// B0 - X and B1 - B0, measured but not yet part of the verdict.
        pub ordinary: Option<Duration>,
        pub crossing: Option<Duration>,
        pub sequence_ok: bool,
        pub polls_consistent: bool,
        pub eventual: bool,
    }

    pub fn at(base: Instant, ms: u64) -> Instant {
        base.checked_add(Duration::from_millis(ms))
            .expect("a fixed offset fits the Instant range")
    }

    /// The accepted sequence: X at the base, then B0, B1 and R at the given offsets,
    /// one reset, a positive version-2 poll, a successful join, equality passed.
    pub fn accepted(base: Instant, b0: u64, b1: u64, r: u64) -> Evidence {
        let entry = |kind, name, resets, ms| Entry {
            kind,
            name,
            resets,
            at: at(base, ms),
        };
        Evidence {
            entries: vec![
                entry(Kind::Startup, "x", 0, 0),
                entry(Kind::InjectedBefore, "y", 0, b0),
                entry(Kind::InjectedAfter, "y", 0, b1),
                entry(Kind::Recovery, "y", 1, r),
            ],
            sampled_resets: 1,
            polls: vec![Poll {
                epoch_ok: true,
                version: 2,
                present: true,
            }],
            joined: true,
            final_resets: 1,
            final_state: Final {
                version: 2,
                present: true,
                ready: true,
            },
            equality: Some(true),
        }
    }

    pub fn judge(e: &Evidence) -> Report {
        // The last admitted sample is the old caught_up: the loop stops at the first true.
        let caught_up = e.polls.last().is_some_and(|p| p.present);
        let legacy = if !e.joined {
            Reason::WorkerFailed
        } else if e.sampled_resets != 1 {
            Reason::NotRolledBack
        } else if !caught_up {
            Reason::Miss
        } else if e.equality != Some(true) {
            Reason::EqualityFailed
        } else {
            Reason::Accepted
        };
        let span = |a: usize, b: usize| -> Option<Duration> {
            e.entries.get(b)?.at.checked_duration_since(e.entries.get(a)?.at)
        };
        let want = [
            (Kind::Startup, "x", 0),
            (Kind::InjectedBefore, "y", 0),
            (Kind::InjectedAfter, "y", 0),
            (Kind::Recovery, "y", 1),
        ];
        Report {
            legacy,
            reason: legacy,
            attribution: (legacy == Reason::Miss).then_some(Attribution::DeadlineMoved),
            ordinary: span(0, 1),
            crossing: span(1, 2),
            sequence_ok: e.entries.len() == want.len()
                && e.entries
                    .iter()
                    .zip(want)
                    .all(|(g, (k, n, r))| g.kind == k && g.name == n && g.resets == r)
                && e.entries
                    .windows(2)
                    .all(|w| w[1].at.checked_duration_since(w[0].at).is_some()),
            polls_consistent: e.polls.iter().all(|p| {
                p.epoch_ok && matches!((p.version, p.present), (1, false) | (2, true))
            }),
            eventual: e.final_resets == 1
                && e.final_state
                    == Final {
                        version: 2,
                        present: true,
                        ready: true,
                    },
        }
    }
}

#[test]
fn o5_witness_requires_an_ordinary_crossing() {
    use o5_evidence::{Reason, T, accepted, judge};
    use std::time::{Duration, Instant};

    let base = Instant::now();
    // Ordinary selection well inside T, with the full pause spanning T.
    let inside = judge(&accepted(base, 100, 1_600, 1_700));
    assert_eq!(
        (inside.ordinary, inside.crossing),
        (Some(Duration::from_millis(100)), Some(Duration::from_millis(1_500))),
        "O5_ORDINARY_SANITY spans"
    );
    assert_eq!(
        (inside.legacy, inside.reason),
        (Reason::Accepted, Reason::Accepted),
        "O5_ORDINARY_SANITY verdict"
    );
    // Same positive facts, but B0 - X is exactly T: the ordinary branch is not proved.
    let at_bound = judge(&accepted(base, 1_200, 2_700, 2_800));
    assert_eq!(
        (
            at_bound.ordinary,
            at_bound.sequence_ok,
            at_bound.polls_consistent,
            at_bound.legacy
        ),
        (Some(T), true, true, Reason::Accepted),
        "O5_ORDINARY_UNPROVED input at the bound, old projection accepts"
    );
    assert_eq!(
        at_bound.reason,
        Reason::OrdinaryUnproved,
        "O5_ORDINARY_UNPROVED"
    );
}

#[test]
fn o5_poll_distinguishes_absent_and_negative_samples() {
    use o5_evidence::{Attribution, Evidence, Reason, accepted, judge};
    use std::time::Instant;

    // Valid worker offsets, one reset, successful join, eventual ready/present
    // version 2, but no admitted iteration and no completed read.
    let no_poll = judge(&Evidence {
        polls: vec![],
        equality: None,
        ..accepted(Instant::now(), 100, 1_600, 1_700)
    });
    assert_eq!(
        (no_poll.legacy, no_poll.eventual, no_poll.sequence_ok),
        (Reason::Miss, true, true),
        "O5_NO_POLL input is a miss in both phases"
    );
    assert_eq!(
        (no_poll.reason, no_poll.attribution),
        (Reason::NoPoll, None::<Attribution>),
        "O5_NO_POLL"
    );
}
