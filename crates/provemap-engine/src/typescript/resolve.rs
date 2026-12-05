//! TypeScript resolution from stored facts. A site's qualifier names the same-file declarations its first name binds;
//! import bindings are followed through module resolution ([Modules]) and the target module's export bindings,
//! `export * from` barrels and re-exports; members are found in namespaces, enums, modules, static class members and,
//! for `this`, the enclosing class and the classes it extends. A site is `resolved` only when these rules give one
//! declaration (several declarations of one merged symbol count as one, except overloads, whose call tsc decides by the
//! arguments); a member of any other receiver is `candidate` among the members of that name.

use super::extract::{MAX_DECLS, NS, TYPE, VALUE, meanings};
use super::modules::{IndexFs, Modules};
use super::{Qual, kind, role, vis};
use crate::index::SiteRow;
use crate::model::{Edge, EdgeKind, Reason, Status, SymbolKey};
use crate::store;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The most lookups one site's resolution may take (imports, re-exports, barrels, members); beyond it the site is
/// not proven.
const MAX_WORK: u32 = 4096;
/// The most lookups nested in one another (a chain of re-exports or base classes).
const MAX_NESTING: u32 = 64;
/// The most calls followed through functions that wrap another (`wraps:`) when deciding whether a call may be a guard;
/// past it the call is taken to be one.
const MAX_GUARD_DEPTH: u32 = 8;
/// More possible targets than this is `unresolved` with `ambiguous_name` (architecture §6).
const MAX_CANDIDATES: usize = 10;
/// The same for the members of a name whose receiver no rule follows, which match by name only: a larger set says
/// little about the target (spec A1 bounds the mean candidate set at 3).
const MAX_NAME_CANDIDATES: usize = 6;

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
    /// Whether a call written in a file to a callee may be a type guard or an assertion function ([R::guard]).
    guards: HashMap<(String, String), bool>,
    /// The files a `declare module` resolves to, which it may add to.
    augmented: Option<Arc<HashSet<String>>>,
}

impl World {
    fn new(conn: &Connection, stamp: (usize, u64)) -> store::Result<World> {
        let mut stmt = conn.prepare_cached("SELECT path FROM files")?;
        let paths = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let mut stmt =
            conn.prepare_cached("SELECT path, signature FROM symbols WHERE kind = ?1")?;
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
        Ok(World {
            stamp,
            modules: Modules::new(IndexFs::new(paths, texts)),
            files: HashMap::new(),
            exports: HashMap::new(),
            by_name: HashMap::new(),
            guards: HashMap::new(),
            augmented: None,
        })
    }
}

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

pub(super) fn resolve(
    world: &mut Option<World>,
    conn: &Connection,
    site: &SiteRow,
) -> store::Result<Edge> {
    let stamp = (std::ptr::from_ref(conn) as usize, conn.total_changes());
    if world.as_ref().is_none_or(|w| w.stamp != stamp) {
        *world = Some(World::new(conn, stamp)?);
    }
    let w = world.as_mut().expect("just built");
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
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT {COLS} FROM symbols WHERE path = ?1"))?;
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
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind IN ('{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::METHOD,
                kind::PROPERTY
            ),
            // declarations that merge with a class
            "merge" => format!(
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind IN ('{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::INTERFACE,
                kind::NAMESPACE
            ),
            // the named types a declaration may have
            "typedecl" => format!(
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind IN ('{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::TYPE,
                kind::INTERFACE
            ),
            // what a call may name
            "callable" => format!(
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind IN ('{}', '{}', '{}', '{}', '{}') ORDER BY path, kind, qualified_name, ordinal",
                kind::FUNCTION,
                kind::METHOD,
                kind::VARIABLE,
                kind::PROPERTY,
                kind::PARAMETER
            ),
            _ => format!(
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND visibility = '{}' ORDER BY path, kind, qualified_name, ordinal",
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
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind = '{}' AND attributes LIKE '%\"property\"%' ORDER BY path, kind, qualified_name, ordinal",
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
        if self.work > MAX_WORK || self.nesting > MAX_NESTING {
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
                self.chain(&path, &at, &segs, VALUE | NS)
            }
            _ => Ok(Res::of(s)),
        }
    }

    /// The first name of a chain bound at `at` in `path`, then each member.
    fn chain(&mut self, path: &str, at: &[u32], segs: &[String], ns: u8) -> store::Result<Res> {
        let Some((first, rest)) = segs.split_first() else {
            return Ok(Res::none(Reason::NoSuchTarget));
        };
        if at.len() > MAX_DECLS {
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
        if augment {
            res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
        }
        Ok(res)
    }

    fn import(&mut self, from: &str, spec: &str, name: &str) -> store::Result<Res> {
        let target = match self.w.modules.resolve(from, spec) {
            Ok(t) => t,
            Err(why) => return Ok(Res::none(why)),
        };
        if name == "=" && is_typescript(&target) {
            // `import x = require(…)`: what the module's `export =` names, else the module
            let f = self.file(&target)?;
            if let Some(e) = f
                .syms
                .iter()
                .find(|s| s.kind() == kind::EXPORT && s.name == "=")
                .cloned()
            {
                return self.follow_export(&e);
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
            if self.work > MAX_WORK || self.nesting + depth > MAX_NESTING {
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
                if at.is_empty() {
                    return Ok(Res::none(Reason::NoSuchTarget));
                }
                if at.len() > MAX_DECLS {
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
                Ok(res)
            }
            Some("from") => {
                let name = parts.next().unwrap_or("").to_string();
                let spec = parts.next().unwrap_or("").to_string();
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

    /// The member `name` of what a variable, parameter or property holds (its signature `type\t…` or `new\t…`):
    /// an instance member of a class, or a member of an interface or type literal declared in the graph; `unknown`
    /// otherwise.
    fn typed_member(&mut self, holder: &Sym, name: &str) -> store::Result<Res> {
        if self.narrowed(holder)? {
            // the member may be the narrowed type's
            return Ok(Res::unknown());
        }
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
            return Ok(out);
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
        let calls = self.receiver_calls(holder)?;
        for t in &types.defs {
            if self.guards_this(t)? {
                // `x.isD()` with `isD(): this is D` may narrow x
                return Ok(Res::unknown());
            }
            for c in &calls {
                if self.method_guard(t, c)? {
                    return Ok(Res::unknown());
                }
            }
        }
        let mut out = Res::default();
        for t in types.defs {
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
        Ok(out)
    }

    /// Whether a narrowing may change what a holder holds: an `instanceof` test of it, a call it is passed to whose
    /// callee may be a type guard or an assertion function, or a mark of the site's file on its name.
    fn narrowed(&mut self, holder: &Sym) -> store::Result<bool> {
        if holder.has("narrowed") {
            return Ok(true);
        }
        let callees: Vec<String> = holder
            .attributes
            .split('"')
            .filter_map(|a| a.strip_prefix("guard:"))
            .map(str::to_string)
            .collect();
        let path = holder.path().to_string();
        if self.guarded(&path, &callees)? {
            return Ok(true);
        }
        // narrowed at the site's file as a member, or through an import
        let here = self.here.clone();
        match self.holder_mark(holder) {
            Some(what) => self.marked(&here, &what),
            None => Ok(false),
        }
    }

    /// What the site's file marks a holder by: `member:<name>` for a property, `import:<name>` for a declaration of
    /// another file.
    fn holder_mark(&self, holder: &Sym) -> Option<String> {
        if holder.kind() == kind::PROPERTY {
            Some(format!("member:{}", holder.name))
        } else if holder.path() != self.here {
            Some(format!("import:{}", holder.name))
        } else {
            None
        }
    }

    /// The marks of the module symbol of a file that start with `prefix`, without it.
    fn marks(&mut self, path: &str, prefix: &str) -> store::Result<Vec<String>> {
        let f = self.file(path)?;
        let Some(m) = f.syms.iter().find(|s| s.kind() == kind::MODULE) else {
            return Ok(vec![]);
        };
        Ok(m.attributes
            .split('"')
            .filter_map(|a| a.strip_prefix(prefix))
            .map(str::to_string)
            .collect())
    }

    /// Whether the module symbol of a file marks `what` narrowed by an `instanceof` test (`<what>`, or anything,
    /// `narrowed:*`) or passed to a call that may be a guard (`<what>:<callee>`).
    fn marked(&mut self, path: &str, what: &str) -> store::Result<bool> {
        let f = self.file(path)?;
        let Some(m) = f.syms.iter().find(|s| s.kind() == kind::MODULE) else {
            return Ok(false);
        };
        if m.has("narrowed:*") || m.has(what) {
            return Ok(true);
        }
        let callees = self.marks(path, &format!("{what}:"))?;
        self.guarded(path, &callees)
    }

    /// Whether a call written in `path` to one of these callees may be a type guard or an assertion function
    /// ([R::guard]). A method called on the holder (`.<name>`) is checked with the holder's type
    /// ([R::method_guard]).
    fn guarded(&mut self, path: &str, callees: &[String]) -> store::Result<bool> {
        for c in callees {
            if !c.starts_with('.') && self.guard(path, c)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a call written in `path` to `callee` may be a type guard or an assertion function. It is proven not to
    /// be one only when every declaration the name may have is in the graph and none is: the name's declarations in
    /// the file, and what its imports name in modules of the graph, have no type predicate (written or inferred), no
    /// type that is not followed or may have one, no value other than a function or another such name, and wrap no
    /// call that may be one; `*` (a member, or a name bound nowhere in the file) may always be one. Decided once per
    /// graph state with bounds of its own, so that the answer does not depend on the site that asks; past them the
    /// callee may be a guard.
    fn guard(&mut self, path: &str, callee: &str) -> store::Result<bool> {
        let key = (path.to_string(), callee.to_string());
        if let Some(&g) = self.w.guards.get(&key) {
            return Ok(g);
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
        let g = sub.find_guard(path, callee)?;
        let g = g || sub.cut;
        self.w.guards.insert(key, g);
        Ok(g)
    }

    fn find_guard(&mut self, path: &str, callee: &str) -> store::Result<bool> {
        let mut todo = vec![(callee.to_string(), path.to_string(), 0u32)];
        let mut seen = HashSet::new();
        while let Some((c, path, depth)) = todo.pop() {
            if !seen.insert((c.clone(), path.clone())) {
                continue;
            }
            if c == "*" || c.starts_with('.') || depth > MAX_GUARD_DEPTH {
                return Ok(true);
            }
            let f = self.file(&path)?;
            let named: Vec<Sym> = f
                .by_name
                .get(&c)
                .into_iter()
                .flatten()
                .map(|&i| f.syms[i].clone())
                .collect();
            let callable = |s: &Sym| {
                matches!(
                    s.kind(),
                    kind::FUNCTION
                        | kind::VARIABLE
                        | kind::PARAMETER
                        | kind::METHOD
                        | kind::PROPERTY
                )
            };
            let mut decls = vec![];
            for s in named {
                match s.kind() {
                    kind::IMPORT => {
                        let r = self.follow(s)?;
                        if r.defs.is_empty() || r.doubt.is_some() || r.unknown {
                            // from a module not in the graph, or not proven
                            return Ok(true);
                        }
                        decls.extend(r.defs.into_iter().filter(callable));
                    }
                    kind::IMPORT_ALIAS => return Ok(true),
                    kind::FUNCTION | kind::VARIABLE | kind::PARAMETER => decls.push(s),
                    _ => {}
                }
            }
            if decls.is_empty() {
                return Ok(true);
            }
            for s in decls {
                // `indirect`: a variable assigned later, or a signature declared elsewhere
                if s.has("predicate") || s.has("indirect") {
                    return Ok(true);
                }
                if s.attributes.contains("\"typed:") && self.typed_guard(&s)? {
                    return Ok(true);
                }
                for w in s
                    .attributes
                    .split('"')
                    .filter_map(|a| a.strip_prefix("wraps:"))
                {
                    todo.push((w.to_string(), s.path().to_string(), depth + 1));
                }
            }
        }
        Ok(false)
    }

    /// Whether the named type of a declaration may be a type guard's: a type not followed into the graph, a type
    /// parameter, or a type with a type predicate or one that is not followed.
    fn typed_guard(&mut self, s: &Sym) -> store::Result<bool> {
        let sig = s.sig().to_string();
        let Some(rest) = sig.strip_prefix("type\t") else {
            return Ok(true);
        };
        let (at, chain) = rest.split_once('\t').unwrap_or(("", ""));
        let at: Vec<u32> = at.split(',').filter_map(|n| n.parse().ok()).collect();
        let segs: Vec<String> = chain.split('.').map(str::to_string).collect();
        let ns = if segs.len() == 1 { TYPE } else { NS };
        let mut types = self.chain(s.path(), &at, &segs, ns)?;
        types.defs.retain(|t| meanings(t.kind()) & TYPE != 0);
        Ok(types.defs.is_empty()
            || types.doubt.is_some()
            || types.unknown
            || types.defs.iter().any(|t| {
                t.has("predicate")
                    || !matches!(
                        t.kind(),
                        kind::INTERFACE | kind::TYPE | kind::CLASS | kind::ENUM
                    )
            }))
    }

    /// The methods called on what a holder holds where the call may narrow it (`x.isD()` in a condition), from its
    /// attributes or the marks of the site's file.
    fn receiver_calls(&mut self, holder: &Sym) -> store::Result<Vec<String>> {
        let mut out: Vec<String> = holder
            .attributes
            .split('"')
            .filter_map(|a| a.strip_prefix("guard:."))
            .map(str::to_string)
            .collect();
        if let Some(what) = self.holder_mark(holder) {
            let here = self.here.clone();
            out.extend(self.marks(&here, &format!("{what}:."))?);
        }
        Ok(out)
    }

    /// Whether calling the method `name` of a type may narrow the receiver: the method is not found in the graph
    /// (the type, a class it extends or a declaration merged with it is outside), the type may have members not
    /// followed, or the method returns `this is …` or asserts `this`.
    fn method_guard(&mut self, t: &Sym, name: &str) -> store::Result<bool> {
        // an alias of other types may add members (an intersection) beside its own
        if t.kind() != kind::CLASS && t.kind() != kind::INTERFACE && t.has("predicate") {
            return Ok(true);
        }
        let found = if t.kind() == kind::CLASS {
            self.nesting += 1;
            let r = self.class_member(t, name, false);
            self.nesting -= 1;
            let r = r?;
            if r.defs.is_empty() {
                // a class whose members are all in the graph lacks it: the call is on another receiver
                return Ok(!self.closed(t)?);
            }
            r.defs
        } else {
            self.children(t)?
                .into_iter()
                .filter(|m| m.name == name && matches!(m.kind(), kind::METHOD | kind::PROPERTY))
                .collect()
        };
        Ok(found.is_empty()
            || found
                .iter()
                .any(|m| m.has("this_guard") || m.has("predicate")))
    }

    /// Whether every member of a class is in the graph: neither it nor a class it extends merges with an interface
    /// or extends what is not followed.
    fn closed(&mut self, class: &Sym) -> store::Result<bool> {
        let mut todo = vec![class.clone()];
        let mut seen = 0;
        while let Some(c) = todo.pop() {
            seen += 1;
            if seen > MAX_NESTING || !self.tick() {
                return Ok(false);
            }
            if self
                .merged_with(&c, kind::INTERFACE)?
                .is_none_or(|m| !m.is_empty())
            {
                return Ok(false);
            }
            if c.sig().starts_with("extends\t") {
                match self.bases(&c)? {
                    Some(b) => todo.extend(b),
                    None => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    /// Whether a type, or a class it extends, has a method that narrows `this` (`isD(): this is D`).
    fn guards_this(&mut self, t: &Sym) -> store::Result<bool> {
        let mut todo = vec![t.clone()];
        let mut seen = 0;
        while let Some(c) = todo.pop() {
            seen += 1;
            if seen > MAX_NESTING || !self.tick() {
                return Ok(true);
            }
            if self.children(&c)?.iter().any(|m| m.has("this_guard")) {
                return Ok(true);
            }
            if c.kind() == kind::CLASS
                && let Some(b) = self.bases(&c)?
            {
                todo.extend(b);
            }
        }
        Ok(false)
    }

    /// Whether a `declare module` may add to what a lookup in `path` found: the file is augmented, and the lookup found
    /// a global or may have left a namespace or enum body.
    fn may_augment(&mut self, path: &str, global: bool) -> store::Result<bool> {
        if self.w.augmented.is_none() {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT path, name FROM symbols WHERE kind = ?1")?;
            let modules = stmt
                .query_map([kind::AMBIENT_MODULE], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
            let mut set = HashSet::new();
            for (p, spec) in modules {
                if let Ok(t) = self.w.modules.resolve(&p, &spec) {
                    set.insert(t);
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
                        if q.at.len() > MAX_DECLS {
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
        if res.unknown && res.defs.is_empty() {
            res = self.by_member_name(&name)?;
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
        if q.path[0] == "this" {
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
            if self.marked(path, "this")? || self.guards_this(&class)? {
                // `this` may be narrowed
                return Ok((Res::unknown(), "ts.this"));
            }
            for c in self.marks(path, "this:.")? {
                if self.method_guard(&class, &c)? {
                    return Ok((Res::unknown(), "ts.this"));
                }
            }
            let mut segs: Vec<String> = q.path[1..].to_vec();
            segs.push(name.to_string());
            let first = segs.remove(0);
            let mut res = self.class_member(&class, &first, q.stat)?;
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
        Ok((self.chain(path, &q.at, &segs, ns)?, "ts.member"))
    }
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
    // a call names what can be called; overloads are chosen by the arguments
    let call = kind == EdgeKind::Calls;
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
    let overloads = call && defs.iter().filter(|d| d.function_like()).count() > 1;
    // a call through a variable or parameter marked `indirect` reaches a signature declared elsewhere
    let indirect = call && defs.iter().any(|d| d.attributes.contains("\"indirect\""));
    let doubt = res
        .doubt
        .or((overloads || indirect).then_some(Reason::AmbiguousName));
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
                MAX_NAME_CANDIDATES
            } else {
                MAX_CANDIDATES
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
