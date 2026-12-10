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
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Runs a closure's indexing loop on a thread until \`stop\` is set.
fn spawn(
    f: impl FnOnce(&AtomicBool) -> Result<(), StoreError> + Send + 'static,
) -> (Arc<AtomicBool>, JoinHandle<Result<(), StoreError>>) {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    (stop, std::thread::spawn(move || f(&s)))
}

fn ready_after_work(mut completion: Completion) -> store::Result<bool> {
    let scheduled = std::mem::take(&mut completion.queued_count) != 0;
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
                    let recovering: bool = conn.query_row(
                        "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'watch_recovery_pending')",
                        [],
                        |row| row.get(0),
                    )?;
                    if !recovering && ready(store::completion(conn)?)? {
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
            && answer.value.full_sweep_seen
            && !answer.value.discovery_pending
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
    wait_built(&data);
    let proven = dump(&data);
    let step = |what: &str, f: &dyn Fn()| {
        f();
        let want = ts_full_dump(&root, &base.join("full"));
        let took = wait_for(&data, &want, Duration::from_secs(10));
        eprintln!("{what}: {took:?}");
    };
    let decl = "node_modules/lib/index.d.ts";
    step("ancestor node_modules created", &|| {
        put(&parent, decl, "declare module 'x';\n")
    });
    assert_ne!(
        dump(&data),
        proven,
        "a colliding declaration above the root counts"
    );
    step("its package becomes a module file", &|| {
        put(&parent, decl, "export {};\ndeclare module 'x' {}\n")
    });
    assert_eq!(dump(&data), proven);
    step("declared again", &|| {
        put(&parent, decl, "declare module 'x';\n")
    });
    assert_ne!(dump(&data), proven);
    step("ancestor node_modules deleted", &|| {
        std::fs::remove_dir_all(parent.join("node_modules")).unwrap()
    });
    assert_eq!(dump(&data), proven);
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
    let (tx, rx) = provemap_engine::watch::event_channel();
    let timing = Timing {
        sweep_every: Duration::from_secs(2),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| run(&mut indexer(&r2, &d2), rx, &timing, stop));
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
    let (_tx, rx) = provemap_engine::watch::event_channel();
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
            rx,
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
    let (tx, rx) = provemap_engine::watch::event_channel();
    let timing = Timing {
        sweep_every: Duration::from_secs(1),
        ..Timing::default()
    };
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, h) = spawn(move |stop| run(&mut indexer(&r2, &d2), rx, &timing, stop));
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

#[test]
fn queue_v3_startup_rehashes_same_stat_bytes_even_with_the_same_head() {
    let base = tmp("queue_v3_startup_same_head");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, "a.toy", "def x\n");
    indexer(&root, &data).sweep().unwrap();
    rewrite_keeping_stats(&root.join("a.toy"), "def y\n");
    let want = full_dump(&root, &base.join("full"));
    let (_tx, rx) = provemap_engine::watch::event_channel();
    let (r2, d2) = (root.clone(), data.clone());
    let (stop, thread) = spawn(move |stop| {
        let writer = store::Writer::open(&d2).unwrap().unwrap();
        let mut ix = provemap_engine::index::Indexer::new(
            Root::new(&r2).unwrap(),
            writer,
            provemap_engine::toy::Toy,
        );
        run(&mut ix, rx, &Timing::default(), stop)
    });
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut actual = raw_dump(&data);
    while actual != want && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        actual = raw_dump(&data);
    }
    stop.store(true, Ordering::Relaxed);
    thread.join().unwrap().unwrap();
    assert_eq!(actual, want);
}

#[cfg(windows)]
#[test]
fn revision15_info_alias_cannot_supply_root_exclude_rules() {
    use provemap_engine::discover::Admission;

    let base = common::temp_fixture("info-alias");
    let root = base.join("root");
    put(&root, ".git/other-exclude-directory/exclude", "x.toy\n");
    put(&root, "x.toy", "def x\n");
    common::set_short_name(&root.join(".git").join("other-exclude-directory"), "INFO");
    let root_handle = Root::new(&root).unwrap();
    assert_eq!(
        root_handle.disk_rel(".git/INFO").as_deref(),
        Some(".git/other-exclude-directory")
    );
    let admission = Rules::new(&root_handle).admit("x.toy");
    drop(root_handle);
    common::evidence(&base, &format!("admission: {admission:?}\n"));
    assert_eq!(admission, Admission::Admitted);
    std::fs::remove_dir_all(base).unwrap();
}
