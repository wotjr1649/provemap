//! Revision 15's test-only watch trace (S-W): what the watch loop consumed, attempted, read as `HEAD` and committed,
//! in order, so a test cuts at an acknowledged point instead of a timeout. A tracer is installed on the thread that
//! runs the loop; without one nothing is recorded or allocated.

use crate::confine::ReadError;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What absorbing one batch did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Absorbed {
    /// The batch was refused and the pending work discarded: the loop marks a watch loss.
    Lost,
    /// At least one signal was added to the pending work.
    Signals,
    /// Every path was dropped.
    Dropped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeadRead {
    /// The attempt's first read (`start_head`).
    Start,
    /// The hash-every attempt's second read.
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HeadOutcome {
    Present(String),
    Missing,
    Refused(String),
    Io,
}

/// What ends a wait (S-W2): the earliest logical work deadline the loop selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// The back-off of a BUSY marker or registration write.
    Retry,
    /// The debounce of pending work.
    Debounce,
    /// The periodic sweep.
    Periodic,
}

/// Test-only counters of the loop thread (S-R, S-H, S-M2, S-W2), installed like a tracer; without them nothing is
/// counted.
#[derive(Debug, Default)]
#[allow(dead_code)] // Read by the stage-4 tests.
pub(crate) struct Counters {
    /// Watch-marker writes (`watch_recovery_pending`, `watch_stat_pending`) that committed (S-M2).
    pub committed_markers: AtomicUsize,
    /// Watch-marker writes rolled back with their transaction (BUSY, a failed step, a pre-COMMIT error).
    pub rolled_back_markers: AtomicUsize,
    /// Typed control observations, by kind: `HEAD`, `exclude`, `gitignore` or `marker` (S-H).
    pub control: Mutex<Vec<&'static str>>,
    /// Calls of the writer's checkpoint tail (S-O, for commits made inside the loop).
    pub checkpoints: AtomicUsize,
    /// Each consumer-budget probe reservation: the path bytes charged and the number of S-R reads before it.
    pub reserved: Mutex<Vec<(usize, usize)>>,
    /// Entries into the loop's `events.receive` (S-W2).
    pub receive_entered: AtomicUsize,
    /// Each confined byte read: canonical root-relative path, the provenance label of the batch being consumed, and
    /// whether it was a verified read (`Root::read_verified`) rather than a plain one (S-R).
    pub reads: Mutex<Vec<(String, &'static str, bool)>>,
}

std::thread_local! {
    static COUNTERS: RefCell<Option<Arc<Counters>>> = const { RefCell::new(None) };
    static MARKERS: Cell<usize> = const { Cell::new(0) };
    static PROVENANCE: Cell<&'static str> = const { Cell::new("name-only") };
}

#[allow(dead_code)] // Installed by the stage-4 tests.
pub(crate) fn install_counters(counters: Arc<Counters>) {
    COUNTERS.set(Some(counters));
}

fn count(f: impl FnOnce(&Counters)) {
    COUNTERS.with_borrow(|counters| {
        if let Some(counters) = counters {
            f(counters);
        }
    });
}

/// A watch-marker write inside the current write transaction.
pub(crate) fn marker_written() {
    MARKERS.set(MARKERS.get() + 1);
}

/// The current write transaction committed or rolled back its marker writes.
pub(crate) fn markers_settled(committed: bool) {
    let n = MARKERS.replace(0);
    if n == 0 {
        return;
    }
    count(|c| {
        let counter = if committed {
            &c.committed_markers
        } else {
            &c.rolled_back_markers
        };
        counter.fetch_add(n, Ordering::Relaxed);
    });
}

pub(crate) fn control_observed(kind: &'static str) {
    count(|c| c.control.lock().unwrap().push(kind));
}

pub(crate) fn reserved(bytes: usize) {
    count(|c| {
        let reads = c.reads.lock().unwrap().len();
        c.reserved.lock().unwrap().push((bytes, reads));
    });
}

pub(crate) fn checkpoint_called() {
    count(|c| {
        c.checkpoints.fetch_add(1, Ordering::Relaxed);
    });
}

pub(crate) fn receive_entered() {
    count(|c| {
        c.receive_entered.fetch_add(1, Ordering::Relaxed);
    });
}

pub(crate) fn byte_read(rel: &str, verified: bool) {
    count(|c| {
        c.reads
            .lock()
            .unwrap()
            .push((rel.to_string(), PROVENANCE.get(), verified))
    });
}

/// The registration a test declares as its session's admitted native registration (S-T); shared so the test can set
/// it after startup.
pub(crate) type Attested = Arc<Mutex<Option<crate::store::native::Registration>>>;

std::thread_local! {
    static ATTESTED: RefCell<Option<Attested>> = const { RefCell::new(None) };
}

/// Installs, on the loop thread, the test's declaration of the simulated provider's registration (S-T); ignored until
/// the stage-4 native consumer.
#[allow(dead_code)] // Installed by the stage-4 tests.
pub(crate) fn attest(attested: Attested) {
    ATTESTED.set(Some(attested));
}

#[allow(dead_code)] // Read by the stage-4 consumer.
pub(crate) fn attested() -> Option<crate::store::native::Registration> {
    ATTESTED.with_borrow(|a| a.as_ref().and_then(|a| *a.lock().unwrap()))
}

/// The provenance label of the batch the loop is consuming: `native`, `simulated` or `name-only`.
pub(crate) fn set_provenance(label: &'static str) {
    PROVENANCE.set(label);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WatchTrace {
    Absorbed {
        paths: Vec<PathBuf>,
        /// The provider registration of a native batch; `None` for a name-only batch (review 83-B2).
        native: Option<crate::store::native::Registration>,
        outcome: Absorbed,
    },
    /// `mark_watch_loss` returned: committed, or found the database busy and committed nothing.
    LossMarked {
        busy: bool,
    },
    Registered {
        busy: bool,
        fits: bool,
    },
    AttemptStarted {
        recovery: bool,
        retry_head: bool,
        force_hash: bool,
        sweep: bool,
        watch_paths: bool,
    },
    /// The attempt returned an error, possibly after its `Written` (a checkpoint failure).
    AttemptFailed {
        busy: bool,
    },
    /// An attempt's transaction committed: the graph version it published, if any, and whether its cut set
    /// (`Some(true)`) or cleared (`Some(false)`) `watch_recovery_pending`.
    Written {
        version: Option<u64>,
        recovery: Option<bool>,
    },
    /// One actual read of `.git/HEAD`.
    HeadObserved {
        at: HeadRead,
        outcome: HeadOutcome,
    },
    /// The loop replaced a failed native producer with the name-only one (`ok`), or the replacement failed.
    HandedOff {
        ok: bool,
    },
    /// The loop is about to wait for a batch.
    Waiting {
        pending: bool,
        lost: bool,
        recovering: bool,
        blocked: bool,
        /// The logical work deadline the wait ends at (S-W2); the stop-poll cap is not reported.
        wake: Wake,
    },
    /// Emitted by the stat-health transfer after each try (`busy`: it committed nothing).
    StatTransfer {
        busy: bool,
    },
    /// Emitted after the covering commit that cleared `watch_stat_pending`.
    StatCleared {
        version: Option<u64>,
    },
    /// An attempt that would not otherwise sweep became one because a queued path changes what discovery admits
    /// (`rules_sweep`): emitted after that decision and before the walk can cover any queued work.
    SweepPromoted,
    /// A1: an observation of `identity` starts.
    AbsenceObserving {
        identity: String,
    },
    /// A1: an observation's result, before the attempt's COMMIT; not evidence of committed coverage.
    AbsenceObserved {
        identity: String,
        absent: bool,
    },
    /// A1: after the attempt's COMMIT succeeded and before its `Written`, every identity whose coverage in that COMMIT
    /// has the kind verified absence.
    AbsenceCovered {
        identities: Vec<String>,
    },
}

/// Which events block the loop, and the channel the test releases them through.
pub(crate) type Hold = (fn(&WatchTrace) -> bool, Receiver<()>);

pub(crate) struct Tracer {
    pub send: Sender<WatchTrace>,
    /// Events that block the loop until the test sends a release or drops its sender.
    pub hold: Option<Hold>,
}

std::thread_local! {
    static TRACER: RefCell<Option<Tracer>> = const { RefCell::new(None) };
}

pub(crate) fn install(tracer: Tracer) {
    TRACER.set(Some(tracer));
}

/// Whether this thread emits a trace (the loop's thread), as opposed to a test thread collecting it.
#[cfg(test)]
pub(crate) fn installed() -> bool {
    TRACER.with_borrow(|tracer| tracer.is_some())
}

pub(crate) fn emit(event: impl FnOnce() -> WatchTrace) {
    TRACER.with_borrow(|tracer| {
        let Some(tracer) = tracer else { return };
        let event = event();
        let held = tracer.hold.as_ref().filter(|(at, _)| at(&event));
        // A test that stopped reading loses its record; the loop must not change behaviour because of it.
        let _ = tracer.send.send(event);
        if let Some((_, release)) = held {
            let _ = release.recv();
        }
    });
}

pub(crate) fn absorbed(
    paths: &[Box<Path>],
    native: Option<crate::store::native::Registration>,
    outcome: Absorbed,
) {
    emit(|| WatchTrace::Absorbed {
        paths: paths.iter().map(|path| path.to_path_buf()).collect(),
        native,
        outcome,
    });
}

pub(crate) fn head(at: HeadRead, read: &Result<Option<String>, ReadError>) {
    emit(|| WatchTrace::HeadObserved {
        at,
        outcome: match read {
            Ok(Some(head)) => HeadOutcome::Present(head.clone()),
            Ok(None) => HeadOutcome::Missing,
            Err(ReadError::Refused(reason)) => HeadOutcome::Refused(reason.as_str().into()),
            Err(ReadError::Io(_)) => HeadOutcome::Io,
        },
    });
}

/// The observer did not reach its terminal event: never evidence about the watcher.
#[derive(Debug)]
pub(crate) struct Inconclusive {
    pub reason: String,
    /// Everything read before it gave up, in order.
    pub seen: Vec<WatchTrace>,
}

/// Reads `trace` up to and including the first event `end` accepts, all within one `deadline` for the whole
/// operation: an arriving event never extends it. Each event `held` accepts is passed to `at_hold`, which must release
/// it.
pub(crate) fn collect(
    trace: &Receiver<WatchTrace>,
    deadline: Instant,
    held: fn(&WatchTrace) -> bool,
    end: impl Fn(&WatchTrace) -> bool,
    at_hold: &mut dyn FnMut(&WatchTrace),
) -> Result<Vec<WatchTrace>, Inconclusive> {
    let mut seen = vec![];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let received = if left.is_zero() {
            Err(RecvTimeoutError::Timeout)
        } else {
            trace.recv_timeout(left)
        };
        let event = match received {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => {
                let reason = "the deadline passed before the terminal event".into();
                return Err(Inconclusive { reason, seen });
            }
            Err(RecvTimeoutError::Disconnected) => {
                let reason = "the trace stopped: its sender disconnected".into();
                return Err(Inconclusive { reason, seen });
            }
        };
        if held(&event) {
            at_hold(&event);
        }
        let done = end(&event);
        seen.push(event);
        if done {
            return Ok(seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confine::Root;
    use crate::index::Indexer;
    use crate::store::{self, Reader, Writer};
    use crate::toy::Toy;
    use crate::watch::{Timing, event_channel, run_ready};
    use notify::event::{DataChange, ModifyKind};
    use notify::{Event, EventKind};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const IDLE: WatchTrace = WatchTrace::Waiting {
        pending: false,
        lost: false,
        recovering: false,
        blocked: false,
        wake: Wake::Periodic,
    };

    /// An idle wait, whatever it wakes for.
    fn idle(event: &WatchTrace) -> bool {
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

    fn held(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::Written {
                version: Some(_),
                ..
            }
        )
    }

    /// One operation of the self-check, bounded as a whole by 20 s.
    fn collect(
        trace: &mpsc::Receiver<WatchTrace>,
        end: impl Fn(&WatchTrace) -> bool,
        at_hold: &mut dyn FnMut(&WatchTrace),
    ) -> Vec<WatchTrace> {
        let deadline = Instant::now() + Duration::from_secs(20);
        super::collect(trace, deadline, held, end, at_hold)
            .unwrap_or_else(|inconclusive| panic!("observer inconclusive: {inconclusive:?}"))
    }

    fn reads(seen: &[WatchTrace]) -> Vec<&WatchTrace> {
        seen.iter()
            .filter(|event| matches!(event, WatchTrace::HeadObserved { .. }))
            .collect()
    }

    #[test]
    fn revision15_watch_trace_acknowledges_an_ordinary_edit() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "provemap-r15-watch-trace-{}-{nanos}",
            std::process::id()
        ));
        let (root, data) = (base.join("root"), base.join("data"));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        // Every relative component is non-alias-capable: a name-only edit of it takes the ordinary named route.
        std::fs::write(root.join("ordinary-longname-edit.toy"), "def old\n").unwrap();
        std::fs::write(root.join("user.toy"), "use old\n").unwrap();
        let root = Root::new(&root).unwrap();
        let (send, events) = event_channel();
        let (traced, trace) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (root, data, stop) = (root.clone(), data.clone(), stop.clone());
            std::thread::spawn(move || {
                install(Tracer {
                    send: traced,
                    hold: Some((held, hold)),
                });
                let mut ix = Indexer::new(root, Writer::open(&data).unwrap().unwrap(), Toy);
                let timing = Timing {
                    sweep_every: Duration::from_secs(60),
                    ..Timing::default()
                };
                run_ready(&mut ix, events, &timing, &stop, || {
                    let _ = ready.send(());
                })
            })
        };
        let mut pass = |_: &WatchTrace| release.send(()).unwrap();
        let startup = collect(&trace, idle, &mut pass);
        started
            .recv_timeout(Duration::from_secs(20))
            .expect("observer inconclusive: startup never reported ready");
        println!("startup: {startup:?}");
        let mut reader = Reader::open(&data).unwrap();

        // Part 1: an ordinary edit, acknowledged from its batch to its committed version.
        std::fs::write(root.path().join("ordinary-longname-edit.toy"), "def new\n").unwrap();
        let edited = root.path().join("ordinary-longname-edit.toy");
        send.send(Ok(Event::new(EventKind::Modify(ModifyKind::Data(
            DataChange::Content,
        )))
        .add_path(edited.clone())))
            .unwrap();
        let before = collect(
            &trace,
            |event| matches!(event, WatchTrace::Absorbed { .. }),
            &mut pass,
        );
        let mut at_commit = vec![];
        let edit = collect(&trace, idle, &mut |event| {
            let answer = reader.read(store::dump).unwrap();
            at_commit.push((event.clone(), answer.graph_version, answer.value));
            release.send(()).unwrap();
        });
        println!("before edit batch: {before:?}");
        println!("edit: {edit:?}");
        assert!(before[..before.len() - 1].iter().all(idle));
        assert_eq!(
            before.last(),
            Some(&WatchTrace::Absorbed {
                paths: vec![edited],
                native: None,
                outcome: Absorbed::Signals,
            })
        );
        assert!(edit.contains(&WatchTrace::AttemptStarted {
            recovery: false,
            retry_head: false,
            force_hash: false,
            sweep: false,
            watch_paths: true,
        }));
        assert!(!edit.iter().any(|event| matches!(
            event,
            WatchTrace::LossMarked { .. }
                | WatchTrace::AttemptFailed { .. }
                | WatchTrace::Absorbed { .. }
        )));
        let [(written, version, dump)] = &at_commit[..] else {
            panic!("expected one versioned write, saw {at_commit:?}");
        };
        assert_eq!(
            *written,
            WatchTrace::Written {
                version: Some(*version),
                recovery: None,
            }
        );
        assert!(dump.contains("symbol\t\"ordinary-longname-edit.toy\"\t\"toy_def\"\t\"new\""));

        // Part 2 (N1): a HEAD change hashes every file, so the attempt reads HEAD twice and traces both reads.
        std::fs::write(root.path().join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
        let head = root.path().join(".git/HEAD");
        send.send(Ok(Event::new(EventKind::Modify(ModifyKind::Data(
            DataChange::Content,
        )))
        .add_path(head.clone())))
            .unwrap();
        let before = collect(
            &trace,
            |event| matches!(event, WatchTrace::Absorbed { .. }),
            &mut pass,
        );
        let moved = collect(&trace, idle, &mut pass);
        println!("before head batch: {before:?}");
        println!("head: {moved:?}");
        assert_eq!(
            before.last(),
            Some(&WatchTrace::Absorbed {
                paths: vec![head],
                native: None,
                outcome: Absorbed::Signals,
            })
        );
        let other = HeadOutcome::Present("ref: refs/heads/other".into());
        assert_eq!(
            reads(&moved),
            [
                &WatchTrace::HeadObserved {
                    at: HeadRead::Start,
                    outcome: other.clone(),
                },
                &WatchTrace::HeadObserved {
                    at: HeadRead::End,
                    outcome: other,
                },
            ]
        );
        let end = moved
            .iter()
            .position(|event| {
                matches!(
                    event,
                    WatchTrace::HeadObserved {
                        at: HeadRead::End,
                        ..
                    }
                )
            })
            .unwrap();
        assert!(moved[end..].iter().any(held));

        stop.store(true, Ordering::Relaxed);
        drop(release);
        worker.join().unwrap().unwrap();
        drop(reader);
        std::fs::remove_dir_all(base).unwrap();
    }

    /// A fresh fixture directory for a self-check.
    fn fixture(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "provemap-r15-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    /// A root with a git HEAD and one toy file.
    fn toy_root(base: &std::path::Path) -> Root {
        let root = base.join("root");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join("a.toy"), "def old\n").unwrap();
        Root::new(&root).unwrap()
    }

    /// A watch loop on its own thread, with the trace and the stage-4 counters installed on that thread.
    struct Loop {
        send: crate::watch::EventSender,
        trace: mpsc::Receiver<WatchTrace>,
        release: mpsc::Sender<()>,
        stop: Arc<AtomicBool>,
        counters: Arc<Counters>,
        worker: std::thread::JoinHandle<store::Result<()>>,
    }

    impl Loop {
        fn start(root: &Root, data: &std::path::Path, held: fn(&WatchTrace) -> bool) -> Self {
            let (send, events) = event_channel();
            let (traced, trace) = mpsc::channel();
            let (release, hold) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let counters = Arc::new(Counters::default());
            let worker = {
                let (root, data, stop, counters) = (
                    root.clone(),
                    data.to_path_buf(),
                    stop.clone(),
                    counters.clone(),
                );
                std::thread::spawn(move || {
                    install(Tracer {
                        send: traced,
                        hold: Some((held, hold)),
                    });
                    install_counters(counters);
                    let mut ix = Indexer::new(root, Writer::open(&data).unwrap().unwrap(), Toy);
                    let timing = Timing {
                        sweep_every: Duration::from_secs(60),
                        ..Timing::default()
                    };
                    run_ready(&mut ix, events, &timing, &stop, || {})
                })
            };
            Loop {
                send,
                trace,
                release,
                stop,
                counters,
                worker,
            }
        }

        fn finish(self) -> store::Result<()> {
            self.stop.store(true, Ordering::Relaxed);
            drop(self.release);
            drop(self.trace);
            self.worker.join().unwrap()
        }
    }

    fn modify(path: std::path::PathBuf) -> notify::Result<Event> {
        Ok(Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content))).add_path(path))
    }

    /// The traced events that stand for one committed watch-marker write each.
    fn marker_event(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::LossMarked { busy: false }
                | WatchTrace::Registered {
                    busy: false,
                    fits: false
                }
                | WatchTrace::Written {
                    recovery: Some(_),
                    ..
                }
                | WatchTrace::StatTransfer { busy: false }
                | WatchTrace::StatCleared { .. }
        )
    }

    /// O-12 (S-M2): every committed write of a watch marker is a traced event, over a scripted run with startup,
    /// an ordinary edit and a loss; rolled-back writes are counted apart and not compared.
    #[test]
    fn revision15_every_watch_marker_write_is_traced() {
        let base = fixture("marker-writes");
        let root = toy_root(&base);
        let data = base.join("data");
        let w = Loop::start(&root, &data, |_| false);
        let mut pass = |_: &WatchTrace| {};
        let mut seen = collect(&w.trace, idle, &mut pass);
        std::fs::write(root.path().join("a.toy"), "def new\n").unwrap();
        w.send.send(modify(root.path().join("a.toy"))).unwrap();
        let absorbed = Cell::new(false);
        seen.extend(collect(
            &w.trace,
            |e| {
                absorbed.set(absorbed.get() || matches!(e, WatchTrace::Absorbed { .. }));
                absorbed.get() && idle(e)
            },
            &mut pass,
        ));
        w.send.raise_loss();
        let cleared = Cell::new(false);
        seen.extend(collect(
            &w.trace,
            |e| {
                cleared.set(
                    cleared.get()
                        || matches!(
                            e,
                            WatchTrace::Written {
                                recovery: Some(false),
                                ..
                            }
                        ),
                );
                cleared.get() && idle(e)
            },
            &mut pass,
        ));
        let counters = w.counters.clone();
        w.finish().unwrap();
        let traced = seen.iter().filter(|e| marker_event(e)).count();
        let committed = counters.committed_markers.load(Ordering::Relaxed);
        let rolled_back = counters.rolled_back_markers.load(Ordering::Relaxed);
        println!("committed {committed}, rolled back {rolled_back}, traced {traced}: {seen:?}");
        assert_eq!(committed, traced, "{seen:?}");
        assert!(traced >= 4, "{seen:?}");
        std::fs::remove_dir_all(base).unwrap();
    }

    /// O-12: `AttemptStarted` carries the options `run_attempt` itself was given, once per attempt, for the public
    /// entry points as for the watch loop.
    #[test]
    fn revision15_attempt_started_matches_the_run_attempt_options() {
        let base = fixture("attempt-started");
        let root = toy_root(&base);
        // The loop's edit names a file whose every relative component is non-alias-capable (the ordinary route).
        let edited = root.path().join("ordinary-longname-edit.toy");
        std::fs::write(&edited, "def old\n").unwrap();
        let data = base.join("data");
        let (traced, trace) = mpsc::channel();
        install(Tracer {
            send: traced,
            hold: None,
        });
        let mut ix = Indexer::new(root.clone(), Writer::open(&data).unwrap().unwrap(), Toy);
        ix.sweep().unwrap();
        ix.rehash().unwrap();
        drop(ix);
        let started = |seen: &[WatchTrace]| -> Vec<WatchTrace> {
            seen.iter()
                .filter(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
                .cloned()
                .collect()
        };
        let direct: Vec<WatchTrace> = trace.try_iter().collect();
        println!("direct: {direct:?}");
        let attempt = |force_hash| WatchTrace::AttemptStarted {
            recovery: false,
            retry_head: true,
            force_hash,
            sweep: true,
            watch_paths: false,
        };
        assert_eq!(started(&direct), [attempt(false), attempt(true)]);

        let w = Loop::start(&root, &data, |_| false);
        let mut pass = |_: &WatchTrace| {};
        collect(&w.trace, idle, &mut pass);
        std::fs::write(&edited, "def new\n").unwrap();
        w.send.send(modify(edited.clone())).unwrap();
        let absorbed = Cell::new(false);
        let edit = collect(
            &w.trace,
            |e| {
                absorbed.set(absorbed.get() || matches!(e, WatchTrace::Absorbed { .. }));
                absorbed.get() && idle(e)
            },
            &mut pass,
        );
        w.finish().unwrap();
        println!("edit: {edit:?}");
        assert_eq!(
            started(&edit),
            [WatchTrace::AttemptStarted {
                recovery: false,
                retry_head: false,
                force_hash: false,
                sweep: false,
                watch_paths: true,
            }]
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    /// O-12 (S-W2): stat work the loop still owes is visible in every wait until it is cleared, as `pending` or as its
    /// logical wake, never as an idle wait that wakes only for the periodic sweep. A lexical HEAD signal is visible as
    /// pending debounce work. Timeout-driven follow-ups (BUSY back-off) are checked by their own regressions.
    #[test]
    fn revision15_scheduled_follow_up_is_visible_in_waiting() {
        let base = fixture("follow-up");
        let root = toy_root(&base);
        let data = base.join("data");
        let w = Loop::start(&root, &data, |_| false);
        let mut pass = |_: &WatchTrace| {};
        collect(&w.trace, idle, &mut pass);
        // An unrelated short-shaped old path: stat work, never full recovery (plan.md step 4).
        w.send
            .send(Ok(Event::new(EventKind::Remove(
                notify::event::RemoveKind::Any,
            ))
            .add_path(root.path().join("GONE~1.TOY"))))
            .unwrap();
        let absorbed = Cell::new(false);
        let stat = collect(
            &w.trace,
            |e| {
                absorbed.set(absorbed.get() || matches!(e, WatchTrace::Absorbed { .. }));
                absorbed.get() && *e == IDLE
            },
            &mut pass,
        );
        std::fs::write(root.path().join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
        w.send.send(modify(root.path().join(".git/HEAD"))).unwrap();
        let head = collect(
            &w.trace,
            |e| matches!(e, WatchTrace::Waiting { .. }),
            &mut pass,
        );
        w.finish().unwrap();
        println!("stat: {stat:?}\nhead: {head:?}");
        let transfer = stat
            .iter()
            .position(|e| *e == WatchTrace::StatTransfer { busy: false })
            .expect("the short-shaped removal transferred no stat health");
        let cleared = stat
            .iter()
            .position(|e| matches!(e, WatchTrace::StatCleared { .. }))
            .expect("the stat work was never cleared");
        assert!(transfer < cleared, "{stat:?}");
        assert!(
            !stat[transfer..cleared].contains(&IDLE),
            "owed stat work hidden behind an idle wait: {stat:?}"
        );
        assert!(
            matches!(head.last(), Some(WatchTrace::Waiting { pending: true, .. })),
            "{head:?}"
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    /// O-12 (S-W2, review 57 N1): `Waiting` is the loop's last step before it enters `events.receive`: while a wait is
    /// held, the receive-entry counter does not move, even with a batch queued; once released, it rises by exactly
    /// one before that batch is absorbed.
    #[test]
    fn revision15_waiting_immediately_precedes_receive() {
        let base = fixture("waiting-receive");
        let root = toy_root(&base);
        let data = base.join("data");
        let waiting = |e: &WatchTrace| matches!(e, WatchTrace::Waiting { .. });
        let w = Loop::start(&root, &data, waiting);
        let release = w.release.clone();
        // The collector must release exactly what the loop holds: every `Waiting`, not the default `held` set.
        let collect = |end: fn(&WatchTrace) -> bool, at_hold: &mut dyn FnMut(&WatchTrace)| {
            super::collect(
                &w.trace,
                Instant::now() + Duration::from_secs(20),
                waiting,
                end,
                at_hold,
            )
            .unwrap_or_else(|inconclusive| panic!("observer inconclusive: {inconclusive:?}"))
        };
        collect(idle, &mut |_| release.send(()).unwrap());
        std::fs::write(root.path().join("a.toy"), "def new\n").unwrap();
        let (mut before, mut while_held) = (None, None);
        let receive = || w.counters.receive_entered.load(Ordering::Relaxed);
        let absorbed = collect(|e| matches!(e, WatchTrace::Absorbed { .. }), &mut |_| {
            if before.is_none() {
                before = Some(receive());
                w.send.send(modify(root.path().join("a.toy"))).unwrap();
                std::thread::sleep(Duration::from_millis(300));
                while_held = Some(receive());
            }
            release.send(()).unwrap();
        });
        let after = receive();
        std::thread::sleep(Duration::from_millis(300));
        let later = receive();
        drop(release);
        let before = before.unwrap();
        w.finish().unwrap();
        println!(
            "{absorbed:?}\nreceive entries: {before} held {while_held:?} after {after} later {later}"
        );
        assert_eq!(
            while_held,
            Some(before),
            "receive entered while Waiting was held"
        );
        assert_eq!(after, before + 1, "{absorbed:?}");
        assert_eq!(later, after, "receive entered without a preceding Waiting");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn revision15_watch_trace_collector_bounds_the_whole_operation() {
        let busy = WatchTrace::Waiting {
            pending: true,
            lost: false,
            recovering: true,
            blocked: false,
            wake: Wake::Debounce,
        };
        let never = |_: &WatchTrace| false;

        // A stream that never reaches its terminal ends at the operation's deadline with its prefix kept, although no
        // gap between events comes near the deadline.
        let (send, trace) = mpsc::channel();
        let stream = {
            let busy = busy.clone();
            std::thread::spawn(move || {
                while send.send(busy.clone()).is_ok() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        };
        let start = Instant::now();
        let deadline = start + Duration::from_millis(500);
        let outcome = super::collect(&trace, deadline, never, idle, &mut |_| {});
        let elapsed = start.elapsed();
        drop(trace);
        stream.join().unwrap();
        let inconclusive = outcome.expect_err("a nonterminal stream reached its terminal");
        println!(
            "stream: {elapsed:?}, {} events, {}",
            inconclusive.seen.len(),
            inconclusive.reason
        );
        assert!(
            inconclusive.reason.contains("deadline"),
            "{}",
            inconclusive.reason
        );
        assert!(
            inconclusive.seen.len() > 5 && inconclusive.seen.iter().all(|event| *event == busy)
        );
        assert!(
            elapsed >= Duration::from_millis(500) && elapsed < Duration::from_secs(3),
            "{elapsed:?}"
        );

        // A terminal within the deadline returns everything up to it, releases each held event once and leaves later
        // events unread.
        let (send, trace) = mpsc::channel();
        let written = WatchTrace::Written {
            version: Some(1),
            recovery: None,
        };
        for event in [
            busy.clone(),
            written.clone(),
            busy.clone(),
            IDLE,
            busy.clone(),
        ] {
            send.send(event).unwrap();
        }
        let mut released = vec![];
        let seen = super::collect(
            &trace,
            Instant::now() + Duration::from_secs(5),
            held,
            idle,
            &mut |event| released.push(event.clone()),
        )
        .unwrap();
        assert_eq!(seen, [busy.clone(), written.clone(), busy.clone(), IDLE]);
        assert_eq!(released, [written]);
        assert_eq!(trace.try_recv().unwrap(), busy);

        // A disconnected trace is inconclusive at once, with its prefix.
        drop(send);
        let (send, trace) = mpsc::channel();
        send.send(busy.clone()).unwrap();
        drop(send);
        let start = Instant::now();
        let inconclusive = super::collect(
            &trace,
            start + Duration::from_secs(5),
            never,
            idle,
            &mut |_| {},
        )
        .expect_err("a disconnected trace reached its terminal");
        assert!(
            inconclusive.reason.contains("stopped"),
            "{}",
            inconclusive.reason
        );
        assert_eq!(inconclusive.seen, [busy]);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
