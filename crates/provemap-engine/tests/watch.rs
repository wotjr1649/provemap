//! Change detection (architecture §4; plan step P2): debounce, the event filter, the watcher, overflow and periodic
//! sweeps, and the latency spike.

mod common;

use common::{
    dump, full_dump, indexer, put, raw_dump, rewrite_keeping_stats, tmp, ts_full_dump, ts_indexer,
};
use provemap_engine::confine::Root;
use provemap_engine::discover::Rules;
use provemap_engine::store::{self, Completion, Reader, StoreError};
use provemap_engine::watch::{Pending, Signal, Timing, classify, run, watch};
use rusqlite::{Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[test]
fn debounce_waits_for_quiet_and_caps_the_delay() {
    let t = Timing::default();
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    let mut p = Pending::default();
    assert!(p.is_empty() && p.due(&t).is_none());
    // a few paths: the quick wait
    p.add(Signal::Path("a.toy".into()), t0);
    assert_eq!(p.due(&t), Some(t0 + ms(50)));
    p.add(Signal::Path("b.toy".into()), t0 + ms(40));
    assert_eq!(p.due(&t), Some(t0 + ms(90)));
    // `few` paths still take the quick wait; a ninth takes the full one
    for i in 0..6 {
        p.add(Signal::Path(format!("c{i}.toy")), t0 + ms(80));
    }
    assert_eq!(p.paths.len(), 8);
    assert_eq!(p.due(&t), Some(t0 + ms(130)));
    p.add(Signal::Path("c6.toy".into()), t0 + ms(80));
    assert_eq!(p.paths.len(), 9);
    assert_eq!(p.due(&t), Some(t0 + ms(380)));
    // events that keep coming never let it go quiet; the first event bounds the wait
    p.add(Signal::Path("a.toy".into()), t0 + ms(900));
    assert_eq!(p.due(&t), Some(t0 + ms(1000)));
    assert_eq!(p.paths.len(), 9);
    // one path with a sweep, packages or HEAD pending: the full wait
    for s in [Signal::Sweep, Signal::Packages, Signal::Head] {
        let mut q = Pending::default();
        q.add(Signal::Path("a.toy".into()), t0);
        q.add(s, t0);
        assert_eq!(q.due(&t), Some(t0 + ms(300)));
    }
}

#[test]
fn outside_a_work_tree_an_ignored_evidence_file_still_arms_the_timer() {
    let root = tmp("watch_evidence").join("root");
    put(&root, ".gitignore", "Cargo.toml\n*.csproj\n");
    put(&root, "Cargo.toml", "");
    put(&root, "app.csproj", "");
    let r = Root::new(&root).unwrap();
    for (git, expected) in [(false, true), (true, false)] {
        if git {
            put(&root, ".git/HEAD", "ref: refs/heads/main\n");
        }
        let mut rules = Rules::new(&r);
        for name in ["Cargo.toml", "app.csproj"] {
            let signal = classify(&r, &mut rules, &r.path().join(name), false);
            let path = expected.then(|| Signal::Path(name.to_string()));
            assert_eq!(signal, path, "{name}, work tree {git}");
        }
    }
}

#[test]
fn ignored_paths_and_git_churn_are_dropped_before_they_arm_the_timer() {
    let base = tmp("watch_classify");
    let root = base.join("root");
    put(&root, ".gitignore", "logs/\n*.log\n");
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "nested/.git/HEAD", "ref: refs/heads/main\n");
    put(&root, "a.toy", "def a\n");
    put(&root, "logs/x.toy", "def a\n");
    put(&root, "src/y.toy", "def a\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    let mut c = |rel: &str| classify(&r, &mut rules, &r.path().join(rel), false);
    let path = |p: &str| Some(Signal::Path(p.to_string()));
    assert_eq!(c("logs/x.toy"), None);
    assert_eq!(c("debug.log"), None);
    // a package may declare ambient modules: a change under node_modules sweeps, except in its dot-directories
    assert_eq!(c("node_modules/m/index.js"), Some(Signal::Packages));
    assert_eq!(c("node_modules"), Some(Signal::Packages));
    assert_eq!(c("node_modules/.cache/x"), None);
    assert_eq!(
        c("node_modules/.pnpm/m@1/node_modules/m/index.d.ts"),
        Some(Signal::Packages)
    );
    assert_eq!(c("nested/n.toy"), None);
    // an ignored TypeScript file, or an ignored directory appearing or going, may declare an ambient module (§7)
    assert_eq!(c("logs/types.d.ts"), Some(Signal::Packages));
    assert_eq!(c("nested/n.ts"), Some(Signal::Packages));
    // directories are decided as directories: `logs/` ignores the directory itself (review 1 of PR #7)
    assert_eq!(c("logs"), Some(Signal::Packages));
    assert_eq!(c("nested"), Some(Signal::Packages));
    assert_eq!(c("src"), path("src"));
    assert_eq!(c(".git/objects/ab/cdef"), None);
    assert_eq!(c(".git/index"), None);
    assert_eq!(c(".git/HEAD"), Some(Signal::Head));
    assert_eq!(c(".git/info/exclude"), Some(Signal::Sweep));
    assert_eq!(c(".git"), Some(Signal::Sweep));
    // these change what discovery admits, so the update decides (and sweeps)
    assert_eq!(c("nested/.git"), path("nested/.git"));
    assert_eq!(c("nested/.git/HEAD"), path("nested/.git/HEAD"));
    assert_eq!(c("logs/.gitignore"), path("logs/.gitignore"));
    assert_eq!(c("GITIGN~1"), path("GITIGN~1"));
    assert_eq!(c("a.toy"), path("a.toy"));
    assert_eq!(c("new/b.toy"), path("new/b.toy"));
    if cfg!(windows) {
        assert_eq!(c(".GIT/head"), Some(Signal::Head));
    }
    // the root itself (renamed or deleted)
    assert_eq!(
        classify(&r, &mut rules, r.path(), false),
        Some(Signal::Sweep)
    );
    // a directory's modification only says an entry inside changed, which has its own event
    assert_eq!(classify(&r, &mut rules, &r.path().join("src"), true), None);
    assert_eq!(
        classify(&r, &mut rules, &r.path().join("a.toy"), true),
        Some(Signal::Path("a.toy".into()))
    );
}

/// Windows may report a directory as modified when an entry in it changes, depending on the volume: a file created
/// beside the root would then sweep the repository.
#[test]
fn a_modification_of_the_root_or_above_it_asks_for_nothing() {
    let root = tmp("watch_classify_above").join("parent/root");
    put(&root, "a.toy", "def a\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    let mut c = |path: &Path, modified| classify(&r, &mut rules, path, modified);
    let parent = r.path().parent().unwrap();
    for directory in [r.path(), parent, parent.parent().unwrap()] {
        assert_eq!(c(directory, true), None, "{directory:?}");
        // the directory itself renamed or removed
        assert_eq!(c(directory, false), Some(Signal::Sweep), "{directory:?}");
    }
    // an entry that matters has an event of its own
    assert_eq!(c(&parent.join("beside.toy"), false), None);
    for modified in [false, true] {
        let packages = c(&parent.join("node_modules"), modified);
        assert_eq!(packages, Some(Signal::Packages), "modified {modified}");
    }
}

/// A name that is not UTF-8.
fn not_utf8() -> std::ffi::OsString {
    #[cfg(windows)]
    return std::os::windows::ffi::OsStringExt::from_wide(&[0x61, 0xD800]);
    #[cfg(not(windows))]
    return std::os::unix::ffi::OsStringExt::from_vec(vec![0x61, 0xFF]);
}

/// No update can name such a file, but a full build lists it as skipped and what it may declare as unknown.
#[test]
fn a_name_below_the_root_that_is_refused_sweeps_unless_its_place_is_ignored() {
    let root = tmp("watch_classify_refused").join("root");
    put(&root, ".gitignore", "logs/\n");
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "src/a.toy", "def a\n");
    put(&root, "logs/x.toy", "def a\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    let mut c = |names: &[&std::ffi::OsStr], modified| {
        let path = names.iter().fold(r.path().to_path_buf(), |p, n| p.join(n));
        classify(&r, &mut rules, &path, modified)
    };
    let bad = not_utf8();
    let swept: &[&[&std::ffi::OsStr]] = &[
        &["aux.ts".as_ref()],
        &["src".as_ref(), "con".as_ref()],
        &["src".as_ref(), "trailing.".as_ref()],
        &["aux".as_ref(), "a.toy".as_ref()],
        &[&bad],
        &["src".as_ref(), &bad, "a.toy".as_ref()],
        &["node_modules".as_ref(), "m".as_ref(), "aux.js".as_ref()],
        // as for any TypeScript file there, which may declare an ambient module
        &["logs".as_ref(), "aux.ts".as_ref()],
    ];
    let dropped: &[&[&std::ffi::OsStr]] = &[
        &[".git".as_ref(), "aux".as_ref()],
        &[".git".as_ref(), "aux.ts".as_ref()],
        &[".git".as_ref(), "objects".as_ref(), &bad],
        &["src".as_ref(), ".git".as_ref(), "aux".as_ref()],
        &[".provemap".as_ref(), "aux".as_ref()],
        &[".provemap".as_ref(), &bad],
        &["node_modules".as_ref(), ".cache".as_ref(), "aux".as_ref()],
        &["logs".as_ref(), "aux.txt".as_ref()],
        &["logs".as_ref(), &bad],
    ];
    for modified in [false, true] {
        for names in swept {
            let signal = c(names, modified);
            assert_eq!(signal, Some(Signal::Packages), "{names:?}, {modified}");
        }
        for names in dropped {
            assert_eq!(c(names, modified), None, "{names:?}, {modified}");
        }
    }
}

/// One name below `dir` that holds the separator its system takes for part of a name: `\` on Linux, and on Windows
/// `/` in a verbatim path.
fn one_name(dir: &Path, name: &str) -> std::path::PathBuf {
    let path: std::path::PathBuf = if cfg!(windows) {
        let dir = dir.display().to_string();
        let verbatim = if dir.starts_with(r"\\?\") {
            ""
        } else {
            r"\\?\"
        };
        format!(r"{verbatim}{dir}\{name}").into()
    } else {
        dir.join(name.replace('/', r"\"))
    };
    assert_eq!(path.components().count(), dir.components().count() + 1);
    path
}

/// The exclusions read either separator, so that a spelling Windows would resolve into an excluded place is excluded
/// on Linux too, where it is one refused name.
#[test]
fn a_separator_inside_a_refused_name_does_not_hide_an_excluded_place() {
    let root = tmp("watch_classify_separator").join("root");
    put(&root, ".gitignore", "logs/\n");
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "logs/x.toy", "def a\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    let mut c =
        |name: &str, modified| classify(&r, &mut rules, &one_name(r.path(), name), modified);
    for modified in [false, true] {
        for name in [
            "PROVEM~1/x",
            "src/.PROVEMAP",
            ".git/aux",
            "src/.git/x",
            "node_modules/.cache/x",
            "logs/aux.txt",
            "logs/plain.txt",
        ] {
            assert_eq!(c(name, modified), None, "{name}, {modified}");
        }
        // a full build lists each as skipped, so what no exclusion covers still sweeps
        for name in ["src/a.ts", "node_modules/m/a.js", "logs/a.ts"] {
            let signal = c(name, modified);
            assert_eq!(signal, Some(Signal::Packages), "{name}, {modified}");
        }
    }
}

#[test]
fn a_node_modules_that_holds_the_root_is_read_like_any_above_it() {
    let base = tmp("watch_classify_within");
    let root = base.join("node_modules/@scope/pkg");
    put(&root, "a.toy", "def a\n");
    let r = Root::new(&root).unwrap();
    let mut rules = Rules::new(&r);
    let scope = r.path().parent().unwrap();
    let packages = scope.parent().unwrap();
    let mut c = |path: &Path, modified| classify(&r, &mut rules, path, modified);
    for modified in [false, true] {
        for path in [
            packages.to_path_buf(),
            packages.join("lib"),
            packages.join("lib/index.d.ts"),
            scope.to_path_buf(),
            scope.join("sibling"),
        ] {
            assert_eq!(c(&path, modified), Some(Signal::Packages), "{path:?}");
        }
        assert_eq!(c(&packages.join(".cache/x"), modified), None);
        // another provemap's writes beside the root: no scan reads them, and two such roots would wake each other
        assert_eq!(c(&scope.join("sibling/.provemap/graph.db"), modified), None);
    }
    // above it, as above any root
    let above = packages.parent().unwrap();
    assert_eq!(c(above, true), None);
    assert_eq!(c(above, false), Some(Signal::Sweep));
    assert_eq!(c(&above.join("beside.toy"), false), None);
}

/// Real events: a full build knows nothing of what a refused TypeScript file declares, so the link below stops being
/// proven as soon as one is there.
#[test]
#[cfg(windows)]
fn the_watcher_sweeps_for_a_refused_name() {
    let base = tmp("watch_refused_name");
    let (root, data) = (base.join("root"), base.join("data"));
    put_importer(&root);
    // no periodic sweep: only events may bring the changes in
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| watch(&mut ts_indexer(&r2, &d2), &timing, stop));
    // `wait_for` needs a published graph, so the startup build comes first
    wait_built(&data);
    let proven = ts_full_dump(&root, &base.join("full"));
    wait_for(&data, &proven, Duration::from_secs(20));
    // the verbatim form names the file whatever Windows makes of `aux`
    let refused = root.canonicalize().unwrap().join("aux.ts");
    std::fs::write(&refused, "export {};\n").unwrap();
    let want = ts_full_dump(&root, &base.join("full"));
    assert_ne!(
        want, proven,
        "a refused file that may declare anything counts"
    );
    wait_for(&data, &want, Duration::from_secs(10));
    std::fs::remove_file(&refused).unwrap();
    wait_for(&data, &proven, Duration::from_secs(10));
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// A root inside a `node_modules`: the other packages there are packages of an ancestor (architecture §3).
#[test]
fn the_watcher_reads_the_packages_beside_a_root_inside_node_modules() {
    let base = tmp("watch_within_packages");
    let (parent, data) = (base.join("parent"), base.join("data"));
    let root = parent.join("node_modules/root");
    put_importer(&root);
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| watch(&mut ts_indexer(&r2, &d2), &timing, stop));
    // `wait_for` needs a published graph, so the startup build comes first
    wait_built(&data);
    let proven = ts_full_dump(&root, &base.join("full"));
    wait_for(&data, &proven, Duration::from_secs(20));
    let decl = "node_modules/lib/index.d.ts";
    let step = |f: &dyn Fn()| {
        f();
        let want = ts_full_dump(&root, &base.join("full"));
        wait_for(&data, &want, Duration::from_secs(10));
        want
    };
    let graph = step(&|| put(&parent, decl, "declare module 'x';\n"));
    assert_ne!(
        graph, proven,
        "a colliding declaration beside the root counts"
    );
    // inside the package, which only a recursive watch reports
    let graph = step(&|| put(&parent, decl, "export {};\ndeclare module 'x' {}\n"));
    assert_eq!(graph, proven);
    let graph = step(&|| put(&parent, decl, "declare module 'x';\n"));
    assert_ne!(graph, proven);
    let graph = step(&|| std::fs::remove_dir_all(parent.join("node_modules/lib")).unwrap());
    assert_eq!(graph, proven);
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// A call through a `paths` alias, proven while nothing declares a module of that name.
fn put_importer(root: &Path) {
    put(
        root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(root, "a.ts", "export function f() {}\n");
    put(root, "main.ts", "import { f } from 'x';\nf();\n");
}

/// Real events, with watches above the root as the watcher sets them: what happens beside the root sweeps nothing.
/// Where the volume reports no modification of a directory, this holds without the rule too: the tests of `classify`
/// above guard it on every volume.
#[test]
fn a_change_beside_the_root_starts_no_sweep() {
    use notify::{Event, RecursiveMode, Watcher};
    let base = tmp("watch_beside");
    let (parent, data) = (base.join("parent"), base.join("data"));
    let root = parent.join("root");
    put(&root, "a.toy", "def a\n");
    put(&root, "canary.toy", "def old\n");
    let (send, events) = std::sync::mpsc::channel();
    // the canary's events are dropped: only a sweep can bring its change in
    let mut watcher = notify::recommended_watcher(move |e: notify::Result<Event>| {
        let canary = |p: &std::path::PathBuf| p.ends_with("canary.toy");
        if !e.as_ref().is_ok_and(|e| e.paths.iter().any(canary)) {
            let _ = send.send(e);
        }
    })
    .unwrap();
    watcher.watch(&root, RecursiveMode::Recursive).unwrap();
    for above in [&parent, &base] {
        watcher.watch(above, RecursiveMode::NonRecursive).unwrap();
    }
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| run(&mut indexer(&r2, &d2), &events, &timing, stop));
    wait_built(&data);
    put(&root, "canary.toy", "def changed\n");
    put(&parent, "beside.txt", "x");
    put(&parent, "other/x.txt", "x");
    std::fs::rename(parent.join("beside.txt"), parent.join("renamed.txt")).unwrap();
    std::fs::remove_file(parent.join("renamed.txt")).unwrap();
    // longer than the longest a change waits for its commit
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!is_stored(&root, &data, "canary.toy"), "a sweep ran");
    put(&root, "b.toy", "def b\n");
    await_stored(&root, &data, "b.toy");
    assert!(!is_stored(&root, &data, "canary.toy"), "a sweep ran");
    // what does sweep shows the canary: packages above the root
    put(&parent, "node_modules/lib/index.js", "");
    await_stored(&root, &data, "canary.toy");
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

type Change = fn(&Path);

/// Whether the graph holds the content that `rel` has on disk now; no row and no file match each other.
fn is_stored(root: &Path, data: &Path, rel: &str) -> bool {
    let on_disk = std::fs::read(root.join(rel))
        .ok()
        .map(|b| provemap_engine::index::hash(&b));
    let sql = "SELECT hash FROM files WHERE path = ?1";
    let stored: Option<String> = Reader::open(data)
        .unwrap()
        .read(|c| Ok(c.query_row(sql, [rel], |r| r.get(0)).optional()?))
        .unwrap()
        .value;
    stored == on_disk
}

fn await_stored(root: &Path, data: &Path, rel: &str) {
    let start = Instant::now();
    while !is_stored(root, data, rel) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{rel}: never committed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What inotify reports for a save through a temporary file renamed over the original, in notify's kinds, and for the
/// reads that the indexer's own work then makes. Fed by hand, so that every system runs it.
#[test]
fn the_events_of_a_linux_save_by_rename_update_only_what_was_written() {
    use notify::event::{AccessKind, AccessMode, CreateKind, DataChange, ModifyKind, RenameMode};
    use notify::{Event, EventKind};
    let base = tmp("watch_linux_events");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    for name in ["a", "b", "c", "d"] {
        put(&root, &format!("{name}.toy"), "def x\n");
    }
    let mut ix = indexer(&root, &data);
    let dir = ix.root().path().to_path_buf();
    let (send, events) = std::sync::mpsc::channel();
    // no periodic sweep: only events may bring the changes in
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (stop, h) = spawn(move |stop| run(&mut ix, &events, &timing, stop));
    wait_built(&data);
    let report = |kind: EventKind, paths: &[&str]| {
        let event = paths.iter().fold(Event::new(kind), |event, p| {
            event.add_path(if p.is_empty() {
                dir.clone()
            } else {
                dir.join(p)
            })
        });
        send.send(Ok(event)).unwrap();
    };
    let open = EventKind::Access(AccessKind::Open(AccessMode::Any));
    let written = EventKind::Access(AccessKind::Close(AccessMode::Write));
    let renamed = |mode| EventKind::Modify(ModifyKind::Name(mode));
    // the root, a directory and a file of git, and a file, each opened to be read
    let reads = || {
        for p in ["", ".git", ".git/HEAD", "d.toy"] {
            report(open, &[p]);
        }
    };
    // changed and never reported as written: `b.toy` not at all, `d.toy` only as opened
    put(&root, "b.toy", "def y\n");
    put(&root, "d.toy", "def y\n");
    reads();
    replace(&root, "a.toy", "def y\n");
    let temporary = "a.toy.pmtmp";
    report(EventKind::Create(CreateKind::File), &[temporary]);
    report(open, &[temporary]);
    let data_change = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    report(data_change, &[temporary]);
    report(written, &[temporary]);
    report(renamed(RenameMode::From), &[temporary]);
    report(renamed(RenameMode::To), &["a.toy"]);
    report(renamed(RenameMode::Both), &[temporary, "a.toy"]);
    await_stored(&root, &data, "a.toy");
    // the reads of that commit, and behind them a save that only its close reports, as after a write through a mapping
    reads();
    put(&root, "c.toy", "def y\n");
    report(written, &["c.toy"]);
    await_stored(&root, &data, "c.toy");
    for unreported in ["b.toy", "d.toy"] {
        assert!(!is_stored(&root, &data, unreported), "{unreported}: read");
    }
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// Feeds `run` a removal hint for `a.toy` after `change` made it, with `b.toy` changed and never reported: only a sweep
/// sees `b.toy`. Waits for the commit that shows the state of `awaited`, and returns whether `b.toy` is still as it was
/// then and how long it took.
fn removal_hint(case: &str, timing: Timing, awaited: &str, change: Change) -> (bool, Duration) {
    let base = tmp(case);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "def y\n");
    let mut ix = indexer(&root, &data);
    // watcher events carry the root's final spelling, not TEMP's
    let hinted = ix.root().path().join("a.toy");
    let (send, events) = std::sync::mpsc::channel();
    let (stop, h) = spawn(move |stop| run(&mut ix, &events, &timing, stop));
    wait_built(&data);
    change(&root);
    put(&root, "b.toy", "def y2\n");
    let sent = Instant::now();
    let hint = notify::Event::new(notify::EventKind::Remove(notify::event::RemoveKind::Any));
    send.send(Ok(hint.add_path(hinted))).unwrap();
    await_stored(&root, &data, awaited);
    let took = sent.elapsed();
    let untouched = !is_stored(&root, &data, "b.toy");
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
    (untouched, took)
}

#[test]
fn a_removal_hint_for_a_file_that_is_back_updates_that_path_only() {
    // a sweep would have to wait this long
    let timing = Timing {
        quiet: Duration::from_secs(10),
        max_delay: Duration::from_secs(20),
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (untouched, took) = removal_hint("watch_removed_back", timing, "a.toy", |root| {
        std::fs::write(root.join("a.toy.pmtmp"), "def x2\n").unwrap();
        std::fs::rename(root.join("a.toy.pmtmp"), root.join("a.toy")).unwrap();
    });
    assert!(untouched, "a sweep ran");
    assert!(took < Duration::from_secs(5), "{took:?}");
}

#[test]
fn a_removal_hint_for_a_file_that_is_not_back_sweeps_after_the_quiet_wait() {
    let timing = Timing {
        quiet: Duration::from_secs(1),
        max_delay: Duration::from_secs(2),
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let cases: [(&str, Change); 3] = [
        ("watch_removed_gone", |root| {
            std::fs::remove_file(root.join("a.toy")).unwrap()
        }),
        ("watch_removed_directory", |root| {
            std::fs::remove_file(root.join("a.toy")).unwrap();
            std::fs::create_dir(root.join("a.toy")).unwrap();
        }),
        // another file to every other platform, and another spelling of the file here
        ("watch_removed_case", |root| {
            std::fs::rename(root.join("a.toy"), root.join("A.toy")).unwrap()
        }),
    ];
    for (case, change) in cases {
        let (untouched, took) = removal_hint(case, timing, "b.toy", change);
        assert!(!untouched, "{case}: no sweep");
        assert!(took >= timing.quiet, "{case}: {took:?}");
    }
}

/// A save through a temporary file renamed over the original.
fn replace(root: &Path, rel: &str, text: &str) {
    let tmp = root.join(format!("{rel}.pmtmp"));
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, root.join(rel)).unwrap();
}

#[test]
fn saves_by_rename_keep_the_graph_equal_to_a_full_build() {
    // in a work tree and outside one, where a manifest decides which directories are build output
    for work_tree in [true, false] {
        let base = tmp(&format!("watch_rename_saves_{work_tree}"));
        let (root, data) = (base.join("root"), base.join("data"));
        if work_tree {
            put(&root, ".git/HEAD", "ref: refs/heads/main\n");
        }
        for (path, text) in [
            (".gitignore", "logs/\n"),
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("package.json", r#"{"name":"p"}"#),
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"lib":["./a.ts"]}}}"#,
            ),
            ("canary.ts", "export const canary = 1;\n"),
            ("a.ts", "export function f() {}\n"),
            ("b.ts", "export function f() {}\nexport function g() {}\n"),
            ("c.ts", "export function f() {}\nexport function h() {}\n"),
            (
                "types.d.ts",
                "declare module 'amb' { export function amb(): void; }\n",
            ),
            (
                "main.ts",
                "import { f } from 'lib';\nimport { amb } from 'amb';\nimport { g } from './b';\nf();\namb();\ng();\n",
            ),
        ] {
            put(&root, path, text);
        }
        let mut ix = ts_indexer(&root, &data);
        // the events of the root alone: the watcher's ancestor watches sweep when another test writes beside the root
        // none of `canary.ts`, so that only a sweep sees it, and none of `.git`, whose own late directory notification
        // asks for a sweep
        let (send, events) = std::sync::mpsc::channel();
        // what the watcher reported since the step began, for a failure on a system that is not at hand
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let unwanted = |p: &PathBuf| p.ends_with("canary.ts") || p.ends_with(".git");
                if !matches!(&event, Ok(e) if e.paths.iter().any(unwanted)) {
                    if let Ok(e) = &event {
                        let report = format!("{:?} {:?}", e.kind, e.paths);
                        record.lock().unwrap().push(report);
                    }
                    let _ = send.send(event);
                }
            })
            .unwrap();
        notify::Watcher::watch(
            &mut watcher,
            ix.root().path(),
            notify::RecursiveMode::Recursive,
        )
        .unwrap();
        // no periodic sweep: only events may bring the changes in
        let timing = Timing {
            sweep_every: Duration::from_secs(3600),
            ..Timing::default()
        };
        let (stop, h) = spawn(move |stop| run(&mut ix, &events, &timing, stop));
        wait_built(&data);
        let stored_canary = || -> String {
            let mut reader = Reader::open(&data).unwrap();
            reader
                .read(|c| {
                    let sql = "SELECT hash FROM files WHERE path = 'canary.ts'";
                    Ok(c.query_row(sql, [], |r| r.get(0))?)
                })
                .unwrap()
                .value
        };
        let without_canary = |dump: String| -> Vec<String> {
            let lines = dump.lines().filter(|l| !l.contains("canary"));
            lines.map(str::to_owned).collect()
        };
        let changes = std::cell::Cell::new(1);
        // `sweeps`: whether the change takes a sweep; without one the path update alone must give the full build
        let step = |what: &str, sweeps: bool, f: &dyn Fn()| {
            changes.set(changes.get() + 1);
            let canary = format!("export const canary = {};\n", changes.get());
            put(&root, "canary.ts", &canary);
            seen.lock().unwrap().clear();
            f();
            let want = without_canary(ts_full_dump(&root, &base.join("full")));
            let start = Instant::now();
            // the raw dump while the queue is not yet drained
            while without_canary(raw_dump(&data)) != want {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "{what}: {}",
                    raw_dump(&data)
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            let took = start.elapsed();
            // past every wait of the debounce, so that nothing is left pending
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(without_canary(dump(&data)), want, "{what}");
            let swept = stored_canary() == provemap_engine::index::hash(canary.as_bytes());
            assert_eq!(
                swept,
                sweeps,
                "{what}, work tree {work_tree}: a sweep; events: {:#?}",
                seen.lock().unwrap()
            );
            eprintln!("{what}, work tree {work_tree}: {took:?}");
        };
        step("a source file", false, &|| {
            replace(&root, "a.ts", "export function f(n: number) {}\n")
        });
        step("an ambient module", false, &|| {
            replace(
                &root,
                "types.d.ts",
                "declare module 'other' { export function amb(): void; }\n",
            )
        });
        step("tsconfig.json", false, &|| {
            replace(
                &root,
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"lib":["./c.ts"]}}}"#,
            )
        });
        step("package.json", false, &|| {
            replace(&root, "package.json", r#"{"name":"p","type":"module"}"#)
        });
        // outside a work tree an update of build evidence sweeps by its own rule
        step("Cargo.toml", !work_tree, &|| {
            replace(&root, "Cargo.toml", "[package]\nname = \"q\"\n")
        });
        step("twice within the wait", false, &|| {
            replace(&root, "c.ts", "export function f() {}\n");
            replace(
                &root,
                "c.ts",
                "export function f() {}\nexport function i() {}\n",
            );
        });
        // where names differ by case it is another file beside the old one, and nothing has gone
        step("another case of the name", cfg!(windows), &|| {
            std::fs::write(root.join("new.pmtmp"), "export function f() {}\n").unwrap();
            std::fs::rename(root.join("new.pmtmp"), root.join("A.ts")).unwrap();
        });
        step("one indexed file over another", false, &|| {
            std::fs::rename(root.join("c.ts"), root.join("b.ts")).unwrap()
        });
        step("five files", false, &|| {
            for i in 0..5 {
                put(&root, &format!("n{i}.ts"), "export const n = 1;\n");
            }
            for name in ["main.ts", "b.ts", "types.d.ts"] {
                let text = std::fs::read_to_string(root.join(name)).unwrap();
                replace(&root, name, &format!("{text}\n"));
            }
        });
        step(".gitignore", true, &|| {
            replace(&root, ".gitignore", "n0.ts\n")
        });
        step("a directory in its place", true, &|| {
            std::fs::remove_file(root.join("b.ts")).unwrap();
            put(&root, "b.ts/index.ts", "export function g() {}\n");
        });
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap().unwrap();
        drop(watcher);
    }
}

/// Runs a closure's indexing loop on a thread until \`stop\` is set.
fn spawn(
    f: impl FnOnce(&AtomicBool) -> Result<(), StoreError> + Send + 'static,
) -> (Arc<AtomicBool>, JoinHandle<Result<(), StoreError>>) {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    (stop, std::thread::spawn(move || f(&s)))
}

fn ready_after_work(mut completion: Completion) -> store::Result<bool> {
    let scheduled = !completion.queued.is_empty();
    completion.queued.clear();
    completion.require_ready()?;
    Ok(!scheduled)
}

fn reflected_hashes(conn: &Connection, paths: &[String], hashes: &[String]) -> store::Result<bool> {
    assert_eq!(paths.len(), hashes.len());
    if !ready_after_work(store::completion(conn)?)? {
        return Ok(false);
    }
    let mut query = conn.prepare_cached("SELECT hash FROM files WHERE path = ?1")?;
    for (path, hash) in paths.iter().zip(hashes) {
        let found: Option<String> = query.query_row([path], |r| r.get(0)).optional()?;
        if found.as_ref() != Some(hash) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Waits until the index dump equals `want`; returns how long that took.
fn wait_for(data: &Path, want: &str, limit: Duration) -> Duration {
    wait_for_graph(data, want, limit, ready_after_work)
}

fn wait_for_graph(
    data: &Path,
    want: &str,
    limit: Duration,
    ready: impl Fn(Completion) -> store::Result<bool>,
) -> Duration {
    let t0 = Instant::now();
    loop {
        if let Ok(mut reader) = Reader::open(data) {
            let current = reader
                .read(|conn| {
                    if ready(store::completion(conn)?)? {
                        Ok(Some(store::dump(conn)?))
                    } else {
                        Ok(None)
                    }
                })
                .unwrap()
                .value;
            if current.as_deref() == Some(want) {
                return t0.elapsed();
            }
        }
        assert!(
            t0.elapsed() < limit,
            "not equal to a full build after {limit:?}:\n{}",
            raw_dump(data)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_built(data: &Path) {
    let t0 = Instant::now();
    loop {
        if let Ok(mut reader) = Reader::open(data)
            && let Ok(answer) = reader.read(store::completion)
            && (answer.graph_version > 0 || answer.value.discovery_pending)
            && ready_after_work(answer.value).unwrap()
        {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "no startup build");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn save_samples_require_completed_graph_health_and_wait_for_scheduled_work() {
    let base = tmp("watch_ready_sample");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let paths = ["a.toy".into()];
    let hashes = [provemap_engine::index::hash(b"def x\n")];
    let mut reader = Reader::open(&data).unwrap();
    let read = |conn: &Connection| reflected_hashes(conn, &paths, &hashes);
    assert!(reader.read(read).unwrap().value);
    ix.writer().set_queue(&paths).unwrap();
    assert!(!reader.read(read).unwrap().value);
    let mut tx = ix.writer().begin().unwrap();
    tx.set_meta("discovery_pending", "true").unwrap();
    tx.commit().unwrap();
    assert!(reader.read(read).is_err());
}

#[test]
fn the_watcher_alone_keeps_the_graph_equal_to_a_full_build() {
    let base = tmp("watch_live");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".gitignore", "logs/\n*.bak\n");
    put(&root, "a.toy", "def x\nuse y\n");
    put(&root, "b.toy", "def y\nuse x\n");
    put(&root, "sub/c.toy", "def z\nuse x\n");
    // no periodic sweep: only events may bring the changes in
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| watch(&mut indexer(&r2, &d2), &timing, stop));
    wait_built(&data);
    let step = |what: &str, f: &dyn Fn()| {
        f();
        let want = full_dump(&root, &base.join("full"));
        let took = wait_for(&data, &want, Duration::from_secs(10));
        eprintln!("{what}: {took:?}");
    };
    step("save", &|| put(&root, "a.toy", "def x\ndef w\nuse y\n"));
    step("new file", &|| put(&root, "d.toy", "use w\n"));
    step("rename", &|| {
        std::fs::rename(root.join("d.toy"), root.join("e.toy")).unwrap()
    });
    step("move into a new directory", &|| {
        std::fs::create_dir_all(root.join("deep/er")).unwrap();
        std::fs::rename(root.join("e.toy"), root.join("deep/er/e.toy")).unwrap();
    });
    step("directory rename", &|| {
        std::fs::rename(root.join("deep"), root.join("moved")).unwrap()
    });
    step("directory delete", &|| {
        std::fs::remove_dir_all(root.join("sub")).unwrap()
    });
    step("ignored write", &|| {
        put(&root, "logs/l.toy", "def ignored\n")
    });
    step("ignored directory write", &|| {
        put(&root, "pkg.bak/p.toy", "def p\n")
    });
    // the new name of a renamed directory is kept (review 2 of PR #7)
    step("directory rename out of an ignored name", &|| {
        std::fs::rename(root.join("pkg.bak"), root.join("pkg")).unwrap()
    });
    step(".gitignore edit", &|| put(&root, ".gitignore", "a.toy\n"));
    step("delete", &|| {
        std::fs::remove_file(root.join("b.toy")).unwrap()
    });
    step("burst", &|| {
        for i in 0..20 {
            put(
                &root,
                &format!("burst/f{i}.toy"),
                format!("def f{i}\nuse x\n"),
            );
        }
        put(&root, "a.toy", "def x\n");
    });
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// A `node_modules` in an ancestor of the root reaches the graph through the watcher: the ancestor directory is
/// watched for it appearing and going, and it is watched while it exists (architecture §3, §4).
#[test]
fn the_watcher_reads_ancestor_packages() {
    let base = tmp("watch_ancestor_packages");
    let (parent, data) = (base.join("parent"), base.join("data"));
    let root = parent.join("root");
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    // no periodic sweep: only events may bring the changes in
    let timing = Timing {
        sweep_every: Duration::from_secs(3600),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| watch(&mut ts_indexer(&r2, &d2), &timing, stop));
    // the graph is read only through a wait: a pass may be running at any moment
    // `wait_for` needs a published graph, so the startup build comes first
    wait_built(&data);
    let proven = ts_full_dump(&root, &base.join("full"));
    wait_for(&data, &proven, Duration::from_secs(20));
    // the full build the watcher's graph became equal to
    let step = |what: &str, f: &dyn Fn()| {
        f();
        let want = ts_full_dump(&root, &base.join("full"));
        let took = wait_for(&data, &want, Duration::from_secs(10));
        eprintln!("{what}: {took:?}");
        want
    };
    let decl = "node_modules/lib/index.d.ts";
    let graph = step("ancestor node_modules created", &|| {
        put(&parent, decl, "declare module 'x';\n")
    });
    assert_ne!(
        graph, proven,
        "a colliding declaration above the root counts"
    );
    let graph = step("its package becomes a module file", &|| {
        put(&parent, decl, "export {};\ndeclare module 'x' {}\n")
    });
    assert_eq!(graph, proven);
    let graph = step("declared again", &|| {
        put(&parent, decl, "declare module 'x';\n")
    });
    assert_ne!(graph, proven);
    let graph = step("ancestor node_modules deleted", &|| {
        std::fs::remove_dir_all(parent.join("node_modules")).unwrap()
    });
    assert_eq!(graph, proven);
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

#[cfg(windows)]
#[test]
fn replacing_a_live_root_recovers_its_recursive_watch() {
    let base = tmp("watch_live_root_replacement");
    let (root, next) = (base.join("root"), base.join("next"));
    put(&root, "inner/a.toy", "def old\n");
    put(&next, "inner/a.toy", "def new\n");
    put(&next, "replacement.toy", "def marker\n");
    let original_time = std::fs::metadata(root.join("inner/a.toy"))
        .unwrap()
        .modified()
        .unwrap();
    std::fs::File::options()
        .write(true)
        .open(next.join("inner/a.toy"))
        .unwrap()
        .set_modified(original_time)
        .unwrap();

    with_replacement_watcher(
        indexer(&root, &base.join("data")),
        &base.join("data"),
        |data| {
            std::fs::rename(&root, base.join("old")).unwrap();
            std::fs::rename(&next, &root).unwrap();
            wait_for(
                data,
                &full_dump(&root, &base.join("full")),
                Duration::from_secs(5),
            );
            put(&root, "inner/a.toy", "def again\n");
            wait_for(
                data,
                &full_dump(&root, &base.join("full")),
                Duration::from_secs(5),
            );
        },
    );
}

#[cfg(windows)]
#[test]
fn replacing_a_live_ancestor_package_recovers_its_recursive_watch() {
    let base = tmp("watch_live_package_replacement");
    let (parent, data) = (base.join("parent"), base.join("data"));
    let (root, packages, next) = (
        parent.join("root"),
        parent.join("node_modules"),
        parent.join("next"),
    );
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    put(&packages, "lib/index.d.ts", "export {};\n");
    put(&next, "lib/index.d.ts", "declare module 'x';\n");

    with_replacement_watcher(ts_indexer(&root, &data), &data, |data| {
        std::fs::rename(&packages, parent.join("old")).unwrap();
        std::fs::rename(&next, &packages).unwrap();
        wait_for(
            data,
            &ts_full_dump(&root, &base.join("full")),
            Duration::from_secs(5),
        );
        put(&packages, "lib/index.d.ts", "export {};\n");
        wait_for(
            data,
            &ts_full_dump(&root, &base.join("full")),
            Duration::from_secs(5),
        );
    });
}

#[cfg(windows)]
fn with_replacement_watcher<E: provemap_engine::index::Extractor + Send + 'static>(
    mut ix: provemap_engine::index::Indexer<E>,
    data: &Path,
    steps: impl FnOnce(&Path),
) {
    let timing = Timing {
        sweep_every: Duration::from_secs(60),
        ..Timing::default()
    };
    let (stop, worker) = spawn(move |stop| watch(&mut ix, &timing, stop));
    let steps = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wait_built(data);
        steps(data);
    }));
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    if let Err(panic) = steps {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn overflow_head_changes_and_the_periodic_sweep_catch_missed_events() {
    let base = tmp("watch_missed");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    let (tx, rx) = std::sync::mpsc::channel();
    let timing = Timing {
        sweep_every: Duration::from_secs(2),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| run(&mut indexer(&r2, &d2), &rx, &timing, stop));
    wait_built(&data);
    let full = |n: &str| full_dump(&root, &base.join(n));

    // an overflow notice: the changes behind it are found by a sweep
    put(&root, "c.toy", "def y\n");
    tx.send(Ok(
        notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan)
    ))
    .unwrap();
    let took = wait_for(&data, &full("f1"), Duration::from_millis(1500));
    eprintln!("overflow: {took:?}");

    // a HEAD change hashes every file: here a change that keeps size and mtime, which a stat sweep cannot see
    let a = root.join("a.toy");
    let mtime = std::fs::metadata(&a).unwrap().modified().unwrap();
    std::fs::write(&a, "def z\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    put(&root, ".git/HEAD", "ref: refs/heads/topic\n");
    tx.send(Ok(
        notify::Event::new(notify::EventKind::Any).add_path(root.join(".git").join("HEAD"))
    ))
    .unwrap();
    let took = wait_for(&data, &full("f2"), Duration::from_millis(1500));
    eprintln!("HEAD change: {took:?}");
    let head = Reader::open(&data)
        .unwrap()
        .read(|c| {
            store::completion(c)?.require_ready()?;
            Ok(
                c.query_row("SELECT value FROM meta WHERE key = 'head'", [], |r| {
                    r.get::<_, String>(0)
                })?,
            )
        })
        .unwrap()
        .value;
    assert_eq!(head, "ref: refs/heads/topic");

    // a HEAD change whose own event was lost in an overflow (review 2 of PR #7)
    rewrite_keeping_stats(&root.join("a.toy"), "def w\n");
    put(&root, ".git/HEAD", "ref: refs/heads/other\n");
    tx.send(Ok(
        notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan)
    ))
    .unwrap();
    let took = wait_for(&data, &full("f2b"), Duration::from_millis(1500));
    eprintln!("HEAD change behind an overflow: {took:?}");

    // no event at all: the periodic sweep brings the change in
    put(&root, "d.toy", "use z\n");
    let took = wait_for(&data, &full("f3"), Duration::from_secs(4));
    eprintln!("periodic sweep: {took:?}");
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// A HEAD that changed while provemap was stopped is a HEAD change (review 1 of PR #7).
#[test]
fn a_head_changed_while_stopped_hashes_every_file_at_startup() {
    let base = tmp("watch_head_stopped");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    rewrite_keeping_stats(&root.join("a.toy"), "def y\n");
    put(&root, ".git/HEAD", "ref: refs/heads/topic\n");
    let want = full_dump(&root, &base.join("full"));
    let (_tx, rx) = std::sync::mpsc::channel();
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| {
        let writer = provemap_engine::store::Writer::open(&d2).unwrap().unwrap();
        let mut ix = provemap_engine::index::Indexer::new(
            Root::new(&r2).unwrap(),
            writer,
            provemap_engine::toy::Toy,
        );
        run(
            &mut ix,
            &rx,
            &Timing {
                sweep_every: Duration::from_secs(3600),
                ..Timing::default()
            },
            stop,
        )
    });
    wait_for(&data, &want, Duration::from_secs(5));
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// A rehash that fails (a file held without sharing) stays owed until one succeeds (review 1 of PR #7).
#[cfg(windows)]
#[test]
fn a_failed_rehash_is_retried_by_the_periodic_sweep() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = tmp("watch_head_locked");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "a.toy", "def x\n");
    put(&root, "b.toy", "use x\n");
    put(&root, "lock.toy", "def l\n");
    let (tx, rx) = std::sync::mpsc::channel();
    let timing = Timing {
        sweep_every: Duration::from_secs(1),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| run(&mut indexer(&r2, &d2), &rx, &timing, stop));
    wait_built(&data);
    let lock = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.join("lock.toy"))
        .unwrap();
    rewrite_keeping_stats(&root.join("a.toy"), "def y\n");
    put(&root, ".git/HEAD", "ref: refs/heads/topic\n");
    tx.send(Ok(
        notify::Event::new(notify::EventKind::Any).add_path(root.join(".git").join("HEAD"))
    ))
    .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    drop(lock);
    let want = full_dump(&root, &base.join("full"));
    wait_for_graph(&data, &want, Duration::from_secs(4), |completion| {
        Ok(completion.index_state() == "ready")
    });
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
}

/// The toy extractor, writing `.git/HEAD` once while a sweep extracts: a checkout that ends during a rehash.
struct CheckoutDuringRehash {
    head: std::path::PathBuf,
    head_after: Vec<u8>,
    done: std::sync::atomic::AtomicBool,
}

impl provemap_engine::index::Extractor for CheckoutDuringRehash {
    fn name(&self) -> &'static str {
        "toy"
    }

    fn language(&self, path: &str) -> Option<&'static str> {
        provemap_engine::toy::Toy.language(path)
    }
    fn extract(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> provemap_engine::index::Extraction {
        if !self.done.swap(true, std::sync::atomic::Ordering::Relaxed) {
            std::fs::write(&self.head, &self.head_after).unwrap();
        }
        provemap_engine::toy::Toy.extract(language, path, text)
    }
    fn resolve(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
    ) -> provemap_engine::store::Result<provemap_engine::model::Edge> {
        provemap_engine::toy::Toy.resolve(conn, site)
    }
}

/// A rehash records the HEAD it read before hashing, so a HEAD that changed meanwhile still owes one (review 3 of
/// PR #7).
#[test]
fn a_head_that_changes_during_a_rehash_still_owes_one() {
    let base = tmp("watch_head_during");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/a\n");
    put(&root, "a.toy", "def x\n");
    let writer = provemap_engine::store::Writer::open(&data)
        .unwrap()
        .unwrap();
    let extractor = CheckoutDuringRehash {
        head: root.join(".git/HEAD"),
        head_after: b"ref: refs/heads/b\n".to_vec(),
        done: false.into(),
    };
    let mut ix = provemap_engine::index::Indexer::new(Root::new(&root).unwrap(), writer, extractor);
    let report = ix.rehash().unwrap();
    assert_eq!(
        report.rehash_owed,
        Some(provemap_engine::store::RehashOwed::Target(Some(
            "ref: refs/heads/b".into()
        )))
    );
    assert_eq!(
        ix.writer().head().unwrap().as_deref(),
        Some("ref: refs/heads/a")
    );
    assert_eq!(ix.head().unwrap().as_deref(), Some("ref: refs/heads/b"));
    assert!(ix.sweep().unwrap().rehash_owed.is_none());
    assert_eq!(
        ix.writer().head().unwrap().as_deref(),
        Some("ref: refs/heads/b")
    );
}

#[test]
fn a_head_refused_during_a_rehash_still_owes_one_until_a_complete_recovery() {
    use provemap_engine::confine::{MAX_FILE, ReadError, Refusal};
    use provemap_engine::index::Indexer;
    use provemap_engine::store::{RehashOwed, Writer};

    let base = tmp("watch_head_refused_during");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "old\n");
    put(&root, "a.toy", "def x\n");
    let writer = Writer::open(&data).unwrap().unwrap();
    let extractor = CheckoutDuringRehash {
        head: root.join(".git/HEAD"),
        head_after: vec![b'x'; MAX_FILE as usize + 1],
        done: false.into(),
    };
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, extractor);
    let report = ix.rehash().unwrap();
    assert_eq!(report.rehash_owed, Some(RehashOwed::Unavailable));
    assert_eq!(report.skipped, [(".git/HEAD".into(), "too_large".into())]);
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
    assert!(matches!(
        ix.head(),
        Err(ReadError::Refused(Refusal::TooLarge))
    ));
    assert!(ix.sweep().unwrap().rehash_owed.is_none());
    assert_eq!(ix.writer().head().unwrap().as_deref(), Some("old"));
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

/// Save-to-commit latency with the toy extractor on a 5,000-file synthetic tree (plan step P2's spike; above 500 ms
/// at p95 stops the plan for a design revision). Run on the development machine:
/// \`cargo test --release --locked -p provemap-engine --test watch -- --ignored --nocapture\`.
#[test]
#[ignore = "latency spike: run explicitly, in release"]
fn latency_spike_5000_files() {
    const FILES: usize = 5000;
    const EDITS: usize = 200;
    let base = tmp("watch_spike");
    let (root, data) = (base.join("root"), base.join("data"));
    let mut seed = 0x5eed_u64;
    let mut next = move |n: usize| {
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    let text = |next: &mut dyn FnMut(usize) -> usize| -> String {
        (0..8)
            .map(|i| format!("{} n{}\n", if i < 3 { "def" } else { "use" }, next(2000)))
            .collect()
    };
    let paths: Vec<String> = (0..FILES)
        .map(|i| format!("d{:02}/s{:02}/f{i:04}.toy", i % 50, (i / 50) % 10))
        .collect();
    for p in &paths {
        put(&root, p, text(&mut next));
    }
    let (r2, d2) = (root.clone(), data.clone());
    let t0 = Instant::now();
    let (stop, h) = spawn(move |stop| watch(&mut indexer(&r2, &d2), &Timing::default(), stop));
    wait_built(&data);
    eprintln!("startup build of {FILES} files: {:?}", t0.elapsed());
    let mut reader = Reader::open(&data).unwrap();
    let mut gate = true;
    // an in-place save, and an editor's save through a temporary file renamed over the original
    for rename in [false, true] {
        let mut lat = Vec::with_capacity(EDITS);
        for _ in 0..EDITS {
            let p = paths[next(FILES)].clone();
            let body = text(&mut next);
            let want = provemap_engine::index::hash(body.as_bytes());
            if rename {
                let tmp = root.join(format!("{p}.tmp"));
                std::fs::write(&tmp, &body).unwrap();
                std::fs::rename(&tmp, root.join(&p)).unwrap();
            } else {
                std::fs::write(root.join(&p), &body).unwrap();
            }
            let saved = Instant::now();
            loop {
                let reflected = reader
                    .read(|c| {
                        reflected_hashes(c, std::slice::from_ref(&p), std::slice::from_ref(&want))
                    })
                    .unwrap()
                    .value;
                if reflected {
                    break;
                }
                assert!(
                    saved.elapsed() < Duration::from_secs(30),
                    "{p} never committed"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            lat.push(saved.elapsed());
            std::thread::sleep(Duration::from_millis(50 + next(100) as u64));
        }
        lat.sort();
        let at = |q: f64| lat[((lat.len() as f64 * q).ceil() as usize).saturating_sub(1)];
        eprintln!(
            "save-to-commit over {EDITS} {} saves: p50 {:?}, p95 {:?}, max {:?}",
            if rename { "rename" } else { "in-place" },
            at(0.5),
            at(0.95),
            lat[lat.len() - 1]
        );
        gate &= at(0.95) <= Duration::from_millis(500);
    }
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
    assert!(
        gate,
        "p95 above 500 ms: the plan stops for a design revision"
    );
}

/// One way an editor or tool saves: the files it writes, given the root and the save's number.
type Save = fn(&Path, usize) -> Vec<String>;

/// The body of save `n` of a file: `lines` toy lines, so a save always changes the hash.
fn toy_body(n: usize, lines: usize) -> String {
    (0..lines)
        .map(|i| format!("def s{n}_{i}\nuse x\n"))
        .collect()
}

fn in_place(root: &Path, n: usize) -> Vec<String> {
    std::fs::write(root.join("p/a.toy"), toy_body(n, 4)).unwrap();
    vec!["p/a.toy".into()]
}

/// A large file written in 64 KiB pieces, each its own write call.
fn in_place_chunked(root: &Path, n: usize) -> Vec<String> {
    use std::io::Write;
    let body = toy_body(n, 40_000);
    let mut f = std::fs::File::create(root.join("p/big.toy")).unwrap();
    for c in body.as_bytes().chunks(64 << 10) {
        f.write_all(c).unwrap();
    }
    vec!["p/big.toy".into()]
}

/// A temporary file renamed over the original (the freshness comparison's rename-save).
fn rename_save(root: &Path, n: usize) -> Vec<String> {
    let tmp = root.join("p/a.toy.pmtmp");
    std::fs::write(&tmp, toy_body(n, 4)).unwrap();
    std::fs::rename(&tmp, root.join("p/a.toy")).unwrap();
    vec!["p/a.toy".into()]
}

/// A temporary file written, the original deleted, then the temporary renamed to it.
fn delete_then_rename(root: &Path, n: usize) -> Vec<String> {
    let tmp = root.join("p/a.toy.pmtmp");
    std::fs::write(&tmp, toy_body(n, 4)).unwrap();
    std::fs::remove_file(root.join("p/a.toy")).unwrap();
    std::fs::rename(&tmp, root.join("p/a.toy")).unwrap();
    vec!["p/a.toy".into()]
}

/// The original renamed to a backup, the new content written, the backup deleted.
fn backup_save(root: &Path, n: usize) -> Vec<String> {
    let bak = root.join("p/a.toy.orig");
    std::fs::rename(root.join("p/a.toy"), &bak).unwrap();
    std::fs::write(root.join("p/a.toy"), toy_body(n, 4)).unwrap();
    std::fs::remove_file(&bak).unwrap();
    vec!["p/a.toy".into()]
}

/// Five files saved in place one after another (the freshness comparison's five-file change).
fn five_files(root: &Path, n: usize) -> Vec<String> {
    (0..5)
        .map(|i| {
            let rel = format!("p/f{i}.toy");
            std::fs::write(root.join(&rel), toy_body(n * 5 + i, 4)).unwrap();
            rel
        })
        .collect()
}

/// The save-pattern test of D-031: for each way of saving, the watcher's events of one save (from a second watcher
/// on the same root) and the save-to-commit latency at the default timing. A save whose events are further apart
/// than `Timing::quick` would be committed in parts. Run on the development machine:
/// `cargo test --release --locked -p provemap-engine --test watch -- --ignored save_patterns --nocapture`.
#[test]
#[ignore = "save-pattern test: run explicitly, in release"]
fn save_patterns() {
    use notify::Watcher;
    const SAVES: usize = 50;
    let base = tmp("watch_save_patterns");
    let (root, data) = (base.join("root"), base.join("data"));
    for i in 0..200 {
        put(
            &root,
            &format!("t/f{i:03}.toy"),
            format!("def t{i}\nuse x\n"),
        );
    }
    put(&root, "p/a.toy", toy_body(0, 4));
    put(&root, "p/big.toy", toy_body(0, 4));
    for i in 0..5 {
        put(&root, &format!("p/f{i}.toy"), toy_body(i, 4));
    }
    let timing = Timing::default();
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| watch(&mut indexer(&r2, &d2), &timing, stop));
    wait_built(&data);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut events = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        let _ = tx.send((Instant::now(), e.map(|e| e.need_rescan()).unwrap_or(true)));
    })
    .unwrap();
    events
        .watch(&root, notify::RecursiveMode::Recursive)
        .unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let version = |reader: &mut Reader| {
        let answer = reader.read(store::completion).unwrap();
        answer.value.require_ready().unwrap();
        answer.graph_version
    };
    let patterns: [(&str, Save); 6] = [
        ("in-place", in_place),
        ("in-place, 0.8 MB in 64 KiB writes", in_place_chunked),
        ("rename-save", rename_save),
        ("delete, then rename", delete_then_rename),
        ("backup rename", backup_save),
        ("five files", five_files),
    ];
    let mut split = 0;
    let mut n = 1;
    for (name, save) in patterns {
        let (mut lat, mut gaps, mut spans, mut counts, mut versions) =
            (vec![], vec![], vec![], vec![], vec![]);
        for _ in 0..SAVES {
            n += 1;
            let v0 = version(&mut reader);
            while rx.try_recv().is_ok() {}
            let start = Instant::now();
            let files = save(&root, n);
            let saved = Instant::now();
            let want: Vec<String> = files
                .iter()
                .map(|f| provemap_engine::index::hash(&std::fs::read(root.join(f)).unwrap()))
                .collect();
            while !reader
                .read(|c| reflected_hashes(c, &files, &want))
                .unwrap()
                .value
            {
                assert!(
                    saved.elapsed() < Duration::from_secs(10),
                    "{name}: never committed"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            lat.push(saved.elapsed());
            // let late events and commits land before the next save
            std::thread::sleep(Duration::from_millis(700));
            let mut times: Vec<Instant> = vec![];
            while let Ok((t, rescan)) = rx.try_recv() {
                assert!(!rescan, "{name}: the watcher overflowed");
                times.push(t);
            }
            let first = *times.first().expect("no event");
            let gap = times
                .windows(2)
                .map(|w| w[1] - w[0])
                .max()
                .unwrap_or_default();
            split += usize::from(gap >= timing.quick);
            gaps.push(gap);
            spans.push(*times.last().unwrap() - start.min(first));
            counts.push(times.len());
            versions.push(version(&mut reader) - v0);
        }
        for v in [&mut lat, &mut gaps, &mut spans] {
            v.sort();
        }
        let at =
            |v: &[Duration], q: f64| v[((v.len() as f64 * q).ceil() as usize).saturating_sub(1)];
        eprintln!(
            "{name}: save-to-commit p50 {:?}, p95 {:?}, max {:?}; largest gap between a save's events p50 {:?}, \
             max {:?}; save start to last event max {:?}; events per save {}..{}; versions per save {}..{}",
            at(&lat, 0.5),
            at(&lat, 0.95),
            lat[SAVES - 1],
            at(&gaps, 0.5),
            gaps[SAVES - 1],
            spans[SAVES - 1],
            counts.iter().min().unwrap(),
            counts.iter().max().unwrap(),
            versions.iter().min().unwrap(),
            versions.iter().max().unwrap(),
        );
    }
    drop(events);
    let want = full_dump(&root, &base.join("full"));
    assert_eq!(dump(&data), want);
    stop.store(true, Ordering::Relaxed);
    h.join().unwrap().unwrap();
    assert_eq!(
        split, 0,
        "{split} saves had events further apart than the quick wait"
    );
}
