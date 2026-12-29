//! Cross-language negatives (design 2.2, spec B2): two languages in one graph never read each other's rows. A test-local
//! composite extractor ('Both') lets two languages be indexed together before the product's dispatch exists. Every case
//! builds the mixed graph and each language's graph alone (only that language's files) and asserts that each site gets the
//! same edge in both, and that every target of an edge belongs to the site's own language.

mod common;

use common::{Toy2, put, tmp};
use provemap_engine::confine::Root;
use provemap_engine::discover::Hidden;
use provemap_engine::index::{
    Dispatch, Extraction, ExtractionError, Extractor, Indexer, Reach, Report, SiteRow, SymbolChange,
};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, Writer};
use provemap_engine::toy::Toy;
use provemap_engine::typescript::TypeScript;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The first member that claims a path owns it; extraction and resolution go to the owner of the (site) path. It
/// delegates every hook the way [Dispatch] does, as an independent second composite.
struct Both<A, B>(A, B);

impl<A: Extractor, B: Extractor> Both<A, B> {
    fn first(&self, path: &str) -> bool {
        self.0.language(path).is_some()
    }
}

impl<A: Extractor, B: Extractor> Extractor for Both<A, B> {
    fn name(&self) -> &'static str {
        "both"
    }
    fn owner(&self, path: &str) -> Option<&'static str> {
        if self.first(path) {
            self.0.owner(path)
        } else {
            self.1.owner(path)
        }
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        self.0.language(path).or_else(|| self.1.language(path))
    }
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        if self.first(path) {
            self.0.extract(language, path, text)
        } else {
            self.1.extract(language, path, text)
        }
    }
    fn reset_resolution_cache(&self) {
        self.0.reset_resolution_cache();
        self.1.reset_resolution_cache();
    }
    fn resolve(
        &self,
        conn: &Connection,
        site: &SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        if self.first(&site.key.path) {
            self.0.resolve(conn, site)
        } else {
            self.1.resolve(conn, site)
        }
    }
    fn importers(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<Reach> {
        let mut reach = self.0.importers(conn, changed, files)?;
        reach.add(self.1.importers(conn, changed, files)?);
        Ok(reach)
    }
    fn resolution_input(&self, path: &str) -> bool {
        self.0.resolution_input(path) || self.1.resolution_input(path)
    }
    fn walk_input(&self, path: &str) -> bool {
        self.0.walk_input(path) || self.1.walk_input(path)
    }
    fn packages(
        &self,
        root: &Root,
        rel: &str,
        hidden: Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        let mut out = serde_json::Map::new();
        for m in [&self.0 as &dyn Extractor, &self.1] {
            if let Some(v) = m.packages(root, rel, hidden)? {
                out.insert(m.name().to_string(), v);
            }
        }
        Ok((!out.is_empty()).then(|| serde_json::Value::Object(out)))
    }
    fn members(&self) -> Vec<&dyn Extractor> {
        vec![&self.0, &self.1]
    }
    fn ancestor_packages(&self) -> bool {
        self.0.ancestor_packages() || self.1.ancestor_packages()
    }
    fn path_dependents(
        &self,
        conn: &Connection,
        changed: &[SymbolChange],
        files: &[String],
    ) -> store::Result<Reach> {
        let mut reach = self.0.path_dependents(conn, changed, files)?;
        reach.add(self.1.path_dependents(conn, changed, files)?);
        Ok(reach)
    }
}

/// One site with its edge: (path, start), name, language, status, reason, count and the paths and languages of its targets.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    site: (String, i64),
    name: String,
    language: String,
    status: String,
    reason: Option<String>,
    count: Option<i64>,
    targets: Vec<(String, String, String)>,
    target_languages: Vec<String>,
}

fn index<E: Extractor>(files: &[(&str, &str)], extractor: E, base: &Path, name: &str) -> Vec<Row> {
    let (root, data) = (base.join(name).join("root"), base.join(name).join("data"));
    std::fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        if extractor.language(path).is_some() {
            put(&root, path, text);
        }
    }
    let writer = Writer::open(&data).unwrap().expect("lease");
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, extractor);
    ix.sweep().unwrap();
    drop(ix);
    Reader::open(&data)
        .unwrap()
        .read(|c| {
            let mut stmt = c.prepare(
                "SELECT e.site_path, e.site_start, s.name, s.language, e.status, e.reason, e.count,
                        (SELECT group_concat(t.path || char(31) || t.kind || char(31) || t.qualified_name || char(31) || y.language, char(30))
                           FROM edge_targets t JOIN symbols y ON y.path = t.path AND y.kind = t.kind AND y.qualified_name = t.qualified_name AND y.ordinal = t.ordinal
                          WHERE t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end AND t.site_kind = e.site_kind)
                   FROM edges e JOIN sites s ON s.path = e.site_path AND s.start = e.site_start AND s.end = e.site_end AND s.kind = e.site_kind
                  ORDER BY e.site_path, e.site_start, e.site_end",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    let joined: Option<String> = r.get(7)?;
                    let mut targets = vec![];
                    let mut languages = vec![];
                    for t in joined.iter().flat_map(|j| j.split('\u{1e}')) {
                        let p: Vec<&str> = t.split('\u{1f}').collect();
                        targets.push((p[0].to_string(), p[1].to_string(), p[2].to_string()));
                        languages.push(p[3].to_string());
                    }
                    targets.sort();
                    languages.sort();
                    Ok(Row {
                        site: (r.get(0)?, r.get(1)?),
                        name: r.get(2)?,
                        language: r.get(3)?,
                        status: r.get(4)?,
                        reason: r.get(5)?,
                        count: r.get(6)?,
                        targets,
                        target_languages: languages,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .unwrap()
        .value
}

/// The mixed graph of two languages, and each language alone; checks that no edge differs and that every target is of the
/// site's own language. Returns the mixed rows.
fn check<A, B>(case: &str, files: &[(&str, &str)], a: impl Fn() -> A, b: impl Fn() -> B) -> Vec<Row>
where
    A: Extractor,
    B: Extractor,
{
    let base = tmp(case);
    let mixed = index(files, Both(a(), b()), &base, "mixed");
    let alone: BTreeMap<String, Vec<Row>> = [
        (a().name().to_string(), index(files, a(), &base, "alone_a")),
        (b().name().to_string(), index(files, b(), &base, "alone_b")),
    ]
    .into();
    for row in &mixed {
        assert!(
            row.target_languages.iter().all(|l| *l == row.language),
            "{case}: the site {:?} ({}) has a target of another language: {row:?}",
            row.site,
            row.language
        );
    }
    for (language, rows) in &alone {
        let in_mixed: Vec<&Row> = mixed.iter().filter(|r| r.language == *language).collect();
        let alone: Vec<&Row> = rows.iter().collect();
        assert_eq!(
            in_mixed, alone,
            "{case}: the {language} sites differ between the mixed graph and the {language} graph alone"
        );
    }
    mixed
}

fn find<'a>(rows: &'a [Row], path: &str, name: &str) -> Vec<&'a Row> {
    rows.iter()
        .filter(|r| r.site.0 == path && r.name == name)
        .collect()
}

fn toys() -> Both<Toy, Toy2> {
    Both(Toy, Toy2)
}

#[test]
fn n1_a_definition_in_another_language_is_no_target() {
    let rows = check(
        "n1",
        &[("a.toy2", "def x\n"), ("b.toy", "use x\n")],
        || Toy,
        || Toy2,
    );
    let r = find(&rows, "b.toy", "x");
    assert_eq!(r.len(), 1);
    assert_eq!(
        (r[0].status.as_str(), r[0].reason.as_deref()),
        ("unresolved", Some("no_such_target")),
        "{r:?}"
    );
    assert!(r[0].targets.is_empty());
    let _ = toys();
}

#[test]
fn n2_each_language_resolves_to_its_own_definition() {
    let rows = check(
        "n2",
        &[
            ("a.toy", "def x\n"),
            ("a.toy2", "def x\n"),
            ("b.toy", "use x\n"),
            ("b.toy2", "use x\n"),
        ],
        || Toy,
        || Toy2,
    );
    for (site, def) in [("b.toy", "a.toy"), ("b.toy2", "a.toy2")] {
        let r = find(&rows, site, "x");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].status, "resolved", "{r:?}");
        assert_eq!(
            r[0].targets
                .iter()
                .map(|t| t.0.as_str())
                .collect::<Vec<_>>(),
            [def]
        );
    }
}

const CARGO: &str = "[package]\nname = \"m\"\nedition = \"2021\"\n";
const TSCONFIG: &str = "{\"compilerOptions\": {\"strict\": true}}\n";

/// A Rust and a TypeScript file that each may declare Foo and each use it.
fn declaration(case: &str, rust_def: &str, ts_def: &str, name: &str) -> Vec<Row> {
    let rust = format!("{rust_def}pub fn f(x: {name}) {{}}\n");
    let ts = format!("{ts_def}export function g(x: {name}) {{}}\n");
    check(
        case,
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", &rust),
            ("web/tsconfig.json", TSCONFIG),
            ("web/a.ts", &ts),
        ],
        || Rust,
        TypeScript::default,
    )
}

fn assert_declaration(rows: &[Row], name: &str, rust_defines: bool, ts_defines: bool) {
    for (path, defines) in [("src/lib.rs", rust_defines), ("web/a.ts", ts_defines)] {
        let r = find(rows, path, name);
        assert_eq!(r.len(), 1, "{path}: {rows:?}");
        if defines {
            assert_eq!(r[0].status, "resolved", "{path}: {r:?}");
            assert_eq!(r[0].targets[0].0, path, "{path}: {r:?}");
        } else {
            assert_ne!(r[0].status, "resolved", "{path}: {r:?}");
            assert!(r[0].targets.is_empty(), "{path}: {r:?}");
        }
    }
}

/// Guard: passes before the filter because the one TypeScript query that would read Rust 'type' rows by name (the 'typedecl' arm
/// of 'named', kinds 'type' and 'interface') is never called, and no Rust by-name query reads 'type'.
#[test]
fn n3_guard_type_foo_in_both_languages() {
    let (rust, ts) = ("pub type Foo = u8;\n", "type Foo = number;\n");
    assert_declaration(&declaration("n3a", rust, ts, "Foo"), "Foo", true, true);
    assert_declaration(&declaration("n3b", rust, "", "Foo"), "Foo", true, false);
    assert_declaration(&declaration("n3c", "", ts, "Foo"), "Foo", false, true);
}

/// Guard: passes before the filter because no by-name query of either resolver reads kind 'enum' (Rust's by-name queries read
/// mod, impl, macro, use, use_glob, fn-in-impl and field; TypeScript's read member, merge, callable and global rows).
#[test]
fn n4_guard_enum_color_in_both_languages() {
    let (rust, ts) = ("pub enum Color { Red }\n", "enum Color { Red }\n");
    assert_declaration(&declaration("n4a", rust, ts, "Color"), "Color", true, true);
    assert_declaration(&declaration("n4b", rust, "", "Color"), "Color", true, false);
    assert_declaration(&declaration("n4c", "", ts, "Color"), "Color", false, true);
}

fn members(case: &str, rust: &str, ts: &str, name: &str) {
    let rows = check(
        case,
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", rust),
            ("web/tsconfig.json", TSCONFIG),
            ("web/a.ts", ts),
        ],
        || Rust,
        TypeScript::default,
    );
    for path in ["src/lib.rs", "web/a.ts"] {
        let r = find(&rows, path, name);
        assert_eq!(r.len(), 1, "{path}: {rows:?}");
        assert!(
            !r[0].targets.is_empty(),
            "{path} found no member to propose: {r:?}"
        );
    }
}

/// Guard: passes before the filter because Rust's by-name member query reads kind 'fn' with an impl or trait parent and TypeScript's
/// reads kinds 'method' and 'property': disjoint kind names keep the candidate sets apart.
#[test]
fn n5_guard_get_method_with_unknown_receivers() {
    members(
        "n5",
        "pub struct S;\nimpl S { pub fn get(&self) {} }\npub fn f(x: Unknown) { x.get(); }\n",
        "class K { get() { return 1; } }\nexport function g(y: any) { return y.get(); }\n",
        "get",
    );
}

/// Guard: passes before the filter because Rust reads kind 'field' and TypeScript kinds 'method' and 'property'.
#[test]
fn n6_guard_name_field_with_unknown_receivers() {
    members(
        "n6",
        "pub struct P { pub name: u8 }\npub fn f(x: Unknown) -> u8 { x.name }\n",
        "class C { name = 1; }\nexport function g(y: any) { return y.name; }\n",
        "name",
    );
}

/// Guard: passes before the filter because the TypeScript global lookup reads visibility 'global' rows and Rust rows carry
/// other visibilities.
#[test]
fn n7_guard_a_global_function_and_a_free_function() {
    let rows = check(
        "n7",
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", "pub fn f() {}\npub fn h() { f(); }\n"),
            ("web/tsconfig.json", TSCONFIG),
            (
                "web/g.d.ts",
                "export {};\ndeclare global { function f(): void; }\n",
            ),
            ("web/a.ts", "export function h() { f(); }\n"),
        ],
        || Rust,
        TypeScript::default,
    );
    for (path, def) in [("src/lib.rs", "src/lib.rs"), ("web/a.ts", "web/g.d.ts")] {
        let r = find(&rows, path, "f");
        assert_eq!(r.len(), 1, "{path}: {rows:?}");
        assert_eq!(r[0].targets.len(), 1, "{path}: {r:?}");
        assert_eq!(r[0].targets[0].0, def, "{path}: {r:?}");
    }
}

/// Guard: passes before the filter because a specifier is looked up through the file table (path presence, language-neutral by
/// design) and no TypeScript 'module' symbol exists for 'lib.rs'; the graph alone has no 'lib.rs' file at all, so equality shows
/// that the Rust file changes no answer.
#[test]
fn n8_guard_an_import_of_a_rust_file_path() {
    let rows = check(
        "n8",
        &[
            ("Cargo.toml", CARGO),
            ("web/tsconfig.json", TSCONFIG),
            ("web/lib.rs", "pub fn f() {}\n"),
            (
                "web/main.ts",
                "import x from \"./lib.rs\";\nexport const y = x;\n",
            ),
        ],
        || Rust,
        TypeScript::default,
    );
    assert!(
        rows.iter().any(|r| r.site.0 == "web/main.ts"),
        "the import has an edge: {rows:?}"
    );
}

/// Guard: passes before the filter because the Rust module-file lookup accepts exact paths ending '.rs' only.
#[test]
fn n9_guard_mod_util_without_util_rs() {
    let rows = check(
        "n9",
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", "mod util;\npub fn f() { util::g(); }\n"),
            ("web/tsconfig.json", TSCONFIG),
            ("src/util.ts", "export const u = 1;\n"),
            ("src/util/index.ts", "export const v = 1;\n"),
        ],
        || Rust,
        TypeScript::default,
    );
    let r = find(&rows, "src/lib.rs", "g");
    assert_eq!(r.len(), 1, "{rows:?}");
    assert_eq!(r[0].status, "unresolved", "{r:?}");
    assert!(r[0].targets.is_empty(), "{r:?}");
}

/// Guard: passes before the filter because Rust reads kind 'dependency' rows of 'Cargo.toml' and TypeScript reads 'package.json'
/// rows of its own kinds.
#[test]
fn n10_guard_a_dependency_named_in_both_manifests() {
    let rows = check(
        "n10",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"m\"\nedition = \"2021\"\n[dependencies]\nserde = \"1\"\n",
            ),
            ("src/lib.rs", "use serde::Serialize;\n"),
            (
                "web/package.json",
                "{\"dependencies\": {\"serde\": \"1\"}}\n",
            ),
            ("web/tsconfig.json", TSCONFIG),
            (
                "web/a.ts",
                "import { Serialize } from \"serde\";\nexport const s = Serialize;\n",
            ),
        ],
        || Rust,
        TypeScript::default,
    );
    for path in ["src/lib.rs", "web/a.ts"] {
        assert!(
            rows.iter().any(|r| r.site.0 == path),
            "{path} has sites: {rows:?}"
        );
    }
}

/// N11: Rust 'importers' for a changed aliased use 'use a::Foo as Bar' reaches every site only when a module-like symbol
/// named Foo exists; a TypeScript enum Foo is not a Rust module.
fn aliased_use_reaches_every_site(case: &str, with_ts_enum: bool) -> bool {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "Cargo.toml", CARGO);
    put(&root, "src/lib.rs", "pub mod a;\npub mod b;\n");
    put(&root, "src/a.rs", "pub type Foo = u8;\n");
    put(
        &root,
        "src/b.rs",
        "use crate::a::Foo as Bar;\npub fn f(x: Bar) {}\n",
    );
    if with_ts_enum {
        put(&root, "web/tsconfig.json", TSCONFIG);
        put(&root, "web/e.ts", "export enum Foo { A }\n");
    }
    let writer = Writer::open(&data).unwrap().expect("lease");
    let mut ix = Indexer::new(
        Root::new(&root).unwrap(),
        writer,
        Both(Rust, TypeScript::default()),
    );
    ix.sweep().unwrap();
    drop(ix);
    let reach = Reader::open(&data)
        .unwrap()
        .read(|c| {
            let (key, row): (provemap_engine::model::SymbolKey, provemap_engine::index::SymbolRow) = c.query_row(
                "SELECT path, kind, qualified_name, ordinal, name, visibility, attributes, signature, parent_kind, parent_qualified_name, parent_ordinal
                   FROM symbols WHERE path = 'src/b.rs' AND kind = 'use'",
                [],
                |r| {
                    Ok((
                        provemap_engine::model::SymbolKey {
                            path: r.get(0)?,
                            kind: r.get(1)?,
                            qualified_name: r.get(2)?,
                            ordinal: r.get(3)?,
                        },
                        (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, (r.get(8)?, r.get(9)?, r.get(10)?)),
                    ))
                },
            )?;
            assert_eq!(row.0, "Bar", "the stored binding is the alias");
            let change = SymbolChange { key: &key, before: None, after: Some(&row) };
            Rust.importers(c, &[change], &[])
        })
        .unwrap()
        .value;
    reach.every
}

#[test]
fn n11_a_typescript_enum_is_not_a_rust_module() {
    let p = aliased_use_reaches_every_site("n11_p", false);
    let q = aliased_use_reaches_every_site("n11_q", true);
    assert!(
        !p,
        "table P: the aliased use binds a type, no module-like Foo exists"
    );
    assert_eq!(
        q, p,
        "table Q (P plus a TypeScript enum Foo) must read as P does"
    );
}

/// Every statement of the resolver modules that reads symbols or sites names the language it reads.
#[test]
fn resolver_queries_carry_a_language_predicate() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("toy.rs")];
    for dir in ["rust", "typescript"] {
        for e in std::fs::read_dir(src.join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    let mut bad = vec![];
    let mut seen = 0;
    // the one exception (tier-1 adapter contract §3, JavaScript ownership transition step 2, architecture §7): the TypeScript resolver
    // reads the ambient modules and the references of javascript files too, and no other kind
    let exception = "language IN ('typescript', 'javascript') AND kind = ?1";
    let mut exceptions = vec![];
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for (at, _) in text
            .match_indices("FROM symbols")
            .chain(text.match_indices("FROM sites"))
            .chain(text.match_indices("JOIN symbols"))
            .chain(text.match_indices("JOIN sites"))
        {
            // the string literal around the match, to its closing quote
            let start = text[..at].rfind('"').unwrap_or(0);
            let mut end = at;
            let bytes = text.as_bytes();
            while end < bytes.len() && !(bytes[end] == b'"' && bytes[end - 1] != b'\\') {
                end += 1;
            }
            let literal = &text[start..end];
            seen += 1;
            if literal.contains(exception) {
                // the statement is bound to one of the two kinds, named at its call
                let call = &text[end..(end + 400).min(text.len())];
                let kinds: Vec<&str> = [
                    "AMBIENT_MODULE",
                    "REFERENCE",
                    "CONFIG",
                    "MODULE",
                    "FUNCTION",
                    "CLASS",
                    "IMPORT",
                    "EXPORT",
                    "VARIABLE",
                ]
                .into_iter()
                .filter(|k| call.contains(&format!("kind::{k}")))
                .collect();
                exceptions.push(format!(
                    "{}: {kinds:?}",
                    file.file_name().unwrap().to_string_lossy()
                ));
                continue;
            }
            if !(literal.contains("language = ") || literal.contains("{LANG}")) {
                let line = text[..at].matches('\n').count() + 1;
                bad.push(format!(
                    "{}:{line}",
                    file.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    assert!(seen >= 30, "the scan found only {seen} statements");
    assert!(
        bad.is_empty(),
        "statements without a language predicate: {bad:?}"
    );
    // three statements read the javascript partition: the ambient modules, the references and the augmenting modules
    assert_eq!(exceptions.len(), 3, "{exceptions:?}");
    for e in &exceptions {
        assert!(
            e.ends_with("[\"AMBIENT_MODULE\"]") || e.ends_with("[\"REFERENCE\"]"),
            "a statement reads a kind of javascript other than ambient_module and reference: {e}"
        );
    }
}

/// The language-neutral part of the guarantee: on a tree of both languages each language's sites get the edge they get alone.
#[test]
fn single_language_graph_unchanged() {
    let rows = check(
        "single",
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", "pub mod a;\npub fn run() { a::helper(); }\n"),
            (
                "src/a.rs",
                "pub fn helper() {}\npub struct S;\nimpl S { pub fn m(&self) { helper(); } }\n",
            ),
            ("web/tsconfig.json", TSCONFIG),
            (
                "web/a.ts",
                "export function helper(): number { return 1; }\nexport class K { m() { return helper(); } }\n",
            ),
            (
                "web/b.ts",
                "import { helper, K } from './a';\nexport const x = helper() + new K().m();\n",
            ),
        ],
        || Rust,
        TypeScript::default,
    );
    for language in ["rust", "typescript"] {
        assert!(
            rows.iter()
                .any(|r| r.language == language && r.status == "resolved"),
            "{language} resolves something: {rows:?}"
        );
    }
}

// ---- PR 3: dispatch, per-partition reach, per-partition walk_inputs ----

const RUST_LIB: &str = "pub mod a;\npub fn run(x: Foo) { a::helper(); }\n";
const RUST_A: &str = "pub fn helper() {}\n";
const TS_A: &str = "export function helper(): number { return 1; }\n";
const TS_B: &str = "import { helper } from './a';\nexport const x = helper();\n";

fn dispatch() -> Dispatch {
    Dispatch::new(vec![Box::new(Rust), Box::new(TypeScript::default())])
}

/// The files of a small mixed repository.
fn mixed_files(root: &Path) {
    put(root, "Cargo.toml", CARGO);
    put(root, "src/lib.rs", RUST_LIB);
    put(root, "src/a.rs", RUST_A);
    put(root, "web/tsconfig.json", TSCONFIG);
    put(root, "web/a.ts", TS_A);
    put(root, "web/b.ts", TS_B);
}

fn open<E: Extractor>(root: &Path, data: &Path, extractor: E) -> Indexer<E> {
    let writer = Writer::open(data).unwrap().expect("lease");
    Indexer::new(Root::new(root).unwrap(), writer, extractor)
}

/// A swept mixed graph under [Dispatch].
fn mixed(
    case: &str,
) -> (
    Indexer<Dispatch>,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    mixed_files(&root);
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    (ix, base, root, data)
}

fn dump_of(data: &Path) -> String {
    common::dump(data)
}

/// The graph a fresh full build of the same files gives.
fn full_dump_of<E: Extractor>(root: &Path, base: &Path, extractor: E) -> String {
    let data = base.join("full");
    let _ = std::fs::remove_dir_all(&data);
    let mut ix = open(root, &data, extractor);
    ix.sweep().unwrap();
    drop(ix);
    dump_of(&data)
}

fn sites_of(data: &Path, language: &str) -> usize {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            c.query_row(
                "SELECT count(*) FROM sites WHERE language = ?1",
                [language],
                |r| r.get::<_, i64>(0),
            )
            .map_err(Into::into)
        })
        .unwrap()
        .value as usize
}

fn partitions(report: &Report) -> Vec<(&str, usize)> {
    report
        .resolved_by_partition
        .iter()
        .map(|(k, v)| (k.as_str(), *v))
        .collect()
}

fn assert_counter(report: &Report) {
    assert_eq!(
        report.resolved_by_partition.values().sum::<usize>(),
        report.resolved,
        "{report:?}"
    );
}

/// The graph right after an update, with no sweep in between, equals a full build of the same files.
fn equals_full(_ix: &mut Indexer<Dispatch>, base: &Path, root: &Path, data: &Path, case: &str) {
    assert!(
        dump_of(data) == full_dump_of(root, base, dispatch()),
        "{case}: the updated graph differs from a full build"
    );
}

fn assert_module_edge(graph: &str, path: &str, decider: &str, module: Option<&str>) {
    let pref = format!("edge\t\"{path}\"\t");
    let edges: Vec<_> = graph.lines().filter(|row| row.starts_with(&pref)).collect();
    assert_eq!(edges.len(), 1, "{edges:?}");
    let fields: Vec<_> = edges[0].split('\t').collect();
    assert_eq!(fields[7], format!("{decider:?}"));
    let (status, reason, targets) = match module {
        Some(name) => (
            "\"resolved\"",
            "null",
            json!([["src/lib.rs", "mod", name, 0]]),
        ),
        None => ("\"unresolved\"", "\"no_such_target\"", json!([])),
    };
    assert_eq!(
        (fields[5], fields[6], fields[9]),
        (status, reason, targets.to_string().as_str())
    );
}

fn explicit_rust_module_path(case: &str, files: &[(&str, &str)], site_path: &str, decider: &str) {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    for (path, text) in files {
        put(&root, path, text);
    }
    let dispatch = provemap_engine::markdown::mixed;
    assert_eq!(dispatch().owner("src/m"), None);
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();

    let check = |step: &str, module: Option<&str>| {
        let full = full_dump_of(&root, &base, dispatch());
        assert_module_edge(&full, site_path, decider, module);
        assert_eq!(
            dump_of(&data),
            full,
            "{step}: incremental differs from full"
        );
    };
    check("missing", None);

    put(&root, "src/m", "// empty module\n");
    ix.update(&["src/m".into()]).unwrap();
    check("add explicit path", Some("m"));

    std::fs::rename(root.join("src/m"), root.join("src/other")).unwrap();
    ix.update(&["src/m".into(), "src/other".into()]).unwrap();
    check("rename away", None);

    std::fs::rename(root.join("src/other"), root.join("src/m")).unwrap();
    ix.update(&["src/other".into(), "src/m".into()]).unwrap();
    check("rename back", Some("m"));

    put(
        &root,
        "src/m.rs",
        "// conventional name, not the explicit path\n",
    );
    ix.update(&["src/m.rs".into()]).unwrap();
    check("add conventional name alongside explicit path", Some("m"));

    std::fs::remove_file(root.join("src/m")).unwrap();
    ix.update(&["src/m".into()]).unwrap();
    check(
        "delete explicit path with conventional file still present",
        None,
    );

    put(&root, "src/M", "// different spelling\n");
    let report = ix.update(&["src/M".into()]).unwrap();
    assert_eq!(report.resolved, 0, "{report:?}");
    check("wrong case", None);

    std::fs::rename(root.join("src/M"), root.join("src/other")).unwrap();
    std::fs::rename(root.join("src/other"), root.join("src/m")).unwrap();
    ix.update(&["src/M".into(), "src/m".into()]).unwrap();
    check("rename to matching case", Some("m"));
}

#[test]
fn explicit_rust_module_path_reaches_rust_imports() {
    explicit_rust_module_path(
        "explicit_rust_path_rust",
        &[(
            "src/lib.rs",
            "#[path = \"m\"] mod m;\nuse crate::m as alias;\n",
        )],
        "src/lib.rs",
        "rust.path",
    );
}

#[test]
fn explicit_rust_module_path_reaches_markdown_code() {
    explicit_rust_module_path(
        "explicit_rust_path_markdown",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
            ),
            ("src/lib.rs", "#[path = \"m\"] pub mod m;\n"),
            ("guide.md", "`demo::m`\n"),
        ],
        "guide.md",
        "md.mention",
    );
}

#[test]
fn explicit_rust_module_path_in_another_partition_shadows_a_glob() {
    let dispatch = provemap_engine::markdown::mixed;
    for (path, owner) in [("m.ts", "typescript"), ("m.md", "markdown")] {
        let base = tmp(&format!("explicit_rust_path_owned_by_{owner}"));
        let (root, data) = (base.join("root"), base.join("data"));
        put(
            &root,
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        );
        put(
            &root,
            "src/lib.rs",
            format!(
                "#[path = \"../inputs/{path}\"] pub mod m;\npub mod fallback {{ pub mod m {{}} }}\npub use crate::fallback::*;\nmod client;\n"
            ),
        );
        put(&root, "src/client.rs", "use crate::m as alias;\n");
        put(&root, "guide.md", "`demo::m`\n");
        let target = format!("inputs/{path}");
        assert_eq!(dispatch().owner(&target), Some(owner));
        let mut ix = open(&root, &data, dispatch());
        ix.sweep().unwrap();

        let check = |step: &str, module: Option<&str>| {
            let full = full_dump_of(&root, &base, dispatch());
            assert_module_edge(&full, "src/client.rs", "rust.path", module);
            assert_module_edge(&full, "guide.md", "md.mention", module);
            assert_eq!(dump_of(&data), full, "{owner}: {step}");
        };
        check("before the explicit path exists", Some("fallback::m"));

        // The explicit module shadows the glob, but the other partition supplies no Rust module key.
        put(&root, &target, "// empty module\n");
        ix.update(std::slice::from_ref(&target)).unwrap();
        check("explicit path shadows the glob", None);

        let unrelated = format!("inputs/other.{}", path.rsplit_once('.').unwrap().1);
        std::fs::rename(root.join(&target), root.join(&unrelated)).unwrap();
        ix.update(&[target.clone(), unrelated.clone()]).unwrap();
        check(
            "renaming explicit path restores the glob",
            Some("fallback::m"),
        );

        std::fs::rename(root.join(&unrelated), root.join(&target)).unwrap();
        ix.update(&[unrelated.clone(), target.clone()]).unwrap();
        check("renaming back shadows the glob", None);

        std::fs::remove_file(root.join(&target)).unwrap();
        ix.update(std::slice::from_ref(&target)).unwrap();
        check(
            "deleting explicit path restores the glob",
            Some("fallback::m"),
        );

        put(&root, &unrelated, "// unrelated file\n");
        let report = ix.update(&[unrelated]).unwrap();
        assert!(
            !report.resolved_by_partition.contains_key("rust"),
            "{report:?}"
        );
        assert!(
            !report.resolved_by_partition.contains_key("markdown"),
            "{report:?}"
        );
        check("add unrelated foreign file", Some("fallback::m"));
    }
}

#[test]
fn dispatch_owner_is_deterministic() {
    let reversed = Dispatch::new(vec![Box::new(TypeScript::default()), Box::new(Rust)]);
    let d = dispatch();
    for (path, owner, language) in [
        ("src/a.rs", Some("rust"), Some("rust")),
        ("Cargo.toml", Some("rust"), Some("cargo")),
        ("crates/x/Cargo.toml", Some("rust"), Some("cargo")),
        ("web/a.ts", Some("typescript"), Some("typescript")),
        ("web/a.tsx", Some("typescript"), Some("tsx")),
        ("web/package.json", Some("typescript"), Some("json")),
        (".gitignore", Some("typescript"), Some("gitignore")),
        ("README.md", None, None),
    ] {
        for dispatch in [&d, &reversed] {
            assert_eq!(dispatch.owner(path), owner, "{path}");
            assert_eq!(dispatch.language(path), language, "{path}");
        }
    }
}

#[test]
fn no_path_claimed_twice() {
    for path in [
        "a.rs",
        "a.rs.ts",
        "a.ts.rs",
        "Cargo.toml",
        "web/Cargo.toml",
        "tsconfig.json",
        "package.json",
        "a.d.ts",
        ".gitignore",
        "src/.gitignore",
        "Cargo.lock",
        "x.json",
    ] {
        let claims = [Rust.language(path), TypeScript::default().language(path)]
            .iter()
            .filter(|l| l.is_some())
            .count();
        assert!(claims <= 1, "{path} is claimed by both languages");
    }
}

#[test]
fn edit_rust_file_resolves_no_typescript_site() {
    let (mut ix, _base, root, data) = mixed("p3_edit_rust");
    put(&root, "src/a.rs", "pub fn helper() {}\npub fn more() {}\n");
    let report = ix.update(&["src/a.rs".into()]).unwrap();
    assert!(report.resolved > 0);
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    assert_counter(&report);
    let _ = data;
}

#[test]
fn edit_ts_file_resolves_no_rust_site() {
    let (mut ix, _base, root, _data) = mixed("p3_edit_ts");
    put(&root, "web/a.ts", format!("{TS_A}export const k = 1;\n"));
    let report = ix.update(&["web/a.ts".into()]).unwrap();
    assert!(report.resolved > 0);
    assert!(
        !report.resolved_by_partition.contains_key("rust"),
        "{report:?}"
    );
    assert_counter(&report);
}

#[test]
fn cargo_toml_edit_reaches_only_rust() {
    let (mut ix, _base, root, data) = mixed("p3_cargo");
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"m2\"\nedition = \"2021\"\n",
    );
    let report = ix.update(&["Cargo.toml".into()]).unwrap();
    assert_eq!(
        partitions(&report),
        [("rust", sites_of(&data, "rust"))],
        "{report:?}"
    );
    assert_counter(&report);
}

#[test]
fn tsconfig_edit_reaches_only_typescript() {
    let (mut ix, _base, root, data) = mixed("p3_tsconfig");
    put(
        &root,
        "web/tsconfig.json",
        "{\"compilerOptions\": {\"strict\": false}}\n",
    );
    let report = ix.update(&["web/tsconfig.json".into()]).unwrap();
    assert_eq!(
        partitions(&report),
        [("typescript", sites_of(&data, "typescript"))],
        "{report:?}"
    );
    assert_counter(&report);
}

#[test]
fn gitignore_edit_holds_rust_discovery_unchanged() {
    let (mut ix, base, root, data) = mixed("p3_gitignore_same");
    put(&root, ".gitignore", "target/\n");
    let report = ix.update(&[".gitignore".into()]).unwrap();
    assert!(
        !report.resolved_by_partition.contains_key("rust"),
        "an ignore file that changes no Rust discovery reached Rust: {report:?}"
    );
    assert_counter(&report);
    equals_full(&mut ix, &base, &root, &data, "gitignore");
}

#[test]
fn gitignore_edit_adding_removing_rust_file_reaches_rust() {
    let base = tmp("p3_gitignore_rs");
    let (root, data) = (base.join("root"), base.join("data"));
    mixed_files(&root);
    put(&root, "src/hidden.rs", "pub fn hidden() {}\n");
    put(&root, ".gitignore", "src/hidden.rs\n");
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    assert!(!ix.writer().files().unwrap().contains_key("src/hidden.rs"));
    put(&root, ".gitignore", "");
    let report = ix.update(&[".gitignore".into()]).unwrap();
    assert!(ix.writer().files().unwrap().contains_key("src/hidden.rs"));
    assert!(
        report.resolved_by_partition.contains_key("rust"),
        "adding a Rust file through an ignore edit must reach Rust: {report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "unignored");
    put(&root, ".gitignore", "src/hidden.rs\n");
    let report = ix.update(&[".gitignore".into()]).unwrap();
    assert!(!ix.writer().files().unwrap().contains_key("src/hidden.rs"));
    assert!(
        report.resolved_by_partition.contains_key("rust"),
        "removing a Rust file through an ignore edit must reach Rust: {report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "ignored again");
}

#[test]
fn delete_and_case_rename_reach_the_old_owner() {
    let (mut ix, base, root, data) = mixed("p3_delete");
    std::fs::remove_file(root.join("web/a.ts")).unwrap();
    let report = ix.update(&["web/a.ts".into()]).unwrap();
    assert!(
        !report.resolved_by_partition.contains_key("rust"),
        "{report:?}"
    );
    assert!(
        report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "deleted");
    std::fs::remove_file(root.join("src/a.rs")).unwrap();
    let report = ix.update(&["src/a.rs".into()]).unwrap();
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    assert!(
        report.resolved_by_partition.contains_key("rust"),
        "{report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "rust deleted");
    if cfg!(windows) {
        put(&root, "web/a.ts", TS_A);
        ix.update(&["web/a.ts".into()]).unwrap();
        let holding = root.join("web/renaming.ts");
        std::fs::rename(root.join("web/a.ts"), &holding).unwrap();
        std::fs::rename(holding, root.join("web/A.ts")).unwrap();
        let report = ix.update(&["web/a.ts".into(), "web/A.ts".into()]).unwrap();
        assert!(
            !report.resolved_by_partition.contains_key("rust"),
            "{report:?}"
        );
        equals_full(&mut ix, &base, &root, &data, "case rename");
    }
}

#[test]
fn add_remove_rs_file_reaches_only_rust() {
    let (mut ix, base, root, data) = mixed("p3_rs_file");
    put(&root, "src/c.rs", "pub fn c() {}\n");
    let report = ix.update(&["src/c.rs".into()]).unwrap();
    assert!(
        report.resolved_by_partition.contains_key("rust"),
        "{report:?}"
    );
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    assert_counter(&report);
    std::fs::remove_file(root.join("src/c.rs")).unwrap();
    let report = ix.update(&["src/c.rs".into()]).unwrap();
    assert!(
        report.resolved_by_partition.contains_key("rust"),
        "{report:?}"
    );
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "rs file");
}

#[test]
fn add_ts_file_reaches_only_typescript() {
    let (mut ix, base, root, data) = mixed("p3_ts_file");
    put(&root, "web/c.ts", "export const c = 1;\n");
    let report = ix.update(&["web/c.ts".into()]).unwrap();
    assert!(
        report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    assert!(
        !report.resolved_by_partition.contains_key("rust"),
        "{report:?}"
    );
    assert_counter(&report);
    equals_full(&mut ix, &base, &root, &data, "ts file");
}

#[test]
fn exclude_text_change_reaches_every_partition() {
    let base = tmp("p3_exclude");
    let (root, data) = (base.join("root"), base.join("data"));
    mixed_files(&root);
    put(&root, ".git/info/exclude", "");
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    put(&root, ".git/info/exclude", "other/\n");
    let report = ix.update(&[".git/info/exclude".into()]).unwrap();
    assert_eq!(
        partitions(&report),
        [
            ("rust", sites_of(&data, "rust")),
            ("typescript", sites_of(&data, "typescript"))
        ],
        "{report:?}"
    );
    assert_counter(&report);
}

#[test]
fn counter_sums_to_resolved() {
    let (mut ix, _base, root, _data) = mixed("p3_counter");
    for (path, text) in [
        ("src/a.rs", "pub fn helper() {}\npub fn n() {}\n"),
        ("web/a.ts", "export function helper() { return 2; }\n"),
        (
            "Cargo.toml",
            "[package]\nname = \"m3\"\nedition = \"2021\"\n",
        ),
    ] {
        put(&root, path, text);
        let report = ix.update(&[path.into()]).unwrap();
        assert_counter(&report);
        assert!(report.resolved > 0, "{path}");
    }
}

/// N12 (the reach guard): a TypeScript 'enum Foo' appears; a Rust site that names Foo is not re-resolved.
#[test]
fn n12_a_typescript_enum_reaches_no_rust_site() {
    let (mut ix, base, root, data) = mixed("p3_n12");
    put(&root, "web/e.ts", "export enum Foo { A }\n");
    let report = ix.update(&["web/e.ts".into()]).unwrap();
    assert!(
        !report.resolved_by_partition.contains_key("rust"),
        "a TypeScript declaration reached a Rust site: {report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "n12");
}

#[test]
fn partition_set_change_is_refused() {
    let (ix, _base, root, data) = mixed("p3_partitions");
    drop(ix);
    let mut rust_only = open(&root, &data, Rust);
    assert!(matches!(
        rust_only.sweep(),
        Err(provemap_engine::store::StoreError::Invalid(_))
    ));
    drop(rust_only);
    let mut ts_only = open(&root, &data, TypeScript::default());
    assert!(ts_only.sweep().is_err());
    drop(ts_only);
    // the same set, in another order, is the same graph
    let mut same = open(
        &root,
        &data,
        Dispatch::new(vec![Box::new(TypeScript::default()), Box::new(Rust)]),
    );
    same.sweep().unwrap();
}

/// The toy pair: ".toy" and ".toy2", where "bad.toy2" fails to extract while the flag is set.
struct FlakyToy2(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Extractor for FlakyToy2 {
    fn name(&self) -> &'static str {
        "toy2"
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        Toy2.language(path)
    }
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        if path == "bad.toy2" && self.0.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ExtractionError::Failed);
        }
        Toy2.extract(language, path, text)
    }
    fn resolve(
        &self,
        conn: &Connection,
        site: &SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        Toy2.resolve(conn, site)
    }
}

fn pending(data: &Path) -> (i64, i64) {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            c.query_row(
                "SELECT (SELECT count(*) FROM sites),
                        (SELECT count(*) FROM edges WHERE status = 'unresolved' AND reason = 'input_pending')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(Into::into)
        })
        .unwrap()
        .value
}

/// O-5 scope stays engine-wide (S4-6): a failed input of one partition withdraws every partition's edges.
#[test]
fn toy_pair_failed_input_withdraws_everything() {
    let base = tmp("p3_toy_pair");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    put(&root, "a.toy2", "def y\n");
    put(&root, "b.toy2", "use y\n");
    put(&root, "bad.toy2", "def z\n");
    let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pair = |fail: &std::sync::Arc<std::sync::atomic::AtomicBool>| {
        Dispatch::new(vec![Box::new(Toy), Box::new(FlakyToy2(fail.clone()))])
    };
    let mut ix = open(&root, &data, pair(&fail));
    ix.sweep().unwrap();
    assert_eq!(pending(&data).1, 0);
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    put(&root, "bad.toy2", "def z2\n");
    put(&root, "healthy.toy", "def w\n");
    ix.update(&["bad.toy2".into(), "healthy.toy".into()])
        .unwrap();
    let (sites, withheld) = pending(&data);
    assert!(sites > 0);
    assert_eq!(
        withheld, sites,
        "every site of every partition is withdrawn"
    );
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    ix.sweep().unwrap();
    assert_eq!(pending(&data).1, 0);
    assert!(dump_of(&data) == full_dump_of(&root, &base, pair(&fail)));
}

#[cfg(windows)]
fn lock(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

/// O-5 scope on the mixed graph: a locked TypeScript file, or a locked Cargo.toml, withdraws every Rust and TypeScript edge
/// while a healthy file is edited; after unlocking, the graph equals a full build.
#[cfg(windows)]
fn locked_input_withdraws_everything(case: &str, locked: &str) {
    let (mut ix, base, root, data) = mixed(case);
    let held = lock(&root.join(locked));
    put(
        &root,
        "src/a.rs",
        "pub fn helper() {}\npub fn healthy() {}\n",
    );
    let report = ix.update(&[locked.into(), "src/a.rs".into()]).unwrap();
    assert_eq!(
        report.failed_inputs[locked],
        provemap_engine::store::InputFailure::IoError
    );
    let (sites, withheld) = pending(&data);
    assert!(sites_of(&data, "rust") > 0 && sites_of(&data, "typescript") > 0);
    assert_eq!(withheld, sites, "{case}: every edge is withdrawn");
    let state = Reader::open(&data)
        .unwrap()
        .read(store::completion)
        .unwrap()
        .value
        .index_state();
    assert_ne!(state, "ready", "{case}: completion must not be ready");
    drop(held);
    // recovery of the failed input is a sweep; the graph it leaves equals a full build
    ix.sweep().unwrap();
    equals_full(&mut ix, &base, &root, &data, case);
}

#[cfg(windows)]
#[test]
fn mixed_locked_ts_withdraws_everything() {
    locked_input_withdraws_everything("p3_locked_ts", "web/a.ts");
}

#[cfg(windows)]
#[test]
fn mixed_locked_cargo_withdraws_everything() {
    locked_input_withdraws_everything("p3_locked_cargo", "Cargo.toml");
}

/// O-5 on the mixed graph when discovery cannot complete: an unreadable '.git/info/exclude' publishes nothing for either
/// language, a healthy Rust edit and a TypeScript edit included, and the current answer stays refused until a sweep
/// recovers; the recovered graph equals a full build.
#[cfg(windows)]
#[test]
fn mixed_unreadable_discovery_blocks_current_answers_until_recovery() {
    let (mut ix, base, root, data) = mixed("p3_f2_discovery");
    let old = common::raw_dump(&data);
    let ready = |data: &Path| {
        Reader::open(data)
            .unwrap()
            .read(|c| store::completion(c)?.require_ready())
    };
    assert!(ready(&data).is_ok());
    put(&root, ".git/info/exclude", "web/ui/\n");
    let held = lock(&root.join(".git/info/exclude"));
    assert!(
        ix.update(&[".git/info/exclude".into()])
            .unwrap()
            .discovery_pending
    );
    put(
        &root,
        "src/a.rs",
        "pub fn helper() {}\npub fn healthy() {}\n",
    );
    assert!(ix.update(&["src/a.rs".into()]).unwrap().discovery_pending);
    put(&root, "web/a.ts", format!("{TS_A}export const k = 2;\n"));
    assert!(ix.update(&["web/a.ts".into()]).unwrap().discovery_pending);
    assert!(
        common::raw_dump(&data) == old,
        "nothing of either language is published while discovery is unavailable"
    );
    assert!(ready(&data).is_err(), "the current answer must be refused");
    drop(held);
    assert!(!ix.sweep().unwrap().discovery_pending);
    assert!(ready(&data).is_ok());
    assert!(dump_of(&data) == full_dump_of(&root, &base, dispatch()));
}

/// What 'walk_inputs' holds: skipped paths and packages by partition, the shared exclude text.
fn walk_inputs(ix: &mut Indexer<Dispatch>) -> serde_json::Value {
    serde_json::from_str(&ix.writer().meta("walk_inputs").unwrap().unwrap()).unwrap()
}

#[test]
fn walk_inputs_are_per_partition() {
    let base = tmp("p3_walk_inputs");
    let (root, data) = (base.join("root"), base.join("data"));
    mixed_files(&root);
    // a binary TypeScript source and a binary Rust file are skipped; each is a resolution probe of its own language only
    put(&root, "web/bin.ts", "export {}\0");
    put(&root, "src/bin.rs", "fn f() {}\0");
    put(&root, ".git/info/exclude", "");
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    let inputs = walk_inputs(&mut ix);
    let skipped = |name: &str| -> Vec<String> {
        inputs["skipped"][name]
            .as_array()
            .unwrap_or_else(|| panic!("no list for {name}: {inputs}"))
            .iter()
            .map(|p| p.as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(skipped("typescript"), ["web/bin.ts"]);
    assert!(skipped("rust").is_empty(), "{inputs}");
    assert_eq!(inputs["exclude"], "");
    let projected = Reader::open(&data)
        .unwrap()
        .read(|c| store::walk_inputs_for(c, "typescript"))
        .unwrap()
        .value
        .unwrap();
    let projected: serde_json::Value = serde_json::from_str(&projected).unwrap();
    assert_eq!(projected["skipped"], serde_json::json!(["web/bin.ts"]));
    assert_eq!(projected["exclude"], "");
    // the TypeScript projection has the shape a single-extractor graph stores
    let alone_base = tmp("p3_walk_inputs_alone");
    let (alone_root, alone_data) = (alone_base.join("root"), alone_base.join("data"));
    put(&alone_root, "web/bin.ts", "export {}\0");
    put(&alone_root, ".git/info/exclude", "");
    let mut alone = open(&alone_root, &alone_data, TypeScript::default());
    alone.sweep().unwrap();
    let alone_projected = Reader::open(&alone_data)
        .unwrap()
        .read(|c| store::walk_inputs_for(c, "typescript"))
        .unwrap()
        .value
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&alone_projected).unwrap(),
        projected
    );
}

/// Review 166 F1: the TypeScript consumer reads its own projection, so a skipped config still counts as one the walk
/// could not read, through [Dispatch] as through the single extractor.
#[test]
fn ts_projection_keeps_skipped_configs() {
    for through_dispatch in [false, true] {
        let case = format!("p3_f1_skipped_{through_dispatch}");
        let base = tmp(&case);
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, "Cargo.toml", CARGO);
        put(&root, "src/lib.rs", "pub fn f() {}\n");
        put(
            &root,
            "tsconfig.json",
            r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
        );
        put(&root, "a.ts", "export function f() {}\n");
        put(&root, "src/main.ts", "import { f } from 'x';\nf();\n");
        put(&root, "src/tsconfig.json", "{}\0");
        let unresolved = |data: &Path| -> Vec<(String, Option<String>)> {
            Reader::open(data)
                .unwrap()
                .read(|c| {
                    let mut stmt = c.prepare(
                        "SELECT status, reason FROM edges WHERE site_path = 'src/main.ts' ORDER BY site_start",
                    )?;
                    let rows = stmt
                        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(rows)
                })
                .unwrap()
                .value
        };
        let rows = if through_dispatch {
            let mut ix = open(&root, &data, dispatch());
            ix.sweep().unwrap();
            drop(ix);
            unresolved(&data)
        } else {
            let mut ix = open(&root, &data, TypeScript::default());
            ix.sweep().unwrap();
            drop(ix);
            unresolved(&data)
        };
        assert!(
            rows.iter().all(|(s, _)| s == "unresolved"),
            "{case}: a skipped nearer tsconfig.json must keep the path alias unproven: {rows:?}"
        );
    }
}

/// The tree of the scan tests: a path alias that proves \x for 'main.ts', and a package whose manifest the scan reads.
fn scan_tree(
    case: &str,
) -> (
    Indexer<Dispatch>,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "Cargo.toml", CARGO);
    put(&root, "src/lib.rs", "pub fn f() {}\n");
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    put(&root, "node_modules/lib/package.json", r#"{"name":"lib"}"#);
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    (ix, base, root, data)
}

/// What the TypeScript partition reads of the scan of 'node_modules': an array of names (empty: known to declare none), 'null'
/// (unknown), or nothing; the Rust partition reads no scan at all.
fn scan_of(data: &Path, partition: &str) -> Option<serde_json::Value> {
    let text = Reader::open(data)
        .unwrap()
        .read(|c| store::walk_inputs_for(c, partition))
        .unwrap()
        .value
        .unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["packages"].get("node_modules").cloned()
}

fn resolve_after_rescan(ix: &mut Indexer<Dispatch>) {
    ix.packages_changed();
    ix.sweep().unwrap();
}

/// Review 178 F2: known-empty, unknown and healthy scans are three states, kept apart by the projection ('[]' is not
/// 'null') and by the edges that depend on them: a proven alias stays proven when no package declares the module, is
/// withdrawn while the scan is unknown, comes back when the scan is healthy again, and is withdrawn by a declaration.
#[test]
fn ts_projection_known_empty_vs_unknown_scan() {
    let (mut ix, base, root, data) = scan_tree("p3_f2_scan");
    let proven = |data: &Path| {
        ts_statuses(data)
            .iter()
            .all(|(s, r)| s == "resolved" && r.is_none())
    };
    let unproven = |data: &Path| {
        ts_statuses(data)
            .iter()
            .all(|(s, r)| s == "unresolved" && r.as_deref() == Some("cfg_unknown"))
    };
    // known empty
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::json!([])));
    assert_eq!(scan_of(&data, "rust"), None);
    assert!(proven(&data), "{:?}", ts_statuses(&data));
    // unknown: the manifest cannot be parsed
    put(&root, "node_modules/lib/package.json", "{\"name\": ");
    resolve_after_rescan(&mut ix);
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::Value::Null));
    assert_eq!(scan_of(&data, "rust"), None);
    assert!(unproven(&data), "{:?}", ts_statuses(&data));
    equals_full(&mut ix, &base, &root, &data, "unknown");
    // healthy again: known empty
    put(&root, "node_modules/lib/package.json", r#"{"name":"lib"}"#);
    resolve_after_rescan(&mut ix);
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::json!([])));
    assert!(proven(&data), "{:?}", ts_statuses(&data));
    equals_full(&mut ix, &base, &root, &data, "healthy again");
    // healthy with a declaration
    put(
        &root,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    resolve_after_rescan(&mut ix);
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::json!(["x"])));
    assert!(unproven(&data), "{:?}", ts_statuses(&data));
    equals_full(&mut ix, &base, &root, &data, "declared");
}

/// An update of an unrelated file keeps the last sweep's scan, 'null' stays 'null', and the next sweep after the repair
/// recovers the known-empty state with the proven alias.
#[test]
fn ts_projection_survives_update_and_sweep_recovery() {
    let (mut ix, base, root, data) = scan_tree("p3_f2_survive");
    put(&root, "node_modules/lib/package.json", "{\"name\": ");
    resolve_after_rescan(&mut ix);
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::Value::Null));
    let before = walk_inputs(&mut ix);
    put(&root, "src/lib.rs", "pub fn f() {}\npub fn g() {}\n");
    ix.update(&["src/lib.rs".into()]).unwrap();
    assert_eq!(walk_inputs(&mut ix), before);
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::Value::Null));
    assert!(
        ts_statuses(&data)
            .iter()
            .all(|(_, r)| r.as_deref() == Some("cfg_unknown")),
        "{:?}",
        ts_statuses(&data)
    );
    equals_full(
        &mut ix,
        &base,
        &root,
        &data,
        "unrelated update while unknown",
    );
    put(&root, "node_modules/lib/package.json", r#"{"name":"lib"}"#);
    resolve_after_rescan(&mut ix);
    assert_eq!(scan_of(&data, "typescript"), Some(serde_json::json!([])));
    assert!(
        ts_statuses(&data).iter().all(|(s, _)| s == "resolved"),
        "{:?}",
        ts_statuses(&data)
    );
    equals_full(&mut ix, &base, &root, &data, "recovered");
}

/// Review 166 F2: an ancestor 'node_modules' that declares an ambient module 'x' makes a path alias to './a.ts'
/// unproven: the scan runs when any partition asks for it.
fn ancestor_scenario<E: Extractor>(case: &str, make: impl Fn() -> E) {
    let base = tmp(case);
    let (parent, data) = (base.join("parent"), base.join("data"));
    let root = parent.join("root");
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    if case.contains("mixed") {
        put(&root, "Cargo.toml", CARGO);
        put(&root, "src/lib.rs", "pub fn r() {}\n");
    }
    let status = |data: &Path| -> Vec<(String, Option<String>)> {
        Reader::open(data)
            .unwrap()
            .read(|c| {
                let mut stmt = c.prepare(
                    "SELECT status, reason FROM edges WHERE site_path = 'main.ts' ORDER BY site_start",
                )?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .unwrap()
            .value
    };
    let mut ix = open(&root, &data, make());
    ix.sweep().unwrap();
    assert!(
        status(&data).iter().any(|(s, _)| s == "resolved"),
        "{case}: {:?}",
        status(&data)
    );
    // appearance
    put(
        &parent,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.packages_changed();
    ix.sweep().unwrap();
    assert!(
        status(&data)
            .iter()
            .all(|(s, r)| s == "unresolved" && r.as_deref() == Some("cfg_unknown")),
        "{case}: appearance: {:?}",
        status(&data)
    );
    // change: the file becomes a module, whose declaration of 'x' only augments
    put(
        &parent,
        "node_modules/lib/index.d.ts",
        "export {};\ndeclare module 'x' {}\n",
    );
    ix.packages_changed();
    ix.sweep().unwrap();
    assert!(
        status(&data).iter().any(|(s, _)| s == "resolved"),
        "{case}: change: {:?}",
        status(&data)
    );
    put(
        &parent,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.packages_changed();
    ix.sweep().unwrap();
    assert!(
        status(&data).iter().all(|(s, _)| s == "unresolved"),
        "{case}: again"
    );
    // removal
    std::fs::remove_dir_all(parent.join("node_modules")).unwrap();
    ix.packages_changed();
    ix.sweep().unwrap();
    assert!(
        status(&data).iter().any(|(s, _)| s == "resolved"),
        "{case}: removal: {:?}",
        status(&data)
    );
}

#[test]
fn ancestor_packages_through_dispatch() {
    ancestor_scenario("p3_f2_single", TypeScript::default);
    ancestor_scenario("p3_f2_dispatch_ts_only", || {
        Dispatch::new(vec![Box::new(TypeScript::default())])
    });
    ancestor_scenario("p3_f2_mixed_dispatch", dispatch);
    ancestor_scenario("p3_f2_mixed_both", || Both(Rust, TypeScript::default()));
    assert!(dispatch().ancestor_packages());
    assert!(Both(Rust, TypeScript::default()).ancestor_packages());
    assert!(!Dispatch::new(vec![Box::new(Rust), Box::new(Toy)]).ancestor_packages());
}

// ---- review 178 F1: a file of another partition changes which directories the index holds ----

const NODENEXT: &str = r#"{"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","paths":{"x":["./bucket/missing.ts","./a.ts"]}}}"#;

/// The tree of review 178 F1: a path alias whose first candidate lies in a directory only a Rust file holds.
fn bucket(
    case: &str,
    marker: &str,
) -> (
    Indexer<Dispatch>,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "tsconfig.json", NODENEXT);
    put(&root, "package.json", r#"{"type":"module"}"#);
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    if !marker.is_empty() {
        put(&root, marker, "pub fn marker() {}\n");
    }
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    (ix, base, root, data)
}

fn ts_statuses(data: &Path) -> Vec<(String, Option<String>)> {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let mut stmt = c.prepare(
                "SELECT status, reason FROM edges WHERE site_path = 'main.ts' ORDER BY site_start",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .unwrap()
        .value
}

/// Review 178 F1, under the owner's rule (review 181): the directory holds only a file of another partition, which says nothing
/// to TypeScript: the proof is the same whether the file is there or not, and no TypeScript site is re-resolved.
#[test]
fn f1_deleting_the_only_rust_file_of_a_directory_changes_no_typescript_proof() {
    let (mut ix, base, root, data) = bucket("p3_f1_delete", "bucket/marker.rs");
    let before = ts_statuses(&data);
    assert!(
        before
            .iter()
            .all(|(s, r)| s == "unresolved" && r.as_deref() == Some("cfg_unknown")),
        "{before:?}"
    );
    std::fs::remove_file(root.join("bucket/marker.rs")).unwrap();
    let report = ix.update(&["bucket/marker.rs".into()]).unwrap();
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "delete");
    assert_eq!(ts_statuses(&data), before);
}

#[test]
fn f1_adding_the_first_rust_file_of_a_directory_changes_no_typescript_proof() {
    let (mut ix, base, root, data) = bucket("p3_f1_add", "");
    let before = ts_statuses(&data);
    assert!(
        before
            .iter()
            .all(|(_, r)| r.as_deref() == Some("cfg_unknown")),
        "{before:?}"
    );
    put(&root, "bucket/marker.rs", "pub fn marker() {}\n");
    let report = ix.update(&["bucket/marker.rs".into()]).unwrap();
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{report:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "add");
    assert_eq!(ts_statuses(&data), before);
}

#[test]
fn f1_renames_across_directories_and_extensions_equal_a_full_build() {
    let (mut ix, base, root, data) = bucket("p3_f1_rename", "bucket/marker.rs");
    // out of the directory, into another one
    std::fs::create_dir_all(root.join("other")).unwrap();
    std::fs::rename(root.join("bucket/marker.rs"), root.join("other/marker.rs")).unwrap();
    ix.update(&["bucket/marker.rs".into(), "other/marker.rs".into()])
        .unwrap();
    equals_full(&mut ix, &base, &root, &data, "moved to another directory");
    // an extension change: Rust-owned to unowned, in the same directory, and back
    std::fs::rename(root.join("other/marker.rs"), root.join("other/marker.txt")).unwrap();
    ix.update(&["other/marker.rs".into(), "other/marker.txt".into()])
        .unwrap();
    equals_full(&mut ix, &base, &root, &data, "rs to txt");
    std::fs::rename(root.join("other/marker.txt"), root.join("bucket/marker.rs")).unwrap();
    ix.update(&["other/marker.txt".into(), "bucket/marker.rs".into()])
        .unwrap();
    equals_full(&mut ix, &base, &root, &data, "txt back into bucket as rs");
    // TypeScript to Rust: the directory keeps a file, its owner changes
    std::fs::rename(root.join("a.ts"), root.join("a.rs")).unwrap();
    ix.update(&["a.ts".into(), "a.rs".into()]).unwrap();
    equals_full(&mut ix, &base, &root, &data, "a.ts to a.rs");
    std::fs::rename(root.join("a.rs"), root.join("a.ts")).unwrap();
    ix.update(&["a.rs".into(), "a.ts".into()]).unwrap();
    equals_full(&mut ix, &base, &root, &data, "a.rs to a.ts");
}

#[test]
fn f1_a_deeper_directory_chain_and_a_nested_marker() {
    let (mut ix, base, root, data) = bucket("p3_f1_deep", "bucket/inner/deep/marker.rs");
    std::fs::remove_file(root.join("bucket/inner/deep/marker.rs")).unwrap();
    ix.update(&["bucket/inner/deep/marker.rs".into()]).unwrap();
    equals_full(&mut ix, &base, &root, &data, "deep delete");
    put(&root, "bucket/inner/marker.rs", "pub fn marker() {}\n");
    ix.update(&["bucket/inner/marker.rs".into()]).unwrap();
    equals_full(&mut ix, &base, &root, &data, "nested add");
}

#[test]
fn f1_a_rust_edit_that_keeps_every_directory_reaches_no_typescript_site() {
    let (mut ix, base, root, data) = bucket("p3_f1_keep", "bucket/marker.rs");
    put(&root, "bucket/second.rs", "pub fn second() {}\n");
    let added = ix.update(&["bucket/second.rs".into()]).unwrap();
    assert!(
        !added.resolved_by_partition.contains_key("typescript"),
        "{added:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "add beside");
    std::fs::remove_file(root.join("bucket/marker.rs")).unwrap();
    let removed = ix.update(&["bucket/marker.rs".into()]).unwrap();
    assert!(
        !removed.resolved_by_partition.contains_key("typescript"),
        "{removed:?}"
    );
    equals_full(&mut ix, &base, &root, &data, "delete beside");
}

// ---- review 181 F1: a path of another partition may exist, whatever the index holds of it ----

type Tree = (
    Indexer<Dispatch>,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
);

fn tree(case: &str, files: &[(&str, &str)]) -> Tree {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    for (path, text) in files {
        put(&root, path, text);
    }
    let mut ix = open(&root, &data, dispatch());
    ix.sweep().unwrap();
    (ix, base, root, data)
}

/// Writes (Some) or deletes (None) the files, reports them to an update and compares with a full build at once.
fn step(
    t: &mut Tree,
    label: &str,
    edits: &[(&str, Option<&str>)],
) -> provemap_engine::index::Report {
    let (ix, base, root, data) = t;
    let mut paths = vec![];
    for (path, text) in edits {
        match text {
            Some(text) => put(root, path, text),
            None => {
                std::fs::remove_file(root.join(path)).unwrap();
                // a directory the deletion empties goes with it
                let _ = std::fs::remove_dir(root.join(path).parent().unwrap());
            }
        }
        paths.push(path.to_string());
    }
    let report = ix.update(&paths).unwrap();
    equals_full(ix, base, root, data, label);
    report
}

/// A change of files of another partition only: the TypeScript answers stay as they were and no TypeScript site is re-resolved.
fn foreign_step(t: &mut Tree, label: &str, edits: &[(&str, Option<&str>)]) {
    let before = ts_statuses(&t.3);
    let report = step(t, label, edits);
    assert!(
        !report.resolved_by_partition.contains_key("typescript"),
        "{label}: {report:?}"
    );
    assert_eq!(ts_statuses(&t.3), before, "{label}");
}

const EXTENDS_BASE: &[(&str, &str)] = &[
    ("tsconfig.json", r#"{"extends":"./base.rs"}"#),
    (
        "base.rs.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    ),
    ("a.ts", "export function f() {}\n"),
    ("main.ts", "import { f } from 'x';\nf();\n"),
];

/// Review 181 F1: a Rust file whose name is the exact path an extends names shadows the readable JSON fallback; no directory
/// changes.
#[test]
fn f1b_a_rust_file_shadowing_an_extends_fallback() {
    let mut t = tree("p3_f1b_extends", EXTENDS_BASE);
    // an extends target that may be a file of another language is not read: unproven, with or without that file
    assert!(
        ts_statuses(&t.3)
            .iter()
            .all(|(s, r)| s == "unresolved" && r.as_deref() == Some("parse_error")),
        "{:?}",
        ts_statuses(&t.3)
    );
    foreign_step(
        &mut t,
        "base.rs added",
        &[("base.rs", Some("pub fn marker() {}\n"))],
    );
    foreign_step(
        &mut t,
        "base.rs edited",
        &[("base.rs", Some("pub fn other() {}\n"))],
    );
    foreign_step(&mut t, "base.rs removed", &[("base.rs", None)]);
}

#[test]
fn f1b_the_same_with_the_file_present_from_the_start() {
    let mut files = EXTENDS_BASE.to_vec();
    files.push(("base.rs", "pub fn marker() {}\n"));
    let mut t = tree("p3_f1b_start", &files);
    foreign_step(&mut t, "base.rs removed", &[("base.rs", None)]);
    foreign_step(
        &mut t,
        "base.rs added back",
        &[("base.rs", Some("pub fn marker() {}\n"))],
    );
}

/// Extension probing: a path alias whose first candidate names a Rust file, then a TypeScript file.
#[test]
fn f1b_a_path_alias_candidate_that_is_a_rust_file() {
    let mut t = tree(
        "p3_f1b_probe",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"x":["./c.rs","./a.ts"]}}}"#,
            ),
            ("a.ts", "export function f() {}\n"),
            ("main.ts", "import { f } from 'x';\nf();\n"),
        ],
    );
    // the candidate names a path another language owns: it may exist, so the later candidate is not proven
    assert!(
        ts_statuses(&t.3)
            .iter()
            .all(|(s, r)| s == "unresolved" && r.as_deref() == Some("cfg_unknown")),
        "{:?}",
        ts_statuses(&t.3)
    );
    foreign_step(&mut t, "c.rs added", &[("c.rs", Some("pub fn c() {}\n"))]);
    foreign_step(&mut t, "c.rs removed", &[("c.rs", None)]);
    foreign_step(
        &mut t,
        "c.rs added in a new directory",
        &[("sub/c.rs", Some("pub fn c() {}\n"))],
    );
}

/// File versus directory: a path the extends names is a directory of TypeScript files, then a Rust file.
#[test]
fn f1b_a_name_that_is_a_directory_then_a_rust_file() {
    let mut files = EXTENDS_BASE.to_vec();
    files[0] = ("tsconfig.json", r#"{"extends":"./cfg.rs"}"#);
    files[1] = (
        "cfg.rs.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    );
    files.push(("cfg.rs/inside.ts", "export const inside = 1;\n"));
    let mut t = tree("p3_f1b_kind", &files);
    step(&mut t, "directory removed", &[("cfg.rs/inside.ts", None)]);
    step(
        &mut t,
        "file of that name added",
        &[("cfg.rs", Some("pub fn cfg() {}\n"))],
    );
    step(&mut t, "file removed", &[("cfg.rs", None)]);
}

/// A directory of Rust files renamed: the alias candidate lies in the old and in the new name.
#[test]
fn f1b_a_directory_of_rust_files_renamed() {
    let mut t = tree(
        "p3_f1b_dirs",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","paths":{"x":["./old/missing.ts","./new/missing.ts","./a.ts"]}}}"#,
            ),
            ("package.json", r#"{"type":"module"}"#),
            ("a.ts", "export function f() {}\n"),
            ("main.ts", "import { f } from 'x';\nf();\n"),
            ("old/one.rs", "pub fn one() {}\n"),
            ("old/two.rs", "pub fn two() {}\n"),
        ],
    );
    foreign_step(
        &mut t,
        "directory renamed",
        &[
            ("old/one.rs", None),
            ("old/two.rs", None),
            ("new/one.rs", Some("pub fn one() {}\n")),
            ("new/two.rs", Some("pub fn two() {}\n")),
        ],
    );
    foreign_step(
        &mut t,
        "one file back",
        &[("old/one.rs", Some("pub fn one() {}\n"))],
    );
}

/// Windows spelling: a file that differs from the extends target only in case.
#[cfg(windows)]
#[test]
fn f1b_a_rust_file_that_differs_only_in_case() {
    let mut files = EXTENDS_BASE.to_vec();
    files[0] = ("tsconfig.json", r#"{"extends":"./Base.rs"}"#);
    let mut t = tree("p3_f1b_case", &files);
    foreign_step(
        &mut t,
        "base.rs added",
        &[("base.rs", Some("pub fn marker() {}\n"))],
    );
    foreign_step(&mut t, "base.rs removed", &[("base.rs", None)]);
    // BASE.RS is owned by no partition (ownership is by exact spelling): a file event for every partition
    step(
        &mut t,
        "BASE.RS added",
        &[("BASE.RS", Some("pub fn marker() {}\n"))],
    );
}

/// The other direction: a TypeScript file does not change what a Rust site reads.
#[test]
fn f1b_a_typescript_file_next_to_a_rust_module_path() {
    let mut t = tree(
        "p3_f1b_rust",
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", "mod util;\npub fn f() { util::g(); }\n"),
            ("src/util.rs", "pub fn g() {}\n"),
        ],
    );
    step(
        &mut t,
        "util.ts added",
        &[("src/util.ts", Some("export const g = 1;\n"))],
    );
    step(
        &mut t,
        "util/mod.ts added",
        &[("src/util/mod.ts", Some("export const h = 1;\n"))],
    );
    step(&mut t, "util.ts removed", &[("src/util.ts", None)]);
}

// ---- review 183 F5: a Dispatch and its members are freed when the indexer is dropped ----

/// The real TypeScript extractor with a counter that its drop increments; it holds no reference of its own to the Dispatch.
struct Counted(TypeScript, std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl provemap_engine::index::Extractor for Counted {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        self.0.language(path)
    }
    fn extract(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> provemap_engine::index::Extraction {
        self.0.extract(language, path, text)
    }
    fn reset_resolution_cache(&self) {
        self.0.reset_resolution_cache()
    }
    fn resolve(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
    ) -> provemap_engine::store::Result<provemap_engine::model::Edge> {
        self.0.resolve(conn, site)
    }
    fn resolve_in(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
        foreign: &provemap_engine::index::Foreign,
    ) -> provemap_engine::store::Result<provemap_engine::model::Edge> {
        self.0.resolve_in(conn, site, foreign)
    }
    fn importers(
        &self,
        conn: &rusqlite::Connection,
        changed: &[provemap_engine::index::SymbolChange],
        files: &[String],
    ) -> provemap_engine::store::Result<provemap_engine::index::Reach> {
        self.0.importers(conn, changed, files)
    }
    fn resolution_input(&self, path: &str) -> bool {
        self.0.resolution_input(path)
    }
    fn walk_input(&self, path: &str) -> bool {
        self.0.walk_input(path)
    }
    fn packages(
        &self,
        root: &Root,
        rel: &str,
        hidden: provemap_engine::discover::Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        self.0.packages(root, rel, hidden)
    }
    fn ancestor_packages(&self) -> bool {
        self.0.ancestor_packages()
    }
    fn path_dependents(
        &self,
        conn: &rusqlite::Connection,
        changed: &[provemap_engine::index::SymbolChange],
        files: &[String],
    ) -> provemap_engine::store::Result<provemap_engine::index::Reach> {
        self.0.path_dependents(conn, changed, files)
    }
}

/// An indexer that has resolved a TypeScript site holds the resolver's cache (with the module file system and its ownership
/// predicate); dropping the indexer must free the members, so that opening mixed indexers over and over does not accumulate them.
#[test]
fn dropping_a_dispatch_frees_its_members_after_a_typescript_site_resolved() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let members = |count: &Arc<AtomicUsize>| -> Dispatch {
        Dispatch::new(vec![
            Box::new(Rust),
            Box::new(Counted(TypeScript::default(), count.clone())),
        ])
    };
    // control: nothing resolved, nothing cached
    let count = Arc::new(AtomicUsize::new(0));
    drop(members(&count));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    // the resolver's cache is populated
    let count = Arc::new(AtomicUsize::new(0));
    let base = tmp("p3_f5_drop");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "main.ts", "function g() {}\ng();\n");
    let mut ix = open(&root, &data, members(&count));
    let report = ix.sweep().unwrap();
    assert!(report.resolved > 0, "{report:?}");
    assert_eq!(count.load(Ordering::SeqCst), 0);
    drop(ix);
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "the TypeScript member outlived its indexer"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// what answers stand on (change 0003, step 1b): file roles, target forms, locals

fn graph(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let base = tmp(name);
    let (root, data) = (base.join("root"), base.join("data"));
    for (path, text) in files {
        put(&root, path, text);
    }
    common::indexer_with(&root, &data, provemap_engine::markdown::mixed())
        .sweep()
        .unwrap();
    data
}

fn ask(data: &Path, tool: &str, args: Value) -> Value {
    let page = Reader::open(data)
        .unwrap()
        .read(|c| provemap_engine::query::page(c, tool, &args, 0, 50))
        .unwrap();
    page.value
}

fn paths(answer: &Value) -> Vec<&str> {
    let items = answer["items"].as_array().unwrap();
    items.iter().map(|i| i["path"].as_str().unwrap()).collect()
}

#[test]
fn explore_orders_by_role_and_status_counts_roles() {
    // every definition is a method, so all match by name alike and only the role orders them
    let method = "pub struct S;\nimpl S {\n    pub fn parse(&self) {}\n}\n";
    let checks = "mod z;\n#[cfg(all(test, windows))]\nmod checks {\n    pub struct S;\n    impl S {\n        pub fn parse(&self) {}\n    }\n}\n";
    let data = graph(
        "roles_order",
        &[
            ("src/z.rs", method),
            ("src/lib.rs", checks),
            ("tests/a.rs", method),
            ("tests/fixtures/f.rs", method),
            (
                "a.ts",
                "// @generated\nexport class S {\n    parse() {}\n}\n",
            ),
            ("docs.md", "# Guide\n\n## parse\n"),
            ("notes.json", "{}\n"),
        ],
    );
    let answer = ask(&data, "explore", json!({"query": "parse"}));
    assert_eq!(
        paths(&answer),
        [
            "src/z.rs",
            "docs.md",
            "src/lib.rs",
            "tests/a.rs",
            "a.ts",
            "tests/fixtures/f.rs",
        ]
    );
    let status = ask(&data, "status", json!({}));
    assert_eq!(
        status["roles"],
        json!({
            "markdown": {"document": 1},
            "rust": {"code": 2, "fixture": 1, "test": 1},
            "typescript": {"data": 1, "generated": 1},
        })
    );
}

#[test]
fn full_name_matches_are_one_rank_ordered_by_role() {
    let top = "export function parse() {}\n";
    let data = graph(
        "full_name_order",
        &[
            (
                "src/z.rs",
                "pub struct S;\nimpl S {\n    pub fn parse(&self) {}\n}\n",
            ),
            ("src/top.ts", top),
            ("src/render.ts", "export function render() {}\n"),
            ("src/use.ts", "import { parse } from \"./top\";\n"),
            (
                "tests/a.ts",
                "import { render as parse } from \"../src/render\";\n",
            ),
            ("tests/b.ts", top),
            ("docs.md", "# parse\n"),
            ("src/longer.ts", "export function parser() {}\n"),
        ],
    );
    let answer = ask(&data, "explore", json!({"query": "parse"}));
    // definitions before bindings, then code, documents and tests, then the exact qualified name before the others
    assert_eq!(
        paths(&answer),
        [
            "src/top.ts",
            "src/render.ts",
            "src/z.rs",
            "docs.md",
            "tests/b.ts",
            "src/use.ts",
            "tests/a.ts",
            "src/longer.ts",
        ]
    );
}

#[test]
fn only_what_every_build_without_tests_leaves_out_is_a_test_range() {
    // the file, what it holds and whether that is test code
    let forms = [
        ("outer", "#[cfg(test)]\nmod m {}\n", true),
        ("all", "#[cfg(all(unix, test))]\nmod m {}\n", true),
        ("inner", "mod m {\n    #![cfg(test)]\n}\n", true),
        ("file", "#![cfg(test)]\npub fn f() {}\n", true),
        (
            "beside",
            "#[cfg_attr(feature = \"x\", cfg(test))]\n#[cfg(test)]\nmod m {}\n",
            true,
        ),
        (
            "any",
            "#[cfg(any(test, feature = \"x\"))]\nmod m {}\n",
            false,
        ),
        ("not", "#[cfg(not(test))]\nmod m {}\n", false),
        // the module is there without the condition of the `cfg_attr`
        (
            "feature",
            "#[cfg_attr(feature = \"x\", cfg(test))]\nmod m {}\n",
            false,
        ),
        (
            "when_test",
            "#[cfg_attr(test, cfg(test))]\nmod m {}\n",
            false,
        ),
        (
            "debug",
            "#[cfg_attr(debug_assertions, cfg(test))]\nmod m {}\n",
            false,
        ),
        (
            "nested",
            "#[cfg_attr(feature = \"x\", cfg_attr(test, cfg(test)))]\nmod m {}\n",
            false,
        ),
        (
            "nested_in_test",
            "#[cfg_attr(test, cfg_attr(feature = \"x\", cfg(test)))]\nmod m {}\n",
            false,
        ),
        (
            "listed",
            "#[cfg_attr(feature = \"x\", allow(unused), cfg(all(test)))]\nmod m {}\n",
            false,
        ),
        (
            "inner_cfg_attr",
            "mod m {\n    #![cfg_attr(feature = \"x\", cfg(test))]\n}\n",
            false,
        ),
        (
            "file_cfg_attr",
            "#![cfg_attr(feature = \"x\", cfg(test))]\npub fn f() {}\n",
            false,
        ),
    ];
    let files: Vec<_> = forms
        .iter()
        .map(|(name, text, _)| (format!("src/{name}.rs"), *text))
        .collect();
    let files: Vec<_> = files.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    let data = graph("test_ranges", &files);
    let marked: Vec<String> = Reader::open(&data)
        .unwrap()
        .read(|c| {
            let sql = "SELECT path FROM files WHERE test_spans <> '[]' ORDER BY path";
            let mut st = c.prepare(sql)?;
            Ok(st
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap()
        .value;
    let mut expected: Vec<String> = forms
        .iter()
        .filter(|form| form.2)
        .map(|form| format!("src/{}.rs", form.0))
        .collect();
    expected.sort();
    assert_eq!(marked, expected);
}

#[test]
fn explore_lists_whatever_an_alias_stands_for() {
    let data = graph(
        "alias_kinds",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"allowArbitraryExtensions":true}}"#,
            ),
            (
                "web/m.ts",
                "export function f() {}\nexport namespace N { export const c = 1; }\nexport enum E { A }\nexport class C { static s() {} }\n",
            ),
            ("web/types.d.ts", "export declare function v(): void;\n"),
            ("web/notes.md", "# Title\n"),
            (
                "web/notes.d.md.ts",
                "declare const page: number;\nexport default page;\n",
            ),
            (
                "web/app.ts",
                "import * as space from './m';\nimport req = require('./m');\nimport * as typed from './types';\nimport { f as named, N as grouped, E as listed, C as built } from './m';\nimport member = listed.A;\nimport inner = grouped.c;\nimport fixed = built.s;\nimport words from './notes.md';\nimport * as outside from 'package';\n",
            ),
            (
                "src/lib.rs",
                "pub mod m;\nmod inline { pub mod deeper {} }\nuse crate::m as whole_file;\nuse crate::inline as block;\nuse self::inline::deeper as below;\nuse m::Kind::One as variant;\nuse m::run as function;\nuse m::Item as structure;\nuse crate as top;\nuse other_crate::thing as foreign;\n",
            ),
            (
                "src/m.rs",
                "pub enum Kind { One }\npub struct Item;\npub fn run() {}\n",
            ),
        ],
    );
    // every kind of thing an alias stands for; the last three stand for nothing, and the binding is the answer
    for (alias, kind) in [
        ("space", "module"),
        ("req", "module"),
        ("typed", "module"),
        ("named", "function"),
        ("grouped", "namespace"),
        ("listed", "enum"),
        ("built", "class"),
        ("member", "enum_member"),
        ("inner", "variable"),
        ("fixed", "method"),
        ("words", "variable"),
        ("whole_file", "mod"),
        ("block", "mod"),
        ("below", "mod"),
        ("variant", "variant"),
        ("function", "fn"),
        ("structure", "struct"),
        ("outside", "import"),
        ("top", "use"),
        ("foreign", "use"),
    ] {
        let relations = ask(&data, "relations", json!({"target": alias}));
        let key = &relations["target_resolution"]["key"];
        assert_eq!(key["kind"], kind, "{alias}: {relations}");
        let explore = ask(&data, "explore", json!({"query": alias}));
        let listed = explore["items"].as_array().unwrap();
        assert!(
            listed.iter().any(|i| i["key"] == *key),
            "{alias}: {explore}"
        );
    }
}

const FORMS: [(&str, &str); 6] = [
    (
        "src/lib.rs",
        "mod shape;\nuse shape::Circle as Round;\npub fn run() -> u32 {\n    Round::new().area()\n}\n",
    ),
    (
        "src/shape.rs",
        "pub struct Circle;\nimpl Circle {\n    pub fn new() -> Circle {\n        Circle\n    }\n    pub fn area(&self) -> u32 {\n        1\n    }\n}\n",
    ),
    (
        "web/a.ts",
        "export class Store {\n    save() {}\n    keep() {}\n}\nexport function load() {}\n",
    ),
    (
        "web/b.ts",
        "import { load as fetchAll } from \"./a\";\nimport { load } from \"./a\";\nexport function go() {\n    fetchAll();\n    load();\n}\n",
    ),
    ("web/c.ts", "export class Other {\n    keep() {}\n}\n"),
    // a binding whose qualified name is dotted
    (
        "web/d.ts",
        "import * as a from \"./a\";\nexport namespace Wrap {\n    export import again = a.load;\n}\n",
    ),
];

fn found(data: &Path, target: &str) -> String {
    let answer = ask(data, "relations", json!({"target": target}));
    let r = &answer["target_resolution"];
    let key = |k: &Value| {
        format!(
            "{} {}",
            k["path"].as_str().unwrap(),
            k["qualified_name"].as_str().unwrap()
        )
    };
    match r["status"].as_str().unwrap() {
        "resolved" => key(&r["key"]),
        "ambiguous" => {
            let all: Vec<_> = r["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .map(key)
                .collect();
            all.join(", ")
        }
        other => other.to_string(),
    }
}

#[test]
fn any_reasonable_form_of_a_target_reaches_the_definition() {
    let data = graph("target_forms", &FORMS);
    let forms = [
        ("save", "web/a.ts Store.save"),
        ("save()", "web/a.ts Store.save"),
        ("Store.save", "web/a.ts Store.save"),
        ("Store::save", "web/a.ts Store.save"),
        ("a.ts:save", "web/a.ts Store.save"),
        ("web/a.ts:Store.save()", "web/a.ts Store.save"),
        ("Circle::area", "src/shape.rs shape::Circle::area"),
        ("Circle.area", "src/shape.rs shape::Circle::area"),
        ("shape.rs:area", "src/shape.rs shape::Circle::area"),
        ("area()", "src/shape.rs shape::Circle::area"),
        // an import alias stands for the definition, and so does an import of the same name
        ("fetchAll", "web/a.ts load"),
        ("load", "web/a.ts load"),
        ("Round", "src/shape.rs shape::Circle"),
        // the alias in every other form a target takes
        ("web/b.ts:fetchAll", "web/a.ts load"),
        ("web/b.ts:fetchAll()", "web/a.ts load"),
        ("b.ts:fetchAll", "web/a.ts load"),
        ("web\\b.ts:fetchAll", "web/a.ts load"),
        ("WEB/B.TS:fetchAll", "web/a.ts load"),
        ("Wrap.again", "web/a.ts load"),
        ("Wrap::again", "web/a.ts load"),
        ("Wrap.again()", "web/a.ts load"),
        ("d.ts:again", "web/a.ts load"),
        ("d.ts:Wrap.again", "web/a.ts load"),
        // and only inside the file it names
        ("c.ts:fetchAll", "not_found"),
        // several are listed, never one chosen
        ("keep", "web/a.ts Store.keep, web/c.ts Other.keep"),
        ("nothing::here", "not_found"),
    ];
    for (target, expected) in forms {
        assert_eq!(found(&data, target), expected, "{target}");
        // `explore` of the same text lists every definition `relations` reaches by it
        let answer = ask(&data, "explore", json!({"query": target}));
        let listed: Vec<_> = answer["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                format!(
                    "{} {}",
                    i["path"].as_str().unwrap(),
                    i["qualified_name"].as_str().unwrap()
                )
            })
            .collect();
        if expected == "not_found" {
            assert!(
                !listed.contains(&"web/a.ts load".into()),
                "{target}: {answer}"
            );
        } else {
            for definition in expected.split(", ") {
                assert!(listed.contains(&definition.into()), "{target}: {answer}");
            }
        }
    }
    for (query, path, name) in [
        ("Circle::area", "src/shape.rs", "area"),
        ("Circle.area", "src/shape.rs", "area"),
        ("area()", "src/shape.rs", "area"),
        ("shape.rs:area", "src/shape.rs", "area"),
        ("fetchAll", "web/a.ts", "load"),
        ("Round", "src/shape.rs", "Circle"),
        ("load", "web/a.ts", "load"),
        ("web/b.ts:fetchAll", "web/a.ts", "load"),
        ("Wrap.again", "web/a.ts", "load"),
    ] {
        let answer = ask(&data, "explore", json!({"query": query}));
        let first = &answer["items"][0];
        assert_eq!(
            (first["path"].as_str(), first["name"].as_str()),
            (Some(path), Some(name)),
            "{query}: {answer}"
        );
    }
}

#[test]
fn an_alias_stands_for_the_target_of_its_own_site() {
    let data = graph(
        "alias_own_site",
        &[
            (
                "m.ts",
                "function impl() {}\nexport { impl as a };\nexport default function main() {}\n",
            ),
            ("app.ts", "import a, { a as x } from './m';\na();\nx();\n"),
            (
                "ns.ts",
                "import dflt, * as space from './m';\nimport { a as beside } from './m';\n",
            ),
            ("eq.ts", "function eqfn() {}\nexport = eqfn;\n"),
            (
                "req.ts",
                "import req = require('./eq');\nimport { a as other } from './m';\n",
            ),
            (
                "cfg.ts",
                "export default class Config {\n    static default = new Config();\n    get() {\n        return Config.default;\n    }\n}\n",
            ),
            (
                "anon.ts",
                "import Config from './cfg';\nexport default class {\n    get() {\n        return Config.default;\n    }\n}\n",
            ),
            (
                "asdef.ts",
                "function chosen() {}\nexport { chosen as default };\n",
            ),
            (
                "src/lib.rs",
                "mod m;\nuse m::{one, two as second};\nuse m::deep::{self};\nuse m::deep::deep as inner;\nuse m::deep::{self as module};\n",
            ),
            (
                "src/m.rs",
                "pub mod deep {\n    pub fn deep() {}\n}\npub fn one() {}\npub fn two() {}\n",
            ),
        ],
    );
    for (target, expected) in [
        ("app.ts:a", "m.ts main"),
        ("app.ts:x", "m.ts impl"),
        ("a", "m.ts impl, m.ts main"),
        ("x", "m.ts impl"),
        ("ns.ts:dflt", "m.ts main"),
        ("ns.ts:space", "m.ts m.ts"),
        ("space", "m.ts m.ts"),
        ("ns.ts:beside", "m.ts impl"),
        ("req.ts:req", "eq.ts eqfn"),
        ("req", "eq.ts eqfn"),
        ("req.ts:other", "m.ts impl"),
        // the declared item itself, not a name its body mentions
        ("m.ts:default", "m.ts main"),
        ("cfg.ts:default", "cfg.ts Config, cfg.ts Config.default"),
        // an anonymous default declares nothing to stand for
        ("anon.ts:default", "anon.ts default"),
        ("asdef.ts:default", "asdef.ts chosen"),
        (
            "default",
            "asdef.ts chosen, cfg.ts Config, cfg.ts Config.default, m.ts main, anon.ts default",
        ),
        ("lib.rs:one", "src/m.rs m::one"),
        ("lib.rs:second", "src/m.rs m::two"),
        ("lib.rs:deep", "src/m.rs m::deep"),
        ("lib.rs:inner", "src/m.rs m::deep::deep"),
        ("inner", "src/m.rs m::deep::deep"),
        // `{self as name}` has no reference of its own, so it stays a binding
        ("lib.rs:module", "src/lib.rs module"),
    ] {
        assert_eq!(found(&data, target), expected, "{target}");
    }
}

#[test]
fn a_bare_name_lists_every_definition_of_it() {
    let data = graph(
        "bare_name",
        &[
            ("n.ts", "export function core() {}\n"),
            ("svc.ts", "export class Svc {\n    core() {}\n}\n"),
            ("tests/t.ts", "export function core() {}\n"),
            (
                "use.ts",
                "import { core as kernel } from './n';\nexport function solo() {\n    kernel();\n}\n",
            ),
        ],
    );
    // the exact qualified names first, then by role
    let all = "n.ts core, tests/t.ts core, svc.ts Svc.core";
    for (target, expected) in [
        ("core", all),
        ("core()", all),
        ("Svc.core", "svc.ts Svc.core"),
        ("solo", "use.ts solo"),
        ("kernel", "n.ts core"),
    ] {
        assert_eq!(found(&data, target), expected, "{target}");
    }
}

#[test]
fn an_import_that_repeats_a_declared_name_stands_for_its_definition() {
    let data = graph(
        "repeated_name",
        &[
            (
                "lib.ts",
                "export function thing() {}\nexport function helper() {}\nexport function other() {}\nexport function both() {}\n",
            ),
            ("a.ts", "import { thing } from './lib';\nthing();\n"),
            (
                "b.ts",
                "import { thing } from './lib';\nimport { other as helper } from './lib';\nthing();\nhelper();\n",
            ),
            ("c.ts", "import { both } from './lib';\n"),
            ("d.ts", "import { both } from 'elsewhere';\n"),
            ("Cargo.toml", "[package]\nname = \"app\"\n"),
            ("src/lib.rs", "pub fn run() {}\n"),
            ("src/main.rs", "use app::run;\nfn main() {\n    run();\n}\n"),
        ],
    );
    for (target, expected) in [
        ("thing", "lib.ts thing"),
        // the import of `other` under this name is a definition of the name too
        ("helper", "lib.ts helper, lib.ts other"),
        // only the import without a proven definition is listed as itself
        ("both", "lib.ts both, d.ts both"),
        ("run", "src/lib.rs run"),
    ] {
        assert_eq!(found(&data, target), expected, "{target}");
    }
    let answer = ask(
        &data,
        "relations",
        json!({"target": "thing", "direction": "in", "kinds": ["calls"]}),
    );
    assert_eq!(answer["edges"].as_array().unwrap().len(), 2, "{answer}");
}

#[test]
fn an_alias_the_resolver_cannot_choose_keeps_a_name_ambiguous() {
    let data = graph(
        "unchosen_alias",
        &[
            ("Cargo.toml", "[package]\nname = \"app\"\n"),
            (
                "src/lib.rs",
                "pub fn alone() {}\npub mod a;\npub mod d;\npub mod e;\n",
            ),
            (
                "src/a.rs",
                "#[cfg(unix)]\npub fn other() {}\n#[cfg(windows)]\npub fn other() {}\n",
            ),
            (
                "src/d.rs",
                "use crate::a::other as alone;\npub fn go() {\n    alone();\n}\n",
            ),
            // leads nowhere in the repository, so it stays left out
            ("src/e.rs", "use other_crate::alone;\n"),
        ],
    );
    assert_eq!(found(&data, "alone"), "src/lib.rs alone, src/d.rs d::alone");
}

#[test]
fn a_renamed_self_of_a_module_of_the_repository_keeps_a_name_ambiguous() {
    let data = graph(
        "renamed_self",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "pub fn b() {}\npub fn deep() {}\npub fn twin() {}\npub fn up() {}\npub fn root() {}\npub fn outside() {}\npub fn here() {}\npub fn same() {}\npub fn starred() {}\npub fn sibling() {}\npub mod a;\npub mod d;\n",
            ),
            (
                "src/a.rs",
                // the resolver sees neither `inner::a`, which the macro makes
                "pub mod inner {\n    macro_rules! mk {\n        () => {\n            pub fn a() {}\n            pub mod a {}\n        };\n    }\n    mk!();\n}\n#[cfg(unix)]\npub mod t {}\n#[cfg(windows)]\npub mod t {}\n",
            ),
            (
                "src/d.rs",
                // an unrenamed `{self}` is found by the module's own name; `other_crate` leads nowhere in the repository
                "use crate::a::{self};\nuse crate::a::{self as b};\nuse crate::{a::{inner::{self as deep}}};\nuse crate::a::t::{self as twin};\nuse crate::{self as root};\nuse other_crate::{self as outside};\npub mod k {\n    use super::{self as up};\n}\nuse self::{self as here};\nuse crate::a::{inner::a, self as same};\nuse crate::a::{\n    inner::a::*, // another `a` before the new name\n    self as starred,\n};\nuse crate::a::{inner::a::{self}, /* `inner::a::` is no member */ self as sibling};\n",
            ),
        ],
    );
    for (name, expected) in [
        ("b", "src/lib.rs b, src/d.rs d::b"),
        ("deep", "src/lib.rs deep, src/d.rs d::deep"),
        ("twin", "src/lib.rs twin, src/d.rs d::twin"),
        ("up", "src/lib.rs up, src/d.rs d::k::up"),
        ("root", "src/lib.rs root, src/d.rs d::root"),
        ("outside", "src/lib.rs outside"),
        ("same", "src/lib.rs same, src/d.rs d::same"),
        ("starred", "src/lib.rs starred, src/d.rs d::starred"),
        ("here", "src/lib.rs here, src/d.rs d::here"),
        ("sibling", "src/lib.rs sibling, src/d.rs d::sibling"),
        ("a", "src/lib.rs a"),
    ] {
        assert_eq!(found(&data, name), expected, "{name}");
    }
}

#[test]
fn a_name_that_stands_for_hundreds_of_definitions_is_still_explored() {
    let modules: Vec<_> = (0..520)
        .flat_map(|i| {
            [
                (
                    format!("m{i}.ts"),
                    format!("export default function f{i}() {{}}\n"),
                ),
                (format!("u{i}.ts"), format!("import thing from './m{i}';\n")),
            ]
        })
        .collect();
    let files: Vec<_> = modules
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let data = graph("many_aliases", &files);
    let answer = ask(&data, "explore", json!({"query": "thing"}));
    assert_eq!(answer["items"][0]["name"], "f0", "{answer}");
}

#[test]
fn locals_and_parameters_are_answered_only_by_position() {
    let data = graph(
        "locals",
        &[
            (
                "l.ts",
                "export const shared = 1;\nexport class Box {\n    constructor(private width: number) {\n        const scratch = width;\n    }\n}\nexport function take<Kind>(arg: number) {\n    const inner = arg + shared;\n    return inner;\n}\nif (shared) {\n    const blocked = 2;\n}\n",
            ),
            (
                "src/lib.rs",
                "pub fn f(param: u32) -> u32 {\n    let local = param;\n    local\n}\n",
            ),
        ],
    );
    for name in [
        "inner", "arg", "scratch", "blocked", "Kind", "param", "local",
    ] {
        let answer = ask(&data, "explore", json!({"query": name}));
        assert_eq!(answer["items"], json!([]), "{name}");
        assert_eq!(found(&data, name), "not_found", "{name}");
    }
    assert_eq!(found(&data, "shared"), "l.ts shared");
    let answer = ask(&data, "explore", json!({"query": "width"}));
    let kinds: Vec<_> = answer["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["parameter"], "a parameter property is a member");

    let targets = |target: Value| -> Vec<String> {
        let answer = ask(
            &data,
            "relations",
            json!({"target": target, "direction": "out"}),
        );
        let edges = answer["edges"].as_array().unwrap();
        let mut names: Vec<_> = edges
            .iter()
            .filter_map(|e| e["to"]["key"]["qualified_name"].as_str())
            .map(String::from)
            .collect();
        names.sort();
        names.dedup();
        names
    };
    assert_eq!(targets(json!("take")), ["shared"]);
    assert_eq!(targets(json!("f")), Vec::<String>::new());
    let answer = ask(&data, "explore", json!({"query": "f"}));
    assert_eq!(
        answer["items"][0]["edge_counts"]["resolved"],
        json!(0),
        "{answer}"
    );
    // asked by position, they are there, and their keys can be followed
    assert!(targets(json!("l.ts")).contains(&"take.arg".to_string()));
    let file = ask(
        &data,
        "relations",
        json!({"target": "src/lib.rs", "direction": "out"}),
    );
    let edges = file["edges"].as_array().unwrap();
    let key = edges
        .iter()
        .map(|e| e["to"]["key"].clone())
        .find(|k| k["kind"] == json!("local"))
        .unwrap();
    let users = ask(
        &data,
        "relations",
        json!({"target": key, "direction": "in"}),
    );
    assert!(!users["edges"].as_array().unwrap().is_empty(), "{users}");
    // the key of a line, as an answer about `path:line` returns it, asks about the same place
    let span = Reader::open(&data)
        .unwrap()
        .read(|c| provemap_engine::store::line_span(c, "src/lib.rs", 3))
        .unwrap()
        .value;
    let of_line = |target: Value| {
        ask(
            &data,
            "relations",
            json!({"target": target, "direction": "out", "line_span": span}),
        )
    };
    let by_text = of_line(json!("src/lib.rs:3"));
    assert_eq!(
        by_text["edges"][0]["to"]["key"]["qualified_name"],
        "f::local"
    );
    let by_key = of_line(by_text["target_resolution"]["key"].clone());
    assert_eq!(by_key["edges"], by_text["edges"], "{by_key}");
}
