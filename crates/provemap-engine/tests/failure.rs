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
    /// Opt-in observation record of the O5 deadline test; None for every other user.
    log: Option<Arc<o5_evidence::Log<std::thread::ThreadId>>>,
}

impl Faults {
    /// A time stamp, taken only when a record is attached: other users stay uninstrumented.
    fn stamp(&self) -> Option<std::time::Instant> {
        self.log.as_ref().map(|_| std::time::Instant::now())
    }

    /// Records one successful resolution, written by the calling (worker) thread, when a
    /// record is attached and the stamps were taken.
    fn mark(
        &self,
        site: &SiteRow,
        kind: o5_evidence::Kind,
        at: Option<std::time::Instant>,
        end: Option<std::time::Instant>,
    ) {
        let (Some(log), Some(at)) = (&self.log, at) else {
            return;
        };
        let name = match (site.key.path.as_str(), site.name.as_str()) {
            ("a.toy", "x") => "x",
            ("a.toy", "y") => "y",
            _ => "?",
        };
        let resets = self.resets.load(Ordering::Relaxed);
        let entry = o5_evidence::Entry {
            kind,
            name,
            resets,
            at,
            end,
        };
        log.mark(std::thread::current().id(), entry);
    }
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
            // B0 and B1 bracket the pause with nothing between them; the entry is written after.
            let b0 = self.stamp();
            std::thread::sleep(self.pause_on_busy);
            let b1 = self.stamp();
            self.mark(site, o5_evidence::Kind::Injected, b0, b1);
            return Err(busy());
        }
        self.mark(site, o5_evidence::Kind::Resolved, self.stamp(), None);
        Ok(edge)
    }

    fn reset_resolution_cache(&self) {
        self.resets.fetch_add(1, Ordering::Relaxed);
    }
}

/// A row that holds a failed input keeps its state when its file is written again as it was.
#[test]
fn a_failed_row_does_not_take_the_time_of_a_later_read() {
    let base = tmp("o5_touched");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "error.toy", "def a\n");
    let faults = Faults::default();
    faults.extraction.store(true, Ordering::Relaxed);
    let mut ix = reopen(&root, &data, faults);
    ix.sweep().unwrap();
    let row = ix.writer().files().unwrap()["error.toy"].clone();
    assert_eq!(row.parse_status, "parse_error");
    std::fs::File::options()
        .write(true)
        .open(root.join("error.toy"))
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    ix.update(&["error.toy".to_string()]).unwrap();
    ix.sweep().unwrap();
    assert_eq!(ix.writer().files().unwrap()["error.toy"], row);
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

/// The waiting file's presence, as the threaded O5 test reads it.
fn waiting_present(conn: &Connection) -> store::Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM files WHERE path = 'waiting.toy')",
        [],
        |r| r.get(0),
    )?)
}

/// Stops and joins the watcher on every path, so an early return or an unwinding assertion
/// neither leaves it running nor panics a second time.
struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<store::Result<()>>>,
}

impl Worker {
    fn signal(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn id(&self) -> std::thread::ThreadId {
        self.handle
            .as_ref()
            .expect("worker not yet joined")
            .thread()
            .id()
    }

    fn join(&mut self) -> std::thread::Result<store::Result<()>> {
        self.handle.take().expect("worker joined once").join()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        use std::io::Write;
        if self.handle.is_none() {
            return;
        }
        self.signal();
        // Reached only when an earlier failure is unwinding: say so without panicking.
        if !matches!(self.join(), Ok(Ok(()))) {
            let _ = writeln!(
                std::io::stderr(),
                "O5_CLEANUP the worker ended with an error or a panic after an earlier failure"
            );
        }
    }
}

#[test]
fn o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline() {
    use notify::{Event, EventKind};
    use o5_evidence::{Evidence, Final, Log, Observer, Reason, Sample, Stage, WorkerEnd, judge};
    use provemap_engine::watch::{Timing, run};
    use std::time::{Duration, Instant};

    let base = tmp("o5_watch_busy_deadline");
    // tmp ignores cleanup errors: the base must really be empty before the first put, and
    // a listing error fails the setup too.
    assert!(
        std::fs::read_dir(&base)
            .expect("O5_SETUP the test base cannot be listed")
            .next()
            .is_none(),
        "O5_SETUP the test base is not empty"
    );
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\nuse x\n");
    let log = Arc::new(Log::default());
    let faults = Faults {
        pause_on_busy: Duration::from_millis(1_500),
        log: Some(log.clone()),
        ..Faults::default()
    };
    let mut ix = reopen(&root, &data, faults.clone());
    // The newly opened store must read as version 0 with the default completion, before
    // the worker is spawned. Any failure is a setup failure; nothing is cleaned up or retried.
    let fresh = Reader::open(&data)
        .unwrap()
        .read(store::completion)
        .unwrap();
    assert_eq!(
        (fresh.graph_version, &fresh.value),
        (0, &Completion::default()),
        "O5_SETUP the newly opened store is not at version 0 with the default completion"
    );
    let baseline = fresh.db_epoch;
    let (send, events) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let timing = Timing {
        quick: Duration::ZERO,
        sweep_every: Duration::from_millis(1_200),
        ..Timing::default()
    };
    let mut worker = Worker {
        stop,
        handle: Some(std::thread::spawn(move || {
            run(&mut ix, &events, &timing, &worker_stop)
        })),
    };
    let startup = Instant::now();
    let mut seen = completion(&data).full_sweep_seen;
    while !seen && startup.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(5));
        seen = completion(&data).full_sweep_seen;
    }
    // No fault is sent into a startup that was not seen to complete. Unwinding stops and
    // joins the worker.
    assert!(seen, "O5_SETUP startup completion was not seen within 4 s");

    let mut observer = Observer::default();
    put(&root, "waiting.toy", "def missed_event\n");
    put(&root, "a.toy", "def y\nuse y\n");
    faults.resolve_busy.store(true, Ordering::Relaxed);
    send.send(Ok(Event::new(EventKind::Any).add_path(root.join("a.toy"))))
        .unwrap();
    let event = Instant::now();
    while faults.resets.load(Ordering::Relaxed) == 0 && event.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let sampled_resets = faults.resets.load(Ordering::Relaxed);
    let rolled_back = sampled_resets == 1;
    let after_busy = Instant::now();
    let mut caught_up = false;
    while after_busy.elapsed() < Duration::from_millis(550) {
        // One fresh reader per iteration, dropped before the sleep. P1 is the first action
        // of the query, once the read transaction holds its snapshot. P2 follows the read's
        // return and the reader's drop.
        let p0 = Instant::now();
        let mut p1 = p0;
        let outcome = match Reader::open(&data) {
            Err(_) => Err(Stage::Open),
            Ok(mut reader) => reader
                .read(|conn| {
                    p1 = Instant::now();
                    waiting_present(conn)
                })
                .map_err(|_| Stage::Read),
        };
        let p2 = Instant::now();
        match outcome {
            Ok(answer) => {
                caught_up = answer.value;
                observer.admit(
                    answer.db_epoch == baseline,
                    caught_up,
                    Sample {
                        p0,
                        p1,
                        p2,
                        version: answer.graph_version,
                    },
                );
            }
            // An error is never read as a negative and never retried.
            Err(stage) => {
                observer.fail(stage);
                break;
            }
        }
        if caught_up {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    worker.signal();
    observer.close();
    let worker_id = worker.id();
    // The one join; only its bounded category is kept.
    let worker_end = o5_evidence::end(&worker.join());

    // After the join only: the worker's entries, the final counts and one separate
    // snapshot. A read error here is kept as data and cannot decide the old assertions.
    let (entries, marks_invalid) = log.finish(worker_id);
    let final_state = Reader::open(&data)
        .ok()
        .and_then(|mut reader| {
            reader
                .read(|conn| Ok((store::completion(conn)?, waiting_present(conn)?)))
                .ok()
        })
        .map(|answer| Final {
            epoch_ok: answer.db_epoch == baseline,
            version: answer.graph_version,
            present: answer.value.1,
            ready: answer.value.0.index_state() == "ready",
        });
    let mut evidence = Evidence {
        startup: seen,
        worker: worker_end,
        entries,
        marks_invalid,
        sampled_resets,
        origin: after_busy,
        observer,
        final_resets: faults.resets.load(Ordering::Relaxed),
        flag_consumed: !faults.resolve_busy.load(Ordering::Relaxed),
        final_state,
        equality: None,
    };
    // Judged before the comparison runs, so the comparison is still "not reached" here.
    let pending = judge(&evidence);
    // Without a poll error the original worker check comes first, now by category only.
    // With one, the stage stays the primary failure and the join category is reported
    // beside it; neither case runs the comparison.
    if pending.error.is_none() {
        assert_eq!(
            pending.worker,
            WorkerEnd::Returned,
            "O5_WORKER the watcher ended with an error or a panic: {pending:?}"
        );
    }
    assert_eq!(
        pending.error, None,
        "O5_POLL_ERROR an open or read error ended the observer; it is a hard failure, not a missed poll: {pending:?}"
    );
    assert!(
        rolled_back,
        "O5_SAMPLED_RESETS the reset count was {sampled_resets} at the sample, not 1; this alone \
         does not show whether the rollback happened: {pending:?}"
    );
    assert!(
        caught_up,
        "O5_MISS no admitted iteration saw a positive result for waiting.toy before the loop \
         ended; the cause is not established by this run: {pending:?}"
    );
    let (complete, full) = (complete_dump(&data), full_dump(&root, &base.join("full")));
    evidence.equality = Some(complete == full);
    let report = judge(&evidence);
    assert_eq!(
        complete, full,
        "O5_EQUALITY the complete and full dumps differ: {report:?}"
    );
    assert_eq!(report.reason, Reason::Accepted, "O5_EVIDENCE {report:?}");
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

// Task 264: evidence for the threaded O5 test above (design 263). This module holds the
// typed records, the worker-side Log, the Observer and judge(), the one acceptance and
// report path. The threaded test feeds it recorded facts. The four tests below feed it
// fabricated records, with a real Instant base plus fixed offsets and no I/O, thread
// work or sleeping. Nothing here reproduces or reruns the historical failure.
mod o5_evidence {
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    /// The unmodified periodic interval of the threaded test.
    pub const T: Duration = Duration::from_millis(1_200);
    /// The unmodified observation window, counted from the sampled reset.
    const GUARD: Duration = Duration::from_millis(550);

    /// X and R are Resolved; the injected resolution holds B0 and B1 in one entry.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Kind {
        Resolved,
        Injected,
    }

    /// One successful resolution of the worker. For the injected one, at is B0, taken
    /// immediately before the pause, and end is B1, taken immediately after it.
    #[derive(Clone, Copy)]
    pub struct Entry {
        pub kind: Kind,
        pub name: &'static str,
        pub resets: usize,
        pub at: Instant,
        pub end: Option<Instant>,
    }

    /// The accepted sequence X, injected (B0, B1), R: kind, site name, reset count.
    const WANT: [(Kind, &str, usize); 3] = [
        (Kind::Resolved, "x", 0),
        (Kind::Injected, "y", 0),
        (Kind::Resolved, "y", 1),
    ];

    struct Marks<I> {
        entries: [Option<Entry>; 3],
        len: usize,
        who: Option<I>,
        invalid: bool,
    }

    /// Worker-side record of resolutions, with three entries. Only the worker writes it and
    /// the observer reads it after the join. A fourth entry, a second writer or a poisoned
    /// lock makes it invalid; nothing is dropped silently. The writer identity is generic
    /// so that synthetic cases compare fixed identities with the same code as the real
    /// ThreadId comparison.
    pub struct Log<I>(Mutex<Marks<I>>);

    impl<I> Default for Log<I> {
        fn default() -> Self {
            Log(Mutex::new(Marks {
                entries: [None; 3],
                len: 0,
                who: None,
                invalid: false,
            }))
        }
    }

    impl<I: Copy + PartialEq> Log<I> {
        pub fn mark(&self, who: I, entry: Entry) {
            let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let m = &mut *guard;
            m.invalid |= *m.who.get_or_insert(who) != who;
            match m.entries.get_mut(m.len) {
                Some(slot) => {
                    *slot = Some(entry);
                    m.len += 1;
                }
                None => m.invalid = true,
            }
        }

        /// After the join: the entries, and whether any of them cannot be trusted.
        pub fn finish(&self, worker: I) -> ([Option<Entry>; 3], bool) {
            let poisoned = self.0.is_poisoned();
            let m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            (
                m.entries,
                poisoned || m.invalid || m.who.is_some_and(|w| w != worker),
            )
        }
    }

    /// One admitted observer iteration: P0 before the open, P1 once the read transaction
    /// holds its snapshot, P2 after the read returned.
    #[derive(Clone, Copy)]
    pub struct Sample {
        pub p0: Instant,
        pub p1: Instant,
        pub p2: Instant,
        pub version: u64,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Stage {
        Open,
        Read,
    }

    /// How the watcher thread ended. Only this category is kept: neither the error nor the
    /// panic payload is printed.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum WorkerEnd {
        Returned,
        Failed,
        Panicked,
    }

    /// The category of the one join result.
    pub fn end<E>(joined: &std::thread::Result<Result<(), E>>) -> WorkerEnd {
        match joined {
            Ok(Ok(())) => WorkerEnd::Returned,
            Ok(Err(_)) => WorkerEnd::Failed,
            Err(_) => WorkerEnd::Panicked,
        }
    }

    /// Constant-space summary of the timed loop. An answer is consistent only as negative
    /// at version 1 or positive at version 2 of the baseline epoch, in order, before the
    /// first positive, while the loop is open. The first inconsistency stays on record.
    /// A call after the loop closed or after a positive marks the summary invalid but is
    /// not counted and stores nothing, so it cannot turn a miss into a pass.
    #[derive(Default)]
    pub struct Observer {
        count: u8,
        first_negative: Option<Sample>,
        last_negative: Option<Sample>,
        positive: Option<Sample>,
        bad: Option<u8>,
        error: Option<Stage>,
        closed: bool,
    }

    impl Observer {
        pub fn admit(&mut self, epoch_ok: bool, present: bool, s: Sample) {
            let prev = self.positive.or(self.last_negative);
            let sound = epoch_ok
                && matches!((s.version, present), (1, false) | (2, true))
                && s.p0 <= s.p1
                && s.p1 <= s.p2
                && prev.is_none_or(|p| p.p2 <= s.p0);
            let open = !self.closed && self.positive.is_none();
            let next = self.count.checked_add(1);
            if !open || !sound || next.is_none() {
                self.bad = self.bad.or(Some(next.unwrap_or(u8::MAX)));
            }
            let Some(n) = next.filter(|_| open) else {
                return;
            };
            self.count = n;
            if present {
                self.positive = Some(s);
            } else {
                self.first_negative = self.first_negative.or(Some(s));
                self.last_negative = Some(s);
            }
        }

        /// An open or read error is a hard failure, fatal before the old Boolean existed.
        /// It is never read as a negative sample.
        pub fn fail(&mut self, stage: Stage) {
            self.error = self.error.or(Some(stage));
        }

        pub fn close(&mut self) {
            self.closed = true;
        }
    }

    /// A post-join snapshot. It is evidence of the eventual state only.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Final {
        pub epoch_ok: bool,
        pub version: u64,
        pub present: bool,
        pub ready: bool,
    }

    pub const FINAL_OK: Final = Final {
        epoch_ok: true,
        version: 2,
        present: true,
        ready: true,
    };

    pub struct Evidence {
        /// The startup completion marker the setup loop last read.
        pub startup: bool,
        pub worker: WorkerEnd,
        pub entries: [Option<Entry>; 3],
        pub marks_invalid: bool,
        /// The reset count at the old rolled_back sample.
        pub sampled_resets: usize,
        /// The origin of the 550 ms window, taken right after that sample.
        pub origin: Instant,
        pub observer: Observer,
        pub final_resets: usize,
        pub flag_consumed: bool,
        pub final_state: Option<Final>,
        /// None: the complete-versus-full comparison was not reached.
        pub equality: Option<bool>,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Reason {
        Accepted,
        SetupFailed,
        SequenceInvalid,
        OrdinaryUnproved,
        CrossingUnproved,
        /// The reset count was not one at the old sample. This alone does not show
        /// whether the rollback happened.
        SampledResets,
        FinalResets,
        RecoveryMissing,
        ReadError,
        /// The watcher returned an error or panicked.
        WorkerFailed,
        PollInconsistent,
        NoPoll,
        NegativeOnly,
        FinalState,
        EqualityFailed,
        EqualityNotReached,
        /// The old caught_up Boolean alone.
        Miss,
    }

    /// The old assertion message's causal claim.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Attribution {
        DeadlineMoved,
    }

    /// Where a snapshot sits against the window. Evidence only: the Boolean of an
    /// admitted poll decides, and a sample at or past the boundary does not date the
    /// actual return.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Class {
        /// P2 inside the window.
        Inside,
        /// P1 inside, P2 at or past the boundary.
        SnapshotInside,
        /// P0 inside, P1 at or past the boundary.
        Overlap,
        /// P0 at or past the boundary: the guard admitted the iteration earlier.
        Late,
    }

    /// P0 - A, P1 - A and P2 - A at full precision; None when a sample precedes the origin.
    fn offsets(origin: Instant, s: Sample) -> Option<[Duration; 3]> {
        let at = |t: Instant| t.checked_duration_since(origin);
        Some([at(s.p0)?, at(s.p1)?, at(s.p2)?])
    }

    fn class([p0, p1, p2]: [Duration; 3]) -> Class {
        if p2 < GUARD {
            Class::Inside
        } else if p1 < GUARD {
            Class::SnapshotInside
        } else if p0 < GUARD {
            Class::Overlap
        } else {
            Class::Late
        }
    }

    /// Debug output is the bounded diagnostic of the threaded test. It carries no causal
    /// claim: the old one is only available through legacy_claim() and is never printed.
    #[derive(Debug)]
    pub struct Report {
        /// The old judgment alone, kept beside the stricter one.
        pub legacy: Reason,
        /// The first failing dimension, or the legacy outcome when none fails.
        pub reason: Reason,
        /// Hard failure, setup, branch, reset and recovery, observer, final snapshot,
        /// comparison.
        pub problems: [Option<Reason>; 7],
        /// No input of this evidence can show why a poll missed, so none is claimed.
        pub attribution: Option<Attribution>,
        /// B0 - X and B1 - B0, measured even when the sequence is incomplete.
        pub ordinary: Option<Duration>,
        pub crossing: Option<Duration>,
        pub sequence_ok: bool,
        pub polls_consistent: bool,
        pub eventual: bool,
        pub polls: u8,
        pub first_bad: Option<u8>,
        pub error: Option<Stage>,
        pub worker: WorkerEnd,
        /// The first positive and the first and last negative sample: class and checked
        /// P0 - A, P1 - A, P2 - A offsets.
        pub positive: Option<Class>,
        pub first_negative: Option<Class>,
        pub last_negative: Option<Class>,
        pub positive_at: Option<[Duration; 3]>,
        pub first_negative_at: Option<[Duration; 3]>,
        pub last_negative_at: Option<[Duration; 3]>,
    }

    impl Report {
        /// What the old assertion message would have claimed, for comparison only.
        pub fn legacy_claim(&self) -> Option<Attribution> {
            (self.legacy == Reason::Miss).then_some(Attribution::DeadlineMoved)
        }
    }

    pub fn judge(e: &Evidence) -> Report {
        let o = &e.observer;
        let legacy = if o.error.is_some() {
            Reason::ReadError
        } else if e.worker != WorkerEnd::Returned {
            Reason::WorkerFailed
        } else if e.sampled_resets != 1 {
            Reason::SampledResets
        } else if o.positive.is_none() {
            Reason::Miss
        } else {
            match e.equality {
                Some(true) => Reason::Accepted,
                Some(false) => Reason::EqualityFailed,
                None => Reason::EqualityNotReached,
            }
        };

        // Branch. X, B0 and B1 are stamps of one worker, in order. The unobserved startup
        // completion S satisfies X <= S, so any periodic selection after startup is at or
        // after S + T >= X + T. B0 - X < T therefore puts the injected selection before
        // every periodic one: the event was consumed by the ordinary path. S <= B0 then
        // gives the armed deadline D <= B0 + T, and B1 - B0 > T puts B1 after it, so D had
        // elapsed by B1. D itself was never sampled. This is a sufficient witness and can
        // reject a slow genuine run. R follows the reset and precedes publication, so no
        // stamp dates the COMMIT or the next selection.
        let entry = |i: usize| e.entries[i];
        let fits = |i: usize| {
            entry(i).is_some_and(|m| {
                (m.kind, m.name, m.resets) == WANT[i]
                    && (m.kind == Kind::Injected) == m.end.is_some()
            })
        };
        let times = [
            entry(0).map(|m| m.at),
            entry(1).map(|m| m.at),
            entry(1).and_then(|m| m.end),
            entry(2).map(|m| m.at),
        ];
        let span = |a: usize, b: usize| -> Option<Duration> {
            times[b]?.checked_duration_since(times[a]?)
        };
        let ordered = times
            .windows(2)
            .all(|w| w[0].zip(w[1]).is_none_or(|(a, b)| b >= a));
        let prefix_ok = !e.marks_invalid && ordered && fits(0) && fits(1);
        let (ordinary, crossing) = (span(0, 1), span(1, 2));
        let branch = if !prefix_ok {
            Some(Reason::SequenceInvalid)
        } else if ordinary.is_none_or(|d| d >= T) {
            Some(Reason::OrdinaryUnproved)
        } else if crossing.is_none_or(|d| d <= T) {
            Some(Reason::CrossingUnproved)
        } else {
            None
        };

        // The reset counts and the one-shot flag are counted and ordered here; neither
        // confirms a cleanup.
        let reset = if e.sampled_resets != 1 {
            Some(Reason::SampledResets)
        } else if e.final_resets != 1 || !e.flag_consumed {
            Some(Reason::FinalResets)
        } else if !fits(2) {
            Some(Reason::RecoveryMissing)
        } else {
            None
        };

        let at_of = |s: Option<Sample>| s.and_then(|s| offsets(e.origin, s));
        let (positive_at, first_negative_at, last_negative_at) = (
            at_of(o.positive),
            at_of(o.first_negative),
            at_of(o.last_negative),
        );
        let samples = [o.positive, o.first_negative, o.last_negative];
        let polls_consistent = o.bad.is_none()
            && o.closed
            && samples
                .iter()
                .flatten()
                .all(|s| offsets(e.origin, *s).is_some());
        // An open or read error ended the loop: it is the primary hard failure, ahead of a
        // join failure, which is reported beside it. Absence of samples is then no miss.
        let hard = match (o.error, e.worker) {
            (Some(_), _) => Some(Reason::ReadError),
            (None, WorkerEnd::Returned) => None,
            (None, _) => Some(Reason::WorkerFailed),
        };
        let observer = if !polls_consistent {
            Some(Reason::PollInconsistent)
        } else if o.error.is_some() {
            None
        } else if o.count == 0 {
            Some(Reason::NoPoll)
        } else if o.positive.is_none() {
            Some(Reason::NegativeOnly)
        } else {
            None
        };

        let final_ok = e.final_state == Some(FINAL_OK);
        let problems = [
            hard,
            (!e.startup).then_some(Reason::SetupFailed),
            branch,
            reset,
            observer,
            (!final_ok).then_some(Reason::FinalState),
            match e.equality {
                Some(true) => None,
                Some(false) => Some(Reason::EqualityFailed),
                None => Some(Reason::EqualityNotReached),
            },
        ];
        Report {
            legacy,
            reason: problems.iter().flatten().next().copied().unwrap_or(legacy),
            problems,
            attribution: None,
            ordinary,
            crossing,
            sequence_ok: prefix_ok && fits(2),
            polls_consistent,
            eventual: e.final_resets == 1 && final_ok,
            polls: o.count,
            first_bad: o.bad,
            error: o.error,
            worker: e.worker,
            positive: positive_at.map(class),
            first_negative: first_negative_at.map(class),
            last_negative: last_negative_at.map(class),
            positive_at,
            first_negative_at,
            last_negative_at,
        }
    }

    pub fn at(base: Instant, ms: u64) -> Instant {
        base.checked_add(Duration::from_millis(ms))
            .expect("a fixed offset fits the Instant range")
    }

    /// The accepted sequence entered through Log by fixed writer 1, at offsets X, B0, B1, R.
    pub fn record(base: Instant, ms: [u64; 4]) -> Log<u8> {
        let log = Log::default();
        let [x, b, r] = WANT;
        let rows = [(x, ms[0], None), (b, ms[1], Some(ms[2])), (r, ms[3], None)];
        for ((kind, name, resets), start, end) in rows {
            let entry = Entry {
                kind,
                name,
                resets,
                at: at(base, start),
                end: end.map(|ms| at(base, ms)),
            };
            log.mark(1, entry);
        }
        log
    }

    pub fn sample(origin: Instant, p0: u64, p1: u64, p2: u64, version: u64) -> Sample {
        Sample {
            p0: at(origin, p0),
            p1: at(origin, p1),
            p2: at(origin, p2),
            version,
        }
    }

    /// A closed observer fed rows of (P0, P1, P2 offsets from the origin, version, present).
    pub fn observed(origin: Instant, rows: &[(u64, u64, u64, u64, bool)]) -> Observer {
        let mut o = Observer::default();
        for &(p0, p1, p2, version, present) in rows {
            o.admit(true, present, sample(origin, p0, p1, p2, version));
        }
        o.close();
        o
    }

    /// X at the base, then B0, B1 and R at the given offsets; one reset; one positive
    /// version-2 poll shortly after R; final ready state; equality passed.
    pub fn accepted(base: Instant, b0: u64, b1: u64, r: u64) -> Evidence {
        let (entries, marks_invalid) = record(base, [0, b0, b1, r]).finish(1);
        let origin = at(base, r);
        Evidence {
            startup: true,
            worker: WorkerEnd::Returned,
            entries,
            marks_invalid,
            sampled_resets: 1,
            origin,
            observer: observed(origin, &[(5, 6, 7, 2, true)]),
            final_resets: 1,
            flag_consumed: true,
            final_state: Some(FINAL_OK),
            equality: Some(true),
        }
    }

    /// The accepted evidence with its polls replaced; offsets count from its origin.
    pub fn polled(base: Instant, rows: &[(u64, u64, u64, u64, bool)]) -> Evidence {
        let e = accepted(base, 100, 1_600, 1_700);
        Evidence {
            observer: observed(e.origin, rows),
            ..e
        }
    }
}

/// A named mutation of accepted evidence and the reason it must be judged with.
type Row = (
    &'static str,
    fn(&mut o5_evidence::Evidence),
    o5_evidence::Reason,
);

#[test]
fn o5_witness_requires_an_ordinary_crossing() {
    use o5_evidence::{Entry, Reason, T, accepted, at, judge};
    use std::time::{Duration, Instant};

    let base = Instant::now();
    // Ordinary selection well inside T, with the full pause spanning T.
    let inside = judge(&accepted(base, 100, 1_600, 1_700));
    assert_eq!(
        (inside.ordinary, inside.crossing),
        (
            Some(Duration::from_millis(100)),
            Some(Duration::from_millis(1_500))
        ),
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

    // Both inequalities are strict, in whole milliseconds. The old judgment accepts every row.
    for (b0, b1, want) in [
        (1_199, 2_699, Reason::Accepted),
        (1_201, 2_701, Reason::OrdinaryUnproved),
        (100, 1_300, Reason::CrossingUnproved),
        (100, 1_299, Reason::CrossingUnproved),
        (100, 1_301, Reason::Accepted),
    ] {
        let report = judge(&accepted(base, b0, b1, b1 + 100));
        assert_eq!(
            (report.legacy, report.reason),
            (Reason::Accepted, want),
            "O5_ORDINARY_ROW b0={b0} b1={b1}"
        );
    }

    // A reversed pause or a missing X leaves the sequence unproved, not just the bound.
    let mut reversed = accepted(base, 100, 1_600, 1_700);
    reversed.entries[1] = reversed.entries[1].map(|m| Entry {
        end: Some(at(base, 50)),
        ..m
    });
    let reversed = judge(&reversed);
    assert_eq!(
        (reversed.reason, reversed.crossing),
        (Reason::SequenceInvalid, None),
        "O5_ORDINARY_REVERSED"
    );
    let mut no_x = accepted(base, 100, 1_600, 1_700);
    no_x.entries[0] = None;
    let no_x = judge(&no_x);
    assert_eq!(
        (no_x.reason, no_x.ordinary),
        (Reason::SequenceInvalid, None),
        "O5_ORDINARY_NO_X"
    );
}

#[test]
fn o5_witness_requires_the_injected_sequence() {
    use o5_evidence::{Entry, Evidence, Kind, Reason, WorkerEnd, accepted, at, end, judge, record};
    use std::time::Instant;

    let base = Instant::now();
    let rows: [Row; 15] = [
        ("accepted sequence", |_: &mut Evidence| {}, Reason::Accepted),
        (
            "wrong site",
            |e: &mut Evidence| e.entries[1] = e.entries[1].map(|m| Entry { name: "?", ..m }),
            Reason::SequenceInvalid,
        ),
        (
            "startup not confirmed",
            |e: &mut Evidence| e.startup = false,
            Reason::SetupFailed,
        ),
        (
            "no injection recorded, as after a real error before it",
            |e: &mut Evidence| e.entries[1] = None,
            Reason::SequenceInvalid,
        ),
        (
            "injected entry without its pause end",
            |e: &mut Evidence| e.entries[1] = e.entries[1].map(|m| Entry { end: None, ..m }),
            Reason::SequenceInvalid,
        ),
        (
            "second injection in place of the recovery",
            |e: &mut Evidence| {
                e.entries[2] = e.entries[2].map(|m| Entry {
                    kind: Kind::Injected,
                    resets: 0,
                    ..m
                });
            },
            Reason::RecoveryMissing,
        ),
        (
            "recovery stamped before the reset",
            |e: &mut Evidence| e.entries[2] = e.entries[2].map(|m| Entry { resets: 0, ..m }),
            Reason::RecoveryMissing,
        ),
        (
            "recovery missing",
            |e: &mut Evidence| e.entries[2] = None,
            Reason::RecoveryMissing,
        ),
        (
            "extra reset after the sample",
            |e: &mut Evidence| e.final_resets = 2,
            Reason::FinalResets,
        ),
        (
            "one-shot flag not consumed",
            |e: &mut Evidence| e.flag_consumed = false,
            Reason::FinalResets,
        ),
        (
            "reset count other than one at the sample",
            |e: &mut Evidence| e.sampled_resets = 2,
            Reason::SampledResets,
        ),
        (
            "recovery stamped before B1",
            |e: &mut Evidence| {
                e.entries[2] = e.entries[2]
                    .zip(e.entries[0])
                    .map(|(r, x)| Entry { at: x.at, ..r });
            },
            Reason::SequenceInvalid,
        ),
        (
            "record flagged invalid",
            |e: &mut Evidence| e.marks_invalid = true,
            Reason::SequenceInvalid,
        ),
        (
            "watcher returned an error",
            |e: &mut Evidence| e.worker = WorkerEnd::Failed,
            Reason::WorkerFailed,
        ),
        (
            "watcher panicked",
            |e: &mut Evidence| e.worker = WorkerEnd::Panicked,
            Reason::WorkerFailed,
        ),
    ];
    for (label, mutate, want) in rows {
        let mut e = accepted(base, 100, 1_600, 1_700);
        mutate(&mut e);
        assert_eq!(judge(&e).reason, want, "O5_SEQUENCE {label}");
    }

    // The three join outcomes map to their categories without a thread.
    let returned: std::thread::Result<Result<(), ()>> = Ok(Ok(()));
    let failed: std::thread::Result<Result<(), ()>> = Ok(Err(()));
    let panicked: std::thread::Result<Result<(), ()>> = Err(Box::new("worker panic"));
    assert_eq!(
        (end(&returned), end(&failed), end(&panicked)),
        (WorkerEnd::Returned, WorkerEnd::Failed, WorkerEnd::Panicked),
        "O5_WORKER_END"
    );

    // A valid X/B prefix without R still proves the branch but cannot pass the case.
    let mut prefix = accepted(base, 100, 1_600, 1_700);
    prefix.entries[2] = None;
    let prefix = judge(&prefix);
    assert_eq!(
        (
            prefix.ordinary.is_some(),
            prefix.crossing.is_some(),
            prefix.sequence_ok,
            prefix.reason
        ),
        (true, true, false, Reason::RecoveryMissing),
        "O5_SEQUENCE_PREFIX"
    );

    // The record itself, with fixed writer identities: an entry from a writer other than
    // the run thread, or a fourth entry, invalidates it. The prefix stays measurable.
    let from = |(entries, marks_invalid)| Evidence {
        entries,
        marks_invalid,
        ..accepted(base, 100, 1_600, 1_700)
    };
    let times = [0, 100, 1_600, 1_700];
    assert_eq!(
        judge(&from(record(base, times).finish(1))).reason,
        Reason::Accepted,
        "O5_LOG_OWN"
    );
    let foreign = judge(&from(record(base, times).finish(2)));
    assert_eq!(
        (foreign.ordinary.is_some(), foreign.reason),
        (true, Reason::SequenceInvalid),
        "O5_LOG_FOREIGN_WORKER"
    );
    let full = record(base, times);
    full.mark(
        1,
        Entry {
            kind: Kind::Resolved,
            name: "y",
            resets: 1,
            at: at(base, 1_800),
            end: None,
        },
    );
    assert_eq!(
        judge(&from(full.finish(1))).reason,
        Reason::SequenceInvalid,
        "O5_LOG_OVERFLOW"
    );
}

#[test]
fn o5_poll_distinguishes_absent_and_negative_samples() {
    use o5_evidence::{
        Attribution, Class, Evidence, Observer, Reason, Stage, WorkerEnd, accepted, at, end, judge,
        observed, polled, sample,
    };
    use std::time::{Duration, Instant};

    let base = Instant::now();
    // Valid worker offsets, one reset, successful join, eventual ready/present
    // version 2, but no admitted iteration and no completed read.
    let no_poll = judge(&Evidence {
        observer: observed(base, &[]),
        equality: None,
        ..accepted(base, 100, 1_600, 1_700)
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
    assert_eq!(
        no_poll.legacy_claim(),
        Some(Attribution::DeadlineMoved),
        "O5_NO_POLL the old claim, projected for comparison only"
    );
    // Every failing dimension stays visible: the unreached comparison is not hidden by the miss.
    assert_eq!(
        (no_poll.problems[4], no_poll.problems[6]),
        (Some(Reason::NoPoll), Some(Reason::EqualityNotReached)),
        "O5_NO_POLL simultaneous problems"
    );

    // Negative snapshots only, final state ready: also a miss, and a different one.
    let negative = judge(&polled(
        base,
        &[(5, 6, 7, 1, false), (15, 16, 17, 1, false)],
    ));
    assert_eq!(
        (negative.legacy, negative.reason, negative.attribution),
        (Reason::Miss, Reason::NegativeOnly, None),
        "O5_NEGATIVE_ONLY"
    );
    assert_eq!(
        (
            negative.polls,
            negative.first_negative,
            negative.last_negative,
            negative.eventual
        ),
        (2, Some(Class::Inside), Some(Class::Inside), true),
        "O5_NEGATIVE_ONLY evidence"
    );
    // The retained P0 - A, P1 - A and P2 - A offsets are emitted at full precision.
    let ms = |p: [u64; 3]| Some(p.map(Duration::from_millis));
    assert_eq!(
        (negative.first_negative_at, negative.last_negative_at),
        (ms([5, 6, 7]), ms([15, 16, 17])),
        "O5_NEGATIVE_ONLY offsets"
    );
    // One negative snapshot whose post-call sample is past the boundary.
    let edge = judge(&polled(base, &[(540, 549, 551, 1, false)]));
    assert_eq!(
        (edge.reason, edge.last_negative),
        (Reason::NegativeOnly, Some(Class::SnapshotInside)),
        "O5_NEGATIVE_BRACKETS_BOUNDARY"
    );
    assert_eq!(
        edge.last_negative_at,
        ms([540, 549, 551]),
        "O5_NEGATIVE_BRACKETS_BOUNDARY offsets"
    );

    // An open or read error was fatal before the old Boolean: it is not a miss and not a
    // negative sample, with or without an earlier negative.
    let origin = at(base, 1_700);
    for (stage, polls) in [(Stage::Open, 0), (Stage::Read, 1)] {
        let mut observer = Observer::default();
        if polls == 1 {
            observer.admit(true, false, sample(origin, 5, 6, 7, 1));
        }
        observer.fail(stage);
        observer.close();
        let report = judge(&Evidence {
            observer,
            ..polled(base, &[])
        });
        assert_eq!(
            (report.legacy, report.reason, report.error, report.polls),
            (Reason::ReadError, Reason::ReadError, Some(stage), polls),
            "O5_READ_ERROR {stage:?}"
        );
        assert_eq!(report.legacy_claim(), None, "O5_READ_ERROR {stage:?} claim");
    }

    // A join failure never masks the observer error: the stage stays the primary failure
    // and the worker's end is reported beside it.
    let failed: std::thread::Result<Result<(), ()>> = Ok(Err(()));
    let panicked: std::thread::Result<Result<(), ()>> = Err(Box::new("worker panic"));
    for (joined, want) in [
        (&failed, WorkerEnd::Failed),
        (&panicked, WorkerEnd::Panicked),
    ] {
        let mut observer = Observer::default();
        observer.fail(Stage::Read);
        observer.close();
        let report = judge(&Evidence {
            observer,
            worker: end(joined),
            ..polled(base, &[])
        });
        assert_eq!(
            (
                report.reason,
                report.problems[0],
                report.worker,
                report.error
            ),
            (
                Reason::ReadError,
                Some(Reason::ReadError),
                want,
                Some(Stage::Read)
            ),
            "O5_READ_ERROR_WITH_WORKER {want:?}"
        );
    }

    // The first inconsistent iteration stays on record although a later read is good.
    let mut observer = Observer::default();
    observer.admit(true, false, sample(origin, 5, 6, 7, 1));
    observer.admit(false, false, sample(origin, 15, 16, 17, 1));
    observer.admit(true, true, sample(origin, 25, 26, 27, 2));
    observer.close();
    let sticky = judge(&Evidence {
        observer,
        ..polled(base, &[])
    });
    assert_eq!(
        (sticky.legacy, sticky.reason, sticky.first_bad, sticky.polls),
        (Reason::Accepted, Reason::PollInconsistent, Some(2), 3),
        "O5_FIRST_INCONSISTENCY_KEPT"
    );

    // An answer after the loop closed is invalid, is not counted, stores nothing and
    // cannot rescue a miss.
    let mut late = Observer::default();
    late.close();
    late.admit(true, true, sample(origin, 5, 6, 7, 2));
    let late = judge(&Evidence {
        observer: late,
        ..polled(base, &[])
    });
    assert_eq!(
        (late.legacy, late.reason, late.positive, late.polls),
        (Reason::Miss, Reason::PollInconsistent, None, 0),
        "O5_CLOSED_OBSERVER_CANNOT_RESCUE"
    );
}

#[test]
fn o5_poll_preserves_the_guard_and_snapshot_rules() {
    use o5_evidence::{
        Class, Evidence, FINAL_OK, Final, Observer, Reason, accepted, at, judge, polled, sample,
    };
    use std::time::{Duration, Instant};

    let base = Instant::now();
    let origin = at(base, 1_700);
    // Negative at version 1, then positive at version 2, same epoch.
    let both = judge(&polled(base, &[(5, 6, 7, 1, false), (15, 16, 17, 2, true)]));
    assert_eq!(
        (both.reason, both.polls, both.first_negative, both.positive),
        (
            Reason::Accepted,
            2,
            Some(Class::Inside),
            Some(Class::Inside)
        ),
        "O5_GUARD_NEGATIVE_THEN_POSITIVE"
    );
    // The window classes and their exact boundaries. The positive of an admitted poll
    // keeps the old Boolean whatever its samples say: the class is evidence only.
    for (p, want) in [
        ((10, 20, 30), Class::Inside),
        ((540, 549, 549), Class::Inside),
        ((540, 549, 550), Class::SnapshotInside),
        ((549, 549, 900), Class::SnapshotInside),
        ((549, 550, 551), Class::Overlap),
        ((550, 551, 552), Class::Late),
    ] {
        let report = judge(&polled(base, &[(p.0, p.1, p.2, 2, true)]));
        assert_eq!(
            (report.reason, report.positive, report.positive_at),
            (
                Reason::Accepted,
                Some(want),
                Some([p.0, p.1, p.2].map(Duration::from_millis))
            ),
            "O5_GUARD_CLASS {p:?}"
        );
    }

    // Answers that cannot be reported as full success, each with its first bad iteration.
    for (label, rows, first_bad) in [
        ("version 1 with the file", vec![(5, 6, 7, 1, true)], 1),
        ("version 2 without the file", vec![(5, 6, 7, 2, false)], 1),
        ("P1 before P0", vec![(10, 5, 12, 1, false)], 1),
        (
            "second read overlaps the first",
            vec![(5, 6, 20, 1, false), (10, 11, 12, 2, true)],
            2,
        ),
        (
            "sample after the positive",
            vec![(5, 6, 7, 2, true), (8, 9, 10, 2, true)],
            2,
        ),
    ] {
        let report = judge(&polled(base, &rows));
        assert_eq!(
            (report.reason, report.first_bad, report.polls_consistent),
            (Reason::PollInconsistent, Some(first_bad), false),
            "O5_GUARD_INCONSISTENT {label}"
        );
    }
    // A sample after the positive is invalid but is not a counted iteration.
    let after = judge(&polled(base, &[(5, 6, 7, 2, true), (8, 9, 10, 2, true)]));
    assert_eq!(
        (after.polls, after.positive),
        (1, Some(Class::Inside)),
        "O5_GUARD_AFTER_POSITIVE_NOT_COUNTED"
    );
    let mut wrong_epoch = Observer::default();
    wrong_epoch.admit(false, true, sample(origin, 5, 6, 7, 2));
    wrong_epoch.close();
    let wrong_epoch = judge(&Evidence {
        observer: wrong_epoch,
        ..polled(base, &[])
    });
    assert_eq!(
        (wrong_epoch.legacy, wrong_epoch.reason),
        (Reason::Accepted, Reason::PollInconsistent),
        "O5_GUARD_WRONG_EPOCH"
    );
    let mut before_origin = polled(base, &[(5, 6, 7, 2, true)]);
    before_origin.origin = at(base, 10_000);
    let before_origin = judge(&before_origin);
    assert_eq!(
        (
            before_origin.reason,
            before_origin.positive,
            before_origin.positive_at,
        ),
        (Reason::PollInconsistent, None, None),
        "O5_GUARD_BEFORE_ORIGIN"
    );
    let mut flood = Observer::default();
    for _ in 0..256 {
        flood.admit(true, false, sample(origin, 1, 1, 1, 1));
    }
    flood.close();
    let flood = judge(&Evidence {
        observer: flood,
        ..polled(base, &[])
    });
    assert_eq!(
        (flood.reason, flood.first_bad, flood.polls),
        (Reason::PollInconsistent, Some(u8::MAX), u8::MAX),
        "O5_GUARD_COUNT_OVERFLOW"
    );

    // A positive snapshot or an eventual state after the loop does not cure these, and a
    // skipped or failed comparison is never success.
    let rows: [Row; 7] = [
        (
            "final snapshot not ready",
            |e: &mut Evidence| {
                e.final_state = Some(Final {
                    ready: false,
                    ..FINAL_OK
                })
            },
            Reason::FinalState,
        ),
        (
            "final snapshot at version 1",
            |e: &mut Evidence| {
                e.final_state = Some(Final {
                    version: 1,
                    ..FINAL_OK
                })
            },
            Reason::FinalState,
        ),
        (
            "final snapshot of another epoch",
            |e: &mut Evidence| {
                e.final_state = Some(Final {
                    epoch_ok: false,
                    ..FINAL_OK
                })
            },
            Reason::FinalState,
        ),
        (
            "final snapshot without the file",
            |e: &mut Evidence| {
                e.final_state = Some(Final {
                    present: false,
                    ..FINAL_OK
                })
            },
            Reason::FinalState,
        ),
        (
            "final snapshot unreadable",
            |e: &mut Evidence| e.final_state = None,
            Reason::FinalState,
        ),
        (
            "comparison not reached",
            |e: &mut Evidence| e.equality = None,
            Reason::EqualityNotReached,
        ),
        (
            "comparison failed",
            |e: &mut Evidence| e.equality = Some(false),
            Reason::EqualityFailed,
        ),
    ];
    for (label, mutate, want) in rows {
        let mut e = accepted(base, 100, 1_600, 1_700);
        mutate(&mut e);
        assert_eq!(judge(&e).reason, want, "O5_GUARD_FINAL {label}");
    }
    // A final snapshot failure and the comparison status are both reported.
    let mut both_bad = accepted(base, 100, 1_600, 1_700);
    both_bad.final_state = None;
    both_bad.equality = None;
    let both_bad = judge(&both_bad);
    assert_eq!(
        (both_bad.problems[5], both_bad.problems[6]),
        (Some(Reason::FinalState), Some(Reason::EqualityNotReached)),
        "O5_GUARD_FINAL_AND_COMPARISON_VISIBLE"
    );
}
