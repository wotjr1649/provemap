//! Tier 1 JavaScript (docs/changes/0002-multilang/tier1-adapter.md §3, row `javascript`): the adapter on the owner fork of tree-sitter-javascript v6.1.0 through the
//! shared static-query adapter. Tests of the ownership transition are in javascript_transition.rs; the conformance rows of the fixture in
//! conformance_rows, _seeded and _matrix.

mod common;

use common::{indexer_with, put, tmp};
use provemap_engine::index::{Dispatch, Extraction, Extractor, SiteRow};
use provemap_engine::markdown::mixed;
use provemap_engine::model::{Edge, EdgeKind, Site, Span, Status, SymbolKey};
use provemap_engine::query::page;
use provemap_engine::store::{self, Reader, StoreError};
use provemap_engine::tier1::{self, javascript};
use rusqlite::{Connection, types::Value as Sql};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn install(fixture: &str, root: &Path) {
    fn walk(from: &Path, to: &Path, rel: &str) {
        for e in std::fs::read_dir(from.join(rel)).unwrap() {
            let name = e.unwrap().file_name().to_string_lossy().to_string();
            if rel.is_empty() && ["parse", "cases.json", "mutations.json"].contains(&name.as_str())
            {
                continue;
            }
            let r = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if from.join(&r).is_dir() {
                walk(from, to, &r);
            } else {
                put(to, &r, std::fs::read(from.join(&r)).unwrap());
            }
        }
    }
    walk(&crate_dir().join("tests/fixtures").join(fixture), root, "");
}

/// A mixed graph (the product's dispatch) over the files, built by one sweep.
fn build(name: &str, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
    let base = tmp(&format!("tier1_js/{name}"));
    let (root, data) = (base.join("root"), base.join("data"));
    for (p, t) in files {
        put(&root, p, t);
    }
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    drop(ix);
    (root, data)
}

fn rows(data: &Path, sql: &str) -> Vec<Vec<String>> {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let mut s = c.prepare(sql)?;
            let n = s.column_count();
            let out = s
                .query_map([], |r| {
                    (0..n)
                        .map(|i| {
                            Ok(match r.get::<_, Sql>(i)? {
                                Sql::Null => "NULL".to_string(),
                                Sql::Integer(v) => v.to_string(),
                                Sql::Real(v) => v.to_string(),
                                Sql::Text(v) => v,
                                Sql::Blob(_) => "<blob>".into(),
                            })
                        })
                        .collect()
                })?
                .collect::<rusqlite::Result<Vec<Vec<String>>>>()?;
            Ok(out)
        })
        .unwrap()
        .value
}

/// start|kind|status|reason|decider|count|targets for the edges of one file's sites, in source order.
fn edges_of(data: &Path, path: &str) -> Vec<String> {
    rows(
        data,
        &format!(
            "SELECT e.site_start, e.site_kind, e.status, e.reason, e.decider, e.count,
             (SELECT group_concat(t.path || ':' || t.qualified_name, ' | ') FROM
                (SELECT * FROM edge_targets x WHERE x.site_path = e.site_path AND x.site_start = e.site_start AND x.site_end = e.site_end
                 AND x.site_kind = e.site_kind ORDER BY x.path, x.qualified_name) t)
             FROM edges e WHERE e.site_path = '{path}' ORDER BY e.site_start, e.site_kind"
        ),
    )
    .into_iter()
    .map(|r| r.join("|"))
    .collect()
}

fn ask(data: &Path, tool: &str, args: Value) -> Value {
    Reader::open(data)
        .unwrap()
        .read(|c| page(c, tool, &args, 0, 50))
        .unwrap()
        .value
}

fn count(data: &Path, sql: &str) -> i64 {
    rows(data, sql)[0][0].parse().unwrap()
}

fn extract(path: &str, text: &str) -> (Vec<provemap_engine::model::Symbol>, Vec<Site>) {
    javascript::extractor()
        .extract("javascript", path, text)
        .unwrap()
}

fn kinds_and_names(syms: &[provemap_engine::model::Symbol]) -> Vec<String> {
    syms.iter()
        .map(|s| format!("{}|{}", s.kind, s.qualified_name))
        .collect()
}

fn names_and_qualifiers(sites: &[Site]) -> Vec<(&str, Option<&str>)> {
    sites
        .iter()
        .map(|s| (s.name.as_str(), s.qualifier.as_deref()))
        .collect()
}

// ================================================================ tier, ownership, engine identity

#[test]
fn javascript_is_tier_one_recorded_in_the_partitions_and_never_proves() {
    assert_eq!(javascript::extractor().tier(), 1);
    let (_, data) = build(
        "tier",
        &[
            ("a.js", "export function f() {}\n"),
            ("b.js", "export function g() {\n  f();\n}\n"),
            ("n.txt", "x\n"),
        ],
    );
    let v = ask(&data, "status", json!({}));
    assert_eq!(v["partitions"]["javascript"], json!(1));
    let row = v["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "javascript")
        .expect("a javascript row")
        .clone();
    assert_eq!(
        (
            row["kind"].as_str(),
            row["tier"].as_i64(),
            row["files"].as_i64()
        ),
        (Some("programming"), Some(1), Some(2))
    );
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edges WHERE status = 'resolved'"
        ),
        0
    );
    assert!(
        count(
            &data,
            "SELECT count(*) FROM edges WHERE status = 'candidate'"
        ) > 0
    );
    assert_eq!(tier1::IDS, ["go", "java", "javascript", "python"]);
    // and no file of any of the four extensions is a typescript file any more
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM files WHERE language = 'typescript'"
        ),
        0
    );
}

#[test]
fn javascript_owns_only_the_paths_the_detector_gives_it() {
    let x = javascript::extractor();
    for p in [
        "a.js",
        "pkg/mod.js",
        "한글/그래프.js",
        "x.jsx",
        "x.mjs",
        "x.cjs",
        "x.es6",
        "x.jsm",
    ] {
        assert_eq!(x.language(p), Some("javascript"), "{p}");
        assert_eq!(x.owner(p), Some("javascript"), "{p}");
    }
    for p in [
        "a.rs",
        "a.ts",
        "a.tsx",
        "a.mts",
        "a.md",
        "a.txt",
        "javascript",
        "a.js.txt",
        "Makefile",
        "a.json",
        "a.jsonx",
    ] {
        assert_eq!(x.language(p), None, "{p}");
    }
    assert!(tier1::IDS.contains(&"javascript"));
}

/// An extension the detector cannot decide without content stays unowned: the file keeps the label, has no symbols, and the status
/// counts it under the language's tier by label only.
#[test]
fn an_extension_that_needs_content_keeps_its_label_and_has_no_facts() {
    let text = "#!/usr/bin/env node\nconst x = require(\"x\");\n\nfunction f() {\n  return x();\n}\n\nf();\n";
    let ext = [".es", ".frag", ".gs"]
        .into_iter()
        .find(|e| {
            let p = format!("x{e}");
            provemap_engine::detect::detect(&p, "") != "javascript"
                && provemap_engine::detect::detect(&p, text) == "javascript"
        })
        .expect("an extension that only the content decides");
    let p = format!("script{ext}");
    let (_, data) = build("content", &[(&p, text)]);
    assert_eq!(
        rows(
            &data,
            &format!("SELECT language FROM files WHERE path = '{p}'")
        ),
        [["javascript"]]
    );
    assert_eq!(
        count(
            &data,
            "SELECT (SELECT count(*) FROM symbols) + (SELECT count(*) FROM sites) + (SELECT count(*) FROM edges)"
        ),
        0
    );
    let v = ask(&data, "status", json!({}));
    let row = v["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "javascript")
        .unwrap()
        .clone();
    assert_eq!(
        (row["tier"].as_i64(), row["files"].as_i64()),
        (Some(1), Some(1))
    );
}

#[test]
fn the_javascript_pin_and_the_spec_digest_are_bumped_together() {
    use provemap_engine::tier1::javascript::SPEC;
    // (grammar commit, BLAKE3 of the compiled tags text, Spec digest, extractor version, resolver version): a pin or table change
    // fails here until the versions are bumped and this line is updated in the same commit
    const PIN: (&str, &str, &str, u32, u32) = (
        "63a6eb56334b0f7a9045426e49986db1708a21b6",
        "6bb10e828012f1525a3e9f8c0dc7a416bb9348353f4f4a48642386e96c7d8303",
        "742d8fb4ec722e3e2604d1cd5ff0d1e64d1efa56c61aa79e826cf91a48c50e1d",
        2,
        1,
    );
    assert_eq!(SPEC.grammar_commit, PIN.0);
    assert_eq!(
        blake3::hash(SPEC.tags.as_bytes()).to_hex().to_string(),
        PIN.1,
        "the grammar's tags.scm changed: bump the versions"
    );
    assert_eq!(
        SPEC.digest(),
        PIN.2,
        "the Spec tables changed: bump the versions"
    );
    assert_eq!(
        (SPEC.extractor_version, SPEC.resolver_version),
        (PIN.3, PIN.4)
    );
    let components: std::collections::BTreeMap<&str, u32> = provemap_engine::data_dir::COMPONENTS
        .iter()
        .copied()
        .collect();
    assert_eq!(components["extractor.javascript"], SPEC.extractor_version);
    assert_eq!(components["resolver.javascript"], SPEC.resolver_version);
    // the transition changes what the TypeScript partition stores (step 4): both of its versions are bumped, not equal to the base's 1
    assert_eq!(
        (
            provemap_engine::typescript::EXTRACTOR_VERSION,
            provemap_engine::typescript::RESOLVER_VERSION
        ),
        (4, 4)
    );
    assert_eq!(components["extractor.typescript"], 4);
    assert_eq!(components["resolver.typescript"], 4);
}

/// The pin names one source and no other package of that name: the owner fork at the commit of its release tag (no registry crate of
/// that name is linked beside it).
#[test]
fn cargo_lock_holds_one_javascript_grammar_from_the_pinned_source() {
    let lock = std::fs::read_to_string(crate_dir().join("../../Cargo.lock"))
        .unwrap()
        .replace("\r\n", "\n");
    let blocks: Vec<&str> = lock
        .split("\n[[package]]\n")
        .filter(|b| b.contains("name = \"tree-sitter-javascript\""))
        .collect();
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert!(blocks[0].contains("version = \"6.1.0\""), "{}", blocks[0]);
    assert!(
        blocks[0].contains("source = \"git+https://github.com/wotjr1649/tree-sitter-javascript?rev=63a6eb56334b0f7a9045426e49986db1708a21b6#63a6eb56334b0f7a9045426e49986db1708a21b6\""),
        "{}",
        blocks[0]
    );
}

/// A pin that brings a predicate the adapter does not implement fails here, not silently in extraction. The text predicates
/// (`#not-eq?`, `#not-match?`) are the query engine's own and exclude `constructor` and `require` before any fact exists.
#[test]
fn the_javascript_query_has_no_predicate_the_adapter_ignores_wrongly() {
    let q = javascript::query();
    // the eleven pinned patterns and the adapter's six
    assert_eq!(q.pattern_count(), 17);
    for i in 0..q.pattern_count() {
        assert!(q.property_predicates(i).is_empty(), "pattern {i}");
        for p in q.general_predicates(i) {
            assert!(
                ["strip!", "set-adjacent!", "select-adjacent!"].contains(&&*p.operator),
                "pattern {i}: {}",
                p.operator
            );
        }
    }
}

// ================================================================ the zero-false-resolution controls

/// Tier 1 delegating to a resolver that proves: the update fails and a fresh graph stays unchanged.
struct ResolvesEverything(tier1::StaticQuery);

impl Extractor for ResolvesEverything {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn tier(&self) -> u8 {
        self.0.tier()
    }
    fn language(&self, p: &str) -> Option<&'static str> {
        self.0.language(p)
    }
    fn extract(&self, l: &str, p: &str, t: &str) -> Extraction {
        self.0.extract(l, p, t)
    }
    fn resolve(&self, c: &Connection, s: &SiteRow) -> store::Result<Edge> {
        let mut e = self.0.resolve(c, s)?;
        if e.status == Status::Candidate {
            e.status = Status::Resolved;
            e.reason = None;
            e.targets.truncate(1);
        }
        Ok(e)
    }
}

/// A test-only resolver of the target kind owns '.ptr' files, each holding a site that names Circle, and resolves it to the first
/// JavaScript symbol of that name.
struct PointsAt;

impl Extractor for PointsAt {
    fn name(&self) -> &'static str {
        "ptr"
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        path.ends_with(".ptr").then_some("ptr")
    }
    fn extract(&self, _: &str, _: &str, _: &str) -> Extraction {
        Ok((
            vec![],
            vec![Site {
                span: Span { start: 0, end: 1 },
                kind: "references.any".into(),
                name: "Circle".into(),
                qualifier: None,
            }],
        ))
    }
    fn resolve(&self, c: &Connection, s: &SiteRow) -> store::Result<Edge> {
        let (path, kind, qn, ordinal): (String, String, String, u32) = c.query_row(
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE language = 'javascript' AND name = 'Circle'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        Ok(Edge {
            site: s.key.clone(),
            kind: EdgeKind::References,
            status: Status::Resolved,
            reason: None,
            decider: "ptr.mutant".into(),
            count: None,
            targets: vec![SymbolKey {
                path,
                kind,
                qualified_name: qn,
                ordinal,
            }],
        })
    }
}

fn empty_graph_version(data: &Path) -> u64 {
    Reader::open(data)
        .unwrap()
        .read(|_| Ok(()))
        .unwrap()
        .graph_version
}

#[test]
fn a_resolver_mutant_that_proves_a_javascript_site_fails_the_update() {
    let base = tmp("tier1_js/site_guard");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.js", "export function f() {}\n");
    put(&root, "b.js", "export function g() {\n  f();\n}\n");
    let d = Dispatch::new(vec![Box::new(ResolvesEverything(javascript::extractor()))]);
    let mut ix = indexer_with(&root, &data, d);
    let e = ix
        .sweep()
        .expect_err("a resolved edge from a tier-1 site is refused");
    assert!(
        matches!(e, StoreError::Invalid(_))
            && e.to_string().contains("b.js")
            && e.to_string().contains("tier 1"),
        "{e}"
    );
    drop(ix);
    assert_eq!(empty_graph_version(&data), 0);
    assert_eq!(count(&data, "SELECT count(*) FROM symbols"), 0);
}

#[test]
fn a_resolved_edge_to_a_javascript_symbol_is_refused() {
    let base = tmp("tier1_js/target_guard");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "app/shapes.js", "export class Circle {}\n");
    put(&root, "note.ptr", "x\n");
    let d = Dispatch::new(vec![Box::new(javascript::extractor()), Box::new(PointsAt)]);
    let mut ix = indexer_with(&root, &data, d);
    let e = ix
        .sweep()
        .expect_err("a tier-2 site resolved to a tier-1 symbol is refused");
    let text = e.to_string();
    assert!(
        matches!(e, StoreError::Invalid(_))
            && text.contains("app/shapes.js")
            && text.contains("tier 1"),
        "{text}"
    );
    drop(ix);
    assert_eq!(empty_graph_version(&data), 0);
}

// ================================================================ Markdown beside JavaScript

#[test]
fn markdown_links_and_path_name_mentions_of_javascript_files() {
    let (path, text) = ("app/shapes.js", "export class Circle {}\n");
    let guide = format!(
        "# Guide\n\n[the file]({path}) and `{path}:1`\n\n`{path}#Circle` and `{path}#Nope`\n"
    );
    let (_, data) = build("markdown", &[(path, text), ("guide.md", &guide)]);
    let e = edges_of(&data, "guide.md");
    assert_eq!(e.len(), 4, "{e:?}");
    // the file link and the line mention stay resolved by the file rule
    assert_eq!(
        e.iter()
            .filter(|x| x.contains("|resolved|NULL|md."))
            .count(),
        2,
        "{e:?}"
    );
    // a single target in a JavaScript file is at most a candidate (before the transition it was a resolved mention of a typescript file)
    assert!(
        e.iter()
            .any(|x| x.contains("|candidate|short_name|md.mention|")
                && x.ends_with("app/shapes.js:Circle")),
        "{e:?}"
    );
    assert!(
        e.iter()
            .any(|x| x.contains("|unresolved|not_extracted|md.mention|")),
        "{e:?}"
    );
    let drift = Reader::open(&data)
        .unwrap()
        .read(provemap_engine::markdown::drift)
        .unwrap()
        .value;
    assert!(drift.is_empty(), "not_extracted is no drift: {drift:?}");
}

// ================================================================ behaviour beyond the fixture rows

#[test]
fn javascript_names_kinds_and_qualified_names() {
    let text = "class K {\n  constructor() {}\n  static s() {}\n  get g() {}\n}\n\nexport default () => {};\nconst { a, b } = obj;\nmodule.exports = { a };\nconst k = require(\"k\");\nconst o = { m() {}, n: () => {} };\n\nfunction f() {\n  const inner = function named() {};\n}\n";
    let (syms, _) = extract("a.js", text);
    assert_eq!(
        kinds_and_names(&syms),
        [
            "class|K",
            "method|K.s",
            "method|K.g",
            "constant|a",
            "constant|b",
            "constant|k",
            "constant|o",
            "method|m",
            "function|n",
            "function|f",
            "function|f.inner",
            "function|f.inner.named",
        ],
        "the constructor, the default export and module.exports give no row"
    );
    // a nested definition has the nearest enclosing definition as its parent
    let parent = |name: &str| {
        let i = syms.iter().position(|s| s.qualified_name == name).unwrap();
        syms[i].parent.map(|p| syms[p].qualified_name.clone())
    };
    assert_eq!(parent("K.s"), Some("K".into()));
    assert_eq!(parent("f.inner.named"), Some("f.inner".into()));
    assert_eq!(parent("n"), None);
}

#[test]
fn a_javascript_symbol_has_one_row_however_many_doc_comments_precede_it() {
    let text = "// one\n// two\nfunction f() {}\n\n/** about */\n/** more */\nclass C {\n  // m\n  // m too\n  m() {}\n}\n\n// arrow\nconst g = () => {};\n";
    let (syms, _) = extract("a.js", text);
    assert_eq!(
        kinds_and_names(&syms),
        ["function|f", "class|C", "method|C.m", "function|g"]
    );
}

#[test]
fn javascript_constructions_name_the_last_identifier_and_take_the_rest_as_the_qualifier() {
    let text = "function f() {\n  new a.B();\n  new C();\n  new (foo())();\n  new this.D();\n  new a.b.E();\n  new (a.b)();\n  require(\"x\");\n}\n";
    let (_, sites) = extract("a.js", text);
    let kinds: Vec<&str> = sites.iter().map(|s| s.kind.as_str()).collect();
    assert_eq!(
        names_and_qualifiers(&sites),
        [
            ("B", Some("a")),
            ("C", None),
            ("foo", None),
            ("D", Some("this")),
            ("E", Some("a.b")),
        ],
        "no identifier, no fact for new (foo())(), whose inner call is a site; require is excluded by the query: {kinds:?}"
    );
    assert_eq!(
        kinds,
        [
            "type_ref.class",
            "type_ref.class",
            "calls.call",
            "type_ref.class",
            "type_ref.class"
        ]
    );
}

#[test]
fn javascript_qualifiers_are_receiver_chains_only() {
    let text = "function f() {\n  a.b.m();\n  obj[0].n();\n  g(x).p();\n  (h).q();\n  this.r();\n  super.s();\n  a?.t();\n  a.b?.u();\n  f()();\n}\n";
    let (_, sites) = extract("a.js", text);
    assert_eq!(
        names_and_qualifiers(&sites),
        [
            ("m", Some("a.b")),
            ("n", None),
            ("g", None),
            ("p", None),
            ("q", None),
            ("r", Some("this")),
            ("s", Some("super")),
            ("t", Some("a")),
            ("u", Some("a.b")),
            ("f", None),
        ]
    );
}

#[test]
fn javascript_constructs_outside_the_contract_give_no_row_and_no_edge() {
    let text = "import x, { y as z } from \"m\";\nexport { x };\nexport default function () {}\nconst t = a ? b : c;\nfor (const i of list) {}\nasync function af() {\n  await g();\n}\nfunction* gen() {\n  yield h();\n}\nimport(\"dyn\");\nc[\"k\"]();\n";
    let (syms, sites) = extract("a.js", text);
    // the file-level `const t` is a definition since 2026-12-29; the loop's `i` is not
    assert_eq!(
        kinds_and_names(&syms),
        ["constant|t", "function|af", "function|gen"]
    );
    assert_eq!(
        names_and_qualifiers(&sites),
        [("g", None), ("h", None)],
        "imports, exports, a dynamic import and a computed member call give nothing"
    );
}

#[test]
fn a_javascript_candidate_set_above_ten_is_unresolved_with_the_count() {
    let mut files: Vec<(String, String)> = (0..12)
        .map(|i| (format!("m{i}.js"), "export function dup() {}\n".to_string()))
        .collect();
    files.push((
        "c.js".into(),
        "function c() {\n  dup();\n  x.dup();\n}\n".into(),
    ));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let (_, data) = build("many", &refs);
    let e = edges_of(&data, "c.js");
    assert_eq!(e.len(), 2, "{e:?}");
    for line in &e {
        assert!(
            line.contains("|unresolved|ambiguous_name|js.name|12|"),
            "{line}"
        );
    }
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edge_targets WHERE site_path = 'c.js'"
        ),
        0
    );
}

#[test]
fn javascript_deep_nesting_completes_without_a_stack_overflow() {
    let started = std::time::Instant::now();
    let calls = format!("{}x{}", "f(".repeat(20_000), ")".repeat(20_000));
    let text = format!("function g() {{\n  {calls};\n}}\n");
    let (syms, sites) = extract("deep.js", &text);
    assert_eq!((syms.len(), sites.len()), (1, 20_000));
    let blocks = format!(
        "function g() {{\n{}{}}}\n",
        "{".repeat(5_000),
        "}".repeat(5_000)
    );
    assert_eq!(extract("blocks.js", &blocks).0.len(), 1);
    // 500 nested functions are all kept with their qualified names
    let mut nested = String::new();
    for i in 0..500 {
        nested.push_str(&format!("function f{i}() {{\n"));
    }
    nested.push_str(&"}\n".repeat(500));
    let (syms, _) = extract("n.js", &nested);
    assert_eq!(syms.len(), 500);
    assert_eq!(
        syms[499].qualified_name,
        (0..500)
            .map(|i| format!("f{i}"))
            .collect::<Vec<_>>()
            .join(".")
    );
    assert_eq!(syms[499].parent, Some(498));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

// ================================================================ owner rule F1 and malformed input

fn tree_of(text: &str) -> tree_sitter::Tree {
    let mut p = tree_sitter::Parser::new();
    p.set_language(&tree_sitter_javascript::LANGUAGE.into())
        .unwrap();
    p.parse(text, None).unwrap()
}

fn find<'t>(n: tree_sitter::Node<'t>, kind: &str, out: &mut Vec<tree_sitter::Node<'t>>) {
    if n.kind() == kind {
        out.push(n);
    }
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        find(ch, kind, out);
    }
}

fn inside_error(mut n: tree_sitter::Node<'_>) -> bool {
    while let Some(p) = n.parent() {
        if p.is_error() {
            return true;
        }
        n = p;
    }
    false
}

/// The declarations whose names qualify what lies inside them (an independent oracle of the error marks).
const SCOPES: &[&str] = &[
    "class_declaration",
    "class",
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "generator_function",
    "method_definition",
];

fn broken_text() -> String {
    std::fs::read_to_string(crate_dir().join("tests/fixtures/javascript/app/broken.js")).unwrap()
}

/// The recovery the contract's abnormal rows rely on, checked first so that a grammar that recovers otherwise revises the contract
/// instead of the assertion: the two functions of the file lie outside every ERROR, and every ERROR or missing node lies inside the
/// second, with no scope between.
#[test]
fn the_broken_javascript_fixture_recovers_as_the_contract_assumes() {
    let text = broken_text();
    let tree = tree_of(&text);
    let sexp = tree.root_node().to_sexp();
    let (mut defs, mut errors) = (vec![], vec![]);
    find(tree.root_node(), "function_declaration", &mut defs);
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.is_error() || n.is_missing() {
            errors.push(n);
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    assert_eq!(defs.len(), 2, "{sexp}");
    assert!(defs.iter().all(|d| !inside_error(*d)), "{sexp}");
    assert!(!errors.is_empty(), "the file has an error: {sexp}");
    let broken = defs[1];
    assert_eq!(
        broken
            .child_by_field_name("name")
            .unwrap()
            .utf8_text(text.as_bytes())
            .unwrap(),
        "broken"
    );
    for e in &errors {
        assert!(
            broken.start_byte() <= e.start_byte() && e.end_byte() <= broken.end_byte(),
            "an error outside the second function: {sexp}"
        );
        let mut n = *e;
        while let Some(p) = n.parent() {
            if p.id() == broken.id() {
                break;
            }
            assert!(!SCOPES.contains(&p.kind()), "{} between: {sexp}", p.kind());
            n = p;
        }
    }
}

/// An independent oracle for a site's kind: a site is marked when an ERROR or missing node lies in a scope of its chain.
fn oracle_marked(text: &str, name_start: usize) -> bool {
    let tree = tree_of(text);
    let scope = |n: tree_sitter::Node<'_>| SCOPES.contains(&n.kind());
    let innermost = |mut n: tree_sitter::Node<'_>| -> usize {
        while let Some(p) = n.parent() {
            if scope(p) {
                return p.id();
            }
            n = p;
        }
        usize::MAX
    };
    let mut marked = BTreeSet::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.is_error() || n.is_missing() {
            marked.insert(innermost(n));
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    let mut n = tree
        .root_node()
        .descendant_for_byte_range(name_start, name_start + 1)
        .unwrap();
    let mut chain = marked.contains(&usize::MAX);
    loop {
        if scope(n) && marked.contains(&n.id()) {
            chain = true;
        }
        match n.parent() {
            Some(p) => n = p,
            None => break,
        }
    }
    chain
}

fn check_error_invariants(data: &Path, text: &str, file: &str) {
    for r in rows(
        data,
        &format!(
            "SELECT s.start, s.kind, e.status, e.reason FROM sites s JOIN edges e ON e.site_path = s.path AND e.site_start = s.start AND e.site_end = s.end AND e.site_kind = s.kind WHERE s.path = '{file}'"
        ),
    ) {
        let start: usize = r[0].parse().unwrap();
        let marked = oracle_marked(text, start);
        assert_eq!(
            r[1].ends_with(".err"),
            marked,
            "site kind {} at {start}",
            r[1]
        );
        if marked {
            assert_ne!(
                r[3], "no_such_target",
                "a site whose chain holds an ERROR never claims absence: {r:?}"
            );
        }
    }
}

#[test]
fn an_error_marks_only_its_own_scope_chain_in_javascript() {
    let text = broken_text();
    let (_, data) = build("f1_broken", &[("broken.js", &text)]);
    let e = edges_of(&data, "broken.js");
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(
        e[0].contains("|calls.call|unresolved|no_such_target|js.name|"),
        "{e:?}"
    );
    assert!(
        e[1].contains("|calls.call.err|unresolved|parse_error|js.name|"),
        "{e:?}"
    );
    assert_eq!(count(&data, "SELECT count(*) FROM symbols"), 2);
    check_error_invariants(&data, &text, "broken.js");
}

#[test]
fn a_swallowing_error_in_javascript_keeps_the_invariants_and_repair_equals_a_full_rebuild() {
    let (file, broken, repaired) = (
        "s.js",
        "class S {\n  cfg = (1 +\n  swallowed() {\n    nothingDefined(4);\n  }\n\n  after() {\n    nothingDefined(5);\n  }\n}\n",
        "class S {\n  cfg = (1 + 2);\n  swallowed() {\n    nothingDefined(4);\n  }\n\n  after() {\n    nothingDefined(5);\n  }\n}\n",
    );
    let base = tmp("tier1_js/f1_swallow");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, file, broken);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    check_error_invariants(&data, broken, file);
    let swallowed = count(
        &data,
        "SELECT count(*) FROM symbols WHERE name = 'swallowed'",
    ) == 1;
    let four = rows(
        &data,
        &format!(
            "SELECT s.start, e.reason FROM sites s JOIN edges e ON e.site_path = s.path AND e.site_start = s.start WHERE s.name = 'nothingDefined' AND s.start < {}",
            broken.find("nothingDefined(5)").unwrap()
        ),
    );
    if !swallowed {
        assert!(four.iter().all(|r| r[1] == "parse_error"), "{four:?}");
    }
    put(&root, file, repaired);
    ix.update(&[file.into()]).unwrap();
    drop(ix);
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM symbols WHERE name = 'swallowed'"
        ),
        1
    );
    let e = edges_of(&data, file);
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(
        e.iter().all(|x| x.contains("|unresolved|no_such_target|")),
        "{e:?}"
    );
    check_error_invariants(&data, repaired, file);
    assert_eq!(common::dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn an_error_in_a_javascript_body_keeps_the_symbol_and_drops_nothing_outside_it() {
    let (syms, _) = extract(
        "a.js",
        "class C {\n  a() {\n    const y = );\n  }\n\n  b() {}\n}\n",
    );
    assert_eq!(
        kinds_and_names(&syms),
        ["class|C", "method|C.a", "method|C.b"]
    );
}

// ================================================================ the incremental edits of the contract

fn full_dump(root: &Path, data: &Path) -> String {
    let mut ix = indexer_with(root, data, mixed());
    ix.sweep().unwrap();
    drop(ix);
    common::dump(data)
}

fn fixture_graph(name: &str) -> (PathBuf, PathBuf, provemap_engine::index::Indexer<Dispatch>) {
    let base = tmp(&format!("tier1_js/{name}"));
    let (root, data) = (base.join("root"), base.join("data"));
    install("javascript", &root);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    (root, data, ix)
}

/// Each edit starts from the fixture as it is: the answer after it, and equality with a full rebuild.
fn edited(name: &str, edit: impl FnOnce(&Path) -> Vec<String>) -> (PathBuf, PathBuf) {
    let (root, data, mut ix) = fixture_graph(name);
    let paths = edit(&root);
    ix.update(&paths).unwrap();
    drop(ix);
    assert_eq!(
        common::dump(&data),
        full_dump(&root, &data.with_file_name("full")),
        "{name}: incremental differs from a full rebuild"
    );
    (root, data)
}

fn replace_in(root: &Path, file: &str, from: &str, to: &str) -> Vec<String> {
    let t = std::fs::read_to_string(root.join(file)).unwrap();
    assert!(t.contains(from), "{file} lacks {from:?}");
    put(root, file, t.replacen(from, to, 1));
    vec![file.into()]
}

fn edge_at(data: &Path, file: &str, name: &str) -> String {
    edges_of(data, file)
        .into_iter()
        .find(|l| l.contains(name))
        .unwrap_or_else(|| panic!("no edge with {name} in {file}"))
}

#[test]
fn javascript_edits_move_the_answers_and_equal_a_full_rebuild() {
    let (_, data) = edited("delete", |root| {
        std::fs::remove_file(root.join("other/legacy.js")).unwrap();
        vec!["other/legacy.js".into()]
    });
    let e = edges_of(&data, "app/shapes.js");
    assert!(
        e.iter()
            .any(|l| l.contains("|candidate|ambiguous_name|js.name|")
                && l.ends_with("app/shapes.js:helper | app/view.jsx:helper")),
        "the helper site has two targets without the twin: {e:?}"
    );
    let (_, data) = edited("rename", |root| {
        replace_in(
            root,
            "app/shapes.js",
            "export function helper(x) {",
            "export function helper2(x) {",
        )
    });
    let e = edges_of(&data, "app/shapes.js");
    assert!(
        e.iter()
            .any(|l| l.contains("|candidate|ambiguous_name|js.name|")
                && l.ends_with(
                    "app/view.jsx:helper | other/legacy.js:helper | other/legacy.js:helper"
                )),
        "{e:?}"
    );
    assert!(
        e.iter()
            .any(|l| l.contains("|candidate|short_name|js.name|")
                && l.ends_with("app/shapes.js:helper2.inner")),
        "{e:?}"
    );
    let (_, data) = edited("container", |root| {
        replace_in(
            root,
            "app/shapes.js",
            "export class Shape {",
            "export class Form {",
        )
    });
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM symbols WHERE qualified_name IN ('Form.area', 'Form.describe') AND path = 'app/shapes.js'"
        ),
        2
    );
    let l = edge_at(&data, "app/shapes.js", "app/shapes.js:Circle.area");
    assert!(l.contains("app/shapes.js:Form.area"), "{l}");
    let (_, data) = edited("add", |root| {
        put(root, "app/more.js", "export class Circle {}\n");
        vec!["app/more.js".into()]
    });
    let c = edge_at(&data, "app/main.js", "app/shapes.js:Circle");
    assert!(
        c.contains("|candidate|ambiguous_name|") && c.contains("app/more.js:Circle"),
        "{c}"
    );
}

// ================================================================ the query tools

#[test]
fn explore_relations_and_status_answer_for_the_javascript_fixture() {
    let (_, data, _ix) = fixture_graph("mcp");
    let v = ask(
        &data,
        "explore",
        json!({"query": "area", "languages": ["javascript"]}),
    );
    let methods: BTreeSet<String> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "method")
        .map(|i| {
            assert_eq!(i["in_counts"]["candidate"], json!(2), "{i}");
            assert_eq!(i["in_counts"]["resolved"], json!(0), "{i}");
            i["qualified_name"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(
        methods,
        BTreeSet::from(["Circle.area".to_string(), "Shape.area".to_string()]),
        "{v}"
    );
    let key =
        json!({"path": "app/shapes.js", "kind": "class", "qualified_name": "Circle", "ordinal": 0});
    let r = ask(
        &data,
        "relations",
        json!({"target": key, "direction": "in"}),
    );
    let edges = r["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2, "{r}");
    for e in edges {
        assert_eq!(
            (&e["status"], &e["reason"], &e["decider"]),
            (&json!("candidate"), &json!("short_name"), &json!("js.name")),
            "{e}"
        );
    }
    let row = ask(&data, "status", json!({}))["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "javascript")
        .unwrap()
        .clone();
    assert_eq!(
        (
            row["kind"].as_str(),
            row["tier"].as_i64(),
            row["files"].as_i64()
        ),
        (Some("programming"), Some(1), Some(9))
    );
}

// ================================================================ file-level bindings are definitions (owner decision 2026-12-29)

/// One invented source that both grammars read: a file-level binding of each form, and beside it what is no definition (a
/// local, a parameter, a field, a loop's own variable, a catch parameter, an assignment that declares nothing).
const FILE_LEVEL: &str = concat!(
    "var fs = require('fs');\n",
    "const LIMIT = 10;\n",
    "let cache;\n",
    "var { join, sep } = require('path');\n",
    "const [first, , ...others] = list;\n",
    "const { a: { b = 1 }, ...rest } = shape;\n",
    "export const SHOWN = 3;\n",
    "export let later = 4, more;\n",
    "if (flag) { var hoisted = 1; let blockLet = 2; const blockConst = 3; }\n",
    "for (var i = 0; i < 3; i++) { var inLoop = i; }\n",
    "for (const k of keys) {}\n",
    "for (var j in shape) {}\n",
    "try {} catch (e) { var caught = e; }\n",
    "const handler = () => 1;\n",
    "var legacy = function () {};\n",
    "const K = class {};\n",
    "using res = open();\n",
    "function f(p) { const inner = 2; var v; return LIMIT; }\n",
    "(function () { var iife = 1; })();\n",
    "items.map((x) => { var arrowed = x; });\n",
    "const o = { m() { var inMethod = 1; } };\n",
    "class C { field = 1; static { var blocked = 1; } m() { let q; } }\n",
    "total = 5;\n",
);

/// kind|qualified name|line of the name.
fn at_lines(text: &str, syms: &[provemap_engine::model::Symbol]) -> Vec<String> {
    syms.iter()
        .map(|s| {
            let line = 1 + text[..s.name_span.start as usize].matches('\n').count();
            format!("{}|{}|{line}", s.kind, s.qualified_name)
        })
        .collect()
}

#[test]
fn a_file_level_binding_without_a_function_value_is_a_definition() {
    let (syms, _) = extract("a.js", FILE_LEVEL);
    assert_eq!(
        at_lines(FILE_LEVEL, &syms),
        [
            "variable|fs|1",
            "constant|LIMIT|2",
            "variable|cache|3",
            "variable|join|4",
            "variable|sep|4",
            "constant|first|5",
            "constant|others|5",
            "constant|b|6",
            "constant|rest|6",
            "constant|SHOWN|7",
            "variable|later|8",
            "variable|more|8",
            "variable|hoisted|9",
            "variable|inLoop|10",
            "variable|caught|13",
            // a function-valued binding stays one function
            "function|handler|14",
            "function|legacy|15",
            "constant|K|16",
            "constant|res|17",
            "function|f|18",
            "constant|o|21",
            "method|m|21",
            "class|C|22",
            "method|C.m|22",
        ]
    );
}

/// What is file level in JavaScript is what the TypeScript extractor stores for the same source and does not mark local.
#[test]
fn javascript_and_typescript_list_the_same_file_level_names_but_for_the_named_differences() {
    use provemap_engine::typescript::TypeScript;
    let names = |syms: &[provemap_engine::model::Symbol]| -> BTreeSet<(String, usize)> {
        syms.iter()
            .filter(|s| {
                // what the outline does not list: parameters, bindings of something declared elsewhere, fields and locals
                !["module", "parameter", "import", "export", "property"].contains(&s.kind.as_str())
                    && !s.attributes.iter().any(|a| a == "local")
            })
            .map(|s| {
                let line = 1 + FILE_LEVEL[..s.name_span.start as usize]
                    .matches('\n')
                    .count();
                (s.name.clone(), line)
            })
            .collect()
    };
    let (ts, _) = TypeScript::default()
        .extract("typescript", "a.ts", FILE_LEVEL)
        .unwrap();
    let (js, _) = extract("a.js", FILE_LEVEL);
    let (ts, js) = (names(&ts), names(&js));
    // intended: the variables a `for` declares with `var` are its own (TypeScript hoists them to the file)
    assert_eq!(
        ts.difference(&js).collect::<Vec<_>>(),
        [&("i".to_string(), 10), &("j".to_string(), 12)]
    );
    assert_eq!(
        js.difference(&ts).collect::<Vec<_>>(),
        Vec::<&(String, usize)>::new()
    );
}

#[test]
fn a_javascript_value_binding_is_no_call_and_no_construction_target() {
    let (_, data) = build(
        "value_targets",
        &[(
            "a.js",
            "const get = require('get');\nvar K = require('k');\nget();\nnew K();\n",
        )],
    );
    let e = edges_of(&data, "a.js");
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(
        e.iter()
            .all(|l| l.contains("|unresolved|no_such_target|js.name|")),
        "{e:?}"
    );
}

/// A value that is a function in any form of syntax makes its binding one function, a call target; a value that only holds
/// or runs a function does not.
#[test]
fn a_binding_of_a_function_in_any_form_is_one_function_and_a_call_target() {
    let text = concat!(
        "const direct = () => 1;\n",
        "const wrapped = (() => 1);\n",
        "const twice = ((function () {}));\n",
        "export const gen = function* () { function inner() {} yield 1; };\n",
        "var later = async function* () {};\n",
        "let waits = (async () => 1);\n",
        "const value = (1);\n",
        "const made = (() => 1)();\n",
        "const listed = [() => 1];\n",
        "const { part } = function () {};\n",
        "function caller() { direct(); wrapped(); twice(); gen(); later(); waits(); }\n",
    );
    let (syms, _) = extract("a.js", text);
    assert_eq!(
        kinds_and_names(&syms),
        [
            "function|direct",
            "function|wrapped",
            "function|twice",
            "function|gen",
            "function|inner",
            "function|later",
            "function|waits",
            "constant|value",
            "constant|made",
            "constant|listed",
            "constant|part",
            "function|caller",
        ]
    );
    let (_, data) = build("function_forms", &[("a.js", text)]);
    let e = edges_of(&data, "a.js");
    // `made` calls what it wraps; the six calls of `caller` each have the one binding of their name
    for name in ["direct", "wrapped", "twice", "gen", "later", "waits"] {
        let target = format!("|candidate|short_name|js.name|NULL|a.js:{name}");
        assert_eq!(
            e.iter().filter(|l| l.ends_with(&target)).count(),
            1,
            "{name}: {e:?}"
        );
    }
    assert_eq!(e.len(), 6, "{e:?}");
}

/// A binding of a generator expression or of a function in parentheses is no scope, at file level and elsewhere: what lies
/// in it keeps the name it has without the binding. The bare forms of the pinned patterns name it.
#[test]
fn a_binding_in_a_form_the_pinned_patterns_do_not_name_is_no_scope() {
    let (syms, _) = extract(
        "a.js",
        concat!(
            "function outer() {\n",
            "  const local = (() => { function inside() {} });\n",
            "  var gen = function* () { function within() {} };\n",
            "  const bare = () => { function kept() {} };\n",
            "}\n",
            "{ const blocked = (() => { function inBlock() {} }); }\n",
            "for (var i = (() => { function inFor() {} }); ; ) {}\n",
            "const wrapped = (() => { function inParentheses() {} });\n",
            "{ var hoisted = function* () { function yielded() {} }; }\n",
            "const direct = () => { function named() {} };\n",
        ),
    );
    assert_eq!(
        kinds_and_names(&syms),
        [
            "function|outer",
            "function|outer.inside",
            "function|outer.within",
            "function|outer.bare",
            "function|outer.bare.kept",
            "function|inBlock",
            "function|inFor",
            "function|wrapped",
            "function|inParentheses",
            "function|hoisted",
            "function|yielded",
            "function|direct",
            "function|direct.named",
        ]
    );
}

/// A new binding takes no name from a definition that another file has; the calls written in it show under it all the
/// same, by where they stand.
#[test]
fn a_new_binding_keeps_the_names_of_the_definitions_in_it_and_holds_its_calls() {
    use provemap_engine::confine::Root;
    use provemap_engine::fresh::Freshness;
    use provemap_engine::query::answer::{self, Cache, View};
    let (root, data) = build(
        "kept_names",
        &[
            (
                "added.js",
                "function fromAdded() {}\nconst wrap = (function Named() { function read() { fromAdded(); } });\n",
            ),
            (
                "existing.js",
                "function fromExisting() {}\nfunction wrap() { function Named() { function read() { fromExisting(); } } }\n",
            ),
            (
                "gen.js",
                "function work() {}\nconst gen = function* () { work(); };\n",
            ),
        ],
    );
    assert_eq!(
        rows(
            &data,
            "SELECT path, qualified_name FROM symbols WHERE name = 'read' AND kind = 'function' ORDER BY path"
        ),
        [
            ["added.js", "Named.read"],
            ["existing.js", "wrap.Named.read"]
        ]
    );
    let root = Root::new(&root).unwrap();
    let cache = Cache::default();
    let text = |query: &str, view: View| {
        Reader::open(&data)
            .unwrap()
            .read(|c| answer::answer(c, &root, &cache, query, view, &Freshness::default()))
            .unwrap()
            .value
            .text
    };
    let read = text("wrap.Named.read", View::Uses);
    assert!(
        read.contains("fromExisting") && !read.contains("fromAdded"),
        "{read}"
    );
    let uses = text("gen", View::Uses);
    assert!(uses.contains("  work  2  possible"), "{uses}");
    let path = text("gen -> work", View::Path);
    assert!(path.contains("route 1 of 1, 1 hop"), "{path}");
}

#[test]
fn a_javascript_binding_added_changed_and_removed_equals_a_full_rebuild() {
    let (root, data, mut ix) = fixture_graph("bindings");
    for (step, text) in [
        Some("export const LIMIT = 1;\nvar { a, b } = c;\n"),
        Some("export let LIMIT = () => 1;\nvar { a } = c;\n"),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        match text {
            Some(text) => put(&root, "app/values.js", text),
            None => std::fs::remove_file(root.join("app/values.js")).unwrap(),
        }
        ix.update(&["app/values.js".into()]).unwrap();
        assert_eq!(
            common::dump(&data),
            full_dump(&root, &data.with_file_name(format!("full{step}"))),
            "step {step}: incremental differs from a full rebuild"
        );
    }
}
