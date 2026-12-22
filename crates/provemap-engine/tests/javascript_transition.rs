//! The JavaScript ownership transition (docs/changes/0002-multilang/tier1-adapter.md §3, "JavaScript ownership transition", steps 5 and 6):
//! the TypeScript-partition edges over tests/fixtures/mixed-js, indexed through the product's mixed dispatch, equal
//! tests/fixtures/mixed-js/expected-typescript-edges.txt after the build and after each edit, incrementally and in a full build. The file was
//! recorded from the engine before the transition (TypeScript owning .js .jsx .mjs .cjs) and is never regenerated to match a later engine.
//! One line was re-recorded by the owner's decision of 2026-12-18 (archive/pre-0003:docs/changes/0002-multilang/status.md, Log): the TypeScript global-name
//! lookup no longer sees a JavaScript file's `ambient_module` symbol, so `web/src/global-name.ts` `ambient_name` is `unresolved external`.

mod common;

use common::{indexer_with, put, tmp};
use provemap_engine::index::Extractor;
use provemap_engine::markdown::mixed;
use provemap_engine::store::Reader;
use rusqlite::types::Value as Sql;
use std::path::{Path, PathBuf};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mixed-js")
}

/// The fixture tree without its metadata (a name ending .fixture loses the suffix).
fn install(root: &Path) {
    fn walk(from: &Path, to: &Path, rel: &str) {
        for e in std::fs::read_dir(from.join(rel)).unwrap() {
            let name = e.unwrap().file_name().to_string_lossy().to_string();
            if rel.is_empty()
                && ["mutations.json", "expected-typescript-edges.txt"].contains(&name.as_str())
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
                let dest = r.strip_suffix(".fixture").unwrap_or(&r).to_string();
                put(to, &dest, std::fs::read(from.join(&r)).unwrap());
            }
        }
    }
    walk(&fixture_dir(), root, "");
}

fn query(data: &Path, sql: &str) -> Vec<Vec<String>> {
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

/// The edges of the TypeScript partition (the sites of files it owns), one per line, with their targets.
fn typescript_edges(data: &Path) -> String {
    query(
        data,
        "SELECT e.site_path, e.site_start, e.site_end, e.site_kind, e.status, e.reason, e.decider, e.count,
         (SELECT group_concat(t.path || ':' || t.kind || ':' || t.qualified_name || ':' || t.ordinal, ' | ') FROM
            (SELECT * FROM edge_targets x WHERE x.site_path = e.site_path AND x.site_start = e.site_start AND x.site_end = e.site_end
             AND x.site_kind = e.site_kind ORDER BY x.path, x.kind, x.qualified_name, x.ordinal) t)
         FROM edges e JOIN sites s ON s.path = e.site_path AND s.start = e.site_start AND s.end = e.site_end AND s.kind = e.site_kind
         WHERE s.language = 'typescript' ORDER BY e.site_path, e.site_start, e.site_end, e.site_kind",
    )
    .into_iter()
    .map(|r| r.join("|") + "\n")
    .collect()
}

enum Op {
    Write(&'static str, &'static str),
    Delete(&'static str),
    Rename(&'static str, &'static str),
}

use Op::{Delete, Rename, Write};

/// The edits of the contract (§3 step 5): add, rename and delete a JavaScript file, change the ambient module, and switch on and off
/// the two directives that count only under allowJs.
fn steps() -> Vec<(&'static str, Vec<Op>)> {
    vec![
        (
            "add-js",
            vec![Write("web/src/late.mjs", "export const late = 1;\n")],
        ),
        (
            "rename-js",
            vec![Rename("web/src/jslib.js", "web/src/jslib2.js")],
        ),
        ("delete-jsx", vec![Delete("web/src/view.jsx")]),
        ("delete-cjs", vec![Delete("web/src/legacy.cjs")]),
        (
            "ambient-change",
            vec![Write(
                "web/src/types.js",
                "declare module \"aliased2\" {}\ndeclare module \"ambient_name2\" {}\n",
            )],
        ),
        (
            "jspath-on",
            vec![Write(
                "web/src/refs.js",
                "/// <reference path=\"../../../outside/types.d.ts\" />\nexport const refs = 1;\n",
            )],
        ),
        (
            "jspath-off",
            vec![Write(
                "web/src/refs.js",
                "// no directive yet\nexport const refs = 1;\n",
            )],
        ),
        (
            "jsspec-on",
            vec![Write(
                "web/src/specs.js",
                "import \"../../../outside\";\nexport const specs = 1;\n",
            )],
        ),
        (
            "jsspec-off",
            vec![Write(
                "web/src/specs.js",
                "// no specifier leaving the root yet\nexport const specs = 1;\n",
            )],
        ),
        ("ambient-delete", vec![Delete("web/src/types.js")]),
        (
            "ambient-restore",
            vec![Write(
                "web/src/types.js",
                "declare module \"aliased\" {}\ndeclare module \"ambient_name\" {}\n",
            )],
        ),
        (
            "rename-js-back",
            vec![Rename("web/src/jslib2.js", "web/src/jslib.js")],
        ),
    ]
}

fn apply(root: &Path, ops: &[Op]) -> Vec<String> {
    let mut paths = vec![];
    for op in ops {
        match op {
            Write(p, t) => {
                put(root, p, t);
                paths.push(p.to_string());
            }
            Delete(p) => {
                std::fs::remove_file(root.join(p)).unwrap();
                paths.push(p.to_string());
            }
            Rename(from, to) => {
                std::fs::rename(root.join(from), root.join(to)).unwrap();
                paths.push(from.to_string());
                paths.push(to.to_string());
            }
        }
    }
    paths
}

fn full_build(root: &Path, data: &Path) {
    let mut ix = indexer_with(root, data, mixed());
    ix.sweep().unwrap();
}

/// Walks the build and each edit of the contract, calling `at` with the state's name and its data directory (incremental graph), after
/// checking it against a full rebuild of the same tree; what a run produces is a section per state in the file's notation.
fn walk(name: &str, mut at: impl FnMut(&str, &Path)) -> Vec<(&'static str, String)> {
    let base = tmp(&format!("mixed_js/{name}"));
    let (root, data, full) = (base.join("root"), base.join("data"), base.join("full"));
    install(&root);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    let mut out = vec![("initial", typescript_edges(&data))];
    {
        let fresh = base.join("fresh");
        full_build(&root, &fresh);
        assert_eq!(
            out[0].1,
            typescript_edges(&fresh),
            "initial: the build twice"
        );
    }
    at("initial", &data);
    for (step, ops) in steps() {
        let paths = apply(&root, &ops);
        ix.update(&paths).unwrap();
        let incremental = typescript_edges(&data);
        full_build(&root, &full);
        let rebuilt = typescript_edges(&full);
        assert_eq!(
            incremental, rebuilt,
            "{step}: incremental differs from a full rebuild"
        );
        at(step, &data);
        out.push((step, incremental));
    }
    out
}

fn sections(name: &str) -> Vec<(&'static str, String)> {
    walk(name, |_, _| {})
}

fn expected() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(fixture_dir().join("expected-typescript-edges.txt"))
        .unwrap()
        .replace("\r\n", "\n");
    let mut out: Vec<(String, String)> = vec![];
    for line in text.split_inclusive('\n') {
        if let Some(name) = line.strip_prefix("## ") {
            out.push((name.trim_end().to_string(), String::new()));
        } else {
            out.last_mut()
                .expect("a section header first")
                .1
                .push_str(line);
        }
    }
    out
}

#[test]
fn typescript_edges_equal_the_pre_transition_engine_after_every_edit() {
    let expected = expected();
    let got = sections("equality");
    assert_eq!(
        got.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        expected.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        "the sections of the file and of the run"
    );
    for ((name, edges), (_, want)) in got.iter().zip(&expected) {
        assert_eq!(
            edges, want,
            "{name}: the TypeScript-partition edges differ from the pre-transition engine"
        );
    }
    assert!(
        expected.iter().all(|(_, e)| !e.is_empty()),
        "every section holds edges"
    );
}

// ================================================================ the ownership, the hook and the status

/// Every path of the detection manifest, with the four extensions in other places added.
fn manifest_paths() -> Vec<String> {
    let text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/detect/manifest.json"),
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut paths: Vec<String> = json["entries"]
        .as_array()
        .expect("a list of entries")
        .iter()
        .map(|c| c["path"].as_str().unwrap().to_string())
        .collect();
    for p in [
        "a.js",
        "a.jsx",
        "a.mjs",
        "a.cjs",
        "sub/dir/b.js",
        "x/y/z.mjs",
        "app/그래프.cjs",
        "A.JS",
        "a.d.ts",
        "a.ts",
        "a.tsx",
        "a.mts",
        "a.cts",
        "a.json",
        "tsconfig.json",
        ".gitignore",
        "a.md",
        "a.rs",
        "a.py",
        "a.go",
        "A.java",
    ] {
        paths.push(p.to_string());
    }
    paths
}

/// Step 1: at most one member claims a path, over every path of the manifest, and the four extensions go to javascript.
#[test]
fn at_most_one_member_claims_every_path() {
    let d = mixed();
    let members = d.members();
    for p in manifest_paths() {
        let claimants: Vec<&str> = members
            .iter()
            .filter(|m| m.language(&p).is_some())
            .map(|m| m.name())
            .collect();
        assert!(claimants.len() <= 1, "{p}: claimed by {claimants:?}");
    }
    let ts = provemap_engine::typescript::TypeScript::default();
    for p in [
        "a.js",
        "a.jsx",
        "a.mjs",
        "a.cjs",
        "sub/dir/b.js",
        "app/그래프.cjs",
    ] {
        assert_eq!(ts.language(p), None, "{p}: TypeScript stops claiming it");
        let owners: Vec<&str> = members
            .iter()
            .filter(|m| m.language(p).is_some())
            .map(|m| m.name())
            .collect();
        assert_eq!(owners, ["javascript"], "{p}");
    }
    for (p, lang) in [
        ("a.ts", "typescript"),
        ("a.tsx", "tsx"),
        ("a.mts", "typescript"),
        ("a.cts", "typescript"),
        ("a.json", "json"),
        (".gitignore", "gitignore"),
    ] {
        assert_eq!(ts.language(p), Some(lang), "{p}");
    }
}

/// Step 3: `shares(p)` implies that another member owns `p`, and TypeScript shares exactly the four extensions.
#[test]
fn shares_implies_that_another_member_owns_the_path() {
    let d = mixed();
    let members = d.members();
    let mut shared = 0;
    for p in manifest_paths() {
        for m in &members {
            if m.shares(&p) {
                shared += 1;
                assert!(
                    members
                        .iter()
                        .any(|o| o.name() != m.name() && o.language(&p).is_some()),
                    "{}: shares {p}, which no other member owns",
                    m.name()
                );
                assert_eq!(m.language(&p), None, "{}: shares {p} and owns it", m.name());
            }
        }
    }
    assert!(
        shared >= 8,
        "the manifest holds the four extensions at least twice: {shared}"
    );
    let ts = provemap_engine::typescript::TypeScript::default();
    for p in ["a.js", "a.jsx", "a.mjs", "a.cjs", "dir/b.js"] {
        assert!(ts.shares(p), "{p}");
    }
    for p in [
        "a.ts",
        "a.tsx",
        "a.json",
        "a.md",
        "a.rs",
        "a.py",
        ".gitignore",
    ] {
        assert!(!ts.shares(p), "{p}");
    }
    // every path the detector gives JavaScript (review F1), not only the four extensions TypeScript used to claim
    for p in ["a.es6", "a.jsm", "A.JS", "dir/b.mjs"] {
        assert!(ts.shares(p), "{p}");
    }
    for m in &members {
        if m.name() != "typescript" {
            assert!(!m.shares("a.js"), "{} shares nothing", m.name());
        }
    }
}

fn files_by_language(data: &Path) -> Vec<(String, i64)> {
    query(
        data,
        "SELECT language, count(*) FROM files GROUP BY language ORDER BY language",
    )
    .into_iter()
    .map(|r| (r[0].clone(), r[1].parse().unwrap()))
    .collect()
}

/// Step 4: the status counts the four extensions under javascript (tier 1) and no longer under typescript.
#[test]
fn status_counts_the_javascript_files_under_javascript() {
    let base = tmp("mixed_js/status");
    let (root, data) = (base.join("root"), base.join("data"));
    install(&root);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    drop(ix);
    let by = files_by_language(&data);
    let n = |l: &str| by.iter().find(|(x, _)| x == l).map_or(0, |(_, n)| *n);
    // web/src: types.js jslib.js view.jsx mod.mjs legacy.cjs refs.js specs.js jsuser.js 그래프.js, and js/app/그래프.js
    assert_eq!(n("javascript"), 10, "{by:?}");
    // lib.ts util.ts use-js.ts global-name.ts inside.ts, package.json and tsconfig.json
    assert_eq!(n("typescript"), 7, "{by:?}");
    let status = Reader::open(&data)
        .unwrap()
        .read(|c| provemap_engine::query::page(c, "status", &serde_json::json!({}), 0, 50))
        .unwrap()
        .value;
    let row = |id: &str| {
        status["languages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["language"] == id)
            .unwrap_or_else(|| panic!("no {id} row"))
            .clone()
    };
    assert_eq!(
        (
            row("javascript")["tier"].as_i64(),
            row("javascript")["files"].as_i64()
        ),
        (Some(1), Some(10))
    );
    assert_eq!(
        (
            row("typescript")["tier"].as_i64(),
            row("typescript")["files"].as_i64()
        ),
        (Some(2), Some(7))
    );
    assert_eq!(status["partitions"]["javascript"], serde_json::json!(1));
    assert_eq!(status["partitions"]["typescript"], serde_json::json!(2));
}

/// Step 2: the javascript partition emits the two side inputs the TypeScript resolver reads, with the kinds and attributes TypeScript
/// gave them.
#[test]
fn the_javascript_extractor_emits_the_ambient_modules_and_the_references() {
    let x = provemap_engine::tier1::javascript::extractor();
    let text = "declare module \"aliased\" {}\ndeclare module \"other\" {}\n";
    let (syms, _) = x.extract("javascript", "web/src/types.js", text).unwrap();
    let ambient: Vec<_> = syms.iter().filter(|s| s.kind == "ambient_module").collect();
    assert_eq!(
        ambient
            .iter()
            .map(|s| s.qualified_name.as_str())
            .collect::<Vec<_>>(),
        ["aliased", "other"]
    );
    for s in &ambient {
        assert_eq!(
            (
                s.name_span.start,
                s.name_span.end,
                s.item_span.start,
                s.item_span.end
            ),
            (0, 0, 0, text.len() as u32)
        );
        assert_eq!(
            (
                s.signature.as_deref(),
                s.visibility.as_deref(),
                s.attributes.is_empty(),
                s.parent
            ),
            (None, Some("global"), true, None)
        );
    }
    let text = "/// <reference path=\"../../../outside/types.d.ts\" />\n/// <reference types=\"node\" />\nimport \"../../../outside\";\nexport const refs = 1;\n";
    let (syms, _) = x.extract("javascript", "web/src/refs.js", text).unwrap();
    let refs: Vec<(String, String)> = syms
        .iter()
        .filter(|s| s.kind == "reference")
        .map(|s| (s.name.clone(), s.signature.clone().unwrap()))
        .collect();
    assert_eq!(
        refs,
        [
            (
                "../../../outside/types.d.ts".to_string(),
                "jspath".to_string()
            ),
            ("node".to_string(), "jstypes".to_string()),
            ("../../../outside".to_string(), "jsspec".to_string()),
        ]
    );
    // a file that declares none gives neither kind
    let (syms, _) = x
        .extract("javascript", "a.js", "export const a = 1;\n")
        .unwrap();
    assert!(
        syms.iter()
            .all(|s| s.kind != "ambient_module" && s.kind != "reference"),
        "{syms:?}"
    );
}

/// Step 6: no stored TypeScript edge, resolved or not, has a target owned by javascript, in the build and after every edit of the
/// fixture (the resolver uses an ambient module only to withhold proofs). If a run shows such an edge, the contract is revised before code.
#[test]
fn no_typescript_edge_targets_a_javascript_symbol() {
    let mut checked = 0;
    walk("targets", |state, data| {
        let hits = query(
            data,
            "SELECT e.site_path, e.site_start, t.path, t.kind, t.qualified_name FROM edges e
             JOIN sites s ON s.path = e.site_path AND s.start = e.site_start AND s.end = e.site_end AND s.kind = e.site_kind
             JOIN edge_targets t ON t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end AND t.site_kind = e.site_kind
             JOIN files f ON f.path = t.path
             WHERE s.language = 'typescript' AND f.language = 'javascript'",
        );
        assert!(
            hits.is_empty(),
            "{state}: a TypeScript edge targets a JavaScript symbol: {hits:?}"
        );
        checked += 1;
    });
    assert_eq!(checked, steps().len() + 1);
}

// ================================================================ files the detector gives JavaScript outside the four extensions

const PROBE_CONFIG: &str = r#"{"compilerOptions": {"allowJs": true, "baseUrl": ".", "paths": {"aliased": ["src/lib.ts"]}}}"#;

/// A tree through the product's mixed dispatch, one sweep; the (status, reason, targets) of the edges of each file's sites in order.
fn probe(name: &str, extra: &[(&str, &str)], file: &str) -> Vec<Vec<String>> {
    let base = tmp(&format!("mixed_js/probe_{name}"));
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "tsconfig.json", PROBE_CONFIG);
    put(
        &root,
        "src/lib.ts",
        "export function tsHelper() { return 1; }\n",
    );
    put(
        &root,
        "src/use.ts",
        "import { tsHelper } from \"aliased\";\nexport const v = tsHelper();\n",
    );
    for (p, t) in extra {
        put(&root, p, t);
    }
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    drop(ix);
    query(
        &data,
        &format!(
            "SELECT e.site_start, e.status, e.reason, coalesce((SELECT group_concat(t.path || ':' || t.qualified_name, ' | ') FROM edge_targets t
               WHERE t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end AND t.site_kind = e.site_kind), 'NULL')
             FROM edges e WHERE e.site_path = '{file}' ORDER BY e.site_start"
        ),
    )
}

fn row(start: &str, status: &str, reason: &str, target: &str) -> Vec<String> {
    vec![start.into(), status.into(), reason.into(), target.into()]
}

fn resolved_to_ts_helper() -> Vec<Vec<String>> {
    vec![
        row("9", "resolved", "NULL", "src/lib.ts:tsHelper"),
        row("53", "resolved", "NULL", "src/lib.ts:tsHelper"),
    ]
}

/// Review F1. On the base only `.js .jsx .mjs .cjs` carried the side inputs TypeScript reads: a `.es6` or `.jsm` file was a path-only file, and a
/// specifier that leaves the root in it changed no answer (tsc 7.0.2 does not put such a file in the program).
#[test]
fn a_specifier_leaving_the_root_in_an_es6_or_jsm_file_changes_no_typescript_answer() {
    assert_eq!(probe("none", &[], "src/use.ts"), resolved_to_ts_helper());
    // the control: the same text in a .js file is a side input, and withholds the proof (as on the base)
    let js = probe(
        "js",
        &[("src/side.js", "import \"../../outside\";\n")],
        "src/use.ts",
    );
    assert!(
        js.iter()
            .all(|r| r[1] == "unresolved" && r[2] == "cfg_unknown"),
        "{js:?}"
    );
    for (name, file) in [("es6", "src/side.es6"), ("jsm", "src/side.jsm")] {
        assert_eq!(
            probe(name, &[(file, "import \"../../outside\";\n")], "src/use.ts"),
            resolved_to_ts_helper(),
            "{file}"
        );
    }
    // an ambient module there never counted either
    assert_eq!(
        probe(
            "es6_ambient",
            &[("src/amb.es6", "declare module \"aliased\" {}\n")],
            "src/use.ts"
        ),
        resolved_to_ts_helper()
    );
}

/// Review F1: a TypeScript import of a `.es6` file is `missing_file` on the base, whether or not the file exists (TypeScript does not
/// probe that extension), not `cfg_unknown`.
#[test]
fn a_typescript_import_of_an_es6_file_keeps_the_base_answer() {
    let want = vec![
        row("9", "unresolved", "missing_file", "NULL"),
        row("49", "unresolved", "missing_file", "NULL"),
    ];
    let files = [
        ("src/lib2.es6", "export const a = 1;\n"),
        (
            "src/use2.ts",
            "import { a } from \"./lib2.es6\";\nexport const w = a;\n",
        ),
    ];
    assert_eq!(probe("es6_import", &files, "src/use2.ts"), want);
    // the file absent
    assert_eq!(probe("es6_import_absent", &files[1..], "src/use2.ts"), want);
    // an upper-case extension of the four was the same on the base
    assert_eq!(
        probe(
            "upper_js_import",
            &[
                ("src/up.JS", "export const b = 1;\n"),
                ("src/use3.ts", "import { b } from \"./up.JS\";\n")
            ],
            "src/use3.ts"
        ),
        vec![row("9", "unresolved", "missing_file", "NULL")]
    );
}
