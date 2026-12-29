//! Rust resolution from stored facts: module trees from `mod` declarations and the `files` table, scopes from item and
//! use-binding symbols, the crate name from `Cargo.toml`. A site is `resolved` only when these rules prove one
//! target; anything a rule cannot see (unexpanded macros, unevaluated cfg, receiver types) makes it `candidate` or
//! `unresolved`.

use super::extract::{ANY, DEEP_SIG, Ns, role};
use super::{Qual, kind, module_prefix, qualified};
use crate::index::SiteRow;
use crate::model::{Edge, EdgeKind, Reason, Status, SymbolKey};
use crate::store;
use rusqlite::Connection;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};

#[cfg(test)]
thread_local! {
    /// The file contexts computed on this thread: one resolution pass computes the context of a file once.
    static CONTEXTS_COMPUTED: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sym {
    key: SymbolKey,
    name: String,
    name_start: u32,
    signature: Option<String>,
    visibility: Option<String>,
    /// Unknown cfg conditions in effect (JSON array text).
    attributes: String,
}

impl Sym {
    fn kind(&self) -> &str {
        &self.key.kind
    }

    fn path(&self) -> &str {
        &self.key.path
    }

    /// The module chain inside its file (qualified-name segments after the file prefix, without its own name).
    fn chain(&self) -> Vec<String> {
        let skip = module_prefix(self.path()).len();
        let mut segs: Vec<String> = self
            .key
            .qualified_name
            .split("::")
            .skip(skip)
            .map(str::to_string)
            .collect();
        segs.pop();
        segs
    }

    fn has_self_param(&self) -> bool {
        let sig = self.signature.as_deref().unwrap_or("");
        let Some(open) = sig.find('(') else {
            return false;
        };
        let first = sig[open + 1..].split(',').next().unwrap_or("").trim();
        let first = first.trim_start_matches('&').trim_start();
        let first = if first.starts_with('\'') {
            first.split_once(' ').map_or("", |(_, r)| r)
        } else {
            first
        };
        let first = first.strip_prefix("mut ").unwrap_or(first).trim_start();
        first == "self"
            || first.starts_with("self:")
            || first.starts_with("self ")
            || first.starts_with("self)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Module {
    file: String,
    chain: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Def {
    Module(Module),
    Sym(Sym),
    /// The standard library or a dependency.
    External,
    /// A type the rules cannot know (a generic parameter, a local's value).
    Unknown,
}

/// What a lookup found, and why it cannot be a proof when it cannot.
#[derive(Clone, Debug, Default)]
struct Res {
    defs: Vec<Def>,
    doubt: Option<Reason>,
}

impl Res {
    fn of(d: Def) -> Res {
        Res {
            defs: vec![d],
            doubt: None,
        }
    }

    fn add(&mut self, other: Res) {
        for d in other.defs {
            if !self.defs.contains(&d) {
                self.defs.push(d);
            }
        }
        self.doubt = self.doubt.or(other.doubt);
    }
}

const COLS: &str =
    "path, kind, qualified_name, ordinal, name, name_start, signature, visibility, attributes";

fn row(r: &rusqlite::Row, at: usize) -> rusqlite::Result<Sym> {
    Ok(Sym {
        key: SymbolKey {
            path: r.get(at)?,
            kind: r.get(at + 1)?,
            qualified_name: r.get(at + 2)?,
            ordinal: r.get(at + 3)?,
        },
        name: r.get(at + 4)?,
        name_start: r.get(at + 5)?,
        signature: r.get(at + 6)?,
        visibility: r.get(at + 7)?,
        attributes: r.get(at + 8)?,
    })
}

const ITEM_KINDS: &str =
    "('mod','fn','struct','enum','union','trait','type','const','static','macro','use')";

fn ns_ok(s: &Sym, ns: Ns) -> bool {
    let k = s.kind();
    match ns {
        Ns::Any => true,
        Ns::Type => {
            matches!(
                k,
                kind::MOD
                    | kind::STRUCT
                    | kind::ENUM
                    | kind::UNION
                    | kind::TRAIT
                    | kind::TYPE
                    | kind::CRATE
                    | kind::VARIANT
            ) || (k == kind::GENERIC && s.signature.as_deref() != Some("const"))
        }
        Ns::Value => {
            matches!(
                k,
                kind::FN | kind::CONST | kind::STATIC | kind::LOCAL
            ) || (k == kind::GENERIC && s.signature.as_deref() == Some("const"))
                // a unit or tuple struct's constructor; a struct with named fields is a type only
                || (matches!(k, kind::STRUCT | kind::VARIANT)
                    && !s.signature.as_deref().is_some_and(|f| f.starts_with("named")))
        }
        Ns::Macro => k == kind::MACRO,
    }
}

/// Names the standard library prelude (2015–2024 editions) and primitive types bring into every module.
const PRELUDE_TYPES: &[&str] = &[
    "AsMut",
    "AsRef",
    "Box",
    "Clone",
    "Copy",
    "Default",
    "DoubleEndedIterator",
    "Drop",
    "Eq",
    "ExactSizeIterator",
    "Extend",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "FromIterator",
    "Future",
    "Into",
    "IntoFuture",
    "IntoIterator",
    "Iterator",
    "Option",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Result",
    "Send",
    "Sized",
    "String",
    "Sync",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Unpin",
    "Vec",
    "bool",
    "char",
    "f16",
    "f32",
    "f64",
    "f128",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "str",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
];
const PRELUDE_VALUES: &[&str] = &["Some", "None", "Ok", "Err", "drop"];
const STD_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "cfg",
    "column",
    "compile_error",
    "concat",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "env",
    "eprint",
    "eprintln",
    "file",
    "format",
    "format_args",
    "include",
    "include_bytes",
    "include_str",
    "line",
    "matches",
    "module_path",
    "option_env",
    "panic",
    "print",
    "println",
    "stringify",
    "thread_local",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
    "Debug",
    "Clone",
    "Copy",
    "Default",
    "Eq",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
];
/// Standard macros that expand to an expression or statement, never to items.
const EXPRESSION_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "dbg",
    "eprint",
    "eprintln",
    "format",
    "matches",
    "panic",
    "print",
    "println",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];
const EXTERN_CRATES: &[&str] = &["std", "core", "alloc", "proc_macro", "test"];

/// The context of each file asked about, by path. It holds only while the facts it was read from do
/// ([crate::index::Pass]).
pub(crate) type FileContexts = HashMap<String, FileCtx>;

/// Where a file sits in the module forest.
#[derive(Clone, Debug, Default)]
pub(crate) struct FileCtx {
    /// The crate root file, none for a file no crate reaches.
    root: Option<String>,
    /// A `mod` declaration on the way from the root is under a cfg condition provemap does not evaluate.
    cfg: bool,
    /// Whether the crate's edition is 2015; none when no `Cargo.toml` says which.
    edition_2015: Option<bool>,
}

struct R<'c> {
    conn: &'c Connection,
    files: RefCell<&'c mut FileContexts>,
    work: Cell<u32>,
    /// Nested path and module lookups in progress (`MAX_NESTING`).
    nesting: Cell<u32>,
    /// A visibility the rules could not decide was taken as visible: the answer is not a proof.
    unsure: Cell<bool>,
    /// Use and glob symbols being followed: met again, they bind nothing (import cycles).
    active: RefCell<Vec<SymbolKey>>,
}

/// The most lookups one resolution may take (use chains, globs, aliases): beyond it the site is not proven.
pub(crate) const MAX_WORK: u32 = 4096;
/// The most lookups nested in one another (a chain of re-exports or globs): beyond it the site is not proven, so that
/// no chain can exhaust the stack.
pub(crate) const MAX_NESTING: u32 = 64;
/// The most targets a `candidate` edge keeps; more is `unresolved` with `ambiguous_name` and the count (architecture §6).
pub(crate) const MAX_CANDIDATES: usize = 10;
/// The most files the declaring-file walk of a crate context climbs.
pub(crate) const CRATE_CONTEXT_STEPS: usize = 64;
/// The most parents a module-ancestry check climbs.
pub(crate) const MODULE_VISIBILITY_STEPS: usize = 64;
/// The most steps the textual scope of a macro is followed.
pub(crate) const MACRO_SCOPE_STEPS: usize = 64;

/// One site on its own: it keeps nothing for the next.
pub(crate) fn resolve(conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
    resolve_in_pass(conn, site, &mut FileContexts::default())
}

/// One site of a resolution pass, whose sites share `files`.
pub(crate) fn resolve_in_pass(
    conn: &Connection,
    site: &SiteRow,
    files: &mut FileContexts,
) -> store::Result<Edge> {
    let (edge, r) = site
        .key
        .kind
        .split_once('.')
        .unwrap_or((&site.key.kind, role::VALUE));
    let kind = EdgeKind::parse(edge).unwrap_or(EdgeKind::References);
    let q = Qual::decode(site.qualifier.as_deref());
    let rs = R {
        conn,
        files: RefCell::new(files),
        work: Cell::new(0),
        nesting: Cell::new(0),
        unsure: Cell::new(false),
        active: RefCell::new(vec![]),
    };
    let from = Module {
        file: site.key.path.clone(),
        chain: q.scope.clone(),
    };
    let ctx = rs.file_ctx(&from.file)?;
    let (res, decider) = match r {
        role::FIELD | role::METHOD => (
            rs.member(&from, &site.name, &q, r == role::METHOD)?,
            if r == role::FIELD {
                "rust.field"
            } else {
                "rust.method"
            },
        ),
        role::MACRO if q.path.is_empty() => (
            rs.macro_name(&from, &site.name, site.key.span.start, &q)?,
            "rust.macro",
        ),
        _ => {
            let ns = match r {
                role::TYPE => Ns::Type,
                role::MACRO => Ns::Macro,
                role::ANY => Ns::Any,
                _ => Ns::Value,
            };
            let mut segs = q.path.clone();
            segs.push(site.name.clone());
            let decider = if q.at.is_some() && q.path.is_empty() {
                "rust.local"
            } else {
                "rust.path"
            };
            let mut res = if kind == EdgeKind::Imports {
                rs.use_path(&from, &segs, ns, &q)?
            } else {
                rs.path(&from, &segs, ns, &q)?
            };
            if let Some(check) = q.pat.filter(|_| segs.len() == 1) {
                res = rs.pattern(&from, &site.name, &q, res, check)?;
            }
            // a path names a macro by `#[macro_export]` (placed at the crate root wherever it is written) or a use
            // binding; which `macro_rules` are exported is not recorded, so a name several define is not proven
            if ns == Ns::Macro && rs.macro_count(&site.name)? > 1 {
                res.doubt = res.doubt.or(Some(Reason::AmbiguousName));
            }
            (res, decider)
        }
    };
    let mut edge = rs.edge(site, kind, res, decider)?;
    // a file no crate's module tree reaches is not compiled: nothing in it is proven
    if edge.status == Status::Resolved && ctx.root.is_none() {
        edge.status = Status::Candidate;
        edge.decider = "rust.orphan".into();
    }
    if q.cfg || ctx.cfg {
        edge = Edge {
            status: Status::Unresolved,
            reason: Some(Reason::CfgUnknown),
            count: None,
            targets: vec![],
            ..edge
        };
    } else if q.mac {
        match edge.status {
            Status::Resolved | Status::Candidate => {
                edge.status = Status::Candidate;
                edge.reason = Some(Reason::MacroUnexpanded);
            }
            Status::Unresolved => {
                edge.reason = Some(Reason::MacroUnexpanded);
                edge.count = None;
            }
        }
    }
    // a lookup cut short by the work bound may have skipped a rival (an impl whose self type it could not resolve);
    // a visibility the rules could not decide may hide one
    if edge.status == Status::Resolved
        && (rs.work.get() > crate::settings::get().graph.rust.resolve_max_work || rs.unsure.get())
    {
        edge.status = Status::Candidate;
        edge.reason = Some(Reason::AmbiguousName);
    }
    // a statement macro of an enclosing block may define an item that shadows the target
    if edge.status == Status::Resolved && rs.may_define_items(&q.block_macros)? {
        edge.status = Status::Candidate;
        edge.reason = Some(Reason::MacroUnexpanded);
    }
    Ok(edge)
}

impl R<'_> {
    fn deeper(&self) -> bool {
        self.work.set(self.work.get() + 1);
        self.work.get() > crate::settings::get().graph.rust.resolve_max_work
    }

    /// Follows a use or glob symbol's path, unless that symbol is already being followed. A use under a cfg condition
    /// provemap cannot evaluate may not exist: what it finds is not a proof.
    fn follow(&self, s: &Sym, from: &Module, ns: Ns) -> store::Result<Option<Res>> {
        let mut r = self.follow_path(s, from, ns)?;
        if s.attributes != "[]"
            && let Some(r) = r.as_mut()
        {
            r.doubt = r.doubt.or(Some(Reason::CfgUnknown));
        }
        Ok(r)
    }

    fn follow_path(&self, s: &Sym, from: &Module, ns: Ns) -> store::Result<Option<Res>> {
        if self.active.borrow().contains(&s.key) {
            return Ok(None);
        }
        let (lex, segs) = lexical(s.signature.as_deref().unwrap_or(""));
        let value = matches!(ns, Ns::Value | Ns::Macro);
        // `use a::b::{self}` binds a module or type: the type namespace only
        if value && segs.last().is_some_and(|l| l == "self") {
            return Ok(None);
        }
        // `extern crate x` and `use ::x` bind a crate from edition 2018; in 2015 `::x` is `crate::x`, in every
        // namespace
        let crate_only = segs.len() == 2 && segs[0].is_empty();
        let edition_2015 = self.file_ctx(&from.file)?.edition_2015;
        if value && crate_only && edition_2015 == Some(false) {
            return Ok(None);
        }
        self.active.borrow_mut().push(s.key.clone());
        let r = self.use_path(from, &segs, ns, &lex);
        self.active.borrow_mut().pop();
        let r = r?;
        Ok(Some(if value && crate_only && edition_2015.is_none() {
            agree(Res::default(), r)
        } else {
            r
        }))
    }

    fn syms(&self, sql: &str, params: impl rusqlite::Params) -> store::Result<Vec<Sym>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params, |r| row(r, 0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn exists(&self, sql: &str, params: impl rusqlite::Params) -> store::Result<bool> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        Ok(stmt.exists(params)?)
    }

    fn edge(&self, site: &SiteRow, kind: EdgeKind, res: Res, decider: &str) -> store::Result<Edge> {
        let mut targets: Vec<(String, u32, SymbolKey)> = vec![];
        let mut cfg = false;
        let (mut external, mut unknown) = (false, false);
        for d in &res.defs {
            let target = match d {
                Def::Sym(s) => Some(s.clone()),
                Def::Module(m) => {
                    // a file's own `#![cfg]`, which the declaration that names its module does not carry
                    cfg |= m.chain.is_empty()
                        && self.exists(
                            "SELECT 1 FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'inner_cfg'",
                            [&m.file],
                        )?;
                    self.module_key(m)?
                }
                Def::External => {
                    external = true;
                    None
                }
                Def::Unknown => {
                    unknown = true;
                    None
                }
            };
            if let Some(s) = target {
                cfg |= s.attributes != "[]" || self.file_ctx(s.path())?.cfg;
                if !targets.iter().any(|t| t.2 == s.key) {
                    targets.push((s.path().to_string(), s.name_start, s.key));
                }
            }
        }
        targets.sort();
        let n = targets.len();
        let keys: Vec<SymbolKey> = targets.into_iter().map(|t| t.2).collect();
        let base = Edge {
            site: site.key.clone(),
            kind,
            status: Status::Unresolved,
            reason: None,
            decider: decider.into(),
            count: None,
            targets: vec![],
        };
        let reason = if unknown {
            Reason::ReceiverUnknown
        } else if external {
            Reason::External
        } else {
            res.doubt.unwrap_or(Reason::AmbiguousName)
        };
        Ok(match n {
            0 => Edge {
                reason: Some(if external || unknown {
                    reason
                } else {
                    // a doubt over no candidates (a `Self` of an unknown type seen through its trait) finds nothing;
                    // `ambiguous_name` without targets would need a count of none
                    match res.doubt {
                        None | Some(Reason::AmbiguousName) => Reason::NoSuchTarget,
                        Some(r) => r,
                    }
                }),
                ..base
            },
            1 if !external && !unknown && res.doubt.is_none() && !cfg => Edge {
                status: Status::Resolved,
                targets: keys,
                ..base
            },
            n if n <= crate::settings::get().graph.rust.max_candidates => Edge {
                status: Status::Candidate,
                reason: Some(
                    if cfg && res.doubt.is_none() && n == 1 && !external && !unknown {
                        Reason::CfgUnknown
                    } else {
                        reason
                    },
                ),
                targets: keys,
                ..base
            },
            n => Edge {
                reason: Some(Reason::AmbiguousName),
                count: Some(n as u32),
                ..base
            },
        })
    }

    // ---- module tree

    /// The module a symbol is declared in: its chain without the trailing items (impls, types, functions) that hold
    /// it.
    fn module_of(&self, s: &Sym) -> store::Result<Module> {
        let mut chain = s.chain();
        while !chain.is_empty() {
            let inline = self.exists(
                "SELECT 1 FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'mod' AND qualified_name = ?2 AND signature IS NULL",
                [s.path(), &qualified(s.path(), &chain)],
            )?;
            if inline {
                break;
            }
            chain.pop();
        }
        Ok(Module {
            file: s.path().to_string(),
            chain,
        })
    }

    fn is_root(&self, file: &str) -> store::Result<bool> {
        self.exists(
            "SELECT 1 FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'crate'",
            [file],
        )
    }

    /// The `mod x;` declaration that loads a file; none for a crate root, or when several claim it.
    fn declaring(&self, file: &str) -> store::Result<Option<Sym>> {
        if self.is_root(file)? {
            return Ok(None);
        }
        let (dir, name) = file.rsplit_once('/').unwrap_or(("", file));
        let stem = name.strip_suffix(".rs").unwrap_or(name);
        let stem = if stem == "mod" {
            dir.rsplit('/').next().unwrap_or(dir)
        } else {
            stem
        };
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND kind = 'mod' AND signature IS NOT NULL"
        );
        let decls: Vec<Sym> = self
            .syms(&sql, [stem])?
            .into_iter()
            .filter(|s| {
                s.signature
                    .as_deref()
                    .is_some_and(|sig| sig.split('|').any(|c| c == file))
            })
            .collect();
        Ok(match decls.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        })
    }

    fn parent(&self, m: &Module) -> store::Result<Option<Module>> {
        if let Some((_, rest)) = m.chain.split_last() {
            return Ok(Some(Module {
                file: m.file.clone(),
                chain: rest.to_vec(),
            }));
        }
        match self.declaring(&m.file)? {
            Some(d) => Ok(Some(self.module_of(&d)?)),
            None => Ok(None),
        }
    }

    fn file_ctx(&self, file: &str) -> store::Result<FileCtx> {
        if let Some(c) = self.files.borrow().get(file) {
            return Ok(c.clone());
        }
        #[cfg(feature = "index-diagnostics")]
        let _measurement = crate::diagnostics::phase("rust_file_context_rebuild");
        #[cfg(feature = "index-diagnostics")]
        crate::diagnostics::count("rust_file_context_rebuilds", 1);
        #[cfg(test)]
        CONTEXTS_COMPUTED.set(CONTEXTS_COMPUTED.get() + 1);
        let mut ctx = FileCtx::default();
        let mut f = file.to_string();
        for _ in 0..crate::settings::get().graph.rust.crate_context_steps {
            if self.is_root(&f)? {
                ctx.edition_2015 = self.edition(&f)?.map(|e| e == "2015");
                ctx.root = Some(f);
                break;
            }
            match self.declaring(&f)? {
                Some(d) => {
                    ctx.cfg |= d.attributes != "[]";
                    f = d.key.path;
                }
                None => break,
            }
        }
        self.files
            .borrow_mut()
            .insert(file.to_string(), ctx.clone());
        Ok(ctx)
    }

    fn crate_root(&self, m: &Module) -> store::Result<Option<Module>> {
        Ok(self.file_ctx(&m.file)?.root.map(|file| Module {
            file,
            chain: vec![],
        }))
    }

    /// The edition of a crate root's package: its own, or its workspace's when inherited; none when unknown.
    fn edition(&self, root: &str) -> store::Result<Option<String>> {
        let Some((p, _)) = self.package(root)? else {
            return Ok(None);
        };
        match p.signature.as_deref() {
            Some("workspace") => {
                // the nearest workspace root at or above the package
                let mut dir = p.path().rsplit_once('/').map_or("", |(d, _)| d);
                loop {
                    let cargo = if dir.is_empty() {
                        "Cargo.toml".to_string()
                    } else {
                        format!("{dir}/Cargo.toml")
                    };
                    let sql = format!(
                        "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'workspace'"
                    );
                    if let Some(w) = self.syms(&sql, [&cargo])?.into_iter().next() {
                        return Ok(w.signature);
                    }
                    if dir.is_empty() {
                        return Ok(None);
                    }
                    dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
                }
            }
            Some("?") | None => Ok(None),
            Some(e) => Ok(Some(e.to_string())),
        }
    }

    /// A use path: from the crate root in edition 2015 unless it starts with a keyword, else from the module. With
    /// the edition unknown, both readings must agree.
    fn use_path(&self, from: &Module, segs: &[String], ns: Ns, q: &Qual) -> store::Result<Res> {
        let keyword = segs
            .first()
            .is_some_and(|s| matches!(s.as_str(), "self" | "super" | "crate" | "$crate" | ""));
        let Some(root) = self.crate_root(from)?.filter(|_| !keyword) else {
            return self.path(from, segs, ns, q);
        };
        // in edition 2015 a use path is the crate root's, which no block binding reaches
        let root_q = Qual::default();
        match self.file_ctx(&from.file)?.edition_2015 {
            Some(true) => self.path(&root, segs, ns, &root_q),
            Some(false) => self.path(from, segs, ns, q),
            None => Ok(agree(
                self.path(from, segs, ns, q)?,
                self.path(&root, segs, ns, &root_q)?,
            )),
        }
    }

    fn is_within(&self, m: &Module, ancestor: &Module) -> store::Result<bool> {
        let mut cur = Some(m.clone());
        for _ in 0..crate::settings::get().graph.rust.module_visibility_steps {
            match cur {
                Some(c) if &c == ancestor => return Ok(true),
                Some(c) => cur = self.parent(&c)?,
                None => return Ok(false),
            }
        }
        Ok(false)
    }

    /// The symbol a module's name span belongs to: the inline `mod`, the `mod x;` declaration, or the crate root.
    fn module_key(&self, m: &Module) -> store::Result<Option<Sym>> {
        if !m.chain.is_empty() {
            let sql = format!(
                "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'mod' AND qualified_name = ?2 AND signature IS NULL"
            );
            let found = self.syms(&sql, [&m.file, &qualified(&m.file, &m.chain)])?;
            return Ok(found.into_iter().next());
        }
        if self.is_root(&m.file)? {
            let sql = format!(
                "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'crate'"
            );
            return Ok(self.syms(&sql, [&m.file])?.into_iter().next());
        }
        self.declaring(&m.file)
    }

    fn module_of_decl(&self, s: &Sym) -> store::Result<Option<Def>> {
        let Some(sig) = &s.signature else {
            let mut chain = s.chain();
            chain.push(s.name.clone());
            return Ok(Some(Def::Module(Module {
                file: s.path().to_string(),
                chain,
            })));
        };
        let mut found = vec![];
        for f in sig.split('|') {
            if self.exists("SELECT 1 FROM files WHERE path = ?1", [f])? {
                found.push(f);
            }
        }
        Ok(match found.as_slice() {
            [f] => Some(Def::Module(Module {
                file: f.to_string(),
                chain: vec![],
            })),
            _ => None,
        })
    }

    /// The package of a crate root: the nearest `Cargo.toml` above it with a package name.
    fn package(&self, file: &str) -> store::Result<Option<(Sym, String)>> {
        let mut dir = file.rsplit_once('/').map_or("", |(d, _)| d);
        loop {
            let cargo = if dir.is_empty() {
                "Cargo.toml".to_string()
            } else {
                format!("{dir}/Cargo.toml")
            };
            let sql = format!(
                "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'package'"
            );
            if let Some(p) = self.syms(&sql, [&cargo])?.into_iter().next() {
                let base = if dir.is_empty() {
                    String::new()
                } else {
                    format!("{dir}/")
                };
                return Ok(Some((p, base)));
            }
            if dir.is_empty() {
                return Ok(None);
            }
            dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
        }
    }

    /// An extern crate name seen from a module: the package's library from its other crates, the standard crates and
    /// dependencies as external.
    fn extern_crate(&self, from: &Module, name: &str) -> store::Result<Option<Def>> {
        if EXTERN_CRATES.contains(&name) {
            return Ok(Some(Def::External));
        }
        let Some(root) = self.crate_root(from)? else {
            return Ok(None);
        };
        let Some((pkg, base)) = self.package(&root.file)? else {
            return Ok(None);
        };
        if pkg.name == name {
            let lib = format!("{base}src/lib.rs");
            if lib != root.file && self.is_root(&lib)? {
                return Ok(Some(Def::Module(Module {
                    file: lib,
                    chain: vec![],
                })));
            }
            return Ok(None);
        }
        let dep = self.exists(
            "SELECT 1 FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'dependency' AND name = ?2",
            [pkg.path(), name],
        )?;
        Ok(dep.then_some(Def::External))
    }

    // ---- name lookup

    fn children(&self, m: &Module, name: &str) -> store::Result<Vec<Sym>> {
        let mut chain = m.chain.clone();
        chain.push(name.to_string());
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND qualified_name = ?2 AND kind IN {ITEM_KINDS}"
        );
        self.syms(&sql, [&m.file, &qualified(&m.file, &chain)])
    }

    /// Whether a module may define `name` through items no rule sees: an item-level macro or proc-macro attribute
    /// (any name), or code past the extractor's depth bound that writes that name.
    fn has_item_macros(&self, m: &Module, name: &str) -> store::Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT qualified_name, name, signature FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'macro_items'",
        )?;
        let found: Vec<(String, String, Option<String>)> = stmt
            .query_map([&m.file], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut chain = m.chain.clone();
        chain.push(String::new());
        let at = qualified(&m.file, &chain);
        Ok(found.iter().any(|(q, n, sig)| {
            q.strip_prefix(at.as_str())
                .is_some_and(|rest| !rest.contains("::"))
                && (sig.as_deref() != Some(DEEP_SIG) || n == name || n == ANY)
        }))
    }

    fn visible(&self, s: &Sym, owner: &Module, from: Option<&Module>) -> store::Result<bool> {
        let Some(from) = from else { return Ok(true) };
        match s.visibility.as_deref() {
            Some("pub(super)") => match self.parent(owner)? {
                Some(p) => self.is_within(from, &p),
                None => Ok(false),
            },
            Some("pub") => Ok(true),
            // pub(in path), stored without spaces: within that module, an ancestor of the owner
            Some(v) if v.starts_with("pub(in") => {
                let p = v["pub(in".len()..].trim_end_matches(')');
                let target = self.use_path(owner, &split(p), Ns::Type, &Qual::default())?;
                match target.defs.as_slice() {
                    [Def::Module(m)] if target.doubt.is_none() && self.is_within(owner, m)? => {
                        self.is_within(from, m)
                    }
                    _ => {
                        self.unsure.set(true);
                        Ok(true)
                    }
                }
            }
            // pub(crate): the same crate
            Some(v) if v.starts_with("pub") && v != "pub(self)" => {
                Ok(self.crate_root(from)?.is_some()
                    && self.crate_root(from)? == self.crate_root(owner)?)
            }
            _ => self.is_within(from, owner),
        }
    }

    /// A name in one module: its items and use bindings, then its glob imports. `from` is the importing module when
    /// the lookup goes through a glob (visibility applies), `None` for an explicit path.
    fn in_module(
        &self,
        m: &Module,
        name: &str,
        ns: Ns,
        from: Option<&Module>,
        seen: &mut BTreeSet<Module>,
    ) -> store::Result<Res> {
        self.nested(|| self.in_module_at(m, name, ns, from, seen))
    }

    /// Runs one nested lookup; beyond `MAX_NESTING` it finds nothing and the site is not proven.
    fn nested(&self, f: impl FnOnce() -> store::Result<Res>) -> store::Result<Res> {
        if self.nesting.get() >= crate::settings::get().graph.rust.resolve_max_nesting {
            return Ok(Res {
                defs: vec![],
                doubt: Some(Reason::NoSuchTarget),
            });
        }
        self.nesting.set(self.nesting.get() + 1);
        let r = f();
        self.nesting.set(self.nesting.get() - 1);
        r
    }

    fn in_module_at(
        &self,
        m: &Module,
        name: &str,
        ns: Ns,
        from: Option<&Module>,
        seen: &mut BTreeSet<Module>,
    ) -> store::Result<Res> {
        if self.deeper() {
            return Ok(Res {
                defs: vec![],
                doubt: Some(Reason::NoSuchTarget),
            });
        }
        let mut res = Res::default();
        for s in self.children(m, name)? {
            if !self.visible(&s, m, from)? {
                continue;
            }
            if s.kind() == kind::USE {
                if let Some(r) = self.follow(&s, m, ns)? {
                    res.add(r);
                }
            } else if ns_ok(&s, ns) {
                res.add(self.def(&s)?);
            }
        }
        if !res.defs.is_empty() || res.doubt.is_some() {
            return Ok(res);
        }
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'use_glob' AND qualified_name = ?2"
        );
        let mut chain = m.chain.clone();
        chain.push("*".into());
        let globs = self.syms(&sql, [&m.file, &qualified(&m.file, &chain)])?;
        let importer = from.unwrap_or(m).clone();
        for g in globs {
            if !self.visible(&g, m, from)? {
                continue;
            }
            res.add(self.through_glob(m, &g, name, ns, &importer, seen)?);
        }
        if self.has_item_macros(m, name)? {
            res.doubt = Some(Reason::MacroUnexpanded);
        }
        Ok(res)
    }

    fn through_glob(
        &self,
        m: &Module,
        g: &Sym,
        name: &str,
        ns: Ns,
        importer: &Module,
        seen: &mut BTreeSet<Module>,
    ) -> store::Result<Res> {
        let Some(src) = self.follow(g, m, Ns::Type)? else {
            return Ok(Res::default());
        };
        let mut res = Res {
            defs: vec![],
            doubt: src.doubt,
        };
        for d in src.defs {
            match d {
                Def::Module(sm) => {
                    if seen.insert(sm.clone()) {
                        res.add(self.in_module(&sm, name, ns, Some(importer), seen)?);
                    }
                }
                Def::Sym(e) if e.kind() == kind::ENUM => res.add(self.variant(&e, name, ns)?),
                // a name may come from an external glob; with nothing else found it is external
                Def::External | Def::Unknown => res.doubt = res.doubt.or(Some(Reason::External)),
                Def::Sym(_) => {}
            }
        }
        Ok(res)
    }

    fn def(&self, s: &Sym) -> store::Result<Res> {
        if s.kind() == kind::MOD {
            let mut r = self.module_of_decl(s)?.map(Res::of).unwrap_or_default();
            if s.attributes != "[]" {
                r.doubt = r.doubt.or(Some(Reason::CfgUnknown));
            }
            return Ok(r);
        }
        Ok(Res::of(Def::Sym(s.clone())))
    }

    fn sym_at(&self, file: &str, at: u32, name: &str) -> store::Result<Option<Sym>> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND path = ?2 AND name_start = ?3"
        );
        Ok(self
            .syms(&sql, rusqlite::params![name, file, at])?
            .into_iter()
            .next())
    }

    /// A first path segment or bare name: block-level globs, its lexical binding, the module, then extern crates and
    /// the prelude.
    fn scope(&self, from: &Module, name: &str, ns: Ns, q: &Qual) -> store::Result<Res> {
        for &g in &q.globs {
            let Some(gs) = self.sym_at(&from.file, g, "*")? else {
                continue;
            };
            let mut seen = BTreeSet::new();
            let r = self.through_glob(from, &gs, name, ns, from, &mut seen)?;
            if !r.defs.is_empty() {
                return Ok(r);
            }
            if r.doubt.is_some() {
                return Ok(Res {
                    defs: vec![],
                    doubt: Some(Reason::MacroUnexpanded),
                });
            }
        }
        if let Some(at) = q.at {
            let Some(s) = self.sym_at(&from.file, at, name)? else {
                return Ok(Res::default());
            };
            return match s.kind() {
                kind::USE => Ok(self.follow(&s, from, ns)?.unwrap_or_default()),
                kind::USE_GLOB => Ok(Res::default()),
                _ => self.def(&s),
            };
        }
        let mut seen = BTreeSet::new();
        let found = self.in_module(from, name, ns, None, &mut seen)?;
        if !found.defs.is_empty() {
            return Ok(found);
        }
        if found.doubt == Some(Reason::MacroUnexpanded) {
            return Ok(found);
        }
        if matches!(ns, Ns::Type | Ns::Any)
            && let Some(d) = self.extern_crate(from, name)?
        {
            return Ok(Res::of(d));
        }
        let prelude = match ns {
            Ns::Type => PRELUDE_TYPES.contains(&name),
            Ns::Value => PRELUDE_VALUES.contains(&name),
            Ns::Macro => STD_MACROS.contains(&name),
            Ns::Any => PRELUDE_TYPES.contains(&name) || PRELUDE_VALUES.contains(&name),
        };
        if prelude || found.doubt == Some(Reason::External) {
            return Ok(Res::of(Def::External));
        }
        Ok(Res::default())
    }

    /// A path from a module; `q` carries the site's lexical facts (bindings of the first segment, the self type).
    fn path(&self, from: &Module, segs: &[String], ns: Ns, q: &Qual) -> store::Result<Res> {
        self.nested(|| self.path_at(from, segs, ns, q))
    }

    fn path_at(&self, from: &Module, segs: &[String], ns: Ns, q: &Qual) -> store::Result<Res> {
        if self.deeper() || segs.is_empty() {
            return Ok(Res {
                defs: vec![],
                doubt: Some(Reason::NoSuchTarget),
            });
        }
        let ns_at = |i: usize| if i + 1 == segs.len() { ns } else { Ns::Type };
        let mut rest = 1;
        let mut cur = match segs[0].as_str() {
            "crate" | "$crate" => self
                .crate_root(from)?
                .map(|m| Res::of(Def::Module(m)))
                .unwrap_or_default(),
            "self" => Res::of(Def::Module(from.clone())),
            "super" => self
                .parent(from)?
                .map(|m| Res::of(Def::Module(m)))
                .unwrap_or_default(),
            // `::x`: a name in the crate root in edition 2015, an extern crate after it
            "" => {
                rest = 2;
                let Some(c) = segs.get(1) else {
                    return Ok(Res::default());
                };
                let old = match self.crate_root(from)? {
                    Some(root) => self.in_module(&root, c, ns_at(1), None, &mut BTreeSet::new())?,
                    None => Res::default(),
                };
                let new = self.extern_crate(from, c)?.map(Res::of).unwrap_or_default();
                match self.file_ctx(&from.file)?.edition_2015 {
                    Some(true) => old,
                    Some(false) => new,
                    None => agree(new, old),
                }
            }
            "Self" => {
                let (mut r, via_trait) = self.self_type(from, q)?;
                // seen only through the trait, an associated type is the trait's; other items may be the type's own
                if via_trait && !(segs.len() == 2 && ns == Ns::Type) {
                    r.doubt = r.doubt.or(Some(Reason::AmbiguousName));
                }
                r
            }
            "?" => Res::of(Def::Unknown),
            first => self.scope(from, first, ns_at(0), q)?,
        };
        for (i, seg) in segs.iter().enumerate().skip(rest) {
            let mut next = Res {
                defs: vec![],
                doubt: cur.doubt,
            };
            for d in &cur.defs {
                match d {
                    Def::Module(m) => match seg.as_str() {
                        "super" => next.add(
                            self.parent(m)?
                                .map(|p| Res::of(Def::Module(p)))
                                .unwrap_or_default(),
                        ),
                        "self" => next.add(Res::of(Def::Module(m.clone()))),
                        _ => next.add(self.in_module(
                            m,
                            seg,
                            ns_at(i),
                            None,
                            &mut BTreeSet::new(),
                        )?),
                    },
                    Def::Sym(s) if seg == "self" => next.add(Res::of(Def::Sym(s.clone()))),
                    Def::Sym(s) => next.add(self.assoc(s, seg, ns_at(i), from)?),
                    other => next.add(Res::of(other.clone())),
                }
            }
            cur = next;
        }
        Ok(cur)
    }

    /// `Self`: the impl's self type, or the trait (in a trait, or in a trait impl for a type outside the graph, the
    /// second value then being true).
    fn self_type(&self, from: &Module, q: &Qual) -> store::Result<(Res, bool)> {
        let mut own = Res::default();
        if let Some(p) = &q.self_ty {
            own = self.path(from, p, Ns::Type, &Qual::default())?;
            if own.defs.iter().any(|d| matches!(d, Def::Sym(_))) || q.trait_.is_none() {
                return Ok((own, false));
            }
        }
        match &q.trait_ {
            Some(p) => Ok((
                self.path(from, p, Ns::Type, &Qual::default())?,
                q.self_ty.is_some(),
            )),
            None => Ok((own, false)),
        }
    }

    fn variant(&self, e: &Sym, name: &str, ns: Ns) -> store::Result<Res> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'variant' AND qualified_name = ?2"
        );
        let q = format!("{}::{name}", e.key.qualified_name);
        Ok(Res {
            defs: self
                .syms(&sql, [e.path(), &q])?
                .into_iter()
                .filter(|v| ns_ok(v, ns))
                .map(Def::Sym)
                .collect(),
            doubt: None,
        })
    }

    /// The symbol a type alias names, and whether it is behind a smart pointer.
    fn alias(&self, t: &Sym) -> store::Result<(Res, bool)> {
        match &t.signature {
            Some(sig) => self.type_of(&self.module_of(t)?, &split(sig), &Qual::default()),
            None => Ok((Res::of(Def::Unknown), false)),
        }
    }

    /// `T::name`: a variant, a trait's item, or an associated item of the type's impls.
    fn assoc(&self, t: &Sym, name: &str, ns: Ns, from: &Module) -> store::Result<Res> {
        self.nested(|| self.assoc_at(t, name, ns, from))
    }

    fn assoc_at(&self, t: &Sym, name: &str, ns: Ns, from: &Module) -> store::Result<Res> {
        match t.kind() {
            kind::TYPE if t.signature.is_some() => {
                let (target, pointer) = self.alias(t)?;
                // an alias of `Box<T>` names `Box`'s items, not `T`'s
                if pointer {
                    return Ok(Res::of(Def::External));
                }
                let mut out = Res {
                    defs: vec![],
                    doubt: target.doubt,
                };
                for d in target.defs {
                    match d {
                        Def::Sym(s) => out.add(self.assoc(&s, name, ns, from)?),
                        other => out.add(Res::of(other)),
                    }
                }
                Ok(out)
            }
            kind::ENUM => {
                let v = self.variant(t, name, ns)?;
                if !v.defs.is_empty() {
                    return Ok(v);
                }
                self.impl_items(t, name, ns, from)
            }
            kind::STRUCT | kind::UNION => self.impl_items(t, name, ns, from),
            kind::TRAIT => self.trait_items(t, name, ns),
            kind::GENERIC => self.bound_items(t, name, ns),
            kind::LOCAL | kind::TYPE => Ok(Res::of(Def::Unknown)),
            _ => Ok(Res::default()),
        }
    }

    /// `T::name` for a generic parameter: the item of one of its bounds' traits.
    fn bound_items(&self, g: &Sym, name: &str, ns: Ns) -> store::Result<Res> {
        let sig = g.signature.as_deref().unwrap_or("");
        let mut out = Res::default();
        for b in sig.split(" + ").filter(|b| !b.is_empty() && *b != "const") {
            let (lex, segs) = lexical(b);
            let tr = self.path(&self.module_of(g)?, &segs, Ns::Type, &lex)?;
            for d in tr.defs {
                if let Def::Sym(t) = d
                    && t.kind() == kind::TRAIT
                {
                    out.add(self.trait_items(&t, name, ns)?);
                }
            }
        }
        if out.defs.is_empty() {
            out.defs.push(Def::Unknown);
        }
        Ok(out)
    }

    fn trait_items(&self, t: &Sym, name: &str, ns: Ns) -> store::Result<Res> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND path = ?2 AND parent_kind = 'trait' AND parent_qualified_name = ?3 AND parent_ordinal = ?4"
        );
        let items = self.syms(
            &sql,
            rusqlite::params![name, t.path(), t.key.qualified_name, t.key.ordinal],
        )?;
        Ok(Res {
            defs: items
                .into_iter()
                .filter(|s| ns_ok(s, ns) || s.kind() == kind::TYPE)
                .map(Def::Sym)
                .collect(),
            doubt: None,
        })
    }

    /// Impls in the graph whose self type resolves to `t`, with their trait when they have one, and whether an inherent
    /// impl covers only some instantiations of `t` (`impl Foo<i32>`, or `impl Foo` when `Foo` has a defaulted
    /// parameter).
    fn impls_of(&self, t: &Sym) -> store::Result<Vec<(Sym, Option<Res>, bool)>> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND kind = 'impl'"
        );
        let mut out = vec![];
        for i in self.syms(&sql, [&t.name])? {
            let sig = i.signature.clone().unwrap_or_default();
            let (tr, ty) = match sig.split_once(" for ") {
                Some((tr, ty)) => (Some(tr.to_string()), ty.to_string()),
                None => (None, sig),
            };
            if ty == "_" || ty == "&" {
                continue;
            }
            // `<k>`: `k` arguments, each a distinct parameter of the impl; `<..>`: anything else
            let (ty, args) = match ty.split_once('<') {
                Some((p, a)) => (p.to_string(), Some(a.trim_end_matches('>').to_string())),
                None => (ty, None),
            };
            let m = self.module_of(&i)?;
            let self_ty = self.path(&m, &split(&ty), Ns::Type, &Qual::default())?;
            if self_ty.defs != [Def::Sym(t.clone())] {
                continue;
            }
            // complete: as many parameters as the type declares, and `?Sized` on each when the type has one
            let partial = match args.as_deref() {
                None => false,
                Some(k) => {
                    let (count, relaxed) = generic_count(t);
                    let (k, q) = k.strip_suffix('?').map_or((k, false), |k| (k, true));
                    k.parse::<u32>().ok() != Some(count) || (relaxed && !q)
                }
            };
            let tr = match tr {
                Some(p) => Some(self.path(&m, &split(&p), Ns::Type, &Qual::default())?),
                None => None,
            };
            out.push((i, tr, partial));
        }
        Ok(out)
    }

    /// Associated items named `name` of a type, as a path (`T::f`) finds them: an inherent item the site can see wins;
    /// otherwise the items of its trait impls and the traits' provided items. A trait's value item is not a proof (its
    /// trait may be out of scope, and an inherent impl a macro or an alias writes may win); an associated type is the
    /// trait's declaration.
    fn impl_items(&self, t: &Sym, name: &str, ns: Ns, from: &Module) -> store::Result<Res> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND path = ?2 AND parent_kind = 'impl' AND parent_qualified_name = ?3 AND parent_ordinal = ?4"
        );
        let keep = |s: &Sym| ns_ok(s, ns) || (ns == Ns::Type && s.kind() == kind::TYPE);
        let (mut inherent, mut traits) = (Res::default(), Res::default());
        let mut partial = vec![];
        for (i, tr, part) in self.impls_of(t)? {
            let items: Vec<Sym> = self
                .syms(
                    &sql,
                    rusqlite::params![name, i.path(), i.key.qualified_name, i.key.ordinal],
                )?
                .into_iter()
                .filter(keep)
                .collect();
            match tr {
                None => {
                    if part {
                        partial.extend(items.iter().map(|s| s.key.clone()));
                    }
                    inherent.add(Res {
                        defs: items.into_iter().map(Def::Sym).collect(),
                        doubt: None,
                    })
                }
                Some(tr) if !items.is_empty() => {
                    for it in items {
                        if it.kind() != kind::TYPE {
                            traits.add(Res::of(Def::Sym(it)));
                            continue;
                        }
                        // an associated type of a trait impl is named through the trait's declaration
                        for d in &tr.defs {
                            match d {
                                Def::Sym(ts) if ts.kind() == kind::TRAIT => {
                                    traits.add(self.trait_items(ts, name, ns)?)
                                }
                                Def::Sym(_) => {}
                                other => traits.add(Res::of(other.clone())),
                            }
                        }
                    }
                }
                Some(tr) => {
                    for d in tr.defs {
                        match d {
                            Def::Sym(ts) if ts.kind() == kind::TRAIT => {
                                traits.add(self.trait_items(&ts, name, ns)?);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        // rustc skips inherent items the site cannot see
        let mut seen = Res::default();
        for d in inherent.defs {
            if let Def::Sym(s) = &d
                && self.visible(s, &self.module_of(s)?, Some(from))?
            {
                seen.add(Res::of(d));
            }
        }
        // an impl for some instantiations: the site's may be another, whose trait items it then finds
        if seen
            .defs
            .iter()
            .any(|d| matches!(d, Def::Sym(s) if partial.contains(&s.key)))
        {
            seen.add(traits);
            seen.doubt = Some(Reason::AmbiguousName);
            return Ok(seen);
        }
        if !seen.defs.is_empty() {
            return Ok(seen);
        }
        if !traits.defs.is_empty() && ns != Ns::Type {
            traits.doubt = Some(Reason::AmbiguousName);
        }
        Ok(traits)
    }

    /// A name a single-identifier pattern binds (or the pattern's own name, when `q.at` is none): rustc reads the
    /// pattern as a path when the name, looked up without the binding, is a constant, static, unit struct or unit
    /// variant, and as a binding otherwise. `res` is the binding (a local symbol); with `check` false a block binding
    /// or glob of unknown kind was in the way, and both readings stay.
    fn pattern(
        &self,
        from: &Module,
        name: &str,
        q: &Qual,
        res: Res,
        check: bool,
    ) -> store::Result<Res> {
        let local = |r: &Res| matches!(r.defs.as_slice(), [Def::Sym(s)] if s.kind() == kind::LOCAL);
        if q.at.is_some() && !local(&res) {
            // a block glob or item nearer than the binding answered
            return Ok(res);
        }
        let binding = if q.at.is_some() { res } else { Res::default() };
        let path = self.scope(from, name, Ns::Value, &Qual::default())?;
        // functions (and locals) are not patterns; anything else of the value namespace is, or is an error
        let is_path =
            |d: &Def| !matches!(d, Def::Sym(s) if matches!(s.kind(), kind::FN | kind::LOCAL));
        // an item under an unknown cfg may not exist: it decides nothing
        let mut conditional = false;
        for d in &path.defs {
            if let Def::Sym(s) = d {
                conditional |= s.attributes != "[]" || self.file_ctx(s.path())?.cfg;
            }
        }
        let known = check && path.doubt.is_none() && !conditional;
        if known && !path.defs.iter().any(is_path) {
            return Ok(binding);
        }
        if known && path.defs.iter().all(|d| matches!(d, Def::Sym(_))) {
            return Ok(path);
        }
        let doubt = path.doubt;
        let mut out = binding;
        out.add(Res {
            defs: path.defs.into_iter().filter(is_path).collect(),
            doubt: None,
        });
        out.doubt = Some(if out.defs.is_empty() {
            doubt.unwrap_or(Reason::NoSuchTarget)
        } else {
            Reason::AmbiguousName
        });
        Ok(out)
    }

    fn macro_count(&self, name: &str) -> store::Result<u32> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT COUNT(*) FROM symbols WHERE language = 'rust' AND name = ?1 AND kind = 'macro'",
        )?;
        Ok(stmt.query_row([name], |r| r.get(0))?)
    }

    /// Whether one of these statement macros may expand to items: anything but a standard expression macro that no
    /// macro or use binding of the graph shadows.
    fn may_define_items(&self, macros: &[String]) -> store::Result<bool> {
        for m in macros {
            let shadowed = self.exists(
                "SELECT 1 FROM symbols WHERE language = 'rust' AND name = ?1 AND kind IN ('macro', 'use', 'use_glob')",
                [m],
            )?;
            if shadowed || !EXPRESSION_MACROS.contains(&m.as_str()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // ---- members

    /// A type path as extraction writes it: `Box::*::T` is `T` behind a standard smart pointer (the pointer path must
    /// name the standard one).
    /// The second value tells whether a pointer was crossed.
    fn type_of(&self, from: &Module, segs: &[String], q: &Qual) -> store::Result<(Res, bool)> {
        let Some(star) = segs.iter().position(|s| s == "*") else {
            return Ok((self.path(from, segs, Ns::Type, q)?, false));
        };
        let ptr = self.path(from, &segs[..star], Ns::Type, q)?;
        if ptr.defs != [Def::External] || ptr.doubt.is_some() {
            return Ok((Res::of(Def::Unknown), true));
        }
        let (inner, _) = self.type_of(from, &segs[star + 1..], &Qual::default())?;
        Ok((inner, true))
    }

    /// The type a receiver path and its field chain name (fields behind a smart pointer are its pointee's).
    fn receiver(&self, from: &Module, q: &Qual) -> store::Result<Option<Res>> {
        let Some(recv) = &q.recv else { return Ok(None) };
        let (mut cur, _) = self.type_of(from, recv, q)?;
        for f in &q.via {
            let mut next = Res {
                defs: vec![],
                doubt: cur.doubt,
            };
            for d in &cur.defs {
                match d {
                    Def::Sym(s) => {
                        for fs in self.fields(s, f, from)?.defs {
                            match fs {
                                Def::Sym(field) => match &field.signature {
                                    Some(ty) => {
                                        // the field's type is written in the module of its struct
                                        let owner = self.module_of(&field)?;
                                        next.add(
                                            self.type_of(&owner, &split(ty), &Qual::default())?.0,
                                        )
                                    }
                                    None => next.add(Res::of(Def::Unknown)),
                                },
                                other => next.add(Res::of(other)),
                            }
                        }
                    }
                    other => next.add(Res::of(other.clone())),
                }
            }
            cur = next;
        }
        Ok(Some(cur))
    }

    /// A field of a type as rustc's field lookup finds it from `from`: a field the site cannot see is skipped and the
    /// lookup goes on through `Deref`, which the rules do not follow (`Unknown`).
    fn fields(&self, t: &Sym, name: &str, from: &Module) -> store::Result<Res> {
        self.nested(|| self.fields_at(t, name, from))
    }

    fn fields_at(&self, t: &Sym, name: &str, from: &Module) -> store::Result<Res> {
        match t.kind() {
            kind::STRUCT | kind::UNION | kind::VARIANT => {
                let sql = format!(
                    "SELECT {COLS} FROM symbols WHERE language = 'rust' AND path = ?1 AND kind = 'field' AND qualified_name = ?2"
                );
                let q = format!("{}::{name}", t.key.qualified_name);
                let mut out = Res::default();
                for f in self.syms(&sql, [t.path(), &q])? {
                    // a variant's fields are as visible as its enum
                    let seen = t.kind() == kind::VARIANT
                        || self.visible(&f, &self.module_of(&f)?, Some(from))?;
                    out.add(Res::of(if seen { Def::Sym(f) } else { Def::Unknown }));
                }
                Ok(out)
            }
            kind::TYPE => {
                let (target, _) = self.alias(t)?;
                let mut out = Res {
                    defs: vec![],
                    doubt: target.doubt,
                };
                for d in target.defs {
                    match d {
                        Def::Sym(s) => out.add(self.fields(&s, name, from)?),
                        other => out.add(Res::of(other)),
                    }
                }
                Ok(out)
            }
            _ => Ok(Res::of(Def::Unknown)),
        }
    }

    /// A field access from the receiver's type when the rules know it. A method call is never proven (owner decision,
    /// 2026-12-04): its candidates are the methods of that name. Without a known receiver type, every member of that
    /// name is a candidate.
    fn member(&self, from: &Module, name: &str, q: &Qual, method: bool) -> store::Result<Res> {
        if !method && let Some(recv) = self.receiver(from, q)? {
            let mut out = Res {
                defs: vec![],
                doubt: recv.doubt,
            };
            for d in &recv.defs {
                match d {
                    Def::Sym(s) => out.add(self.fields(s, name, from)?),
                    other => out.add(Res::of(other.clone())),
                }
            }
            if !out.defs.is_empty() && !out.defs.contains(&Def::Unknown) {
                return Ok(out);
            }
            if out.defs.contains(&Def::External) {
                return Ok(Res::of(Def::External));
            }
        }
        // the receiver's type is unknown: every member of that name is a candidate
        let sql = if method {
            format!(
                "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND kind = 'fn' AND parent_kind IN ('impl', 'trait')"
            )
        } else {
            format!(
                "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND kind = 'field'"
            )
        };
        let found: Vec<Def> = self
            .syms(&sql, [name])?
            .into_iter()
            .filter(|s| !method || s.has_self_param())
            .map(Def::Sym)
            .collect();
        Ok(Res {
            doubt: Some(Reason::ReceiverUnknown),
            defs: if found.is_empty() { vec![] } else { found },
        })
    }

    /// A bare macro name at byte `at`: the `macro_rules` textually in scope (the last one defined before the site in
    /// an enclosing module of its file, or of the files declaring it before their `mod` item), else path-based scope
    /// (use bindings, `#[macro_export]` macros, the standard prelude). Proven only when no other `macro_rules` of the
    /// crate may be in textual scope there (through `#[macro_use]` or a block).
    fn macro_name(&self, from: &Module, name: &str, at: u32, q: &Qual) -> store::Result<Res> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE language = 'rust' AND name = ?1 AND kind = 'macro'"
        );
        let root = self.crate_root(from)?;
        let mut all = vec![];
        for s in self.syms(&sql, [name])? {
            let m = self.module_of(&s)?;
            if root.is_some() && self.crate_root(&m)? == root {
                // declared directly in a module, not in a function body
                let in_module = m.chain == s.chain();
                all.push((s, in_module));
            }
        }
        // the points the walk looked from: (file, byte before which definitions are in textual scope)
        let mut points: Vec<(String, u32)> = vec![];
        let (mut file, mut chain, mut before) = (from.file.clone(), from.chain.clone(), at);
        let mut pick = None;
        for _ in 0..crate::settings::get().graph.rust.macro_scope_steps {
            if q.at.is_some() {
                break;
            }
            points.push((file.clone(), before));
            pick = all
                .iter()
                .filter(|(s, in_module)| {
                    *in_module
                        && s.path() == file
                        && s.name_start < before
                        && chain.starts_with(&s.chain())
                })
                .max_by_key(|(s, _)| s.name_start)
                .map(|(s, _)| s.clone());
            if pick.is_some() {
                break;
            }
            let Some(d) = self.declaring(&file)? else {
                break;
            };
            before = d.name_start;
            chain = self.module_of(&d)?.chain;
            file = d.key.path;
        }
        if let Some(p) = pick {
            // every other definition is shadowed by the pick, or after a point the walk looked from
            let shadowed = |s: &Sym| {
                (s.path() == p.path() && s.name_start < p.name_start)
                    || points
                        .iter()
                        .any(|(f, b)| s.path() == f && s.name_start > *b)
            };
            let others = all.iter().any(|(s, _)| s != &p && !shadowed(s));
            let imported = self
                .children(from, name)?
                .iter()
                .any(|s| s.kind() == kind::USE);
            let mut r = Res::of(Def::Sym(p));
            if others || imported {
                r.doubt = Some(Reason::AmbiguousName);
            }
            return Ok(r);
        }
        let mut r = self.scope(from, name, Ns::Macro, q)?;
        if !all.is_empty() {
            for (s, _) in all {
                r.add(Res::of(Def::Sym(s)));
            }
            r.doubt = r.doubt.or(Some(Reason::AmbiguousName));
        }
        Ok(r)
    }
}

/// A signature path and the lexical start it records: a first segment `@<name start>+<glob>...` says the path
/// starts from a block binding (and block globs), as a site's `at` and `g` tags do.
fn lexical(path: &str) -> (Qual, Vec<String>) {
    let mut segs = split(path);
    let mut q = Qual::default();
    if let Some(lex) = segs
        .first()
        .and_then(|s| s.strip_prefix('@'))
        .map(str::to_string)
    {
        let mut parts = lex.split('+');
        q.at = parts.next().and_then(|a| a.parse().ok());
        q.globs = parts.filter_map(|g| g.parse().ok()).collect();
        segs.remove(0);
    }
    (q, segs)
}

/// The type and const parameters a type declares, from the `<n>` its signature ends with, and whether one may be
/// unsized (`<n?>`).
fn generic_count(t: &Sym) -> (u32, bool) {
    let Some(n) = t
        .signature
        .as_deref()
        .and_then(|s| s.split_once('<'))
        .map(|(_, n)| n.trim_end_matches('>'))
    else {
        return (0, false);
    };
    let (n, relaxed) = n.strip_suffix('?').map_or((n, false), |n| (n, true));
    (n.parse().unwrap_or(0), relaxed)
}

/// Two readings of one path (as under an unknown edition): one answer when they agree, else both, not proven.
fn agree(mut a: Res, b: Res) -> Res {
    if a.defs == b.defs && a.doubt == b.doubt {
        return a;
    }
    a.add(b);
    a.doubt = a.doubt.or(Some(Reason::AmbiguousName));
    a
}

fn split(path: &str) -> Vec<String> {
    path.split("::").map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::CONTEXTS_COMPUTED;
    use crate::confine::Root;
    use crate::index::{Dispatch, Extractor, Indexer};
    use crate::rust::Rust;
    use crate::store::Writer;
    use std::path::Path;

    fn computed_once_a_pass<E: Extractor>(name: &str, extractor: E) {
        let base = std::env::temp_dir().join(format!(
            "provemap-rust-context-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let (root, data) = (base.join("root"), base.join("data"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        let put = |rel: &str, text: &str| std::fs::write(root.join(Path::new(rel)), text).unwrap();
        put("src/lib.rs", "mod a;\npub fn f() {}\n");
        put("src/a.rs", "use crate::f;\npub fn g() { f(); f(); f(); }\n");
        let writer = Writer::open(&data).unwrap().expect("lease");
        let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, extractor);

        CONTEXTS_COMPUTED.set(0);
        let sites = ix.sweep().unwrap().resolved;
        assert!(sites > 2, "{sites} sites");
        // `lib.rs` and `a.rs`, however many sites ask for them
        assert_eq!(CONTEXTS_COMPUTED.get(), 2);

        // nothing is kept for the next pass: it asks for both again
        put(
            "src/a.rs",
            "use crate::f;\npub fn g() { f(); f(); f(); f(); }\n",
        );
        CONTEXTS_COMPUTED.set(0);
        ix.sweep().unwrap();
        assert_eq!(CONTEXTS_COMPUTED.get(), 2);

        drop(ix);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The context of a file (its crate root, edition and `cfg`) is computed once in a resolution pass, not once a site.
    #[test]
    fn the_context_of_a_file_is_computed_once_in_a_pass() {
        computed_once_a_pass("alone", Rust);
        computed_once_a_pass("dispatch", Dispatch::new(vec![Box::new(Rust)]));
    }
}
