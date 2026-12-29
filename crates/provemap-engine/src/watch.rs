//! Change detection (docs/architecture.md §4): `notify` events as hints, provemap's own debounce, and stat sweeps at
//! startup, every 10 s, on watcher overflow and when git `HEAD` changes.

use crate::confine::{ReadError, Root, check_component, fold_case};
#[cfg(feature = "index-diagnostics")]
use crate::diagnostics::{self, Stamp};
use crate::discover::{Admission, Rules, ambient_source, package_cache, refusal_of};
use crate::index::{Extractor, Indexer};
use crate::store::{self, StoreError};
use notify::event::{AccessKind, AccessMode, ModifyKind};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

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
            quick: Duration::from_millis(crate::settings::get().watch.quick_ms),
            few: crate::settings::get().watch.quick_path_count,
            quiet: Duration::from_millis(crate::settings::get().watch.quiet_ms),
            max_delay: Duration::from_millis(crate::settings::get().watch.max_delay_ms),
            sweep_every: Duration::from_millis(crate::settings::get().watch.sweep_interval_ms),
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
    /// An indexed file was reported removed, as when a save renames another file over it. If it is there again when the
    /// work is taken it is re-read; else it is what [Signal::Packages] asks for.
    Removed(String),
    /// A rule or directory probe was unavailable.
    DiscoveryUnavailable,
}

/// The work collected since the last commit.
#[derive(Debug, Default)]
pub struct Pending {
    pub paths: BTreeSet<String>,
    /// The indexed files reported removed, decided when the work is taken.
    pub removed: BTreeSet<String>,
    pub head: bool,
    pub sweep: bool,
    pub packages: bool,
    /// A removed file was not there at the quick wait: the work waits as a sweep does, until the next event.
    held: bool,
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
            Signal::Removed(p) => {
                self.removed.insert(p);
            }
            Signal::DiscoveryUnavailable => self.sweep = true,
        }
        self.held = false;
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// When the pending work is committed: `quick` after the last event while it is at most `few` paths, no sweep or
    /// `HEAD` change and no removed file found to be gone, else `quiet`; at most `max_delay` after the first event.
    pub fn due(&self, timing: &Timing) -> Option<Instant> {
        // a save by rename reports its file both as removed and as renamed to: one path
        let paths = self.paths.len() + self.removed.difference(&self.paths).count();
        let few = paths <= timing.few && !(self.head || self.sweep || self.packages || self.held);
        let wait = if few { timing.quick } else { timing.quiet };
        Some((self.last? + wait).min(self.first? + timing.max_delay))
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_none()
    }

    /// Decides the removed files as the work is taken: one that is there again is a path to re-read, any other asks for
    /// the sweep that establishes absence and for the packages. More than `few` of them ask for the sweep too, which
    /// reads a tree faster than it updates that many paths one by one.
    fn settle(&mut self, few: usize, back: &mut impl FnMut(&str) -> bool) {
        let many = self.removed.len() > few;
        for rel in std::mem::take(&mut self.removed) {
            if !many && back(&rel) {
                self.paths.insert(rel);
            } else {
                (self.sweep, self.packages) = (true, true);
            }
        }
    }
}

/// Whether a removed file is there again: an ordinary file under exactly that name. A probe that fails says no.
fn back(root: &Root, rel: &str) -> bool {
    matches!(root.is_file(rel), Ok(true)) && root.disk_rel(rel).as_deref() == Some(rel)
}

/// Decides what an event path asks for. Paths discovery ignores are dropped here, before they arm the timer, except
/// those that change the rules: ignore files, nested repositories, the root's `.git/info/exclude` and `HEAD`, and
/// those under `node_modules`, whose packages resolution reads.
///
/// `modified` is true for a content or metadata modification (not a rename): on a directory it only says that an entry
/// inside changed, which has its own event, so it is dropped (a created, removed or renamed directory is kept: its
/// contents have no events).
pub fn classify(root: &Root, rules: &mut Rules<'_>, path: &Path, modified: bool) -> Option<Signal> {
    // the data directory's own writes are never an update, before any other rule and whatever the spelling (the path
    // may be one the confined module refuses, such as `.provemap:s` or `.provemap.`)
    // (the root boundary is the confined module's own: a differently cased spelling of the root is the same root)
    // (a name that is not UTF-8 is read with replacements, which keeps the components apart)
    let inside = root.components_below(Path::new(&*path.to_string_lossy()));
    // Linux takes `\` for part of a name, as Windows takes `/` in a verbatim path: every exclusion reads both as
    // separators, as the spelling would be resolved where it is one
    let names: Option<Vec<&str>> = inside.as_ref().ok().map(|names| {
        let split = names.iter().flat_map(|name| name.split(['/', '\\']));
        split.collect()
    });
    if let Some(names) = &names
        && names.iter().any(|c| crate::data_name::is_data_component(c))
    {
        return None;
    }
    let Some(rel) = path.to_str().and_then(|p| root.to_rel(p).ok()) else {
        return match &names {
            Some(names) => refused(rules, names),
            // the root itself or a path outside it
            None => ancestor(root.path(), path, modified),
        };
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
    // an 8.3 alias may name anything; the update resolves it. Outside a work tree a manifest or project file decides which
    // directories are build output, whatever the ignore rules say of the file itself
    if rel.contains('~')
        || parts.iter().any(|p| p == ".GIT")
        || parts.last().is_some_and(|p| p == ".GITIGNORE")
        || !rules.work_tree()
            && crate::discover::build_evidence(rel.rsplit('/').next().unwrap_or(&rel))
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

/// A path below the root with a name the confined module refuses (`names`: those below the root). No update can name
/// it, but a full build lists it as skipped and what it may declare as unknown: a sweep that reads that again, unless
/// no name there starts one (git's own files, a package cache, and in an ignored directory all but TypeScript files).
fn refused(rules: &mut Rules<'_>, names: &[&str]) -> Option<Signal> {
    // the directories above the first refused name, which the rules can still judge; a name read with replacements
    // is not one of them
    let above: Vec<&str> = names
        .iter()
        .copied()
        .take_while(|name| check_component(name).is_ok() && !name.contains('\u{FFFD}'))
        .collect();
    if above.iter().any(|name| fold_case(name) == ".GIT") {
        return None;
    }
    let folded: Vec<String> = names.iter().map(|name| fold_case(name)).collect();
    if let Some(i) = folded.iter().position(|name| name == "NODE_MODULES") {
        return match folded.get(i + 1) {
            Some(next) if package_cache(next) => None,
            _ => Some(Signal::Packages),
        };
    }
    if above.is_empty() {
        return Some(Signal::Packages);
    }
    match rules.admit_dir(&above.join("/")) {
        Admission::Ignored => names
            .last()
            .is_some_and(|name| ambient_source(name))
            .then_some(Signal::Packages),
        Admission::Unavailable => Some(Signal::DiscoveryUnavailable),
        _ => Some(Signal::Packages),
    }
}

/// An event outside the root, from the watches on its ancestors (§4): anything under a `node_modules` of a directory
/// above the root, that directory's changes included when the root lies inside it, reads the packages again; the root or
/// a directory above it renamed or deleted, or any other path, sweeps; another entry of an ancestor is nothing. So is a
/// modification of the root or of a directory above it: it only says that an entry inside changed (Windows may report
/// one, depending on the volume, when an entry is created beside the repository), and an entry that matters,
/// `node_modules` or the next directory down to the root, has an event of its own.
fn ancestor(root: &Path, path: &Path, modified: bool) -> Option<Signal> {
    // below the root is the root watch's business, though a `node_modules` that holds the root reports it as well
    if path.starts_with(root) {
        return (path == root && !modified).then_some(Signal::Sweep);
    }
    let mut outside = true;
    // the nearest first: a `node_modules` that holds the root is one of a directory further up
    for above in root.ancestors().skip(1) {
        let Ok(rest) = path.strip_prefix(above) else {
            continue;
        };
        outside = false;
        let mut parts = rest.iter().map(|p| p.to_string_lossy());
        if parts
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case("node_modules"))
        {
            // nor does a scan read a data directory's writes there
            let data = crate::data_name::has_data_component(&rest.to_string_lossy());
            return match parts.next() {
                Some(next) if data || package_cache(&next) => None,
                _ => Some(Signal::Packages),
            };
        }
    }
    if outside {
        Some(Signal::Sweep)
    } else if root.starts_with(path) {
        (!modified).then_some(Signal::Sweep)
    } else {
        None
    }
}

/// Whether an event only reports a read, which changes nothing. inotify reports every open, the indexer's own included:
/// each sweep opens the root, which would ask for the next one. A close after writing is not one, since a write through
/// a memory mapping has no other event.
fn only_reads(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Access(access) if *access != AccessKind::Close(AccessMode::Write))
}

/// Watches the indexer's root until `stop` is set: a startup sweep, then commits as §4 describes.
pub fn watch<E: Extractor>(
    ix: &mut Indexer<E>,
    timing: &Timing,
    stop: &AtomicBool,
) -> store::Result<()> {
    #[cfg(feature = "index-diagnostics")]
    if diagnostics::enabled() {
        let (tx, rx) = std::sync::mpsc::channel();
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let _ = tx.send(Notice {
                event,
                callback: Stamp::now(),
            });
        })
        .map_err(std::io::Error::other)?;
        return watch_feed(ix, |wait| rx.recv_timeout(wait), timing, stop, watcher);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = notify::recommended_watcher(tx).map_err(std::io::Error::other)?;
    watch_with(ix, &rx, timing, stop, watcher)
}

fn watch_with<E: Extractor>(
    ix: &mut Indexer<E>,
    rx: &Receiver<notify::Result<Event>>,
    timing: &Timing,
    stop: &AtomicBool,
    watcher: impl Watcher,
) -> store::Result<()> {
    watch_feed(
        ix,
        |wait| rx.recv_timeout(wait).map(Notice::from),
        timing,
        stop,
        watcher,
    )
}

fn watch_feed<E: Extractor>(
    ix: &mut Indexer<E>,
    receive: impl FnMut(Duration) -> Result<Notice, RecvTimeoutError>,
    timing: &Timing,
    stop: &AtomicBool,
    mut watcher: impl Watcher,
) -> store::Result<()> {
    let root = ix.root().clone();
    let mut watches = Watches::default();
    let mut resync = move || watches.resync(&mut watcher, root.path(), Directory::probe);
    run_feed(ix, receive, timing, stop, &mut resync)
}

struct Notice {
    event: notify::Result<Event>,
    #[cfg(feature = "index-diagnostics")]
    callback: Option<Stamp>,
}

impl From<notify::Result<Event>> for Notice {
    fn from(event: notify::Result<Event>) -> Self {
        Self {
            event,
            #[cfg(feature = "index-diagnostics")]
            callback: None,
        }
    }
}

#[cfg(feature = "index-diagnostics")]
const MAX_TARGETS: usize = 8;

#[cfg(feature = "index-diagnostics")]
fn selector_paths(input: &str) -> Option<Vec<String>> {
    if input.len() > 8192 {
        return None;
    }
    let paths: Vec<String> = serde_json::from_str(input).ok()?;
    if paths.is_empty() || paths.len() > MAX_TARGETS {
        return None;
    }
    let mut unique = BTreeSet::new();
    let mut identities = Vec::with_capacity(paths.len());
    for path in &paths {
        crate::confine::check_rel(path).ok()?;
        let identity = crate::index::path_identity(path);
        if !unique.insert(identity.clone()) {
            return None;
        }
        identities.push(identity);
    }
    Some(identities)
}

#[cfg(feature = "index-diagnostics")]
#[derive(Clone, Copy, Default)]
struct Matched {
    first: Option<Stamp>,
    last: Option<Stamp>,
    count: u64,
    removals: u64,
}

#[cfg(feature = "index-diagnostics")]
struct Noticed {
    first: Stamp,
    last: Stamp,
    queue_ns: u64,
    admission_ns: u64,
    accepted: u64,
    lost: u64,
    targets: [Matched; MAX_TARGETS],
}

#[cfg(feature = "index-diagnostics")]
fn admitted(
    noticed: &mut Option<Noticed>,
    callback: Option<Stamp>,
    received: Option<Stamp>,
    lost: bool,
    target: Option<(usize, bool)>,
) {
    if let (Some(callback), Some(received), Some(now)) = (callback, received, Stamp::now()) {
        let observed = noticed.get_or_insert(Noticed {
            first: callback,
            last: callback,
            queue_ns: 0,
            admission_ns: 0,
            accepted: 0,
            lost: 0,
            targets: [Matched::default(); MAX_TARGETS],
        });
        observed.first = observed.first.min(callback);
        observed.last = observed.last.max(callback);
        observed.queue_ns += received.since_ns(callback);
        observed.admission_ns += now.since_ns(received);
        observed.accepted += u64::from(!lost);
        observed.lost += u64::from(lost);
        if let Some((index, removed)) = target {
            let matched = &mut observed.targets[index];
            matched.first = Some(matched.first.map_or(callback, |first| first.min(callback)));
            matched.last = Some(matched.last.map_or(callback, |last| last.max(callback)));
            matched.count += 1;
            matched.removals += u64::from(removed);
        }
    }
}

#[derive(Clone, Copy)]
struct Coverage {
    root_available: bool,
    force_hash: bool,
    packages_current: bool,
    #[cfg(feature = "index-diagnostics")]
    root_watched: bool,
}

impl Coverage {
    const INTACT: Self = Self {
        root_available: true,
        force_hash: false,
        packages_current: true,
        #[cfg(feature = "index-diagnostics")]
        root_watched: false,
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
            // a `node_modules` that holds the root is watched as an ancestor's packages are
            let holds_packages = path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("node_modules"));
            let mode = if path == root || holds_packages {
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
                #[cfg(feature = "index-diagnostics")]
                {
                    coverage.root_watched = status != Registration::Unavailable;
                }
                coverage.force_hash = status == Registration::Unavailable
                    || self.started && status == Registration::Installed;
                coverage.packages_current &= status == Registration::Kept;
            } else {
                coverage.packages_current &= status == Registration::Kept;
                let packages = path.join("node_modules");
                coverage.packages_current &= match probe(&packages) {
                    // one that holds the root is registered at its own step, and holds the root's own files, which
                    // an update does not mark as packages: every sweep reads it again
                    Ok(Some(_)) if root.starts_with(&packages) => false,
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

/// The periodic deadline and the paths BUSY left for the next periodic sweep.
struct Schedule {
    next_sweep: Instant,
    deferred: BTreeSet<String>,
}

impl Schedule {
    /// Takes pending work once it or the periodic sweep is due at `now`. A periodic selection adds the deferred paths.
    /// Returns whether it was periodic. `back` says whether a removed file is there again; while one is not, the work
    /// waits for the quiet time.
    fn select(
        &mut self,
        now: Instant,
        timing: &Timing,
        pending: &mut Pending,
        mut back: impl FnMut(&str) -> bool,
    ) -> Option<(bool, Pending)> {
        let periodic = now >= self.next_sweep;
        if !periodic {
            if pending.due(timing).is_none_or(|due| now < due) {
                return None;
            }
            // more than a few wait for the quiet time and sweep whatever is back
            let probed = !pending.held && pending.removed.len() <= timing.few;
            if probed && !pending.removed.iter().all(|rel| back(rel)) {
                pending.held = true;
                if pending.due(timing).is_some_and(|due| now < due) {
                    return None;
                }
            }
        }
        let mut work = std::mem::take(pending);
        work.settle(timing.few, &mut back);
        if periodic {
            work.paths.append(&mut self.deferred);
        }
        Some((periodic, work))
    }

    /// Settles an attempt on `paths`. Periodic work rearms the deadline from `now()`. Ordinary work leaves it.
    /// BUSY defers the paths. Any other error is returned.
    fn finish(
        &mut self,
        periodic: bool,
        paths: Vec<String>,
        result: store::Result<()>,
        timing: &Timing,
        now: impl Fn() -> Instant,
    ) -> store::Result<()> {
        if periodic {
            self.next_sweep = now() + timing.sweep_every;
        }
        match result {
            Err(e) if e.is_busy() => {
                self.deferred.extend(paths);
                Ok(())
            }
            result => result,
        }
    }
}

/// The loop of [`watch`], fed by any event source.
pub fn run<E: Extractor>(
    ix: &mut Indexer<E>,
    events: &Receiver<notify::Result<Event>>,
    timing: &Timing,
    stop: &AtomicBool,
) -> store::Result<()> {
    run_with(ix, events, timing, stop, &mut || Coverage::INTACT)
}

fn classify_event(
    ix: &mut Indexer<impl Extractor>,
    rules: &mut Rules<'_>,
    path: &Path,
    kind: &EventKind,
    modified: bool,
) -> store::Result<Option<Signal>> {
    // A delete hint is not proof of absence. Reconcile from discovery after debounce; an indexed file may be back by
    // then, as after a save by rename, and is then only re-read.
    if matches!(kind, EventKind::Remove(_))
        && let Ok(rel) = ix.root().rel_of(path)
        && !rel.contains('~')
        && !rel.split('/').any(|p| {
            crate::data_name::is_data_component(p)
                || matches!(
                    fold_case(p).as_str(),
                    ".GIT" | ".GITIGNORE" | "NODE_MODULES"
                )
        })
    {
        let writer = ix.writer();
        let found = writer
            .indexed_subtree(&rel)
            .and_then(|under| under.then(|| writer.indexed_file(&rel)).transpose());
        match found {
            Ok(Some(true)) => return Ok(Some(Signal::Removed(rel))),
            Ok(Some(false)) => return Ok(Some(Signal::Packages)),
            Err(e) if e.is_busy() => return Ok(Some(Signal::Packages)),
            Err(e) => return Err(e),
            Ok(None) => (),
        }
    }
    Ok(classify(ix.root(), rules, path, modified))
}

/// [`run`], checking watch coverage before work. A registration cannot report edits made before it was installed.
fn run_with<E: Extractor>(
    ix: &mut Indexer<E>,
    events: &Receiver<notify::Result<Event>>,
    timing: &Timing,
    stop: &AtomicBool,
    resync: &mut dyn FnMut() -> Coverage,
) -> store::Result<()> {
    run_feed(
        ix,
        |wait| events.recv_timeout(wait).map(Notice::from),
        timing,
        stop,
        resync,
    )
}

fn run_feed<E: Extractor>(
    ix: &mut Indexer<E>,
    mut receive: impl FnMut(Duration) -> Result<Notice, RecvTimeoutError>,
    timing: &Timing,
    stop: &AtomicBool,
    resync: &mut dyn FnMut() -> Coverage,
) -> store::Result<()> {
    let root = ix.root().clone();
    let mut rules = None;
    let mut schedule = Schedule {
        next_sweep: Instant::now(),
        deferred: BTreeSet::new(),
    };
    let mut pending = Pending::default();
    let mut force_hash = false;
    let mut packages_current = true;
    #[cfg(feature = "index-diagnostics")]
    let (mut noticed, mut ready) = (None, false);
    #[cfg(feature = "index-diagnostics")]
    let selector = diagnostics::enabled()
        .then(|| std::env::var_os("PROVEMAP_INDEX_DIAGNOSTICS_PATHS"))
        .flatten();
    #[cfg(feature = "index-diagnostics")]
    let targets = selector
        .as_ref()
        .and_then(|input| input.to_str())
        .and_then(selector_paths);
    #[cfg(feature = "index-diagnostics")]
    let selector_status = match (selector.is_some(), targets.is_some()) {
        (_, true) => "configured",
        (true, false) => "invalid",
        (false, false) => "absent",
    };
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now < schedule.next_sweep && pending.due(timing).is_none_or(|due| now < due) {
            let next = pending
                .due(timing)
                .unwrap_or(schedule.next_sweep)
                .min(schedule.next_sweep)
                .min(now + Duration::from_millis(crate::settings::get().watch.stop_poll_ms));
            let notice = receive(next.saturating_duration_since(now));
            #[cfg(feature = "index-diagnostics")]
            let received = notice
                .as_ref()
                .ok()
                .and_then(|event| event.callback)
                .and_then(|_| Stamp::now());
            match notice {
                Ok(Notice {
                    event: Ok(event), ..
                }) if only_reads(&event.kind) => {}
                Ok(Notice {
                    event: Ok(event),
                    #[cfg(feature = "index-diagnostics")]
                    callback,
                }) if !event.need_rescan() => {
                    #[cfg(feature = "index-diagnostics")]
                    let mut accepted = false;
                    #[cfg(feature = "index-diagnostics")]
                    let mut matched = None;
                    // a content or metadata change, not a rename
                    let modified = matches!(
                        event.kind,
                        EventKind::Modify(
                            ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Metadata(_)
                        )
                    );
                    for p in &event.paths {
                        let signal = match &mut rules {
                            Some(rules) => classify_event(ix, rules, p, &event.kind, modified)?,
                            None => ancestor(root.path(), p, modified),
                        };
                        if let Some(signal) = signal {
                            #[cfg(feature = "index-diagnostics")]
                            if event.paths.len() == 1
                                && callback.is_some()
                                && let Some(targets) = &targets
                                && let Signal::Path(rel) | Signal::Removed(rel) = &signal
                            {
                                let identity = crate::index::path_identity(rel);
                                matched = targets
                                    .iter()
                                    .position(|target| *target == identity)
                                    .map(|index| (index, matches!(&signal, Signal::Removed(_))));
                            }
                            if signal == Signal::DiscoveryUnavailable {
                                match ix.discovery_pending() {
                                    Err(error) if error.is_busy() => {}
                                    result => result?,
                                }
                            }
                            pending.add(signal, Instant::now());
                            #[cfg(feature = "index-diagnostics")]
                            {
                                accepted = true;
                            }
                        }
                    }
                    #[cfg(feature = "index-diagnostics")]
                    if accepted {
                        admitted(&mut noticed, callback, received, false, matched);
                    }
                }
                // an overflow (ERROR_NOTIFY_ENUM_DIR) or a watcher error: events were lost
                Ok(_notice) => {
                    pending.add(Signal::Packages, Instant::now());
                    #[cfg(feature = "index-diagnostics")]
                    admitted(&mut noticed, _notice.callback, received, true, None);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(StoreError::Invalid("the watcher stopped".into()));
                }
            }
        }
        let Some((periodic, work)) =
            schedule.select(Instant::now(), timing, &mut pending, |rel| back(&root, rel))
        else {
            continue;
        };
        #[cfg(feature = "index-diagnostics")]
        let mut trace = diagnostics::Activity::start("watch_batch");
        #[cfg(feature = "index-diagnostics")]
        let start = Stamp::now();
        #[cfg(feature = "index-diagnostics")]
        let observed = noticed.take();
        let coverage = index_measure!("watch_resync", resync());
        force_hash |= coverage.force_hash || !coverage.root_available;
        packages_current &= coverage.packages_current;
        if work.packages || force_hash {
            ix.packages_changed();
        }
        let paths = work.paths.into_iter().collect::<Vec<_>>();
        #[cfg(feature = "index-diagnostics")]
        let mut discovery_pending = !coverage.root_available;
        let result = if coverage.root_available {
            let sweep = periodic || work.sweep || force_hash;
            let result = ix.run_attempt(
                &paths,
                sweep,
                periodic || work.head,
                force_hash,
                &mut || std::mem::replace(&mut packages_current, true),
            );
            rules = Some(Rules::new(&root));
            result.map(|report| {
                #[cfg(feature = "index-diagnostics")]
                {
                    discovery_pending = report.discovery_pending;
                }
                if !report.discovery_pending {
                    force_hash = false;
                    #[cfg(feature = "index-diagnostics")]
                    if !ready
                        && coverage.root_watched
                        && let Some(now) = Stamp::now()
                    {
                        diagnostics::emit(
                            "watch_ready",
                            now,
                            serde_json::json!({
                                "batch_id": diagnostics::activity_id(),
                                "published_version": report.version,
                                "selector_status": selector_status,
                                "target_count": targets.as_ref().map(Vec::len),
                            }),
                        );
                        ready = true;
                    }
                }
            })
        } else {
            rules = None;
            ix.discovery_pending()
        };
        #[cfg(feature = "index-diagnostics")]
        let outcome = match &result {
            Ok(_) if discovery_pending => "discovery_pending",
            Ok(_) => "ok",
            Err(error) if error.is_busy() => "busy",
            Err(_) => "error",
        };
        #[cfg(feature = "index-diagnostics")]
        let submitted = paths.len();
        let finished = schedule.finish(periodic, paths, result, timing, Instant::now);
        #[cfg(feature = "index-diagnostics")]
        if let Some(trace) = &mut trace {
            let target_count = targets.as_ref().map_or(0, Vec::len);
            let target_records: Vec<_> = (0..target_count).map(|index| {
                let matched = observed.as_ref().map(|batch| batch.targets[index]).unwrap_or_default();
                let trusted = observed.as_ref().is_some_and(|batch| batch.lost == 0);
                serde_json::json!({
                    "target_index": index,
                    "matched_notifications": matched.count,
                    "matched_removals": matched.removals,
                    "first_notification_unix_ns": matched.first.filter(|_| trusted).and_then(Stamp::unix_ns),
                    "last_notification_unix_ns": matched.last.filter(|_| trusted).and_then(Stamp::unix_ns),
                })
            }).collect();
            trace.finish(serde_json::json!({
                "outcome": outcome,
                "periodic": periodic,
                "trigger": if periodic { "periodic" } else if work.sweep { "watch_sweep" } else { "paths" },
                "submitted_paths": submitted,
                "root_watched": coverage.root_watched && coverage.root_available,
                "first_notification_unix_ns": observed.as_ref().filter(|n| n.accepted > 0 && n.lost == 0).and_then(|n| n.first.unix_ns()),
                "last_notification_unix_ns": observed.as_ref().filter(|n| n.accepted > 0 && n.lost == 0).and_then(|n| n.last.unix_ns()),
                "first_callback_to_batch_ns": observed.as_ref().zip(start).map(|(n, start)| start.since_ns(n.first)),
                "last_callback_to_batch_ns": observed.as_ref().zip(start).map(|(n, start)| start.since_ns(n.last)),
                "callback_queue_sum_ns": observed.as_ref().map(|n| n.queue_ns),
                "admission_sum_ns": observed.as_ref().map(|n| n.admission_ns),
                "accepted_notifications": observed.as_ref().map_or(0, |n| n.accepted),
                "loss_notifications": observed.as_ref().map_or(0, |n| n.lost),
                "selector_status": selector_status,
                "targets": target_records,
            }));
        }
        finished?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Reader, Writer, completion};
    use crate::typescript::TypeScript;

    #[cfg(feature = "index-diagnostics")]
    #[test]
    fn index_diagnostics_selectors_keep_unique_safe_positions() {
        assert_eq!(
            selector_paths(r#"["src/one.rs","src/two.rs"]"#).unwrap(),
            [
                crate::index::path_identity("src/one.rs"),
                crate::index::path_identity("src/two.rs")
            ],
        );
        for invalid in [
            r#"[]"#,
            r#"["../outside.rs"]"#,
            r#"["src/a.rs","src/a.rs"]"#,
        ] {
            assert_eq!(selector_paths(invalid), None);
        }
    }

    /// What `run_with` asks while it has no rules: the root's own entries are not the ancestors' business, though a
    /// `node_modules` that holds the root reports them too, and the data directory's writes must not start an attempt.
    #[test]
    fn the_ancestors_say_nothing_of_what_is_below_the_root() {
        let root = Path::new("x").join("node_modules").join("pkg");
        for name in ["a.ts", ".provemap/graph.db", "node_modules/lib"] {
            assert_eq!(ancestor(&root, &root.join(name), false), None, "{name}");
        }
    }

    /// A data directory spelled with the separator its system takes for part of a name (`\` on Linux, `/` in a
    /// Windows verbatim path) is still one, beside a root inside a `node_modules` too.
    #[test]
    fn the_ancestors_drop_a_data_directory_behind_either_separator() {
        let (base, name) = if cfg!(windows) {
            (r"\\?\C:\x\node_modules", r"\sibling/.provemap")
        } else {
            ("/x/node_modules", r"/sibling\.provemap")
        };
        let root = PathBuf::from(base).join("pkg");
        let path = PathBuf::from(format!("{base}{name}"));
        assert_eq!(
            path.components().count(),
            Path::new(base).components().count() + 1
        );
        assert_eq!(ancestor(&root, &path, false), None);
    }

    #[test]
    fn removal_of_an_indexed_subtree_schedules_discovery_without_probing_it() {
        let base = std::env::temp_dir().join(format!(
            "provemap-delete-hint-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir = base.join("root");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.toy"), "def x\n").unwrap();
        let root = Root::new(&dir).unwrap();
        // Watcher events carry the root's final spelling, not TEMP's (an 8.3 alias on the CI runner).
        let dir = root.path().to_path_buf();
        let writer = Writer::open(&base.join("data")).unwrap().unwrap();
        let mut ix = Indexer::new(root.clone(), writer, crate::toy::Toy);
        ix.sweep().unwrap();
        std::fs::remove_dir_all(dir.join("sub")).unwrap();
        let mut rules = Rules::new(&root);
        let kind = EventKind::Remove(notify::event::RemoveKind::Any);
        let mut pending = Pending::default();
        for (path, expected) in [
            ("sub", Signal::Packages),
            ("sub/a.toy", Signal::Removed("sub/a.toy".into())),
        ] {
            let signal =
                classify_event(&mut ix, &mut rules, &dir.join(path), &kind, false).unwrap();
            assert_eq!(signal, Some(expected));
            pending.add(signal.unwrap(), Instant::now());
        }
        // the file is gone, which the work finds as it is taken
        pending.settle(8, &mut |rel| back(&root, rel));
        assert!(pending.sweep && pending.packages && pending.paths.is_empty());
        #[cfg(windows)]
        assert_eq!(
            classify_event(&mut ix, &mut rules, &dir.join("SUB/A.TOY"), &kind, false).unwrap(),
            Some(Signal::Packages)
        );
        for path in [
            ".git/HEAD",
            ".gitignore",
            "node_modules/.cache/a",
            "untracked.toy",
        ] {
            let abs = dir.join(path);
            assert_eq!(
                classify_event(&mut ix, &mut rules, &abs, &kind, false).unwrap(),
                classify(&root, &mut rules, &abs, false)
            );
        }
        let rename = EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::From));
        let abs = dir.join("sub");
        assert_eq!(
            classify_event(&mut ix, &mut rules, &abs, &rename, false).unwrap(),
            classify(&root, &mut rules, &abs, false)
        );
        assert_ne!(
            classify_event(&mut ix, &mut rules, &dir.join("su"), &kind, false).unwrap(),
            Some(Signal::Packages)
        );
        assert_eq!(
            classify_event(
                &mut ix,
                &mut rules,
                &dir.join(".provemap/graph.db"),
                &kind,
                false
            )
            .unwrap(),
            None
        );
        ix.sweep().unwrap();
        assert!(ix.writer().files().unwrap().is_empty());
        drop(ix);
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
                wait_for(data, |answer| answer.value.discovery_pending);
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
        fn a_node_modules_that_holds_the_root_stays_watched_with_what_is_below_it() {
            let base = std::env::temp_dir().join(format!(
                "provemap-watch-within-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let root = base.join("node_modules").join("pkg");
            std::fs::create_dir_all(&root).unwrap();
            let mut watches = Watches::default();
            let mut backend = WatchBackend {
                active: ActiveWatches::default(),
                reject_once: None,
                reject_unwatch: None,
            };
            for resync in 0..2 {
                // nothing is registered a second time, which would leave a moment with no watch
                backend.reject_once = (resync == 1).then(|| base.join("node_modules"));
                let coverage = watches.resync(&mut backend, &root, Directory::probe);
                assert!(coverage.root_available && !coverage.force_hash, "{resync}");
                // it holds the root's own files, so every sweep reads it again
                assert!(!coverage.packages_current, "{resync}");
                let active = backend.active.lock().unwrap();
                let mode = active.get(&base.join("node_modules"));
                assert_eq!(mode, Some(&RecursiveMode::Recursive), "{resync}");
                assert_eq!(active.get(&base), Some(&RecursiveMode::NonRecursive));
            }
            drop(watches);
            std::fs::remove_dir_all(&base).unwrap();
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
                    wait_for(data, |answer| answer.value.discovery_pending);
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
            check: impl FnOnce(
                &Path,
                &Path,
                &ActiveWatches,
                &std::sync::mpsc::Sender<notify::Result<Event>>,
            ),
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
            let (send, events) = std::sync::mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let worker = std::thread::spawn(move || {
                let timing = Timing {
                    quiet: Duration::ZERO,
                    sweep_every: Duration::from_secs(60),
                    ..Timing::default()
                };
                watch_with(&mut ix, &events, &timing, &worker_stop, watcher)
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
    }

    const SWEEP: Duration = Duration::from_millis(1_200);

    fn at(origin: Instant, ms: u64) -> Instant {
        origin + Duration::from_millis(ms)
    }

    fn timing(quick: u64, quiet: u64, max_delay: u64) -> Timing {
        Timing {
            quick: Duration::from_millis(quick),
            quiet: Duration::from_millis(quiet),
            max_delay: Duration::from_millis(max_delay),
            sweep_every: SWEEP,
            ..Timing::default()
        }
    }

    /// A schedule after startup, with the periodic deadline already armed at +1,200 ms.
    fn armed(origin: Instant) -> Schedule {
        Schedule {
            next_sweep: at(origin, 1_200),
            deferred: BTreeSet::new(),
        }
    }

    fn pending(origin: Instant, ms: u64, signals: impl IntoIterator<Item = Signal>) -> Pending {
        let mut pending = Pending::default();
        for signal in signals {
            pending.add(signal, at(origin, ms));
        }
        pending
    }

    fn path(name: &str) -> Signal {
        Signal::Path(name.into())
    }

    fn names(set: &BTreeSet<String>) -> Vec<&str> {
        set.iter().map(String::as_str).collect()
    }

    fn busy() -> store::Result<()> {
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            None,
        )
        .into())
    }

    fn clock(at: Instant) -> impl Fn() -> Instant {
        move || at
    }

    fn no_clock() -> Instant {
        unreachable!("ordinary work takes no completion sample")
    }

    /// Selects the work due at `at`. Returns the periodic flag, the work and its paths as the loop passes them on.
    fn select(
        schedule: &mut Schedule,
        timing: &Timing,
        pending: &mut Pending,
        at: Instant,
    ) -> (bool, Pending, Vec<String>) {
        let (periodic, mut work) = schedule
            .select(at, timing, pending, |_| false)
            .expect("work is due");
        let paths = std::mem::take(&mut work.paths).into_iter().collect();
        (periodic, work, paths)
    }

    /// Ordinary work on `a.toy` is selected at +100 ms. It hits BUSY at +1,600 ms, after the deadline.
    fn spanning_busy(origin: Instant) -> (Schedule, Timing) {
        let (mut schedule, timing) = (armed(origin), timing(0, 300, 1_000));
        let mut queue = pending(origin, 100, [path("a.toy")]);
        let (periodic, work, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 100));
        assert!(!periodic && !work.sweep && !work.head);
        assert_eq!(paths, ["a.toy"]);
        assert!(schedule.deferred.is_empty() && queue.is_empty());
        let finished = schedule.finish(periodic, paths, busy(), &timing, clock(at(origin, 1_600)));
        assert!(finished.is_ok());
        assert_eq!(names(&schedule.deferred), ["a.toy"]);
        (schedule, timing)
    }

    #[test]
    fn o5_spanning_busy_keeps_deadline() {
        let origin = Instant::now();
        let (schedule, _) = spanning_busy(origin);
        assert_eq!(
            schedule.next_sweep,
            at(origin, 1_200),
            "O5_DEADLINE_RETAINED: ordinary BUSY moved the periodic deadline"
        );
    }

    #[test]
    fn o5_spanning_busy_selects_recovery() {
        let origin = Instant::now();
        let (mut schedule, timing) = spanning_busy(origin);
        let (periodic, work) = schedule
            .select(at(origin, 1_600), &timing, &mut Pending::default(), |_| {
                false
            })
            .expect(
                "O5_RECOVERY_DUE: the deferred path was not selected after the deadline passed",
            );
        assert!(periodic, "O5_RECOVERY_DUE: the selection was not periodic");
        assert_eq!(names(&work.paths), ["a.toy"]);
        assert!(schedule.deferred.is_empty());
    }

    #[test]
    fn o5_early_busy_waits_for_due_work() {
        let origin = Instant::now();
        let (mut schedule, timing) = (armed(origin), timing(0, 300, 1_000));
        let mut queue = pending(origin, 100, [path("a.toy")]);
        let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 100));
        assert!(!periodic);
        schedule
            .finish(periodic, paths, busy(), &timing, no_clock)
            .unwrap();
        assert_eq!(names(&schedule.deferred), ["a.toy"]);
        assert_eq!(schedule.next_sweep, at(origin, 1_200));

        // no immediate retry
        for ms in [200, 300] {
            assert!(
                schedule
                    .select(at(origin, ms), &timing, &mut queue, |_| false)
                    .is_none()
            );
        }
        assert_eq!(names(&schedule.deferred), ["a.toy"]);

        // unrelated due traffic runs without the deferred path
        queue.add(path("b.toy"), at(origin, 900));
        let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 900));
        assert!(!periodic);
        assert_eq!(paths, ["b.toy"]);
        assert_eq!(names(&schedule.deferred), ["a.toy"]);
        schedule
            .finish(periodic, paths, Ok(()), &timing, no_clock)
            .unwrap();
        assert_eq!(schedule.next_sweep, at(origin, 1_200));

        // still not due just before the deadline
        assert!(
            schedule
                .select(at(origin, 1_199), &timing, &mut queue, |_| false)
                .is_none()
        );
        let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 1_200));
        assert!(periodic);
        assert_eq!(paths, ["a.toy"]);
        assert!(schedule.deferred.is_empty());
    }

    #[test]
    fn o5_ordinary_finish_at_boundary() {
        let origin = Instant::now();
        for (result, deferred, recovered) in [
            (Ok(()), vec![], vec![]),
            (busy(), vec!["a.toy"], vec!["a.toy"]),
        ] {
            let (mut schedule, timing) = (armed(origin), timing(0, 300, 1_000));
            let mut queue = pending(origin, 100, [path("a.toy")]);
            let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 100));
            assert!(!periodic);
            // the attempt ends exactly at the deadline, and takes no completion sample
            schedule
                .finish(periodic, paths, result, &timing, no_clock)
                .unwrap();
            assert_eq!(schedule.next_sweep, at(origin, 1_200));
            assert_eq!(names(&schedule.deferred), deferred);
            let (periodic, work, paths) =
                select(&mut schedule, &timing, &mut queue, at(origin, 1_200));
            assert!(periodic && !work.sweep);
            assert_eq!(paths, recovered);
            assert!(schedule.deferred.is_empty());
        }
    }

    #[test]
    fn o5_periodic_busy_rearms() {
        let origin = Instant::now();
        let (mut schedule, timing) = (armed(origin), timing(0, 300, 1_000));
        let mut queue = pending(origin, 1_200, [path("a.toy")]);
        let (periodic, work, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 1_200));
        assert!(periodic, "the deadline was due");
        assert!(!work.sweep && !work.head);
        assert_eq!(paths, ["a.toy"]);

        let samples = std::cell::Cell::new(0);
        let sample = || {
            samples.set(samples.get() + 1);
            at(origin, 1_600)
        };
        schedule
            .finish(periodic, paths, busy(), &timing, sample)
            .unwrap();
        assert_eq!(samples.get(), 1);
        assert_eq!(schedule.next_sweep, at(origin, 2_800));
        assert_eq!(names(&schedule.deferred), ["a.toy"]);

        for ms in [1_600, 2_799] {
            assert!(
                schedule
                    .select(at(origin, ms), &timing, &mut queue, |_| false)
                    .is_none()
            );
        }
        let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 2_800));
        assert!(periodic);
        assert_eq!(paths, ["a.toy"]);
        assert!(schedule.deferred.is_empty());
    }

    #[test]
    fn a_removed_file_waits_as_a_sweep_only_while_it_is_not_back() {
        let origin = Instant::now();
        let removed = |name: &str| Signal::Removed(name.into());
        let timing = timing(50, 300, 1_000);
        let taken = |queue: &mut Pending, ms: u64, there: bool| {
            armed(origin)
                .select(at(origin, ms), &timing, queue, |_| there)
                .map(|(_, work)| {
                    assert!(work.removed.is_empty());
                    (work.paths.len(), work.sweep && work.packages)
                })
        };

        // back at the quick wait: a path update
        let mut queue = pending(origin, 0, [removed("a.toy")]);
        assert_eq!(queue.due(&timing), Some(at(origin, 50)));
        assert_eq!(taken(&mut queue, 50, true), Some((1, false)));

        // not back: held until the quiet wait counted from the hint, and decided again there
        for (there, work) in [(false, (0, true)), (true, (1, false))] {
            let mut queue = pending(origin, 0, [removed("a.toy")]);
            assert_eq!(taken(&mut queue, 50, false), None);
            assert_eq!(queue.due(&timing), Some(at(origin, 300)));
            assert_eq!(taken(&mut queue, 299, there), None);
            assert_eq!(taken(&mut queue, 300, there), Some(work));
        }

        // a later event, such as the rename onto the file, asks again after the quick wait
        let mut queue = pending(origin, 0, [removed("a.toy")]);
        assert_eq!(taken(&mut queue, 50, false), None);
        queue.add(path("a.toy"), at(origin, 100));
        assert_eq!(queue.due(&timing), Some(at(origin, 150)));
        assert_eq!(taken(&mut queue, 150, true), Some((1, false)));

        // a file and its removal hint are one of the few paths
        let saves = |count: usize| {
            (0..count).flat_map(|i| {
                let name = format!("{i}.toy");
                [removed(&name), path(&name)]
            })
        };
        let mut queue = pending(origin, 0, saves(8));
        assert_eq!(queue.due(&timing), Some(at(origin, 50)));
        assert_eq!(taken(&mut queue, 50, true), Some((8, false)));

        // more than a few: one sweep reads them, whether they are back or not
        let mut queue = pending(origin, 0, saves(9));
        assert_eq!(queue.due(&timing), Some(at(origin, 300)));
        assert_eq!(taken(&mut queue, 300, true), Some((9, true)));

        // the periodic sweep takes what is pending at once, and the maximum delay is not passed
        let mut queue = pending(origin, 1_200, [removed("a.toy")]);
        assert_eq!(taken(&mut queue, 1_200, false), Some((0, true)));
        let mut queue = pending(origin, 0, [removed("a.toy")]);
        queue.add(removed("a.toy"), at(origin, 990));
        assert_eq!(taken(&mut queue, 1_000, false), Some((0, true)));
    }

    #[test]
    fn o5_periodic_beats_debounce() {
        let origin = Instant::now();
        let (mut schedule, timing) = (armed(origin), timing(1_000, 1_000, 5_000));
        schedule
            .deferred
            .extend(["old.toy".to_string(), "a.toy".into()]);
        // the debounce of this traffic ends at +2,100 ms, after the deadline
        let mut queue = pending(origin, 1_100, [path("a.toy"), path("b.toy")]);
        assert!(
            schedule
                .select(at(origin, 1_199), &timing, &mut queue, |_| false)
                .is_none()
        );
        assert_eq!(names(&queue.paths), ["a.toy", "b.toy"]);
        assert_eq!(names(&schedule.deferred), ["a.toy", "old.toy"]);

        let (periodic, work, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 1_200));
        assert!(periodic && !work.sweep && !work.head);
        assert_eq!(paths, ["a.toy", "b.toy", "old.toy"]);
        assert!(queue.is_empty() && queue.paths.is_empty());
        assert!(schedule.deferred.is_empty());
        schedule
            .finish(periodic, paths, Ok(()), &timing, clock(at(origin, 1_250)))
            .unwrap();
        assert_eq!(schedule.next_sweep, at(origin, 2_450));
    }

    #[test]
    fn o5_requested_work_and_fatal_errors() {
        let origin = Instant::now();
        let (mut schedule, timing) = (armed(origin), timing(0, 0, 1_000));
        // a requested sweep and a HEAD change run before the deadline without rearming it
        for (signal, sweep, head) in [(Signal::Sweep, true, false), (Signal::Head, false, true)] {
            let mut queue = pending(origin, 100, [signal]);
            let (periodic, work, paths) =
                select(&mut schedule, &timing, &mut queue, at(origin, 100));
            assert!(!periodic);
            assert_eq!((work.sweep, work.head), (sweep, head));
            assert!(paths.is_empty());
            schedule
                .finish(periodic, paths, Ok(()), &timing, no_clock)
                .unwrap();
            assert_eq!(schedule.next_sweep, at(origin, 1_200));
        }

        // a fatal error is returned as it is and defers nothing, whether ordinary or periodic
        let mut queue = pending(origin, 200, [path("a.toy")]);
        let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 200));
        let fatal = || Err(StoreError::Invalid("fatal".into()));
        let error = schedule
            .finish(periodic, paths, fatal(), &timing, no_clock)
            .unwrap_err();
        assert!(matches!(&error, StoreError::Invalid(message) if message == "fatal"));
        assert!(schedule.deferred.is_empty());
        assert_eq!(schedule.next_sweep, at(origin, 1_200));

        let mut queue = pending(origin, 1_200, [path("b.toy")]);
        let (periodic, _, paths) = select(&mut schedule, &timing, &mut queue, at(origin, 1_200));
        assert!(periodic);
        let error = schedule
            .finish(periodic, paths, fatal(), &timing, clock(at(origin, 1_300)))
            .unwrap_err();
        assert!(matches!(&error, StoreError::Invalid(message) if message == "fatal"));
        assert!(schedule.deferred.is_empty());
    }

    #[test]
    fn o5_watch_resyncs_when_a_missed_head_event_promotes_an_ordinary_edit() {
        assert_ambient_scan_refreshed("promoted", |_| false);
    }

    #[test]
    fn o5_watch_refreshes_packages_when_recursive_coverage_is_established() {
        let mut watcher = notify::recommended_watcher(|_: notify::Result<Event>| {}).unwrap();
        let mut watches = Watches::default();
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
        assert_ambient_scan_refreshed("unavailable-probe", move |root| {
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
        // Native events use the registered root even when TEMP uses an 8.3 alias.
        let unrelated = watched_root.path().join("healthy.ts");
        let (send, events) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = std::thread::spawn(move || {
            let timing = Timing {
                quick: Duration::ZERO,
                sweep_every: Duration::from_secs(60),
                ..Timing::default()
            };
            run_with(&mut ix, &events, &timing, &worker_stop, &mut || Coverage {
                packages_current: resync(&watched_root),
                ..Coverage::INTACT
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
