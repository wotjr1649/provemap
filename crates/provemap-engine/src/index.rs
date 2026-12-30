//! Full and incremental indexing (docs/architecture.md §3): read each changed file once, extract, replace its facts,
//! re-resolve the invalidated sites and commit one version.

use crate::confine::{FileRead, ReadError, Refusal, Root, check_rel, fold_case};
use crate::discover::{
    Admission, Hidden, Rules, ambient_source, build_evidence, discover_with_rules, maybe_dir,
};
use crate::model::{
    Anchor, Edge, EdgeKind, FileFacts, FileRecord, Reason, Site, SiteKey, Span, Status, Symbol,
    SymbolKey,
};
use crate::role;
use crate::store::{
    self, FailedInputs, HEAD_PATH, InputFailure, Progress, RehashOwed, StoreError, StoredFile,
    Writer,
};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Weak};

/// The reason `walk_inputs` gives a nested repository or worktree the walk did not enter.
const REPOSITORY: &str = "repository";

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

/// Whether a path is owned by another partition than the resolver's own: a pure function of the path
/// ([Extractor::language] of the other members).
pub type Foreign = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The facts produced by one pass over a decoded file.
#[derive(Default)]
pub struct Extracted {
    pub symbols: Vec<Symbol>,
    pub sites: Vec<Site>,
    pub anchors: Vec<Anchor>,
    /// Ranges that hold test code only (see [FileRecord::test_spans]).
    pub test_spans: Vec<Span>,
}

/// A private module, so that no other crate can name [Pass]: it has no public constructor and no `Default` either.
mod pass {
    /// What resolvers keep from one site to the next. The indexer makes one for the resolve loop of an update and drops
    /// it when that loop ends: the loop writes nothing a resolver reads, and no later state of the graph meets what was
    /// kept.
    pub struct Pass {
        pub(crate) rust_files: crate::rust::resolve::FileContexts,
    }

    impl Pass {
        pub(crate) fn new() -> Pass {
            Pass {
                rust_files: Default::default(),
            }
        }
    }
}
pub(crate) use pass::Pass;

mod initial_selection {
    /// Only the engine can opt a dispatcher into the initial site selection.
    pub struct BuiltIns;
}

/// A language's extractor and resolver. [Extractor::extract] runs on worker threads (architecture §10).
pub trait Extractor: Sync {
    /// The partition this extractor owns: the language id its `files`, `symbols` and `sites` rows carry (architecture §5).
    fn name(&self) -> &'static str;
    /// The partition that owns a path, or `None` for a file indexed as a path only.
    fn owner(&self, path: &str) -> Option<&'static str> {
        self.language(path).map(|_| self.name())
    }
    /// The tier of the language this extractor owns (2: extracted and resolved; 1: extracted only, never `resolved`).
    fn tier(&self) -> u8 {
        2
    }
    /// Whether a path another partition owns is one this extractor's proofs read as an ordinary file and whose changes reach it
    /// (tier-1 adapter contract §3, JavaScript ownership transition, step 3). Default: no.
    fn shares(&self, _path: &str) -> bool {
        false
    }
    /// The dialect of a path inside this extractor's language (`tsx`, `cargo`, `json`...), or `None` for a file it does not
    /// own. It selects the extraction in [Extractor::extract] and is not stored.
    fn language(&self, path: &str) -> Option<&'static str>;
    /// Definitions and reference sites: a pure function of the language, the root-relative path and the text
    /// (architecture §3 step 4).
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction;
    fn extract_all(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> Result<Extracted, ExtractionError> {
        self.extract(language, path, text)
            .map(|(symbols, sites)| Extracted {
                symbols,
                sites,
                ..Extracted::default()
            })
    }
    /// Discard resolution caches after the transaction whose facts populated them rolls back.
    fn reset_resolution_cache(&self) {}
    /// The edge of one site, from the graph as it is inside the write transaction.
    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge>;
    /// [Extractor::resolve] as a member of a [Dispatch]: `foreign` says which paths another partition owns. A resolver whose
    /// proofs read which paths exist treats such a path as unknown (it may exist), never as present or absent, so that a
    /// file of another language cannot change its answer.
    fn resolve_in(
        &self,
        conn: &Connection,
        site: &SiteRow,
        _foreign: &Foreign,
    ) -> store::Result<Edge> {
        self.resolve(conn, site)
    }
    /// A conditional site stays in the graph when its rule currently emits no edge.
    fn resolve_site(
        &self,
        conn: &Connection,
        site: &SiteRow,
        foreign: Option<&Foreign>,
    ) -> store::Result<Option<Edge>> {
        match foreign {
            Some(other) => self.resolve_in(conn, site, other),
            None => self.resolve(conn, site),
        }
        .map(Some)
    }
    /// [Extractor::resolve_site] as the indexer asks it, with what it keeps for its resolve loop. Only this crate can
    /// name or make a [Pass], so only its own extractors use one; by default it is left aside and
    /// [Extractor::resolve_site], with any override of it, answers.
    #[doc(hidden)]
    fn resolve_site_in_pass(
        &self,
        conn: &Connection,
        site: &SiteRow,
        foreign: Option<&Foreign>,
        _pass: &mut Pass,
    ) -> store::Result<Option<Edge>> {
        self.resolve_site(conn, site, foreign)
    }
    /// Rewrites what in one file's symbol rows moves with the text although it names the same thing (a byte offset), so
    /// that rule 2 compares meaning, not positions. `symbols` holds every row of the file with its name start.
    fn comparable(&self, _symbols: &mut [(u32, SymbolKey, SymbolRow)]) {}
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
    /// [Extractor::importers] as a member of a [Dispatch]: `foreign` as in [Extractor::resolve_in].
    fn importers_in(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
        _foreign: &Foreign,
    ) -> store::Result<Reach> {
        self.importers(conn, changed, files)
    }
    /// The changes of the partition some site of another file can see, for rule 2, and those of them another file can
    /// reach through an import, for rule 3. `before` and `after` hold every symbol row of the changed files.
    fn seen<'a>(
        &self,
        changed: Vec<SymbolChange<'a>>,
        _before: &SymbolRows,
        _after: &SymbolRows,
    ) -> (Vec<SymbolChange<'a>>, Vec<SymbolChange<'a>>) {
        (changed.clone(), changed)
    }
    /// The paths other partitions of a [Dispatch] own, as one member sees them.
    fn foreign_of(&self, _member: &str) -> Option<&Foreign> {
        None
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
    /// The members of a composite extractor ([Dispatch]), each owning one partition; empty for a single language.
    fn members(&self) -> Vec<&dyn Extractor> {
        vec![]
    }
    #[doc(hidden)]
    fn built_in_initial_selection(&self, _: initial_selection::BuiltIns) -> bool {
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

/// Sites a rule adds: every site, or the sites whose name or a segment of whose qualifier is one of some names, and
/// those of some files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    pub every: bool,
    pub names: BTreeSet<String>,
    pub files: BTreeSet<String>,
}

impl Reach {
    pub fn add(&mut self, other: Reach) {
        self.every |= other.every;
        self.names.extend(other.names);
        self.files.extend(other.files);
    }
}

/// The partitions of an extractor: its members, or itself.
fn members_of<E: Extractor>(extractor: &E) -> Vec<&dyn Extractor> {
    let members = extractor.members();
    if members.is_empty() {
        vec![extractor]
    } else {
        members
    }
}

/// The extractors of one graph, one per partition (language): mixed indexing. A path belongs to the first member, by
/// name, that claims it. Extraction and resolution of sites go to their owner. Invalidation also follows the
/// inputs each partition reads. Constructing a `Dispatch` turns mixed indexing on; the indexer records the member
/// names as `meta.partitions` and refuses a graph built by another set.
pub struct Dispatch {
    members: Vec<Arc<dyn Extractor + Send>>,
    /// Per member, in the same order: the paths the other members own.
    foreign: Vec<Foreign>,
    built_ins: bool,
}

impl Dispatch {
    /// Fixed owners precede Markdown, then members are ordered by name; two members of one name are a programming error.
    pub fn new(mut members: Vec<Box<dyn Extractor + Send>>) -> Dispatch {
        members.sort_by_key(|m| (m.name() == "markdown", m.name()));
        assert!(
            members.windows(2).all(|w| w[0].name() != w[1].name()),
            "two members own the same partition"
        );
        let members: Vec<Arc<dyn Extractor + Send>> = members.into_iter().map(Arc::from).collect();
        // a member caches its resolver state, which holds its predicate: the predicate must not own the members back
        let all: Arc<Vec<Weak<dyn Extractor + Send>>> =
            Arc::new(members.iter().map(Arc::downgrade).collect());
        let foreign = members
            .iter()
            .map(|m| {
                let (all, me) = (all.clone(), m.name());
                Arc::new(move |p: &str| {
                    // a path another member owns is foreign to this one unless this one shares it: it reads that path as an ordinary file
                    all.iter()
                        .find_map(|w| w.upgrade().filter(|m| m.language(p).is_some()))
                        .is_some_and(|m| m.name() != me)
                        && !all
                            .iter()
                            .filter_map(|w| w.upgrade())
                            .any(|m| m.name() == me && m.shares(p))
                }) as Foreign
            })
            .collect();
        Dispatch {
            members,
            foreign,
            built_ins: false,
        }
    }

    /// The product's fixed extractors. A caller's dispatch may have invalidation hooks with side effects.
    pub(crate) fn built_ins(members: Vec<Box<dyn Extractor + Send>>) -> Dispatch {
        let mut dispatch = Self::new(members);
        dispatch.built_ins = true;
        dispatch
    }

    fn owner_member(&self, path: &str) -> Option<&(dyn Extractor + Send)> {
        self.members
            .iter()
            .find(|m| m.language(path).is_some())
            .map(|m| &**m)
    }

    /// The member that owns a site's file, with the paths the others own.
    fn partition_of(&self, path: &str) -> store::Result<(&(dyn Extractor + Send), &Foreign)> {
        self.members
            .iter()
            .zip(&self.foreign)
            .find(|(m, _)| m.language(path).is_some())
            .map(|(m, foreign)| (&**m, foreign))
            .ok_or_else(|| {
                StoreError::Invalid(format!("no partition owns the file of the site in {path}"))
            })
    }
}

/// The changes and files of one partition: the symbol changes of files it owns or shares ([Extractor::shares], when `shares` is on),
/// and the files it owns or shares or that no partition owns (a path-only file may be what a module specifier names).
fn partition_scope<'a>(
    owner: &dyn Fn(&str) -> Option<&'static str>,
    member: &dyn Extractor,
    shares: bool,
    changed: &[SymbolChange<'a>],
    files: &[String],
) -> (Vec<SymbolChange<'a>>, Vec<String>) {
    let name = member.name();
    let shared = |p: &str| shares && member.shares(p);
    (
        changed
            .iter()
            .filter(|c| owner(&c.key.path) == Some(name) || shared(&c.key.path))
            .map(|c| SymbolChange {
                key: c.key,
                before: c.before,
                after: c.after,
            })
            .collect(),
        files
            .iter()
            .filter(|f| owner(f).is_none_or(|o| o == name) || shared(f))
            .cloned()
            .collect(),
    )
}

impl Extractor for Dispatch {
    fn name(&self) -> &'static str {
        "dispatch"
    }
    fn built_in_initial_selection(&self, _: initial_selection::BuiltIns) -> bool {
        self.built_ins
    }
    fn owner(&self, path: &str) -> Option<&'static str> {
        self.owner_member(path).and_then(|m| m.owner(path))
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        self.owner_member(path).and_then(|m| m.language(path))
    }
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        match self.owner_member(path) {
            Some(m) => m.extract(language, path, text),
            None => Ok((vec![], vec![])),
        }
    }
    fn extract_all(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> Result<Extracted, ExtractionError> {
        match self.owner_member(path) {
            Some(m) => m.extract_all(language, path, text),
            None => Ok(Extracted::default()),
        }
    }
    fn reset_resolution_cache(&self) {
        for m in &self.members {
            m.reset_resolution_cache();
        }
    }
    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        self.resolve_site(conn, site, None)?
            .ok_or_else(|| StoreError::Invalid("inactive site has no edge".into()))
    }
    fn resolve_site(
        &self,
        conn: &Connection,
        site: &SiteRow,
        _: Option<&Foreign>,
    ) -> store::Result<Option<Edge>> {
        let (m, foreign) = self.partition_of(&site.key.path)?;
        m.resolve_site(conn, site, Some(foreign))
    }
    fn resolve_site_in_pass(
        &self,
        conn: &Connection,
        site: &SiteRow,
        _: Option<&Foreign>,
        pass: &mut Pass,
    ) -> store::Result<Option<Edge>> {
        let (m, foreign) = self.partition_of(&site.key.path)?;
        m.resolve_site_in_pass(conn, site, Some(foreign), pass)
    }
    fn comparable(&self, symbols: &mut [(u32, SymbolKey, SymbolRow)]) {
        if let Some(m) = symbols.first().and_then(|s| self.owner_member(&s.1.path)) {
            m.comparable(symbols);
        }
    }
    fn importers(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<Reach> {
        let mut reach = Reach::default();
        for m in &self.members {
            let (c, f) = partition_scope(&|p| self.owner(p), &**m, true, changed, files);
            reach.add(m.importers(conn, &c, &f)?);
        }
        Ok(reach)
    }
    fn resolution_input(&self, path: &str) -> bool {
        self.owner_member(path)
            .is_some_and(|m| m.resolution_input(path))
    }
    fn walk_input(&self, path: &str) -> bool {
        self.members.iter().any(|m| m.walk_input(path))
    }
    /// An object keyed by member, each member's scan under its own name; `None` when no member needs the entry.
    fn packages(
        &self,
        root: &Root,
        rel: &str,
        hidden: Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        let mut out = serde_json::Map::new();
        for m in &self.members {
            if let Some(v) = m.packages(root, rel, hidden)? {
                out.insert(m.name().to_string(), v);
            }
        }
        Ok((!out.is_empty()).then(|| serde_json::Value::Object(out)))
    }
    /// True when any member's is: ancestor `node_modules` directories are scanned for all of them, and each member
    /// reads its own part of the result.
    fn ancestor_packages(&self) -> bool {
        self.members.iter().any(|m| m.ancestor_packages())
    }
    fn members(&self) -> Vec<&dyn Extractor> {
        self.members
            .iter()
            .map(|m| &**m as &dyn Extractor)
            .collect()
    }
    fn foreign_of(&self, member: &str) -> Option<&Foreign> {
        self.members
            .iter()
            .zip(&self.foreign)
            .find(|(m, _)| m.name() == member)
            .map(|(_, f)| f)
    }
    fn path_dependents(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<Reach> {
        let mut reach = Reach::default();
        for m in &self.members {
            let (c, f) = partition_scope(&|p| self.owner(p), &**m, true, changed, files);
            reach.add(m.path_dependents(conn, &c, &f)?);
        }
        Ok(reach)
    }
}

/// The symbols of the changed files, with what rule 2 compares.
pub type SymbolRows = BTreeMap<SymbolKey, SymbolRow>;

/// A symbol key that was added (no `before`), removed (no `after`) or changed, with what rule 2 compares.
#[derive(Clone, Copy)]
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
    /// Step 3 of the JavaScript transition: a partition is reached by the changes of the paths it shares ([Extractor::shares]) as by
    /// those it owns (the scope filter, and so the name set).
    pub shares: bool,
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
            shares: true,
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
    /// The same count by the partition that owns the site's file; the sum is `resolved`.
    pub resolved_by_partition: BTreeMap<String, usize>,
    pub discovery_pending: bool,
    pub failed_inputs: FailedInputs,
    pub rehash_owed: Option<RehashOwed>,
    pub checkpoint_deferred: bool,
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

/// How many leading bytes are searched for a NUL byte (`binary`).
pub(crate) const BINARY_PROBE_BYTES: usize = 8192;

/// A NUL byte in the first 8 KiB, unless the file starts with a UTF-16 byte order mark.
pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    !(bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]))
        && bytes[..bytes
            .len()
            .min(crate::settings::get().graph.inputs.binary_probe_bytes)]
            .contains(&0)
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

/// The order a sweep takes discovered entries in; a development knob (S4-7): the graph must not depend on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Enumeration {
    #[default]
    Sorted,
    Reversed,
}

/// The single writer's indexer for one root.
pub struct Indexer<E: Extractor> {
    root: Root,
    writer: Writer,
    extractor: E,
    pub invalidation: Invalidation,
    /// Development knob, not a product setting (S4-7): the order a sweep takes the discovered entries in.
    pub enumeration: Enumeration,
    /// Development knob, not a product setting (S4-7): the number of extraction threads (`Some(1)` extracts on the
    /// calling thread); `None` is the default pool.
    pub workers: Option<usize>,
    /// The last sweep's `node_modules` directories and what [Extractor::packages] read from them, kept until a change
    /// under one is reported ([Indexer::packages_changed]) or the set of directories changes.
    packages: Option<PackageScans>,
    /// The worker threads that parse and extract (architecture §10); `None` when they could not be started, and files
    /// are then extracted on the calling thread.
    pool: Option<rayon::ThreadPool>,
    /// A sweep or update extracts what it has read once that holds this many bytes, so it never holds more file bytes
    /// than this plus one file (O-6); 64 MiB.
    pub batch_bytes: usize,
    /// Files read but not indexed again, by path, with what that read found: a sweep reads them again only when the
    /// walk shows another size or modification time (H1), as it does for indexed files. Kept in memory only, so a new
    /// writer reads them once more.
    read_stats: HashMap<String, ReadStat>,
    discovery_observed: bool,
    checkpoint_owed: Option<u64>,
    /// The stored rows have been checked against the stored partition set (once per Indexer, on its first attempt).
    rows_checked: bool,
}

/// A binary file a read found: it has no row to hold its size and time.
#[derive(Clone)]
struct ReadStat {
    size: u64,
    mtime_ns: i64,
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
/// Rows whose file was read and found as indexed under another size or write time, with the ones of that read.
type Restats = Vec<(String, u64, i64)>;

#[derive(Default)]
struct Attempt {
    changes: Changes,
    skipped: Vec<(String, String)>,
    reads: Reads,
    stats: HashMap<String, ReadStat>,
    restats: Restats,
    paths: BTreeSet<String>,
    failed: FailedInputs,
    spellings: BTreeMap<String, Vec<String>>,
    tracked_unknown: bool,
}

impl Attempt {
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
            .clamp(1, crate::settings::get().workers.max_threads);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(crate::settings::get().workers.stack_bytes)
            .thread_name(|i| format!("provemap-extract-{i}"))
            .build()
            .ok();
        Indexer {
            root,
            writer,
            extractor,
            invalidation: Invalidation::default(),
            enumeration: Enumeration::default(),
            workers: None,
            packages: None,
            pool,
            batch_bytes: crate::settings::get().workers.read_batch_bytes,
            read_stats: HashMap::new(),
            discovery_observed: false,
            checkpoint_owed: None,
            rows_checked: false,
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

    /// The partitions of this graph: the members of a [Dispatch], or the one extractor.
    fn members(&self) -> Vec<&dyn Extractor> {
        members_of(&self.extractor)
    }

    /// The members and their tiers as the JSON text of `meta` `partitions`: an object from name to tier, sorted by name
    /// (S5-3). A changed set or a changed tier is another graph.
    fn partition_names(&self) -> store::Result<String> {
        Ok(serde_json::json!(self.partition_map()?).to_string())
    }

    /// The members and their tiers. A name given by two members is refused before anything is collected: merging them would
    /// stamp a set that is neither member's.
    fn partition_map(&self) -> store::Result<std::collections::BTreeMap<String, u8>> {
        let mut tiers = std::collections::BTreeMap::new();
        for m in self.members() {
            if tiers.insert(m.name().to_string(), m.tier()).is_some() {
                return Err(StoreError::Invalid(format!(
                    "two members of the graph own the partition {:?}",
                    m.name()
                )));
            }
        }
        Ok(tiers)
    }

    /// The tier of the member that owns `path` (S5-4): the guard looks at the owner of the site, not at a set-wide tier.
    fn owner_tier(extractor: &E, path: &str) -> Option<u8> {
        let owner = extractor.owner(path)?;
        members_of(extractor)
            .iter()
            .find(|m| m.name() == owner)
            .map(|m| m.tier())
    }

    /// Orphan rows of a partition this build no longer has would be unsound: a graph is read only by the set of
    /// partitions that built it. A published graph whose record is lost is `Corrupt` ([store::partitions_record]), for the
    /// same writer as for another: nothing is stamped on it. On the first attempt of an Indexer the stored rows must also
    /// agree with the stored set ([store::partition_rows_agree]): a graph restamped by an earlier build is refused, unchanged.
    fn check_partitions(&mut self) -> store::Result<()> {
        let map = self.partition_map()?;
        let now = serde_json::json!(map).to_string();
        match self.writer.partitions_record()? {
            Some(stored) if stored != now => Err(StoreError::Invalid(format!(
                "the graph was built by the partitions {stored}, this indexer has {now}"
            ))),
            Some(_) => {
                if !self.rows_checked {
                    self.writer.check_partition_rows(&map)?;
                    self.rows_checked = true;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// `meta` `walk_inputs` stores packages by directory and partition; a [Dispatch] already answers as an object keyed by
    /// member, a single extractor's answer is its own.
    fn partition_packages(&self, packages: &Packages) -> serde_json::Value {
        let members = self.extractor.members();
        let mut out = serde_json::Map::new();
        for (dir, value) in packages {
            let by_member = if members.is_empty() {
                serde_json::json!({ self.extractor.name(): value })
            } else if value.is_object() {
                value.clone()
            } else {
                // unknown for the whole directory (a failed scan, an unsafe path): unknown for every member
                let unknown: serde_json::Map<String, serde_json::Value> = members
                    .iter()
                    .map(|m| (m.name().to_string(), serde_json::Value::Null))
                    .collect();
                serde_json::Value::Object(unknown)
            };
            out.insert(dir.clone(), by_member);
        }
        serde_json::Value::Object(out)
    }

    /// The partitions whose `walk_inputs` differ between two stored texts; all of them when the shared `exclude` text
    /// differs or there is no old text.
    fn changed_partitions(&self, old: Option<&str>, new: &str) -> BTreeSet<String> {
        let all = || {
            self.members()
                .iter()
                .map(|m| m.name().to_string())
                .collect()
        };
        let (Some(old), Ok(new)) = (
            old.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok()),
            serde_json::from_str::<serde_json::Value>(new),
        ) else {
            return all();
        };
        if old.get("exclude") != new.get("exclude") {
            return all();
        }
        let view = |v: &serde_json::Value, name: &str| {
            let packages: BTreeMap<&str, &serde_json::Value> = v["packages"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(dir, by)| by.get(name).map(|p| (dir.as_str(), p)))
                .collect();
            (v["skipped"].get(name).cloned(), format!("{packages:?}"))
        };
        self.members()
            .iter()
            .map(|m| m.name())
            .filter(|n| view(&old, n) != view(&new, n))
            .map(String::from)
            .collect()
    }

    pub fn writer(&mut self) -> &mut Writer {
        &mut self.writer
    }

    /// A full stat sweep: files whose size or modification time differ from the index, or from the read that last found
    /// a file unchanged or binary, are read and hashed; files no longer discovered are removed. On an empty graph this is the full build.
    pub fn sweep(&mut self) -> store::Result<Report> {
        self.run_attempt_in_mode(&[], true, true, false, &mut || true, true)
    }

    /// A sweep that hashes every file, as after a git `HEAD` change (architecture §3 step 2).
    pub fn rehash(&mut self) -> store::Result<Report> {
        self.run_attempt_in_mode(&[], true, true, true, &mut || true, true)
    }

    /// The git `HEAD` of the root's repository as `.git/HEAD` holds it, stored with each version (§4).
    // shortcut: a worktree's `.git` file (`gitdir:`) is not followed, so its HEAD is None; follow it under the
    // git-metadata rules of §3 when worktrees are indexed.
    pub fn head(&self) -> Result<Option<String>, ReadError> {
        match self.root.read(HEAD_PATH) {
            Ok(f) => Ok(Some(String::from_utf8_lossy(&f.bytes).trim().to_string())),
            Err(ReadError::Refused(Refusal::Missing)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn discovery_pending(&mut self) -> store::Result<()> {
        self.discovery_observed = true;
        self.writer.discovery_pending()?;
        self.discovery_observed = false;
        Ok(())
    }

    pub(crate) fn run_attempt(
        &mut self,
        paths: &[String],
        sweep: bool,
        retry_head: bool,
        force_hash: bool,
        resync: &mut dyn FnMut() -> bool,
    ) -> store::Result<Report> {
        self.run_attempt_in_mode(paths, sweep, retry_head, force_hash, resync, false)
    }

    fn run_attempt_in_mode(
        &mut self,
        paths: &[String],
        sweep: bool,
        retry_head: bool,
        force_hash: bool,
        resync: &mut dyn FnMut() -> bool,
        allow_initial: bool,
    ) -> store::Result<Report> {
        #[cfg(feature = "index-diagnostics")]
        let mut trace = crate::diagnostics::Activity::start("attempt");
        let result =
            self.run_attempt_inner(paths, sweep, retry_head, force_hash, resync, allow_initial);
        #[cfg(feature = "index-diagnostics")]
        if let Some(trace) = &mut trace {
            let result = match &result {
                Ok(report) => serde_json::json!({
                    "outcome": if report.discovery_pending { "discovery_pending" } else { "ok" },
                    "requested_sweep": sweep,
                    "requested_force_hash": force_hash,
                    "submitted_paths": paths.len(),
                    "published_version": report.version,
                    "failed_inputs": report.failed_inputs.len(),
                }),
                Err(error) => serde_json::json!({
                    "outcome": if error.is_busy() { "busy" } else { "error" },
                    "requested_sweep": sweep,
                    "requested_force_hash": force_hash,
                    "submitted_paths": paths.len(),
                }),
            };
            trace.finish(result);
        }
        result
    }

    fn run_attempt_inner(
        &mut self,
        paths: &[String],
        sweep: bool,
        retry_head: bool,
        force_hash: bool,
        resync: &mut dyn FnMut() -> bool,
        allow_initial: bool,
    ) -> store::Result<Report> {
        let result = self.attempt(paths, sweep, retry_head, force_hash, resync, allow_initial);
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
                    ..Report::default()
                });
            }
        };
        if let Some(version) = report.version.or(self.checkpoint_owed) {
            report.checkpoint_deferred = self.writer.checkpoint(version)?;
            self.checkpoint_owed = report.checkpoint_deferred.then_some(version);
        }
        Ok(report)
    }

    fn attempt(
        &mut self,
        paths: &[String],
        sweep: bool,
        retry_head: bool,
        force_hash: bool,
        resync: &mut dyn FnMut() -> bool,
        allow_initial: bool,
    ) -> store::Result<Report> {
        // Consume the creation evidence even if this attempt fails before registering any work.
        let created_empty = self.writer.take_created_empty();
        index_measure!("partition_validation", self.check_partitions())?;
        if self.discovery_observed {
            self.discovery_pending()?;
        }
        let old = self.writer.progress()?;
        let mut new = old.clone();
        let stored = self.writer.files()?;
        let mut queued = self.writer.queued()?;
        let initial = allow_initial
            && created_empty
            && self
                .extractor
                .built_in_initial_selection(initial_selection::BuiltIns)
            && self.invalidation == Invalidation::default()
            && self.enumeration == Enumeration::default()
            && self.workers.is_none()
            && self.batch_bytes == crate::settings::get().workers.read_batch_bytes
            && old == Progress::default()
            && stored.is_empty()
            && queued.is_empty();
        let head_id = path_identity(HEAD_PATH);
        let head_scheduled = queued.iter().any(|path| path_identity(path) == head_id);
        let known: BTreeMap<String, &str> = queued
            .iter()
            .chain(stored.keys())
            .map(|p| (path_identity(p), p.as_str()))
            .collect();
        let mut skipped = Vec::new();
        let mut rels = BTreeSet::new();
        for p in paths {
            match self.root.to_rel(p) {
                Ok(rel) => {
                    let name = self
                        .root
                        .disk_rel(&rel)
                        .or_else(|| known.get(&path_identity(&rel)).map(|&p| p.to_string()))
                        .unwrap_or(rel);
                    rels.insert(name);
                }
                Err(reason) => skipped.push((p.clone(), reason.as_str().to_string())),
            }
        }
        let rels: Vec<String> = rels.into_iter().collect();
        let mut work = rels.clone();
        work.push(HEAD_PATH.into());
        self.writer.register(&work, false)?;
        queued.extend(work);
        let recorded = self.writer.head()?;
        let start_head = self.head();
        // Unfinished discovery or scheduled HEAD work may hold an observation that never reached publication.
        let must_hash =
            force_hash || old.discovery_pending || head_scheduled && old.rehash_owed.is_none();
        let target = match &start_head {
            Ok(head) => (must_hash || *head != recorded || old.rehash_owed.is_some())
                .then(|| RehashOwed::Target(head.clone())),
            Err(ReadError::Refused(reason)) => {
                skipped.push((HEAD_PATH.into(), reason.as_str().into()));
                (must_hash || old.rehash_owed.is_some()).then_some(RehashOwed::Unavailable)
            }
            Err(ReadError::Io(_)) => {
                new.rehash_owed = Some(RehashOwed::Unavailable);
                None
            }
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
        let rules_sweep = index_measure!("discovery_rules", self.needs_sweep(&rels, &stored))?;
        let sweep = sweep || rehash || old.discovery_pending || rules_sweep;
        let (attempt, inputs, packages, full) = if sweep {
            if !resync() {
                self.packages_changed();
            }
            let retry_scans = (retry_head || rehash)
                && old
                    .failed_inputs
                    .values()
                    .any(|f| *f == InputFailure::ScanIoError);
            let (attempt, inputs, packages) = index_measure!(
                "sweep",
                self.sweep_with(rehash, &old, &stored, &queued, retry_scans)
            )?;
            (attempt, inputs, Some(packages), true)
        } else {
            let (attempt, inputs) =
                index_measure!("update", self.update_with(&rels, &stored, &old))?;
            if attempt
                .skipped
                .iter()
                .any(|(p, why)| why != "unsupported_encoding" && ambient_source(p))
            {
                resync();
                self.packages_changed();
                let (attempt, inputs, packages) = index_measure!(
                    "sweep",
                    self.sweep_with(false, &old, &stored, &queued, true)
                )?;
                (attempt, inputs, Some(packages), true)
            } else {
                (attempt, inputs, None, false)
            }
        };
        let Attempt {
            changes,
            skipped: attempted_skips,
            stats,
            restats,
            paths: attempted,
            failed,
            tracked_unknown,
            ..
        } = attempt;
        skipped.extend(attempted_skips);
        new.failed_inputs = failed;
        new.full_sweep_seen |= full;
        if full {
            new.discovery_pending = false;
        }
        let head = if rehash && new.failed_inputs.is_empty() {
            let end_head = self.head();
            if let Err(ReadError::Refused(reason)) = &end_head {
                skipped.push((HEAD_PATH.into(), reason.as_str().into()));
            }
            new.rehash_owed = match (&start_head, end_head) {
                (Ok(start), Ok(end)) if *start == end => None,
                (Err(ReadError::Refused(start)), Err(ReadError::Refused(end))) if *start == end => {
                    None
                }
                (_, Ok(end)) => Some(RehashOwed::Target(end)),
                _ => Some(RehashOwed::Unavailable),
            };
            start_head.ok()
        } else {
            None
        };
        let failed_paths: BTreeSet<_> = new
            .failed_inputs
            .iter()
            .filter(|(_, failure)| **failure != InputFailure::ScanIoError)
            .map(|(path, _)| path_identity(path))
            .collect();
        let attempted: BTreeSet<_> = attempted.into_iter().map(|p| path_identity(&p)).collect();
        let clear = self
            .writer
            .queued()?
            .into_iter()
            .filter(|path| {
                let id = path_identity(path);
                id == head_id || (full || attempted.contains(&id)) && !failed_paths.contains(&id)
            })
            .collect();
        let initial = initial
            && full
            && recorded.is_none()
            && new.failed_inputs.is_empty()
            && new.rehash_owed.is_none()
            && !tracked_unknown
            && skipped.iter().all(|(_, reason)| {
                matches!(
                    reason.as_str(),
                    "binary" | "too_large" | "unsupported_encoding"
                )
            })
            && restats.is_empty()
            && changes.values().all(Option::is_some);
        let report = self.apply(
            changes, restats, skipped, head, inputs, &old, new, &clear, initial,
        )?;
        if full {
            self.writer.record_sweep(&report.skipped)?;
        }
        self.read_stats = stats;
        if let Some(packages) = packages {
            self.packages = Some(packages);
        }
        Ok(report)
    }

    fn sweep_with(
        &mut self,
        hash_every: bool,
        old: &Progress,
        stored: &BTreeMap<String, StoredFile>,
        queued: &[String],
        retry_scans: bool,
    ) -> store::Result<(Attempt, String, PackageScans)> {
        let root = self.root.clone();
        let mut rules = Rules::new(&root);
        let (mut entries, walk_skipped, hidden) =
            index_measure!("discovery_walk", discover_with_rules(&root, &mut rules))
                .map_err(|_| StoreError::DiscoveryUnavailable)?;
        #[cfg(feature = "index-diagnostics")]
        crate::diagnostics::count("discovered_entries", entries.len() as u64);
        if self.enumeration == Enumeration::Reversed {
            entries.reverse();
        }
        let mut attempt = Attempt {
            skipped: walk_skipped
                .into_iter()
                .map(|(p, r)| (p, r.as_str().to_string()))
                .collect(),
            ..Attempt::new(stored)
        };
        let active: BTreeSet<_> = queued
            .iter()
            .chain(old.failed_inputs.keys())
            .filter(|p| check_rel(p).is_ok())
            .map(|p| path_identity(p))
            .collect();
        let last = std::mem::take(&mut self.read_stats);
        let mut seen = BTreeSet::new();
        let mut scheduled = Vec::new();
        for entry in &entries {
            let identity = path_identity(&entry.rel);
            let indexed = stored.get(&entry.rel);
            let retry = active.contains(&identity);
            seen.insert(identity);
            let same = |size: u64, mtime_ns: i64| size == entry.size && mtime_ns == entry.mtime_ns;
            if !hash_every && !retry {
                if indexed.is_some_and(|s| {
                    InputFailure::from_parse_status(&s.parse_status).is_none()
                        && same(s.size, s.mtime_ns)
                }) {
                    continue;
                }
                if let Some(r) = last
                    .get(&entry.rel)
                    .filter(|r| indexed.is_none() && same(r.size, r.mtime_ns))
                {
                    attempt
                        .skipped
                        .push((entry.rel.clone(), "binary".to_string()));
                    attempt.stats.insert(entry.rel.clone(), r.clone());
                    continue;
                }
            }
            scheduled.push(entry.rel.clone());
        }
        let present = scheduled.len();
        // A case-only rename keeps the old spelling's facts until the new spelling has a known outcome.
        for rel in stored.keys().filter(|r| !seen.contains(&path_identity(r))) {
            scheduled.push(rel.clone());
            attempt.changes.insert(rel.clone(), None);
        }
        self.writer.register(&scheduled, false)?;
        let mut linked = Vec::new();
        for entry in &scheduled[..present] {
            linked.extend(self.consider(&mut rules, entry, stored, &mut attempt)?);
        }
        self.writer.register(&linked, false)?;
        for rel in &linked {
            self.consider(&mut rules, rel, stored, &mut attempt)?;
        }
        self.extract_reads(stored, &mut attempt)?;
        // Nested repositories hide what tsc may still find, as skipped directories do.
        let probed: Vec<_> = attempt
            .skipped
            .iter()
            .cloned()
            .chain(
                hidden
                    .iter()
                    .filter(|(_, h)| *h == Hidden::Repository)
                    .map(|(r, _)| (r.clone(), REPOSITORY.to_string())),
            )
            .collect();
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
                #[cfg(feature = "index-diagnostics")]
                let _phase = crate::diagnostics::phase("package_cache_rebuild");
                #[cfg(feature = "index-diagnostics")]
                crate::diagnostics::count("package_cache_rebuilds", 1);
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
        attempt.tracked_unknown = rules.tracked_unknown().is_some();
        let inputs = self.walk_inputs(
            None,
            &probed,
            Some(&packages),
            rules.exclude_text(),
            rules.tracked_unknown(),
        )?;
        Ok((attempt, inputs, (dirs, packages)))
    }
    /// The walk's own inputs to resolution (architecture §3) as the JSON text of `meta` `walk_inputs`: the skipped
    /// paths resolution may probe (`skipped`: [Extractor::walk_input]s, and the linked, placeholder and nested
    /// repository entries that may be directories), what [Extractor::packages] read from each `node_modules`
    /// directory (`packages`, by path; absent when there is none), and the text of `.git/info/exclude` (`exclude`: `null` when it
    /// cannot be read or is past 64 KiB, absent when none applies). `scope`: the paths an update re-examined, the
    /// others keeping their state; `None` for a sweep, which also re-reads `.git/info/exclude` (whose change is a
    /// sweep). `tracked_unknown`: why a sweep could not read the git index, so tracked files that an ignore rule matches
    /// may be missing (`tracked_unknown`, absent otherwise); an update keeps the last sweep's.
    fn walk_inputs(
        &self,
        scope: Option<&[String]>,
        skipped: &[(String, String)],
        packages: Option<&Packages>,
        exclude_text: Option<Option<&str>>,
        tracked_unknown: Option<&str>,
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
        let fold = |p: &str| {
            if cfg!(windows) {
                fold_case(p)
            } else {
                p.to_string()
            }
        };
        let mut by_partition = serde_json::Map::new();
        for m in self.members() {
            let name = m.name();
            let mut paths: BTreeSet<String> = match scope {
                None => BTreeSet::new(),
                Some(scope) => old["skipped"][name]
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
                        why != "unsupported_encoding"
                            && check_rel(p).is_ok()
                            && (m.walk_input(p)
                                || [
                                    Refusal::ReparsePoint.as_str(),
                                    Refusal::Placeholder.as_str(),
                                    REPOSITORY,
                                ]
                                .contains(&why.as_str()))
                    })
                    .map(|(p, _)| p.clone()),
            );
            // a path under a directory the walk did not enter adds nothing: an update lists such paths, a sweep only
            // the directory (each path folded once; its parent directories looked up)
            let folded: BTreeSet<String> = paths.iter().map(|p| fold(p)).collect();
            paths.retain(|p| {
                let f = fold(p);
                !f.match_indices('/').any(|(i, _)| folded.contains(&f[..i]))
            });
            by_partition.insert(name.to_string(), serde_json::json!(paths));
        }
        let mut inputs = serde_json::json!({ "skipped": by_partition });
        // an update keeps the packages of the last sweep (a change under `node_modules` makes it a sweep)
        let packages = match packages {
            Some(p) => (!p.is_empty()).then(|| self.partition_packages(p)),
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
        let unknown = match scope {
            Some(_) => old.get("tracked_unknown").cloned(),
            None => tracked_unknown.map(|why| serde_json::json!(why)),
        };
        if let Some(why) = unknown {
            inputs["tracked_unknown"] = why;
        }
        Ok(inputs.to_string())
    }

    /// Re-reads the paths a watcher named (absolute, or relative to the root). A directory, a path with indexed files
    /// below it, or an ignore file turns into a sweep.
    pub fn update(&mut self, paths: &[String]) -> store::Result<Report> {
        self.run_attempt(paths, false, false, false, &mut || true)
    }

    fn needs_sweep(
        &mut self,
        paths: &[String],
        stored: &BTreeMap<String, StoredFile>,
    ) -> store::Result<bool> {
        let mut packages = false;
        let mut sweep = false;
        let mut admit = Rules::new(&self.root);
        if admit.exclude_unavailable() {
            return Err(StoreError::DiscoveryUnavailable);
        }
        let keys: BTreeSet<_> = stored.keys().map(|p| path_identity(p)).collect();
        for path in paths {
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
            packages |= pkg_path || unread || skipped_ambient || link || path.contains('~');
            let below = format!("{}/", path_identity(path));
            sweep |= is_dir
                // outside a work tree these decide which directories beside them are indexed
                || !admit.work_tree() && build_evidence(path.rsplit(['/', '\\']).next().unwrap_or(path))
                || folded.split('/').any(|p| p == ".GIT")
                || folded.rsplit('/').next() == Some(".GITIGNORE")
                || keys
                    .range(below.clone()..)
                    .next()
                    .is_some_and(|p| p.starts_with(&below));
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
    ) -> store::Result<(Attempt, String)> {
        let root = self.root.clone();
        let mut rules = Rules::new(&root);
        let mut linked = Vec::new();
        let mut attempt = Attempt {
            stats: std::mem::take(&mut self.read_stats),
            failed: old.failed_inputs.clone(),
            ..Attempt::new(stored)
        };
        for rel in rels {
            linked.extend(self.consider(&mut rules, rel, stored, &mut attempt)?);
        }
        self.writer.register(&linked, false)?;
        for rel in &linked {
            self.consider(&mut rules, rel, stored, &mut attempt)?;
        }
        self.extract_reads(stored, &mut attempt)?;
        let scope: Vec<String> = attempt.paths.iter().cloned().collect();
        let inputs = self.walk_inputs(Some(&scope), &attempt.skipped, None, None, None)?;
        Ok((attempt, inputs))
    }

    fn consider(
        &self,
        rules: &mut Rules<'_>,
        rel: &str,
        stored: &BTreeMap<String, StoredFile>,
        attempt: &mut Attempt,
    ) -> store::Result<Vec<String>> {
        let disk = self.root.disk_rel(rel);
        let rel = disk.as_deref().unwrap_or(rel);
        if !attempt.paths.insert(rel.to_string()) {
            return Ok(vec![]);
        }
        let identity = path_identity(rel);
        attempt.failed.retain(|path, failure| {
            *failure == InputFailure::ScanIoError || path_identity(path) != identity
        });
        // A record describes the latest read only.
        attempt.stats.remove(rel);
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
        match index_measure!("discovery_read", look(&self.root, rules, rel)) {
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
                let h = index_measure!("hash", hash(&f.bytes));
                #[cfg(feature = "index-diagnostics")]
                {
                    crate::diagnostics::count("hashed_files", 1);
                    crate::diagnostics::count("hashed_bytes", f.bytes.len() as u64);
                }
                attempt.stats.remove(&f.rel);
                if let Some(s) = stored.get(&f.rel).filter(|s| {
                    s.hash == h && InputFailure::from_parse_status(&s.parse_status).is_none()
                }) {
                    if s.parse_status == "unsupported_encoding" {
                        attempt
                            .skipped
                            .push((f.rel.clone(), "unsupported_encoding".into()));
                    }
                    if (s.size, s.mtime_ns) != (f.size, f.mtime_ns) {
                        attempt.restats.push((f.rel, f.size, f.mtime_ns));
                    }
                    return Ok(linked);
                }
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
                attempt
                    .stats
                    .insert(rel.to_string(), ReadStat { size, mtime_ns });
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
        #[cfg(feature = "index-diagnostics")]
        let collect_stats = crate::diagnostics::enabled() && !reads.files.is_empty();
        #[cfg(feature = "index-diagnostics")]
        let worker_ns = std::sync::atomic::AtomicU64::new(0);
        #[cfg(feature = "index-diagnostics")]
        let file_count = reads.files.len();
        let facts = |(f, h)| {
            #[cfg(feature = "index-diagnostics")]
            let started = collect_stats.then(std::time::Instant::now);
            let facts = Self::facts(extractor, f, h);
            #[cfg(feature = "index-diagnostics")]
            if let Some(started) = started {
                worker_ns.fetch_add(
                    started.elapsed().as_nanos() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            facts
        };
        let custom = match self.workers {
            Some(n) if n > 1 => rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .stack_size(crate::settings::get().workers.stack_bytes)
                .build()
                .ok(),
            _ => None,
        };
        let pool = if self.workers.is_some() {
            custom.as_ref()
        } else {
            self.pool.as_ref()
        };
        let all: Vec<_> = index_measure!(
            "parse_extract_batch",
            match pool {
                Some(pool) => {
                    let parse = || reads.files.into_par_iter().map(facts).collect();
                    #[cfg(feature = "index-diagnostics")]
                    {
                        let submitted = collect_stats.then(std::time::Instant::now);
                        let (rows, wait) =
                            pool.install(|| crate::diagnostics::dispatched(submitted, parse));
                        if let Some(wait) = wait {
                            crate::diagnostics::add_time("extract_dispatch_wait", wait);
                        }
                        rows
                    }
                    #[cfg(not(feature = "index-diagnostics"))]
                    pool.install(parse)
                }
                None => reads.files.into_iter().map(facts).collect(),
            }
        );
        #[cfg(feature = "index-diagnostics")]
        if collect_stats {
            crate::diagnostics::count("extracted_files", file_count as u64);
            crate::diagnostics::add_time("parse_extract_worker_sum", worker_ns.into_inner());
        }
        for facts in all {
            let facts = facts?;
            let file = &facts.file;
            if file.parse_status == "unsupported_encoding" {
                attempt
                    .skipped
                    .push((file.path.clone(), file.parse_status.clone()));
            }
            if let Some(failure) = InputFailure::from_parse_status(&file.parse_status) {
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
        let mut owner = extractor.owner(&f.rel);
        let label: String;
        let role: &str;
        let mut lines = Vec::new();
        let (encoding, parse_status) = match decode(&f.bytes) {
            Decoded::Text { text, encoding } => {
                // Path routing is conservative. Only the detector may grant Markdown ownership.
                lines = physical_lines(&text);
                owner = owner.filter(|o| {
                    *o != "markdown" || crate::detect::detect(&f.rel, &text) == "markdown"
                });
                let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    language.filter(|_| owner.is_some()).map_or_else(
                        || Ok(Extracted::default()),
                        |l| extractor.extract_all(l, &f.rel, &text),
                    )
                }));
                let failure = match extracted {
                    Ok(Ok(facts)) => {
                        let label = Self::label(&f.rel, owner, &text);
                        let role = role::role(&f.rel, language.filter(|_| owner.is_some()), &text);
                        return Ok(Self::file_facts(
                            f,
                            hash,
                            label,
                            role,
                            owner.is_some(),
                            encoding,
                            "ok",
                            facts,
                            lines,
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
                label = Self::label(&f.rel, owner, &text);
                role = role::role(&f.rel, language.filter(|_| owner.is_some()), &text);
                (encoding, failure.parse_status())
            }
            // the path alone decides: there is no text to read (S5-1)
            Decoded::Unsupported => {
                owner = owner.filter(|o| *o != "markdown");
                label = Self::label(&f.rel, owner, "");
                role = role::role(&f.rel, language.filter(|_| owner.is_some()), "");
                ("unknown", "unsupported_encoding")
            }
        };
        Ok(Self::file_facts(
            f,
            hash,
            label,
            role,
            owner.is_some(),
            encoding,
            parse_status,
            Extracted::default(),
            lines,
        ))
    }

    /// The assigned language of a file (S5-1): its owner's partition id, else the detector's label.
    fn label(path: &str, owner: Option<&str>, text: &str) -> String {
        owner
            .unwrap_or_else(|| crate::detect::detect(path, text))
            .to_string()
    }

    #[allow(clippy::too_many_arguments)]
    fn file_facts(
        f: FileRead,
        hash: String,
        language: String,
        role: &str,
        owned: bool,
        encoding: &str,
        parse_status: &str,
        facts: Extracted,
        line_ends: Vec<u8>,
    ) -> FileFacts {
        FileFacts {
            file: FileRecord {
                path: f.rel,
                language,
                owned,
                encoding: encoding.to_string(),
                size: f.size,
                mtime_ns: f.mtime_ns,
                line_count: (line_ends.len() / 4) as u32,
                line_ends,
                hash,
                parse_status: parse_status.to_string(),
                error_ranges: vec![],
                role: role.to_string(),
                test_spans: facts.test_spans,
            },
            symbols: facts.symbols,
            sites: facts.sites,
            anchors: facts.anchors,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        changes: Changes,
        restats: Restats,
        mut skipped: Vec<(String, String)>,
        head: Option<Option<String>>,
        inputs: String,
        old: &Progress,
        new: Progress,
        clear: &BTreeSet<String>,
        initial: bool,
    ) -> store::Result<Report> {
        skipped.sort();
        skipped.dedup();
        let old_inputs = self.writer.meta("walk_inputs")?;
        let new_inputs = old_inputs.as_deref() != Some(inputs.as_str());
        let inputs_changed = if new_inputs {
            self.changed_partitions(old_inputs.as_deref(), &inputs)
        } else {
            BTreeSet::new()
        };
        let partitions = self.partition_names()?;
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
            discovery_pending: new.discovery_pending,
            failed_inputs: new.failed_inputs.clone(),
            rehash_owed: new.rehash_owed.clone(),
            ..Report::default()
        };
        if !versioned && old == &new && clear.is_empty() && restats.is_empty() {
            return Ok(report);
        }
        let rules = self.invalidation;
        let paths: Vec<String> = changes.keys().cloned().collect();
        let mut tx = self.writer.begin()?;
        tx.set_progress(old, &new)?;
        tx.clear_work(clear)?;
        // no fact of the graph: by itself it moves no version, and no reader waits for it
        tx.restat(&restats)?;
        if !versioned {
            tx.finish()?;
            return Ok(report);
        }
        if new_head {
            tx.set_head(head.as_ref().and_then(|h| h.as_deref()))?;
        }
        if new_inputs {
            tx.set_meta("walk_inputs", &inputs)?;
        }
        // read inside the publishing transaction: a record lost since the attempt began is Corrupt here (rolled back), and
        // only a graph never published (version 0) is stamped
        let new_partitions = store::partitions_record(tx.conn())?.is_none();
        if new_partitions {
            tx.set_meta("partitions", &partitions)?;
        }
        let initial = initial && old_inputs.is_none() && new_partitions && tx.graph_is_empty()?;
        #[cfg(feature = "index-diagnostics")]
        {
            crate::diagnostics::count("initial_site_selection", u64::from(initial));
            crate::diagnostics::count("invalidation_file_queries", 0);
            crate::diagnostics::count("invalidation_symbol_queries", 0);
            crate::diagnostics::count("site_selection_queries", 0);
        }
        let before = if initial {
            None
        } else {
            Some(read_invalidation_before(
                &self.extractor,
                tx.conn(),
                &paths,
                &changes,
            )?)
        };
        index_measure!("sql_write_facts", {
            for (path, change) in &changes {
                match change {
                    Some(facts) => tx.replace_file(facts)?,
                    None => tx.remove_file(path)?,
                }
            }
        });
        let owner = |p: &str| self.extractor.owner(p);
        let sites = match before {
            Some(before) => select_invalidated_sites(
                &self.extractor,
                tx.conn(),
                &changes,
                &paths,
                before,
                &inputs_changed,
                rules,
                proof_changed,
            )?,
            None => {
                // Every stored site was just written for a changed path. Rule 1 already reaches this
                // whole set, so the other rules cannot add any keys. Use the same row decoder and map
                // as ordinary invalidation to preserve deduplication and iteration by SiteKey.
                // With no old walk inputs, rule 4 would reach every partition before importers run,
                // so the ordinary selector would not populate any resolver caches.
                let mut sites = BTreeMap::new();
                index_measure!(
                    "invalidation",
                    load_sites(tx.conn(), ALL_SITES, [], &mut sites)
                )?;
                sites
            }
        };
        #[cfg(feature = "index-diagnostics")]
        {
            crate::diagnostics::count("selected_sites", sites.len() as u64);
            for counter in [
                "resolver_calls",
                "unchanged_results",
                "changed_results",
                "no_prior_result",
                "prior_result_replaced_site",
                "prior_result_sample_errors",
            ] {
                crate::diagnostics::count(counter, 0);
            }
        }
        let proof_pending = !new.failed_inputs.is_empty() || new.rehash_owed.is_some();
        let mut edges = Vec::with_capacity(sites.len());
        let mut pass = Pass::new();
        for site in sites.values() {
            let partition = owner(&site.key.path).unwrap_or("").to_string();
            *report.resolved_by_partition.entry(partition).or_default() += 1;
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
                #[cfg(feature = "index-diagnostics")]
                crate::diagnostics::count("resolver_calls", 1);
                match index_measure!(
                    "resolution",
                    self.extractor
                        .resolve_site_in_pass(tx.conn(), site, None, &mut pass)
                )? {
                    Some(edge) => edge,
                    None => {
                        tx.silence(&site.key)?;
                        continue;
                    }
                }
            };
            edges.push(edge);
        }
        drop(pass);
        for edge in &edges {
            #[cfg(feature = "index-diagnostics")]
            let validation = crate::diagnostics::phase("edge_validation");
            // S5-4: a tier-0 or tier-1 language never stores `resolved`; the update fails and rolls back, nothing is downgraded
            if edge.status == Status::Resolved
                && let Some(tier) =
                    Self::owner_tier(&self.extractor, &edge.site.path).filter(|t| *t < 2)
            {
                return Err(StoreError::Invalid(format!(
                    "{}: a resolved edge from a tier {tier} language",
                    edge.site.path
                )));
            }
            // tier-1 adapter contract §1 rule 3: nor does a resolved edge name a symbol a tier-0 or tier-1 language owns. A link to
            // the file or a line of it (a pseudo target) and a target no member owns are not symbol targets of such a language.
            if edge.status == Status::Resolved
                && let Some((target, tier)) = edge.targets.iter().find_map(|t| {
                    (!matches!(t.kind.as_str(), "@file" | "@line" | "@anchor"))
                        .then(|| Self::owner_tier(&self.extractor, &t.path).filter(|t| *t < 2))
                        .flatten()
                        .map(|tier| (t, tier))
                })
            {
                return Err(StoreError::Invalid(format!(
                    "{}: a resolved edge to {} of a tier {tier} language",
                    edge.site.path, target.path
                )));
            }
            #[cfg(feature = "index-diagnostics")]
            drop(validation);
            tx.set_edge(edge)?;
        }
        report.version = Some(tx.publish()?);
        report.changed = paths;
        report.resolved = sites.len();
        Ok(report)
    }
}

const ALL_SITES: &str = "SELECT path, start, end, kind, name, qualifier FROM sites";

struct InvalidationBefore {
    before: SymbolRows,
    files: Vec<String>,
    reread: Vec<String>,
}

fn read_invalidation_before(
    extractor: &impl Extractor,
    conn: &Connection,
    paths: &[String],
    changes: &Changes,
) -> store::Result<InvalidationBefore> {
    let before = index_measure!("invalidation", symbol_rows(extractor, conn, paths))?;
    #[cfg(feature = "index-diagnostics")]
    let classify = crate::diagnostics::phase("invalidation");
    #[cfg(feature = "index-diagnostics")]
    crate::diagnostics::count("invalidation_file_queries", paths.len() as u64);
    // files added or removed, and those read before and not now or the reverse
    let (mut files, mut reread) = (vec![], vec![]);
    for (path, change) in changes {
        let status: Option<String> = conn
            .query_row(
                "SELECT parse_status FROM files WHERE path = ?1",
                [path],
                |r| r.get(0),
            )
            .optional()?;
        match (status, change) {
            (Some(status), Some(facts)) => {
                if (status == "ok") != (facts.file.parse_status == "ok") {
                    reread.push(path.clone());
                }
            }
            _ => files.push(path.clone()),
        }
    }
    #[cfg(feature = "index-diagnostics")]
    drop(classify);
    Ok(InvalidationBefore {
        before,
        files,
        reread,
    })
}

#[allow(clippy::too_many_arguments)]
fn select_invalidated_sites(
    extractor: &impl Extractor,
    conn: &Connection,
    changes: &Changes,
    paths: &[String],
    before: InvalidationBefore,
    inputs_changed: &BTreeSet<String>,
    rules: Invalidation,
    proof_changed: bool,
) -> store::Result<BTreeMap<SiteKey, SiteRow>> {
    #[cfg(feature = "index-diagnostics")]
    let _invalidation = crate::diagnostics::phase("invalidation");
    let InvalidationBefore {
        before,
        files,
        reread,
    } = before;
    let after = symbol_rows(extractor, conn, paths)?;
    let keys: BTreeSet<&SymbolKey> = before.keys().chain(after.keys()).collect();
    let mut changed = vec![];
    for key in keys {
        let (b, a) = (before.get(key), after.get(key));
        if b != a {
            changed.push(SymbolChange {
                key,
                before: b,
                after: a,
            });
        }
    }
    let members = members_of(extractor);
    let owner = |p: &str| extractor.owner(p);
    let rust_module_paths_changed =
        rules.paths && !proof_changed && crate::rust::module_paths_changed(conn, &files)?;
    let mut sites: BTreeMap<SiteKey, SiteRow> = BTreeMap::new();
    if members.iter().any(|m| m.name() == "markdown") && !proof_changed && !paths.is_empty() {
        // Reach conditional uses as well as proven ones. Rule 6 alone misses absent targets.
        let mut looked_up = std::collections::HashSet::new();
        if rules.paths {
            looked_up.extend(paths.iter().map(|p| fold_case(p)));
            for p in &files {
                if let Some((root, _)) = p.split_once('/') {
                    looked_up.insert(format!("{}/", fold_case(root)));
                }
            }
        }
        let mut names = BTreeSet::new();
        if rules.names {
            for delta in &changed {
                for sym in delta.before.into_iter().chain(delta.after) {
                    names.insert(sym.0.as_str());
                }
            }
        }
        // Rust proof reads both module declarations and the presence of competing module files.
        let rust_context = rust_module_paths_changed
            || (rules.names && changed.iter().any(|d| owner(&d.key.path) == Some("rust")))
            || (rules.paths && files.iter().any(|p| owner(p) == Some("rust")));
        let mut docs = BTreeMap::new();
        load_sites(
            conn,
            "SELECT path,start,end,kind,name,qualifier FROM sites WHERE language='markdown'",
            [],
            &mut docs,
        )?;
        sites.extend(docs.into_iter().filter(|(key, s)| {
            !changes.contains_key(&key.path)
                && crate::markdown::affected(s, &looked_up, &names, rust_context)
        }));
    }
    if rules.changed_files {
        for p in paths {
            load_sites(
                conn,
                "SELECT path, start, end, kind, name, qualifier FROM sites WHERE path = ?1",
                [p],
                &mut sites,
            )?;
        }
    }
    // An unproven input re-resolves every site of every partition (O-5 scope is engine-wide, S4-6).
    if proof_changed {
        load_sites(conn, ALL_SITES, [], &mut sites)?;
    }
    for m in &members {
        let name = m.name();
        let (mine, mine_files) = partition_scope(&owner, *m, rules.shares, &changed, &files);
        let (_, mine_reread) = partition_scope(&owner, *m, rules.shares, &[], &reread);
        let mut reach = Reach {
            every: name == "rust" && rust_module_paths_changed,
            ..Reach::default()
        };
        let some = !mine.is_empty() || !mine_files.is_empty() || !mine_reread.is_empty();
        if rules.inputs
            && (inputs_changed.contains(name)
                // an input whose symbols, which hold all that resolution reads of it, are unchanged keeps every answer:
                // one that cannot be read or is too large to hold has none
                || paths.iter().any(|p| {
                    owner(p) == Some(name)
                        && m.resolution_input(p)
                        && (files.contains(p) || changed.iter().any(|c| c.key.path == *p))
                }))
        {
            reach.every = true;
        }
        if rules.paths && some && !reach.every {
            reach.add(m.path_dependents(conn, &mine, &mine_files)?);
        }
        // what only its own file can see reaches that file alone (rule 1)
        let (mine, exports) = m.seen(mine, &before, &after);
        if rules.exports && some && !reach.every {
            let touched = [mine_files, mine_reread].concat();
            reach.add(match extractor.foreign_of(name) {
                Some(foreign) => m.importers_in(conn, &exports, &touched, foreign)?,
                None => m.importers(conn, &exports, &touched)?,
            });
        }
        if reach.every {
            load_sites(
                conn,
                "SELECT path, start, end, kind, name, qualifier FROM sites WHERE language = ?1",
                [name],
                &mut sites,
            )?;
        }
        if !reach.every {
            for path in &reach.files {
                load_sites(
                    conn,
                    "SELECT path, start, end, kind, name, qualifier FROM sites WHERE path = ?1 AND language = ?2",
                    [path.as_str(), name],
                    &mut sites,
                )?;
            }
        }
        // rule 2, and the names rules 3 and 5 add
        let mut names: BTreeSet<String> = if rules.names {
            mine.iter()
                .flat_map(|c| c.before.into_iter().chain(c.after))
                .map(|r| r.0.clone())
                .collect()
        } else {
            BTreeSet::new()
        };
        names.extend(std::mem::take(&mut reach.names));
        sites_named(conn, &names, name, &mut sites)?;
    }
    if rules.targets {
        for p in paths {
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
    Ok(sites)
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

/// Symbol keys of the given files, with what rule 2 compares: name, visibility, attributes and signature, each file's
/// rows as [Extractor::comparable] rewrites them.
fn symbol_rows(
    extractor: &impl Extractor,
    conn: &Connection,
    paths: &[String],
) -> store::Result<BTreeMap<SymbolKey, SymbolRow>> {
    #[cfg(feature = "index-diagnostics")]
    crate::diagnostics::count("invalidation_symbol_queries", paths.len() as u64);
    let mut out = BTreeMap::new();
    let mut stmt =
        conn.prepare("SELECT path, kind, qualified_name, ordinal, name, visibility, attributes, signature, parent_kind, parent_qualified_name, parent_ordinal, name_start FROM symbols WHERE path = ?1")?;
    for p in paths {
        let rows = stmt.query_map([p], |r| {
            Ok((
                r.get(11)?,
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
        let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        extractor.comparable(&mut rows);
        out.extend(rows.into_iter().map(|(_, k, v)| (k, v)));
    }
    Ok(out)
}

/// Sites whose name, or a segment of whose qualifier, is one of `names`.
fn sites_named(
    conn: &Connection,
    names: &BTreeSet<String>,
    language: &str,
    into: &mut BTreeMap<SiteKey, SiteRow>,
) -> store::Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    for n in names {
        load_sites(
            conn,
            "SELECT path, start, end, kind, name, qualifier FROM sites WHERE language = ?1 AND name = ?2",
            [language, n.as_str()],
            into,
        )?;
    }
    let mut all = BTreeMap::new();
    load_sites(
        conn,
        "SELECT path, start, end, kind, name, qualifier FROM sites WHERE language = ?1 AND qualifier IS NOT NULL",
        [language],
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

fn physical_lines(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut ends = Vec::new();
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' || (c == b'\r' && b.get(i + 1) != Some(&b'\n')) {
            let width = if c == b'\n' && i > 0 && b[i - 1] == b'\r' {
                2
            } else {
                1
            };
            ends.extend_from_slice(&((((i + 1) as u32) << 2) | width).to_le_bytes());
        }
    }
    if !text.is_empty() && !text.ends_with(['\n', '\r']) {
        ends.extend_from_slice(&((text.len() as u32) << 2).to_le_bytes());
    }
    ends
}

fn load_sites<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    into: &mut BTreeMap<SiteKey, SiteRow>,
) -> store::Result<()> {
    #[cfg(feature = "index-diagnostics")]
    crate::diagnostics::count("site_selection_queries", 1);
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
