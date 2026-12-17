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
        "3dfaa3d4f241ed6cd5cafeaf38bad651b7d9a2bc9d18a0f408ae04b0c997a7fa",
        1,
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
    assert_eq!(q.pattern_count(), 4);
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
    assert!(scanned >= 2);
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
    ] {
        assert!(circle.contains(t), "{t} missing from {circle}");
    }
    let helper = doc.iter().find(|l| l.contains("helper")).unwrap();
    for t in [
        "py/shapes.py:helper",
        "web/shapes.ts:helper",
        "src/lib.rs:helper",
    ] {
        assert!(helper.contains(t), "{t} missing from {helper}");
    }
    assert_eq!(
        count(
            &data,
            "SELECT count(*) FROM edges e JOIN files f ON f.path = e.site_path WHERE f.language = 'python' AND e.status = 'resolved'"
        ),
        0
    );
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
    assert_eq!(got, ["class|K"], "{got:?}");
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
