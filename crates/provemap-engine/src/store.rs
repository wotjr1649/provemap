//! The graph database: schema, `db_epoch`, write and read protocols, read-your-writes by version and the canonical
//! dump (docs/architecture.md §2, §5, §11).

use crate::confine::Root;
use crate::data_dir::{Admitted, Hooks, Lease, Placement, PlacementError, Reason, admit_with};
use crate::model::{Edge, FileFacts, Span};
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
/// The git `HEAD` file. Every attempt also queues it beside its paths, so that an attempt that never finishes leaves it
/// there and the next one hashes every file.
pub const HEAD_PATH: &str = ".git/HEAD";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Invalid(String),
    #[error("corrupt database: {0}")]
    Corrupt(String),
    #[error("cannot confirm transaction cleanup: {0}")]
    Cleanup(String),
    #[error("discovery rules or enumeration are unavailable")]
    DiscoveryUnavailable,
    #[error(transparent)]
    Placement(#[from] crate::data_dir::PlacementError),
    #[error("graph version {version} committed; checkpoint failed: {error}")]
    Maintenance {
        version: u64,
        error: Box<StoreError>,
    },
}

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
            full_sweep_seen: meta(conn, "full_sweep_seen")?.as_deref() == Some("true"),
            discovery_pending: meta(conn, "discovery_pending")?.as_deref() == Some("true"),
            rehash_owed,
        })
    }
}

/// Health of the same persisted snapshot as the graph data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    pub queued: Vec<String>,
    pub failed_inputs: FailedInputs,
    pub full_sweep_seen: bool,
    pub discovery_pending: bool,
    pub rehash_owed: Option<RehashOwed>,
    pub retryable_parses: Vec<String>,
}

impl Completion {
    /// The queued files. The [HEAD_PATH] every attempt queues is not one of them: it says that a check has not finished,
    /// which [Completion::index_state] says too, not that a file changed.
    pub fn queued_files(&self) -> impl Iterator<Item = &String> {
        self.queued.iter().filter(|path| *path != HEAD_PATH)
    }

    pub fn index_state(&self) -> &'static str {
        if self.full_sweep_seen
            && self.queued.is_empty()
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
        queued: queued(conn)?,
        failed_inputs: progress.failed_inputs,
        full_sweep_seen: progress.full_sweep_seen,
        discovery_pending: progress.discovery_pending,
        rehash_owed: progress.rehash_owed,
        retryable_parses: strings(
            conn,
            "SELECT path FROM files WHERE parse_status IN ('parse_timeout', 'parse_error', 'parse_panic') ORDER BY path",
        )?,
    })
}

/// One row of [LanguageStatus]: a language with at least one file in the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageCount {
    pub language: String,
    /// Linguist's `type` of the id (`programming`, `data`, `markup`, `prose`); `None` for `unknown`.
    pub kind: Option<&'static str>,
    pub tier: u8,
    pub files: u64,
}

/// The languages of one persisted snapshot (spec B1, design S5-6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageStatus {
    pub index_state: &'static str,
    /// `meta.partitions`: each member's name and tier.
    pub partitions: BTreeMap<String, u8>,
    /// Ordered by language id bytes.
    pub languages: Vec<LanguageCount>,
}

/// The languages of the persisted snapshot: one row for each language with at least one `files` row, ordered by id bytes, with
/// the tier its partition set gives it (0 for a language no member claims) and Linguist's kind. Called through
/// `Reader::read`, so the answer carries the `db_epoch` and `graph_version` it was read at. Counts are of the stored rows, not
/// of the disk (architecture §13 O-5): a file whose read now fails keeps its row and so its label.
pub fn language_status(conn: &Connection) -> Result<LanguageStatus> {
    let index_state = completion(conn)?.index_state();
    let Some(text) = partitions_record(conn)? else {
        // before the first committed sweep (graph version 0): no partition set, so no tier is invented
        return Ok(LanguageStatus {
            index_state,
            partitions: BTreeMap::new(),
            languages: Vec::new(),
        });
    };
    let partitions = parse_partitions(&text)?;
    let mut languages = Vec::new();
    let mut stmt =
        conn.prepare("SELECT language, count(*) FROM files GROUP BY language ORDER BY language")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let (language, files): (String, i64) = (row.get(0)?, row.get(1)?);
        let live = crate::detect::kind_of(&language);
        let tier = match partitions.get(&language) {
            Some(t) => *t,
            None if live.is_some() || language == crate::detect::UNKNOWN => 0,
            None => {
                return Err(StoreError::Corrupt(format!(
                    "files holds the language {language:?}, which is no language id and no partition"
                )));
            }
        };
        languages.push(LanguageCount {
            kind: live.map(crate::detect::Kind::as_str),
            language,
            tier,
            files: files as u64,
        });
    }
    // a snapshot whose rows contradict its partition set is no snapshot to report (a graph restamped by an earlier build)
    partition_rows_agree(conn, &partitions)?;
    Ok(LanguageStatus {
        index_state,
        partitions,
        languages,
    })
}

/// `meta.partitions` of a graph: `None` before its first publication (graph version 0), the stored text after. A published
/// graph (version above 0) always has it, since the indexer writes it in the transaction that publishes the first version; its
/// absence is a lost record, not an initial state, and is `Corrupt`: no status and no writer may treat it as a new graph.
pub(crate) fn partitions_record(conn: &Connection) -> Result<Option<String>> {
    if let Some(text) = meta(conn, "partitions")? {
        return Ok(Some(text));
    }
    match read_version(conn)?.1 {
        0 => Ok(None),
        version => Err(StoreError::Corrupt(format!(
            "graph version {version} is published but meta.partitions is missing"
        ))),
    }
}

/// The statement of [partition_rows_agree] for a set of `members` partition names (parameters `?1..`), of which `tier2` are
/// tier 2 (the parameters after them). It is driven by `files` and reaches each fact table through its primary key's first
/// column (`path`, or `site_path` for `edges`), so it never scans `symbols`, `sites`, `anchors` or `edges` (the plan is pinned
/// by a test). Row: the language, and the rule that fired, the lowest number first (1: facts of a file no partition owns; 2: a
/// resolved edge below tier 2; 3: a resolved edge whose symbol target is in a file of a member below tier 2).
pub(crate) fn partition_rows_sql(members: usize, tier2: usize) -> String {
    let list = |from: usize, n: usize| {
        (from..from + n)
            .map(|i| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (member, tier2) = (list(0, members), list(members, tier2));
    let facts = "EXISTS (SELECT 1 FROM symbols WHERE symbols.path = f.path)
            OR EXISTS (SELECT 1 FROM sites WHERE sites.path = f.path)
            OR EXISTS (SELECT 1 FROM anchors WHERE anchors.path = f.path)";
    // a symbol target of a member below tier 2 (3): the file's own symbols are what a target names, and the pseudo kinds name files
    let symbol_target = "f.language IN ({member}) AND EXISTS (SELECT 1 FROM edge_targets t JOIN edges e
                  ON e.site_path = t.site_path AND e.site_start = t.site_start AND e.site_end = t.site_end AND e.site_kind = t.site_kind
                  WHERE t.path = f.path AND t.kind NOT IN ('@file', '@anchor', '@line') AND e.status = 'resolved')";
    let symbol_target = symbol_target.replace("{member}", &member);
    format!(
        "SELECT f.language, CASE WHEN f.language NOT IN ({member}) AND ({facts}) THEN 1
                                 WHEN EXISTS (SELECT 1 FROM edges WHERE edges.site_path = f.path AND edges.status = 'resolved') THEN 2
                                 ELSE 3 END
         FROM files f
         WHERE f.language NOT IN ({tier2})
           AND ((f.language NOT IN ({member}) AND ({facts}))
                OR EXISTS (SELECT 1 FROM edges WHERE edges.site_path = f.path AND edges.status = 'resolved')
                OR ({symbol_target}))
         ORDER BY 2, 1
         LIMIT 1"
    )
}

/// The rows of a snapshot agree with its partition set (architecture §5, §7): a file of a language that is no member has no
/// symbols, sites or anchors, and a file of a language below tier 2 has no `resolved` edge. An earlier build could stamp a
/// new set on a graph whose record was lost and keep the facts and proofs of the partition it no longer had; those rows
/// contradict the set and are `Corrupt`. Nothing is repaired or deleted.
pub(crate) fn partition_rows_agree(
    conn: &Connection,
    partitions: &BTreeMap<String, u8>,
) -> Result<()> {
    let members: Vec<&str> = partitions.keys().map(String::as_str).collect();
    let tier2: Vec<&str> = partitions
        .iter()
        .filter(|(_, tier)| **tier == 2)
        .map(|(name, _)| name.as_str())
        .collect();
    let sql = partition_rows_sql(members.len(), tier2.len());
    let hit: Option<(String, i64)> = conn
        .prepare_cached(&sql)?
        .query_row(
            rusqlite::params_from_iter(members.iter().chain(tier2.iter())),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match hit {
        None => Ok(()),
        Some((language, 1)) => Err(StoreError::Corrupt(format!(
            "rows contradict meta.partitions: files of language {language:?} hold symbols, sites or anchors but no partition owns that language"
        ))),
        Some((language, 2)) => Err(StoreError::Corrupt(format!(
            "rows contradict meta.partitions: files of language {language:?} hold resolved edges but the tier of that language is below 2"
        ))),
        Some((language, _)) => Err(StoreError::Corrupt(format!(
            "rows contradict meta.partitions: a resolved edge names a symbol of the language {language:?}, whose tier is below 2"
        ))),
    }
}

/// `meta.partitions`: a JSON object from member name to tier 0, 1 or 2.
///
/// A name given twice is `Corrupt` whatever its tiers: the text is read key by key, so no later value replaces an earlier one
/// before the repetition is seen.
fn parse_partitions(text: &str) -> Result<BTreeMap<String, u8>> {
    use serde::de::{Deserializer, Error, MapAccess, Visitor};
    struct Names(BTreeMap<String, u8>);
    struct Entries;
    impl<'de> Visitor<'de> for Entries {
        type Value = Names;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object from partition name to tier")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Names, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((name, tier)) = map.next_entry::<String, serde_json::Value>()? {
                let tier = match tier.as_u64() {
                    Some(t @ 0..=2) => t as u8,
                    _ => return Err(A::Error::custom("a tier is not 0, 1 or 2")),
                };
                if out.insert(name.clone(), tier).is_some() {
                    return Err(A::Error::custom(format!(
                        "the partition name {name:?} is repeated"
                    )));
                }
            }
            Ok(Names(out))
        }
    }
    impl<'de> serde::Deserialize<'de> for Names {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            d.deserialize_map(Entries)
        }
    }
    serde_json::from_str::<Names>(text)
        .map(|names| names.0)
        .map_err(|e| StoreError::Corrupt(format!("meta.partitions {text:?}: {e}")))
}

fn strings(conn: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(sql)?;
    Ok(stmt
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn queued(conn: &Connection) -> Result<Vec<String>> {
    strings(conn, "SELECT path FROM queue ORDER BY path")
}

/// Coordinates come from the same decoded bytes as the graph, even if a live read is stale.
fn line_table(conn: &Connection, path: &str) -> Result<Vec<u8>> {
    let ends: Vec<u8> = conn
        .prepare_cached("SELECT line_ends FROM files WHERE path=?1")?
        .query_row([path], |r| r.get(0))?;
    if !ends.len().is_multiple_of(4) {
        return Err(StoreError::Corrupt("invalid line table".into()));
    }
    Ok(ends)
}

pub fn line_span(conn: &Connection, path: &str, line: usize) -> Result<serde_json::Value> {
    let bytes = line_table(conn, path)?;
    let (table, _) = bytes.as_chunks::<4>();
    if line == 0 || line > table.len() {
        return Err(invalid("line out of range"));
    }
    let start = if line == 1 {
        0
    } else {
        u32::from_le_bytes(table[line - 2]) >> 2
    };
    let last = u32::from_le_bytes(table[line - 1]);
    let end = (last >> 2)
        .checked_sub(last & 3)
        .filter(|end| *end >= start)
        .ok_or_else(|| invalid("invalid line bounds"))?;
    Ok(serde_json::json!({"start_byte":start,"end_byte":end}))
}

pub fn meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;
CREATE TABLE queue (path TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE files (
    path TEXT PRIMARY KEY, language TEXT NOT NULL, encoding TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
    hash TEXT NOT NULL, parse_status TEXT NOT NULL, error_ranges TEXT NOT NULL,
    line_count INTEGER NOT NULL DEFAULT 0 CHECK(line_count >= 0), folded_path TEXT NOT NULL DEFAULT '', line_ends BLOB NOT NULL DEFAULT X'',
    role TEXT NOT NULL DEFAULT 'data', test_spans TEXT NOT NULL DEFAULT '[]'
) WITHOUT ROWID;
CREATE INDEX files_folded ON files(folded_path);
CREATE TABLE symbols (
    path TEXT NOT NULL, kind TEXT NOT NULL, qualified_name TEXT NOT NULL, ordinal INTEGER NOT NULL, name TEXT NOT NULL,
    name_start INTEGER NOT NULL, name_end INTEGER NOT NULL, item_start INTEGER NOT NULL, item_end INTEGER NOT NULL,
    signature TEXT, visibility TEXT, attributes TEXT NOT NULL,
    parent_kind TEXT, parent_qualified_name TEXT, parent_ordinal INTEGER,
    language TEXT NOT NULL,
    PRIMARY KEY (path, kind, qualified_name, ordinal)
) WITHOUT ROWID;
CREATE INDEX symbols_name ON symbols (name);
CREATE INDEX symbols_qualified_name ON symbols (qualified_name);
CREATE TABLE sites (
    path TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL,
    qualifier TEXT, language TEXT NOT NULL,
    silent INTEGER NOT NULL DEFAULT 0 CHECK(silent=0 OR (silent=1 AND language='markdown' AND kind='code')),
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

/// Present while the writer replaces a damaged database; readers drop their connection and answer with an error.
const RESET_MARK: &str = "graph.db.reset";

/// Deletes a database SQLite cannot reset. Windows refuses to delete a file a reader holds open, and a reader may
/// keep answering from its page cache without noticing the damage, so the mark tells readers to let go; the writer
/// waits up to [`MAX_WAIT`] for them and otherwise fails, keeping the mark so the next writer finishes the job.
// shortcut: off Windows the delete succeeds at once and a reader that never saw the mark keeps reading the deleted
// file; Windows is the product platform, so this is handled when another platform is supported.
fn replace_db(dir: &Path) -> Result<()> {
    std::fs::write(dir.join(RESET_MARK), b"")?;
    let deadline = Instant::now() + crate::settings::reset_wait();
    while let Err(e) = delete_db(dir) {
        if Instant::now() >= deadline {
            return Err(e);
        }
        std::thread::sleep(crate::settings::poll());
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
    crate::settings::components()
        .iter()
        .map(|(name, version)| format!("{name}={version}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Refuses a database whose recorded components are not this build's (architecture §5): the engine id is the directory
/// name, so this meets a foreign or hand-copied file, never a corrupt one. It reads only, and the file is left as found:
/// no reset, no repair.
fn check_identity(conn: &Connection) -> Result<()> {
    let recorded: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'components'", [], |r| {
            r.get(0)
        })
        .optional()?;
    let expected = components_text();
    match recorded {
        Some(text) if text == expected => Ok(()),
        other => Err(invalid(format!(
            "graph.db records the identity {:?}, this build is {expected:?}; the file is left untouched",
            other.unwrap_or_default()
        ))),
    }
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

/// Why the last sweep could not read the git index, so that tracked files an ignore rule matches may be missing from
/// the graph; `None` when nothing is missing for that reason. No answer may call itself complete while this is set.
pub fn tracked_unknown(conn: &Connection) -> Result<Option<String>> {
    let inputs = meta(conn, "walk_inputs")?;
    let inputs: Option<serde_json::Value> = inputs.and_then(|t| serde_json::from_str(&t).ok());
    Ok(inputs.and_then(|v| v["tracked_unknown"].as_str().map(String::from)))
}

/// The `walk_inputs` of one partition in the shape a language reads: `skipped` as an array, `packages` by directory with
/// the partition's own value (an array of names or null for unknown; a directory it recorded nothing for is left out)
/// and the shared `exclude` text. `None` when no version recorded any.
pub fn walk_inputs_for(conn: &Connection, partition: &str) -> Result<Option<String>> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'walk_inputs'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(all) = stored.and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        return Ok(None);
    };
    let mut out = serde_json::Map::new();
    out.insert(
        "skipped".into(),
        all["skipped"]
            .get(partition)
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    );
    if let Some(dirs) = all["packages"].as_object() {
        let mine: serde_json::Map<String, serde_json::Value> = dirs
            .iter()
            .filter_map(|(dir, by)| by.get(partition).map(|v| (dir.clone(), v.clone())))
            .collect();
        if !mine.is_empty() {
            out.insert("packages".into(), serde_json::Value::Object(mine));
        }
    }
    if let Some(exclude) = all.get("exclude") {
        out.insert("exclude".into(), exclude.clone());
    }
    Ok(Some(serde_json::Value::Object(out).to_string()))
}

pub fn read_version(conn: &Connection) -> Result<(String, u64)> {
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
    created_empty: bool,
    rollback_error: Option<rusqlite::Error>,
    /// The pin of a placed writer; declared last so it is released after the connection and the lease.
    _pin: Option<Admitted>,
}

impl Writer {
    /// Takes the lease and opens (or creates) the database; `None` while another writer holds the lease.
    /// A corrupt database is deleted and rebuilt with a new `db_epoch`.
    ///
    /// Low-level: it uses `dir` as given and creates it and its parents unchecked, so it does not enforce the
    /// product's data placement (docs/architecture.md §2). The product opens through [`Writer::open_placed`].
    pub fn open(dir: &Path) -> Result<Option<Writer>> {
        let Some(lease) = Lease::try_acquire(dir)? else {
            return Ok(None);
        };
        Self::open_with_lease(dir, lease, None)
    }

    /// The product's constructor: checks the data location of `root` (refusing a location inside the root, inside a
    /// git worktree or repository, or one it cannot decide), creates what is missing, admits the engine directory
    /// and opens it as `open` does. `None` while another writer holds the lease.
    pub fn open_placed(
        root: &Root,
        placement: &Placement,
        engine_id: &str,
    ) -> Result<Option<Writer>> {
        Self::open_admitted(crate::data_dir::admit_for_writer(
            root, placement, engine_id,
        )?)
    }

    #[doc(hidden)]
    pub fn open_placed_with(
        root: &Root,
        placement: &Placement,
        engine_id: &str,
        hooks: &Hooks<'_>,
    ) -> Result<Option<Writer>> {
        Self::open_admitted(admit_with(root, placement, engine_id, true, hooks)?)
    }

    /// Opens a directory that [`crate::data_dir::admit_for_writer`] admitted; the writer keeps its pin.
    pub fn open_admitted(admitted: Admitted) -> Result<Option<Writer>> {
        let Some(lease) = Lease::acquire_in(admitted.dir())? else {
            return Ok(None);
        };
        let dir = admitted.dir().to_path_buf();
        Self::open_with_lease(&dir, lease, Some(admitted))
    }

    fn open_with_lease(dir: &Path, lease: Lease, pin: Option<Admitted>) -> Result<Option<Writer>> {
        // Under the lease, before anything writes (finishing a reset, a read/write connection's checkpoint on close): a
        // readable database of another identity is refused as found. Unreadable, damaged or absent files take the recovery
        // and creation paths below.
        let existed = db_path(dir).exists();
        if existed && let Err(e @ StoreError::Invalid(_)) = connect(dir) {
            return Err(e);
        }
        let interrupted_reset = dir.join(RESET_MARK).exists();
        if interrupted_reset {
            // a replacement of a damaged database was interrupted: finish it
            replace_db(dir)?;
        }
        let (conn, created_empty) = match Self::open_db(dir) {
            Err(e) if is_corrupt(&e) => {
                let raw = Connection::open(db_path(dir))?;
                raw.busy_timeout(Duration::from_millis(
                    crate::settings::get().storage.busy_timeout_ms,
                ))?;
                // Replacing is the fallback when SQLite cannot even read the schema (a damaged header or schema page).
                if reset_db(&raw).is_err() {
                    drop(raw);
                    replace_db(dir)?;
                }
                (Self::open_db(dir)?.0, false)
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
            created_empty: created_empty && !existed && !interrupted_reset,
            rollback_error: None,
            _pin: pin,
        }))
    }

    fn open_db(dir: &Path) -> Result<(Connection, bool)> {
        let mut conn = Connection::open(db_path(dir))?;
        conn.busy_timeout(Duration::from_millis(
            crate::settings::get().storage.busy_timeout_ms,
        ))?;
        // Reads every page, so damage anywhere is found before the writer relies on the file.
        let check: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StoreError::Corrupt(check));
        }
        let exists: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = 'meta'",
            [],
            |r| r.get(0),
        )?;
        // before any pragma that writes or any schema change: a store of another identity is left as found
        if exists != 0 {
            check_identity(&conn)?;
        }
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))?;
        conn.query_row(
            &format!(
                "PRAGMA journal_size_limit = {}",
                crate::settings::get().storage.wal_maintenance_bytes
            ),
            [],
            |r| r.get::<_, i64>(0),
        )?;
        // The graph is a derived cache: a commit lost in a power cut is rebuilt from the files.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // a full build's pages mostly stay in memory until its commit; readers keep SQLite's default (architecture §10)
        conn.pragma_update(
            None,
            "cache_size",
            -crate::settings::get().storage.writer_cache_kib,
        )?;
        // the statements of replace_file, remove_file and set_edge (18), prepared once per connection
        conn.set_prepared_statement_cache_capacity(
            crate::settings::get()
                .storage
                .writer_statement_cache_entries,
        );
        if exists == 0 {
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
        Ok((conn, exists == 0))
    }

    /// Empties a damaged database in place and starts it again with a new `db_epoch`, keeping the lease. On error
    /// the writer keeps its old connection and may try again.
    pub fn rebuild(&mut self) -> Result<()> {
        self.created_empty = false;
        reset_db(&self.conn)?;
        self.conn = Self::open_db(&self.dir)?.0;
        Ok(())
    }

    /// The first attempt can use this lease's creation of an empty graph as evidence.
    pub(crate) fn take_created_empty(&mut self) -> bool {
        std::mem::take(&mut self.created_empty)
    }

    /// Removal hints can arrive while the directory is being deleted. Look up the last
    /// published spelling without opening the disappearing path. '/' sorts just before '0'.
    pub(crate) fn indexed_subtree(&self, rel: &str) -> Result<bool> {
        let path = crate::confine::fold_case(rel);
        Ok(self.conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE folded_path=?1 OR (folded_path>=?2 AND folded_path<?3))")?
        .query_row(params![path,format!("{path}/"),format!("{path}0")],|r|r.get(0))?)
    }

    /// Whether exactly this path is an indexed file.
    pub(crate) fn indexed_file(&self, rel: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE path = ?1)")?
            .query_row([rel], |r| r.get(0))?)
    }

    /// The lease holder publishes reconciliation before exposing any cached answers.
    pub fn begin_startup(&self) -> Result<()> {
        self.conn
            .execute("INSERT OR REPLACE INTO meta VALUES ('startup','1')", [])?;
        Ok(())
    }

    pub(crate) fn record_sweep(&self, skipped: &[(String, String)]) -> Result<()> {
        if self._pin.is_some() {
            let json = serde_json::to_string(skipped).map_err(|_| invalid("invalid sweep data"))?;
            self.conn.execute("INSERT OR REPLACE INTO meta VALUES ('startup','0'),('last_sweep',?1),('skipped',?2)",params![now_ms().to_string(),json])?;
        }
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

    /// [partitions_record] of the writer's graph.
    pub(crate) fn partitions_record(&self) -> Result<Option<String>> {
        partitions_record(&self.conn)
    }

    /// [partition_rows_agree] on the writer's graph.
    pub(crate) fn check_partition_rows(&self, partitions: &BTreeMap<String, u8>) -> Result<()> {
        partition_rows_agree(&self.conn, partitions)
    }

    pub(crate) fn progress(&self) -> Result<Progress> {
        Progress::read(&self.conn)
    }

    pub(crate) fn queued(&self) -> Result<Vec<String>> {
        queued(&self.conn)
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
        self.checkpoint_above(
            version,
            crate::settings::get().storage.wal_maintenance_bytes,
        )
    }

    fn checkpoint_above(&self, version: u64, limit: u64) -> Result<bool> {
        #[cfg(feature = "index-diagnostics")]
        let mut diagnostic = crate::diagnostics::Activity::start("checkpoint");
        #[cfg(feature = "index-diagnostics")]
        let (mut wal_bytes, mut wal_frames, mut checkpointed_frames) = (None, None, None);
        let maintenance = (|| -> Result<bool> {
            let wal = match std::fs::metadata(self.dir.join("graph.db-wal")) {
                Ok(meta) => meta.len(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e.into()),
            };
            #[cfg(feature = "index-diagnostics")]
            {
                wal_bytes = Some(wal);
            }
            if wal <= limit {
                return Ok(false);
            }
            Ok(index_measure!(
                "checkpoint_restart",
                self.conn
                    .query_row("PRAGMA wal_checkpoint(RESTART)", [], |row| {
                        #[cfg(feature = "index-diagnostics")]
                        if diagnostic.is_some() {
                            wal_frames = row.get::<_, i64>(1).ok().filter(|&frames| frames >= 0);
                            checkpointed_frames =
                                row.get::<_, i64>(2).ok().filter(|&frames| frames >= 0);
                        }
                        row.get::<_, i64>(0)
                    })
            )? != 0)
        })();
        let result = match maintenance {
            Err(error) if error.is_busy() => Ok(true),
            Err(error) => Err(StoreError::Maintenance {
                version,
                error: Box::new(error),
            }),
            Ok(busy) => Ok(busy),
        };
        #[cfg(feature = "index-diagnostics")]
        if let Some(trace) = &mut diagnostic {
            trace.finish(serde_json::json!({
                "outcome": match &result {
                    Err(_) => "error",
                    Ok(true) => "deferred",
                    Ok(false) if wal_bytes.is_some_and(|bytes| bytes <= limit) => "below_threshold",
                    Ok(false) => "ok",
                },
                "graph_version": version,
                "wal_bytes": wal_bytes,
                "wal_frames": wal_frames,
                "checkpointed_frames": checkpointed_frames,
            }));
        }
        result
    }

    /// Starts a write transaction (`BEGIN IMMEDIATE`). Dropping it uncommitted rolls it back.
    pub fn begin(&mut self) -> Result<WriteTxn<'_>> {
        self.confirm_cleanup()?;
        index_measure!("sql_begin", self.conn.execute_batch("BEGIN IMMEDIATE"))?;
        #[cfg(feature = "index-diagnostics")]
        let diagnostic = crate::diagnostics::enabled().then(|| TransactionDiagnostic {
            id: crate::diagnostics::next_id(),
            row_changes: self.conn.total_changes(),
            pages: graph_pages(&self.conn),
        });
        Ok(WriteTxn {
            failed: false,
            writer: self,
            touched: BTreeSet::new(),
            done: false,
            #[cfg(feature = "index-diagnostics")]
            diagnostic,
        })
    }

    /// Replaces the writer's pending paths without changing the version.
    pub fn set_queue(&mut self, paths: &[String]) -> Result<()> {
        self.register(paths, true)
    }

    pub(crate) fn register(&mut self, paths: &[String], replace: bool) -> Result<()> {
        if paths.is_empty() && !replace {
            return Ok(());
        }
        let tx = self.begin()?;
        index_measure!("sql_write_queue", {
            if replace {
                tx.conn().execute("DELETE FROM queue", [])?;
            }
            let mut insert = tx
                .conn()
                .prepare_cached("INSERT OR IGNORE INTO queue (path) VALUES (?1)")?;
            for path in paths {
                insert.execute([path])?;
            }
        });
        tx.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Reader, StoreError, Writer, new_epoch, read_version};
    use rusqlite::{Connection, ffi};
    use std::ffi::{c_char, c_int, c_void};
    use std::path::PathBuf;
    use std::time::Duration;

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
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[cfg(feature = "index-diagnostics")]
    #[test]
    fn index_diagnostics_reports_rollback() {
        use std::process::Command;

        if std::env::var_os("PROVEMAP_TEST_DIAGNOSTICS_CHILD").is_some() {
            let fixture = TestStore::new();
            let mut writer = Writer::open(&fixture.0).unwrap().unwrap();
            crate::diagnostics::enable_from_env();
            let mut transaction = writer.begin().unwrap();
            transaction
                .set_meta("diag_fixture", "private fixture text")
                .unwrap();
            drop(transaction);
            assert!(writer.meta("diag_fixture").unwrap().is_none());
            assert_eq!(writer.graph_version().unwrap(), 0);
            crate::diagnostics::shutdown();
            return;
        }

        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::tests::index_diagnostics_reports_rollback",
            ])
            .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
            .env("PROVEMAP_TEST_DIAGNOSTICS_CHILD", "1")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        let stderr = std::str::from_utf8(&child.stderr).unwrap();
        let records: Vec<serde_json::Value> = stderr
            .lines()
            .filter_map(|line| {
                line.strip_prefix("provemap-index-diagnostic ")
                    .map(|body| serde_json::from_str(body).unwrap())
            })
            .collect();
        assert_eq!(records.len(), 2, "{stderr}");
        assert_eq!(records[0]["event"], "transaction_aborted");
        assert_eq!(records[0]["data"]["autocommit"], true);
        assert_eq!(records[0]["data"]["sqlite_row_changes"], 1);
        assert_eq!(records[1]["event"], "trace_end");
        assert_eq!(records[1]["data"]["dropped_records"], 0);
        assert!(!stderr.contains("diag_fixture"));
        assert!(!stderr.contains("private fixture text"));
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
    fn initial_selection_spends_the_fresh_database_on_a_busy_attempt() {
        use crate::{confine::Root, index::Indexer, markdown::mixed};

        let dir = TestStore::new();
        let data = dir.0.join("data");
        let root = dir.0.join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("guide.md"), "[Guide](guide.md)\n").unwrap();
        let writer = Writer::open(&data).unwrap().unwrap();
        assert!(writer.created_empty);
        writer.conn.busy_timeout(Duration::ZERO).unwrap();
        let blocker = Connection::open(super::db_path(&data)).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();

        let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, mixed());
        assert!(ix.rehash().unwrap_err().is_busy());
        assert_eq!(ix.writer().graph_version().unwrap(), 0);
        assert!(ix.writer().queued().unwrap().is_empty());
        assert!(!ix.writer().created_empty);

        blocker.execute_batch("ROLLBACK").unwrap();
        let report = ix.rehash().unwrap();
        assert_eq!(report.version, Some(1));
        assert_eq!(report.resolved, 1);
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
    /// A stored `resolved` edge whose symbol target is owned by a member below tier 2 contradicts the partition set (tier-1 adapter
    /// contract §1 rule 3); a `resolved` edge to a file or a line of such a member, or to a file no member owns, does not.
    #[test]
    fn partition_rows_agree_flags_symbol_targets_only() {
        let partitions = std::collections::BTreeMap::from([
            ("markdown".to_string(), 2u8),
            ("python".to_string(), 1u8),
        ]);
        let hit = |target_path: &str, kind: &str| {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(super::SCHEMA).unwrap();
            for (p, l) in [
                ("guide.md", "markdown"),
                ("app/shapes.py", "python"),
                ("notes.txt", "unknown"),
            ] {
                conn.execute(
                    "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges)
                     VALUES (?1, ?2, 'utf-8', 0, 0, '', 'ok', '[]')",
                    [p, l],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO edges (site_path, site_start, site_end, site_kind, kind, status, reason, decider, count)
                 VALUES ('guide.md', 0, 1, 'code', 'doc_symbol', 'resolved', NULL, 'md.mention', NULL)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO edge_targets (site_path, site_start, site_end, site_kind, path, kind, qualified_name, ordinal)
                 VALUES ('guide.md', 0, 1, 'code', ?1, ?2, 'x', 0)",
                [target_path, kind],
            )
            .unwrap();
            super::partition_rows_agree(&conn, &partitions)
        };
        for (path, kind) in [
            ("app/shapes.py", "@file"),
            ("app/shapes.py", "@line"),
            ("app/shapes.py", "@anchor"),
            ("notes.txt", "class"),
            ("guide.md", "@anchor"),
        ] {
            assert!(hit(path, kind).is_ok(), "{path} {kind}");
        }
        let err = hit("app/shapes.py", "class").unwrap_err();
        assert!(
            matches!(err, super::StoreError::Corrupt(_)) && err.to_string().contains("python"),
            "{err}"
        );
    }

    /// I7 (a guard added with the check it guards, design revision 3): the statement that compares the rows with the
    /// partition set, as production builds it, reaches the fact tables through their primary keys. The plan is the
    /// obligation, not a time: a changed plan that scans a fact table fails here.
    #[test]
    fn row_validation_uses_primary_key_seeks() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(super::SCHEMA).unwrap();
        let sql = super::partition_rows_sql(2, 1);
        let params = ["rust", "typescript", "rust"];
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let plan: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(params), |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let text = plan.join("\n");
        println!("{text}");
        assert!(
            plan.iter().any(|d| d.starts_with("SCAN f")),
            "files is the driver: {text}"
        );
        // the symbol-target rule (tier-1 adapter contract §1 rule 3) reads edge_targets through its target index, driven by files
        assert!(
            plan.iter().any(|d| d.contains("edge_targets_target")),
            "edge_targets is not searched by edge_targets_target: {text}"
        );
        assert!(
            !plan.iter().any(|d| d.starts_with("SCAN edge_targets")),
            "edge_targets is scanned: {text}"
        );
        for table in ["symbols", "sites", "anchors", "edges"] {
            assert!(
                !plan.iter().any(|d| d.starts_with(&format!("SCAN {table}"))),
                "{table} is scanned: {text}"
            );
            assert!(
                plan.iter()
                    .any(|d| d.starts_with(&format!("SEARCH {table} USING PRIMARY KEY"))),
                "{table} is not searched by its primary key: {text}"
            );
        }
    }
}

fn document_kind(kind: &str) -> bool {
    matches!(kind, "@file" | "@anchor" | "@line")
}

fn valid_document_target(c: &Connection, t: &crate::model::SymbolKey) -> Result<bool> {
    let sql = match t.kind.as_str() {
        "@file" if t.qualified_name == t.path && t.ordinal == 0 => {
            "SELECT EXISTS(SELECT 1 FROM files WHERE path=?1 AND parse_status='ok' AND ?2=0)"
        }
        "@line" if t.qualified_name == t.path && t.ordinal > 0 => {
            "SELECT EXISTS(SELECT 1 FROM files WHERE path=?1 AND parse_status='ok' AND line_count>=?2)"
        }
        "@anchor" if t.ordinal == 0 && !t.qualified_name.is_empty() => {
            return Ok(c
                .prepare_cached(
                    "SELECT count(*)=1 FROM anchors JOIN files USING(path)
                 WHERE path=?1 AND anchor=?2 AND parse_status='ok'",
                )?
                .query_row(params![t.path, t.qualified_name], |r| r.get(0))?);
        }
        _ => return Ok(false),
    };
    Ok(c.prepare_cached(sql)?
        .query_row(params![t.path, t.ordinal], |r| r.get(0))?)
}

fn clear_edge(c: &Connection, s: &crate::model::SiteKey, silent: bool) -> Result<()> {
    let site = params![s.path, s.span.start, s.span.end, s.kind];
    if silent || s.kind == "code" {
        let updated = c
            .prepare_cached(
                "UPDATE sites SET silent=?5 WHERE path=?1 AND start=?2 AND end=?3 AND kind=?4",
            )?
            .execute(params![s.path, s.span.start, s.span.end, s.kind, silent])?;
        if updated != 1 {
            return Err(invalid("inactive site not found"));
        }
    }
    let key = "site_path=?1 AND site_start=?2 AND site_end=?3 AND site_kind=?4";
    for table in ["edge_targets", "edges"] {
        c.prepare_cached(&format!("DELETE FROM {table} WHERE {key}"))?
            .execute(site)?;
    }
    Ok(())
}

/// One write transaction: replace facts, set edges, then `commit` bumps `graph_version`.
pub struct WriteTxn<'a> {
    writer: &'a mut Writer,
    touched: BTreeSet<String>,
    /// A step failed: its partial writes stay in the transaction, so `commit` refuses it.
    failed: bool,
    done: bool,
    #[cfg(feature = "index-diagnostics")]
    diagnostic: Option<TransactionDiagnostic>,
}

#[cfg(feature = "index-diagnostics")]
struct TransactionDiagnostic {
    id: u64,
    row_changes: u64,
    pages: Option<i64>,
}

#[cfg(feature = "index-diagnostics")]
fn graph_pages(conn: &Connection) -> Option<i64> {
    index_measure!(
        "diagnostic_page_sample",
        conn.query_row("PRAGMA main.page_count", [], |row| row.get(0))
            .ok()
    )
}

impl WriteTxn<'_> {
    /// The transaction's connection, for reads; writes go through the methods below.
    pub fn conn(&self) -> &Connection {
        &self.writer.conn
    }

    /// A version-zero database may already contain facts. Check in the transaction that will replace them.
    pub(crate) fn graph_is_empty(&self) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT NOT (EXISTS (SELECT 1 FROM files)
                OR EXISTS (SELECT 1 FROM symbols)
                OR EXISTS (SELECT 1 FROM sites)
                OR EXISTS (SELECT 1 FROM edges)
                OR EXISTS (SELECT 1 FROM edge_targets)
                OR EXISTS (SELECT 1 FROM anchors)
                OR EXISTS (SELECT 1 FROM names))",
            [],
            |r| r.get(0),
        )?)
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
    pub fn replace_file(&mut self, facts: &FileFacts) -> Result<()> {
        let result = self.replace_file_inner(facts);
        self.track(result)
    }

    /// Sets (or replaces) the edge of an existing site; every target must be an existing symbol.
    pub fn set_edge(&mut self, edge: &Edge) -> Result<()> {
        let result = self.set_edge_inner(edge);
        self.track(result)
    }

    /// Records the git `HEAD` the version was built from.
    pub fn set_head(&mut self, head: Option<&str>) -> Result<()> {
        let result = index_measure!("sql_write_metadata", self.set_head_inner(head));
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

    pub(crate) fn clear_work(&mut self, paths: &BTreeSet<String>) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        let _measurement = crate::diagnostics::phase("sql_write_queue");
        let mut stmt = self
            .conn()
            .prepare_cached("DELETE FROM queue WHERE path = ?1")?;
        for path in paths {
            stmt.execute([path])?;
        }
        Ok(())
    }

    /// Gives rows the size and write time their unchanged files have now, so that neither the next sweep nor an answer
    /// reads them again. A dump holds neither.
    pub(crate) fn restat(&mut self, rows: &[(String, u64, i64)]) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        let _measurement = crate::diagnostics::phase("sql_write_metadata");
        let mut stmt = self
            .conn()
            .prepare_cached("UPDATE files SET size = ?2, mtime_ns = ?3 WHERE path = ?1")?;
        for (path, size, mtime_ns) in rows {
            stmt.execute(params![path, *size as i64, mtime_ns])?;
        }
        Ok(())
    }

    /// Sets a `meta` value the indexer keeps with the version (such as `walk_inputs`).
    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        let _measurement = crate::diagnostics::phase("sql_write_metadata");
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
        let pairs = |spans: &[Span]| {
            let pairs: Vec<[u32; 2]> = spans.iter().map(|s| [s.start, s.end]).collect();
            serde_json::to_string(&pairs).expect("plain data")
        };
        c.prepare_cached(
            "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges, line_count, folded_path, line_ends,
             role, test_spans) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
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
                pairs(&f.error_ranges), f.line_count, crate::confine::fold_case(&f.path), f.line_ends,
                f.role, pairs(&f.test_spans)
            ],
        )?;
        // symbols and sites carry the language of the file that holds them (architecture §5): never another value
        if !f.owned
            && !(facts.symbols.is_empty() && facts.sites.is_empty() && facts.anchors.is_empty())
        {
            return Err(invalid(format!(
                "{}: facts of a file that is not owned by a language",
                f.path
            )));
        }
        let language = f.language.as_str();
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
                 item_end, signature, visibility, attributes, parent_kind, parent_qualified_name, parent_ordinal, language)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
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
                    language,
                ],
            )?;
            names.insert(&s.name);
            names.insert(&s.qualified_name);
        }
        for s in &facts.sites {
            check_span(s.span)?;
            c.prepare_cached(
                "INSERT INTO sites (path, start, end, kind, name, qualifier, language) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(
                params![
                    f.path,
                    s.span.start,
                    s.span.end,
                    s.kind,
                    s.name,
                    s.qualifier,
                    language
                ],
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

    pub(crate) fn silence(&mut self, s: &crate::model::SiteKey) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        self.measure_prior_result(s, None);
        let result = index_measure!("sql_write_edges", clear_edge(self.conn(), s, true));
        self.track(result)
    }

    fn set_edge_inner(&mut self, edge: &Edge) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        let validation = crate::diagnostics::phase("edge_validation");
        edge.check().map_err(invalid)?;
        let s = &edge.site;
        let c = self.conn();
        let site = params![s.path, s.span.start, s.span.end, s.kind];
        let language: Option<String> = c
            .prepare_cached(
                "SELECT language FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4",
            )?
            .query_row(site, |r| r.get(0))
            .optional()?;
        let Some(language) = language else {
            return Err(invalid(format!("edge for a missing site {s:?}")));
        };
        let document = matches!(
            edge.kind,
            crate::model::EdgeKind::DocFile | crate::model::EdgeKind::DocLink
        );
        for t in &edge.targets {
            if document {
                if language != "markdown" || !valid_document_target(c, t)? {
                    return Err(invalid(format!("invalid document target {t:?}")));
                }
                continue;
            }
            if document_kind(&t.kind) {
                return Err(invalid("reserved target on a symbol edge"));
            }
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
        #[cfg(feature = "index-diagnostics")]
        {
            drop(validation);
            self.measure_prior_result(s, Some(edge));
        }
        #[cfg(feature = "index-diagnostics")]
        let _measurement = crate::diagnostics::phase("sql_write_edges");
        clear_edge(c, s, false)?;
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

    #[cfg(feature = "index-diagnostics")]
    fn measure_prior_result(&self, site: &crate::model::SiteKey, edge: Option<&Edge>) {
        use crate::diagnostics;
        if self.diagnostic.is_none() || diagnostics::activity_id().is_none() {
            return;
        }
        let result = if self.touched.contains(&site.path) {
            "prior_result_replaced_site"
        } else {
            match index_measure!(
                "diagnostic_edge_compare",
                self.prior_result_matches(site, edge)
            ) {
                Ok(Some(true)) => "unchanged_results",
                Ok(Some(false)) => "changed_results",
                Ok(None) => "no_prior_result",
                Err(_) => "prior_result_sample_errors",
            }
        };
        diagnostics::count(result, 1);
    }

    #[cfg(feature = "index-diagnostics")]
    fn prior_result_matches(
        &self,
        site: &crate::model::SiteKey,
        edge: Option<&Edge>,
    ) -> Result<Option<bool>> {
        let params = params![site.path, site.span.start, site.span.end, site.kind];
        let conn = self.conn();
        if conn
            .prepare_cached(
                "SELECT silent FROM sites WHERE path=?1 AND start=?2 AND end=?3 AND kind=?4",
            )?
            .query_row(params, |row| row.get::<_, bool>(0))
            .optional()?
            == Some(true)
        {
            return Ok(Some(edge.is_none()));
        }
        let mut lookup = conn.prepare_cached(
            "SELECT kind,status,reason,decider,count FROM edges
             WHERE site_path=?1 AND site_start=?2 AND site_end=?3 AND site_kind=?4",
        )?;
        let header_matches = lookup
            .query_row(params, |row| {
                let Some(edge) = edge else {
                    return Ok(false);
                };
                Ok(row.get::<_, String>(0)? == edge.kind.as_str()
                    && row.get::<_, String>(1)? == edge.status.as_str()
                    && row.get::<_, Option<String>>(2)?.as_deref()
                        == edge.reason.map(|r| r.as_str())
                    && row.get::<_, String>(3)? == edge.decider
                    && row.get::<_, Option<u32>>(4)? == edge.count)
            })
            .optional()?;
        let Some(true) = header_matches else {
            return Ok(header_matches);
        };
        let edge = edge.expect("matched an edge header");
        let mut lookup = conn.prepare_cached(
            "SELECT path,kind,qualified_name,ordinal FROM edge_targets
             WHERE site_path=?1 AND site_start=?2 AND site_end=?3 AND site_kind=?4",
        )?;
        let targets = lookup
            .query_map(params, |r| {
                Ok(crate::model::SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        Ok(Some(
            targets.len() == edge.targets.len() && edge.targets.iter().all(|t| targets.contains(t)),
        ))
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
        let version = self.commit_graph()?;
        self.writer.checkpoint(version)?;
        Ok(version)
    }

    pub(crate) fn publish(mut self) -> Result<u64> {
        self.commit_graph()
    }

    fn commit_graph(&mut self) -> Result<u64> {
        if self.failed {
            return Err(invalid(
                "a step of this transaction failed; it was rolled back",
            ));
        }
        let c = &self.writer.conn;
        #[cfg(feature = "index-diagnostics")]
        let validation = crate::diagnostics::phase("commit_validation");
        for path in &self.touched {
            let unresolved: i64 = c.query_row(
                "SELECT count(*) FROM sites s WHERE s.path = ?1 AND s.silent=0 AND NOT EXISTS (SELECT 1 FROM edges e WHERE
                 e.site_path = s.path AND e.site_start = s.start AND e.site_end = s.end AND e.site_kind = s.kind)",
                [path],
                |r| r.get(0),
            )?;
            let dangling: i64 = c.query_row(
                "SELECT count(*) FROM edge_targets t WHERE t.path = ?1 AND t.kind NOT IN ('@file','@anchor','@line') AND NOT EXISTS (SELECT 1 FROM symbols s WHERE
                 s.path = t.path AND s.kind = t.kind AND s.qualified_name = t.qualified_name AND s.ordinal = t.ordinal)",
                [path],
                |r| r.get(0),
            )?;
            let mut docs = c.prepare_cached(
                "SELECT DISTINCT kind,qualified_name,ordinal FROM edge_targets
                 WHERE path=?1 AND kind IN ('@file','@anchor','@line')",
            )?;
            for row in docs.query_map([path], |r| {
                Ok(crate::model::SymbolKey {
                    path: path.clone(),
                    kind: r.get(0)?,
                    qualified_name: r.get(1)?,
                    ordinal: r.get(2)?,
                })
            })? {
                if !valid_document_target(c, &row?)? {
                    return Err(invalid(format!("{path}: dangling document target")));
                }
            }
            if unresolved > 0 || dangling > 0 {
                return Err(invalid(format!(
                    "{path}: {unresolved} sites without an edge, {dangling} edges to removed symbols"
                )));
            }
        }
        #[cfg(feature = "index-diagnostics")]
        drop(validation);
        let (_epoch, previous) = read_version(c)?;
        let version = previous + 1;
        index_measure!("sql_write_metadata", {
            c.execute(
                "UPDATE meta SET value = ?1 WHERE key = 'graph_version'",
                [version as i64],
            )?;
            c.execute(
                "UPDATE meta SET value = ?1 WHERE key = 'commit_time_ms'",
                [now_ms()],
            )?;
        });
        #[cfg(feature = "index-diagnostics")]
        self.finish_inner(Some((&_epoch, version)))?;
        #[cfg(not(feature = "index-diagnostics"))]
        self.finish_inner()?;
        Ok(version)
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        {
            self.finish_inner(None)
        }
        #[cfg(not(feature = "index-diagnostics"))]
        self.finish_inner()
    }

    fn finish_inner(
        &mut self,
        #[cfg(feature = "index-diagnostics")] version: Option<(&str, u64)>,
    ) -> Result<()> {
        #[cfg(feature = "index-diagnostics")]
        let pages_after = self
            .diagnostic
            .as_ref()
            .and_then(|_| graph_pages(self.conn()));
        #[cfg(feature = "index-diagnostics")]
        let before = crate::diagnostics::Stamp::now();
        let committed = self.conn().execute_batch("COMMIT");
        #[cfg(feature = "index-diagnostics")]
        let after = crate::diagnostics::Stamp::now();
        #[cfg(feature = "index-diagnostics")]
        let commit_ns = before
            .zip(after)
            .map(|(before, after)| after.since_ns(before));
        #[cfg(feature = "index-diagnostics")]
        if let Some(ns) = commit_ns {
            crate::diagnostics::add_time("sql_commit", ns);
        }
        committed?;
        self.done = true;
        #[cfg(feature = "index-diagnostics")]
        if let (Some(trace), Some(after), Some(commit_ns)) = (&self.diagnostic, after, commit_ns) {
            use crate::diagnostics;
            diagnostics::emit(
                "commit",
                after,
                serde_json::json!({
                    "attempt_id": diagnostics::activity_id(),
                    "transaction_id": trace.id,
                    "db_epoch": version.and_then(|(epoch, _)| diagnostics::graph_epoch(epoch)),
                    "graph_version": version.map(|(_, version)| version),
                    "sql_commit_ns": commit_ns,
                    "sqlite_row_changes": self.conn().total_changes().saturating_sub(trace.row_changes),
                    "db_pages_before": trace.pages,
                    "db_pages_after": pages_after,
                }),
            );
        }
        Ok(())
    }
}

impl Drop for WriteTxn<'_> {
    fn drop(&mut self) {
        if !self.done {
            #[cfg(feature = "index-diagnostics")]
            let rows = self.diagnostic.as_ref().map(|trace| {
                self.writer
                    .conn
                    .total_changes()
                    .saturating_sub(trace.row_changes)
            });
            if !self.writer.conn.is_autocommit()
                && let Err(e) =
                    index_measure!("sql_rollback", self.writer.conn.execute_batch("ROLLBACK"))
            {
                self.writer.rollback_error = Some(e);
            }
            #[cfg(feature = "index-diagnostics")]
            if let (Some(trace), Some(now)) = (&self.diagnostic, crate::diagnostics::Stamp::now()) {
                crate::diagnostics::emit(
                    "transaction_aborted",
                    now,
                    serde_json::json!({
                        "attempt_id": crate::diagnostics::activity_id(),
                        "transaction_id": trace.id,
                        "sqlite_row_changes": rows,
                        "autocommit": self.writer.conn.is_autocommit(),
                    }),
                );
            }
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
    /// The pin of a placed reader; declared last so it is released after the connection.
    _pin: Option<Admitted>,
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

fn connect(dir: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path(dir),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(
        crate::settings::get().storage.busy_timeout_ms,
    ))?;
    conn.pragma_update(None, "query_only", true)?;
    // a database whose writer has not created its schema yet has nothing to compare, and a damaged one fails at its
    // first read as before
    match conn.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = 'meta'",
        [],
        |r| r.get::<_, i64>(0),
    ) {
        Ok(0) => {}
        Ok(_) => check_identity(&conn)?,
        Err(e) => {
            let e = StoreError::from(e);
            if !is_corrupt(&e) {
                return Err(e);
            }
        }
    }
    Ok(conn)
}

/// `BEGIN` → read `db_epoch` and `graph_version` → `query` → `COMMIT`: one answer never mixes versions.
fn read_on<T>(
    conn: &Connection,
    query: impl FnOnce(&Connection) -> Result<T>,
) -> Result<Answer<T>> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Deferred)?;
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
    /// Low-level: opens the database in `dir` as given, without the placement checks of [`Reader::open_placed`].
    pub fn open(dir: &Path) -> Result<Reader> {
        Ok(Reader {
            dir: dir.to_path_buf(),
            conn: Some(connect(dir)?),
            _pin: None,
        })
    }

    /// The product's constructor: the writer's checks without any creation. It creates no directory, record, lock or
    /// database, and refuses with `not_created` where there is no graph yet. SQLite may add its own `graph.db-shm` and
    /// `graph.db-wal` while it reads.
    pub fn open_placed(root: &Root, placement: &Placement, engine_id: &str) -> Result<Reader> {
        Self::open_placed_with(root, placement, engine_id, &Hooks::none())
    }

    #[doc(hidden)]
    pub fn open_placed_with(
        root: &Root,
        placement: &Placement,
        engine_id: &str,
        hooks: &Hooks<'_>,
    ) -> Result<Reader> {
        let admitted = admit_with(root, placement, engine_id, false, hooks)?;
        if !db_path(admitted.dir()).exists() {
            return Err(PlacementError::Refused {
                reason: Reason::NotCreated,
                message: format!(
                    "no graph database yet in {:?}",
                    admitted.dir().display().to_string()
                ),
            }
            .into());
        }
        let dir = admitted.dir().to_path_buf();
        Ok(Reader {
            conn: Some(connect(&dir)?),
            dir,
            _pin: Some(admitted),
        })
    }

    /// One read in one read transaction (see [`read_on`]).
    pub fn read<T>(&mut self, query: impl FnOnce(&Connection) -> Result<T>) -> Result<Answer<T>> {
        if self.dir.join(RESET_MARK).exists() {
            self.conn = None;
            return Err(StoreError::Corrupt(
                "the writer is replacing a damaged database".into(),
            ));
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

    /// Like `read`, but first polls for up to `wait` (at most [`MAX_WAIT`]) until `min` is reached. A
    /// `min_version` from another `db_epoch` is never reached.
    pub fn read_min<T>(
        &mut self,
        min: &MinVersion,
        wait: Duration,
        query: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<Answer<T>> {
        let deadline = Instant::now() + wait.min(Duration::from_millis(crate::fresh::MAX_WAIT_MS));
        loop {
            let now = self.read(|_| Ok(()))?;
            if now.db_epoch != min.db_epoch
                || now.graph_version >= min.graph_version
                || Instant::now() >= deadline
            {
                break;
            }
            std::thread::sleep(crate::settings::poll());
        }
        let mut answer = self.read(query)?;
        answer.reached =
            Some(answer.db_epoch == min.db_epoch && answer.graph_version >= min.graph_version);
        Ok(answer)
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
        "SELECT path, hash, encoding, parse_status, error_ranges, language, line_count, line_ends, role, test_spans
         FROM files ORDER BY path",
        &mut |r, o| {
            write!(
                o,
                "file\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                s(r, 0)?,
                s(r, 1)?,
                s(r, 2)?,
                s(r, 3)?,
                r.get::<_, String>(4)?,
                r.get::<_, u32>(6)?,
                blake3::hash(&r.get::<_, Vec<u8>>(7)?),
                s(r, 8)?,
                r.get::<_, String>(9)?,
                s(r, 5)?
            )
            .ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT path, kind, qualified_name, ordinal, name, name_start, name_end, item_start, item_end, signature,
         visibility, attributes, parent_kind, parent_qualified_name, parent_ordinal, language
         FROM symbols ORDER BY path, kind, qualified_name, ordinal",
        &mut |r, o| {
            let parent = match r.get::<_, Option<i64>>(14)? {
                Some(ordinal) => format!("[{},{},{ordinal}]", s(r, 12)?, s(r, 13)?),
                None => "null".into(),
            };
            write!(
                o,
                "symbol\t{}\t{}\t{}\t{}\t{}\t{}..{}\t{}..{}\t{}\t{}\t{}\t{parent}\t{}",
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
                s(r, 15)?,
            )
            .ok();
            Ok(())
        },
    )?;
    rows(
        "SELECT path, start, end, kind, name, qualifier, language, silent FROM sites ORDER BY path, start, end, kind",
        &mut |r, o| {
            write!(
                o,
                "site\t{}\t{}..{}\t{}\t{}\t{}\t{}",
                s(r, 0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                s(r, 3)?,
                s(r, 4)?,
                s(r, 5)?,
                s(r, 6)?
            )
            .ok();
            if r.get::<_, bool>(7)? {
                o.push_str("\tsilent");
            }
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
