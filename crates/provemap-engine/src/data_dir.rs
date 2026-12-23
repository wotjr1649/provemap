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
pub const SCHEMA_VERSION: u32 = 8;

/// A graph-content limit's default as an identity value; a limit past `u32::MAX` fails the build.
const fn limit(value: u64) -> u32 {
    assert!(value <= u32::MAX as u64);
    value as u32
}

/// Every component whose output the graph stores, with its version or default value (spec 0002 Contracts, "Engine
/// identity"): the schema, the extractor and resolver of every tier-2 language the build contains, and the default of
/// every graph-content limit (docs/changes/0001-poc/settings-limit-inventory.md, class "Graph"). Bump a version
/// whenever its output changes, so builds that store different graphs use different directories; the limit entries
/// read the limit constants, so a changed default changes the engine id without a manual step. S7's settings loader
/// puts configured values here instead of the defaults.
pub const COMPONENTS: &[(&str, u32)] = &[
    ("schema", SCHEMA_VERSION),
    ("detector", crate::detect::DETECTOR_VERSION),
    ("extractor.rust", crate::rust::EXTRACTOR_VERSION),
    ("resolver.rust", crate::rust::RESOLVER_VERSION),
    ("extractor.typescript", crate::typescript::EXTRACTOR_VERSION),
    ("resolver.typescript", crate::typescript::RESOLVER_VERSION),
    ("extractor.go", crate::tier1::go::SPEC.extractor_version),
    ("resolver.go", crate::tier1::go::SPEC.resolver_version),
    ("extractor.java", crate::tier1::java::SPEC.extractor_version),
    ("resolver.java", crate::tier1::java::SPEC.resolver_version),
    (
        "extractor.javascript",
        crate::tier1::javascript::SPEC.extractor_version,
    ),
    (
        "resolver.javascript",
        crate::tier1::javascript::SPEC.resolver_version,
    ),
    (
        "extractor.python",
        crate::tier1::python::SPEC.extractor_version,
    ),
    (
        "resolver.python",
        crate::tier1::python::SPEC.resolver_version,
    ),
    ("extractor.markdown", crate::markdown::EXTRACTOR_VERSION),
    ("resolver.markdown", crate::markdown::RESOLVER_VERSION),
    ("graph.markdown.max_candidates", 10),
    (
        "graph.inputs.max_file_bytes",
        limit(crate::confine::MAX_FILE),
    ),
    (
        "graph.inputs.binary_probe_bytes",
        limit(crate::index::BINARY_PROBE_BYTES as u64),
    ),
    (
        "graph.inputs.exclude_text_bytes",
        limit(crate::discover::EXCLUDE_TEXT_BYTES),
    ),
    (
        "graph.detect.head_bytes",
        limit(crate::detect::HEAD_BYTES as u64),
    ),
    (
        "graph.parse_timeout_ms",
        limit(crate::index::PARSE_LIMIT.as_millis() as u64),
    ),
    (
        "graph.rust.extract_depth",
        limit(crate::rust::extract::MAX_DEPTH as u64),
    ),
    (
        "graph.rust.extract_max_links",
        limit(crate::rust::extract::MAX_LINKS as u64),
    ),
    (
        "graph.rust.resolve_max_work",
        limit(crate::rust::resolve::MAX_WORK as u64),
    ),
    (
        "graph.rust.resolve_max_nesting",
        limit(crate::rust::resolve::MAX_NESTING as u64),
    ),
    (
        "graph.rust.max_candidates",
        limit(crate::rust::resolve::MAX_CANDIDATES as u64),
    ),
    (
        "graph.rust.crate_context_steps",
        limit(crate::rust::resolve::CRATE_CONTEXT_STEPS as u64),
    ),
    (
        "graph.rust.module_visibility_steps",
        limit(crate::rust::resolve::MODULE_VISIBILITY_STEPS as u64),
    ),
    (
        "graph.rust.macro_scope_steps",
        limit(crate::rust::resolve::MACRO_SCOPE_STEPS as u64),
    ),
    (
        "graph.typescript.ignore_text_bytes",
        limit(crate::typescript::IGNORE_TEXT_BYTES as u64),
    ),
    (
        "graph.typescript.extendable_json_bytes",
        limit(crate::typescript::EXTENDABLE_JSON_BYTES as u64),
    ),
    (
        "graph.typescript.extract_depth",
        limit(crate::typescript::extract::MAX_DEPTH as u64),
    ),
    (
        "graph.typescript.receiver_chain_segments",
        limit(crate::typescript::extract::MAX_CHAIN as u64),
    ),
    (
        "graph.typescript.max_declarations",
        limit(crate::typescript::extract::MAX_DECLS as u64),
    ),
    (
        "graph.typescript.resolve_max_work",
        limit(crate::typescript::resolve::MAX_WORK as u64),
    ),
    (
        "graph.typescript.resolve_max_nesting",
        limit(crate::typescript::resolve::MAX_NESTING as u64),
    ),
    (
        "graph.typescript.max_candidates",
        limit(crate::typescript::resolve::MAX_CANDIDATES as u64),
    ),
    (
        "graph.typescript.receiver_unknown_max_candidates",
        limit(crate::typescript::resolve::MAX_NAME_CANDIDATES as u64),
    ),
    (
        "graph.typescript.extends_max_depth",
        limit(crate::typescript::modules::MAX_EXTENDS as u64),
    ),
    (
        "graph.typescript.project_reference_max_configs",
        limit(crate::typescript::modules::MAX_PROJECT_REFERENCES as u64),
    ),
    (
        "graph.typescript.ambient_max_entries",
        limit(crate::typescript::packages::MAX_ENTRIES as u64),
    ),
    (
        "graph.typescript.ambient_max_files",
        limit(crate::typescript::packages::MAX_FILES as u64),
    ),
    (
        "graph.typescript.ambient_max_bytes",
        limit(crate::typescript::packages::MAX_BYTES),
    ),
    (
        "graph.typescript.ambient_max_file_bytes",
        limit(crate::typescript::packages::MAX_FILE_BYTES),
    ),
    (
        "graph.typescript.ambient_timeout_ms",
        limit(crate::typescript::packages::MAX_TIME.as_millis() as u64),
    ),
];

/// The identity text of a component list, one `name=version` line each: what the engine id hashes.
pub fn components_text_of(components: &[(&str, u32)]) -> String {
    components
        .iter()
        .map(|(name, version)| format!("{name}={version}\n"))
        .collect()
}

fn short_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex()[..16].to_string()
}

/// First 16 hex digits of BLAKE3 over the schema and every extractor and resolver version.
pub fn engine_id(components: &[(&str, u32)]) -> String {
    short_hash(&components_text_of(components))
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
            window: crate::settings::reset_wait(),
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
