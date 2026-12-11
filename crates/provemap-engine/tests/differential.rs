//! The differential test (architecture §11; acceptance A2 on the toy extractor, plan step P2): seeded edit scripts
//! of 1–20 operations; after every operation the incremental graph's dump must equal a fresh full build's dump. The
//! invalidator mutation test disables one rule at a time.

mod common;

use common::{dump, full_dump, indexer, pair_full_dump, pair_indexer, put, tmp};
use provemap_engine::index::Invalidation;
use provemap_engine::store::{Reader, completion};
use std::path::Path;

/// Seeds run per pull request (A2: 50 per PR on small corpora).
const SEEDS: u64 = 50;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const NAMES: &[&str] = &["f", "g", "h", "x", "y", "F"];
const NEW_FILES: &[&str] = &["n1.toy", "N1.toy", "sub/n2.toy", "deep/d/n3.toy", "n4.txt"];
/// The same with a second language's files: the pair's partitions get the same operations.
const NEW_PAIR_FILES: &[&str] = &[
    "n1.toy",
    "N1.toy",
    "sub/n2.toy",
    "deep/d/n3.toy",
    "n4.txt",
    "m1.toy2",
    "M1.toy2",
    "sub/m2.toy2",
    "deep/d/m3.toy2",
];
const IGNORE_LINES: &[&str] = &[
    "ignored.toy",
    "sub/",
    "*.txt",
    "n1.toy",
    "deep/",
    "!sub/c.toy",
];

fn corpus(root: &Path) {
    put(root, ".gitignore", "ignored.toy\n");
    put(root, "a.toy", "def f\nuse g\ndef x\n");
    put(root, "b.toy", "def g\nuse f\nuse x\ndef x\n");
    put(root, "sub/c.toy", "def h\nuse h\ndef x\n");
    // ten definitions of x: one more makes `use x` ambiguous_name
    put(root, "d.toy", "def x\ndef x\ndef x\ndef x\nuse y\n");
    put(root, "e.toy", "def x\ndef x\ndef x\nuse x\n");
    put(root, "ignored.toy", "def y\n");
    put(root, "notes.txt", "hello\n");
}

/// The second language's files of the pair corpus.
fn pair_corpus(root: &Path) {
    put(root, "a.toy2", "def f\nuse g\ndef x\n");
    put(root, "b.toy2", "def g\nuse f\nuse x\ndef x\n");
    put(root, "sub/c.toy2", "def h\nuse h\ndef x\n");
    put(root, "d.toy2", "def x\ndef x\ndef x\ndef x\nuse y\n");
}

/// Files under the root as the edit script sees them (everything but directories), relative, sorted.
fn files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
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

fn lines(root: &Path, rel: &str) -> Vec<Vec<u8>> {
    std::fs::read(root.join(rel))
        .unwrap()
        .split(|b| *b == b'\n')
        .map(<[u8]>::to_vec)
        .collect()
}

fn write_lines(root: &Path, rel: &str, lines: &[Vec<u8>]) {
    put(root, rel, lines.join(&b'\n'));
}

/// One random operation; returns the paths a watcher would report.
fn operate(rng: &mut Rng, root: &Path, pair: bool) -> (String, Vec<String>) {
    let all = files(root);
    let toys: Vec<String> = all
        .iter()
        .filter(|f| f.ends_with(".toy") || pair && f.ends_with(".toy2"))
        .cloned()
        .collect();
    let new_files = if pair { NEW_PAIR_FILES } else { NEW_FILES };
    let any_toy = |rng: &mut Rng| {
        if toys.is_empty() {
            "a.toy".to_string()
        } else {
            rng.pick(&toys).clone()
        }
    };
    match rng.below(15) {
        op @ (0 | 4) => {
            let f = any_toy(rng);
            let mut l = if root.join(&f).exists() {
                lines(root, &f)
            } else {
                vec![]
            };
            let at = rng.below(l.len() + 1);
            let word = if op == 0 { "def" } else { "use" };
            l.insert(at, format!("{word} {}", rng.pick(NAMES)).into_bytes());
            write_lines(root, &f, &l);
            (format!("add {word} in {f}"), vec![f])
        }
        op @ (1 | 5) => {
            let f = any_toy(rng);
            if !root.join(&f).exists() {
                return ("nothing".into(), vec![]);
            }
            let prefix: &[u8] = if op == 1 { b"def " } else { b"use " };
            let mut l = lines(root, &f);
            let at: Vec<usize> = (0..l.len()).filter(|i| l[*i].starts_with(prefix)).collect();
            if at.is_empty() {
                return ("nothing".into(), vec![]);
            }
            l.remove(*rng.pick(&at));
            write_lines(root, &f, &l);
            (format!("remove a line from {f}"), vec![f])
        }
        2 => {
            let f = any_toy(rng);
            if !root.join(&f).exists() {
                return ("nothing".into(), vec![]);
            }
            let mut l = lines(root, &f);
            let at: Vec<usize> = (0..l.len())
                .filter(|i| l[*i].starts_with(b"def "))
                .collect();
            if at.is_empty() {
                return ("nothing".into(), vec![]);
            }
            let i = *rng.pick(&at);
            l[i] = format!("def {}", rng.pick(NAMES)).into_bytes();
            write_lines(root, &f, &l);
            (format!("rename a definition in {f}"), vec![f])
        }
        3 => {
            let f = any_toy(rng);
            if !root.join(&f).exists() {
                return ("nothing".into(), vec![]);
            }
            let mut l = lines(root, &f);
            let (i, j) = (rng.below(l.len()), rng.below(l.len()));
            l.swap(i, j);
            write_lines(root, &f, &l);
            (format!("reorder lines in {f}"), vec![f])
        }
        6 => {
            let f = rng.pick(new_files).to_string();
            let text: String = (0..1 + rng.below(4))
                .map(|_| {
                    format!(
                        "{} {}\n",
                        if rng.below(2) == 0 { "def" } else { "use" },
                        rng.pick(NAMES)
                    )
                })
                .collect();
            put(root, &f, text);
            (format!("write {f}"), vec![f])
        }
        7 => {
            let candidates: Vec<&String> = all.iter().filter(|f| *f != ".gitignore").collect();
            if candidates.is_empty() {
                return ("nothing".into(), vec![]);
            }
            let f = rng.pick(&candidates).to_string();
            std::fs::remove_file(root.join(&f)).unwrap();
            (format!("delete {f}"), vec![f])
        }
        8 => {
            let f = any_toy(rng);
            if !root.join(&f).exists() {
                return ("nothing".into(), vec![]);
            }
            let (dir, name) = f.rsplit_once('/').map_or(("", f.as_str()), |(d, n)| (d, n));
            let mut chars: Vec<char> = name.chars().collect();
            chars[0] = if chars[0].is_ascii_uppercase() {
                chars[0].to_ascii_lowercase()
            } else {
                chars[0].to_ascii_uppercase()
            };
            let renamed: String = chars.into_iter().collect();
            let g = if dir.is_empty() {
                renamed
            } else {
                format!("{dir}/{renamed}")
            };
            std::fs::rename(root.join(&f), root.join(&g)).unwrap();
            (format!("case-rename {f} to {g}"), vec![f, g])
        }
        9 => {
            let f = any_toy(rng);
            let g = rng.pick(new_files).to_string();
            if !root.join(&f).exists() || root.join(&g).exists() {
                return ("nothing".into(), vec![]);
            }
            std::fs::create_dir_all(root.join(&g).parent().unwrap()).unwrap();
            std::fs::rename(root.join(&f), root.join(&g)).unwrap();
            (format!("move {f} to {g}"), vec![f, g])
        }
        10 => {
            let f = any_toy(rng);
            if !root.join(&f).exists() {
                return ("nothing".into(), vec![]);
            }
            let mut bytes = std::fs::read(root.join(&f)).unwrap();
            let at = rng.below(bytes.len() + 1);
            let raw: Vec<u8> = (0..1 + rng.below(3))
                .map(|_| *rng.pick(&[0x00u8, 0xff, 0xc3, b'\n', b'd', b' ', 0x80]))
                .collect();
            bytes.splice(at..(at + 1).min(bytes.len()), raw);
            put(root, &f, bytes);
            (format!("raw bytes in {f}"), vec![f])
        }
        11 => {
            let text: String = IGNORE_LINES
                .iter()
                .filter(|_| rng.below(2) == 0)
                .map(|l| format!("{l}\n"))
                .collect();
            put(root, ".gitignore", text);
            ("rewrite .gitignore".into(), vec![".gitignore".into()])
        }
        13 => {
            // a nested repository appears or disappears
            let git = root.join("sub/.git");
            let what = if git.exists() {
                std::fs::remove_dir_all(&git).unwrap();
                "nested-repo removed"
            } else {
                put(root, "sub/.git/HEAD", "ref: refs/heads/main\n");
                "nested-repo added"
            };
            (what.into(), vec!["sub/.git/HEAD".into(), "sub/.git".into()])
        }
        14 => {
            // an ignore file written and reported under another case
            let text: String = IGNORE_LINES
                .iter()
                .filter(|_| rng.below(2) == 0)
                .map(|l| format!("{l}\n"))
                .collect();
            put(root, ".GitIgnore", text);
            ("ignore-case .GitIgnore".into(), vec![".GitIgnore".into()])
        }
        _ => {
            let f = any_toy(rng);
            let Ok(bytes) = std::fs::read(root.join(&f)) else {
                return ("nothing".into(), vec![]);
            };
            let Ok(text) = String::from_utf8(bytes) else {
                return ("nothing".into(), vec![]);
            };
            let encoded: Vec<u8> = if rng.below(2) == 0 {
                [0xffu8, 0xfe]
                    .into_iter()
                    .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
                    .collect()
            } else {
                [0xefu8, 0xbb, 0xbf]
                    .into_iter()
                    .chain(text.into_bytes())
                    .collect()
            };
            put(root, &f, encoded);
            (format!("re-encode {f}"), vec![f])
        }
    }
}

/// What one seed exercised: the operations by kind and the edge statuses and reasons its dumps showed.
#[derive(Default)]
struct Coverage {
    operations: std::collections::BTreeMap<String, usize>,
    outcomes: std::collections::BTreeSet<String>,
}

/// Runs one seed; the error names the first operation after which the graphs differ.
fn run_seed(
    seed: u64,
    invalidation: Invalidation,
    name: &str,
    coverage: &mut Coverage,
) -> Result<usize, String> {
    run_seed_in(seed, invalidation, name, coverage, false)
}

type Update = Box<dyn FnMut(&[String]) -> Result<(), String>>;

/// `pair`: two toy languages, `.toy` and `.toy2`, in one graph under the product's dispatch.
fn run_seed_in(
    seed: u64,
    invalidation: Invalidation,
    name: &str,
    coverage: &mut Coverage,
    pair: bool,
) -> Result<usize, String> {
    let base = tmp(&format!("{name}/{seed}"));
    let (root, data, full) = (base.join("root"), base.join("data"), base.join("full"));
    corpus(&root);
    let mut update: Update;
    if pair {
        pair_corpus(&root);
        let mut ix = pair_indexer(&root, &data);
        ix.invalidation = invalidation;
        ix.sweep()
            .map_err(|e| format!("seed {seed}: initial build: {e}"))?;
        update = Box::new(move |paths| ix.update(paths).map(|_| ()).map_err(|e| e.to_string()));
    } else {
        let mut ix = indexer(&root, &data);
        ix.invalidation = invalidation;
        ix.sweep()
            .map_err(|e| format!("seed {seed}: initial build: {e}"))?;
        update = Box::new(move |paths| ix.update(paths).map(|_| ()).map_err(|e| e.to_string()));
    }
    Reader::open(&data)
        .and_then(|mut reader| reader.read(|conn| completion(conn)?.require_ready()))
        .map_err(|e| format!("seed {seed}: initial build: {e}"))?;
    let mut rng = Rng(seed);
    let ops = 1 + rng.below(20);
    let mut log = Vec::new();
    for i in 0..ops {
        let (what, paths) = operate(&mut rng, &root, pair);
        *coverage
            .operations
            .entry(what.split(' ').next().unwrap_or("").to_string())
            .or_default() += 1;
        log.push(what);
        update(&paths).map_err(|e| format!("seed {seed}, operation {i} ({log:?}): {e}"))?;
        let incremental = dump(&data);
        let fresh = if pair {
            pair_full_dump(&root, &full)
        } else {
            full_dump(&root, &full)
        };
        if incremental != fresh {
            return Err(format!(
                "seed {seed}, operation {i}: dumps differ after {log:?}"
            ));
        }
        for line in incremental.lines() {
            if let Some(rest) = line.strip_prefix("edge\t") {
                let fields: Vec<&str> = rest.split('\t').collect();
                coverage
                    .outcomes
                    .insert(format!("{} {}", fields[4], fields[5]));
            } else if line.starts_with("file\t") {
                let encoding = line.split('\t').nth(3).unwrap_or("");
                coverage.outcomes.insert(format!("encoding {encoding}"));
            }
        }
    }
    drop(update);
    let _ = std::fs::remove_dir_all(&base);
    Ok(ops)
}

#[test]
fn a2_incremental_equals_full_on_50_seeds() {
    let mut coverage = Coverage::default();
    let mut operations = 0;
    for seed in 0..SEEDS {
        operations +=
            run_seed(seed, Invalidation::default(), "differential", &mut coverage).unwrap();
    }
    eprintln!(
        "A2 (toy): {SEEDS} seeds, {operations} operations, every dump equal to a full build\noperations: {:?}\noutcomes: {:?}",
        coverage.operations, coverage.outcomes
    );
    // every operation kind ran (adding and removing `def` and `use` lines share the labels "add" and "remove"), and
    // the dumps showed every status the toy resolver produces
    assert_eq!(
        coverage
            .operations
            .keys()
            .filter(|k| *k != "nothing")
            .count(),
        13,
        "{:?}",
        coverage.operations
    );
    for outcome in [
        "\"resolved\" null",
        "\"candidate\" null",
        "\"unresolved\" \"no_such_target\"",
        "\"unresolved\" \"ambiguous_name\"",
        "encoding \"utf-16le\"",
        "encoding \"utf-8-bom\"",
        "encoding \"unknown\"",
    ] {
        assert!(
            coverage.outcomes.contains(outcome),
            "{outcome} never seen: {:?}",
            coverage.outcomes
        );
    }
}

/// Two toy languages in one graph under [provemap_engine::index::Dispatch]: the same edit scripts, with the second
/// language's files in the corpus and among the operations, and a fresh full build as the oracle.
#[test]
fn mixed_toy_incremental_equals_full() {
    let mut coverage = Coverage::default();
    let mut operations = 0;
    for seed in 0..SEEDS {
        operations += run_seed_in(
            seed,
            Invalidation::default(),
            "differential_pair",
            &mut coverage,
            true,
        )
        .unwrap();
    }
    eprintln!(
        "S4 (toy pair): {SEEDS} seeds, {operations} operations, every dump equal to a full build\noperations: {:?}",
        coverage.operations
    );
    for outcome in [
        "\"resolved\" null",
        "\"candidate\" null",
        "\"unresolved\" \"no_such_target\"",
        "\"unresolved\" \"ambiguous_name\"",
    ] {
        assert!(
            coverage.outcomes.contains(outcome),
            "{outcome} never seen: {:?}",
            coverage.outcomes
        );
    }
}

/// With a rule disabled, the first seed whose dumps differ (or whose commit is refused).
fn first_failure(invalidation: Invalidation, name: &str) -> Option<String> {
    (0..SEEDS).find_map(|seed| run_seed(seed, invalidation, name, &mut Coverage::default()).err())
}

fn first_pair_failure(invalidation: Invalidation, name: &str) -> Option<String> {
    (0..SEEDS).find_map(|seed| {
        run_seed_in(seed, invalidation, name, &mut Coverage::default(), true).err()
    })
}

/// Design 2.4: on the toy pair rules 1 and 2 must fail a seed, rule 6 stays silent as it does for one toy language
/// (a toy site resolves by name alone), and rules 3 to 5 are no-ops for the toys (no importers, no path dependents,
/// no resolution input).
#[test]
fn mixed_toy_mutation() {
    let all = Invalidation::default();
    let rule1 = first_pair_failure(
        Invalidation {
            changed_files: false,
            ..all
        },
        "pair_mutation1",
    );
    let rule2 = first_pair_failure(
        Invalidation {
            names: false,
            ..all
        },
        "pair_mutation2",
    );
    let rule6 = first_pair_failure(
        Invalidation {
            targets: false,
            ..all
        },
        "pair_mutation6",
    );
    eprintln!("pair: rule 1 off: {rule1:?}\nrule 2 off: {rule2:?}\nrule 6 off: {rule6:?}");
    assert!(rule1.is_some(), "disabling rule 1 must fail a seed");
    assert!(rule2.is_some(), "disabling rule 2 must fail a seed");
    assert!(
        rule6.is_none(),
        "rule 6 is redundant with rule 2 for the toy pair: {rule6:?}"
    );
}

#[test]
fn invalidator_mutations_are_caught() {
    let all = Invalidation::default();
    let rule1 = first_failure(
        Invalidation {
            changed_files: false,
            ..all
        },
        "mutation1",
    );
    let rule2 = first_failure(
        Invalidation {
            names: false,
            ..all
        },
        "mutation2",
    );
    let rule6 = first_failure(
        Invalidation {
            targets: false,
            ..all
        },
        "mutation6",
    );
    eprintln!("rule 1 off: {rule1:?}\nrule 2 off: {rule2:?}\nrule 6 off: {rule6:?}");
    assert!(rule1.is_some(), "disabling rule 1 must fail a seed");
    assert!(rule2.is_some(), "disabling rule 2 must fail a seed");
    // Rule 6 cannot fail with the toy language: a toy site resolves by name alone, so any change of a target key also
    // adds or removes a key with that name (rule 2). Rust paths and imports exercise it from plan step P3.
    assert!(
        rule6.is_none(),
        "rule 6 is redundant with rule 2 for the toy language: {rule6:?}"
    );
}
