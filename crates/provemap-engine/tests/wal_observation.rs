//! A4(a) physical WAL high-water measurement in its own SQLite process.
#![cfg(windows)]

#[allow(dead_code)]
mod store_support;
mod wal_audit;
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
    let _serial = serial();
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
    use provemap_engine::store::{Reader, WAL_CHECKPOINT_BYTES, Writer};
    use provemap_engine::toy::Toy;
    use provemap_engine::watch::{Timing, watch_ready};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};
    const WAVES: usize = 400;
    const GROUP: usize = 64;
    let names = metadata_names();
    let text = |i: usize| format!("def f{i}\n");
    for (i, name) in names.iter().enumerate() {
        fs::write(sources.join(name), text(i)).expect("write metadata-only source");
    }
    let wal = || fs::metadata(dir.join("graph.db-wal")).map_or(0, |m| m.len());
    let writer = store_support::fixture_store(Writer::open(dir), "open metadata-only writer")
        .expect("metadata-only/graph.db: writer lease");
    let mut ix = Indexer::new(Root::new(sources).expect("metadata-only root"), writer, Toy);
    // The normal 10 s sweep: a recovery left unfinished by a loss is retried at that deadline (review 64).
    let timing = Timing::default();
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
        // The most native debt rows a poll saw, and how many polls saw a full recovery owed: which route the waves
        // took (diagnostic only).
        let (max_debt, recovery_polls) = (std::cell::Cell::new(0i64), std::cell::Cell::new(0u64));
        // One snapshot: the graph version and each settle condition, evaluated separately (review 64).
        let mut assessed = |group: &[String], ids: Option<&[[u8; 16]]>| -> (u64, Assessment) {
            let answer = store_support::fixture_store(
                reader.read(|conn| {
                    wal_observer::check_connection(conn, vfs);
                    assess(conn, group, ids)
                }),
                "read metadata-only state",
            );
            (answer.graph_version, answer.value)
        };
        // Settled: the index is ready, no native debt is left, and every name of `group` carries `ids` (when given).
        let mut wait = |group: &[String], ids: Option<&[[u8; 16]]>, what: &str| -> u64 {
            let t0 = Instant::now();
            loop {
                if ready.load(Ordering::SeqCst) {
                    let (version, state) = assessed(group, ids);
                    max_debt.set(max_debt.get().max(state.debt));
                    recovery_polls.set(recovery_polls.get() + u64::from(state.recovery));
                    if state.settled() {
                        return version;
                    }
                }
                let finished = watcher.is_finished();
                if finished || t0.elapsed() >= Duration::from_secs(60) {
                    let (version, state) = assessed(group, ids);
                    panic!(
                        "{what} did not settle in 60 s: elapsed {:?}, ready callback {}, watcher finished {finished}, WAL {} bytes, graph version {version}\n{}",
                        t0.elapsed(),
                        ready.load(Ordering::SeqCst),
                        wal(),
                        state.report
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // Rewrites the sources of `range` in place with the same bytes and modification time: the same objects, whose
        // content records register native debt that a verified read covers with no fact change.
        let rewrite = |range: std::ops::Range<usize>| {
            for (name, i) in names[range.clone()].iter().zip(range) {
                let target = sources.join(name);
                let before = fs::metadata(&target).expect("source metadata");
                fs::write(&target, text(i)).expect("rewrite a source in place");
                fs::File::options()
                    .write(true)
                    .open(&target)
                    .and_then(|f| f.set_modified(before.modified()?))
                    .expect("keep the modification time");
            }
        };
        // Replaces the sources of `range` with new objects holding the same bytes and modification time.
        let replace = |range: std::ops::Range<usize>| -> Vec<[u8; 16]> {
            names[range.clone()]
                .iter()
                .zip(range)
                .map(|(name, i)| {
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
        let version = wait(&[], None, "the startup build");
        // A wave replaces every source in paced groups, each settled before the next, so one group's records fit
        // the adapter's read buffer and take the native route (review 64: pace bounded groups).
        // In held waves (`proof`), each phase first needs its committed debt evidence from the audit (W6).
        let mut wave = |label: &str, mut proof: Option<&mut Proof>| {
            for start in (0..names.len()).step_by(GROUP) {
                let range = start..(start + GROUP).min(names.len());
                let what = format!("{label}, group at {start}");
                if let Some(proof) = proof.as_deref_mut() {
                    proof.scan(&what);
                }
                let ids = replace(range.clone());
                if let Some(proof) = proof.as_deref_mut() {
                    proof.phase(&names[range.clone()], &ids, FILE_TARGET, &what);
                }
                assert_eq!(
                    wait(
                        &names[range.clone()],
                        Some(&ids),
                        &format!("{label}, group at {start}")
                    ),
                    version,
                    "a metadata-only wave moved the graph version"
                );
                let what = format!("{label}, group at {start} rewritten");
                if let Some(proof) = proof.as_deref_mut() {
                    proof.scan(&what);
                }
                rewrite(range.clone());
                if let Some(proof) = proof.as_deref_mut() {
                    proof.phase(&names[range.clone()], &ids, CONTENT, &what);
                }
                assert_eq!(
                    wait(
                        &names[range],
                        Some(&ids),
                        &format!("{label}, group at {start} rewritten")
                    ),
                    version,
                    "a metadata-only wave moved the graph version"
                );
            }
        };
        // The held reader's snapshot is the audit's baseline, taken under a write-less fence (WAL delta §1.1).
        let mut fence = open_db(dir, vfs);
        let pin = open_db(dir, vfs);
        let (audit, base, pinned, fenced) =
            wal_audit::establish(Some(&mut fence), &pin, dir, || {})
                .unwrap_or_else(|e| panic!("{e}"));
        drop(fence);
        assert!(
            base == pinned,
            "audit inconclusive: the baseline ({} rows) differs from the pin's view ({} rows)",
            base.debt.len(),
            pinned.debt.len()
        );
        // Only a C or an E baseline counts as item-10 evidence (coordinator decision on D6).
        assert!(
            audit.baseline != "H",
            "audit inconclusive: an H baseline is not counted as item-10 evidence"
        );
        let baseline = audit.baseline;
        let mut proof = Proof {
            audit,
            last: base,
            registrations: 0,
            coverings: 0,
            debt_bytes: 0,
            phases: 0,
        };
        let mut waves = 0;
        while wal() <= WAL_CHECKPOINT_BYTES {
            waves += 1;
            assert!(
                waves <= WAVES,
                "{WAVES} waves left the WAL at {} bytes",
                wal()
            );
            wave(&format!("held wave {waves}"), Some(&mut proof));
        }
        proof.scan("the end of the held interval");
        // Every commit of the last wave ran its maintenance over the threshold; the held snapshot deferred the RESTART.
        let deferred = wal();
        fixture_sqlite(pin.execute_batch("COMMIT"), "release the held reader");
        drop(pin);
        wave("the released wave", None);
        let after = wal();
        eprintln!(
            "WAL metadata-only diagnostic: {waves} held waves, deferred at {deferred} bytes, {after} bytes after release, at most {} native_debt rows seen while polling, {} polls saw a full recovery owed",
            max_debt.get(),
            recovery_polls.get()
        );
        eprintln!(
            "WAL metadata-only audit: baseline {baseline}, fence waited {:?} and held {:?}, initial epoch accepted {}, no epoch change, {} phases proven, {} audited commits ({} registration, {} covering, none with the recovery marker), {} logical WAL bytes in commits that changed native_debt, logical extent {}",
            fenced.waited,
            fenced.held,
            proof.audit.initial,
            proof.phases,
            proof.audit.commits,
            proof.registrations,
            proof.coverings,
            proof.debt_bytes,
            proof.audit.extent()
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

const CONTENT: i64 = 1;
const FILE_TARGET: i64 = 2;

/// W6 (stage-4 correction r3, WAL delta §3): the audited held interval and its diagnostic counts. The evidence is
/// committed class coverage, not per-operation causation: a delayed record about the same IDs would satisfy it equally.
struct Proof {
    audit: wal_audit::Audit,
    last: wal_audit::State,
    registrations: u64,
    coverings: u64,
    debt_bytes: u64,
    phases: u64,
}

impl Proof {
    /// The commits completed since the last scan; an inconclusive audit or a recovery marker stops the workload.
    fn scan(&mut self, what: &str) -> Vec<wal_audit::State> {
        let commits = self.audit.scan().unwrap_or_else(|e| panic!("{e} ({what})"));
        commits
            .into_iter()
            .map(|commit| {
                assert!(
                    !commit.state.recovery,
                    "{what}: an audited commit holds watch_recovery_pending"
                );
                let (old, new) = (&self.last.debt, &commit.state.debt);
                let registered = new
                    .iter()
                    .any(|(k, (f, r))| old.get(k).is_none_or(|(of, or)| of != f || r & !or != 0));
                let covered = old
                    .iter()
                    .any(|(k, (_, or))| new.get(k).is_none_or(|(_, r)| or & !r != 0));
                self.registrations += u64::from(registered);
                self.coverings += u64::from(covered);
                if old != new {
                    self.debt_bytes += commit.bytes;
                }
                self.last = commit.state.clone();
                commit.state
            })
            .collect()
    }

    /// The phase's committed evidence after its start: the union of later commits registers every identity of
    /// `group` with `role` and its expected file ID, then a later commit holds none of them. Unproven after 60 s, it
    /// panics with the decoder state.
    fn phase(&mut self, group: &[String], ids: &[[u8; 16]], role: i64, what: &str) {
        use std::time::{Duration, Instant};
        let identities: Vec<String> = group
            .iter()
            .map(|name| provemap_engine::confine::fold_case(name))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        let t0 = Instant::now();
        loop {
            for state in self.scan(what) {
                if seen.len() < identities.len() {
                    for (identity, id) in identities.iter().zip(ids) {
                        if state
                            .debt
                            .get(identity)
                            .is_some_and(|(file, roles)| roles & role != 0 && file[..] == id[..])
                        {
                            seen.insert(identity);
                        }
                    }
                } else if identities.iter().all(|i| !state.debt.contains_key(i)) {
                    self.phases += 1;
                    return;
                }
            }
            assert!(
                t0.elapsed() < Duration::from_secs(60),
                "{what}: committed debt evidence unproven in 60 s: {} of {} identities registered with role {role}, {} commits audited, WAL logical extent {}, {} native_debt rows at the last commit",
                seen.len(),
                identities.len(),
                self.audit.commits,
                self.audit.extent(),
                self.last.debt.len()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The source names of the metadata-only workload.
fn metadata_names() -> Vec<String> {
    (0..1024)
        .map(|i| format!("{i:04}-{}.toy", "m".repeat(48)))
        .collect()
}

/// The settle conditions of one metadata-only snapshot, each evaluated, with what explains them.
struct Assessment {
    ready: bool,
    /// `watch_recovery_pending` is "true": a loss was marked and its full recovery is owed.
    recovery: bool,
    debt: i64,
    /// Names whose committed file ID is missing, or differs from the expected one.
    missing: usize,
    mismatched: usize,
    report: String,
}

impl Assessment {
    fn settled(&self) -> bool {
        self.ready && self.debt == 0 && self.missing == 0 && self.mismatched == 0
    }
}

/// Reads, in the caller's snapshot, the completion assessment, the watch and map markers, queue and debt counts, and
/// the expected-ID comparison with a bounded sample.
fn assess(
    conn: &Connection,
    names: &[String],
    ids: Option<&[[u8; 16]]>,
) -> provemap_engine::store::Result<Assessment> {
    use rusqlite::OptionalExtension;
    use std::fmt::Write as _;
    let completion = provemap_engine::store::completion(conn)?;
    let ready = completion.index_state() == "ready";
    let mut report = format!("completion {:.1500}\n", format!("{completion:?}"));
    let mut meta = conn.prepare(
        "SELECT key, substr(CAST(value AS TEXT), 1, 200) FROM meta WHERE key IN ('watch_recovery_pending', \
         'watch_stat_pending', 'native_map_valid', 'discovery_pending', 'rehash_owed', 'full_sweep_seen') ORDER BY key",
    )?;
    let markers: Vec<(String, Option<String>)> = meta
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let recovery = markers
        .iter()
        .any(|(key, value)| key == "watch_recovery_pending" && value.as_deref() == Some("true"));
    let _ = writeln!(report, "meta {markers:?}");
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    let _ = writeln!(
        report,
        "files {}, native_ids {}",
        count("SELECT count(*) FROM files")?,
        count("SELECT count(*) FROM native_ids")?
    );
    let mut queue = conn.prepare(
        "SELECT origins, active, count(*) FROM queue GROUP BY origins, active ORDER BY origins, active",
    )?;
    let queue: Vec<(i64, i64, i64)> = queue
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut sample =
        conn.prepare("SELECT path, origins, active FROM queue ORDER BY identity LIMIT 5")?;
    let sample: Vec<(String, i64, i64)> = sample
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let _ = writeln!(
        report,
        "queue (origins, active, count) {queue:?}, first {sample:?}"
    );
    let mut debt = conn.prepare(
        "SELECT roles, kind, generation, count(*) FROM native_debt GROUP BY roles, kind, generation",
    )?;
    let debt_rows: Vec<(i64, i64, i64, i64)> = debt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let debt: i64 = debt_rows.iter().map(|row| row.3).sum();
    let _ = writeln!(
        report,
        "native_debt (roles, kind, generation, count) {debt_rows:?}"
    );
    let (mut matched, mut missing, mut mismatched, mut differing) = (0, 0, 0, Vec::new());
    if let Some(ids) = ids {
        let mut row = conn.prepare_cached("SELECT file_id FROM native_ids WHERE path = ?1")?;
        for (name, id) in names.iter().zip(ids) {
            let found: Option<Vec<u8>> = row.query_row([name], |r| r.get(0)).optional()?;
            match found {
                Some(found) if found == id[..] => matched += 1,
                found => {
                    if found.is_some() {
                        mismatched += 1;
                    } else {
                        missing += 1;
                    }
                    if differing.len() < 3 {
                        let hex =
                            |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
                        differing.push(format!(
                            "{}: expected {} found {:?}",
                            &name[..4],
                            hex(id),
                            found.as_deref().map(hex)
                        ));
                    }
                }
            }
        }
        let _ = writeln!(
            report,
            "ids matched {matched}, missing {missing}, mismatched {mismatched}; first {differing:?}"
        );
    }
    Ok(Assessment {
        ready,
        recovery,
        debt,
        missing,
        mismatched,
        report,
    })
}

/// Serialises the tests of this binary that open SQLite: while an observation is active the observer's VFS is the
/// process default and counts any other database open, so a concurrent calibration would spoil the A4 counts.
static SQLITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SQLITE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// D6 (stage-4 correction r3, WAL delta §2 with review 72 N2): the audit decodes known commits of a test database
/// opened through the product's writer (for the schema) and driven by raw SQL with automatic checkpoints off. Expected
/// states come from fresh snapshots on a comparison connection. Every case runs and is reported on its own.
#[test]
fn wal_audit_decodes_known_commits() {
    type Case = fn(&Path) -> Result<String, String>;
    let _serial = serial();
    with_fixture(|root| {
        let cases: [(&str, Case); 9] = [
            ("committed-baseline", audit_committed_baseline),
            ("backfilled-baseline", audit_backfilled_baseline),
            (
                "passive-checkpoint-during-fence",
                audit_passive_checkpoint_during_fence,
            ),
            ("empty-wal", audit_empty_wal),
            ("second-epoch", audit_second_epoch),
            ("header-only", audit_header_only),
            ("fence-boundary", audit_fence_boundary),
            ("uncommitted-tail", audit_uncommitted_tail),
            ("corruption", audit_corruption),
        ];
        let (mut report, mut failed) = (String::new(), Vec::new());
        for (name, case) in cases {
            let dir = fresh_case(root, name);
            drop(
                store_support::fixture_store(
                    provemap_engine::store::Writer::open(&dir),
                    "open the calibration writer",
                )
                .expect("calibration writer lease"),
            );
            let outcome = catch_unwind(AssertUnwindSafe(|| case(&dir))).unwrap_or_else(|panic| {
                Err(panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default())
            });
            match outcome {
                Ok(outcome) => report += &format!("{name}: ok: {outcome}\n"),
                Err(error) => {
                    failed.push(name);
                    report += &format!("{name}: FAILED: {error}\n");
                }
            }
        }
        eprintln!("WAL audit calibration:\n{report}");
        assert!(failed.is_empty(), "{failed:?}\n{report}");
    });
}

fn ensure(holds: bool, what: impl FnOnce() -> String) -> Result<(), String> {
    if holds { Ok(()) } else { Err(what()) }
}

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}

/// A calibration connection with automatic checkpoints off, so that every checkpoint is a step of its case.
fn raw(dir: &Path) -> Connection {
    let conn = fixture_sqlite(
        Connection::open(dir.join("graph.db")),
        "open a calibration connection",
    );
    fixture_sqlite(
        conn.execute_batch("PRAGMA wal_autocheckpoint = 0"),
        "turn automatic checkpoints off",
    );
    conn
}

/// Commits one `native_debt` row named `identity` with `roles`.
fn put_debt(conn: &Connection, identity: &str, roles: i64) -> Result<(), String> {
    sql(conn.execute(
        "INSERT INTO native_debt VALUES (?1, zeroblob(8), zeroblob(16), 1, zeroblob(8), randomblob(16), zeroblob(16), 1, ?2)",
        rusqlite::params![identity, roles],
    ))
    .map(drop)
}

/// Two commits, so the WAL is in state C.
fn seed(conn: &Connection) -> Result<(), String> {
    put_debt(conn, "seed-a", 1)?;
    put_debt(conn, "seed-b", 2)
}

fn checkpoint(conn: &Connection, mode: &str) -> Result<(i64, i64, i64), String> {
    sql(
        conn.query_row(&format!("PRAGMA wal_checkpoint({mode})"), [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        }),
    )
}

fn wal_bytes(dir: &Path) -> Vec<u8> {
    fs::read(dir.join("graph.db-wal")).unwrap_or_default()
}

fn rows_of(state: &wal_audit::State) -> String {
    format!("{} rows, recovery {}", state.debt.len(), state.recovery)
}

/// Scans once and requires exactly one new commit equal to `cmp`'s fresh view.
fn one_commit(
    audit: &mut wal_audit::Audit,
    cmp: &Connection,
    step: &str,
) -> Result<wal_audit::State, String> {
    let fresh = sql(wal_audit::view(cmp))?;
    let commits = audit.scan()?;
    ensure(commits.len() == 1, || {
        format!("{step}: {} commits decoded", commits.len())
    })?;
    ensure(commits[0].state == fresh, || {
        format!(
            "{step}: decoded {} but fresh {}",
            rows_of(&commits[0].state),
            rows_of(&fresh)
        )
    })?;
    Ok(fresh)
}

/// The known transactions: register 300 rows (interior cells), cover half and change roles, set and delete the
/// recovery marker, cover the rest; each one commit whose decoded state equals the fresh view.
fn known(w: &Connection, cmp: &Connection, audit: &mut wal_audit::Audit) -> Result<String, String> {
    let steps = [
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 299)
         INSERT INTO native_debt SELECT printf('identity-%04d-%s', i, hex(zeroblob(24))), zeroblob(8), zeroblob(16), 1,
         zeroblob(8), randomblob(16), zeroblob(16), 1, 3 FROM n",
        "DELETE FROM native_debt WHERE identity LIKE 'identity-%' AND substr(identity, 10, 4) % 2 = 0;
         UPDATE native_debt SET roles = 1 WHERE identity LIKE 'identity-%' AND substr(identity, 10, 4) % 4 = 1",
        "INSERT INTO meta VALUES ('watch_recovery_pending', 'true')",
        "DELETE FROM meta WHERE key = 'watch_recovery_pending'",
        "DELETE FROM native_debt",
    ];
    let mut seen = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        sql(w.execute_batch(&format!("BEGIN; {step}; COMMIT")))?;
        let state = one_commit(audit, cmp, &format!("known step {i}"))?;
        if i == 0 {
            ensure(audit.interior()?, || {
                "300 rows left the native_debt root a leaf".into()
            })?;
        }
        seen.push(rows_of(&state));
    }
    Ok(format!(
        "5 decoded commits equal fresh views ({}), interior root",
        seen.join("; ")
    ))
}

fn audit_committed_baseline(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    let (mut audit, base, pinned, f) = wal_audit::establish(Some(&mut fence), &pin, dir, || {})?;
    ensure(audit.baseline == "C", || {
        format!("baseline {}", audit.baseline)
    })?;
    ensure(base == pinned, || {
        format!("baseline {} but pin {}", rows_of(&base), rows_of(&pinned))
    })?;
    let known = known(&w, &cmp, &mut audit)?;
    Ok(format!(
        "baseline C equals the pin ({}), fence {f:?}; {known}",
        rows_of(&base)
    ))
}

fn audit_backfilled_baseline(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    let done = checkpoint(&w, "PASSIVE")?;
    ensure(done.0 == 0 && done.1 > 0 && done.1 == done.2, || {
        format!("not fully backfilled: {done:?}")
    })?;
    let (mut audit, base, pinned, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {})?;
    ensure(audit.baseline == "C", || {
        format!("baseline {}", audit.baseline)
    })?;
    ensure(base == pinned, || {
        format!("baseline {} but pin {}", rows_of(&base), rows_of(&pinned))
    })?;
    let before = audit.epoch().expect("a C baseline has an epoch");
    put_debt(&w, "after-backfill", 1)?;
    match audit.scan() {
        Ok(commits) => {
            let fresh = sql(wal_audit::view(&cmp))?;
            ensure(commits.len() == 1 && commits[0].state == fresh, || {
                format!(
                    "appended: {} commits, fresh {}",
                    commits.len(),
                    rows_of(&fresh)
                )
            })?;
            Ok(format!(
                "checkpoint {done:?}; the later commit appended and decodes to the fresh view"
            ))
        }
        Err(error) if error.starts_with("audit inconclusive") => {
            let now = wal_audit::header(&wal_bytes(dir))?;
            ensure(now.salts != before.salts, || {
                format!("inconclusive without a new header: {error}")
            })?;
            Ok(format!(
                "checkpoint {done:?}; the later commit reset the WAL (salts {:08x?} to {:08x?}): {error}",
                before.salts, now.salts
            ))
        }
        Err(error) => Err(error),
    }
}

fn audit_passive_checkpoint_during_fence(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    let third = raw(dir);
    let ran = std::cell::Cell::new(None);
    let (mut audit, base, pinned, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {
        ran.set(Some(checkpoint(&third, "PASSIVE")))
    })?;
    let done = ran.take().expect("the checkpoint ran")?;
    ensure(done.0 == 0 && done.2 > 0 && done.1 == done.2, || {
        format!("the checkpoint did not backfill the committed frames: {done:?}")
    })?;
    ensure(audit.baseline == "C", || {
        format!("baseline {}", audit.baseline)
    })?;
    ensure(base == pinned, || {
        format!("baseline {} but pin {}", rows_of(&base), rows_of(&pinned))
    })?;
    put_debt(&w, "after-checkpoint", 1)?;
    one_commit(&mut audit, &cmp, "after the fenced checkpoint")?;
    Ok(format!(
        "a PASSIVE checkpoint under the fence backfilled {done:?}; baseline C equals the pin; the next commit decodes"
    ))
}

fn audit_empty_wal(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    let done = checkpoint(&w, "TRUNCATE")?;
    ensure(done == (0, 0, 0) && wal_bytes(dir).is_empty(), || {
        format!("not empty after TRUNCATE: {done:?}")
    })?;
    let (mut audit, base, pinned, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {})?;
    ensure(audit.baseline == "E", || {
        format!("baseline {}", audit.baseline)
    })?;
    ensure(base == pinned, || {
        format!("baseline {} but pin {}", rows_of(&base), rows_of(&pinned))
    })?;
    let known = known(&w, &cmp, &mut audit)?;
    ensure(audit.initial, || "no initial epoch accepted".into())?;
    Ok(format!(
        "baseline E equals the pin ({}); initial epoch accepted; {known}",
        rows_of(&base)
    ))
}

/// Continues the empty-wal sequence on its own fixture: after an initial epoch, the pin is released, the WAL is
/// truncated, a new pin is taken without a new baseline and a commit is made.
fn audit_second_epoch(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    checkpoint(&w, "TRUNCATE")?;
    let (mut audit, _, _, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {})?;
    ensure(audit.baseline == "E", || {
        format!("baseline {}", audit.baseline)
    })?;
    put_debt(&w, "first-epoch", 1)?;
    one_commit(&mut audit, &cmp, "the initial epoch")?;
    let first = audit.epoch().expect("the initial epoch");
    sql(pin.execute_batch("COMMIT"))?;
    let done = checkpoint(&w, "TRUNCATE")?;
    ensure(done == (0, 0, 0), || format!("second TRUNCATE {done:?}"))?;
    sql(pin.execute_batch("BEGIN"))?;
    sql(pin.query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0)))?;
    put_debt(&w, "second-epoch", 1)?;
    let now = wal_audit::header(&wal_bytes(dir))?;
    ensure(now.salts != first.salts, || {
        "the second epoch kept the first epoch's salts".into()
    })?;
    match audit.scan() {
        Err(error) if error.starts_with("audit inconclusive") => Ok(format!(
            "new header observed (salts {:08x?} to {:08x?}); {error}",
            first.salts, now.salts
        )),
        other => Err(format!(
            "the second epoch was not refused: {:?}",
            other.map(|c| c.len())
        )),
    }
}

/// Spills an uncommitted write transaction of 300 large rows named with `prefix` on `conn` (cache_size 1), leaving it open.
fn spill(conn: &Connection, prefix: &str) -> Result<(), String> {
    sql(conn.execute_batch(&format!(
        "PRAGMA cache_size = 1; BEGIN;
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 299)
         INSERT INTO native_debt SELECT printf('{prefix}-%04d-%s', i, hex(randomblob(100))), zeroblob(8), zeroblob(16),
         1, zeroblob(8), randomblob(16), zeroblob(16), 1, 1 FROM n;"
    )))
}

/// State H by an owned sequence on one connection: its TRUNCATE restarts the log (its checkpoint sequence becomes
/// non-zero and the wal-index gets new salts), its spilled transaction writes the header from those values with valid
/// non-commit frames and is rolled back, and its next commit rewrites the same header at frame 1 (pinned SQLite
/// walRestartHdr, walFrames and sqlite3WalUndo; ledger). A spill on another connection, whose own checkpoint
/// sequence is still 0, draws new random salts instead.
fn audit_header_only(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    checkpoint(&w, "TRUNCATE")?;
    spill(&w, "abandoned")?;
    sql(w.execute_batch("ROLLBACK; PRAGMA cache_size = -2000"))?;
    let bytes = wal_bytes(dir);
    let h = wal_audit::header(&bytes)?;
    let (txns, frames) = wal_audit::transactions(&h, &bytes[32..], 32, header_sum(&bytes));
    ensure(txns.is_empty() && frames > 0, || {
        format!("not state H: {} commits, {frames} valid frames", txns.len())
    })?;
    let (mut audit, base, pinned, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {})?;
    ensure(audit.baseline == "H", || {
        format!("baseline {}", audit.baseline)
    })?;
    ensure(base == pinned, || {
        format!("baseline {} but pin {}", rows_of(&base), rows_of(&pinned))
    })?;
    put_debt(&w, "after-header", 1)?;
    let now = wal_audit::header(&wal_bytes(dir))?;
    if now == h {
        one_commit(&mut audit, &cmp, "after the header-only baseline")?;
        let known = known(&w, &cmp, &mut audit)?;
        Ok(format!(
            "H with {frames} valid non-commit frames; the header was kept; baseline equals the pin; {known}"
        ))
    } else {
        match audit.scan() {
            Err(error) if error.starts_with("audit inconclusive") => Ok(format!(
                "H with {frames} valid non-commit frames; the header was re-initialized (legal, pre-registered): {error}"
            )),
            other => Err(format!(
                "a re-initialized header was not refused: {:?}",
                other.map(|c| c.len())
            )),
        }
    }
}

/// The stored header checksum of a WAL copy, the seed of its first frame.
fn header_sum(bytes: &[u8]) -> [u32; 2] {
    [24, 28].map(|at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()))
}

fn audit_fence_boundary(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence) = (raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    let (_, base, pinned, _) = wal_audit::establish(None, &pin, dir, || {
        put_debt(&w, "unfenced", 1).expect("the unfenced commit")
    })?;
    let fresh = sql(wal_audit::view(&cmp))?;
    ensure(
        base == fresh && base != pinned && base.debt.len() == pinned.debt.len() + 1,
        || {
            format!(
                "unfenced: baseline {}, pin {}, fresh {}",
                rows_of(&base),
                rows_of(&pinned),
                rows_of(&fresh)
            )
        },
    )?;
    let unfenced = (rows_of(&fresh), rows_of(&pinned));
    sql(pin.execute_batch("COMMIT"))?;
    sql(w.busy_timeout(std::time::Duration::ZERO))?;
    let attempt = std::cell::RefCell::new(None);
    let (_, base, pinned, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {
        *attempt.borrow_mut() = Some(put_debt(&w, "fenced", 1))
    })?;
    let attempt = attempt.take().expect("the fenced attempt ran");
    ensure(
        attempt
            .as_ref()
            .is_err_and(|e| e.contains("locked") || e.contains("busy")),
        || format!("the fenced commit was not refused BUSY: {attempt:?}"),
    )?;
    ensure(base == pinned, || {
        format!(
            "fenced: baseline {} but pin {}",
            rows_of(&base),
            rows_of(&pinned)
        )
    })?;
    Ok(format!(
        "unfenced: the raw prefix holds one more commit than the pin ({} against {}); fenced: the commit attempt failed ({}) and the baseline equals the pin",
        unfenced.0,
        unfenced.1,
        attempt.unwrap_err()
    ))
}

fn audit_uncommitted_tail(dir: &Path) -> Result<String, String> {
    let (w, cmp, pin, mut fence, s) = (raw(dir), raw(dir), raw(dir), raw(dir), raw(dir));
    seed(&w)?;
    let (mut audit, base, pinned, _) = wal_audit::establish(Some(&mut fence), &pin, dir, || {})?;
    ensure(audit.baseline == "C" && base == pinned, || {
        format!("baseline {}", audit.baseline)
    })?;
    let committed = audit.extent();
    spill(&s, "abandoned")?;
    let copy = wal_bytes(dir);
    ensure(copy.len() as u64 > committed, || {
        "the transaction spilled no frames".into()
    })?;
    let open = audit.scan()?;
    ensure(open.is_empty(), || {
        format!("{} commits decoded from an open transaction", open.len())
    })?;
    let h = wal_audit::header(&copy)?;
    let (txns, frames) = wal_audit::transactions(&h, &copy[32..], 32, header_sum(&copy));
    ensure(txns.last().map(|t| t.end) == Some(committed), || {
        "the copy's last commit is not the baseline's".into()
    })?;
    sql(s.execute_batch("ROLLBACK"))?;
    put_debt(&w, "reuse-a", 1)?;
    let after = one_commit(&mut audit, &cmp, "the commit after the rollback")?;
    ensure(
        after.debt.keys().all(|k| !k.starts_with("abandoned")),
        || "abandoned rows decoded".into(),
    )?;
    ensure(audit.extent() < copy.len() as u64, || {
        "the new commit did not reuse the abandoned frame positions".into()
    })?;
    Ok(format!(
        "the open transaction's {} spilled frames were not reported ({} valid frames in the copy, {} commits); after the rollback a different commit reused their positions (extent {} within {} bytes) and decodes to the fresh view ({})",
        frames - (committed as usize - 32) / (24 + h.page),
        frames,
        txns.len(),
        audit.extent(),
        copy.len(),
        rows_of(&after)
    ))
}

fn audit_corruption(dir: &Path) -> Result<String, String> {
    let w = raw(dir);
    seed(&w)?;
    for i in 0..4 {
        put_debt(&w, &format!("more-{i}"), 1)?;
    }
    let copy = wal_bytes(dir);
    let h = wal_audit::header(&copy)?;
    let sum = header_sum(&copy);
    let count = |bytes: &[u8]| wal_audit::transactions(&h, &bytes[32..], 32, sum).0;
    let txns = count(&copy);
    let n = txns.len();
    ensure(n == 6, || format!("{n} commits in the copy"))?;
    let k = txns[2].end as usize;
    let frame = 24 + h.page;
    let mut out = Vec::new();
    let mut prefix = |what: &str, change: &dyn Fn(&mut Vec<u8>)| -> Result<(), String> {
        let mut bytes = copy.clone();
        change(&mut bytes);
        ensure(bytes != copy, || format!("{what}: the copy did not change"))?;
        let got = count(&bytes);
        ensure(got.len() == 3 && got[2].end as usize == k, || {
            format!("{what}: {} commits", got.len())
        })?;
        out.push(format!("{what}: the prefix ends before frame at {k}"));
        Ok(())
    };
    prefix("flipped checksum", &|b| b[k + 16] ^= 1)?;
    prefix("changed salt", &|b| b[k + 8] ^= 1)?;
    prefix("torn frame", &|b| {
        b[k + 24 + frame / 2..k + frame]
            .iter_mut()
            .for_each(|x| *x ^= 0xff)
    })?;
    let cut = (txns[n - 2].end + txns[n - 1].end) as usize / 2;
    let got = count(&copy[..cut]);
    ensure(got.len() == n - 1, || format!("cut: {} commits", got.len()))?;
    out.push(format!(
        "cut at {cut} inside the last transaction: {} commits",
        got.len()
    ));
    let mut bad = copy.clone();
    bad[24] ^= 1;
    let refused = wal_audit::header(&bad);
    ensure(
        refused
            .as_ref()
            .is_err_and(|e| e.starts_with("audit inconclusive")),
        || "a bad header checksum was accepted".into(),
    )?;
    out.push(format!("bad header checksum: {}", refused.unwrap_err()));
    // A leaf index page whose one cell has a 5000-byte payload, 908 bytes of it local, and a record header whose first
    // field (4990 bytes of text) runs past the local payload.
    let mut page = vec![0u8; 4096];
    page[0] = 0x0a;
    page[3..5].copy_from_slice(&1u16.to_be_bytes());
    page[8..10].copy_from_slice(&200u16.to_be_bytes());
    page[200..205].copy_from_slice(&[0xa7, 0x08, 0x03, 0xce, 0x09]);
    let decoded = wal_audit::rows(&|_| Ok(page.clone()), 4096, 2, 1);
    ensure(
        decoded
            .as_ref()
            .is_err_and(|e| e.contains("exceeds the local payload")),
        || format!("an overflowing row decoded as {decoded:?}"),
    )?;
    out.push(format!("overflowing row: {}", decoded.unwrap_err()));
    Ok(out.join("; "))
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
