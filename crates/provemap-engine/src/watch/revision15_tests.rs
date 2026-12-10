//! Revision-15 regressions that cut at acknowledged watch-trace points (S-W) instead of polled snapshots. Each
//! interval keeps every event from before its first scenario batch to a named terminal under one deadline; a trace that
//! misses its terminal is an inconclusive observer, never evidence about the watcher.

use super::trace::{self, Inconclusive, Tracer, WatchTrace};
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
