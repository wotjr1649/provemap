//! Change detection (docs/architecture.md §4): `notify` events as hints, provemap's own debounce, and stat sweeps at
//! startup, every 10 s, on watcher overflow and when git `HEAD` changes.

use crate::confine::{ReadError, Root, fold_case};
use crate::discover::{Admission, Rules, ambient_source, package_cache};
use crate::index::{Extractor, Indexer};
use crate::store::{self, StoreError};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecursiveMode, Watcher};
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
    /// Commit after this long without a new event while at most `few` paths are pending and nothing else is.
    pub quick: Duration,
    /// The most pending paths that `quick` applies to.
    pub few: usize,
    /// Commit after this long without a new event otherwise.
    pub quiet: Duration,
    /// Commit at most this long after the first pending event.
    pub max_delay: Duration,
    /// The periodic stat sweep.
    pub sweep_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            quick: Duration::from_millis(50),
            few: 8,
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
    /// Something under a `node_modules` directory changed: a sweep that reads the packages again.
    Packages,
    /// A rule or directory probe was unavailable.
    DiscoveryUnavailable,
}

/// The work collected since the last commit.
#[derive(Debug, Default)]
pub struct Pending {
    pub paths: BTreeSet<String>,
    pub head: bool,
    pub sweep: bool,
    pub packages: bool,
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
            Signal::Packages => (self.sweep, self.packages) = (true, true),
            Signal::DiscoveryUnavailable => self.sweep = true,
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// When the pending work is committed: `quick` after the last event while it is at most `few` paths and no
    /// sweep or `HEAD` change, else `quiet`; at most `max_delay` after the first event.
    pub fn due(&self, timing: &Timing) -> Option<Instant> {
        let few = self.paths.len() <= timing.few && !(self.head || self.sweep || self.packages);
        let wait = if few { timing.quick } else { timing.quiet };
        Some((self.last? + wait).min(self.first? + timing.max_delay))
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_none()
    }
}

/// Decides what an event path asks for. Paths discovery ignores are dropped here, before they arm the timer, except
/// those that change the rules: ignore files, nested repositories, the root's `.git/info/exclude` and `HEAD`, and
/// those under `node_modules`, whose packages resolution reads.
///
/// `modified` is true for a content or metadata modification (not a rename): on a directory it only says that an entry
/// inside changed, which has its own event, so it is dropped (a created, removed or renamed directory is kept: its
/// contents have no events).
pub fn classify(root: &Root, rules: &mut Rules<'_>, path: &Path, modified: bool) -> Option<Signal> {
    // a name that is not UTF-8, the root itself or a path the confined module refuses: a sweep decides
    let Some(rel) = path.to_str().and_then(|p| root.to_rel(p).ok()) else {
        return ancestor(root.path(), path, modified);
    };
    let parts: Vec<String> = rel.split('/').map(fold_case).collect();
    if parts[0] == ".GIT" {
        return match parts[1..].iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [] | ["INFO"] | ["INFO", "EXCLUDE"] => Some(Signal::Sweep),
            ["HEAD"] => Some(Signal::Head),
            _ => None, // objects, index, logs: git's own churn
        };
    }
    if let Some(i) = parts.iter().position(|p| p == "NODE_MODULES") {
        // the package scan skips `.bin`, `.cache` and the like (architecture §7), whose churn would sweep on and on
        return match parts.get(i + 1) {
            Some(next) if package_cache(next) => None,
            _ => Some(Signal::Packages),
        };
    }
    // an 8.3 alias may name anything; the update resolves it
    if rel.contains('~')
        || parts.iter().any(|p| p == ".GIT")
        || parts.last().is_some_and(|p| p == ".GITIGNORE")
    {
        return Some(Signal::Path(rel));
    }
    let is_dir = match root.is_dir(&rel) {
        Ok(is_dir) => is_dir,
        Err(ReadError::Refused(_)) => false,
        Err(ReadError::Io(_)) => return Some(Signal::DiscoveryUnavailable),
    };
    if is_dir && modified {
        return None;
    }
    let admission = if is_dir {
        rules.admit_dir(&rel)
    } else {
        rules.admit(&rel)
    };
    match admission {
        // an ignored TypeScript file, or an ignored directory appearing or going, may hold an ambient module (§7)
        Admission::Ignored if !modified || ambient_source(&rel) => {
            (is_dir || ambient_source(&rel)).then_some(Signal::Packages)
        }
        Admission::Ignored => None,
        Admission::Unavailable => Some(Signal::DiscoveryUnavailable),
        _ => Some(Signal::Path(rel)),
    }
}

/// An event outside the root, from the watches on its ancestors (§4): under an ancestor's `node_modules`, or the
/// directory itself appearing or going, reads the packages again; another entry of an ancestor, or a modification of
/// the root directory, is nothing; the root itself renamed or deleted, or any other path, sweeps.
fn ancestor(root: &Path, path: &Path, modified: bool) -> Option<Signal> {
    if path == root {
        return (!modified).then_some(Signal::Sweep);
    }
    let Some(rest) = root
        .ancestors()
        .skip(1)
        .find_map(|a| path.strip_prefix(a).ok())
    else {
        return Some(Signal::Sweep);
    };
    let mut parts = rest.iter().map(|p| p.to_string_lossy());
    match parts.next() {
        Some(p) if p.eq_ignore_ascii_case("node_modules") => match parts.next() {
            Some(next) if package_cache(&next) => None,
            _ => Some(Signal::Packages),
        },
        _ if root.starts_with(path) => Some(Signal::Sweep),
        _ => None,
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
    // the ancestors (non-recursively) show a `node_modules` appearing or going; each ancestor `node_modules` is
    // watched recursively while it exists (architecture §3, §4)
    let root = ix.root().clone();
    let mut parents = true;
    for a in root.path().ancestors().skip(1) {
        parents &= watcher.watch(a, RecursiveMode::NonRecursive).is_ok();
    }
    let mut watched = Vec::new();
    let mut resync = move || {
        resync_package_watches(
            &mut watcher,
            &mut watched,
            parents,
            root.ancestor_packages(),
        )
    };
    run_with(ix, &rx, timing, stop, &mut resync)
}

/// A newly installed watch cannot report changes that happened before it started.
fn resync_package_watches(
    watcher: &mut impl Watcher,
    watched: &mut Vec<std::path::PathBuf>,
    parents: bool,
    packages: Vec<(String, std::io::Result<Option<Root>>)>,
) -> bool {
    let mut can_reuse_scan = parents;
    let want: Vec<_> = packages
        .into_iter()
        .filter_map(|(_, result)| match result {
            Ok(root) => root.map(|r| r.path().to_path_buf()),
            Err(_) => {
                can_reuse_scan = false;
                None
            }
        })
        .collect();
    for p in watched.iter().filter(|p| !want.contains(p)) {
        let _ = watcher.unwatch(p);
    }
    watched.retain(|p| want.contains(p));
    for p in want {
        if !watched.contains(&p) {
            can_reuse_scan = false;
            if watcher.watch(&p, RecursiveMode::Recursive).is_ok() {
                watched.push(p);
            }
        }
    }
    can_reuse_scan
}

/// The loop of [`watch`], fed by any event source.
pub fn run<E: Extractor>(
    ix: &mut Indexer<E>,
    events: &Receiver<notify::Result<Event>>,
    timing: &Timing,
    stop: &AtomicBool,
) -> store::Result<()> {
    run_with(ix, events, timing, stop, &mut || true)
}

/// [`run`], calling `resync` before every sweep to watch the ancestors' `node_modules`; incomplete or newly
/// established coverage makes the sweep read the packages again (§4).
fn run_with<E: Extractor>(
    ix: &mut Indexer<E>,
    events: &Receiver<notify::Result<Event>>,
    timing: &Timing,
    stop: &AtomicBool,
    resync: &mut dyn FnMut() -> bool,
) -> store::Result<()> {
    let root = ix.root().clone();
    let mut rules = Rules::new(&root);
    let mut next_sweep = Instant::now();
    let mut pending = Pending::default();
    let mut deferred = BTreeSet::new();
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now < next_sweep && pending.due(timing).is_none_or(|due| now < due) {
            let next = pending
                .due(timing)
                .unwrap_or(next_sweep)
                .min(next_sweep)
                .min(now + STOP_POLL);
            match events.recv_timeout(next.saturating_duration_since(now)) {
                Ok(Ok(event)) if !event.need_rescan() => {
                    // a content or metadata change, not a rename
                    let modified = matches!(
                        event.kind,
                        EventKind::Modify(
                            ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Metadata(_)
                        )
                    );
                    for p in &event.paths {
                        if let Some(signal) = classify(&root, &mut rules, p, modified) {
                            if signal == Signal::DiscoveryUnavailable {
                                match ix.discovery_pending() {
                                    Err(error) if error.is_busy() => {}
                                    result => result?,
                                }
                            }
                            pending.add(signal, Instant::now());
                        }
                    }
                }
                // an overflow (ERROR_NOTIFY_ENUM_DIR) or a watcher error: events were lost
                Ok(_) => pending.add(Signal::Packages, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(StoreError::Invalid("the watcher stopped".into()));
                }
            }
        }
        let now = Instant::now();
        let periodic = now >= next_sweep;
        if !periodic && pending.due(timing).is_none_or(|due| now < due) {
            continue;
        }
        let mut work = std::mem::take(&mut pending);
        if periodic {
            work.paths.append(&mut deferred);
        }
        let sweep = periodic || work.sweep;
        if work.packages {
            ix.packages_changed();
        }
        let paths = work.paths.into_iter().collect::<Vec<_>>();
        let result = ix.run_attempt(&paths, sweep, periodic || work.head, false, resync);
        rules = Rules::new(&root);
        if periodic {
            next_sweep = Instant::now() + timing.sweep_every;
        }
        match result {
            Ok(_) => {}
            Err(e) if e.is_busy() => {
                deferred.extend(paths);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Reader, Writer, completion};
    use crate::typescript::TypeScript;

    #[test]
    fn o5_watch_resyncs_when_a_missed_head_event_promotes_an_ordinary_edit() {
        assert_ambient_scan_refreshed("promoted", |_| false);
    }

    #[test]
    fn o5_watch_refreshes_packages_when_recursive_coverage_is_established() {
        let mut watcher = notify::recommended_watcher(|_: notify::Result<Event>| {}).unwrap();
        let mut watched = Vec::new();
        let mut first = true;
        assert_ambient_scan_refreshed("watch-established", move |root| {
            if std::mem::take(&mut first) {
                return false;
            }
            let packages = root.ancestor_packages();
            let want = packages
                .iter()
                .find(|(key, _)| key == "../node_modules")
                .unwrap()
                .1
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .path()
                .to_path_buf();
            let ready = resync_package_watches(&mut watcher, &mut watched, true, packages);
            assert!(watched.contains(&want));
            ready
        });
    }

    #[test]
    fn o5_watch_refreshes_packages_when_a_probe_fails_before_a_readable_sweep() {
        let mut watcher = notify::recommended_watcher(|_: notify::Result<Event>| {}).unwrap();
        let mut watched = Vec::new();
        let mut first = true;
        assert_ambient_scan_refreshed("unavailable-probe", move |root| {
            let mut packages = root.ancestor_packages();
            if !std::mem::take(&mut first) {
                let (_, result) = packages
                    .iter_mut()
                    .find(|(key, _)| key == "../node_modules")
                    .unwrap();
                *result = Err(std::io::ErrorKind::PermissionDenied.into());
            }
            resync_package_watches(&mut watcher, &mut watched, true, packages)
        });
    }

    fn assert_ambient_scan_refreshed(
        case: &str,
        mut resync: impl FnMut(&Root) -> bool + Send + 'static,
    ) {
        let base =
            std::env::temp_dir().join(format!("provemap-o5-resync-{case}-{}", std::process::id()));
        let (parent, data) = (base.join("parent"), base.join("data"));
        let root = parent.join("root");
        let put = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let head = root.join(".git/HEAD");
        let decl = parent.join("node_modules/lib/index.d.ts");
        put(&head, "old\n");
        put(&decl, "export {};\ndeclare module 'pm_o5_resync' {}\n");
        put(
            &root.join("tsconfig.json"),
            r#"{"compilerOptions":{"paths":{"pm_o5_resync":["./a.ts"]}}}"#,
        );
        put(
            &root.join("main.ts"),
            "import { f } from 'pm_o5_resync';\nf();\n",
        );
        put(&root.join("a.ts"), "export function f() {}\n");
        let writer = Writer::open(&data).unwrap().unwrap();
        let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, TypeScript::default());
        let watched_root = ix.root().clone();
        let (send, events) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = std::thread::spawn(move || {
            let timing = Timing {
                quick: Duration::ZERO,
                sweep_every: Duration::from_secs(60),
                ..Timing::default()
            };
            run_with(&mut ix, &events, &timing, &worker_stop, &mut || {
                resync(&watched_root)
            })
        });
        let mut reader = Reader::open(&data).unwrap();
        let mut resolved_at = |version| {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                let answer = reader.read(|conn| {
                    if completion(conn)?.index_state() == "ready" {
                        let count = conn.query_row(
                            "SELECT count(*) FROM edges WHERE site_path = 'main.ts' AND status = 'resolved'",
                            [], |row| row.get::<_, i64>(0),
                        )?;
                        Ok(Some(count))
                    } else {
                        Ok(None)
                    }
                }).unwrap();
                if answer.graph_version >= version {
                    return answer.value;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        };
        let before = resolved_at(1);
        put(&head, "new\n");
        put(&decl, "declare module 'pm_o5_resync';\n");
        let unrelated = root.join("healthy.ts");
        put(&unrelated, "export const next = 1;\n");
        send.send(Ok(Event::new(EventKind::Any).add_path(unrelated)))
            .unwrap();
        let after = resolved_at(2);
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap().unwrap();
        assert!(before.is_some_and(|count| count > 0));
        assert_eq!(after, Some(0));
        drop(reader);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
