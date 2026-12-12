//! The Rust differential test (spec A2, docs/architecture.md §11): seeded edit scripts of 1–20 operations on a
//! scratch copy of a fetched corpus; after every operation the incremental graph's dump must equal a fresh full
//! build's dump. With one invalidation rule disabled it is the invalidator mutation test.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use provemap_engine::confine::Root;
use provemap_engine::index::{Indexer, Invalidation};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, Writer};

/// A tree's files by relative path.
pub type Files = BTreeMap<String, Vec<u8>>;

pub fn load(dir: &Path) -> Result<Files> {
    let mut out = Files::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).with_context(|| format!("reading {}", d.display()))? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir)?.to_string_lossy().replace('\\', "/");
                out.insert(rel, std::fs::read(&p)?);
            }
        }
    }
    Ok(out)
}

/// The rules of architecture §3, by number, as [Invalidation] switches with one rule off.
pub fn without(rule: u8) -> Invalidation {
    let all = Invalidation::default();
    match rule {
        1 => Invalidation {
            changed_files: false,
            ..all
        },
        2 => Invalidation {
            names: false,
            ..all
        },
        3 => Invalidation {
            exports: false,
            ..all
        },
        4 => Invalidation {
            inputs: false,
            ..all
        },
        5 => Invalidation {
            paths: false,
            ..all
        },
        6 => Invalidation {
            targets: false,
            ..all
        },
        _ => all,
    }
}

/// A seed whose graphs differed: kept with its scratch tree so that it can be reproduced.
pub struct Failure {
    pub seed: u64,
    pub operations: Vec<String>,
    pub difference: String,
    pub scratch: PathBuf,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "seed {}: the incremental graph differs from a full build",
            self.seed
        )?;
        for (i, op) in self.operations.iter().enumerate() {
            writeln!(f, "  {i}: {op}")?;
        }
        writeln!(
            f,
            "first difference (- incremental, + full):\n{}",
            self.difference
        )?;
        write!(f, "scratch tree kept at {}", self.scratch.display())
    }
}

/// Failures, operations, operation kinds and the first error, as the threads of [search] collect them.
type Found = (
    Vec<Failure>,
    usize,
    BTreeMap<String, usize>,
    Option<anyhow::Error>,
);

/// What a run of seeds found: the failing seed with the lowest number, if any, and the operations the passing seeds ran.
pub struct Outcome {
    pub failure: Option<Failure>,
    pub operations: usize,
    pub kinds: BTreeMap<String, usize>,
}

/// Runs `seeds` on `jobs` threads, each seed in its own scratch directory. Seeds are handed out in order and seeds above
/// a failing one are skipped, so the failure reported is the lowest failing seed of the range, as a serial run finds it.
pub fn search(
    seeds: std::ops::Range<u64>,
    base: &Files,
    alt: &Files,
    invalidation: Invalidation,
    tag: &str,
    jobs: usize,
) -> Result<Outcome> {
    search_with(seeds, tag, jobs, &|seed, scratch, kinds| {
        run_seed(seed, base, alt, invalidation, scratch, kinds)
    })
}

/// One seed of a language's differential test: the number, the scratch directory and the operation-kind counter.
pub type SeedRun<'a> = dyn Fn(u64, &Path, &mut BTreeMap<String, usize>) -> Result<std::result::Result<usize, Failure>>
    + Sync
    + 'a;

/// [search] over any language's seed runner.
pub fn search_with(
    seeds: std::ops::Range<u64>,
    tag: &str,
    jobs: usize,
    run: &SeedRun<'_>,
) -> Result<Outcome> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    let next = AtomicU64::new(seeds.start);
    let lowest = AtomicU64::new(u64::MAX);
    let found: Mutex<Found> = Mutex::new((vec![], 0, BTreeMap::new(), None));
    std::thread::scope(|s| {
        for _ in 0..jobs.max(1) {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, SeqCst);
                    if seed >= seeds.end || seed > lowest.load(SeqCst) {
                        break;
                    }
                    let scratch = std::env::temp_dir()
                        .join(format!("provemap-a2-{}-{tag}-{seed}", std::process::id()));
                    let mut kinds = BTreeMap::new();
                    let outcome = run(seed, &scratch, &mut kinds);
                    let mut f = found.lock().expect("no thread panics holding the lock");
                    match outcome {
                        Ok(Ok(n)) => {
                            f.1 += n;
                            for (k, v) in kinds {
                                *f.2.entry(k).or_default() += v;
                            }
                        }
                        Ok(Err(failure)) => {
                            lowest.fetch_min(seed, SeqCst);
                            f.0.push(failure);
                        }
                        Err(e) => {
                            lowest.fetch_min(seed, SeqCst);
                            if f.3.is_none() {
                                f.3 = Some(e.context(format!("seed {seed}")));
                            }
                        }
                    }
                }
            });
        }
    });
    let (mut failures, operations, kinds, error) = found
        .into_inner()
        .expect("no thread panics holding the lock");
    if let Some(e) = error {
        return Err(e);
    }
    failures.sort_by_key(|f| f.seed);
    let mut failures = failures.into_iter();
    let failure = failures.next();
    for f in failures {
        let _ = std::fs::remove_dir_all(&f.scratch);
    }
    Ok(Outcome {
        failure,
        operations,
        kinds,
    })
}

/// Runs one seed in `scratch`; on success the scratch directory is deleted and the operation kinds are counted.
pub fn run_seed(
    seed: u64,
    base: &Files,
    alt: &Files,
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
        on_alt: false,
        hot: vec![],
        hot_modules: vec![],
        hot_files: vec![],
    };
    // a library without a binary gets one that reaches it by the package name, so that edits of the library meet it
    if base.contains_key("src/lib.rs") && !base.contains_key("src/main.rs") {
        let (names, modules) = vocabulary(base);
        let modules: Vec<String> = modules
            .into_iter()
            .filter(|m| !matches!(m.as_str(), "crate" | "self" | "super"))
            .collect();
        let m = if modules.is_empty() {
            "crate".to_string()
        } else {
            state.rng.pick(&modules).clone()
        };
        let n = state.rng.pick(&names).clone();
        put(&root, "src/main.rs", bin_text(base, &m, &n).as_bytes())?;
    }
    // references from the crate root, through the type, to the items of a type with two impl blocks in a file, so that
    // a move between the blocks (op 20) meets sites outside the file whose edges need not target it
    if let Some(r) = ["src/lib.rs", "src/main.rs"]
        .into_iter()
        .find(|p| base.contains_key(*p))
    {
        let mut lets = String::new();
        for (p, bytes) in base {
            let Some(m) = p.strip_prefix("src/").and_then(|m| m.strip_suffix(".rs")) else {
                continue;
            };
            if m.starts_with("bin/") {
                continue;
            }
            let m = m.trim_end_matches("/mod");
            let path = if m == "lib" || m == "main" {
                "crate".to_string()
            } else {
                format!("crate::{}", m.replace('/', "::"))
            };
            let text = String::from_utf8_lossy(bytes);
            let impls = impl_blocks(&text);
            for (it, to) in twin_impl_items(&text, &impls) {
                lets += &format!("    let _ = {path}::{}::{};\n", impls[to[0]].2, it.name);
            }
        }
        if !lets.is_empty() {
            let mut t = base[r].clone();
            t.extend_from_slice(format!("\nfn probe_impl_items() {{\n{lets}}}\n").as_bytes());
            put(&root, r, &t)?;
        }
    }
    let mut ix = Indexer::new(Root::new(&root)?, writer(&data)?, Rust);
    ix.invalidation = invalidation;
    ix.sweep()?;
    Reader::open(&data)?.read(|conn| store::completion(conn)?.require_ready())?;
    let ops = 1 + state.rng.below(20);
    let mut log = vec![];
    for _ in 0..ops {
        let (what, paths) = operate(&mut state, &root, base, alt)?;
        *kinds
            .entry(what.split(' ').next().unwrap_or("").to_string())
            .or_default() += 1;
        log.push(what);
        let updated = ix.update(&paths);
        let incremental = match updated {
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

pub fn writer(data: &Path) -> Result<Writer> {
    let _ = std::fs::remove_dir_all(data);
    Writer::open(data)?.context("another writer holds the scratch data directory")
}

pub fn dump(data: &Path) -> Result<String> {
    Ok(Reader::open(data)?
        .read(|conn| {
            store::completion(conn)?.require_ready()?;
            store::dump(conn)
        })?
        .value)
}

fn full_dump(root: &Path, data: &Path) -> Result<String> {
    let mut ix = Indexer::new(Root::new(root)?, writer(data)?, Rust);
    ix.sweep()?;
    drop(ix);
    dump(data)
}

pub fn first_difference(a: &str, b: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let i = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = String::new();
    for l in a.iter().skip(i).take(5) {
        out += &format!("- {l}\n");
    }
    for l in b.iter().skip(i).take(5) {
        out += &format!("+ {l}\n");
    }
    out
}

pub fn put(root: &Path, rel: &str, bytes: &[u8]) -> Result<()> {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().context("a file has a parent")?)?;
    std::fs::write(p, bytes)?;
    Ok(())
}

/// splitmix64, as in the toy differential test.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

struct State {
    rng: Rng,
    /// Files deleted or moved away, to bring back.
    stash: Files,
    on_alt: bool,
    hot: Vec<String>,
    hot_modules: Vec<String>,
    hot_files: Vec<String>,
}

const KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "const",
    "continue",
    "crate",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "pub",
    "ref",
    "return",
    "self",
    "Self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "type",
    "union",
    "unsafe",
    "use",
    "where",
    "while",
    "macro_rules",
];
const ITEMS: &[&str] = &[
    "fn",
    "struct",
    "enum",
    "union",
    "trait",
    "type",
    "const",
    "static",
    "mod",
    "macro_rules",
];

/// An item found by its keyword: its name and the bytes it spans (attributes and doc comments above it included).
pub struct Item {
    pub name: String,
    pub name_at: usize,
    pub start: usize,
    pub end: usize,
}

fn idents(text: &str) -> Vec<(usize, &str)> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((s, &text[s..i]));
        } else {
            i += 1;
        }
    }
    out
}

pub fn items(text: &str) -> Vec<Item> {
    let b = text.as_bytes();
    let ids = idents(text);
    let mut out = vec![];
    for w in ids.windows(2) {
        let ((kw_at, kw), (name_at, name)) = (w[0], w[1]);
        if !ITEMS.contains(&kw) || KEYWORDS.contains(&name) {
            continue;
        }
        let between = &text[kw_at + kw.len()..name_at];
        if !(between.trim().is_empty() || (kw == "macro_rules" && between.trim() == "!")) {
            continue;
        }
        let mut start = text[..kw_at].rfind('\n').map_or(0, |i| i + 1);
        // attributes and doc comments above
        while start > 0 {
            let prev = text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
            let line = text[prev..start - 1].trim_start();
            if line.starts_with("#[") || line.starts_with("///") {
                start = prev;
            } else {
                break;
            }
        }
        let mut depth = 0i32;
        let mut end = None;
        let mut i = name_at;
        while i < b.len() {
            match b[i] {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b';' if depth <= 0 => {
                    end = Some(i + 1);
                    break;
                }
                b'{' if depth <= 0 => {
                    let mut braces = 0;
                    while i < b.len() {
                        match b[i] {
                            b'{' => braces += 1,
                            b'}' => {
                                braces -= 1;
                                if braces == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    end = Some((i + 1).min(b.len()));
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        let Some(mut end) = end else { continue };
        if b.get(end) == Some(&b'\n') {
            end += 1;
        }
        out.push(Item {
            name: name.to_string(),
            name_at,
            start,
            end,
        });
    }
    out
}

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .filter(|i| *i <= text.len())
        .collect()
}

const ATTRIBUTES: &[&str] = &[
    "#[cfg(test)]",
    "#[cfg(not(test))]",
    "#[cfg(feature = \"alloc\")]",
    "#[cfg(any())]",
    "#[derive(Clone, Copy, Debug)]",
    "#[inline]",
    "#[macro_export]",
    "#[macro_use]",
    "#[allow(dead_code)]",
    "#[path = \"utils.rs\"]",
    "#[some_attribute]",
];
const IGNORES: &[&str] = &[
    "/target",
    "src/utils.rs",
    "src/*.rs",
    "!src/trie.rs",
    "src/mptrie.rs",
    "Src/",
    "*.md",
];
const EDITIONS: &[&str] = &["2015", "2018", "2021", "2024"];

/// The names the corpus defines and the modules it declares (with `crate`, `self` and `super`), so that edits hit real
/// sites.
fn vocabulary(tree: &Files) -> (Vec<String>, Vec<String>) {
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut modules: BTreeSet<String> = ["crate", "self", "super"].map(String::from).into();
    for (_, bytes) in tree.iter().filter(|(p, _)| p.ends_with(".rs")) {
        let t = String::from_utf8_lossy(bytes);
        for it in items(&t) {
            if t[..it.name_at].trim_end().ends_with("mod") {
                modules.insert(it.name.clone());
            }
            names.insert(it.name);
        }
    }
    if names.is_empty() {
        names.insert("new".into());
    }
    (names.into_iter().collect(), modules.into_iter().collect())
}

/// A binary crate root that reaches the library by the package name, through globs and paths.
fn bin_text(tree: &Files, m: &str, n: &str) -> String {
    let package = tree
        .get("Cargo.toml")
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .and_then(|c| {
            let at = c.find("\nname")?;
            Some(c[at..].split('"').nth(1)?.replace('-', "_"))
        })
        .unwrap_or_else(|| "crate".into());
    format!(
        "use {package}::*;\nuse {package}::{m}::*;\nfn main() {{ {package}::{n}(); {n}(); let _ = {package}::{m}::{n}; }}\n"
    )
}

/// One random operation on the tree under `root`; returns what it did and the paths a watcher would report.
fn operate(s: &mut State, root: &Path, base: &Files, alt: &Files) -> Result<(String, Vec<String>)> {
    let tree = load(root)?;
    let rs: Vec<String> = tree
        .keys()
        .filter(|p| p.ends_with(".rs"))
        .cloned()
        .collect();
    let text_of =
        |p: &str| String::from_utf8_lossy(tree.get(p).map_or(&[][..], |v| v)).into_owned();
    let (names, modules) = vocabulary(&tree);
    // a few names, modules and files per seed that edits favour, so that edits meet: an import and the definition it
    // names, a glob and the module it imports
    if s.hot.is_empty() {
        for _ in 0..3 {
            let n = s.rng.pick(&names).clone();
            s.hot.push(n);
        }
        // the modules of the favoured files, so that imports and references name the files edits change
        for _ in 0..2 {
            if rs.is_empty() {
                break;
            }
            let f = s.rng.pick(&rs).clone();
            let stem = f
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim_end_matches(".rs")
                .to_string();
            s.hot_modules.push(if stem == "lib" || stem == "main" {
                "crate".into()
            } else {
                stem
            });
            s.hot_files.push(f);
        }
    }
    let favour = |all: &[String], hot: &[String]| -> Vec<String> {
        let mut out = all.to_vec();
        out.extend(hot.iter().cycle().take(all.len() * 2).cloned());
        out
    };
    let names = favour(&names, &s.hot);
    let modules = favour(&modules, &s.hot_modules);
    let hot_rs: Vec<String> = s
        .hot_files
        .iter()
        .filter(|f| tree.contains_key(*f))
        .cloned()
        .collect();
    let rs = favour(&rs, &hot_rs);
    let rng = &mut s.rng;
    let nothing = || Ok(("nothing".to_string(), vec![]));
    if rs.is_empty() && rng.below(2) == 0 {
        return nothing();
    }
    let f = if rs.is_empty() {
        "src/lib.rs".to_string()
    } else {
        rng.pick(&rs).clone()
    };
    let text = text_of(&f);
    let its = items(&text);
    let write = |f: &str, t: String| -> Result<(String, Vec<String>)> {
        put(root, f, t.as_bytes())?;
        Ok((String::new(), vec![f.to_string()]))
    };
    let labelled = |r: Result<(String, Vec<String>)>, what: String| r.map(|(_, p)| (what, p));
    // the import shapes (module aliases, grandparent globs, the library reached by name), moves between impls and the
    // macro order twice as often
    let op = match rng.below(28) {
        23 => 17,
        24 => 18,
        25 => 19,
        26 => 20,
        27 => 21,
        op => op,
    };
    match op {
        // add a definition, often under a name the corpus already uses
        0 => {
            let n = rng.pick(&names).clone();
            let def = match rng.below(8) {
                0 => format!("pub fn {n}() {{}}\n"),
                1 => format!("pub struct {n};\n"),
                2 => format!("pub const {n}: u32 = 0;\n"),
                3 => format!("pub mod {n} {{ pub fn new() {{}} }}\n"),
                4 => format!("pub enum {n} {{ A, B(u8) }}\n"),
                5 => format!("pub trait {n} {{ fn new() -> Self; }}\n"),
                6 => format!("pub type {n} = {};\n", rng.pick(&names)),
                _ => format!("impl {n} {{ pub fn new() -> Self {{ todo!() }} }}\n"),
            };
            let starts = line_starts(&text);
            let at = *rng.pick(&starts);
            let t = format!("{}{def}{}", &text[..at], &text[at..]);
            labelled(write(&f, t), format!("add {} in {f}", def.trim()))
        }
        // remove a definition
        1 => {
            if its.is_empty() {
                return nothing();
            }
            let it = rng.pick(&its);
            let t = format!("{}{}", &text[..it.start], &text[it.end..]);
            labelled(write(&f, t), format!("remove {} in {f}", it.name))
        }
        // rename a definition: to another name of the corpus, by case only, or to a new name
        2 => {
            if its.is_empty() {
                return nothing();
            }
            let it = rng.pick(&its);
            let to = match rng.below(3) {
                0 => rng.pick(&names).clone(),
                1 => {
                    let mut c = it.name.chars();
                    let first = c.next().unwrap_or('x');
                    let flipped = if first.is_uppercase() {
                        first.to_lowercase().collect::<String>()
                    } else {
                        first.to_uppercase().collect()
                    };
                    format!("{flipped}{}", c.as_str())
                }
                _ => format!("{}2", it.name),
            };
            let t = format!(
                "{}{to}{}",
                &text[..it.name_at],
                &text[it.name_at + it.name.len()..]
            );
            labelled(write(&f, t), format!("rename {} to {to} in {f}", it.name))
        }
        // reorder two definitions
        3 => {
            let tops: Vec<&Item> = its
                .iter()
                .filter(|a| !its.iter().any(|b| b.start < a.start && a.end <= b.end))
                .collect();
            if tops.len() < 2 {
                return nothing();
            }
            let (mut a, mut b) = (rng.pick(&tops), rng.pick(&tops));
            if a.start > b.start {
                std::mem::swap(&mut a, &mut b);
            }
            if a.end > b.start {
                return nothing();
            }
            let t = format!(
                "{}{}{}{}{}",
                &text[..a.start],
                &text[b.start..b.end],
                &text[a.end..b.start],
                &text[a.start..a.end],
                &text[b.end..]
            );
            labelled(
                write(&f, t),
                format!("reorder {} and {} in {f}", a.name, b.name),
            )
        }
        // change an import: re-point a segment, drop it, or add one
        4 => {
            let uses: Vec<usize> = line_starts(&text)
                .into_iter()
                .filter(|i| {
                    text[*i..].trim_start().starts_with("use ")
                        || text[*i..].trim_start().starts_with("pub use ")
                })
                .collect();
            if !uses.is_empty() && rng.below(2) == 0 {
                let at = *rng.pick(&uses);
                let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
                let line = &text[at..end];
                let new = if rng.below(3) == 0 {
                    String::new()
                } else {
                    let ids: Vec<(usize, &str)> = idents(line)
                        .into_iter()
                        .filter(|(_, w)| !KEYWORDS.contains(w))
                        .collect();
                    if ids.is_empty() {
                        return nothing();
                    }
                    let (i, w) = *rng.pick(&ids);
                    let to = if rng.below(2) == 0 {
                        rng.pick(&names).clone()
                    } else {
                        rng.pick(&modules).clone()
                    };
                    format!("{}{to}{}", &line[..i], &line[i + w.len()..])
                };
                let t = format!("{}{new}{}", &text[..at], &text[end..]);
                labelled(
                    write(&f, t),
                    format!("change import {:?} to {:?} in {f}", line.trim(), new.trim()),
                )
            } else {
                let line = format!("use {}::{};\n", rng.pick(&modules), rng.pick(&names));
                let at = *rng.pick(&line_starts(&text));
                let t = format!("{}{line}{}", &text[..at], &text[at..]);
                labelled(write(&f, t), format!("add import {:?} in {f}", line.trim()))
            }
        }
        // a renaming import or a re-export, possibly a glob
        5 => {
            let vis = *rng.pick(&["", "pub ", "pub(crate) "]);
            let path = format!("{}::{}", rng.pick(&modules), rng.pick(&names));
            let line = match rng.below(3) {
                0 => format!("{vis}use {path} as {};\n", rng.pick(&names)),
                1 => format!(
                    "{vis}use {}{}::*;\n",
                    if rng.below(2) == 0 { "crate::" } else { "" },
                    rng.pick(&modules)
                ),
                _ => format!("{vis}use {path};\n"),
            };
            let at = *rng.pick(&line_starts(&text));
            let t = format!("{}{line}{}", &text[..at], &text[at..]);
            labelled(
                write(&f, t),
                format!("add re-export {:?} in {f}", line.trim()),
            )
        }
        // add or remove an attribute or cfg
        6 => {
            let attrs: Vec<usize> = line_starts(&text)
                .into_iter()
                .filter(|i| text[*i..].trim_start().starts_with("#["))
                .collect();
            if !attrs.is_empty() && rng.below(2) == 0 {
                let at = *rng.pick(&attrs);
                let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
                let t = format!("{}{}", &text[..at], &text[end..]);
                labelled(
                    write(&f, t),
                    format!("remove attribute {:?} in {f}", text[at..end].trim()),
                )
            } else {
                if its.is_empty() {
                    return nothing();
                }
                let it = rng.pick(&its);
                let a = rng.pick(ATTRIBUTES);
                let t = format!("{}{a}\n{}", &text[..it.start], &text[it.start..]);
                labelled(
                    write(&f, t),
                    format!("add attribute {a} on {} in {f}", it.name),
                )
            }
        }
        // a macro_rules! definition, an item-level invocation, or an edit of either
        7 => {
            let n = rng.pick(&names).clone();
            let body = match rng.below(3) {
                0 => format!(
                    "macro_rules! {n} {{ () => {{ pub fn {}() {{}} }}; }}\n",
                    rng.pick(&names)
                ),
                1 => format!("macro_rules! {n} {{ ($x:expr) => {{ $x }}; }}\n"),
                _ => format!("{n}! {{}}\n"),
            };
            let at = *rng.pick(&line_starts(&text));
            let t = format!("{}{body}{}", &text[..at], &text[at..]);
            labelled(write(&f, t), format!("macro {:?} in {f}", body.trim()))
        }
        // move a file, or rename it by case only
        8 => {
            if rs.is_empty() {
                return nothing();
            }
            let to = if rng.below(2) == 0 {
                let (dir, file) = f.rsplit_once('/').unwrap_or(("", &f));
                let mut c = file.chars();
                let first: String = c
                    .next()
                    .map(|c| c.to_uppercase().collect())
                    .unwrap_or_default();
                let flipped = format!("{first}{}", c.as_str());
                let flipped = if flipped == file {
                    file.to_lowercase()
                } else {
                    flipped
                };
                if dir.is_empty() {
                    flipped
                } else {
                    format!("{dir}/{flipped}")
                }
            } else if let Some(stem) = f.strip_suffix(".rs").filter(|s| !s.ends_with("/mod")) {
                if rng.below(2) == 0 {
                    format!("{stem}/mod.rs")
                } else {
                    format!("src/{}.rs", rng.pick(&names))
                }
            } else {
                format!("src/{}.rs", rng.pick(&names))
            };
            if to == f || tree.contains_key(&to) {
                return nothing();
            }
            std::fs::create_dir_all(root.join(&to).parent().context("parent")?)?;
            std::fs::rename(root.join(&f), root.join(&to))?;
            s.stash.insert(f.clone(), text.into_bytes());
            Ok((format!("move {f} to {to}"), vec![f, to]))
        }
        // delete a file
        9 => {
            if rs.is_empty() {
                return nothing();
            }
            std::fs::remove_file(root.join(&f))?;
            s.stash.insert(f.clone(), text.into_bytes());
            Ok((format!("delete {f}"), vec![f]))
        }
        // bring back a file deleted or moved away
        10 => {
            let gone: Vec<&String> = s.stash.keys().filter(|p| !tree.contains_key(*p)).collect();
            if gone.is_empty() {
                return nothing();
            }
            let p = rng.pick(&gone).to_string();
            put(root, &p, &s.stash[&p])?;
            Ok((format!("restore {p}"), vec![p]))
        }
        // declare or drop a module
        11 => {
            let decls: Vec<&Item> = its
                .iter()
                .filter(|it| {
                    text[it.start..it.end].trim_end().ends_with(';')
                        && text[..it.name_at].trim_end().ends_with("mod")
                })
                .collect();
            if !decls.is_empty() && rng.below(2) == 0 {
                let it = rng.pick(&decls);
                let t = format!("{}{}", &text[..it.start], &text[it.end..]);
                labelled(write(&f, t), format!("drop mod {} in {f}", it.name))
            } else {
                let n = s
                    .stash
                    .keys()
                    .chain(tree.keys())
                    .filter_map(|p| p.strip_prefix("src/")?.strip_suffix(".rs"))
                    .map(String::from)
                    .collect::<Vec<_>>();
                let n = if n.is_empty() || rng.below(3) == 0 {
                    rng.pick(&names).clone()
                } else {
                    rng.pick(&n).replace("/mod", "")
                };
                if n.contains('/') {
                    return nothing();
                }
                let line = format!("{}mod {n};\n", rng.pick(&["", "pub "]));
                let at = *rng.pick(&line_starts(&text));
                let t = format!("{}{line}{}", &text[..at], &text[at..]);
                labelled(write(&f, t), format!("declare {:?} in {f}", line.trim()))
            }
        }
        // the manifest: the edition or the package name
        12 => {
            let Some(cargo) = tree.get("Cargo.toml") else {
                return nothing();
            };
            let t = String::from_utf8_lossy(cargo).into_owned();
            let (what, t) = if rng.below(3) > 0 {
                let e = rng.pick(EDITIONS);
                let Some(at) = t.find("edition") else {
                    return nothing();
                };
                let end = t[at..].find('\n').map_or(t.len(), |i| at + i);
                (
                    format!("edition {e}"),
                    format!("{}edition = \"{e}\"{}", &t[..at], &t[end..]),
                )
            } else {
                let Some(at) = t.find("\nname") else {
                    return nothing();
                };
                let end = t[at + 1..].find('\n').map_or(t.len(), |i| at + 1 + i);
                let n = rng.pick(&names).to_lowercase();
                (
                    format!("package name {n}"),
                    format!("{}\nname = \"{n}\"{}", &t[..at], &t[end..]),
                )
            };
            labelled(write("Cargo.toml", t), format!("manifest {what}"))
        }
        // the ignore file
        13 => {
            let t: String = IGNORES
                .iter()
                .filter(|_| rng.below(3) == 0)
                .map(|l| format!("{l}\n"))
                .collect();
            labelled(
                write(".gitignore", t.clone()),
                format!("ignore {:?}", t.trim()),
            )
        }
        // switch the working tree between the corpus's two pinned commits
        14 => {
            let (from, to) = if s.on_alt { (alt, base) } else { (base, alt) };
            let mut paths = vec![];
            for p in from.keys().chain(to.keys()).collect::<BTreeSet<_>>() {
                if from.get(p) == to.get(p) {
                    continue;
                }
                match to.get(p) {
                    Some(b) => put(root, p, b)?,
                    None => {
                        let _ = std::fs::remove_file(root.join(p));
                    }
                }
                paths.push(p.clone());
            }
            s.on_alt = !s.on_alt;
            Ok((
                format!(
                    "switch to the {} commit",
                    if s.on_alt { "alt" } else { "base" }
                ),
                paths,
            ))
        }
        // a reference to a name of the corpus, by itself or through a module path
        15 => {
            let n = rng.pick(&names).clone();
            let path = match rng.below(4) {
                0 => n,
                1 => format!("{}::{n}", rng.pick(&modules)),
                2 => format!("crate::{}::{n}", rng.pick(&modules)),
                _ => format!("{}::{n}::new", rng.pick(&modules)),
            };
            let probe = if rng.below(2) == 0 {
                format!("fn probe() {{ let _ = {path}; }}\n")
            } else {
                format!("fn probe(_: {path}) {{}}\n")
            };
            let at = *rng.pick(&line_starts(&text));
            let t = format!("{}{probe}{}", &text[..at], &text[at..]);
            labelled(write(&f, t), format!("reference {:?} in {f}", probe.trim()))
        }
        // drop an item-level macro invocation
        16 => {
            let calls: Vec<usize> = line_starts(&text)
                .into_iter()
                .filter(|i| {
                    let l = text[*i..].trim_start();
                    let id = l
                        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .next()
                        .unwrap_or("");
                    !id.is_empty() && id != "macro_rules" && l[id.len()..].starts_with('!')
                })
                .collect();
            if calls.is_empty() {
                return nothing();
            }
            let at = *rng.pick(&calls);
            let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
            let t = format!("{}{}", &text[..at], &text[end..]);
            labelled(
                write(&f, t),
                format!("drop macro {:?} in {f}", text[at..end].trim()),
            )
        }
        // a module alias, a glob through it (here or in another file), or an alias re-pointed to another module
        17 => {
            let line_at =
                |t: &str, i: usize| t[i..t[i..].find('\n').map_or(t.len(), |e| i + e)].to_string();
            let aliases: Vec<usize> = line_starts(&text)
                .into_iter()
                .filter(|i| {
                    let l = line_at(&text, *i);
                    l.contains("use crate::") && l.contains(" as ")
                })
                .collect();
            // public module aliases of other files, as paths from the crate root
            let mut through = vec![];
            for p in rs.iter().filter(|p| **p != f) {
                let t = text_of(p);
                let stem = p.rsplit('/').next().unwrap_or("").trim_end_matches(".rs");
                let prefix = if stem == "lib" {
                    String::new()
                } else {
                    format!("{stem}::")
                };
                for i in line_starts(&t) {
                    let l = line_at(&t, i);
                    if l.trim_start().starts_with("pub use crate::") && l.contains(" as ") {
                        let alias = l
                            .rsplit(" as ")
                            .next()
                            .unwrap_or("")
                            .trim()
                            .trim_end_matches(';')
                            .to_string();
                        through.push(format!("crate::{prefix}{alias}"));
                    }
                }
            }
            match rng.below(3) {
                0 if !aliases.is_empty() => {
                    let at = *rng.pick(&aliases);
                    let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
                    let line = &text[at..end];
                    let alias = line
                        .rsplit(" as ")
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_end_matches(';');
                    let vis = if line.trim_start().starts_with("pub") {
                        "pub "
                    } else {
                        ""
                    };
                    let new = format!("{vis}use crate::{} as {alias};\n", rng.pick(&modules));
                    let t = format!("{}{new}{}", &text[..at], &text[end..]);
                    labelled(
                        write(&f, t),
                        format!(
                            "alias re-pointed {:?} to {:?} in {f}",
                            line.trim(),
                            new.trim()
                        ),
                    )
                }
                1 if !through.is_empty() => {
                    let line = format!(
                        "use {}::*;\nfn probe_alias() {{ {}(); }}\n",
                        rng.pick(&through),
                        rng.pick(&names)
                    );
                    let at = *rng.pick(&line_starts(&text));
                    let t = format!("{}{line}{}", &text[..at], &text[at..]);
                    labelled(write(&f, t), format!("alias glob {:?} in {f}", line.trim()))
                }
                _ => {
                    let m = rng.pick(&modules).clone();
                    let lines = format!(
                        "{}use crate::{m} as {m}_alias;\nuse {m}_alias::*;\n",
                        rng.pick(&["", "pub "])
                    );
                    let at = *rng.pick(&line_starts(&text));
                    let t = format!("{}{lines}{}", &text[..at], &text[at..]);
                    labelled(
                        write(&f, t),
                        format!("alias glob {:?} in {f}", lines.trim()),
                    )
                }
            }
        }
        // a module two levels down that glob-imports its grandparent, used from another file; or that glob toggled
        18 => {
            let stem = f
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim_end_matches(".rs")
                .to_string();
            if stem == "lib" || stem == "main" || stem == "mod" || f.matches('/').count() != 1 {
                return nothing();
            }
            let deep = format!("src/{stem}/deep.rs");
            let glob = "pub use super::super::*;\n";
            if let Some(old) = tree.get(&deep) {
                let old = String::from_utf8_lossy(old).into_owned();
                let new = if old.contains(glob) {
                    old.replace(glob, "")
                } else {
                    format!("{glob}{old}")
                };
                put(root, &deep, new.as_bytes())?;
                return Ok((format!("grandparent glob toggled in {deep}"), vec![deep]));
            }
            put(root, &f, format!("pub mod deep;\n{text}").as_bytes())?;
            put(root, &deep, format!("{glob}pub fn z() {{}}\n").as_bytes())?;
            let other = rng.pick(&rs).clone();
            let mut paths = vec![f.clone(), deep.clone()];
            if other != f {
                let t = text_of(&other);
                let line = format!(
                    "use crate::{stem}::deep::*;\nfn probe_deep() {{ {}(); }}\n",
                    rng.pick(&names)
                );
                put(root, &other, format!("{line}{t}").as_bytes())?;
                paths.push(other.clone());
            }
            Ok((
                format!("grandparent glob in {deep}, used from {other}"),
                paths,
            ))
        }
        // a binary crate that reaches the library by the package name, with globs and paths
        19 => {
            let bin = *rng.pick(&["src/main.rs", "src/bin/probe.rs"]);
            // with a binary present, toggle an item macro or a glob of an external module at the end of the library root it
            // reaches by name
            if rng.below(2) == 0
                && (tree.contains_key("src/main.rs") || tree.contains_key("src/bin/probe.rs"))
                && tree.contains_key("src/lib.rs")
            {
                let lib = text_of("src/lib.rs");
                let mac = *rng.pick(&["\nprobe_items! {}\n", "\npub use core::cell::*;\n"]);
                let new = if lib.contains(mac) {
                    lib.replace(mac, "")
                } else {
                    format!("{lib}{mac}")
                };
                put(root, "src/lib.rs", new.as_bytes())?;
                return Ok((
                    format!("bin-side {:?} toggled in src/lib.rs", mac.trim()),
                    vec!["src/lib.rs".into()],
                ));
            }
            let (m, n) = (rng.pick(&modules).clone(), rng.pick(&names).clone());
            labelled(
                write(bin, bin_text(&tree, &m, &n)),
                format!("bin root {bin} using {m}::{n}"),
            )
        }
        // move a definition from one impl block to another of its type, in a file that has two (its key and row stay;
        // which impl, inherent or of which trait, holds it changes)
        20 => {
            let files: Vec<&String> = rs
                .iter()
                .filter(|p| {
                    let t = text_of(p);
                    !twin_impl_items(&t, &impl_blocks(&t)).is_empty()
                })
                .collect();
            if files.is_empty() {
                return nothing();
            }
            let f = (*rng.pick(&files)).clone();
            let text = text_of(&f);
            let impls = impl_blocks(&text);
            let movable = twin_impl_items(&text, &impls);
            let (it, to) = rng.pick(&movable);
            let (item, at) = (&text[it.start..it.end], impls[*rng.pick(to)].1);
            let t = if at < it.start {
                format!(
                    "{}{item}{}{}",
                    &text[..at],
                    &text[at..it.start],
                    &text[it.end..]
                )
            } else {
                format!(
                    "{}{}{item}{}",
                    &text[..it.start],
                    &text[it.end..at],
                    &text[at..]
                )
            };
            labelled(
                write(&f, t),
                format!("move {} to another impl in {f}", it.name),
            )
        }
        // macro_rules! probe_order between a crate root's first two `mod x;` declarations whose files exist (a pair: one in
        // the module, one in a function body), ten more in function bodies at the end of the root, and a use in each
        // of the two modules' files. Then either the pair swapped, which changes only whether the second use sees one
        // definition or two (no symbol row changes: rule 6 alone re-resolves it), or the two declarations swapped
        // around the pair, which changes which use sees a definition at all; one that sees none has twelve candidates,
        // stored with a count and no targets, which rule 6 cannot reach
        21 => {
            let Some(r) = ["src/lib.rs", "src/main.rs"]
                .into_iter()
                .find(|p| tree.contains_key(*p))
            else {
                return nothing();
            };
            let text = text_of(r);
            let def = "macro_rules! probe_order { () => {} }\n";
            let scoped = "fn probe_order_scope() { macro_rules! probe_order { () => {} } }\n";
            // whole `mod x;` lines whose files exist: start, end and the file
            let dir = r.rsplit_once('/').map_or("", |(d, _)| d);
            let decls: Vec<(usize, usize, String)> = line_starts(&text)
                .into_iter()
                .filter_map(|at| {
                    let end = at + text[at..].find('\n')? + 1;
                    let m = text[at..end]
                        .trim_end()
                        .trim_start_matches("pub ")
                        .strip_prefix("mod ")?
                        .strip_suffix(';')?;
                    let child = [format!("{dir}/{m}.rs"), format!("{dir}/{m}/mod.rs")]
                        .into_iter()
                        .find(|p| tree.contains_key(p))?;
                    Some((at, end, child))
                })
                .collect();
            if let Some(i) = text.find(def) {
                if rng.below(2) == 0 {
                    let swapped = |a: &str, b: &str| -> Option<String> {
                        let i = text.find(&format!("{a}{b}"))?;
                        Some(format!(
                            "{}{b}{a}{}",
                            &text[..i],
                            &text[i + a.len() + b.len()..]
                        ))
                    };
                    return match swapped(def, scoped).or_else(|| swapped(scoped, def)) {
                        Some(t) => {
                            labelled(write(r, t), format!("swap the probe_order macros in {r}"))
                        }
                        None => nothing(),
                    };
                }
                let (Some(x), Some(y)) = (
                    decls.iter().rfind(|d| d.1 <= i),
                    decls.iter().find(|d| d.0 > i),
                ) else {
                    return nothing();
                };
                let t = format!(
                    "{}{}{}{}{}",
                    &text[..x.0],
                    &text[y.0..y.1],
                    &text[x.1..y.0],
                    &text[x.0..x.1],
                    &text[y.1..]
                );
                return labelled(
                    write(r, t),
                    format!("swap mod declarations around the probe_order macros in {r}"),
                );
            }
            let [(_, end, first), (_, _, second), ..] = decls.as_slice() else {
                return nothing();
            };
            let pair = if rng.below(2) == 0 {
                format!("{def}{scoped}")
            } else {
                format!("{scoped}{def}")
            };
            let ten: String = (0..10)
                .map(|i| format!("fn probe_order_scope{i}() {{ macro_rules! probe_order {{ () => {{}} }} }}\n"))
                .collect();
            let tail = if text.ends_with('\n') { "" } else { "\n" };
            let t = format!("{}{pair}{}{tail}{ten}", &text[..*end], &text[*end..]);
            put(root, r, t.as_bytes())?;
            for child in [first, second] {
                let mut c = tree[child].clone();
                c.extend_from_slice(b"\nfn probe_order_use() { probe_order!(); }\n");
                put(root, child, &c)?;
            }
            Ok((
                format!(
                    "macros probe_order in {r} between the declarations of {first} and {second}, used in both"
                ),
                vec![r.to_string(), first.clone(), second.clone()],
            ))
        }
        // raw bytes that may break parsing
        _ => {
            let mut bytes = tree.get(&f).cloned().unwrap_or_default();
            let at = rng.below(bytes.len() + 1);
            let raw: Vec<u8> = (0..1 + rng.below(3))
                .map(|_| *rng.pick(b"{};():#!\n \xff"))
                .collect();
            let cut = (at + rng.below(3)).min(bytes.len());
            bytes.splice(at..cut, raw);
            put(root, &f, &bytes)?;
            Ok((format!("raw bytes at {at} in {f}"), vec![f]))
        }
    }
}

/// Impl blocks at line starts: the byte of their `{`, of their `}`, and the first word of their self type.
fn impl_blocks(text: &str) -> Vec<(usize, usize, String)> {
    let b = text.as_bytes();
    let mut impls = vec![];
    for at in line_starts(text) {
        if !text[at..].starts_with("impl") {
            continue;
        }
        let Some(open) = text[at..].find('{').map(|i| at + i) else {
            continue;
        };
        let mut depth = 0;
        let mut close = None;
        for (i, c) in b.iter().enumerate().skip(open) {
            match c {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        // the self type, by its first word
        let header = &text[at + 4..open];
        let ty: String = header
            .rsplit(" for ")
            .next()
            .unwrap_or("")
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if let Some(close) = close {
            impls.push((open, close, ty));
        }
    }
    impls
}

/// The items of impl blocks (`impls`) whose type has another impl block in the same file, with those other blocks:
/// what op 20 moves.
fn twin_impl_items(text: &str, impls: &[(usize, usize, String)]) -> Vec<(Item, Vec<usize>)> {
    let mut out = vec![];
    for it in items(text) {
        let Some(from) = impls
            .iter()
            .position(|(o, c, _)| it.start > *o && it.end <= *c)
        else {
            continue;
        };
        let to: Vec<usize> = (0..impls.len())
            .filter(|i| *i != from && impls[*i].2 == impls[from].2)
            .collect();
        if !to.is_empty() {
            out.push((it, to));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twin_impl_items_are_the_items_of_a_type_with_two_impl_blocks() {
        let t = "struct S;\nimpl S {\n    fn a() {}\n}\nimpl Default for S {\n    fn default() -> S { S }\n}\nimpl T {\n    fn b() {}\n}\n";
        let impls = impl_blocks(t);
        let found: Vec<(String, Vec<usize>)> = twin_impl_items(t, &impls)
            .into_iter()
            .map(|(it, to)| (it.name, to))
            .collect();
        assert_eq!(
            found,
            vec![("a".into(), vec![1]), ("default".into(), vec![0])]
        );
    }

    #[test]
    fn items_span_their_attributes_and_bodies() {
        let text = "use a::b;\n/// doc\n#[inline]\npub fn f(x: [u8; 2]) -> u8 { if x[0] > 0 { 1 } else { 0 } }\nstruct S;\nmacro_rules! m { () => {} }\nconst fn g() {}\n";
        let found: Vec<(String, &str)> = items(text)
            .iter()
            .map(|it| (it.name.clone(), &text[it.start..it.end]))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "f".to_string(),
                    "/// doc\n#[inline]\npub fn f(x: [u8; 2]) -> u8 { if x[0] > 0 { 1 } else { 0 } }\n"
                ),
                ("S".to_string(), "struct S;\n"),
                ("m".to_string(), "macro_rules! m { () => {} }\n"),
                ("g".to_string(), "const fn g() {}\n"),
            ]
        );
    }
}
