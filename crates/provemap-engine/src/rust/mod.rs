//! The Rust extractor and binder (docs/architecture.md §7).
//!
//! Extraction ([extract]) turns one file into symbols and reference sites; everything resolution needs from the
//! file's lexical context travels in the site's qualifier ([Qual]). Resolution ([resolve]) answers one site from the
//! stored facts only: module trees come from `mod` declarations and paths in the `files` table, use bindings are
//! symbols, and the crate name comes from the indexed `Cargo.toml`.

mod cargo;
mod extract;
mod resolve;

use crate::index::{Extractor, SiteRow, SymbolChange};
use crate::model::{Edge, Site, Symbol};
use crate::store;
use rusqlite::Connection;

pub struct Rust;

impl Extractor for Rust {
    fn language(&self, path: &str) -> Option<&'static str> {
        if path.ends_with(".rs") {
            Some("rust")
        } else if path == "Cargo.toml" || path.ends_with("/Cargo.toml") {
            Some("cargo")
        } else {
            None
        }
    }

    fn extract(&self, language: &str, path: &str, text: &str) -> (Vec<Symbol>, Vec<Site>) {
        match language {
            "rust" => extract::extract(path, text),
            "cargo" => (cargo::extract(text), vec![]),
            _ => (vec![], vec![]),
        }
    }

    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        resolve::resolve(conn, site)
    }

    /// Changes that reach sites by no name the sites write. shortcut: these re-resolve every site; tracking export
    /// bindings and module files (rules 3–5) would narrow them.
    /// - A Rust or Cargo file added or removed: module files and crate roots (rule 5).
    /// - A glob import, `mod` declaration, crate root, package, workspace or dependency: what a module sees, its
    ///   cfg and file, the edition and extern crates.
    /// - An item-level macro or proc-macro attribute (`macro_items` other than `deep`): any name of its module.
    /// - A struct, enum or union whose form or parameters changed: which impls cover it, whether it is a value.
    /// - A name that a use, type alias, generic bound, impl or field type writes, under another name of its own: sites
    ///   may reach the changed symbol through that symbol, by a name rule 2 does not see.
    fn reaches_every_site(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<bool> {
        if files.iter().any(|f| self.language(f).is_some()) {
            return Ok(true);
        }
        let mut names = std::collections::BTreeSet::new();
        for c in changed {
            let k = c.key.kind.as_str();
            if matches!(
                k,
                kind::MOD | kind::CRATE | kind::PACKAGE | kind::WORKSPACE | kind::DEPENDENCY
            ) || (matches!(k, kind::STRUCT | kind::ENUM | kind::UNION)
                && c.before.is_some()
                && c.after.is_some())
            {
                return Ok(true);
            }
            // the row before and the row after: either may be the one that reaches every site
            for row in c.before.into_iter().chain(c.after) {
                if row.0 == "*"
                    || (k == kind::MACRO_ITEMS && row.3.as_deref() != Some(extract::DEEP_SIG))
                {
                    return Ok(true);
                }
                names.insert(row.0.as_str());
            }
        }
        let mut stmt = conn.prepare_cached(
            "SELECT name, signature FROM symbols WHERE kind IN ('use', 'type', 'generic', 'impl', 'field') AND signature IS NOT NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (own, sig): (String, String) = (r.get(0)?, r.get(1)?);
            if sig
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w != own && names.contains(w))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Symbol kinds.
pub(crate) mod kind {
    pub const CRATE: &str = "crate";
    pub const MOD: &str = "mod";
    pub const FN: &str = "fn";
    pub const STRUCT: &str = "struct";
    pub const ENUM: &str = "enum";
    pub const UNION: &str = "union";
    pub const TRAIT: &str = "trait";
    pub const TYPE: &str = "type";
    pub const CONST: &str = "const";
    pub const STATIC: &str = "static";
    pub const MACRO: &str = "macro";
    pub const VARIANT: &str = "variant";
    pub const FIELD: &str = "field";
    pub const IMPL: &str = "impl";
    pub const GENERIC: &str = "generic";
    pub const LOCAL: &str = "local";
    /// A use binding (`use a::b as c;`, `extern crate`): the bound name, the path in the signature.
    pub const USE: &str = "use";
    /// A glob import: the source path in the signature.
    pub const USE_GLOB: &str = "use_glob";
    /// An item-level macro invocation, which may define items no rule can see.
    pub const MACRO_ITEMS: &str = "macro_items";
    /// From `Cargo.toml`: the library crate name, and each dependency name.
    pub const PACKAGE: &str = "package";
    pub const DEPENDENCY: &str = "dependency";
    /// From `Cargo.toml`: a workspace root, with the edition members inherit in the signature.
    pub const WORKSPACE: &str = "workspace";
}

/// What a site's qualifier carries: the path segments before the name (joined by `::`), then tags `.key:value`
/// whose values join segments by `::` too, so splitting on `:` and `.` yields names only (invalidation rule 2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Qual {
    /// Segments before the looked-up name (`crate`, `self`, `super`, `Self` and `""` for a leading `::` included).
    pub path: Vec<String>,
    /// The inline module chain of the site inside its file (tag `s`).
    pub scope: Vec<String>,
    /// The name start of the same-file symbol the first segment binds to: a local, a generic parameter, or an item or
    /// use binding of an enclosing block (tag `at`).
    pub at: Option<u32>,
    /// Name starts of block-level glob imports searched before `at` and the module (tag `g`).
    pub globs: Vec<u32>,
    /// The receiver's (or struct literal's) type path for fields and methods (tag `r`), and the fields followed from it
    /// (tag `via`).
    pub recv: Option<Vec<String>>,
    pub via: Vec<String>,
    /// The self type path of the enclosing impl (tag `self`), or the enclosing trait (tag `trait`).
    pub self_ty: Option<Vec<String>>,
    pub trait_: Option<Vec<String>>,
    /// Statement macros of the blocks between the site and the binding its first segment finds (tag `bm`): each may
    /// expand to an item that shadows it.
    pub block_macros: Vec<String>,
    /// Inside a macro invocation or under a proc-macro attribute (tag `mac`).
    pub mac: bool,
    /// Under a cfg condition provemap cannot evaluate (tag `cfg`).
    pub cfg: bool,
    /// The name is a single-identifier pattern, or bound by one, that is a path when a constant, static, unit struct
    /// or unit variant of that name is in scope there: `true` when the module's lookup decides (tag `pat`), `false`
    /// when a block binding or glob of unknown kind leaves it open (tag `patx`).
    pub pat: Option<bool>,
}

impl Qual {
    pub fn encode(&self) -> Option<String> {
        // a leading `::` is an empty first segment: written as `::` so that `[""]` is not the empty path
        let mut s = match self.path.split_first() {
            Some((first, rest)) if first.is_empty() => format!("::{}", rest.join("::")),
            _ => self.path.join("::"),
        };
        let mut tag = |k: &str, v: &str| {
            s.push('.');
            s.push_str(k);
            if !v.is_empty() {
                s.push(':');
                s.push_str(v);
            }
        };
        if !self.scope.is_empty() {
            tag("s", &self.scope.join("::"));
        }
        if let Some(a) = self.at {
            tag("at", &a.to_string());
        }
        if !self.globs.is_empty() {
            let g: Vec<String> = self.globs.iter().map(u32::to_string).collect();
            tag("g", &g.join("::"));
        }
        if let Some(r) = &self.recv {
            tag("r", &r.join("::"));
        }
        if !self.via.is_empty() {
            tag("via", &self.via.join("::"));
        }
        if let Some(t) = &self.self_ty {
            tag("self", &t.join("::"));
        }
        if let Some(t) = &self.trait_ {
            tag("trait", &t.join("::"));
        }
        if !self.block_macros.is_empty() {
            tag("bm", &self.block_macros.join("::"));
        }
        if self.mac {
            tag("mac", "");
        }
        if self.cfg {
            tag("cfg", "");
        }
        match self.pat {
            Some(true) => tag("pat", ""),
            Some(false) => tag("patx", ""),
            None => {}
        }
        (!s.is_empty()).then_some(s)
    }

    pub fn decode(text: Option<&str>) -> Qual {
        let mut q = Qual::default();
        let Some(text) = text else { return q };
        let mut parts = text.split('.');
        let segs = |v: &str| -> Vec<String> { v.split("::").map(str::to_string).collect() };
        match parts.next() {
            Some("::") => q.path = vec![String::new()],
            Some(p) if !p.is_empty() => q.path = segs(p),
            _ => {}
        }
        for part in parts {
            let (k, v) = part.split_once(':').unwrap_or((part, ""));
            let nums = || {
                v.split("::")
                    .filter_map(|n| n.parse().ok())
                    .collect::<Vec<u32>>()
            };
            match k {
                "s" => q.scope = segs(v),
                "at" => q.at = v.parse().ok(),
                "g" => q.globs = nums(),
                "r" => q.recv = Some(segs(v)),
                "via" => q.via = segs(v),
                "self" => q.self_ty = Some(segs(v)),
                "trait" => q.trait_ = Some(segs(v)),
                "bm" => q.block_macros = segs(v),
                "mac" => q.mac = true,
                "cfg" => q.cfg = true,
                "pat" => q.pat = Some(true),
                "patx" => q.pat = Some(false),
                _ => {}
            }
        }
        q
    }
}

/// Whether a root-relative path is a crate root by Cargo's layout conventions: `src/lib.rs`, `src/main.rs`, `src/bin/*.rs`,
/// `src/bin/*/main.rs`, and `*.rs` or `*/main.rs` directly under `tests`, `examples` or `benches` outside a `src` tree.
// shortcut: [lib]/[[bin]] path overrides in Cargo.toml and build scripts are not crate roots; add them when a corpus
// needs them.
pub(crate) fn is_crate_root(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    let n = segs.len();
    let at = |i: usize| -> &str { if i < n { segs[i] } else { "" } };
    let Some(src) = segs.iter().rposition(|s| *s == "src") else {
        // tests/x.rs or tests/x/main.rs below the package directory
        return (n >= 2 && is_target_dir(at(n - 2)) && segs[n - 1].ends_with(".rs"))
            || (n >= 3 && is_target_dir(at(n - 3)) && segs[n - 1] == "main.rs");
    };
    let rest = &segs[src + 1..];
    match rest {
        ["lib.rs"] | ["main.rs"] => true,
        ["bin", f] => f.ends_with(".rs"),
        ["bin", _, "main.rs"] => true,
        _ => false,
    }
}

fn is_target_dir(s: &str) -> bool {
    matches!(s, "tests" | "examples" | "benches")
}

/// The module path of a file by layout convention (empty for a crate root), used as the prefix of its symbols'
/// qualified names. It names symbols only; resolution follows `mod` declarations.
pub(crate) fn module_prefix(path: &str) -> Vec<String> {
    if is_crate_root(path) {
        return vec![];
    }
    let segs: Vec<&str> = path.split('/').collect();
    let start = segs.iter().rposition(|s| *s == "src").map_or(1, |i| i + 1);
    let mut out: Vec<String> = segs[start.min(segs.len())..]
        .iter()
        .map(|s| s.strip_suffix(".rs").unwrap_or(s).to_string())
        .collect();
    if out.last().is_some_and(|s| s == "mod") {
        out.pop();
    }
    out
}

/// A qualified name: the file's module prefix, then the given chain.
pub(crate) fn qualified(path: &str, chain: &[String]) -> String {
    let mut all = module_prefix(path);
    all.extend(chain.iter().cloned());
    all.join("::")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualifiers_round_trip_and_split_into_names() {
        let q = Qual {
            path: vec!["crate".into(), "a".into()],
            scope: vec!["tests".into()],
            at: Some(12),
            globs: vec![3, 4],
            recv: Some(vec!["Foo".into()]),
            via: vec!["x".into()],
            self_ty: Some(vec!["m".into(), "Bar".into()]),
            trait_: None,
            block_macros: vec!["make".into()],
            mac: true,
            cfg: false,
            pat: Some(false),
        };
        let text = q.encode().unwrap();
        assert_eq!(Qual::decode(Some(&text)), q);
        let p = Qual {
            pat: Some(true),
            ..Qual::default()
        };
        assert_eq!(Qual::decode(p.encode().as_deref()), p);
        let names: Vec<&str> = text.split([':', '.']).filter(|s| !s.is_empty()).collect();
        for n in ["crate", "a", "tests", "Foo", "x", "m", "Bar", "make"] {
            assert!(names.contains(&n), "{n} in {text}");
        }
        assert_eq!(Qual::default().encode(), None);
    }

    /// PR #10 review 1, finding 8: a leading `::` (the empty first segment) survives the round trip.
    #[test]
    fn a_leading_path_separator_round_trips() {
        for path in [vec![""], vec!["", "core"], vec!["", "core", "mem"]] {
            let q = Qual {
                path: path.iter().map(|s| s.to_string()).collect(),
                mac: true,
                ..Qual::default()
            };
            assert_eq!(Qual::decode(q.encode().as_deref()), q, "{path:?}");
        }
    }

    #[test]
    fn crate_roots_and_module_prefixes_follow_cargo_layout() {
        for root in [
            "src/lib.rs",
            "src/main.rs",
            "src/bin/x.rs",
            "src/bin/x/main.rs",
            "tests/t.rs",
            "examples/e/main.rs",
            "sub/benches/b.rs",
            "sub/src/lib.rs",
        ] {
            assert!(is_crate_root(root), "{root}");
            assert!(module_prefix(root).is_empty());
        }
        for m in [
            "src/a.rs",
            "src/tests/t.rs",
            "tests/common/mod.rs",
            "src/bin/x/y.rs",
        ] {
            assert!(!is_crate_root(m), "{m}");
        }
        assert_eq!(module_prefix("src/a/b.rs"), ["a", "b"]);
        assert_eq!(module_prefix("src/a/mod.rs"), ["a"]);
        assert_eq!(module_prefix("tests/common/mod.rs"), ["common"]);
        assert_eq!(qualified("src/a.rs", &["F".into()]), "a::F");
    }
}
