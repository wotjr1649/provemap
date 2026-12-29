//! Tier 1 (docs/changes/0002-multilang/tier1-adapter.md, Python first): the shared static-query adapter, the target guard, the
//! Markdown reads and the abnormal inputs. The conformance rows of the Python fixture are in conformance_rows, _seeded and _matrix.

mod common;
mod conformance;

use common::{indexer_with, put, tmp};
use provemap_engine::index::{Dispatch, Extraction, Extractor, SiteRow};
use provemap_engine::markdown::mixed;
use provemap_engine::model::{Edge, EdgeKind, Reason, Site, Span, Status, SymbolKey};
use provemap_engine::query::page;
use provemap_engine::store::{self, Reader, StoreError};
use provemap_engine::tier1;
use rusqlite::{Connection, types::Value as Sql};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Writes a fixture tree (the metadata names left out) into root.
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
    let base = tmp(&format!("tier1/{name}"));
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

/// path|status|reason|decider|count|targets for the edges of one file's sites, in source order.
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

/// The facts of a text of Python through the shared adapter, alone.
fn extract(path: &str, text: &str) -> (Vec<provemap_engine::model::Symbol>, Vec<Site>) {
    tier1::python::extractor()
        .extract("python", path, text)
        .unwrap()
}

// ================================================================ tier, ownership, engine identity

#[test]
fn tier_one_is_constant_and_recorded_in_the_partitions() {
    assert_eq!(tier1::python::extractor().tier(), 1);
    let (_, data) = build(
        "tier",
        &[
            ("a.py", "def f():\n    pass\n"),
            ("b.py", "f()\n"),
            ("n.txt", "x\n"),
        ],
    );
    let v = ask(&data, "status", json!({}));
    assert_eq!(v["partitions"]["python"], json!(1));
    let python: Vec<&Value> = v["languages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["language"] == "python")
        .collect();
    assert_eq!(python.len(), 1);
    assert_eq!(python[0]["kind"], json!("programming"));
    assert_eq!(python[0]["tier"], json!(1));
    assert_eq!(python[0]["files"], json!(2));
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edges WHERE status = 'resolved'"
        ),
        0
    );
}

#[test]
fn python_owns_only_the_paths_the_detector_gives_it() {
    let x = tier1::python::extractor();
    for p in ["a.py", "pkg/mod.py", "stubs/a.pyi", "한글/그래프.py"] {
        assert_eq!(x.language(p), Some("python"), "{p}");
        assert_eq!(x.owner(p), Some("python"), "{p}");
    }
    for p in [
        "a.rs", "a.ts", "a.md", "a.txt", "py", "a.py.txt", "Makefile",
    ] {
        assert_eq!(x.language(p), None, "{p}");
    }
    assert!(tier1::IDS.contains(&"python"));
}

/// An extension the detector cannot decide without content stays unowned: the file keeps the label, has no symbols, and the
/// status counts it under the language's tier by label only.
#[test]
fn an_extension_that_needs_content_keeps_its_label_and_has_no_facts() {
    let text = "#!/usr/bin/env python\nimport os\n\ndef f():\n    return os.getcwd()\n\nf()\n";
    let ext = [
        ".cgi", ".fcgi", ".spec", ".gyp", ".gypi", ".lmi", ".wsgi", ".rpy", ".xpy", ".tac", ".py3",
        ".pyt", ".pyp",
    ]
    .into_iter()
    .find(|e| {
        let p = format!("x{e}");
        provemap_engine::detect::detect(&p, "") != "python"
            && provemap_engine::detect::detect(&p, text) == "python"
    })
    .expect("an extension that only the content decides");
    let p = format!("script{ext}");
    let (_, data) = build("content", &[(&p, text)]);
    assert_eq!(
        rows(
            &data,
            &format!("SELECT language FROM files WHERE path = '{p}'")
        ),
        [["python"]]
    );
    assert_eq!(
        count(
            &data,
            "SELECT (SELECT count(*) FROM symbols) + (SELECT count(*) FROM sites) + (SELECT count(*) FROM edges)"
        ),
        0
    );
    let v = ask(&data, "status", json!({}));
    let python = v["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "python")
        .unwrap()
        .clone();
    assert_eq!(
        (python["tier"].as_i64(), python["files"].as_i64()),
        (Some(1), Some(1))
    );
}

#[test]
fn the_pins_and_the_spec_digest_are_bumped_together() {
    use provemap_engine::tier1::python::SPEC;
    // (grammar commit, BLAKE3 of the compiled tags text, Spec digest, extractor version, resolver version): a pin or table change
    // fails here until the versions are bumped and this line is updated in the same commit
    const PIN: (&str, &str, &str, u32, u32) = (
        "293fdc02038ee2bf0e2e206711b69c90ac0d413f",
        "6483d7455aa55ab43ed9618da68f67c0c7ea52140d196acf108da61b7df0958f",
        "64ec0aa0e71aef2efc68302ec79fd0b1bfa3089aa175a60c3f98da78bf22e72e",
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
    assert_eq!(components["extractor.python"], SPEC.extractor_version);
    assert_eq!(components["resolver.python"], SPEC.resolver_version);
}

/// The grammar pin names one source: a registry crate with the checksum of the published file, and no other package of that name.
#[test]
fn cargo_lock_holds_one_python_grammar_from_the_pinned_source() {
    let lock = std::fs::read_to_string(crate_dir().join("../../Cargo.lock"))
        .unwrap()
        .replace("\r\n", "\n");
    let blocks: Vec<&str> = lock
        .split("\n[[package]]\n")
        .filter(|b| b.contains("name = \"tree-sitter-python\""))
        .collect();
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    let b = blocks[0];
    assert!(b.contains("version = \"0.25.0\""), "{b}");
    assert!(
        b.contains("source = \"registry+https://github.com/rust-lang/crates.io-index\""),
        "{b}"
    );
    assert!(
        b.contains(
            "checksum = \"6bf85fd39652e740bf60f46f4cda9492c3a9ad75880575bf14960f775cb74a1c\""
        ),
        "{b}"
    );
}

/// A pin that brings a predicate the adapter does not implement fails here, not silently in extraction.
#[test]
fn the_compiled_query_has_no_predicate_the_adapter_ignores_wrongly() {
    let q = tier1::python::query();
    // the four pinned patterns and the adapter's one
    assert_eq!(q.pattern_count(), 5);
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

/// The compiled query is built once per process and language: an extractor made for each indexer (a test builds hundreds) reuses it, and it
/// is the same query as a fresh compile of the Spec (the 60-second rule: the JavaScript compile alone is about 80 ms).
#[test]
fn every_extractor_of_a_language_reuses_one_compiled_query() {
    for spec in tier1::SPECS {
        let (a, b) = (tier1::StaticQuery::new(spec), tier1::StaticQuery::new(spec));
        assert!(std::ptr::eq(a.query(), b.query()), "{}", spec.id);
        let fresh = spec.query();
        assert_eq!(
            a.query().capture_names(),
            fresh.capture_names(),
            "{}",
            spec.id
        );
        assert_eq!(
            a.query().pattern_count(),
            fresh.pattern_count(),
            "{}",
            spec.id
        );
    }
    // another language has its own
    let (py, go) = (
        tier1::StaticQuery::new(&tier1::python::SPEC),
        tier1::StaticQuery::new(&tier1::go::SPEC),
    );
    assert!(!std::ptr::eq(py.query(), go.query()));
}

#[test]
fn no_tier1_source_names_a_resolved_status() {
    let mut scanned = 0;
    for e in std::fs::read_dir(crate_dir().join("src/tier1")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "rs") {
            scanned += 1;
            assert!(
                !std::fs::read_to_string(&p)
                    .unwrap()
                    .contains("Status::Resolved"),
                "{}",
                p.display()
            );
        }
    }
    assert!(
        scanned >= 5,
        "mod, python, go, java and javascript are scanned: {scanned}"
    );
}

/// A test-only resolver of the target kind: it owns '.ptr' files, each holding a site that names Circle, and resolves it to
/// the Python class.
struct PointsAtPython;

impl Extractor for PointsAtPython {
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
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE language = 'python' AND name = 'Circle'",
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
fn a_resolved_edge_to_a_tier1_symbol_is_refused() {
    let base = tmp("tier1/target_guard");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "app/shapes.py", "class Circle:\n    pass\n");
    put(&root, "note.ptr", "x\n");
    let d = Dispatch::new(vec![
        Box::new(tier1::python::extractor()),
        Box::new(PointsAtPython),
    ]);
    let mut ix = indexer_with(&root, &data, d);
    let e = ix
        .sweep()
        .expect_err("a tier-2 site resolved to a tier-1 symbol is refused");
    let text = e.to_string();
    assert!(
        matches!(e, StoreError::Invalid(_))
            && text.contains("app/shapes.py")
            && text.contains("tier 1"),
        "{text}"
    );
    drop(ix);
    assert_eq!(empty_graph_version(&data), 0);
    assert_eq!(
        count(
            &data,
            "SELECT (SELECT count(*) FROM symbols) + (SELECT count(*) FROM edges) + (SELECT count(*) FROM files)"
        ),
        0
    );
}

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

#[test]
fn a_resolver_mutant_that_proves_a_tier1_site_fails_the_update() {
    let base = tmp("tier1/site_guard");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.py", "def f():\n    pass\n\nf()\n");
    let d = Dispatch::new(vec![Box::new(ResolvesEverything(
        tier1::python::extractor(),
    ))]);
    let mut ix = indexer_with(&root, &data, d);
    let e = ix
        .sweep()
        .expect_err("a resolved edge from a tier-1 site is refused");
    assert!(
        matches!(e, StoreError::Invalid(_))
            && e.to_string().contains("a.py")
            && e.to_string().contains("tier 1"),
        "{e}"
    );
    drop(ix);
    assert_eq!(empty_graph_version(&data), 0);
    assert_eq!(count(&data, "SELECT count(*) FROM symbols"), 0);
}

// ================================================================ Markdown beside Tier 1

#[test]
fn markdown_file_links_to_tier1_and_ownerless_files_stay_resolved() {
    let (_, data) = build(
        "md_links",
        &[
            ("app/shapes.py", "class Circle:\n    pass\n\n\nx = 1\n"),
            ("notes.txt", "one\ntwo\n"),
            ("cfg.yml", "a: 1\nb: 2\n"),
            (
                "guide.md",
                "# Guide\n\n[shapes](app/shapes.py) [notes](notes.txt) [cfg](cfg.yml)\n\n`app/shapes.py:3`, `notes.txt:2` and `cfg.yml:1`\n",
            ),
        ],
    );
    let e = edges_of(&data, "guide.md");
    assert_eq!(e.len(), 6, "{e:?}");
    for line in &e {
        assert!(line.contains("|resolved|NULL|md."), "{line}");
    }
    assert_eq!(
        rows(
            &data,
            "SELECT path, kind FROM edge_targets WHERE path = 'app/shapes.py' ORDER BY kind"
        ),
        [["app/shapes.py", "@file"], ["app/shapes.py", "@line"]]
    );
}

#[test]
fn markdown_path_name_into_python_is_a_candidate_or_not_extracted() {
    let (_, data) = build(
        "md_symbols",
        &[
            ("app/shapes.py", "class Circle:\n    pass\n"),
            (
                "app/twins.py",
                "class Twin:\n    pass\n\ndef Twin2():\n    pass\n",
            ),
            ("web/a.ts", "export class Widget {}\n"),
            (
                "guide.md",
                "# G\n\n`app/shapes.py#Circle`, `app/shapes.py#Nope`, `web/a.ts#Widget` and `web/a.ts#Missing`\n",
            ),
        ],
    );
    let e = edges_of(&data, "guide.md");
    assert_eq!(e.len(), 4, "{e:?}");
    let circle = e
        .iter()
        .find(|l| l.contains("app/shapes.py:Circle"))
        .unwrap();
    assert!(
        circle.contains("|candidate|short_name|md.mention|"),
        "{circle}"
    );
    let nope = e
        .iter()
        .find(|l| l.contains("|unresolved|not_extracted|"))
        .unwrap();
    assert!(nope.contains("md.mention"), "{nope}");
    let widget = e.iter().find(|l| l.contains("web/a.ts:Widget")).unwrap();
    assert!(
        widget.contains("|resolved|NULL|"),
        "a .ts path#Name is unchanged: {widget}"
    );
    let missing = e
        .iter()
        .find(|l| l.contains("|unresolved|no_such_target|"))
        .unwrap();
    assert!(missing.contains("md.mention"), "{missing}");
    // not_extracted is not drift
    let drift = Reader::open(&data)
        .unwrap()
        .read(provemap_engine::markdown::drift)
        .unwrap()
        .value;
    assert_eq!(
        drift.len(),
        1,
        "only the missing .ts name is drift: {drift:?}"
    );
    assert_eq!(drift[0].1, Reason::NoSuchTarget);
}

/// Circle, helper and area spelled in Rust, TypeScript, Python and Markdown, each in its own folder.
fn collision_files() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct Circle;\n\npub fn helper() {}\n\nimpl Circle {\n    pub fn area(&self) {}\n}\n\npub fn run(c: &Circle) {\n    helper();\n    c.area();\n}\n",
        ),
        ("web/package.json", "{\"name\":\"web\"}\n"),
        ("web/tsconfig.json", "{}\n"),
        (
            "web/shapes.ts",
            "export class Circle {\n  area(): number {\n    return 1;\n  }\n}\n\nexport function helper(): void {}\n\nhelper();\n",
        ),
        (
            "py/shapes.py",
            "class Circle:\n    def area(self):\n        return 0\n\ndef helper():\n    pass\n\ndef run(c):\n    helper()\n    c.area()\n",
        ),
        (
            "go/shapes.go",
            "package shapes\n\ntype Circle struct{}\n\nfunc helper() {}\n\nfunc (c Circle) area() {}\n\nfunc run(c Circle) {\n\thelper()\n\tc.area()\n}\n",
        ),
        (
            "java/shapes/Circle.java",
            "package shapes;\n\npublic class Circle {\n    public void area() {}\n\n    public static void helper() {}\n\n    public static void run(Circle c) {\n        helper();\n        c.area();\n    }\n}\n",
        ),
        (
            "js/shapes.js",
            "export class Circle {\n  area() {\n    return 1;\n  }\n}\n\nexport function helper() {}\n\nexport function run(c) {\n  helper();\n  c.area();\n}\n",
        ),
        (
            "docs/guide.md",
            "# Guide\n\nSee `Circle()` and `helper()`.\n",
        ),
    ]
}

#[test]
fn candidates_of_a_code_site_stay_in_its_own_partition_and_markdown_sees_all() {
    let (_, data) = build("collisions", &collision_files());
    let cross = rows(
        &data,
        "SELECT e.site_path, t.path FROM edges e JOIN edge_targets t ON t.site_path = e.site_path AND t.site_start = e.site_start
         AND t.site_end = e.site_end AND t.site_kind = e.site_kind
         JOIN files fs ON fs.path = e.site_path JOIN files ft ON ft.path = t.path
         WHERE fs.language <> 'markdown' AND fs.language <> ft.language",
    );
    assert!(cross.is_empty(), "{cross:?}");
    assert_eq!(
        edges_of(&data, "py/shapes.py")
            .iter()
            .filter(|l| l.contains("py.name"))
            .count(),
        2
    );
    let py_helper = edges_of(&data, "py/shapes.py");
    assert!(
        py_helper
            .iter()
            .any(|l| l.contains("|candidate|short_name|py.name|")
                && l.ends_with("py/shapes.py:helper")),
        "{py_helper:?}"
    );
    let doc = edges_of(&data, "docs/guide.md");
    let circle = doc
        .iter()
        .find(|l| l.contains("Circle"))
        .expect("a mention of Circle");
    assert!(circle.contains("|candidate|"), "{circle}");
    for t in [
        "py/shapes.py:Circle",
        "web/shapes.ts:Circle",
        "src/lib.rs:Circle",
        "go/shapes.go:Circle",
        "java/shapes/Circle.java:shapes.Circle",
        "js/shapes.js:Circle",
    ] {
        assert!(circle.contains(t), "{t} missing from {circle}");
    }
    let helper = doc.iter().find(|l| l.contains("helper")).unwrap();
    for t in [
        "py/shapes.py:helper",
        "web/shapes.ts:helper",
        "src/lib.rs:helper",
        "go/shapes.go:helper",
        "java/shapes/Circle.java:shapes.Circle.helper",
        "js/shapes.js:helper",
    ] {
        assert!(helper.contains(t), "{t} missing from {helper}");
    }
    // the JavaScript sites name their own partition only: helper() and the qualified c.area()
    let js = edges_of(&data, "js/shapes.js");
    assert_eq!(js.len(), 2, "{js:?}");
    assert!(js.iter().all(|l| l.contains("|js.name|")), "{js:?}");
    assert!(
        js.iter().all(|l| l
            .split('|')
            .next_back()
            .unwrap()
            .split(" | ")
            .all(|t| t.starts_with("js/"))),
        "{js:?}"
    );
    // the Go and Java sites name their own partition only: the call helper() and the qualified call c.area(), and in Go the type names
    let go = edges_of(&data, "go/shapes.go");
    assert_eq!(go.len(), 4, "{go:?}");
    assert!(go.iter().all(|l| l.contains("|go.name|")), "{go:?}");
    assert!(
        go.iter().all(|l| l
            .split('|')
            .next_back()
            .unwrap()
            .split(" | ")
            .all(|t| t.starts_with("go/"))),
        "{go:?}"
    );
    let java = edges_of(&data, "java/shapes/Circle.java");
    assert_eq!(java.len(), 2, "{java:?}");
    assert!(java.iter().all(|l| l.contains("|java.name|")), "{java:?}");
    assert!(
        java.iter().all(|l| l
            .split('|')
            .next_back()
            .unwrap()
            .split(" | ")
            .all(|t| t.starts_with("java/"))),
        "{java:?}"
    );
    for id in ["python", "go", "java", "javascript"] {
        assert_eq!(
            count(
                &data,
                &format!(
                    "SELECT count(*) FROM edges e JOIN files f ON f.path = e.site_path WHERE f.language = '{id}' AND e.status = 'resolved'"
                )
            ),
            0,
            "{id}"
        );
    }
}

// ================================================================ Python behaviour beyond the fixture rows

#[test]
fn constants_never_become_call_targets_and_super_is_a_plain_site() {
    let (_, data) = build(
        "constants",
        &[(
            "a.py",
            "NAME = 1\n\nclass A(B):\n    def m(self):\n        super().m()\n        NAME()\n\nA().m()\n",
        )],
    );
    let e = edges_of(&data, "a.py");
    // NAME() has a constant target only: unresolved, not a candidate
    assert!(
        e.iter().any(|l| l.contains("|unresolved|no_such_target|")),
        "{e:?}"
    );
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edge_targets WHERE kind = 'constant'"
        ),
        0
    );
    let sites = rows(
        &data,
        "SELECT name, qualifier FROM sites WHERE path = 'a.py' ORDER BY start",
    );
    assert_eq!(
        sites,
        [
            ["super", "NULL"],
            ["m", "NULL"],
            ["NAME", "NULL"],
            ["A", "NULL"],
            ["m", "NULL"]
        ]
    );
}

#[test]
fn constructs_outside_the_contract_give_no_row_and_no_edge() {
    let text = "import os\nfrom m import f as g\nimport a.b as c\n\n@deco\nclass K(Base, metaclass=M):\n    attr = 1\n    other: int = 2\n\nx, y = 1, 2\nz += 1\nf()()\nfns[0]()\n(lambda: 1)()\nif True:\n    nested = 3\n";
    let (syms, sites) = extract("a.py", text);
    let got: Vec<String> = syms
        .iter()
        .map(|s| format!("{}|{}", s.kind, s.qualified_name))
        .collect();
    // the module-level names of a tuple and of an `if` block are definitions since 2026-12-29
    assert_eq!(
        got,
        ["class|K", "constant|x", "constant|y", "constant|nested"],
        "{got:?}"
    );
    let names: Vec<&str> = sites.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["f"],
        "only the inner call of f()() is a site: {names:?}"
    );
}

#[test]
fn qualifiers_are_dotted_identifier_chains_only() {
    let (_, sites) = extract(
        "a.py",
        "a.b.m()\nobj[0].n()\n'x'.join(y)\nf(x).p()\nself.q()\n",
    );
    let got: Vec<(String, Option<String>)> = sites
        .iter()
        .map(|s| (s.name.clone(), s.qualifier.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("m".into(), Some("a.b".into())),
            ("n".into(), None),
            ("join".into(), None),
            ("f".into(), None),
            ("p".into(), None),
            ("q".into(), Some("self".into())),
        ]
    );
}

#[test]
fn a_candidate_set_above_ten_is_unresolved_with_the_count() {
    let mut files: Vec<(String, String)> = (0..12)
        .map(|i| (format!("m{i}.py"), "def dup():\n    pass\n".to_string()))
        .collect();
    files.push(("c.py".into(), "dup()\nx.dup()\n".into()));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let (_, data) = build("many", &refs);
    let e = edges_of(&data, "c.py");
    assert_eq!(e.len(), 2, "{e:?}");
    for l in &e {
        assert!(l.contains("|unresolved|ambiguous_name|py.name|12|"), "{l}");
    }
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edge_targets WHERE site_path = 'c.py'"
        ),
        0
    );
}

#[test]
fn deep_nesting_completes_without_a_stack_overflow() {
    // 20,000 nested calls: the traversal of the tree and the receiver walk use an explicit stack
    let calls = format!("{}x{}\n", "f(".repeat(20_000), ")".repeat(20_000));
    let started = std::time::Instant::now();
    let (_, sites) = extract("deep.py", &calls);
    assert_eq!(sites.len(), 20_000);
    // nested scopes need one more column of indentation each, so n levels are n²/2 bytes: 20,000 do not fit the 4 MiB file limit
    // (about 2,800 do), and the grammar's own indentation stack fails at 513 levels. 500 levels parse and are all kept with their
    // qualified names; 2,500 (3 MB) complete within the parse limit, with no stack overflow, and every definition is under the ERROR
    // the grammar raises, so none is kept.
    let nested = |depth: usize| {
        let mut text = String::new();
        for i in 0..depth {
            text.push_str(&format!("{}def f{i}():\n", " ".repeat(i)));
        }
        text.push_str(&format!("{}return 1\n", " ".repeat(depth)));
        extract("deep.py", &text).0
    };
    let syms = nested(500);
    assert_eq!(syms.len(), 500);
    assert_eq!(
        syms[499].qualified_name,
        (0..500)
            .map(|i| format!("f{i}"))
            .collect::<Vec<_>>()
            .join(".")
    );
    assert_eq!(syms[499].parent, Some(498));
    assert_eq!(
        nested(2_500).len(),
        0,
        "every definition of the over-deep file is under an ERROR"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

// ================================================================ owner rule F1 and malformed input

fn dump_tree(text: &str) -> tree_sitter::Tree {
    let mut p = tree_sitter::Parser::new();
    p.set_language(&tree_sitter_python::LANGUAGE.into())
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

/// The recovery the contract's abnormal rows rely on: checked first, so that a grammar that recovers otherwise revises the contract
/// instead of the assertion.
#[test]
fn the_broken_fixture_recovers_as_the_contract_assumes() {
    let text =
        std::fs::read_to_string(crate_dir().join("tests/fixtures/python/app/broken.py")).unwrap();
    let tree = dump_tree(&text);
    let (mut defs, mut errors) = (vec![], vec![]);
    find(tree.root_node(), "function_definition", &mut defs);
    find(tree.root_node(), "ERROR", &mut errors);
    assert_eq!(defs.len(), 2, "{}", tree.root_node().to_sexp());
    assert!(
        defs.iter().all(|d| !inside_error(*d)),
        "{}",
        tree.root_node().to_sexp()
    );
    assert_eq!(errors.len(), 1, "{}", tree.root_node().to_sexp());
    let broken = defs[1];
    assert_eq!(
        broken
            .child_by_field_name("name")
            .unwrap()
            .utf8_text(text.as_bytes())
            .unwrap(),
        "broken"
    );
    let mut n = errors[0];
    let mut between = vec![];
    while let Some(p) = n.parent() {
        if p.id() == broken.id() {
            break;
        }
        between.push(p.kind());
        n = p;
    }
    assert!(
        broken.start_byte() <= errors[0].start_byte() && errors[0].end_byte() <= broken.end_byte(),
        "{}",
        tree.root_node().to_sexp()
    );
    assert!(
        !between
            .iter()
            .any(|k| ["function_definition", "class_definition"].contains(k)),
        "{between:?}"
    );
}

/// An independent oracle for a site's kind: with its own tree walk, the innermost class, function or file scope of every ERROR or
/// missing node is marked, and a site is marked when its own chain of scopes holds a marked one.
fn oracle_marked(text: &str, name_start: usize) -> bool {
    let tree = dump_tree(text);
    let scope =
        |n: tree_sitter::Node<'_>| ["function_definition", "class_definition"].contains(&n.kind());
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
    let mut marked_chain = marked.contains(&usize::MAX);
    loop {
        if scope(n) && marked.contains(&n.id()) {
            marked_chain = true;
        }
        match n.parent() {
            Some(p) => n = p,
            None => break,
        }
    }
    marked_chain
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
fn an_error_marks_only_its_own_scope_chain() {
    let file =
        std::fs::read_to_string(crate_dir().join("tests/fixtures/python/app/broken.py")).unwrap();
    let (_, data) = build("f1_broken", &[("broken.py", &file)]);
    let e = edges_of(&data, "broken.py");
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(
        e[0].contains("|calls.call|unresolved|no_such_target|py.name|"),
        "{e:?}"
    );
    assert!(
        e[1].contains("|calls.call.err|unresolved|parse_error|py.name|"),
        "{e:?}"
    );
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM symbols WHERE kind = 'function'"
        ),
        2
    );
    check_error_invariants(&data, &file, "broken.py");
}

#[test]
fn a_swallowing_error_keeps_the_invariants_and_repair_equals_a_full_rebuild() {
    let broken = "cfg = (1 +\ndef swallowed():\n    return nothing_defined(4)\n\ndef after():\n    return nothing_defined(5)\n";
    let base = tmp("tier1/f1_swallow");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "s.py", broken);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    check_error_invariants(&data, broken, "s.py");
    let swallowed = count(
        &data,
        "SELECT count(*) FROM symbols WHERE name = 'swallowed'",
    ) == 1;
    let four = rows(
        &data,
        "SELECT s.start, e.reason FROM sites s JOIN edges e ON e.site_path = s.path AND e.site_start = s.start WHERE s.name = 'nothing_defined' AND s.start < 60",
    );
    if !swallowed {
        assert!(four.iter().all(|r| r[1] == "parse_error"), "{four:?}");
    }
    // repair: the closed expression restores the absence claim and the symbol, and the graph equals a full rebuild
    let repaired = "cfg = (1 + 2)\ndef swallowed():\n    return nothing_defined(4)\n\ndef after():\n    return nothing_defined(5)\n";
    put(&root, "s.py", repaired);
    ix.update(&["s.py".into()]).unwrap();
    drop(ix);
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM symbols WHERE name = 'swallowed'"
        ),
        1
    );
    let e = edges_of(&data, "s.py");
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(
        e.iter().all(|l| l.contains("|unresolved|no_such_target|")),
        "{e:?}"
    );
    check_error_invariants(&data, repaired, "s.py");
    assert_eq!(common::dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn an_error_in_a_definitions_body_keeps_the_symbol_and_drops_nothing_outside_it() {
    let text =
        "class C:\n    def a(self):\n        return )\n\n    def b(self):\n        return 1\n";
    let (syms, _) = extract("c.py", text);
    let got: Vec<String> = syms.iter().map(|s| s.qualified_name.clone()).collect();
    assert_eq!(got, ["C", "C.a", "C.b"], "{got:?}");
}

// ================================================================ incremental edits of the contract

fn fixture_graph(name: &str) -> (PathBuf, PathBuf, provemap_engine::index::Indexer<Dispatch>) {
    let base = tmp(&format!("tier1/{name}"));
    let (root, data) = (base.join("root"), base.join("data"));
    install("python", &root);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    (root, data, ix)
}

fn edge_at(data: &Path, file: &str, name: &str) -> String {
    edges_of(data, file)
        .into_iter()
        .find(|l| l.contains(name))
        .unwrap_or_else(|| panic!("no edge with {name} in {file}"))
}

fn full_dump(root: &Path, data: &Path) -> String {
    let mut ix = indexer_with(root, data, mixed());
    ix.sweep().unwrap();
    drop(ix);
    common::dump(data)
}

/// Each edit of the contract starts from the fixture as it is: the answer after it, and equality with a full rebuild.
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

#[test]
fn deleting_the_twin_makes_the_helper_site_a_short_name() {
    let (_, data) = edited("edit_delete", |root| {
        std::fs::remove_file(root.join("app/legacy.py")).unwrap();
        vec!["app/legacy.py".into()]
    });
    let l = edge_at(&data, "app/shapes.py", "app/shapes.py:helper");
    assert!(
        l.contains("|candidate|short_name|") && l.ends_with("app/shapes.py:helper"),
        "{l}"
    );
}

#[test]
fn renaming_the_helper_leaves_the_twin_and_moves_the_inner_target() {
    let (_, data) = edited("edit_rename", |root| {
        let t = std::fs::read_to_string(root.join("app/shapes.py")).unwrap();
        put(
            root,
            "app/shapes.py",
            t.replacen("def helper(x):", "def helper2(x):", 1),
        );
        vec!["app/shapes.py".into()]
    });
    let e = edges_of(&data, "app/shapes.py");
    let site1 = e
        .iter()
        .find(|l| l.contains("|candidate|short_name|") && l.ends_with("app/legacy.py:helper"))
        .unwrap_or_else(|| panic!("{e:?}"));
    assert!(
        site1.contains("py.name") && !site1.contains("app/shapes.py:helper"),
        "{site1}"
    );
    let inner = e
        .iter()
        .find(|l| l.ends_with("app/shapes.py:helper2.inner"))
        .unwrap_or_else(|| panic!("{e:?}"));
    assert!(inner.contains("|candidate|short_name|py.name|"), "{inner}");
}

#[test]
fn a_second_circle_makes_the_construction_ambiguous() {
    let (_, data) = edited("edit_add", |root| {
        put(root, "app/more.py", "class Circle:\n    pass\n");
        vec!["app/more.py".into()]
    });
    let c = edge_at(&data, "app/main.py", "app/shapes.py:Circle");
    assert!(
        c.contains("|candidate|ambiguous_name|") && c.contains("app/more.py:Circle"),
        "{c}"
    );
}

// ================================================================ the query tools

#[test]
fn explore_relations_and_status_answer_for_the_python_fixture() {
    let (_, data, _ix) = fixture_graph("mcp");
    let v = ask(
        &data,
        "explore",
        json!({"query": "area", "languages": ["python"]}),
    );
    let items = v["items"].as_array().unwrap();
    let names: BTreeSet<&str> = items
        .iter()
        .filter(|i| i["kind"] == "method")
        .map(|i| i["qualified_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["Circle.area", "Shape.area"]),
        "{items:?}"
    );
    for i in items.iter().filter(|i| i["kind"] == "method") {
        assert_eq!(i["in_counts"]["candidate"], json!(2), "{i}");
        assert_eq!(i["in_counts"]["resolved"], json!(0), "{i}");
    }
    let key =
        json!({"path": "app/shapes.py", "kind": "class", "qualified_name": "Circle", "ordinal": 0});
    let r = ask(
        &data,
        "relations",
        json!({"target": key, "direction": "in"}),
    );
    let edges = r["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 1, "{r}");
    assert_eq!(edges[0]["from"]["path"], json!("app/main.py"));
    assert_eq!(edges[0]["status"], json!("candidate"));
    assert_eq!(edges[0]["reason"], json!("short_name"));
    assert_eq!(edges[0]["decider"], json!("py.name"));
    let s = ask(&data, "status", json!({}));
    let python = s["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "python")
        .unwrap()
        .clone();
    assert_eq!(
        (
            python["kind"].as_str(),
            python["tier"].as_i64(),
            python["files"].as_i64()
        ),
        (Some("programming"), Some(1), Some(5))
    );
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edges e JOIN files f ON f.path = e.site_path WHERE f.language = 'python' AND e.status = 'resolved'"
        ),
        0
    );
}

// ================================================================ the specs, and the expanding mixed fixture

#[test]
fn every_capture_of_a_pinned_query_has_a_row_or_is_ignored() {
    assert_eq!(
        tier1::SPECS.iter().map(|s| s.id).collect::<Vec<_>>(),
        tier1::IDS
    );
    for spec in tier1::SPECS {
        for n in spec.query().capture_names() {
            let listed = *n == "name"
                || spec.defs.iter().any(|(s, _)| s == n)
                || spec.refs.iter().any(|(s, _, _)| s == n)
                || spec.ignored.contains(n);
            assert!(
                listed,
                "{}: the capture {n:?} of the pinned tags.scm has no row and is not listed as ignored",
                spec.id
            );
        }
    }
}

// ================================================================ Go and Java (tier1-adapter.md §3, rows go and java)

/// What differs between the two languages in the shared tests.
struct Lang {
    id: &'static str,
    spec: &'static tier1::Spec,
    fixture: &'static str,
    decider: &'static str,
    /// Two files, the second calling what the first defines.
    a: (&'static str, &'static str),
    b: (&'static str, &'static str),
    owned: &'static [&'static str],
    unowned: &'static [&'static str],
    /// Every extension the detector's data lists for the label.
    extensions: &'static [&'static str],
    /// The class, function and method scope kinds of the grammar (an independent oracle of the error marks).
    scopes: &'static [&'static str],
    language: fn() -> tree_sitter::Language,
    broken: &'static str,
    /// A file, its text, the name it defines and that symbol's qualified name: what a Markdown mention can name.
    named: (&'static str, &'static str, &'static str, &'static str),
    patterns: usize,
}

const GO: Lang = Lang {
    id: "go",
    spec: &tier1::go::SPEC,
    fixture: "go",
    decider: "go.name",
    a: ("a.go", "package a\n\nfunc f() {}\n"),
    b: ("b.go", "package a\n\nfunc g() {\n\tf()\n}\n"),
    owned: &["a.go", "pkg/mod.go", "한글/그래프.go"],
    unowned: &[
        "a.rs", "a.ts", "a.md", "a.txt", "go", "a.go.txt", "Makefile", "a.gox",
    ],
    extensions: &[".go"],
    scopes: &["function_declaration", "method_declaration"],
    language: || tree_sitter_go::LANGUAGE.into(),
    broken: "app/broken.go",
    named: (
        "app/shapes.go",
        "package app\n\ntype Circle struct{}\n",
        "Circle",
        "Circle",
    ),
    patterns: 14,
};

const JAVA: Lang = Lang {
    id: "java",
    spec: &tier1::java::SPEC,
    fixture: "java",
    decider: "java.name",
    a: ("A.java", "class A {\n    void f() {}\n}\n"),
    b: (
        "B.java",
        "class B {\n    void g() {\n        f();\n    }\n}\n",
    ),
    owned: &["A.java", "pkg/B.java", "한글/그래프.java", "x.jav", "x.jsh"],
    unowned: &[
        "a.rs",
        "a.ts",
        "a.md",
        "a.txt",
        "java",
        "A.java.txt",
        "Makefile",
        "a.javax",
    ],
    extensions: &[".java", ".jav", ".jsh"],
    scopes: &[
        "class_declaration",
        "interface_declaration",
        "enum_declaration",
        "record_declaration",
        "annotation_type_declaration",
        "method_declaration",
        "constructor_declaration",
    ],
    language: || tree_sitter_java::LANGUAGE.into(),
    broken: "app/Broken.java",
    named: (
        "app/Circle.java",
        "package app;\n\nclass Circle {\n}\n",
        "Circle",
        "app.Circle",
    ),
    patterns: 9,
};

const NEW_LANGS: [&Lang; 2] = [&GO, &JAVA];

/// The facts of a text through the shared adapter, alone, for one language.
fn extract_in(
    l: &Lang,
    path: &str,
    text: &str,
) -> (Vec<provemap_engine::model::Symbol>, Vec<Site>) {
    tier1::StaticQuery::new(l.spec)
        .extract(l.id, path, text)
        .unwrap()
}

fn lang_row(data: &Path, id: &str) -> Value {
    ask(data, "status", json!({}))["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == id)
        .unwrap_or_else(|| panic!("no {id} row"))
        .clone()
}

#[test]
fn go_and_java_are_tier_one_recorded_in_the_partitions_and_never_prove() {
    for l in NEW_LANGS {
        assert_eq!(tier1::StaticQuery::new(l.spec).tier(), 1, "{}", l.id);
        let (_, data) = build(
            &format!("tier_{}", l.id),
            &[(l.a.0, l.a.1), (l.b.0, l.b.1), ("n.txt", "x\n")],
        );
        let v = ask(&data, "status", json!({}));
        assert_eq!(v["partitions"][l.id], json!(1), "{}", l.id);
        let row = lang_row(&data, l.id);
        assert_eq!(
            (
                row["kind"].as_str(),
                row["tier"].as_i64(),
                row["files"].as_i64()
            ),
            (Some("programming"), Some(1), Some(2)),
            "{}",
            l.id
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
            ) > 0,
            "{}: the call of the other file is a candidate",
            l.id
        );
    }
    assert_eq!(tier1::IDS, ["go", "java", "javascript", "python"]);
}

#[test]
fn go_and_java_own_only_the_paths_the_detector_gives_them() {
    for l in NEW_LANGS {
        let x = tier1::StaticQuery::new(l.spec);
        for p in l.owned {
            assert_eq!(x.language(p), Some(l.id), "{p}");
            assert_eq!(x.owner(p), Some(l.id), "{p}");
        }
        for p in l.unowned {
            assert_eq!(x.language(p), None, "{p}");
        }
    }
}

/// No extension of Go or Java needs content to be decided, so no file of either keeps its label without an owner (the contract's
/// rule for such extensions has nothing to apply to here); the test fails if a data update adds one.
#[test]
fn go_and_java_have_no_extension_that_needs_content() {
    for l in NEW_LANGS {
        for e in l.extensions {
            let p = format!("x{e}");
            assert_eq!(provemap_engine::detect::detect(&p, ""), l.id, "{p}");
        }
        let mut undecided: Vec<&str> = provemap_engine::detect::table::EXTENSIONS
            .iter()
            .filter(|(e, langs)| {
                langs
                    .iter()
                    .any(|i| provemap_engine::detect::table::LANGS[*i as usize].id == l.id)
                    && provemap_engine::detect::detect(&format!("x{e}"), "") != l.id
            })
            .map(|(e, _)| *e)
            .collect();
        undecided.sort();
        assert!(
            undecided.is_empty(),
            "{}: extensions decided by content: {undecided:?}",
            l.id
        );
    }
}

#[test]
fn the_go_and_java_pins_and_spec_digests_are_bumped_together() {
    // (grammar commit, BLAKE3 of the compiled tags text, Spec digest, extractor version, resolver version)
    const GO_PIN: (&str, &str, &str, u32, u32) = (
        "1547678a9da59885853f5f5cc8a99cc203fa2e2c",
        "144b2b17084b1c575f4bdfed6fc9f64f560cb5fa1972ea5978d73d105f206b5b",
        "48ee8f9547a18f78e47fb76edb69a228dbb9987588479904cae727000e19cb9a",
        2,
        1,
    );
    const JAVA_PIN: (&str, &str, &str, u32, u32) = (
        "e4705f1491030829f80bd0792acbe31a2e0d0c2f",
        "3c4bd3266e7f92e8a83bc20bb50117c44a65df89565688999bfbcc0e4d84c297",
        "082aaa82c2e7be2fe52589a5b338a3fdca6029dce98beda25079de4af9fed4b0",
        2,
        2,
    );
    let components: std::collections::BTreeMap<&str, u32> = provemap_engine::data_dir::COMPONENTS
        .iter()
        .copied()
        .collect();
    for (l, pin) in [(&GO, GO_PIN), (&JAVA, JAVA_PIN)] {
        let spec = l.spec;
        assert_eq!(spec.grammar_commit, pin.0, "{}", l.id);
        assert_eq!(
            blake3::hash(spec.tags.as_bytes()).to_hex().to_string(),
            pin.1,
            "{}: the grammar's tags.scm changed: bump the versions",
            l.id
        );
        assert_eq!(
            spec.digest(),
            pin.2,
            "{}: the Spec tables changed: bump the versions",
            l.id
        );
        assert_eq!(
            (spec.extractor_version, spec.resolver_version),
            (pin.3, pin.4)
        );
        assert_eq!(
            components[format!("extractor.{}", l.id).as_str()],
            spec.extractor_version
        );
        assert_eq!(
            components[format!("resolver.{}", l.id).as_str()],
            spec.resolver_version
        );
    }
}

fn lock_blocks(name: &str) -> Vec<String> {
    let lock = std::fs::read_to_string(crate_dir().join("../../Cargo.lock"))
        .unwrap()
        .replace("\r\n", "\n");
    lock.split("\n[[package]]\n")
        .filter(|b| b.contains(&format!("name = \"{name}\"")))
        .map(str::to_string)
        .collect()
}

/// Each grammar pin names one source and no other package of that name: Go a registry crate with the checksum of the published
/// file, Java the owner fork at the commit of its release tag.
#[test]
fn cargo_lock_holds_one_go_grammar_and_one_java_grammar_from_the_pinned_sources() {
    let go = lock_blocks("tree-sitter-go");
    assert_eq!(go.len(), 1, "{go:?}");
    assert!(go[0].contains("version = \"0.25.0\""), "{}", go[0]);
    assert!(
        go[0].contains("source = \"registry+https://github.com/rust-lang/crates.io-index\""),
        "{}",
        go[0]
    );
    assert!(
        go[0].contains(
            "checksum = \"c8560a4d2f835cc0d4d2c2e03cbd0dde2f6114b43bc491164238d333e28b16ea\""
        ),
        "{}",
        go[0]
    );
    let java = lock_blocks("tree-sitter-java");
    assert_eq!(java.len(), 1, "{java:?}");
    assert!(java[0].contains("version = \"3.1.0\""), "{}", java[0]);
    assert!(
        java[0].contains("source = \"git+https://github.com/wotjr1649/tree-sitter-java?rev=e4705f1491030829f80bd0792acbe31a2e0d0c2f#e4705f1491030829f80bd0792acbe31a2e0d0c2f\""),
        "{}",
        java[0]
    );
}

#[test]
fn the_go_and_java_queries_have_no_predicate_the_adapter_ignores_wrongly() {
    for l in NEW_LANGS {
        let q = l.spec.query();
        assert_eq!(q.pattern_count(), l.patterns, "{}", l.id);
        for i in 0..q.pattern_count() {
            assert!(q.property_predicates(i).is_empty(), "{} pattern {i}", l.id);
            for p in q.general_predicates(i) {
                assert!(
                    ["strip!", "set-adjacent!", "select-adjacent!"].contains(&&*p.operator),
                    "{} pattern {i}: {}",
                    l.id,
                    p.operator
                );
            }
        }
    }
}

/// Tier 1 delegating to a resolver that proves: the update fails and a fresh graph stays unchanged (Go and Java).
#[test]
fn a_resolver_mutant_that_proves_a_go_or_java_site_fails_the_update() {
    for l in NEW_LANGS {
        let base = tmp(&format!("tier1/site_guard_{}", l.id));
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, l.a.0, l.a.1);
        put(&root, l.b.0, l.b.1);
        let d = Dispatch::new(vec![Box::new(ResolvesEverything(tier1::StaticQuery::new(
            l.spec,
        )))]);
        let mut ix = indexer_with(&root, &data, d);
        let e = ix
            .sweep()
            .expect_err("a resolved edge from a tier-1 site is refused");
        assert!(
            matches!(e, StoreError::Invalid(_))
                && e.to_string().contains(l.b.0)
                && e.to_string().contains("tier 1"),
            "{}: {e}",
            l.id
        );
        drop(ix);
        assert_eq!(empty_graph_version(&data), 0, "{}", l.id);
        assert_eq!(count(&data, "SELECT count(*) FROM symbols"), 0);
    }
}

/// A test-only resolver of the target kind owns '.ptr' files, each holding a site that names Circle, and resolves it to the first
/// symbol of the given language that has that name.
struct PointsAt(&'static str);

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
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE language = ?1 AND name = 'Circle'",
            [self.0],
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

#[test]
fn a_resolved_edge_to_a_go_or_java_symbol_is_refused() {
    for l in NEW_LANGS {
        let base = tmp(&format!("tier1/target_guard_{}", l.id));
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, l.named.0, l.named.1);
        put(&root, "note.ptr", "x\n");
        let d = Dispatch::new(vec![
            Box::new(tier1::StaticQuery::new(l.spec)),
            Box::new(PointsAt(l.id)),
        ]);
        let mut ix = indexer_with(&root, &data, d);
        let e = ix
            .sweep()
            .expect_err("a tier-2 site resolved to a tier-1 symbol is refused");
        let text = e.to_string();
        assert!(
            matches!(e, StoreError::Invalid(_))
                && text.contains(l.named.0)
                && text.contains("tier 1"),
            "{}: {text}",
            l.id
        );
        drop(ix);
        assert_eq!(empty_graph_version(&data), 0);
    }
}

#[test]
fn markdown_links_and_path_name_mentions_of_go_and_java_files() {
    for l in NEW_LANGS {
        let (path, text, name, qualified) = l.named;
        let guide = format!(
            "# Guide\n\n[the file]({path}) and `{path}:3`\n\n`{path}#{name}` and `{path}#Nope`\n"
        );
        let (_, data) = build(
            &format!("md_{}", l.id),
            &[(path, text), ("guide.md", &guide)],
        );
        let e = edges_of(&data, "guide.md");
        assert_eq!(e.len(), 4, "{}: {e:?}", l.id);
        // the file link and the line mention stay resolved by the file rule
        assert_eq!(
            e.iter()
                .filter(|x| x.contains("|resolved|NULL|md."))
                .count(),
            2,
            "{}: {e:?}",
            l.id
        );
        assert!(
            e.iter()
                .any(|x| x.contains("|candidate|short_name|md.mention|")
                    && x.ends_with(&format!("{path}:{qualified}"))),
            "{}: {e:?}",
            l.id
        );
        assert!(
            e.iter()
                .any(|x| x.contains("|unresolved|not_extracted|md.mention|")),
            "{}: {e:?}",
            l.id
        );
        let drift = Reader::open(&data)
            .unwrap()
            .read(provemap_engine::markdown::drift)
            .unwrap()
            .value;
        assert!(
            drift.is_empty(),
            "{}: not_extracted is no drift: {drift:?}",
            l.id
        );
    }
}

// ---------------------------------------------------------------- Go and Java behaviour beyond the fixture rows

fn kinds_and_names(syms: &[provemap_engine::model::Symbol]) -> Vec<String> {
    syms.iter()
        .map(|s| format!("{}|{}", s.kind, s.qualified_name))
        .collect()
}

#[test]
fn go_methods_are_qualified_by_their_receiver_and_types_take_their_kind_from_the_type_field() {
    let text = "package a\n\ntype (\n\tS struct{}\n\tI interface{}\n\tT int\n\tG[P any] struct{}\n)\n\nfunc (s S) A() {}\nfunc (s *S) B() {}\nfunc (g *G[P]) C() {}\nfunc (S) D() {}\nfunc (_ *S) E() {}\n\nfunc F() {}\n";
    let (syms, _) = extract_in(&GO, "a.go", text);
    assert_eq!(
        kinds_and_names(&syms),
        [
            "struct|S",
            "interface|I",
            "type|T",
            "struct|G",
            "method|S.A",
            "method|S.B",
            "method|G.C",
            "method|S.D",
            "method|S.E",
            "function|F",
        ]
    );
    assert!(syms.iter().all(|s| s.parent.is_none()));
}

#[test]
fn a_go_symbol_has_one_row_however_many_doc_comments_precede_it() {
    let text =
        "package a\n\n// one\n// two\nfunc f() {}\n\n// about m\n// more\nfunc (r R) m() {}\n";
    let (syms, _) = extract_in(&GO, "a.go", text);
    assert_eq!(kinds_and_names(&syms), ["function|f", "method|R.m"]);
}

#[test]
fn java_names_come_from_the_package_and_every_enclosing_declaration() {
    let text = "package a.b;\n\nclass Outer {\n    class Inner {\n        void m() {\n            class Local {\n                void n() {}\n            }\n        }\n    }\n\n    enum E {\n        X;\n\n        class InEnum {}\n    }\n}\n\ninterface I {\n    void p();\n}\n";
    let (syms, _) = extract_in(&JAVA, "A.java", text);
    assert_eq!(
        kinds_and_names(&syms),
        [
            "class|a.b.Outer",
            "class|a.b.Outer.Inner",
            "method|a.b.Outer.Inner.m",
            "class|a.b.Outer.Inner.m.Local",
            "method|a.b.Outer.Inner.m.Local.n",
            "enum|a.b.Outer.E",
            "class|a.b.Outer.E.InEnum",
            "interface|a.b.I",
            "method|a.b.I.p",
        ]
    );
    // the parent is the nearest enclosing declaration that has a symbol
    let parent_of = |q: &str| {
        let s = syms.iter().find(|s| s.qualified_name == q).unwrap();
        s.parent.map(|p| syms[p].qualified_name.clone())
    };
    assert_eq!(parent_of("a.b.Outer.E.InEnum"), Some("a.b.Outer.E".into()));
    assert_eq!(parent_of("a.b.Outer"), None);
    assert_eq!(parent_of("a.b.I.p"), Some("a.b.I".into()));
    // without a package the names start at the outermost class
    let (syms, _) = extract_in(&JAVA, "B.java", "class C {\n    void a() {}\n}\n");
    assert_eq!(kinds_and_names(&syms), ["class|C", "method|C.a"]);
}

#[test]
fn java_extends_implements_and_new_resolve_by_kind() {
    let (_, data) = build(
        "java_kinds",
        &[
            (
                "I.java",
                "interface I {}\nclass L {}\nclass K extends L implements I {}\n",
            ),
            ("X.java", "class I {}\ninterface L {}\n"),
            (
                "J.java",
                "interface J extends I, M {}\nclass N {\n    void n() {\n        new K();\n    }\n}\n",
            ),
        ],
    );
    let e = rows(
        &data,
        "SELECT site_path, site_kind, status, reason, (SELECT group_concat(t.path || ':' || t.kind, ' | ') FROM edge_targets t WHERE t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_kind = e.site_kind) FROM edges e WHERE site_path IN ('I.java', 'J.java') ORDER BY site_path, site_start",
    );
    let lines: Vec<String> = e.iter().map(|r| r.join("|")).collect();
    assert_eq!(
        lines,
        [
            "I.java|extends.class|candidate|short_name|I.java:class",
            "I.java|implements.implementation|candidate|short_name|I.java:interface",
            "J.java|implements.implementation|candidate|short_name|I.java:interface",
            "J.java|implements.implementation|unresolved|no_such_target|NULL",
            "J.java|type_ref.class|candidate|short_name|I.java:class",
        ],
        "{lines:#?}"
    );
}

/// A `permits` list is a `type_list` too, so the pinned pattern for `implements` matches it; its names are not implemented
/// interfaces and give no site (review of 9be4b56, F2).
#[test]
fn a_java_permits_list_gives_no_implements_site() {
    let java = "sealed interface S permits A, B {}\nfinal class A implements S {}\nfinal class B implements S {}\nsealed class P permits Q {}\nfinal class Q extends P {}\ninterface J extends S, T {}\n";
    let (_, sites) = extract_in(&JAVA, "S.java", java);
    let got: Vec<(&str, &str)> = sites
        .iter()
        .map(|s| (s.kind.as_str(), s.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("implements.implementation", "S"),
            ("implements.implementation", "S"),
            ("extends.class", "P"),
            ("implements.implementation", "S"),
            ("implements.implementation", "T"),
        ],
        "only implements and an interface's extends lists are sites, not permits: {got:?}"
    );
}

#[test]
fn go_and_java_constructs_outside_the_contract_give_no_row_and_no_edge() {
    let go = "package a\n\nimport \"fmt\"\n\nvar v = 1\nconst c = 2\n\ntype K struct {\n\tfield Other\n}\n\ntype Al = Other\n\ntype I interface {\n\tM()\n}\n\nfunc f() {\n\tg := func() {}\n\tg()\n\tf()()\n\tfns[0]()\n\tgo h()\n\tdefer k()\n}\n";
    let (syms, sites) = extract_in(&GO, "a.go", go);
    // package-level `var` and `const` are definitions since 2026-12-29
    assert_eq!(
        kinds_and_names(&syms),
        [
            "variable|v",
            "constant|c",
            "struct|K",
            "interface|I",
            "function|f"
        ]
    );
    let names: Vec<&str> = sites.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["Other", "Other", "g", "f", "h", "k"],
        "the field type and the aliased type are sites, the alias name is dropped, f()() and fns[0]() give only their inner call: {names:?}"
    );
    let java = "package a;\n\nenum Color { RED }\n\nrecord P(int x) {}\n\nclass K {\n    int field;\n\n    K() {}\n\n    void m() {\n        new a.B();\n        new Gen<String>();\n        List<String> xs = null;\n        xs.size();\n    }\n}\n";
    let (syms, sites) = extract_in(&JAVA, "K.java", java);
    // `enum` and `record` are definitions since 2026-12-29
    assert_eq!(
        kinds_and_names(&syms),
        ["enum|a.Color", "record|a.P", "class|a.K", "method|a.K.m"]
    );
    let got: Vec<(&str, Option<&str>)> = sites
        .iter()
        .map(|s| (s.name.as_str(), s.qualifier.as_deref()))
        .collect();
    assert_eq!(got, [("size", Some("xs"))], "{got:?}");
}

#[test]
fn go_and_java_qualifiers_are_receiver_chains_only() {
    let go = "package a\n\nfunc f() {\n\ta.b.m()\n\tobj[0].n()\n\tg(x).p()\n\t(h).q()\n\tself.r()\n\tvar t pkg.Type\n}\n";
    let (_, sites) = extract_in(&GO, "a.go", go);
    let got: Vec<(&str, Option<&str>)> = sites
        .iter()
        .map(|s| (s.name.as_str(), s.qualifier.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            ("m", Some("a.b")),
            ("n", None),
            ("g", None),
            ("p", None),
            ("q", None),
            ("r", Some("self")),
            ("Type", Some("pkg")),
        ],
        "{got:?}"
    );
    let java = "class A {\n    void f() {\n        a.b.m();\n        obj.get(0).n();\n        this.q();\n        super.r();\n        new B().s();\n        g();\n        \"x\".length();\n    }\n}\n";
    let (_, sites) = extract_in(&JAVA, "A.java", java);
    let got: Vec<(&str, Option<&str>)> = sites
        .iter()
        .map(|s| (s.name.as_str(), s.qualifier.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            ("m", Some("a.b")),
            ("get", Some("obj")),
            ("n", None),
            ("q", Some("this")),
            ("r", Some("super")),
            ("B", None),
            ("s", None),
            ("g", None),
            ("length", None),
        ],
        "{got:?}"
    );
}

#[test]
fn a_go_or_java_candidate_set_above_ten_is_unresolved_with_the_count() {
    for (l, many, caller) in [
        (
            &GO,
            (|i: usize| {
                (
                    format!("m{i}.go"),
                    "package a\n\nfunc dup() {}\n".to_string(),
                )
            }) as fn(usize) -> (String, String),
            ("c.go", "package a\n\nfunc c() {\n\tdup()\n\tx.dup()\n}\n"),
        ),
        (
            &JAVA,
            |i| {
                (
                    format!("M{i}.java"),
                    format!("class M{i} {{\n    void dup() {{}}\n}}\n"),
                )
            },
            (
                "C.java",
                "class C {\n    void c() {\n        dup();\n        x.dup();\n    }\n}\n",
            ),
        ),
    ] {
        let mut files: Vec<(String, String)> = (0..12).map(many).collect();
        files.push((caller.0.into(), caller.1.into()));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_, data) = build(&format!("many_{}", l.id), &refs);
        let e = edges_of(&data, caller.0);
        assert_eq!(e.len(), 2, "{}: {e:?}", l.id);
        for line in &e {
            assert!(
                line.contains(&format!("|unresolved|ambiguous_name|{}|12|", l.decider)),
                "{line}"
            );
        }
        assert_eq!(
            count(
                &data,
                &format!(
                    "SELECT count(*) FROM edge_targets WHERE site_path = '{}'",
                    caller.0
                )
            ),
            0
        );
    }
}

#[test]
fn go_and_java_deep_nesting_completes_without_a_stack_overflow() {
    // 20,000 nested calls: the walk of the tree and the receiver walk use an explicit stack
    let started = std::time::Instant::now();
    let calls = format!("{}x{}", "f(".repeat(20_000), ")".repeat(20_000));
    let go = format!("package a\n\nfunc g() {{\n\t{calls}\n}}\n");
    let (syms, sites) = extract_in(&GO, "deep.go", &go);
    assert_eq!((syms.len(), sites.len()), (1, 20_000));
    let java = format!("class D {{\n    void g() {{\n        {calls};\n    }}\n}}\n");
    let (syms, sites) = extract_in(&JAVA, "D.java", &java);
    assert_eq!((syms.len(), sites.len()), (2, 20_000));
    // 5,000 nested blocks in Go hold no definition but must not overflow either
    let blocks = format!(
        "package a\n\nfunc g() {{\n{}{}}}\n",
        "{".repeat(5_000),
        "}".repeat(5_000)
    );
    assert_eq!(extract_in(&GO, "blocks.go", &blocks).0.len(), 1);
    // 500 nested classes are all kept with their qualified names (a Java file has no indentation limit)
    let mut nested = String::new();
    for i in 0..500 {
        nested.push_str(&format!("class C{i} {{\n"));
    }
    nested.push_str(&"}\n".repeat(500));
    let (syms, _) = extract_in(&JAVA, "N.java", &nested);
    assert_eq!(syms.len(), 500);
    assert_eq!(
        syms[499].qualified_name,
        (0..500)
            .map(|i| format!("C{i}"))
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

// ---------------------------------------------------------------- Go and Java: owner rule F1 and malformed input

fn tree_of(l: &Lang, text: &str) -> tree_sitter::Tree {
    let mut p = tree_sitter::Parser::new();
    p.set_language(&(l.language)()).unwrap();
    p.parse(text, None).unwrap()
}

fn broken_text(l: &Lang) -> String {
    std::fs::read_to_string(
        crate_dir()
            .join("tests/fixtures")
            .join(l.fixture)
            .join(l.broken),
    )
    .unwrap()
}

/// The recovery the contract's abnormal rows rely on, checked first so that a grammar that recovers otherwise revises the contract
/// instead of the assertion: the two functions or methods of the file lie outside every ERROR, and every ERROR or missing node lies
/// inside the second, with no scope between.
#[test]
fn the_broken_go_and_java_fixtures_recover_as_the_contract_assumes() {
    for l in NEW_LANGS {
        let text = broken_text(l);
        let tree = tree_of(l, &text);
        let sexp = tree.root_node().to_sexp();
        let kind = if l.id == "go" {
            "function_declaration"
        } else {
            "method_declaration"
        };
        let (mut defs, mut errors) = (vec![], vec![]);
        find(tree.root_node(), kind, &mut defs);
        let mut stack = vec![tree.root_node()];
        while let Some(n) = stack.pop() {
            if n.is_error() || n.is_missing() {
                errors.push(n);
            }
            let mut c = n.walk();
            stack.extend(n.children(&mut c));
        }
        assert_eq!(defs.len(), 2, "{}: {sexp}", l.id);
        assert!(defs.iter().all(|d| !inside_error(*d)), "{}: {sexp}", l.id);
        assert!(
            !errors.is_empty(),
            "{}: the file has an error: {sexp}",
            l.id
        );
        let broken = defs[1];
        assert_eq!(
            broken
                .child_by_field_name("name")
                .unwrap()
                .utf8_text(text.as_bytes())
                .unwrap(),
            "broken",
            "{}",
            l.id
        );
        for e in &errors {
            assert!(
                broken.start_byte() <= e.start_byte() && e.end_byte() <= broken.end_byte(),
                "{}: an error outside the second definition: {sexp}",
                l.id
            );
            let mut n = *e;
            while let Some(p) = n.parent() {
                if p.id() == broken.id() {
                    break;
                }
                assert!(
                    !l.scopes.contains(&p.kind()),
                    "{}: {} between: {sexp}",
                    l.id,
                    p.kind()
                );
                n = p;
            }
        }
    }
}

/// An independent oracle for a site's kind (see oracle_marked): the scope kinds are the language's.
fn oracle_marked_in(l: &Lang, text: &str, name_start: usize) -> bool {
    let tree = tree_of(l, text);
    let scope = |n: tree_sitter::Node<'_>| l.scopes.contains(&n.kind());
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

fn check_error_invariants_in(l: &Lang, data: &Path, text: &str, file: &str) {
    for r in rows(
        data,
        &format!(
            "SELECT s.start, s.kind, e.status, e.reason FROM sites s JOIN edges e ON e.site_path = s.path AND e.site_start = s.start AND e.site_end = s.end AND e.site_kind = s.kind WHERE s.path = '{file}'"
        ),
    ) {
        let start: usize = r[0].parse().unwrap();
        let marked = oracle_marked_in(l, text, start);
        assert_eq!(
            r[1].ends_with(".err"),
            marked,
            "{}: site kind {} at {start}",
            l.id,
            r[1]
        );
        if marked {
            assert_ne!(
                r[3], "no_such_target",
                "{}: a site whose chain holds an ERROR never claims absence: {r:?}",
                l.id
            );
        }
    }
}

#[test]
fn an_error_marks_only_its_own_scope_chain_in_go_and_java() {
    for l in NEW_LANGS {
        let text = broken_text(l);
        let file = format!("broken.{}", if l.id == "go" { "go" } else { "java" });
        let (_, data) = build(&format!("f1_broken_{}", l.id), &[(&file, &text)]);
        let e = edges_of(&data, &file);
        assert_eq!(e.len(), 2, "{}: {e:?}", l.id);
        assert!(
            e[0].contains(&format!(
                "|calls.call|unresolved|no_such_target|{}|",
                l.decider
            )),
            "{e:?}"
        );
        assert!(
            e[1].contains(&format!(
                "|calls.call.err|unresolved|parse_error|{}|",
                l.decider
            )),
            "{e:?}"
        );
        let want = if l.id == "go" { 2 } else { 3 };
        assert_eq!(
            count(&data, "SELECT count(*) FROM symbols"),
            want,
            "{}",
            l.id
        );
        check_error_invariants_in(l, &data, &text, &file);
    }
}

#[test]
fn a_swallowing_error_in_go_or_java_keeps_the_invariants_and_repair_equals_a_full_rebuild() {
    let cases = [
        (
            &GO,
            "s.go",
            "package a\n\nvar cfg = (1 +\nfunc swallowed() {\n\tnothingDefined(4)\n}\n\nfunc after() {\n\tnothingDefined(5)\n}\n",
            "package a\n\nvar cfg = (1 + 2)\nfunc swallowed() {\n\tnothingDefined(4)\n}\n\nfunc after() {\n\tnothingDefined(5)\n}\n",
        ),
        (
            &JAVA,
            "S.java",
            "package a;\n\nclass S {\n    int cfg = (1 +\n    void swallowed() {\n        nothingDefined(4);\n    }\n\n    void after() {\n        nothingDefined(5);\n    }\n}\n",
            "package a;\n\nclass S {\n    int cfg = (1 + 2);\n    void swallowed() {\n        nothingDefined(4);\n    }\n\n    void after() {\n        nothingDefined(5);\n    }\n}\n",
        ),
    ];
    for (l, file, broken, repaired) in cases {
        let base = tmp(&format!("tier1/f1_swallow_{}", l.id));
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, file, broken);
        let mut ix = indexer_with(&root, &data, mixed());
        ix.sweep().unwrap();
        check_error_invariants_in(l, &data, broken, file);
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
            assert!(
                four.iter().all(|r| r[1] == "parse_error"),
                "{}: {four:?}",
                l.id
            );
        }
        put(&root, file, repaired);
        ix.update(&[file.into()]).unwrap();
        drop(ix);
        assert_eq!(
            count(
                &data,
                "SELECT count(*) FROM symbols WHERE name = 'swallowed'"
            ),
            1,
            "{}",
            l.id
        );
        let e = edges_of(&data, file);
        assert_eq!(e.len(), 2, "{}: {e:?}", l.id);
        assert!(
            e.iter().all(|x| x.contains("|unresolved|no_such_target|")),
            "{}: {e:?}",
            l.id
        );
        check_error_invariants_in(l, &data, repaired, file);
        assert_eq!(
            common::dump(&data),
            full_dump(&root, &base.join("full")),
            "{}",
            l.id
        );
    }
}

#[test]
fn an_error_in_a_go_or_java_body_keeps_the_symbol_and_drops_nothing_outside_it() {
    let (syms, _) = extract_in(
        &GO,
        "a.go",
        "package a\n\nfunc a() {\n\tx := )\n}\n\nfunc b() {}\n",
    );
    assert_eq!(kinds_and_names(&syms), ["function|a", "function|b"]);
    let (syms, _) = extract_in(
        &JAVA,
        "C.java",
        "class C {\n    void a() {\n        int y = );\n    }\n\n    void b() {}\n}\n",
    );
    assert_eq!(
        kinds_and_names(&syms),
        ["class|C", "method|C.a", "method|C.b"]
    );
}

// ---------------------------------------------------------------- Go and Java: the incremental edits of the contract

fn lang_graph(
    l: &Lang,
    name: &str,
) -> (PathBuf, PathBuf, provemap_engine::index::Indexer<Dispatch>) {
    let base = tmp(&format!("tier1/{name}"));
    let (root, data) = (base.join("root"), base.join("data"));
    install(l.fixture, &root);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    (root, data, ix)
}

/// Each edit starts from the fixture as it is: the answer after it, and equality with a full rebuild.
fn edited_in(l: &Lang, name: &str, edit: impl FnOnce(&Path) -> Vec<String>) -> (PathBuf, PathBuf) {
    let (root, data, mut ix) = lang_graph(l, name);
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

#[test]
fn go_edits_move_the_answers_and_equal_a_full_rebuild() {
    let (_, data) = edited_in(&GO, "go_delete", |root| {
        std::fs::remove_file(root.join("app/legacy.go")).unwrap();
        vec!["app/legacy.go".into()]
    });
    let l = edge_at(&data, "app/shapes.go", "app/shapes.go:helper");
    assert!(
        l.contains("|candidate|short_name|") && l.ends_with("app/shapes.go:helper"),
        "{l}"
    );
    let (_, data) = edited_in(&GO, "go_rename", |root| {
        let t = std::fs::read_to_string(root.join("app/shapes.go")).unwrap();
        put(
            root,
            "app/shapes.go",
            t.replacen("func helper() {}", "func helper2() {}", 1),
        );
        vec!["app/shapes.go".into()]
    });
    let e = edges_of(&data, "app/shapes.go");
    assert!(
        e.iter()
            .any(|l| l.contains("|candidate|short_name|go.name|")
                && l.ends_with("app/legacy.go:helper")),
        "{e:?}"
    );
    let (_, data) = edited_in(&GO, "go_container", |root| {
        let t = std::fs::read_to_string(root.join("app/shapes.go")).unwrap();
        put(
            root,
            "app/shapes.go",
            t.replacen("type Square struct{}", "type Plaza struct{}", 1),
        );
        vec!["app/shapes.go".into()]
    });
    assert_eq!(
        rows(
            &data,
            "SELECT e.status, e.reason FROM edges e WHERE e.site_path = 'app/shapes.go' AND e.site_start = (SELECT start FROM sites WHERE path = 'app/shapes.go' AND name = 'Square')"
        ),
        [["unresolved", "no_such_target"]],
        "the receiver Square names nothing now"
    );
    let (_, data) = edited_in(&GO, "go_add", |root| {
        put(root, "app/more.go", "package app\n\ntype Circle struct{}\n");
        vec!["app/more.go".into()]
    });
    let c = edge_at(&data, "app/shapes.go", "app/more.go:Circle");
    assert!(c.contains("|candidate|ambiguous_name|"), "{c}");
}

#[test]
fn java_edits_move_the_answers_and_equal_a_full_rebuild() {
    let (_, data) = edited_in(&JAVA, "java_delete", |root| {
        std::fs::remove_file(root.join("other/Legacy.java")).unwrap();
        vec!["other/Legacy.java".into()]
    });
    let e = edges_of(&data, "app/Circle.java");
    assert!(
        e.iter()
            .any(|l| l.contains("|candidate|short_name|java.name|")
                && l.ends_with("app/Util.java:app.Util.helper")),
        "the unqualified helper(1) has one target now: {e:?}"
    );
    assert!(
        e.iter()
            .any(|l| l.contains("|candidate|receiver_unknown|java.name|")
                && l.ends_with("app/Util.java:app.Util.helper")),
        "Util.helper keeps its qualifier and has one target: {e:?}"
    );
    let (_, data) = edited_in(&JAVA, "java_rename", |root| {
        let t = std::fs::read_to_string(root.join("app/Util.java")).unwrap();
        put(
            root,
            "app/Util.java",
            t.replacen("helper(int x)", "helper2(int x)", 1),
        );
        vec!["app/Util.java".into()]
    });
    let e = edges_of(&data, "app/Circle.java");
    assert!(
        e.iter()
            .filter(|l| l.contains("other/Legacy.java:other.Legacy.helper"))
            .count()
            == 2
            && !e.iter().any(|l| l.contains("app/Util.java")),
        "the helper sites target the two overloads of Legacy only: {e:?}"
    );
    let (_, data) = edited_in(&JAVA, "java_container", |root| {
        let t = std::fs::read_to_string(root.join("app/Circle.java")).unwrap();
        put(
            root,
            "app/Circle.java",
            t.replacen("static class Inner {", "static class Nested {", 1),
        );
        vec!["app/Circle.java".into()]
    });
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM symbols WHERE qualified_name = 'app.Circle.Nested.go'"
        ),
        1
    );
    let (_, data) = edited_in(&JAVA, "java_add", |root| {
        put(root, "app/More.java", "package app;\n\nclass Circle {\n}\n");
        vec!["app/More.java".into()]
    });
    let c = edge_at(&data, "app/Main.java", "app/Circle.java:app.Circle");
    assert!(
        c.contains("|candidate|ambiguous_name|") && c.contains("app/More.java:app.Circle"),
        "{c}"
    );
}

// ---------------------------------------------------------------- Go and Java: the query tools

#[test]
fn explore_relations_and_status_answer_for_the_go_and_java_fixtures() {
    let in_counts = |v: &Value, kind: &str| -> BTreeSet<String> {
        let items = v["items"].as_array().unwrap();
        items
            .iter()
            .filter(|i| i["kind"] == kind)
            .map(|i| {
                assert_eq!(i["in_counts"]["candidate"], json!(2), "{i}");
                assert_eq!(i["in_counts"]["resolved"], json!(0), "{i}");
                i["qualified_name"].as_str().unwrap().to_string()
            })
            .collect()
    };
    // Go: two methods named Area, each reached by the two qualified calls c.Area()
    let (_, data, _ix) = lang_graph(&GO, "mcp_go");
    let v = ask(
        &data,
        "explore",
        json!({"query": "Area", "languages": ["go"]}),
    );
    assert_eq!(
        in_counts(&v, "method"),
        BTreeSet::from(["Circle.Area".to_string(), "Square.Area".to_string()]),
        "{v}"
    );
    let key = json!({"path": "app/shapes.go", "kind": "struct", "qualified_name": "Circle", "ordinal": 0});
    let r = ask(
        &data,
        "relations",
        json!({"target": key, "direction": "in"}),
    );
    let edges = r["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2, "{r}");
    for e in edges {
        assert_eq!(e["from"]["path"], json!("app/shapes.go"));
        assert_eq!(
            (&e["status"], &e["reason"], &e["decider"]),
            (&json!("candidate"), &json!("short_name"), &json!("go.name")),
            "{e}"
        );
    }
    let go = lang_row(&data, "go");
    assert_eq!(
        (
            go["kind"].as_str(),
            go["tier"].as_i64(),
            go["files"].as_i64()
        ),
        (Some("programming"), Some(1), Some(5))
    );
    // Java: the methods named area, and the two constructions of Circle
    let (_, data, _ix) = lang_graph(&JAVA, "mcp_java");
    let v = ask(
        &data,
        "explore",
        json!({"query": "area", "languages": ["java"]}),
    );
    assert_eq!(
        in_counts(&v, "method"),
        BTreeSet::from(["app.Circle.area".to_string(), "app.Shape.area".to_string()]),
        "{v}"
    );
    let key = json!({"path": "app/Circle.java", "kind": "class", "qualified_name": "app.Circle", "ordinal": 0});
    let r = ask(
        &data,
        "relations",
        json!({"target": key, "direction": "in"}),
    );
    let edges = r["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2, "{r}");
    for e in edges {
        assert_eq!(e["from"]["path"], json!("app/Main.java"));
        assert_eq!(
            (&e["status"], &e["reason"], &e["decider"]),
            (
                &json!("candidate"),
                &json!("short_name"),
                &json!("java.name")
            ),
            "{e}"
        );
    }
    let java = lang_row(&data, "java");
    assert_eq!(
        (
            java["kind"].as_str(),
            java["tier"].as_i64(),
            java["files"].as_i64()
        ),
        (Some("programming"), Some(1), Some(7))
    );
}

// ================================================================ file-level declarations are definitions (owner decision 2026-12-29)

#[test]
fn a_go_package_level_var_or_const_is_a_definition() {
    // locals, those of a function literal at package level too, and the blank name are none
    let (syms, _) = extract_in(
        &GO,
        "a.go",
        concat!(
            "package a\n",
            "\n",
            "var Limit = 10\n",
            "\n",
            "const Name = \"n\"\n",
            "\n",
            "var a, b = 1, 2\n",
            "\n",
            "var (\n",
            "\tx = 1\n",
            "\ty int\n",
            "\t_ = x\n",
            ")\n",
            "\n",
            "const (\n",
            "\tA = iota\n",
            "\tB\n",
            "\t_\n",
            "\tC\n",
            ")\n",
            "\n",
            "const d, _ = 1, 2\n",
            "\n",
            "const one, two, three = 1, 2, 3\n",
            "const _, known = 1, 2\n",
            "\n",
            "const (\n",
            "\tfirst, second = 3, 4\n",
            "\tnext, later\n",
            ")\n",
            "\n",
            "var _ I = (*T)(nil)\n",
            "\n",
            "type T struct{ F int }\n",
            "\n",
            "var handler = func() {\n",
            "\tvar inner = 1\n",
            "\tconst deep = 2\n",
            "}\n",
            "\n",
            "func F(p int) int {\n",
            "\tvar local = 1\n",
            "\tconst fixed = 2\n",
            "\tshort := 3\n",
            "\tfor i := range 3 {\n",
            "\t}\n",
            "\treturn Limit\n",
            "}\n",
        ),
    );
    assert_eq!(
        kinds_and_names(&syms),
        [
            "variable|Limit",
            "constant|Name",
            "variable|a",
            "variable|b",
            "variable|x",
            "variable|y",
            "constant|A",
            "constant|B",
            "constant|C",
            "constant|d",
            "constant|one",
            "constant|two",
            "constant|three",
            "constant|known",
            "constant|first",
            "constant|second",
            "constant|next",
            "constant|later",
            "struct|T",
            "variable|handler",
            "function|F",
        ]
    );
}

/// The filter for locals is for the adapter's own patterns: what a pinned pattern captures stays a definition in a body
/// too, here an `export` of an assignment that a function holds. A local of each language stays out.
#[test]
fn what_a_pinned_pattern_captures_stays_a_definition_in_a_body() {
    let js = "function pending() {\n  export default cached = 3;\n}\nexport default ordinary = 4;\nfunction f() {\n  const local = 1;\n  var hidden = 2;\n}\n";
    let (syms, _) = tier1::javascript::extractor()
        .extract("javascript", "a.js", js)
        .unwrap();
    assert_eq!(
        kinds_and_names(&syms),
        [
            "function|pending",
            "constant|pending.cached",
            "constant|ordinary",
            "function|f",
        ]
    );
    let (syms, _) = extract("a.py", "def f():\n    local = 1\n");
    assert_eq!(kinds_and_names(&syms), ["function|f"]);
    let (syms, _) = extract_in(&GO, "a.go", "package a\n\nfunc F() {\n\tvar local = 1\n}\n");
    assert_eq!(kinds_and_names(&syms), ["function|F"]);
    let (syms, _) = extract_in(
        &JAVA,
        "A.java",
        "class A {\n    void m() {\n        int local = 1;\n    }\n}\n",
    );
    assert_eq!(kinds_and_names(&syms), ["class|A", "method|A.m"]);

    // stored, and found by the name
    use provemap_engine::confine::Root;
    use provemap_engine::fresh::Freshness;
    use provemap_engine::query::answer::{self, Cache, View};
    let (root, data) = build("pinned_in_a_body", &[("a.js", js)]);
    assert_eq!(
        rows(
            &data,
            "SELECT kind, qualified_name FROM symbols WHERE name = 'cached' AND kind = 'constant'"
        ),
        [["constant", "pending.cached"]]
    );
    let root = Root::new(&root).unwrap();
    let cache = Cache::default();
    let text = Reader::open(&data)
        .unwrap()
        .read(|c| {
            let seen = Freshness::default();
            answer::answer(c, &root, &cache, "pending.cached", View::Uses, &seen)
        })
        .unwrap()
        .value
        .text;
    assert!(text.contains("\ncached  constant  a.js:2\n"), "{text}");
}

#[test]
fn a_java_enum_or_record_is_a_definition_at_the_top_and_nested() {
    // no field, no enum constant, no record component; a type declared in a body is one as a local class is, with its
    // members; an annotation type is not one of the two
    let (syms, _) = extract_in(
        &JAVA,
        "A.java",
        concat!(
            "package a;\n",
            "\n",
            "public class A {\n",
            "    static final int LIMIT = 10;\n",
            "    int field;\n",
            "\n",
            "    enum E {\n",
            "        ONE, TWO;\n",
            "\n",
            "        void e() {}\n",
            "    }\n",
            "\n",
            "    record R(int x) {\n",
            "        R {\n",
            "            record InCompact() {}\n",
            "        }\n",
            "\n",
            "        static int shared = 1;\n",
            "\n",
            "        int twice() {\n",
            "            return x;\n",
            "        }\n",
            "    }\n",
            "\n",
            "    interface In {\n",
            "        enum OfInterface { Y }\n",
            "\n",
            "        record Also() {}\n",
            "    }\n",
            "\n",
            "    A() {\n",
            "        record InConstructor() {}\n",
            "    }\n",
            "\n",
            "    static {\n",
            "        enum InStatic { Z }\n",
            "    }\n",
            "\n",
            "    {\n",
            "        record InInitializer() {}\n",
            "    }\n",
            "\n",
            "    Runnable run = () -> {\n",
            "        record InLambda() {}\n",
            "    };\n",
            "\n",
            "    void m(int k) {\n",
            "        int local = 1;\n",
            "        record Local(int y) {\n",
            "            int half() {\n",
            "                return y / 2;\n",
            "            }\n",
            "\n",
            "            record Deeper() {}\n",
            "        }\n",
            "        enum Kind {\n",
            "            W;\n",
            "\n",
            "            void k() {}\n",
            "        }\n",
            "        switch (k) {\n",
            "            case 1:\n",
            "                record InSwitch() {}\n",
            "                break;\n",
            "            default:\n",
            "                break;\n",
            "        }\n",
            "        class Helper {\n",
            "            record OfLocalClass() {}\n",
            "\n",
            "            void help() {}\n",
            "        }\n",
            "    }\n",
            "}\n",
            "\n",
            "enum Top { X }\n",
            "\n",
            "record Pair(int l, int r) implements I {}\n",
            "\n",
            "@interface Mark {}\n",
        ),
    );
    assert_eq!(
        kinds_and_names(&syms),
        [
            "class|a.A",
            "enum|a.A.E",
            "method|a.A.E.e",
            "record|a.A.R",
            "record|a.A.R.InCompact",
            "method|a.A.R.twice",
            "interface|a.A.In",
            "enum|a.A.In.OfInterface",
            "record|a.A.In.Also",
            "record|a.A.A.InConstructor",
            "enum|a.A.InStatic",
            "record|a.A.InInitializer",
            "record|a.A.InLambda",
            "method|a.A.m",
            "record|a.A.m.Local",
            "method|a.A.m.Local.half",
            "record|a.A.m.Local.Deeper",
            "enum|a.A.m.Kind",
            "method|a.A.m.Kind.k",
            "record|a.A.m.InSwitch",
            "class|a.A.m.Helper",
            "record|a.A.m.Helper.OfLocalClass",
            "method|a.A.m.Helper.help",
            "enum|a.Top",
            "record|a.Pair",
        ]
    );
    let parent_of = |q: &str| {
        let s = syms.iter().find(|s| s.qualified_name == q).unwrap();
        s.parent.map(|p| syms[p].qualified_name.clone())
    };
    assert_eq!(parent_of("a.A.E.e"), Some("a.A.E".into()));
    assert_eq!(parent_of("a.A.R.twice"), Some("a.A.R".into()));
    assert_eq!(parent_of("a.A.m.Local"), Some("a.A.m".into()));
    assert_eq!(parent_of("a.A.m.Local.half"), Some("a.A.m.Local".into()));
    assert_eq!(parent_of("a.A.m.Kind.k"), Some("a.A.m.Kind".into()));
    assert_eq!(parent_of("a.A.m.Helper.help"), Some("a.A.m.Helper".into()));
    assert_eq!(
        parent_of("a.A.m.Helper.OfLocalClass"),
        Some("a.A.m.Helper".into())
    );
}

#[test]
fn a_java_construction_may_name_a_record_and_no_enum() {
    let (_, data) = build(
        "java_records",
        &[
            ("R.java", "record R(int x) {}\nenum Top { X }\n"),
            (
                "U.java",
                "class U {\n    void m() {\n        new R(1);\n        new Top();\n    }\n}\nclass K extends R {}\n",
            ),
        ],
    );
    let e = edges_of(&data, "U.java");
    assert_eq!(e.len(), 3, "{e:?}");
    assert!(
        e[0].ends_with("|type_ref.class|candidate|short_name|java.name|NULL|R.java:R"),
        "{e:?}"
    );
    assert!(
        e[1].ends_with("|type_ref.class|unresolved|no_such_target|java.name|NULL|NULL"),
        "{e:?}"
    );
    assert!(
        e[2].ends_with("|extends.class|unresolved|no_such_target|java.name|NULL|NULL"),
        "{e:?}"
    );
}

/// A record holds its methods as a class does: a path from it takes the calls it holds itself, not those of its methods.
#[test]
fn a_path_from_a_java_record_takes_no_call_of_its_methods() {
    use provemap_engine::confine::Root;
    use provemap_engine::fresh::Freshness;
    use provemap_engine::query::answer::{self, Cache};
    let (root, data) = build(
        "java_record_path",
        &[(
            "H.java",
            "class T {\n    static void helper() {}\n}\nrecord R(int x) {\n    void m() {\n        helper();\n    }\n}\n",
        )],
    );
    let root = Root::new(&root).unwrap();
    let cache = Cache::default();
    let text = Reader::open(&data)
        .unwrap()
        .read(|c| answer::answer(c, &root, &cache, "R -> helper", None, &Freshness::default()))
        .unwrap()
        .value
        .text;
    assert!(text.contains("no linked path from R to T.helper"), "{text}");
}

/// A candidate is found by name and kind, not by scope: every record of a name is one, the body that declares it included.
#[test]
fn a_java_construction_lists_the_records_of_its_name_whatever_body_declares_them() {
    let (_, data) = build(
        "java_local_record",
        &[
            ("R.java", "record R(int x) {}\n"),
            (
                "Driver.java",
                concat!(
                    "class Driver {\n",
                    "    void elsewhere() {\n",
                    "        new R(0);\n",
                    "    }\n",
                    "\n",
                    "    void m() {\n",
                    "        record R(int x) {}\n",
                    "        new R(1);\n",
                    "    }\n",
                    "\n",
                    "    void only() {\n",
                    "        record L(int x) {}\n",
                    "        new L(2);\n",
                    "    }\n",
                    "}\n",
                ),
            ),
        ],
    );
    let e = edges_of(&data, "Driver.java");
    assert_eq!(e.len(), 3, "{e:?}");
    for edge in &e[..2] {
        assert!(
            edge.ends_with(
                "|type_ref.class|candidate|ambiguous_name|java.name|NULL|Driver.java:Driver.m.R | R.java:R"
            ),
            "{e:?}"
        );
    }
    assert!(
        e[2].ends_with(
            "|type_ref.class|candidate|short_name|java.name|NULL|Driver.java:Driver.only.L"
        ),
        "{e:?}"
    );
}

#[test]
fn a_python_module_level_assignment_is_a_definition_in_every_form_and_block() {
    // a loop's and a `with`'s own names, attributes, subscripts, augmented assignments, locals and class attributes are none
    let (syms, _) = extract(
        "a.py",
        concat!(
            "x, y = 1, 2\n",
            "A = B = 4\n",
            "(c, [d, *e]) = f()\n",
            "if flag:\n",
            "    COND = 1\n",
            "elif other:\n",
            "    ELIF = 1\n",
            "else:\n",
            "    ELSE = 1\n",
            "try:\n",
            "    import z\n",
            "    TRIED = 1\n",
            "except E as err:\n",
            "    FAILED = 1\n",
            "finally:\n",
            "    DONE = 1\n",
            "with open(p) as handle:\n",
            "    READ = handle.read()\n",
            "for item, n in pairs:\n",
            "    SEEN = item\n",
            "else:\n",
            "    AFTER = 1\n",
            "while flag:\n",
            "    LOOPED = 1\n",
            "match flag:\n",
            "    case 1:\n",
            "        MATCHED = 1\n",
            "    case held:\n",
            "        pass\n",
            "obj.attr = 1\n",
            "table[\"k\"] = 2\n",
            "total += 1\n",
            "first.x, second = 1, 2\n",
            "\n",
            "\n",
            "def fn(p=1):\n",
            "    inner = 1\n",
            "    if p:\n",
            "        deeper = 2\n",
            "    a, b = 1, 2\n",
            "\n",
            "\n",
            "class K:\n",
            "    attr = 1\n",
            "    m, n = 1, 2\n",
            "    if True:\n",
            "        nested = 1\n",
            "\n",
            "\n",
            "if flag:\n",
            "    def g():\n",
            "        hidden = 1\n",
            "\n",
            "    class H:\n",
            "        hidden2 = 1\n",
        ),
    );
    let constants = [
        "x", "y", "A", "B", "c", "d", "e", "COND", "ELIF", "ELSE", "TRIED", "FAILED", "DONE",
        "READ", "SEEN", "AFTER", "LOOPED", "MATCHED", "second",
    ];
    let mut want: Vec<String> = constants.iter().map(|n| format!("constant|{n}")).collect();
    want.extend(["function|fn", "class|K", "function|g", "class|H"].map(String::from));
    assert_eq!(kinds_and_names(&syms), want);
}

#[test]
fn declarations_added_changed_and_removed_equal_a_full_rebuild() {
    const PY: Lang = Lang {
        id: "python",
        spec: &tier1::python::SPEC,
        fixture: "python",
        ..GO
    };
    for (l, file, before, after) in [
        (
            &GO,
            "app/values.go",
            "package app\n\nconst Limit = 1\n\nvar a, b = 1, 2\n",
            "package app\n\nvar Limit = 1\n\nvar a = 1\n",
        ),
        (
            &JAVA,
            "app/Values.java",
            "package app;\n\nrecord Circle(int r) {}\n",
            "package app;\n\nenum Circle { ONE }\n",
        ),
        (
            &PY,
            "app/values.py",
            "if x:\n    A = B = 1\n",
            "def x():\n    A = B = 1\n",
        ),
    ] {
        let (root, data, mut ix) = lang_graph(l, &format!("values_{}", l.id));
        for (step, text) in [Some(before), Some(after), None].into_iter().enumerate() {
            match text {
                Some(text) => put(&root, file, text),
                None => std::fs::remove_file(root.join(file)).unwrap(),
            }
            ix.update(&[file.into()]).unwrap();
            assert_eq!(
                common::dump(&data),
                full_dump(&root, &data.with_file_name(format!("full{step}"))),
                "{} step {step}: incremental differs from a full rebuild",
                l.id
            );
        }
    }
}
