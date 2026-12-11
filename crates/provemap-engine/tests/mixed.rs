//! Cross-language negatives (design 2.2, spec B2): two languages in one graph never read each other's rows. A test-local
//! composite extractor ('Both') lets two languages be indexed together before the product's dispatch exists. Every case
//! builds the mixed graph and each language's graph alone (only that language's files) and asserts that each site gets the
//! same edge in both, and that every target of an edge belongs to the site's own language.

mod common;

use common::{put, tmp};
use provemap_engine::confine::Root;
use provemap_engine::discover::Hidden;
use provemap_engine::index::{Extraction, Extractor, Indexer, Reach, SiteRow, SymbolChange};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, Writer};
use provemap_engine::toy::Toy;
use provemap_engine::typescript::TypeScript;
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::Path;

/// The first member that claims a path owns it; extraction and resolution go to the owner of the (site) path.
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
        match self.0.packages(root, rel, hidden)? {
            Some(v) => Ok(Some(v)),
            None => self.1.packages(root, rel, hidden),
        }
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

/// A second test language with the toy's kind names: '.toy2' files, 'def NAME' and 'use NAME', resolved by name among its
/// own definitions only (the way a correct resolver of a second language reads the graph).
struct Toy2;

impl Extractor for Toy2 {
    fn name(&self) -> &'static str {
        "toy2"
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        path.ends_with(".toy2").then_some("toy2")
    }
    fn extract(&self, _language: &str, path: &str, text: &str) -> Extraction {
        Toy.extract("toy", path, text)
    }
    fn resolve(
        &self,
        conn: &Connection,
        site: &SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        use provemap_engine::model::{Edge, EdgeKind, Reason, Status, SymbolKey};
        let mut stmt = conn.prepare(
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE kind = 'toy_def' AND name = ?1 AND language = 'toy2'
             ORDER BY path, item_start, ordinal",
        )?;
        let targets: Vec<SymbolKey> = stmt
            .query_map([&site.name], |r| {
                Ok(SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let (status, reason, targets) = match targets.len() {
            0 => (Status::Unresolved, Some(Reason::NoSuchTarget), vec![]),
            1 => (Status::Resolved, None, targets),
            _ => (Status::Candidate, None, targets),
        };
        Ok(Edge {
            site: site.key.clone(),
            kind: EdgeKind::References,
            status,
            reason,
            decider: "toy2.name".into(),
            count: None,
            targets,
        })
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
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for (at, _) in text
            .match_indices("FROM symbols")
            .chain(text.match_indices("FROM sites"))
            .chain(text.match_indices("JOIN symbols"))
            .chain(text.match_indices("JOIN sites"))
        {
            // the string literal around the match, to its closing quote
            let start = text[..at].rfind('"').map_or(0, |i| i);
            let mut end = at;
            let bytes = text.as_bytes();
            while end < bytes.len() && !(bytes[end] == b'"' && bytes[end - 1] != b'\\') {
                end += 1;
            }
            let literal = &text[start..end];
            seen += 1;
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
