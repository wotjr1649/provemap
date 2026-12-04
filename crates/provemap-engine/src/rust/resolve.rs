//! Rust resolution from stored facts: module trees from `mod` declarations and the `files` table, scopes from item and
//! use-binding symbols, the crate name from `Cargo.toml`. A site is `resolved` only when these rules prove one
//! target; anything a rule cannot see (unexpanded macros, unevaluated cfg, receiver types) makes it `candidate` or
//! `unresolved`.

use super::extract::{Ns, role};
use super::{Qual, kind, module_prefix, qualified};
use crate::index::SiteRow;
use crate::model::{Edge, EdgeKind, Reason, Status, SymbolKey};
use crate::store;
use rusqlite::Connection;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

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

    /// How a method takes `self`: `value`, `ref` or `mut`; none for an explicit `self: T` or no `self`.
    fn self_mode(&self) -> Option<&'static str> {
        if !self.has_self_param() {
            return None;
        }
        let sig = self.signature.as_deref().unwrap_or("");
        let first = sig[sig.find('(')? + 1..]
            .split([',', ')'])
            .next()
            .unwrap_or("")
            .trim();
        if first.contains(':') {
            return None;
        }
        let words: Vec<&str> = first
            .split(|c: char| c.is_whitespace() || c == '&')
            .filter(|w| !w.is_empty() && !w.starts_with('\''))
            .collect();
        Some(match (first.starts_with('&'), words.as_slice()) {
            (false, _) => "value",
            (true, ["mut", "self"]) => "mut",
            (true, _) => "ref",
        })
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
                kind::FN | kind::CONST | kind::STATIC | kind::VARIANT | kind::LOCAL
            ) || (k == kind::GENERIC && s.signature.as_deref() == Some("const"))
                // a unit or tuple struct's constructor; a struct with named fields is a type only
                || (k == kind::STRUCT && s.signature.as_deref() != Some("named"))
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
/// How a standard trait method takes `self`, for the names in `STD_TRAIT_METHODS` (none: not one, or unknown).
fn std_mode(name: &str) -> Option<&'static str> {
    match name {
        "add" | "sub" | "mul" | "div" | "rem" | "neg" | "not" | "shl" | "shr" | "bitand"
        | "bitor" | "bitxor" | "into" | "into_iter" | "try_into" | "max" | "min" | "clamp"
        | "call_once" => Some("value"),
        "add_assign" | "sub_assign" | "mul_assign" | "div_assign" | "as_mut" | "borrow_mut"
        | "deref_mut" | "index_mut" | "next" | "next_back" | "extend" | "write" | "write_fmt"
        | "write_str" | "flush" | "read" | "call_mut" | "clone_from" | "drop" => Some("mut"),
        "as_ref" | "borrow" | "clone" | "cmp" | "deref" | "eq" | "ne" | "fmt" | "hash"
        | "index" | "len" | "size_hint" | "partial_cmp" | "lt" | "le" | "gt" | "ge"
        | "to_owned" | "to_string" | "call" => Some("ref"),
        _ => None,
    }
}

/// Standard traits by name: an impl of another external trait may bring methods of any name.
const STD_TRAITS: &[&str] = &[
    "AsMut",
    "AsRef",
    "Borrow",
    "BorrowMut",
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Deref",
    "DerefMut",
    "Display",
    "DoubleEndedIterator",
    "Drop",
    "Eq",
    "Error",
    "ExactSizeIterator",
    "Extend",
    "From",
    "FromIterator",
    "FromStr",
    "Hash",
    "Hasher",
    "Index",
    "IndexMut",
    "Into",
    "IntoIterator",
    "Iterator",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Send",
    "Sync",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Unpin",
    "Write",
    "Read",
    "Add",
    "Sub",
    "Mul",
    "Div",
    "Rem",
    "Neg",
    "Not",
    "AddAssign",
    "SubAssign",
    "MulAssign",
    "DivAssign",
    "RemAssign",
    "BitAnd",
    "BitOr",
    "BitXor",
    "Shl",
    "Shr",
    "Sum",
    "Product",
    "Future",
    "Fn",
    "FnMut",
    "FnOnce",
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
/// Methods of standard traits: a crate trait method with one of these names may lose to the standard one.
const STD_TRAIT_METHODS: &[&str] = &[
    "add",
    "add_assign",
    "as_mut",
    "as_ref",
    "borrow",
    "borrow_mut",
    "clone",
    "clone_from",
    "cmp",
    "default",
    "deref",
    "deref_mut",
    "div",
    "div_assign",
    "drop",
    "eq",
    "extend",
    "fmt",
    "from",
    "from_iter",
    "from_str",
    "hash",
    "index",
    "index_mut",
    "into",
    "into_iter",
    "max",
    "min",
    "mul",
    "mul_assign",
    "ne",
    "neg",
    "next",
    "next_back",
    "not",
    "partial_cmp",
    "read",
    "rem",
    "shl",
    "shr",
    "sub",
    "sub_assign",
    "to_owned",
    "to_string",
    "try_from",
    "try_into",
    "write",
    "write_fmt",
    "write_str",
    "flush",
    "len",
    "size_hint",
    "bitand",
    "bitor",
    "bitxor",
    "lt",
    "le",
    "gt",
    "ge",
    "clamp",
    "call",
    "call_mut",
    "call_once",
    "poll",
];

/// Where a file sits in the module forest.
#[derive(Clone, Debug, Default)]
struct FileCtx {
    /// The crate root file, none for a file no crate reaches.
    root: Option<String>,
    /// A `mod` declaration on the way from the root is under a cfg condition provemap does not evaluate.
    cfg: bool,
    /// Whether the crate's edition is 2015; none when no `Cargo.toml` says which.
    edition_2015: Option<bool>,
}

struct R<'c> {
    conn: &'c Connection,
    files: RefCell<std::collections::HashMap<String, FileCtx>>,
    work: Cell<u32>,
    /// Use and glob symbols being followed: met again, they bind nothing (import cycles).
    active: RefCell<Vec<SymbolKey>>,
}

/// The most lookups one resolution may take (use chains, globs, aliases): beyond it the site is not proven.
const MAX_WORK: u32 = 4096;

pub(super) fn resolve(conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
    let (edge, r) = site
        .key
        .kind
        .split_once('.')
        .unwrap_or((&site.key.kind, role::VALUE));
    let kind = EdgeKind::parse(edge).unwrap_or(EdgeKind::References);
    let q = Qual::decode(site.qualifier.as_deref());
    let rs = R {
        conn,
        files: RefCell::default(),
        work: Cell::new(0),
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
    // a lookup cut short by the work bound may have skipped a rival (an impl whose self type it could not resolve)
    if edge.status == Status::Resolved && rs.work.get() > MAX_WORK {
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
        self.work.get() > MAX_WORK
    }

    /// Follows a use or glob symbol's path, unless that symbol is already being followed.
    fn follow(&self, s: &Sym, from: &Module, ns: Ns) -> store::Result<Option<Res>> {
        if self.active.borrow().contains(&s.key) {
            return Ok(None);
        }
        let segs = split(s.signature.as_deref().unwrap_or(""));
        // `use a::b::{self}`, `extern crate x` and `use ::x` bind a module or crate: the type namespace only
        let type_only =
            segs.last().is_some_and(|l| l == "self") || (segs.len() == 2 && segs[0].is_empty());
        if type_only && matches!(ns, Ns::Value | Ns::Macro) {
            return Ok(None);
        }
        self.active.borrow_mut().push(s.key.clone());
        let r = self.use_path(from, &segs, ns, &Qual::default());
        self.active.borrow_mut().pop();
        r.map(Some)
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
                Def::Module(m) => self.module_key(m)?,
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
                    res.doubt.unwrap_or(Reason::NoSuchTarget)
                }),
                ..base
            },
            1 if !external && !unknown && res.doubt.is_none() && !cfg => Edge {
                status: Status::Resolved,
                targets: keys,
                ..base
            },
            1..=10 => Edge {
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
                "SELECT 1 FROM symbols WHERE path = ?1 AND kind = 'mod' AND qualified_name = ?2 AND signature IS NULL",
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
            "SELECT 1 FROM symbols WHERE path = ?1 AND kind = 'crate'",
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
            "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind = 'mod' AND signature IS NOT NULL"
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
        let mut ctx = FileCtx::default();
        let mut f = file.to_string();
        for _ in 0..64 {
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
                        "SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'workspace'"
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
        match self.file_ctx(&from.file)?.edition_2015 {
            Some(true) => self.path(&root, segs, ns, q),
            Some(false) => self.path(from, segs, ns, q),
            None => Ok(agree(
                self.path(from, segs, ns, q)?,
                self.path(&root, segs, ns, q)?,
            )),
        }
    }

    fn is_within(&self, m: &Module, ancestor: &Module) -> store::Result<bool> {
        let mut cur = Some(m.clone());
        for _ in 0..64 {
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
                "SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'mod' AND qualified_name = ?2 AND signature IS NULL"
            );
            let found = self.syms(&sql, [&m.file, &qualified(&m.file, &m.chain)])?;
            return Ok(found.into_iter().next());
        }
        if self.is_root(&m.file)? {
            let sql = format!("SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'crate'");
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
            let sql = format!("SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'package'");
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
            "SELECT 1 FROM symbols WHERE path = ?1 AND kind = 'dependency' AND name = ?2",
            [pkg.path(), name],
        )?;
        Ok(dep.then_some(Def::External))
    }

    // ---- name lookup

    fn children(&self, m: &Module, name: &str) -> store::Result<Vec<Sym>> {
        let mut chain = m.chain.clone();
        chain.push(name.to_string());
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE path = ?1 AND qualified_name = ?2 AND kind IN {ITEM_KINDS}"
        );
        self.syms(&sql, [&m.file, &qualified(&m.file, &chain)])
    }

    fn has_item_macros(&self, m: &Module) -> store::Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT qualified_name FROM symbols WHERE path = ?1 AND kind = 'macro_items'",
        )?;
        let names: Vec<String> = stmt
            .query_map([&m.file], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut chain = m.chain.clone();
        chain.push(String::new());
        let at = qualified(&m.file, &chain);
        Ok(names.iter().any(|n| {
            n.strip_prefix(at.as_str())
                .is_some_and(|rest| !rest.contains("::"))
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
            // pub(crate), pub(in path): the same crate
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
            "SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'use_glob' AND qualified_name = ?2"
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
        if self.has_item_macros(m)? {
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
                Def::Sym(e) if e.kind() == kind::ENUM => res.add(self.variant(&e, name)?),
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
        let sql =
            format!("SELECT {COLS} FROM symbols WHERE name = ?1 AND path = ?2 AND name_start = ?3");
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

    fn variant(&self, e: &Sym, name: &str) -> store::Result<Res> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'variant' AND qualified_name = ?2"
        );
        let q = format!("{}::{name}", e.key.qualified_name);
        Ok(Res {
            defs: self
                .syms(&sql, [e.path(), &q])?
                .into_iter()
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
                let v = self.variant(t, name)?;
                if !v.defs.is_empty() {
                    return Ok(v);
                }
                self.impl_items(t, name, ns, false, from)
            }
            kind::STRUCT | kind::UNION => self.impl_items(t, name, ns, false, from),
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
            let tr = self.path(&self.module_of(g)?, &split(b), Ns::Type, &Qual::default())?;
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
            "SELECT {COLS} FROM symbols WHERE name = ?1 AND path = ?2 AND parent_kind = 'trait' AND parent_qualified_name = ?3 AND parent_ordinal = ?4"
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

    /// Impls in the graph whose self type resolves to `t`, with their trait when they have one.
    fn impls_of(&self, t: &Sym) -> store::Result<Vec<(Sym, Option<Res>)>> {
        let sql = format!("SELECT {COLS} FROM symbols WHERE name = ?1 AND kind = 'impl'");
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
            let m = self.module_of(&i)?;
            let self_ty = self.path(&m, &split(&ty), Ns::Type, &Qual::default())?;
            if self_ty.defs != [Def::Sym(t.clone())] {
                continue;
            }
            let tr = match tr {
                Some(p) => Some(self.path(&m, &split(&p), Ns::Type, &Qual::default())?),
                None => None,
            };
            out.push((i, tr));
        }
        Ok(out)
    }

    /// Associated items named `name` of a type: inherent ones the site can see first, then those of its trait impls and
    /// the traits' provided items. A trait item is not a proof when a standard trait, an external trait the type
    /// implements or a blanket impl may have a method of that name. For a method call, an inherent method is not a
    /// proof when a trait method of the name takes `self` another way (rustc's probe tries the receiver by value, then
    /// by reference, then by mutable reference, inherent before trait at each step).
    fn impl_items(
        &self,
        t: &Sym,
        name: &str,
        ns: Ns,
        method: bool,
        from: &Module,
    ) -> store::Result<Res> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE name = ?1 AND path = ?2 AND parent_kind = 'impl' AND parent_qualified_name = ?3 AND parent_ordinal = ?4"
        );
        let keep = |s: &Sym| {
            (ns_ok(s, ns) || (ns == Ns::Type && s.kind() == kind::TYPE))
                && (!method || s.has_self_param())
        };
        let (mut inherent, mut traits) = (Res::default(), Res::default());
        let mut foreign = false;
        let mut unseen = false;
        for (i, tr) in self.impls_of(t)? {
            unseen |= self.exists(
                "SELECT 1 FROM symbols WHERE kind = 'macro_items' AND path = ?1 AND parent_kind = 'impl' AND parent_qualified_name = ?2 AND parent_ordinal = ?3",
                rusqlite::params![i.path(), i.key.qualified_name, i.key.ordinal],
            )?;
            if let Some(tr) = &tr
                && tr.defs.iter().any(|d| !matches!(d, Def::Sym(_)))
            {
                let last = i.signature.as_deref().and_then(|s| s.split(" for ").next());
                let last = last.and_then(|p| p.rsplit("::").next()).unwrap_or("");
                foreign |= !STD_TRAITS.contains(&last);
            }
            let items: Vec<Sym> = self
                .syms(
                    &sql,
                    rusqlite::params![name, i.path(), i.key.qualified_name, i.key.ordinal],
                )?
                .into_iter()
                .filter(keep)
                .collect();
            match tr {
                None => inherent.add(Res {
                    defs: items.into_iter().map(Def::Sym).collect(),
                    doubt: None,
                }),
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
                                let provided = self.trait_items(&ts, name, ns)?;
                                traits.add(Res {
                                    defs: provided
                                        .defs
                                        .into_iter()
                                        .filter(|d| {
                                            !method
                                                || matches!(d, Def::Sym(s) if s.has_self_param())
                                        })
                                        .collect(),
                                    doubt: None,
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        // rustc's probe skips inherent items the site cannot see
        let mut seen = Res::default();
        for d in inherent.defs {
            if let Def::Sym(s) = &d
                && self.visible(s, &self.module_of(s)?, Some(from))?
            {
                seen.add(Res::of(d));
            }
        }
        if !seen.defs.is_empty() {
            if method && self.method_rivals(&seen, &traits, name, foreign)? {
                seen.add(traits);
                seen.doubt = Some(Reason::AmbiguousName);
            }
            // a macro in an impl may define a rival item
            if unseen {
                seen.doubt = seen.doubt.or(Some(Reason::MacroUnexpanded));
            }
            return Ok(seen);
        }
        if unseen {
            traits.doubt = Some(Reason::MacroUnexpanded);
        }
        if !traits.defs.is_empty()
            && (STD_TRAIT_METHODS.contains(&name) || foreign || self.blanket_item(name, None)?)
        {
            traits.doubt = Some(Reason::AmbiguousName);
        }
        Ok(traits)
    }

    /// Whether a trait method may win the probe over the inherent method(s) found: one taking `self` another way, in
    /// an impl of the type, a standard trait, an external trait the type implements, or a blanket impl.
    fn method_rivals(
        &self,
        inherent: &Res,
        traits: &Res,
        name: &str,
        foreign: bool,
    ) -> store::Result<bool> {
        let modes: BTreeSet<Option<&str>> = inherent
            .defs
            .iter()
            .map(|d| match d {
                Def::Sym(s) => s.self_mode(),
                _ => None,
            })
            .collect();
        let [Some(mode)] = modes.into_iter().collect::<Vec<_>>()[..] else {
            return Ok(true);
        };
        let other = |d: &Def| !matches!(d, Def::Sym(s) if s.self_mode() == Some(mode));
        Ok(foreign
            || traits.defs.iter().any(other)
            || (STD_TRAIT_METHODS.contains(&name) && std_mode(name) != Some(mode))
            || self.blanket_item(name, Some(mode))?)
    }

    /// Whether an impl for a generic or reference type (self type `_` or `&`) has or provides a method `name`
    /// (taking `self` other than `mode`, when given and the impl is for a bare type parameter).
    fn blanket_item(&self, name: &str, mode: Option<&str>) -> store::Result<bool> {
        let sql = format!(
            "SELECT {COLS} FROM symbols WHERE kind = 'impl' AND (signature LIKE '% for _' OR signature LIKE '% for &')"
        );
        let items = format!(
            "SELECT {COLS} FROM symbols WHERE name = ?1 AND path = ?2 AND kind = 'fn' AND parent_kind = 'impl' AND parent_qualified_name = ?3 AND parent_ordinal = ?4"
        );
        for i in self.syms(&sql, [])? {
            let sig = i.signature.clone().unwrap_or_default();
            let (tr, ty) = sig.rsplit_once(" for ").unwrap_or(("", ""));
            let mut found: Vec<Sym> = self.syms(
                &items,
                rusqlite::params![name, i.path(), i.key.qualified_name, i.key.ordinal],
            )?;
            for d in self
                .path(&self.module_of(&i)?, &split(tr), Ns::Type, &Qual::default())?
                .defs
            {
                if let Def::Sym(t) = d
                    && t.kind() == kind::TRAIT
                {
                    found.extend(
                        self.trait_items(&t, name, Ns::Value)?
                            .defs
                            .into_iter()
                            .filter_map(|d| match d {
                                Def::Sym(s) => Some(s),
                                _ => None,
                            }),
                    );
                }
            }
            let rival = |s: &Sym| {
                s.has_self_param() && (ty == "&" || mode.is_none() || s.self_mode() != mode)
            };
            if found.iter().any(rival) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether any trait, or any trait impl, of the graph has a method of this name.
    fn trait_method_named(&self, name: &str) -> store::Result<bool> {
        self.exists(
            "SELECT 1 FROM symbols s JOIN symbols p ON p.path = s.path AND p.kind = s.parent_kind
              AND p.qualified_name = s.parent_qualified_name AND p.ordinal = s.parent_ordinal
             WHERE s.name = ?1 AND s.kind = 'fn'
              AND (p.kind = 'trait' OR (p.kind = 'impl' AND p.signature LIKE '% for %'))",
            [name],
        )
    }

    fn macro_count(&self, name: &str) -> store::Result<u32> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT COUNT(*) FROM symbols WHERE name = ?1 AND kind = 'macro'")?;
        Ok(stmt.query_row([name], |r| r.get(0))?)
    }

    /// Whether one of these statement macros may expand to items: anything but a standard expression macro that no
    /// macro or use binding of the graph shadows.
    fn may_define_items(&self, macros: &[String]) -> store::Result<bool> {
        for m in macros {
            let shadowed = self.exists(
                "SELECT 1 FROM symbols WHERE name = ?1 AND kind IN ('macro', 'use', 'use_glob')",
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

    /// The type a receiver path and its field chain name, and whether a smart pointer was crossed on the way.
    fn receiver(&self, from: &Module, q: &Qual) -> store::Result<Option<(Res, bool)>> {
        let Some(recv) = &q.recv else { return Ok(None) };
        let (mut cur, mut pointer) = self.type_of(from, recv, q)?;
        for f in &q.via {
            let mut next = Res {
                defs: vec![],
                doubt: cur.doubt,
            };
            for d in &cur.defs {
                match d {
                    Def::Sym(s) => {
                        for fs in self.fields(s, f)?.defs {
                            match fs {
                                Def::Sym(field) => match &field.signature {
                                    Some(ty) => {
                                        // the field's type is written in the module of its struct
                                        let owner = self.module_of(&field)?;
                                        let (t, p) =
                                            self.type_of(&owner, &split(ty), &Qual::default())?;
                                        pointer |= p;
                                        next.add(t)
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
        Ok(Some((cur, pointer)))
    }

    fn fields(&self, t: &Sym, name: &str) -> store::Result<Res> {
        match t.kind() {
            kind::STRUCT | kind::UNION | kind::VARIANT => {
                let sql = format!(
                    "SELECT {COLS} FROM symbols WHERE path = ?1 AND kind = 'field' AND qualified_name = ?2"
                );
                let q = format!("{}::{name}", t.key.qualified_name);
                Ok(Res {
                    defs: self
                        .syms(&sql, [t.path(), &q])?
                        .into_iter()
                        .map(Def::Sym)
                        .collect(),
                    doubt: None,
                })
            }
            kind::TYPE => {
                let (target, _) = self.alias(t)?;
                let mut out = Res {
                    defs: vec![],
                    doubt: target.doubt,
                };
                for d in target.defs {
                    match d {
                        Def::Sym(s) => out.add(self.fields(&s, name)?),
                        other => out.add(Res::of(other)),
                    }
                }
                Ok(out)
            }
            _ => Ok(Res::of(Def::Unknown)),
        }
    }

    /// A field access or method call: from the receiver's type when the rules know it, else the members of that name.
    fn member(&self, from: &Module, name: &str, q: &Qual, method: bool) -> store::Result<Res> {
        if let Some((recv, behind)) = self.receiver(from, q)? {
            let mut out = Res {
                defs: vec![],
                doubt: recv.doubt,
            };
            // behind a smart pointer, trait methods of the pointer itself come first
            if method
                && behind
                && (STD_TRAIT_METHODS.contains(&name) || self.trait_method_named(name)?)
            {
                out.doubt = Some(Reason::AmbiguousName);
            }
            for d in &recv.defs {
                match d {
                    Def::Sym(s) if method && s.kind() == kind::TRAIT => {
                        out.add(self.trait_items(s, name, Ns::Value)?)
                    }
                    Def::Sym(s) if method => {
                        out.add(self.impl_items(s, name, Ns::Value, true, from)?)
                    }
                    Def::Sym(s) => out.add(self.fields(s, name)?),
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
                "SELECT {COLS} FROM symbols WHERE name = ?1 AND kind = 'fn' AND parent_kind IN ('impl', 'trait')"
            )
        } else {
            format!("SELECT {COLS} FROM symbols WHERE name = ?1 AND kind = 'field'")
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
        let sql = format!("SELECT {COLS} FROM symbols WHERE name = ?1 AND kind = 'macro'");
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
        for _ in 0..64 {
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
