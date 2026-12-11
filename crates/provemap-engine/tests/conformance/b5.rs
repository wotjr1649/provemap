//! B5 (design 2.4): a graph is a function of the files, not of enumeration order, thread count or the data directory it grew in.
//! The test owns one top under the system temp directory (external placement refuses a checkout with a '.git' above it) and
//! opens every graph through the placed constructors; it deletes only the engine directory it took from \`Admitted::dir()\`.

use super::adapter::Adapter;
use super::ops::{Rng, install, operate, script_inputs};
use super::rust_adapter::RustAdapter;
use super::typescript_adapter::TypeScriptAdapter;
use provemap_engine::confine::Root;
use provemap_engine::data_dir::{COMPONENTS, Placement, admit_for_writer, data_dir, engine_id};
use provemap_engine::index::{Dispatch, Enumeration, Indexer};
use provemap_engine::store::{self, Reader, Writer};
use std::path::{Path, PathBuf};

/// Removes the test's top on every exit.
struct Top(PathBuf);

impl Drop for Top {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn adapters() -> [&'static dyn Adapter; 2] {
    [&RustAdapter, &TypeScriptAdapter]
}

fn dispatch() -> Dispatch {
    Dispatch::new(adapters().iter().map(|a| a.extractor()).collect())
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
fn full(root: &Path, base: &Path, enumeration: Enumeration, workers: Option<usize>) -> String {
    let (writer, _) = open(root, base);
    let mut ix = Indexer::new(Root::new(root).unwrap(), writer, dispatch());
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

pub fn run() {
    let top = std::env::temp_dir()
        .join(format!("provemap-s4-{}", std::process::id()))
        .join("b5");
    let _ = std::fs::remove_dir_all(&top);
    let _guard = Top(top.parent().unwrap().to_path_buf());
    let [fixture, a, b, c, zero] =
        ["fixture", "base-a", "base-b", "base-c", "base-0"].map(|n| top.join(n));
    // a non-ASCII component in the analysed root's path
    let root = fixture.join("색인");
    let adapters = adapters();
    let (specs, prefixes) = script_inputs(&adapters, "mixed");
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
        install("mixed", &root);
        let (base_a, base_b, base_c, base_0) =
            (a.join(name), b.join(name), c.join(name), zero.join(name));
        let (writer, dir_a) = open(&root, &base_a);
        let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, dispatch());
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
        let expected = data_dir(
            &base_a,
            &Root::new(&root).unwrap().path().to_string_lossy(),
            &engine_id(COMPONENTS),
        );
        assert_eq!(
            plain(&dir_a),
            plain(&expected),
            "{name}: the admitted directory is not <base>/provemap/repos/<repo-id>/<engine-id>"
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
        let dump_b = full(&root, &base_b, enumeration, workers);
        let dump_c = full(&root, &base_c, enumeration, workers);
        // the baseline: Sorted, one worker, a fresh build of these bytes
        let dump_0 = full(&root, &base_0, Enumeration::Sorted, Some(1));
        let expect = baseline.get_or_insert_with(|| dump_0.clone());
        assert!(
            dump_0 == *expect,
            "{name}: the baseline of the same script differs between settings (the script is not deterministic): {log:?}"
        );
        for (which, dump) in [
            ("A (incremental)", &dump_a),
            ("B (rebuilt)", &dump_b),
            ("C (fresh elsewhere)", &dump_c),
        ] {
            assert!(
                *dump == *expect,
                "{name}: dump {which} differs from the baseline; operations {log:?}, tree {}",
                root.display()
            );
        }
    }
}
