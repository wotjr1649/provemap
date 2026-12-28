//! Tier 1 languages: one shared static-query adapter (docs/changes/0002-multilang/tier1-adapter.md). Extraction runs the
//! grammar crate's compiled `tags.scm`; resolution answers `candidate` or `unresolved` and never proves a target, so this
//! module names no resolved status (a test scans the sources for it).

pub mod go;
pub mod java;
pub mod javascript;
pub mod python;

use crate::index::{Extracted, Extraction, ExtractionError, Extractor, SiteRow};
use crate::model::{Edge, EdgeKind, Reason, Site, Span, Status, Symbol, SymbolKey};
use crate::store;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator};

/// The Tier 1 languages, in one list for every reader that treats them as weak (the Markdown resolver, the target guard).
pub const SPECS: &[&Spec] = &[&go::SPEC, &java::SPEC, &javascript::SPEC, &python::SPEC];
/// Their partition ids.
pub const IDS: &[&str] = &["go", "java", "javascript", "python"];

/// The grammar parse limit of every extraction (`graph.parse_timeout_ms`).
const PARSE_LIMIT: Duration = Duration::from_secs(10);
/// At most this many candidate targets are stored; more is `unresolved ambiguous_name` with the count.
const MAX_CANDIDATES: usize = 10;
const NONE: u32 = u32::MAX;
/// The kinds of a binding that holds a value. It is a definition at file level only, and it yields to any other definition
/// of the same name.
const VALUE_KINDS: [&str; 2] = ["constant", "variable"];

/// What a language adds to the shared adapter: its tables, grammar and versions; [Rules] hold what a tags file cannot say.
pub struct Spec {
    pub id: &'static str,
    /// Extensions Markdown `path#Name` mentions may name (the file's owner is still decided by the detector).
    pub extensions: &'static [&'static str],
    pub language: fn() -> tree_sitter::Language,
    /// The commit of the grammar's release tag the pinned crate was published from.
    pub grammar_commit: &'static str,
    /// The grammar crate's `tags.scm`, compiled into the binary.
    pub tags: &'static str,
    /// A query of our own with the same capture names, appended to the tags text.
    pub extra: Option<&'static str>,
    /// Upstream capture to symbol kind (`definition.function` is `function`).
    pub defs: &'static [(&'static str, &'static str)],
    /// Upstream capture to the edge kind and the symbol kinds a site of it may name.
    pub refs: &'static [(&'static str, EdgeKind, &'static [&'static str])],
    /// Captures the pinned `tags.scm` uses that give no fact.
    pub ignored: &'static [&'static str],
    pub decider: &'static str,
    pub rules: &'static dyn Rules,
    pub extractor_version: u32,
    pub resolver_version: u32,
}

impl Spec {
    /// BLAKE3 of the tables, so that a change of any of them shows in a test that pins it.
    pub fn digest(&self) -> String {
        let mut text = format!(
            "{}|{}|{}|{:?}|{:?}",
            self.id, self.decider, self.grammar_commit, self.extensions, self.extra
        );
        for (s, k) in self.defs {
            text.push_str(&format!("|d:{s}={k}"));
        }
        for (s, e, ks) in self.refs {
            text.push_str(&format!("|r:{s}={}:{}", e.as_str(), ks.join(",")));
        }
        for s in self.ignored {
            text.push_str(&format!("|i:{s}"));
        }
        blake3::hash(text.as_bytes()).to_hex().to_string()
    }

    /// The compiled query: the tags text, then ours.
    pub fn query(&self) -> Query {
        let text = match self.extra {
            Some(extra) => format!("{}\n{extra}", self.tags),
            None => self.tags.to_string(),
        };
        Query::new(&(self.language)(), &text).expect("the pinned query compiles")
    }
}

/// What the tables cannot say. Every method is a pure function of the node and the text.
pub trait Rules: Sync {
    /// The name of a class or function scope node (the nodes whose names qualify the names inside them); `None` for any other node
    /// and for one whose name is absent or damaged.
    fn scope_name<'t>(&self, node: Node<'t>, text: &'t str) -> Option<&'t str>;
    /// Whether a scope [Rules::scope_name] names is one only where the node is the `@definition` node of a definition
    /// outside every node that holds locals: a binding in a form the pinned patterns do not name.
    fn named_only_as_definition(&self, _node: Node<'_>) -> bool {
        false
    }
    /// The symbol kind of a definition the table gave `default`: `item` is its `@definition` node, `enclosing` the scope node around it
    /// (the innermost one outside every ERROR).
    fn symbol_kind(
        &self,
        default: &'static str,
        item: Node<'_>,
        enclosing: Option<Node<'_>>,
    ) -> &'static str;
    /// The looked-up name of a captured `@name` node (of a definition when `def`), or `None` for no fact.
    /// `parent` is the parent node of `name` (passed by the walk: `Node::parent` costs the depth of the tree).
    fn name<'t>(
        &self,
        name: Node<'t>,
        _def: bool,
        _parent: Option<Node<'t>>,
        text: &'t str,
    ) -> Option<&'t str> {
        text.get(name.byte_range())
    }
    /// The names a definition's captured `@name` node binds: the node itself, or the names inside a pattern
    /// (`var { a, b } = …`, `x, y = …`), which a query cannot follow down.
    fn bound<'t>(&self, name: Node<'t>) -> Vec<Node<'t>> {
        vec![name]
    }
    /// Whether what a value is bound to inside `node` is a local or a member, so no definition. `parent` is the node around it.
    fn holds_locals(&self, _node: Node<'_>, _parent: Option<Node<'_>>) -> bool {
        false
    }
    /// What every top-level qualified name of the file starts with (a Java package).
    fn prefix(&self, _root: Node<'_>, _text: &str) -> Option<String> {
        None
    }
    /// The owner a definition or scope belongs to when no enclosing scope says so (a Go method's receiver type), for a top-level node.
    fn owner(&self, _node: Node<'_>, _text: &str) -> Option<String> {
        None
    }
    /// The edge kind of a reference when several rows of `refs` share its capture suffix (Java `reference.class`: a construction or
    /// a superclass); `None` takes the first row.
    fn ref_edge(
        &self,
        _suffix: &str,
        _name: Node<'_>,
        _parent: Option<Node<'_>>,
    ) -> Option<EdgeKind> {
        None
    }
    /// The receiver text of a reference, from the parent node of its name.
    fn qualifier(&self, name: Node<'_>, parent: Option<Node<'_>>, text: &str) -> Option<String>;
    /// Symbols the language stores beside those its tags give, with no parent (JavaScript: the two side inputs the TypeScript resolver
    /// reads, tier-1 adapter contract §3, JavaScript ownership transition, step 2).
    fn side_symbols(&self, _path: &str, _text: &str) -> Vec<Symbol> {
        vec![]
    }
}

/// The shared extractor of every Tier 1 language.
pub struct StaticQuery {
    spec: &'static Spec,
    query: &'static Query,
}

/// The compiled query of each language, built on first use and kept for the process: compiling the JavaScript tags takes about 80 ms and
/// an extractor is made for every indexer, so a test that builds hundreds of them would spend most of its time here. The product builds
/// each once per run either way.
fn compiled(spec: &'static Spec) -> &'static Query {
    static CACHE: std::sync::Mutex<Vec<(&'static str, &'static Query)>> =
        std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, query)) = cache.iter().find(|(id, _)| *id == spec.id) {
        return query;
    }
    let query: &'static Query = Box::leak(Box::new(spec.query()));
    cache.push((spec.id, query));
    query
}

impl StaticQuery {
    pub fn new(spec: &'static Spec) -> Self {
        StaticQuery {
            spec,
            query: compiled(spec),
        }
    }

    /// The compiled query this extractor runs.
    pub fn query(&self) -> &Query {
        self.query
    }
}

/// A scope found by the walk: its qualified name, its parent scope and whether an ERROR or missing node lies in it.
struct Scope<'t> {
    node: Node<'t>,
    qualified: String,
    parent: u32,
    /// An ERROR or missing node marks the innermost scope that contains it; the chain below inherits it.
    marked: bool,
    chain_marked: bool,
}

/// What the walk records for a node a fact captured.
#[derive(Clone, Copy)]
struct Seen<'t> {
    /// The innermost valid scope outside the node, and the one the node itself opens.
    enclosing: u32,
    own: u32,
    /// An ERROR is one of the node's ancestors.
    in_error: bool,
    /// One of the node's ancestors holds locals.
    in_body: bool,
    parent: Option<Node<'t>>,
}

struct Fact<'t> {
    def: bool,
    suffix: &'static str,
    name: Node<'t>,
    item: Node<'t>,
}

impl StaticQuery {
    fn run(&self, path: &str, text: &str) -> Result<Extracted, ExtractionError> {
        let spec = self.spec;
        let tree = crate::index::parse((spec.language)(), text, PARSE_LIMIT)?;
        let root = tree.root_node();
        // 1. the facts the query captures: exactly one name and one definition or reference capture per match
        let names = self.query.capture_names();
        let mut cursor = QueryCursor::new();
        let mut facts: Vec<Fact> = vec![];
        let mut matches = cursor.matches(self.query, root, text.as_bytes());
        while let Some(m) = matches.next() {
            let (mut name, mut item) = (None, None);
            let mut clash = false;
            for c in m.captures() {
                let n = names[c.index as usize];
                if n == "name" {
                    clash |= name.replace(c.node).is_some();
                } else if n.starts_with("definition.") || n.starts_with("reference.") {
                    clash |= item.replace((n, c.node)).is_some();
                }
            }
            if let (Some(name), Some((cap, node)), false) = (name, item, clash) {
                let (def, table) = if cap.starts_with("definition.") {
                    (
                        true,
                        spec.defs.iter().find(|(s, _)| *s == cap).map(|(s, _)| *s),
                    )
                } else {
                    (
                        false,
                        spec.refs
                            .iter()
                            .find(|(s, _, _)| *s == cap)
                            .map(|(s, _, _)| *s),
                    )
                };
                if let Some(suffix) = table {
                    facts.push(Fact {
                        def,
                        suffix,
                        name,
                        item: node,
                    });
                }
            }
        }
        drop(matches);
        let wanted: HashMap<usize, ()> = facts
            .iter()
            .flat_map(|f| [(f.name.id(), ()), (f.item.id(), ())])
            .collect();
        let items: HashSet<usize> = facts
            .iter()
            .filter(|f| f.def)
            .map(|f| f.item.id())
            .collect();
        // 2. one walk with an explicit stack: scopes outside every ERROR, the error marks, and the context of each captured node
        let mut scopes: Vec<Scope> = vec![];
        let mut seen: HashMap<usize, Seen> = HashMap::new();
        let prefix = spec.rules.prefix(root, text);
        // the qualified name of a top-level scope or definition: its owner and the file's prefix, then the name
        let top = |node: Node, name: &str| {
            let own = match spec.rules.owner(node, text) {
                Some(o) => format!("{o}.{name}"),
                None => name.to_string(),
            };
            match &prefix {
                Some(p) => format!("{p}.{own}"),
                None => own,
            }
        };
        let mut file_marked = false;
        let mut stack: Vec<(u32, bool, bool, Node)> = vec![]; // (scope, in error, in a body, node) of the ancestors
        let mut walker = root.walk();
        let mut descend = true;
        loop {
            let node = walker.node();
            if descend {
                let (scope, in_error, in_body) = stack
                    .last()
                    .map_or((NONE, false, false), |(s, e, b, _)| (*s, *e, *b));
                let parent = stack.last().map(|(_, _, _, n)| *n);
                if node.is_error() || node.is_missing() {
                    match scope {
                        NONE => file_marked = true,
                        s => scopes[s as usize].marked = true,
                    }
                }
                let mut own = NONE;
                if !in_error
                    && !node.is_error()
                    && let Some(name) = spec.rules.scope_name(node, text)
                    && (!spec.rules.named_only_as_definition(node)
                        || (!in_body && items.contains(&node.id())))
                {
                    let qualified = match scope {
                        NONE => top(node, name),
                        s => format!("{}.{name}", scopes[s as usize].qualified),
                    };
                    own = scopes.len() as u32;
                    scopes.push(Scope {
                        node,
                        qualified,
                        parent: scope,
                        marked: false,
                        chain_marked: false,
                    });
                }
                if wanted.contains_key(&node.id()) {
                    seen.insert(
                        node.id(),
                        Seen {
                            enclosing: scope,
                            own,
                            in_error,
                            in_body,
                            parent,
                        },
                    );
                }
                stack.push((
                    if own == NONE { scope } else { own },
                    in_error || node.is_error(),
                    in_body || spec.rules.holds_locals(node, parent),
                    node,
                ));
                if walker.goto_first_child() {
                    continue;
                }
            }
            // leave the node
            stack.pop();
            if walker.goto_next_sibling() {
                descend = true;
                continue;
            }
            if walker.goto_parent() {
                descend = false;
                continue;
            }
            break;
        }
        for i in 0..scopes.len() {
            let inherited = match scopes[i].parent {
                NONE => file_marked,
                p => scopes[p as usize].chain_marked,
            };
            scopes[i].chain_marked = scopes[i].marked || inherited;
        }
        // 3. facts: dropped when an ERROR is an ancestor of the name or the name itself is damaged
        let def_kind = |suffix: &str| {
            spec.defs
                .iter()
                .find(|(s, _)| *s == suffix)
                .map(|(_, k)| *k)
                .unwrap()
        };
        // a value binding goes last, so that it sees whether its name already is a definition: one declaration, one symbol
        facts.sort_by_key(|f| f.def && VALUE_KINDS.contains(&def_kind(f.suffix)));
        let damaged = |n: Node| n.has_error() || n.is_error() || n.is_missing();
        let span = |n: Node| Span {
            start: n.start_byte() as u32,
            end: n.end_byte() as u32,
        };
        let mut defined: HashSet<usize> = HashSet::new(); // the name nodes that have a symbol
        let mut symbols: Vec<(Symbol, u32, u32)> = vec![]; // symbol, own scope, enclosing scope
        let mut sites: Vec<Site> = vec![];
        for f in &facts {
            let (Some(n), Some(it)) = (seen.get(&f.name.id()), seen.get(&f.item.id())) else {
                continue;
            };
            if n.in_error {
                continue;
            }
            if f.def {
                let kind = def_kind(f.suffix);
                let value = VALUE_KINDS.contains(&kind);
                if value && it.in_body {
                    continue;
                }
                let enclosing = it.enclosing;
                for bound in spec.rules.bound(f.name) {
                    if damaged(bound) || (value && defined.contains(&bound.id())) {
                        continue;
                    }
                    let Some(name) = spec.rules.name(bound, true, n.parent, text) else {
                        continue;
                    };
                    defined.insert(bound.id());
                    let qualified_name = match enclosing {
                        NONE => top(f.item, name),
                        s => format!("{}.{name}", scopes[s as usize].qualified),
                    };
                    let kind = spec.rules.symbol_kind(
                        kind,
                        f.item,
                        (enclosing != NONE).then(|| scopes[enclosing as usize].node),
                    );
                    symbols.push((
                        Symbol {
                            kind: kind.into(),
                            name: name.into(),
                            qualified_name,
                            name_span: span(bound),
                            item_span: span(f.item),
                            signature: None,
                            visibility: None,
                            attributes: vec![],
                            parent: None,
                        },
                        it.own,
                        enclosing,
                    ));
                }
            } else {
                if damaged(f.name) {
                    continue;
                }
                let Some(name) = spec.rules.name(f.name, false, n.parent, text) else {
                    continue;
                };
                let (_, first, _) = spec.refs.iter().find(|(s, _, _)| *s == f.suffix).unwrap();
                // a row of the table must exist for the kind a rule picks
                let edge_kind = spec
                    .rules
                    .ref_edge(f.suffix, f.name, n.parent)
                    .filter(|k| spec.refs.iter().any(|(s, e, _)| *s == f.suffix && e == k))
                    .unwrap_or(*first);
                let marked = match n.enclosing {
                    NONE => file_marked,
                    s => scopes[s as usize].chain_marked,
                };
                let suffix = f.suffix.split_once('.').map_or(f.suffix, |(_, s)| s);
                sites.push(Site {
                    span: span(f.name),
                    kind: format!(
                        "{}.{suffix}{}",
                        edge_kind.as_str(),
                        if marked { ".err" } else { "" }
                    ),
                    name: name.into(),
                    qualifier: spec.rules.qualifier(f.name, n.parent, text),
                });
            }
        }
        symbols.extend(
            spec.rules
                .side_symbols(path, text)
                .into_iter()
                .map(|s| (s, NONE, NONE)),
        );
        // output order (start byte, kind); a parent is the nearest enclosing scope that has a symbol
        symbols.sort_by(|a, b| {
            (a.0.item_span.start, &a.0.kind).cmp(&(b.0.item_span.start, &b.0.kind))
        });
        sites.sort_by(|a, b| (a.span.start, &a.kind).cmp(&(b.span.start, &b.kind)));
        let mut by_scope: HashMap<u32, usize> = HashMap::new();
        for (i, (_, own, _)) in symbols.iter().enumerate() {
            if *own != NONE {
                by_scope.insert(*own, i);
            }
        }
        let parents: Vec<Option<usize>> = symbols
            .iter()
            .map(|(_, _, enclosing)| {
                let mut s = *enclosing;
                while s != NONE {
                    if let Some(i) = by_scope.get(&s) {
                        return Some(*i);
                    }
                    s = scopes[s as usize].parent;
                }
                None
            })
            .collect();
        let symbols = symbols
            .into_iter()
            .zip(parents)
            .map(|((mut s, _, _), parent)| {
                s.parent = parent;
                s
            })
            .collect();
        Ok(Extracted {
            symbols,
            sites,
            ..Extracted::default()
        })
    }
}

impl Extractor for StaticQuery {
    fn name(&self) -> &'static str {
        self.spec.id
    }
    /// The constant 1: not read from the Spec, and never the trait default.
    fn tier(&self) -> u8 {
        1
    }
    /// The detector decides, as it does for Markdown; an extension it cannot decide without content stays unowned.
    fn language(&self, path: &str) -> Option<&'static str> {
        (crate::detect::detect(path, "") == self.spec.id).then_some(self.spec.id)
    }
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        self.extract_all(language, path, text)
            .map(|f| (f.symbols, f.sites))
    }
    fn extract_all(
        &self,
        _language: &str,
        path: &str,
        text: &str,
    ) -> Result<Extracted, ExtractionError> {
        self.run(path, text)
    }
    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        let spec = self.spec;
        let invalid = || {
            store::StoreError::Invalid(format!(
                "{}: a {} site of kind {:?} is not one of this adapter's",
                site.key.path, spec.id, site.key.kind
            ))
        };
        let mut parts = site.key.kind.split('.');
        let (edge_kind, suffix) = (
            parts.next().and_then(EdgeKind::parse).ok_or_else(invalid)?,
            parts.next().ok_or_else(invalid)?,
        );
        let err = match parts.next() {
            None => false,
            Some("err") if parts.next().is_none() => true,
            Some(_) => return Err(invalid()),
        };
        let (_, _, kinds) = spec
            .refs
            .iter()
            .find(|(s, k, _)| {
                *k == edge_kind && s.split_once('.').is_some_and(|(_, x)| x == suffix)
            })
            .ok_or_else(invalid)?;
        let list = (0..kinds.len())
            .map(|i| format!("?{}", i + 3))
            .collect::<Vec<_>>()
            .join(",");
        let params = || {
            let mut p: Vec<&str> = vec![spec.id, site.name.as_str()];
            p.extend(kinds.iter().copied());
            rusqlite::params_from_iter(p)
        };
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE language = ?1 AND name = ?2 AND kind IN ({list})
             ORDER BY path, name_start, kind, qualified_name, ordinal LIMIT {}",
            MAX_CANDIDATES + 1
        ))?;
        let targets: Vec<SymbolKey> = stmt
            .query_map(params(), |r| {
                Ok(SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut edge = Edge {
            site: site.key.clone(),
            kind: edge_kind,
            status: Status::Unresolved,
            reason: None,
            decider: spec.decider.into(),
            count: None,
            targets: vec![],
        };
        match targets.len() {
            // the definition that would answer an ERROR-marked site may be what the ERROR swallowed: no claim of absence
            0 => {
                edge.reason = Some(if err {
                    Reason::ParseError
                } else {
                    Reason::NoSuchTarget
                })
            }
            n if n > MAX_CANDIDATES => {
                let total: i64 = conn
                    .prepare_cached(&format!("SELECT count(*) FROM symbols WHERE language = ?1 AND name = ?2 AND kind IN ({list})"))?
                    .query_row(params(), |r| r.get(0))?;
                edge.reason = Some(Reason::AmbiguousName);
                edge.count = Some(total as u32);
            }
            n => {
                edge.status = Status::Candidate;
                edge.reason = Some(if site.qualifier.is_some() {
                    Reason::ReceiverUnknown
                } else if n == 1 {
                    Reason::ShortName
                } else {
                    Reason::AmbiguousName
                });
                edge.targets = targets;
            }
        }
        Ok(edge)
    }
}
