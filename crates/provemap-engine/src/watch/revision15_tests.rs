//! Revision-15 regressions that cut at acknowledged watch-trace points (S-W) instead of polled snapshots. Each
//! interval keeps every event from before its first scenario batch to a named terminal under one deadline; a trace that
//! misses its terminal is an inconclusive observer, never evidence about the watcher.

use super::trace::{self, Absorbed, Inconclusive, Tracer, Wake, WatchTrace};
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
pub(crate) const CANARY: &str = "quiet.toy";
pub(crate) const OLD_CANARY: &str = "def oldcanary\nuse oldcanary\n";
pub(crate) const NEW_CANARY: &str = "def newcanary\nuse newcanary\n";
pub(crate) const OLD_CANARY_SYMBOL: &str = "symbol\t\"quiet.toy\"\t\"toy_def\"\t\"oldcanary\"";
/// The bound of one declared observation interval.
const INTERVAL: Duration = Duration::from_secs(20);

/// An idle wait whose only wake is the periodic deadline: nothing else is scheduled (S-W2).
const IDLE: WatchTrace = WatchTrace::Waiting {
    pending: false,
    lost: false,
    recovering: false,
    blocked: false,
    wake: Wake::Periodic,
};

/// An idle wait, whatever it wakes for.
fn idle_wait(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Waiting {
            pending: false,
            lost: false,
            recovering: false,
            blocked: false,
            ..
        }
    )
}

pub(crate) fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A name-only event whose paths are spelled under the root handle's path, one component at a time.
pub(crate) fn event(kind: EventKind, root: &Root, rels: &[&str]) -> notify::Event {
    rels.iter().fold(notify::Event::new(kind), |event, rel| {
        event.add_path(
            rel.split('/')
                .fold(root.path().to_path_buf(), |path, name| path.join(name)),
        )
    })
}

pub(crate) fn modify_data() -> EventKind {
    EventKind::Modify(ModifyKind::Data(DataChange::Any))
}

pub(crate) fn remove_any() -> EventKind {
    EventKind::Remove(RemoveKind::Any)
}

pub(crate) fn meta(conn: &Connection, key: &str) -> store::Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten())
}

/// The dump of a fresh full build of `root` in its own data directory.
pub(crate) fn full_dump<E: Extractor>(root: &Path, data: &Path, extractor: E) -> String {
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
pub(crate) struct Snapshot {
    pub(crate) graph_version: u64,
    pub(crate) completion: store::Completion,
    pub(crate) recovery: Option<String>,
    pub(crate) stat: Option<String>,
    pub(crate) head: Option<String>,
    pub(crate) dump: String,
}

pub(crate) fn snapshot(reader: &mut Reader) -> Snapshot {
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
pub(crate) struct Progress {
    pub(crate) absorbed: usize,
    pub(crate) written: bool,
}

/// A watch loop on its own thread, with the trace and the stage-4 counters installed on that thread.
pub(crate) struct Watch {
    trace: mpsc::Receiver<WatchTrace>,
    held: fn(&WatchTrace) -> bool,
    release: mpsc::Sender<()>,
    pub(crate) send: EventSender,
    stop: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<store::Result<()>>,
    pub(crate) counters: Arc<trace::Counters>,
    /// Set by the `ready` callback the loop was given (test observation of `run_ready`).
    pub(crate) ready: Arc<AtomicBool>,
    /// `Absorbed` events read so far, by every collector of this watch, counted per provider registration (`None`:
    /// name-only), so one kind never stands in for another (review 83-B2).
    absorbed: std::sync::Mutex<Vec<(Option<crate::store::native::Registration>, usize)>>,
    /// Name-only batches sent through `send_name_only`.
    name_only_sent: std::sync::atomic::AtomicUsize,
}

pub(crate) fn never(_: &WatchTrace) -> bool {
    false
}

impl Watch {
    /// Starts the loop and reads its startup until `started` accepts an event.
    pub(crate) fn start<E: Extractor + Send + 'static>(
        ix: Indexer<E>,
        sweep_every: Duration,
        held: fn(&WatchTrace) -> bool,
        started: fn(&WatchTrace) -> bool,
    ) -> (Self, Result<Vec<WatchTrace>, Inconclusive>) {
        Self::start_with(ix, sweep_every, held, started, |_| {})
    }

    /// `start`, with `setup` run on the loop thread before the loop starts; it gets the loop's own sender.
    pub(crate) fn start_with<E: Extractor + Send + 'static>(
        ix: Indexer<E>,
        sweep_every: Duration,
        held: fn(&WatchTrace) -> bool,
        started: fn(&WatchTrace) -> bool,
        setup: impl FnOnce(&EventSender) + Send + 'static,
    ) -> (Self, Result<Vec<WatchTrace>, Inconclusive>) {
        let watch = Self::spawn(ix, sweep_every, held, setup);
        let startup = watch.until(Instant::now() + INTERVAL, started, &mut |_| {});
        (watch, startup)
    }

    /// Starts the loop without reading its startup, so a test can hold the startup's first events.
    pub(crate) fn spawn<E: Extractor + Send + 'static>(
        mut ix: Indexer<E>,
        sweep_every: Duration,
        held: fn(&WatchTrace) -> bool,
        setup: impl FnOnce(&EventSender) + Send + 'static,
    ) -> Self {
        let (send, events) = event_channel();
        let (traced, trace) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let counters = Arc::new(trace::Counters::default());
        let ready = Arc::new(AtomicBool::new(false));
        let worker = {
            let (stop, counters, sender, ready) =
                (stop.clone(), counters.clone(), send.clone(), ready.clone());
            std::thread::spawn(move || {
                trace::install(Tracer {
                    send: traced,
                    hold: Some((held, hold)),
                });
                trace::install_counters(counters);
                setup(&sender);
                drop(sender);
                let timing = Timing {
                    sweep_every,
                    ..Timing::default()
                };
                run_ready(&mut ix, events, &timing, &stop, move || {
                    ready.store(true, Ordering::SeqCst)
                })
            })
        };
        Watch {
            trace,
            held,
            release,
            send,
            stop,
            worker,
            counters,
            ready,
            absorbed: Default::default(),
            name_only_sent: Default::default(),
        }
    }

    /// Reads the trace up to the first event `end` accepts, before `deadline`. Each held event is passed to `at_hold`
    /// and then released.
    pub(crate) fn until(
        &self,
        deadline: Instant,
        end: impl Fn(&WatchTrace) -> bool,
        at_hold: &mut dyn FnMut(&WatchTrace),
    ) -> Result<Vec<WatchTrace>, Inconclusive> {
        let end = |event: &WatchTrace| {
            if let WatchTrace::Absorbed { native, .. } = event {
                let mut absorbed = self.absorbed.lock().unwrap();
                match absorbed.iter_mut().find(|(kind, _)| kind == native) {
                    Some((_, count)) => *count += 1,
                    None => absorbed.push((*native, 1)),
                }
            }
            end(event)
        };
        trace::collect(&self.trace, deadline, self.held, end, &mut |event| {
            at_hold(event);
            let _ = self.release.send(());
        })
    }

    /// Reads one interval, under one deadline, until `end` accepts an event given the interval's progress.
    pub(crate) fn interval(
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

    /// `Absorbed` events of one kind read so far (a provider's registration, or `None` for name-only batches); one is
    /// counted after its hold, so at a held event it counts those before it.
    pub(crate) fn absorbed_from(
        &self,
        native: Option<crate::store::native::Registration>,
    ) -> usize {
        let absorbed = self.absorbed.lock().unwrap();
        absorbed
            .iter()
            .find(|(kind, _)| *kind == native)
            .map_or(0, |(_, count)| *count)
    }

    /// Sends a name-only batch and counts it, so a witness can require its absorption.
    pub(crate) fn send_name_only(&self, event: notify::Event) {
        self.send.send(Ok(event)).unwrap();
        self.name_only_sent.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn name_only_sent(&self) -> usize {
        self.name_only_sent.load(Ordering::SeqCst)
    }

    /// Stops and joins the loop; a held event is released by dropping the release channel.
    pub(crate) fn finish(self) -> store::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.release);
        drop(self.trace);
        self.worker.join().unwrap()
    }
}

/// The interval ends at the first idle wait after `batches` batches and a write committed after the last of them.
pub(crate) fn settled(batches: usize) -> impl Fn(&WatchTrace, Progress) -> bool {
    move |event, p| p.absorbed == batches && p.written && idle_wait(event)
}

/// Startup ends at the loop's first idle wait.
pub(crate) fn idle(event: &WatchTrace) -> bool {
    idle_wait(event)
}

pub(crate) fn inconclusive(
    phase: &str,
    outcome: Result<Vec<WatchTrace>, Inconclusive>,
) -> Vec<WatchTrace> {
    outcome
        .unwrap_or_else(|inconclusive| panic!("observer inconclusive at {phase}: {inconclusive:?}"))
}

/// An event of the full-recovery route: a loss mark (attempted or committed), a committed queue overflow, a recovery
/// attempt, or a commit whose cut set `watch_recovery_pending`. A BUSY registration says nothing about fit.
pub(crate) fn full_route(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::LossMarked { .. }
            | WatchTrace::Registered {
                busy: false,
                fits: false
            }
            | WatchTrace::AttemptStarted { recovery: true, .. }
            | WatchTrace::Written {
                recovery: Some(true),
                ..
            }
    )
}

/// Events that show the full-recovery route.
pub(crate) fn recovery_route(trace: &[WatchTrace]) -> Vec<&WatchTrace> {
    trace.iter().filter(|event| full_route(event)).collect()
}

/// Whether the committed state holds a full-recovery marker.
pub(crate) fn full_marked(reader: &mut Reader) -> bool {
    reader
        .read(|conn| meta(conn, "watch_recovery_pending"))
        .unwrap()
        .value
        .as_deref()
        == Some("true")
}

/// Every post-COMMIT acknowledgement, held so the test reads exactly the committed state.
fn commits(event: &WatchTrace) -> bool {
    matches!(event, WatchTrace::Written { .. }) || stat_writes(event)
}

#[test]
fn revision15_full_route_separates_overflow_from_busy_registration() {
    let registered = |busy, fits| WatchTrace::Registered { busy, fits };
    let written = |version, recovery| WatchTrace::Written { version, recovery };
    assert!(full_route(&registered(false, false)));
    assert!(!full_route(&registered(true, false)));
    assert!(!full_route(&registered(false, true)));
    assert!(!full_route(&written(Some(1), Some(false))));
    assert!(!full_route(&written(Some(1), None)));
    assert!(full_route(&written(None, Some(true))));
    assert!(full_route(&WatchTrace::LossMarked { busy: true }));
    assert!(full_route(&WatchTrace::LossMarked { busy: false }));
    assert!(full_route(&WatchTrace::AttemptStarted {
        recovery: true,
        retry_head: false,
        force_hash: false,
        sweep: false,
        watch_paths: false,
    }));
    assert!(!full_route(&WatchTrace::AttemptStarted {
        recovery: false,
        retry_head: false,
        force_hash: false,
        sweep: false,
        watch_paths: true,
    }));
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
        stat_writes,
        idle,
    );
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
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
    let mut full_at = vec![];
    let interval = watch.interval(settled(3), &mut |e| {
        if full_marked(&mut reader) {
            full_at.push(e.clone());
        }
    });
    let finished = watch.finish();
    let cut = snapshot(&mut reader);
    // Equality with the restored tree: the withheld canary bytes are put back with the same stat.
    rewrite_same_stat(&root.join(CANARY), OLD_CANARY);
    let full = full_dump(&root, &base.join("full"), Toy);
    evidence(
        &base,
        &format!(
            "interval: {interval:?}\nfull marker at: {full_at:?}\ncut: {cut:?}\nfull:\n{full}\n"
        ),
    );
    let interval = inconclusive("the removal batches", interval);
    finished.unwrap();
    let route = recovery_route(&interval);
    assert!(
        route.is_empty(),
        "name-only removals took the full-recovery route {route:?}: {interval:?}"
    );
    assert!(
        full_at.is_empty(),
        "a committed full-recovery marker at {full_at:?}: {interval:?}"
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
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

/// Locks HEAD and reports it, then reads until the failed read is committed and the loop is idle. Returns the lock.
pub(crate) fn fail_head(watch: &Watch, root: &Root, reader: &mut Reader) -> std::fs::File {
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
    // Commits and waits are held: the first idle wait after the covering commit is read while the loop waits there.
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(60),
        |e| commits(e) || idle_wait(e),
        idle,
    );
    inconclusive("startup", startup);
    let mut reader = Reader::open(&data).unwrap();
    drop(fail_head(&watch, &root_handle, &mut reader));
    assert!(
        snapshot(&mut reader).dump.contains("\"removeda\""),
        "fixture: the removed file was not indexed"
    );
    let mut phases: Vec<&str> = vec![];
    let mut post_cover = None;
    put(&root, ".git/HEAD", "changed\n");
    std::fs::remove_file(root.join("a.toy")).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    // No ordinary sentinel edit, which may read HEAD: the interval ends at the removal's own covering commit.
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &["a.toy"])))
        .unwrap();
    let (covering, forbidden) = (Cell::new(false), Cell::new(false));
    let (mut covered, mut full_at, mut after_cover) = (None, vec![], vec![]);
    let interval = watch.interval(
        |e, p| {
            // Past the covering commit, the interval runs to the first idle wait, so a HEAD read right after the
            // stat work is still seen.
            p.absorbed == 1
                && (covering.get() && *e == IDLE
                    || forbidden.get()
                    || full_route(e)
                    || matches!(e, WatchTrace::HeadObserved { .. }))
        },
        &mut |e| {
            let held = snapshot(&mut reader);
            if held.recovery.as_deref() == Some("true") {
                full_at.push(e.clone());
                forbidden.set(true);
            }
            let clear = !held.dump.contains("\"removeda\"") && held.stat.is_none();
            // The held idle wait after the covering commit: the five invariants in this one snapshot (review 57 B4).
            if covering.get() && *e == IDLE && post_cover.is_none() {
                phases.push("phase: post-cover wait reached");
                crate::test_fixtures::phase("revision15_unrelated_short_shaped_old_path_never_marks_recovery_or_observes_head", "phase: post-cover wait reached");
                post_cover = Some(snapshot(&mut reader));
            }
            // Every commit after the covering one must keep the removal, the stat clear, HEAD, its debt and the canary.
            if covering.get() {
                let kept = clear
                    && held.head.as_deref() == Some("original")
                    && held.completion.rehash_owed == Some(store::RehashOwed::Unavailable)
                    && held.dump.contains(OLD_CANARY_SYMBOL);
                if !kept {
                    after_cover.push((e.clone(), held));
                    forbidden.set(true);
                }
            } else if clear {
                phases.push("phase: covering commit reached");
                crate::test_fixtures::phase("revision15_unrelated_short_shaped_old_path_never_marks_recovery_or_observes_head", "phase: covering commit reached");
                covered = Some(held);
                covering.set(true);
            }
        },
    );
    let finished = watch.finish();
    evidence(
        &base,
        &format!(
            "{}\ninterval: {interval:?}\nfull marker at: {full_at:?}\ncovered: {covered:?}\nheld post-cover wait: {post_cover:?}\nlost after cover: {after_cover:?}\n",
            phases.join("\n")
        ),
    );
    // Forbidden evidence in the prefix is a behavioural mismatch even when the covering commit never came.
    let (trace, missing) = match interval {
        Ok(trace) => (trace, None),
        Err(Inconclusive { reason, seen }) => (seen, Some(reason)),
    };
    let route = recovery_route(&trace);
    assert!(
        route.is_empty(),
        "an unrelated old path took the full-recovery route {route:?}: {trace:?}"
    );
    assert!(
        full_at.is_empty(),
        "a committed full-recovery marker at {full_at:?}: {trace:?}"
    );
    let reads: Vec<_> = trace
        .iter()
        .filter(|event| matches!(event, WatchTrace::HeadObserved { .. }))
        .collect();
    assert!(
        reads.is_empty(),
        "an unrelated old path read HEAD before the periodic deadline {reads:?}: {trace:?}"
    );
    assert!(
        after_cover.is_empty(),
        "a commit after the covering one lost the removal, the stat clear, HEAD, its debt or the canary {after_cover:?}: {trace:?}"
    );
    if let Some(reason) = missing {
        panic!("observer inconclusive at the unrelated removal: {reason}: {trace:?}");
    }
    finished.unwrap();
    let covered =
        covered.expect("observer inconclusive: the removal's covering commit was not observed");
    assert_eq!(covered.head.as_deref(), Some("original"), "{covered:?}");
    assert_eq!(
        covered.completion.rehash_owed,
        Some(store::RehashOwed::Unavailable),
        "the failed-HEAD debt was not kept: {covered:?}"
    );
    assert!(
        covered.dump.contains(OLD_CANARY_SYMBOL),
        "an unrelated old path forced full recovery:\n{}",
        covered.dump
    );
    let held = post_cover
        .expect("observer inconclusive: the idle wait after the covering commit was not held");
    assert!(
        !held.dump.contains("\"removeda\""),
        "the removal was not kept: {held:?}"
    );
    assert_eq!(held.stat, None, "the stat marker row is present: {held:?}");
    assert_eq!(held.head.as_deref(), Some("original"), "{held:?}");
    assert_eq!(
        held.completion.rehash_owed,
        Some(store::RehashOwed::Unavailable),
        "the failed-HEAD debt was not kept: {held:?}"
    );
    assert!(held.dump.contains(OLD_CANARY_SYMBOL), "{held:?}");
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
pub(crate) fn stat_writes(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::StatTransfer { busy: false } | WatchTrace::StatCleared { .. }
    )
}

/// Events after which the stat route can no longer be the one taken: full recovery, a published version, or idle.
fn off_stat_route(event: &WatchTrace) -> bool {
    full_route(event)
        || matches!(
            event,
            WatchTrace::Written {
                version: Some(_),
                ..
            }
        )
        || idle_wait(event)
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
            "the next wait",
            |e| matches!(e, WatchTrace::Waiting { .. }),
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
    assert_ne!(
        transferred.snapshot.recovery.as_deref(),
        Some("true"),
        "the stat transfer committed a full-recovery marker: {transferred:?}"
    );
    let cleared = cleared.unwrap();
    assert_eq!(cleared.stat, None, "{cleared:?}");
    assert_ne!(
        cleared.recovery.as_deref(),
        Some("true"),
        "the covering commit holds a full-recovery marker: {cleared:?}"
    );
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
    assert_ne!(
        transferred.recovery.as_deref(),
        Some("true"),
        "the stat transfer committed a full-recovery marker: {transferred:?}"
    );
    let cleared = cleared.unwrap();
    assert_eq!(cleared.stat, None, "{cleared:?}");
    assert_ne!(
        cleared.recovery.as_deref(),
        Some("true"),
        "the covering commit holds a full-recovery marker: {cleared:?}"
    );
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
            stat_writes(e)
                || matches!(
                    e,
                    WatchTrace::Waiting { .. }
                        | WatchTrace::Written {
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
    let (mut full_at, mut unedited) = (vec![], None);
    let fresh = Cell::new(false);
    let mut phases: Vec<&str> = vec![];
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
        phases.push("phase: package failure reached");
        crate::test_fixtures::phase(
            "revision15_indexed_unrelated_long_name_edit_commits_while_stat_health_stays_pending",
            "phase: package failure reached",
        );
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
                        || full_route(e)
                        || p.written && quiet(e))
            },
            &mut |e| {
                if full_marked(&mut reader) {
                    full_at.push(e.clone());
                }
            },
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
        phases.push("phase: removal transfer reached");
        crate::test_fixtures::phase(
            "revision15_indexed_unrelated_long_name_edit_commits_while_stat_health_stays_pending",
            "phase: removal transfer reached",
        );
        // Phase boundary: the loop's next wait after the transfer is held, and the edit is written and sent while it is
        // held. The worker is then about to receive with no attempt in flight, so it absorbs the edit before any
        // attempt can read the edit's bytes; a stat pass that runs afterwards and publishes the edit is its commit.
        let mut boundary = None;
        let mut boundary_wake = None;
        let settled = watch.interval(|e, _| matches!(e, WatchTrace::Waiting { .. }), &mut |e| {
            if let WatchTrace::Waiting { wake, .. } = e
                && boundary_wake.is_none()
            {
                boundary_wake = Some(*wake);
            }
            if full_marked(&mut reader) {
                full_at.push(e.clone());
            }
            if matches!(e, WatchTrace::Waiting { .. }) && boundary.is_none() {
                let held = snapshot(&mut reader);
                if held.stat.as_deref() == Some("true")
                    && held.completion.failed_inputs.get("node_modules")
                        == Some(&InputFailure::ScanIoError)
                {
                    std::fs::write(root.join(edited), "export const fresh = 1;\n").unwrap();
                    watch
                        .send
                        .send(Ok(event(modify_data(), &root_handle, &[edited])))
                        .unwrap();
                }
                boundary = Some(held);
            }
        });
        let settled =
            settled.map_err(|i| format!("observer inconclusive at the boundary wait: {i:?}"))?;
        seen.extend(settled);
        let boundary = boundary
            .ok_or_else(|| "observer inconclusive: the boundary wait was not held".to_string())?;
        // Nothing but the periodic deadline may be scheduled at the boundary (S-W2).
        if boundary_wake != Some(Wake::Periodic) {
            return Err(format!(
                "the boundary wait woke for {boundary_wake:?}, not the periodic deadline"
            ));
        }
        if boundary.stat.as_deref() != Some("true")
            || boundary.completion.failed_inputs.get("node_modules")
                != Some(&InputFailure::ScanIoError)
        {
            return Err(format!(
                "stat health or the package failure did not stay pending at the boundary wait: {boundary:?}"
            ));
        }
        phases.push("phase: boundary reached");
        crate::test_fixtures::phase(
            "revision15_indexed_unrelated_long_name_edit_commits_while_stat_health_stays_pending",
            "phase: boundary reached",
        );
        let absorbed = Cell::new(false);
        let committed = watch.interval(
            |e, p| {
                absorbed.set(p.absorbed == 1);
                let versioned = matches!(
                    e,
                    WatchTrace::Written {
                        version: Some(_),
                        ..
                    }
                );
                p.absorbed == 1 && (fresh.get() && versioned || p.written && quiet(e))
            },
            &mut |e| {
                if full_marked(&mut reader) {
                    full_at.push(e.clone());
                }
                let versioned = matches!(
                    e,
                    WatchTrace::Written {
                        version: Some(_),
                        ..
                    }
                );
                if absorbed.get() && versioned && edit.is_none() {
                    let held = gates(&mut reader, &root_handle);
                    let held_state = o5(&mut reader);
                    // Only a commit holding the edit is the edit's commit; an earlier publication is evidence.
                    if held.snapshot.dump.contains("\"fresh\"") {
                        edit = Some(held);
                        held_o5 = Some(held_state);
                        fresh.set(true);
                    } else {
                        unedited = Some((held, held_state));
                    }
                }
            },
        );
        let committed =
            committed.map_err(|i| format!("observer inconclusive at the edit: {i:?}"))?;
        seen.extend(committed);
        if fresh.get() {
            phases.push("phase: edit commit reached");
            crate::test_fixtures::phase(
                "revision15_indexed_unrelated_long_name_edit_commits_while_stat_health_stays_pending",
                "phase: edit commit reached",
            );
        }
        Ok(())
    })();
    let finished = watch.finish();
    drop(held);
    evidence(
        &base,
        &format!(
            "{}\noutcome: {outcome:?}\ntrace: {seen:?}\nbaseline: {baseline:?}\nbefore the edit: {before:?}\nat the edit: {edit:?}\nO-5 at the edit: {held_o5:?}\nlast versioned commit without the edit: {unedited:?}\nfull marker at: {full_at:?}\n",
            phases.join("\n")
        ),
    );
    if let Err(failure) = outcome {
        panic!("{failure}: {seen:?}");
    }
    finished.unwrap();
    assert!(
        full_at.is_empty(),
        "a committed full-recovery marker at {full_at:?}: {seen:?}"
    );
    let (edit, held_o5) = match (edit, held_o5) {
        (Some(edit), Some(held_o5)) => (edit, held_o5),
        // The interval ended at a quiet wait: the trace is complete and the edit never committed.
        _ => {
            panic!("the edit was not committed before the loop went quiet: {unedited:?}: {seen:?}")
        }
    };
    let before = before.unwrap();
    let after = o5(&mut reader);
    assert_ne!(
        edit.snapshot.recovery.as_deref(),
        Some("true"),
        "the edit's commit holds a full-recovery marker: {edit:?}"
    );
    let gate = "stat marker alone";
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

/// A Toy indexer over `root`, swept once, with the stat-health marker set.
fn stat_marked_indexer(root: &Root, data: &Path) -> Indexer<Toy> {
    let mut ix = toy_indexer(root, data);
    ix.sweep().unwrap();
    let mut tx = ix.writer().begin().unwrap();
    tx.set_stat_pending(true).unwrap();
    tx.finish().unwrap();
    ix
}

fn markers(data: &Path) -> (Option<String>, Option<String>) {
    let mut reader = Reader::open(data).unwrap();
    reader
        .read(|conn| {
            Ok((
                meta(conn, "watch_recovery_pending")?,
                meta(conn, "watch_stat_pending")?,
            ))
        })
        .unwrap()
        .value
}

/// R5 F1: a loss present at a stat reconciliation's final sample keeps full recovery, and the stat walk clears nothing.
#[test]
fn revision15_loss_present_at_the_final_sample_keeps_full_recovery() {
    let base = temp_fixture("loss-at-final-sample");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def a\n");
    let root_handle = Root::new(&root).unwrap();
    let mut ix = stat_marked_indexer(&root_handle, &data);
    let report = ix.run_attempt(
        &[],
        crate::index::AttemptOptions {
            sweep: true,
            stat_reconcile: true,
            watch_cut: Some(&mut || true),
            ..crate::index::AttemptOptions::default()
        },
        &mut || true,
    );
    drop(ix);
    let (recovery, stat) = markers(&data);
    let text = format!("{report:?}\nrecovery {recovery:?} stat {stat:?}");
    evidence(&base, &text);
    assert!(report.is_ok_and(|r| r.discovery_pending), "{text}");
    assert_eq!(recovery.as_deref(), Some("true"), "{text}");
    assert_eq!(stat.as_deref(), Some("true"), "{text}");
    std::fs::remove_dir_all(&base).unwrap();
}

/// R5 F1: a loss raised after the final sample is the next pass's work: this stat reconciliation, complete at its
/// sample, clears the stat marker and sets no full recovery.
#[test]
fn revision15_loss_after_the_final_sample_is_next_pass_work() {
    let base = temp_fixture("loss-after-final-sample");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def a\n");
    let root_handle = Root::new(&root).unwrap();
    let mut ix = stat_marked_indexer(&root_handle, &data);
    let raised = Arc::new(AtomicBool::new(false));
    let flag = raised.clone();
    crate::index::AFTER_WATCH_CUT.set(Some(Box::new(move || flag.store(true, Ordering::Relaxed))));
    let mut samples = 0;
    let report = ix.run_attempt(
        &[],
        crate::index::AttemptOptions {
            sweep: true,
            stat_reconcile: true,
            watch_cut: Some(&mut || {
                samples += 1;
                false
            }),
            ..crate::index::AttemptOptions::default()
        },
        &mut || true,
    );
    let _ = crate::index::AFTER_WATCH_CUT.take();
    drop(ix);
    let (recovery, stat) = markers(&data);
    let text = format!(
        "{report:?}\nsamples {samples} raised after {}\nrecovery {recovery:?} stat {stat:?}",
        raised.load(Ordering::Relaxed)
    );
    evidence(&base, &text);
    assert!(report.is_ok(), "{text}");
    assert_eq!(samples, 1, "{text}");
    assert!(raised.load(Ordering::Relaxed), "{text}");
    assert_eq!(recovery, None, "{text}");
    assert_eq!(stat, None, "{text}");
    std::fs::remove_dir_all(&base).unwrap();
}

pub(crate) fn head_observations(watch: &Watch) -> usize {
    watch
        .counters
        .control
        .lock()
        .unwrap()
        .iter()
        .filter(|k| **k == "HEAD")
        .count()
}

/// R6 (S-H): an ambiguous control record (an old path under an alias of `.git`) is full recovery with a deferred
/// control check: no typed HEAD observation before the failed-HEAD deadline, and the attempt does not retry HEAD.
#[test]
fn revision15_deferred_control_makes_no_head_observation() {
    let base = temp_fixture("deferred-control-head");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, "a.toy", "def a\n");
    let root_handle = Root::new(&root).unwrap();
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(60),
        never,
        idle,
    );
    inconclusive("startup", startup);
    // The alias is set before HEAD is locked: SetFileShortNameW on .git is denied while a child is held open.
    set_short_name(&root.join(".git"), "GITALS");
    let mut reader = Reader::open(&data).unwrap();
    let lock = fail_head(&watch, &root_handle, &mut reader);
    let before = head_observations(&watch);
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &["GITALS/HEAD"])))
        .unwrap();
    let seen = watch.interval(
        |e, p| {
            p.absorbed == 1
                && matches!(
                    e,
                    WatchTrace::Written { .. } | WatchTrace::AttemptFailed { .. }
                )
        },
        &mut |_| {},
    );
    let after = head_observations(&watch);
    drop(reader);
    drop(lock);
    let stopped = watch.finish();
    let text = format!("{seen:?}\nHEAD observations {before} -> {after}\nloop {stopped:?}");
    evidence(&base, &text);
    let seen = seen.unwrap_or_else(|i| panic!("observer inconclusive: {i:?}\n{text}"));
    stopped.unwrap();
    assert!(!recovery_route(&seen).is_empty(), "{text}");
    assert!(
        seen.iter().all(|e| !matches!(
            e,
            WatchTrace::AttemptStarted {
                retry_head: true,
                ..
            }
        )),
        "{text}"
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, WatchTrace::HeadObserved { .. })),
        "{text}"
    );
    assert_eq!(after, before, "{text}");
    std::fs::remove_dir_all(&base).unwrap();
}

fn absorbed_or_transfer(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Absorbed { .. } | WatchTrace::StatTransfer { busy: false }
    )
}

/// R10, review 57 N2: the stat-health transfer write goes through the indexer's checkpoint tail.
#[test]
fn revision15_transfer_write_enters_the_checkpoint_protocol() {
    let base = temp_fixture("transfer-checkpoint");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def a\n");
    let root_handle = Root::new(&root).unwrap();
    let (watch, startup) = Watch::start(
        toy_indexer(&root_handle, &data),
        Duration::from_secs(60),
        absorbed_or_transfer,
        idle,
    );
    inconclusive("startup", startup);
    watch
        .send
        .send(Ok(event(remove_any(), &root_handle, &["GONE~1.TOY"])))
        .unwrap();
    let (mut at_absorbed, mut at_transfer) = (None, None);
    let counters = watch.counters.clone();
    let seen = watch.interval(
        |e, p| {
            matches!(e, WatchTrace::StatTransfer { busy: false }) || (p.absorbed == 1 && idle(e))
        },
        &mut |e| {
            let calls = counters.checkpoints.load(Ordering::Relaxed);
            if matches!(e, WatchTrace::Absorbed { .. }) {
                at_absorbed = Some(calls);
            } else {
                at_transfer = Some(calls);
            }
        },
    );
    let stopped = watch.finish();
    let text =
        format!("{seen:?}\ncheckpoint calls {at_absorbed:?} -> {at_transfer:?}\nloop {stopped:?}");
    evidence(&base, &text);
    stopped.unwrap();
    assert!(at_transfer.is_some(), "no committed transfer: {text}");
    assert_eq!(at_transfer, at_absorbed.map(|c| c + 1), "{text}");
    std::fs::remove_dir_all(&base).unwrap();
}

fn absorbed_registered_or_transfer(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Absorbed { .. }
            | WatchTrace::Registered {
                busy: false,
                fits: true
            }
            | WatchTrace::StatTransfer { busy: false }
    )
}

/// R10, review 57 N2: a native WATCH registration from an S-T batch and its stat transfer go through the indexer's
/// checkpoint tail, through the consumer.
#[test]
fn revision15_registration_and_transfer_writes_enter_the_checkpoint_protocol() {
    use super::identity_tests::{endpoint, session};
    use crate::store::native::Role;
    const A: &str = "alpha-longname.toy";
    let mut report = String::new();
    let mut failures = vec![];
    for case in ["content", "old"] {
        let mut s = session(
            &format!("registration-checkpoint-{case}"),
            &[(A, "def alphaone\n")],
            absorbed_registered_or_transfer,
        );
        let counters = s.watch.counters.clone();
        if case == "content" {
            let a = endpoint(&s.path(A), Role::Content);
            rewrite_same_stat(&s.path(A), "def alphatwo\n");
            s.send(modify_data(), &[(A, a)]);
        } else {
            let a = endpoint(&s.path(A), Role::Old);
            std::fs::remove_file(s.path(A)).unwrap();
            s.send(remove_any(), &[(A, a)]);
        }
        let mut calls = vec![];
        // The native half: the written registration holds A's native debt row; the written transfer of an old endpoint
        // holds A's named WATCH row and no native debt row for A (review 66 F5a).
        let mut native = None;
        let mut watch = None;
        let reader = &mut s.reader;
        let seen = s
            .watch
            .interval(|e, p| p.absorbed == 1 && idle(e), &mut |e| {
                calls.push((e.clone(), counters.checkpoints.load(Ordering::Relaxed)));
                if native.is_none()
                    && (matches!(e, WatchTrace::Registered { .. }) && case == "content"
                        || matches!(e, WatchTrace::StatTransfer { .. }) && case == "old")
                {
                    native = Some(super::identity_tests::debt(reader));
                    watch = Some(super::identity_tests::watch_rows(reader, A));
                }
            });
        report += &format!(
            "{case}: {calls:?}\nnative debt at the write: {native:?}\nwatch rows {watch:?}\n{seen:?}\n"
        );
        let base = s.close(&report);
        let absorbed = calls
            .iter()
            .find(|(e, _)| matches!(e, WatchTrace::Absorbed { .. }))
            .map(|c| c.1);
        let written = calls
            .iter()
            .find(|(e, _)| {
                matches!(e, WatchTrace::Registered { .. }) && case == "content"
                    || matches!(e, WatchTrace::StatTransfer { .. }) && case == "old"
            })
            .map(|c| c.1);
        let identity = crate::index::path_identity(A);
        let has_debt = native
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|(id, _, _)| *id == identity));
        let native_written = if case == "content" {
            has_debt
        } else {
            native.is_some() && !has_debt && watch == Some(1)
        };
        if absorbed.is_none() || written != absorbed.map(|c| c + 1) || !native_written {
            failures.push(case);
        } else {
            std::fs::remove_dir_all(base).unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}
