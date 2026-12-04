//! Change detection (docs/architecture.md §4): `notify` events as hints, provemap's own debounce, and stat sweeps at
//! startup, every 10 s, on watcher overflow and when git `HEAD` changes.

use crate::confine::{Root, fold_case};
use crate::discover::{Admission, Rules};
use crate::index::{Extractor, Indexer};
use crate::store::{self, StoreError};
use notify::{Event, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How often the loop looks at its stop flag while it waits.
const STOP_POLL: Duration = Duration::from_millis(100);

/// The debounce and sweep timing of §4.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Commit after this long without a new event.
    pub quiet: Duration,
    /// Commit at most this long after the first pending event.
    pub max_delay: Duration,
    /// The periodic stat sweep.
    pub sweep_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            quiet: Duration::from_millis(300),
            max_delay: Duration::from_millis(1000),
            sweep_every: Duration::from_secs(10),
        }
    }
}

/// What one event path asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// Re-read this relative path (an update may still turn it into a sweep).
    Path(String),
    /// `.git/HEAD` was written: compare it, and hash every file if it changed.
    Head,
    /// Run a stat sweep.
    Sweep,
}

/// The work collected since the last commit.
#[derive(Debug, Default)]
pub struct Pending {
    pub paths: BTreeSet<String>,
    pub head: bool,
    pub sweep: bool,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Pending {
    pub fn add(&mut self, signal: Signal, now: Instant) {
        match signal {
            Signal::Path(p) => {
                self.paths.insert(p);
            }
            Signal::Head => self.head = true,
            Signal::Sweep => self.sweep = true,
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// When the pending work is committed: `quiet` after the last event, at most `max_delay` after the first.
    pub fn due(&self, timing: &Timing) -> Option<Instant> {
        Some((self.last? + timing.quiet).min(self.first? + timing.max_delay))
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_none()
    }
}

/// Decides what an event path asks for. Paths discovery ignores are dropped here, before they arm the timer, except
/// those that change the rules: ignore files, nested repositories, the root's `.git/info/exclude` and `HEAD`.
pub fn classify(root: &Root, rules: &mut Rules<'_>, path: &Path) -> Option<Signal> {
    // a name that is not UTF-8, the root itself or a path the confined module refuses: a sweep decides
    let Some(rel) = path.to_str().and_then(|p| root.to_rel(p).ok()) else {
        return Some(Signal::Sweep);
    };
    let parts: Vec<String> = rel.split('/').map(fold_case).collect();
    if parts[0] == ".GIT" {
        return match parts[1..].iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [] | ["INFO"] | ["INFO", "EXCLUDE"] => Some(Signal::Sweep),
            ["HEAD"] => Some(Signal::Head),
            _ => None, // objects, index, logs: git's own churn
        };
    }
    // an 8.3 alias may name anything; the update resolves it
    if rel.contains('~')
        || parts.iter().any(|p| p == ".GIT")
        || parts.last().is_some_and(|p| p == ".GITIGNORE")
    {
        return Some(Signal::Path(rel));
    }
    match rules.admit(&rel) {
        Admission::Ignored => None,
        _ => Some(Signal::Path(rel)),
    }
}

/// Watches the indexer's root until `stop` is set: a startup sweep, then commits as §4 describes.
pub fn watch<E: Extractor>(
    ix: &mut Indexer<E>,
    timing: &Timing,
    stop: &AtomicBool,
) -> store::Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx).map_err(std::io::Error::other)?;
    // started before the startup sweep, so nothing saved during it is missed
    watcher
        .watch(ix.root().path(), RecursiveMode::Recursive)
        .map_err(std::io::Error::other)?;
    run(ix, &rx, timing, stop)
}

/// The loop of [`watch`], fed by any event source.
pub fn run<E: Extractor>(
    ix: &mut Indexer<E>,
    events: &Receiver<notify::Result<Event>>,
    timing: &Timing,
    stop: &AtomicBool,
) -> store::Result<()> {
    let root = Root::new(ix.root().path())?;
    let mut rules = Rules::new(&root);
    let mut head = ix.head();
    ix.sweep()?;
    let mut last_sweep = Instant::now();
    let mut pending = Pending::default();
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let next = pending
            .due(timing)
            .unwrap_or(last_sweep + timing.sweep_every)
            .min(now + STOP_POLL);
        match events.recv_timeout(next.saturating_duration_since(now)) {
            Ok(Ok(event)) if !event.need_rescan() => {
                for p in &event.paths {
                    if let Some(signal) = classify(&root, &mut rules, p) {
                        pending.add(signal, Instant::now());
                    }
                }
            }
            // an overflow (ERROR_NOTIFY_ENUM_DIR) or a watcher error: events were lost
            Ok(_) => pending.add(Signal::Sweep, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(StoreError::Invalid("the watcher stopped".into()));
            }
        }
        let now = Instant::now();
        let result = if pending.due(timing).is_some_and(|d| d <= now) {
            let work = std::mem::take(&mut pending);
            let new_head = if work.head { ix.head() } else { head.clone() };
            let result = if new_head != head {
                head = new_head;
                last_sweep = now;
                ix.rehash()
            } else if work.sweep {
                last_sweep = now;
                ix.sweep()
            } else {
                ix.update(&work.paths.into_iter().collect::<Vec<_>>())
            };
            rules = Rules::new(&root);
            result
        } else if pending.is_empty() && now >= last_sweep + timing.sweep_every {
            last_sweep = now;
            rules = Rules::new(&root);
            ix.sweep()
        } else {
            continue;
        };
        match result {
            Ok(_) => {}
            // shortcut: a file another process holds without sharing fails the whole update or sweep; the next
            // periodic sweep retries it. Report such files as skipped if that delays other changes in practice.
            Err(StoreError::Io(_)) => last_sweep = Instant::now(),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
