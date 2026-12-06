//! Full and incremental indexing (docs/architecture.md §3): read each changed file once, extract, replace its facts,
//! re-resolve the invalidated sites and commit one version.

use crate::confine::{FileRead, ReadError, Refusal, Root, check_rel, fold_case};
use crate::discover::{Admission, Hidden, Rules, ambient_source, discover, maybe_dir};
use crate::model::{Edge, FileFacts, FileRecord, Site, SiteKey, Span, Symbol, SymbolKey};
use crate::store::{self, StoredFile, Writer};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The reason `walk_inputs` gives a nested repository or worktree the walk did not enter.
const REPOSITORY: &str = "repository";

/// A language's extractor and resolver. [Extractor::extract] runs on worker threads (architecture §10).
pub trait Extractor: Sync {
    /// The language of a path, or `None` for a file indexed as a path only.
    fn language(&self, path: &str) -> Option<&'static str>;
    /// Definitions and reference sites: a pure function of the language, the root-relative path and the text
    /// (architecture §3 step 4).
    fn extract(&self, language: &str, path: &str, text: &str) -> (Vec<Symbol>, Vec<Site>);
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
    fn packages(&self, _root: &Root, _rel: &str, _hidden: Hidden) -> Option<serde_json::Value> {
        None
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
pub fn look(root: &Root, rules: &mut Rules<'_>, rel: &str) -> Result<Look, std::io::Error> {
    // decide on the name the directories store, as the walk does (ignore patterns are case-sensitive)
    let disk = root.disk_rel(rel);
    let rel = disk.as_deref().unwrap_or(rel);
    match rules.admit(rel) {
        Admission::Admitted => {}
        Admission::Ignored => return Ok(Look::Ignored),
        Admission::Skipped(r) => return Ok(Look::Skipped(r.as_str())),
    }
    match root.read(rel) {
        Ok(f) => {
            if f.rel != rel {
                match rules.admit(&f.rel) {
                    Admission::Admitted => {}
                    Admission::Ignored => return Ok(Look::Ignored),
                    Admission::Skipped(r) => return Ok(Look::Skipped(r.as_str())),
                }
            }
            if is_binary(&f.bytes) {
                Ok(Look::Binary {
                    size: f.size,
                    mtime_ns: f.mtime_ns,
                })
            } else {
                Ok(Look::Present(f))
            }
        }
        Err(ReadError::Refused(Refusal::Missing | Refusal::NotAFile)) => Ok(Look::Absent),
        Err(ReadError::Refused(r)) => Ok(Look::Skipped(r.as_str())),
        Err(ReadError::Io(e)) => Err(e),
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
    packages: Option<(Vec<(String, Hidden)>, Packages)>,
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

type Changes = BTreeMap<String, Option<FileFacts>>;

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

    pub fn writer(&mut self) -> &mut Writer {
        &mut self.writer
    }

    /// A full stat sweep: files whose size or modification time differ from the index, or from the read that last found
    /// a file unchanged or binary, are read and hashed; files no longer discovered are removed. On an empty graph this is the full build.
    pub fn sweep(&mut self) -> store::Result<Report> {
        self.sweep_with(false)
    }

    /// A sweep that hashes every file, as after a git `HEAD` change (architecture §3 step 2).
    pub fn rehash(&mut self) -> store::Result<Report> {
        self.sweep_with(true)
    }

    /// The git `HEAD` of the root's repository as `.git/HEAD` holds it, stored with each version (§4).
    // shortcut: a worktree's `.git` file (`gitdir:`) is not followed, so its HEAD is None; follow it under the
    // git-metadata rules of §3 when worktrees are indexed.
    pub fn head(&self) -> Option<String> {
        let f = self.root.read(".git/HEAD").ok()?;
        Some(String::from_utf8_lossy(&f.bytes).trim().to_string())
    }

    fn sweep_with(&mut self, hash_every: bool) -> store::Result<Report> {
        let stored = self.writer.files()?;
        // the HEAD this sweep hashes against is read first: a HEAD that changes while it runs still owes a rehash
        let head = (hash_every || stored.is_empty()).then(|| self.head());
        let (entries, walk_skipped, hidden) = discover(&self.root)?;
        let mut skipped: Vec<(String, String)> = walk_skipped
            .into_iter()
            .map(|(p, r)| (p, r.as_str().to_string()))
            .collect();
        let mut changes = Changes::new();
        let mut seen = BTreeSet::new();
        let mut rules = Rules::new(&self.root);
        let mut linked = Vec::new();
        let mut reads = Reads::default();
        // what earlier reads found of files they did not index again, kept for the files this walk still finds
        let last = std::mem::take(&mut self.read_stats);
        let mut stats = HashMap::new();
        for entry in &entries {
            seen.insert(entry.rel.clone());
            let indexed = stored.get(&entry.rel);
            let same = |size: u64, mtime_ns: i64| size == entry.size && mtime_ns == entry.mtime_ns;
            if !hash_every {
                if indexed.is_some_and(|s| same(s.size, s.mtime_ns)) {
                    continue;
                }
                if let Some(r) = last.get(&entry.rel).filter(|r| {
                    same(r.size, r.mtime_ns) && r.hash.as_ref() == indexed.map(|s| &s.hash)
                }) {
                    if r.hash.is_none() {
                        skipped.push((entry.rel.clone(), "binary".to_string()));
                    }
                    stats.insert(entry.rel.clone(), r.clone());
                    continue;
                }
            }
            linked.extend(self.consider(
                &mut rules,
                &entry.rel,
                &stored,
                &mut changes,
                &mut skipped,
                &mut reads,
                &mut stats,
            )?);
        }
        for rel in &linked {
            self.consider(
                &mut rules,
                rel,
                &stored,
                &mut changes,
                &mut skipped,
                &mut reads,
                &mut stats,
            )?;
        }
        self.extract_reads(reads, &mut changes);
        self.read_stats = stats;
        for rel in stored.keys().filter(|r| !seen.contains(*r)) {
            changes.entry(rel.clone()).or_insert(None);
        }
        // nested repositories hide what tsc may still find, as skipped directories do
        let probed: Vec<(String, String)> = skipped
            .iter()
            .cloned()
            .chain(
                hidden
                    .iter()
                    .filter(|(_, h)| *h == Hidden::Repository)
                    .map(|(r, _)| (r.clone(), REPOSITORY.to_string())),
            )
            .collect();
        // the ancestors' `node_modules` (architecture §3), looked for at every sweep: which exist is cheap to see
        let mut ancestors: BTreeMap<String, Root> = BTreeMap::new();
        let mut dirs = hidden;
        // a TypeScript or JavaScript file skipped when read (binary, say) may declare an ambient module (§7)
        let known: BTreeSet<&str> = dirs.iter().map(|(d, _)| d.as_str()).collect();
        let late: Vec<(String, Hidden)> = skipped
            .iter()
            .filter(|(p, why)| {
                ambient_source(p)
                    && ![
                        Refusal::ReparsePoint.as_str(),
                        Refusal::Placeholder.as_str(),
                    ]
                    .contains(&why.as_str())
                    && !known.contains(p.as_str())
            })
            .map(|(p, _)| (p.clone(), Hidden::Ignored(false)))
            .collect();
        dirs.extend(late);
        dirs.sort();
        for (key, open) in self.root.ancestor_packages() {
            dirs.push((key.clone(), Hidden::Packages(open.is_some())));
            ancestors.extend(open.map(|r| (key, r)));
        }
        let packages = match self.packages.take() {
            Some((d, p)) if d == dirs => p,
            _ => dirs
                .iter()
                .filter_map(|(d, h)| {
                    let v = match ancestors.get(d) {
                        Some(r) => self.extractor.packages(r, "", *h),
                        None => self.extractor.packages(&self.root, d, *h),
                    }?;
                    Some((d.clone(), v))
                })
                .collect(),
        };
        let inputs = self.walk_inputs(None, &probed, Some(&packages))?;
        self.packages = Some((dirs, packages));
        // a version records the HEAD of the last sweep that hashed every file (a rehash, or the first full build), so a
        // HEAD that differs from it still owes a rehash
        self.apply(changes, skipped, head, inputs)
    }

    /// The walk's own inputs to resolution (architecture §3) as the JSON text of `meta` `walk_inputs`: the skipped
    /// paths resolution may probe (`skipped`: [Extractor::walk_input]s, and the linked, placeholder and nested
    /// repository entries that may be directories), what [Extractor::packages] read from each `node_modules`
    /// directory (`packages`, by path; absent when there is none), and the text of `.git/info/exclude` (`exclude`: `null` when it
    /// cannot be read or is past 64 KiB, absent when none applies). `scope`: the paths an update re-examined, the
    /// others keeping their state; `None` for a sweep, which also re-reads `.git/info/exclude` (whose change is a
    /// sweep).
    fn walk_inputs(
        &self,
        scope: Option<&[String]>,
        skipped: &[(String, String)],
        packages: Option<&Packages>,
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
        let mut paths: BTreeSet<String> = match scope {
            None => BTreeSet::new(),
            Some(scope) => old["skipped"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str())
                .filter(|p| !scope.iter().any(|s| same(s, p)))
                .map(String::from)
                .collect(),
        };
        paths.extend(
            skipped
                .iter()
                .filter(|(p, why)| {
                    check_rel(p).is_ok()
                        && (self.extractor.walk_input(p)
                            || [
                                Refusal::ReparsePoint.as_str(),
                                Refusal::Placeholder.as_str(),
                                REPOSITORY,
                            ]
                            .contains(&why.as_str()))
                })
                .map(|(p, _)| p.clone()),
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
            // as the walk reads it (discover::Rules): only when `.git/info` exists
            None if !self.root.exists(".git/info").unwrap_or(false) => None,
            None => match self.root.read(".git/info/exclude") {
                Ok(f) if f.bytes.len() <= 64 << 10 => {
                    Some(String::from_utf8_lossy(&f.bytes).into_owned().into())
                }
                Err(ReadError::Refused(Refusal::Missing)) => None,
                _ => Some(serde_json::Value::Null),
            },
        };
        if let Some(e) = exclude {
            inputs["exclude"] = e;
        }
        Ok(inputs.to_string())
    }

    /// Re-reads the paths a watcher named (absolute, or relative to the root). A directory, a path with indexed files
    /// below it, or an ignore file turns into a sweep.
    pub fn update(&mut self, paths: &[String]) -> store::Result<Report> {
        let stored = self.writer.files()?;
        let mut rels = Vec::new();
        let mut skipped = Vec::new();
        for p in paths {
            match self.root.to_rel(p) {
                Ok(rel) => rels.push(rel),
                Err(r) => skipped.push((p.clone(), r.as_str().to_string())),
            }
        }
        // indexed paths as the file system compares them, for "has indexed files below it"
        let keys: BTreeSet<String> = stored
            .keys()
            .map(|k| {
                if cfg!(windows) {
                    fold_case(k)
                } else {
                    k.clone()
                }
            })
            .collect();
        // a change under `node_modules`, under another entry the walk did not read, to an ignored TypeScript file or
        // directory, or to a link (or under an 8.3 alias that no longer resolves) is read by a sweep
        // what the last sweep recorded; a link counts itself, not what lies behind it (read where it points, or unknown)
        let unread: Vec<(String, bool)> = self
            .packages
            .iter()
            .flat_map(|(d, p)| {
                d.iter()
                    .filter(|(k, _)| p.contains_key(k))
                    .map(|(k, h)| (fold_case(k), !matches!(h, Hidden::Link(_))))
            })
            .collect();
        let mut admit = Rules::new(&self.root);
        let packages = rels.iter().any(|rel| {
            let long = if rel.contains('~') {
                self.root.disk_rel(rel)
            } else {
                Some(rel.clone())
            };
            long.is_none_or(|l| {
                let folded = fold_case(&l);
                folded.split('/').any(|p| p == "NODE_MODULES")
                    || unread.iter().any(|(k, below)| {
                        folded
                            .strip_prefix(k.as_str())
                            .is_some_and(|r| r.is_empty() || (*below && r.starts_with('/')))
                    })
                    // a link that matters, once its parents are known not to be links
                    || (l.rsplit_once('/').is_none_or(|(p, _)| self.root.is_dir(p).unwrap_or(false))
                        && self.root.entry_refusal(&l).is_some()
                        && std::fs::symlink_metadata(self.root.path().join(&l)).is_ok_and(|m| {
                            let link = Hidden::Link(maybe_dir(&m));
                            self.extractor.packages(&self.root, &l, link).is_some()
                        }))
                    || (admit.admit(&l) == Admission::Ignored
                        && (ambient_source(&l) || self.root.is_dir(&l).unwrap_or(false)))
            })
        });
        if packages {
            self.packages_changed();
        }
        let sweep = packages
            || rels.iter().any(|rel| {
                // an 8.3 alias is resolved first; one that no longer resolves may have named an ignore file
                let Some(long) = (if rel.contains('~') {
                    self.root.disk_rel(rel)
                } else {
                    Some(rel.clone())
                }) else {
                    return true;
                };
                let folded = fold_case(&long);
                let below = if cfg!(windows) {
                    format!("{folded}/")
                } else {
                    format!("{long}/")
                };
                // ignore files and repository boundaries (the root's .git, nested repositories and worktrees)
                folded.split('/').any(|p| p == ".GIT")
                    || folded.rsplit('/').next() == Some(".GITIGNORE")
                    || self.root.is_dir(rel).unwrap_or(false)
                    || keys
                        .range(below.clone()..)
                        .next()
                        .is_some_and(|k| k.starts_with(&below))
            });
        if sweep {
            let mut report = self.sweep()?;
            report.skipped.extend(skipped);
            return Ok(report);
        }
        let mut changes = Changes::new();
        let mut rules = Rules::new(&self.root);
        let mut linked = Vec::new();
        let mut reads = Reads::default();
        let mut stats = std::mem::take(&mut self.read_stats);
        for rel in &rels {
            linked.extend(self.consider(
                &mut rules,
                rel,
                &stored,
                &mut changes,
                &mut skipped,
                &mut reads,
                &mut stats,
            )?);
        }
        for rel in &linked {
            self.consider(
                &mut rules,
                rel,
                &stored,
                &mut changes,
                &mut skipped,
                &mut reads,
                &mut stats,
            )?;
        }
        self.extract_reads(reads, &mut changes);
        self.read_stats = stats;
        // a TypeScript or JavaScript file skipped (too large, say) may declare an ambient module: a sweep scans it (§7)
        if skipped.iter().any(|(p, _)| ambient_source(p)) {
            self.packages_changed();
            let mut report = self.sweep()?;
            skipped.retain(|s| !report.skipped.contains(s));
            report.skipped.extend(skipped);
            return Ok(report);
        }
        let scope: Vec<String> = rels
            .iter()
            .filter_map(|r| self.root.disk_rel(r))
            .chain(rels.iter().cloned())
            .chain(linked)
            .collect();
        let inputs = self.walk_inputs(Some(&scope), &skipped, None)?;
        self.apply(changes, skipped, None, inputs)
    }

    #[allow(clippy::too_many_arguments)]
    fn consider(
        &self,
        rules: &mut Rules<'_>,
        rel: &str,
        stored: &BTreeMap<String, StoredFile>,
        changes: &mut Changes,
        skipped: &mut Vec<(String, String)>,
        reads: &mut Reads,
        stats: &mut HashMap<String, ReadStat>,
    ) -> store::Result<Vec<String>> {
        let disk = self.root.disk_rel(rel);
        let rel = disk.as_deref().unwrap_or(rel);
        // a record describes the latest read only: the arms below that find the file unchanged or binary add it again
        stats.remove(rel);
        let remove = |path: &str, changes: &mut Changes| {
            if stored.contains_key(path) {
                changes.entry(path.to_string()).or_insert(None);
            }
        };
        // on Windows a path names every indexed path that differs from it only in case
        let remove_spellings = |path: &str, changes: &mut Changes| {
            remove(path, changes);
            if cfg!(windows) {
                let folded = fold_case(path);
                for other in stored.keys().filter(|k| fold_case(k) == folded) {
                    remove(other, changes);
                }
            }
        };
        match look(&self.root, rules, rel)? {
            Look::Present(f) => {
                if f.rel != rel {
                    remove(rel, changes);
                }
                if cfg!(windows) {
                    // the file system ignores case: an indexed path differing only in case is the same file
                    let folded = crate::confine::fold_case(&f.rel);
                    for other in stored
                        .keys()
                        .filter(|k| **k != f.rel && crate::confine::fold_case(k) == folded)
                    {
                        remove(other, changes);
                    }
                }
                // a hard link's other names changed too, while their directory entries (and the watcher) saw nothing;
                // the caller considers them
                let linked = if f.links > 1 {
                    self.root.other_names(&f.rel)
                } else {
                    vec![]
                };
                let h = hash(&f.bytes);
                if stored.get(&f.rel).is_some_and(|s| s.hash == h) {
                    let stat = ReadStat {
                        size: f.size,
                        mtime_ns: f.mtime_ns,
                        hash: Some(h),
                    };
                    stats.insert(f.rel, stat);
                    return Ok(linked);
                }
                stats.remove(&f.rel);
                reads.bytes += f.bytes.len();
                reads.files.push((f, h));
                if reads.bytes >= self.batch_bytes {
                    self.extract_reads(std::mem::take(reads), changes);
                }
                return Ok(linked);
            }
            Look::Absent => remove_spellings(rel, changes),
            Look::Ignored => {
                remove_spellings(rel, changes);
                // a hard link's admitted names changed too
                return Ok(self.root.other_names(rel));
            }
            Look::Binary { size, mtime_ns } => {
                let stat = ReadStat {
                    size,
                    mtime_ns,
                    hash: None,
                };
                stats.insert(rel.to_string(), stat);
                skipped.push((rel.to_string(), "binary".to_string()));
                remove_spellings(rel, changes);
                return Ok(self.root.other_names(rel));
            }
            Look::Skipped(reason) => {
                skipped.push((rel.to_string(), reason.to_string()));
                remove_spellings(rel, changes);
                // a hard link's other names now hold the same binary or too-large content
                return Ok(self.root.other_names(rel));
            }
        }
        Ok(vec![])
    }

    /// Extracts the files read, on the worker threads, and records their facts as changes (in read order, so a path
    /// read twice keeps its last read, whichever batch holds it).
    fn extract_reads(&self, reads: Reads, changes: &mut Changes) {
        use rayon::prelude::*;
        let extractor = &self.extractor;
        let all: Vec<FileFacts> = match &self.workers {
            Some(pool) => pool.install(|| {
                reads
                    .files
                    .into_par_iter()
                    .map(|(f, h)| Self::facts(extractor, f, h))
                    .collect()
            }),
            None => reads
                .files
                .into_iter()
                .map(|(f, h)| Self::facts(extractor, f, h))
                .collect(),
        };
        for facts in all {
            changes.insert(facts.file.path.clone(), Some(facts));
        }
    }

    fn facts(extractor: &E, f: FileRead, hash: String) -> FileFacts {
        let language = extractor.language(&f.rel);
        let (encoding, parse_status, symbols, sites) = match decode(&f.bytes) {
            Decoded::Text { text, encoding } => {
                let (symbols, sites) = language
                    .map(|l| extractor.extract(l, &f.rel, &text))
                    .unwrap_or_default();
                (encoding, "ok", symbols, sites)
            }
            Decoded::Unsupported => ("unknown", "unsupported_encoding", vec![], vec![]),
        };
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

    fn apply(
        &mut self,
        changes: Changes,
        mut skipped: Vec<(String, String)>,
        head: Option<Option<String>>,
        inputs: String,
    ) -> store::Result<Report> {
        skipped.sort();
        skipped.dedup();
        let new_inputs = self.writer.meta("walk_inputs")?.as_deref() != Some(inputs.as_str());
        // a new HEAD to record commits even without a file change
        let new_head = match &head {
            Some(h) => self.writer.head()? != *h,
            None => false,
        };
        if changes.is_empty() && !new_head && !new_inputs {
            return Ok(Report {
                version: None,
                changed: vec![],
                skipped,
                resolved: 0,
            });
        }
        let rules = self.invalidation;
        let paths: Vec<String> = changes.keys().cloned().collect();
        let mut tx = self.writer.begin()?;
        if let Some(h) = &head {
            tx.set_head(h.as_deref())?;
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
                Some(facts) => tx.replace_file(facts)?,
                None => tx.remove_file(path)?,
            }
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
        if rules.inputs && (new_inputs || paths.iter().any(|p| self.extractor.resolution_input(p)))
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
        let mut edges = Vec::with_capacity(sites.len());
        for site in sites.values() {
            edges.push(self.extractor.resolve(tx.conn(), site)?);
        }
        for edge in &edges {
            tx.set_edge(edge)?;
        }
        let version = tx.commit()?;
        Ok(Report {
            version: Some(version),
            changed: paths,
            skipped,
            resolved: edges.len(),
        })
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
