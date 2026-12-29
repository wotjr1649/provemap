//! TypeScript resolution from stored facts. A site's qualifier names the same-file declarations its first name binds;
//! import bindings are followed through module resolution ([Modules]) and the target module's export bindings,
//! `export * from` barrels and re-exports; members are found in namespaces, enums, modules, static class members and,
//! for `this`, the enclosing class and the classes it extends. A site is `resolved` only when these rules give one
//! declaration (several declarations of one merged symbol count as one, except overloads, whose call tsc decides by the
//! arguments); a member of any other receiver is `candidate` among the members of that name.

use super::extract::{DEEP_AT, ERROR_SCOPE, NS, TYPE, VALUE, meanings};
use super::modules::{IndexFs, Modules, bare};
use super::{Qual, kind, role, vis};
use crate::index::{Foreign, SiteRow};
use crate::model::{Edge, EdgeKind, Reason, Status, SymbolKey};
use crate::store;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The most lookups one site's resolution may take (imports, re-exports, barrels, members); beyond it the site is
/// not proven.
pub(crate) const MAX_WORK: u32 = 4096;
/// The most lookups nested in one another (a chain of re-exports or base classes).
pub(crate) const MAX_NESTING: u32 = 64;
/// More possible targets than this is `unresolved` with `ambiguous_name` (architecture §6).
pub(crate) const MAX_CANDIDATES: usize = 10;
/// The same for the members of a name whose receiver no rule follows, which match by name only: a larger set says
/// little about the target (spec A1 bounds the mean candidate set at 3).
pub(crate) const MAX_NAME_CANDIDATES: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sym {
    key: SymbolKey,
    name: String,
    start: u32,
    end: u32,
    signature: Option<String>,
    visibility: Option<String>,
    attributes: String,
    parent: Option<(String, String, u32)>,
}

impl Sym {
    fn kind(&self) -> &str {
        &self.key.kind
    }

    fn path(&self) -> &str {
        &self.key.path
    }

    fn sig(&self) -> &str {
        self.signature.as_deref().unwrap_or("")
    }

    fn is_static(&self) -> bool {
        self.attributes.contains("\"static\"")
    }

    fn own_key(&self) -> (String, String, u32) {
        (
            self.key.kind.clone(),
            self.key.qualified_name.clone(),
            self.key.ordinal,
        )
    }

    fn has(&self, attribute: &str) -> bool {
        self.attributes.contains(&format!("\"{attribute}\""))
    }

    /// Whether a function-like declaration takes `n` arguments (`true` for anything else).
    fn takes(&self, n: u32) -> bool {
        let Some(a) = self
            .attributes
            .split('"')
            .find_map(|s| s.strip_prefix("arity:"))
        else {
            return true;
        };
        let (min, max) = a.split_once(':').unwrap_or(("0", "*"));
        min.parse::<u32>().is_ok_and(|m| m <= n)
            && (max == "*" || max.parse::<u32>().is_ok_and(|m| n <= m))
    }

    fn function_like(&self) -> bool {
        matches!(self.kind(), kind::FUNCTION | kind::METHOD)
    }
}

/// The symbols of one file, with lookups by name start, by parent and by name.
#[derive(Default)]
struct FileSyms {
    syms: Vec<Sym>,
    by_start: HashMap<u32, Vec<usize>>,
    children: HashMap<(String, String, u32), Vec<usize>>,
    by_name: HashMap<String, Vec<usize>>,
    /// It declares something global (a script, or `declare global`), which declarations of other files may merge
    /// with.
    global: bool,
    /// It declares an ambient module (`declare module "m"`), which may augment another module.
    ambient: bool,
    /// It declares a namespace or an enum, whose bodies a module augmentation may add to.
    merges: bool,
    /// An `ERROR` or missing node marked its file scope ([ERROR_SCOPE]).
    error_scope: bool,
}

/// What a lookup found: declarations of one symbol (`doubt` unset), possible targets (`doubt` set), or nothing and
/// why.
#[derive(Clone, Debug, Default)]
struct Res {
    defs: Vec<Sym>,
    doubt: Option<Reason>,
    why: Option<Reason>,
    /// The receiver is unknown: the caller falls back to the members of that name.
    unknown: bool,
    /// The keys of `defs`, for [Res::add].
    seen: HashSet<SymbolKey>,
}

impl Res {
    fn of(s: Sym) -> Res {
        Res {
            defs: vec![s],
            ..Res::default()
        }
    }

    fn none(why: Reason) -> Res {
        Res {
            why: Some(why),
            ..Res::default()
        }
    }

    fn unknown() -> Res {
        Res {
            unknown: true,
            ..Res::default()
        }
    }

    fn add(&mut self, other: Res) {
        if self.seen.len() != self.defs.len() {
            self.seen = self.defs.iter().map(|d| d.key.clone()).collect();
        }
        for d in other.defs {
            if self.seen.insert(d.key.clone()) {
                self.defs.push(d);
            }
        }
        self.doubt = self.doubt.or(other.doubt);
        self.why = self.why.or(other.why);
        self.unknown |= other.unknown;
    }
}

/// The resolver's view of one graph state: the module resolver and every symbol table and answer it has loaded. It is
/// valid while the connection's change counter stays the same, which holds for the whole resolution step of a write
/// transaction (the indexer writes edges only after resolving every site); the next state builds a new one.
pub(super) struct World {
    stamp: (usize, u64),
    modules: Modules,
    files: HashMap<String, Arc<FileSyms>>,
    /// What a module exports under a name, with the work it took and how deep it nested ([R::export_of]).
    exports: HashMap<(String, String), (Res, u32, u32)>,
    by_name: HashMap<(String, &'static str), Vec<Sym>>,
    /// The classes and interfaces that extend or implement each type ([R::subtypes]).
    subtypes: Option<Arc<Subtypes>>,
    building_subtypes: bool,
    /// [R::narrowed_import] by import binding.
    narrowed_imports: HashMap<SymbolKey, bool>,
    /// The edges of sites that fall back to the members of their name ([R::by_name_edge]), and the spans of those
    /// members by name.
    name_edges: HashMap<NameEdgeKey, Edge>,
    name_spans: HashMap<String, HashSet<(String, u32, u32)>>,
    /// [R::redeclared] by (types, member name).
    redeclared: HashMap<(Vec<SymbolKey>, String), Option<Vec<Sym>>>,
    /// The files a `declare module` may add to: those it resolves to and those they re-export from.
    augmented: Option<Arc<HashSet<String>>>,
    /// The names of the ambient modules script files declare ([R::import]).
    ambient: Option<Arc<HashSet<String>>>,
    /// [R::allow_js].
    allow_js: Option<bool>,
    /// [R::foreign].
    foreign: Option<bool>,
}

impl World {
    /// The file a specifier written in `from` names, if it names one of the graph.
    pub(super) fn target(&mut self, from: &str, spec: &str, require: bool) -> Option<String> {
        self.modules.resolve(from, spec, require).ok()
    }

    fn new(conn: &Connection, stamp: (usize, u64), foreign: &Foreign) -> store::Result<World> {
        let mut stmt = conn.prepare_cached("SELECT path FROM files")?;
        // a path another partition owns is not in this view: it may exist, whatever the index holds of it
        let paths = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .filter(|p| p.as_ref().map_or(true, |p| !foreign(p)))
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let mut stmt = conn.prepare_cached(
            "SELECT path, signature FROM symbols WHERE language = 'typescript' AND kind = ?1",
        )?;
        let texts = stmt
            .query_map([kind::CONFIG], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .filter_map(|r| match r {
                Ok((p, Some(t))) => Some(Ok((p, t))),
                Ok(_) => None,
                Err(e) => Some(Err(e)),
            })
            .collect::<rusqlite::Result<HashMap<String, String>>>()?;
        let walked = store::walk_inputs_for(conn, "typescript")?;
        Ok(World {
            stamp,
            modules: Modules::new(IndexFs::new(paths, texts).foreign(foreign.clone()))
                .walked(walked.as_deref()),
            files: HashMap::new(),
            exports: HashMap::new(),
            by_name: HashMap::new(),
            subtypes: None,
            building_subtypes: false,
            redeclared: HashMap::new(),
            narrowed_imports: HashMap::new(),
            name_edges: HashMap::new(),
            name_spans: HashMap::new(),
            augmented: None,
            ambient: None,
            allow_js: None,
            foreign: None,
        })
    }
}

/// The classes and interfaces that extend or implement each type of the graph, and those that extend or implement
/// what is not followed (an expression, a value, a lookup cut short), which may be any type's.
struct Subtypes {
    /// The types of the graph each class or interface with heritage extends or implements.
    supers: HashMap<SymbolKey, Vec<SymbolKey>>,
    /// Those that extend or implement what is not followed.
    wild: HashSet<SymbolKey>,
    /// The members of each of them by name, constructor parameter properties included: (declaration, member).
    by_name: HashMap<String, Vec<(SymbolKey, Sym)>>,
}

/// A site's name, edge kind, meanings, strictness, argument count and decider ([R::by_name_edge]).
type NameEdgeKey = (String, String, u8, bool, Option<u32>, bool, String);

const COLS: &str = "path, kind, qualified_name, ordinal, name, name_start, name_end, signature, visibility, attributes, \
                    parent_kind, parent_qualified_name, parent_ordinal";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Sym> {
    let pk: Option<String> = r.get(10)?;
    let pq: Option<String> = r.get(11)?;
    let po: Option<u32> = r.get(12)?;
    Ok(Sym {
        key: SymbolKey {
            path: r.get(0)?,
            kind: r.get(1)?,
            qualified_name: r.get(2)?,
            ordinal: r.get(3)?,
        },
        name: r.get(4)?,
        start: r.get(5)?,
        end: r.get(6)?,
        signature: r.get(7)?,
        visibility: r.get(8)?,
        attributes: r.get(9)?,
        parent: match (pk, pq, po) {
            (Some(k), Some(q), Some(o)) => Some((k, q, o)),
            _ => None,
        },
    })
}

/// The resolver's view of the graph as it is now, kept in `world`.
pub(super) fn world<'a>(
    world: &'a mut Option<World>,
    conn: &Connection,
    foreign: &Foreign,
) -> store::Result<&'a mut World> {
    let stamp = (std::ptr::from_ref(conn) as usize, conn.total_changes());
    if world.as_ref().is_none_or(|w| w.stamp != stamp) {
        #[cfg(feature = "index-diagnostics")]
        crate::diagnostics::count("typescript_world_rebuilds", 1);
        *world = Some(index_measure!(
            "typescript_world_rebuild",
            World::new(conn, stamp, foreign)
        )?);
    }
    Ok(world.as_mut().expect("just built"))
}

/// Each `declare module` of the graph: the file that writes it and the name it declares.
pub(super) fn ambient_modules(conn: &Connection) -> store::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT path, name FROM symbols WHERE language IN ('typescript', 'javascript') AND kind = ?1",
    )?;
    let modules = stmt.query_map([kind::AMBIENT_MODULE], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    Ok(modules.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn resolve(
    slot: &mut Option<World>,
    conn: &Connection,
    site: &SiteRow,
    foreign: &Foreign,
) -> store::Result<Edge> {
    let w = world(slot, conn, foreign)?;
    let mut r = R {
        w,
        conn,
        work: 0,
        nesting: 0,
        peak: 0,
        cut: false,
        here: site.key.path.clone(),
    };
    r.site(site)
}

struct R<'a> {
    w: &'a mut World,
    conn: &'a Connection,
    work: u32,
    nesting: u32,
    /// The deepest nesting a lookup has ticked at.
    peak: u32,
    /// A cycle or a bound cut a lookup short: what it found is not kept for other sites, and the site is not proven.
    cut: bool,
    /// The path of the site being resolved.
    here: String,
}

impl R<'_> {
    fn file(&mut self, path: &str) -> store::Result<Arc<FileSyms>> {
        if let Some(f) = self.w.files.get(path) {
            return Ok(f.clone());
        }
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND path = ?1"
        ))?;
        let syms = stmt
            .query_map([path], row)?
            .collect::<rusqlite::Result<Vec<Sym>>>()?;
        let mut f = FileSyms::default();
        for (i, s) in syms.iter().enumerate() {
            f.by_start.entry(s.start).or_default().push(i);
            f.by_name.entry(s.name.clone()).or_default().push(i);
            if let Some(p) = &s.parent {
                f.children.entry(p.clone()).or_default().push(i);
            }
            f.global |= s.visibility.as_deref() == Some(vis::GLOBAL);
            f.ambient |= s.kind() == kind::AMBIENT_MODULE;
            f.merges |= matches!(s.kind(), kind::NAMESPACE | kind::ENUM);
            f.error_scope |= s.kind() == kind::MODULE && s.has(ERROR_SCOPE);
        }
        f.syms = syms;
        let f = Arc::new(f);
        self.w.files.insert(path.to_string(), f.clone());
        Ok(f)
    }

    /// Symbols of `kind` (`property` and `method` for members) named `name` anywhere, in key order.
    fn named(&mut self, name: &str, which: &'static str) -> store::Result<Vec<Sym>> {
        let key = (name.to_string(), which);
        if let Some(v) = self.w.by_name.get(&key) {
            return Ok(v.clone());
        }
        let sql = match which {
            "member" => format!(
                "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND name = ?1 AND kind IN ('{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::METHOD,
                kind::PROPERTY
            ),
            // declarations that merge with a class
            "merge" => format!(
                "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND name = ?1 AND kind IN ('{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::INTERFACE,
                kind::NAMESPACE
            ),
            // the named types a declaration may have
            "typedecl" => format!(
                "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND name = ?1 AND kind IN ('{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::TYPE,
                kind::INTERFACE
            ),
            // what a call may name
            "callable" => format!(
                "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND name = ?1 AND kind IN ('{}', '{}', '{}', '{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::FUNCTION,
                kind::METHOD,
                kind::VARIABLE,
                kind::PROPERTY,
                kind::PARAMETER
            ),
            _ => format!(
                "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND name = ?1 AND visibility = '{}' ORDER BY path, kind, qualified_name, ordinal",
                vis::GLOBAL
            ),
        };
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut v = stmt
            .query_map([name], row)?
            .collect::<rusqlite::Result<Vec<Sym>>>()?;
        if which == "member" {
            // a constructor parameter property is a member too
            let mut stmt = self.conn.prepare_cached(&format!(
                "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND name = ?1 AND kind = '{}' AND attributes LIKE '%\"property\"%' ORDER BY path, kind, qualified_name, ordinal",
                kind::PARAMETER
            ))?;
            v.extend(
                stmt.query_map([name], row)?
                    .collect::<rusqlite::Result<Vec<Sym>>>()?,
            );
            v.sort_by(|a, b| a.key.cmp(&b.key));
        }
        self.w.by_name.insert(key, v.clone());
        Ok(v)
    }

    fn tick(&mut self) -> bool {
        self.work += 1;
        self.peak = self.peak.max(self.nesting);
        if self.work > crate::settings::get().graph.typescript.resolve_max_work
            || self.nesting > crate::settings::get().graph.typescript.resolve_max_nesting
        {
            self.cut = true;
            return false;
        }
        true
    }

    /// The declarations of a file whose name starts at `at`.
    fn binding(&mut self, path: &str, at: u32) -> store::Result<Vec<Sym>> {
        let f = self.file(path)?;
        Ok(f.by_start
            .get(&at)
            .into_iter()
            .flatten()
            .map(|&i| f.syms[i].clone())
            .filter(|s| {
                !matches!(
                    s.kind(),
                    kind::MODULE | kind::CONFIG | kind::EXPORT | kind::EXPORT_STAR
                )
            })
            .collect())
    }

    fn children(&mut self, s: &Sym) -> store::Result<Vec<Sym>> {
        let f = self.file(s.path())?;
        Ok(f.children
            .get(&s.own_key())
            .into_iter()
            .flatten()
            .map(|&i| f.syms[i].clone())
            .collect())
    }

    fn module_of(&mut self, path: &str) -> store::Result<Res> {
        let f = self.file(path)?;
        Ok(match f.syms.iter().find(|s| s.kind() == kind::MODULE) {
            Some(m) => Res::of(m.clone()),
            None => Res::none(Reason::NoSuchTarget),
        })
    }

    /// Follows an import or import-alias binding to what it names; any other declaration is itself.
    fn follow(&mut self, s: Sym) -> store::Result<Res> {
        if !self.tick() {
            return Ok(Res::none(Reason::AmbiguousName));
        }
        match s.kind() {
            kind::IMPORT => {
                let (name, spec) = s.sig().split_once('\t').unwrap_or(("", ""));
                let (name, spec) = (name.to_string(), spec.to_string());
                self.import(s.path(), &spec, &name)
            }
            kind::IMPORT_ALIAS => {
                let (at, chain) = s.sig().split_once('\t').unwrap_or(("", ""));
                let at: Vec<u32> = at.split(',').filter_map(|n| n.parse().ok()).collect();
                let segs: Vec<String> = chain.split('.').map(str::to_string).collect();
                let path = s.path().to_string();
                // an alias may name an alias, itself included, with no `export_of` between them
                self.nesting += 1;
                let r = self.chain(&path, &at, &segs, VALUE | NS);
                self.nesting -= 1;
                r
            }
            _ => Ok(Res::of(s)),
        }
    }

    /// The first name of a chain bound at `at` in `path`, then each member.
    fn chain(&mut self, path: &str, at: &[u32], segs: &[String], ns: u8) -> store::Result<Res> {
        let Some((first, rest)) = segs.split_first() else {
            return Ok(Res::none(Reason::NoSuchTarget));
        };
        let deep = at.contains(&DEEP_AT);
        let at: Vec<u32> = at.iter().copied().filter(|&a| a != DEEP_AT).collect();
        let at = at.as_slice();
        if at.len() > crate::settings::get().graph.typescript.max_declarations {
            self.cut = true;
            return Ok(Res::none(Reason::AmbiguousName));
        }
        let mut res = Res::default();
        for &a in at {
            for s in self.binding(path, a)? {
                if s.name == *first {
                    res.add(self.follow(s)?);
                }
            }
        }
        if at.is_empty() {
            res = self.global(first, ns)?;
        }
        // a module augmentation may add to a namespace or enum the lookup left, or declare the global it found
        let augment = self.may_augment(path, at.is_empty())?;
        for seg in rest {
            if res.defs.is_empty() || res.unknown {
                return Ok(res);
            }
            res = self.members(&res, seg)?;
        }
        if augment || deep {
            res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
        }
        Ok(res)
    }

    fn import(&mut self, from: &str, spec: &str, name: &str) -> store::Result<Res> {
        let target = match self.w.modules.resolve(from, spec, name == "=") {
            Ok(t) => t,
            Err(why) => return Ok(Res::none(why)),
        };
        // tsc binds a bare specifier to an ambient module of that name before the file it resolves to: one an indexed
        // script file declares, or one a file the walk did not read may declare (an installed package, in the root or
        // above it, an ignored file, a link's target; architecture §7)
        if bare(spec) {
            let (ambient, js) = (self.ambient()?, self.allow_js()?);
            if ambient.contains(spec)
                || ambient.contains("")
                || self.foreign()?
                || self.w.modules.package_ambient(spec, js)
            {
                return Ok(Res::none(Reason::CfgUnknown));
            }
        }
        if name == "=" && is_typescript(&target) {
            // `import x = require(…)`: what the module's `export =` names, else the module
            let f = self.file(&target)?;
            if let Some(e) = f
                .syms
                .iter()
                .find(|s| s.kind() == kind::EXPORT && s.name == "=")
                .cloned()
            {
                // `export =` may name another `require` alias, with no `export_of` between them
                self.nesting += 1;
                let r = self.follow_export(&e);
                self.nesting -= 1;
                let mut r = r?;
                if f.error_scope {
                    r.doubt = r.doubt.or(Some(Reason::AmbiguousName));
                }
                return Ok(r);
            }
        }
        if name == "*" || name == "=" || !is_typescript(&target) {
            // a namespace import, `import x = require(…)`, or a JSON module's default
            return self.module_of(&target);
        }
        self.export_of(&target, name)
    }

    /// What a module exports under `name`: its exported declarations, export bindings, and the `export *` barrels it
    /// re-exports (a name two barrels export differently is exported by neither).
    fn export_of(&mut self, path: &str, name: &str) -> store::Result<Res> {
        let key = (path.to_string(), name.to_string());
        if let Some((r, cost, depth)) = self.w.exports.get(&key).cloned() {
            // a kept answer costs the work it took and nests as deep, so whether the bounds cut a site does not
            // depend on what the sites resolved before it left here
            self.work += cost;
            self.peak = self.peak.max(self.nesting + depth);
            if self.work > crate::settings::get().graph.typescript.resolve_max_work
                || self.nesting + depth
                    > crate::settings::get().graph.typescript.resolve_max_nesting
            {
                self.cut = true;
                return Ok(Res::none(Reason::AmbiguousName));
            }
            return Ok(r);
        }
        let (start, outer_peak) = (self.work, std::mem::replace(&mut self.peak, self.nesting));
        let outer_cut = std::mem::take(&mut self.cut);
        let r = if self.tick() {
            self.nesting += 1;
            let r = self.compute_export(path, name);
            self.nesting -= 1;
            r?
        } else {
            Res::none(Reason::AmbiguousName)
        };
        if !self.cut {
            let depth = self.peak - self.nesting;
            self.w
                .exports
                .insert(key, (r.clone(), self.work - start, depth));
        }
        self.peak = self.peak.max(outer_peak);
        self.cut |= outer_cut;
        Ok(r)
    }

    fn compute_export(&mut self, path: &str, name: &str) -> store::Result<Res> {
        let f = self.file(path)?;
        let mut res = Res::default();
        let top: Vec<Sym> = f
            .syms
            .iter()
            .filter(|s| s.parent.is_none() && s.name == name)
            .cloned()
            .collect();
        // a module's own export of the name shadows `export *`, even when it finds nothing
        let mut explicit = false;
        for s in top {
            match s.kind() {
                kind::EXPORT => {
                    explicit = true;
                    res.add(self.follow_export(&s)?)
                }
                kind::EXPORT_STAR | kind::MODULE | kind::CONFIG => {}
                kind::IMPORT_ALIAS if s.visibility.as_deref() == Some(vis::EXPORT) => {
                    explicit = true;
                    res.add(self.follow(s)?)
                }
                _ if s.visibility.as_deref() == Some(vis::EXPORT) => {
                    explicit = true;
                    res.add(Res::of(s))
                }
                _ => {}
            }
        }
        if !explicit && name != "default" {
            let stars: Vec<Sym> = f
                .syms
                .iter()
                .filter(|s| s.kind() == kind::EXPORT_STAR)
                .cloned()
                .collect();
            let mut found: Vec<Res> = vec![];
            for s in stars {
                let r = self.import(path, s.sig(), name)?;
                if !r.defs.is_empty() {
                    found.push(r);
                }
            }
            match found.len() {
                0 => {}
                1 => res = found.pop().unwrap_or_default(),
                _ => {
                    let mut all = Res::default();
                    let first = found[0].defs.clone();
                    let same = found.iter().all(|r| r.defs == first);
                    for r in found {
                        all.add(r);
                    }
                    if !same {
                        all.doubt = Some(Reason::AmbiguousName);
                    }
                    res = all;
                }
            }
        }
        if res.defs.is_empty() && res.why.is_none() {
            res.why = Some(Reason::NoSuchTarget);
        }
        // error recovery in the module may have dropped an export or reshaped one: nothing it exports is proven
        if f.error_scope {
            res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
        }
        Ok(res)
    }

    fn follow_export(&mut self, s: &Sym) -> store::Result<Res> {
        let sig = s.sig().to_string();
        let mut parts = sig.split('\t');
        match parts.next() {
            Some("local") => {
                // every declaration of the name; none for a name the module does not declare (a global)
                let at: Vec<u32> = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|n| n.parse().ok())
                    .collect();
                // the lookup passed a scope with an `ERROR`: what it found is not every declaration of the name
                let deep = at.contains(&DEEP_AT);
                let at: Vec<u32> = at.into_iter().filter(|&a| a != DEEP_AT).collect();
                if at.is_empty() {
                    return Ok(Res::none(Reason::NoSuchTarget));
                }
                if at.len() > crate::settings::get().graph.typescript.max_declarations {
                    self.cut = true;
                    return Ok(Res::none(Reason::AmbiguousName));
                }
                let mut res = Res::default();
                let path = s.path().to_string();
                for a in at {
                    for b in self.binding(&path, a)? {
                        res.add(self.follow(b)?);
                    }
                }
                if deep {
                    res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
                }
                Ok(res)
            }
            Some("from") => {
                let name = parts.next().unwrap_or("").to_string();
                // the rest, with the mark of import attributes
                let spec = parts.collect::<Vec<_>>().join("\t");
                let path = s.path().to_string();
                self.import(&path, &spec, &name)
            }
            _ => Ok(Res::none(Reason::NoSuchTarget)),
        }
    }

    /// Global declarations of a name: the top level of script files and `declare global`. They are never a proof:
    /// TypeScript's own library may declare the name too, and a file sees only the globals of its program.
    fn global(&mut self, name: &str, ns: u8) -> store::Result<Res> {
        let all = self.named(name, "global")?;
        let defs: Vec<Sym> = all
            .into_iter()
            .filter(|s| meanings(s.kind()) & ns != 0)
            .collect();
        Ok(if defs.is_empty() {
            Res::none(Reason::External)
        } else {
            Res {
                defs,
                doubt: Some(Reason::AmbiguousName),
                ..Res::default()
            }
        })
    }

    /// The member `name` of what `res` found.
    fn members(&mut self, res: &Res, name: &str) -> store::Result<Res> {
        let mut out = Res::default();
        for c in res.defs.clone() {
            if !self.tick() {
                return Ok(Res::none(Reason::AmbiguousName));
            }
            match c.kind() {
                kind::MODULE => out.add(self.export_of(c.path(), name)?),
                kind::NAMESPACE | kind::AMBIENT_MODULE => {
                    for m in self.children(&c)? {
                        if m.name == name && m.visibility.as_deref() == Some(vis::EXPORT) {
                            out.add(self.follow(m)?);
                        }
                    }
                }
                kind::ENUM => {
                    for m in self.children(&c)? {
                        if m.name == name && m.kind() == kind::ENUM_MEMBER {
                            out.add(Res::of(m));
                        }
                    }
                }
                kind::CLASS => {
                    let own: Vec<Sym> = self
                        .children(&c)?
                        .into_iter()
                        .filter(|m| m.name == name && m.is_static())
                        .collect();
                    if own.is_empty() {
                        // an inherited static member, or one of a merged namespace: not followed
                        out.unknown = true;
                    }
                    for m in own {
                        out.add(Res::of(m));
                    }
                }
                kind::VARIABLE | kind::PARAMETER | kind::PROPERTY
                    if c.sig().contains('\t') || c.sig() == "object" =>
                {
                    out.add(self.typed_member(&c, name)?);
                }
                _ => out.unknown = true,
            }
        }
        if res.doubt.is_some() {
            out.doubt = out.doubt.or(res.doubt);
        }
        if out.defs.is_empty() && !out.unknown && out.why.is_none() {
            out.why = Some(Reason::NoSuchTarget);
        }
        Ok(out)
    }

    /// The member `name` of what a variable, parameter or property holds (its signature `type\t…`, `new\t…` or
    /// `object`). A narrowing may give the receiver another type (a subtype, or any type assignable to the declared
    /// one), so the member is never proven: the candidates (`ambiguous_name`) are the declared type's member (a
    /// class's own or inherited through `extends`, an interface's or type literal's own) and its redeclarations in
    /// the classes and interfaces of the graph that extend or implement the type ([R::redeclared]). `unknown`
    /// (members by name) when the type, a class it extends or what may merge with it is not followed, or the member is
    /// not found.
    fn typed_member(&mut self, holder: &Sym, name: &str) -> store::Result<Res> {
        let narrowable = |mut r: Res| {
            r.doubt = r.doubt.or(Some(Reason::AmbiguousName));
            r
        };
        if holder.sig() == "object" {
            let found: Vec<Sym> = self
                .children(holder)?
                .into_iter()
                .filter(|m| m.name == name && matches!(m.kind(), kind::METHOD | kind::PROPERTY))
                .collect();
            if found.is_empty() {
                // a member of `Object.assign`'s target, or a spread
                return Ok(Res::unknown());
            }
            let mut out = Res::default();
            for m in found {
                out.add(Res::of(m));
            }
            return Ok(narrowable(out));
        }
        let sig = holder.sig().to_string();
        let mut parts = sig.splitn(3, '\t');
        let (Some(how), Some(at), Some(chain)) = (parts.next(), parts.next(), parts.next()) else {
            return Ok(Res::unknown());
        };
        let at: Vec<u32> = at.split(',').filter_map(|n| n.parse().ok()).collect();
        let segs: Vec<String> = chain.split('.').map(str::to_string).collect();
        let ns = match (how, segs.len()) {
            ("type", 1) => TYPE,
            ("type", _) => NS,
            ("new", 1) => VALUE,
            _ => VALUE | NS,
        };
        self.nesting += 1;
        let types = self.chain(holder.path(), &at, &segs, ns);
        self.nesting -= 1;
        let mut types = types?;
        if how == "type" {
            // a type name names the declarations with the type meaning
            types.defs.retain(|t| meanings(t.kind()) & TYPE != 0);
        }
        let wanted = |k: &str| match how {
            "new" => k == kind::CLASS,
            _ => matches!(k, kind::CLASS | kind::INTERFACE | kind::TYPE),
        };
        if types.defs.is_empty()
            || types.doubt.is_some()
            || types.unknown
            || !types.defs.iter().all(|t| wanted(t.kind()))
        {
            return Ok(Res::unknown());
        }
        for t in &types.defs {
            // an interface a declaration elsewhere may merge with (a module augmentation, a global)
            if t.kind() == kind::INTERFACE && self.merged_with(t, kind::INTERFACE)?.is_none() {
                return Ok(Res::unknown());
            }
        }
        let mut decls = types.defs.clone();
        for t in &types.defs {
            if t.kind() == kind::CLASS {
                // the interfaces merged with a class: what extends them also narrows it
                decls.extend(self.merged_with(t, kind::INTERFACE)?.unwrap_or_default());
            }
        }
        let mut out = Res::default();
        for t in types.defs.clone() {
            if t.kind() == kind::CLASS {
                self.nesting += 1;
                let r = self.class_member(&t, name, false);
                self.nesting -= 1;
                out.add(r?);
            } else {
                let found: Vec<Sym> = self
                    .children(&t)?
                    .into_iter()
                    .filter(|m| m.name == name && matches!(m.kind(), kind::METHOD | kind::PROPERTY))
                    .collect();
                if found.is_empty() {
                    // an inherited member, or one of another declaration merged with this one
                    out.unknown = true;
                } else if t.kind() == kind::TYPE && found.len() > 1 {
                    // members of a union's branches: the one a narrowing leaves is not known here
                    out.doubt = Some(Reason::AmbiguousName);
                }
                for m in found {
                    out.add(Res::of(m));
                }
            }
        }
        if out.unknown {
            // a member some of the types do not declare: not proven
            out.defs.clear();
        }
        if out.defs.is_empty() || out.unknown {
            return Ok(out);
        }
        match self.redeclared(&decls, name)? {
            Some(subs) => {
                for s in subs {
                    out.add(Res::of(s));
                }
                Ok(narrowable(out))
            }
            None => Ok(Res::unknown()),
        }
    }

    /// The classes and interfaces of the graph that extend or implement each type, built once per graph state with
    /// work bounds of its own per declaration.
    fn subtypes(&mut self) -> store::Result<Arc<Subtypes>> {
        if let Some(s) = &self.w.subtypes {
            return Ok(s.clone());
        }
        self.w.building_subtypes = true;
        let out = self.build_subtypes();
        self.w.building_subtypes = false;
        let out = Arc::new(out?);
        self.w.subtypes = Some(out.clone());
        Ok(out)
    }

    fn build_subtypes(&mut self) -> store::Result<Subtypes> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLS} FROM symbols WHERE language = 'typescript' AND kind IN ('{}', '{}') AND attributes LIKE '%\"super:%' \
             ORDER BY path, kind, qualified_name, ordinal",
            kind::CLASS,
            kind::INTERFACE
        ))?;
        let syms = stmt
            .query_map([], row)?
            .collect::<rusqlite::Result<Vec<Sym>>>()?;
        let mut out = Subtypes {
            supers: HashMap::new(),
            wild: HashSet::new(),
            by_name: HashMap::new(),
        };
        for s in syms {
            for m in self.children(&s)? {
                if matches!(m.kind(), kind::METHOD | kind::PROPERTY) {
                    if m.name == "constructor" {
                        for p in self.children(&m)? {
                            if p.attributes.contains("\"property\"") {
                                out.by_name
                                    .entry(p.name.clone())
                                    .or_default()
                                    .push((s.key.clone(), p));
                            }
                        }
                    }
                    out.by_name
                        .entry(m.name.clone())
                        .or_default()
                        .push((s.key.clone(), m));
                }
            }
            let supers: Vec<String> = s
                .attributes
                .split('"')
                .filter_map(|a| a.strip_prefix("super:"))
                .map(str::to_string)
                .collect();
            let mut wild = false;
            for sup in supers {
                let mut parts = sup.splitn(3, '/');
                let (Some(ns), Some(at), Some(chain)) = (parts.next(), parts.next(), parts.next())
                else {
                    wild = true;
                    continue;
                };
                let ns: u8 = ns.parse().unwrap_or(VALUE | NS);
                let at: Vec<u32> = at.split(',').filter_map(|n| n.parse().ok()).collect();
                let segs: Vec<String> = chain.split('.').map(str::to_string).collect();
                let mut sub = R {
                    w: &mut *self.w,
                    conn: self.conn,
                    work: 0,
                    nesting: 0,
                    peak: 0,
                    cut: false,
                    here: self.here.clone(),
                };
                let r = sub.chain(s.path(), &at, &segs, ns)?;
                if sub.cut
                    || r.doubt.is_some()
                    || r.unknown
                    || r.defs
                        .iter()
                        .any(|t| !matches!(t.kind(), kind::CLASS | kind::INTERFACE | kind::TYPE))
                {
                    // a mixin, a class held by a value, or a lookup cut short: it may extend anything
                    wild = true;
                    continue;
                }
                // nothing found: a type outside the graph, which no type of the graph is a supertype of
                out.supers
                    .entry(s.key.clone())
                    .or_default()
                    .extend(r.defs.into_iter().map(|t| t.key));
            }
            if wild {
                out.wild.insert(s.key.clone());
            }
        }
        Ok(out)
    }

    /// The redeclarations of the member `name` in the classes and interfaces of the graph that extend or implement
    /// these types, directly or not, or that extend what is not followed: of the declarations of the name, those whose
    /// supertypes reach one; none (not proven) past [MAX_WORK] supertypes visited. Cached per graph state.
    fn redeclared(&mut self, types: &[Sym], name: &str) -> store::Result<Option<Vec<Sym>>> {
        let mut keys: Vec<SymbolKey> = types.iter().map(|t| t.key.clone()).collect();
        keys.sort();
        let cache = (keys, name.to_string());
        if let Some(r) = self.w.redeclared.get(&cache) {
            return Ok(r.clone());
        }
        if self.w.building_subtypes {
            // a base of the index being built is read through the index: not followed, and nothing is kept
            self.cut = true;
            return Ok(None);
        }
        let idx = self.subtypes()?;
        let targets: HashSet<&SymbolKey> = cache.0.iter().collect();
        let mut work = 0;
        // members found, cloned only once the bound holds
        let mut found: Option<Vec<&Sym>> = Some(vec![]);
        'decls: for (owner, m) in idx.by_name.get(name).into_iter().flatten() {
            let mut todo = vec![owner];
            let mut seen = HashSet::new();
            while let Some(k) = todo.pop() {
                if !seen.insert(k) {
                    continue;
                }
                work += 1;
                if work > crate::settings::get().graph.typescript.resolve_max_work {
                    found = None;
                    break 'decls;
                }
                let supers = idx.supers.get(k).into_iter().flatten();
                if idx.wild.contains(k) || supers.clone().any(|p| targets.contains(p)) {
                    if let Some(f) = found.as_mut() {
                        f.push(m);
                    }
                    continue 'decls;
                }
                todo.extend(supers);
            }
        }
        let out: Option<Vec<Sym>> = found.map(|f| f.into_iter().cloned().collect());
        self.w.redeclared.insert(cache, out.clone());
        Ok(out)
    }

    /// (Reads the `javascript` partition's `ambient_module` and `reference` symbols too, and no other kind of it: tier-1 adapter contract
    /// §3, JavaScript ownership transition, step 2.)
    ///
    /// The names of the ambient modules declared at the top level of script files (`declare module 'x'` in a module
    /// file augments the module instead), JavaScript files only when [R::allow_js]; `""` when one may declare any (an
    /// indexed file whose text was not read, or a JavaScript file that cannot be lexed).
    fn ambient(&mut self) -> store::Result<Arc<HashSet<String>>> {
        if let Some(a) = &self.w.ambient {
            return Ok(a.clone());
        }
        let js = self.allow_js()?;
        let counts = |p: &str| is_typescript(p) || (js && is_javascript(p));
        let mut stmt = self
            .conn
            .prepare_cached("SELECT path, name FROM symbols WHERE language IN ('typescript', 'javascript') AND kind = ?1 AND visibility = ?2")?;
        let mut names = stmt
            .query_map([kind::AMBIENT_MODULE, vis::GLOBAL], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .filter(|r| r.as_ref().is_ok_and(|(p, _)| counts(p)) || r.is_err())
            .map(|r| r.map(|(_, n)| n))
            .collect::<rusqlite::Result<HashSet<String>>>()?;
        let mut stmt = self
            .conn
            .prepare_cached("SELECT path FROM files WHERE parse_status != 'ok'")?;
        let unread = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if unread.iter().any(|p| counts(p)) {
            names.insert(String::new());
        }
        let a = Arc::new(names);
        self.w.ambient = Some(a.clone());
        Ok(a)
    }

    /// The configs' paths and texts (`None` when not held), `.gitignore` files left out.
    fn configs(&mut self) -> store::Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT path, signature FROM symbols WHERE language = 'typescript' AND kind = ?1",
        )?;
        let configs = stmt
            .query_map([kind::CONFIG], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<(String, Option<String>)>>>()?;
        Ok(configs
            .into_iter()
            .filter(|(p, _)| !p.to_ascii_lowercase().ends_with(".gitignore"))
            .collect())
    }

    /// Whether some config may set `allowJs`, under which tsc takes JavaScript files into the program (tsc 7.0.2 binds a
    /// `declare module` in one, reporting an error, and ignores it otherwise): a `jsconfig*.json` (where it defaults to
    /// true), a config whose text names `allowJs` or `checkJs` (which implies it), or one that extends a config outside
    /// the root or in a package.
    /// shortcut: a relative `extends` whose target the index lacks is not counted; count it when such configs appear.
    fn allow_js(&mut self) -> store::Result<bool> {
        if let Some(a) = self.w.allow_js {
            return Ok(a);
        }
        let a = self.configs()?.iter().any(|(path, text)| {
            let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
            let Some(text) = text else { return true };
            let outside = |v: &serde_json::Value| {
                v.as_str()
                    .is_none_or(|e| !e.starts_with('.') || e.contains("node_modules"))
            };
            let lower = text.to_ascii_lowercase();
            name.starts_with("jsconfig")
                || lower.contains("allowjs")
                || lower.contains("checkjs")
                || super::modules::parse_jsonc(text).is_none_or(|j| match &j["extends"] {
                    serde_json::Value::Null => false,
                    serde_json::Value::Array(a) => a.iter().any(outside),
                    v => outside(v),
                })
        });
        self.w.allow_js = Some(a);
        Ok(a)
    }

    /// Whether tsc may take into a program a file that neither the index nor a scan reads (architecture §7): a path
    /// an indexed config names that leaves the root ([`super::packages::config_leaves`]; a package's configs and
    /// `package.json` are checked by the scan), a `/// <reference path>` target (or a `types` one written as a path),
    /// or a module specifier in an indexed file (one in a JavaScript file under `allowJs`), that leaves the root. Such a
    /// file may declare any ambient module.
    fn foreign(&mut self) -> store::Result<bool> {
        if let Some(f) = self.w.foreign {
            return Ok(f);
        }
        let leaves = super::packages::leaves;
        let mut foreign = false;
        for (path, text) in self.configs()? {
            // one that cannot be read governs files answered `parse_error`, and only its own program takes what it
            // lists
            let Some(j) = text.as_deref().and_then(super::modules::parse_jsonc) else {
                continue;
            };
            foreign |= super::packages::config_leaves(&path, &j);
        }
        let js = self.allow_js()?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT path, name, signature FROM symbols WHERE language IN ('typescript', 'javascript') AND kind = ?1",
        )?;
        let refs = stmt
            .query_map([kind::REFERENCE], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<(String, String, Option<String>)>>>()?;
        foreign |= refs
            .iter()
            .any(|(path, target, attr)| match attr.as_deref() {
                // recorded only when it leaves the root
                Some("spec") => true,
                Some("jsspec") => js,
                Some("path") => leaves(path, target, true),
                Some("jspath") => js && leaves(path, target, true),
                Some("jstypes") => js && super::packages::leaves_anywhere(target),
                _ => super::packages::leaves_anywhere(target),
            });
        self.w.foreign = Some(foreign);
        Ok(foreign)
    }

    /// Whether a `declare module` may add to what a lookup in `path` found: the file is augmented, and the lookup found
    /// a global or may have left a namespace or enum body.
    fn may_augment(&mut self, path: &str, global: bool) -> store::Result<bool> {
        if self.w.augmented.is_none() {
            let modules = ambient_modules(self.conn)?;
            let mut set = HashSet::new();
            let mut todo = vec![];
            for (p, spec) in modules {
                if let Ok(t) = self.w.modules.resolve(&p, &spec, false) {
                    todo.push(t);
                }
            }
            // an augmentation also merges into what the module re-exports (`export *`, `export { … } from`)
            while let Some(t) = todo.pop() {
                if !set.insert(t.clone()) || !is_typescript(&t) {
                    continue;
                }
                let f = self.file(&t)?;
                for s in &f.syms {
                    let spec = match s.kind() {
                        kind::EXPORT_STAR => Some(s.sig()),
                        kind::EXPORT => s
                            .sig()
                            .strip_prefix("from\t")
                            .and_then(|r| r.split_once('\t'))
                            .map(|(_, spec)| spec),
                        _ => None,
                    };
                    if let Some(spec) = spec
                        && let Ok(u) = self.w.modules.resolve(&t, spec, false)
                    {
                        todo.push(u);
                    }
                }
            }
            self.w.augmented = Some(Arc::new(set));
        }
        if !self.w.augmented.as_ref().is_some_and(|a| a.contains(path)) {
            return Ok(false);
        }
        Ok(global || self.file(path)?.merges)
    }

    /// The classes a class extends; none when it extends nothing or what it extends is not followed.
    fn bases(&mut self, class: &Sym) -> store::Result<Option<Vec<Sym>>> {
        let sig = class.sig().to_string();
        let Some(rest) = sig.strip_prefix("extends\t") else {
            return Ok(None);
        };
        let (at, chain) = rest.split_once('\t').unwrap_or(("", ""));
        let at: Vec<u32> = at.split(',').filter_map(|n| n.parse().ok()).collect();
        let segs: Vec<String> = chain.split('.').map(str::to_string).collect();
        self.nesting += 1;
        let base = self.chain(class.path(), &at, &segs, VALUE);
        self.nesting -= 1;
        let base = base?;
        let classes: Vec<Sym> = base
            .defs
            .iter()
            .filter(|s| s.kind() == kind::CLASS)
            .cloned()
            .collect();
        Ok((!classes.is_empty() && base.doubt.is_none()).then_some(classes))
    }

    /// The declarations of kind `which` (interfaces or namespaces) merged with a class: those of its name beside it;
    /// none (not proven) when another of its name may merge with it: one elsewhere in the file (another body of the
    /// class's namespace), or in another file where either declares something global or the other declares an ambient
    /// module (a module augmentation).
    fn merged_with(&mut self, class: &Sym, which: &str) -> store::Result<Option<Vec<Sym>>> {
        let mut out = vec![];
        let global = self.file(class.path())?.global;
        for s in self.named(&class.name, "merge")? {
            if s.kind() != which {
                continue;
            }
            if s.path() == class.path() {
                if s.parent != class.parent {
                    return Ok(None);
                }
                out.push(s);
            } else {
                let f = self.file(s.path())?;
                if global || f.global || f.ambient {
                    return Ok(None);
                }
            }
        }
        Ok(Some(out))
    }

    /// The instance (or static) member `name` of a class, from its own members, its constructor's parameter
    /// properties and the interfaces (namespaces, for a static member) merged with it, then the classes it extends;
    /// `unknown` when a base class is not in the graph.
    fn class_member(&mut self, class: &Sym, name: &str, stat: bool) -> store::Result<Res> {
        if !self.tick() {
            return Ok(Res::none(Reason::AmbiguousName));
        }
        if name == "constructor" {
            return Ok(Res::none(Reason::ReceiverUnknown));
        }
        let which = if stat {
            kind::NAMESPACE
        } else {
            kind::INTERFACE
        };
        let Some(merged) = self.merged_with(class, which)? else {
            return Ok(Res::unknown());
        };
        let kids = self.children(class)?;
        let mut out = Res::default();
        for m in &kids {
            if m.name == name
                && m.is_static() == stat
                && matches!(m.kind(), kind::METHOD | kind::PROPERTY)
            {
                out.add(Res::of(m.clone()));
            }
        }
        if !stat {
            for ctor in kids
                .iter()
                .filter(|m| m.name == "constructor" && m.kind() == kind::METHOD)
            {
                for p in self.children(ctor)? {
                    if p.name == name && p.attributes.contains("\"property\"") {
                        out.add(Res::of(p));
                    }
                }
            }
        }
        let mut extra = Res::default();
        for m in &merged {
            for c in self.children(m)? {
                if c.name != name {
                    continue;
                }
                if stat && c.visibility.as_deref() == Some(vis::EXPORT) {
                    extra.add(self.follow(c)?);
                } else if !stat && matches!(c.kind(), kind::METHOD | kind::PROPERTY) {
                    extra.add(Res::of(c));
                }
            }
        }
        if !extra.defs.is_empty() {
            if !out.defs.is_empty() {
                // declared by the class and by a declaration merged with it
                out.doubt = Some(Reason::AmbiguousName);
            }
            out.add(extra);
        }
        if !out.defs.is_empty() {
            return Ok(out);
        }
        if !stat && !merged.is_empty() {
            // an interface merged with the class may extend other types
            return Ok(Res::unknown());
        }
        let Some(classes) = self.bases(class)? else {
            return Ok(Res::unknown());
        };
        let mut out = Res::default();
        for b in classes {
            self.nesting += 1;
            let r = self.class_member(&b, name, stat);
            self.nesting -= 1;
            out.add(r?);
        }
        Ok(out)
    }

    fn site(&mut self, site: &SiteRow) -> store::Result<Edge> {
        let (edge, r) = site
            .key
            .kind
            .split_once('.')
            .unwrap_or((&site.key.kind, role::VALUE));
        let ekind = EdgeKind::parse(edge).unwrap_or(EdgeKind::References);
        let q = Qual::decode(site.qualifier.as_deref());
        let path = site.key.path.clone();
        let name = site.name.clone();
        // the meanings the site looks for
        let ns = if r == role::TYPE || q.ty {
            TYPE
        } else {
            VALUE | NS
        };
        let (res, decider) = if q.ext {
            (Res::none(Reason::External), "ts.jsx")
        } else {
            match r {
                role::IMPORT | role::EXPORT => {
                    let mut res = Res::default();
                    if let Some(&at) = q.at.first() {
                        let f = self.file(&path)?;
                        let syms: Vec<Sym> = f
                            .by_start
                            .get(&at)
                            .into_iter()
                            .flatten()
                            .map(|&i| f.syms[i].clone())
                            .collect();
                        for s in syms {
                            match s.kind() {
                                kind::EXPORT => res.add(self.follow_export(&s)?),
                                kind::IMPORT | kind::IMPORT_ALIAS => res.add(self.follow(s)?),
                                _ => {}
                            }
                        }
                    }
                    (res, "ts.import")
                }
                role::MEMBER => self.member_site(&path, &name, &q)?,
                role::PROPERTY => (self.by_member_name(&name)?, "ts.name"),
                _ => {
                    if q.global {
                        (self.global(&name, ns)?, "ts.global")
                    } else {
                        let mut res = Res::default();
                        let (mut imported, mut local) = (false, false);
                        if q.at.len() > crate::settings::get().graph.typescript.max_declarations {
                            self.cut = true;
                        } else {
                            for &a in &q.at {
                                for s in self.binding(&path, a)? {
                                    if matches!(s.kind(), kind::IMPORT | kind::IMPORT_ALIAS) {
                                        imported = true;
                                    } else {
                                        local = true;
                                    }
                                    res.add(self.follow(s)?);
                                }
                            }
                        }
                        if imported && local {
                            // a local declaration beside an import of its name: tsc reports the conflict and may
                            // pick either
                            res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
                        }
                        if imported
                            && !local
                            && !res.defs.is_empty()
                            && !res.defs.iter().any(|d| meanings(d.kind()) & ns != 0)
                        {
                            // the import's target lacks the meaning: tsc looks further out
                            (self.global(&name, ns)?, "ts.global")
                        } else {
                            (res, if imported { "ts.import" } else { "ts.local" })
                        }
                    }
                }
            }
        };
        let mut res = res;
        if r == role::SHORTHAND {
            res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
        }
        if res.unknown && res.defs.is_empty() && !self.cut {
            let strict = !matches!(r, role::IMPORT | role::EXPORT);
            return self.by_name_edge(site, ekind, ns, strict, decider, q.args);
        }
        if self.cut {
            // a bound cut the lookup short: not proven, whatever it found, and not counted
            return Ok(Edge {
                site: site.key.clone(),
                kind: ekind,
                status: Status::Unresolved,
                reason: Some(Reason::AmbiguousName),
                decider: decider.into(),
                count: Some(0),
                targets: vec![],
            });
        }
        let lexical = !matches!(
            r,
            role::IMPORT | role::EXPORT | role::MEMBER | role::PROPERTY
        );
        if q.deep || (lexical && self.may_augment(&path, q.global)?) {
            res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
        }
        // an import or export clause names the binding whatever meanings it has
        let strict = !matches!(r, role::IMPORT | role::EXPORT);
        Ok(edge_of(site, ekind, ns, strict, res, decider, q.args))
    }

    /// The edge of a site whose receiver no rule follows ([R::by_member_name]): the same for every site of that name,
    /// edge kind and argument count, so it is built once, except at a site that is one of those members itself.
    fn by_name_edge(
        &mut self,
        site: &SiteRow,
        ekind: EdgeKind,
        ns: u8,
        strict: bool,
        decider: &str,
        args: Option<u32>,
    ) -> store::Result<Edge> {
        let name = site.name.as_str();
        if !self.w.name_spans.contains_key(name) {
            let spans = self
                .by_member_name(name)?
                .defs
                .iter()
                .map(|d| (d.path().to_string(), d.start, d.end))
                .collect();
            self.w.name_spans.insert(name.to_string(), spans);
        }
        let own = (
            site.key.path.clone(),
            site.key.span.start,
            site.key.span.end,
        );
        if self.w.name_spans[name].contains(&own) {
            let res = self.by_member_name(name)?;
            return Ok(edge_of(site, ekind, ns, strict, res, decider, args));
        }
        let key = (
            name.to_string(),
            ekind.as_str().to_string(),
            ns,
            strict,
            args,
            Qual::decode(site.qualifier.as_deref()).call_like,
            decider.to_string(),
        );
        if let Some(e) = self.w.name_edges.get(&key) {
            return Ok(Edge {
                site: site.key.clone(),
                ..e.clone()
            });
        }
        let res = self.by_member_name(name)?;
        let e = edge_of(site, ekind, ns, strict, res, decider, args);
        self.w.name_edges.insert(key, e.clone());
        Ok(e)
    }

    /// Possible targets of a member whose receiver no rule follows: every class, interface, type literal and object
    /// literal member of that name.
    fn by_member_name(&mut self, name: &str) -> store::Result<Res> {
        if name == "constructor" {
            // `x.constructor` is the object's constructor function, not a member declaration
            return Ok(Res::none(Reason::ReceiverUnknown));
        }
        let defs = self.named(name, "member")?;
        Ok(Res {
            why: Some(Reason::ReceiverUnknown),
            doubt: Some(Reason::ReceiverUnknown),
            defs,
            ..Res::default()
        })
    }

    fn member_site(
        &mut self,
        path: &str,
        name: &str,
        q: &Qual,
    ) -> store::Result<(Res, &'static str)> {
        if q.unknown || q.path.is_empty() {
            return Ok((Res::unknown(), "ts.name"));
        }
        if q.path[0] == "this" && q.at.is_empty() {
            let Some(cls) = q.class else {
                return Ok((Res::unknown(), "ts.name"));
            };
            let class: Vec<Sym> = self
                .binding(path, cls)?
                .into_iter()
                .filter(|s| s.kind() == kind::CLASS)
                .collect();
            let Some(class) = class.into_iter().next() else {
                return Ok((Res::unknown(), "ts.name"));
            };
            let mut segs: Vec<String> = q.path[1..].to_vec();
            segs.push(name.to_string());
            let first = segs.remove(0);
            let mut res = self.class_member(&class, &first, q.stat)?;
            if !res.defs.is_empty() && !res.unknown {
                // `this` may be narrowed to a class extending its class (to any other type tsc keeps the class's
                // own member): the member that class redeclares is a candidate
                let mut types = vec![class.clone()];
                types.extend(
                    self.merged_with(&class, kind::INTERFACE)?
                        .unwrap_or_default(),
                );
                match self.redeclared(&types, &first)? {
                    None => res = Res::unknown(),
                    Some(subs) if !subs.is_empty() => {
                        for s in subs {
                            res.add(Res::of(s));
                        }
                        res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
                    }
                    Some(_) => {}
                }
            }
            for seg in &segs {
                if res.defs.is_empty() || res.unknown {
                    break;
                }
                res = self.members(&res, seg)?;
            }
            return Ok((res, "ts.this"));
        }
        let mut segs = q.path.clone();
        segs.push(name.to_string());
        let ns = if q.ty { NS } else { VALUE | NS };
        let mut res = self.chain(path, &q.at, &segs, ns)?;
        if !q.ty {
            for &at in &q.at {
                for b in self.binding(path, at)? {
                    if matches!(b.kind(), kind::IMPORT | kind::IMPORT_ALIAS)
                        && self.narrowed_import(&b)?
                    {
                        res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
                    }
                }
            }
        }
        Ok((res, "ts.member"))
    }

    /// Whether a narrowing may change the type of an import binding: its file references it other than as the object
    /// of a member access or a callee (`narrowable`), or calls a member of it (`guard_call:<m>`) that may return
    /// `this is` or `asserts this`: one not found or outside the graph, a function or method with such a return
    /// type, or a variable or property that is not a function literal without one. Decided once per graph state.
    fn narrowed_import(&mut self, b: &Sym) -> store::Result<bool> {
        if let Some(&v) = self.w.narrowed_imports.get(&b.key) {
            return Ok(v);
        }
        let mut v = b.has("narrowable");
        let calls: Vec<String> = b
            .attributes
            .split('"')
            .filter_map(|a| a.strip_prefix("guard_call:"))
            .map(str::to_string)
            .collect();
        for m in calls {
            if v {
                break;
            }
            let mut sub = R {
                w: &mut *self.w,
                conn: self.conn,
                work: 0,
                nesting: 0,
                peak: 0,
                cut: false,
                here: self.here.clone(),
            };
            let r = sub.chain(b.path(), &[b.start], &[b.name.clone(), m], VALUE | NS)?;
            v = sub.cut
                || r.unknown
                || r.defs.is_empty()
                || r.defs.iter().any(|d| match d.kind() {
                    kind::FUNCTION | kind::METHOD => d.has("this_guard"),
                    kind::VARIABLE | kind::PROPERTY => !d.has("plain_fn"),
                    _ => true,
                });
        }
        self.w.narrowed_imports.insert(b.key.clone(), v);
        Ok(v)
    }
}

fn is_javascript(path: &str) -> bool {
    [".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|e| path.ends_with(e))
}

fn is_typescript(path: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// The edge of a site from what resolution found: declarations without the meanings `want` are dropped (with
/// `strict` unset, only when some declaration has them).
fn edge_of(
    site: &SiteRow,
    kind: EdgeKind,
    want: u8,
    strict: bool,
    res: Res,
    decider: &str,
    args: Option<u32>,
) -> Edge {
    let base = Edge {
        site: site.key.clone(),
        kind,
        status: Status::Unresolved,
        reason: None,
        decider: decider.into(),
        count: None,
        targets: vec![],
    };
    // a declaration is never its own target
    let mut defs: Vec<Sym> = res
        .defs
        .into_iter()
        .filter(|d| {
            !(d.path() == site.key.path
                && d.start == site.key.span.start
                && d.end == site.key.span.end)
        })
        .collect();
    defs.sort_by(|a, b| a.key.cmp(&b.key));
    defs.dedup_by(|a, b| a.key == b.key);
    if defs.is_empty() {
        return Edge {
            // `ambiguous_name` without targets comes from a cut lookup, which [R::site] reports itself
            reason: Some(match res.why {
                Some(Reason::AmbiguousName) | None => Reason::NoSuchTarget,
                Some(r) => r,
            }),
            ..base
        };
    }
    if defs.iter().any(|d| meanings(d.kind()) & want != 0) {
        defs.retain(|d| meanings(d.kind()) & want != 0);
    } else if strict {
        // nothing found has the meaning the site looks for
        return Edge {
            reason: Some(Reason::NoSuchTarget),
            ..base
        };
    }
    // a call names what can be called; overloads are chosen by the arguments (a decorator's or JSX tag's, unknown)
    let call = kind == EdgeKind::Calls || Qual::decode(site.qualifier.as_deref()).call_like;
    if call
        && defs
            .iter()
            .any(|d| !matches!(d.kind(), kind::NAMESPACE | kind::INTERFACE | kind::TYPE))
    {
        defs.retain(|d| !matches!(d.kind(), kind::NAMESPACE | kind::INTERFACE | kind::TYPE));
    }
    if call && defs.iter().any(|d| d.has("overload")) {
        // an implementation is not a signature a call can reach when overloads declare it
        defs.retain(|d| !d.function_like() || d.has("overload"));
    }
    if call && let Some(n) = args {
        // overloads that cannot take this many arguments
        let fits: Vec<Sym> = defs.iter().filter(|d| d.takes(n)).cloned().collect();
        if !fits.is_empty() {
            defs = fits;
        }
    }
    // (a call names what can be called, so a namespace beside a function or class does not split it)
    let merging = defs
        .iter()
        .filter(|d| matches!(d.kind(), kind::NAMESPACE | kind::ENUM))
        .count();
    let split = merging > 1 || (merging == 1 && defs.len() > 1);
    let overloads = call && defs.iter().filter(|d| d.function_like()).count() > 1;
    // a call through a variable or parameter marked `indirect` reaches a signature declared elsewhere
    let indirect = call && defs.iter().any(|d| d.attributes.contains("\"indirect\""));
    let doubt = res
        .doubt
        .or((overloads || indirect || split).then_some(Reason::AmbiguousName));
    let n = defs.len();
    let keys = |defs: Vec<Sym>| defs.into_iter().map(|d| d.key).collect::<Vec<_>>();
    match doubt {
        None => Edge {
            status: Status::Resolved,
            targets: vec![defs.swap_remove(0).key],
            ..base
        },
        Some(reason)
            if n <= if reason == Reason::ReceiverUnknown {
                crate::settings::get()
                    .graph
                    .typescript
                    .receiver_unknown_max_candidates
            } else {
                crate::settings::get().graph.typescript.max_candidates
            } =>
        {
            Edge {
                status: Status::Candidate,
                reason: Some(reason),
                targets: keys(defs),
                ..base
            }
        }
        Some(_) => Edge {
            reason: Some(Reason::AmbiguousName),
            count: Some(n as u32),
            ..base
        },
    }
}
