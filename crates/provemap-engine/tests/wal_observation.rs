//! A4(a) physical WAL high-water measurement in its own SQLite process.
#![cfg(windows)]

#[allow(dead_code)]
mod store_support;
mod wal_observer;

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ffi};
use wal_observer::Observation;

#[test]
fn a4a_observes_the_physical_wal_peak() {
    with_fixture(run_observation);
}

fn run_observation(root: &Path) {
    check_fixture_failure_message();
    wal_observer::check_installation_failures();
    wal_observer::check_close_reuse(&fresh_case(root, "reuse"));
    wal_observer::check_call_failures(&fresh_case(root, "errors"));

    let installation = wal_observer::Installation::install();
    let vfs = installation.address();
    let (hint, ()) = observe(root, "size-hint", |dir| check_size_hint(dir, vfs));
    assert_eq!(
        hint.file_peaks().len(),
        2,
        "delete and reopen need distinct file records"
    );
    assert!(
        hint.counts().wal_marks >= 3,
        "two live handles and one reopen"
    );
    assert!(hint.file_peaks()[0] > hint.file_peaks()[1]);
    assert_eq!(hint.peak(), hint.file_peaks()[0]);

    // This closure is the original A4 workload and consistency assertions.
    let (a4, commit_sample) = observe(root, "a4", |dir| {
        store_support::run_a4(dir, |conn| wal_observer::check_connection(conn, vfs))
    });
    assert_eq!(a4.counts().main_opens, 5, "one writer and four readers");
    assert!(
        a4.peak() >= commit_sample,
        "physical peak must include the commit-time sample"
    );
    assert!(
        a4.peak() < 256 << 20,
        "physical WAL reached {} bytes",
        a4.peak()
    );

    let _ = observe(root, "long-reader", |dir| long_reader(dir, vfs));
    let _ = observe(root, "large-transaction", |dir| large_transaction(dir, vfs));
    let (metadata, ()) = observe(root, "metadata-only", |dir| {
        let sources = fresh_case(root, "metadata-only-src");
        let staging = fresh_case(root, "metadata-only-staging");
        metadata_only(dir, &sources, &staging, vfs)
    });
    installation.finish();

    // The additional metadata-only workload (revision 15, item 10) does not replace the A4 assertions above.
    assert!(
        metadata.peak() > provemap_engine::store::WAL_CHECKPOINT_BYTES,
        "the metadata-only workload never passed the checkpoint threshold: {} bytes",
        metadata.peak()
    );
    assert!(
        metadata.peak() < 256 << 20,
        "metadata-only physical WAL reached {} bytes",
        metadata.peak()
    );
}

fn with_fixture(run: impl FnOnce(&Path)) {
    let root = fresh_root();
    run(&root);
    fs::remove_dir_all(&root).unwrap_or_else(|error| {
        let name = root.file_name().unwrap().to_string_lossy();
        panic!("remove WAL fixture {name}: {error}");
    });
}

#[test]
fn wal_fixture_removes_each_successful_run() {
    for _ in 0..2 {
        let mut root = PathBuf::new();
        with_fixture(|dir| {
            root = dir.to_path_buf();
            let case = fresh_case(dir, "success");
            fs::write(case.join("graph.db"), b"synthetic fixture").unwrap();
        });
        assert!(
            !root.try_exists().unwrap(),
            "completed WAL fixture root was retained"
        );
    }
}

#[test]
fn wal_fixture_retains_failed_run() {
    let mut root = PathBuf::new();
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_fixture(|dir| {
            root = dir.to_path_buf();
            fs::write(dir.join("graph.db"), b"synthetic fixture").unwrap();
            panic!("synthetic observation failure");
        });
    }));
    assert_eq!(
        result.unwrap_err().downcast_ref::<&str>(),
        Some(&"synthetic observation failure")
    );
    assert_eq!(
        fs::read(root.join("graph.db")).unwrap(),
        b"synthetic fixture"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_fixture_reports_cleanup_failure() {
    let mut root = PathBuf::new();
    let mut open_file = None;
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_fixture(|dir| {
            root = dir.to_path_buf();
            open_file = Some(
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .share_mode(0)
                    .open(dir.join("graph.db"))
                    .unwrap(),
            );
        });
    }));
    let error = result.unwrap_err();
    let message = error.downcast_ref::<String>().unwrap();
    let name = root.file_name().unwrap().to_string_lossy();
    assert!(message.starts_with(&format!("remove WAL fixture {name}:")));
    drop(open_file);
    assert!(root.join("graph.db").try_exists().unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_fixture_roots_are_distinct_at_the_same_time() {
    let first = fresh_root_at(0);
    let second = fresh_root_at(0);
    assert_ne!(first, second);
    fs::remove_dir(first).unwrap();
    fs::remove_dir(second).unwrap();
}

fn fresh_root() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    fresh_root_at(nanos)
}

fn fresh_root_at(nanos: u128) -> PathBuf {
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("WAL-관찰");
    fs::create_dir_all(&base).expect("create WAL fixture parent");
    let sequence = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
    let root = base.join(format!("{}-{nanos}-{sequence}", std::process::id()));
    fs::create_dir(&root).expect("create fresh WAL fixture root");
    root
}

fn fresh_case(root: &Path, label: &str) -> PathBuf {
    let dir = root.join(label);
    fs::create_dir(&dir).expect("create fresh WAL fixture");
    dir
}

fn observe<T>(root: &Path, label: &str, run: impl FnOnce(&Path) -> T) -> (Observation, T) {
    let dir = fresh_case(root, label);
    wal_observer::start(&dir);
    let result = catch_unwind(AssertUnwindSafe(|| run(&dir)));
    let proof = wal_observer::finish();
    eprintln!(
        "WAL {label}/graph.db-wal: peak {} bytes, file peaks {:?}, {:?}",
        proof.peak(),
        proof.file_peaks(),
        proof.counts()
    );
    let value = result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    assert!(proof.complete(), "incomplete WAL observation for {label}");
    (proof, value)
}

fn check_fixture_failure_message() {
    let error = rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_CANTOPEN_FULLPATH),
        Some("synthetic-private-path-marker".into()),
    );
    assert_eq!(
        store_support::sqlite_failure(&error),
        "SQLite CannotOpen (primary 14, extended 782)"
    );
    assert_eq!(
        store_support::sqlite_failure(&rusqlite::Error::InvalidPath(
            "synthetic-private-path-marker".into()
        )),
        "invalid SQLite path"
    );
}

#[track_caller]
fn fixture_sqlite<T>(result: rusqlite::Result<T>, operation: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!(
            "graph.db: {operation}: {}",
            store_support::sqlite_failure(&error)
        ),
    }
}

fn open_db(dir: &Path, vfs: usize) -> Connection {
    let conn = fixture_sqlite(
        Connection::open(dir.join("graph.db")),
        "open synthetic database",
    );
    wal_observer::check_connection(&conn, vfs);
    conn
}

fn wal_db(dir: &Path, vfs: usize) -> Connection {
    let conn = open_db(dir, vfs);
    let mode: String = fixture_sqlite(
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0)),
        "set WAL mode",
    );
    assert_eq!(mode, "wal");
    fixture_sqlite(
        conn.execute_batch("CREATE TABLE payload(bytes BLOB); INSERT INTO payload VALUES (x'42')"),
        "initialize fixture rows",
    );
    conn
}

fn check_size_hint(dir: &Path, vfs: usize) {
    let conn = wal_db(dir, vfs);
    let reader = open_db(dir, vfs);
    assert_eq!(
        fixture_sqlite(
            reader.query_row("SELECT count(*) FROM payload", [], |row| row
                .get::<_, i64>(0)),
            "count size-hint fixture rows",
        ),
        1
    );

    let mut journal: *mut ffi::sqlite3_file = null_mut();
    // SAFETY: conn owns the open WAL and remains alive until all uses of its journal object end.
    let rounded = unsafe {
        let rc = ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_JOURNAL_POINTER,
            (&raw mut journal).cast(),
        );
        assert_eq!(rc, ffi::SQLITE_OK, "get active WAL journal object");
        let file = journal.as_ref().expect("active WAL journal pointer");
        let methods = file.pMethods.as_ref().expect("active WAL methods");
        let control = methods.xFileControl.expect("WAL xFileControl");
        let file_size = methods.xFileSize.expect("WAL xFileSize");
        let mut old = 0i64;
        assert_eq!(file_size(journal, &raw mut old), ffi::SQLITE_OK);
        assert!(old > 0);
        let mut chunk = 65_536i32;
        assert_eq!(
            control(
                journal,
                ffi::SQLITE_FCNTL_CHUNK_SIZE,
                (&raw mut chunk).cast()
            ),
            ffi::SQLITE_OK
        );
        let mut hint = old + i64::from(chunk) + 1;
        let expected = (hint + i64::from(chunk) - 1) / i64::from(chunk) * i64::from(chunk);
        assert_ne!(hint, expected);
        assert_eq!(
            control(journal, ffi::SQLITE_FCNTL_SIZE_HINT, (&raw mut hint).cast()),
            ffi::SQLITE_OK
        );
        assert_eq!(
            wal_observer::last_resize(),
            Some((old as u64, expected as u64))
        );
        expected as u64
    };
    drop(reader);
    let checkpoint: (i64, i64, i64) = fixture_sqlite(
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        }),
        "truncate checkpoint in size-hint fixture",
    );
    assert_eq!(checkpoint, (0, 0, 0));
    assert_eq!(wal_observer::last_resize(), Some((rounded, 0)));
    assert_eq!(wal_observer::peak(), rounded);
    drop(conn);

    let reopened = open_db(dir, vfs);
    fixture_sqlite(
        reopened.execute("INSERT INTO payload VALUES (x'43')", []),
        "write after reopening size-hint fixture",
    );
    assert_eq!(
        wal_observer::peak(),
        rounded,
        "delete and reopen must retain the transient peak"
    );
}

/// Revision 15, item 10: identity and debt commits made by the public watcher grow the WAL past the unchanged checkpoint
/// threshold with no graph-version increment; a held reader defers the RESTART that follows those commits, and once it
/// is released the next metadata-only commits run the deferred maintenance, so the WAL is reset within the limit.
fn metadata_only(dir: &Path, sources: &Path, staging: &Path, vfs: usize) {
    use provemap_engine::confine::Root;
    use provemap_engine::index::Indexer;
    use provemap_engine::store::{self, Reader, WAL_CHECKPOINT_BYTES, Writer};
    use provemap_engine::toy::Toy;
    use provemap_engine::watch::{Timing, watch_ready};
    use rusqlite::OptionalExtension;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};
    const FILES: usize = 1024;
    const WAVES: usize = 400;
    let names: Vec<String> = (0..FILES)
        .map(|i| format!("{i:04}-{}.toy", "m".repeat(48)))
        .collect();
    let text = |i: usize| format!("def f{i}\n");
    for (i, name) in names.iter().enumerate() {
        fs::write(sources.join(name), text(i)).expect("write metadata-only source");
    }
    let wal = || fs::metadata(dir.join("graph.db-wal")).map_or(0, |m| m.len());
    let writer = store_support::fixture_store(Writer::open(dir), "open metadata-only writer")
        .expect("metadata-only/graph.db: writer lease");
    let mut ix = Indexer::new(Root::new(sources).expect("metadata-only root"), writer, Toy);
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (stop, ready) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            watch_ready(&mut ix, &timing, &stop, || {
                ready.store(true, Ordering::SeqCst)
            })
        });
        // Stop the watcher before the scope joins it if an assertion below panics.
        struct StopWatcher<'a>(&'a AtomicBool);
        impl Drop for StopWatcher<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let stop_on_unwind = StopWatcher(&stop);
        let mut reader =
            store_support::fixture_store(Reader::open(dir), "open metadata-only reader");
        // The graph version, and whether every name carries `ids` (when given) with no native debt and no pending work.
        let mut settled = |ids: Option<&[[u8; 16]]>| -> (u64, bool) {
            let answer = store_support::fixture_store(
                reader.read(|conn| {
                    wal_observer::check_connection(conn, vfs);
                    if store::completion(conn)?.index_state() != "ready" {
                        return Ok(false);
                    }
                    let debt: i64 =
                        conn.query_row("SELECT count(*) FROM native_debt", [], |r| r.get(0))?;
                    let Some(ids) = ids else { return Ok(debt == 0) };
                    let mut row =
                        conn.prepare_cached("SELECT file_id FROM native_ids WHERE path = ?1")?;
                    for (name, id) in names.iter().zip(ids) {
                        let found: Option<Vec<u8>> =
                            row.query_row([name], |r| r.get(0)).optional()?;
                        if found.as_deref() != Some(&id[..]) {
                            return Ok(false);
                        }
                    }
                    Ok(debt == 0)
                }),
                "read metadata-only state",
            );
            (answer.graph_version, answer.value)
        };
        let mut wait = |ids: Option<&[[u8; 16]]>, what: &str| -> u64 {
            let t0 = Instant::now();
            loop {
                if ready.load(Ordering::SeqCst) {
                    let (version, done) = settled(ids);
                    if done {
                        return version;
                    }
                }
                assert!(!watcher.is_finished(), "the watcher ended during {what}");
                assert!(
                    t0.elapsed() < Duration::from_secs(60),
                    "{what} did not settle in 60 s"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // Each wave replaces every source with a new object holding the same bytes and modification time.
        let wave = || -> Vec<[u8; 16]> {
            names
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let target = sources.join(name);
                    let before = fs::metadata(&target).expect("source metadata");
                    let staged = staging.join(name);
                    fs::write(&staged, text(i)).expect("stage a replacement");
                    fs::File::options()
                        .write(true)
                        .open(&staged)
                        .and_then(|f| f.set_modified(before.modified()?))
                        .expect("keep the modification time");
                    fs::rename(&staged, &target).expect("replace a source");
                    object_id(&target)
                })
                .collect()
        };
        let version = wait(None, "the startup build");
        let pin = open_db(dir, vfs);
        fixture_sqlite(pin.execute_batch("BEGIN"), "begin the held reader");
        fixture_sqlite(
            pin.query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0)),
            "start the held reader's snapshot",
        );
        let mut waves = 0;
        while wal() <= WAL_CHECKPOINT_BYTES {
            waves += 1;
            assert!(
                waves <= WAVES,
                "{WAVES} waves left the WAL at {} bytes",
                wal()
            );
            let ids = wave();
            assert_eq!(
                wait(Some(&ids), "a held wave"),
                version,
                "a metadata-only wave moved the graph version"
            );
        }
        // Every commit of the last wave ran its maintenance over the threshold; the held snapshot deferred the RESTART.
        let deferred = wal();
        fixture_sqlite(pin.execute_batch("COMMIT"), "release the held reader");
        drop(pin);
        let ids = wave();
        assert_eq!(
            wait(Some(&ids), "the released wave"),
            version,
            "a metadata-only wave moved the graph version"
        );
        let after = wal();
        eprintln!(
            "WAL metadata-only diagnostic: {waves} held waves, deferred at {deferred} bytes, {after} bytes after release"
        );
        assert!(
            after <= WAL_CHECKPOINT_BYTES,
            "the deferred checkpoint did not reset the WAL: {deferred} bytes held, {after} after release"
        );
        drop(stop_on_unwind);
        let outcome = watcher.join().expect("the watcher panicked");
        store_support::fixture_store(outcome, "the metadata-only watcher");
    });
}

/// The file ID of the object now at `path`.
fn object_id(path: &Path) -> [u8; 16] {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    let file = fs::File::open(path).expect("open a source for its identity");
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the handle is open and `info` is writable storage of the size passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    assert_ne!(ok, 0, "read a source's file ID");
    info.FileId.Identifier
}

fn long_reader(dir: &Path, vfs: usize) {
    let writer = wal_db(dir, vfs);
    let mut reader = open_db(dir, vfs);
    let snapshot = fixture_sqlite(reader.transaction(), "open long-reader snapshot");
    let count = || {
        fixture_sqlite(
            snapshot.query_row("SELECT count(*) FROM payload", [], |r| r.get::<_, i64>(0)),
            "count long-reader snapshot rows",
        )
    };
    assert_eq!(count(), 1);
    for _ in 0..64 {
        fixture_sqlite(
            writer.execute("INSERT INTO payload VALUES (zeroblob(32768))", []),
            "write during long-reader snapshot",
        );
    }
    let (busy, log, checkpointed): (i64, i64, i64) = fixture_sqlite(
        writer.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        }),
        "passive checkpoint during long-reader snapshot",
    );
    assert_eq!(count(), 1);
    assert_eq!(busy, 0);
    assert!(
        log > checkpointed,
        "held read snapshot should leave frames uncheckpointed"
    );
    eprintln!("WAL long-reader diagnostic: {log} log frames, {checkpointed} checkpointed");
    fixture_sqlite(snapshot.commit(), "close long-reader snapshot");
}

fn large_transaction(dir: &Path, vfs: usize) {
    let mut writer = wal_db(dir, vfs);
    fixture_sqlite(
        writer.pragma_update(None, "cache_size", -256),
        "set diagnostic cache size",
    );
    let before = wal_observer::peak();
    let tx = fixture_sqlite(writer.transaction(), "begin large transaction");
    for _ in 0..128 {
        fixture_sqlite(
            tx.execute("INSERT INTO payload VALUES (zeroblob(32768))", []),
            "write large transaction row",
        );
    }
    let during = wal_observer::peak();
    assert!(
        during > before,
        "the large transaction should grow physical EOF before commit"
    );
    eprintln!(
        "WAL large-transaction diagnostic: before {before} bytes, before commit {during} bytes"
    );
    fixture_sqlite(tx.commit(), "commit large transaction");
}
