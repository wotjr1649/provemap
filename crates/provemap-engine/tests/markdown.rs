//! Product checks against the sealed pre-extraction fixture set.
mod common;
use common::{dump, indexer_with, put, tmp};
use provemap_engine::{
    markdown::{drift, mixed},
    store::Reader,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn rows(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines().map(|l| serde_json::from_str(l).unwrap())
}
fn files(tree: &str) -> BTreeMap<String, String> {
    let prefix = format!("{tree}/");
    rows(include_str!(
        "../../../eval/fixtures/markdown/p7/synthetic/files.jsonl"
    ))
    .filter_map(|r| {
        let path = r["path"].as_str()?.strip_prefix(&prefix)?;
        provemap_engine::confine::check_rel(path).unwrap();
        let text = r["text"].as_str().unwrap();
        Some((path.to_owned(), text.to_owned()))
    })
    .collect()
}

#[derive(Debug)]
struct Outcome {
    status: String,
    reason: Option<String>,
    kind: String,
    decider: String,
    targets: Vec<String>,
    count: Option<u32>,
}
type Key = (String, u32, u32);
fn outcomes(data: &Path) -> BTreeMap<Key, Outcome> {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let mut out = BTreeMap::new();
            let mut edges = c.prepare(
                "SELECT site_path,site_start,site_end,status,reason,kind,decider,count
             FROM edges WHERE kind IN ('doc_link','doc_symbol','doc_file')",
            )?;
            let mut targets = c.prepare(
                "SELECT path,kind,qualified_name,ordinal FROM edge_targets
             WHERE site_path=?1 AND site_start=?2 AND site_end=?3",
            )?;
            let mut result = edges.query([])?;
            while let Some(r) = result.next()? {
                let k: Key = (r.get(0)?, r.get(1)?, r.get(2)?);
                let mut to = targets
                    .query_map(rusqlite::params![k.0, k.1, k.2], |row| {
                        let p: String = row.get(0)?;
                        let kind: String = row.get(1)?;
                        let name: String = row.get(2)?;
                        let n: u32 = row.get(3)?;
                        Ok(match kind.as_str() {
                            "@file" => p,
                            "@line" => format!("{p}:{n}"),
                            "@anchor" => format!("{p}#{name}"),
                            _ => {
                                let prefix = p
                                    .strip_prefix("src/")
                                    .and_then(|p| p.strip_suffix(".rs"))
                                    .unwrap_or("");
                                let local =
                                    name.strip_prefix(&format!("{prefix}::")).unwrap_or(&name);
                                format!("{p}::{local}")
                            }
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                to.sort();
                let row = Outcome {
                    status: r.get(3)?,
                    reason: r.get(4)?,
                    kind: r.get(5)?,
                    decider: r.get(6)?,
                    targets: to,
                    count: r.get(7)?,
                };
                assert!(out.insert(k, row).is_none());
            }
            Ok(out)
        })
        .unwrap()
        .value
}

fn key(r: &Value) -> Key {
    (
        r["doc"].as_str().unwrap().into(),
        r["start"].as_u64().unwrap() as u32,
        r["end"].as_u64().unwrap() as u32,
    )
}
fn check(data: &Path, expected: &[Value], phase: &str) {
    let mut got = outcomes(data);
    let mut errors = vec![];
    for r in expected {
        let k = key(r);
        let actual = got.remove(&k);
        let cls = if phase.is_empty() {
            &r["cls"]
        } else {
            &r[format!("{phase}cls")]
        };
        let reason = &r[format!("{phase}reason")];
        if cls == "hold" {
            continue;
        }
        if cls == "no_edge" && actual.is_none() {
            continue;
        }
        let mut expected_targets: Vec<String> =
            serde_json::from_value(r[format!("{phase}targets")].clone()).unwrap();
        expected_targets.sort();
        if !actual.as_ref().is_some_and(|x| {
            cls.as_str() == Some(x.status.as_str())
                && reason.as_str() == x.reason.as_deref()
                && r["kind"] == x.kind
                && r["decider"] == x.decider
                && expected_targets == x.targets
                && x.count.map(u64::from) == r["n_targets"].as_u64().filter(|&n| n > 10)
        }) {
            errors.push(format!(
                "{} {:?} {:?} {cls} {reason} {expected_targets:?} got {actual:?}",
                r["id"], k, r["text"]
            ));
        }
    }
    assert!(
        errors.is_empty() && got.is_empty(),
        "{}\nextras: {got:?}",
        errors.join("\n")
    );
}

#[test]
fn classifications() {
    let base = tmp("p7_classification");
    let root = base.join("root");
    let data = base.join("data");
    for (p, t) in files("cls") {
        put(&root, &p, t)
    }
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    let expected: Vec<_> = rows(include_str!(
        "../../../eval/fixtures/markdown/p7/synthetic/classify.jsonl"
    ))
    .collect();
    assert_eq!(expected.len(), 389);
    check(&data, &expected, "");
}

#[test]
fn injected_drift() {
    let expected: Vec<_> = rows(include_str!(
        "../../../eval/fixtures/markdown/p7/synthetic/drift.jsonl"
    ))
    .collect();
    let mechanisms: BTreeSet<_> = expected
        .iter()
        .map(|r| r["mech"].as_str().unwrap())
        .collect();
    assert_eq!(mechanisms.len(), 5);
    for m in mechanisms {
        let cases: Vec<_> = expected
            .iter()
            .filter(|r| r["mech"] == m)
            .cloned()
            .collect();
        let before = files(&format!("drift-{m}/before"));
        let after = files(&format!("drift-{m}/after"));
        let base = tmp(&format!("p7_{m}"));
        let root = base.join("root");
        let data = base.join("data");
        for (p, t) in &before {
            put(&root, p, t)
        }
        let mut ix = indexer_with(&root, &data, mixed());
        ix.sweep().unwrap();
        check(&data, &cases, "before_");
        let mut reader = Reader::open(&data).unwrap();
        assert!(reader.read(drift).unwrap().value.is_empty());
        let paths: BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|&p| before.get(p) != after.get(p))
            .cloned()
            .collect();
        for p in &paths {
            if let Some(t) = after.get(p) {
                put(&root, p, t)
            } else {
                std::fs::remove_file(root.join(p)).unwrap()
            }
        }
        ix.update(&paths.into_iter().collect::<Vec<_>>()).unwrap();
        check(&data, &cases, "after_");
        let drift_rows = reader.read(drift).unwrap().value;
        let alerts: BTreeSet<_> = drift_rows
            .iter()
            .map(|(k, r)| ((k.path.clone(), k.span.start, k.span.end), r.as_str()))
            .collect();
        let want: BTreeSet<_> = cases
            .iter()
            .filter(|r| r["drift_expected"] == true)
            .map(|r| (key(r), r["after_reason"].as_str().unwrap()))
            .collect();
        assert_eq!(want.len(), 20);
        assert_eq!(alerts, want);
        assert_eq!(drift_rows.len(), 20);
        let fresh = base.join("fresh");
        indexer_with(&root, &fresh, mixed()).sweep().unwrap();
        assert_eq!(dump(&data), dump(&fresh), "{m}");
    }
}

// Preserve the targetless module-path change that a symbol-only invalidator missed.
#[test]
fn competing_module_file_with_no_symbols() {
    let base = tmp("p7_module_conflict");
    let root = base.join("root");
    let data = base.join("data");
    put(
        &root,
        "Cargo.toml",
        "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
    );
    put(&root, "src/lib.rs", "pub mod api;\n");
    put(&root, "src/api.rs", "pub fn f() {}\n");
    put(&root, "guide.md", "`demo::api::f`");
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    assert_eq!(outcomes(&data).values().next().unwrap().status, "resolved");
    put(&root, "src/api/mod.rs", "");
    let added = ix.update(&["src/api/mod.rs".to_owned()]).unwrap();
    assert_eq!(added.resolved_by_partition.get("markdown"), Some(&1));
    let fresh = base.join("fresh");
    indexer_with(&root, &fresh, mixed()).sweep().unwrap();
    assert_ne!(outcomes(&fresh).values().next().unwrap().status, "resolved");
    assert_eq!(dump(&data), dump(&fresh));
    std::fs::remove_file(root.join("src/api/mod.rs")).unwrap();
    let removed = ix.update(&["src/api/mod.rs".into()]).unwrap();
    assert_eq!(removed.resolved_by_partition.get("markdown"), Some(&1));
    assert_eq!(outcomes(&data).values().next().unwrap().status, "resolved");
    compare(&root, &data, &base);
}

#[test]
fn cargo_path_keeps_uncertain_reason() {
    let base = tmp("p7_cfg");
    let root = base.join("root");
    let data = base.join("data");
    put(
        &root,
        "Cargo.toml",
        "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
    );
    put(
        &root,
        "src/lib.rs",
        "#[cfg(feature=\"maybe\")]\npub fn f() {}\n",
    );
    put(&root, "guide.md", "`demo::f`");
    indexer_with(&root, &data, mixed()).sweep().unwrap();
    let result = outcomes(&data);
    let edge = result.values().next().unwrap();
    assert_ne!(edge.status, "resolved");
    assert_eq!(edge.reason.as_deref(), Some("cfg_unknown"));
}

#[test]
fn no_phantom_html_target() {
    let base = tmp("p7_html_attr");
    let root = base.join("root");
    let data = base.join("data");
    put(
        &root,
        "target.md",
        r#"<div data-note="<a id='phantom'>"></div>"#,
    );
    put(&root, "guide.md", "[not an id](target.md#phantom)");
    indexer_with(&root, &data, mixed()).sweep().unwrap();
    assert_eq!(
        outcomes(&data).values().next().unwrap().reason.as_deref(),
        Some("missing_anchor")
    );
}

#[test]
fn silent_site_reactivates_and_withdraws() {
    let base = tmp("p7_silent");
    let root = base.join("root");
    let data = base.join("data");
    put(&root, "guide.md", "`invoke()`");
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    let initial = dump(&data);
    assert!(outcomes(&data).is_empty());
    assert!(
        initial
            .lines()
            .any(|l| l.starts_with("site\t") && l.ends_with("\tsilent"))
    );
    for (i, content) in ["export function invoke() {}", "export function other() {}"]
        .iter()
        .enumerate()
    {
        put(&root, "entry.ts", content);
        let report = ix.update(&["entry.ts".into()]).unwrap();
        assert_eq!(report.resolved_by_partition.get("markdown"), Some(&1));
        assert!(!report.resolved_by_partition.contains_key("rust"));
        let edges = outcomes(&data);
        if i == 0 {
            assert_eq!(
                edges.values().next().unwrap().reason.as_deref(),
                Some("short_name")
            )
        } else {
            assert!(edges.is_empty());
        }
        compare(&root, &data, &base);
    }
}

fn compare(root: &Path, data: &Path, base: &Path) {
    let fresh = base.join("rebuild");
    indexer_with(root, &fresh, mixed()).sweep().unwrap();
    assert_eq!(dump(data), dump(&fresh));
}

#[test]
fn macro_unknown_is_not_broken() {
    for dirs in [&[""][..], &["a", "b"][..]] {
        let base = tmp(if dirs.len() == 1 {
            "p7_macro"
        } else {
            "p7_macro_duplicate"
        });
        let root = base.join("root");
        let data = base.join("data");
        for dir in dirs {
            let root = root.join(dir);
            put(
                &root,
                "Cargo.toml",
                "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
            );
            put(
                &root,
                "src/lib.rs",
                "macro_rules! build_api { () => { pub fn generated() {} }; }\nbuild_api!();",
            );
        }
        put(&root, "guide.md", "`demo::generated`");
        indexer_with(&root, &data, mixed()).sweep().unwrap();
        assert_eq!(
            outcomes(&data).values().next().unwrap().reason.as_deref(),
            Some("macro_unexpanded")
        );
        assert!(
            Reader::open(&data)
                .unwrap()
                .read(drift)
                .unwrap()
                .value
                .is_empty()
        );
    }
}

#[test]
fn detector_changes_replace_facts_without_renaming() {
    let base = tmp("p7_detector");
    let root = base.join("root");
    let data = base.join("data");
    put(&root, "guide.md", "[G](c.md#name) [S](page.scd#name)");
    put(&root, "c.md", "# Name\n");
    put(&root, "page.scd", "# NAME\n");
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    assert_eq!(
        outcomes(&data)
            .values()
            .filter(|e| e.status == "resolved")
            .count(),
        2
    );
    for (md, scd, missing) in [
        (";; machine\n(define_insn \"x\"\n", "SynthDef x", 2),
        ("# Name\n", "# NAME\n", 0),
    ] {
        put(&root, "c.md", md);
        put(&root, "page.scd", scd);
        let r = ix.update(&["c.md".into(), "page.scd".into()]).unwrap();
        assert_eq!(r.resolved_by_partition.get("markdown"), Some(&2));
        let mut reader = Reader::open(&data).unwrap();
        assert_eq!(reader.read(drift).unwrap().value.len(), missing);
        let n = reader
            .read(|c| {
                Ok(c.query_row("SELECT count(*) FROM anchors", [], |row| {
                    row.get::<_, u32>(0)
                })?)
            })
            .unwrap()
            .value;
        assert_eq!(n as usize, 2 - missing);
        compare(&root, &data, &base);
    }
}

#[test]
fn physical_line_counts_follow_decoding() {
    let base = tmp("p7_lines");
    let root = base.join("root");
    let data = base.join("data");
    put(&root, "guide.md", "[last](raw.txt:2) [next](raw.txt:3)");
    let mut ix = indexer_with(&root, &data, mixed());
    for (i, s) in ["", "한\n", "one\rtwo", "one\r\ntwo\r\n", "one\ntwo\nthree"]
        .into_iter()
        .enumerate()
    {
        let bytes = if i == 3 {
            std::iter::once(0xfeff)
                .chain(s.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        } else {
            s.as_bytes().to_vec()
        };
        put(&root, "raw.txt", bytes);
        if i == 0 {
            ix.sweep().unwrap();
        } else {
            ix.update(&["raw.txt".into()]).unwrap();
        }
        assert_eq!(
            Reader::open(&data)
                .unwrap()
                .read(drift)
                .unwrap()
                .value
                .len(),
            [2, 2, 1, 1, 0][i]
        );
        compare(&root, &data, &base);
    }
}

#[cfg(windows)]
#[test]
fn locked_input_withdraws_every_partition() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = tmp("p7_lock");
    let root = base.join("root");
    let data = base.join("data");
    put(&root, "guide.md", "[G](other.md#start) `f()`");
    put(&root, "other.md", "# Start");
    put(&root, "src/lib.rs", "pub fn f(){} pub fn g(){ f(); }");
    put(&root, "a.ts", "export function f() {} f();");
    let mut ix = indexer_with(&root, &data, mixed());
    ix.sweep().unwrap();
    let before = dump(&data);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("a.ts"))
        .unwrap();
    let r = ix.update(&["a.ts".into()]).unwrap();
    for name in ["markdown", "rust", "typescript"] {
        assert!(r.resolved_by_partition.contains_key(name));
    }
    let mut reader = Reader::open(&data).unwrap();
    assert_eq!(
        reader
            .read(|c| Ok(c.query_row(
                "SELECT count(*) FROM edges WHERE reason IS NOT 'input_pending'",
                [],
                |r| r.get::<_, u32>(0)
            )?))
            .unwrap()
            .value,
        0
    );
    assert!(reader.read(drift).unwrap().value.is_empty());
    drop(lock);
    ix.update(&["a.ts".into()]).unwrap();
    assert_eq!(dump(&data), before);
    compare(&root, &data, &base);
}
