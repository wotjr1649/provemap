//! Revision 15's test-only watch trace (S-W): what the watch loop consumed, attempted, read as `HEAD` and committed,
//! in order, so a test cuts at an acknowledged point instead of a timeout. A tracer is installed on the thread that
//! runs the loop; without one nothing is recorded or allocated.

use crate::confine::ReadError;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WatchTrace {
    Absorbed {
        paths: Vec<PathBuf>,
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
    /// The loop is about to wait for a batch.
    Waiting {
        pending: bool,
        lost: bool,
        recovering: bool,
        blocked: bool,
    },
    /// Emitted by the stage-4 stat-health transfer after its write commits (`busy`: it committed nothing).
    #[allow(dead_code)]
    StatTransfer {
        busy: bool,
    },
    /// Emitted by the stage-4 covering commit that clears `watch_stat_pending`.
    #[allow(dead_code)]
    StatCleared {
        version: Option<u64>,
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

pub(crate) fn absorbed(paths: &[Box<Path>], outcome: Absorbed) {
    emit(|| WatchTrace::Absorbed {
        paths: paths.iter().map(|path| path.to_path_buf()).collect(),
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const IDLE: WatchTrace = WatchTrace::Waiting {
        pending: false,
        lost: false,
        recovering: false,
        blocked: false,
    };

    fn held(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::Written {
                version: Some(_),
                ..
            }
        )
    }

    /// Reads the trace up to and including the first event `end` accepts. Each held event is passed to `at_hold`,
    /// which must release it. A trace that stops arriving is an inconclusive observer, never evidence.
    fn collect(
        trace: &mpsc::Receiver<WatchTrace>,
        end: impl Fn(&WatchTrace) -> bool,
        at_hold: &mut dyn FnMut(&WatchTrace),
    ) -> Vec<WatchTrace> {
        let mut seen = vec![];
        loop {
            let event = trace
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|error| panic!("observer inconclusive ({error}); seen {seen:?}"));
            if held(&event) {
                at_hold(&event);
            }
            let done = end(&event);
            seen.push(event);
            if done {
                return seen;
            }
        }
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
        std::fs::write(root.join("a.toy"), "def old\n").unwrap();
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
        let startup = collect(&trace, |event| *event == IDLE, &mut pass);
        started
            .recv_timeout(Duration::from_secs(20))
            .expect("observer inconclusive: startup never reported ready");
        println!("startup: {startup:?}");
        let mut reader = Reader::open(&data).unwrap();

        // Part 1: an ordinary edit, acknowledged from its batch to its committed version.
        std::fs::write(root.path().join("a.toy"), "def new\n").unwrap();
        let edited = root.path().join("a.toy");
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
        let edit = collect(&trace, |event| *event == IDLE, &mut |event| {
            let answer = reader.read(store::dump).unwrap();
            at_commit.push((event.clone(), answer.graph_version, answer.value));
            release.send(()).unwrap();
        });
        println!("before edit batch: {before:?}");
        println!("edit: {edit:?}");
        assert!(
            before[..before.len() - 1]
                .iter()
                .all(|event| *event == IDLE)
        );
        assert_eq!(
            before.last(),
            Some(&WatchTrace::Absorbed {
                paths: vec![edited],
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
        assert!(dump.contains("symbol\t\"a.toy\"\t\"toy_def\"\t\"new\""));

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
        let moved = collect(&trace, |event| *event == IDLE, &mut pass);
        println!("before head batch: {before:?}");
        println!("head: {moved:?}");
        assert_eq!(
            before.last(),
            Some(&WatchTrace::Absorbed {
                paths: vec![head],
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
}
