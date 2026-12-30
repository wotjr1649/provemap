//! Full and incremental indexing with the toy extractor (plan step P2), and `fresh_paths`.

mod common;
mod git_support;
mod initial_incremental;

use common::{dump, full_dump, indexer, put, rust_indexer, tmp};
use git_support::git;
use provemap_engine::confine::Root;
use provemap_engine::fresh::{Freshness, read_fresh};
use provemap_engine::query::answer::{self, Cache, View};
use provemap_engine::store::{self, Reader};
use std::path::Path;
use std::time::Duration;

#[test]
fn initial_selection_matches_the_ordinary_mixed_build_and_later_edits() {
    use provemap_engine::{index::Indexer, markdown::mixed, store::Writer};

    let base = tmp("initial_selection_mixed");
    let root = base.join("root");
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nedition = \"2021\"\n",
    );
    put(
        &root,
        "src/lib.rs",
        "fn helper() {}\npub fn run() { helper(); }\n",
    );
    put(&root, "web/lib.ts", "export function helper() {}\n");
    put(
        &root,
        "web/main.ts",
        "import { helper } from './lib';\nexport function run() { helper(); }\n",
    );
    put(
        &root,
        "js/main.js",
        "function helper() {}\nexport function run() { helper(); }\n",
    );
    put(
        &root,
        "py/main.py",
        "def helper():\n    pass\n\ndef run():\n    helper()\n",
    );
    put(
        &root,
        "go/main.go",
        "package main\nfunc helper() {}\nfunc main() { helper() }\n",
    );
    put(
        &root,
        "java/Main.java",
        "class Main { static void helper() {} static void run() { helper(); } }\n",
    );
    put(
        &root,
        "guide.md",
        "[Start](문서.md#start)\r\n\r\n`invoke()`\r\n",
    );
    put(&root, "문서.md", "# Start\r\n");

    let fresh = base.join("fresh");
    let ordinary = base.join("ordinary");
    let writer = Writer::open(&fresh).unwrap().unwrap();
    let mut candidate = Indexer::new(Root::new(&root).unwrap(), writer, mixed());
    // This helper opens a copy of a previously created empty database, so it uses ordinary invalidation.
    let mut reference = common::indexer_with(&root, &ordinary, mixed());
    let a = candidate.rehash().unwrap();
    assert_eq!(a, reference.rehash().unwrap());
    assert_eq!(a.version, Some(1));
    assert_eq!(a.resolved_by_partition.values().sum::<usize>(), a.resolved);
    assert!(a.resolved >= 7);
    let initial = dump(&fresh);
    assert_eq!(initial, dump(&ordinary));
    assert!(initial.lines().any(|line| line.ends_with("\tsilent")));
    for key in ["partitions", "walk_inputs", "full_sweep_seen", "head"] {
        assert_eq!(
            candidate.writer().meta(key).unwrap(),
            reference.writer().meta(key).unwrap()
        );
    }

    put(&root, "web/lib.ts", "export function invoke() {}\n");
    put(&root, "문서.md", "# End\r\n");
    let paths = ["web/lib.ts".into(), "문서.md".into()];
    assert_eq!(
        candidate.update(&paths).unwrap(),
        reference.update(&paths).unwrap()
    );
    let updated = dump(&fresh);
    assert_ne!(updated, initial);
    assert_eq!(updated, dump(&ordinary));
    let rebuilt = base.join("rebuilt");
    common::indexer_with(&root, &rebuilt, mixed())
        .rehash()
        .unwrap();
    assert_eq!(updated, dump(&rebuilt));

    let epoch = candidate.writer().db_epoch().unwrap();
    candidate.writer().rebuild().unwrap();
    assert_ne!(candidate.writer().db_epoch().unwrap(), epoch);
    assert_eq!(candidate.rehash().unwrap().version, Some(1));
    assert_eq!(dump(&fresh), updated);
}

#[test]
fn initial_selection_preserves_an_invalidation_mutants_failure_and_retry() {
    use provemap_engine::{
        index::{Indexer, Invalidation},
        markdown::mixed,
        store::Writer,
    };

    let base = tmp("initial_selection_mutant");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "main.ts", "export function run() { missing(); }\n");
    let writer = Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, mixed());
    ix.invalidation = Invalidation {
        changed_files: false,
        names: false,
        exports: false,
        inputs: false,
        paths: false,
        targets: false,
        shares: false,
    };
    assert!(matches!(
        ix.rehash(),
        Err(store::StoreError::Invalid(message)) if message.contains("sites without an edge")
    ));
    assert_eq!(ix.writer().graph_version().unwrap(), 0);
    assert_eq!(ix.writer().meta("partitions").unwrap(), None);
    assert!(ix.writer().files().unwrap().is_empty());
    let pending = Reader::open(&data)
        .unwrap()
        .read(store::completion)
        .unwrap()
        .value;
    assert_eq!(pending.queued, [store::HEAD_PATH, "main.ts"]);

    ix.invalidation = Invalidation::default();
    assert_eq!(ix.rehash().unwrap().version, Some(1));
    let ordinary = base.join("ordinary");
    common::indexer_with(&root, &ordinary, mixed())
        .rehash()
        .unwrap();
    assert_eq!(dump(&data), dump(&ordinary));
}

#[test]
fn initial_selection_does_not_skip_existing_facts_at_version_zero() {
    use provemap_engine::{index::Indexer, markdown::mixed, store::Writer};

    let base = tmp("initial_selection_zero_with_facts");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "main.ts", "export function run() { missing(); }\n");
    let writer = Writer::open(&data).unwrap().unwrap();
    // Simulate pre-existing orphan facts after the writer created the database. Ordinary
    // invalidation reads this row before replacing it, so a bad value must still surface.
    let raw = rusqlite::Connection::open(data.join("graph.db")).unwrap();
    raw.execute(
        "INSERT INTO symbols (path, kind, qualified_name, ordinal, name, name_start, name_end,
            item_start, item_end, attributes, language)
         VALUES ('main.ts', 'function', 'run', 0, X'AA', 0, 1, 0, 1, '[]', 'typescript')",
        [],
    )
    .unwrap();
    assert_eq!(writer.graph_version().unwrap(), 0);
    assert!(writer.files().unwrap().is_empty());
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, mixed());
    assert!(matches!(
        ix.rehash(),
        Err(store::StoreError::Sqlite(
            rusqlite::Error::InvalidColumnType(4, _, _)
        ))
    ));
    assert_eq!(ix.writer().graph_version().unwrap(), 0);
    assert_eq!(ix.writer().meta("partitions").unwrap(), None);
    assert_eq!(
        raw.query_row("SELECT count(*) FROM symbols", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn initial_selection_keeps_a_custom_dispatch_invalidation_hook() {
    use provemap_engine::{
        index::{Dispatch, Extraction, Extractor, Indexer, SiteRow, SymbolRow},
        model::{Edge, SymbolKey},
        store::Writer,
        toy::Toy,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct Observed(Arc<AtomicBool>);
    impl Extractor for Observed {
        fn name(&self) -> &'static str {
            "typescript"
        }
        fn language(&self, path: &str) -> Option<&'static str> {
            Toy.language(path)
        }
        fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
            Toy.extract(language, path, text)
        }
        fn resolve(&self, conn: &rusqlite::Connection, site: &SiteRow) -> store::Result<Edge> {
            Toy.resolve(conn, site)
        }
        fn comparable(&self, symbols: &mut [(u32, SymbolKey, SymbolRow)]) {
            if !symbols.is_empty() {
                self.0.store(true, Ordering::Relaxed);
            }
        }
    }
    let base = tmp("initial_selection_custom");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "main.toy", "def target\nuse target\n");
    let writer = Writer::open(&data).unwrap().unwrap();
    let observed = Arc::new(AtomicBool::new(false));
    let dispatch = Dispatch::new(vec![Box::new(Observed(observed.clone()))]);
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, dispatch);
    assert_eq!(ix.rehash().unwrap().resolved, 1);
    assert!(observed.load(Ordering::Relaxed));
}

/// Architecture §5: a row's language is its owner partition, not the dialect the extractor parsed it as (`cargo` is a
/// Rust input), and a path no extractor owns carries the detector's label (S5-1).
#[test]
fn rows_carry_the_owner_partition_not_the_dialect() {
    let base = tmp("owner_language");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"o\"\nedition = \"2021\"\n",
    );
    put(&root, "src/lib.rs", "pub fn f() {}\npub fn g() { f(); }\n");
    put(&root, "notes.txt", "plain\n");
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let dump = dump(&data);
    let language = |prefix: &str| -> Vec<String> {
        dump.lines()
            .filter(|l| l.starts_with(prefix))
            .map(|l| l.rsplit('\t').next().unwrap().to_string())
            .collect()
    };
    let files: Vec<String> = dump
        .lines()
        .filter(|l| l.starts_with("file\t"))
        .map(|l| {
            format!(
                "{}:{}",
                l.split('\t').nth(1).unwrap(),
                l.rsplit('\t').next().unwrap()
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            "\"Cargo.toml\":\"rust\"",
            "\"notes.txt\":\"text\"",
            "\"src/lib.rs\":\"rust\""
        ]
    );
    for prefix in ["symbol\t", "site\t"] {
        let all = language(prefix);
        assert!(
            !all.is_empty() && all.iter().all(|l| l == "\"rust\""),
            "{prefix}: {all:?}"
        );
    }
}

/// A file with two hard links, changed through one name (finding 4 of the PR #6 review).
#[cfg(windows)]
#[test]
fn hard_links_stay_equal_to_a_full_build() {
    let base = tmp("hard_links");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\nuse y\n");
    std::fs::hard_link(root.join("a.toy"), root.join("h.toy")).unwrap();
    let mut ix = indexer(&root, &data);
    // every read its own batch, so a removal can meet an earlier batch's facts
    ix.batch_bytes = 1;
    ix.sweep().unwrap();
    // the same size through one name; the watcher names only that one
    std::fs::write(root.join("a.toy"), "def y\n").unwrap();
    ix.update(&["a.toy".to_string()]).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full1")));
    // another size through the other name, found by a sweep (as at startup)
    std::fs::write(root.join("h.toy"), "def x\ndef z\n").unwrap();
    ix.sweep().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full2")));
    // the content becomes binary, then too large, through one name (review 3 of PR #6)
    std::fs::write(root.join("a.toy"), "de\0x\ndef z\n").unwrap();
    ix.update(&["a.toy".to_string()]).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full3")));
    std::fs::write(root.join("a.toy"), "def x\ndef z\n").unwrap();
    ix.update(&["a.toy".to_string()]).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full4")));
    std::fs::write(root.join("a.toy"), vec![b'x'; (4 << 20) + 1]).unwrap();
    ix.update(&["a.toy".to_string()]).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full5")));
}

/// Review 2 of PR #6: names in another case than the directory stores, and a hard link changed through an ignored
/// name. Each update must leave the graph a full build makes.
#[cfg(windows)]
#[test]
fn spellings_and_ignored_links_stay_equal_to_a_full_build() {
    let base = tmp("spellings");
    let (root, data) = (base.join("root"), base.join("data"));
    let check = |ix: &mut provemap_engine::index::Indexer<provemap_engine::toy::Toy>,
                 paths: &[&str],
                 n: &str| {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        ix.update(&paths).unwrap();
        assert_eq!(
            dump(&data),
            full_dump(&root, &base.join(n)),
            "after {paths:?}"
        );
    };
    // the ignore pattern matches only the lower-case spelling; the file on disk is A.toy
    put(&root, ".gitignore", "a.toy\ngen/\n");
    put(&root, "A.toy", "def x\n");
    put(&root, "b.toy", "use x\nuse y\nuse z\n");
    put(&root, "sub/c.toy", "def z\n");
    let mut ix = indexer(&root, &data);
    // every read its own batch, so a removal can meet an earlier batch's facts
    ix.batch_bytes = 1;
    ix.sweep().unwrap();
    check(&mut ix, &["a.toy"], "f1");
    // fresh_paths decides on the stored name too: A.toy is indexed, not ignored
    let mut reader = Reader::open(&data).unwrap();
    let r = Root::new(&root).unwrap();
    let (a, f) = read_fresh(
        &mut reader,
        &r,
        &["a.toy".to_string()],
        None,
        Duration::ZERO,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        (a.reached, f.pending.len(), f.skipped.len()),
        (Some(true), 0, 0),
        "{f:?}"
    );
    std::fs::rename(root.join("A.toy"), root.join("a.toy")).unwrap();
    std::fs::rename(root.join("a.toy"), root.join("A.toy")).unwrap();
    check(&mut ix, &["A.toy", "a.toy", "a.toy", "A.toy"], "f2");
    // a deleted directory named in another case
    std::fs::remove_dir_all(root.join("sub")).unwrap();
    check(&mut ix, &["SUB"], "f3");
    // a hard link in an ignored directory, changed through that name (same size)
    std::fs::create_dir_all(root.join("gen")).unwrap();
    std::fs::hard_link(root.join("A.toy"), root.join("gen/h.toy")).unwrap();
    check(&mut ix, &["gen/h.toy"], "f4");
    std::fs::write(root.join("gen/h.toy"), "def y\n").unwrap();
    check(&mut ix, &["gen/h.toy"], "f5");
}

/// A deleted file named in another case is still pending while the index holds it (finding 3 of the PR #6 review).
#[cfg(windows)]
#[test]
fn a_deleted_file_named_in_another_case() {
    let base = tmp("fresh_case");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    std::fs::remove_file(root.join("a.toy")).unwrap();
    let r = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let paths = ["A.TOY".to_string()];
    let wait = Duration::from_millis(50);
    let (a, f) = read_fresh(&mut reader, &r, &paths, None, wait, |_| Ok(())).unwrap();
    assert_eq!(
        (a.reached, f.pending),
        (Some(false), vec!["a.toy".to_string()])
    );
    // an update naming it in that case removes it, as a full build would
    ix.update(&paths).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
    let (a, _) = read_fresh(&mut reader, &r, &paths, None, wait, |_| Ok(())).unwrap();
    assert_eq!(a.reached, Some(true));
}

fn files_of(dump: &str) -> Vec<String> {
    dump.lines()
        .filter(|l| l.starts_with("file\t"))
        .map(|l| serde_json::from_str::<String>(l.split('\t').nth(1).unwrap()).unwrap())
        .collect()
}

fn edge_of<'a>(dump: &'a str, path: &str, start: u32) -> &'a str {
    let prefix = format!("edge\t\"{path}\"\t{start}..");
    dump.lines()
        .find(|l| l.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no edge at {path}:{start}\n{dump}"))
}

/// A tree that exercises every discovery rule.
fn sample(root: &std::path::Path) {
    put(root, ".gitignore", "ignored.toy\nlogs/\n");
    put(root, "a.toy", "def f\nuse g\n");
    put(root, "b.toy", "def g\nuse f\nuse missing\n");
    put(root, "sub/c.toy", "def f\n");
    put(root, "ignored.toy", "def hidden\n");
    put(root, "logs/x.toy", "def hidden\n");
    put(root, "target/t.toy", "def hidden\n");
    put(root, "node_modules/n.toy", "def hidden\n");
    put(root, "Build/x.toy", "def hidden\n");
    // a built-in name in another case
    put(root, "sub/Node_Modules/n.toy", "def hidden\n");
    // the evidence that makes target/ a build directory
    put(root, "Cargo.toml", "");
    put(root, "nested/n.toy", "def hidden\n");
    std::fs::create_dir_all(root.join("nested/.git")).unwrap();
    put(root, "bin.dat", b"\x00\x01binary");
    put(root, "big.toy", vec![b'x'; (4 << 20) + 1]);
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend("def u\n".encode_utf16().flat_map(u16::to_le_bytes));
    put(root, "utf16.toy", utf16);
    put(root, "bom.toy", b"\xef\xbb\xbfdef bom\n");
    put(root, "latin1.toy", b"def caf\xe9\n");
    put(root, "notes.txt", "def notatoy\n");
}

#[test]
fn a_full_build_applies_every_discovery_rule() {
    let base = tmp("full_rules");
    let (root, data) = (base.join("root"), base.join("data"));
    sample(&root);
    let mut ix = indexer(&root, &data);
    let report = ix.sweep().unwrap();
    assert_eq!(report.version, Some(1));
    for (path, reason) in [("big.toy", "too_large"), ("bin.dat", "binary")] {
        assert!(
            report
                .skipped
                .contains(&(path.to_string(), reason.to_string())),
            "{:?}",
            report.skipped
        );
    }
    drop(ix);
    let d = dump(&data);
    assert_eq!(
        files_of(&d),
        [
            ".gitignore",
            "Build/x.toy",
            "Cargo.toml",
            "a.toy",
            "b.toy",
            "bom.toy",
            "latin1.toy",
            "notes.txt",
            "sub/c.toy",
            "utf16.toy"
        ],
        "{d}"
    );
    // a.toy "use g" → the one g
    assert!(
        edge_of(&d, "a.toy", 10).contains("\"resolved\"\tnull\t\"toy.name\""),
        "{d}"
    );
    // b.toy "use f" → two candidates, "use missing" → no_such_target
    let f = edge_of(&d, "b.toy", 10);
    assert!(
        f.contains("\"candidate\"") && f.contains("\"a.toy\"") && f.contains("\"sub/c.toy\""),
        "{f}"
    );
    assert!(
        edge_of(&d, "b.toy", 16).contains("\"unresolved\"\t\"no_such_target\""),
        "{d}"
    );
    // encodings: spans are in the BOM-less UTF-8 text
    assert!(
        d.contains("file\t\"utf16.toy\"") && d.contains("\"utf-16le\""),
        "{d}"
    );
    assert!(
        d.contains("symbol\t\"utf16.toy\"\t\"toy_def\"\t\"u\"\t0\t\"u\"\t4..5"),
        "{d}"
    );
    assert!(
        d.contains("symbol\t\"bom.toy\"\t\"toy_def\"\t\"bom\"\t0\t\"bom\"\t4..7"),
        "{d}"
    );
    assert!(
        d.contains("\"latin1.toy\"") && d.contains("\"unsupported_encoding\""),
        "{d}"
    );
    assert!(
        !d.contains("notatoy"),
        "a .txt file is indexed as a path only"
    );
}

#[test]
fn updates_by_path_equal_a_full_build() {
    let base = tmp("update_equals_full");
    let (root, data) = (base.join("root"), base.join("data"));
    sample(&root);
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let mut step = 0;
    let mut check = |ix: &mut provemap_engine::index::Indexer<provemap_engine::toy::Toy>,
                     paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        ix.update(&paths).unwrap();
        step += 1;
        assert_eq!(
            dump(&data),
            full_dump(&root, &base.join(format!("full{step}"))),
            "after step {step}: {paths:?}"
        );
    };
    // removing a definition re-resolves a site in another file (rule 2)
    put(&root, "sub/c.toy", "// nothing\n");
    check(&mut ix, &["sub/c.toy"]);
    assert!(edge_of(&dump(&data), "b.toy", 10).contains("\"resolved\""));
    // a case-only rename, with both names reported
    std::fs::rename(root.join("a.toy"), root.join("A.toy")).unwrap();
    check(&mut ix, &["a.toy", "A.toy"]);
    assert!(files_of(&dump(&data)).contains(&"A.toy".to_string()));
    // a case-only rename with only the old name reported (Windows folds case)
    std::fs::rename(root.join("A.toy"), root.join("a.toy")).unwrap();
    let names: &[&str] = if cfg!(windows) {
        &["A.toy"]
    } else {
        &["A.toy", "a.toy"]
    };
    check(&mut ix, names);
    // deleting a directory, reported by its name
    std::fs::remove_dir_all(root.join("sub")).unwrap();
    check(&mut ix, &["sub"]);
    // an ignore-file edit sweeps: ignored.toy appears
    put(&root, ".gitignore", "logs/\n");
    check(&mut ix, &[".gitignore"]);
    assert!(files_of(&dump(&data)).contains(&"ignored.toy".to_string()));
    // absolute paths, and an unchanged file commits nothing
    let abs = Root::new(&root)
        .unwrap()
        .path()
        .join("b.toy")
        .to_string_lossy()
        .into_owned();
    let v = ix.writer().graph_version().unwrap();
    assert_eq!(ix.update(&[abs]).unwrap().version, None);
    assert_eq!(ix.writer().graph_version().unwrap(), v);
}

#[test]
fn fresh_paths_wait_for_the_index_and_report_what_they_skip() {
    let base = tmp("fresh");
    let (root, data) = (base.join("root"), base.join("data"));
    sample(&root);
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let r = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let paths = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    // up to date: answers at once
    let (a, f) = read_fresh(
        &mut reader,
        &r,
        &paths(&["b.toy"]),
        None,
        Duration::from_millis(500),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!((a.reached, f.pending.len()), (Some(true), 0));

    // a saved but unindexed change: pending until the writer commits it
    put(&root, "b.toy", "def g2\n");
    let (a, f) = read_fresh(
        &mut reader,
        &r,
        &paths(&["b.toy"]),
        None,
        Duration::from_millis(50),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        (a.reached, f.pending),
        (Some(false), vec!["b.toy".to_string()])
    );
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        ix.update(&["b.toy".to_string()]).unwrap();
        ix
    });
    let (a, f) = read_fresh(
        &mut reader,
        &r,
        &paths(&["b.toy"]),
        None,
        Duration::from_secs(2),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!((a.reached, f.pending.len()), (Some(true), 0));
    let _ix = writer.join().unwrap();

    // ignored and skipped paths are reported and never waited for; a deleted file must leave the index
    let (a, f) = read_fresh(
        &mut reader,
        &r,
        &paths(&[
            "ignored.toy",
            "bin.dat",
            "big.toy",
            "x/../a.toy",
            "never-existed.toy",
        ]),
        None,
        Duration::from_secs(2),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(a.reached, Some(true));
    let reasons: Vec<&str> = f.skipped.iter().map(|(_, r)| r.as_str()).collect();
    assert_eq!(
        reasons,
        ["ignored", "binary", "too_large", "syntax"],
        "{f:?}"
    );

    assert!(
        read_fresh(
            &mut reader,
            &r,
            &vec!["a.toy".to_string(); 17],
            None,
            Duration::ZERO,
            |_| Ok(())
        )
        .is_err()
    );
}

/// Architecture §10: files are parsed and extracted on the worker threads, never on the indexing thread (P4s).
#[test]
fn files_are_extracted_on_worker_threads() {
    use provemap_engine::index::{Extractor, Indexer, SiteRow};
    use provemap_engine::toy::Toy;
    use std::sync::{Arc, Mutex};

    /// The toy extractor, recording the name of each thread it extracts on.
    struct Threads(Arc<Mutex<Vec<Option<String>>>>);
    impl Extractor for Threads {
        fn name(&self) -> &'static str {
            "toy"
        }

        fn language(&self, path: &str) -> Option<&'static str> {
            Toy.language(path)
        }
        fn extract(
            &self,
            language: &str,
            path: &str,
            text: &str,
        ) -> provemap_engine::index::Extraction {
            let name = std::thread::current().name().map(str::to_string);
            self.0.lock().unwrap().push(name);
            Toy.extract(language, path, text)
        }
        fn resolve(
            &self,
            conn: &rusqlite::Connection,
            site: &SiteRow,
        ) -> provemap_engine::store::Result<provemap_engine::model::Edge> {
            Toy.resolve(conn, site)
        }
    }

    let base = tmp("worker_threads");
    let (root, data) = (base.join("root"), base.join("data"));
    for i in 0..20 {
        put(&root, &format!("f{i}.toy"), format!("def x{i}\nuse x{i}\n"));
    }
    let names = Arc::new(Mutex::new(vec![]));
    let writer = provemap_engine::store::Writer::open(&data)
        .unwrap()
        .unwrap();
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, Threads(names.clone()));
    ix.sweep().unwrap();
    std::fs::write(root.join("f3.toy"), "def y\n").unwrap();
    ix.update(&["f3.toy".to_string()]).unwrap();
    let names = names.lock().unwrap();
    assert_eq!(names.len(), 21);
    assert!(
        names.iter().all(|n| n
            .as_deref()
            .is_some_and(|n| n.starts_with("provemap-extract-"))),
        "{names:?}"
    );
}

#[test]
fn extraction_in_batches_equals_one_batch() {
    let base = tmp("batches");
    let (root, data) = (base.join("root"), base.join("data"));
    for i in 0..30 {
        put(
            &root,
            &format!("f{i}.toy"),
            format!("def x{i}\nuse x{}\n", (i + 1) % 30),
        );
    }
    let mut ix = indexer(&root, &data);
    // every file read is extracted as a batch of its own
    ix.batch_bytes = 1;
    ix.sweep().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full1")));
    let rels: Vec<String> = (0..10).map(|i| format!("f{i}.toy")).collect();
    for (i, rel) in rels.iter().enumerate() {
        put(&root, rel, format!("def y{i}\nuse x{}\n", i + 10));
    }
    ix.update(&rels).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full2")));
    for (i, rel) in rels.iter().enumerate() {
        put(&root, rel, format!("def z{i}\nuse y{i}\n"));
    }
    ix.sweep().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full3")));
}

#[test]
fn unchanged_and_binary_files_are_read_again_only_when_their_stat_changes() {
    use provemap_engine::index::Indexer;
    use provemap_engine::store::Writer;
    use provemap_engine::toy::Toy;
    use std::time::SystemTime;

    let base = tmp("read_stats");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def a\nuse c\n");
    put(&root, "b.toy", b"def b\0\n");
    put(&root, "c.toy", "def c\nuse a\n");
    put(&root, "d.toy", b"def d\0\n");
    let set = |rel: &str, t: SystemTime| {
        std::fs::File::options()
            .write(true)
            .open(root.join(rel))
            .unwrap()
            .set_modified(t)
            .unwrap()
    };
    let mtime = |rel: &str| {
        std::fs::metadata(root.join(rel))
            .unwrap()
            .modified()
            .unwrap()
    };
    let (b_mtime, d_mtime) = (mtime("b.toy"), mtime("d.toy"));
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let first = dump(&data);
    assert!(!files_of(&first).contains(&"b.toy".to_string()));
    // a is touched and read by an update, c by a sweep: both unchanged, so nothing is committed
    let t = SystemTime::now() - Duration::from_secs(3600);
    set("a.toy", t);
    assert!(ix.update(&["a.toy".to_string()]).unwrap().version.is_none());
    set("c.toy", t);
    assert!(ix.sweep().unwrap().version.is_none());
    // new content of the same size under the same mtimes: a sweep trusts size and mtime and reads none of them
    put(&root, "a.toy", "def A\nuse c\n");
    set("a.toy", t);
    put(&root, "b.toy", "def bb\n");
    set("b.toy", b_mtime);
    put(&root, "c.toy", "def C\nuse a\n");
    set("c.toy", t);
    put(&root, "d.toy", "def dd\n");
    set("d.toy", d_mtime);
    let r = ix.sweep().unwrap();
    assert!(r.version.is_none());
    for binary in ["b.toy", "d.toy"] {
        assert!(
            r.skipped
                .contains(&(binary.to_string(), "binary".to_string()))
        );
    }
    assert_eq!(dump(&data), first);
    // another mtime is read
    set("b.toy", b_mtime + Duration::from_secs(1));
    set("c.toy", t + Duration::from_secs(1));
    let r = ix.sweep().unwrap();
    for changed in ["b.toy", "c.toy"] {
        assert!(r.changed.contains(&changed.to_string()), "{changed}");
    }
    assert!(!r.changed.contains(&"a.toy".to_string()));
    let now = dump(&data);
    assert!(files_of(&now).contains(&"b.toy".to_string()));
    assert!(!files_of(&now).contains(&"d.toy".to_string()));
    assert_ne!(now, full_dump(&root, &base.join("full1")));
    // a new writer keeps no record of a binary file, so it reads d again. a's row took the time a was read at, so a's new
    // content stays unseen, as an edit that keeps size and time does, until every file is hashed
    drop(ix);
    let writer = Writer::open(&data).unwrap().expect("lease");
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, Toy);
    ix.sweep().unwrap();
    assert!(files_of(&dump(&data)).contains(&"d.toy".to_string()));
    assert_ne!(dump(&data), full_dump(&root, &base.join("full2")));
    ix.rehash().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full3")));
}

#[test]
fn a_read_record_never_outlives_a_later_read() {
    use std::time::SystemTime;

    let base = tmp("read_records");
    let (root, data) = (base.join("root"), base.join("data"));
    let set = |rel: &str, t: SystemTime| {
        std::fs::File::options()
            .write(true)
            .open(root.join(rel))
            .unwrap()
            .set_modified(t)
            .unwrap()
    };
    let mtime = |rel: &str| {
        std::fs::metadata(root.join(rel))
            .unwrap()
            .modified()
            .unwrap()
    };
    put(&root, "a.toy", "def a\n");
    put(&root, "b.toy", b"def b\0\n");
    put(&root, "c.toy", b"def c\0\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let (b_mtime, c_mtime) = (mtime("b.toy"), mtime("c.toy"));
    // an unchanged file recorded by a sweep, changed by an update, then its recorded content and mtime again
    let t = SystemTime::now() - Duration::from_secs(3600);
    set("a.toy", t);
    assert!(ix.sweep().unwrap().version.is_none());
    put(&root, "a.toy", "def b\n");
    ix.update(&["a.toy".to_string()]).unwrap();
    put(&root, "a.toy", "def a\n");
    set("a.toy", t);
    // a binary file an update finds deleted, then another file of its size at its mtime
    std::fs::remove_file(root.join("b.toy")).unwrap();
    ix.update(&["b.toy".to_string()]).unwrap();
    put(&root, "b.toy", "def bb\n");
    set("b.toy", b_mtime);
    // a binary file an update finds as text, then other text of its size at the binary read's mtime
    put(&root, "c.toy", "def cc\n");
    ix.update(&["c.toy".to_string()]).unwrap();
    put(&root, "c.toy", "def cd\n");
    set("c.toy", c_mtime);
    ix.sweep().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

/// A record whose path's row changed without a read of that path (here a read of another spelling) is not used.
#[cfg(windows)]
#[test]
fn a_read_record_needs_the_index_hash_it_was_made_against() {
    use std::time::SystemTime;

    let base = tmp("read_record_spelling");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def a\n");
    put(&root, "b.toy", "use a\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let t = SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(root.join("a.toy"))
        .unwrap()
        .set_modified(t)
        .unwrap();
    // the record for a.toy
    assert!(ix.sweep().unwrap().version.is_none());
    std::fs::rename(root.join("a.toy"), root.join("A.toy")).unwrap();
    // the row a.toy is removed, the record a.toy kept
    ix.update(&["A.toy".to_string()]).unwrap();
    // a rename keeps size and mtime
    std::fs::rename(root.join("A.toy"), root.join("a.toy")).unwrap();
    ix.sweep().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

/// A file written again with what it held changes nothing in the graph: no version, the same dump. Its row takes the size
/// and write time of the read that found it unchanged, so nothing after has to read it to know that.
#[test]
fn a_touched_file_gets_its_new_time_in_its_row_without_a_new_version() {
    use provemap_engine::confine::mtime_ns;
    use std::time::SystemTime;

    let base = tmp("touched_rows");
    let (root, data) = (base.join("root"), base.join("data"));
    let paths = ["a.toy", "c.toy", "latin.toy"];
    put(&root, "a.toy", "def a\nuse c\n");
    put(&root, "c.toy", "def c\nuse a\n");
    put(&root, "latin.toy", b"def d \xff\n");
    let touch = |rel: &str, ago: u64| {
        std::fs::File::options()
            .write(true)
            .open(root.join(rel))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(ago))
            .unwrap()
    };
    let on_disk = |rel: &str| mtime_ns(&std::fs::metadata(root.join(rel)).unwrap());
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let version = ix.writer().graph_version().unwrap();
    let first = dump(&data);
    // as the watcher does
    for rel in paths {
        touch(rel, 3600);
    }
    let report = ix.update(&paths.map(String::from)).unwrap();
    assert!(report.version.is_none());
    let rows = ix.writer().files().unwrap();
    for rel in paths {
        assert_eq!(rows[rel].mtime_ns, on_disk(rel), "update: {rel}");
    }
    // as `index` does
    for rel in paths {
        touch(rel, 7200);
    }
    assert!(ix.sweep().unwrap().version.is_none());
    let rows = ix.writer().files().unwrap();
    for rel in paths {
        assert_eq!(rows[rel].mtime_ns, on_disk(rel), "sweep: {rel}");
    }
    assert_eq!(ix.writer().graph_version().unwrap(), version);
    assert_eq!(dump(&data), first);
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

/// The indexed paths.
fn indexed(data: &Path) -> Vec<String> {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let mut stmt = c.prepare("SELECT path FROM files ORDER BY path")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .unwrap()
        .value
}

/// What the graph says about tracked files it may miss.
fn tracked_unknown(data: &Path) -> Option<String> {
    Reader::open(data)
        .unwrap()
        .read(store::tracked_unknown)
        .unwrap()
        .value
}

/// Git ignores nothing it tracks, so an ignore rule does not hide a tracked file; only it is walked in an ignored
/// directory, and `node_modules` stays out. What git tracks changes without any file changing.
#[test]
fn a_tracked_file_is_indexed_although_an_ignore_rule_matches_it() {
    let base = tmp("tracked");
    let (root, data) = (base.join("root"), base.join("data"));
    for (rel, text) in [
        (".gitignore", "gen/\n*.log\nnode_modules/\n"),
        ("main.toy", "use k\n"),
        ("gen/keep.toy", "def k\n"),
        ("gen/other.toy", "def k\n"),
        ("gen/deep/more.toy", "def m\n"),
        ("gen/deep/rest.toy", "def m\n"),
        ("a.log", "x\n"),
        ("b.log", "x\n"),
        ("node_modules/p/x.toy", "def p\n"),
    ] {
        put(&root, rel, text);
    }
    git(&root, &["init", "-q"]);
    put(&root, ".git/info/exclude", "main.toy\n");
    let forced = ["main.toy", "gen/keep.toy", "a.log", "node_modules/p/x.toy"];
    git(&root, &["add", ".gitignore"]);
    git(&root, &[&["add", "-f"], &forced[..]].concat());
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let tracked = [".gitignore", "a.log", "gen/keep.toy", "main.toy"];
    assert_eq!(indexed(&data), tracked);
    assert_eq!(tracked_unknown(&data), None);

    // the set changes by the index alone: the periodic sweep sees it, and so does an update that names the path
    git(&root, &["add", "-f", "gen/deep/more.toy"]);
    ix.sweep().unwrap();
    assert!(indexed(&data).contains(&"gen/deep/more.toy".to_string()));
    assert!(!indexed(&data).contains(&"gen/deep/rest.toy".to_string()));
    assert_eq!(dump(&data), full_dump(&root, &base.join("full1")));
    git(&root, &["rm", "-q", "--cached", "gen/keep.toy"]);
    ix.update(&["gen/keep.toy".to_string()]).unwrap();
    assert!(!indexed(&data).contains(&"gen/keep.toy".to_string()));
    assert_eq!(dump(&data), full_dump(&root, &base.join("full2")));
    git(&root, &["add", "-f", "gen/keep.toy"]);
    ix.update(&["gen/keep.toy".to_string()]).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full3")));
}

/// The index of a linked worktree lies in the main repository's git directory, outside the root.
#[cfg(windows)]
#[test]
fn a_linked_worktree_reads_its_own_index() {
    let base = tmp("tracked_worktree");
    let (main, root, data) = (base.join("main"), base.join("wt"), base.join("data"));
    put(&main, ".gitignore", "gen/\n");
    put(&main, "gen/t.toy", "def t\n");
    git(&main, &["init", "-q"]);
    git(&main, &["add", ".gitignore"]);
    git(&main, &["add", "-f", "gen/t.toy"]);
    git(&main, &["commit", "-q", "-m", "one"]);
    git(&main, &["worktree", "add", "-q", root.to_str().unwrap()]);
    put(&root, "gen/u.toy", "def u\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(indexed(&data), [".gitignore", "gen/t.toy"]);
    assert_eq!(tracked_unknown(&data), None);
    git(&root, &["add", "-f", "gen/u.toy"]);
    ix.sweep().unwrap();
    assert_eq!(indexed(&data), [".gitignore", "gen/t.toy", "gen/u.toy"]);
    assert_eq!(dump(&data), full_dump(&root, &base.join("full1")));
    git(&root, &["rm", "-q", "--cached", "gen/u.toy"]);
    ix.sweep().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full2")));
}

/// An update reads the index as it is then, and leaves the note to the sweep that follows.
#[test]
fn an_update_while_the_index_cannot_be_read_is_followed_by_a_sweep_that_says_so() {
    let base = tmp("tracked_unread_update");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".gitignore", "gen/\n");
    put(&root, "a.toy", "def a\n");
    put(&root, "gen/t.toy", "def t\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-f", ".gitignore", "a.toy", "gen/t.toy"]);
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();

    std::fs::write(root.join(".git/index"), "not an index").unwrap();
    put(&root, "gen/t.toy", "def u\n");
    ix.update(&["gen/t.toy".to_string()]).unwrap();
    assert_eq!(indexed(&data), [".gitignore", "a.toy"]);
    assert_eq!(tracked_unknown(&data), None);

    ix.sweep().unwrap();
    assert!(tracked_unknown(&data).expect("said").contains("git index"));
    assert_eq!(indexed(&data), [".gitignore", "a.toy"]);
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

/// A split index is not read: the rules alone admit, and the graph says so. A missing index tracks nothing.
#[test]
fn an_index_that_cannot_be_read_is_said_and_the_rules_alone_admit() {
    let base = tmp("tracked_unreadable");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".gitignore", "gen/\n");
    put(&root, "a.toy", "def a\n");
    put(&root, "gen/t.toy", "def t\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-f", ".gitignore", "a.toy", "gen/t.toy"]);
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(indexed(&data), [".gitignore", "a.toy", "gen/t.toy"]);

    git(&root, &["update-index", "--split-index"]);
    ix.sweep().unwrap();
    assert_eq!(indexed(&data), [".gitignore", "a.toy"]);
    let why = tracked_unknown(&data).expect("said");
    // the reader trips over a split index's empty names; that is not the reason and is not said
    assert!(why.contains("git index"), "{why}");
    assert!(why.contains("split or sparse index"), "{why}");
    assert!(!why.contains("separator"), "{why}");
    assert_eq!(dump(&data), full_dump(&root, &base.join("full1")));

    git(&root, &["update-index", "--no-split-index"]);
    ix.sweep().unwrap();
    assert_eq!(indexed(&data), [".gitignore", "a.toy", "gen/t.toy"]);
    assert_eq!(tracked_unknown(&data), None);

    std::fs::remove_file(root.join(".git/index")).unwrap();
    ix.sweep().unwrap();
    assert_eq!(indexed(&data), [".gitignore", "a.toy"]);
    assert_eq!(tracked_unknown(&data), None);
    assert_eq!(dump(&data), full_dump(&root, &base.join("full2")));
}

/// Every attempt queues `.git/HEAD` beside its paths, so it is in the queue while a pass runs: the graph is being
/// brought up to date, so no answer is current or complete, but no file of that name changed.
#[test]
fn an_answer_during_a_pass_is_building_and_names_no_git_head() {
    let base = tmp("answer_during_pass");
    let (root, data) = (base.join("root"), base.join("data"));
    let code = "pub fn target() {}\npub fn caller() {\n    target();\n}\n";
    put(&root, "src/lib.rs", code);
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    let root = Root::new(&root).unwrap();
    let cache = Cache::default();
    let mut reader = Reader::open(&data).unwrap();
    let mut asked = |query: &str, view| {
        let (answer, _) = read_fresh(&mut reader, &root, &[], None, Duration::ZERO, |c| {
            answer::answer(c, &root, &cache, query, view, &Freshness::default())
        })
        .unwrap();
        answer.value.text
    };
    let before = asked("target", View::Users);
    assert!(before.contains("graph 1, current\n"), "{before}");
    assert!(before.contains("\ncomplete by name\n"), "{before}");
    ix.writer().set_queue(&[".git/HEAD".to_owned()]).unwrap();
    let during = asked("target", View::Users);
    assert!(during.contains("graph 1, building\n"), "{during}");
    // nothing was left out: what keeps it from `complete` is the pass
    assert!(
        during.contains("\nNOT complete, the index is behind the files\n"),
        "{during}"
    );
    assert!(!during.contains(".git/HEAD"), "{during}");
    let outline = asked("src/lib.rs", View::Outline);
    assert!(outline.contains("graph 1, building\n"), "{outline}");
    assert!(!outline.contains(".git/HEAD"), "{outline}");
}

/// While the graph is brought up to date (after a `git checkout` every file is queued for a while) an answer must still
/// answer: what is queued is named for a few files and counted for the rest.
#[test]
fn a_queue_larger_than_the_budget_does_not_crowd_out_the_answer() {
    let base = tmp("answer_queue");
    let (root, data) = (base.join("root"), base.join("data"));
    let code = "pub fn target() {}\npub fn caller() {\n    target();\n}\n";
    put(&root, "src/lib.rs", code);
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    let queued: Vec<String> = (0..400)
        .map(|i| format!("src/generated/module_{i:03}.rs"))
        .chain([".git/HEAD".to_owned()])
        .collect();
    ix.writer().set_queue(&queued).unwrap();
    drop(ix);
    let root = Root::new(&root).unwrap();
    let cache = Cache::default();
    let mut reader = Reader::open(&data).unwrap();
    let (answer, _) = read_fresh(&mut reader, &root, &[], None, Duration::ZERO, |c| {
        answer::answer(
            c,
            &root,
            &cache,
            "target",
            View::Users,
            &Freshness::default(),
        )
    })
    .unwrap();
    let text = answer.value.text;
    assert!(text.contains("graph 1, building\n"), "{text}");
    assert!(text.chars().count() <= 4000, "{text}");
    assert!(text.contains("  caller  3  exact"), "{text}");
    assert!(!text.contains("everything below"), "{text}");
    assert!(
        text.contains(
            "\nchanged since indexed: src/generated/module_000.rs, src/generated/module_001.rs, \
             src/generated/module_002.rs, 397 more\n"
        ),
        "{text}"
    );
}
