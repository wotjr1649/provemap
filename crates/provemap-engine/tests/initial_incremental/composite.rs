//! The composite case: one tree of a Rust, a TypeScript and a Markdown corpus. Built only with `index-diagnostics`; it runs
//! on the public corpora only when `PROVEMAP_INITIAL_CORPORA` names the directory `provemap-eval fetch` filled.

use super::case::{Call, Case, Stop, absent, append, copy_tree, engine, open};
use super::{case_dir, proof, remove, rename};
use crate::common::put;
use rusqlite::Connection;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Prefix, corpus id, commit and tree digest (`eval/corpora.toml`).
const CORPORA: [(&str, &str, &str, &str); 3] = [
    (
        "rs",
        "rust-crawdad",
        "45218a647ab9fed1831d68c9911884394f10df1c",
        "b03f96b522727323016e11584b9d82aa4b8cd88c178f5d3b6fa051d72da49cdd",
    ),
    (
        "ts",
        "typescript-tsyringe",
        "78222334f49265ea2874fac2c73284345c1124d9",
        "dcd6d62c575d2be05346e6818e6671aa5d97583243784b09a60f9b20d4e5e582",
    ),
    (
        "docs",
        "markdown-nomicon",
        "b0bb569883a3e65ab19d4f1adf1b8dbc1629d0a6",
        "6d68829ae4bd7ff08f4e21de7847b64cfb85ade9a1eefef20f3f4d66546f8495",
    ),
];
const FETCHED: &str = "PROVEMAP_INITIAL_CORPORA";
const OUTPUT: &str = "PROVEMAP_INITIAL_OUTPUT";

/// A relative path would resolve against the crate directory, not where the caller stands.
fn absolute(name: &str, path: PathBuf) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(format!("{name} is not an absolute path"))
    }
}

/// The output directory, which need not exist yet: absolute and, with the part that exists resolved, outside the
/// repository.
fn output_dir(path: PathBuf) -> Result<PathBuf, String> {
    let failed = |error: std::io::Error| format!("{OUTPUT}: {error}");
    let path = std::path::absolute(absolute(OUTPUT, path)?).map_err(failed)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().map_err(failed)?;
    let Some(existing) = path.ancestors().find(|a| a.exists()) else {
        return Err(format!("{OUTPUT}: no part of the path exists"));
    };
    let rest = path.strip_prefix(existing).unwrap();
    if existing
        .canonicalize()
        .map_err(failed)?
        .join(rest)
        .starts_with(root)
    {
        return Err(format!("{OUTPUT} is inside the repository"));
    }
    Ok(path)
}

#[test]
fn composite() {
    const TEST: &str = "initial_incremental::composite::composite";
    let fetched = std::env::var_os(FETCHED).map(PathBuf::from);
    if let Some((phase, dir)) = proof::child() {
        let fetched = fetched.expect("corpora directory");
        let from = CORPORA.map(|(_, id, commit, _)| fetched.join(id).join(commit));
        return run_phase(&phase, &dir, &from);
    }
    let Some(fetched) = fetched else {
        println!("composite: not run ({FETCHED} is not set)");
        return;
    };
    let invalid = |why: String| -> PathBuf { panic!("composite: invalid: {why}") };
    absolute(FETCHED, fetched).unwrap_or_else(invalid);
    for (prefix, id, commit, digest) in CORPORA {
        println!("composite corpus {prefix}/: {id} {commit} listed digest {digest}");
    }
    let dir = match std::env::var_os(OUTPUT) {
        Some(output) => {
            let output = output_dir(output.into()).unwrap_or_else(invalid);
            std::fs::create_dir_all(&output).unwrap();
            let used = std::fs::read_dir(&output).unwrap().next().is_some();
            assert!(!used, "composite: invalid: {OUTPUT} is not empty");
            output
        }
        None => case_dir("composite"),
    };
    proof::spawn(TEST, "throwaway", &dir);
    proof::spawn(TEST, "case", &dir);
}

/// The composite code on a few written files, so that it is exercised without the corpora.
#[test]
fn composite_stand_in() {
    const TEST: &str = "initial_incremental::composite::composite_stand_in";
    const PREFIXES: [&str; 3] = ["rs", "ts", "docs"];
    if let Some((phase, dir)) = proof::child() {
        let from = PREFIXES.map(|p| dir.join("source").join(p));
        return run_phase(&phase, &dir, &from);
    }
    let dir = case_dir("composite-stand-in");
    for (file, text) in [
        (
            "rs/Cargo.toml",
            "[package]\nname = \"standin\"\nedition = \"2021\"\n",
        ),
        (
            "rs/src/lib.rs",
            "pub mod util;\npub fn run() {\n    util::helper();\n}\n",
        ),
        ("rs/src/util.rs", "pub fn helper() {}\n"),
        ("ts/package.json", "{ \"name\": \"standin\" }\n"),
        ("ts/src/lib.ts", "export function make() {}\n"),
        (
            "ts/src/main.ts",
            "import { make } from \"./lib\";\nmake();\n",
        ),
        ("docs/index.md", "# Index\n\n[Guide](guide.md)\n"),
        ("docs/guide.md", "# Guide\n"),
    ] {
        put(&dir.join("source"), file, text);
    }
    proof::spawn(TEST, "throwaway", &dir);
    proof::spawn(TEST, "case", &dir);
}

fn run_phase(phase: &str, dir: &Path, from: &[PathBuf; 3]) {
    proof::in_child(dir, |dir| match phase {
        "throwaway" => throwaway(dir, from),
        _ => steps(dir),
    });
}

#[derive(Debug)]
struct Source {
    path: String,
    symbol: String,
    start: usize,
    end: usize,
}

#[derive(Debug)]
struct Choices {
    rs: Source,
    ts: Source,
    document: String,
    /// The span of the first heading the graph has for `document`.
    heading: (usize, usize),
}

/// The files under each prefix that most other files link to and their most targeted symbols; ties by path bytes, then
/// position.
fn choose(data: &Path) -> Result<Choices, Stop> {
    let conn = Connection::open(data.join("graph.db")).unwrap();
    let unmet = |what: &str, e: rusqlite::Error| Stop::Invalid(format!("no {what}: {e}"));
    let linked = |prefix: &str, language: &str| {
        let sql = "SELECT t.path FROM edge_targets t JOIN files f ON f.path = t.path
                   WHERE t.path >= ?1 || '/' AND t.path < ?1 || '0' AND f.language = ?2 AND t.site_path <> t.path
                   GROUP BY t.path ORDER BY count(DISTINCT t.site_path) DESC, t.path LIMIT 1";
        conn.query_row(sql, [prefix, language], |r| r.get::<_, String>(0))
            .map_err(|e| unmet(prefix, e))
    };
    let source = |prefix: &str, language: &str| {
        let path = linked(prefix, language)?;
        let sql = "SELECT s.name, s.name_start, s.name_end FROM edge_targets t JOIN symbols s ON s.path = t.path
                   AND s.kind = t.kind AND s.qualified_name = t.qualified_name AND s.ordinal = t.ordinal
                   WHERE t.path = ?1 AND s.name_end > s.name_start GROUP BY s.kind, s.qualified_name, s.ordinal
                   ORDER BY count(*) DESC, s.name_start, s.kind, s.qualified_name, s.ordinal LIMIT 1";
        conn.query_row(sql, [&path], |r| {
            Ok(Source {
                path: path.clone(),
                symbol: r.get(0)?,
                start: r.get::<_, u32>(1)? as usize,
                end: r.get::<_, u32>(2)? as usize,
            })
        })
        .map_err(|e| unmet(&path, e))
    };
    let document = linked("docs", "markdown")?;
    let sql =
        "SELECT start, end FROM anchors WHERE path = ?1 AND explicit = 0 ORDER BY start LIMIT 1";
    let heading = conn
        .query_row(sql, [&document], |r| {
            Ok((r.get::<_, u32>(0)? as usize, r.get::<_, u32>(1)? as usize))
        })
        .map_err(|e| unmet(&format!("heading in {document}"), e))?;
    Ok(Choices {
        rs: source("rs", "rust")?,
        ts: source("ts", "typescript")?,
        document,
        heading,
    })
}

/// The early check before any step: a fresh build of the trees, whose path the parent proves, and the choices from it.
fn throwaway(dir: &Path, from: &[PathBuf; 3]) -> Result<(), Stop> {
    let tree = dir.join("tree");
    for ((prefix, ..), from) in CORPORA.iter().zip(from) {
        if !from.is_dir() {
            return Err(Stop::Invalid(format!("the {prefix} tree is missing")));
        }
        copy_tree(from, &tree.join(prefix), "");
    }
    let data = dir.join("throwaway");
    absent(&data)?;
    let mut ix = open(&tree, &data, false);
    engine(
        "composite",
        dir,
        "first",
        "throwaway",
        &mut ix,
        Call::Rehash,
        Some("new"),
    )?;
    drop(ix);
    let choices = choose(&data)?;
    println!("composite {choices:?}");
    preconditions(&tree, &choices)?;
    let Choices { rs, ts, .. } = choices;
    let cross = format!(
        "[rs]({})\n[ts]({})\n`{}`\n`{}`\n",
        rs.path, ts.path, rs.symbol, ts.symbol
    );
    put(&tree, "cross.md", cross);
    Ok(())
}

fn read(tree: &Path, file: &str) -> Result<String, Stop> {
    std::fs::read_to_string(tree.join(file)).map_err(|e| Stop::Invalid(format!("{file}: {e}")))
}

/// The length of a byte order mark. The graph's positions are those of the text without it.
fn mark_len(bytes: &[u8]) -> usize {
    if bytes.starts_with("\u{feff}".as_bytes()) {
        3
    } else {
        0
    }
}

/// The file of a symbol, its name at the definition given the suffix `2`.
fn renamed_definition(tree: &Path, source: &Source) -> Result<Vec<u8>, Stop> {
    let mut bytes = std::fs::read(tree.join(&source.path))
        .map_err(|e| Stop::Invalid(format!("{}: {e}", source.path)))?;
    let mark = mark_len(&bytes);
    let (start, end) = (mark + source.start, mark + source.end);
    if bytes.get(start..end) != Some(source.symbol.as_bytes()) {
        return Err(Stop::Invalid(format!("{source:?} is not at its position")));
    }
    bytes.insert(end, b'2');
    Ok(bytes)
}

/// A file name with the case of its first letter changed.
fn other_case(name: &str) -> Result<String, Stop> {
    let mut letters = name.chars();
    let flipped = letters.next().map(|first| {
        let flipped = if first.is_lowercase() {
            first.to_uppercase().to_string()
        } else {
            first.to_lowercase().to_string()
        };
        (flipped != first.to_string()).then_some(flipped)
    });
    let Some(Some(flipped)) = flipped else {
        return Err(Stop::Invalid(format!("{name} has no case to change")));
    };
    Ok(format!("{flipped}{}", letters.as_str()))
}

/// Where the value of the `name = "..."` line inside `[package]` ends.
fn cargo_name_end(text: &str) -> Option<usize> {
    let mut at = 0;
    let mut package = false;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        // a later line could be part of a string rather than a key
        if line.contains("\"\"\"") || line.contains("'''") {
            return None;
        }
        let body = line.trim_start();
        if body.starts_with('[') {
            package = body.trim_end() == "[package]";
        } else if package
            && let Some(value) = body
                .strip_prefix("name")
                .and_then(|rest| rest.trim_start().strip_prefix('='))
                .and_then(|rest| rest.trim_start().strip_prefix('"'))
        {
            let (name, rest) = value.split_once('"')?;
            let rest = rest.trim();
            let alone = rest.is_empty() || rest.starts_with('#');
            let end = start + line.len() - value.len() + name.len();
            return (alone && !name.is_empty()).then_some(end);
        }
    }
    None
}

/// Where the top-level `name` of a JSON object ends: the one quote before which a `2` changes that value and no other.
fn json_name_end(text: &str) -> Option<usize> {
    let mut wanted: Value = serde_json::from_str(text).ok()?;
    let name = format!("{}2", wanted.get("name")?.as_str()?);
    wanted["name"] = Value::String(name);
    text.match_indices('"').map(|(at, _)| at).find(|&at| {
        let mut edited = text.to_owned();
        edited.insert(at, '2');
        serde_json::from_str::<Value>(&edited).is_ok_and(|value| value == wanted)
    })
}

/// A manifest with the suffix `2` on the package's name.
fn renamed_package(tree: &Path, file: &str) -> Result<String, Stop> {
    let mut text = read(tree, file)?;
    let end = if file.ends_with(".json") {
        json_name_end(&text)
    } else {
        cargo_name_end(&text)
    };
    let Some(end) = end else {
        return Err(Stop::Invalid(format!("{file}: no package name")));
    };
    text.insert(end, '2');
    Ok(text)
}

/// The document with ` changed` at the end of the text of its first heading.
fn changed_heading(tree: &Path, document: &str, span: (usize, usize)) -> Result<String, Stop> {
    let mut text = read(tree, document)?;
    let mark = mark_len(text.as_bytes());
    let (start, end) = (mark + span.0, mark + span.1);
    let Some(heading) = text.get(start..end) else {
        return Err(Stop::Invalid(format!("{document}: no heading at {span:?}")));
    };
    let heading = heading.trim_end_matches(['\r', '\n']);
    // a setext heading ends with its underline; its text ends on the line above
    let text_end = heading.rfind('\n').map_or(heading.len(), |at| {
        heading[..at].trim_end_matches('\r').len()
    });
    text.insert_str(start + text_end, " changed");
    Ok(text)
}

/// The file with its other line ends, and which change that is.
fn other_line_ends(tree: &Path, file: &str) -> Result<(String, &'static str), Stop> {
    let text = read(tree, file)?;
    if text.contains("\r\n") {
        Ok((text.replace("\r\n", "\n"), "CRLF to LF"))
    } else if text.contains('\n') {
        Ok((text.replace('\n', "\r\n"), "LF to CRLF"))
    } else {
        Err(Stop::Invalid(format!("{file}: no line end")))
    }
}

/// What the C steps need of the tree, asked before N and O are built.
fn preconditions(tree: &Path, choices: &Choices) -> Result<(), Stop> {
    let Choices {
        rs,
        ts,
        document,
        heading,
    } = choices;
    // cross.md links both by their bare paths
    for path in [&rs.path, &ts.path] {
        if path.contains([' ', '(', ')', '<', '>']) {
            return Err(Stop::Invalid(format!("{path}: not a bare link target")));
        }
    }
    renamed_definition(tree, ts)?;
    renamed_definition(tree, rs)?;
    other_case(ts.path.rsplit('/').next().unwrap())?;
    renamed_package(tree, "rs/Cargo.toml")?;
    renamed_package(tree, "ts/package.json")?;
    changed_heading(tree, document, *heading)?;
    other_line_ends(tree, &rs.path)?;
    Ok(())
}

fn steps(dir: &Path) -> Result<(), Stop> {
    use Call::Update;

    let Choices {
        rs,
        ts,
        document,
        heading,
    } = choose(&dir.join("throwaway"))?;
    let mut case = Case::start("composite", dir)?;
    let tree = case.tree.clone();
    let t = tree.as_path();

    put(t, &ts.path, renamed_definition(t, &ts)?);
    case.step("C1", Update(&[&ts.path]))?;
    put(t, &rs.path, renamed_definition(t, &rs)?);
    case.step("C2", Update(&[&rs.path]))?;
    let name = ts.path.rsplit('/').next().unwrap();
    let moved = format!("ts/moved/{name}");
    rename(t, &ts.path, &moved);
    case.step("C3", Update(&[&ts.path, &moved]))?;
    let bytes = std::fs::read(t.join(&rs.path)).unwrap();
    remove(t, &rs.path);
    case.step("C4", Update(&[&rs.path]))?;
    put(t, &rs.path, &bytes);
    case.step("C5", Update(&[&rs.path]))?;
    let renamed = format!("ts/moved/{}", other_case(name)?);
    rename(t, &moved, &renamed);
    case.step("C6", Update(&[&moved, &renamed]))?;
    let (text, done) = other_line_ends(t, &rs.path)?;
    println!("composite C7: {done}");
    put(t, &rs.path, text);
    case.step("C7", Update(&[&rs.path]))?;
    let extension = renamed.rsplit('.').next().unwrap();
    let copy = format!("ts/복사.{extension}");
    std::fs::copy(t.join(&renamed), t.join(&copy)).unwrap();
    put(t, "docs/새문서.md", format!("[copy](../{copy})\n"));
    case.step("C8", Update(&[&copy, "docs/새문서.md"]))?;
    let manifest = "rs/Cargo.toml";
    put(t, manifest, renamed_package(t, manifest)?);
    case.step("C9a", Update(&[manifest]))?;
    let manifest = "ts/package.json";
    put(t, manifest, renamed_package(t, manifest)?);
    case.step("C9b", Update(&[manifest]))?;
    put(t, &document, changed_heading(t, &document, heading)?);
    case.step("C10", Update(&[&document]))?;
    case.reopen();
    append(&t.join("cross.md"), "end");
    case.step("C11", Call::Sweep)?;
    case.finish()
}
