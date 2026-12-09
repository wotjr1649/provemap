//! Change detection (docs/architecture.md §4): `notify` events as hints, provemap's own debounce, and stat sweeps at
//! startup, every 10 s, on watcher overflow and when git `HEAD` changes.

pub(crate) mod budget;
mod ingress;

use crate::confine::{ReadError, Root, fold_case};
use crate::discover::{Admission, Rules, ambient_source, package_cache, refusal_of};
use crate::index::{AttemptOptions, Extractor, Indexer};
use crate::store::{self, StoreError};
use budget::Payload;
use ingress::Batch;
pub use ingress::{EventSender, Events, event_channel};
use notify::{RecursiveMode, Watcher};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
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
    watch_ready(ix, timing, stop, || {})
}

/// Calls `ready` once the startup recovery commits. A server must await this before serving cached data.
pub fn watch_ready<E: Extractor>(
    ix: &mut Indexer<E>,
    timing: &Timing,
    stop: &AtomicBool,
    ready: impl FnOnce(),
) -> store::Result<()> {
    let (tx, rx) = event_channel();
    let watcher = notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })
    .map_err(std::io::Error::other)?;
    watch_with(ix, rx, timing, stop, watcher, ready)
}

fn watch_with<E: Extractor>(
    ix: &mut Indexer<E>,
    rx: Events,
    timing: &Timing,
    stop: &AtomicBool,
    mut watcher: impl Watcher,
    ready: impl FnOnce(),
) -> store::Result<()> {
    let root = ix.root().clone();
    let mut watches = Watches::default();
    let mut resync = move || watches.resync(&mut watcher, root.path(), Directory::probe);
    run_with(ix, rx, timing, stop, &mut resync, ready)
}

#[derive(Clone, Copy)]
struct Coverage {
    root_available: bool,
    root_replaced: bool,
    poll_root: bool,
    packages_current: bool,
}

impl Coverage {
    const INTACT: Self = Self {
        root_available: true,
        root_replaced: false,
        poll_root: false,
        packages_current: true,
    };
}

type DirectoryId = (u64, u128);

struct Directory {
    id: DirectoryId,
    #[cfg(windows)]
    _handle: std::fs::File,
}

impl Directory {
    fn probe(path: &Path) -> io::Result<Option<Self>> {
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !meta.is_dir() || refusal_of(&meta).is_some() {
            return Ok(None);
        }
        Self::identify(path, &meta).map(Some)
    }

    #[cfg(windows)]
    fn identify(path: &Path, _: &std::fs::Metadata) -> io::Result<Self> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
            FILE_LIST_DIRECTORY, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
            GetFileInformationByHandleEx,
        };
        // Keep checked components in place while notify opens the directory by path.
        let handle = std::fs::File::options()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = handle.metadata()?;
        if !meta.is_dir() || refusal_of(&meta).is_some() {
            return Err(io::Error::other(
                "watch directory changed during its safety check",
            ));
        }
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the handle is open and `info` is writable storage for FileIdInfo.
        if unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            id: (
                info.VolumeSerialNumber,
                u128::from_ne_bytes(info.FileId.Identifier),
            ),
            _handle: handle,
        })
    }

    #[cfg(not(windows))]
    fn identify(_: &Path, meta: &std::fs::Metadata) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            id: (meta.dev(), meta.ino().into()),
        })
    }
}

#[derive(Default)]
struct Watches {
    identities: BTreeMap<PathBuf, DirectoryId>,
    retiring: BTreeSet<PathBuf>,
    started: bool,
}

#[derive(PartialEq, Eq)]
enum Registration {
    Kept,
    Installed,
    Unavailable,
}

fn retire(watcher: &mut impl Watcher, path: &Path) -> bool {
    match watcher.unwatch(path) {
        Ok(()) => true,
        Err(error) => matches!(error.kind, notify::ErrorKind::WatchNotFound),
    }
}

impl Watches {
    fn resync(
        &mut self,
        watcher: &mut impl Watcher,
        root: &Path,
        mut probe: impl FnMut(&Path) -> io::Result<Option<Directory>>,
    ) -> Coverage {
        let mut coverage = Coverage {
            root_available: false,
            ..Coverage::INTACT
        };
        self.retiring.retain(|path| !retire(watcher, path));
        if !self.retiring.is_empty() {
            return coverage;
        }
        let registered = watcher.watched_paths().unwrap_or_default();
        let mut previous = std::mem::take(&mut self.identities);
        let mut ancestors = root.ancestors().collect::<Vec<_>>();
        let mut checked = Vec::with_capacity(ancestors.len());
        while let Some(path) = ancestors.pop() {
            let Ok(Some(dir)) = probe(path) else {
                break; // descendants can only be probed while their ancestors stay in place
            };
            let mode = if path == root {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            let mut ensure = |path: &Path, dir: &Directory, mode| {
                let old = previous.remove(path);
                let live = registered.iter().find(|entry| entry.path == path);
                let status = if old == Some(dir.id)
                    && live.is_some_and(|entry| entry.recursive_mode == mode)
                {
                    Registration::Kept
                } else if (old.is_some() || live.is_some()) && !retire(watcher, path) {
                    self.retiring.insert(path.to_path_buf());
                    Registration::Unavailable
                } else if watcher.watch(path, mode).is_ok() {
                    Registration::Installed
                } else {
                    Registration::Unavailable
                };
                if status != Registration::Unavailable {
                    self.identities.insert(path.to_path_buf(), dir.id);
                }
                status
            };
            let status = ensure(path, &dir, mode);
            if path == root {
                coverage.root_available = true;
                coverage.poll_root = status == Registration::Unavailable;
                coverage.root_replaced = self.started && status == Registration::Installed;
                coverage.packages_current &= status == Registration::Kept;
            } else {
                coverage.packages_current &= status == Registration::Kept;
                let packages = path.join("node_modules");
                coverage.packages_current &= match probe(&packages) {
                    Ok(Some(dir)) => {
                        ensure(&packages, &dir, RecursiveMode::Recursive) == Registration::Kept
                    }
                    Ok(None) => true,
                    Err(_) => false,
                };
            }
            checked.push(dir);
        }
        self.started = true;
        for path in previous.keys() {
            if !retire(watcher, path) {
                self.retiring.insert(path.clone());
            }
            coverage.packages_current = false;
        }
        coverage.root_available &= self.retiring.is_empty();
        coverage
    }
}

/// The loop of [watch], fed by any producer using the same bounded ingress.
pub fn run<E: Extractor>(
    ix: &mut Indexer<E>,
    events: Events,
    timing: &Timing,
    stop: &AtomicBool,
) -> store::Result<()> {
    run_ready(ix, events, timing, stop, || {})
}

/// Synthetic or native events use the same startup-ready barrier.
pub fn run_ready<E: Extractor>(
    ix: &mut Indexer<E>,
    events: Events,
    timing: &Timing,
    stop: &AtomicBool,
    ready: impl FnOnce(),
) -> store::Result<()> {
    run_with(ix, events, timing, stop, &mut || Coverage::INTACT, ready)
}

/// Reserve the entire batch before classification. One path is classified at a time, with headroom
/// for its normalized result, folded names, and confined path/rule probes.
fn batch_fits(pending: &Pending, batch: &Batch, root: &Root) -> bool {
    let mut payload = Payload::default();
    let named = pending.paths.len() + batch.paths.len();
    let bytes = pending.paths.iter().map(String::capacity).sum::<usize>()
        + batch
            .paths
            .iter()
            .map(|p| p.as_os_str().as_encoded_bytes().len())
            .sum::<usize>();
    let root_bytes = root.path().as_os_str().as_encoded_bytes().len();
    // Reserve the largest folded identity used while registering any of the retained paths.
    payload.add(named, bytes)
        && payload.add(1, 6 * ingress::BYTES)
        && batch
            .paths
            .iter()
            .all(|p| payload.reserve_probe(p.as_os_str().as_encoded_bytes(), root_bytes))
}

fn absorb_batch(
    pending: &mut Pending,
    batch: Batch,
    root: &Root,
    rules: &mut Option<Rules<'_>>,
) -> Option<bool> {
    if !batch_fits(pending, &batch, root) {
        *pending = Pending::default();
        return None;
    }
    let mut admission_pending = false;
    for path in &batch.paths {
        let signal = match rules {
            Some(rules) => classify(root, rules, path, batch.modified),
            None => ancestor(root.path(), path, batch.modified),
        };
        if let Some(mut signal) = signal {
            if let Signal::Path(path) = &mut signal {
                *path = std::mem::take(path).into_boxed_str().into_string();
            }
            admission_pending |= signal == Signal::DiscoveryUnavailable;
            pending.add(signal, Instant::now());
        }
    }
    Some(admission_pending)
}

fn run_with<E: Extractor>(
    ix: &mut Indexer<E>,
    events: Events,
    timing: &Timing,
    stop: &AtomicBool,
    resync: &mut dyn FnMut() -> Coverage,
    ready: impl FnOnce(),
) -> store::Result<()> {
    let root = ix.root().clone();
    let mut ready = Some(ready);
    let mut rules = None;
    let mut next_sweep = Instant::now();
    let mut pending = Pending::default();
    let mut lost = true; // The former producer's latch is process-local; every startup reconciles from bytes.
    let mut recovering = false;
    let mut awaiting_root = false;
    let mut immediate = false;
    let mut packages_current = true;
    let mut blocked_until = None;
    while !stop.load(Ordering::Relaxed) {
        if events.take_loss() {
            lost = true;
            pending = Pending::default();
        }
        let now = Instant::now();
        let blocked = blocked_until.is_some_and(|deadline| now < deadline);
        if !blocked {
            blocked_until = None;
            if lost {
                match ix.writer().mark_watch_loss() {
                    Ok(()) => {
                        lost = false;
                        immediate |= !recovering
                            || awaiting_root && ix.writer().progress()?.rehash_owed.is_none();
                        recovering = true;
                    }
                    Err(error) if error.is_busy() => {
                        ix.writer().confirm_cleanup()?;
                        blocked_until = Some(next_sweep.max(now + timing.sweep_every));
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let periodic = now >= next_sweep;
            if immediate || periodic || pending.due(timing).is_some_and(|due| now >= due) {
                if periodic {
                    next_sweep = now + timing.sweep_every;
                }
                let coverage = resync();
                packages_current &= coverage.packages_current;
                if !recovering
                    && (!coverage.root_available
                        || coverage.root_replaced
                        || (periodic && coverage.poll_root))
                {
                    lost = true;
                    pending = Pending::default();
                    continue;
                }
                let recovery = recovering && (immediate || periodic);
                immediate = false;
                if !coverage.root_available {
                    awaiting_root = true;
                    rules = None;
                    pending = Pending::default();
                    match ix.discovery_pending() {
                        Err(error) if error.is_busy() => ix.writer().confirm_cleanup()?,
                        result => result?,
                    }
                    continue;
                }
                awaiting_root = false;
                match ix.writer().register_watch(&pending.paths) {
                    Ok(true) => {}
                    Ok(false) => {
                        immediate = !recovering || recovery;
                        recovering = true;
                        pending = Pending::default();
                        continue;
                    }
                    Err(error) if error.is_busy() => {
                        ix.writer().confirm_cleanup()?;
                        blocked_until = Some(next_sweep);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
                let work = std::mem::take(&mut pending);
                let (sweep, head, packages) = (work.sweep, work.head, work.packages);
                let watch_paths = !work.paths.is_empty();
                drop(work);
                if packages || recovery {
                    ix.packages_changed();
                }
                let mut cut_loss = false;
                let result = ix.run_attempt(
                    &[],
                    AttemptOptions {
                        sweep: periodic || sweep || recovery,
                        retry_head: recovery || (!recovering && (periodic || head)),
                        force_hash: recovery,
                        recovery,
                        watch_paths,
                        watch_cut: Some(&mut || {
                            cut_loss = events.take_loss();
                            cut_loss
                        }),
                    },
                    &mut || std::mem::replace(&mut packages_current, true),
                );
                rules = Some(Rules::for_watch(&root));
                match result {
                    Ok(report) => {
                        if cut_loss {
                            immediate = !recovering;
                            recovering = true;
                        } else if recovery && !report.discovery_pending {
                            recovering = false;
                            if let Some(ready) = ready.take() {
                                ready();
                            }
                        }
                    }
                    Err(error) if error.is_busy() => {
                        if cut_loss {
                            lost = true;
                            blocked_until = Some(next_sweep);
                        }
                    }
                    Err(StoreError::WatchPayload) => lost = true,
                    Err(error) => return Err(error),
                }
                continue;
            }
        }

        let wake = blocked_until
            .unwrap_or_else(|| pending.due(timing).unwrap_or(next_sweep).min(next_sweep));
        match events.receive(wake.min(now + STOP_POLL).saturating_duration_since(now)) {
            Ok(batch) => match absorb_batch(&mut pending, batch, &root, &mut rules) {
                None => lost = true,
                Some(true) => {
                    ix.observe_discovery_pending();
                    if !blocked && !lost {
                        match ix.discovery_pending() {
                            Err(error) if error.is_busy() => {}
                            result => result?,
                        }
                    }
                }
                Some(false) => {}
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(StoreError::Invalid("the watcher stopped".into()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Reader, Writer, completion};
    use crate::typescript::TypeScript;
    use notify::{Event, EventKind};

    #[test]
    fn consumer_reserves_normalization_for_the_entire_rename_or_discards_its_watch_debt() {
        use notify::event::{ModifyKind, RenameMode};
        let directory =
            std::env::temp_dir().join(format!("provemap-consumer-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let root = Root::new(&directory).unwrap();
        let mut rules = Some(Rules::new(&root));
        let (send, events) = event_channel();
        let rename = || {
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(root.path().join("전.toy"))
                .add_path(root.path().join("후.toy"))
        };
        let mut pending = Pending::default();
        send.send(Ok(rename())).unwrap();
        let batch = events.receive(Duration::ZERO).unwrap();
        assert_eq!(
            absorb_batch(&mut pending, batch, &root, &mut rules),
            Some(false)
        );
        assert_eq!(
            pending.paths,
            BTreeSet::from(["전.toy".into(), "후.toy".into()])
        );
        assert!(
            pending
                .paths
                .iter()
                .all(|path| path.capacity() == path.len())
        );

        for n in 0..crate::store::queue::MAX_PATHS - 2 {
            pending.add(Signal::Path(format!("p{n}.toy")), Instant::now());
        }
        send.send(Ok(rename())).unwrap();
        let batch = events.receive(Duration::ZERO).unwrap();
        assert_eq!(absorb_batch(&mut pending, batch, &root, &mut rules), None);
        assert!(pending.paths.is_empty());

        pending.add(
            Signal::Path("z".repeat(crate::store::queue::MAX_BYTES - 128)),
            Instant::now(),
        );
        send.send(Ok(rename())).unwrap();
        let batch = events.receive(Duration::ZERO).unwrap();
        assert_eq!(absorb_batch(&mut pending, batch, &root, &mut rules), None);
        assert!(pending.is_empty());
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn loss_after_the_final_sample_reaches_the_next_snapshot_without_mixing_transactions() {
        let base = std::env::temp_dir().join(format!("provemap-cut-window-{}", std::process::id()));
        let mut writer = Writer::open(&base).unwrap().unwrap();
        writer.mark_watch_loss().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.set_meta("full_sweep_seen", "true").unwrap();
        let (send, events) = event_channel();
        tx.publish_with(|conn| {
            assert!(!events.take_loss());
            crate::store::queue::set_recovery(conn, false)?;
            // A producer can publish loss after the final sample, before the transaction commits.
            send.send(Err(notify::Error::generic("after sample")))
                .unwrap();
            Ok(())
        })
        .unwrap();

        let mut reader = Reader::open(&base).unwrap();
        let ready = reader
            .read(|conn| {
                let before = completion(conn)?;
                assert_eq!(before.index_state(), "ready");
                assert!(events.take_loss());
                writer.mark_watch_loss()?;
                assert_eq!(completion(conn)?, before);
                Ok(before)
            })
            .unwrap();
        let pending = reader.read(completion).unwrap();
        assert_eq!(ready.graph_version, pending.graph_version);
        assert_eq!(pending.value.queued_count, 0);
        assert!(pending.value.discovery_pending);
        drop(reader);
        drop(writer);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(windows)]
    mod coverage {
        use super::*;
        use std::collections::BTreeMap;
        use std::path::PathBuf;
        use std::sync::{Arc, Mutex};

        type ActiveWatches = Arc<Mutex<BTreeMap<PathBuf, RecursiveMode>>>;

        struct WatchBackend {
            active: ActiveWatches,
            reject_once: Option<PathBuf>,
            reject_unwatch: Option<PathBuf>,
        }

        impl Watcher for WatchBackend {
            fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
                unreachable!()
            }

            fn kind() -> notify::WatcherKind {
                notify::WatcherKind::ReadDirectoryChangesWatcher
            }

            fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
                if self.reject_once.as_deref() == Some(path) {
                    self.reject_once = None;
                    return Err(notify::Error::generic(
                        "injected watch registration failure",
                    ));
                }
                self.active.lock().unwrap().insert(path.into(), mode);
                Ok(())
            }

            fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
                if self.reject_unwatch.as_deref() == Some(path) {
                    return Err(notify::Error::generic("injected unwatch failure"));
                }
                self.active.lock().unwrap().remove(path);
                Ok(())
            }

            fn watched_paths(&self) -> notify::Result<Vec<notify::WatchedPath>> {
                Ok(self
                    .active
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(path, mode)| notify::WatchedPath::new(path.clone(), *mode))
                    .collect())
            }
        }

        #[test]
        fn watch_does_not_probe_descendants_of_an_unpinned_ancestor() {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            };

            check_recovery("unpinned", |root, data, active, events| {
                let parent = root.parent().unwrap();
                let mut watches = Watches::default();
                let mut backend = WatchBackend {
                    active: ActiveWatches::default(),
                    reject_once: None,
                    reject_unwatch: None,
                };
                assert!(
                    watches
                        .resync(&mut backend, root, Directory::probe)
                        .root_available
                );
                let source = root.join("old.toy");
                let mtime = std::fs::metadata(&source).unwrap().modified().unwrap();
                let mut reader = Reader::open(data).unwrap();
                let before = reader.read(store::dump).unwrap();
                std::fs::write(&source, "def new\n").unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(&source)
                    .unwrap()
                    .set_modified(mtime)
                    .unwrap();

                let delete_handle = std::fs::File::options()
                    .access_mode(DELETE)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                    .open(parent)
                    .unwrap();
                let mut probed_below = Vec::new();
                let coverage = watches.resync(&mut backend, root, |path| {
                    if path != parent && path.starts_with(parent) {
                        probed_below.push(path.to_path_buf());
                    }
                    Directory::probe(path)
                });
                assert!(probed_below.is_empty(), "probed: {probed_below:?}");
                assert!(!coverage.root_available);
                assert!(
                    !backend
                        .active
                        .lock()
                        .unwrap()
                        .keys()
                        .any(|p| p.starts_with(parent))
                );

                events
                    .send(Err(notify::Error::generic("watch terminated")))
                    .unwrap();
                wait_for_root_unavailable(data);
                assert_eq!(reader.read(store::dump).unwrap(), before);
                assert!(!active.lock().unwrap().keys().any(|p| p.starts_with(parent)));
                drop(delete_handle);
                events
                    .send(Err(notify::Error::generic("watch retry")))
                    .unwrap();
                wait_for(data, |answer| {
                    answer.graph_version > before.graph_version
                        && answer.value.index_state() == "ready"
                });
                let full = parent.parent().unwrap().join("full");
                let writer = Writer::open(&full).unwrap().unwrap();
                Indexer::new(Root::new(root).unwrap(), writer, crate::toy::Toy)
                    .sweep()
                    .unwrap();
                assert_eq!(
                    reader.read(store::dump).unwrap().value,
                    Reader::open(&full)
                        .unwrap()
                        .read(store::dump)
                        .unwrap()
                        .value
                );
            });
        }

        #[test]
        fn watch_does_not_publish_while_retiring_a_watch_fails() {
            check_recovery("unwatch", |root, _, _, _| {
                let mut watches = Watches::default();
                let mut backend = WatchBackend {
                    active: ActiveWatches::default(),
                    reject_once: None,
                    reject_unwatch: None,
                };
                assert!(
                    watches
                        .resync(&mut backend, root, Directory::probe)
                        .root_available
                );
                let package = root.parent().unwrap().join("node_modules");
                backend.reject_unwatch = Some(package.clone());
                std::fs::remove_dir(&package).unwrap();
                assert!(
                    !watches
                        .resync(&mut backend, root, Directory::probe)
                        .root_available
                );
                assert!(
                    !watches
                        .resync(&mut backend, root, Directory::probe)
                        .root_available
                );
                backend.reject_unwatch = None;
                assert!(
                    watches
                        .resync(&mut backend, root, Directory::probe)
                        .root_available
                );
                assert!(!backend.active.lock().unwrap().contains_key(&package));
            });
        }

        #[test]
        fn checked_directory_cannot_be_replaced_during_registration() {
            let base =
                std::env::temp_dir().join(format!("provemap-o5-watch-pin-{}", std::process::id()));
            let (path, moved) = (base.join("path"), base.join("moved"));
            std::fs::create_dir_all(&path).unwrap();
            let checked = Directory::probe(&path).unwrap().unwrap();
            let rename = std::fs::rename(&path, &moved);
            drop(checked);
            if rename.is_err() {
                std::fs::rename(&path, &moved).unwrap();
            }
            std::fs::remove_dir_all(&base).unwrap();
            assert_eq!(rename.unwrap_err().raw_os_error(), Some(32));
        }

        #[test]
        fn watch_retries_failed_ancestors_and_reinstalls_terminated_watches() {
            check_recovery("terminated", |root, data, active, events| {
                let parent = root.parent().unwrap();
                let ancestor = parent.parent().unwrap();
                let packages = parent.join("node_modules");
                {
                    let mut active = active.lock().unwrap();
                    assert_eq!(active.remove(root), Some(RecursiveMode::Recursive));
                    assert_eq!(active.remove(&packages), Some(RecursiveMode::Recursive));
                    assert_eq!(active.remove(ancestor), Some(RecursiveMode::NonRecursive));
                    assert!(!active.contains_key(parent));
                }
                std::fs::write(root.join("next.toy"), "def next\n").unwrap();
                events
                    .send(Err(notify::Error::generic("watch terminated")))
                    .unwrap();
                wait_for(data, |answer| answer.graph_version >= 2);
                let active = active.lock().unwrap();
                assert_eq!(active.get(root), Some(&RecursiveMode::Recursive));
                assert_eq!(active.get(parent), Some(&RecursiveMode::NonRecursive));
                assert_eq!(active.get(ancestor), Some(&RecursiveMode::NonRecursive));
                assert_eq!(active.get(&packages), Some(&RecursiveMode::Recursive));
            });
        }

        #[test]
        fn watch_drops_replaced_ancestor_junction_and_paths_under_it() {
            check_recovery("junction", |root, data, active, events| {
                let parent = root.parent().unwrap();
                let base = parent.parent().unwrap();
                let moved = base.join("moved");
                std::fs::rename(parent, &moved).unwrap();
                let output = std::process::Command::new("cmd")
                    .args(["/c", "mklink", "/J"])
                    .arg(parent)
                    .arg(&moved)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
                events
                    .send(Err(notify::Error::generic("watch terminated")))
                    .unwrap();
                let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    wait_for_root_unavailable(data);
                    assert!(!active.lock().unwrap().keys().any(|p| p.starts_with(parent)));
                }));
                std::fs::remove_dir(parent).unwrap();
                if let Err(panic) = check {
                    std::panic::resume_unwind(panic);
                }
            });
        }

        fn check_recovery(
            case: &str,
            check: impl FnOnce(&Path, &Path, &ActiveWatches, &EventSender),
        ) {
            let base = std::env::temp_dir()
                .join(format!("provemap-o5-watch-{case}-{}", std::process::id()));
            let (root, data) = (base.join("parent/root"), base.join("data"));
            let parent = root.parent().unwrap();
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(parent.join("node_modules")).unwrap();
            std::fs::write(root.join("old.toy"), "def old\n").unwrap();
            let root = Root::new(&root).unwrap();
            let writer = Writer::open(&data).unwrap().unwrap();
            let active = ActiveWatches::default();
            let watcher = WatchBackend {
                active: active.clone(),
                reject_once: (case == "terminated")
                    .then(|| root.path().parent().unwrap().to_path_buf()),
                reject_unwatch: None,
            };
            let mut ix = Indexer::new(root.clone(), writer, crate::toy::Toy);
            let (send, events) = event_channel();
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let worker = std::thread::spawn(move || {
                let timing = Timing {
                    quiet: Duration::ZERO,
                    sweep_every: Duration::from_secs(60),
                    ..Timing::default()
                };
                watch_with(&mut ix, events, &timing, &worker_stop, watcher, || {})
            });
            let checks = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                wait_for(&data, |answer| answer.value.index_state() == "ready");
                check(root.path(), &data, &active, &send);
            }));
            stop.store(true, Ordering::Relaxed);
            worker.join().unwrap().unwrap();
            if let Err(panic) = checks {
                std::panic::resume_unwind(panic);
            }
            std::fs::remove_dir_all(&base).unwrap();
        }

        fn wait_for(data: &Path, done: impl Fn(&store::Answer<store::Completion>) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut reader = Reader::open(data).unwrap();
            loop {
                if done(&reader.read(completion).unwrap()) {
                    return;
                }
                assert!(Instant::now() < deadline, "coverage did not recover");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn wait_for_root_unavailable(data: &Path) {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut reader = Reader::open(data).unwrap();
            loop {
                let answer = reader
                    .read(|conn| {
                        let unavailable: bool = conn.query_row(
                            "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'discovery_pending')",
                            [],
                            |row| row.get(0),
                        )?;
                        Ok((unavailable, completion(conn)?.discovery_pending))
                    })
                    .unwrap();
                if answer.value.0 {
                    assert!(answer.value.1);
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "root unavailability did not reach readers"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn o5_watch_resyncs_when_a_missed_head_event_promotes_an_ordinary_edit() {
        assert_ambient_scan_refreshed("promoted", false, |_| false);
    }

    #[test]
    fn o5_watch_refreshes_packages_when_recursive_coverage_is_established() {
        let mut watcher = notify::recommended_watcher(|_: notify::Result<Event>| {}).unwrap();
        let mut watches = Watches::default();
        let mut first = true;
        assert_ambient_scan_refreshed("watch-established", false, move |root| {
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
            let coverage = watches.resync(&mut watcher, root.path(), Directory::probe);
            assert!(
                watcher
                    .watched_paths()
                    .unwrap()
                    .iter()
                    .any(|watch| watch.path == want)
            );
            coverage.packages_current
        });
    }

    #[test]
    fn o5_watch_refreshes_packages_when_a_probe_fails_before_a_readable_sweep() {
        let mut watcher = notify::recommended_watcher(|_: notify::Result<Event>| {}).unwrap();
        let mut watches = Watches::default();
        let mut first = true;
        assert_ambient_scan_refreshed("unavailable-probe", false, move |root| {
            let fail = !std::mem::take(&mut first);
            let packages = root.path().parent().unwrap().join("node_modules");
            watches
                .resync(&mut watcher, root.path(), |path| {
                    if fail && path == packages {
                        Err(io::ErrorKind::PermissionDenied.into())
                    } else {
                        Directory::probe(path)
                    }
                })
                .packages_current
        });
    }

    #[test]
    fn recovery_preserves_periodic_ancestor_package_polling_without_events() {
        assert_ambient_scan_refreshed("ancestor-poll", true, |_| false);
    }

    fn assert_ambient_scan_refreshed(
        case: &str,
        polling: bool,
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
        // Native events use the registered root even when TEMP uses an 8.3 alias.
        let unrelated = watched_root.path().join("healthy.ts");
        let (send, events) = event_channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = std::thread::spawn(move || {
            let timing = Timing {
                quick: Duration::ZERO,
                sweep_every: if polling {
                    Duration::from_millis(250)
                } else {
                    Duration::from_secs(60)
                },
                ..Timing::default()
            };
            run_with(
                &mut ix,
                events,
                &timing,
                &worker_stop,
                &mut || Coverage {
                    packages_current: resync(&watched_root),
                    ..Coverage::INTACT
                },
                || {},
            )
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
        if !polling {
            put(&head, "new\n");
        }
        put(&decl, "declare module 'pm_o5_resync';\n");
        put(&unrelated, "export const next = 1;\n");
        if !polling {
            send.send(Ok(Event::new(EventKind::Any).add_path(unrelated)))
                .unwrap();
        }
        let after = resolved_at(2);
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap().unwrap();
        assert!(before.is_some_and(|count| count > 0));
        assert_eq!(after, Some(0));
        drop(reader);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
