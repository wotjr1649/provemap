//! Where a root's graph lives and who may write it (docs/architecture.md §2): the engine and repository ids, the
//! product's placement of the data directory (refusals, pin, initialization protocol, owner record, admission) and the
//! writer lease.

use crate::confine::{Root, fold_case, local_components};
use crate::pin::Pin;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The schema of graph.db; part of the engine id.
pub const SCHEMA_VERSION: u32 = 2;

/// Every component whose output the graph stores, with its version. Bump a version whenever its output changes, so
/// builds that store different graphs use different directories.
pub const COMPONENTS: &[(&str, u32)] = &[("schema", SCHEMA_VERSION)];

fn short_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex()[..16].to_string()
}

/// First 16 hex digits of BLAKE3 over the schema and every extractor and resolver version.
pub fn engine_id(components: &[(&str, u32)]) -> String {
    short_hash(
        &components
            .iter()
            .map(|(name, version)| format!("{name}={version}\n"))
            .collect::<String>(),
    )
}

/// First 16 hex digits of BLAKE3 over the canonical root path, case-folded on Windows.
/// The caller passes the root as root resolution canonicalised it.
pub fn repo_id(canonical_root: &str) -> String {
    if cfg!(windows) {
        // One-to-one simple upper-casing, like NTFS's case table (no "ß" → "SS" expansion).
        let folded: String = canonical_root
            .chars()
            .map(|c| {
                let mut upper = c.to_uppercase();
                match (upper.next(), upper.next()) {
                    (Some(u), None) => u,
                    _ => c,
                }
            })
            .collect();
        short_hash(&folded)
    } else {
        short_hash(canonical_root)
    }
}

/// `<base>\provemap\repos\<repo-id>\<engine-id>`; `base` is %LOCALAPPDATA% in production.
pub fn data_dir(base: &Path, canonical_root: &str, engine_id: &str) -> PathBuf {
    base.join("provemap")
        .join("repos")
        .join(repo_id(canonical_root))
        .join(engine_id)
}

/// %LOCALAPPDATA%.
pub fn default_base() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))
}

/// The writer lease: an exclusive OS lock on `writer.lock`, released when the process exits.
#[derive(Debug)]
pub struct Lease {
    _file: File,
}

impl Lease {
    /// Takes the lease, or returns `None` while another process or handle holds it. Low-level: it creates `dir` and
    /// every missing parent without any check, so it does not enforce the product's data placement (§2); the product
    /// opens through [`crate::store::Writer::open_placed`].
    pub fn try_acquire(dir: &Path) -> io::Result<Option<Lease>> {
        fs::create_dir_all(dir)?;
        Self::acquire_in(dir)
    }

    /// Takes the lease in a directory that already exists and has been admitted (never creates a directory).
    pub(crate) fn acquire_in(dir: &Path) -> io::Result<Option<Lease>> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("writer.lock"))?;
        match fs4::FileExt::try_lock(&file) {
            Ok(()) => Ok(Some(Lease { _file: file })),
            Err(fs4::TryLockError::WouldBlock) => Ok(None),
            Err(fs4::TryLockError::Error(e)) => Err(e),
        }
    }
}

// ---- The product's placement of the data directory (docs/architecture.md §2, spec B10) ----

/// The file that labels an engine directory with its owner (written before any other file in it).
pub const OWNER_RECORD: &str = "owner.record";
/// Names an engine directory may hold: the record, the lock, the database, its SQLite sidecars and the reset marker.
pub(crate) const ENGINE_FILES: [&str; 7] = [
    OWNER_RECORD,
    "writer.lock",
    "graph.db",
    "graph.db-wal",
    "graph.db-shm",
    "graph.db-journal",
    "graph.db.reset",
];
/// The ignore file of the base directory; its bytes.
pub(crate) const IGNORE_FILE: &str = ".gitignore";
pub(crate) const IGNORE_BYTES: &[u8] = b"*\n";
/// The most a call waits for a creator that holds its new directory exclusively (architecture §2).
pub const INIT_WINDOW: Duration = crate::store::MAX_WAIT;

/// The exact bytes of an owner record: a magic line, the record version, the repo-id and the engine-id.
pub fn owner_record(repo_id: &str, engine_id: &str) -> Vec<u8> {
    format!("provemap-data-owner\nversion=1\nrepo-id={repo_id}\nengine-id={engine_id}\n")
        .into_bytes()
}

/// Where the data directory of a root goes. Chosen by whoever launches the engine; never by repository content.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Placement {
    /// `<base>\provemap\repos\<repo-id>\<engine-id>`; `base` is %LOCALAPPDATA% in production.
    External { base: PathBuf },
    /// `<root>\.provemap\<engine-id>`: inside the analysed root, only when the launcher enables it explicitly (spec
    /// B10(b)); never chosen from repository content.
    InRepository,
}

/// Why a placement was refused (stable codes; the message names the path).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The data directory equals, contains or lies inside the analysed root.
    InsideRoot,
    /// The data directory or an ancestor holds `.git`.
    InGitWorktree,
    /// The data directory or an ancestor is itself a repository directory (`HEAD`, `objects`, `refs`).
    RepositoryDir,
    /// A reparse point, UNC or device path, unreadable ancestor, changed path or missing identity: no decision.
    Undecidable,
    /// A creator held the directory past the bounded wait.
    InitIncomplete,
    /// The engine directory is unlabelled, labelled for another root or engine, empty or half written.
    NotOwned,
    /// The engine directory holds something that is not provemap's own file.
    ForeignEntry,
    /// A reader found no graph for this root and engine yet (readers never create).
    NotCreated,
    /// `GIT_DIR`, `GIT_WORK_TREE` or `GIT_INDEX_FILE` is set: git's own view of the repository is not the one on disk.
    EnvGit,
    /// The git index could not be read and proved well formed, so it is not known whether `.provemap` is tracked.
    IndexUnknown,
    /// The git index tracks a path whose first component is `.provemap` (or a spelling Windows resolves to it).
    IndexTracked,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::InsideRoot => "inside_root",
            Reason::InGitWorktree => "in_git_worktree",
            Reason::RepositoryDir => "repository_dir",
            Reason::Undecidable => "undecidable",
            Reason::InitIncomplete => "init_incomplete",
            Reason::NotOwned => "not_owned",
            Reason::ForeignEntry => "foreign_entry",
            Reason::NotCreated => "not_created",
            Reason::EnvGit => "env_git",
            Reason::IndexUnknown => "index_unknown",
            Reason::IndexTracked => "index_tracked",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlacementError {
    #[error("data location refused ({}): {message}", .reason.as_str())]
    Refused { reason: Reason, message: String },
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl PlacementError {
    pub fn reason(&self) -> Option<Reason> {
        match self {
            PlacementError::Refused { reason, .. } => Some(*reason),
            PlacementError::Io(_) => None,
        }
    }
}

/// A checked and pinned engine directory. Holding it keeps the directory and its ancestors from being renamed or
/// deleted; the placed writer and reader keep it for their whole life.
#[derive(Debug)]
pub struct Admitted {
    pub(crate) dir: PathBuf,
    /// Held for its handle only.
    pub(crate) _pin: Pin,
}

impl Admitted {
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// The directories provemap creates with a first file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `<base>\provemap` (first file `.gitignore`).
    Base,
    /// `<root>\.provemap` (first file `.gitignore`).
    ProvemapDir,
    /// An engine directory (first file `owner.record`).
    Engine,
}

/// The points at which a test can pause or stop a call (see [`Hooks`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Point {
    /// A new first-file directory exists and is held exclusively; its first file is not yet created.
    DirCreated(Kind),
    /// The first file is open and half written.
    FirstFileOpen(Kind),
    /// The creator has closed its exclusive handle and not yet reopened the directory shared.
    HandOver(Kind),
    /// About to open a pin on this path.
    BeforePin(PathBuf),
    /// In-repository mode: the git index was read and does not track `.provemap`; nothing is created yet.
    IndexRead,
    /// The engine directory is admitted and pinned; the lease is not yet taken.
    Admitted,
}

/// The answer of an attribute probe: attributes and reparse tag, or `None` for a missing path.
pub type ProbeResult = io::Result<Option<(u32, u32)>>;

/// Test-only injection points. The public constructors pass [`Hooks::none`]. A hook that returns an error stops the
/// call at that point exactly as a crash would: nothing is cleaned up.
#[doc(hidden)]
pub struct Hooks<'a> {
    pub at: &'a dyn Fn(Point) -> io::Result<()>,
    /// Overrides the attribute probe of one path (`Some`); `None` falls through to the real probe.
    pub probe: &'a dyn Fn(&Path) -> Option<ProbeResult>,
    /// The bounded wait for a creator that holds its directory (default [`INIT_WINDOW`]).
    pub window: Duration,
    /// Overrides the process environment (`None` is "not set"); the public constructors read the real one.
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
}

fn real_env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

fn no_at(_: Point) -> io::Result<()> {
    Ok(())
}

fn no_probe(_: &Path) -> Option<ProbeResult> {
    None
}

impl Hooks<'static> {
    pub fn none() -> Hooks<'static> {
        Hooks {
            at: &no_at,
            probe: &no_probe,
            window: INIT_WINDOW,
            env: &real_env,
        }
    }
}

/// Whether two absolute local paths overlap: equal, or one contains the other (components compared case-insensitively
/// as the file system does; `\\?\\` forms are read as plain ones). Refuses what cannot be read as local paths.
pub fn overlaps(a: &Path, b: &Path) -> Result<bool, String> {
    let fold = |p: &Path| {
        local_components(p)
            .map(|c| c.iter().map(|s| fold_case(s)).collect::<Vec<_>>())
            .map_err(|r| format!("{}: {r}", p.display()))
    };
    let (a, b) = (fold(a)?, fold(b)?);
    let n = a.len().min(b.len());
    Ok(a[..n] == b[..n])
}

/// Checks the data location of `root` and creates what is missing, as the writer does (architecture §2). Everything
/// before the first create is read-only; a refusal leaves the file system as it was found.
pub fn admit_for_writer(
    root: &Root,
    placement: &Placement,
    engine_id: &str,
) -> Result<Admitted, PlacementError> {
    admit_with(root, placement, engine_id, true, &Hooks::none())
}

/// The reader's side: the same checks, but it never creates anything and answers `NotCreated` where a writer would
/// have created a directory.
pub fn admit_for_reader(
    root: &Root,
    placement: &Placement,
    engine_id: &str,
) -> Result<Admitted, PlacementError> {
    admit_with(root, placement, engine_id, false, &Hooks::none())
}

#[doc(hidden)]
pub fn admit_with(
    root: &Root,
    placement: &Placement,
    engine_id: &str,
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, PlacementError> {
    crate::placement::admit(root, placement, engine_id, write, hooks)
}
