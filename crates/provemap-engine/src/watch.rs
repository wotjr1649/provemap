//! Change detection (docs/architecture.md §4): `notify` events as hints, provemap's own debounce, and stat sweeps at
//! startup, every 10 s, on watcher overflow and when git `HEAD` changes.

pub(crate) mod budget;
mod ingress;
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(crate) use native::file_id_info;
#[cfg(all(test, windows))]
pub(crate) use native::open_for_identity;
#[cfg(all(test, windows))]
pub(crate) mod a1_matrix;
#[cfg(all(test, windows))]
pub(crate) mod identity_tests;
#[cfg(test)]
pub(crate) mod loss_provenance;
#[cfg(test)]
pub(crate) mod progress;
#[cfg(all(test, windows))]
pub(crate) mod revision15_tests;
#[cfg(test)]
pub(crate) mod trace;
#[cfg(all(test, windows))]
mod wal_w1_tests;

use crate::confine::{ReadError, Root, check_rel, fold_case};
use crate::discover::{Admission, Rules, ambient_source, package_cache, refusal_of};
use crate::index::{AttemptOptions, Extractor, Indexer, absence};
use crate::store::native::{Endpoint, Kind, NativeId, Role};
use crate::store::{self, BackendCause, StoreError};
use budget::Payload;
use ingress::Batch;
pub use ingress::{EventSender, Events, event_channel};
use notify::{EventKind, RecursiveMode, Watcher};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

/// How often the loop looks at its stop flag while it waits.
const STOP_POLL: Duration = Duration::from_millis(100);

fn loss_retry_at(now: Instant, next_sweep: Instant, sweep_every: Duration) -> Instant {
    if next_sweep > now {
        next_sweep
    } else {
        now + sweep_every
    }
}

fn finish_sweep(deadline: &mut Instant, interval: Duration, periodic: bool, recovery: bool) {
    let finished = Instant::now();
    if periodic || (recovery && *deadline <= finished) {
        *deadline = finished + interval;
    }
}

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
    /// An old path whose membership only a stat reconciliation proves (stat health).
    Stat,
}

/// The work collected since the last commit.
#[derive(Debug, Default)]
pub struct Pending {
    pub paths: BTreeSet<String>,
    pub head: bool,
    pub sweep: bool,
    pub packages: bool,
    /// Old paths whose membership a stat reconciliation proves: the batch transfers stat health before publication.
    pub stat: bool,
    /// The native duties of `paths` (plan v3 §2.5): each path with the registration and endpoint its record carried,
    /// registered as native debt in the same transaction as the WATCH paths.
    native: Vec<(String, store::native::Registration, Endpoint)>,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Pending {
    pub fn add(&mut self, signal: Signal, now: Instant) {
        #[cfg(test)]
        if !matches!(signal, Signal::Path(_) | Signal::Head) {
            crate::index::absence::diag(|| format!("pending signal {signal:?}"));
        }
        match signal {
            Signal::Path(p) => {
                self.paths.insert(p);
            }
            Signal::Head => self.head = true,
            Signal::Sweep => self.sweep = true,
            Signal::Packages => (self.sweep, self.packages) = (true, true),
            Signal::DiscoveryUnavailable => self.sweep = true,
            Signal::Stat => self.stat = true,
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// When the pending work is committed: `quick` after the last event while it is at most `few` paths and no
    /// sweep or `HEAD` change, else `quiet`; at most `max_delay` after the first event.
    pub fn due(&self, timing: &Timing) -> Option<Instant> {
        let few = self.paths.len() <= timing.few
            && !(self.head || self.sweep || self.packages || self.stat);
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
    classify_relative(root, rules, rel, modified)
}

fn classify_relative(
    root: &Root,
    rules: &mut Rules<'_>,
    rel: String,
    modified: bool,
) -> Option<Signal> {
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
    // These spellings can affect a walk or package scan.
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
    let producer = Producer::start(ix.root().path(), tx)?;
    watch_producer(ix, rx, timing, stop, producer, ready)
}

fn name_only(tx: EventSender) -> notify::Result<notify::RecommendedWatcher> {
    notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })
}

#[cfg(test)]
fn watch_with<E: Extractor, W: Watcher>(
    ix: &mut Indexer<E>,
    rx: Events,
    timing: &Timing,
    stop: &AtomicBool,
    watcher: W,
    ready: impl FnOnce(),
) -> store::Result<()> {
    let producer = Producer::notify(ix.root().path(), watcher);
    watch_producer(ix, rx, timing, stop, producer, ready)
}

/// Runs the loop, then always stops the producer. A teardown failure is reported with the loop's own error, after
/// an attempt to persist the watch loss (§4).
fn watch_producer<E: Extractor, W: Watcher>(
    ix: &mut Indexer<E>,
    rx: Events,
    timing: &Timing,
    stop: &AtomicBool,
    mut producer: Producer<W>,
    ready: impl FnOnce(),
) -> store::Result<()> {
    let result = run_with(ix, rx, timing, stop, &mut producer, ready);
    match producer.shutdown(Instant::now() + DRAIN) {
        Ok(()) => result,
        Err(cause) => {
            let marker = ix.writer().mark_watch_loss().err();
            Err(StoreError::WatchBackend(Box::new(
                store::WatchBackendError::new(cause, result.err(), marker),
            )))
        }
    }
}

/// The single monotonic deadline a producer's teardown has to prove every owned read drained.
const DRAIN: Duration = Duration::from_secs(2);

/// What the loop needs from the producer feeding its ingress.
trait Backend {
    /// Reconciles the registrations with the directories on disk.
    fn resync(&mut self) -> Coverage;
    /// A failure the producer cannot recover from; it stays until a completed handoff. Reading it changes nothing.
    fn poll_fatal(&self) -> Option<Fatal> {
        None
    }
    /// Replaces a failed producer with the name-only one for the rest of the session.
    fn handoff(&mut self) -> Result<(), BackendCause> {
        unreachable!("only a native producer reports a fatal status")
    }
    /// Whether the native adapter, admitted for this root, is the active producer.
    fn native(&self) -> bool {
        false
    }
    /// The live registration of the watched root (A1 L_A), when the native adapter is the active producer.
    fn live_registration(&self, _root: &Path) -> Option<crate::store::native::Registration> {
        None
    }
}

/// Why a producer asked to be replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum Fatal {
    /// A registration or read reported that its volume cannot give identities.
    Unsupported,
    /// A read failed with this OS error, or could not be re-armed.
    Failed(u32),
    /// The registration generation counter cannot advance.
    GenerationOverflow,
    /// The completion-port worker panicked; none of its requests is proven drained.
    WorkerPanicked,
}

impl<F: FnMut() -> Coverage> Backend for F {
    fn resync(&mut self) -> Coverage {
        self()
    }
}

/// The producer of one watch session: notify, or (Windows) the native adapter until it hands off to notify.
struct Producer<W> {
    root: PathBuf,
    watches: Watches,
    active: Active<W>,
}

enum Active<W> {
    Notify(W),
    #[cfg(windows)]
    Native(
        Box<native::NativeWatcher>,
        fn(EventSender) -> notify::Result<W>,
    ),
    /// A failed handoff left no producer.
    #[cfg_attr(not(windows), allow(dead_code))]
    Stopped,
}

impl<W: Watcher> Producer<W> {
    fn notify(root: &Path, watcher: W) -> Self {
        Self {
            root: root.to_path_buf(),
            watches: Watches::default(),
            active: Active::Notify(watcher),
        }
    }

    /// Stops the producer. Notify's watcher is dropped; the native adapter proves its reads drained.
    fn shutdown(&mut self, deadline: Instant) -> Result<(), BackendCause> {
        match std::mem::replace(&mut self.active, Active::Stopped) {
            #[cfg(windows)]
            Active::Native(mut native, replace) => {
                let result = native.shutdown(deadline);
                self.active = Active::Native(native, replace);
                result
            }
            _ => {
                let _ = deadline;
                Ok(())
            }
        }
    }
}

impl Producer<notify::RecommendedWatcher> {
    fn start(root: &Path, tx: EventSender) -> io::Result<Self> {
        #[cfg(windows)]
        return Self::start_with(root, tx, native::Hooks::default(), name_only);
        #[cfg(not(windows))]
        Ok(Self::notify(root, name_only(tx).map_err(io::Error::other)?))
    }
}

#[cfg(windows)]
impl<W: Watcher> Producer<W> {
    /// Starts the native adapter when the root's volume gives identities, else the name-only producer `replace`
    /// builds, which also replaces the adapter if it fails later.
    fn start_with(
        root: &Path,
        tx: EventSender,
        hooks: native::Hooks,
        replace: fn(EventSender) -> notify::Result<W>,
    ) -> io::Result<Self> {
        #[cfg(test)]
        let steps = hooks.steps.unwrap_or(native::Steps::OS);
        #[cfg(not(test))]
        let steps = native::Steps::OS;
        let admitted = native::open_for_identity(root).is_ok_and(|handle| {
            matches!(
                native::probe(&handle, &steps),
                native::Capability::Native(_)
            )
        });
        if admitted && let Ok(watcher) = native::NativeWatcher::start(tx.clone(), hooks) {
            return Ok(Self {
                root: root.to_path_buf(),
                watches: Watches::default(),
                active: Active::Native(Box::new(watcher), replace),
            });
        }
        Ok(Self::notify(root, replace(tx).map_err(io::Error::other)?))
    }

    #[cfg(test)]
    fn native_stats(&self) -> Option<std::sync::Arc<native::Stats>> {
        match &self.active {
            Active::Native(native, _) => Some(native.stats()),
            _ => None,
        }
    }

    #[cfg(test)]
    fn native_injector(&self) -> Option<native::Injector> {
        match &self.active {
            Active::Native(native, _) => Some(native.injector()),
            _ => None,
        }
    }
}

impl<W: Watcher> Backend for Producer<W> {
    fn native(&self) -> bool {
        #[cfg(windows)]
        return matches!(self.active, Active::Native(..));
        #[cfg(not(windows))]
        false
    }

    fn live_registration(&self, root: &Path) -> Option<crate::store::native::Registration> {
        match &self.active {
            #[cfg(windows)]
            Active::Native(native, _) => native.live_registration(root),
            _ => {
                let _ = root;
                None
            }
        }
    }

    fn poll_fatal(&self) -> Option<Fatal> {
        match &self.active {
            #[cfg(windows)]
            Active::Native(native, _) => native.fatal(),
            _ => None,
        }
    }

    /// Shuts the adapter down, then starts the name-only producer on the retained sender with empty registrations.
    /// Whatever fails, no producer is left running and the loss stays with the loop.
    fn handoff(&mut self) -> Result<(), BackendCause> {
        #[cfg(windows)]
        if let Active::Native(native, _) = &mut self.active {
            let drained = native.shutdown(Instant::now() + DRAIN);
            let Active::Native(mut native, replace) =
                std::mem::replace(&mut self.active, Active::Stopped)
            else {
                unreachable!()
            };
            drained?;
            let sender = native
                .take_sender()
                .expect("the adapter retains its sender");
            drop(native);
            let watcher = replace(sender)
                .map_err(|error| BackendCause::ReplacementFailed(io::Error::other(error)))?;
            self.active = Active::Notify(watcher);
            self.watches = Watches::default();
            return Ok(());
        }
        unreachable!("only a native producer reports a fatal status")
    }

    fn resync(&mut self) -> Coverage {
        match &mut self.active {
            Active::Notify(watcher) => self.watches.resync(watcher, &self.root, Directory::probe),
            #[cfg(windows)]
            Active::Native(native, _) => {
                self.watches
                    .resync(native.as_mut(), &self.root, Directory::probe)
            }
            Active::Stopped => Coverage {
                root_available: false,
                ..Coverage::INTACT
            },
        }
    }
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
    root_identity: Option<DirectoryId>,
    started: bool,
}

#[derive(PartialEq, Eq)]
enum Registration {
    Kept,
    Installed,
    Unavailable,
}

/// How `Watches` installs and retires registrations on a producer.
trait Registrar {
    /// Installs a registration for the checked directory `dir` at `path`.
    fn install(&mut self, path: &Path, dir: &Directory, mode: RecursiveMode) -> bool;
    /// Retires a registration; a registration the producer no longer has counts as retired.
    fn retire(&mut self, path: &Path) -> bool;
    fn registered(&self) -> Vec<notify::WatchedPath>;
}

impl<T: Watcher> Registrar for T {
    fn install(&mut self, path: &Path, _: &Directory, mode: RecursiveMode) -> bool {
        self.watch(path, mode).is_ok()
    }

    fn retire(&mut self, path: &Path) -> bool {
        retire(self, path)
    }

    fn registered(&self) -> Vec<notify::WatchedPath> {
        self.watched_paths().unwrap_or_default()
    }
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
        watcher: &mut impl Registrar,
        root: &Path,
        mut probe: impl FnMut(&Path) -> io::Result<Option<Directory>>,
    ) -> Coverage {
        let mut coverage = Coverage {
            root_available: false,
            ..Coverage::INTACT
        };
        self.retiring.retain(|path| !watcher.retire(path));
        if !self.retiring.is_empty() {
            return coverage;
        }
        let registered = watcher.registered();
        let mut previous = std::mem::take(&mut self.identities);
        let root_was_watched = previous.contains_key(root);
        let previous_root = self.root_identity.take();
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
                } else if (old.is_some() || live.is_some()) && !watcher.retire(path) {
                    self.retiring.insert(path.to_path_buf());
                    Registration::Unavailable
                } else if watcher.install(path, dir, mode) {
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
                coverage.root_replaced = self.started
                    && (previous_root != Some(dir.id)
                        || status == Registration::Installed
                        || (root_was_watched && coverage.poll_root));
                self.root_identity = Some(dir.id);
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
            if !watcher.retire(path) {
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

pub(crate) fn short_name_prefix(path: &[u8]) -> usize {
    if !cfg!(windows) {
        return 0;
    }
    let codepoints = |bytes: &[u8]| bytes.iter().filter(|&&b| b & 0xc0 != 0x80).count();
    let mut end = path.len();
    for name in path.rsplit(|b| *b == b'/' || *b == b'\\') {
        let mut fields = name.split(|b| *b == b'.');
        let stem = fields.next().unwrap_or_default();
        if !stem.is_empty()
            && codepoints(stem) <= 8
            && fields
                .next()
                .is_none_or(|ext| !ext.is_empty() && codepoints(ext) <= 3)
            && fields.next().is_none()
            && !name.iter().any(|b| matches!(b, b' ' | b':'))
        {
            return end;
        }
        end = end.saturating_sub(name.len() + 1);
    }
    0
}

fn resolve_watch_rel(root: &Root, rel: String) -> Option<String> {
    let end = short_name_prefix(rel.as_bytes());
    if end == 0 {
        return Some(rel);
    }
    // A suffix that cannot contain a short alias can be named even after deletion.
    let (prefix, suffix) = rel.split_at(end);
    let mut disk = root.disk_rel(prefix)?;
    if !suffix.is_empty() && !root.is_dir(&disk).is_ok_and(|dir| dir) {
        return None;
    }
    disk.push_str(suffix);
    check_rel(&disk).ok()?;
    Some(disk)
}

fn known_namespace_churn(rel: &str) -> bool {
    let mut names = rel.split('/');
    let first = names.next().unwrap_or_default();
    // No alias can change the depth of a path under the literal root .git or the
    // leading dot of the literal cache directory under the root's node_modules.
    (first.eq_ignore_ascii_case(".git") && names.nth(2).is_some())
        || (first.eq_ignore_ascii_case("node_modules") && names.next().is_some_and(package_cache))
}

/// The role a name-only event gives one of its paths (plan v3 §2.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameRole {
    Content,
    Target,
    Old,
    Unknown,
}

fn name_role(kind: &EventKind, index: usize, paths: usize) -> NameRole {
    use notify::event::{ModifyKind, RenameMode};
    match kind {
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            NameRole::Old
        }
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            NameRole::Target
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if paths == 2 => {
            [NameRole::Old, NameRole::Target][index]
        }
        EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Metadata(_)) => {
            NameRole::Content
        }
        _ => NameRole::Unknown,
    }
}

/// What a name-only path asks for: a signal (or nothing), or full recovery, `deferred` when the endpoint is ambiguous
/// control whose HEAD check waits for the failed-HEAD deadline.
enum Route {
    Signal(Option<Signal>),
    Full { deferred: bool },
}

/// Name-only endpoint classification (plan v3 §2.2): a spelling with any 8.3-shaped component may name another entry,
/// so its content or target duty is full recovery and its old path is stat work; control priority comes first.
fn name_only_route(
    root: &Root,
    rules: &mut Rules<'_>,
    rel: String,
    role: NameRole,
    modified: bool,
) -> Route {
    let mut parts = rel.split('/');
    let first = parts.next().unwrap_or_default();
    // Literal `.git` and `node_modules` spellings keep their lexical signals.
    if first.eq_ignore_ascii_case(".git")
        || rel
            .split('/')
            .any(|p| p.eq_ignore_ascii_case("node_modules"))
    {
        return Route::Signal(classify_relative(root, rules, rel, modified));
    }
    let alias = short_name_prefix(rel.as_bytes()) != 0;
    let rest: Vec<String> = parts.map(fold_case).collect();
    let control = matches!(
        rest.iter().map(String::as_str).collect::<Vec<_>>()[..],
        ["HEAD"] | ["INFO"] | ["INFO", "EXCLUDE"]
    );
    if role == NameRole::Old && control && short_name_prefix(first.as_bytes()) != 0 {
        return Route::Full { deferred: true };
    }
    match role {
        NameRole::Old if alias => Route::Signal(Some(Signal::Stat)),
        NameRole::Old if root.disk_rel(&rel).is_none() => {
            // A missing literal old path: admission still drops what it ignores; membership is stat work.
            Route::Signal(match classify_relative(root, rules, rel, modified) {
                Some(Signal::Path(_)) => Some(Signal::Stat),
                other => other,
            })
        }
        NameRole::Content if alias => {
            let dir = resolve_watch_rel(root, rel)
                .is_some_and(|disk| root.is_dir(&disk).is_ok_and(|d| d));
            if dir && modified {
                Route::Signal(None)
            } else {
                Route::Full { deferred: false }
            }
        }
        NameRole::Target | NameRole::Unknown if alias => Route::Full { deferred: false },
        _ => Route::Signal(classify_relative(root, rules, rel, modified)),
    }
}

/// Reserve the entire batch before classification. One path is classified at a time, with headroom
/// for its normalized result, folded names, and confined path/rule probes.
#[cfg(test)]
fn batch_fits(pending: &Pending, batch: &Batch, root: &Root) -> bool {
    batch_budget(pending, batch, root).is_some()
}

/// [batch_fits], returning what remains for the batch's native lookups.
fn batch_budget(pending: &Pending, batch: &Batch, root: &Root) -> Option<Payload> {
    let mut payload = Payload::default();
    let duty = size_of::<(String, store::native::Registration, Endpoint)>();
    let batch_bytes = batch
        .paths
        .iter()
        .map(|p| p.as_os_str().as_encoded_bytes().len())
        .sum::<usize>();
    // A native batch may retain one duty per path: its path copy and its tuple.
    let duties = if batch.native.is_some() {
        batch.paths.len()
    } else {
        0
    };
    let named = pending.paths.len() + pending.native.len() + batch.paths.len() + duties;
    let bytes = pending.paths.iter().map(String::capacity).sum::<usize>()
        + pending
            .native
            .iter()
            .map(|(p, ..)| p.capacity() + duty)
            .sum::<usize>()
        + batch_bytes
        + if duties == 0 {
            0
        } else {
            batch_bytes + duties * duty
        };
    let root_bytes = root.path().as_os_str().as_encoded_bytes().len();
    if !payload.add(named, bytes) {
        return None;
    }
    let expansion = |path: &Path| {
        let relative = path.strip_prefix(root.path()).unwrap_or(path);
        let bytes = relative.as_os_str().as_encoded_bytes();
        let end = short_name_prefix(bytes);
        if end != 0 {
            // disk_rel gets each component from WIN32_FIND_DATAW.cFileName (260 UTF-16 units).
            let components = bytes[..end].split(|b| *b == b'/' || *b == b'\\').count();
            components * (4 * 260 + 1) + bytes.len() - end
        } else {
            0
        }
    };
    let mut longest = ingress::BYTES.max(pending.paths.iter().map(String::len).max().unwrap_or(0));
    for path in &batch.paths {
        let expanded = expansion(path);
        if expanded != 0 && !payload.add(1, expanded) {
            return None;
        }
        longest = longest.max(expanded);
    }
    // Reserve the largest folded identity used while registering any retained path.
    (payload.add(1, 6 * longest)
        && batch.paths.iter().all(|path| {
            payload.reserve_probe_with_bound(
                path.as_os_str().as_encoded_bytes(),
                root_bytes,
                expansion(path),
            )
        }))
    .then_some(payload)
}

/// The identity of the object `path` names now, its parent directory's file ID and whether it is a directory, read
/// through metadata handles; `None` when either cannot be opened.
#[cfg(windows)]
fn object_identity(path: &Path) -> Option<(NativeId, [u8; 16], bool)> {
    let handle = native::open_for_identity(path).ok()?;
    let info = native::file_id_info(&handle).ok()?;
    let dir = handle.metadata().ok()?.is_dir();
    let parent = native::file_id_info(&native::open_for_identity(path.parent()?).ok()?).ok()?;
    let id = NativeId {
        volume: info.VolumeSerialNumber.to_le_bytes(),
        file_id: info.FileId.Identifier,
    };
    Some((id, parent.FileId.Identifier, dir))
}

#[cfg(not(windows))]
fn object_identity(_: &Path) -> Option<(NativeId, [u8; 16], bool)> {
    None
}

/// The consumer of a batch's identity evidence: the reserving lookup of the committed map, whether that map is
/// complete, and the budget left for the lookups' owned copies.
struct NativeConsumer<'a> {
    lookup: &'a mut dyn FnMut(NativeId, Payload) -> Option<Vec<String>>,
    map_valid: bool,
    payload: Payload,
}

impl NativeConsumer<'_> {
    /// The committed paths of `id` (at most two); each owned copy is charged after the lookup reserved it. `None` is
    /// budget pressure or an unreadable map.
    fn mapped(&mut self, id: NativeId) -> Option<Vec<String>> {
        let paths = (self.lookup)(id, self.payload)?;
        self.payload
            .add(paths.len(), paths.iter().map(String::len).sum())
            .then_some(paths)
    }
}

/// Native endpoint classification (plan v3 §2.2, native column): the signals one endpoint asks for and the path whose
/// verified read carries its content or target duty, or `Err(deferred)` for full recovery. A guard failure is full
/// recovery, which dominates.
fn native_route(
    root: &Root,
    rules: &mut Rules<'_>,
    rel: String,
    endpoint: &Endpoint,
    modified: bool,
    consumer: &mut NativeConsumer<'_>,
) -> Result<(Vec<Signal>, Option<String>), bool> {
    // Control priority: the literal `.git` keeps its lexical signals; an old HEAD takes the HEAD branch only under the
    // checked `.git` of the root, and a parent proved different is ordinary old work.
    if rel
        .split('/')
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(".git"))
    {
        let head = rel
            .split('/')
            .skip(1)
            .map(fold_case)
            .eq(["HEAD".to_string()]);
        if head && endpoint.role == Role::Old {
            return match object_identity(&root.path().join(".git")) {
                Some((git, _, true)) if git.volume == endpoint.id.volume => {
                    let signal = if git.file_id == endpoint.parent_id {
                        Signal::Head
                    } else {
                        Signal::Stat
                    };
                    Ok((vec![signal], None))
                }
                _ => Err(true),
            };
        }
        return Ok((
            classify_relative(root, rules, rel, modified)
                .into_iter()
                .collect(),
            None,
        ));
    }
    // An old HEAD under a short-shaped first component takes the HEAD branch only when that component resolves to the
    // checked `.git` with the record's parent ID; another directory is ordinary old work, anything unproved is deferred
    // full recovery (amendment :92-101).
    if endpoint.role == Role::Old {
        let mut names = rel.split('/');
        let first = names.next().unwrap_or_default();
        if names.map(fold_case).eq(["HEAD".to_string()]) && short_name_prefix(first.as_bytes()) != 0
        {
            let git = object_identity(&root.path().join(".git")).filter(|(_, _, dir)| *dir);
            match (root.disk_rel(first), git) {
                (Some(disk), Some((git, _, _))) if disk.eq_ignore_ascii_case(".git") => {
                    if git.volume != endpoint.id.volume {
                        return Err(true);
                    }
                    if git.file_id == endpoint.parent_id {
                        return Ok((vec![Signal::Head], None));
                    }
                }
                (Some(disk), Some((git, _, _))) => {
                    match object_identity(&root.path().join(&disk)) {
                        Some((other, _, _)) if other != git => {}
                        _ => return Err(true),
                    }
                }
                _ => return Err(true),
            }
        }
    }
    let resolved = resolve_watch_rel(root, rel);
    // The duty is taken before classification by the current name can discard it; that name's other work is separate.
    let duty = |rules: &mut Rules<'_>, disk: String| match classify_relative(
        root, rules, disk, modified,
    ) {
        Some(Signal::Path(p)) => (vec![Signal::Path(p.clone())], Some(p)),
        other => (other.into_iter().collect(), None),
    };
    // The event object proved at the name on one handle, before its classification may discard the duty; any refusal
    // is full recovery, except A1 4.3 below. The exact refusal is kept for it.
    let verify = |disk: &str, kind: Kind| {
        root.verify_native(disk, endpoint.id, Some(endpoint.parent_id), kind)
    };
    // A1 4.3: an exact Missing at an E4 spelling registers the own-name candidate duty with the record's tuple and role,
    // before ignore, admission or package classification; the raw name's other signals are unchanged.
    let missing = |rules: &mut Rules<'_>,
                   disk: String,
                   error: ReadError,
                   unmapped_under_valid_map: bool|
     -> Result<(Vec<Signal>, Option<String>), bool> {
        let exact = matches!(error, ReadError::Refused(crate::confine::Refusal::Missing));
        let candidate = absence::VERIFIED_ABSENCE_ACTIVE
            .then(|| {
                absence::candidate(
                    endpoint.role,
                    endpoint.kind,
                    exact,
                    unmapped_under_valid_map,
                    &disk,
                )
            })
            .flatten()
            .ok_or(false)?;
        let mut signals = vec![Signal::Path(candidate.clone())];
        if let Some(signal) = classify_relative(root, rules, disk, modified)
            && !matches!(signal, Signal::Path(_))
        {
            signals.push(signal);
        }
        if endpoint.role == Role::FileTarget {
            signals.push(Signal::Stat);
        }
        Ok((signals, Some(candidate)))
    };
    match (endpoint.role, endpoint.kind) {
        (_, Kind::Unknown) | (Role::DirTarget, _) | (Role::FileTarget, Kind::Dir) => Err(false),
        (Role::Content, Kind::Dir) => {
            // Only a directory proved to be the recorded one reads no children.
            verify(&resolved.ok_or(false)?, Kind::Dir).map_err(|_| false)?;
            Ok((vec![], None))
        }
        (Role::Old, _) => {
            // Membership is stat work; the current occupant is ordinary named work, and the old object leaves no
            // tuple: a same-name replacement's target is then the only identity at the name (review 66 F5a).
            let mut signals = resolved.map_or(vec![], |disk| duty(rules, disk).0);
            signals.push(Signal::Stat);
            Ok((signals, None))
        }
        (Role::FileTarget, Kind::File) => {
            let disk = resolved.ok_or(false)?;
            let actual = match verify(&disk, Kind::File) {
                Ok(actual) => actual,
                Err(error) => return missing(rules, disk, error, false),
            };
            let (mut signals, duty) = duty(rules, actual);
            signals.push(Signal::Stat);
            Ok((signals, duty))
        }
        (Role::Content, Kind::File) => {
            match consumer.mapped(endpoint.id).ok_or(false)?.as_slice() {
                [mapped] => {
                    let mut signals = vec![Signal::Path(mapped.clone())];
                    // The raw name's package or ambient refresh is separate work and never takes the content duty.
                    if let Some(disk) = resolved
                        && let Some(signal) = classify_relative(root, rules, disk, modified)
                        && !matches!(signal, Signal::Path(_))
                    {
                        signals.push(signal);
                    }
                    Ok((signals, Some(mapped.clone())))
                }
                // A complete map proves the object unindexed: the duty is the object proved at the reported name, and
                // an admitted one is also stat work.
                [] if consumer.map_valid => {
                    let disk = resolved.ok_or(false)?;
                    let actual = match verify(&disk, Kind::File) {
                        Ok(actual) => actual,
                        Err(error) => return missing(rules, disk, error, true),
                    };
                    let (mut signals, duty) = duty(rules, actual);
                    if duty.is_some() {
                        signals.push(Signal::Stat);
                    }
                    Ok((signals, duty))
                }
                _ => Err(false),
            }
        }
    }
}

/// Whether a batch's identity evidence comes from a provider this session admits: the adapter, or the simulated
/// provider S-T under the registration its test attested.
fn native_accepted(native: &ingress::NativeBatch) -> bool {
    #[cfg(test)]
    if native.simulated {
        return trace::attested() == Some(native.registration);
    }
    let _ = native;
    true
}

/// [absorb] without native evidence.
#[cfg(test)]
fn absorb_batch(
    pending: &mut Pending,
    batch: Batch,
    root: &Root,
    rules: &mut Option<Rules<'_>>,
    deferred: &mut bool,
) -> Option<bool> {
    absorb(pending, batch, root, rules, deferred, None)
}

/// `None` is full recovery; `deferred` is set when it waits for the failed-HEAD deadline. `native` consumes the batch's
/// identity evidence; it is `None` while that evidence may not be used: a name-only batch, an unattested provider, or
/// a loss whose marker has not committed (the startup barrier).
fn absorb(
    pending: &mut Pending,
    batch: Batch,
    root: &Root,
    rules: &mut Option<Rules<'_>>,
    deferred: &mut bool,
    native: Option<NativeConsumer<'_>>,
) -> Option<bool> {
    let Some(payload) = batch_budget(pending, &batch, root) else {
        *pending = Pending::default();
        #[cfg(test)]
        trace::absorbed(
            &batch.paths,
            batch.native.as_ref().map(|native| native.registration),
            trace::Absorbed::Lost,
        );
        return None;
    };
    let mut admission_pending = false;
    #[cfg(test)]
    let mut signals = 0;
    #[cfg(test)]
    trace::set_provenance(match &batch.native {
        Some(native) if native.simulated => "simulated",
        Some(_) => "native",
        None => "name-only",
    });
    let mut native = native
        .map(|consumer| NativeConsumer {
            payload,
            ..consumer
        })
        .zip(batch.native.as_deref());
    // Every endpoint is classified before full recovery drops the batch.
    let mut full = false;
    for (index, path) in batch.paths.iter().enumerate() {
        let role = name_role(&batch.kind, index, batch.paths.len());
        let asked: Vec<Signal> = match (
            rules.as_mut(),
            path.to_str().and_then(|p| root.to_rel(p).ok()),
        ) {
            (Some(rules), Some(rel)) => {
                if cfg!(windows) && known_namespace_churn(&rel) {
                    continue;
                }
                let route = match &mut native {
                    Some((consumer, evidence)) => {
                        let endpoint = evidence.endpoints[index];
                        native_route(root, rules, rel, &endpoint, batch.modified, consumer).map(
                            |(signals, duty)| {
                                if let Some(duty) = duty {
                                    pending.native.push((duty, evidence.registration, endpoint));
                                }
                                signals
                            },
                        )
                    }
                    None => match name_only_route(root, rules, rel, role, batch.modified) {
                        Route::Signal(signal) => Ok(signal.into_iter().collect()),
                        Route::Full { deferred } => Err(deferred),
                    },
                };
                match route {
                    Ok(signals) => signals,
                    Err(control) => {
                        full = true;
                        *deferred |= control;
                        continue;
                    }
                }
            }
            _ => ancestor(root.path(), path, batch.modified)
                .into_iter()
                .collect(),
        };
        for mut signal in asked {
            #[cfg(test)]
            {
                signals += 1;
            }
            if let Signal::Path(path) = &mut signal {
                *path = std::mem::take(path).into_boxed_str().into_string();
            }
            admission_pending |= signal == Signal::DiscoveryUnavailable;
            pending.add(signal, Instant::now());
        }
    }
    if full {
        *pending = Pending::default();
        #[cfg(test)]
        trace::absorbed(
            &batch.paths,
            batch.native.as_ref().map(|native| native.registration),
            trace::Absorbed::Lost,
        );
        return None;
    }
    #[cfg(test)]
    trace::absorbed(
        &batch.paths,
        batch.native.as_ref().map(|native| native.registration),
        if signals == 0 {
            trace::Absorbed::Dropped
        } else {
            trace::Absorbed::Signals
        },
    );
    Some(admission_pending)
}

fn run_with<E: Extractor>(
    ix: &mut Indexer<E>,
    events: Events,
    timing: &Timing,
    stop: &AtomicBool,
    backend: &mut dyn Backend,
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
    // A committed stat transfer this loop has not yet seen cleared: retried on the periodic deadline.
    let mut stat_owed = false;
    // Full recovery for ambiguous control: HEAD is not retried before the periodic deadline (plan v3 §2.2).
    let mut control_deferred = false;
    let mut blocked_until = None;
    // A failed producer asked to be replaced: the loss is marked (or attempted) first, then the handoff.
    let mut handoff_due = false;
    let hand_off = |backend: &mut dyn Backend, marker: Option<StoreError>| {
        let result = backend.handoff();
        if result.is_ok() {
            // The adapter is joined and the replacement has no registrations yet, so the latch can only hold losses
            // the adapter raised before it stopped (possibly after this pass took the latch); `lost`, the marker
            // and the immediate covering recovery already answer them.
            let _taken = events.take_loss();
            #[cfg(test)]
            if _taken {
                loss_provenance::raised(loss_provenance::Cause::HandoffDiscard, 0, 0);
            }
        }
        #[cfg(test)]
        trace::emit(|| trace::WatchTrace::HandedOff { ok: result.is_ok() });
        result.map_err(|cause| {
            StoreError::WatchBackend(Box::new(store::WatchBackendError::new(cause, None, marker)))
        })
    };
    while !stop.load(Ordering::Relaxed) {
        if events.take_loss() {
            #[cfg(test)]
            loss_provenance::raised(loss_provenance::Cause::TakeLoss, 0, 0);
            lost = true;
            pending = Pending::default();
        }
        if !handoff_due && let Some(_fatal) = backend.poll_fatal() {
            #[cfg(test)]
            loss_provenance::raised(
                loss_provenance::Cause::FatalPoll,
                loss_provenance::fatal(_fatal),
                0,
            );
            handoff_due = true;
            lost = true;
            pending = Pending::default();
            // The marker is attempted in this pass even during a BUSY back-off, so the handoff is not delayed.
            blocked_until = None;
        }
        let now = Instant::now();
        let blocked = blocked_until.is_some_and(|deadline| now < deadline);
        if !blocked {
            blocked_until = None;
            if lost {
                match ix.writer().mark_watch_loss() {
                    Ok(()) => {
                        #[cfg(test)]
                        trace::emit(|| trace::WatchTrace::LossMarked { busy: false });
                        lost = false;
                        immediate |= !recovering
                            || awaiting_root && ix.writer().progress()?.rehash_owed.is_none();
                        recovering = true;
                    }
                    Err(error) if error.is_busy() => {
                        #[cfg(test)]
                        trace::emit(|| trace::WatchTrace::LossMarked { busy: true });
                        ix.writer().confirm_cleanup()?;
                        blocked_until = Some(loss_retry_at(
                            Instant::now(),
                            next_sweep,
                            timing.sweep_every,
                        ));
                        if handoff_due {
                            // `lost` stays set: the marker is retried after the back-off, as for any loss.
                            hand_off(backend, Some(error))?;
                            handoff_due = false;
                            immediate = true;
                        }
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            if handoff_due {
                hand_off(backend, None)?;
                handoff_due = false;
                immediate = true;
            }
            let periodic = now >= next_sweep;
            if immediate || periodic || pending.due(timing).is_some_and(|due| now >= due) {
                let coverage = backend.resync();
                packages_current &= coverage.packages_current;
                if !recovering
                    && (!coverage.root_available
                        || coverage.root_replaced
                        || (periodic && coverage.poll_root))
                {
                    #[cfg(test)]
                    loss_provenance::raised(
                        loss_provenance::Cause::Coverage,
                        u64::from(coverage.root_available)
                            | u64::from(coverage.root_replaced) << 1
                            | u64::from(coverage.poll_root) << 2
                            | u64::from(periodic) << 3,
                        0,
                    );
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
                    finish_sweep(&mut next_sweep, timing.sweep_every, periodic, recovery);
                    continue;
                }
                awaiting_root = false;
                let stat = pending.stat;
                // The stat transfer commits with the batch's WATCH debt, before any publication.
                let registered = if pending.paths.is_empty() && !stat {
                    Ok(true)
                } else {
                    ix.commit_metadata(|tx| {
                        // The native duties register with their WATCH paths; a contradiction collapses to full recovery.
                        let admitted = (pending.paths.is_empty()
                            || tx.register_watch(&pending.paths)?)
                            && (pending.native.is_empty()
                                || tx.register_native(&pending.native)?);
                        if stat {
                            tx.set_stat_pending(true)?;
                        }
                        Ok(admitted)
                    })
                };
                #[cfg(test)]
                if stat {
                    match &registered {
                        Ok(_) => trace::emit(|| trace::WatchTrace::StatTransfer { busy: false }),
                        Err(error) if error.is_busy() => {
                            trace::emit(|| trace::WatchTrace::StatTransfer { busy: true })
                        }
                        Err(_) => {}
                    }
                }
                stat_owed |= stat && registered.is_ok();
                match registered {
                    Ok(true) => {}
                    Ok(false) => {
                        #[cfg(test)]
                        trace::emit(|| trace::WatchTrace::Registered {
                            busy: false,
                            fits: false,
                        });
                        immediate = !recovering || recovery;
                        recovering = true;
                        pending = Pending::default();
                        continue;
                    }
                    Err(error) if error.is_busy() => {
                        #[cfg(test)]
                        trace::emit(|| trace::WatchTrace::Registered {
                            busy: true,
                            fits: false,
                        });
                        ix.writer().confirm_cleanup()?;
                        finish_sweep(&mut next_sweep, timing.sweep_every, periodic, recovery);
                        blocked_until = Some(next_sweep);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
                #[cfg(test)]
                trace::emit(|| trace::WatchTrace::Registered {
                    busy: false,
                    fits: true,
                });
                let work = std::mem::take(&mut pending);
                let (sweep, head, packages) = (work.sweep, work.head, work.packages);
                let watch_paths = !work.paths.is_empty();
                drop(work);
                if packages || recovery {
                    ix.packages_changed();
                }
                // Startup and every recovery reconcile stat health too; owed stat work runs after its transfer and is
                // retried on the periodic deadline, never as a forced hash.
                let stat_reconcile = recovery || stat_owed && (periodic || stat);
                #[cfg(test)]
                crate::index::absence::diag(|| {
                    format!(
                        "attempt start under {}: periodic {periodic}, recovery {recovery}, pending sweep {sweep}, pending stat {stat}, stat owed {stat_owed}, stat_reconcile {stat_reconcile}, head {head}, watch_paths {watch_paths}",
                        root.path().display()
                    )
                });
                #[cfg(test)]
                let native_session = backend.native() || trace::attested().is_some();
                #[cfg(not(test))]
                let native_session = backend.native();
                // A1 §6.1: L_A from the live registration; the simulated provider's is the one its test attested.
                #[cfg(test)]
                let live = trace::attested().or_else(|| backend.live_registration(root.path()));
                #[cfg(not(test))]
                let live = backend.live_registration(root.path());
                let mut cut_loss = false;
                let result = ix.run_attempt(
                    &[],
                    AttemptOptions {
                        sweep: periodic || sweep || recovery || stat_reconcile,
                        retry_head: recovery && (!control_deferred || periodic)
                            || (!recovering && (periodic || head)),
                        force_hash: recovery,
                        recovery,
                        watch_paths,
                        stat_reconcile,
                        native_session,
                        live,
                        stop: Some(stop),
                        watch_cut: Some(&mut || {
                            cut_loss = events.take_loss();
                            #[cfg(test)]
                            if cut_loss {
                                loss_provenance::raised(loss_provenance::Cause::CutLoss, 0, 0);
                            }
                            cut_loss
                        }),
                    },
                    &mut || std::mem::replace(&mut packages_current, true),
                );
                finish_sweep(&mut next_sweep, timing.sweep_every, periodic, recovery);
                control_deferred &= !periodic;
                #[cfg(test)]
                if let Err(error) = &result {
                    crate::index::absence::diag(|| {
                        format!("attempt failed under {}: {error:?}", root.path().display())
                    });
                    trace::emit(|| trace::WatchTrace::AttemptFailed {
                        busy: error.is_busy(),
                    });
                }
                rules = Some(Rules::for_watch(&root));
                match result {
                    Ok(report) => {
                        stat_owed = report.stat_pending;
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
                    Err(StoreError::WatchPayload | StoreError::WatchUnverified) => {
                        #[cfg(test)]
                        loss_provenance::raised(loss_provenance::Cause::AttemptPayload, 0, 0);
                        lost = true
                    }
                    Err(error) => return Err(error),
                }
                continue;
            }
        }

        let wake = blocked_until
            .unwrap_or_else(|| pending.due(timing).unwrap_or(next_sweep).min(next_sweep));
        #[cfg(test)]
        trace::emit(|| trace::WatchTrace::Waiting {
            pending: !pending.is_empty(),
            lost,
            recovering,
            blocked,
            wake: if blocked_until.is_some() {
                trace::Wake::Retry
            } else if pending.due(timing).is_some_and(|due| due <= next_sweep) {
                trace::Wake::Debounce
            } else {
                trace::Wake::Periodic
            },
        });
        #[cfg(test)]
        trace::receive_entered();
        match events.receive(wake.min(now + STOP_POLL).saturating_duration_since(now)) {
            Ok(batch) => {
                // The startup barrier: no native evidence is used while a loss is unmarked (delta r2).
                let accepted = !lost && batch.native.as_deref().is_some_and(native_accepted);
                let map_valid = accepted && ix.writer().native_map_valid().unwrap_or(false);
                let root_bytes = root.path().as_os_str().as_encoded_bytes().len();
                let writer = ix.writer();
                let mut lookup = |id, budget| {
                    writer
                        .native_paths_reserved(id, budget, root_bytes)
                        .ok()
                        .flatten()
                };
                let native = accepted.then_some(NativeConsumer {
                    lookup: &mut lookup,
                    map_valid,
                    payload: Payload::default(),
                });
                match absorb(
                    &mut pending,
                    batch,
                    &root,
                    &mut rules,
                    &mut control_deferred,
                    native,
                ) {
                    None => {
                        #[cfg(test)]
                        loss_provenance::raised(loss_provenance::Cause::AbsorbNone, 0, 0);
                        lost = true
                    }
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
                }
            }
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
    fn busy_health_write_does_not_postpone_the_established_periodic_retry() {
        let start = Instant::now();
        let sweep_every = Duration::from_secs(10);
        let due = start + sweep_every;
        assert_eq!(
            loss_retry_at(start + Duration::from_secs(9), due, sweep_every),
            due
        );
        // A BUSY at startup or once the due time has passed needs a fresh deadline to avoid retrying in a loop.
        assert_eq!(loss_retry_at(start, start, sweep_every), due);
        assert_eq!(loss_retry_at(due, due, sweep_every), due + sweep_every);
    }

    #[test]
    fn a_slow_incomplete_recovery_yields_to_the_accepted_event_before_its_periodic_retry() {
        use crate::index::{Extraction, ExtractionError, SiteRow};
        use crate::model::Edge;
        use crate::toy::Toy;
        use rusqlite::Connection;
        use std::sync::{Arc, Mutex, mpsc};

        struct SlowFailure {
            started: mpsc::Sender<()>,
            resume: Mutex<mpsc::Receiver<()>>,
        }

        impl Extractor for SlowFailure {
            fn language(&self, path: &str) -> Option<&'static str> {
                Toy.language(path)
            }

            fn extract(&self, _: &str, _: &str, _: &str) -> Extraction {
                let _ = self.started.send(());
                let _ = self
                    .resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5));
                Err(ExtractionError::Timeout)
            }

            fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
                Toy.resolve(conn, site)
            }
        }

        let base =
            std::env::temp_dir().join(format!("provemap-slow-recovery-{}", std::process::id()));
        let (root, data) = (base.join("root"), base.join("data"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("slow.toy"), "def queued\n").unwrap();
        let root = Root::new(&root).unwrap();
        let (started, observed) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        let (send, events) = event_channel();
        let timing = Timing {
            quick: Duration::ZERO,
            sweep_every: Duration::from_millis(200),
            ..Timing::default()
        };
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let mut ix = Indexer::new(
            root.clone(),
            Writer::open(&data).unwrap().unwrap(),
            SlowFailure {
                started,
                resume: Mutex::new(release),
            },
        );
        let worker = std::thread::spawn(move || run(&mut ix, events, &timing, &worker_stop));
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        send.send(Ok(
            Event::new(EventKind::Any).add_path(root.path().join("slow.toy"))
        ))
        .unwrap();
        std::thread::sleep(timing.sweep_every + Duration::from_millis(50));
        resume.send(()).unwrap();
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        let tagged_as_watch = Reader::open(&data)
            .unwrap()
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT (origins & 1) != 0 FROM queue WHERE path = 'slow.toy'",
                    [],
                    |row| row.get::<_, bool>(0),
                )?)
            })
            .unwrap()
            .value;
        stop.store(true, Ordering::Relaxed);
        drop(resume);
        worker.join().unwrap().unwrap();
        assert!(
            tagged_as_watch,
            "the periodic retry ran before an already queued event was classified"
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn loss_after_the_real_recovery_sample_is_transferred_on_the_next_pass() {
        use crate::index::{AFTER_WATCH_CUT, Extraction, SiteRow};
        use crate::model::Edge;
        use crate::toy::Toy;
        use rusqlite::Connection;
        use std::sync::{Arc, Mutex, mpsc};

        type Pause = Box<dyn FnOnce() + Send>;
        struct TestToy {
            after_first_sample: Mutex<Option<Pause>>,
            second_recovery: Mutex<Option<Pause>>,
        }
        impl Extractor for TestToy {
            fn language(&self, path: &str) -> Option<&'static str> {
                Toy.language(path)
            }

            fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
                Toy.extract(language, path, text)
            }

            fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
                if let Some(action) = self.after_first_sample.lock().unwrap().take() {
                    assert!(AFTER_WATCH_CUT.replace(Some(action)).is_none());
                } else if let Some(action) = self.second_recovery.lock().unwrap().take() {
                    action();
                }
                Toy.resolve(conn, site)
            }
        }

        let base = std::env::temp_dir().join(format!("provemap-real-cut-{}", std::process::id()));
        let (root, data) = (base.join("root"), base.join("data"));
        std::fs::create_dir_all(&root).unwrap();
        for (path, content) in [
            ("first.toy", "def old\n"),
            ("late.toy", "def old\n"),
            ("user.toy", "use old\n"),
        ] {
            std::fs::write(root.join(path), content).unwrap();
        }
        let root = Root::new(&root).unwrap();
        let writer = Writer::open(&data).unwrap().unwrap();
        let mut original = Indexer::new(root.clone(), writer, Toy);
        original.sweep().unwrap();
        drop(original);
        let mut reader = Reader::open(&data).unwrap();
        let baseline = reader.read(store::dump).unwrap();
        let rewrite = |name: &str, contents: &str| {
            let path = root.path().join(name);
            let time = std::fs::metadata(&path).unwrap().modified().unwrap();
            std::fs::write(&path, contents).unwrap();
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        rewrite("first.toy", "def new\n");
        let (send, events) = event_channel();
        let (at_cut, sampled) = mpsc::channel();
        let (resume_commit, commit) = mpsc::channel();
        let (in_second, second) = mpsc::channel();
        let (resume_second, recover) = mpsc::channel::<()>();
        let (ready, started) = mpsc::channel();
        let (resume_ready, consume) = mpsc::channel();
        let mut ix = Indexer::new(
            root.clone(),
            Writer::open(&data).unwrap().unwrap(),
            TestToy {
                after_first_sample: Mutex::new(Some(Box::new(move || {
                    send.send(Err(notify::Error::generic("loss after sample")))
                        .unwrap();
                    let _ = at_cut.send(());
                    let _ = commit.recv_timeout(Duration::from_secs(6));
                }))),
                second_recovery: Mutex::new(Some(Box::new(move || {
                    let _ = in_second.send(());
                    let _ = recover.recv_timeout(Duration::from_secs(6));
                }))),
            },
        );
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = std::thread::spawn(move || {
            run_ready(&mut ix, events, &Timing::default(), &worker_stop, || {
                let _ = ready.send(());
                let _ = consume.recv_timeout(Duration::from_secs(6));
            })
        });
        sampled.recv_timeout(Duration::from_secs(5)).unwrap();
        rewrite("late.toy", "def end\n");
        assert_eq!(reader.read(store::dump).unwrap(), baseline);
        resume_commit.send(()).unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let first = reader
            .read(|conn| Ok((completion(conn)?, store::dump(conn)?)))
            .unwrap();
        assert_eq!(first.value.0.index_state(), "ready");
        assert!(
            first
                .value
                .1
                .contains("symbol\t\"late.toy\"\t\"toy_def\"\t\"old\"")
        );
        resume_ready.send(()).unwrap();
        let next_attempt = second.recv_timeout(Duration::from_secs(5));
        let recovering = reader.read(completion).unwrap();
        stop.store(true, Ordering::Relaxed);
        drop(resume_second);
        worker.join().unwrap().unwrap();
        next_attempt.unwrap();
        assert_eq!(recovering.graph_version, first.graph_version);
        assert!(recovering.value.discovery_pending);
        let final_dump = reader.read(store::dump).unwrap();
        assert!(
            final_dump
                .value
                .contains("symbol\t\"late.toy\"\t\"toy_def\"\t\"end\"")
        );
        drop(reader);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn consumer_reserves_normalization_for_the_entire_rename_or_discards_its_watch_debt() {
        use notify::event::{ModifyKind, RenameMode};
        let directory =
            std::env::temp_dir().join(format!("provemap-consumer-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        for name in ["전.toy", "후.toy"] {
            std::fs::write(directory.join(name), b"").unwrap();
        }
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
            absorb_batch(&mut pending, batch, &root, &mut rules, &mut false),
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
        assert_eq!(
            absorb_batch(&mut pending, batch, &root, &mut rules, &mut false),
            None
        );
        assert!(pending.paths.is_empty());

        pending.add(
            Signal::Path("z".repeat(crate::store::queue::MAX_BYTES - 128)),
            Instant::now(),
        );
        send.send(Ok(rename())).unwrap();
        let batch = events.receive(Duration::ZERO).unwrap();
        assert_eq!(
            absorb_batch(&mut pending, batch, &root, &mut rules, &mut false),
            None
        );
        assert!(pending.is_empty());

        #[cfg(windows)]
        {
            let alias_batch = |destination| {
                send.send(Ok(Event::new(EventKind::Any)
                    .add_path(root.path().join("ordinary-long.toy"))
                    .add_path(root.path().join(destination))))
                    .unwrap();
                events.receive(Duration::ZERO).unwrap()
            };
            // An ordinary batch fits the remaining budget; potential expansion of each short component does not.
            let component = format!("{}/", "z".repeat(127));
            let mut seed = component.repeat(8);
            let path_bytes = seed.len();
            seed.replace_range(path_bytes - 1.., "z");
            let fill = crate::store::queue::MAX_BYTES - 9 * ingress::BYTES;
            for n in 0..fill / path_bytes {
                let mut path = seed.clone();
                path.replace_range(..4, &format!("{n:04}"));
                pending.add(Signal::Path(path), Instant::now());
            }
            let ordinary = alias_batch("plain-parent/plain-child/plain-file.toy");
            assert!(batch_fits(&pending, &ordinary, &root));
            drop(ordinary);
            let oversized = alias_batch("PARENT~1/CHILD~1/FILE~1.TOY");
            assert!(!batch_fits(&pending, &oversized, &root));
            assert_eq!(
                absorb_batch(&mut pending, oversized, &root, &mut rules, &mut false),
                None
            );
            assert!(pending.is_empty());

            let unresolved = alias_batch("MISSING.TOY");
            assert!(batch_fits(&pending, &unresolved, &root));
            assert_eq!(
                absorb_batch(&mut pending, unresolved, &root, &mut rules, &mut false),
                None
            );
            assert!(pending.is_empty());

            send.send(Ok(Event::new(EventKind::Any)
                .add_path(root.path().join(".git/objects/AA/MISSING.TOY"))
                .add_path(root.path().join("node_modules/.cache/MISSING.TOY"))))
                .unwrap();
            let churn = events.receive(Duration::ZERO).unwrap();
            assert_eq!(
                absorb_batch(&mut pending, churn, &root, &mut rules, &mut false),
                Some(false)
            );
            assert!(pending.is_empty());
        }
        for name in ["전.toy", "후.toy"] {
            std::fs::remove_file(directory.join(name)).unwrap();
        }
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
        fn falling_back_after_root_replacement_records_a_coverage_change_once() {
            let base = std::env::temp_dir().join(format!(
                "provemap-watch-failed-replacement-{}",
                std::process::id()
            ));
            let root = base.join("root");
            std::fs::create_dir_all(&root).unwrap();
            let root = Root::new(&root).unwrap();
            let mut watches = Watches::default();
            let mut backend = WatchBackend {
                active: ActiveWatches::default(),
                reject_once: None,
                reject_unwatch: None,
            };
            let initial = watches.resync(&mut backend, root.path(), Directory::probe);
            assert!(initial.root_available && !initial.poll_root && !initial.root_replaced);
            std::fs::rename(root.path(), base.join("moved")).unwrap();
            std::fs::create_dir(root.path()).unwrap();
            backend.reject_once = Some(root.path().to_path_buf());
            let replaced = watches.resync(&mut backend, root.path(), Directory::probe);
            backend.reject_once = Some(root.path().to_path_buf());
            let stable_polling = watches.resync(&mut backend, root.path(), Directory::probe);
            assert!(replaced.root_available && replaced.poll_root && replaced.root_replaced);
            assert!(
                stable_polling.root_available
                    && stable_polling.poll_root
                    && !stable_polling.root_replaced
            );
            std::fs::remove_dir_all(base).unwrap();
        }

        #[test]
        fn ordinary_events_recover_failed_replacement_registration_then_use_stable_polling() {
            use std::sync::mpsc;
            let base = std::env::temp_dir()
                .join(format!("provemap-watch-poll-root-{}", std::process::id()));
            let (directory, next, data) = (base.join("root"), base.join("next"), base.join("data"));
            for (path, contents) in [(&directory, "def old\n"), (&next, "def new\n")] {
                std::fs::create_dir_all(path).unwrap();
                std::fs::write(path.join("same.toy"), contents).unwrap();
            }
            let original_time = std::fs::metadata(directory.join("same.toy"))
                .unwrap()
                .modified()
                .unwrap();
            std::fs::File::options()
                .write(true)
                .open(next.join("same.toy"))
                .unwrap()
                .set_modified(original_time)
                .unwrap();
            let root = Root::new(&directory).unwrap();
            let writer = Writer::open(&data).unwrap().unwrap();
            let mut ix = Indexer::new(root.clone(), writer, crate::toy::Toy);
            let (send, events) = event_channel();
            let (ready, started) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let polling = Arc::new(AtomicBool::new(false));
            let worker_polling = polling.clone();
            let watched_root = root.clone();
            let thread = std::thread::spawn(move || {
                let mut watches = Watches::default();
                let mut backend = WatchBackend {
                    active: ActiveWatches::default(),
                    reject_once: None,
                    reject_unwatch: None,
                };
                run_with(
                    &mut ix,
                    events,
                    &Timing {
                        quick: Duration::ZERO,
                        sweep_every: Duration::from_secs(60),
                        ..Timing::default()
                    },
                    &worker_stop,
                    &mut || {
                        if worker_polling.load(Ordering::Relaxed) {
                            backend.reject_once = Some(watched_root.path().to_path_buf());
                        }
                        watches.resync(&mut backend, watched_root.path(), Directory::probe)
                    },
                    || ready.send(()).unwrap(),
                )
            });
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            polling.store(true, Ordering::Relaxed);
            std::fs::rename(&directory, base.join("moved")).unwrap();
            std::fs::rename(&next, &directory).unwrap();
            let path = root.path().join("hint.toy");
            std::fs::write(&path, "def hint\n").unwrap();
            send.send(Ok(Event::new(EventKind::Any).add_path(path.clone())))
                .unwrap();
            let mut reader = Reader::open(&data).unwrap();
            let wait_for_file = |reader: &mut Reader, symbol: &str| {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let answer = reader
                        .read(|conn| Ok((completion(conn)?, store::dump(conn)?)))
                        .unwrap();
                    if answer.value.0.index_state() == "ready"
                        && answer.value.1.contains(&format!("\"{symbol}\""))
                    {
                        break answer.value.1;
                    }
                    assert!(Instant::now() < deadline, "{symbol} was never published");
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            let recovered = wait_for_file(&mut reader, "hint");
            std::fs::write(directory.join("same.toy"), "def end\n").unwrap();
            std::fs::File::options()
                .write(true)
                .open(directory.join("same.toy"))
                .unwrap()
                .set_modified(original_time)
                .unwrap();
            std::fs::write(&path, "def hint2\n").unwrap();
            send.send(Ok(Event::new(EventKind::Any).add_path(path)))
                .unwrap();
            let edited = wait_for_file(&mut reader, "hint2");
            stop.store(true, Ordering::Relaxed);
            thread.join().unwrap().unwrap();
            assert!(recovered.contains("symbol\t\"same.toy\"\t\"toy_def\"\t\"new\""));
            assert!(edited.contains("symbol\t\"same.toy\"\t\"toy_def\"\t\"new\""));
            drop(reader);
            std::fs::remove_dir_all(base).unwrap();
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
