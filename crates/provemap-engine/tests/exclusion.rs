//! The data directory's exclusion (docs/architecture.md §3; spec B10(b); design B1-B9): `.provemap` and its Windows spellings are
//! never indexed, scanned for ambient modules, classified as an update, or read by path.

mod common;

use common::{dump, indexer, put, tmp, ts_full_dump};
use provemap_engine::confine::{Refusal, Root};
#[cfg(windows)]
use provemap_engine::discover::Hidden;
use provemap_engine::discover::{Admission, Rules, discover};
use provemap_engine::fresh::read_fresh;
use provemap_engine::index::{Look, look};
use provemap_engine::store::{self, Reader};
use provemap_engine::watch::{Timing, classify, watch};
use std::path::Path;
#[cfg(windows)]
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    let ok = Command::new("pwsh")
        .args(["-NoProfile", "-Command"])
        .arg(format!(
            "New-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",
            link.display(),
            target.display()
        ))
        .status()
        .unwrap()
        .success();
    assert!(ok, "junction fixture");
}

const AMBIENT: &str = "declare module \"zzz\" { export function f(): 2; }\n";

/// A TypeScript project where "zzz" resolves to a.ts, unless some ambient declaration of "zzz" (or something
/// unknown that might hold one) is found: then tsc would bind the ambient module instead and the edge is unknown.
fn ts_project(root: &Path) {
    put(
        root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"zzz": ["./a.ts"]}}}"#,
    );
    put(root, "a.ts", "export function f(): 2 {\n    return 2;\n}\n");
    put(root, ".gitignore", "ignored/\n");
    put(
        root,
        "main.ts",
        "import { f } from 'zzz';\nexport const r = f();\n",
    );
    put(root, "ignored/keep.ts", "export const k = 1;\n");
    put(root, "node_modules/pkg/index.d.ts", "export {};\n");
}

#[test]
fn b1_the_walk_lists_nothing_of_the_data_directory() {
    let base = tmp("excl_b1");
    let root = base.join("root");
    put(&root, "a.toy", "def a\n");
    put(&root, ".provemap/x.ts", "export const x = 1;\n");
    put(&root, ".provemap/graph.db", "not a db");
    put(&root, ".provemap/.gitignore", "*\n");
    put(&root, "deep/er/.provemap/y.toy", "def y\n");
    let r = Root::new(&root).unwrap();
    let (files, skipped, hidden) = discover(&r).unwrap();
    assert_eq!(
        files.iter().map(|e| e.rel.as_str()).collect::<Vec<_>>(),
        ["a.toy"]
    );
    assert!(skipped.is_empty(), "{skipped:?}");
    assert!(hidden.is_empty(), "{hidden:?}");
}

// the junction fixture is a Windows reparse point: on Linux it leaves no link, so the test would compare equal trees
#[cfg(windows)]
#[test]
fn b2_a_data_named_link_is_skipped_before_the_link_rules() {
    for (name, spelling) in [("excl_b2_a", ".provemap"), ("excl_b2_b", "PROVEM~1")] {
        let base = tmp(name);
        let root = base.join("root");
        put(&root, "a.toy", "def a\n");
        junction(&root.join(spelling), &base.join("elsewhere"));
        let r = Root::new(&root).unwrap();
        let (files, skipped, hidden) = discover(&r).unwrap();
        assert_eq!(files.len(), 1);
        assert!(skipped.is_empty(), "{spelling}: {skipped:?}");
        // no Hidden::Link, so no walk input is recorded for it
        assert!(
            !hidden.iter().any(|(_, h)| matches!(h, Hidden::Link(_))),
            "{spelling}: {hidden:?}"
        );
        assert!(hidden.is_empty(), "{spelling}: {hidden:?}");
    }
}

/// B3 and B6: a data-named directory that holds an ambient declaration changes nothing, anywhere a scan could read it.
#[test]
fn b3_b6_ambient_declarations_in_a_data_directory_are_never_read() {
    let base = tmp("excl_b3");
    let (plain, with) = (base.join("plain"), base.join("with"));
    ts_project(&plain);
    ts_project(&with);
    put(&with, ".provemap/types.d.ts", AMBIENT);
    put(&with, ".provemap/graph.db", "x");
    put(&with, "ignored/.provemap/types.d.ts", AMBIENT);
    put(&with, "node_modules/pkg/.provemap/types.d.ts", AMBIENT);
    put(&with, "node_modules/.PROVEMAP/types.d.ts", AMBIENT);
    let want = ts_full_dump(&plain, &base.join("d1"));
    assert_eq!(ts_full_dump(&with, &base.join("d2")), want);
    // the control: the same declaration in an ordinary ignored directory does change the graph
    let control = base.join("control");
    ts_project(&control);
    put(&control, "ignored/other/types.d.ts", AMBIENT);
    assert_ne!(ts_full_dump(&control, &base.join("d3")), want);
}

#[test]
fn b3_an_ancestors_node_modules_is_scanned_without_its_data_directories() {
    let (a, b) = (tmp("excl_b3_anc_a"), tmp("excl_b3_anc_b"));
    ts_project(&a.join("proj"));
    ts_project(&b.join("proj"));
    put(&b, "node_modules/pkg/.provemap/types.d.ts", AMBIENT);
    put(&b, "node_modules/pkg/PROVEM~1/types.d.ts", AMBIENT);
    let want = ts_full_dump(&a.join("proj"), &a.join("d"));
    assert_eq!(ts_full_dump(&b.join("proj"), &b.join("d")), want);
    // the control: an ordinary directory there does count
    put(&b, "node_modules/pkg/other/types.d.ts", AMBIENT);
    assert_ne!(ts_full_dump(&b.join("proj"), &b.join("d")), want);
}

// the junction fixture is a Windows reparse point: on Linux it leaves no link, so the dumps are equal (CI run 48785289428)
#[cfg(windows)]
#[test]
fn b4_a_link_that_points_into_the_data_directory_is_not_cleared() {
    let base = tmp("excl_b4");
    let (plain, data_link, control) = (
        base.join("plain"),
        base.join("data_link"),
        base.join("control"),
    );
    for r in [&plain, &data_link, &control] {
        ts_project(r);
        put(r, "lib/dir/x.txt", "x");
        put(r, ".provemap/dir/x.txt", "x");
    }
    junction(
        &data_link.join("node_modules/lnk"),
        &data_link.join(".provemap/dir"),
    );
    junction(&control.join("node_modules/lnk"), &control.join("lib/dir"));
    let want = ts_full_dump(&plain, &base.join("d1"));
    // an ordinary in-root target is cleared; a target inside the data directory is not (the owner's O-5 "unknown")
    assert_eq!(ts_full_dump(&control, &base.join("d2")), want);
    assert_ne!(ts_full_dump(&data_link, &base.join("d3")), want);
}

#[test]
fn b5_every_spelling_is_dropped_and_the_syntax_check_runs_first() {
    // entries that can exist on disk are skipped silently by the walk
    for (name, spelling) in [("excl_b5_a", ".PROVEMAP"), ("excl_b5_b", "PROVEM~1")] {
        let root = tmp(name).join("root");
        put(&root, "a.toy", "def a\n");
        put(&root, &format!("{spelling}/x.toy"), "def x\n");
        let r = Root::new(&root).unwrap();
        let (files, skipped, hidden) = discover(&r).unwrap();
        assert_eq!(files.len(), 1, "{spelling}");
        assert!(skipped.is_empty() && hidden.is_empty(), "{spelling}");
    }
    // by path: the syntax rules come first, and nothing is read in any case
    let root = tmp("excl_b5_c").join("root");
    put(&root, "a.toy", "def a\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    assert_eq!(rules.admit(".PROVEMAP/x"), Admission::Ignored);
    assert_eq!(rules.admit("PROVEM~1/x"), Admission::Ignored);
    assert_eq!(rules.admit(".provemap/x"), Admission::Ignored);
    assert_eq!(
        rules.admit(".provemap:s/x"),
        Admission::Skipped(Refusal::StreamName)
    );
    assert_eq!(
        rules.admit(".provemap./x"),
        Admission::Skipped(Refusal::TrailingDotOrSpace)
    );
    for p in [".PROVEMAP/x", "PROVEM~1/x", ".provemap/x"] {
        assert_eq!(look(&r, &mut rules, p), Look::Ignored, "{p}");
    }
    for (p, why) in [
        (".provemap:s/x", "stream_name"),
        (".provemap./x", "trailing_dot_or_space"),
    ] {
        assert_eq!(look(&r, &mut rules, p), Look::Skipped(why), "{p}");
    }
    // and the watcher drops all of them, whatever the spelling or the form of the event path
    for p in [
        ".PROVEMAP/x",
        "PROVEM~1/x",
        ".provemap:s/x",
        ".provemap./x",
        r"PROVEM~1\x",
    ] {
        for modified in [false, true] {
            assert_eq!(
                classify(&r, &mut rules, &r.path().join(p), modified),
                None,
                "{p}"
            );
        }
    }
}

#[test]
fn b7_the_watcher_drops_the_data_directory_at_every_depth() {
    let root = tmp("excl_b7").join("root");
    put(&root, "a.toy", "def a\n");
    put(&root, "src/b.toy", "def b\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    for p in [
        ".provemap",
        "a/b/.provemap/c.ts",
        "node_modules/p/.provemap/x",
        "node_modules/.provemap",
        ".provemap/.gitignore",
        r"PROVEM~1\x",
        "src/.PROVEMAP",
        "src/.PROVEMAP/graph.db-wal",
        "nested/.git/.provemap",
    ] {
        for modified in [false, true] {
            assert_eq!(
                classify(&r, &mut rules, &r.path().join(p), modified),
                None,
                "{p} {modified}"
            );
        }
    }
    // a neighbour with a similar name is not the data directory
    assert!(classify(&r, &mut rules, &r.path().join("src/provemap.toy"), false).is_some());
    assert!(classify(&r, &mut rules, &r.path().join("src/.provemap.toy"), false).is_some());
}

/// R155-1: the exclusion must hold under any spelling of the root that the confined module accepts as the root.
#[cfg(windows)]
#[test]
fn b7b_the_watcher_drops_the_data_directory_under_a_differently_cased_root() {
    let root = tmp("excl_b7b").join("MixedRoot");
    put(&root, "a.ts", "export const a = 1;\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    let upper = std::path::PathBuf::from(r.path().to_string_lossy().to_ascii_uppercase());
    assert_ne!(upper, r.path());
    for p in [
        ".provemap/.gitignore",
        ".provemap/note.ts",
        "PROVEM~1/graph.db",
        ".provemap:s/x",
        ".provemap./x",
    ] {
        for modified in [false, true] {
            for base in [r.path(), upper.as_path()] {
                assert_eq!(
                    classify(&r, &mut rules, &base.join(p), modified),
                    None,
                    "{p} {modified} {}",
                    base.display()
                );
            }
        }
    }
    // the control: an ordinary file under the differently cased root is still the root's file
    assert!(classify(&r, &mut rules, &upper.join("a.ts"), false).is_some());
}

#[test]
fn b8_fresh_paths_and_update_by_path_never_read_the_data_directory() {
    let base = tmp("excl_b8");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def a\n");
    put(&root, ".provemap/graph.db", "bytes");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let v = ix.writer().graph_version().unwrap();
    let r = Root::new(&root).unwrap();

    let mut reader = Reader::open(&data).unwrap();
    let (_, f) = read_fresh(
        &mut reader,
        &r,
        &[".provemap/graph.db".to_string()],
        None,
        Duration::from_millis(50),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        f.skipped,
        [(".provemap/graph.db".to_string(), "ignored".to_string())]
    );
    assert!(f.pending.is_empty());

    let abs = root.join(".provemap").join("graph.db");
    let report = ix.update(&[abs.to_string_lossy().into_owned()]).unwrap();
    assert_eq!(report.version, None);
    assert!(report.changed.is_empty());
    assert_eq!(ix.writer().graph_version().unwrap(), v);
}

/// B9 (the in-repository writer itself is pull request C): a writer whose database lives in `<root>/.provemap`, an indexer
/// and the watcher. Their own writes must never start another update.
#[test]
fn b9_a_writer_inside_the_data_directory_does_not_feed_itself() {
    let base = tmp("excl_b9");
    let root = base.join("root");
    let data = root.join(".provemap");
    put(&root, "a.toy", "def a\nuse b\n");
    put(&root, "b.toy", "def b\n");
    let mut ix = indexer(&root, &data);
    assert!(ix.sweep().unwrap().version.is_some());
    let first = ix.writer().graph_version().unwrap();
    for _ in 0..20 {
        let report = ix.sweep().unwrap();
        assert_eq!((report.version, report.changed.len()), (None, 0));
    }
    assert_eq!(ix.writer().graph_version().unwrap(), first);
    drop(ix);

    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    let h = std::thread::spawn(move || {
        let writer = provemap_engine::store::Writer::open(&d2).unwrap().unwrap();
        let mut ix = provemap_engine::index::Indexer::new(
            Root::new(&r2).unwrap(),
            writer,
            provemap_engine::toy::Toy,
        );
        watch(&mut ix, &timing, &s2)
    });
    // wait for the startup build, then let the writer's own files settle and write into the directory ourselves
    let t0 = std::time::Instant::now();
    let version = |data: &Path| {
        Reader::open(data)
            .and_then(|mut r| r.read(store::completion))
            .map(|a| a.graph_version)
    };
    while version(&data).unwrap_or(0) == 0 {
        assert!(t0.elapsed() < Duration::from_secs(20), "no startup build");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    let settled = version(&data).unwrap();
    put(&root, ".provemap/note.toy", "def q\n");
    put(&root, ".provemap/more/x.toy", "def r\n");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(
        version(&data).unwrap(),
        settled,
        "the watcher saw its own writes"
    );
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
    // and nothing of the directory is in the graph
    let d = dump(&data);
    assert!(!d.contains("note.toy") && !d.contains("graph.db"), "{d}");
}

/// A build directory is skipped for what git says, or, outside a work tree, only beside the file that makes it one.
#[test]
fn build_directories_are_skipped_by_git_rules_or_by_evidence() {
    let files = [
        "src/bin/tool.toy",
        "build/b.toy",
        "dist/d.toy",
        "plain/target/p.toy",
        "crate/target/t.toy",
        "app/bin/a.toy",
        "app/obj/o.toy",
        "node_modules/m.toy",
        "lib/target/l.toy",
        "proj/bin/p.toy",
    ];
    for (name, git, expected) in [
        (
            "excl_git",
            true,
            vec![
                "app/bin/a.toy",
                "app/obj/o.toy",
                "build/b.toy",
                "crate/target/t.toy",
                "lib/target/l.toy",
                "plain/target/p.toy",
                "proj/bin/p.toy",
                "src/bin/tool.toy",
            ],
        ),
        (
            "excl_evidence",
            false,
            vec![
                "build/b.toy",
                "lib/target/l.toy",
                "plain/target/p.toy",
                "proj/bin/p.toy",
                "src/bin/tool.toy",
            ],
        ),
    ] {
        let root = tmp(name).join("root");
        for f in files {
            put(&root, f, "def a\n");
        }
        put(&root, "crate/Cargo.toml", "");
        put(&root, "app/App.CSPROJ", "");
        // a directory with the name of a manifest or project file is no evidence
        put(&root, "lib/Cargo.toml/keep", "");
        put(&root, "proj/d.CSPROJ/keep", "");
        put(&root, ".gitignore", "dist/\n");
        if git {
            put(&root, ".git/HEAD", "ref: refs/heads/main\n");
        }
        let r = Root::new(&root).unwrap();
        let walked: Vec<_> = discover(&r)
            .unwrap()
            .0
            .into_iter()
            .map(|e| e.rel)
            .filter(|p| p.ends_with(".toy"))
            .collect();
        assert_eq!(walked, expected, "{name}");
        // the check of a single path agrees with the walk
        let mut rules = Rules::new(&r);
        for f in files {
            assert_eq!(
                rules.admit(f) == Admission::Admitted,
                expected.contains(&f),
                "{name}: {f}"
            );
        }
    }
}

#[test]
fn evidence_that_appears_goes_or_is_renamed_updates_like_a_full_build() {
    let base = tmp("excl_evidence_update");
    let root = base.join("root");
    put(&root, "target/t.toy", "def t\n");
    put(&root, "bin/b.toy", "def b\n");
    put(&root, "a.toy", "use t\nuse b\n");
    let mut ix = indexer(&root, &base.join("data"));
    ix.sweep().unwrap();
    let steps: [(&[&str], &dyn Fn()); 4] = [
        (&["Cargo.toml"], &|| put(&root, "Cargo.toml", "")),
        (&["Cargo.toml", "Cargo.old"], &|| {
            std::fs::rename(root.join("Cargo.toml"), root.join("Cargo.old")).unwrap()
        }),
        (&["x.csproj"], &|| put(&root, "x.csproj", "")),
        (&["x.csproj"], &|| {
            std::fs::remove_file(root.join("x.csproj")).unwrap()
        }),
    ];
    for (i, (paths, change)) in steps.into_iter().enumerate() {
        change();
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        ix.update(&paths).unwrap();
        assert_eq!(
            dump(&base.join("data")),
            common::full_dump(&root, &base.join(format!("full{i}"))),
            "step {i}"
        );
    }
}
