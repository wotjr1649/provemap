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

    let _ = observe(root, "long-reader", |dir| long_reader(dir, vfs));
    let _ = observe(root, "large-transaction", |dir| large_transaction(dir, vfs));
    installation.finish();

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
