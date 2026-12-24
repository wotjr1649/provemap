//! The TypeScript/TSX extractor and binder (docs/architecture.md §7).
//!
//! Extraction ([extract]) turns one file into symbols and reference sites with one tree-sitter parse: lexical scopes,
//! hoisting and the value and type namespaces are decided there, and a site's qualifier carries the name start of the
//! declaration its first name binds. Resolution ([resolve]) answers one site from the stored facts: import and export
//! bindings are symbols, and module specifiers are resolved by `oxc_resolver` over a file system backed by the index
//! ([modules]), never the disk. `.json` files are indexed as modules; `package.json`, `tsconfig*.json`,
//! `jsconfig*.json` and any other that is a JSON object of at most 64 KiB (which a `tsconfig` may extend) also keep
//! their text in a `config` symbol, which that file system serves.

pub(crate) mod extract;
pub(crate) mod modules;
pub(crate) mod packages;
mod reach;
pub(crate) mod resolve;

use crate::confine::Root;
use crate::discover::Hidden;
use crate::index::{
    Extraction, Extractor, Foreign, Reach, SiteRow, SymbolChange, SymbolRow, SymbolRows,
};
use crate::model::{Edge, Span, Symbol, SymbolKey};
use crate::store;
use rusqlite::Connection;
use std::collections::BTreeSet;
use std::sync::Mutex;

pub use modules::{IndexFs, outside_root_specifier};

/// Bump whenever the facts the TypeScript extractor stores for the same bytes change (architecture §2, engine identity).
pub const EXTRACTOR_VERSION: u32 = 4;
/// Bump whenever the edge the TypeScript binder gives the same graph changes.
pub const RESOLVER_VERSION: u32 = 4;

/// The TypeScript extractor. It keeps the module resolver and the symbol tables it has loaded for the graph state of
/// the write transaction being resolved, and drops them when that state changes ([resolve::World]).
#[derive(Default)]
pub struct TypeScript {
    world: Mutex<Option<resolve::World>>,
}

impl Extractor for TypeScript {
    fn name(&self) -> &'static str {
        "typescript"
    }

    fn language(&self, path: &str) -> Option<&'static str> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.ends_with(".tsx") {
            Some("tsx")
        } else if name.ends_with(".ts") || name.ends_with(".mts") || name.ends_with(".cts") {
            Some("typescript")
        } else if name.ends_with(".json") {
            Some("json")
        } else if name == ".gitignore" {
            Some("gitignore")
        } else {
            None
        }
    }

    /// The JavaScript files the `javascript` partition owns are ordinary files to this resolver, and their changes reach it (tier-1
    /// adapter contract §3, JavaScript ownership transition, step 3). That is every path the detector gives JavaScript, not only the four
    /// extensions TypeScript used to claim: the `javascript` member owns them all, and a `./x.es6` import must stay as on the base, a file
    /// this resolver reads as an ordinary one.
    fn shares(&self, path: &str) -> bool {
        crate::detect::detect(path, "") == "javascript"
    }

    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        Ok(match language {
            "typescript" | "tsx" => {
                let (mut symbols, sites) = extract::extract(path, text, language == "tsx")?;
                symbols.extend(reference_symbols(path, text, false));
                (symbols, sites)
            }
            "json" => (json_symbols(path, text), vec![]),
            "gitignore" => {
                // past 64 KiB it keeps no text, so it may ignore anything
                let keep = text.len() <= crate::settings::get().graph.typescript.ignore_text_bytes;
                let rules = keep.then(|| text.to_string());
                (vec![config_symbol(path, text.len(), rules)], vec![])
            }
            _ => (vec![], vec![]),
        })
    }

    fn reset_resolution_cache(&self) {
        *self.world.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        let alone: Foreign = std::sync::Arc::new(|_: &str| false);
        self.resolve_in(conn, site, &alone)
    }

    fn resolve_in(
        &self,
        conn: &Connection,
        site: &SiteRow,
        foreign: &Foreign,
    ) -> store::Result<Edge> {
        let mut world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        resolve::resolve(&mut world, conn, site, foreign)
    }

    fn comparable(&self, symbols: &mut [(u32, SymbolKey, SymbolRow)]) {
        reach::comparable(symbols);
    }

    fn seen<'a>(
        &self,
        changed: Vec<SymbolChange<'a>>,
        before: &SymbolRows,
        after: &SymbolRows,
    ) -> (Vec<SymbolChange<'a>>, Vec<SymbolChange<'a>>) {
        reach::seen(&|p| self.language(p).is_some(), changed, before, after)
    }

    fn importers(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<Reach> {
        let alone: Foreign = std::sync::Arc::new(|_: &str| false);
        self.importers_in(conn, changed, files, &alone)
    }

    fn importers_in(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
        foreign: &Foreign,
    ) -> store::Result<Reach> {
        let files: Vec<String> = files
            .iter()
            .filter(|f| self.language(f).is_some() || self.shares(f))
            .cloned()
            .collect();
        let mut world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        reach::importers(conn, &mut world, foreign, changed, &files)
    }

    /// Rule 4: `.json` files hold `package.json`, `tsconfig*.json` and whatever a `tsconfig` extends; a
    /// `.gitignore` decides whether a config the index lacks may exist.
    fn resolution_input(&self, path: &str) -> bool {
        matches!(self.language(path), Some("json" | "gitignore"))
    }

    /// Resolution inputs and every file a module specifier may name (a skipped one may still be tsc's answer).
    fn walk_input(&self, path: &str) -> bool {
        self.resolution_input(path)
            || [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]
                .iter()
                .any(|e| path.ends_with(e))
    }

    /// The names of the ambient modules declared under an entry the walk did not read ([packages::scan]); `null` when
    /// they are unknown (a link or placeholder [packages::linked] does not clear, an unreadable file, a bound passed).
    /// A `node_modules` is always recorded; another entry only when it declares a name or is unknown.
    fn packages(
        &self,
        root: &Root,
        rel: &str,
        hidden: Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        use packages::ScanError;
        let linked = |dir| {
            packages::linked(root, rel, false, dir)
                .then(BTreeSet::new)
                .ok_or(ScanError::Unknown)
        };
        let names = match hidden {
            Hidden::Packages(true) => packages::scan(root, rel, rel.is_empty()),
            Hidden::Packages(false) => linked(true),
            Hidden::Repository | Hidden::Ignored(_) => packages::scan(root, rel, false),
            Hidden::Link(dir) => linked(dir),
        };
        Ok(match names {
            Err(ScanError::Io(error)) => return Err(error),
            Err(ScanError::Unknown) => Some(serde_json::Value::Null),
            Ok(n) if n.is_empty() && !matches!(hidden, Hidden::Packages(_)) => None,
            Ok(n) => Some(serde_json::json!(n)),
        })
    }

    fn ancestor_packages(&self) -> bool {
        true
    }

    fn path_dependents(
        &self,
        _conn: &Connection,
        _changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<Reach> {
        // a file added or removed may be what a relative specifier names, whatever its extension
        Ok(Reach {
            every: !files.is_empty(),
            ..Reach::default()
        })
    }
}

/// Symbol kinds.
pub(crate) mod kind {
    /// A file as a module: the target of a namespace import, `import x = require(…)`, `export * as ns` and a JSON
    /// import; its name span is the empty span at the start of the file.
    pub const MODULE: &str = "module";
    /// What module resolution reads of an input, in the signature: the store's own data, never answered.
    pub const CONFIG: &str = "config";
    pub const FUNCTION: &str = "function";
    pub const CLASS: &str = "class";
    pub const INTERFACE: &str = "interface";
    pub const TYPE: &str = "type";
    pub const ENUM: &str = "enum";
    pub const ENUM_MEMBER: &str = "enum_member";
    pub const NAMESPACE: &str = "namespace";
    /// `declare module "name" { … }`.
    pub const AMBIENT_MODULE: &str = "ambient_module";
    /// A `/// <reference path|types="…">` directive: its value (signature: `path` or `types`).
    pub const REFERENCE: &str = "reference";
    pub const VARIABLE: &str = "variable";
    pub const PARAMETER: &str = "parameter";
    pub const TYPE_PARAMETER: &str = "type_parameter";
    /// Class and interface members, and object literal properties and methods.
    pub const METHOD: &str = "method";
    pub const PROPERTY: &str = "property";
    /// An import binding; signature `<imported name>\t<specifier>`, the imported name `default`, `*` (namespace) or
    /// `=` (`import x = require(…)`).
    pub const IMPORT: &str = "import";
    /// `import X = A.B`; signature `<name start of A's binding, or nothing>\t<A.B>`.
    pub const IMPORT_ALIAS: &str = "import_alias";
    /// An export binding; signature `local\t<name start of the local binding, or nothing>`, `from\t<name or *>\t<specifier>`,
    /// or `none` (an expression without a name).
    pub const EXPORT: &str = "export";
    /// `export * from "…"`; signature the specifier.
    pub const EXPORT_STAR: &str = "export_star";
}

/// Visibilities.
pub(crate) mod vis {
    /// Exported from its module (top level, no parent) or from its namespace (parent: the namespace).
    pub const EXPORT: &str = "export";
    /// Declared in the global scope: the top level of a script file, or `declare global`.
    pub const GLOBAL: &str = "global";
}

/// The second half of a site kind (`<edge kind>.<role>`): how resolution looks the name up.
pub(crate) mod role {
    /// The value namespace (with namespaces, for the first name of a qualified value).
    pub const VALUE: &str = "value";
    pub const TYPE: &str = "type";
    /// A member of a receiver (`a.b`, `this.b`, `A.B` in a type).
    pub const MEMBER: &str = "member";
    /// A name in an import clause or `import X = …`: the import binding at `at` is followed.
    pub const IMPORT: &str = "import";
    /// A name in an export clause: the export binding at `at` is followed.
    pub const EXPORT: &str = "export";
    /// A property name whose object type is unknown (JSX attributes, destructuring keys).
    pub const PROPERTY: &str = "property";
    /// `{ x }`: the value x, and a property declaration whose definition tsc may report instead.
    pub const SHORTHAND: &str = "shorthand";
}

/// What a site's qualifier carries: the member path before the name (joined by `.`), then tags `.key:value` whose
/// values join numbers by `::`, so splitting on `:` and `.` yields names and numbers only (invalidation rule 2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Qual {
    /// Names before the looked-up name (`this` first for a member of `this`).
    pub path: Vec<String>,
    /// Name starts of the same-file declarations the first name binds, in source order (tag `at`).
    pub at: Vec<u32>,
    /// The first name is bound nowhere in the file: a global (tag `g`).
    pub global: bool,
    /// The receiver is an expression no rule follows (tag `x`).
    pub unknown: bool,
    /// The name start of the class `this` refers to (tag `cls`), and whether in a static context (tag `st`).
    pub class: Option<u32>,
    pub stat: bool,
    /// A lookup passed a scope with code past the depth bound, which may declare the name (tag `deep`).
    pub deep: bool,
    /// Not a name provemap looks up: a lower-case JSX tag (tag `ext`).
    pub ext: bool,
    /// The argument count of the call this name is the callee of (tag `n`), which chooses among overloads.
    pub args: Option<u32>,
    /// The last name of a qualified type name (`a.B` in `x: a.B`), which names a type (tag `t`).
    pub ty: bool,
    /// A name tsc calls without a call expression, choosing among overloads as for a call: a decorator (`@d`,
    /// `@ns.d`) or a JSX tag name (tag `cl`).
    pub call_like: bool,
}

impl Qual {
    pub fn encode(&self) -> Option<String> {
        let mut tags: Vec<String> = vec![];
        if !self.at.is_empty() {
            let a: Vec<String> = self.at.iter().map(u32::to_string).collect();
            tags.push(format!("at:{}", a.join("::")));
        }
        for (on, k) in [
            (self.global, "g"),
            (self.unknown, "x"),
            (self.stat, "st"),
            (self.deep, "deep"),
            (self.ext, "ext"),
            (self.ty, "t"),
            (self.call_like, "cl"),
        ] {
            if on {
                tags.push(k.into());
            }
        }
        if let Some(c) = self.class {
            tags.push(format!("cls:{c}"));
        }
        if let Some(n) = self.args {
            tags.push(format!("n:{n}"));
        }
        let mut s = self.path.join(".");
        if !tags.is_empty() {
            // `~` is never a name: it separates the path from the tags
            if !s.is_empty() {
                s.push('.');
            }
            s.push('~');
            for t in tags {
                s.push('.');
                s.push_str(&t);
            }
        }
        (!s.is_empty()).then_some(s)
    }

    pub fn decode(text: Option<&str>) -> Qual {
        let mut q = Qual::default();
        let Some(text) = text else { return q };
        let mut in_tags = false;
        for part in text.split('.') {
            if in_tags {
                let (k, v) = part.split_once(':').unwrap_or((part, ""));
                match k {
                    "at" => q.at = v.split("::").filter_map(|n| n.parse().ok()).collect(),
                    "g" => q.global = true,
                    "x" => q.unknown = true,
                    "st" => q.stat = true,
                    "deep" => q.deep = true,
                    "ext" => q.ext = true,
                    "t" => q.ty = true,
                    "cl" => q.call_like = true,
                    "cls" => q.class = v.parse().ok(),
                    "n" => q.args = v.parse().ok(),
                    _ => {}
                }
            } else if part == "~" {
                in_tags = true;
            } else {
                q.path.push(part.to_string());
            }
        }
        q
    }
}

/// The symbols of a `.json` file: its module, and for a resolution input its text.
fn json_symbols(path: &str, text: &str) -> Vec<Symbol> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut out = vec![Symbol {
        kind: kind::MODULE.into(),
        name: name.into(),
        qualified_name: name.into(),
        name_span: Span { start: 0, end: 0 },
        item_span: Span {
            start: 0,
            end: text.len() as u32,
        },
        signature: None,
        visibility: None,
        attributes: vec![],
        parent: None,
    }];
    if is_config(name) || extendable(text) {
        out.push(config_symbol(
            path,
            text.len(),
            Some(resolution_fields(text)),
        ));
    }
    out
}

/// What a file loads that resolution may not see, as `reference` symbols (signature: the kind): its
/// `/// <reference path|types>` directives (`path`, `types`), and its module specifiers that leave the root
/// (`spec`; `jsspec` in a JavaScript file, which counts only under `allowJs`), `/` standing for any when one cannot
/// be read (architecture §7).
pub(crate) fn reference_symbols(path: &str, text: &str, js: bool) -> Vec<Symbol> {
    // a JavaScript file's count only under `allowJs`
    let mut found: Vec<(&str, String)> = packages::references(text)
        .into_iter()
        .map(|(attr, v)| {
            (
                if !js {
                    attr
                } else if attr == "path" {
                    "jspath"
                } else {
                    "jstypes"
                },
                v,
            )
        })
        .collect();
    let spec = if js { "jsspec" } else { "spec" };
    match packages::specifiers(text) {
        Some(specs) => found.extend(
            specs
                .into_iter()
                .filter(|s| packages::leaves(path, s, false))
                .map(|s| (spec, s)),
        ),
        None => found.push((spec, "/".into())),
    }
    found
        .into_iter()
        .map(|(attr, value)| Symbol {
            kind: kind::REFERENCE.into(),
            name: value.clone(),
            qualified_name: value,
            name_span: Span { start: 0, end: 0 },
            item_span: Span { start: 0, end: 0 },
            signature: Some(attr.into()),
            visibility: None,
            attributes: vec![],
            parent: None,
        })
        .collect()
}

/// The ambient modules a JavaScript file declares at its top level, which count only under `allowJs` (resolve.rs
/// `allow_js`): one global symbol per name, or one named `""` when the file cannot be lexed (architecture §7).
pub(crate) fn javascript_symbols(path: &str, text: &str) -> Vec<Symbol> {
    // a `\u` escape may spell either word in an identifier
    if !packages::may_declare(text) {
        return vec![];
    }
    let jsx = path.ends_with(".jsx");
    let source = if jsx {
        packages::Source::Jsx
    } else {
        packages::Source::Script
    };
    let names: BTreeSet<String> = packages::ambient_names(text, source)
        .map_or_else(|| [String::new()].into(), |n| n.into_iter().collect());
    names
        .into_iter()
        .map(|n| Symbol {
            kind: kind::AMBIENT_MODULE.into(),
            name: n.clone(),
            qualified_name: n,
            name_span: Span { start: 0, end: 0 },
            item_span: Span {
                start: 0,
                end: text.len() as u32,
            },
            signature: None,
            visibility: Some(vis::GLOBAL.into()),
            attributes: vec![],
            parent: None,
        })
        .collect()
}

/// The most decoded UTF-8 bytes of a `.gitignore` kept as a `config` symbol's text.
pub(crate) const IGNORE_TEXT_BYTES: usize = 64 << 10;
/// The most decoded UTF-8 bytes of a `.json` file a `tsconfig` may extend whatever its name.
pub(crate) const EXTENDABLE_JSON_BYTES: usize = 64 << 10;

/// What resolution reads of a JSON configuration file, as JSON. Its other fields (scripts, dependencies, server
/// definitions and the credentials in them) are never stored.
fn resolution_fields(text: &str) -> String {
    use serde_json::Value;
    const READ: [&str; 14] = [
        // tsconfig and jsconfig
        "extends",
        "files",
        "include",
        "exclude",
        "references",
        "compilerOptions",
        // package.json
        "name",
        "type",
        "types",
        "typings",
        "main",
        "exports",
        "imports",
        "typesVersions",
    ];
    let (mut kept, refused) = match modules::parse_jsonc(text) {
        Some(Value::Object(fields)) => (fields, false),
        // each reads as its text does: a value that is no config, an object `serde_json` alone refuses, or no JSON
        Some(_) => return "[]".into(),
        None => match fields_only(&modules::strip_jsonc(text), &READ) {
            Some(fields) => (fields, true),
            None => return "{".into(),
        },
    };
    kept.retain(|field, _| READ.contains(&field.as_str()));
    // `allow_js` counts a config that names the option anywhere, as in a script's `tsc --allowJs`
    let lower = text.to_ascii_lowercase();
    if lower.contains("allowjs") || lower.contains("checkjs") {
        kept.insert("allowJs".into(), true.into());
    }
    let mut json = Value::Object(kept).to_string();
    if refused {
        // nesting past its limit or a lone surrogate, which `oxc_resolver` reads: a lone surrogate keeps the other
        // readers refusing it
        let comma = if json == "{}" { "" } else { "," };
        json.replace_range(..1, &format!(r#"{{"":"\ud800"{comma}"#));
    }
    // `oxc_resolver` refuses comments and trailing commas in a `package.json`; a comment keeps such a file refused
    match serde_json::from_str::<serde::de::IgnoredAny>(text.trim_start_matches('\u{feff}')) {
        Ok(_) => json,
        Err(_) => format!("/**/{json}"),
    }
}

/// The fields in `read` of the object `json`, whatever its other fields hold: `serde_json` skips those without its
/// depth limit and without pairing their surrogates.
fn fields_only(json: &str, read: &[&str]) -> Option<serde_json::Map<String, serde_json::Value>> {
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    struct Fields<'a>(&'a [&'a str]);
    impl<'de> Visitor<'de> for Fields<'_> {
        type Value = serde_json::Map<String, serde_json::Value>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = serde_json::Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if self.0.contains(&key.as_str()) {
                    out.insert(key, map.next_value()?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(out)
        }
    }
    let mut d = serde_json::Deserializer::from_str(json);
    let fields = d.deserialize_map(Fields(read)).ok()?;
    d.end().ok()?;
    Some(fields)
}

/// A resolution input as a `config` symbol, holding what resolution reads of it.
fn config_symbol(path: &str, len: usize, read: Option<String>) -> Symbol {
    let name = path.rsplit('/').next().unwrap_or(path);
    Symbol {
        kind: kind::CONFIG.into(),
        name: name.into(),
        qualified_name: name.into(),
        name_span: Span { start: 0, end: 0 },
        item_span: Span {
            start: 0,
            end: len as u32,
        },
        signature: read,
        visibility: None,
        attributes: vec![],
        parent: None,
    }
}

/// A `.json` file a `tsconfig` may extend whatever its name: an object of at most 64 KiB (a larger one, never seen
/// extended, is not read, so a config extending it is not proven).
fn extendable(text: &str) -> bool {
    text.len()
        <= crate::settings::get()
            .graph
            .typescript
            .extendable_json_bytes
        && modules::parse_jsonc(text).is_some_and(|j| j.is_object())
}

/// `package.json`, `tsconfig*.json` and `jsconfig*.json`: the files module resolution reads.
pub(crate) fn is_config(name: &str) -> bool {
    name == "package.json"
        || (name.ends_with(".json")
            && (name.starts_with("tsconfig") || name.starts_with("jsconfig")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_keeps_only_what_resolution_reads_and_reads_as_its_text_does() {
        for (text, kept) in [
            (
                r##"{"scripts": {"a": "b"}, "type": "module", "exports": {"import": "./i", "default": "./d"}}"##,
                r##"{"type":"module","exports":{"import":"./i","default":"./d"}}"##,
            ),
            (r#"{"mcpServers": {"s": {"env": {"T": "x"}}}}"#, "{}"),
            // comments and trailing commas: read by tsc, refused by oxc_resolver in a package.json
            ("{\"main\": \"a\", // PLACEHOLDER\n}", r#"/**/{"main":"a"}"#),
            // a script may pass the option tsc would read from a config
            (
                r#"{"scripts": {"b": "tsc --allowJs"}}"#,
                r#"{"allowJs":true}"#,
            ),
            ("[\"PLACEHOLDER\"]", "[]"),
            ("{\"PLACEHOLDER\": ", "{"),
        ] {
            assert_eq!(resolution_fields(text), kept, "{text}");
        }
        assert!(modules::parse_jsonc("{").is_none());
    }

    #[test]
    fn qualifiers_round_trip_and_split_into_names() {
        let q = Qual {
            path: vec!["this".into(), "a".into()],
            at: vec![3, 40],
            global: false,
            unknown: false,
            class: Some(7),
            stat: true,
            deep: true,
            ext: false,
            args: Some(2),
            ty: true,
            call_like: true,
        };
        let text = q.encode().unwrap();
        assert_eq!(Qual::decode(Some(&text)), q);
        for q in [
            Qual {
                global: true,
                ..Qual::default()
            },
            Qual {
                path: vec!["x".into()],
                unknown: true,
                ext: true,
                ..Qual::default()
            },
            Qual {
                path: vec!["at".into(), "g".into(), "cls".into()],
                at: vec![1],
                ..Qual::default()
            },
        ] {
            assert_eq!(Qual::decode(q.encode().as_deref()), q, "{q:?}");
        }
        let names: Vec<&str> = text.split([':', '.']).filter(|s| !s.is_empty()).collect();
        assert!(names.contains(&"a") && names.contains(&"this"));
        assert_eq!(Qual::default().encode(), None);
    }
}
