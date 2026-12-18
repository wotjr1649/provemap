//! B5 (design 2.4): a graph is a function of the files, not of enumeration order, thread count or the data directory it grew in.
//! The test owns one top under the system temp directory (external placement refuses a checkout with a '.git' above it) and
//! opens every graph through the placed constructors; it deletes only the engine directory it took from \`Admitted::dir()\`.

use super::adapter::Adapter;
use super::go_adapter::GoAdapter;
use super::java_adapter::JavaAdapter;
use super::javascript_adapter::JavaScriptAdapter;
use super::markdown_adapter::MarkdownAdapter;
use super::ops::{Rng, install, operate, script_inputs};
use super::python_adapter::PythonAdapter;
use super::rust_adapter::RustAdapter;
use super::typescript_adapter::TypeScriptAdapter;
use provemap_engine::confine::Root;
use provemap_engine::data_dir::{COMPONENTS, Placement, admit_for_writer, data_dir, engine_id};
use provemap_engine::index::{Dispatch, Enumeration, Indexer};
use provemap_engine::store::{self, Reader, Writer};
use std::path::{Path, PathBuf};

/// Removes the test's top when the test passes; a failing test keeps it, with its trees, data directories and saved dumps.
struct Top(PathBuf);

impl Drop for Top {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// The members of the original mixed fixture, and with Go, Java, JavaScript and Python those of the Tier 1 one.
fn adapters(tier1: bool) -> Vec<&'static dyn Adapter> {
    let mut all: Vec<&'static dyn Adapter> =
        vec![&RustAdapter, &TypeScriptAdapter, &MarkdownAdapter];
    if tier1 {
        all.push(&GoAdapter);
        all.push(&JavaAdapter);
        all.push(&JavaScriptAdapter);
        all.push(&PythonAdapter);
    }
    all
}

fn dispatch(tier1: bool) -> Dispatch {
    Dispatch::new(adapters(tier1).iter().map(|a| a.extractor()).collect())
}

/// A writer admitted for (root, base), and the engine directory the admission names.
fn open(root: &Path, base: &Path) -> (Writer, PathBuf) {
    let admitted = admit_for_writer(
        &Root::new(root).unwrap(),
        &Placement::External {
            base: base.to_path_buf(),
        },
        &engine_id(COMPONENTS),
    )
    .unwrap();
    let dir = admitted.dir().to_path_buf();
    (
        Writer::open_admitted(admitted).unwrap().expect("lease"),
        dir,
    )
}

fn placed_dump(root: &Path, base: &Path) -> String {
    let mut reader = Reader::open_placed(
        &Root::new(root).unwrap(),
        &Placement::External {
            base: base.to_path_buf(),
        },
        &engine_id(COMPONENTS),
    )
    .unwrap();
    let text = reader
        .read(|c| {
            store::completion(c)?.require_ready()?;
            store::dump(c)
        })
        .unwrap()
        .value;
    drop(reader);
    text
}

/// A fresh full build in \`base\`.
fn full(
    root: &Path,
    base: &Path,
    enumeration: Enumeration,
    workers: Option<usize>,
    tier1: bool,
) -> String {
    let (writer, _) = open(root, base);
    let mut ix = Indexer::new(Root::new(root).unwrap(), writer, dispatch(tier1));
    ix.enumeration = enumeration;
    ix.workers = workers;
    ix.sweep().unwrap();
    drop(ix);
    placed_dump(root, base)
}

fn plain(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string()
}

/// Whether two existing paths name the same directory, whatever their spelling: long or 8.3 names, an extended-length
/// prefix, letter case. Both are resolved by the file system; a path that does not exist is not the same directory.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => plain(&a) == plain(&b),
        _ => false,
    }
}

/// The original mixed fixture, then the Tier 1 one (Go, Java and Python beside the other three): each is its own top and its own scripted sequence.
pub fn run() {
    run_on("mixed", false);
    run_on("mixed-tier1", true);
}

fn run_on(fixture_name: &str, tier1: bool) {
    let top = std::env::temp_dir()
        .join(format!("provemap-s4-{}-{fixture_name}", std::process::id()))
        .join("b5");
    let _ = std::fs::remove_dir_all(&top);
    let _guard = Top(top.parent().unwrap().to_path_buf());
    let [fixture, a, b, c, zero] =
        ["fixture", "base-a", "base-b", "base-c", "base-0"].map(|n| top.join(n));
    // a non-ASCII component in the analysed root's path
    let root = fixture.join("색인");
    let adapters = adapters(tier1);
    let (specs, prefixes) = script_inputs(&adapters, fixture_name);
    let settings = [
        ("sorted-1", Enumeration::Sorted, Some(1)),
        ("sorted-4", Enumeration::Sorted, Some(4)),
        ("reversed-1", Enumeration::Reversed, Some(1)),
        ("reversed-4", Enumeration::Reversed, Some(4)),
    ];
    let mut baseline: Option<String> = None;
    for (name, enumeration, workers) in settings {
        // the same bytes in every setting: the fixture, then a scripted sequence that does not depend on the index
        let _ = std::fs::remove_dir_all(&fixture);
        install(fixture_name, &root);
        let (base_a, base_b, base_c, base_0) =
            (a.join(name), b.join(name), c.join(name), zero.join(name));
        let (writer, dir_a) = open(&root, &base_a);
        let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, dispatch(tier1));
        ix.enumeration = enumeration;
        ix.workers = workers;
        ix.sweep().unwrap();
        let mut rng = Rng(0xB5);
        let mut log = vec![];
        for _ in 0..12 {
            let (what, paths) = operate(&mut rng, &root, &adapters, &specs, &prefixes);
            log.push(what);
            ix.update(&paths).unwrap();
        }
        // the graph of this setting, then every handle closed before the directory goes
        drop(ix);
        let dump_a = placed_dump(&root, &base_a);
        // the layout the placed constructor promises, resolved through the base as it exists (the admitted path is canonical, a
        // temporary directory may be spelled with an 8.3 name); the comparison is by directory, not by spelling
        let expected = data_dir(
            &std::fs::canonicalize(&base_a).unwrap(),
            &Root::new(&root).unwrap().path().to_string_lossy(),
            &engine_id(COMPONENTS),
        );
        assert!(
            same_dir(&dir_a, &expected),
            "{name}: the admitted directory {} is not <base>/provemap/repos/<repo-id>/<engine-id> ({})",
            dir_a.display(),
            expected.display()
        );
        // the comparison tells directories apart: the base's own provemap directory is not the engine directory
        assert!(
            !same_dir(&dir_a, &base_a.join("provemap")),
            "{name}: the directory comparison cannot tell two directories apart"
        );
        assert!(
            plain(&dir_a)
                .to_lowercase()
                .starts_with(&plain(&std::fs::canonicalize(&top).unwrap()).to_lowercase()),
            "{name}: the admitted directory {} lies outside the test's top",
            dir_a.display()
        );
        std::fs::remove_dir_all(&dir_a).unwrap();
        assert!(!dir_a.exists());
        // the same bytes, a new admitted directory; and a fresh build elsewhere
        let dump_b = full(&root, &base_b, enumeration, workers, tier1);
        let dump_c = full(&root, &base_c, enumeration, workers, tier1);
        // the baseline: Sorted, one worker, a fresh build of these bytes
        let dump_0 = full(&root, &base_0, Enumeration::Sorted, Some(1), tier1);
        let expect = baseline.get_or_insert_with(|| dump_0.clone());
        let dumps = [
            ("A (incremental)", &dump_a),
            ("B (rebuilt)", &dump_b),
            ("C (fresh elsewhere)", &dump_c),
            ("baseline (sorted, one worker)", &dump_0),
        ];
        // a mismatch keeps its inputs: the dumps, the setting and the operations are saved next to the kept tree
        if dumps.iter().any(|(_, d)| **d != *expect) {
            let kept = top.join(format!("mismatch-{name}"));
            std::fs::create_dir_all(&kept).unwrap();
            std::fs::write(kept.join("expected.txt"), expect.as_bytes()).unwrap();
            for (which, dump) in dumps {
                let file = which.split(' ').next().unwrap_or("dump");
                std::fs::write(kept.join(format!("{file}.txt")), dump.as_bytes()).unwrap();
            }
            std::fs::write(
                kept.join("setting.txt"),
                format!("{name}: {enumeration:?}, workers {workers:?}\noperations: {log:#?}\ntree: {}\n", root.display()),
            )
            .unwrap();
        }
        assert!(
            dump_0 == *expect,
            "{name}: the baseline of the same script differs between settings (the script is not deterministic): {log:?}; kept in {}",
            top.display()
        );
        for (which, dump) in &dumps[..3] {
            assert!(
                **dump == *expect,
                "{name}: dump {which} differs from the baseline; operations {log:?}, tree {}, dumps kept in {}",
                root.display(),
                top.join(format!("mismatch-{name}")).display()
            );
        }
    }
}
