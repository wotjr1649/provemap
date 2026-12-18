//! The JavaScript ownership transition (docs/changes/0002-multilang/tier1-adapter.md §3, "JavaScript ownership transition", steps 5 and 6):
//! the TypeScript-partition edges over tests/fixtures/mixed-js, indexed through the product's mixed dispatch, equal
//! tests/fixtures/mixed-js/expected-typescript-edges.txt after the build and after each edit, incrementally and in a full build. The file was
//! recorded from the engine before the transition (TypeScript owning .js .jsx .mjs .cjs) and is never regenerated to match a later engine.

mod common;

use common::{indexer_with, put, tmp};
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
            if rel.is_empty() && ["mutations.json", "expected-typescript-edges.txt"].contains(&name.as_str()) {
                continue;
            }
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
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
        ("add-js", vec![Write("web/src/late.mjs", "export const late = 1;\n")]),
        ("rename-js", vec![Rename("web/src/jslib.js", "web/src/jslib2.js")]),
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
            vec![Write("web/src/refs.js", "// no directive yet\nexport const refs = 1;\n")],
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
        ("rename-js-back", vec![Rename("web/src/jslib2.js", "web/src/jslib.js")]),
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

/// What a run produces: a section per state, the build then each edit, in the file's notation.
fn sections(name: &str) -> Vec<(&'static str, String)> {
    let base = tmp(&format!("mixed_js/{name}"));
    let (root, data, full) = (base.join("root"), base.join("data"), base.join("full"));
    install(&root);
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    let mut out = vec![("initial", typescript_edges(&data))];
    {
        let fresh = base.join("fresh");
        full_build(&root, &fresh);
        assert_eq!(out[0].1, typescript_edges(&fresh), "initial: the build twice");
    }
    for (step, ops) in steps() {
        let paths = apply(&root, &ops);
        ix.update(&paths).unwrap();
        let incremental = typescript_edges(&data);
        full_build(&root, &full);
        let rebuilt = typescript_edges(&full);
        assert_eq!(incremental, rebuilt, "{step}: incremental differs from a full rebuild");
        out.push((step, incremental));
    }
    out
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
            out.last_mut().expect("a section header first").1.push_str(line);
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
        assert_eq!(edges, want, "{name}: the TypeScript-partition edges differ from the pre-transition engine");
    }
    assert!(
        expected.iter().all(|(_, e)| !e.is_empty()),
        "every section holds edges"
    );
}

/// Run once, on the engine before the transition (the base of the branch), to write the expected file. Never run it to make a later
/// engine pass: the file is the pre-transition answer.
#[test]
#[ignore = "records expected-typescript-edges.txt from the pre-transition engine"]
fn record_expected_typescript_edges_on_the_pre_transition_engine() {
    let mut text = String::new();
    for (name, edges) in sections("record") {
        text.push_str(&format!("## {name}\n{edges}"));
    }
    std::fs::write(fixture_dir().join("expected-typescript-edges.txt"), text).unwrap();
}
