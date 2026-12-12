//! The TypeScript differential test (spec B4, docs/architecture.md §11): seeded edit scripts of 1-20 operations on a
//! scratch copy of a fetched TypeScript development corpus; after every operation the incremental graph's dump must
//! equal a fresh full build's dump. With one invalidation rule disabled it is the invalidator mutation test, whose
//! expectations per rule are the TypeScript column of the matrix in architecture §11 (owner decision Q6).
//!
//! The operations are text edits that need no parser (a declaration is a line at column 0 that starts with a keyword), so
//! some of them break the syntax: a graph built from a file that does not parse must still equal a full build.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use provemap_engine::confine::Root;
use provemap_engine::index::{Indexer, Invalidation};
use provemap_engine::store::{self, Reader};
use provemap_engine::typescript::TypeScript;

use crate::differential::{Failure, Files, Rng, dump, first_difference, load, put, writer};

/// What a rule switch must do on a TypeScript corpus (design 2.4 and owner decisions Q6 and item 12: rule 5 is independent, an unowned
/// path that shadows a configuration file needs it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// An independent rule: its switch off must fail some seed.
    MustFail,
    /// Another rule covers it: asserted silent, so a change that makes it necessary shows up.
    Redundant,
}

/// The TypeScript column of the matrix: (rule of architecture §3, expectation).
pub const MATRIX: [(u8, Expect); 6] = [
    (1, Expect::MustFail),
    (2, Expect::Redundant),
    (3, Expect::MustFail),
    (4, Expect::MustFail),
    (5, Expect::MustFail),
    (6, Expect::Redundant),
];

/// After a rule switch's run: removes the scratch tree of a failure that is the asserted outcome of a must-fail switch (a witness).
pub fn discard_witness(expect: Expect, failure: &Failure) {
    if expect == Expect::MustFail {
        let _ = std::fs::remove_dir_all(&failure.scratch);
    }
}

/// Runs one seed in `scratch`; on success the scratch directory is deleted and the operation kinds are counted.
pub fn run_seed(
    seed: u64,
    base: &Files,
    invalidation: Invalidation,
    scratch: &Path,
    kinds: &mut BTreeMap<String, usize>,
) -> Result<std::result::Result<usize, Failure>> {
    let _ = std::fs::remove_dir_all(scratch);
    let (root, data, full) = (
        scratch.join("root"),
        scratch.join("data"),
        scratch.join("full"),
    );
    for (p, bytes) in base {
        put(&root, p, bytes)?;
    }
    let mut state = State {
        rng: Rng(seed),
        stash: Files::new(),
        hot: vec![],
        hot_files: vec![],
        hot_bare: vec![],
    };
    let mut ix = Indexer::new(Root::new(&root)?, writer(&data)?, TypeScript::default());
    ix.invalidation = invalidation;
    ix.sweep()?;
    Reader::open(&data)?.read(|conn| store::completion(conn)?.require_ready())?;
    let ops = 1 + state.rng.below(20);
    let mut log = vec![];
    for _ in 0..ops {
        let (what, paths) = operate(&mut state, &root)?;
        *kinds
            .entry(what.split(' ').next().unwrap_or("").to_string())
            .or_default() += 1;
        log.push(what);
        let incremental = match ix.update(&paths) {
            Ok(_) => dump(&data)?,
            Err(e) => format!("update failed: {e}"),
        };
        let fresh = full_dump(&root, &full)?;
        if incremental != fresh {
            return Ok(Err(Failure {
                seed,
                operations: log,
                difference: first_difference(&incremental, &fresh),
                scratch: scratch.to_path_buf(),
            }));
        }
    }
    drop(ix);
    let _ = std::fs::remove_dir_all(scratch);
    Ok(Ok(ops))
}

fn full_dump(root: &Path, data: &Path) -> Result<String> {
    let mut ix = Indexer::new(Root::new(root)?, writer(data)?, TypeScript::default());
    ix.sweep()?;
    drop(ix);
    dump(data)
}

struct State {
    rng: Rng,
    /// Files deleted or moved away, to bring back.
    stash: Files,
    /// A few names and files per seed that edits favour, so that edits meet: an import and the declaration it names.
    hot: Vec<String>,
    hot_files: Vec<String>,
    /// A bare module name per seed that imports, declarations and mappings favour, so that they meet.
    hot_bare: Vec<String>,
}

const SOURCE: &[&str] = &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
const KEYWORDS: &[&str] = &[
    "function",
    "class",
    "const",
    "let",
    "var",
    "type",
    "interface",
    "enum",
    "namespace",
];

fn is_source(path: &str) -> bool {
    SOURCE.iter().any(|e| path.ends_with(e))
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// A declaration at column 0: its byte range (whole lines) and its name.
struct Decl {
    start: usize,
    end: usize,
    name: String,
    exported: bool,
}

fn decls(text: &str) -> Vec<Decl> {
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut out = vec![];
    let mut i = 0;
    while i < starts.len() {
        let s = starts[i];
        let line = &text[s..text[s..].find('\n').map_or(text.len(), |n| s + n)];
        let mut rest = line;
        let exported = rest.starts_with("export ");
        for prefix in ["export ", "default ", "declare ", "abstract ", "async "] {
            if let Some(r) = rest.strip_prefix(prefix) {
                rest = r;
            }
        }
        let name = KEYWORDS.iter().find_map(|k| {
            let r = rest.strip_prefix(k)?.strip_prefix(' ')?;
            let r = r.strip_prefix('*').unwrap_or(r).trim_start();
            let n: String = r.chars().take_while(|c| is_ident(*c)).collect();
            (!n.is_empty()).then_some(n)
        });
        let Some(name) = name else {
            i += 1;
            continue;
        };
        // the declaration runs to the line where braces balance, or to a line that ends the statement
        let mut depth = 0i64;
        let mut j = i;
        loop {
            let ls = starts[j];
            let le = text[ls..].find('\n').map_or(text.len(), |n| ls + n);
            for c in text[ls..le].chars() {
                match c {
                    '{' | '(' | '[' => depth += 1,
                    '}' | ')' | ']' => depth -= 1,
                    _ => {}
                }
            }
            let t = text[ls..le].trim_end();
            if (depth <= 0 && (t.ends_with(';') || t.ends_with('}') || t.ends_with("};")))
                || j + 1 >= starts.len()
                || j - i >= 80
            {
                break;
            }
            j += 1;
        }
        let end = if j + 1 < starts.len() {
            starts[j + 1]
        } else {
            text.len()
        };
        out.push(Decl {
            start: s,
            end,
            name,
            exported,
        });
        i = j + 1;
    }
    out
}

/// The module specifiers of the import, export-from and require forms in a text, with their byte ranges (without quotes).
fn specifiers(text: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    for marker in [" from ", "import ", "require("] {
        for (at, _) in text.match_indices(marker) {
            let after = &text[at + marker.len()..];
            let Some(q) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
                continue;
            };
            if let Some(n) = after[1..].find(q) {
                let from = at + marker.len() + 1;
                if after[1..1 + n].chars().all(|c| c != '\n') {
                    out.push((from, from + n));
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The relative specifier from one file to another, without the extension.
fn relative(from: &str, to: &str) -> String {
    let f: Vec<&str> = from.split('/').collect();
    let t: Vec<&str> = to.split('/').collect();
    let f = &f[..f.len() - 1];
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = vec![];
    for _ in common..f.len() {
        parts.push("..".into());
    }
    parts.extend(t[common..].iter().map(|s| s.to_string()));
    let mut s = parts.join("/");
    if let Some(dot) = s.rfind('.')
        && s[dot..].len() <= 5
        && !s[dot..].contains('/')
    {
        s.truncate(dot);
    }
    if !s.starts_with('.') {
        s = format!("./{s}");
    }
    s
}

/// The bare module names (not relative, not 'node:') that the sources import.
fn bare_specifiers(tree: &Files, sources: &[String]) -> Vec<String> {
    // two names the corpus does not import, so that an import of one and a later declaration or mapping of it meet
    let mut bare = vec!["ambient-lib".to_string(), "mapped-lib".to_string()];
    for p in sources {
        if let Some(b) = tree.get(p) {
            let t = String::from_utf8_lossy(b);
            for (a, z) in specifiers(&t) {
                if !t[a..].starts_with('.')
                    && !t[a..].starts_with("node:")
                    && !t[a..z].contains('"')
                {
                    bare.push(t[a..z].to_string());
                }
            }
        }
    }
    bare
}

fn vocabulary(tree: &Files) -> Vec<String> {
    let mut names = BTreeSet::new();
    for (p, bytes) in tree {
        if is_source(p) {
            for d in decls(&String::from_utf8_lossy(bytes)) {
                names.insert(d.name);
            }
        }
    }
    let mut out: Vec<String> = names.into_iter().collect();
    for n in ["alpha", "Beta", "gamma", "Delta"] {
        out.push(n.to_string());
    }
    out
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    v
}

fn operate(s: &mut State, root: &Path) -> Result<(String, Vec<String>)> {
    let tree = load(root)?;
    let sources: Vec<String> = tree.keys().filter(|p| is_source(p)).cloned().collect();
    let names = vocabulary(&tree);
    if s.hot.is_empty() {
        for _ in 0..3 {
            s.hot.push(s.rng.pick(&names).clone());
        }
        for _ in 0..2 {
            if !sources.is_empty() {
                s.hot_files.push(s.rng.pick(&sources).clone());
            }
        }
        let bare = bare_specifiers(&tree, &sources);
        s.hot_bare.push(s.rng.pick(&bare).clone());
    }
    let favour = |all: &[String], hot: &[String]| -> Vec<String> {
        let mut out = all.to_vec();
        out.extend(hot.iter().cycle().take(all.len() * 2).cloned());
        out
    };
    let names = favour(&names, &s.hot);
    let hot_files: Vec<String> = s
        .hot_files
        .iter()
        .filter(|f| tree.contains_key(*f))
        .cloned()
        .collect();
    let sources = favour(&sources, &hot_files);
    let bare = favour(&bare_specifiers(&tree, &sources), &s.hot_bare);
    let rng = &mut s.rng;
    let nothing = || Ok(("nothing".to_string(), vec![]));
    if sources.is_empty() && rng.below(2) == 0 {
        return nothing();
    }
    let f = if sources.is_empty() {
        "src/index.ts".to_string()
    } else {
        rng.pick(&sources).clone()
    };
    let text = String::from_utf8_lossy(tree.get(&f).map_or(&[][..], |v| v)).into_owned();
    let write = |f: &str, t: String, what: String| -> Result<(String, Vec<String>)> {
        put(root, f, t.as_bytes())?;
        Ok((what, vec![f.to_string()]))
    };
    let ds = decls(&text);
    // imports of bare names, declarations of them and tsconfig mappings of them are drawn more often: they are what the
    // resolution inputs change
    let op = match rng.below(33) {
        28 | 29 => 22,
        30 => 20,
        31 | 32 => 25,
        v => v,
    };
    match op {
        // add a declaration, often under a name the corpus already uses
        0 | 1 => {
            let n = rng.pick(&names).clone();
            let def = match rng.below(7) {
                0 => format!("export function {n}() {{}}\n"),
                1 => format!("export const {n} = 1;\n"),
                2 => format!("export class {n} {{}}\n"),
                3 => format!("export interface {n} {{ a: number }}\n"),
                4 => format!("export type {n} = {};\n", rng.pick(&names)),
                5 => format!("export enum {n} {{ A, B }}\n"),
                _ => format!("function {n}() {{}}\n"),
            };
            let at = *rng.pick(&line_starts(&text));
            let t = format!("{}{def}{}", &text[..at], &text[at..]);
            write(&f, t, format!("add {} in {f}", def.trim()))
        }
        // remove a declaration
        2 | 3 => {
            if ds.is_empty() {
                return nothing();
            }
            let d = rng.pick(&ds);
            let t = format!("{}{}", &text[..d.start], &text[d.end..]);
            write(&f, t, format!("remove {} in {f}", d.name))
        }
        // rename a declaration: to another name of the corpus, by case only, or to a new name
        4 | 5 => {
            if ds.is_empty() {
                return nothing();
            }
            let d = rng.pick(&ds);
            let to = match rng.below(3) {
                0 => rng.pick(&names).clone(),
                1 => {
                    let mut c = d.name.chars();
                    let first = c.next().unwrap_or('x');
                    let flipped: String = if first.is_uppercase() {
                        first.to_lowercase().collect()
                    } else {
                        first.to_uppercase().collect()
                    };
                    format!("{flipped}{}", c.as_str())
                }
                _ => format!("{}New", d.name),
            };
            let decl = &text[d.start..d.end];
            let first_line_end = decl.find('\n').unwrap_or(decl.len());
            let head = decl[..first_line_end].replacen(&d.name, &to, 1);
            let t = format!(
                "{}{head}{}{}",
                &text[..d.start],
                &decl[first_line_end..],
                &text[d.end..]
            );
            write(&f, t, format!("rename {} to {to} in {f}", d.name))
        }
        // add or remove the export keyword of a declaration
        6 | 7 => {
            if ds.is_empty() {
                return nothing();
            }
            let d = rng.pick(&ds);
            let t = if d.exported {
                format!(
                    "{}{}",
                    &text[..d.start],
                    text[d.start..].replacen("export ", "", 1)
                )
            } else {
                format!("{}export {}", &text[..d.start], &text[d.start..])
            };
            write(&f, t, format!("toggle export of {} in {f}", d.name))
        }
        // change the name an import takes, or give it an alias
        8 | 9 => {
            let lines: Vec<&str> = text.lines().collect();
            let imports: Vec<usize> = (0..lines.len())
                .filter(|i| {
                    lines[*i].trim_start().starts_with("import ") && lines[*i].contains('{')
                })
                .collect();
            if imports.is_empty() {
                return nothing();
            }
            let i = *rng.pick(&imports);
            let (l, to) = (lines[i], rng.pick(&names).clone());
            let (a, b) = (l.find('{').unwrap_or(0) + 1, l.find('}').unwrap_or(l.len()));
            if a > b {
                return nothing();
            }
            let inner: Vec<&str> = l[a..b]
                .split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .collect();
            if inner.is_empty() {
                return nothing();
            }
            let k = rng.below(inner.len());
            let mut inner: Vec<String> = inner.iter().map(|x| x.to_string()).collect();
            let old = inner[k].clone();
            inner[k] = if rng.below(2) == 0 {
                to.clone()
            } else {
                format!("{} as {to}", old.split(" as ").next().unwrap_or(&old))
            };
            let mut out: Vec<String> = lines.iter().map(|x| x.to_string()).collect();
            out[i] = format!(
                "{}{{ {} }}{}",
                &l[..a - 1],
                inner.join(", "),
                &l[(b + 1).min(l.len())..]
            );
            let t = out.join("\n") + if text.ends_with('\n') { "\n" } else { "" };
            write(&f, t, format!("change import {old} in {f}"))
        }
        // point a module specifier at another module of the corpus, or toggle its extension
        10 | 11 => {
            let specs: Vec<(usize, usize)> = specifiers(&text)
                .into_iter()
                .filter(|(a, _)| text[*a..].starts_with('.'))
                .collect();
            if specs.is_empty() {
                return nothing();
            }
            let (a, b) = *rng.pick(&specs);
            let old = text[a..b].to_string();
            let new = match rng.below(4) {
                0 => format!("{old}.js"),
                1 => old.trim_end_matches(".js").to_string(),
                2 => format!("{old}/index"),
                _ => {
                    let others: Vec<&String> = sources.iter().filter(|x| **x != f).collect();
                    if others.is_empty() {
                        return nothing();
                    }
                    relative(&f, rng.pick(&others))
                }
            };
            let t = format!("{}{new}{}", &text[..a], &text[b..]);
            write(&f, t, format!("respecify {old} as {new} in {f}"))
        }
        // add an import of a name from a module of the corpus, an export-from or a re-export of everything
        12 | 13 => {
            let others: Vec<&String> = sources.iter().filter(|x| **x != f).collect();
            if others.is_empty() {
                return nothing();
            }
            let from = relative(&f, rng.pick(&others));
            let n = rng.pick(&names).clone();
            let line = match rng.below(4) {
                0 => format!("import {{ {n} }} from \"{from}\";\n"),
                1 => format!("import * as {n} from \"{from}\";\n"),
                2 => format!("export {{ {n} }} from \"{from}\";\n"),
                _ => format!("export * from \"{from}\";\n"),
            };
            let t = format!("{line}{text}");
            write(&f, t, format!("add {} in {f}", line.trim()))
        }
        // delete a file, or bring a stashed one back
        14 => {
            if sources.is_empty() {
                return nothing();
            }
            if rng.below(3) == 0 && !s.stash.is_empty() {
                let k = s
                    .stash
                    .keys()
                    .nth(rng.below(s.stash.len()))
                    .cloned()
                    .unwrap_or_default();
                let bytes = s.stash.remove(&k).unwrap_or_default();
                put(root, &k, &bytes)?;
                return Ok((format!("restore {k}"), vec![k]));
            }
            std::fs::remove_file(root.join(&f))?;
            s.stash.insert(f.clone(), tree[&f].clone());
            Ok((format!("delete {f}"), vec![f]))
        }
        // move a file to another directory, or rename it by case only
        15 | 16 => {
            if !tree.contains_key(&f) {
                return nothing();
            }
            let (dir, name) = f.rsplit_once('/').unwrap_or(("", &f));
            let to = if rng.below(2) == 0 {
                let swapped: String = name
                    .chars()
                    .enumerate()
                    .map(|(i, c)| {
                        if i == 0 {
                            if c.is_uppercase() {
                                c.to_ascii_lowercase()
                            } else {
                                c.to_ascii_uppercase()
                            }
                        } else {
                            c
                        }
                    })
                    .collect();
                if dir.is_empty() {
                    swapped
                } else {
                    format!("{dir}/{swapped}")
                }
            } else {
                format!("moved/{name}")
            };
            if to == f || tree.contains_key(&to) {
                return nothing();
            }
            std::fs::create_dir_all(root.join(&to).parent().unwrap_or(root))?;
            let tmp = root.join(format!("{f}.moving"));
            std::fs::rename(root.join(&f), &tmp)?;
            std::fs::rename(&tmp, root.join(&to))?;
            Ok((format!("move {f} to {to}"), vec![f, to]))
        }
        // add a file that copies another's text
        17 => {
            let from = rng.pick(&sources).clone();
            let name = format!("added/copy_{}.ts", rng.below(100));
            let bytes = tree.get(&from).cloned().unwrap_or_default();
            put(root, &name, &bytes)?;
            Ok((format!("add {name} from {from}"), vec![name]))
        }
        // touch a file without changing its text
        18 => {
            if !tree.contains_key(&f) {
                return nothing();
            }
            put(root, &f, text.as_bytes())?;
            Ok((format!("touch {f}"), vec![f]))
        }
        // edit package.json: the module type, the entry points
        19 => {
            let pkgs: Vec<&String> = tree
                .keys()
                .filter(|p| p.ends_with("package.json"))
                .collect();
            if pkgs.is_empty() {
                return nothing();
            }
            let p = (*rng.pick(&pkgs)).clone();
            let t = String::from_utf8_lossy(&tree[&p]).into_owned();
            let line = match rng.below(3) {
                0 => "\"type\": \"module\"",
                1 => "\"main\": \"./src/index.js\"",
                _ => "\"types\": \"./index.d.ts\"",
            };
            let t = if t.contains(line) {
                t.replacen(&format!("  {line},\n"), "", 1)
                    .replacen(line, "\"private\": true", 1)
            } else {
                t.replacen('{', &format!("{{\n  {line},"), 1)
            };
            write(&p, t, format!("edit {p}"))
        }
        // edit a tsconfig.json: base URL, resolution mode, or a path mapping of a bare name the corpus imports to a file of it
        20 => {
            let cfgs: Vec<&String> = tree
                .keys()
                .filter(|p| p.ends_with("tsconfig.json") || p.ends_with("jsconfig.json"))
                .collect();
            if cfgs.is_empty() {
                return nothing();
            }
            let p = (*rng.pick(&cfgs)).clone();
            let t = String::from_utf8_lossy(&tree[&p]).into_owned();
            // a config that extends another is not proven by provemap: dropping the line makes it provable
            if rng.below(4) == 0 && t.contains("\"extends\"") {
                let kept: Vec<&str> = t.lines().filter(|l| !l.contains("\"extends\"")).collect();
                let t = kept.join("\n") + if t.ends_with('\n') { "\n" } else { "" };
                return write(&p, t, format!("edit {p}: drop extends"));
            }
            let line = match rng.below(4) {
                0 => "\"resolveJsonModule\": true".to_string(),
                1 => "\"moduleResolution\": \"bundler\"".to_string(),
                _ if bare.is_empty() => "\"resolveJsonModule\": true".to_string(),
                _ => format!(
                    "\"paths\": {{ \"{}\": [\"./{}\"] }}, \"baseUrl\": \".\"",
                    rng.pick(&bare),
                    rng.pick(&sources)
                ),
            };
            // a line this operation wrote earlier is taken out again, so that a script goes back and forth
            let kind = line.split(':').next().unwrap_or("").to_string();
            let written =
                |l: &str| l.trim_start().starts_with(&kind) && l.trim_end().ends_with(',');
            let t = if t.lines().any(written) {
                let kept: Vec<&str> = t.lines().filter(|l| !written(l)).collect();
                kept.join("\n") + if t.ends_with('\n') { "\n" } else { "" }
            } else if t.contains("\"compilerOptions\": {") {
                t.replacen(
                    "\"compilerOptions\": {",
                    &format!("\"compilerOptions\": {{\n    {line},"),
                    1,
                )
            } else {
                t.replacen(
                    '{',
                    &format!("{{\n  \"compilerOptions\": {{\n    {line},\n  }},"),
                    1,
                )
            };
            write(&p, t, format!("edit {p}: {line}"))
        }
        // edit the root .gitignore: ignore a source file, or drop the last line
        21 => {
            let p = ".gitignore".to_string();
            let t = tree
                .get(&p)
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let t = if rng.below(2) == 0 && !t.is_empty() {
                let cut = t.trim_end().rfind('\n').map_or(0, |i| i + 1);
                t[..cut].to_string()
            } else {
                format!("{t}{}\n", f)
            };
            write(&p, t, "edit .gitignore".to_string())
        }
        // add an ambient declaration of a bare module name the corpus imports: in a source file, or in a package under
        // node_modules (which the walk does not read as a source: it is a resolution input), and take it out again
        22 => {
            let m = if rng.below(2) == 0 {
                "mapped-lib".to_string()
            } else {
                rng.pick(&bare).clone()
            };
            let body = format!("declare module \"{m}\" {{ export const ambient: number; }}\n");
            let name = if rng.below(2) == 0 {
                format!("types/ambient_{}.d.ts", rng.below(4))
            } else {
                "node_modules/ambient-pkg/index.d.ts".to_string()
            };
            if tree.contains_key(&name) && rng.below(2) == 0 {
                std::fs::remove_file(root.join(&name))?;
                return Ok((format!("remove ambient {name}"), vec![name]));
            }
            put(root, &name, body.as_bytes())?;
            Ok((format!("add ambient {m} in {name}"), vec![name]))
        }
        // add an import of a bare module name: one the corpus imports, or one of the two names only declarations and mappings reach
        24 => {
            let (m, n) = (rng.pick(&bare).clone(), rng.pick(&names).clone());
            let line = if rng.below(2) == 0 {
                format!("import {{ {n} }} from \"{m}\";\n")
            } else {
                format!("import \"{m}\";\n")
            };
            let t = format!("{line}{text}");
            write(&f, t, format!("add {} in {f}", line.trim()))
        }
        // the setting a bare name needs to be proven resolved by a path mapping: the root config is rewritten to a plain one that maps
        // `mapped-lib` to a source file, and a file imports it; a later ambient declaration of the name (a package under
        // node_modules) changes what the import means without touching any file the import reaches
        25 => {
            let target = rng.pick(&sources).clone();
            let n = rng.pick(&names).clone();
            let line = if rng.below(2) == 0 {
                format!("import {{ {n} }} from \"mapped-lib\";\n")
            } else {
                "import \"mapped-lib\";\n".to_string()
            };
            put(
                root,
                "tsconfig.json",
                format!(
                    "{{\n  \"compilerOptions\": {{\n    \"baseUrl\": \".\",\n    \"paths\": {{ \"mapped-lib\": [\"./{target}\"] }}\n  }}\n}}\n"
                )
                .as_bytes(),
            )?;
            put(root, &f, format!("{line}{text}").as_bytes())?;
            Ok((
                format!("set up mapped-lib to {target}, imported in {f}"),
                vec!["tsconfig.json".to_string(), f.clone()],
            ))
        }
        // the setting only a path-only file can break (owner item 12, architecture §11 rule 5): the root config is rewritten to one that
        // extends `./shadow-base.txt`, which is read as `shadow-base.txt.json` while no `shadow-base.txt` exists, and that file maps
        // `mapped-lib` to a source file, which a file imports
        26 => {
            let target = rng.pick(&sources).clone();
            let n = rng.pick(&names).clone();
            put(
                root,
                "shadow-base.txt.json",
                format!(
                    "{{\n  \"compilerOptions\": {{\n    \"baseUrl\": \".\",\n    \"paths\": {{ \"mapped-lib\": [\"./{target}\"] }}\n  }}\n}}\n"
                )
                .as_bytes(),
            )?;
            put(
                root,
                "tsconfig.json",
                b"{\n  \"extends\": \"./shadow-base.txt\"\n}\n",
            )?;
            put(
                root,
                &f,
                format!("import {{ {n} }} from \"mapped-lib\";\n{text}").as_bytes(),
            )?;
            Ok((
                format!(
                    "set up shadow-base.txt.json to map mapped-lib to {target}, imported in {f}"
                ),
                vec![
                    "shadow-base.txt.json".to_string(),
                    "tsconfig.json".to_string(),
                    f.clone(),
                ],
            ))
        }
        // add or take out `shadow-base.txt`: a file no extractor owns, which shadows the `extends` target of operation 26's config
        // (no source file's text, no resolution input and no package declaration changes, only a path appears or disappears)
        27 => {
            let name = "shadow-base.txt".to_string();
            if tree.contains_key(&name) {
                std::fs::remove_file(root.join(&name))?;
                return Ok((format!("remove unowned {name}"), vec![name]));
            }
            put(root, &name, b"{}\n")?;
            Ok((format!("add unowned {name}"), vec![name]))
        }
        // raw byte edits that may break parsing
        23 => {
            if text.is_empty() {
                return nothing();
            }
            let mut b = text.clone().into_bytes();
            let at = rng.below(b.len());
            match rng.below(3) {
                0 => b.truncate(at),
                1 => {
                    b.splice(at..at, *b"}{;");
                }
                _ => {
                    b.splice(at..at, *b"\xff\xfe");
                }
            };
            put(root, &f, &b)?;
            Ok((format!("bytes in {f}"), vec![f]))
        }
        // delete, duplicate or swap a line
        _ => {
            let lines: Vec<&str> = text.split('\n').collect();
            if lines.len() < 2 {
                return nothing();
            }
            let i = rng.below(lines.len());
            let mut out: Vec<String> = lines.iter().map(|x| x.to_string()).collect();
            let what = match rng.below(3) {
                0 => {
                    out.remove(i);
                    "delete"
                }
                1 => {
                    out.insert(i, lines[i].to_string());
                    "duplicate"
                }
                _ => {
                    let j = rng.below(lines.len());
                    out.swap(i, j);
                    "swap"
                }
            };
            write(&f, out.join("\n"), format!("{what} line {i} of {f}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review 197 F2: the scratch tree of an unexpected failure (a redundant switch that fails a seed) is the failing input and
    /// stays; only a must-fail switch's witness is removed.
    #[test]
    fn only_a_must_fail_witness_is_discarded() {
        let base = std::env::temp_dir().join(format!("provemap-ts-discard-{}", std::process::id()));
        for (expect, kept) in [(Expect::MustFail, false), (Expect::Redundant, true)] {
            let scratch = base.join(format!("{expect:?}"));
            std::fs::create_dir_all(scratch.join("root")).unwrap();
            let failure = Failure {
                seed: 0,
                operations: vec![],
                difference: String::new(),
                scratch: scratch.clone(),
            };
            discard_witness(expect, &failure);
            assert_eq!(scratch.exists(), kept, "{expect:?}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
