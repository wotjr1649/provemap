//! The runner's generic part: trees, generic file operations, seeded incremental-equals-full runs and the one-rule-off lanes.

use super::adapter::{Adapter, Mutation, Rule, fixtures, mutations};
use crate::common::{dump, put, tmp};
use provemap_engine::index::{Dispatch, Indexer, Invalidation};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// Seeds per run (design 2.4: 50).
pub const SEEDS: u64 = 50;

/// Names in a fixture directory that are test metadata, not part of the tree.
const RESERVED: &[&str] = &[
    "parse",
    "cases.json",
    "mutations.json",
    "COMPOSITION.md",
    "expected-typescript-edges.txt",
];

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
        (self.next() % n as u64) as usize
    }
}

/// Copies a fixture tree into \`root\`: a name ending \`.fixture\` loses the suffix (a manifest the checkout must not take for its
/// own), the metadata names are left out.
pub fn install(fixture: &str, root: &Path) {
    fn walk(from: &Path, to: &Path, rel: &str) {
        for e in std::fs::read_dir(from.join(rel)).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().to_string();
            if rel.is_empty() && RESERVED.contains(&name.as_str()) {
                continue;
            }
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if e.path().is_dir() {
                walk(from, to, &r);
            } else {
                let dest = r.strip_suffix(".fixture").unwrap_or(&r);
                put(to, dest, std::fs::read(e.path()).unwrap());
            }
        }
    }
    walk(&fixtures().join(fixture), root, "");
}

/// The files of a tree as the operations see them: relative, sorted, without directories.
pub fn files(root: &Path) -> Vec<String> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(
                    p.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    out.sort();
    out
}

pub fn dispatch_of(adapters: &[&dyn Adapter]) -> Dispatch {
    Dispatch::new(adapters.iter().map(|a| a.extractor()).collect())
}

pub fn indexer(adapters: &[&dyn Adapter], root: &Path, data: &Path) -> Indexer<Dispatch> {
    // the shared helper: copies an empty store instead of creating the schema (owner item 9; the build still starts from no version)
    crate::common::indexer_with(root, data, dispatch_of(adapters))
}

/// A fresh full build of \`root\`: its dump.
pub fn full_dump(adapters: &[&dyn Adapter], root: &Path, data: &Path) -> String {
    let mut ix = indexer(adapters, root, data);
    ix.sweep().unwrap();
    drop(ix);
    dump(data)
}

/// Applies a mutation; the paths a watcher would report, or \`None\` when it does not apply to the tree as it is.
fn apply(m: &Mutation, root: &Path) -> Option<Vec<String>> {
    let path = root.join(&m.path);
    if let Some(text) = &m.text {
        if path.exists() {
            std::fs::remove_file(&path).unwrap();
        } else {
            put(root, &m.path, text);
        }
        return Some(vec![m.path.clone()]);
    }
    let (a, b) = (m.a.as_ref()?, m.b.as_ref()?);
    let current = std::fs::read_to_string(&path).ok()?;
    // b is checked first: it may contain a
    let next = if current.contains(b.as_str()) {
        current.replacen(b.as_str(), a, 1)
    } else if current.contains(a.as_str()) {
        current.replacen(a.as_str(), b, 1)
    } else {
        return None;
    };
    put(root, &m.path, next);
    Some(vec![m.path.clone()])
}

/// One operation: an adapter's mutation or a generic file operation. Returns its label and the paths to report.
pub fn operate(
    rng: &mut Rng,
    root: &Path,
    adapters: &[&dyn Adapter],
    specs: &[(usize, Mutation)],
    prefixes: &[&str],
) -> (String, Vec<String>) {
    let all = files(root);
    let inputs: Vec<String> = adapters
        .iter()
        .zip(prefixes)
        .flat_map(|(a, p)| a.inputs().iter().map(move |i| format!("{p}{i}")))
        .collect();
    let movable: Vec<&String> = all
        .iter()
        .filter(|f| !inputs.contains(f) && !f.ends_with(".gitignore"))
        .collect();
    // Deleting the last movable file is legal, including for a one-document fixture.
    // Give the next edit a file again without changing the seed or shortening the script.
    if movable.is_empty() {
        let path = "added/empty";
        put(root, path, "");
        return (format!("add {path}"), vec![path.into()]);
    }
    let nothing = || ("nothing".to_string(), vec![]);
    match rng.below(15) {
        12..=14 => {
            // a line-level edit of a source file: delete, duplicate or swap with the next (raw edits that may break parsing)
            let f = movable[rng.below(movable.len())].clone();
            let Ok(text) = std::fs::read_to_string(root.join(&f)) else {
                return nothing();
            };
            let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
            if lines.len() < 2 {
                return nothing();
            }
            let i = rng.below(lines.len() - 1);
            let what = match rng.below(3) {
                0 => {
                    lines.remove(i);
                    "delete line"
                }
                1 => {
                    lines.insert(i, lines[i]);
                    "duplicate line"
                }
                _ => {
                    lines.swap(i, i + 1);
                    "swap lines"
                }
            };
            put(root, &f, lines.concat());
            (format!("{what} {i} of {f}"), vec![f])
        }
        0..=6 => {
            let (_, m) = &specs[rng.below(specs.len())];
            match apply(m, root) {
                Some(paths) => (format!("mutation {}", m.name), paths),
                None => nothing(),
            }
        }
        7 => {
            // a copy of a file under a new name, in its directory or in a new one
            let f = movable[rng.below(movable.len())];
            let (dir, name) = f.rsplit_once('/').map_or(("", f.as_str()), |(d, n)| (d, n));
            let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
            let target = if rng.below(2) == 0 && !dir.is_empty() {
                format!("{dir}/{stem}_copy.{ext}")
            } else {
                format!("added/{stem}_copy.{ext}")
            };
            if root.join(&target).exists() {
                return nothing();
            }
            let bytes = std::fs::read(root.join(f)).unwrap();
            put(root, &target, bytes);
            (format!("add {target}"), vec![target])
        }
        8 => {
            let f = movable[rng.below(movable.len())].clone();
            std::fs::remove_file(root.join(&f)).unwrap();
            (format!("delete {f}"), vec![f])
        }
        9 => {
            let f = movable[rng.below(movable.len())].clone();
            let (_, name) = f.rsplit_once('/').map_or(("", f.as_str()), |(d, n)| (d, n));
            let target = format!("moved/{name}");
            if root.join(&target).exists() {
                return nothing();
            }
            std::fs::create_dir_all(root.join("moved")).unwrap();
            std::fs::rename(root.join(&f), root.join(&target)).unwrap();
            (format!("move {f} to {target}"), vec![f, target])
        }
        10 => {
            let f = movable[rng.below(movable.len())].clone();
            let (dir, name) = f.rsplit_once('/').map_or(("", f.as_str()), |(d, n)| (d, n));
            let mut chars: Vec<char> = name.chars().collect();
            chars[0] = if chars[0].is_ascii_uppercase() {
                chars[0].to_ascii_lowercase()
            } else {
                chars[0].to_ascii_uppercase()
            };
            let renamed: String = chars.into_iter().collect();
            let target = if dir.is_empty() {
                renamed
            } else {
                format!("{dir}/{renamed}")
            };
            if target == f || (!cfg!(windows) && root.join(&target).exists()) {
                return nothing();
            }
            // two steps, so a case-insensitive file system sees a rename
            let hold = format!("{f}.holding");
            std::fs::rename(root.join(&f), root.join(&hold)).unwrap();
            std::fs::rename(root.join(&hold), root.join(&target)).unwrap();
            (format!("case-rename {f} to {target}"), vec![f, target])
        }
        _ => {
            if rng.below(2) == 0 {
                // an ignore file naming files of the adapters
                let mut text = String::new();
                for (a, p) in adapters.iter().zip(prefixes) {
                    for c in a.ignore_candidates() {
                        if rng.below(2) == 0 {
                            text.push_str(&format!("/{p}{c}\n"));
                        }
                    }
                }
                put(root, ".gitignore", text);
                ("rewrite .gitignore".into(), vec![".gitignore".into()])
            } else {
                // a resolution input rewritten with the same meaning
                let f = &inputs[rng.below(inputs.len())];
                match std::fs::read_to_string(root.join(f)) {
                    Ok(text) => {
                        put(root, f, format!("{text}\n"));
                        (format!("touch {f}"), vec![f.clone()])
                    }
                    Err(_) => nothing(),
                }
            }
        }
    }
}

/// The fresh full builds of the lanes of one matrix, by seed and operation: the same script gives the same tree, so one build serves all.
pub type FreshDumps = Mutex<HashMap<(u64, usize), Arc<OnceLock<(Vec<String>, String)>>>>;

/// One seed: a script of operations, each followed by an update and a comparison with a fresh full build (completion eligibility
/// included, through the dump). A failure keeps its tree and its operations.
pub fn run_seed(
    adapters: &[&dyn Adapter],
    fixture: &str,
    seed: u64,
    invalidation: Invalidation,
    name: &str,
    coverage: &mut BTreeMap<String, usize>,
    shared: Option<&FreshDumps>,
) -> Result<usize, String> {
    let base = tmp(&format!("conformance/{name}/{seed}"));
    let (root, data, full) = (base.join("root"), base.join("data"), base.join("full"));
    install(fixture, &root);
    let alone = adapters.len() == 1;
    let prefixes: Vec<&str> = adapters
        .iter()
        .map(|a| if alone { "" } else { a.mixed_prefix() })
        .collect();
    let specs: Vec<(usize, Mutation)> = adapters
        .iter()
        .enumerate()
        .flat_map(|(i, a)| {
            mutations(fixture, a.name())
                .into_iter()
                .map(move |m| (i, m))
        })
        .collect();
    let mut ix = indexer(adapters, &root, &data);
    ix.invalidation = invalidation;
    ix.sweep()
        .map_err(|e| format!("seed {seed}: initial build: {e}"))?;
    let mut rng = Rng(seed);
    let count = 1 + rng.below(10);
    let mut log = vec![];
    for i in 0..count {
        let (what, paths) = operate(&mut rng, &root, adapters, &specs, &prefixes);
        *coverage
            .entry(what.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .or_default() += 1;
        log.push(what);
        ix.update(&paths)
            .map_err(|e| format!("seed {seed}, operation {i} ({log:?}): {e}"))?;
        let incremental = std::panic::catch_unwind(|| dump(&data));
        let fresh = match shared {
            // the script does not depend on the rule, so every lane of a matrix has the same tree here: one lane builds it, the others wait
            Some(shared) => {
                let slot = shared.lock().unwrap().entry((seed, i)).or_default().clone();
                let (cached_log, dump) =
                    slot.get_or_init(|| (log.clone(), full_dump(adapters, &root, &full)));
                if *cached_log != log {
                    return Err(format!(
                        "seed {seed}, operation {i}: lanes ran different scripts: {cached_log:?} and {log:?}"
                    ));
                }
                dump.clone()
            }
            None => full_dump(adapters, &root, &full),
        };
        match incremental {
            Ok(inc) if inc == fresh => {}
            Ok(_) => {
                return Err(format!(
                    "seed {seed}, operation {i}: dumps differ after {log:?} (tree kept in {})",
                    base.display()
                ));
            }
            Err(_) => {
                return Err(format!(
                    "seed {seed}, operation {i}: the incremental graph is not ready after {log:?} (tree kept in {})",
                    base.display()
                ));
            }
        }
    }
    drop(ix);
    let _ = std::fs::remove_dir_all(&base);
    Ok(count)
}

/// Row 4: 50 seeds with every rule enabled. Asserts that the adapters' own mutations ran.
pub fn seeds(adapters: &[&dyn Adapter], fixture: &str, name: &str) -> Result<(), String> {
    run_seeds(adapters, fixture, name, 1)
}

/// Row 4 as `seeds`, the same seeds and checks, on one thread per core: every seed has its own tree and store, so the longest lane
/// (the mixed Tier 1 fixture) fits the 60-second rule. Seeds are taken in order; after a failure no new seed starts and the error
/// of the lowest failing seed is returned, with its seed number, as in `seeds`.
pub fn seeds_parallel(adapters: &[&dyn Adapter], fixture: &str, name: &str) -> Result<(), String> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    run_seeds(adapters, fixture, name, threads)
}

/// What one seeds thread did: its coverage, its operation count and its failure (seed, message).
type SeedPart = (BTreeMap<String, usize>, usize, Option<(u64, String)>);

fn run_seeds(
    adapters: &[&dyn Adapter],
    fixture: &str,
    name: &str,
    threads: usize,
) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    let (next, failed) = (AtomicU64::new(0), AtomicBool::new(false));
    let parts: Vec<SeedPart> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut coverage = BTreeMap::new();
                    let mut operations = 0;
                    loop {
                        let seed = next.fetch_add(1, SeqCst);
                        if seed >= SEEDS || failed.load(SeqCst) {
                            return (coverage, operations, None);
                        }
                        match run_seed(
                            adapters,
                            fixture,
                            seed,
                            Invalidation::default(),
                            name,
                            &mut coverage,
                            None,
                        ) {
                            Ok(n) => operations += n,
                            Err(e) => {
                                failed.store(true, SeqCst);
                                return (coverage, operations, Some((seed, e)));
                            }
                        }
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    if let Some((_, e)) = parts
        .iter()
        .filter_map(|p| p.2.clone())
        .min_by_key(|(seed, _)| *seed)
    {
        return Err(e);
    }
    let mut coverage: BTreeMap<String, usize> = BTreeMap::new();
    let mut operations = 0;
    for (part, n, _) in parts {
        operations += n;
        for (kind, count) in part {
            *coverage.entry(kind).or_default() += count;
        }
    }
    eprintln!(
        "{name}: {SEEDS} seeds, {operations} operations, every dump equal to a full build\n{coverage:?}"
    );
    let ran = |p: &str| coverage.keys().any(|k| k.starts_with(p));
    for kind in [
        "mutation",
        "add",
        "delete",
        "move",
        "case-rename",
        "rewrite",
        "touch",
    ] {
        if !ran(kind) {
            return Err(format!("{name}: no {kind} operation ran: {coverage:?}"));
        }
    }
    Ok(())
}

fn without(rule: u8) -> Invalidation {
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
        _ => Invalidation {
            shares: false,
            ..all
        },
    }
}

/// The first failing seed of each lane (one per rule, `None` when silent) with its rule switched off, in the order of `lanes`. The
/// (seed, lane) pairs are the work of one pool of threads, one per core, taken seed by seed so the lanes of a seed run together and
/// share their fresh builds. A lane stops after its first failure: a pair is skipped only when a lower seed of its lane has already
/// failed, so the failure kept is that of the lowest failing seed, as when the lane ran its seeds in order.
fn first_failures(
    adapters: &[&dyn Adapter],
    fixture: &str,
    name: &str,
    lanes: &[u8],
) -> Vec<Option<String>> {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
    if lanes.is_empty() {
        return vec![];
    }
    let shared = FreshDumps::default();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    let next = AtomicUsize::new(0);
    let lowest: Vec<AtomicU64> = lanes.iter().map(|_| AtomicU64::new(u64::MAX)).collect();
    let failures: Mutex<Vec<Option<(u64, String)>>> = Mutex::new(vec![None; lanes.len()]);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let task = next.fetch_add(1, SeqCst);
                    let (seed, lane) = ((task / lanes.len()) as u64, task % lanes.len());
                    if seed >= SEEDS {
                        return;
                    }
                    if lowest[lane].load(SeqCst) < seed {
                        continue;
                    }
                    let rule = lanes[lane];
                    if let Err(e) = run_seed(
                        adapters,
                        fixture,
                        seed,
                        without(rule),
                        &format!("{name}_off{rule}"),
                        &mut BTreeMap::new(),
                        Some(&shared),
                    ) {
                        lowest[lane].fetch_min(seed, SeqCst);
                        let mut all = failures.lock().unwrap();
                        if all[lane].as_ref().is_none_or(|(kept, _)| seed < *kept) {
                            all[lane] = Some((seed, e));
                        }
                    }
                }
            });
        }
    });
    failures
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|f| f.map(|(_, e)| e))
        .collect()
}

/// The one-rule-off lane as data: a must-fail switch fails some seed; a redundant or no-op switch is asserted silent, so a change that
/// makes one necessary shows up. The seeds of all lanes run on one pool of threads (`first_failures`).
pub fn matrix(adapters: &[&dyn Adapter], fixture: &str, name: &str, rules: &[(u8, Rule)]) {
    let run: Vec<(u8, Rule)> = rules
        .iter()
        .filter(|(_, expect)| *expect != Rule::NoWitness)
        .copied()
        .collect();
    let lanes: Vec<u8> = run.iter().map(|(rule, _)| *rule).collect();
    let failures = first_failures(adapters, fixture, name, &lanes);
    let results: Vec<(u8, Rule, Option<String>)> = run
        .into_iter()
        .zip(failures)
        .map(|((rule, expect), failure)| (rule, expect, failure))
        .collect();
    for (rule, _) in rules.iter().filter(|(_, e)| *e == Rule::NoWitness) {
        eprintln!(
            "{name}: rule {rule} off, no witness in this fixture; covered by the corpus mutation lane (owner item 10)"
        );
    }
    let mut bad = vec![];
    for (rule, expect, failure) in &results {
        eprintln!(
            "{name}: rule {rule} off, expected {expect:?}: {}",
            failure.as_deref().unwrap_or("silent")
        );
        match (expect, failure) {
            (Rule::MustFail, None) => {
                bad.push(format!("rule {rule} must fail some seed and stayed silent"))
            }
            (Rule::NoWitness, _) => {}
            (Rule::Redundant | Rule::NoOp, Some(why)) => {
                bad.push(format!("rule {rule} is {expect:?} but failed: {why}"))
            }
            _ => {}
        }
    }
    assert!(bad.is_empty(), "{name}: {bad:#?}");
}

/// The mutation specs and package prefixes of a set of adapters, for scripted operations.
pub fn script_inputs(
    adapters: &[&dyn Adapter],
    fixture: &str,
) -> (Vec<(usize, Mutation)>, Vec<&'static str>) {
    let alone = adapters.len() == 1;
    let prefixes = adapters
        .iter()
        .map(|a| if alone { "" } else { a.mixed_prefix() })
        .collect();
    let specs = adapters
        .iter()
        .enumerate()
        .flat_map(|(i, a)| {
            mutations(fixture, a.name())
                .into_iter()
                .map(move |m| (i, m))
        })
        .collect();
    (specs, prefixes)
}
