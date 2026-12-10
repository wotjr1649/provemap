//! Revision-15 regressions that cut at acknowledged watch-trace points (S-W) instead of polled snapshots. Each
//! interval keeps every event from before its first scenario batch to a named terminal under one deadline; a trace that
//! misses its terminal is an inconclusive observer, never evidence about the watcher.

use super::trace::{self, Absorbed, Inconclusive, Tracer, WatchTrace};
use super::{EventSender, Timing, event_channel, run_ready};
use crate::confine::Root;
use crate::index::{Extractor, Indexer};
use crate::store::{self, Reader, Writer};
use crate::test_fixtures::{evidence, rewrite_same_stat, set_short_name, temp_fixture};
use crate::toy::Toy;
use notify::EventKind;
use notify::event::{DataChange, ModifyKind, RemoveKind};
use rusqlite::{Connection, OptionalExtension};
use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const SENTINEL: &str = "sentinel-published.toy";
const CANARY: &str = "quiet.toy";
const OLD_CANARY: &str = "def oldcanary\nuse oldcanary\n";
const NEW_CANARY: &str = "def newcanary\nuse newcanary\n";
const OLD_CANARY_SYMBOL: &str = "symbol\t\"quiet.toy\"\t\"toy_def\"\t\"oldcanary\"";
/// The bound of one declared observation interval.
const INTERVAL: Duration = Duration::from_secs(20);

const IDLE: WatchTrace = WatchTrace::Waiting {
    pending: false,
    lost: false,
    recovering: false,
    blocked: false,
};

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A name-only event whose paths are spelled under the root handle's path, one component at a time.
fn event(kind: EventKind, root: &Root, rels: &[&str]) -> notify::Event {
    rels.iter().fold(notify::Event::new(kind), |event, rel| {
        event.add_path(
            rel.split('/')
                .fold(root.path().to_path_buf(), |path, name| path.join(name)),
        )
    })
}

fn modify_data() -> EventKind {
    EventKind::Modify(ModifyKind::Data(DataChange::Any))
}

fn remove_any() -> EventKind {
    EventKind::Remove(RemoveKind::Any)
}

fn meta(conn: &Connection, key: &str) -> store::Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten())
}

/// The dump of a fresh full build of `root` in its own data directory.
fn full_dump<E: Extractor>(root: &Path, data: &Path, extractor: E) -> String {
    let mut ix = Indexer::new(
        Root::new(root).unwrap(),
        Writer::open(data).unwrap().unwrap(),
        extractor,
    );
    ix.sweep().unwrap();
    drop(ix);
    Reader::open(data)
        .unwrap()
        .read(|conn| {
            store::completion(conn)?.require_ready()?;
            store::dump(conn)
        })
        .unwrap()
        .value
}

/// The snapshot a regression asserts: graph version, health, the two watch markers, recorded HEAD and dump.
#[derive(Debug)]
#[allow(dead_code)] // Each regression reads only the parts it asserts; evidence prints all of them.
struct Snapshot {
    graph_version: u64,
    completion: store::Completion,
    recovery: Option<String>,
    stat: Option<String>,
    head: Option<String>,
    dump: String,
}

fn snapshot(reader: &mut Reader) -> Snapshot {
    let answer = reader
        .read(|conn| {
            Ok((
                store::completion(conn)?,
                meta(conn, "watch_recovery_pending")?,
                meta(conn, "watch_stat_pending")?,
                meta(conn, "head")?,
                store::dump(conn)?,
            ))
        })
        .unwrap();
    let (completion, recovery, stat, head, dump) = answer.value;
    Snapshot {
        graph_version: answer.graph_version,
        completion,
        recovery,
        stat,
        head,
        dump,
    }
}

/// Batches absorbed so far in an interval, and whether a write committed after the last of them.
#[derive(Clone, Copy, Debug, Default)]
struct Progress {
    absorbed: usize,
    written: bool,
}

/// A watch loop on its own thread, with the trace installed on that thread.
struct Watch {
    trace: mpsc::Receiver<WatchTrace>,
    held: fn(&WatchTrace) -> bool,
    release: mpsc::Sender<()>,
    send: EventSender,
    stop: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<store::Result<()>>,
}

fn never(_: &WatchTrace) -> bool {
    false
}

impl Watch {
    /// Starts the loop and reads its startup until `started` accepts an event.
    fn start<E: Extractor + Send + 'static>(
        mut ix: Indexer<E>,
        sweep_every: Duration,
        held: fn(&WatchTrace) -> bool,
        started: fn(&WatchTrace) -> bool,
    ) -> (Self, Result<Vec<WatchTrace>, Inconclusive>) {
        let (send, events) = event_channel();
        let (traced, trace) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                trace::install(Tracer {
                    send: traced,
                    hold: Some((held, hold)),
                });
                let timing = Timing {
                    sweep_every,
                    ..Timing::default()
                };
                run_ready(&mut ix, events, &timing, &stop, || {})
            })
        };
        let watch = Watch {
            trace,
            held,
            release,
            send,
            stop,
            worker,
        };
        let startup = watch.until(Instant::now() + INTERVAL, started, &mut |_| {});
        (watch, startup)
    }

    /// Reads the trace up to the first event `end` accepts, before `deadline`. Each held event is passed to `at_hold`
    /// and then released.
    fn until(
        &self,
        deadline: Instant,
        end: impl Fn(&WatchTrace) -> bool,
        at_hold: &mut dyn FnMut(&WatchTrace),
    ) -> Result<Vec<WatchTrace>, Inconclusive> {
        trace::collect(&self.trace, deadline, self.held, end, &mut |event| {
            at_hold(event);
            let _ = self.release.send(());
        })
    }

    /// Reads one interval, under one deadline, until `end` accepts an event given the interval's progress.
    fn interval(
        &self,
        end: impl Fn(&WatchTrace, Progress) -> bool,
        at_hold: &mut dyn FnMut(&WatchTrace),
    ) -> Result<Vec<WatchTrace>, Inconclusive> {
        let progress = Cell::new(Progress::default());
        self.until(
            Instant::now() + INTERVAL,
            |event| {
                let mut p = progress.get();
                match event {
                    WatchTrace::Absorbed { .. } => {
                        p.absorbed += 1;
                        p.written = false;
                    }
                    WatchTrace::Written { .. } => p.written = true,
                    _ => {}
                }
                progress.set(p);
                end(event, p)
            },
            at_hold,
        )
    }

    /// Stops and joins the loop; a held event is released by dropping the release channel.
    fn finish(self) -> store::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.release);
        drop(self.trace);
        self.worker.join().unwrap()
    }
}

/// The interval ends at the first idle wait after `batches` batches and a write committed after the last of them.
fn settled(batches: usize) -> impl Fn(&WatchTrace, Progress) -> bool {
    move |event, p| p.absorbed == batches && p.written && *event == IDLE
}

/// Startup ends at the loop's first idle wait.
fn idle(event: &WatchTrace) -> bool {
    *event == IDLE
}

fn inconclusive(phase: &str, outcome: Result<Vec<WatchTrace>, Inconclusive>) -> Vec<WatchTrace> {
    outcome
        .unwrap_or_else(|inconclusive| panic!("observer inconclusive at {phase}: {inconclusive:?}"))
}

/// Events that show the full-recovery route: a committed or attempted loss marker, or a recovery attempt.
fn recovery_route(trace: &[WatchTrace]) -> Vec<&WatchTrace> {
    trace
        .iter()
        .filter(|event| {
            matches!(
                event,
                WatchTrace::LossMarked { .. } | WatchTrace::AttemptStarted { recovery: true, .. }
            )
        })
        .collect()
}

fn toy_indexer(root: &Root, data: &Path) -> Indexer<Toy> {
    Indexer::new(root.clone(), Writer::open(data).unwrap().unwrap(), Toy)
}

#[test]
fn revision15_name_only_fallback_applies_conservative_identity_policy() {
    let base = temp_fixture("name-only-fallback");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".gitignore", "ignored_b.toy\n");
    put(&root, "longfilename_a.toy", "def aold\n");
    put(&root, "ignored_b.toy", "def bignored\n");
    put(&root, SENTINEL, "def initial\n");
    set_short_name(&root.join("longfilename_a.toy"), "SHORT.TOY");
    let root_handle = Root::new(&root).unwrap();
    assert_eq!(
        root_handle.disk_rel("SHORT.TOY").as_deref(),
        Some("longfilename_a.toy")
    );
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(30),
        never,
        idle,
    );
    inconclusive("startup", startup);
    rewrite_same_stat(&root.join("longfilename_a.toy"), "def anew\n");
    set_short_name(&root.join("longfilename_a.toy"), "");
    set_short_name(&root.join("ignored_b.toy"), "SHORT.TOY");
    assert_eq!(
        root_handle.disk_rel("SHORT.TOY").as_deref(),
        Some("ignored_b.toy")
    );
    put(&root, SENTINEL, "def published\n");
    watch
        .send
        .send(Ok(event(
            modify_data(),
            &root_handle,
            &["SHORT.TOY", SENTINEL],
        )))
        .unwrap();
    let interval = watch.interval(settled(1), &mut |_| {});
    let finished = watch.finish();
    let cut = snapshot(&mut Reader::open(&data).unwrap());
    let full = full_dump(&root, &base.join("full"), Toy);
    evidence(
        &base,
        &format!(
            "SHORT.TOY -> {:?}\ninterval: {interval:?}\ncut: {cut:?}\nfull:\n{full}\n",
            root_handle.disk_rel("SHORT.TOY")
        ),
    );
    let interval = inconclusive("the alias batch", interval);
    finished.unwrap();
    let recovery = interval
        .iter()
        .position(|event| matches!(event, WatchTrace::AttemptStarted { recovery: true, .. }));
    assert!(
        recovery.is_some_and(|at| interval[at..].iter().any(|event| matches!(
            event,
            WatchTrace::Written {
                recovery: Some(false),
                ..
            }
        ))),
        "name-only alias-capable content did not take full recovery: {interval:?}"
    );
    let last = interval.iter().rev().find_map(|event| match event {
        WatchTrace::Written { version, .. } => *version,
        _ => None,
    });
    assert_eq!(
        last,
        Some(cut.graph_version),
        "the cut is not the covering commit"
    );
    assert!(
        cut.dump.contains("\"anew\""),
        "A was not reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn revision15_name_only_short_shaped_removal_never_marks_recovery() {
    let base = temp_fixture("removal-never-recovers");
    let (root, data) = (base.join("root"), base.join("data"));
    let removed = [
        ("a.toy", "removeda"),
        ("src/foo.toy", "removedfoo"),
        ("unaliased-longname-control.toy", "removedcontrol"),
    ];
    for (rel, symbol) in removed {
        put(&root, rel, &format!("def {symbol}\n"));
    }
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(30),
        never,
        idle,
    );
    inconclusive("startup", startup);
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    for (rel, _) in removed {
        std::fs::remove_file(root.join(rel)).unwrap();
    }
    put(&root, SENTINEL, "def published\n");
    for (kind, rels) in [
        (
            remove_any(),
            &["a.toy", "unaliased-longname-control.toy"][..],
        ),
        (EventKind::Remove(RemoveKind::File), &["src/foo.toy"]),
        (modify_data(), &[SENTINEL]),
    ] {
        watch
            .send
            .send(Ok(event(kind, &root_handle, rels)))
            .unwrap();
    }
    let interval = watch.interval(settled(3), &mut |_| {});
    let finished = watch.finish();
    let cut = snapshot(&mut Reader::open(&data).unwrap());
    // Equality with the restored tree: the withheld canary bytes are put back with the same stat.
    rewrite_same_stat(&root.join(CANARY), OLD_CANARY);
    let full = full_dump(&root, &base.join("full"), Toy);
    evidence(
        &base,
        &format!("interval: {interval:?}\ncut: {cut:?}\nfull:\n{full}\n"),
    );
    let interval = inconclusive("the removal batches", interval);
    finished.unwrap();
    let route = recovery_route(&interval);
    assert!(
        route.is_empty(),
        "name-only removals took the full-recovery route {route:?}: {interval:?}"
    );
    for (_, symbol) in removed {
        assert!(!cut.dump.contains(&format!("\"{symbol}\"")), "{symbol}");
    }
    assert!(
        cut.dump.contains(OLD_CANARY_SYMBOL),
        "the unreported same-stat canary was reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    std::fs::remove_dir_all(base).unwrap();
}

/// Locks HEAD and reports it, then reads until the failed read is committed and the loop is idle. Returns the lock.
fn fail_head(watch: &Watch, root: &Root, reader: &mut Reader) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;

    let held = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.path().join(".git").join("HEAD"))
        .unwrap();
    watch
        .send
        .send(Ok(event(modify_data(), root, &[".git/HEAD"])))
        .unwrap();
    inconclusive("the failing HEAD", watch.interval(settled(1), &mut |_| {}));
    let owed = reader.read(store::completion).unwrap().value.rehash_owed;
    assert_eq!(
        owed,
        Some(store::RehashOwed::Unavailable),
        "fixture: the HEAD failure was not established"
    );
    held
}

#[test]
fn revision15_unrelated_short_shaped_old_path_never_marks_recovery_or_observes_head() {
    let base = temp_fixture("unrelated-short-never-head");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, "a.toy", "def removeda\n");
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(60),
        never,
        idle,
    );
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
    drop(fail_head(&watch, &root_handle, &mut reader));
    put(&root, ".git/HEAD", "changed\n");
    std::fs::remove_file(root.join("a.toy")).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    put(&root, SENTINEL, "def published\n");
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &["a.toy"])))
        .unwrap();
    watch
        .send
        .send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
        .unwrap();
    let interval = watch.interval(settled(2), &mut |_| {});
    let finished = watch.finish();
    let cut = snapshot(&mut reader);
    evidence(&base, &format!("interval: {interval:?}\ncut: {cut:?}\n"));
    let interval = inconclusive("the unrelated removal", interval);
    finished.unwrap();
    let route = recovery_route(&interval);
    assert!(
        route.is_empty(),
        "an unrelated old path took the full-recovery route {route:?}: {interval:?}"
    );
    let reads: Vec<_> = interval
        .iter()
        .filter(|event| matches!(event, WatchTrace::HeadObserved { .. }))
        .collect();
    assert!(
        reads.is_empty(),
        "an unrelated old path read HEAD before the periodic deadline {reads:?}: {interval:?}"
    );
    assert_eq!(cut.head.as_deref(), Some("original"), "{cut:?}");
    assert!(
        cut.dump.contains(OLD_CANARY_SYMBOL),
        "an unrelated old path forced full recovery:\n{}",
        cut.dump
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

/// Reads one stage of an interval, under the interval's deadline, appending every event read to `seen`.
fn step(
    watch: &Watch,
    deadline: Instant,
    seen: &mut Vec<WatchTrace>,
    phase: &str,
    end: impl Fn(&WatchTrace) -> bool,
    at_hold: &mut dyn FnMut(&WatchTrace),
) -> Result<(), String> {
    match watch.until(deadline, end, at_hold) {
        Ok(events) => {
            seen.extend(events);
            Ok(())
        }
        Err(inconclusive) => {
            seen.extend(inconclusive.seen);
            Err(format!(
                "observer inconclusive at {phase}: {}",
                inconclusive.reason
            ))
        }
    }
}

/// What each current reader returned, each on its own snapshot, right after `snapshot`.
#[derive(Debug)]
struct Gates {
    snapshot: Snapshot,
    raw_min_reached: Option<bool>,
    current_pending: bool,
    current_min_pending: bool,
    fresh_reached: Option<bool>,
}

fn gates(reader: &mut Reader, root: &Root) -> Gates {
    let snapshot = snapshot(reader);
    let min = store::MinVersion {
        db_epoch: reader.read(|_| Ok(())).unwrap().db_epoch,
        graph_version: snapshot.graph_version,
    };
    let raw = reader
        .read_min(&min, Duration::ZERO, store::completion)
        .unwrap();
    let current = reader.read_current(|_, _| Ok(()));
    let current_min = reader.read_current_min(&min, Duration::ZERO, |_, _| Ok(()));
    let (fresh, _) =
        crate::fresh::read_fresh(reader, root, &[], Some(&min), Duration::ZERO, |_| Ok(()))
            .unwrap();
    Gates {
        snapshot,
        raw_min_reached: raw.reached,
        current_pending: matches!(current, Err(store::StoreError::InputPending(_))),
        current_min_pending: matches!(current_min, Err(store::StoreError::InputPending(_))),
        fresh_reached: fresh.reached,
    }
}

fn assert_gated(gates: &Gates) {
    assert_eq!(gates.raw_min_reached, Some(false), "{gates:?}");
    assert!(gates.current_pending, "{gates:?}");
    assert!(gates.current_min_pending, "{gates:?}");
    assert_eq!(gates.fresh_reached, Some(false), "{gates:?}");
}

/// A committed stat transfer and the commit that clears it are held so the test reads exactly what they committed.
fn stat_writes(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::StatTransfer { busy: false } | WatchTrace::StatCleared { .. }
    )
}

/// Events after which the stat route can no longer be the one taken: full recovery, a published version, or idle.
fn off_stat_route(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::LossMarked { .. }
            | WatchTrace::AttemptStarted { recovery: true, .. }
            | WatchTrace::Written {
                version: Some(_),
                ..
            }
    ) || *event == IDLE
}

#[test]
fn revision15_busy_stat_transfer_is_attempted_gated_and_cleared() {
    let base = temp_fixture("busy-stat-transfer-trace");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def removeda\n");
    put(&root, CANARY, OLD_CANARY);
    let root_handle = Root::new(&root).unwrap();
    let mut ix = toy_indexer(&root_handle, &data);
    let tx = ix.writer().begin().unwrap();
    tx.conn().busy_timeout(Duration::ZERO).unwrap();
    tx.commit().unwrap();
    let (watch, startup) = Watch::start(ix, Duration::from_millis(1500), stat_writes, idle);
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read(|_| Ok(())).unwrap().graph_version;
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    std::fs::remove_file(root.join("a.toy")).unwrap();
    let lock = Connection::open(data.join("graph.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &["a.toy"])))
        .unwrap();
    let deadline = Instant::now() + INTERVAL;
    let mut seen = vec![];
    let (mut transferred, mut cleared) = (None, None);
    let outcome = (|| -> Result<(), String> {
        step(
            &watch,
            deadline,
            &mut seen,
            "the removal batch",
            |e| matches!(e, WatchTrace::Absorbed { .. }),
            &mut |_| {},
        )?;
        if let Some(WatchTrace::Absorbed {
            outcome: Absorbed::Lost,
            ..
        }) = seen.last()
        {
            return Err(
                "the name-only removal was absorbed as a watch loss (the full-recovery route)"
                    .into(),
            );
        }
        step(
            &watch,
            deadline,
            &mut seen,
            "the busy transfer",
            |e| matches!(e, WatchTrace::StatTransfer { .. }) || off_stat_route(e),
            &mut |_| {},
        )?;
        if seen.last() != Some(&WatchTrace::StatTransfer { busy: true }) {
            return Err(format!(
                "no busy stat transfer was attempted; the interval reached {:?}",
                seen.last()
            ));
        }
        let from = seen.len();
        step(
            &watch,
            deadline,
            &mut seen,
            "the blocked wait",
            |e| matches!(e, WatchTrace::Waiting { blocked: true, .. }),
            &mut |_| {},
        )?;
        if let Some(early) = seen[from..].iter().find(|e| {
            matches!(
                e,
                WatchTrace::Written { .. }
                    | WatchTrace::StatTransfer { busy: false }
                    | WatchTrace::StatCleared { .. }
            )
        }) {
            return Err(format!(
                "{early:?} was published while the write lock was held"
            ));
        }
        lock.execute_batch("ROLLBACK").unwrap();
        step(
            &watch,
            deadline,
            &mut seen,
            "the committed transfer",
            |e| *e == WatchTrace::StatTransfer { busy: false },
            &mut |e| {
                if *e == (WatchTrace::StatTransfer { busy: false }) {
                    transferred = Some(gates(&mut reader, &root_handle));
                }
            },
        )?;
        step(
            &watch,
            deadline,
            &mut seen,
            "the covering commit",
            |e| matches!(e, WatchTrace::StatCleared { .. }),
            &mut |e| {
                if matches!(e, WatchTrace::StatCleared { .. }) {
                    cleared = Some(snapshot(&mut reader));
                }
            },
        )?;
        Ok(())
    })();
    let _ = lock.execute_batch("ROLLBACK");
    drop(lock);
    let finished = watch.finish();
    let cut = snapshot(&mut reader);
    // Equality with the restored tree: the withheld canary bytes are put back with the same stat.
    rewrite_same_stat(&root.join(CANARY), OLD_CANARY);
    let full = full_dump(&root, &base.join("full"), Toy);
    evidence(
        &base,
        &format!(
            "outcome: {outcome:?}\ntrace: {seen:?}\ntransferred: {transferred:?}\ncleared: {cleared:?}\ncut: {cut:?}\nfull:\n{full}\n"
        ),
    );
    if let Err(failure) = outcome {
        panic!("{failure}: {seen:?}");
    }
    finished.unwrap();
    let route = recovery_route(&seen);
    assert!(
        route.is_empty(),
        "the stat transfer took the full-recovery route {route:?}"
    );
    let transferred = transferred.unwrap();
    assert_eq!(
        transferred.snapshot.stat.as_deref(),
        Some("true"),
        "{transferred:?}"
    );
    assert_eq!(
        transferred.snapshot.graph_version, baseline,
        "{transferred:?}"
    );
    assert_gated(&transferred);
    assert_eq!(cleared.unwrap().stat, None);
    assert!(!cut.dump.contains("\"removeda\""), "{}", cut.dump);
    assert!(
        cut.dump.contains(OLD_CANARY_SYMBOL),
        "the unreported same-stat canary was reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn revision15_no_version_covering_commit_clears_stat_health() {
    let base = temp_fixture("no-version-stat-clear-trace");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, CANARY, OLD_CANARY);
    let root_handle = Root::new(&root).unwrap();
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(30),
        stat_writes,
        idle,
    );
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read(|_| Ok(())).unwrap().graph_version;
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    // No sentinel, which would publish a version: the covering commit is acknowledged by the trace.
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &["gone.toy"])))
        .unwrap();
    let deadline = Instant::now() + INTERVAL;
    let mut seen = vec![];
    let (mut transferred, mut cleared) = (None, None);
    let outcome = (|| -> Result<(), String> {
        step(
            &watch,
            deadline,
            &mut seen,
            "the removal batch",
            |e| matches!(e, WatchTrace::Absorbed { .. }),
            &mut |_| {},
        )?;
        if let Some(WatchTrace::Absorbed { outcome, .. }) = seen.last()
            && *outcome != Absorbed::Signals
        {
            return Err(format!(
                "gone.toy was absorbed as {outcome:?}, not consumed as stat work"
            ));
        }
        step(
            &watch,
            deadline,
            &mut seen,
            "the stat transfer",
            |e| matches!(e, WatchTrace::StatTransfer { busy: false }) || off_stat_route(e),
            &mut |e| {
                if *e == (WatchTrace::StatTransfer { busy: false }) {
                    transferred = Some(snapshot(&mut reader));
                }
            },
        )?;
        if seen.last() != Some(&WatchTrace::StatTransfer { busy: false }) {
            return Err(format!(
                "no stat transfer was committed; the interval reached {:?}",
                seen.last()
            ));
        }
        step(
            &watch,
            deadline,
            &mut seen,
            "the covering commit",
            |e| matches!(e, WatchTrace::StatCleared { .. }) || off_stat_route(e),
            &mut |e| {
                if matches!(e, WatchTrace::StatCleared { .. }) {
                    cleared = Some(snapshot(&mut reader));
                }
            },
        )?;
        if seen.last() != Some(&WatchTrace::StatCleared { version: None }) {
            return Err(format!(
                "no unversioned covering commit cleared the stat work; the interval reached {:?}",
                seen.last()
            ));
        }
        Ok(())
    })();
    let finished = watch.finish();
    evidence(
        &base,
        &format!(
            "outcome: {outcome:?}\ntrace: {seen:?}\ntransferred: {transferred:?}\ncleared: {cleared:?}\n"
        ),
    );
    if let Err(failure) = outcome {
        panic!("{failure}: {seen:?}");
    }
    finished.unwrap();
    let route = recovery_route(&seen);
    assert!(
        route.is_empty(),
        "the stat work took the full-recovery route {route:?}"
    );
    let versions: Vec<_> = seen
        .iter()
        .filter(|e| {
            matches!(
                e,
                WatchTrace::Written {
                    version: Some(_),
                    ..
                }
            )
        })
        .collect();
    assert!(versions.is_empty(), "the stat work published {versions:?}");
    let transferred = transferred.unwrap();
    assert_eq!(transferred.stat.as_deref(), Some("true"), "{transferred:?}");
    assert_eq!(transferred.graph_version, baseline, "{transferred:?}");
    let cleared = cleared.unwrap();
    assert_eq!(cleared.stat, None, "{cleared:?}");
    assert_eq!(
        cleared.graph_version, baseline,
        "the covering commit published a version:\n{}",
        cleared.dump
    );
    assert_eq!(cleared.completion.index_state(), "ready", "{cleared:?}");
    assert!(
        cleared.dump.contains(OLD_CANARY_SYMBOL),
        "the unreported same-stat canary was reread:\n{}",
        cleared.dump
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn revision15_genuine_lexical_head_signal_keeps_its_retry_across_unrelated_stat_work() {
    let base = temp_fixture("lexical-head-retry");
    let (root, data) = (base.join("root"), base.join("data"));
    let removed = "unaliased-removed-longname.toy";
    put(&root, ".git/HEAD", "original\n");
    put(&root, removed, "def removedlong\n");
    put(&root, CANARY, OLD_CANARY);
    let root_handle = Root::new(&root).unwrap();
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(60),
        never,
        idle,
    );
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
    let lock = fail_head(&watch, &root_handle, &mut reader);
    std::fs::remove_file(root.join(removed)).unwrap();
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &[removed])))
        .unwrap();
    let unrelated = watch.interval(settled(1), &mut |_| {});
    let owed = reader.read(store::completion).unwrap().value.rehash_owed;
    drop(lock);
    std::fs::remove_file(root.join(".git/HEAD")).unwrap();
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &[".git/HEAD"])))
        .unwrap();
    let lexical = watch.interval(settled(1), &mut |_| {});
    let finished = watch.finish();
    let cut = snapshot(&mut reader);
    evidence(
        &base,
        &format!(
            "unrelated: {unrelated:?}\nretry owed after it: {owed:?}\nlexical: {lexical:?}\ncut: {cut:?}\n"
        ),
    );
    let unrelated = inconclusive("the unrelated removal", unrelated);
    let lexical = inconclusive("the lexical HEAD deletion", lexical);
    finished.unwrap();
    let reads: Vec<_> = unrelated
        .iter()
        .filter(|e| matches!(e, WatchTrace::HeadObserved { .. }))
        .collect();
    assert!(
        reads.is_empty(),
        "unrelated stat work read the failing HEAD before its retry was due {reads:?}: {unrelated:?}"
    );
    assert_eq!(
        owed,
        Some(store::RehashOwed::Unavailable),
        "unrelated stat work changed the HEAD retry duty"
    );
    assert!(
        lexical.contains(&WatchTrace::HeadObserved {
            at: trace::HeadRead::Start,
            outcome: trace::HeadOutcome::Missing,
        }),
        "the genuine HEAD deletion was not read: {lexical:?}"
    );
    assert_eq!(cut.head, None, "{cut:?}");
    assert!(!cut.dump.contains("\"removedlong\""), "{}", cut.dump);
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

/// The O-5 per-path state of one snapshot: failed inputs, retryable parses by path, and whether any parse is retryable.
fn o5(reader: &mut Reader) -> (store::FailedInputs, Vec<String>, bool) {
    reader
        .read(|conn| {
            let completion = store::completion(conn)?;
            Ok((
                completion.failed_inputs,
                completion.retryable_parses,
                store::has_retryable_parse(conn)?,
            ))
        })
        .unwrap()
        .value
}

/// Waits that end an interval while recovery may stay pending: nothing pending, lost or blocked.
fn quiet(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Waiting {
            pending: false,
            lost: false,
            blocked: false,
            ..
        }
    )
}

#[test]
fn revision15_indexed_unrelated_long_name_edit_commits_while_stat_health_stays_pending() {
    use crate::store::InputFailure;
    use crate::typescript::TypeScript;
    use std::os::windows::fs::OpenOptionsExt;

    let base = temp_fixture("indexed-long-name-edit");
    let (root, data) = (base.join("root"), base.join("data"));
    let (edited, removed) = ("unrelated-longname.ts", "unaliased-removed-longname.ts");
    let declaration = "node_modules/lib/index.d.ts";
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    );
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, edited, "export const stale = 1;\n");
    put(&root, removed, "export const removed = 1;\n");
    put(&root, declaration, "export {};\ndeclare module 'x' {}\n");
    let root_handle = Root::new(&root).unwrap();
    let ix = Indexer::new(
        root_handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        TypeScript::default(),
    );
    let (watch, startup) = Watch::start(
        ix,
        Duration::from_secs(60),
        |e| {
            matches!(
                e,
                WatchTrace::Written {
                    version: Some(_),
                    ..
                }
            )
        },
        idle,
    );
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
    let baseline = snapshot(&mut reader);
    let held = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.join(declaration))
        .unwrap();
    watch
        .send
        .send(Ok(event(modify_data(), &root_handle, &[declaration])))
        .unwrap();
    let mut seen = vec![];
    let (mut before, mut edit, mut held_o5) = (None, None, None);
    let outcome = (|| -> Result<(), String> {
        let failure = watch.interval(|e, p| p.absorbed == 1 && p.written && quiet(e), &mut |_| {});
        let failure =
            failure.map_err(|i| format!("observer inconclusive at the package failure: {i:?}"))?;
        seen.extend(failure);
        let health = reader.read(store::completion).unwrap().value;
        if health.failed_inputs.get("node_modules") != Some(&InputFailure::ScanIoError) {
            return Err(format!(
                "fixture: the package scan failure was not established: {health:?}"
            ));
        }
        before = Some(o5(&mut reader));
        std::fs::remove_file(root.join(removed)).unwrap();
        watch
            .send
            .send(Ok(event(remove_any(), &root_handle, &[removed])))
            .unwrap();
        let removal = watch.interval(
            |e, p| {
                p.absorbed == 1
                    && (matches!(e, WatchTrace::StatTransfer { .. })
                        || matches!(
                            e,
                            WatchTrace::LossMarked { .. }
                                | WatchTrace::AttemptStarted { recovery: true, .. }
                        )
                        || p.written && quiet(e))
            },
            &mut |_| {},
        );
        let removal = removal
            .map_err(|i| format!("observer inconclusive at the unrelated removal: {i:?}"))?;
        let last = removal.last().cloned();
        seen.extend(removal);
        if last != Some(WatchTrace::StatTransfer { busy: false }) {
            return Err(format!(
                "the unaliased long-name removal took no committed stat transfer; the interval reached {last:?}"
            ));
        }
        std::fs::write(root.join(edited), "export const fresh = 1;\n").unwrap();
        watch
            .send
            .send(Ok(event(modify_data(), &root_handle, &[edited])))
            .unwrap();
        let absorbed = Cell::new(false);
        let committed = watch.interval(
            |e, p| {
                absorbed.set(p.absorbed == 1);
                p.absorbed == 1
                    && matches!(
                        e,
                        WatchTrace::Written {
                            version: Some(_),
                            ..
                        }
                    )
            },
            &mut |_| {
                if absorbed.get() && edit.is_none() {
                    edit = Some(gates(&mut reader, &root_handle));
                    held_o5 = Some(o5(&mut reader));
                }
            },
        );
        let committed =
            committed.map_err(|i| format!("observer inconclusive at the edit: {i:?}"))?;
        seen.extend(committed);
        Ok(())
    })();
    let finished = watch.finish();
    drop(held);
    evidence(
        &base,
        &format!(
            "outcome: {outcome:?}\ntrace: {seen:?}\nbaseline: {baseline:?}\nbefore the edit: {before:?}\nat the edit: {edit:?}\nO-5 at the edit: {held_o5:?}\n"
        ),
    );
    if let Err(failure) = outcome {
        panic!("{failure}: {seen:?}");
    }
    finished.unwrap();
    let edit = edit.expect("observer inconclusive: the edit's commit was not held");
    let before = before.unwrap();
    let held_o5 = held_o5.expect("observer inconclusive: the edit's O-5 state was not read");
    let after = o5(&mut reader);
    // The stat gate is attributed only when full recovery is not also pending.
    let gate = if edit.snapshot.recovery.as_deref() == Some("true") {
        "stat and full-recovery markers"
    } else {
        "stat marker alone"
    };
    assert!(
        edit.snapshot.dump.contains("\"fresh\""),
        "the edit was not committed: {edit:?}"
    );
    assert_eq!(
        edit.snapshot.stat.as_deref(),
        Some("true"),
        "{gate}: {edit:?}"
    );
    assert_eq!(
        edit.snapshot.completion.failed_inputs, before.0,
        "{gate}: {edit:?}"
    );
    assert_eq!(
        held_o5, before,
        "O-5 state changed in the edit's commit; {gate}"
    );
    assert_eq!(after, before, "O-5 state after the edit; {gate}");
    assert_gated(&edit);
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}
