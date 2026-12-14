//! Private replay of the registered real P7 inputs (eval/fixtures/markdown/p7/README.md, "Real inputs"). Development
//! only. Requires the admitted offline snapshots and an empty, disposable output directory.
//!
//! PROVEMAP_P7_INPUT names a folder with a verified copy of each of the 54 pins in the subfolder named by its pin id;
//! PROVEMAP_P7_OUTPUT names a new, empty folder for the stores and the per-pair working copies. The inputs are only
//! read. Nothing printed or raised holds a path, a file name or document text: only pin, file and pair numbers, byte
//! offsets and counts. The result is a measurement on these inputs and no acceptance result.

use provemap_engine::confine::Root;
use provemap_engine::index::{Dispatch, Indexer};
use provemap_engine::markdown::{EXTRACTOR_VERSION, RESOLVER_VERSION, drift, mixed};
use provemap_engine::store::{self, Reader, StoreError, Writer};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

const PINS: &str = include_str!("../../../eval/fixtures/markdown/p7/real/pins.jsonl");
const LABELS: &str = include_str!("../../../eval/fixtures/markdown/p7/real/labels.jsonl");
const PAIRS: &str = include_str!("../../../eval/fixtures/markdown/p7/real/pairs.jsonl");

/// Fails with a fixed message: the error values of the file system and the engine can carry paths.
trait Quiet<T> {
    fn q(self, what: &str) -> T;
}

impl<T, E> Quiet<T> for Result<T, E> {
    fn q(self, what: &str) -> T {
        self.unwrap_or_else(|_| panic!("{what}"))
    }
}

impl<T> Quiet<T> for Option<T> {
    fn q(self, what: &str) -> T {
        self.unwrap_or_else(|| panic!("{what}"))
    }
}

fn rows(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).q("fixture row"))
        .collect()
}

fn n(v: &Value, key: &str) -> u64 {
    v[key].as_u64().q("fixture number")
}

struct Entry {
    path: String,
    hash: String,
    len: u64,
}

#[cfg(windows)]
fn is_reparse(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &fs::Metadata) -> bool {
    false
}

/// Every regular file below dir, sorted by the UTF-8 bytes of its slash-separated relative path.
fn list(dir: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, prefix)) = stack.pop() {
        for entry in fs::read_dir(&d).q("read dir") {
            let entry = entry.q("dir entry");
            let name = entry.file_name().into_string().q("non-UTF-8 name");
            let meta = entry.metadata().q("metadata");
            assert!(
                !meta.is_symlink() && !is_reparse(&meta),
                "link or reparse point in a tree"
            );
            let rel = format!("{prefix}{name}");
            if meta.is_dir() {
                stack.push((entry.path(), format!("{rel}/")));
            } else if meta.is_file() {
                let bytes = fs::read(entry.path()).q("read file");
                out.push(Entry {
                    path: rel,
                    hash: blake3::hash(&bytes).to_hex().to_string(),
                    len: bytes.len() as u64,
                });
            } else {
                panic!("neither file nor directory in a tree");
            }
        }
    }
    out.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    out
}

/// BLAKE3 of the lines "<hash hex> <path>\n" in order (eval/corpora.toml, "tree_digest").
fn digest(files: &[Entry]) -> String {
    let mut h = blake3::Hasher::new();
    for f in files {
        h.update(f.hash.as_bytes());
        h.update(b" ");
        h.update(f.path.as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

fn env_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(std::env::var_os(name).q("a required environment variable is not set"));
    assert!(
        dir.is_absolute() && !is_reparse(&fs::symlink_metadata(&dir).q("folder metadata")),
        "expected local directory"
    );
    assert!(
        dir.is_dir(),
        "a required environment folder is not a directory"
    );
    dir
}

type Key = (String, u32, u32);

struct Edge {
    kind: String,
    status: String,
    targets: Vec<String>,
}

fn index(root: &Path, data: &Path) -> Indexer<Dispatch> {
    fs::create_dir_all(data).q("create data dir");
    let writer = Writer::open(data).q("open store").q("store lease");
    let mut ix = Indexer::new(Root::new(root).q("open root"), writer, mixed());
    ix.sweep().q("sweep");
    ix
}

/// The Markdown edges by site, with their target paths, and the sites the drift query lists.
fn state(data: &Path) -> (HashMap<Key, Edge>, BTreeSet<Key>) {
    Reader::open(data)
        .q("open reader")
        .read(|c| {
            store::completion(c)?.require_ready()?;
            let mut edges: HashMap<Key, Edge> = HashMap::new();
            let mut stmt = c.prepare(
                "SELECT site_path,site_start,site_end,kind,status FROM edges WHERE kind IN ('doc_link','doc_file','doc_symbol')",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let key: Key = (r.get(0)?, r.get(1)?, r.get(2)?);
                let edge = Edge { kind: r.get(3)?, status: r.get(4)?, targets: Vec::new() };
                if edges.insert(key, edge).is_some() {
                    return Err(StoreError::Invalid("duplicate edge site".into()));
                }
            }
            let mut stmt = c.prepare("SELECT site_path,site_start,site_end,path,kind,qualified_name,ordinal FROM edge_targets")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let key: Key = (r.get(0)?, r.get(1)?, r.get(2)?);
                if let Some(e) = edges.get_mut(&key) {
                    let target:String=r.get(3)?;
                    if r.get::<_,String>(4)?=="@file" && r.get::<_,String>(5)?==target && r.get::<_,u32>(6)?==0 {
                        e.targets.push(target);
                    }
                }
            }
            for e in edges.values_mut() {
                e.targets.sort();
                e.targets.dedup();
            }
            let broken = drift(c)?.into_iter().map(|(k, _)| (k.path, k.span.start, k.span.end)).collect();
            Ok((edges, broken))
        })
        .q("read state")
        .value
}

fn dump(data: &Path) -> String {
    Reader::open(data)
        .q("open reader")
        .read(|c| {
            store::completion(c)?.require_ready()?;
            store::dump(c)
        })
        .q("dump")
        .value
}

/// The one-based line of a byte offset; LF, CRLF and a lone CR end a line.
fn line_at(bytes: &[u8], offset: usize) -> u64 {
    let mut line = 1;
    for (i, b) in bytes.iter().enumerate().take(offset) {
        if *b == b'\n' || (*b == b'\r' && bytes.get(i + 1) != Some(&b'\n')) {
            line += 1;
        }
    }
    line
}

struct Replay {
    input: PathBuf,
    trees: BTreeMap<u64, Vec<Entry>>,
}

impl Replay {
    /// Checks one labelled site against a state; the failures as short tags. The site's pin, file numbers and byte
    /// range come from the fixtures; the paths come from the verified listing of the pin.
    fn verify(
        &self,
        site: &Value,
        edges: &HashMap<Key, Edge>,
        broken: &BTreeSet<Key>,
        kind: Option<&str>,
    ) -> Vec<&'static str> {
        let pin = n(site, "pin");
        let tree = &self.trees[&pin];
        let entry = |k: &str| {
            usize::try_from(n(site, k))
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| tree.get(i))
        };
        let (Some(source), Some(target)) = (entry("source"), entry("target")) else {
            return vec!["ordinal"];
        };
        let (start, end) = (n(site, "start"), n(site, "end"));
        let mut tags = Vec::new();
        if start >= end || end > source.len {
            tags.push("range");
        } else {
            let bytes =
                fs::read(self.input.join(pin.to_string()).join(&source.path)).q("read source");
            if line_at(&bytes, start as usize) != n(site, "line") {
                tags.push("line");
            }
        }
        let key: Key = (source.path.clone(), start as u32, end as u32);
        match edges.get(&key) {
            None => tags.push("missing"),
            Some(e) => {
                if e.status != "resolved" {
                    tags.push("status");
                }
                if kind.is_some_and(|k| e.kind != k) {
                    tags.push("kind");
                }
                if e.targets != [target.path.clone()] {
                    tags.push("target");
                }
            }
        }
        if broken.contains(&key) {
            tags.push("drift");
        }
        tags
    }
}

fn bump(tally: &mut BTreeMap<String, u64>, key: &str) {
    *tally.entry(key.to_owned()).or_default() += 1;
}

pub(crate) fn run() {
    let started = std::time::Instant::now();
    let input = env_dir("PROVEMAP_P7_INPUT");
    let output = env_dir("PROVEMAP_P7_OUTPUT");
    assert!(
        fs::read_dir(&output).q("read output").next().is_none(),
        "the output folder is not empty"
    );
    let mut tally: BTreeMap<String, u64> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();

    // 1. every pin's tree digest, before anything is indexed
    let pins = rows(PINS);
    assert_eq!(pins.len(), 54);
    let mut trees = BTreeMap::new();
    let mut files_total = 0;
    for pin in &pins {
        let id = n(pin, "id");
        let files = list(&input.join(id.to_string()));
        if digest(&files) != pin["tree_blake3"].as_str().q("digest") {
            failures.push(format!("digest pin {id}"));
        }
        files_total += files.len();
        trees.insert(id, files);
    }
    println!(
        "pins {} files {files_total} digest failures {}",
        trees.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{failures:?}");
    let replay = Replay {
        input: input.clone(),
        trees,
    };

    // 2. the 99 labels on the pins that carry them: every expectation of the before state
    let labels = rows(LABELS);
    assert_eq!(labels.len(), 99);
    let pins_used: BTreeSet<u64> = labels.iter().map(|l| n(&l["site"], "pin")).collect();
    for pin in pins_used {
        let data = output.join(format!("labels-{pin}"));
        fs::create_dir(&data).q("create labels dir");
        let ix = index(&input.join(pin.to_string()), &data.join("data"));
        if pin <= 3 {
            // One full publication, then the same snapshot supplied as an addition to an empty graph.
            let stage = data.join("stage");
            fs::create_dir(&stage).q("empty primary stage");
            let delta_dir = data.join("delta");
            let mut delta = index(&stage, &delta_dir);
            let mut added = Vec::new();
            for entry in &replay.trees[&pin] {
                let dst = stage.join(&entry.path);
                fs::create_dir_all(dst.parent().q("stage parent")).q("stage directories");
                fs::copy(input.join(pin.to_string()).join(&entry.path), dst).q("primary copy");
                added.push(entry.path.clone());
            }
            delta.update(&added).q("primary update");
            if dump(&delta_dir) != dump(&data.join("data")) {
                failures.push(format!("primary {pin} incremental differs"))
            } else {
                bump(&mut tally, "primary incremental equals full");
            }
        }
        let (edges, broken) = state(&data.join("data"));
        for (i, label) in labels
            .iter()
            .enumerate()
            .filter(|(_, l)| n(&l["site"], "pin") == pin)
        {
            let site = &label["site"];
            assert_eq!(label["expected"], "resolved");
            let kind = label["kind"].as_str().q("label kind");
            let tags = replay.verify(site, &edges, &broken, Some(kind));
            bump(&mut tally, "labels checked");
            if tags.is_empty() {
                bump(&mut tally, "labels exact");
            }
            for t in &tags {
                bump(&mut tally, &format!("labels fail {t}"));
            }
            if !tags.is_empty() {
                failures.push(format!(
                    "label {} pin {pin} source {} {}..{} {tags:?}",
                    i + 1,
                    n(site, "source"),
                    n(site, "start"),
                    n(site, "end")
                ));
            }
        }
        drop(ix);
    }

    // 3. the 37 directions: index before, apply the edits, compare with a fresh full index of after
    let pairs = rows(PAIRS);
    assert_eq!(pairs.len(), 37);
    for pair in &pairs {
        let id = n(pair, "pair");
        let (b, a) = (n(pair, "before"), n(pair, "after"));
        let dir = output.join(format!("pair-{id}"));
        fs::create_dir(&dir).q("create pair dir");
        let work = dir.join("work");
        let (before, after) = (&replay.trees[&b], &replay.trees[&a]);
        for e in before {
            let to = work.join(&e.path);
            fs::create_dir_all(to.parent().q("parent")).q("create work dir");
            fs::copy(input.join(b.to_string()).join(&e.path), to).q("copy before");
        }
        let pin_digest = |p: u64| {
            pins.iter()
                .find(|x| n(x, "id") == p)
                .and_then(|x| x["tree_blake3"].as_str())
                .q("pin digest")
        };
        if digest(&list(&work)) != pin_digest(b) {
            failures.push(format!("pair {id} work copy differs from before"));
            continue;
        }
        let data = dir.join("data");
        let mut ix = index(&work, &data);
        let (e0, d0) = state(&data);
        let mut fail_here = 0;
        let controls = pair["controls"].as_array().q("controls");
        for (i, c) in controls.iter().enumerate() {
            assert_eq!(c["expected_alert"], false);
            let (cb, ca) = (&c["before"], &c["after"]);
            // the same source bytes, the same source path and the same destination path on both sides
            let ent = |v: &Value, side: u64, k: &str| &replay.trees[&side][n(v, k) as usize - 1];
            let same = {
                let (sb, sa) = (ent(cb, b, "source"), ent(ca, a, "source"));
                let (tb, ta) = (ent(cb, b, "target"), ent(ca, a, "target"));
                sb.path == sa.path
                    && sb.hash == sa.hash
                    && tb.path == ta.path
                    && (n(cb, "start"), n(cb, "end"), n(cb, "line"))
                        == (n(ca, "start"), n(ca, "end"), n(ca, "line"))
            };
            bump(&mut tally, "controls checked");
            let tags = replay.verify(cb, &e0, &d0, Some("doc_link"));
            for t in &tags {
                bump(&mut tally, &format!("controls before fail {t}"));
            }
            if !same {
                bump(&mut tally, "controls fail inputs");
            }
            if !tags.is_empty() || !same {
                fail_here += 1;
                failures.push(format!(
                    "pair {id} control {} before {tags:?} same-inputs {same}",
                    i + 1
                ));
            }
        }

        let before_map: HashMap<&str, &str> = before
            .iter()
            .map(|e| (e.path.as_str(), e.hash.as_str()))
            .collect();
        let after_map: HashMap<&str, &str> = after
            .iter()
            .map(|e| (e.path.as_str(), e.hash.as_str()))
            .collect();
        let mut changed = Vec::new();
        for e in before
            .iter()
            .filter(|e| !after_map.contains_key(e.path.as_str()))
        {
            fs::remove_file(work.join(&e.path)).q("delete in work copy");
            changed.push(e.path.clone());
        }
        for e in after
            .iter()
            .filter(|e| before_map.get(e.path.as_str()) != Some(&e.hash.as_str()))
        {
            let to = work.join(&e.path);
            fs::create_dir_all(to.parent().q("parent")).q("create work dir");
            fs::copy(input.join(a.to_string()).join(&e.path), to).q("copy after");
            changed.push(e.path.clone());
        }
        changed.sort();
        if digest(&list(&work)) != pin_digest(a) {
            failures.push(format!("pair {id} edited work copy differs from after"));
            continue;
        }
        ix.update(&changed).q("update");
        let (e1, d1) = state(&data);
        for (i, c) in controls.iter().enumerate() {
            let tags = replay.verify(&c["after"], &e1, &d1, Some("doc_link"));
            for t in &tags {
                bump(&mut tally, &format!("controls after fail {t}"));
            }
            if !tags.is_empty() {
                fail_here += 1;
                failures.push(format!("pair {id} control {} after {tags:?}", i + 1));
            }
        }
        let fresh = dir.join("fresh");
        let fresh_ix = index(&input.join(a.to_string()), &fresh);
        let equal = dump(&data) == dump(&fresh);
        drop(fresh_ix);
        bump(
            &mut tally,
            if equal {
                "pairs incremental equals full"
            } else {
                "pairs incremental differs"
            },
        );
        if !equal {
            failures.push(format!(
                "pair {id} incremental dump differs from the full after dump"
            ));
        }
        println!(
            "pair {id} pins {b}->{a} changed {} controls {} control-failures {fail_here} drift before {} after {} dump-equal {equal}",
            changed.len(),
            controls.len(),
            d0.len(),
            d1.len()
        );
        *tally.entry("drift listed before".into()).or_default() += d0.len() as u64;
        *tally.entry("drift listed after".into()).or_default() += d1.len() as u64;
        *tally.entry("files changed".into()).or_default() += changed.len() as u64;
        *tally
            .entry("unconfirmed (not evaluated)".into())
            .or_default() += n(pair, "unconfirmed");
        drop(ix);
    }

    println!(
        "extractor {EXTRACTOR_VERSION} resolver {RESOLVER_VERSION} platform {}",
        std::env::consts::OS
    );
    for (k, v) in &tally {
        println!("{k}: {v}");
    }
    println!(
        "failures {} elapsed_s {}",
        failures.len(),
        started.elapsed().as_secs()
    );
    for f in &failures {
        println!("FAIL {f}");
    }
    assert!(
        failures.is_empty(),
        "{} mismatches, listed above by number only",
        failures.len()
    );
}
