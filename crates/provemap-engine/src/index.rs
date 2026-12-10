//! Full and incremental indexing (docs/architecture.md §3): read each changed file once, extract, replace its facts,
//! re-resolve the invalidated sites and commit one version.

use crate::confine::{FileRead, ReadError, Refusal, Root, check_rel, fold_case};
use crate::discover::{Admission, Hidden, Rules, ambient_source, discover_with_rules, maybe_dir};
use crate::model::{
    Edge, EdgeKind, FileFacts, FileRecord, Reason, Site, SiteKey, Span, Status, Symbol, SymbolKey,
};
use crate::store::{
    self, FailedInputs, InputFailure, Progress, RehashOwed, StoreError, StoredFile, Writer, queue,
};
use crate::watch::budget::Payload;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The reason `walk_inputs` gives a nested repository or worktree the walk did not enter.
const REPOSITORY: &str = "repository";
const HEAD_PATH: &str = ".git/HEAD";
/// The native debt roles only a verified read of the object covers: content and file target.
const DUTIES: u8 =
    crate::store::native::Role::Content as u8 | crate::store::native::Role::FileTarget as u8;

pub(crate) mod absence;
#[cfg(all(test, windows))]
mod identity_guard;

#[cfg(test)]
std::thread_local! {
    pub(crate) static AFTER_WATCH_CUT: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const {
        std::cell::Cell::new(None)
    };
}

#[derive(Default)]
pub(crate) struct AttemptOptions<'a> {
    pub sweep: bool,
    pub retry_head: bool,
    pub force_hash: bool,
    pub recovery: bool,
    pub watch_paths: bool,
    /// A designated stat reconciliation (§5 stat health): a full stat sweep with fresh package readings whose success
    /// without a ScanIoError clears `watch_stat_pending` in its COMMIT.
    pub stat_reconcile: bool,
    /// An attested native session (§2.4): a full walk that hashed every admitted file without failure, with every
    /// files row witnessed in its COMMIT, marks the identity map complete.
    pub native_session: bool,
    /// A1 §6.1: the live registration context L_A the watch loop took from the live registration, never from persisted
    /// rows; `None` outside a native session.
    pub live: Option<crate::store::native::Registration>,
    /// The watch loop's stop flag, checked by A1 observations after each enumeration buffer.
    pub stop: Option<&'a std::sync::atomic::AtomicBool>,
    pub watch_cut: Option<&'a mut dyn FnMut() -> bool>,
}

#[derive(Debug)]
pub enum ExtractionError {
    Timeout,
    Failed,
    Grammar(tree_sitter::LanguageError),
}

pub type Extraction = Result<(Vec<Symbol>, Vec<Site>), ExtractionError>;

pub(crate) fn parse(
    language: tree_sitter::Language,
    text: &str,
    limit: std::time::Duration,
) -> Result<tree_sitter::Tree, ExtractionError> {
    use std::{ops::ControlFlow, time::Instant};
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&language)
        .map_err(ExtractionError::Grammar)?;
    let deadline = Instant::now() + limit;
    let mut timed_out = false;
    let mut progress = |_: &tree_sitter::ParseState| {
        if Instant::now() >= deadline {
            timed_out = true;
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let tree = parser.parse_with_options(
        &mut |offset, _| &text.as_bytes()[offset.min(text.len())..],
        None,
        Some(tree_sitter::ParseOptions::new().progress_callback(&mut progress)),
    );
    tree.ok_or(if timed_out {
        ExtractionError::Timeout
    } else {
        ExtractionError::Failed
    })
}

pub(crate) const PARSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use super::{ExtractionError, PARSE_LIMIT, parse};
    use std::time::Duration;

    #[test]
    fn parser_deadline_cancels_through_the_tree_sitter_callback() {
        let examples: [(tree_sitter::Language, &str); 3] = [
            (tree_sitter_rust::LANGUAGE.into(), "fn f() {}\n"),
            (
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                "function f() {}\n",
            ),
            (
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                "const x = <div/>;\n",
            ),
        ];
        for (language, text) in examples {
            assert!(parse(language.clone(), "", PARSE_LIMIT).is_ok());
            assert!(matches!(
                parse(language, &text.repeat(16_384), Duration::ZERO),
                Err(ExtractionError::Timeout)
            ));
        }
    }

    #[test]
    #[ignore = "parse callback cost: run once in release as an O-5 diagnostic"]
    fn parse_callback_cost() {
        use std::time::Instant;
        let examples: [(&str, tree_sitter::Language, &str); 3] = [
            (
                "rust",
                tree_sitter_rust::LANGUAGE.into(),
                "fn f(x: u32) -> u32 { x + 1 }\n",
            ),
            (
                "typescript",
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                "function f(x: number) { return x + 1; }\n",
            ),
            (
                "tsx",
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                "const f = (x: number) => <div>{x + 1}</div>;\n",
            ),
        ];
        for (name, language, source) in examples {
            let input = source.repeat(2_048);
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..21 {
                for callback in [round % 2, 1 - round % 2] {
                    let started = Instant::now();
                    let tree = if callback == 1 {
                        parse(language.clone(), &input, PARSE_LIMIT).unwrap()
                    } else {
                        let mut parser = tree_sitter::Parser::new();
                        parser.set_language(&language).unwrap();
                        parser.parse(&input, None).unwrap()
                    };
                    let elapsed = started.elapsed().as_nanos();
                    assert_eq!(tree.root_node().end_byte(), input.len());
                    samples[callback].push(elapsed);
                }
            }
            for sample in &mut samples {
                sample.sort_unstable();
            }
            println!(
                "{name}: {} bytes, {} pairs, median ns {} without callback, {} with callback",
                input.len(),
                samples[0].len(),
                samples[0][10],
                samples[1][10]
            );
        }
    }
}

/// A language's extractor and resolver. [Extractor::extract] runs on worker threads (architecture §10).
pub trait Extractor: Sync {
    /// The language of a path, or `None` for a file indexed as a path only.
    fn language(&self, path: &str) -> Option<&'static str>;
    /// Definitions and reference sites: a pure function of the language, the root-relative path and the text
    /// (architecture §3 step 4).
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction;
    /// Discard resolution caches after the transaction whose facts populated them rolls back.
    fn reset_resolution_cache(&self) {}
    /// The edge of one site, from the graph as it is inside the write transaction.
    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge>;
    /// Rule 3: sites in modules that import a module whose export bindings changed, followed transitively through
    /// re-exports. The graph is as it is inside the write transaction, after the change; `files` were added or removed.
    fn importers(
        &self,
        _conn: &Connection,
        _changed: &[SymbolChange],
        _files: &[String],
    ) -> store::Result<Reach> {
        Ok(Reach::default())
    }
    /// Rule 4: whether a path is a resolution input of the language (every site of the language re-resolves when it
    /// changes).
    fn resolution_input(&self, _path: &str) -> bool {
        false
    }
    /// Whether resolution may probe a path the walk skipped, so the version records it (`meta` `walk_inputs`);
    /// every resolution input by default.
    fn walk_input(&self, path: &str) -> bool {
        self.resolution_input(path)
    }
    /// What resolution needs from an entry the walk did not enter or read (a `node_modules` directory, another ignored
    /// entry, a nested repository, a link or placeholder), as JSON recorded in `meta` `walk_inputs`. `root` is the
    /// root, or for an ancestor's `node_modules` (architecture §3) that directory opened as a root, with `rel` empty.
    /// `None` when the language needs nothing from it.
    fn packages(
        &self,
        _root: &Root,
        _rel: &str,
        _hidden: Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        Ok(None)
    }
    /// Whether this extractor uses the existing ancestor package scans.
    fn ancestor_packages(&self) -> bool {
        false
    }
    /// Rule 5: sites whose looked-up path refers to a file that was added, removed or renamed (`files`), or whose
    /// declaration of a file changed.
    fn path_dependents(
        &self,
        _conn: &Connection,
        _changed: &[SymbolChange],
        _files: &[String],
    ) -> store::Result<Reach> {
        Ok(Reach::default())
    }
}

/// Sites a rule adds: every site, or the sites whose name or a segment of whose qualifier is one of some names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    pub every: bool,
    pub names: BTreeSet<String>,
}

impl Reach {
    pub fn add(&mut self, other: Reach) {
        self.every |= other.every;
        self.names.extend(other.names);
    }
}

/// A symbol key that was added (no `before`), removed (no `after`) or changed, with what rule 2 compares.
pub struct SymbolChange<'a> {
    pub key: &'a SymbolKey,
    pub before: Option<&'a SymbolRow>,
    pub after: Option<&'a SymbolRow>,
}

/// A stored reference site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRow {
    pub key: SiteKey,
    pub name: String,
    pub qualifier: Option<String>,
}

/// The invalidation rules of architecture §3 that the indexer applies, each switchable for the invalidator mutation
/// test. Rules 3–5 ask the language's extractor ([Extractor::importers], [Extractor::resolution_input],
/// [Extractor::path_dependents]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalidation {
    /// Rule 1: all sites in changed, added or deleted files.
    pub changed_files: bool,
    /// Rule 2: sites whose name, or a segment of its qualifier, equals the name of a symbol key that was added or
    /// removed, or whose visibility, kind, attributes, signature or parent changed (a Rust use binding's signature is
    /// its target path, so a re-pointed re-export counts; an impl item moved to another impl block of its type changes
    /// only its parent).
    pub names: bool,
    /// Rule 3: sites in modules that import a module whose export bindings changed, transitively through re-exports.
    pub exports: bool,
    /// Rule 4: every site when a resolution input of the language changes.
    pub inputs: bool,
    /// Rule 5: sites whose looked-up path refers to a file that was added, removed or renamed.
    pub paths: bool,
    /// Rule 6: sites whose edge targets a symbol key defined in a changed file.
    pub targets: bool,
}

impl Default for Invalidation {
    fn default() -> Self {
        Invalidation {
            changed_files: true,
            names: true,
            exports: true,
            inputs: true,
            paths: true,
            targets: true,
        }
    }
}

/// An attempt's native outcome for its COMMIT: witnessed identities, covered debt roles, map completeness, paths
/// whose identity is forgotten, the identities observed absent (A1), and whether its loaded snapshot held native debt.
type NativeOutcome = (
    BTreeMap<String, crate::store::native::NativeId>,
    BTreeMap<String, u8>,
    bool,
    BTreeSet<String>,
    BTreeSet<String>,
    bool,
);

/// What one sweep or update did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The committed version, if anything changed.
    pub version: Option<u64>,
    /// Files replaced or removed.
    pub changed: Vec<String>,
    /// Paths refused or skipped, with the reason.
    pub skipped: Vec<(String, String)>,
    /// Sites re-resolved.
    pub resolved: usize,
    pub discovery_pending: bool,
    pub failed_inputs: FailedInputs,
    pub rehash_owed: Option<RehashOwed>,
    pub checkpoint_deferred: bool,
    /// `watch_stat_pending` as committed (or, with nothing committed, as read) by this attempt.
    pub stat_pending: bool,
    /// The current graph version, only after a successful commit that published no new version.
    pub committed: Option<u64>,
    /// The identities whose watch duty this attempt's COMMIT covered by an A1 verified absence.
    pub absent: Vec<String>,
}

/// A path's content as discovery and the confined read decide it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Look {
    /// Read once; `rel` in the read is the canonical path.
    Present(crate::confine::FileRead),
    /// Missing or a directory.
    Absent,
    /// Excluded by a built-in name, a nested repository or an ignore file.
    Ignored,
    /// Refused or skipped, with the reason; never indexed.
    Skipped(&'static str),
    /// Skipped as `binary`, with the size and modification time of the read; never indexed.
    Binary { size: u64, mtime_ns: i64 },
    /// The file could not be read under known admission rules.
    Unavailable,
    /// An admission rule could not be checked.
    DiscoveryUnavailable,
}

/// Text after decoding (architecture §3: UTF-8 with an optional BOM, UTF-16 with a BOM, nothing else).
pub enum Decoded {
    Text {
        text: String,
        encoding: &'static str,
    },
    Unsupported,
}

pub fn decode(bytes: &[u8]) -> Decoded {
    let utf16 = |rest: &[u8], le: bool, encoding| {
        let (units, tail) = rest.as_chunks::<2>();
        if !tail.is_empty() {
            return Decoded::Unsupported;
        }
        let units = units.iter().map(|&c| {
            if le {
                u16::from_le_bytes(c)
            } else {
                u16::from_be_bytes(c)
            }
        });
        match char::decode_utf16(units).collect::<Result<String, _>>() {
            Ok(text) => Decoded::Text { text, encoding },
            Err(_) => Decoded::Unsupported,
        }
    };
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return match std::str::from_utf8(rest) {
            Ok(t) => Decoded::Text {
                text: t.to_string(),
                encoding: "utf-8-bom",
            },
            Err(_) => Decoded::Unsupported,
        };
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16(rest, true, "utf-16le");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16(rest, false, "utf-16be");
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Decoded::Text {
            text: t.to_string(),
            encoding: "utf-8",
        },
        Err(_) => Decoded::Unsupported,
    }
}

/// A NUL byte in the first 8 KiB, unless the file starts with a UTF-16 byte order mark.
fn is_binary(bytes: &[u8]) -> bool {
    !(bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]))
        && bytes[..bytes.len().min(8192)].contains(&0)
}

pub fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Discovery's decision for one path, then one confined read.
pub fn look(root: &Root, rules: &mut Rules<'_>, rel: &str) -> Look {
    // decide on the name the directories store, as the walk does (ignore patterns are case-sensitive)
    let disk = root.disk_rel(rel);
    let rel = disk.as_deref().unwrap_or(rel);
    match rules.admit(rel) {
        Admission::Admitted => {}
        Admission::Ignored => return Look::Ignored,
        Admission::Skipped(r) => return Look::Skipped(r.as_str()),
        Admission::Unavailable => return Look::DiscoveryUnavailable,
    }
    match root.read(rel) {
        Ok(f) => {
            if f.rel != rel {
                match rules.admit(&f.rel) {
                    Admission::Admitted => {}
                    Admission::Ignored => return Look::Ignored,
                    Admission::Skipped(r) => return Look::Skipped(r.as_str()),
                    Admission::Unavailable => return Look::DiscoveryUnavailable,
                }
            }
            if is_binary(&f.bytes) {
                Look::Binary {
                    size: f.size,
                    mtime_ns: f.mtime_ns,
                }
            } else {
                Look::Present(f)
            }
        }
        Err(ReadError::Refused(Refusal::Missing | Refusal::NotAFile)) => Look::Absent,
        Err(ReadError::Refused(r)) => Look::Skipped(r.as_str()),
        Err(ReadError::Io(_)) => Look::Unavailable,
    }
}

/// The single writer's indexer for one root.
pub struct Indexer<E: Extractor> {
    root: Root,
    writer: Writer,
    extractor: E,
    pub invalidation: Invalidation,
    /// The last sweep's `node_modules` directories and what [Extractor::packages] read from them, kept until a change
    /// under one is reported ([Indexer::packages_changed]) or the set of directories changes.
    packages: Option<PackageScans>,
    /// The worker threads that parse and extract (architecture §10); `None` when they could not be started, and files
    /// are then extracted on the calling thread.
    workers: Option<rayon::ThreadPool>,
    /// A sweep or update extracts what it has read once that holds this many bytes, so it never holds more file bytes
    /// than this plus one file (O-6); 64 MiB.
    pub batch_bytes: usize,
    /// Files read but not indexed again, by path, with what that read found: a sweep reads them again only when the
    /// walk shows another size or modification time (H1), as it does for indexed files. Kept in memory only, so a new
    /// writer reads them once more.
    read_stats: HashMap<String, ReadStat>,
    discovery_observed: bool,
    watch_head_observed: bool,
    checkpoint_owed: Option<u64>,
    /// Directory entries the running attempt's A1 observations examined, against B_SCAN (A1 O3): one count for the whole
    /// attempt, across a named phase and the sweep it is promoted to (review 82-B2).
    scanned: usize,
    /// The running attempt's live registration context L_A (A1 E3), set from its options for that attempt only.
    #[allow(dead_code)] // Read from I2.
    live: Option<crate::store::native::Registration>,
}

/// What a read found of a file it did not index again: its content unchanged (`hash`: the index's) or binary (`None`).
#[derive(Clone)]
struct ReadStat {
    size: u64,
    mtime_ns: i64,
    hash: Option<String>,
}

/// Files read and not yet extracted, and their total bytes.
#[derive(Default)]
struct Reads {
    files: Vec<(FileRead, String)>,
    bytes: usize,
}

/// What [Extractor::packages] read, by `node_modules` directory.
type Packages = BTreeMap<String, serde_json::Value>;
type PackageScans = (Vec<(String, Hidden)>, Packages);

type Changes = BTreeMap<String, Option<FileFacts>>;

#[derive(Default)]
struct Attempt {
    changes: Changes,
    skipped: Vec<(String, String)>,
    reads: Reads,
    stats: HashMap<String, ReadStat>,
    paths: BTreeSet<String>,
    failed: FailedInputs,
    spellings: BTreeMap<String, Vec<String>>,
    /// The identity each path's latest read was taken from (§2.4), for the commit of its facts or an identity-only write.
    witnesses: BTreeMap<String, crate::store::native::NativeId>,
    /// The committed native debt by identity (§2.5): a content or target duty is read only through the verified handle.
    debt: BTreeMap<String, crate::store::native::Debt>,
    /// The roles a verified read covered, by identity.
    covered: BTreeMap<String, u8>,
    /// The identities whose duty an A1 verified absence covered (coverage kind *verified absence*).
    absent: BTreeSet<String>,
    /// What A1's E2 and E3 read with `debt`, in the same read transaction.
    inputs: AbsenceInputs,
    /// Eligible duties whose verified read returned exactly `Refused(Missing)` (A1 4.1), observed after the reads.
    missing: Vec<(String, String, absence::Trigger)>,
}

/// A1 E2/E3 inputs of an attempt's debt load: each row's registration, `native_map_valid` as stored, and the reserving
/// lookup's row count per eligible-shaped row (`None` is pressure).
#[derive(Default)]
struct AbsenceInputs {
    registrations: BTreeMap<String, crate::store::native::Registration>,
    map_valid: Option<String>,
    rows: BTreeMap<String, usize>,
}

impl Attempt {
    /// A1 Effect of Absent for an eligible `duty`: retire its committed spellings, cover its roles and record the
    /// coverage kind, all for this attempt's single COMMIT; any other observation changes nothing.
    fn apply_absent(&mut self, duty: &absence::Duty, observation: absence::Observation) {
        if observation != absence::Observation::Absent {
            return;
        }
        for spelling in &duty.spellings {
            self.changes.insert(spelling.clone(), None);
        }
        if let Some(debt) = self.debt.get(&duty.identity) {
            *self.covered.entry(duty.identity.clone()).or_default() |= debt.roles & DUTIES;
        }
        self.absent.insert(duty.identity.clone());
    }
}

impl Attempt {
    /// E1–E6 for the loaded duty at `identity` (logical path `path`) under the live context `live`. E5 holds by
    /// construction: invariant W is enforced on every writer path (stage-4 A1 plan r2, S6).
    fn eligibility(
        &self,
        identity: &str,
        path: &str,
        trigger: absence::Trigger,
        live: Option<crate::store::native::Registration>,
    ) -> Result<(), absence::Ineligible> {
        let (Some(debt), Some(registration)) = (
            self.debt.get(identity),
            self.inputs.registrations.get(identity),
        ) else {
            return Err(absence::Ineligible::Roles);
        };
        absence::eligible(&absence::Facts {
            path,
            debt,
            registration: *registration,
            live,
            map_valid: self.inputs.map_valid.as_deref(),
            rows: self.inputs.rows.get(identity).copied(),
            writer: true,
            trigger: Some(trigger),
        })
    }

    fn new(stored: &BTreeMap<String, StoredFile>) -> Self {
        let mut attempt = Self::default();
        if cfg!(windows) {
            for path in stored.keys() {
                attempt
                    .spellings
                    .entry(path_identity(path))
                    .or_default()
                    .push(path.clone());
            }
        }
        attempt
    }
}

pub(crate) fn path_identity(path: &str) -> String {
    if cfg!(windows) {
        fold_case(path)
    } else {
        path.to_string()
    }
}

impl<E: Extractor> Indexer<E> {
    pub fn new(root: Root, writer: Writer, extractor: E) -> Self {
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .saturating_sub(1)
            .clamp(1, 8);
        let workers = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(16 << 20)
            .thread_name(|i| format!("provemap-extract-{i}"))
            .build()
            .ok();
        Indexer {
            root,
            writer,
            extractor,
            invalidation: Invalidation::default(),
            packages: None,
            workers,
            batch_bytes: 64 << 20,
            read_stats: HashMap::new(),
            discovery_observed: false,
            watch_head_observed: false,
            checkpoint_owed: None,
            scanned: 0,
            live: None,
        }
    }

    /// Something under a `node_modules` directory, an ignored entry or a link changed (or events were lost): the next
    /// sweep reads them again.
    pub fn packages_changed(&mut self) {
        self.packages = None;
    }

    pub fn root(&self) -> &Root {
        &self.root
    }

    /// The version whose checkpoint is still owed (revision 15 S-O).
    #[cfg(test)]
    #[allow(dead_code)] // Read by the stage-4 tests.
    pub(crate) fn checkpoint_owed(&self) -> Option<u64> {
        self.checkpoint_owed
    }

    pub fn writer(&mut self) -> &mut Writer {
        &mut self.writer
    }

    /// A full stat sweep: files whose size or modification time differ from the index, or from the read that last found
    /// a file unchanged or binary, are read and hashed; files no longer discovered are removed. On an empty graph this is the full build.
    pub fn sweep(&mut self) -> store::Result<Report> {
        self.run_attempt(
            &[],
            AttemptOptions {
                sweep: true,
                retry_head: true,
                ..AttemptOptions::default()
            },
            &mut || true,
        )
    }

    /// A sweep that hashes every file, as after a git `HEAD` change (architecture §3 step 2).
    pub fn rehash(&mut self) -> store::Result<Report> {
        self.run_attempt(
            &[],
            AttemptOptions {
                sweep: true,
                retry_head: true,
                force_hash: true,
                ..AttemptOptions::default()
            },
            &mut || true,
        )
    }

    /// The git `HEAD` of the root's repository as `.git/HEAD` holds it, stored with each version (§4).
    // shortcut: a worktree's `.git` file (`gitdir:`) is not followed, so its HEAD is None; follow it under the
    // git-metadata rules of §3 when worktrees are indexed.
    pub fn head(&self) -> Result<Option<String>, ReadError> {
        #[cfg(test)]
        crate::watch::trace::control_observed("HEAD");
        // A control read: an alias of another file as HEAD is the permanent `short_name` refusal, never HEAD.
        match self.root.read_control(HEAD_PATH, crate::confine::MAX_FILE) {
            Ok(f) => Ok(Some(String::from_utf8_lossy(&f.bytes).trim().to_string())),
            Err(ReadError::Refused(Refusal::Missing)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn discovery_pending(&mut self) -> store::Result<()> {
        self.observe_discovery_pending();
        self.writer.discovery_pending()?;
        self.discovery_observed = false;
        Ok(())
    }

    pub(crate) fn observe_discovery_pending(&mut self) {
        self.discovery_observed = true;
    }

    pub(crate) fn run_attempt(
        &mut self,
        paths: &[String],
        options: AttemptOptions<'_>,
        resync: &mut dyn FnMut() -> bool,
    ) -> store::Result<Report> {
        #[cfg(test)]
        crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::AttemptStarted {
            recovery: options.recovery,
            retry_head: options.retry_head,
            force_hash: options.force_hash,
            sweep: options.sweep,
            watch_paths: options.watch_paths,
        });
        let result = self.attempt(paths, options, resync);
        let mut report = match result {
            Ok(report) => report,
            Err(error) => {
                self.read_stats.clear();
                self.packages = None;
                self.extractor.reset_resolution_cache();
                self.writer.confirm_cleanup()?;
                if !matches!(error, StoreError::DiscoveryUnavailable) {
                    return Err(error);
                }
                self.discovery_pending()?;
                let progress = self.writer.progress()?;
                return Ok(Report {
                    discovery_pending: true,
                    failed_inputs: progress.failed_inputs,
                    rehash_owed: progress.rehash_owed,
                    stat_pending: self.stat_pending()?,
                    ..Report::default()
                });
            }
        };
        report.checkpoint_deferred = self.checkpoint(report.version.or(report.committed))?;
        Ok(report)
    }

    fn stat_pending(&self) -> store::Result<bool> {
        Ok(self.writer.meta(store::native::STAT_PENDING)?.as_deref() == Some("true"))
    }

    /// The checkpoint/owed tail of every commit: `version` (or the version still owed) enters restart maintenance;
    /// `true` when an active reader deferred it.
    fn checkpoint(&mut self, version: Option<u64>) -> store::Result<bool> {
        let Some(version) = version.or(self.checkpoint_owed) else {
            return Ok(false);
        };
        let deferred = self.writer.checkpoint(version)?;
        self.checkpoint_owed = deferred.then_some(version);
        Ok(deferred)
    }

    /// A watch-loop metadata-only commit (registration, stat transfer) with the attempt's checkpoint/owed tail.
    pub(crate) fn commit_metadata<T>(
        &mut self,
        write: impl FnOnce(&mut store::WriteTxn<'_>) -> store::Result<T>,
    ) -> store::Result<T> {
        let mut tx = self.writer.begin()?;
        let value = write(&mut tx)?;
        let outcome = tx.finish_metadata()?;
        self.checkpoint(Some(outcome.version))?;
        Ok(value)
    }

    fn attempt(
        &mut self,
        paths: &[String],
        options: AttemptOptions<'_>,
        resync: &mut dyn FnMut() -> bool,
    ) -> store::Result<Report> {
        let AttemptOptions {
            sweep,
            retry_head,
            force_hash,
            recovery,
            watch_paths,
            stat_reconcile,
            native_session,
            live,
            stop,
            watch_cut,
        } = options;
        self.live = live;
        self.scanned = 0;
        if stat_reconcile {
            self.packages_changed();
        }
        let watch = watch_cut.is_some();
        if self.discovery_observed {
            self.discovery_pending()?;
        }
        let old = self.writer.progress()?;
        let mut new = old.clone();
        let stored = self.writer.files()?;
        let head_id = path_identity(HEAD_PATH);
        let head_scheduled = !watch && self.writer.queue_origins(&head_id)? != 0;
        let known: BTreeMap<String, &str> = stored
            .keys()
            .map(|p| (path_identity(p), p.as_str()))
            .collect();
        let mut skipped = Vec::new();
        let mut rels = BTreeSet::new();
        for p in paths {
            match self.root.to_rel(p) {
                Ok(rel) => {
                    let name = if let Some(disk) = self.root.disk_rel(&rel) {
                        disk
                    } else {
                        let identity = path_identity(&rel);
                        known
                            .get(&identity)
                            .map(|&p| p.to_string())
                            .or(self.writer.queued_path(&identity)?)
                            .unwrap_or(rel)
                    };
                    rels.insert(name);
                }
                Err(reason) => skipped.push((p.clone(), reason.as_str().to_string())),
            }
        }
        let rels: Vec<String> = rels.into_iter().collect();
        let delayed_head = watch && !retry_head && self.watch_head_observed;
        // Stat work alone never observes HEAD: a failed HEAD keeps its deadline, and HEAD changes have their own signal.
        let stat_only =
            watch && stat_reconcile && !recovery && !retry_head && !watch_paths && rels.is_empty();
        let probe_head = !delayed_head
            && !stat_only
            && (!watch || !old.watch_recovery_pending || retry_head || old.rehash_owed.is_none());
        if delayed_head {
            new.rehash_owed.get_or_insert(RehashOwed::Unavailable);
        }
        let mut work = rels.clone();
        if probe_head {
            work.push(HEAD_PATH.into());
        }
        self.writer.register(&work)?;
        let recorded = self.writer.head()?;
        let start_head = probe_head.then(|| self.head());
        #[cfg(test)]
        if let Some(read) = &start_head {
            crate::watch::trace::head(crate::watch::trace::HeadRead::Start, read);
        }
        // Unfinished discovery or scheduled HEAD work may hold an observation that never reached publication.
        // A routine watcher probe registers HEAD, but only an actual observation survives a rollback as hash debt.
        let must_hash = force_hash
            || old.discovery_pending && !old.watch_recovery_pending
            || head_scheduled && old.rehash_owed.is_none()
            || watch && retry_head && self.watch_head_observed;
        let target = match &start_head {
            Some(Ok(head)) => (must_hash || *head != recorded || old.rehash_owed.is_some())
                .then(|| RehashOwed::Target(head.clone())),
            Some(Err(ReadError::Refused(reason))) => {
                skipped.push((HEAD_PATH.into(), reason.as_str().into()));
                (must_hash || old.rehash_owed.is_some()).then_some(RehashOwed::Unavailable)
            }
            Some(Err(ReadError::Io(_))) => {
                new.rehash_owed = Some(RehashOwed::Unavailable);
                None
            }
            None => None,
        };
        let rehash = target.is_some_and(|target| {
            let relevant = rels.iter().any(|path| {
                let id = path_identity(path);
                id == head_id
                    || old
                        .failed_inputs
                        .keys()
                        .any(|failed| path_identity(failed) == id)
            });
            let due =
                must_hash || retry_head || relevant || old.rehash_owed.as_ref() != Some(&target);
            if due {
                new.rehash_owed = Some(target);
            }
            due
        });
        let hash_every = rehash || force_hash;
        if watch && (rehash || new.rehash_owed != old.rehash_owed) {
            self.watch_head_observed = true;
        }
        let rules_sweep = self.needs_sweep(&rels, &stored, watch_paths)?;
        #[cfg(test)]
        if rules_sweep && !(sweep || stat_reconcile || hash_every || old.discovery_pending) {
            crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::SweepPromoted);
        }
        let sweep = sweep || stat_reconcile || hash_every || old.discovery_pending || rules_sweep;
        let (attempt, inputs, packages, full) = if sweep {
            if !resync() {
                self.packages_changed();
            }
            let retry_scans = (retry_head || rehash)
                && old
                    .failed_inputs
                    .values()
                    .any(|f| *f == InputFailure::ScanIoError);
            let (attempt, inputs, packages) =
                self.sweep_with(hash_every, &old, &stored, retry_scans, stop)?;
            (attempt, inputs, Some(packages), true)
        } else {
            let (attempt, inputs) = self.update_with(&rels, &stored, &old, watch_paths, stop)?;
            if attempt
                .skipped
                .iter()
                .any(|(p, why)| why != "unsupported_encoding" && ambient_source(p))
            {
                resync();
                self.packages_changed();
                let (attempt, inputs, packages) =
                    self.sweep_with(false, &old, &stored, true, stop)?;
                (attempt, inputs, Some(packages), true)
            } else {
                (attempt, inputs, None, false)
            }
        };
        let debt_loaded = !attempt.debt.is_empty();
        let Attempt {
            changes,
            skipped: attempted_skips,
            stats,
            paths: attempted,
            failed,
            witnesses,
            covered,
            spellings,
            absent,
            ..
        } = attempt;
        skipped.extend(attempted_skips);
        new.failed_inputs = failed;
        new.full_sweep_seen |= full;
        if full {
            new.discovery_pending = false;
        }
        let head = if hash_every
            && new.failed_inputs.is_empty()
            && let Some(start) = start_head
        {
            if matches!(start, Err(ReadError::Io(_))) {
                None
            } else {
                let end = self.head();
                #[cfg(test)]
                crate::watch::trace::head(crate::watch::trace::HeadRead::End, &end);
                if let Err(ReadError::Refused(reason)) = &end {
                    skipped.push((HEAD_PATH.into(), reason.as_str().into()));
                }
                new.rehash_owed = match (&start, end) {
                    (Ok(start), Ok(end)) if *start == end => None,
                    (Err(ReadError::Refused(start)), Err(ReadError::Refused(end)))
                        if *start == end =>
                    {
                        None
                    }
                    (_, Ok(end)) => Some(RehashOwed::Target(end)),
                    _ => Some(RehashOwed::Unavailable),
                };
                start.ok()
            }
        } else {
            None
        };
        let failed_paths: BTreeSet<_> = new
            .failed_inputs
            .iter()
            .filter(|(_, failure)| **failure != InputFailure::ScanIoError)
            .map(|(path, _)| path_identity(path))
            .collect();
        let mut attempted: BTreeSet<_> = attempted.into_iter().map(|p| path_identity(&p)).collect();
        if probe_head {
            attempted.insert(head_id);
        }
        // A path whose current bytes were not read or parsed keeps no identity under any committed spelling of it.
        let unidentified: BTreeSet<String> = new
            .failed_inputs
            .iter()
            .filter(|(_, failure)| **failure != InputFailure::ScanIoError)
            .flat_map(|(path, _)| {
                let committed = spellings.get(&path_identity(path)).into_iter().flatten();
                std::iter::once(path).chain(committed).cloned()
            })
            .collect();
        // The map is complete only after an attested native full read of every admitted file (§2.4).
        let map_complete = native_session && full && hash_every && new.failed_inputs.is_empty();
        let report = self.apply(
            changes,
            (
                witnesses,
                covered,
                map_complete,
                unidentified,
                absent,
                debt_loaded,
            ),
            skipped,
            head,
            inputs,
            &old,
            new,
            &attempted,
            &failed_paths,
            full,
            recovery && full && hash_every,
            stat_reconcile && full,
            watch_paths,
            watch_cut,
        )?;
        self.watch_head_observed = false;
        self.read_stats = stats;
        if let Some(packages) = packages {
            self.packages = Some(packages);
        }
        Ok(report)
    }

    /// A1 observation wiring: each (identity, logical path, trigger) must be eligible (E1–E6) and is observed with the
    /// others, grouped by expected parent, under the attempt's remaining scan budget; each Absent one takes the Effect
    /// of Absent. An ineligible duty (before any observation) or a result other than Absent is full recovery.
    fn observe_absence(
        &mut self,
        attempt: &mut Attempt,
        duties: &[(String, String, absence::Trigger)],
        reservation: Payload,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> store::Result<()> {
        let mut observed = Vec::new();
        #[cfg(test)]
        for (identity, path, trigger) in duties {
            absence::diag(|| {
                format!(
                    "eligibility of {identity} at {path} ({trigger:?}) under {}: {:?}; live {:?}; loaded {}",
                    self.root.path().display(),
                    attempt.eligibility(identity, path, *trigger, self.live),
                    self.live,
                    attempt.debt.contains_key(identity)
                )
            });
        }
        for (identity, path, trigger) in duties {
            let (Ok(()), Some(live), Some(debt)) = (
                attempt.eligibility(identity, path, *trigger, self.live),
                self.live,
                attempt.debt.get(identity),
            ) else {
                #[cfg(test)]
                absence::refusal("WatchUnverified", "observe_absence/ineligible", || {
                    format!(
                        "duty {identity} at {path} ({trigger:?}): {:?}; roles {:?}; debt registration {:?}; live {:?}; validity {:?}; mapped rows {:?}",
                        attempt.eligibility(identity, path, *trigger, self.live),
                        attempt.debt.get(identity).map(|d| d.roles),
                        attempt.inputs.registrations.get(identity),
                        self.live,
                        attempt.inputs.map_valid.as_deref().map(|v| v == "true"),
                        attempt.inputs.rows.get(identity)
                    )
                });
                return Err(StoreError::WatchUnverified);
            };
            #[cfg(test)]
            absence::trigger_made(identity, *trigger);
            observed.push(absence::Duty {
                registration: live,
                identity: identity.clone(),
                path: path.clone(),
                spellings: attempt.spellings.get(identity).cloned().unwrap_or_default(),
                id: debt.id,
                parent_id: debt.parent_id,
            });
        }
        let mut budget = absence::ScanBudget {
            entries: absence::B_SCAN.saturating_sub(self.scanned),
            payload: reservation,
        };
        let results = absence::observe_all(&self.root, &observed, &mut budget, &mut || {
            stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed))
        });
        self.scanned = absence::B_SCAN - budget.entries;
        let mut all = true;
        for (duty, observation) in observed.iter().zip(results) {
            all &= observation == absence::Observation::Absent;
            #[cfg(test)]
            if observation != absence::Observation::Absent {
                absence::refusal("WatchUnverified", "observe_absence/not-absent", || {
                    format!("duty {}: {observation:?}", duty.identity)
                });
            }
            attempt.apply_absent(duty, observation);
        }
        if all {
            Ok(())
        } else {
            Err(StoreError::WatchUnverified)
        }
    }

    /// A1 4.1: observes the duties whose verified read returned exactly Missing, once each.
    fn observe_missing(
        &mut self,
        attempt: &mut Attempt,
        reservation: Payload,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> store::Result<()> {
        let mut duties = std::mem::take(&mut attempt.missing);
        duties.sort_by(|a, b| a.0.cmp(&b.0));
        duties.dedup_by(|a, b| a.0 == b.0);
        if duties.is_empty() {
            return Ok(());
        }
        self.observe_absence(attempt, &duties, reservation, stop)
    }

    /// The attempt's debt load with A1's E2/E3 inputs, from one read transaction; each reserving lookup is charged to
    /// the attempt's existing probe-buffer `reservation`.
    fn debt_snapshot(
        &self,
        reservation: Payload,
    ) -> store::Result<(BTreeMap<String, crate::store::native::Debt>, AbsenceInputs)> {
        let root_bytes = self.root.path().as_os_str().as_encoded_bytes().len();
        let snapshot = self.writer.native_debt_snapshot(reservation, root_bytes)?;
        let (mut debt, mut registrations) = (BTreeMap::new(), BTreeMap::new());
        for (identity, (row, registration)) in snapshot.debt {
            debt.insert(identity.clone(), row);
            registrations.insert(identity, registration);
        }
        Ok((
            debt,
            AbsenceInputs {
                registrations,
                map_valid: snapshot.map_valid,
                rows: snapshot.rows,
            },
        ))
    }

    fn sweep_with(
        &mut self,
        hash_every: bool,
        old: &Progress,
        stored: &BTreeMap<String, StoredFile>,
        retry_scans: bool,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> store::Result<(Attempt, String, PackageScans)> {
        let root = self.root.clone();
        let mut rules = Rules::new(&root);
        let (entries, walk_skipped, hidden) =
            discover_with_rules(&root, &mut rules).map_err(|_| StoreError::DiscoveryUnavailable)?;
        let mut attempt = Attempt {
            skipped: walk_skipped
                .into_iter()
                .map(|(p, r)| (p, r.as_str().to_string()))
                .collect(),
            ..Attempt::new(stored)
        };
        // The attempt's probe-buffer reservation, charged by its debt load, its WATCH probes and its observations.
        let mut payload = Payload::default();
        (attempt.debt, attempt.inputs) = self.debt_snapshot(payload)?;
        let failed: BTreeSet<_> = old
            .failed_inputs
            .keys()
            .filter(|p| check_rel(p).is_ok())
            .map(|p| path_identity(p))
            .collect();
        let last = std::mem::take(&mut self.read_stats);
        let mut seen = BTreeSet::new();
        let mut scheduled = Vec::new();
        let mut other = Vec::new();
        for entry in &entries {
            let identity = path_identity(&entry.rel);
            let indexed = stored.get(&entry.rel);
            let failed = failed.contains(&identity);
            let origins = self.writer.queue_origins(&identity)?;
            seen.insert(identity);
            let same = |size: u64, mtime_ns: i64| size == entry.size && mtime_ns == entry.mtime_ns;
            let unchanged = indexed.is_some_and(|s| {
                InputFailure::from_parse_status(&s.parse_status).is_none()
                    && same(s.size, s.mtime_ns)
            });
            let last_read = last.get(&entry.rel).filter(|r| {
                same(r.size, r.mtime_ns) && r.hash.as_ref() == indexed.map(|s| &s.hash)
            });
            let independent = hash_every || failed || !(unchanged || last_read.is_some());
            if !independent && origins == 0 {
                if !unchanged && let Some(r) = last_read {
                    if r.hash.is_none() {
                        attempt
                            .skipped
                            .push((entry.rel.clone(), "binary".to_string()));
                    }
                    attempt.stats.insert(entry.rel.clone(), r.clone());
                }
                continue;
            }
            if independent {
                other.push(entry.rel.clone());
            }
            let watch_only = !independent && origins == queue::WATCH;
            scheduled.push((entry.rel.as_str(), watch_only));
        }
        // A content or target duty whose object the walk no longer finds cannot be discharged by a read: full recovery,
        // unless A1 (4.2) observes each such eligible duty Absent; an Absent identity is retired here, before any read.
        let undiscovered: Vec<String> = attempt
            .debt
            .iter()
            .filter(|(identity, debt)| debt.roles & DUTIES != 0 && !seen.contains(*identity))
            .map(|(identity, _)| identity.clone())
            .collect();
        if !undiscovered.is_empty() {
            if !absence::VERIFIED_ABSENCE_ACTIVE {
                return Err(StoreError::WatchUnverified);
            }
            let mut duties = Vec::new();
            for identity in undiscovered {
                let path = self.writer.queued_path(&identity)?.ok_or_else(|| {
                    #[cfg(test)]
                    absence::refusal("WatchUnverified", "not-discovered/no-queued-path", || {
                        format!("duty {identity}")
                    });
                    StoreError::WatchUnverified
                })?;
                duties.push((identity, path, absence::Trigger::NotDiscovered));
            }
            self.observe_absence(&mut attempt, &duties, payload, stop)?;
        }
        // A case-only rename keeps the old spelling's facts until the new spelling has a known outcome.
        for rel in stored.keys().filter(|r| {
            let identity = path_identity(r);
            !seen.contains(&identity) && !attempt.absent.contains(&identity)
        }) {
            other.push(rel.clone());
            attempt.changes.insert(rel.clone(), None);
        }
        self.writer.register(&other)?;
        let mut linked = Vec::new();
        for &(path, watch_only) in &scheduled {
            let additional = if watch_only {
                self.consider_watch(&mut rules, path, stored, &mut attempt, &mut payload)?
            } else {
                self.consider(&mut rules, path, stored, &mut attempt, true)?
            };
            linked.extend(additional);
        }
        self.writer.register(&linked)?;
        for rel in &linked {
            // The walk and the filesystem's link names use the on-disk spelling.
            if scheduled
                .binary_search_by_key(&rel.as_str(), |&(path, _)| path)
                .is_err()
            {
                self.consider(&mut rules, rel, stored, &mut attempt, true)?;
            }
        }
        self.observe_missing(&mut attempt, payload, stop)?;
        self.extract_reads(stored, &mut attempt)?;
        let mut dirs = hidden;
        let known: BTreeSet<&str> = dirs.iter().map(|(d, _)| d.as_str()).collect();
        let late: Vec<_> = attempt
            .skipped
            .iter()
            .filter(|(p, why)| {
                ambient_source(p)
                    && ![
                        Refusal::ReparsePoint.as_str(),
                        Refusal::Placeholder.as_str(),
                        "unsupported_encoding",
                    ]
                    .contains(&why.as_str())
                    && !known.contains(p.as_str())
            })
            .map(|(p, _)| (p.clone(), Hidden::Ignored(false)))
            .collect();
        dirs.extend(late);
        dirs.sort();
        let mut ancestors = BTreeMap::new();
        if self.extractor.ancestor_packages() {
            for (key, result) in self.root.ancestor_packages() {
                let open = match result {
                    Ok(open) => open,
                    Err(_) => {
                        attempt
                            .failed
                            .insert(key.clone(), InputFailure::ScanIoError);
                        None
                    }
                };
                dirs.push((key.clone(), Hidden::Packages(open.is_some())));
                ancestors.extend(open.map(|r| (key, r)));
            }
        }
        let packages = match self.packages.take() {
            Some((d, p))
                if d == dirs
                    && !retry_scans
                    && !attempt
                        .failed
                        .values()
                        .any(|f| *f == InputFailure::ScanIoError) =>
            {
                attempt.failed.extend(
                    old.failed_inputs
                        .iter()
                        .filter(|(_, f)| **f == InputFailure::ScanIoError)
                        .map(|(key, &f)| (key.clone(), f)),
                );
                p
            }
            _ => {
                let mut packages = Packages::new();
                for (d, h) in &dirs {
                    let outcome = match ancestors.get(d) {
                        Some(r) => self.extractor.packages(r, "", *h),
                        None if check_rel(d).is_ok() => self.extractor.packages(&self.root, d, *h),
                        None => Ok(Some(serde_json::Value::Null)),
                    };
                    match outcome {
                        Ok(Some(value)) => {
                            packages.insert(d.clone(), value);
                        }
                        Ok(None) => {}
                        Err(_) => {
                            packages.insert(d.clone(), serde_json::Value::Null);
                            attempt.failed.insert(d.clone(), InputFailure::ScanIoError);
                        }
                    }
                }
                packages
            }
        };
        // Nested repositories hide what tsc may still find, as skipped directories do.
        let probed = attempt
            .skipped
            .iter()
            .map(|(path, why)| (path.as_str(), why.as_str()))
            .chain(
                dirs.iter()
                    .filter(|(_, kind)| *kind == Hidden::Repository)
                    .map(|(path, _)| (path.as_str(), REPOSITORY)),
            );
        let inputs = self.walk_inputs(None, probed, Some(&packages), rules.exclude_text())?;
        Ok((attempt, inputs, (dirs, packages)))
    }
    /// The walk's own inputs to resolution (architecture §3) as the JSON text of `meta` `walk_inputs`: the skipped
    /// paths resolution may probe (`skipped`: [Extractor::walk_input]s, and the linked, placeholder and nested
    /// repository entries that may be directories), what [Extractor::packages] read from each `node_modules`
    /// directory (`packages`, by path; absent when there is none), and the text of `.git/info/exclude` (`exclude`: `null` when it
    /// cannot be read or is past 64 KiB, absent when none applies). `scope`: the paths an update re-examined, the
    /// others keeping their state; `None` for a sweep, which also re-reads `.git/info/exclude` (whose change is a
    /// sweep).
    fn walk_inputs<'a>(
        &self,
        scope: Option<(&BTreeSet<String>, bool)>,
        skipped: impl Iterator<Item = (&'a str, &'a str)>,
        packages: Option<&Packages>,
        exclude_text: Option<Option<&str>>,
    ) -> store::Result<String> {
        let old: serde_json::Value = self
            .writer
            .meta("walk_inputs")?
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let same = |a: &str, b: &str| {
            if cfg!(windows) {
                fold_case(a) == fold_case(b)
            } else {
                a == b
            }
        };
        let mut paths = BTreeSet::new();
        if let Some((scope, watch)) = scope {
            for path in old["skipped"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str())
            {
                if !scope.iter().any(|s| same(s, path))
                    && !(watch && self.writer.active_watch(&path_identity(path))?)
                {
                    paths.insert(path.to_string());
                }
            }
        }
        paths.extend(
            skipped
                .filter(|(p, why)| {
                    *why != "unsupported_encoding"
                        && check_rel(p).is_ok()
                        && (self.extractor.walk_input(p)
                            || [
                                Refusal::ReparsePoint.as_str(),
                                Refusal::Placeholder.as_str(),
                                REPOSITORY,
                            ]
                            .contains(why))
                })
                .map(|(p, _)| p.to_owned()),
        );
        // a path under a directory the walk did not enter adds nothing: an update lists such paths, a sweep only the
        // directory (each path folded once; its parent directories looked up)
        let fold = |p: &str| {
            if cfg!(windows) {
                fold_case(p)
            } else {
                p.to_string()
            }
        };
        let folded: BTreeSet<String> = paths.iter().map(|p| fold(p)).collect();
        paths.retain(|p| {
            let f = fold(p);
            !f.match_indices('/').any(|(i, _)| folded.contains(&f[..i]))
        });
        let mut inputs = serde_json::json!({ "skipped": paths });
        // an update keeps the packages of the last sweep (a change under `node_modules` makes it a sweep)
        let packages = match packages {
            Some(p) => (!p.is_empty()).then(|| serde_json::json!(p)),
            None => old.get("packages").cloned(),
        };
        if let Some(p) = packages {
            inputs["packages"] = p;
        }
        let exclude = match scope {
            Some(_) => old.get("exclude").cloned(),
            None => exclude_text.map(|text| serde_json::json!(text)),
        };
        if let Some(e) = exclude {
            inputs["exclude"] = e;
        }
        Ok(inputs.to_string())
    }

    /// Re-reads the paths a watcher named (absolute, or relative to the root). A directory, a path with indexed files
    /// below it, or an ignore file turns into a sweep.
    pub fn update(&mut self, paths: &[String]) -> store::Result<Report> {
        self.run_attempt(paths, AttemptOptions::default(), &mut || true)
    }

    fn needs_sweep(
        &mut self,
        paths: &[String],
        stored: &BTreeMap<String, StoredFile>,
        watch: bool,
    ) -> store::Result<bool> {
        let mut packages = false;
        let mut sweep = false;
        let mut admit = if watch {
            Rules::for_watch(&self.root)
        } else {
            Rules::new(&self.root)
        };
        if admit.exclude_unavailable() {
            return Err(StoreError::DiscoveryUnavailable);
        }
        let keys: BTreeSet<_> = stored.keys().map(|p| path_identity(p)).collect();
        let mut check = |path: &str| -> store::Result<()> {
            // A short alias can expand by many components; the full walk handles it and its package effects.
            if path.contains('~') {
                packages = true;
                return Ok(());
            }
            let folded = fold_case(path);
            let pkg_path = folded.split('/').any(|p| p == "NODE_MODULES");
            let unread = self.packages.iter().any(|(dirs, readings)| {
                dirs.iter().any(|(dir, kind)| {
                    readings.contains_key(dir)
                        && folded.strip_prefix(&fold_case(dir)).is_some_and(|rest| {
                            rest.is_empty()
                                || (!matches!(kind, Hidden::Link(_)) && rest.starts_with('/'))
                        })
                })
            });
            let is_dir = match self.root.is_dir(path) {
                Ok(is_dir) => is_dir,
                Err(ReadError::Refused(_)) => false,
                Err(ReadError::Io(_)) => return Err(StoreError::DiscoveryUnavailable),
            };
            let admission = if is_dir {
                admit.admit_dir(path)
            } else {
                admit.admit(path)
            };
            if admission == Admission::Unavailable {
                return Err(StoreError::DiscoveryUnavailable);
            }
            let skipped_ambient =
                admission == Admission::Ignored && (is_dir || ambient_source(path));
            let link = path
                .rsplit_once('/')
                .is_none_or(|(p, _)| self.root.is_dir(p).is_ok_and(|dir| dir))
                && self.root.entry_refusal(path).is_some()
                && std::fs::symlink_metadata(self.root.path().join(path)).is_ok_and(|m| {
                    !matches!(
                        self.extractor
                            .packages(&self.root, path, Hidden::Link(maybe_dir(&m))),
                        Ok(None)
                    )
                });
            packages |= pkg_path || unread || skipped_ambient || link;
            let below = format!("{}/", path_identity(path));
            sweep |= is_dir
                || folded.split('/').any(|p| p == ".GIT")
                || folded.rsplit('/').next() == Some(".GITIGNORE")
                || keys
                    .range(below.clone()..)
                    .next()
                    .is_some_and(|p| p.starts_with(&below));
            Ok(())
        };
        for path in paths {
            check(path)?;
        }
        if watch {
            let root_bytes = self.root.path().as_os_str().as_encoded_bytes().len();
            self.writer.visit_watch(|path| {
                if !Payload::default().reserve_probe(path.as_bytes(), root_bytes) {
                    #[cfg(test)]
                    absence::refusal("WatchPayload", "needs_sweep/watch-probe", || {
                        format!(
                            "{} path bytes, {} components, root {root_bytes} bytes, empty reservation",
                            path.len(),
                            path.split('/').count()
                        )
                    });
                    return Err(StoreError::WatchPayload);
                }
                check(path)
            })?;
        }
        if packages {
            self.packages_changed();
        }
        Ok(packages || sweep)
    }

    fn update_with(
        &mut self,
        rels: &[String],
        stored: &BTreeMap<String, StoredFile>,
        old: &Progress,
        watch: bool,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> store::Result<(Attempt, String)> {
        let root = self.root.clone();
        let mut rules = if watch {
            Rules::for_watch(&root)
        } else {
            Rules::new(&root)
        };
        let mut linked = Vec::new();
        let mut attempt = Attempt {
            stats: std::mem::take(&mut self.read_stats),
            failed: old.failed_inputs.clone(),
            ..Attempt::new(stored)
        };
        // The attempt's probe-buffer reservation, charged by its debt load, its WATCH probes and its observations.
        let mut payload = Payload::default();
        (attempt.debt, attempt.inputs) = self.debt_snapshot(payload)?;
        for rel in rels {
            linked.extend(self.consider(&mut rules, rel, stored, &mut attempt, true)?);
        }
        if watch {
            self.writer.visit_watch(|rel| {
                linked.extend(self.consider_watch(
                    &mut rules,
                    rel,
                    stored,
                    &mut attempt,
                    &mut payload,
                )?);
                Ok(())
            })?;
        }
        self.writer.register(&linked)?;
        for rel in &linked {
            if !watch || !self.writer.active_watch(&path_identity(rel))? {
                self.consider(&mut rules, rel, stored, &mut attempt, true)?;
            }
        }
        self.observe_missing(&mut attempt, payload, stop)?;
        self.extract_reads(stored, &mut attempt)?;
        let skipped = attempt
            .skipped
            .iter()
            .map(|(path, why)| (path.as_str(), why.as_str()));
        let inputs = self.walk_inputs(Some((&attempt.paths, watch)), skipped, None, None)?;
        Ok((attempt, inputs))
    }

    fn consider_watch(
        &self,
        rules: &mut Rules<'_>,
        rel: &str,
        stored: &BTreeMap<String, StoredFile>,
        attempt: &mut Attempt,
        payload: &mut Payload,
    ) -> store::Result<Vec<String>> {
        let root_bytes = self.root.path().as_os_str().as_encoded_bytes().len();
        if !payload.reserve_probe(rel.as_bytes(), root_bytes) {
            #[cfg(test)]
            absence::refusal("WatchPayload", "consider_watch/probe", || {
                format!(
                    "{} path bytes, {} components, root {root_bytes} bytes, reservation {payload:?}",
                    rel.len(),
                    rel.split('/').count()
                )
            });
            return Err(StoreError::WatchPayload);
        }
        let previous = attempt.skipped.len();
        let linked = self.consider(rules, rel, stored, attempt, false)?;
        #[cfg(test)]
        let fresh = attempt.skipped.len() - previous;
        for (path, _) in &mut attempt.skipped[previous..] {
            *path = std::mem::take(path).into_boxed_str().into_string();
            if !payload.add(1, path.capacity()) {
                #[cfg(test)]
                absence::refusal("WatchPayload", "consider_watch/skipped-copy", || {
                    format!(
                        "copy of {} bytes, {} skipped in this probe, reservation {payload:?}",
                        path.capacity(),
                        fresh
                    )
                });
                return Err(StoreError::WatchPayload);
            }
        }
        Ok(linked)
    }

    fn consider(
        &self,
        rules: &mut Rules<'_>,
        rel: &str,
        stored: &BTreeMap<String, StoredFile>,
        attempt: &mut Attempt,
        remember_path: bool,
    ) -> store::Result<Vec<String>> {
        // The obligation is the identity of the spelling the work names, taken before an alias can redirect it.
        let obligation = path_identity(rel);
        let duty = |identity: &str| {
            attempt
                .debt
                .get(identity)
                .copied()
                .filter(|debt| debt.roles & DUTIES != 0)
        };
        let named = duty(&obligation);
        let disk = self.root.disk_rel(rel);
        let rel = disk.as_deref().unwrap_or(rel);
        // A duty whose spelling now names another object was redirected: no read can cover it.
        if named.is_some() && path_identity(rel) != obligation {
            #[cfg(test)]
            absence::refusal("WatchUnverified", "consider/redirected", || {
                format!("duty {obligation} redirected to {rel}")
            });
            return Err(StoreError::WatchUnverified);
        }
        if attempt.paths.contains(rel) {
            return Ok(vec![]);
        }
        if remember_path {
            attempt.paths.insert(rel.to_string());
        }
        let identity = path_identity(rel);
        attempt.failed.retain(|path, failure| {
            *failure == InputFailure::ScanIoError || path_identity(path) != identity
        });
        // A record describes the latest read only.
        attempt.stats.remove(rel);
        attempt.witnesses.remove(rel);
        let remove_spellings = |path: &str, changes: &mut Changes| {
            let id = path_identity(path);
            if stored.contains_key(path) {
                changes.entry(path.to_string()).or_insert(None);
            }
            if let Some(spellings) = attempt.spellings.get(&id) {
                for other in spellings {
                    changes.entry(other.clone()).or_insert(None);
                }
            }
        };
        let looked = match named.or_else(|| duty(&identity)) {
            Some(debt) => {
                let rules = std::cell::RefCell::new(&mut *rules);
                // Checked on the opened handle before any byte: the object's actual path is the obligation's.
                let admit = |path: &str| {
                    path_identity(path) == identity
                        && matches!(rules.borrow_mut().admit(path), Admission::Admitted)
                };
                let expected = crate::confine::Expected::Native {
                    id: debt.id,
                    parent_id: Some(debt.parent_id),
                    kind: debt.kind,
                    admit: &admit,
                };
                match self.root.read_verified(rel, &expected) {
                    Ok((f, _)) => {
                        attempt
                            .covered
                            .insert(identity.clone(), debt.roles & DUTIES);
                        if is_binary(&f.bytes) {
                            Look::Binary {
                                size: f.size,
                                mtime_ns: f.mtime_ns,
                            }
                        } else {
                            Look::Present(f)
                        }
                    }
                    // An unreadable object is the ordinary per-path failure; its duty stays uncovered.
                    Err(ReadError::Io(_)) => Look::Unavailable,
                    // A1 4.1: exactly Missing for an eligible duty is observed after the attempt's reads.
                    Err(ReadError::Refused(Refusal::Missing))
                        if absence::VERIFIED_ABSENCE_ACTIVE
                            && attempt
                                .eligibility(
                                    &identity,
                                    rel,
                                    absence::Trigger::ReadMissing,
                                    self.live,
                                )
                                .is_ok() =>
                    {
                        attempt.missing.push((
                            identity.clone(),
                            rel.to_string(),
                            absence::Trigger::ReadMissing,
                        ));
                        return Ok(vec![]);
                    }
                    // Another object, a vanished one, a second link or an unadmitted path: full recovery (§2.2).
                    Err(ReadError::Refused(_refusal)) => {
                        #[cfg(test)]
                        absence::refusal("WatchUnverified", "consider/verified-read", || {
                            format!(
                                "read of {rel} for duty {identity}: {_refusal:?}; eligibility as ReadMissing {:?}",
                                attempt.eligibility(
                                    &identity,
                                    rel,
                                    absence::Trigger::ReadMissing,
                                    self.live
                                )
                            )
                        });
                        return Err(StoreError::WatchUnverified);
                    }
                }
            }
            None => look(&self.root, rules, rel),
        };
        match looked {
            Look::DiscoveryUnavailable => return Err(StoreError::DiscoveryUnavailable),
            Look::Unavailable => {
                attempt
                    .failed
                    .insert(rel.to_string(), InputFailure::IoError);
            }
            Look::Present(f) => {
                if f.rel != rel && stored.contains_key(rel) {
                    attempt.changes.entry(rel.to_string()).or_insert(None);
                }
                if let Some(spellings) = attempt.spellings.get(&identity) {
                    for other in spellings.iter().filter(|p| **p != f.rel) {
                        attempt.changes.entry(other.clone()).or_insert(None);
                    }
                }
                let linked = if f.links > 1 {
                    self.root.other_names(&f.rel)
                } else {
                    vec![]
                };
                let h = hash(&f.bytes);
                match f.witness {
                    Some(id) => attempt.witnesses.insert(f.rel.clone(), id),
                    None => attempt.witnesses.remove(&f.rel),
                };
                if let Some(s) = stored.get(&f.rel).filter(|s| {
                    s.hash == h && InputFailure::from_parse_status(&s.parse_status).is_none()
                }) {
                    let stat = ReadStat {
                        size: f.size,
                        mtime_ns: f.mtime_ns,
                        hash: Some(h),
                    };
                    if s.parse_status == "unsupported_encoding" {
                        attempt
                            .skipped
                            .push((f.rel.clone(), "unsupported_encoding".into()));
                    }
                    if remember_path || s.size != stat.size || s.mtime_ns != stat.mtime_ns {
                        attempt.stats.insert(f.rel, stat);
                    }
                    return Ok(linked);
                }
                attempt.stats.remove(&f.rel);
                attempt.reads.bytes += f.bytes.len();
                attempt.reads.files.push((f, h));
                if attempt.reads.bytes >= self.batch_bytes {
                    self.extract_reads(stored, attempt)?;
                }
                return Ok(linked);
            }
            Look::Absent => remove_spellings(rel, &mut attempt.changes),
            Look::Ignored => {
                remove_spellings(rel, &mut attempt.changes);
                return Ok(self.root.other_names(rel));
            }
            Look::Binary { size, mtime_ns } => {
                if remember_path || stored.contains_key(rel) {
                    attempt.stats.insert(
                        rel.to_string(),
                        ReadStat {
                            size,
                            mtime_ns,
                            hash: None,
                        },
                    );
                }
                attempt
                    .skipped
                    .push((rel.to_string(), "binary".to_string()));
                remove_spellings(rel, &mut attempt.changes);
                return Ok(self.root.other_names(rel));
            }
            Look::Skipped(reason) => {
                attempt.skipped.push((rel.to_string(), reason.to_string()));
                remove_spellings(rel, &mut attempt.changes);
                return Ok(self.root.other_names(rel));
            }
        }
        Ok(vec![])
    }

    /// Extract only whole file results, even when a worker unwinds after producing partial facts.
    fn extract_reads(
        &self,
        stored: &BTreeMap<String, StoredFile>,
        attempt: &mut Attempt,
    ) -> store::Result<()> {
        use rayon::prelude::*;
        let reads = std::mem::take(&mut attempt.reads);
        let extractor = &self.extractor;
        let facts = |(f, h)| Self::facts(extractor, f, h);
        let all: Vec<_> = match &self.workers {
            Some(pool) => pool.install(|| reads.files.into_par_iter().map(facts).collect()),
            None => reads.files.into_iter().map(facts).collect(),
        };
        for facts in all {
            let facts = facts?;
            let file = &facts.file;
            if file.parse_status == "unsupported_encoding" {
                attempt
                    .skipped
                    .push((file.path.clone(), file.parse_status.clone()));
            }
            if let Some(failure) = InputFailure::from_parse_status(&file.parse_status) {
                attempt.witnesses.remove(&file.path);
                attempt.failed.insert(file.path.clone(), failure);
                if stored
                    .get(&file.path)
                    .is_some_and(|s| s.hash == file.hash && s.parse_status == file.parse_status)
                {
                    continue;
                }
            }
            attempt.changes.insert(file.path.clone(), Some(facts));
        }
        Ok(())
    }

    fn facts(extractor: &E, f: FileRead, hash: String) -> store::Result<FileFacts> {
        let language = extractor.language(&f.rel);
        let (encoding, parse_status, symbols, sites) = match decode(&f.bytes) {
            Decoded::Text { text, encoding } => {
                let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    language.map_or_else(
                        || Ok((vec![], vec![])),
                        |l| extractor.extract(l, &f.rel, &text),
                    )
                }));
                let failure = match extracted {
                    Ok(Ok((symbols, sites))) => {
                        return Ok(Self::file_facts(
                            f, hash, language, encoding, "ok", symbols, sites,
                        ));
                    }
                    Ok(Err(ExtractionError::Timeout)) => InputFailure::ParseTimeout,
                    Ok(Err(ExtractionError::Failed)) => InputFailure::ParseError,
                    Ok(Err(ExtractionError::Grammar(e))) => {
                        return Err(StoreError::Invalid(format!(
                            "parser grammar setup failed: {e}"
                        )));
                    }
                    Err(payload) => {
                        drop(payload);
                        InputFailure::ParsePanic
                    }
                };
                (encoding, failure.parse_status(), vec![], vec![])
            }
            Decoded::Unsupported => ("unknown", "unsupported_encoding", vec![], vec![]),
        };
        Ok(Self::file_facts(
            f,
            hash,
            language,
            encoding,
            parse_status,
            symbols,
            sites,
        ))
    }

    fn file_facts(
        f: FileRead,
        hash: String,
        language: Option<&str>,
        encoding: &str,
        parse_status: &str,
        symbols: Vec<Symbol>,
        sites: Vec<Site>,
    ) -> FileFacts {
        FileFacts {
            file: FileRecord {
                path: f.rel,
                language: language.map(str::to_string),
                encoding: encoding.to_string(),
                size: f.size,
                mtime_ns: f.mtime_ns,
                hash,
                parse_status: parse_status.to_string(),
                error_ranges: vec![],
            },
            symbols,
            sites,
            anchors: vec![],
        }
    }
    /// The attempt's single COMMIT. A1: a loss the final cut samples discards every Effect of Absent (A1 §4); the COMMIT
    /// is then made again without it, as the lossy cut's full recovery, without sampling the cut again.
    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        changes: Changes,
        outcome: NativeOutcome,
        skipped: Vec<(String, String)>,
        head: Option<Option<String>>,
        inputs: String,
        old: &Progress,
        new: Progress,
        attempted: &BTreeSet<String>,
        failed: &BTreeSet<String>,
        full: bool,
        recovered: bool,
        stat_reconciled: bool,
        watch_paths: bool,
        watch_cut: Option<&mut dyn FnMut() -> bool>,
    ) -> store::Result<Report> {
        let kept = (!outcome.4.is_empty() && watch_cut.is_some()).then(|| {
            (
                changes.clone(),
                outcome.clone(),
                skipped.clone(),
                head.clone(),
                inputs.clone(),
                new.clone(),
            )
        });
        let mut discarded = false;
        let result = self.apply_once(
            changes,
            outcome,
            skipped,
            head,
            inputs,
            old,
            new,
            attempted,
            failed,
            full,
            recovered,
            stat_reconciled,
            watch_paths,
            watch_cut,
            &mut discarded,
        );
        let Some((mut changes, outcome, skipped, head, inputs, new)) = kept.filter(|_| discarded)
        else {
            return result;
        };
        let (witnesses, mut covered, map_complete, unidentified, absent, debt_loaded) = outcome;
        changes.retain(|path, _| !absent.contains(&path_identity(path)));
        covered.retain(|identity, _| !absent.contains(identity));
        self.apply_once(
            changes,
            (
                witnesses,
                covered,
                map_complete,
                unidentified,
                BTreeSet::new(),
                debt_loaded,
            ),
            skipped,
            head,
            inputs,
            old,
            new,
            attempted,
            failed,
            full,
            recovered,
            stat_reconciled,
            watch_paths,
            Some(&mut || true),
            &mut false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_once(
        &mut self,
        changes: Changes,
        (witnesses, native_covered, map_complete, unidentified, absent, debt_loaded): NativeOutcome,
        mut skipped: Vec<(String, String)>,
        head: Option<Option<String>>,
        inputs: String,
        old: &Progress,
        new: Progress,
        attempted: &BTreeSet<String>,
        failed: &BTreeSet<String>,
        full: bool,
        recovered: bool,
        stat_reconciled: bool,
        watch_paths: bool,
        watch_cut: Option<&mut dyn FnMut() -> bool>,
        discarded: &mut bool,
    ) -> store::Result<Report> {
        skipped.sort();
        skipped.dedup();
        let new_inputs = self.writer.meta("walk_inputs")?.as_deref() != Some(inputs.as_str());
        // a new HEAD to record commits even without a file change
        let new_head = match &head {
            Some(h) => self.writer.head()? != *h,
            None => false,
        };
        let proof_changed =
            old.failed_inputs != new.failed_inputs || old.rehash_owed != new.rehash_owed;
        let versioned = !changes.is_empty()
            || new_head
            || new_inputs
            || proof_changed
            || old.full_sweep_seen != new.full_sweep_seen;
        let mut report = Report {
            skipped,
            discovery_pending: new.discovery_pending || new.watch_recovery_pending,
            failed_inputs: new.failed_inputs.clone(),
            rehash_owed: new.rehash_owed.clone(),
            ..Report::default()
        };
        let watch = watch_cut.is_some();
        if !versioned && old == &new && attempted.is_empty() && !full && !watch {
            report.stat_pending = self.stat_pending()?;
            report.discovery_pending |= report.stat_pending;
            return Ok(report);
        }
        #[cfg(test)]
        let mut traced_recovery = None;
        let mut stat_cleared = false;
        // A ScanIoError leaves the walk unproven; independent per-path failures stay in their own state.
        let stat_clears = stat_reconciled
            && !new
                .failed_inputs
                .values()
                .any(|f| *f == InputFailure::ScanIoError);
        let cut = |conn: &Connection| -> store::Result<()> {
            let loss = watch_cut.is_some_and(|sample| sample());
            if loss && !absent.is_empty() {
                // Rolls this COMMIT back; `apply` makes it again without the Effect of Absent.
                *discarded = true;
                #[cfg(test)]
                absence::refusal("WatchUnverified", "apply/cut-discards-absent", || {
                    format!("{} absent identities", absent.len())
                });
                return Err(StoreError::WatchUnverified);
            }
            if loss {
                #[cfg(test)]
                {
                    traced_recovery = Some(true);
                }
                queue::set_recovery(conn, true)?;
                report.discovery_pending = true;
            } else if recovered
                && new.failed_inputs.is_empty()
                && new.rehash_owed.is_none()
                && !store::has_retryable_parse(conn)?
            {
                #[cfg(test)]
                {
                    traced_recovery = Some(false);
                }
                queue::set_recovery(conn, false)?;
                report.discovery_pending = new.discovery_pending;
            }
            if !loss && stat_clears {
                stat_cleared = store::native::clear_stat_pending(conn)?;
            }
            report.stat_pending = store::watch_stat_pending(conn)?;
            report.discovery_pending |= report.stat_pending;
            #[cfg(test)]
            if watch && let Some(after_sample) = AFTER_WATCH_CUT.take() {
                after_sample();
            }
            Ok(())
        };
        let rules = self.invalidation;
        let paths: Vec<String> = changes.keys().cloned().collect();
        let mut tx = self.writer.begin()?;
        // A1 invariant W, interim rule (A1:220–222): a non-watch attempt resolves no WATCH native debt, so with debt in its
        // loaded snapshot its COMMIT deletes the map's validity, and nothing in the same COMMIT restores it.
        let unresolved = !watch && debt_loaded;
        if unresolved {
            tx.invalidate_native_map()?;
        }
        let map_complete = map_complete && !unresolved;
        tx.set_progress(old, &new)?;
        // A covering full recovery covers every native-debt role; other completions cover Old and what their verified
        // reads covered.
        let covered = queue::Covered {
            all: recovered,
            roles: native_covered,
        };
        tx.clear_work_covering(full, watch_paths, attempted, failed, &covered)?;
        // Equal bytes read from another object: an identity-only write in this COMMIT (§2.4).
        for (path, id) in &witnesses {
            if !changes.contains_key(path)
                && store::native::native_id(tx.conn(), path)? != Some(*id)
            {
                tx.put_native_id(path, *id)?;
            }
        }
        for path in &unidentified {
            tx.forget_native_id(path)?;
        }
        if !versioned {
            if map_complete {
                tx.validate_native_map(&witnesses)?;
            }
            let outcome = tx.finish_metadata_with(cut)?;
            report.committed = Some(outcome.version);
            report.absent = absent.into_iter().collect();
            #[cfg(test)]
            {
                if !report.absent.is_empty() {
                    crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::AbsenceCovered {
                        identities: report.absent.clone(),
                    });
                }
                crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::Written {
                    version: None,
                    recovery: traced_recovery,
                });
                if stat_cleared {
                    crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::StatCleared {
                        version: None,
                    });
                }
            }
            return Ok(report);
        }
        if new_head {
            tx.set_head(head.as_ref().and_then(|h| h.as_deref()))?;
        }
        if new_inputs {
            tx.set_meta("walk_inputs", &inputs)?;
        }
        let before = symbol_rows(tx.conn(), &paths)?;
        // files added or removed
        let mut files = vec![];
        for (path, change) in &changes {
            let known: bool = tx.conn().query_row(
                "SELECT EXISTS (SELECT 1 FROM files WHERE path = ?1)",
                [path],
                |r| r.get(0),
            )?;
            if change.is_none() || !known {
                files.push(path.clone());
            }
        }
        for (path, change) in &changes {
            match change {
                Some(facts) => match witnesses.get(path) {
                    Some(id) => tx.replace_file_witnessed(facts, *id)?,
                    None => tx.replace_file(facts)?,
                },
                None => tx.remove_file(path)?,
            }
        }
        if map_complete {
            tx.validate_native_map(&witnesses)?;
        }
        let after = symbol_rows(tx.conn(), &paths)?;
        let mut names = BTreeSet::new();
        let keys: BTreeSet<&SymbolKey> = before.keys().chain(after.keys()).collect();
        let mut changed = vec![];
        for key in keys {
            let (b, a) = (before.get(key), after.get(key));
            if b != a {
                names.extend(b.into_iter().chain(a).map(|r| r.0.clone()));
                changed.push(SymbolChange {
                    key,
                    before: b,
                    after: a,
                });
            }
        }
        let conn = tx.conn();
        let mut reach = Reach::default();
        let some = !changed.is_empty() || !files.is_empty();
        if proof_changed
            || rules.inputs
                && (new_inputs || paths.iter().any(|p| self.extractor.resolution_input(p)))
        {
            reach.every = true;
        }
        if rules.paths && some && !reach.every {
            reach.add(self.extractor.path_dependents(conn, &changed, &files)?);
        }
        if rules.exports && some && !reach.every {
            reach.add(self.extractor.importers(conn, &changed, &files)?);
        }
        let mut sites: BTreeMap<SiteKey, SiteRow> = BTreeMap::new();
        if rules.changed_files {
            for p in &paths {
                load_sites(
                    conn,
                    "SELECT path, start, end, kind, name, qualifier FROM sites WHERE path = ?1",
                    [p],
                    &mut sites,
                )?;
            }
        }
        if reach.every {
            load_sites(
                conn,
                "SELECT path, start, end, kind, name, qualifier FROM sites",
                [],
                &mut sites,
            )?;
        }
        // rule 2, and the names rules 3 and 5 add
        let mut names = if rules.names { names } else { BTreeSet::new() };
        names.extend(std::mem::take(&mut reach.names));
        sites_named(conn, &names, &mut sites)?;
        if rules.targets {
            for p in &paths {
                load_sites(
                    conn,
                    "SELECT DISTINCT s.path, s.start, s.end, s.kind, s.name, s.qualifier FROM edge_targets t JOIN sites s
                     ON s.path = t.site_path AND s.start = t.site_start AND s.end = t.site_end AND s.kind = t.site_kind
                     WHERE t.path = ?1",
                    [p],
                    &mut sites,
                )?;
            }
        }
        let proof_pending = !new.failed_inputs.is_empty() || new.rehash_owed.is_some();
        let mut edges = Vec::with_capacity(sites.len());
        for site in sites.values() {
            let edge = if proof_pending {
                let kind = site
                    .key
                    .kind
                    .split('.')
                    .next()
                    .and_then(EdgeKind::parse)
                    .unwrap_or(EdgeKind::References);
                Edge {
                    site: site.key.clone(),
                    kind,
                    status: Status::Unresolved,
                    reason: Some(Reason::InputPending),
                    decider: "input_pending".into(),
                    count: None,
                    targets: vec![],
                }
            } else {
                self.extractor.resolve(tx.conn(), site)?
            };
            edges.push(edge);
        }
        for edge in &edges {
            tx.set_edge(edge)?;
        }
        report.version = Some(tx.publish_with(cut)?);
        report.absent = absent.into_iter().collect();
        #[cfg(test)]
        {
            if !report.absent.is_empty() {
                crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::AbsenceCovered {
                    identities: report.absent.clone(),
                });
            }
            crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::Written {
                version: report.version,
                recovery: traced_recovery,
            });
            if stat_cleared {
                crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::StatCleared {
                    version: report.version,
                });
            }
        }
        report.changed = paths;
        report.resolved = edges.len();
        Ok(report)
    }
}

/// What rule 2 compares of a symbol key: name, visibility, attributes, signature and parent (kind, qualified name and
/// ordinal). An impl item's key is named by its self type, so only the parent tells which impl block, inherent or of
/// which trait, holds it.
pub type SymbolRow = (
    String,
    Option<String>,
    String,
    Option<String>,
    (Option<String>, Option<String>, Option<i64>),
);

/// Symbol keys of the given files, with what rule 2 compares: name, visibility, attributes and signature.
fn symbol_rows(
    conn: &Connection,
    paths: &[String],
) -> store::Result<BTreeMap<SymbolKey, SymbolRow>> {
    let mut out = BTreeMap::new();
    let mut stmt =
        conn.prepare("SELECT path, kind, qualified_name, ordinal, name, visibility, attributes, signature, parent_kind, parent_qualified_name, parent_ordinal FROM symbols WHERE path = ?1")?;
    for p in paths {
        let rows = stmt.query_map([p], |r| {
            Ok((
                SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                },
                (
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    (r.get(8)?, r.get(9)?, r.get(10)?),
                ),
            ))
        })?;
        for row in rows {
            let (k, v) = row?;
            out.insert(k, v);
        }
    }
    Ok(out)
}

/// Sites whose name, or a segment of whose qualifier, is one of `names`.
fn sites_named(
    conn: &Connection,
    names: &BTreeSet<String>,
    into: &mut BTreeMap<SiteKey, SiteRow>,
) -> store::Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    for n in names {
        load_sites(
            conn,
            "SELECT path, start, end, kind, name, qualifier FROM sites WHERE name = ?1",
            [n],
            into,
        )?;
    }
    let mut all = BTreeMap::new();
    load_sites(
        conn,
        "SELECT path, start, end, kind, name, qualifier FROM sites WHERE qualifier IS NOT NULL",
        [],
        &mut all,
    )?;
    for (k, s) in all {
        let q = s.qualifier.as_deref().unwrap_or("");
        if q.split([':', '.']).any(|seg| names.contains(seg)) {
            into.insert(k, s);
        }
    }
    Ok(())
}

fn load_sites<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    into: &mut BTreeMap<SiteKey, SiteRow>,
) -> store::Result<()> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, |r| {
        let key = SiteKey {
            path: r.get(0)?,
            span: Span {
                start: r.get(1)?,
                end: r.get(2)?,
            },
            kind: r.get(3)?,
        };
        Ok(SiteRow {
            key,
            name: r.get(4)?,
            qualifier: r.get(5)?,
        })
    })?;
    for row in rows {
        let row = row?;
        into.insert(row.key.clone(), row);
    }
    Ok(())
}

#[cfg(test)]
mod watch_origins {
    use super::*;
    use crate::store::{Reader, completion, queued_paths};
    use crate::toy::Toy;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    struct LockingToy {
        db: std::path::PathBuf,
        armed: AtomicBool,
        lock: Mutex<Option<Connection>>,
        seed_reads: AtomicUsize,
    }

    impl Extractor for LockingToy {
        fn language(&self, path: &str) -> Option<&'static str> {
            Toy.language(path)
        }

        fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
            if path.ends_with("/seed-0000.toy") || path.ends_with("/seed-0001.toy") {
                self.seed_reads.fetch_add(1, Ordering::Relaxed);
            }
            if path == "trigger.toy" && self.armed.swap(false, Ordering::Relaxed) {
                let conn = Connection::open(&self.db).unwrap();
                conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                *self.lock.lock().unwrap() = Some(conn);
            }
            Toy.extract(language, path, text)
        }

        fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
            Toy.resolve(conn, site)
        }
    }

    #[test]
    fn promoted_sweep_does_not_keep_duplicate_payload_for_large_unchanged_watch_waves() {
        let id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("provemap-large-watch-wave-{id}"));
        let (root, data) = (base.join("root"), base.join("data"));
        let prefix = std::iter::repeat_n("a".repeat(170), 6)
            .collect::<Vec<_>>()
            .join("/");
        std::fs::create_dir_all(root.join(&prefix)).unwrap();
        std::fs::write(root.join("trigger.toy"), "def old_trigger\n").unwrap();
        let paths: BTreeSet<_> = (0..3000)
            .map(|n| format!("{prefix}/seed-{n:04}.toy"))
            .collect();
        for path in &paths {
            std::fs::write(root.join(path), "def steady\n").unwrap();
        }
        let first = root.join(format!("{prefix}/seed-0000.toy"));
        let second = root.join(format!("{prefix}/seed-0001.toy"));
        std::fs::remove_file(&second).unwrap();
        std::fs::hard_link(&first, &second).unwrap();
        let mut writer = Writer::open(&data).unwrap().unwrap();
        let tx = writer.begin().unwrap();
        tx.conn().busy_timeout(Duration::ZERO).unwrap();
        tx.finish().unwrap();
        let mut ix = Indexer::new(
            Root::new(&root).unwrap(),
            writer,
            LockingToy {
                db: data.join("graph.db"),
                armed: AtomicBool::new(false),
                lock: Mutex::new(None),
                seed_reads: AtomicUsize::new(0),
            },
        );
        ix.sweep().unwrap();
        ix.extractor.seed_reads.store(0, Ordering::Relaxed);
        assert!(ix.writer.register_watch(&paths).unwrap());
        let bytes = paths.iter().map(String::len).sum::<usize>();
        assert!(paths.len() <= queue::MAX_PATHS && 2 * paths.len() > queue::MAX_PATHS);
        assert!(bytes <= queue::MAX_BYTES && 2 * bytes > queue::MAX_BYTES);
        drop(paths);

        let original_time = std::fs::metadata(&first).unwrap().modified().unwrap();
        std::fs::write(&first, "def edited\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&first)
            .unwrap()
            .set_modified(original_time)
            .unwrap();
        std::fs::write(root.join("trigger.toy"), "def changed_trigger\n").unwrap();
        let old = ix.writer.progress().unwrap();
        let stored = ix.writer.files().unwrap();
        ix.extractor.armed.store(true, Ordering::Relaxed);
        let (attempt, _, _) = ix.sweep_with(false, &old, &stored, false, None).unwrap();
        let blocked = matches!(ix.writer.begin(), Err(error) if error.is_busy());
        drop(ix.extractor.lock.lock().unwrap().take().unwrap());
        assert!(blocked);
        let retained = attempt.paths.iter().filter(|p| p.starts_with(&prefix));
        let count = retained.clone().count();
        let payload = retained.map(String::capacity).sum::<usize>();
        assert_eq!(
            (count, payload),
            (0, 0),
            "watch-only paths were copied into the full-walk attempt"
        );
        assert_eq!(ix.extractor.seed_reads.load(Ordering::Relaxed), 2);
        drop(ix);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn busy_promoted_stat_sweep_does_not_upgrade_watch_only_waves() {
        let id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("provemap-watch-waves-{id}"));
        let (root, data) = (base.join("root"), base.join("data"));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "stable\n").unwrap();
        std::fs::write(root.join(".gitignore"), "never/\n").unwrap();
        std::fs::write(root.join("trigger.toy"), "def initial\n").unwrap();
        for n in 0..12 {
            std::fs::write(root.join(format!("watch-{n}.toy")), "def watch\n").unwrap();
        }
        let mut w = Writer::open(&data).unwrap().unwrap();
        let tx = w.begin().unwrap();
        tx.conn().busy_timeout(Duration::ZERO).unwrap();
        tx.finish().unwrap();
        let mut ix = Indexer::new(
            Root::new(&root).unwrap(),
            w,
            LockingToy {
                db: data.join("graph.db"),
                armed: AtomicBool::new(false),
                lock: Mutex::new(None),
                seed_reads: AtomicUsize::new(0),
            },
        );
        ix.sweep().unwrap();
        for wave in 0..3 {
            let mut paths: BTreeSet<_> = (wave * 4..wave * 4 + 4)
                .map(|n| format!("watch-{n}.toy"))
                .collect();
            paths.insert(".gitignore".into()); // production watcher paths promote this attempt to a stat sweep
            assert!(ix.writer.register_watch(&paths).unwrap());
            std::fs::write(root.join("trigger.toy"), format!("def changed_{wave}\n")).unwrap();
            ix.extractor.armed.store(true, Ordering::Relaxed);
            let error = ix
                .run_attempt(
                    &[],
                    AttemptOptions {
                        watch_cut: Some(&mut || false),
                        watch_paths: true,
                        ..AttemptOptions::default()
                    },
                    &mut || true,
                )
                .unwrap_err();
            assert!(error.is_busy(), "wave {wave}: {error}");
            drop(ix.extractor.lock.lock().unwrap().take().unwrap());
            for n in 0..wave * 4 + 4 {
                let path = format!("watch-{n}.toy");
                assert_eq!(
                    ix.writer.queue_origins(&path_identity(&path)).unwrap(),
                    queue::WATCH,
                    "wave {wave}: {path} was scheduled only because of its watcher origin"
                );
            }
        }
        ix.writer.mark_watch_loss().unwrap();
        let inspection = Reader::open(&data)
            .unwrap()
            .read(|conn| Ok((queued_paths(conn)?, completion(conn)?)))
            .unwrap()
            .value;
        assert_eq!(inspection.0, [".git/HEAD", "trigger.toy"]);
        assert!(inspection.1.discovery_pending);
        drop(ix);
        std::fs::remove_dir_all(base).unwrap();
    }
}
