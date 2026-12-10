//! The graph database: schema, `db_epoch`, write and read protocols, read-your-writes by version and the canonical
//! dump (docs/architecture.md §2, §5, §11).

mod format;
pub(crate) mod native;
pub(crate) mod queue;

use crate::data_dir::{COMPONENTS, Lease};
use crate::model::{Edge, FileFacts, Span};
use format::RESET_MARK;
use rusqlite::config::DbConfig;
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The writer runs `wal_checkpoint(RESTART)` after a commit that leaves the WAL larger than this.
pub const WAL_CHECKPOINT_BYTES: u64 = 64 << 20;
/// The longest a reader waits for `min_version` (architecture §10).
pub const MAX_WAIT: Duration = Duration::from_millis(2000);
pub(crate) const POLL: Duration = Duration::from_millis(10);
const BUSY: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Invalid(String),
    #[error("incompatible store: {0}")]
    Incompatible(&'static str),
    #[error("the store is not initialized")]
    NotInitialized,
    #[error("corrupt database: {0}")]
    Corrupt(String),
    #[error("cannot confirm transaction cleanup: {0}")]
    Cleanup(String),
    #[error("discovery rules or enumeration are unavailable")]
    DiscoveryUnavailable,
    #[error("input_pending: {0:?}")]
    InputPending(Box<Completion>),
    #[error("watcher path payload exhausted")]
    WatchPayload,
    /// A native record's object did not verify at its read: the watch falls back to full recovery.
    #[error("watcher identity evidence did not verify")]
    WatchUnverified,
    #[error("graph version {version} committed; checkpoint failed: {error}")]
    Maintenance {
        version: u64,
        error: Box<StoreError>,
    },
    #[error(transparent)]
    WatchBackend(Box<WatchBackendError>),
}

/// The watch producer could not be stopped or replaced as docs/architecture.md §4 requires. It always has a cause; a
/// loop error that ended the same session and a failed loss-marker write are kept beside it.
#[derive(Debug)]
pub struct WatchBackendError {
    cause: BackendCause,
    during: Option<Box<StoreError>>,
    marker: Option<Box<StoreError>>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendCause {
    #[error("{unproven} native watch read(s) were not proven drained before the deadline")]
    DrainTimeout { unproven: usize },
    #[error("the name-only replacement watcher could not be constructed: {0}")]
    ReplacementFailed(std::io::Error),
    #[error("the watch registration generation counter overflowed")]
    GenerationOverflow,
}

impl WatchBackendError {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn new(
        cause: BackendCause,
        during: Option<StoreError>,
        marker: Option<StoreError>,
    ) -> Self {
        Self {
            cause,
            during: during.map(Box::new),
            marker: marker.map(Box::new),
        }
    }

    pub fn cause(&self) -> &BackendCause {
        &self.cause
    }

    /// The loop error that ended the session before teardown failed.
    pub fn during(&self) -> Option<&StoreError> {
        self.during.as_deref()
    }

    /// The loss marker could not be persisted: the obligation stands, nothing claims it was written.
    pub fn marker(&self) -> Option<&StoreError> {
        self.marker.as_deref()
    }
}

impl std::fmt::Display for WatchBackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "watch backend failed: {}", self.cause)?;
        if let Some(during) = &self.during {
            write!(f, "; the loop had failed: {during}")?;
        }
        if let Some(marker) = &self.marker {
            write!(f, "; the watch-loss marker was not written: {marker}")?;
        }
        Ok(())
    }
}

impl std::error::Error for WatchBackendError {}

pub type Result<T> = std::result::Result<T, StoreError>;

impl StoreError {
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Sqlite(e) if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputFailure {
    IoError,
    ParseTimeout,
    ParseError,
    ParsePanic,
    ScanIoError,
}

impl InputFailure {
    pub(crate) fn parse_status(self) -> &'static str {
        match self {
            Self::IoError => "io_error",
            Self::ParseTimeout => "parse_timeout",
            Self::ParseError => "parse_error",
            Self::ParsePanic => "parse_panic",
            Self::ScanIoError => "scan_io_error",
        }
    }

    pub(crate) fn from_parse_status(status: &str) -> Option<Self> {
        match status {
            "parse_timeout" => Some(Self::ParseTimeout),
            "parse_error" => Some(Self::ParseError),
            "parse_panic" => Some(Self::ParsePanic),
            _ => None,
        }
    }
}

pub type FailedInputs = BTreeMap<String, InputFailure>;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RehashOwed {
    Target(Option<String>),
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    pub watch_recovery_pending: bool,
    pub failed_inputs: FailedInputs,
    pub full_sweep_seen: bool,
    pub discovery_pending: bool,
    pub rehash_owed: Option<RehashOwed>,
}

impl Progress {
    fn read(conn: &Connection) -> Result<Self> {
        let parse_error = |e: serde_json::Error| invalid(format!("invalid input progress: {e}"));
        let failed_inputs = match meta(conn, "failed_inputs")? {
            Some(text) => serde_json::from_str::<Vec<_>>(&text)
                .map_err(parse_error)?
                .into_iter()
                .collect(),
            None => FailedInputs::new(),
        };
        let rehash_owed = match meta(conn, "rehash_owed")? {
            Some(text) => serde_json::from_str(&text).map_err(parse_error)?,
            None => None,
        };
        Ok(Self {
            failed_inputs,
            watch_recovery_pending: watch_recovery_pending(conn)?,
            full_sweep_seen: meta(conn, "full_sweep_seen")?.as_deref() == Some("true"),
            discovery_pending: meta(conn, "discovery_pending")?.as_deref() == Some("true"),
            rehash_owed,
        })
    }
}

/// Health of the same persisted snapshot as the graph data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// Number of named queued paths. Discovery health separately reports work of unknown scope.
    pub queued_count: i64,
    pub failed_inputs: FailedInputs,
    pub full_sweep_seen: bool,
    pub discovery_pending: bool,
    pub rehash_owed: Option<RehashOwed>,
    pub retryable_parses: Vec<String>,
}

impl Completion {
    pub fn index_state(&self) -> &'static str {
        if self.full_sweep_seen
            && self.queued_count == 0
            && self.failed_inputs.is_empty()
            && !self.discovery_pending
            && self.rehash_owed.is_none()
            && self.retryable_parses.is_empty()
        {
            "ready"
        } else {
            "building"
        }
    }

    pub fn require_ready(&self) -> Result<()> {
        if self.index_state() == "ready" {
            Ok(())
        } else {
            Err(invalid(format!("incomplete index: {self:?}")))
        }
    }
}

pub fn completion(conn: &Connection) -> Result<Completion> {
    let progress = Progress::read(conn)?;
    Ok(Completion {
        queued_count: conn.query_row("SELECT count(*) FROM queue", [], |row| row.get(0))?,
        failed_inputs: progress.failed_inputs,
        full_sweep_seen: progress.full_sweep_seen,
        // Effective health: admission, full recovery or stat health (revision 15).
        discovery_pending: progress.discovery_pending
            || progress.watch_recovery_pending
            || watch_stat_pending(conn)?,
        rehash_owed: progress.rehash_owed,
        retryable_parses: strings(
            conn,
            "SELECT path FROM files WHERE parse_status IN ('parse_timeout', 'parse_error', 'parse_panic') ORDER BY path",
        )?,
    })
}

fn strings(conn: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(sql)?;
    Ok(stmt
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Full, untruncated diagnostic list. Normal readers use summaries or requested-path membership.
pub fn queued_paths(conn: &Connection) -> Result<Vec<String>> {
    strings(conn, "SELECT path FROM queue ORDER BY path")
}

/// Visits the named queue one borrowed row at a time, in normalized path identity order.
pub fn visit_queued_paths(conn: &Connection, visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    queue::visit(conn, false, visit)
}

fn watch_recovery_pending(conn: &Connection) -> Result<bool> {
    Ok(meta(conn, queue::RECOVERY)?.as_deref() == Some("true"))
}

pub(crate) fn watch_stat_pending(conn: &Connection) -> Result<bool> {
    Ok(meta(conn, native::STAT_PENDING)?.as_deref() == Some("true"))
}

pub(crate) fn has_retryable_parse(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM files WHERE parse_status IN ('parse_timeout', 'parse_error', 'parse_panic'))",
        [],
        |row| row.get(0),
    )?)
}

/// Returns the pending spelling of one requested path according to the writer's path identity.
pub fn queued_path(conn: &Connection, path: &str) -> Result<Option<String>> {
    queue::matched(conn, &crate::index::path_identity(path))
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;
CREATE TABLE queue (
    identity TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    origins INTEGER NOT NULL CHECK (origins BETWEEN 1 AND 3),
    active INTEGER NOT NULL DEFAULT 0 CHECK (active IN (0, 1))
) WITHOUT ROWID;
CREATE INDEX queue_watch ON queue(identity) WHERE origins & 1;
CREATE TABLE files (
    path TEXT PRIMARY KEY, language TEXT, encoding TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
    hash TEXT NOT NULL, parse_status TEXT NOT NULL, error_ranges TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE symbols (
    path TEXT NOT NULL, kind TEXT NOT NULL, qualified_name TEXT NOT NULL, ordinal INTEGER NOT NULL, name TEXT NOT NULL,
    name_start INTEGER NOT NULL, name_end INTEGER NOT NULL, item_start INTEGER NOT NULL, item_end INTEGER NOT NULL,
    signature TEXT, visibility TEXT, attributes TEXT NOT NULL,
    parent_kind TEXT, parent_qualified_name TEXT, parent_ordinal INTEGER,
    PRIMARY KEY (path, kind, qualified_name, ordinal)
) WITHOUT ROWID;
CREATE INDEX symbols_name ON symbols (name);
CREATE INDEX symbols_qualified_name ON symbols (qualified_name);
CREATE TABLE sites (
    path TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL,
    qualifier TEXT,
    PRIMARY KEY (path, start, end, kind)
) WITHOUT ROWID;
CREATE INDEX sites_name ON sites (name);
CREATE TABLE edges (
    site_path TEXT NOT NULL, site_start INTEGER NOT NULL, site_end INTEGER NOT NULL, site_kind TEXT NOT NULL,
    kind TEXT NOT NULL, status TEXT NOT NULL, reason TEXT, decider TEXT NOT NULL, count INTEGER,
    PRIMARY KEY (site_path, site_start, site_end, site_kind)
) WITHOUT ROWID;
CREATE TABLE edge_targets (
    site_path TEXT NOT NULL, site_start INTEGER NOT NULL, site_end INTEGER NOT NULL, site_kind TEXT NOT NULL,
    path TEXT NOT NULL, kind TEXT NOT NULL, qualified_name TEXT NOT NULL, ordinal INTEGER NOT NULL,
    PRIMARY KEY (site_path, site_start, site_end, site_kind, path, kind, qualified_name, ordinal)
) WITHOUT ROWID;
CREATE INDEX edge_targets_target ON edge_targets (path, kind, qualified_name, ordinal);
CREATE TABLE anchors (
    path TEXT NOT NULL, anchor TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL, explicit INTEGER NOT NULL,
    text TEXT,
    PRIMARY KEY (path, anchor, start)
) WITHOUT ROWID;
CREATE TABLE names (id INTEGER PRIMARY KEY, path TEXT NOT NULL, text TEXT NOT NULL);
CREATE INDEX names_path ON names (path);
CREATE VIRTUAL TABLE names_fts USING fts5 (text, content = 'names', content_rowid = 'id', tokenize = 'trigram');
CREATE TRIGGER names_insert AFTER INSERT ON names BEGIN
    INSERT INTO names_fts (rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER names_delete AFTER DELETE ON names BEGIN
    INSERT INTO names_fts (names_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TABLE native_ids (
    path TEXT PRIMARY KEY REFERENCES files (path) ON DELETE CASCADE,
    volume BLOB NOT NULL CHECK (length(volume) = 8),
    file_id BLOB NOT NULL CHECK (length(file_id) = 16)
) WITHOUT ROWID;
CREATE INDEX native_ids_id ON native_ids (volume, file_id);
CREATE TABLE native_debt (
    identity TEXT PRIMARY KEY,
    reg_volume BLOB NOT NULL CHECK (length(reg_volume) = 8),
    root_id BLOB NOT NULL CHECK (length(root_id) = 16),
    generation INTEGER NOT NULL,
    volume BLOB NOT NULL CHECK (length(volume) = 8),
    file_id BLOB NOT NULL CHECK (length(file_id) = 16),
    parent_id BLOB NOT NULL CHECK (length(parent_id) = 16),
    kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 2),
    roles INTEGER NOT NULL CHECK (roles BETWEEN 1 AND 15)
) WITHOUT ROWID;
CREATE TRIGGER native_debt_dequeued AFTER DELETE ON queue BEGIN
    DELETE FROM native_debt WHERE identity = old.identity;
END;
CREATE TRIGGER native_debt_unwatched AFTER UPDATE OF origins ON queue WHEN new.origins & 1 = 0 BEGIN
    DELETE FROM native_debt WHERE identity = new.identity;
END;
";

fn db_path(dir: &Path) -> PathBuf {
    dir.join("graph.db")
}

/// Empties a database in place: forget every schema object, then `VACUUM` writes a fresh, empty file through the WAL.
/// Only the schema page is read, so damage elsewhere does not stop it, and unlike deleting it succeeds while readers
/// hold the file open (Windows refuses to delete such a file).
fn reset_db(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "writable_schema", true)?;
    let cleared = conn.execute_batch("DELETE FROM sqlite_schema");
    conn.pragma_update(None, "writable_schema", false)?;
    cleared?;
    Ok(conn.execute_batch("VACUUM")?)
}

/// Deletes a database SQLite cannot reset. Windows refuses to delete a file a reader holds open, and a reader may
/// keep answering from its page cache without noticing the damage, so the mark tells readers to let go; the writer
/// waits up to [`MAX_WAIT`] for them and otherwise fails, keeping the mark so the next writer finishes the job.
// shortcut: off Windows the delete succeeds at once and a reader that never saw the mark keeps reading the deleted
// file; Windows is the product platform, so this is handled when another platform is supported.
fn replace_db(dir: &Path) -> Result<()> {
    std::fs::write(dir.join(RESET_MARK), b"")?;
    let deadline = Instant::now() + MAX_WAIT;
    while let Err(e) = delete_db(dir) {
        if Instant::now() >= deadline {
            return Err(e);
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

/// Deletes graph.db and its WAL files; a missing file is fine.
fn delete_db(dir: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        match std::fs::remove_file(dir.join(format!("graph.db{suffix}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Removes a test's directory, or keeps it with an `evidence.txt` while its test is failing (panicking).
#[cfg(test)]
pub(crate) fn retire_test_dir(dir: &Path) {
    if !std::thread::panicking() {
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    let test = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned();
    let mut files = String::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let len = entry.metadata().map_or(0, |m| m.len());
        let _ = writeln!(
            files,
            "  {} ({len} bytes)",
            entry.file_name().to_string_lossy()
        );
    }
    let evidence = format!(
        "test: {test}\nkept because the test panicked; the run log naming this directory binds the source \
         commit, and the test's code is the setup and operation\nfiles when the fixture was dropped:\n{files}"
    );
    match std::fs::write(dir.join("evidence.txt"), evidence) {
        Ok(()) => eprintln!("kept failing fixture {}", dir.display()),
        Err(e) => eprintln!(
            "kept failing fixture {} without evidence.txt: {e}",
            dir.display()
        ),
    }
}

/// A random 64-bit identifier: SipHash with the process's random keys over the time and process id.
fn new_epoch() -> String {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    hasher.write_u32(std::process::id());
    format!("{:016x}", hasher.finish())
}

fn components_text() -> String {
    COMPONENTS
        .iter()
        .map(|(name, version)| format!("{name}={version}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::Invalid(message.into())
}

/// Whether an error means the database file is damaged; the writer then calls [`Writer::rebuild`].
pub fn is_corrupt(error: &StoreError) -> bool {
    match error {
        StoreError::Corrupt(_) => true,
        StoreError::Sqlite(e) => {
            matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            )
        }
        _ => false,
    }
}

fn read_version(conn: &Connection) -> Result<(String, u64)> {
    let epoch: String =
        conn.query_row("SELECT value FROM meta WHERE key = 'db_epoch'", [], |r| {
            r.get(0)
        })?;
    let version: i64 = conn.query_row(
        "SELECT value FROM meta WHERE key = 'graph_version'",
        [],
        |r| r.get(0),
    )?;
    Ok((epoch, version as u64))
}

/// The single writer of a root's graph. Holding it holds the writer lease.
pub struct Writer {
    conn: Connection,
    dir: PathBuf,
    _lease: Lease,
    rollback_error: Option<rusqlite::Error>,
}

impl Writer {
    /// Takes the lease and opens (or creates) the database; `None` while another writer holds the lease.
    /// A corrupt database is deleted and rebuilt with a new `db_epoch`.
    pub fn open(dir: &Path) -> Result<Option<Writer>> {
        format::admit(dir)?;
        let Some(lease) = Lease::try_acquire(dir)? else {
            return Ok(None);
        };
        let admission = format::admit(dir)?;
        if !admission.labelled {
            format::publish(dir)?;
        }
        let open = || -> Result<Connection> {
            let check = if admission.database {
                let probe = admission_connection(dir)?;
                let metadata = format::initialized(&probe);
                close_admission(probe, metadata)
            } else {
                Ok(false)
            };
            if admission.reset {
                // A readable mismatch or an unavailable probe takes precedence over the reset marker.
                if let Err(error) = check
                    && !is_corrupt(&error)
                {
                    return Err(error);
                }
                replace_db(dir)?;
                return Self::open_db(dir, true);
            }
            check?;
            #[cfg(test)]
            tests::before_open_db();
            Self::open_db(dir, !admission.database)
        };
        let conn = match open() {
            Err(error) if is_corrupt(&error) && admission.database && !admission.reset => {
                let raw = open_database(dir, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                let replaced = match reset_db(&raw) {
                    // Replacing is the fallback when SQLite cannot read the damaged header or schema.
                    Err(error) if is_corrupt(&error) => {
                        drop(raw);
                        replace_db(dir)?;
                        true
                    }
                    result => {
                        result?;
                        false
                    }
                };
                Self::open_db(dir, replaced)?
            }
            other => other?,
        };
        match std::fs::remove_file(dir.join(RESET_MARK)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        Ok(Some(Writer {
            conn,
            dir: dir.to_path_buf(),
            _lease: lease,
            rollback_error: None,
        }))
    }

    fn open_db(dir: &Path, create: bool) -> Result<Connection> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let mut conn = open_database(dir, flags)?;
        let initialized = format::initialized(&conn)?;
        // Reads every page, so damage anywhere is found before the writer relies on the file.
        let check: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StoreError::Corrupt(check));
        }
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))?;
        conn.query_row(
            &format!("PRAGMA journal_size_limit = {WAL_CHECKPOINT_BYTES}"),
            [],
            |r| r.get::<_, i64>(0),
        )?;
        // The graph is a derived cache: a commit lost in a power cut is rebuilt from the files.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // a full build's pages mostly stay in memory until its commit; readers keep SQLite's default (architecture §10)
        conn.pragma_update(None, "cache_size", -32 * 1024)?;
        // the statements of replace_file, remove_file and set_edge (18), prepared once per connection
        conn.set_prepared_statement_cache_capacity(32);
        // native_ids rows cascade with their files row; the build's default is not relied on.
        conn.pragma_update(None, "foreign_keys", true)?;
        if conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))? != 1 {
            return Err(invalid("SQLite foreign-key enforcement is unavailable"));
        }
        if !initialized {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('db_epoch', ?1), ('graph_version', 0), ('commit_time_ms', ?2),
                 ('components', ?3)",
                params![new_epoch(), now_ms(), components_text()],
            )?;
            tx.commit()?;
        }
        read_version(&conn)?;
        Ok(conn)
    }

    /// Empties a damaged database in place and starts it again with a new `db_epoch`, keeping the lease. On error
    /// the writer keeps its old connection and may try again.
    pub fn rebuild(&mut self) -> Result<()> {
        reset_db(&self.conn)?;
        self.conn = Self::open_db(&self.dir, false)?;
        Ok(())
    }

    pub fn db_epoch(&self) -> Result<String> {
        Ok(read_version(&self.conn)?.0)
    }

    /// The indexed files with their hash, size and modification time.
    pub fn files(&self) -> Result<BTreeMap<String, StoredFile>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, hash, size, mtime_ns, parse_status FROM files")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                StoredFile {
                    hash: r.get(1)?,
                    size: r.get::<_, i64>(2)? as u64,
                    mtime_ns: r.get(3)?,
                    parse_status: r.get(4)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn graph_version(&self) -> Result<u64> {
        Ok(read_version(&self.conn)?.1)
    }

    /// The git `HEAD` stored with the current version.
    pub fn head(&self) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'head'", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// A `meta` value stored as text, if the key is present.
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        meta(&self.conn, key)
    }

    pub(crate) fn progress(&self) -> Result<Progress> {
        Progress::read(&self.conn)
    }

    pub(crate) fn queued_path(&self, identity: &str) -> Result<Option<String>> {
        queue::matched(&self.conn, identity)
    }

    pub(crate) fn queue_origins(&self, identity: &str) -> Result<u8> {
        queue::origins(&self.conn, identity)
    }

    pub(crate) fn visit_watch(&self, visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
        queue::visit(&self.conn, true, visit)
    }

    pub(crate) fn active_watch(&self, identity: &str) -> Result<bool> {
        queue::active(&self.conn, identity)
    }

    pub(crate) fn mark_watch_loss(&mut self) -> Result<()> {
        let tx = self.begin()?;
        queue::set_recovery(tx.conn(), true)?;
        tx.finish()
    }

    pub(crate) fn discovery_pending(&mut self) -> Result<()> {
        self.confirm_cleanup()?;
        self.conn.execute(
            "INSERT OR IGNORE INTO meta (key, value) VALUES ('discovery_pending', 'true')",
            [],
        )?;
        Ok(())
    }

    pub(crate) fn confirm_cleanup(&self) -> Result<()> {
        if let Some(error) = &self.rollback_error {
            return Err(StoreError::Cleanup(error.to_string()));
        }
        if !self.conn.is_autocommit() {
            return Err(StoreError::Cleanup(
                "SQLite still has an open transaction".into(),
            ));
        }
        Ok(())
    }

    /// `true` when an active reader made restart maintenance defer to a subsequent attempt.
    pub(crate) fn checkpoint(&self, version: u64) -> Result<bool> {
        #[cfg(test)]
        crate::watch::trace::checkpoint_called();
        #[cfg(test)]
        crate::watch::progress::checkpoint_entered();
        let result = self.checkpoint_above(version, WAL_CHECKPOINT_BYTES);
        #[cfg(test)]
        crate::watch::progress::checkpoint_returned(&result);
        result
    }

    fn checkpoint_above(&self, version: u64, limit: u64) -> Result<bool> {
        let maintain = || -> Result<bool> {
            let wal = match std::fs::metadata(self.dir.join("graph.db-wal")) {
                Ok(meta) => meta.len(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e.into()),
            };
            if wal <= limit {
                return Ok(false);
            }
            #[cfg(test)]
            let started = crate::watch::progress::restart_entered();
            let busy = self
                .conn
                .query_row("PRAGMA wal_checkpoint(RESTART)", [], |row| {
                    row.get::<_, i64>(0)
                });
            #[cfg(test)]
            crate::watch::progress::restart_returned(started, &busy);
            Ok(busy? != 0)
        };
        match maintain() {
            Err(error) if error.is_busy() => Ok(true),
            Err(error) => Err(StoreError::Maintenance {
                version,
                error: Box::new(error),
            }),
            Ok(busy) => Ok(busy),
        }
    }

    /// Starts a write transaction (`BEGIN IMMEDIATE`). Dropping it uncommitted rolls it back.
    pub fn begin(&mut self) -> Result<WriteTxn<'_>> {
        self.confirm_cleanup()?;
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let mut tx = WriteTxn {
            failed: false,
            writer: self,
            touched: BTreeSet::new(),
            done: false,
            edges_written: false,
            versioned_written: false,
            map_valid_at_begin: false,
            map_attested: false,
            map_invalidated: false,
        };
        tx.map_valid_at_begin = meta(tx.conn(), native::MAP_VALID)?.as_deref() == Some("true");
        Ok(tx)
    }

    /// Replaces the writer's pending paths without changing the version.
    pub fn set_queue(&mut self, paths: &[String]) -> Result<()> {
        let tx = self.begin()?;
        if queue::usage(tx.conn())?.0 != 0 {
            queue::set_recovery(tx.conn(), true)?;
        }
        tx.conn().execute("DELETE FROM queue", [])?;
        queue::register(&tx, paths.iter().map(String::as_str), false)?;
        tx.finish()
    }

    pub(crate) fn register(&mut self, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let tx = self.begin()?;
        queue::register(&tx, paths.iter().map(String::as_str), false)?;
        tx.finish()
    }

    /// The watch loop registers through `Indexer::commit_metadata`; this standalone commit serves the store tests.
    #[cfg(test)]
    pub(crate) fn register_watch(&mut self, paths: &BTreeSet<String>) -> Result<bool> {
        if paths.is_empty() {
            return Ok(true);
        }
        let mut tx = self.begin()?;
        let admitted = tx.register_watch(paths)?;
        tx.finish()?;
        Ok(admitted)
    }
}

#[cfg(test)]
mod tests {
    use super::{Reader, StoreError, Writer, new_epoch, read_version};
    use rusqlite::{Connection, ffi};
    use std::cell::Cell;
    use std::ffi::{c_char, c_int, c_void};
    use std::path::PathBuf;
    use std::time::Duration;

    std::thread_local! {
        static BEFORE_OPEN_DB: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
        pub(super) static SQLITE_OPEN_ATTEMPTS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn before_open_db() {
        if let Some(run) = BEFORE_OPEN_DB.take() {
            run();
        }
    }

    struct TestStore(PathBuf);

    impl TestStore {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("provemap-o5-{}", new_epoch()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestStore {
        fn drop(&mut self) {
            super::retire_test_dir(&self.0);
        }
    }

    /// A failing (panicking) test keeps its store directory, with an `evidence.txt` naming the test.
    #[test]
    fn revision15_failing_fixture_is_kept_with_evidence() {
        let (sent, received) = std::sync::mpsc::channel();
        let failed = std::thread::Builder::new()
            .name("revision15-kept-fixture".into())
            .spawn(move || {
                let dir = TestStore::new();
                sent.send(dir.0.clone()).unwrap();
                panic!("deliberate failure");
            })
            .unwrap()
            .join();
        assert!(failed.is_err());
        let path = received.recv().unwrap();
        let evidence = std::fs::read_to_string(path.join("evidence.txt")).unwrap();
        assert!(
            evidence.contains("test: revision15-kept-fixture"),
            "the failing fixture was not kept"
        );
        std::fs::remove_dir_all(&path).unwrap();
    }

    /// Review 47 B1: a failed padded-WAL setup keeps a copy of its database and WAL from before they close.
    #[test]
    fn revision15_failing_padded_setup_keeps_its_wal() {
        let (sent, received) = std::sync::mpsc::channel();
        let failed = std::thread::Builder::new()
            .name("revision15-kept-wal".into())
            .spawn(move || {
                let dir = TestStore::new();
                sent.send(dir.0.clone()).unwrap();
                // Two 1 MiB rounds cannot pass the 64 MiB threshold, so setup fails on its own assertion.
                revision15_padded_in(dir, false, 2);
            })
            .unwrap()
            .join();
        assert!(failed.is_err());
        let path = received.recv().unwrap();
        let at = path.join("at-failure");
        let copied = std::fs::read_to_string(at.join("copied.txt")).unwrap();
        assert!(
            copied.contains("graph.db: copied") && copied.contains("graph.db-wal: copied"),
            "{copied}"
        );
        assert!(std::fs::metadata(at.join("graph.db-wal")).unwrap().len() > 2 << 20);
        // Read-only, so a failing assertion here cannot checkpoint the copied WAL away when the connection closes.
        let copy = Connection::open_with_flags(
            at.join("graph.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let padding: String = copy
            .query_row(
                "SELECT value FROM meta WHERE key = 'revision15_padding'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        // Round 2 wrote 'c' (b'a' + 2) last.
        assert!(
            padding == "c".repeat(1 << 20),
            "the copy lacks the last padding round"
        );
        drop(copy);
        std::fs::remove_dir_all(&path).unwrap();
    }

    fn deny_sql(conn: &Connection, deny: bool) {
        unsafe extern "C" fn deny_all(
            _: *mut c_void,
            _: c_int,
            _: *const c_char,
            _: *const c_char,
            _: *const c_char,
            _: *const c_char,
        ) -> c_int {
            ffi::SQLITE_DENY
        }
        // SQLite owns no callback context; the static callback neither reads pointers nor unwinds.
        let code = unsafe {
            ffi::sqlite3_set_authorizer(
                conn.handle(),
                deny.then_some(deny_all),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(code, ffi::SQLITE_OK);
    }

    #[test]
    fn revision14_forbidden_layouts_do_not_attempt_sqlite_open() {
        let legacy: &[&str] = &[
            "graph.db",
            "graph.db-wal",
            "graph.db-shm",
            "graph.db-journal",
            "graph.db.reset",
        ];
        let labelled: &[&[&str]] = &[
            &["graph.db-wal"],
            &["graph.db", "graph.db-wal"],
            &["graph.db", "graph.db-wal", "graph.db.reset"],
            &["graph.db-journal"],
            &["graph.db-journal", "graph.db-wal", "graph.db.reset"],
            &["graph.db", "graph.db-journal"],
            &["graph.db", "graph.db-journal", "graph.db.reset"],
        ];
        for (labelled, artifacts) in legacy
            .iter()
            .map(|artifact| (false, std::slice::from_ref(artifact)))
            .chain(labelled.iter().map(|artifacts| (true, *artifacts)))
        {
            let wal_payloads: &[&[u8]] = if artifacts.contains(&"graph.db-wal") {
                &[b"", b"retained WAL bytes"]
            } else {
                &[b""]
            };
            for &wal_payload in wal_payloads {
                let dir = TestStore::new();
                if labelled {
                    super::format::publish(&dir.0).unwrap();
                }
                for artifact in artifacts {
                    let payload = if *artifact == "graph.db-wal" {
                        wal_payload
                    } else {
                        b""
                    };
                    std::fs::write(dir.0.join(artifact), payload).unwrap();
                }

                SQLITE_OPEN_ATTEMPTS.set(0);
                assert!(
                    matches!(Writer::open(&dir.0), Err(StoreError::Incompatible(_))),
                    "{artifacts:?}, WAL: {wal_payload:?}"
                );
                assert!(
                    matches!(Reader::open(&dir.0), Err(StoreError::Incompatible(_))),
                    "{artifacts:?}, WAL: {wal_payload:?}"
                );
                assert_eq!(
                    SQLITE_OPEN_ATTEMPTS.get(),
                    0,
                    "{artifacts:?}, WAL: {wal_payload:?}"
                );
            }
        }

        let dir = TestStore::new();
        let _writer = Writer::open(&dir.0).unwrap().unwrap();
        assert_eq!(SQLITE_OPEN_ATTEMPTS.get(), 1);
        let _reader = Reader::open(&dir.0).unwrap();
        assert_eq!(SQLITE_OPEN_ATTEMPTS.get(), 2);
    }

    #[test]
    fn revision14_an_admitted_main_that_disappears_is_not_created_again() {
        let dir = TestStore::new();
        drop(Writer::open(&dir.0).unwrap().unwrap());
        let db = dir.0.join("graph.db");
        let detached = dir.0.join("detached.db");
        let original = std::fs::read(&db).unwrap();
        BEFORE_OPEN_DB.set(Some(Box::new({
            let db = db.clone();
            let detached = detached.clone();
            move || std::fs::rename(db, detached).unwrap()
        })));
        let error = Writer::open(&dir.0).err();
        assert!(
            matches!(error, Some(StoreError::Sqlite(ref error))
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::CannotOpen)),
            "{error:?}"
        );
        assert!(!db.exists());
        assert!(std::fs::read(detached).unwrap() == original);
    }

    #[test]
    fn revision14_admission_cleanup_failure_takes_precedence_over_corruption() {
        let dir = TestStore::new();
        let writer = Writer::open(&dir.0).unwrap().unwrap();
        let epoch = writer.db_epoch().unwrap();
        drop(writer);
        super::format::AFTER_SCHEMA.set(Some(Box::new(|conn| {
            assert!(conn.db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE)?);
            deny_sql(conn, true);
            Err(StoreError::Corrupt(
                "injected damage after schema read".into(),
            ))
        })));
        let error = Writer::open(&dir.0).err();
        assert!(matches!(error, Some(StoreError::Cleanup(_))), "{error:?}");
        let reader = Reader::open(&dir.0).unwrap().read(|_| Ok(())).unwrap();
        assert_eq!(reader.db_epoch, epoch);
        assert!(!dir.0.join("graph.db.reset").exists());
    }

    #[test]
    fn rollback_that_sqlite_cannot_confirm_poisons_the_writer() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.set_meta("test_rollback", "uncommitted").unwrap();
        deny_sql(tx.conn(), true);
        drop(tx);
        assert!(!writer.conn.is_autocommit());
        assert!(matches!(writer.begin(), Err(StoreError::Cleanup(_))));
        deny_sql(&writer.conn, false);
        writer.conn.execute_batch("ROLLBACK").unwrap();
        assert!(writer.conn.is_autocommit());
        assert!(matches!(writer.begin(), Err(StoreError::Cleanup(_))));
        assert_eq!(writer.meta("test_rollback").unwrap(), None);
    }

    #[test]
    fn read_panic_releases_wal_before_the_next_read() {
        assert_read_panic_cleanup(false);
    }

    #[test]
    fn read_panic_discards_connection_when_rollback_fails() {
        assert_read_panic_cleanup(true);
    }

    fn assert_read_panic_cleanup(deny_rollback: bool) {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        writer.conn.busy_timeout(Duration::ZERO).unwrap();
        let first = writer.begin().unwrap().publish().unwrap();
        let mut reader = Reader::open(&dir.0).unwrap();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: super::Result<super::Answer<()>> = reader.read(|conn| {
                let second = writer.begin()?.publish()?;
                assert!(writer.checkpoint_above(second, 0)?);
                assert_eq!(read_version(conn)?.1, first);
                if deny_rollback {
                    deny_sql(conn, true);
                }
                std::panic::panic_any("read query panicked");
            });
        }))
        .unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"read query panicked"));
        assert!(!writer.checkpoint_above(first + 1, 0).unwrap());
        assert_eq!(reader.conn.is_none(), deny_rollback);
        assert_eq!(reader.read(|_| Ok(())).unwrap().graph_version, first + 1);
    }

    #[test]
    fn read_error_discards_connection_when_rollback_fails() {
        let dir = TestStore::new();
        let _writer = Writer::open(&dir.0).unwrap().unwrap();
        let mut reader = Reader::open(&dir.0).unwrap();
        let result = reader.read::<()>(|conn| {
            deny_sql(conn, true);
            Err(StoreError::Invalid("query failed".into()))
        });
        assert!(matches!(result, Err(StoreError::Cleanup(_))));
        assert!(reader.conn.is_none());
        reader.read(|_| Ok(())).unwrap();
    }

    #[test]
    fn checkpoint_busy_row_defers_and_fatal_maintenance_names_the_published_version() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        writer.conn.busy_timeout(Duration::ZERO).unwrap();
        let first = writer.begin().unwrap().publish().unwrap();
        let mut reader = Reader::open(&dir.0).unwrap();
        let second = reader
            .read(|conn| {
                let second = writer.begin()?.publish()?;
                assert!(writer.checkpoint_above(second, 0)?);
                assert_eq!(read_version(conn)?.1, first);
                Ok(second)
            })
            .unwrap()
            .value;
        assert_eq!(second, first + 1);
        assert_eq!(writer.graph_version().unwrap(), second);
        assert!(!writer.checkpoint_above(second, 0).unwrap());
        assert_eq!(writer.graph_version().unwrap(), second);

        let third = writer.begin().unwrap().publish().unwrap();
        deny_sql(&writer.conn, true);
        let maintenance = writer.checkpoint_above(third, 0).unwrap_err();
        deny_sql(&writer.conn, false);
        assert!(matches!(maintenance, StoreError::Maintenance { version, .. } if version == third));
        assert_eq!(reader.read(|_| Ok(())).unwrap().graph_version, third);
    }

    #[test]
    fn revision15_old_formats_do_not_attempt_sqlite_open() {
        for label in [
            &b"provemap-store-format-v1\nschema=2"[..],
            &b"provemap-store-format-v1\nschema=3"[..],
        ] {
            let text = String::from_utf8_lossy(label).into_owned();
            let dir = TestStore::new();
            std::fs::write(dir.0.join("store-format"), label).unwrap();
            std::fs::write(dir.0.join("graph.db"), b"").unwrap();
            SQLITE_OPEN_ATTEMPTS.set(0);
            assert!(
                matches!(Writer::open(&dir.0), Err(StoreError::Incompatible(_))),
                "{text}"
            );
            assert!(
                matches!(Reader::open(&dir.0), Err(StoreError::Incompatible(_))),
                "{text}"
            );
            assert_eq!(SQLITE_OPEN_ATTEMPTS.get(), 0, "{text}");
        }
    }

    fn revision15_facts(path: &str) -> crate::model::FileFacts {
        crate::model::FileFacts {
            file: crate::model::FileRecord {
                path: path.into(),
                language: Some("toy".into()),
                encoding: "utf-8".into(),
                size: 4,
                mtime_ns: 0,
                hash: "revision15".into(),
                parse_status: "ok".into(),
                error_ranges: vec![],
            },
            symbols: vec![],
            sites: vec![],
            anchors: vec![],
        }
    }

    /// Seeds a native identity row for an indexed path with raw SQL, and marks the map valid.
    /// Commits `path` with identity (volume 1, file ID 2) and marks the map valid through the attested validation path;
    /// every earlier files row is a seeded row with the same identity.
    fn revision15_seed_native_row(writer: &mut Writer, path: &str) {
        let mut tx = writer.begin().unwrap();
        tx.replace_file_witnessed(&revision15_facts(path), revision15_id(1, 2))
            .unwrap();
        let witnessed = tx
            .conn()
            .prepare("SELECT path FROM native_ids")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|path| (path.unwrap(), revision15_id(1, 2)))
            .collect();
        tx.validate_native_map(&witnessed).unwrap();
        tx.commit().unwrap();
    }

    fn revision15_native_rows(conn: &Connection, path: &str) -> i64 {
        conn.query_row(
            "SELECT count(*) FROM native_ids WHERE path = ?1",
            [path],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn revision15_replace_without_witness_invalidates_native_row_and_map_validity() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        revision15_seed_native_row(&mut writer, "a.toy");
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        let rows = revision15_native_rows(tx.conn(), "a.toy");
        let valid = super::meta(tx.conn(), "native_map_valid").unwrap();
        drop(tx);
        drop(writer);
        assert_eq!(rows, 0, "the replaced file kept its native identity row");
        assert_ne!(
            valid.as_deref(),
            Some("true"),
            "the native map stayed valid"
        );
    }

    #[test]
    fn revision15_remove_file_cascades_the_native_row() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        revision15_seed_native_row(&mut writer, "a.toy");
        let mut tx = writer.begin().unwrap();
        tx.remove_file("a.toy").unwrap();
        let rows = revision15_native_rows(tx.conn(), "a.toy");
        drop(tx);
        drop(writer);
        assert_eq!(rows, 0, "the removed file kept its native identity row");
    }

    fn revision15_foreign_keys(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn revision15_native_ids_foreign_key_is_declared_and_enforced() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let declared: Vec<(String, String, String, String)> = writer
            .conn
            .prepare(
                "SELECT \"table\", \"from\", \"to\", on_delete FROM pragma_foreign_key_list('native_ids')",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            declared,
            [(
                "files".into(),
                "path".into(),
                "path".into(),
                "CASCADE".into()
            )]
        );
        assert_eq!(revision15_foreign_keys(&writer.conn), 1);

        let tx = writer.begin().unwrap();
        let orphan = tx.conn().execute(
            "INSERT INTO native_ids (path, volume, file_id) VALUES ('missing.toy', ?1, ?2)",
            rusqlite::params![vec![1u8; 8], vec![2u8; 16]],
        );
        assert!(orphan.is_err(), "a row without a files row was inserted");
        drop(tx);

        revision15_seed_native_row(&mut writer, "a.toy");
        revision15_seed_native_row(&mut writer, "b.toy");
        let mut tx = writer.begin().unwrap();
        tx.remove_file("a.toy").unwrap();
        assert_eq!(revision15_native_rows(tx.conn(), "a.toy"), 0);
        drop(tx);
        assert_eq!(revision15_native_rows(&writer.conn, "a.toy"), 1);
        let files: i64 = writer
            .conn
            .query_row(
                "SELECT count(*) FROM files WHERE path = 'a.toy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(files, 1, "the rolled-back removal lost the files row");

        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        tx.remove_file("b.toy").unwrap();
        tx.commit().unwrap();
        let violations: i64 = writer
            .conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);

        writer.rebuild().unwrap();
        assert_eq!(revision15_foreign_keys(&writer.conn), 1);
        drop(writer);
        std::fs::write(dir.0.join(super::RESET_MARK), b"reset").unwrap();
        let writer = Writer::open(&dir.0).unwrap().unwrap();
        assert!(!dir.0.join(super::RESET_MARK).exists());
        assert_eq!(revision15_foreign_keys(&writer.conn), 1);
    }

    fn revision15_native_row(conn: &Connection, path: &str) -> Option<(Vec<u8>, Vec<u8>)> {
        use rusqlite::OptionalExtension;
        conn.query_row(
            "SELECT volume, file_id FROM native_ids WHERE path = ?1",
            [path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .unwrap()
    }

    fn revision15_id(volume: u8, file_id: u8) -> super::native::NativeId {
        super::native::NativeId {
            volume: [volume; 8],
            file_id: [file_id; 16],
        }
    }

    #[test]
    fn revision15_identity_lookup_reads_at_most_two_rows_in_one_snapshot() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        // The seed gives each of these paths the same identity (volume 1, file ID 2).
        for path in ["a.toy", "b.toy", "c.toy"] {
            revision15_seed_native_row(&mut writer, path);
        }
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("d.toy")).unwrap();
        tx.conn()
            .execute(
                "INSERT INTO native_ids (path, volume, file_id) VALUES ('d.toy', ?1, ?2)",
                rusqlite::params![vec![3u8; 8], vec![4u8; 16]],
            )
            .unwrap();
        tx.commit().unwrap();
        let (shared, sole) = Reader::open(&dir.0)
            .unwrap()
            .read(|conn| {
                Ok((
                    super::native::native_paths(conn, revision15_id(1, 2))?,
                    super::native::native_paths(conn, revision15_id(3, 4))?,
                ))
            })
            .unwrap()
            .value;
        assert_eq!(shared.len(), 2, "{shared:?}");
        assert!(
            shared
                .iter()
                .all(|path| ["a.toy", "b.toy", "c.toy"].contains(&path.as_str())),
            "{shared:?}"
        );
        assert_eq!(sole, ["d.toy"]);
    }

    /// O-12 reservation, review 57 B3 (4.6b): the reserving lookup charges a committed path's encoded length to the
    /// consumer budget before its owned copy: a path at the exact bound is returned, one byte over is refused.
    #[test]
    fn revision15_reserving_lookup_charges_before_the_owned_copy() {
        use crate::watch::budget::Payload;
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let fits = format!("{}.toy", "f".repeat(200));
        let over = format!("{}.toy", "o".repeat(201));
        revision15_seed_native_row(&mut writer, &fits);
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts(&over)).unwrap();
        tx.put_native_id(&over, revision15_id(5, 6)).unwrap();
        tx.commit().unwrap();
        let root_bytes = 40;
        let cost = |len: usize| 24 * (len + root_bytes + 64);
        let mut budget = Payload::default();
        assert!(budget.add(0, super::queue::MAX_BYTES - cost(fits.len())));
        let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
        crate::watch::trace::install_counters(counters.clone());
        let (fitting, refused) = Reader::open(&dir.0)
            .unwrap()
            .read(|conn| {
                Ok((
                    super::native::native_paths_reserved(
                        conn,
                        revision15_id(1, 2),
                        budget,
                        root_bytes,
                    )?,
                    super::native::native_paths_reserved(
                        conn,
                        revision15_id(5, 6),
                        budget,
                        root_bytes,
                    )?,
                ))
            })
            .unwrap()
            .value;
        let charges = counters.reserved.lock().unwrap().clone();
        assert_eq!(fitting, Some(vec![fits.clone()]), "charges {charges:?}");
        assert_eq!(
            refused, None,
            "a path one byte over the bound was copied; charges {charges:?}"
        );
        assert!(
            charges.iter().any(|(bytes, _)| *bytes == fits.len()),
            "{charges:?}"
        );
        assert!(
            charges.iter().any(|(bytes, _)| *bytes == over.len()),
            "{charges:?}"
        );
    }

    #[test]
    fn revision15_witnessed_replace_and_identity_only_write_keep_the_map_valid() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        revision15_seed_native_row(&mut writer, "a.toy");
        // Facts and identity of a.toy, read in one committed snapshot.
        let committed = |dir: &TestStore| {
            Reader::open(&dir.0)
                .unwrap()
                .read(|conn| {
                    let hash: String =
                        conn.query_row("SELECT hash FROM files WHERE path = 'a.toy'", [], |row| {
                            row.get(0)
                        })?;
                    Ok((hash, revision15_native_row(conn, "a.toy")))
                })
                .unwrap()
                .value
        };
        let changed = |hash: &str| {
            let mut facts = revision15_facts("a.toy");
            facts.file.hash = hash.into();
            facts
        };
        let witnessed = revision15_id(5, 6);
        let mut tx = writer.begin().unwrap();
        tx.replace_file_witnessed(&changed("witnessed"), witnessed)
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(
            committed(&dir),
            ("witnessed".into(), Some((vec![5; 8], vec![6; 16])))
        );
        assert_eq!(
            super::meta(&writer.conn, "native_map_valid")
                .unwrap()
                .as_deref(),
            Some("true")
        );

        let version = writer.graph_version().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.put_native_id("a.toy", revision15_id(7, 8)).unwrap();
        let outcome = tx.finish_metadata().unwrap();
        assert_eq!(outcome.version, version);
        assert_eq!(writer.graph_version().unwrap(), version);
        assert_eq!(
            revision15_native_row(&writer.conn, "a.toy"),
            Some((vec![7; 8], vec![8; 16]))
        );
        assert_eq!(
            super::meta(&writer.conn, "native_map_valid")
                .unwrap()
                .as_deref(),
            Some("true")
        );

        let mut tx = writer.begin().unwrap();
        tx.replace_file_witnessed(&changed("rolled back"), witnessed)
            .unwrap();
        drop(tx);
        assert_eq!(
            revision15_native_row(&writer.conn, "a.toy"),
            Some((vec![7; 8], vec![8; 16])),
            "a rolled-back witnessed replace is visible on the writer connection"
        );
        assert_eq!(
            committed(&dir),
            ("witnessed".into(), Some((vec![7; 8], vec![8; 16]))),
            "a rolled-back witnessed replace changed the facts or the identity"
        );
    }

    /// Review 46 F3: an unwitnessed replace after the map was marked valid again in the same transaction still
    /// invalidates it.
    #[test]
    fn revision15_replace_after_revalidation_in_one_transaction_invalidates_the_map() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        revision15_seed_native_row(&mut writer, "a.toy");
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        tx.set_meta("native_map_valid", "true").unwrap();
        tx.replace_file(&revision15_facts("b.toy")).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            super::meta(&writer.conn, "native_map_valid").unwrap(),
            None,
            "the map stayed valid after an unwitnessed replace"
        );
    }

    /// (`native_map_valid`, native debt rows) on the writer's connection.
    fn a1_b2_validity(writer: &Writer) -> (Option<String>, i64) {
        let debt = writer
            .conn
            .query_row("SELECT count(*) FROM native_debt", [], |row| row.get(0))
            .unwrap();
        (super::meta(&writer.conn, "native_map_valid").unwrap(), debt)
    }

    /// A debt-free store whose map is invalid: `a.toy` committed without a witness.
    fn a1_b2_invalid_store(dir: &TestStore) -> Writer {
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            a1_b2_validity(&writer),
            (None, 0),
            "fixture precondition: an invalid map and no native debt"
        );
        writer
    }

    /// Review 80 B2 (i): on a debt-free store with an invalid map, the public setter and the public commit cannot
    /// assert validity without the attested native full read (R15:160–164, A1 E2 :25–30, Lemma M :44–55).
    #[test]
    fn a1_b2_public_setter_on_an_invalid_debt_free_map_leaves_it_invalid() {
        let dir = TestStore::new();
        let mut writer = a1_b2_invalid_store(&dir);
        let mut tx = writer.begin().unwrap();
        let set = tx.set_meta("native_map_valid", "true");
        let committed = tx.commit();
        assert_ne!(
            a1_b2_validity(&writer).0.as_deref(),
            Some("true"),
            "the public setter asserted validity (set {set:?}, commit {committed:?})"
        );
    }

    /// Review 80 B2 (ii): an unwitnessed replacement and then the public setter in the same transaction leave the map
    /// invalid.
    #[test]
    fn a1_b2_unwitnessed_replace_then_public_setter_leaves_the_map_invalid() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        revision15_seed_native_row(&mut writer, "a.toy");
        assert_eq!(
            a1_b2_validity(&writer),
            (Some("true".into()), 0),
            "fixture precondition: a valid map and no native debt"
        );
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        let set = tx.set_meta("native_map_valid", "true");
        let committed = tx.commit();
        assert_ne!(
            a1_b2_validity(&writer).0.as_deref(),
            Some("true"),
            "the public setter restored validity after an unwitnessed replace (set {set:?}, commit {committed:?})"
        );
    }

    /// Review 80 B2, the same boundary through the public transaction connection: a raw metadata write cannot assert
    /// validity either.
    #[test]
    fn a1_b2_public_connection_write_on_an_invalid_map_leaves_it_invalid() {
        let dir = TestStore::new();
        let mut writer = a1_b2_invalid_store(&dir);
        let tx = writer.begin().unwrap();
        let set = tx.conn().execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('native_map_valid', 'true')",
            [],
        );
        let committed = tx.commit();
        assert_ne!(
            a1_b2_validity(&writer).0.as_deref(),
            Some("true"),
            "a raw public write asserted validity (set {set:?}, commit {committed:?})"
        );
    }

    /// Review 80 B2 control: the attested validation path still marks an invalid map valid.
    #[test]
    fn a1_b2_attested_validation_still_marks_the_map_valid() {
        let dir = TestStore::new();
        let mut writer = a1_b2_invalid_store(&dir);
        let mut tx = writer.begin().unwrap();
        tx.put_native_id("a.toy", revision15_id(5, 6)).unwrap();
        tx.validate_native_map(&std::collections::BTreeMap::from([(
            "a.toy".to_string(),
            revision15_id(5, 6),
        )]))
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(a1_b2_validity(&writer), (Some("true".into()), 0));
    }

    /// Review 80 B2 control: a public commit that does not touch the map keeps an existing validity.
    #[test]
    fn a1_b2_public_commit_keeps_an_existing_validity() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        revision15_seed_native_row(&mut writer, "a.toy");
        let mut tx = writer.begin().unwrap();
        tx.set_meta("watch_stat_pending", "true").unwrap();
        tx.commit().unwrap();
        assert_eq!(a1_b2_validity(&writer), (Some("true".into()), 0));
    }

    /// Review 46 F4: a metadata-only commit refuses a transaction that changed facts, and rolls it back.
    #[test]
    fn revision15_metadata_only_commit_refuses_fact_changes() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        tx.commit().unwrap();
        let version = writer.graph_version().unwrap();
        let files = |writer: &Writer| -> i64 {
            writer
                .conn
                .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
                .unwrap()
        };
        for (case, change) in [
            (
                "replace",
                (|tx| tx.replace_file(&revision15_facts("b.toy")))
                    as fn(&mut super::WriteTxn) -> super::Result<()>,
            ),
            ("remove", |tx| tx.remove_file("a.toy")),
        ] {
            let mut tx = writer.begin().unwrap();
            change(&mut tx).unwrap();
            let refused = tx.finish_metadata();
            assert!(refused.is_err(), "{case}: {refused:?}");
            assert_eq!(writer.graph_version().unwrap(), version, "{case}");
            assert_eq!(
                files(&writer),
                1,
                "{case}: the refused fact change was committed"
            );
        }
    }

    /// O-12 (stage 4): a metadata-only commit refuses, and rolls back, a write of a versioned key through each writer
    /// that can make one: `set_head`, `set_meta` and `set_progress`. A `set_progress` that changes nothing is not
    /// refused.
    #[test]
    fn revision15_metadata_only_commit_refuses_versioned_keys() {
        use super::{InputFailure, Progress, RehashOwed};
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        tx.commit().unwrap();
        let version = writer.graph_version().unwrap();
        let meta = |writer: &Writer| -> Vec<(String, String)> {
            let mut stmt = writer
                .conn
                .prepare("SELECT key, CAST(value AS TEXT) FROM meta ORDER BY key")
                .unwrap();
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let before = meta(&writer);
        let failed = Progress {
            failed_inputs: [("node_modules".to_string(), InputFailure::ScanIoError)]
                .into_iter()
                .collect(),
            ..Progress::default()
        };
        let seen = Progress {
            full_sweep_seen: true,
            ..Progress::default()
        };
        let owed = Progress {
            rehash_owed: Some(RehashOwed::Unavailable),
            ..Progress::default()
        };
        type Write = Box<dyn Fn(&mut super::WriteTxn) -> super::Result<()>>;
        let cases: Vec<(&str, Write)> = vec![
            ("set_head head", Box::new(|tx| tx.set_head(Some("abc")))),
            ("set_meta head", Box::new(|tx| tx.set_meta("head", "abc"))),
            (
                "set_meta walk_inputs",
                Box::new(|tx| tx.set_meta("walk_inputs", "[]")),
            ),
            (
                "set_meta failed_inputs",
                Box::new(|tx| tx.set_meta("failed_inputs", "[]")),
            ),
            (
                "set_meta full_sweep_seen",
                Box::new(|tx| tx.set_meta("full_sweep_seen", "true")),
            ),
            (
                "set_meta rehash_owed",
                Box::new(|tx| tx.set_meta("rehash_owed", "null")),
            ),
            (
                "set_progress failed_inputs",
                Box::new(move |tx| tx.set_progress(&Progress::default(), &failed)),
            ),
            (
                "set_progress full_sweep_seen",
                Box::new(move |tx| tx.set_progress(&Progress::default(), &seen)),
            ),
            (
                "set_progress rehash_owed",
                Box::new(move |tx| tx.set_progress(&Progress::default(), &owed)),
            ),
        ];
        for (case, write) in cases {
            let mut tx = writer.begin().unwrap();
            write(&mut tx).unwrap();
            let refused = tx.finish_metadata();
            assert!(refused.is_err(), "{case}: {refused:?}");
            assert_eq!(writer.graph_version().unwrap(), version, "{case}");
            assert_eq!(
                meta(&writer),
                before,
                "{case}: the refused write was committed"
            );
        }
        let mut tx = writer.begin().unwrap();
        tx.set_progress(&Progress::default(), &Progress::default())
            .unwrap();
        let kept = tx.finish_metadata();
        assert_eq!(
            kept.map(|o| o.version).ok(),
            Some(version),
            "no-op set_progress"
        );
    }

    /// Review 47 B2: a metadata-only commit refuses an edge change, and rolls it back.
    #[test]
    fn revision15_metadata_only_commit_refuses_edge_changes() {
        use crate::model::{Edge, EdgeKind, Site, SiteKey, Span, Status, Symbol, SymbolKey};
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let symbol = |name: &str, at: u32| Symbol {
            kind: "function".into(),
            name: name.into(),
            qualified_name: name.into(),
            name_span: Span {
                start: at,
                end: at + 2,
            },
            item_span: Span {
                start: at,
                end: at + 10,
            },
            signature: None,
            visibility: None,
            attributes: vec![],
            parent: None,
        };
        let site = Span {
            start: 100,
            end: 102,
        };
        let mut facts = revision15_facts("a.toy");
        facts.symbols = vec![symbol("t1", 0), symbol("t2", 20)];
        facts.sites = vec![Site {
            span: site,
            kind: "call".into(),
            name: "t1".into(),
            qualifier: None,
        }];
        let edge = |target: &str| Edge {
            site: SiteKey {
                path: "a.toy".into(),
                span: site,
                kind: "call".into(),
            },
            kind: EdgeKind::Calls,
            status: Status::Resolved,
            reason: None,
            decider: "test".into(),
            count: None,
            targets: vec![SymbolKey {
                path: "a.toy".into(),
                kind: "function".into(),
                qualified_name: target.into(),
                ordinal: 0,
            }],
        };
        let target = |writer: &Writer| -> String {
            writer
                .conn
                .query_row("SELECT qualified_name FROM edge_targets", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        let mut tx = writer.begin().unwrap();
        tx.replace_file(&facts).unwrap();
        tx.set_edge(&edge("t1")).unwrap();
        tx.commit().unwrap();
        let version = writer.graph_version().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.set_edge(&edge("t2")).unwrap();
        let refused = tx.finish_metadata();
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(writer.graph_version().unwrap(), version);
        assert_eq!(
            target(&writer),
            "t1",
            "the refused edge change was committed"
        );
    }

    /// A store whose WAL is past the real checkpoint threshold while `pin` holds a read snapshot taken first.
    struct Padded {
        writer: Writer,
        pin: Option<Connection>,
        dir: TestStore,
    }

    fn revision15_wal_bytes(dir: &TestStore) -> u64 {
        std::fs::metadata(dir.0.join("graph.db-wal")).unwrap().len()
    }

    fn revision15_padded(marker: bool) -> Padded {
        revision15_padded_in(TestStore::new(), marker, 200)
    }

    /// Pads the WAL in `dir` past the threshold in at most `max_rounds` 1 MiB commits.
    fn revision15_padded_in(dir: TestStore, marker: bool, max_rounds: u32) -> Padded {
        let writer = Writer::open(&dir.0).unwrap().unwrap();
        writer.conn.busy_timeout(Duration::ZERO).unwrap();
        let pin = Connection::open_with_flags(
            dir.0.join("graph.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        // From here a failure, in setup too, copies the database and WAL before the connections close.
        let mut p = Padded {
            writer,
            pin: Some(pin),
            dir,
        };
        let pin = p.pin.as_ref().unwrap();
        pin.execute_batch("BEGIN").unwrap();
        let _: i64 = pin
            .query_row("SELECT count(*) FROM meta", [], |row| row.get(0))
            .unwrap();
        let mut rounds: u32 = 0;
        while revision15_wal_bytes(&p.dir) <= super::WAL_CHECKPOINT_BYTES + (4 << 20) {
            rounds += 1;
            assert!(
                rounds <= max_rounds,
                "the WAL did not grow past the threshold"
            );
            let mut tx = p.writer.begin().unwrap();
            // SQLite rewrites only the changed bytes of a same-size value, so every round changes all of them.
            let fill = char::from(b'a' + (rounds % 26) as u8);
            tx.set_meta("revision15_padding", &fill.to_string().repeat(1 << 20))
                .unwrap();
            tx.finish().unwrap();
        }
        if marker {
            let mut tx = p.writer.begin().unwrap();
            tx.set_meta("watch_stat_pending", "true").unwrap();
            tx.finish().unwrap();
        }
        p
    }

    impl Drop for Padded {
        /// A failing test copies the database, WAL and shared memory into `at-failure/` before its connections close
        /// and checkpoint them, and records each file as copied or missing in `at-failure/copied.txt`.
        fn drop(&mut self) {
            if !std::thread::panicking() {
                return;
            }
            let at = self.dir.0.join("at-failure");
            if let Err(e) = std::fs::create_dir(&at) {
                eprintln!(
                    "could not copy the failing WAL state to {}: {e}",
                    at.display()
                );
                return;
            }
            let mut record = String::new();
            for name in ["graph.db", "graph.db-wal", "graph.db-shm"] {
                let line = match std::fs::copy(self.dir.0.join(name), at.join(name)) {
                    Ok(bytes) => format!("{name}: copied ({bytes} bytes)\n"),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        format!("{name}: missing\n")
                    }
                    Err(e) => format!("{name}: not copied: {e}\n"),
                };
                record.push_str(&line);
            }
            if let Err(e) = std::fs::write(at.join("copied.txt"), record) {
                eprintln!(
                    "could not record the copied WAL state in {}: {e}",
                    at.display()
                );
            }
        }
    }

    impl Padded {
        /// A separate, fresh read snapshot.
        fn fresh<T>(
            &self,
            query: impl FnOnce(&Connection) -> super::Result<T>,
        ) -> super::Answer<T> {
            Reader::open(&self.dir.0).unwrap().read(query).unwrap()
        }

        /// Checkpoint is deferred while the setup pin holds, then performed once it is released.
        fn deferred_then_performed(&mut self, version: u64) {
            assert!(revision15_wal_bytes(&self.dir) > super::WAL_CHECKPOINT_BYTES);
            assert!(self.writer.checkpoint(version).unwrap(), "not deferred");
            self.release();
            assert!(!self.writer.checkpoint(version).unwrap(), "not performed");
        }

        fn release(&mut self) {
            if let Some(pin) = self.pin.take() {
                pin.execute_batch("COMMIT").unwrap();
            }
        }
    }

    fn revision15_stat(conn: &Connection) -> super::Result<Option<String>> {
        super::meta(conn, "watch_stat_pending")
    }

    #[test]
    fn revision15_store_stat_marker_clear_without_version_reaches_checkpoint() {
        let mut p = revision15_padded(true);
        let seeded = p.fresh(revision15_stat);
        assert_eq!(seeded.value.as_deref(), Some("true"));
        let mut tx = p.writer.begin().unwrap();
        tx.set_stat_pending(false).unwrap();
        let outcome = tx.finish_metadata().unwrap();
        let cleared = p.fresh(revision15_stat);
        assert_eq!(cleared.value, None, "the clear did not commit");
        assert_eq!(cleared.db_epoch, seeded.db_epoch);
        assert_eq!(cleared.graph_version, seeded.graph_version);
        assert_eq!(outcome.version, seeded.graph_version);
        p.deferred_then_performed(outcome.version);

        let mut tx = p.writer.begin().unwrap();
        tx.set_stat_pending(true).unwrap();
        tx.finish_metadata().unwrap();
        assert_eq!(p.fresh(revision15_stat).value.as_deref(), Some("true"));
    }

    fn revision15_registration() -> (super::native::Registration, super::native::Endpoint) {
        use super::native::{Endpoint, Kind, Registration, Role};
        (
            Registration {
                volume: [1; 8],
                root_id: [2; 16],
                generation: 7,
            },
            Endpoint {
                role: Role::Content,
                id: revision15_id(1, 3),
                parent_id: [4; 16],
                kind: Kind::File,
            },
        )
    }

    type Revision15Tuple = (Vec<u8>, Vec<u8>, i64, Vec<u8>, Vec<u8>, Vec<u8>, i64, i64);

    fn revision15_tuple(conn: &Connection, path: &str) -> super::Result<Option<Revision15Tuple>> {
        use rusqlite::OptionalExtension;
        Ok(conn
            .query_row(
                "SELECT reg_volume, root_id, generation, volume, file_id, parent_id, kind, roles
                 FROM native_debt WHERE identity = ?1",
                [crate::index::path_identity(path)],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .optional()?)
    }

    #[test]
    fn revision15_store_native_debt_registration_reaches_checkpoint() {
        let mut p = revision15_padded(false);
        let before = p.fresh(|_| Ok(()));
        let (registration, endpoint) = revision15_registration();
        let mut tx = p.writer.begin().unwrap();
        assert!(
            tx.register_native(&[("a.toy".into(), registration, endpoint)])
                .unwrap()
        );
        let outcome = tx.finish_metadata().unwrap();
        let after = p.fresh(|conn| {
            Ok((
                super::queue::origins(conn, &crate::index::path_identity("a.toy"))?,
                revision15_tuple(conn, "a.toy")?,
            ))
        });
        assert_eq!(after.value.0 & super::queue::WATCH, super::queue::WATCH);
        assert_eq!(
            after.value.1,
            Some((
                vec![1; 8],
                vec![2; 16],
                7,
                vec![1; 8],
                vec![3; 16],
                vec![4; 16],
                0,
                1
            ))
        );
        assert_eq!(after.db_epoch, before.db_epoch);
        assert_eq!(after.graph_version, before.graph_version);
        assert_eq!(outcome.version, before.graph_version);
        p.deferred_then_performed(outcome.version);
    }

    #[test]
    fn revision15_store_identity_row_write_reaches_checkpoint() {
        let mut p = revision15_padded(false);
        let mut tx = p.writer.begin().unwrap();
        tx.replace_file(&revision15_facts("a.toy")).unwrap();
        tx.conn()
            .execute(
                "INSERT INTO native_ids (path, volume, file_id) VALUES ('a.toy', ?1, ?2)",
                rusqlite::params![vec![1u8; 8], vec![2u8; 16]],
            )
            .unwrap();
        tx.finish().unwrap();
        let before = p.fresh(|conn| Ok(revision15_native_row(conn, "a.toy")));
        assert_eq!(before.value, Some((vec![1; 8], vec![2; 16])));
        let mut tx = p.writer.begin().unwrap();
        tx.put_native_id("a.toy", revision15_id(9, 10)).unwrap();
        let outcome = tx.finish_metadata().unwrap();
        let after = p.fresh(|conn| Ok(revision15_native_row(conn, "a.toy")));
        assert_eq!(after.value, Some((vec![9; 8], vec![10; 16])));
        assert_eq!(after.db_epoch, before.db_epoch);
        assert_eq!(after.graph_version, before.graph_version);
        assert_eq!(outcome.version, before.graph_version);
        p.deferred_then_performed(outcome.version);
    }

    #[test]
    fn revision15_store_metadata_only_post_commit_maintenance_keeps_the_commit() {
        let mut p = revision15_padded(true);
        let seeded = p.fresh(revision15_stat);
        assert_eq!(seeded.value.as_deref(), Some("true"));
        let mut tx = p.writer.begin().unwrap();
        tx.set_stat_pending(false).unwrap();
        let outcome = tx.finish_metadata().unwrap();
        deny_sql(&p.writer.conn, true);
        let maintenance = p.writer.checkpoint(outcome.version);
        deny_sql(&p.writer.conn, false);
        assert!(
            matches!(maintenance, Err(StoreError::Maintenance { version, .. }) if version == seeded.graph_version),
            "{maintenance:?}"
        );
        let after = p.fresh(revision15_stat);
        assert_eq!(after.value, None, "the committed clear was lost");
        assert_eq!(after.graph_version, seeded.graph_version);
        p.release();
    }

    /// Limited guard: the write fails at BEGIN IMMEDIATE, before any revision-15 method runs.
    #[test]
    fn revision15_store_metadata_only_pre_commit_busy_keeps_the_state() {
        let dir = TestStore::new();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        writer.conn.busy_timeout(Duration::ZERO).unwrap();
        let mut tx = writer.begin().unwrap();
        tx.set_meta("watch_stat_pending", "true").unwrap();
        tx.conn()
            .execute_batch(
                "INSERT INTO queue (identity, path, origins, active) VALUES ('a.toy', 'a.toy', 1, 1);
                 INSERT INTO native_debt VALUES ('a.toy', zeroblob(8), zeroblob(16), 1, zeroblob(8),
                     zeroblob(16), zeroblob(16), 0, 1);",
            )
            .unwrap();
        tx.finish().unwrap();
        let state = |dir: &TestStore| {
            Reader::open(&dir.0)
                .unwrap()
                .read(|conn| {
                    let tuples: i64 =
                        conn.query_row("SELECT count(*) FROM native_debt", [], |row| row.get(0))?;
                    Ok((revision15_stat(conn)?, tuples))
                })
                .unwrap()
        };
        let before = state(&dir);
        let other = Connection::open(dir.0.join("graph.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let busy = writer.begin().and_then(|mut tx| {
            tx.set_stat_pending(false)?;
            tx.finish_metadata()
        });
        assert!(matches!(&busy, Err(error) if error.is_busy()), "{busy:?}");
        writer.confirm_cleanup().unwrap();
        other.execute_batch("ROLLBACK").unwrap();
        let after = state(&dir);
        assert_eq!(after.value, before.value);
        assert_eq!(after.value, (Some("true".into()), 1));
        assert_eq!(after.graph_version, before.graph_version);
    }

    /// Guard: physical provenance and debt never enter the canonical dump.
    #[test]
    fn revision15_canonical_dump_excludes_native_provenance() {
        let dumps: Vec<String> = [false, true]
            .into_iter()
            .map(|native| {
                let dir = TestStore::new();
                let mut writer = Writer::open(&dir.0).unwrap().unwrap();
                let mut tx = writer.begin().unwrap();
                tx.replace_file(&revision15_facts("a.toy")).unwrap();
                if native {
                    tx.conn()
                        .execute_batch(
                            "INSERT INTO native_ids VALUES ('a.toy', zeroblob(8), zeroblob(16));
                             INSERT INTO queue (identity, path, origins, active) VALUES ('a.toy', 'a.toy', 1, 1);
                             INSERT INTO native_debt VALUES ('a.toy', zeroblob(8), zeroblob(16), 1,
                                 zeroblob(8), zeroblob(16), zeroblob(16), 0, 1);",
                        )
                        .unwrap();
                }
                tx.commit().unwrap();
                Reader::open(&dir.0)
                    .unwrap()
                    .read(super::dump)
                    .unwrap()
                    .value
            })
            .collect();
        assert_eq!(dumps[0], dumps[1]);
    }

    /// A ready store with one persisted pending marker written without a new graph version.
    struct Marked {
        writer: Writer,
        reader: Reader,
        root: crate::confine::Root,
        min: super::MinVersion,
        _dir: TestStore,
    }

    fn revision15_marked(key: &str) -> Marked {
        let dir = TestStore::new();
        let root_dir = dir.0.join("root");
        std::fs::create_dir(&root_dir).unwrap();
        let mut writer = Writer::open(&dir.0).unwrap().unwrap();
        let mut tx = writer.begin().unwrap();
        tx.set_meta("full_sweep_seen", "true").unwrap();
        tx.commit().unwrap();
        let mut reader = Reader::open(&dir.0).unwrap();
        let ready = reader.read(super::completion).unwrap();
        assert_eq!(ready.value.index_state(), "ready");
        let min = super::MinVersion {
            db_epoch: ready.db_epoch,
            graph_version: ready.graph_version,
        };
        let mut tx = writer.begin().unwrap();
        tx.set_meta(key, "true").unwrap();
        tx.finish().unwrap();
        Marked {
            writer,
            reader,
            root: crate::confine::Root::new(&root_dir).unwrap(),
            min,
            _dir: dir,
        }
    }

    /// Each reader is checked on what its own final snapshot returned.
    fn revision15_assert_current_readers_gated(m: &mut Marked) {
        assert!(matches!(
            m.reader.read_current(|_, _| Ok(())),
            Err(StoreError::InputPending(_))
        ));
        assert!(matches!(
            m.reader
                .read_current_min(&m.min, Duration::ZERO, |_, _| Ok(())),
            Err(StoreError::InputPending(_))
        ));
        let (fresh, _) = crate::fresh::read_fresh(
            &mut m.reader,
            &m.root,
            &[],
            Some(&m.min),
            Duration::ZERO,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(fresh.reached, Some(false));
    }

    #[test]
    fn revision15_admission_only_pending_keeps_raw_minimum_reached() {
        let mut m = revision15_marked("discovery_pending");
        let raw = m
            .reader
            .read_min(&m.min, Duration::ZERO, super::completion)
            .unwrap();
        assert_eq!(raw.reached, Some(true));
        assert_eq!(raw.graph_version, m.min.graph_version);
        assert_eq!(raw.value.index_state(), "building");
        revision15_assert_current_readers_gated(&mut m);
        assert_eq!(m.writer.graph_version().unwrap(), m.min.graph_version);
    }

    #[test]
    fn revision15_stat_only_pending_makes_raw_minimum_unreached() {
        let mut m = revision15_marked("watch_stat_pending");
        let raw = m
            .reader
            .read_min(&m.min, Duration::ZERO, super::completion)
            .unwrap();
        assert_eq!(raw.reached, Some(false), "{raw:?}");
        assert_eq!(raw.graph_version, m.min.graph_version);
        assert_eq!(raw.value.index_state(), "building");
        assert!(matches!(
            m.reader
                .read(super::current_health)
                .map(|answer| answer.value),
            Err(StoreError::InputPending(_))
        ));
        revision15_assert_current_readers_gated(&mut m);
        assert_eq!(m.writer.graph_version().unwrap(), m.min.graph_version);
    }

    #[test]
    fn revision15_full_pending_makes_raw_minimum_unreached() {
        let mut m = revision15_marked("watch_recovery_pending");
        let raw = m
            .reader
            .read_min(&m.min, Duration::ZERO, super::completion)
            .unwrap();
        assert_eq!(raw.reached, Some(false), "{raw:?}");
        assert_eq!(raw.graph_version, m.min.graph_version);
        assert_eq!(raw.value.index_state(), "building");
        assert!(matches!(
            m.reader
                .read(super::current_health)
                .map(|answer| answer.value),
            Err(StoreError::InputPending(_))
        ));
        revision15_assert_current_readers_gated(&mut m);
        assert_eq!(m.writer.graph_version().unwrap(), m.min.graph_version);
    }

    #[test]
    fn revision15_named_count_zero_does_not_erase_stat_scope() {
        let mut m = revision15_marked("watch_stat_pending");
        let health = m.reader.read(super::completion).unwrap();
        assert_eq!(health.value.queued_count, 0);
        assert_eq!(health.graph_version, m.min.graph_version);
        assert_eq!(health.value.index_state(), "building", "{health:?}");
    }
}

/// One write transaction: replace facts, set edges, then `commit` bumps `graph_version`.
pub struct WriteTxn<'a> {
    writer: &'a mut Writer,
    touched: BTreeSet<String>,
    /// A step failed: its partial writes stay in the transaction, so `commit` refuses it.
    failed: bool,
    done: bool,
    /// An edge was set: a graph change that `touched` (file paths) does not record.
    edges_written: bool,
    /// A key versioned with the graph (architecture §5) was written: HEAD, `walk_inputs`, `failed_inputs`,
    /// `full_sweep_seen` or `rehash_owed`. A metadata-only commit refuses it.
    versioned_written: bool,
    /// `native_map_valid` was "true" when the transaction began.
    map_valid_at_begin: bool,
    /// The attested validation path marked the map valid in this transaction, after any invalidation.
    map_attested: bool,
    /// The map was invalidated in this transaction.
    map_invalidated: bool,
}

/// The `meta` keys kept with a graph version, which only a versioned commit may write.
const VERSIONED_KEYS: [&str; 5] = [
    "head",
    "walk_inputs",
    "failed_inputs",
    "full_sweep_seen",
    "rehash_owed",
];

impl WriteTxn<'_> {
    /// The transaction's connection, for reads; writes go through the methods below.
    pub fn conn(&self) -> &Connection {
        &self.writer.conn
    }

    fn track<T>(&mut self, result: Result<T>) -> Result<T> {
        self.failed |= result.is_err();
        result
    }

    /// Removes a file and everything extracted from it, with the edges of its sites. Edges from other files to its
    /// symbols must be re-resolved before `commit`.
    pub fn remove_file(&mut self, path: &str) -> Result<()> {
        let result = self.remove_file_inner(path);
        self.track(result)
    }

    /// Replaces a file's facts. Ordinals number definitions sharing path, kind and qualified name in source order.
    /// Without a witnessed identity the native map stops being attested (revision 15).
    pub fn replace_file(&mut self, facts: &FileFacts) -> Result<()> {
        let result = self
            .replace_file_inner(facts)
            .and_then(|()| self.invalidate_native_map());
        self.track(result)
    }

    /// Sets (or replaces) the edge of an existing site; every target must be an existing symbol.
    pub fn set_edge(&mut self, edge: &Edge) -> Result<()> {
        self.edges_written = true;
        let result = self.set_edge_inner(edge);
        self.track(result)
    }

    /// Records the git `HEAD` the version was built from.
    pub fn set_head(&mut self, head: Option<&str>) -> Result<()> {
        self.versioned_written = true;
        let result = self.set_head_inner(head);
        self.track(result)
    }

    pub(crate) fn set_progress(&mut self, old: &Progress, new: &Progress) -> Result<()> {
        let json_error = |e: serde_json::Error| invalid(e.to_string());
        if old.failed_inputs != new.failed_inputs {
            let text = serde_json::to_string(&new.failed_inputs.iter().collect::<Vec<_>>())
                .map_err(json_error)?;
            self.set_meta("failed_inputs", &text)?;
        }
        if old.full_sweep_seen != new.full_sweep_seen {
            self.set_meta("full_sweep_seen", "true")?;
        }
        if old.rehash_owed != new.rehash_owed {
            let text = serde_json::to_string(&new.rehash_owed).map_err(json_error)?;
            self.set_meta("rehash_owed", &text)?;
        }
        if old.discovery_pending && !new.discovery_pending {
            self.conn()
                .execute("DELETE FROM meta WHERE key = 'discovery_pending'", [])?;
        }
        Ok(())
    }

    /// Registers a watch batch's paths as WATCH work; `false` when the debt collapsed to full recovery.
    pub(crate) fn register_watch(&mut self, paths: &BTreeSet<String>) -> Result<bool> {
        // Deferred seeds retain their quota while only the new batch drives ordinary work.
        self.conn().execute(
            "UPDATE queue SET active = 0 WHERE origins & 1 AND active",
            [],
        )?;
        queue::register(self, paths.iter().map(String::as_str), true)
    }

    /// Registers `paths` as OTHER work inside this transaction (test seeding).
    #[cfg(test)]
    pub(crate) fn register_other(&mut self, paths: &[&str]) -> Result<bool> {
        queue::register(self, paths.iter().copied(), false)
    }

    /// [clear_work_covering](Self::clear_work_covering) with no coverage beyond the completion's own stat walk.
    #[cfg(test)]
    pub(crate) fn clear_work(
        &mut self,
        full: bool,
        watch: bool,
        attempted: &BTreeSet<String>,
        failed: &BTreeSet<String>,
    ) -> Result<()> {
        queue::complete(self.conn(), full, watch, attempted, failed)
    }

    pub(crate) fn clear_work_covering(
        &mut self,
        full: bool,
        watch: bool,
        attempted: &BTreeSet<String>,
        failed: &BTreeSet<String>,
        covered: &queue::Covered,
    ) -> Result<()> {
        queue::complete_covering(self.conn(), full, watch, attempted, failed, covered)
    }

    /// Sets a `meta` value the indexer keeps with the version (such as `walk_inputs`).
    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<()> {
        self.versioned_written |= VERSIONED_KEYS.contains(&key);
        let result = self
            .conn()
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                [key, value],
            )
            .map(|_| ())
            .map_err(StoreError::from);
        self.track(result)
    }

    fn remove_file_inner(&mut self, path: &str) -> Result<()> {
        self.touched.insert(path.to_string());
        let c = self.conn();
        c.prepare_cached("DELETE FROM edge_targets WHERE site_path = ?1")?
            .execute([path])?;
        c.prepare_cached("DELETE FROM edges WHERE site_path = ?1")?
            .execute([path])?;
        for table in ["sites", "symbols", "anchors", "names", "files"] {
            c.prepare_cached(&format!("DELETE FROM {table} WHERE path = ?1"))?
                .execute([path])?;
        }
        Ok(())
    }

    fn replace_file_inner(&mut self, facts: &FileFacts) -> Result<()> {
        let f = &facts.file;
        self.remove_file_inner(&f.path)?;
        let c = self.conn();
        let ranges: Vec<[u32; 2]> = f.error_ranges.iter().map(|s| [s.start, s.end]).collect();
        c.prepare_cached(
            "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .execute(
            params![
                f.path,
                f.language,
                f.encoding,
                f.size as i64,
                f.mtime_ns,
                f.hash,
                f.parse_status,
                serde_json::to_string(&ranges).expect("plain data")
            ],
        )?;
        let symbols = &facts.symbols;
        let mut order: Vec<usize> = (0..symbols.len()).collect();
        order.sort_by_key(|&i| (symbols[i].item_span.start, symbols[i].name_span.start));
        let mut ordinals = vec![0u32; symbols.len()];
        let mut seen: HashMap<(&str, &str), u32> = HashMap::new();
        for i in order {
            let next = seen
                .entry((&symbols[i].kind, &symbols[i].qualified_name))
                .or_insert(0);
            ordinals[i] = *next;
            *next += 1;
        }
        let mut names = BTreeSet::from([f.path.as_str()]);
        for (i, s) in symbols.iter().enumerate() {
            check_span(s.name_span)?;
            check_span(s.item_span)?;
            let parent = match s.parent {
                Some(p) if p < symbols.len() && p != i => Some(&symbols[p]),
                Some(p) => return Err(invalid(format!("{}: symbol {i} has parent {p}", f.path))),
                None => None,
            };
            c.prepare_cached(
                "INSERT INTO symbols (path, kind, qualified_name, ordinal, name, name_start, name_end, item_start,
                 item_end, signature, visibility, attributes, parent_kind, parent_qualified_name, parent_ordinal)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?
            .execute(
                params![
                    f.path,
                    s.kind,
                    s.qualified_name,
                    ordinals[i],
                    s.name,
                    s.name_span.start,
                    s.name_span.end,
                    s.item_span.start,
                    s.item_span.end,
                    s.signature,
                    s.visibility,
                    serde_json::to_string(&s.attributes).expect("plain data"),
                    parent.map(|p| &p.kind),
                    parent.map(|p| &p.qualified_name),
                    s.parent.map(|p| ordinals[p]),
                ],
            )?;
            names.insert(&s.name);
            names.insert(&s.qualified_name);
        }
        for s in &facts.sites {
            check_span(s.span)?;
            c.prepare_cached(
                "INSERT INTO sites (path, start, end, kind, name, qualifier) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(
                params![f.path, s.span.start, s.span.end, s.kind, s.name, s.qualifier],
            )?;
        }
        for a in &facts.anchors {
            check_span(a.span)?;
            c.prepare_cached(
                "INSERT INTO anchors (path, anchor, start, end, explicit, text) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(
                params![f.path, a.anchor, a.span.start, a.span.end, a.explicit, a.text],
            )?;
            if let Some(text) = &a.text {
                names.insert(text);
            }
        }
        for text in names {
            c.prepare_cached("INSERT INTO names (path, text) VALUES (?1, ?2)")?
                .execute([&f.path, text])?;
        }
        Ok(())
    }

    fn set_edge_inner(&mut self, edge: &Edge) -> Result<()> {
        edge.check().map_err(invalid)?;
        let s = &edge.site;
        let c = self.conn();
        let site = params![s.path, s.span.start, s.span.end, s.kind];
        let exists: Option<i64> = c
            .prepare_cached(
                "SELECT 1 FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4",
            )?
            .query_row(site, |r| r.get(0))
            .optional()?;
        if exists.is_none() {
            return Err(invalid(format!("edge for a missing site {s:?}")));
        }
        for t in &edge.targets {
            let found: Option<i64> = c
                .prepare_cached(
                    "SELECT 1 FROM symbols WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
                )?
                .query_row(params![t.path, t.kind, t.qualified_name, t.ordinal], |r| r.get(0))
                .optional()?;
            if found.is_none() {
                return Err(invalid(format!("edge target is not a symbol: {t:?}")));
            }
        }
        let key = "site_path = ?1 AND site_start = ?2 AND site_end = ?3 AND site_kind = ?4";
        c.prepare_cached(&format!("DELETE FROM edge_targets WHERE {key}"))?
            .execute(site)?;
        c.prepare_cached(&format!("DELETE FROM edges WHERE {key}"))?
            .execute(site)?;
        c.prepare_cached(
            "INSERT INTO edges (site_path, site_start, site_end, site_kind, kind, status, reason, decider, count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?
        .execute(
            params![
                s.path,
                s.span.start,
                s.span.end,
                s.kind,
                edge.kind.as_str(),
                edge.status.as_str(),
                edge.reason.map(|r| r.as_str()),
                edge.decider,
                edge.count
            ],
        )?;
        for t in &edge.targets {
            c.prepare_cached(
                "INSERT INTO edge_targets (site_path, site_start, site_end, site_kind, path, kind, qualified_name,
                 ordinal) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(
                params![s.path, s.span.start, s.span.end, s.kind, t.path, t.kind, t.qualified_name, t.ordinal],
            )?;
        }
        Ok(())
    }

    fn set_head_inner(&mut self, head: Option<&str>) -> Result<()> {
        match head {
            Some(h) => self.conn().execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('head', ?1)",
                [h],
            )?,
            None => self
                .conn()
                .execute("DELETE FROM meta WHERE key = 'head'", [])?,
        };
        Ok(())
    }

    /// Checks that every site of a changed file has an edge and no edge targets a removed symbol, then commits the
    /// next `graph_version` and returns it. A maintenance error names the already committed version.
    pub fn commit(mut self) -> Result<u64> {
        // Review 80 B2: only the attested validation path may make the map valid; a public setter or raw write may not.
        let attested = self.map_attested || (self.map_valid_at_begin && !self.map_invalidated);
        // A1 invariant W: this public commit resolves no WATCH native debt, so with debt present the map stops being valid.
        let version = self.commit_graph(|c| {
            if !attested
                || c.query_row("SELECT EXISTS (SELECT 1 FROM native_debt)", [], |r| {
                    r.get::<_, bool>(0)
                })?
            {
                c.execute("DELETE FROM meta WHERE key = ?1", [native::MAP_VALID])?;
            }
            Ok(())
        })?;
        self.writer.checkpoint(version)?;
        Ok(version)
    }

    #[cfg(test)]
    fn publish(self) -> Result<u64> {
        self.publish_with(|_| Ok(()))
    }

    pub(crate) fn publish_with(
        mut self,
        cut: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<u64> {
        self.commit_graph(cut)
    }

    fn commit_graph(&mut self, cut: impl FnOnce(&Connection) -> Result<()>) -> Result<u64> {
        if self.failed {
            return Err(invalid(
                "a step of this transaction failed; it was rolled back",
            ));
        }
        let c = &self.writer.conn;
        for path in &self.touched {
            let unresolved: i64 = c.query_row(
                "SELECT count(*) FROM sites s WHERE s.path = ?1 AND NOT EXISTS (SELECT 1 FROM edges e WHERE
                 e.site_path = s.path AND e.site_start = s.start AND e.site_end = s.end AND e.site_kind = s.kind)",
                [path],
                |r| r.get(0),
            )?;
            let dangling: i64 = c.query_row(
                "SELECT count(*) FROM edge_targets t WHERE t.path = ?1 AND NOT EXISTS (SELECT 1 FROM symbols s WHERE
                 s.path = t.path AND s.kind = t.kind AND s.qualified_name = t.qualified_name AND s.ordinal = t.ordinal)",
                [path],
                |r| r.get(0),
            )?;
            if unresolved > 0 || dangling > 0 {
                return Err(invalid(format!(
                    "{path}: {unresolved} sites without an edge, {dangling} edges to removed symbols"
                )));
            }
        }
        let version = read_version(c)?.1 + 1;
        c.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'graph_version'",
            [version as i64],
        )?;
        c.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'commit_time_ms'",
            [now_ms()],
        )?;
        cut(c)?;
        self.finish_inner()?;
        Ok(version)
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        self.finish_inner()
    }

    fn finish_inner(&mut self) -> Result<()> {
        self.conn().execute_batch("COMMIT")?;
        self.done = true;
        #[cfg(test)]
        crate::watch::trace::markers_settled(true);
        Ok(())
    }
}

impl Drop for WriteTxn<'_> {
    fn drop(&mut self) {
        #[cfg(test)]
        if !self.done {
            crate::watch::trace::markers_settled(false);
        }
        if !self.done
            && !self.writer.conn.is_autocommit()
            && let Err(e) = self.writer.conn.execute_batch("ROLLBACK")
        {
            self.writer.rollback_error = Some(e);
        }
    }
}

fn check_span(span: Span) -> Result<()> {
    if span.start > span.end {
        return Err(invalid(format!("span {span:?} ends before it starts")));
    }
    Ok(())
}

/// A row of `files` as the sweep compares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFile {
    pub hash: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub parse_status: String,
}

/// `min_version` is meaningful only within its `db_epoch`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinVersion {
    pub db_epoch: String,
    pub graph_version: u64,
}

/// A read result with the version it was read at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer<T> {
    pub db_epoch: String,
    pub graph_version: u64,
    /// Set when a `min_version` was asked for: whether this answer is at least that version of that `db_epoch`.
    pub reached: Option<bool>,
    pub value: T,
}

/// A read-only connection. Each read runs in one read transaction that reads the version first.
pub struct Reader {
    dir: PathBuf,
    /// Dropped after database damage or an unconfirmed rollback. The next read opens it again.
    conn: Option<Connection>,
}

struct ReadCleanup<'a>(&'a mut Option<Connection>);

impl Drop for ReadCleanup<'_> {
    fn drop(&mut self) {
        // The transaction guard has already tried to roll back, including while unwinding.
        if self.0.as_ref().is_some_and(|conn| !conn.is_autocommit()) {
            *self.0 = None;
        }
    }
}

fn open_database(dir: &Path, flags: OpenFlags) -> Result<Connection> {
    #[cfg(test)]
    tests::SQLITE_OPEN_ATTEMPTS.with(|count| count.set(count.get() + 1));
    let conn = Connection::open_with_flags(db_path(dir), flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    // SQLite can fall back to read-only when its writable open fails.
    if flags.contains(OpenFlags::SQLITE_OPEN_READ_WRITE) && conn.is_readonly("main")? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the main database cannot be opened for writing",
        )
        .into());
    }
    conn.busy_timeout(BUSY)?;
    Ok(conn)
}

fn set_admission_close_policy(conn: &Connection, protect: bool) -> Result<()> {
    let observed = conn
        .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, protect)
        .map_err(|error| StoreError::Cleanup(format!("SQLite close policy: {error}")))?;
    if observed != protect {
        return Err(StoreError::Cleanup(
            "SQLite close policy was not applied".into(),
        ));
    }
    Ok(())
}

fn admission_connection(dir: &Path) -> Result<Connection> {
    let conn = open_database(dir, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    match set_admission_close_policy(&conn, true) {
        Ok(()) => Ok(conn),
        Err(error) => close_admission(conn, Err(error)),
    }
}

fn close_admission<T>(conn: Connection, result: Result<T>) -> Result<T> {
    let clean = conn.is_autocommit();
    conn.close().map_err(|(_, error)| {
        StoreError::Cleanup(format!("admission connection close: {error}"))
    })?;
    if !clean {
        return Err(StoreError::Cleanup(
            "SQLite still has an open admission transaction".into(),
        ));
    }
    result
}

fn connect(dir: &Path) -> Result<Connection> {
    let admission = format::admit(dir)?;
    if !admission.database {
        return Err(if admission.reset {
            resetting()
        } else {
            StoreError::NotInitialized
        });
    }
    let conn = admission_connection(dir)?;
    match format::initialized(&conn) {
        Err(error) if !admission.reset || !is_corrupt(&error) => close_admission(conn, Err(error)),
        _ if admission.reset => close_admission(conn, Err(resetting())),
        Ok(false) => close_admission(conn, Err(StoreError::NotInitialized)),
        Ok(true) => {
            let setup = conn
                .pragma_update(None, "query_only", true)
                .map_err(StoreError::from)
                .and_then(|()| set_admission_close_policy(&conn, false));
            match setup {
                Ok(()) => Ok(conn),
                Err(error) => close_admission(conn, Err(error)),
            }
        }
        Err(error) => close_admission(conn, Err(error)),
    }
}

fn resetting() -> StoreError {
    StoreError::Corrupt("the writer is replacing a damaged database".into())
}

/// `BEGIN` → read `db_epoch` and `graph_version` → `query` → `COMMIT`: one answer never mixes versions.
fn read_on<T>(
    conn: &Connection,
    query: impl FnOnce(&Connection) -> Result<T>,
) -> Result<Answer<T>> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Deferred)?;
    if !format::initialized(&tx)? {
        return Err(StoreError::NotInitialized);
    }
    let (db_epoch, graph_version) = read_version(&tx)?;
    let answer = Answer {
        db_epoch,
        graph_version,
        reached: None,
        value: query(&tx)?,
    };
    tx.commit()?;
    Ok(answer)
}

impl Reader {
    pub fn open(dir: &Path) -> Result<Reader> {
        Ok(Reader {
            dir: dir.to_path_buf(),
            conn: Some(connect(dir)?),
        })
    }

    /// One read in one read transaction (see [`read_on`]).
    pub fn read<T>(&mut self, query: impl FnOnce(&Connection) -> Result<T>) -> Result<Answer<T>> {
        if format::regular(&self.dir.join(RESET_MARK))? {
            self.conn = None;
            self.conn = Some(connect(&self.dir)?);
        }
        if self.conn.is_none() {
            self.conn = Some(connect(&self.dir)?);
        }
        let guard = ReadCleanup(&mut self.conn);
        let answer = read_on(guard.0.as_ref().expect("open reader"), query);
        drop(guard);
        if self.conn.is_none() {
            return Err(StoreError::Cleanup(
                "SQLite still has an open read transaction".into(),
            ));
        }
        if matches!(&answer, Err(e) if is_corrupt(e)) {
            self.conn = None;
        }
        answer
    }

    /// Reads current structural facts or returns their same-snapshot pending health.
    pub fn read_current<T>(
        &mut self,
        query: impl FnOnce(&Connection, Completion) -> Result<T>,
    ) -> Result<Answer<T>> {
        self.read(|conn| query(conn, current_health(conn)?))
    }

    /// Like [Self::read_current], with the minimum-version wait of [Self::read_min].
    pub fn read_current_min<T>(
        &mut self,
        min: &MinVersion,
        wait: Duration,
        query: impl FnOnce(&Connection, Completion) -> Result<T>,
    ) -> Result<Answer<T>> {
        self.read_min(min, wait, |conn| query(conn, current_health(conn)?))
    }

    /// Like `read`, but first polls for up to `wait` (at most [`MAX_WAIT`]) until `min` is reached. A
    /// `min_version` from another `db_epoch` is never reached.
    pub fn read_min<T>(
        &mut self,
        min: &MinVersion,
        wait: Duration,
        query: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<Answer<T>> {
        let deadline = Instant::now() + wait.min(MAX_WAIT);
        loop {
            let now = self.read(|_| Ok(()))?;
            if now.db_epoch != min.db_epoch
                || now.graph_version >= min.graph_version
                || Instant::now() >= deadline
            {
                break;
            }
            std::thread::sleep(POLL);
        }
        // Admission-only pending keeps reached; full or stat health does not.
        let answer = self.read(|conn| {
            Ok((
                watch_recovery_pending(conn)? || watch_stat_pending(conn)?,
                query(conn)?,
            ))
        })?;
        let (recovering, value) = answer.value;
        Ok(Answer {
            reached: Some(
                !recovering
                    && answer.db_epoch == min.db_epoch
                    && answer.graph_version >= min.graph_version,
            ),
            db_epoch: answer.db_epoch,
            graph_version: answer.graph_version,
            value,
        })
    }
}

/// Same-snapshot guard for structural queries used inside a freshness transaction.
pub fn current_health(conn: &Connection) -> Result<Completion> {
    let health = completion(conn)?;
    if health.discovery_pending {
        Err(StoreError::InputPending(Box::new(health)))
    } else {
        Ok(health)
    }
}

fn json(text: Option<&str>) -> String {
    serde_json::to_string(&text).expect("plain data")
}

/// The canonical dump (architecture §11): a sorted text rendering of files, symbols, sites, edges (with candidate
/// sets) and anchors. Two graphs are equal when their dumps are byte-identical.
pub fn dump(conn: &Connection) -> Result<String> {
    let mut out = String::new();
    let mut rows =
        |sql: &str,
         line: &mut dyn FnMut(&rusqlite::Row<'_>, &mut String) -> rusqlite::Result<()>| {
            let mut stmt = conn.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                line(row, &mut out)?;
                out.push('\n');
            }
            Ok::<_, StoreError>(())
        };
    let s = |row: &rusqlite::Row<'_>, i: usize| -> rusqlite::Result<String> {
        Ok(json(row.get::<_, Option<String>>(i)?.as_deref()))
    };
    rows(
        "SELECT key, value FROM meta WHERE (key = 'full_sweep_seen' AND value = 'true') OR
         (key = 'rehash_owed' AND value <> 'null') OR (key = 'failed_inputs' AND value <> '[]') ORDER BY key",
        &mut |r, o| {
            write!(o, "meta\t{}\t{}", s(r, 0)?, s(r, 1)?).ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT path, hash, encoding, parse_status, error_ranges FROM files ORDER BY path",
        &mut |r, o| {
            write!(
                o,
                "file\t{}\t{}\t{}\t{}\t{}",
                s(r, 0)?,
                s(r, 1)?,
                s(r, 2)?,
                s(r, 3)?,
                r.get::<_, String>(4)?
            )
            .ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT path, kind, qualified_name, ordinal, name, name_start, name_end, item_start, item_end, signature,
         visibility, attributes, parent_kind, parent_qualified_name, parent_ordinal
         FROM symbols ORDER BY path, kind, qualified_name, ordinal",
        &mut |r, o| {
            let parent = match r.get::<_, Option<i64>>(14)? {
                Some(ordinal) => format!("[{},{},{ordinal}]", s(r, 12)?, s(r, 13)?),
                None => "null".into(),
            };
            write!(
                o,
                "symbol\t{}\t{}\t{}\t{}\t{}\t{}..{}\t{}..{}\t{}\t{}\t{}\t{parent}",
                s(r, 0)?,
                s(r, 1)?,
                s(r, 2)?,
                r.get::<_, i64>(3)?,
                s(r, 4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                s(r, 9)?,
                s(r, 10)?,
                r.get::<_, String>(11)?,
            )
            .ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT path, start, end, kind, name, qualifier FROM sites ORDER BY path, start, end, kind",
        &mut |r, o| {
            write!(
                o,
                "site\t{}\t{}..{}\t{}\t{}\t{}",
                s(r, 0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                s(r, 3)?,
                s(r, 4)?,
                s(r, 5)?
            )
            .ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT e.site_path, e.site_start, e.site_end, e.site_kind, e.kind, e.status, e.reason, e.decider, e.count,
         (SELECT json_group_array(json_array(t.path, t.kind, t.qualified_name, t.ordinal)
                                  ORDER BY t.path, t.kind, t.qualified_name, t.ordinal)
          FROM edge_targets t WHERE t.site_path = e.site_path AND t.site_start = e.site_start AND
           t.site_end = e.site_end AND t.site_kind = e.site_kind)
         FROM edges e ORDER BY e.site_path, e.site_start, e.site_end, e.site_kind",
        &mut |r, o| {
            write!(
                o,
                "edge\t{}\t{}..{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                s(r, 0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                s(r, 3)?,
                s(r, 4)?,
                s(r, 5)?,
                s(r, 6)?,
                s(r, 7)?,
                r.get::<_, Option<i64>>(8)?.map_or("null".into(), |c| c.to_string()),
                r.get::<_, String>(9)?,
            )
            .ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT path, anchor, start, end, explicit, text FROM anchors ORDER BY path, anchor, start",
        &mut |r, o| {
            write!(
                o,
                "anchor\t{}\t{}\t{}..{}\t{}\t{}",
                s(r, 0)?,
                s(r, 1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, bool>(4)?,
                s(r, 5)?
            )
            .ok();
            Ok(())
        },
    )?;
    Ok(out)
}
