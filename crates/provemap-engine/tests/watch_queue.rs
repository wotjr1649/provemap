//! Deterministic publication cuts and restart barriers for watcher recovery (revision 13).

mod common;

use common::{dump, full_dump, indexer, put, raw_dump, rewrite_keeping_stats, tmp};
use provemap_engine::confine::Root;
use provemap_engine::fresh::read_fresh;
use provemap_engine::index::{Extraction, Extractor, Indexer, SiteRow};
use provemap_engine::model::Edge;
use provemap_engine::store::{self, MinVersion, Reader, StoreError, Writer, completion};
use provemap_engine::toy::Toy;
use provemap_engine::watch::{EventSender, Timing, event_channel, run_ready};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Hook = Arc<Mutex<Option<(Sender<()>, Receiver<()>)>>>;

struct PausingToy(Hook);

impl Extractor for PausingToy {
    fn language(&self, path: &str) -> Option<&'static str> {
        Toy.language(path)
    }

    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        Toy.extract(language, path, text)
    }

    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        let hook = self.0.lock().unwrap().take();
        if let Some((arrived, proceed)) = hook {
            let _ = arrived.send(());
            // An expired hold says so before resolving, so an observer can tell it read after the pause ended.
            if let Err(mpsc::RecvTimeoutError::Timeout) =
                proceed.recv_timeout(Duration::from_secs(6))
            {
                let _ = arrived.send(());
            }
        }
        Toy.resolve(conn, site)
    }
}

/// Holds the first extraction instead of the first resolution: a failed-HEAD recovery leaves its sites as input_pending
/// edges without resolving them, but still extracts the files it changed.
struct ExtractionHold(Hook);

impl Extractor for ExtractionHold {
    fn language(&self, path: &str) -> Option<&'static str> {
        Toy.language(path)
    }

    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        let hook = self.0.lock().unwrap().take();
        if let Some((arrived, proceed)) = hook {
            let _ = arrived.send(());
            // An expired hold says so before extracting, so an observer can tell it read after the pause ended.
            if let Err(mpsc::RecvTimeoutError::Timeout) =
                proceed.recv_timeout(Duration::from_secs(6))
            {
                let _ = arrived.send(());
            }
        }
        Toy.extract(language, path, text)
    }

    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        Toy.resolve(conn, site)
    }
}

fn arm(hook: &Hook) -> (Receiver<()>, Sender<()>) {
    let (arrival, arrived) = mpsc::channel();
    let (proceed, release) = mpsc::channel();
    assert!(hook.lock().unwrap().replace((arrival, release)).is_none());
    (arrived, proceed)
}

fn file_event(send: &EventSender, path: &Path) {
    send.send(Ok(
        notify::Event::new(notify::EventKind::Any).add_path(path.to_path_buf())
    ))
    .unwrap();
}

fn mark_loss(send: &EventSender) {
    send.send(Ok(
        notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan)
    ))
    .unwrap();
}

fn wait(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "watch phase never reached");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(windows)]
#[test]
fn accepted_short_name_events_hash_same_stat_files() {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    fn short_name(path: &Path) -> std::ffi::OsString {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: wide is NUL-terminated and buf holds buf.len() writable u16s.
        let len = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
                wide.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
            )
        } as usize;
        assert!(len > 0 && len < buf.len(), "{path:?}");
        let short = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
        let name = short.file_name().unwrap();
        assert!(
            name.to_str().unwrap().contains('~') && name != path.file_name().unwrap(),
            "8.3 aliases must be present on the TEMP volume: {path:?} -> {short:?}"
        );
        name.to_os_string()
    }

    // TEMP may support short names even if the checkout volume does not.
    let base = std::env::temp_dir().join(format!("provemap-83-watch-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let (root, data) = (base.join("root"), base.join("data"));
    let changed = [
        ("longfilename_alias.toy", "def oldfile\n", "def newfile\n"),
        (
            "longdirectory_alias/item.toy",
            "def olddir\n",
            "def newdir\n",
        ),
        ("literal~name.toy", "def oldlit\n", "def newlit\n"),
    ];
    for (path, old, _) in changed {
        put(&root, path, old);
    }
    put(&root, "sentinel.toy", "def old\n");
    let root_handle = Root::new(&root).unwrap();
    let root_path = root_handle.path();
    let file_alias = root_path.join(short_name(&root.join(changed[0].0)));
    let dir_alias = root_path.join(short_name(&root.join("longdirectory_alias")));
    assert_eq!(std::fs::read_to_string(&file_alias).unwrap(), changed[0].1);
    assert_eq!(
        std::fs::read_to_string(dir_alias.join("item.toy")).unwrap(),
        changed[1].1
    );
    let mut ix = Indexer::new(
        root_handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        Toy,
    );
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                sweep_every: Duration::from_secs(30),
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(()).unwrap(),
        )
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    for (path, old, new) in changed {
        assert!(
            baseline
                .value
                .contains(old.trim_start_matches("def ").trim())
        );
        let target = root.join(path);
        let before = std::fs::metadata(&target).unwrap();
        rewrite_keeping_stats(&target, new);
        let after = std::fs::metadata(&target).unwrap();
        assert_eq!(before.len(), after.len(), "{path}");
        assert_eq!(
            before.modified().unwrap(),
            after.modified().unwrap(),
            "{path}"
        );
        println!(
            "{path}: {} bytes, {:?}",
            after.len(),
            after.modified().unwrap()
        );
    }
    println!("fixture {base:?}: {file_alias:?}, {dir_alias:?}");
    put(&root, "sentinel.toy", "def published\n");
    // One accepted batch gives the sentinel and all aliases the same publication cut.
    send.send(Ok(notify::Event::new(notify::EventKind::Any)
        .add_path(file_alias)
        .add_path(dir_alias.join("item.toy"))
        .add_path(dir_alias)
        .add_path(root_path.join(changed[2].0))
        .add_path(root_path.join("sentinel.toy"))))
        .unwrap();
    wait(|| {
        reader
            .read(store::dump)
            .unwrap()
            .value
            .contains("\"published\"")
    });
    let snapshot = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    let expected = full_dump(&root, &base.join("full"));
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert_eq!(snapshot.graph_version, baseline.graph_version + 1);
    assert_eq!(snapshot.value, expected);
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
fn short_name_test_watcher(
    root: &Root,
    data: &Path,
) -> (
    EventSender,
    Arc<AtomicBool>,
    std::thread::JoinHandle<store::Result<()>>,
) {
    let mut ix = Indexer::new(root.clone(), Writer::open(data).unwrap().unwrap(), Toy);
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                sweep_every: Duration::from_secs(30),
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(()).unwrap(),
        )
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    (send, stop, worker)
}

#[cfg(windows)]
#[test]
fn custom_short_name_without_tilde_is_reconciled_in_a_stat_sweep() {
    let base = std::env::temp_dir().join(format!("provemap-custom-short-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let (root, data) = (base.join("root"), base.join("data"));
    let name = "longfilename_alias.toy";
    put(&root, name, "def oldfile\n");
    put(&root, ".gitignore", "unused-directory/\n");
    let short = "SHORT.TOY";
    common::set_short_name(&root.join(name), short);
    let root_handle = Root::new(&root).unwrap();
    let alias = root_handle.path().join(short);
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), "def oldfile\n");
    assert_eq!(root_handle.disk_rel(short).as_deref(), Some(name));
    let (send, stop, worker) = short_name_test_watcher(&root_handle, &data);
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    assert!(baseline.value.contains("\"oldfile\""));
    let path = root.join(name);
    let before = std::fs::metadata(&path).unwrap();
    rewrite_keeping_stats(&path, "def newfile\n");
    let after = std::fs::metadata(&path).unwrap();
    assert_eq!(before.len(), after.len());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    put(&root, ".gitignore", "changed-directory/\n");
    println!(
        "fixture {base:?}: {alias:?}, {} bytes, {:?}",
        after.len(),
        after.modified().unwrap()
    );
    send.send(Ok(notify::Event::new(notify::EventKind::Any)
        .add_path(alias)
        .add_path(root_handle.path().join(".gitignore"))))
        .unwrap();
    wait(|| reader.read(store::dump).unwrap().graph_version > baseline.graph_version);
    let snapshot = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    let expected = full_dump(&root, &base.join("full"));
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert_eq!(snapshot.value, expected);
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn renaming_a_literal_tilde_name_does_not_force_an_all_tree_hash() {
    use notify::event::{ModifyKind, RenameMode};

    let base = tmp("watch-literal-tilde-rename");
    let (root, data) = (base.join("root"), base.join("data"));
    let old = "sources/literal~longname.toy";
    let new = "sources/literal~newname.toy";
    put(&root, old, "def moved\n");
    put(&root, "quiet.toy", "def oldcanary\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = short_name_test_watcher(&root_handle, &data);
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    assert!(baseline.value.contains("\"oldcanary\""));
    let quiet = root.join("quiet.toy");
    let before = std::fs::metadata(&quiet).unwrap();
    rewrite_keeping_stats(&quiet, "def newcanary\n");
    let after = std::fs::metadata(&quiet).unwrap();
    assert_eq!(before.len(), after.len());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    std::fs::rename(root.join(old), root.join(new)).unwrap();
    println!(
        "fixture {base:?}: rename {old} to {new}; unreported canary {} bytes, {:?}",
        after.len(),
        after.modified().unwrap()
    );
    send.send(Ok(notify::Event::new(notify::EventKind::Modify(
        ModifyKind::Name(RenameMode::Both),
    ))
    .add_path(root_handle.path().join(old))
    .add_path(root_handle.path().join(new))))
        .unwrap();
    wait(|| reader.read(store::dump).unwrap().graph_version > baseline.graph_version);
    let snapshot = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert!(!snapshot.value.contains(old), "{}", snapshot.value);
    assert!(snapshot.value.contains(new), "{}", snapshot.value);
    assert!(
        snapshot.value.contains("\"oldcanary\""),
        "{}",
        snapshot.value
    );
    assert!(
        !snapshot.value.contains("\"newcanary\""),
        "{}",
        snapshot.value
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

fn gated(reader: &mut Reader, root: &Root) {
    let snapshot = reader.read(completion).unwrap();
    assert!(snapshot.value.discovery_pending);
    assert_eq!(snapshot.value.index_state(), "building");
    let min = MinVersion {
        db_epoch: snapshot.db_epoch,
        graph_version: snapshot.graph_version,
    };
    assert_eq!(
        reader
            .read_min(&min, Duration::ZERO, |_| Ok(()))
            .unwrap()
            .reached,
        Some(false)
    );
    let (answer, fresh) =
        read_fresh(reader, root, &[], Some(&min), Duration::ZERO, |_| Ok(())).unwrap();
    assert_eq!(answer.reached, Some(false));
    assert!(fresh.pending.is_empty());
    assert!(fresh.discovery_pending);
    let query = |_: &Connection, _| -> store::Result<()> { panic!("current facts leaked") };
    assert!(
        matches!(reader.read_current(query), Err(StoreError::InputPending(health))
        if health.discovery_pending)
    );
    assert!(
        matches!(reader.read_current_min(&min, Duration::ZERO, query), Err(StoreError::InputPending(health))
        if health.discovery_pending)
    );
}

#[test]
fn losses_during_ordinary_and_recovery_publication_are_in_the_commit_cut() {
    let base = tmp("v3_cut");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "item.toy", "def old\n");
    put(&root, "user.toy", "use old\n");
    put(&root, "quiet.toy", "def old\n");
    let root_handle = Root::new(&root).unwrap();
    let hook = Hook::default();
    let ix_hook = hook.clone();
    let writer = Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(root_handle.clone(), writer, PausingToy(ix_hook));
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                quick: Duration::ZERO,
                sweep_every: Duration::from_millis(1600),
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(()).unwrap(),
        )
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();

    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read(store::dump).unwrap();
    let (arrived, release) = arm(&hook);
    put(&root, "item.toy", "def new\n");
    file_event(&send, &root_handle.path().join("item.toy"));
    arrived.recv_timeout(Duration::from_secs(5)).unwrap();
    let (recovery_arrived, recovery_release) = arm(&hook);
    rewrite_keeping_stats(&root.join("quiet.toy"), "def new\n");
    mark_loss(&send);
    // This transaction predates the cut. It still names and may serve the old committed snapshot.
    assert_eq!(reader.read(store::dump).unwrap(), baseline);
    assert!(
        reader
            .read_current(|_, health| health.require_ready())
            .is_err()
    ); // named queued work
    assert!(!reader.read(completion).unwrap().value.discovery_pending);
    release.send(()).unwrap();

    recovery_arrived
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    gated(&mut reader, &root_handle);
    assert_eq!(reader.read(completion).unwrap().value.queued_count, 4);
    let ordinary = reader.read(store::dump).unwrap();
    assert!(ordinary.value.contains("\"new\""));
    assert!(
        ordinary
            .value
            .contains("symbol\t\"quiet.toy\"\t\"toy_def\"\t\"old\"")
    );

    rewrite_keeping_stats(&root.join("quiet.toy"), "def end\n");
    mark_loss(&send);
    recovery_release.send(()).unwrap();
    wait(|| reader.read(store::dump).unwrap().graph_version > ordinary.graph_version);
    let partial = reader
        .read(|c| Ok((completion(c)?, store::dump(c)?)))
        .unwrap();
    assert_eq!(partial.value.0.queued_count, 0);
    assert!(
        partial
            .value
            .1
            .contains("symbol\t\"quiet.toy\"\t\"toy_def\"\t\"new\"")
    );
    gated(&mut reader, &root_handle);

    wait(|| reader.read(completion).unwrap().value.index_state() == "ready");
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn startup_barrier_and_the_fifo_after_hash_have_separate_publications() {
    let base = tmp("v3_startup_fifo");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "item.toy", "def old\n");
    put(&root, "user.toy", "use old\nuse new\nuse end\n");
    indexer(&root, &data).sweep().unwrap();
    let root_handle = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read(store::dump).unwrap();
    rewrite_keeping_stats(&root.join("item.toy"), "def new\n");

    let hook = Hook::default();
    let (arrived, release) = arm(&hook);
    let writer = Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(root_handle.clone(), writer, PausingToy(hook));
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                quick: Duration::from_millis(600),
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(()).unwrap(),
        )
    });

    arrived.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(started.try_recv().is_err());
    assert_eq!(reader.read(store::dump).unwrap(), baseline);
    gated(&mut reader, &root_handle);
    rewrite_keeping_stats(&root.join("item.toy"), "def end\n");
    file_event(&send, &root_handle.path().join("item.toy"));
    release.send(()).unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let first = reader.read(store::dump).unwrap();
    assert!(first.value.contains("\"new\""));
    assert!(!first.value.contains("\"end\"\t0"));
    assert_ne!(first.graph_version, baseline.graph_version);
    assert_eq!(
        reader.read(completion).unwrap().value.index_state(),
        "ready"
    );

    let expected = full_dump(&root, &base.join("full"));
    wait(|| raw_dump(&data) == expected);
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert!(
        send.send(Ok(notify::Event::new(notify::EventKind::Any)))
            .is_err()
    );
}

#[cfg(windows)]
#[test]
fn forced_hash_while_head_is_unavailable_does_not_trigger_early_head_retry() {
    use provemap_engine::store::RehashOwed;
    use std::os::windows::fs::OpenOptionsExt;

    let base = tmp("v3_locked_head");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, "same.toy", "def old\n");
    put(&root, "healthy.toy", "def seed_000\n");
    indexer(&root, &data).sweep().unwrap();
    let root_handle = Root::new(&root).unwrap();
    rewrite_keeping_stats(&root.join("same.toy"), "def new\n");
    let head = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.join(".git/HEAD"))
        .unwrap();
    let writer = Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(root_handle.clone(), writer, Toy);
    let mut reader = Reader::open(&data).unwrap();
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let (starting, entered) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let period = Duration::from_secs(2);
    let worker = std::thread::spawn(move || {
        starting.send(Instant::now()).unwrap();
        run_ready(
            &mut ix,
            events,
            &Timing {
                quick: Duration::ZERO,
                sweep_every: period,
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(Instant::now()).unwrap(),
        )
    });
    let startup_begin = entered.recv_timeout(Duration::from_secs(5)).unwrap();
    wait(|| {
        let (state, facts) = reader
            .read(|c| Ok((completion(c)?, store::dump(c)?)))
            .unwrap()
            .value;
        state.rehash_owed == Some(RehashOwed::Unavailable) && facts.contains("\"new\"")
    });
    gated(&mut reader, &root_handle);
    assert!(started.try_recv().is_err());

    drop(head);
    rewrite_keeping_stats(&root.join("same.toy"), "def end\n");
    let mut first_ordinary = None;
    for n in 1..=3 {
        let seed = format!("seed_{n:03}");
        rewrite_keeping_stats(&root.join("healthy.toy"), &format!("def {seed}\n"));
        file_event(&send, &root_handle.path().join("healthy.toy"));
        wait(|| {
            reader
                .read(store::dump)
                .unwrap()
                .value
                .contains(&format!("\"{seed}\""))
        });
        first_ordinary.get_or_insert_with(Instant::now);
        assert!(reader.read(completion).unwrap().value.discovery_pending);
    }
    let ordinary = reader
        .read(|c| Ok((completion(c)?, store::dump(c)?)))
        .unwrap()
        .value;
    assert_eq!(ordinary.0.rehash_owed, Some(RehashOwed::Unavailable));
    assert!(ordinary.0.discovery_pending);
    assert!(
        ordinary
            .1
            .contains("symbol\t\"same.toy\"\t\"toy_def\"\t\"new\"")
    );

    // The failed startup pass finished between entry to the loop and publication of the first
    // ordinary edit. Bound the existing deadline on both sides without changing the clock.
    let earliest_due = startup_begin + period;
    let ready_by = first_ordinary.unwrap() + period + Duration::from_millis(200);
    let inject_after = startup_begin + Duration::from_millis(700);
    std::thread::sleep(inject_after.saturating_duration_since(Instant::now()));
    mark_loss(&send); // Cannot move the existing failed-HEAD retry.
    let loss_at = Instant::now();
    let acknowledge_until = earliest_due - Duration::from_millis(120);
    let traffic_path = root_handle.path().join("healthy.toy");
    let mut accepted = 0;
    let mut last_accepted = None;
    while Instant::now() < acknowledge_until {
        let symbol = format!("seed_{:03}", accepted + 4);
        rewrite_keeping_stats(&root.join("healthy.toy"), &format!("def {symbol}\n"));
        let acknowledge_by = acknowledge_until.min(Instant::now() + Duration::from_millis(250));
        let mut acknowledged = false;
        while Instant::now() < acknowledge_by {
            file_event(&send, &traffic_path);
            let observed = reader
                .read(|conn| Ok((completion(conn)?, store::dump(conn)?)))
                .unwrap();
            if observed.value.1.contains(&format!(
                "symbol\t\"healthy.toy\"\t\"toy_def\"\t\"{symbol}\""
            )) {
                // A completed full hash would also find the untouched sentinel's later bytes.
                acknowledged = observed.value.0.discovery_pending
                    && observed.value.0.rehash_owed == Some(RehashOwed::Unavailable)
                    && observed
                        .value
                        .1
                        .contains("symbol\t\"same.toy\"\t\"toy_def\"\t\"new\"");
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        if !acknowledged {
            break;
        }
        accepted += 1;
        last_accepted = Some(Instant::now());
        std::thread::sleep(Duration::from_millis(30));
    }
    let caught_up = loop {
        file_event(&send, &traffic_path);
        let remaining = ready_by.saturating_duration_since(Instant::now());
        match started.recv_timeout(remaining.min(Duration::from_millis(30))) {
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < ready_by => {}
            result => break result,
        }
    };
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert!(
        accepted >= 3,
        "only {accepted} after-loss edits published while recovery was pending"
    );
    assert!(last_accepted.unwrap() >= loss_at + Duration::from_millis(250));
    assert!(
        loss_at < earliest_due && ready_by < loss_at + period,
        "the fixture cannot distinguish a retry shifted by the new loss"
    );
    let ready_at = caught_up.expect("recovery missed the existing retry deadline");
    assert!((earliest_due..=ready_by).contains(&ready_at));
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn busy_loss_after_startup_waits_for_the_already_scheduled_sweep() {
    let base = tmp("v3_busy_running_health");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "one.toy", "def one\n");
    let mut ix = indexer(&root, &data);
    let tx = ix.writer().begin().unwrap();
    tx.conn().busy_timeout(Duration::ZERO).unwrap();
    tx.commit().unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let period = Duration::from_millis(1400);
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                sweep_every: period,
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(Instant::now()).unwrap(),
        )
    });
    let start = started.recv_timeout(Duration::from_secs(5)).unwrap();
    let previous = reader.read(store::dump).unwrap();
    let inject_at = start + Duration::from_millis(630);
    std::thread::sleep(inject_at.saturating_duration_since(Instant::now()));
    let lock = Connection::open(data.join("graph.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    rewrite_keeping_stats(&root.join("one.toy"), "def two\n");
    mark_loss(&send);
    // Hold the write lock through the consumer's stop-poll interval.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(reader.read(store::dump).unwrap(), previous);
    lock.execute_batch("ROLLBACK").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(reader.read(store::dump).unwrap(), previous);
    let upper = start + period + Duration::from_millis(390);
    let mut reconciled = false;
    while Instant::now() < upper {
        let observed = reader
            .read(|conn| Ok((completion(conn)?, store::dump(conn)?)))
            .unwrap();
        if observed.value.0.index_state() == "ready" && observed.value.1.contains("\"two\"") {
            reconciled = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert!(reconciled, "BUSY moved the already scheduled sweep");
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn backend_loss_refreshes_rules_and_packages_with_no_head_or_stat_hint() {
    use common::{ts_full_dump, ts_indexer};

    let base = tmp("v3_lost_rules_packages");
    let (root, data) = (base.join("parent/root"), base.join("data"));
    let ancestor = root.parent().unwrap();
    put(&root, ".gitignore", "old.ts\n");
    put(&root, "old.ts", "export const old = 1;\n");
    put(&root, "new.ts", "export const new = 1;\n");
    put(&root, "main.ts", "import { f } from 'queue_pkg';\nf();\n");
    put(
        ancestor,
        "node_modules/queue_pkg/index.d.ts",
        "export {};\ndeclare module 'queue_pkg' {}\n",
    );
    let mut ix = ts_indexer(&root, &data);
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(&mut ix, events, &Timing::default(), &worker_stop, || {
            ready.send(()).unwrap()
        })
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let initial = dump(&data);

    rewrite_keeping_stats(&root.join(".gitignore"), "new.ts\n");
    put(
        ancestor,
        "node_modules/queue_pkg/index.d.ts",
        "declare module 'queue_pkg';\n",
    );
    put(&root, ".git/HEAD", "unreported\n");
    send.send(Err(notify::Error::generic("lost rule and package events")))
        .unwrap();
    let expected = ts_full_dump(&root, &base.join("full"));
    assert_ne!(initial, expected);
    wait(|| raw_dump(&data) == expected);
    let mut reader = Reader::open(&data).unwrap();
    wait(|| reader.read(completion).unwrap().value.index_state() == "ready");
    let head = reader
        .read(|conn| {
            Ok(
                conn.query_row("SELECT value FROM meta WHERE key = 'head'", [], |row| {
                    row.get::<_, String>(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(head.value, "unreported");
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
}

#[test]
fn stable_refused_head_settles_loss_without_erasing_history() {
    let base = tmp("v3_refused_head");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "recorded\n");
    put(&root, "same.toy", "def old\n");
    indexer(&root, &data).sweep().unwrap();
    std::fs::remove_file(root.join(".git/HEAD")).unwrap();
    std::fs::create_dir(root.join(".git/HEAD")).unwrap();
    rewrite_keeping_stats(&root.join("same.toy"), "def new\n");
    let root_handle = Root::new(&root).unwrap();
    let writer = Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(root_handle, writer, Toy);
    let (_send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(&mut ix, events, &Timing::default(), &worker_stop, || {
            ready.send(()).unwrap()
        })?;
        ix.writer().head()
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    stop.store(true, Ordering::Relaxed);
    assert_eq!(worker.join().unwrap().unwrap().as_deref(), Some("recorded"));
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn busy_health_write_holds_publication_until_the_existing_retry_deadline() {
    let base = tmp("v3_busy_health");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "one.toy", "def one\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let tx = ix.writer().begin().unwrap();
    tx.conn().busy_timeout(Duration::ZERO).unwrap();
    tx.commit().unwrap();
    let root_handle = ix.root().clone();
    let lock = Connection::open(data.join("graph.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let previous = reader.read(store::dump).unwrap();
    rewrite_keeping_stats(&root.join("one.toy"), "def two\n");
    let (send, events) = event_channel();
    mark_loss(&send);
    file_event(&send, &root_handle.path().join("one.toy"));
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                sweep_every: Duration::from_millis(300),
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(()).unwrap(),
        )
    });
    assert!(started.recv_timeout(Duration::from_millis(110)).is_err());
    assert_eq!(reader.read(store::dump).unwrap(), previous);
    assert_eq!(
        reader.read(completion).unwrap().value.index_state(),
        "ready"
    );
    lock.execute_batch("ROLLBACK").unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));

    // Disconnect is visible and drops the receiver and all remaining reservations.
    drop(send);
    let result = worker.join().unwrap().unwrap_err();
    assert!(matches!(result, StoreError::Invalid(text) if text.contains("watcher stopped")));
}

#[test]
fn takeover_reconciles_after_a_persisted_marker_and_again_after_commit() {
    let base = tmp("v3_recovery_takeover");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "item.toy", "def old\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let mut tx = ix.writer().begin().unwrap();
    tx.set_meta("watch_recovery_pending", "true").unwrap();
    tx.commit().unwrap();
    drop(ix);
    let root_handle = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    gated(&mut reader, &root_handle);
    for (next, full) in [("new", "full-first"), ("end", "full-second")] {
        rewrite_keeping_stats(&root.join("item.toy"), &format!("def {next}\n"));
        let mut ix = Indexer::new(
            root_handle.clone(),
            Writer::open(&data).unwrap().unwrap(),
            Toy,
        );
        let (_send, events) = event_channel();
        let stop = AtomicBool::new(false);
        run_ready(&mut ix, events, &Timing::default(), &stop, || {
            stop.store(true, Ordering::Relaxed)
        })
        .unwrap();
        assert_eq!(
            reader.read(completion).unwrap().value.index_state(),
            "ready"
        );
        assert_eq!(dump(&data), full_dump(&root, &base.join(full)));
    }
}

#[cfg(windows)]
#[test]
fn locked_source_keeps_partial_recovery_and_ordinary_healthy_facts_pending() {
    use provemap_engine::store::InputFailure;
    use std::os::windows::fs::OpenOptionsExt;

    let base = tmp("v3_locked_source");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "locked.toy", "def old\n");
    put(&root, "fixed.toy", "def old\n");
    indexer(&root, &data).sweep().unwrap();
    let root_handle = Root::new(&root).unwrap();
    let writer = Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(root_handle.clone(), writer, Toy);
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                quick: Duration::ZERO,
                sweep_every: Duration::from_millis(900),
                ..Timing::default()
            },
            &worker_stop,
            || ready.send(()).unwrap(),
        )
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();

    rewrite_keeping_stats(&root.join("locked.toy"), "def new\n");
    rewrite_keeping_stats(&root.join("fixed.toy"), "def new\n");
    let locked = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.join("locked.toy"))
        .unwrap();
    let mut reader = Reader::open(&data).unwrap();
    mark_loss(&send);
    wait(|| {
        reader
            .read(completion)
            .unwrap()
            .value
            .failed_inputs
            .get("locked.toy")
            == Some(&InputFailure::IoError)
    });
    gated(&mut reader, &root_handle);
    assert!(raw_dump(&data).contains("symbol\t\"fixed.toy\"\t\"toy_def\"\t\"new\""));

    // Healthy ordinary facts can move while the later forced pass is still owed.
    put(&root, "recent.toy", "def recent\n");
    file_event(&send, &root_handle.path().join("recent.toy"));
    wait(|| raw_dump(&data).contains("\"recent\""));
    gated(&mut reader, &root_handle);
    drop(locked);
    wait(|| reader.read(completion).unwrap().value.index_state() == "ready");
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
    assert_eq!(dump(&data), full_dump(&root, &base.join("full")));
}

#[test]
fn freshness_gates_only_the_requested_queued_path_with_matching_bytes() {
    let base = tmp("v3_fresh_requested_queue");
    let (root, data) = (base.join("root"), base.join("data"));
    let path = "Ä/한글.toy";
    let unrelated = "다른.toy";
    put(&root, path, "def current\n");
    put(&root, unrelated, "def other\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let root_handle = ix.root().clone();
    let mut reader = Reader::open(&data).unwrap();
    let snapshot = reader.read(completion).unwrap();
    let min = MinVersion {
        db_epoch: snapshot.db_epoch,
        graph_version: snapshot.graph_version,
    };
    let requested = [if cfg!(windows) {
        "ä/한글.TOY".into()
    } else {
        path.into()
    }];
    let mut read = || {
        read_fresh(
            &mut reader,
            &root_handle,
            &requested,
            Some(&min),
            Duration::ZERO,
            |_| Ok(()),
        )
        .unwrap()
    };

    ix.writer().set_queue(&[unrelated.into()]).unwrap();
    let (answer, fresh) = read();
    assert_eq!(answer.reached, Some(true));
    assert!(fresh.pending.is_empty());
    assert_eq!(fresh.completion.queued_count, 1);

    ix.writer()
        .set_queue(&[unrelated.into(), requested[0].clone()])
        .unwrap();
    let (answer, fresh) = read();
    assert_eq!(answer.reached, Some(false));
    assert_eq!(fresh.pending, [path]);
    assert_eq!(fresh.completion.queued_count, 2);
    assert_eq!(answer.graph_version, min.graph_version);

    ix.update(&requested).unwrap();
    let (answer, fresh) = read();
    assert_eq!(answer.reached, Some(true));
    assert!(fresh.pending.is_empty());
    assert_eq!(fresh.completion.queued_count, 1);
}

/// A meta value as one snapshot holds it.
fn meta_value(conn: &Connection, key: &str) -> store::Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten())
}

#[test]
fn revision15_persisted_stat_marker_gates_every_current_reader() {
    let base = common::temp_fixture("persisted-stat-marker");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "item.toy", "def item\n");
    let mut ix = indexer(&root, &data);
    ix.sweep().unwrap();
    let mut tx = ix.writer().begin().unwrap();
    tx.set_meta("watch_stat_pending", "true").unwrap();
    tx.commit().unwrap();
    drop(ix);
    let root_handle = Root::new(&root).unwrap();
    let mut reader = Reader::open(&data).unwrap();

    // Before the watcher starts, each reader is checked on its own final snapshot.
    let health = reader.read(completion).unwrap();
    assert_eq!(health.value.index_state(), "building", "{health:?}");
    let min = MinVersion {
        db_epoch: health.db_epoch.clone(),
        graph_version: health.graph_version,
    };
    let raw = reader.read_min(&min, Duration::ZERO, completion).unwrap();
    assert_eq!(raw.reached, Some(false), "{raw:?}");
    let (fresh, _) = read_fresh(
        &mut reader,
        &root_handle,
        &[],
        Some(&min),
        Duration::ZERO,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(fresh.reached, Some(false));
    assert!(matches!(
        reader.read_current(|_, _| Ok(())),
        Err(StoreError::InputPending(_))
    ));
    assert!(matches!(
        reader.read_current_min(&min, Duration::ZERO, |_, _| Ok(())),
        Err(StoreError::InputPending(_))
    ));

    let mut ix = Indexer::new(
        root_handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        Toy,
    );
    let (_send, events) = event_channel();
    let stop = AtomicBool::new(false);
    run_ready(&mut ix, events, &Timing::default(), &stop, || {
        stop.store(true, Ordering::Relaxed)
    })
    .unwrap();
    let after = reader
        .read(|conn| Ok((completion(conn)?, meta_value(conn, "watch_stat_pending")?)))
        .unwrap();
    assert_eq!(after.value.0.index_state(), "ready", "{after:?}");
    assert_eq!(after.value.1, None, "{after:?}");
    drop(reader);
    drop(ix);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
const SENTINEL: &str = "sentinel-published.toy";
#[cfg(windows)]
const CANARY: &str = "quiet.toy";
#[cfg(windows)]
const OLD_CANARY: &str = "def oldcanary\nuse oldcanary\n";
#[cfg(windows)]
const NEW_CANARY: &str = "def newcanary\nuse newcanary\n";
#[cfg(windows)]
const OLD_CANARY_SYMBOL: &str = "symbol\t\"quiet.toy\"\t\"toy_def\"\t\"oldcanary\"";

/// Starts a watcher on its own thread; with barrier, returns after its startup barrier.
#[cfg(windows)]
fn start_watch<E: Extractor + Send + 'static>(
    mut ix: Indexer<E>,
    sweep_every: Duration,
    barrier: bool,
) -> (
    EventSender,
    Arc<AtomicBool>,
    std::thread::JoinHandle<store::Result<()>>,
) {
    let (send, events) = event_channel();
    let (ready, started) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        run_ready(
            &mut ix,
            events,
            &Timing {
                sweep_every,
                ..Timing::default()
            },
            &worker_stop,
            || {
                let _ = ready.send(());
            },
        )
    });
    if barrier {
        started.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    (send, stop, worker)
}

#[cfg(windows)]
fn finish(stop: Arc<AtomicBool>, worker: std::thread::JoinHandle<store::Result<()>>) {
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap().unwrap();
}

/// A name-only event whose paths are spelled under the root handle's path, one component at a time.
#[cfg(windows)]
fn event(kind: notify::EventKind, root: &Root, rels: &[&str]) -> notify::Event {
    rels.iter().fold(notify::Event::new(kind), |event, rel| {
        event.add_path(
            rel.split('/')
                .fold(root.path().to_path_buf(), |path, name| path.join(name)),
        )
    })
}

#[cfg(windows)]
fn modify_data() -> notify::EventKind {
    use notify::event::{DataChange, ModifyKind};
    notify::EventKind::Modify(ModifyKind::Data(DataChange::Any))
}

#[cfg(windows)]
fn rename_both() -> notify::EventKind {
    use notify::event::{ModifyKind, RenameMode};
    notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both))
}

#[cfg(windows)]
fn rewrite_same_stat(path: &Path, text: &str) {
    let before = std::fs::metadata(path).unwrap();
    rewrite_keeping_stats(path, text);
    let after = std::fs::metadata(path).unwrap();
    assert_eq!(before.len(), after.len(), "{path:?}");
    assert_eq!(
        before.modified().unwrap(),
        after.modified().unwrap(),
        "{path:?}"
    );
}

/// One read transaction at the observation cut, plus whether any polled snapshot had watch recovery pending.
#[cfg(windows)]
#[derive(Debug)]
#[allow(dead_code)] // Each regression reads only the parts of the cut it asserts.
struct Cut {
    graph_version: u64,
    completion: store::Completion,
    recovery: Option<String>,
    stat: Option<String>,
    head: Option<String>,
    dump: String,
    recovery_sampled: bool,
}

/// Polls until one snapshot holds the sentinel symbol (and, with ready, is ready) and returns that snapshot.
#[cfg(windows)]
fn cut_at(reader: &mut Reader, symbol: &str, ready: bool) -> Cut {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut recovery_sampled = false;
    loop {
        let answer = reader
            .read(|conn| {
                Ok((
                    completion(conn)?,
                    meta_value(conn, "watch_recovery_pending")?,
                    meta_value(conn, "watch_stat_pending")?,
                    meta_value(conn, "head")?,
                    store::dump(conn)?,
                ))
            })
            .unwrap();
        let (completion, recovery, stat, head, dump) = answer.value;
        recovery_sampled |= recovery.as_deref() == Some("true");
        if dump.contains(&format!("\"{symbol}\""))
            && (!ready || completion.index_state() == "ready")
        {
            return Cut {
                graph_version: answer.graph_version,
                completion,
                recovery,
                stat,
                head,
                dump,
                recovery_sampled,
            };
        }
        assert!(
            Instant::now() < deadline,
            "observation cut never reached: {completion:?}, recovery {recovery:?}, stat {stat:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What the first attempt to resolve a site after a batch ran under.
#[cfg(windows)]
#[derive(Debug, PartialEq)]
enum Observed {
    /// It paused with watch recovery persisted: positive evidence of full recovery.
    Recovering,
    /// It paused without watch recovery persisted.
    OrdinaryFirst,
    /// No resolution paused within 5 s, or the pause expired before the marker was read: no evidence either way.
    Inconclusive,
}

/// The observation, or an observer failure that is never reported as a product result.
#[cfg(windows)]
fn conclusive(observed: Observed) -> Observed {
    assert_ne!(
        observed,
        Observed::Inconclusive,
        "observer inconclusive: no held resolution was read"
    );
    observed
}

/// Sends a batch while the first resolution of any attempt is held (the first extraction under `ExtractionHold`), and
/// reports what that attempt ran under. The pause needs a resolution site, so the graph must hold one (each user rewrites
/// a site's file with the same stat).
#[cfg(windows)]
fn recovery_during_graph_work(reader: &mut Reader, hook: &Hook, send: impl FnOnce()) -> Observed {
    let sites: i64 = reader
        .read(|conn| Ok(conn.query_row("SELECT count(*) FROM sites", [], |row| row.get(0))?))
        .unwrap()
        .value;
    assert!(
        sites > 0,
        "observer prerequisite: the graph has no resolution site"
    );
    let (arrived, proceed) = arm(hook);
    send();
    let observed = match arrived.recv_timeout(Duration::from_secs(5)) {
        Err(_) => Observed::Inconclusive,
        Ok(()) => {
            let recovery = reader
                .read(|conn| meta_value(conn, "watch_recovery_pending"))
                .unwrap()
                .value;
            // A second message is the hold's expiry notice: the read may have seen a later attempt's state.
            if arrived.try_recv().is_ok() {
                Observed::Inconclusive
            } else if recovery.as_deref() == Some("true") {
                Observed::Recovering
            } else {
                Observed::OrdinaryFirst
            }
        }
    };
    hook.lock().unwrap().take();
    let _ = proceed.send(());
    observed
}

#[cfg(windows)]
fn toy_watch(
    root: &Root,
    data: &Path,
    sweep_every: Duration,
) -> (
    EventSender,
    Arc<AtomicBool>,
    std::thread::JoinHandle<store::Result<()>>,
) {
    let ix = Indexer::new(root.clone(), Writer::open(data).unwrap().unwrap(), Toy);
    start_watch(ix, sweep_every, true)
}

#[cfg(windows)]
fn paused_watch(
    root: &Root,
    data: &Path,
    hook: &Hook,
    sweep_every: Duration,
) -> (
    EventSender,
    Arc<AtomicBool>,
    std::thread::JoinHandle<store::Result<()>>,
) {
    let ix = Indexer::new(
        root.clone(),
        Writer::open(data).unwrap().unwrap(),
        PausingToy(hook.clone()),
    );
    start_watch(ix, sweep_every, true)
}

/// Waits until a.toy's removal is published (at most 5 s), then 1 s more, longer than the 300 ms debounce of a follow-up
/// attempt, and reads the recorded HEAD and the dump together. Without another input, any HEAD recorded by then is the
/// removal route's own. The trace twin observes to the loop's idle wait; this read is corroboration.
#[cfg(windows)]
fn removal_cut(reader: &mut Reader) -> (Option<String>, String) {
    wait(|| {
        !reader
            .read(store::dump)
            .unwrap()
            .value
            .contains("\"removeda\"")
    });
    std::thread::sleep(Duration::from_secs(1));
    reader
        .read(|conn| Ok((meta_value(conn, "head")?, store::dump(conn)?)))
        .unwrap()
        .value
}

/// The observer's expiry notice: an expired hold sends a second arrival before resolving; a released one does not.
#[cfg(windows)]
#[test]
fn revision15_pausing_toy_reports_an_expired_hold_only_on_expiry() {
    let base = common::temp_fixture("pausing-toy-expiry");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "item.toy", "def item\n");
    put(&root, "user.toy", "use item\n");
    let root_handle = Root::new(&root).unwrap();
    let hook = Hook::default();
    let (send, stop, worker) = paused_watch(&root_handle, &data, &hook, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    let mut published = |symbol: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let dump = reader.read(store::dump).unwrap().value;
            if dump.contains(&format!("\"{symbol}\"")) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let edit = |symbol: &str| {
        put(&root, "user.toy", format!("use item\ndef {symbol}\n"));
        send.send(Ok(event(modify_data(), &root_handle, &["user.toy"])))
            .unwrap();
    };

    // The hold is never released: the release sender stays alive until the edit is published.
    let (arrived, withheld) = arm(&hook);
    edit("firstedit");
    let first_paused = arrived.recv_timeout(Duration::from_secs(5));
    let expiry = arrived.recv_timeout(Duration::from_secs(10));
    let first_published = published("firstedit");
    drop(withheld);

    let (arrived, release) = arm(&hook);
    edit("secondedit");
    let second_paused = arrived.recv_timeout(Duration::from_secs(5));
    let _ = release.send(());
    let second_published = published("secondedit");
    let notice_after_release = arrived.try_recv();
    finish(stop, worker);
    common::evidence(
        &base,
        &format!(
            "first paused: {first_paused:?}\nexpiry notice: {expiry:?}\nfirst published: {first_published}\nsecond paused: {second_paused:?}\nsecond published: {second_published}\nnotice after release: {notice_after_release:?}\n"
        ),
    );
    assert_eq!(
        first_paused,
        Ok(()),
        "fixture: the first edit did not pause"
    );
    assert_eq!(expiry, Ok(()), "an expired hold sent no notice");
    assert!(first_published, "the worker did not resume after expiry");
    assert_eq!(
        second_paused,
        Ok(()),
        "fixture: the second edit did not pause"
    );
    assert!(second_published, "the released edit was not published");
    assert!(
        notice_after_release.is_err(),
        "a released hold sent an expiry notice"
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

/// Locks HEAD and reports it, so the recorded HEAD fails and its retry waits for the periodic deadline.
#[cfg(windows)]
fn fail_head(send: &EventSender, root: &Root, reader: &mut Reader) -> std::fs::File {
    use provemap_engine::store::RehashOwed;
    use std::os::windows::fs::OpenOptionsExt;

    let held = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.path().join(".git").join("HEAD"))
        .unwrap();
    send.send(Ok(event(modify_data(), root, &[".git/HEAD"])))
        .unwrap();
    wait(|| reader.read(completion).unwrap().value.rehash_owed == Some(RehashOwed::Unavailable));
    held
}

#[cfg(windows)]
#[test]
fn revision15_name_only_short_shaped_removal_keeps_the_same_stat_canary() {
    use notify::event::RemoveKind;

    let base = common::temp_fixture("removal-canary");
    let (root, data) = (base.join("root"), base.join("data"));
    let removed = [
        ("a.toy", "removeda"),
        ("src/foo.toy", "removedfoo"),
        ("unaliased-longname-control.toy", "removedcontrol"),
    ];
    for (rel, symbol) in removed {
        put(&root, rel, format!("def {symbol}\n"));
    }
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = toy_watch(&root_handle, &data, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    let baseline = reader.read_current(|conn, _| store::dump(conn)).unwrap();
    for (_, symbol) in removed {
        assert!(baseline.value.contains(&format!("\"{symbol}\"")));
    }
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    for (rel, _) in removed {
        std::fs::remove_file(root.join(rel)).unwrap();
    }
    put(&root, SENTINEL, "def published\n");
    send.send(Ok(event(
        notify::EventKind::Remove(RemoveKind::Any),
        &root_handle,
        &["a.toy", "unaliased-longname-control.toy"],
    )))
    .unwrap();
    send.send(Ok(event(
        notify::EventKind::Remove(RemoveKind::File),
        &root_handle,
        &["src/foo.toy"],
    )))
    .unwrap();
    send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
        .unwrap();
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    for (_, symbol) in removed {
        assert!(!cut.dump.contains(&format!("\"{symbol}\"")), "{symbol}");
    }
    assert!(
        !cut.recovery_sampled,
        "a snapshot had watch recovery pending"
    );
    assert!(
        cut.dump.contains(OLD_CANARY_SYMBOL),
        "the unreported same-stat canary was reread:\n{}",
        cut.dump
    );
    // Equality with the restored tree: the withheld canary bytes are put back with the same stat.
    rewrite_same_stat(&root.join(CANARY), OLD_CANARY);
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_removal_does_not_move_a_failed_head_deadline() {
    use notify::event::RemoveKind;

    let base = common::temp_fixture("removal-failed-head");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, "a.toy", "def removeda\n");
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = toy_watch(&root_handle, &data, Duration::from_secs(60));
    let mut reader = Reader::open(&data).unwrap();
    let held = fail_head(&send, &root_handle, &mut reader);
    drop(held);
    assert!(
        reader
            .read(store::dump)
            .unwrap()
            .value
            .contains("\"removeda\""),
        "fixture: the removed file was not indexed"
    );
    put(&root, ".git/HEAD", "changed\n");
    std::fs::remove_file(root.join("a.toy")).unwrap();
    // No ordinary sentinel edit, which may read HEAD: the cut is the removal's own publication.
    send.send(Ok(event(
        notify::EventKind::Remove(RemoveKind::Any),
        &root_handle,
        &["a.toy"],
    )))
    .unwrap();
    let (head, dump) = removal_cut(&mut reader);
    finish(stop, worker);
    common::evidence(&base, &format!("head: {head:?}\ndump:\n{dump}\n"));
    assert_eq!(
        head.as_deref(),
        Some("original"),
        "the failed HEAD was probed before its periodic deadline:\n{dump}"
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_alias_capable_create_target_uses_full_recovery() {
    use notify::event::CreateKind;

    let base = common::temp_fixture("create-target");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let hook = Hook::default();
    let (send, stop, worker) = paused_watch(&root_handle, &data, &hook, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    put(&root, "c.toy", "def cnew\nuse cnew\n");
    put(&root, SENTINEL, "def published\n");
    let recovery = recovery_during_graph_work(&mut reader, &hook, || {
        send.send(Ok(event(
            notify::EventKind::Create(CreateKind::File),
            &root_handle,
            &["c.toy"],
        )))
        .unwrap();
        send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
            .unwrap();
    });
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "the unverified alias-capable target took named ordinary work"
    );
    assert!(cut.dump.contains("\"cnew\""));
    assert_ne!(cut.recovery.as_deref(), Some("true"));
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_alias_capable_rename_target_uses_full_recovery() {
    let base = common::temp_fixture("rename-target");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def amoved\nuse amoved\n");
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let hook = Hook::default();
    let (send, stop, worker) = paused_watch(&root_handle, &data, &hook, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    std::fs::rename(root.join("a.toy"), root.join("b.toy")).unwrap();
    put(&root, SENTINEL, "def published\n");
    let recovery = recovery_during_graph_work(&mut reader, &hook, || {
        send.send(Ok(event(rename_both(), &root_handle, &["a.toy", "b.toy"])))
            .unwrap();
        send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
            .unwrap();
    });
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "the unverified alias-capable target took named work"
    );
    assert!(!cut.dump.contains("\"a.toy\""), "{}", cut.dump);
    assert!(cut.dump.contains("\"b.toy\""), "{}", cut.dump);
    assert_ne!(cut.recovery.as_deref(), Some("true"));
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_long_name_rename_keeps_target_read_and_canary() {
    let base = common::temp_fixture("long-rename");
    let (root, data) = (base.join("root"), base.join("data"));
    let (old, new) = ("unaliased-longname-a.toy", "unaliased-longname-b.toy");
    put(&root, old, "def longmoved\n");
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = toy_watch(&root_handle, &data, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    std::fs::rename(root.join(old), root.join(new)).unwrap();
    put(&root, SENTINEL, "def published\n");
    send.send(Ok(event(rename_both(), &root_handle, &[old, new])))
        .unwrap();
    send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
        .unwrap();
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert!(!cut.dump.contains(&format!("\"{old}\"")), "{}", cut.dump);
    assert!(cut.dump.contains(&format!("\"{new}\"")), "{}", cut.dump);
    assert!(
        cut.dump.contains(OLD_CANARY_SYMBOL),
        "the unreported same-stat canary was reread:\n{}",
        cut.dump
    );
    // Equality with the restored tree: the withheld canary bytes are put back with the same stat.
    rewrite_same_stat(&root.join(CANARY), OLD_CANARY);
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_alias_capable_directory_target_recovers() {
    let base = common::temp_fixture("alias-directory-target");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "olddir/item.toy", "def itemold\nuse itemold\n");
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let hook = Hook::default();
    let (send, stop, worker) = paused_watch(&root_handle, &data, &hook, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join("olddir/item.toy"), "def itemnew\nuse itemnew\n");
    std::fs::rename(root.join("olddir"), root.join("newdir")).unwrap();
    put(&root, SENTINEL, "def published\n");
    let recovery = recovery_during_graph_work(&mut reader, &hook, || {
        send.send(Ok(event(
            rename_both(),
            &root_handle,
            &["olddir", "newdir"],
        )))
        .unwrap();
        send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
            .unwrap();
    });
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "the unverified directory target took named work"
    );
    assert!(cut.dump.contains("\"itemnew\""), "{}", cut.dump);
    assert!(!cut.dump.contains("\"olddir/item.toy\""), "{}", cut.dump);
    assert_ne!(cut.recovery.as_deref(), Some("true"));
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_long_directory_target_reads_same_stat_children() {
    let base = common::temp_fixture("long-directory-target");
    let (root, data) = (base.join("root"), base.join("data"));
    let (old, new) = (
        "unaliased-long-directory-old",
        "unaliased-long-directory-new",
    );
    let child = "unaliased-long-child.toy";
    put(&root, &format!("{old}/{child}"), "def childold\n");
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = toy_watch(&root_handle, &data, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join(old).join(child), "def childnew\n");
    std::fs::rename(root.join(old), root.join(new)).unwrap();
    put(&root, SENTINEL, "def published\n");
    send.send(Ok(event(rename_both(), &root_handle, &[old, new])))
        .unwrap();
    send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
        .unwrap();
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert!(
        cut.dump.contains("\"childnew\""),
        "the same-stat child of the directory target was not reread:\n{}",
        cut.dump
    );
    assert!(
        !cut.dump.contains(&format!("\"{old}/{child}\"")),
        "{}",
        cut.dump
    );
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_head_alias_for_another_file_is_not_head() {
    let base = common::temp_fixture("head-alias");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/longheadfile", "aliased\n");
    put(&root, "a.toy", "def a\n");
    common::set_short_name(&root.join(".git").join("longheadfile"), "HEAD");
    let root_handle = Root::new(&root).unwrap();
    assert_eq!(
        root_handle.disk_rel(".git/HEAD").as_deref(),
        Some(".git/longheadfile")
    );
    let mut ix = Indexer::new(root_handle, Writer::open(&data).unwrap().unwrap(), Toy);
    let head = ix.head();
    ix.sweep().unwrap();
    let recorded = ix.writer().head().unwrap();
    drop(ix);
    common::evidence(
        &base,
        &format!(
            "head read: {head:?}
recorded head: {recorded:?}
"
        ),
    );
    // Known absence and a permanent refusal both keep the alias target from being read as HEAD.
    assert!(
        matches!(
            head,
            Ok(None) | Err(provemap_engine::confine::ReadError::Refused(_))
        ),
        "{head:?}"
    );
    assert_eq!(recorded, None);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_genuine_lexical_head_deletion_keeps_head_signal_and_retry() {
    use notify::event::RemoveKind;

    let base = common::temp_fixture("lexical-head-deletion");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = toy_watch(&root_handle, &data, Duration::from_secs(30));
    let mut reader = Reader::open(&data).unwrap();
    std::fs::remove_file(root.join(".git/HEAD")).unwrap();
    put(&root, SENTINEL, "def published\n");
    send.send(Ok(event(
        notify::EventKind::Remove(RemoveKind::Any),
        &root_handle,
        &[".git/HEAD"],
    )))
    .unwrap();
    send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
        .unwrap();
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert_eq!(cut.head, None, "{cut:?}");
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

/// A watched root whose recorded HEAD "original" is failing, with a same-stat canary that a full recovery rereads.
#[cfg(windows)]
struct FailedHead {
    base: std::path::PathBuf,
    root: std::path::PathBuf,
    root_handle: Root,
    reader: Reader,
    hook: Hook,
    send: EventSender,
    stop: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<store::Result<()>>,
}

#[cfg(windows)]
fn failed_head(case: &str, setup: impl FnOnce(&Path)) -> FailedHead {
    let base = common::temp_fixture(case);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    setup(&root);
    let root_handle = Root::new(&root).unwrap();
    let hook = Hook::default();
    let ix = Indexer::new(
        root_handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        ExtractionHold(hook.clone()),
    );
    let (send, stop, worker) = start_watch(ix, Duration::from_secs(60), true);
    let mut reader = Reader::open(&data).unwrap();
    let held = fail_head(&send, &root_handle, &mut reader);
    drop(held);
    FailedHead {
        base,
        root,
        root_handle,
        reader,
        hook,
        send,
        stop,
        worker,
    }
}

/// Sends removals of old endpoints and the sentinel; returns whether full recovery ran, the recorded HEAD at the cut and
/// the fixture, which the caller removes only after its assertions pass.
#[cfg(windows)]
fn remove_old_endpoints(
    mut f: FailedHead,
    rels: &[&str],
) -> (Observed, Option<String>, std::path::PathBuf) {
    use notify::event::RemoveKind;

    rewrite_same_stat(&f.root.join(CANARY), NEW_CANARY);
    put(&f.root, SENTINEL, "def published\n");
    let (send, root_handle) = (&f.send, &f.root_handle);
    let recovery = recovery_during_graph_work(&mut f.reader, &f.hook, || {
        send.send(Ok(event(
            notify::EventKind::Remove(RemoveKind::Any),
            root_handle,
            rels,
        )))
        .unwrap();
        send.send(Ok(event(modify_data(), root_handle, &[SENTINEL])))
            .unwrap();
    });
    let cut = cut_at(&mut f.reader, "published", false);
    finish(f.stop, f.worker);
    drop(f.reader);
    let aliases: Vec<_> = rels
        .iter()
        .map(|rel| (rel, f.root_handle.disk_rel(rel)))
        .collect();
    common::evidence(
        &f.base,
        &format!(
            "recovery observed: {recovery:?}
event paths: {aliases:?}
cut: {cut:?}
"
        ),
    );
    (recovery, cut.head, f.base)
}

#[cfg(windows)]
#[test]
fn revision15_aliased_parent_head_deletion_defers_control_without_early_probe() {
    let f = failed_head("aliased-parent-head", |root| {
        common::set_short_name(&root.join(".git"), "GITMETA");
    });
    assert_eq!(f.root_handle.disk_rel("GITMETA").as_deref(), Some(".git"));
    std::fs::remove_file(f.root.join(".git/HEAD")).unwrap();
    let (recovery, head, base) = remove_old_endpoints(f, &["GITMETA/HEAD"]);
    assert_eq!(
        head.as_deref(),
        Some("original"),
        "the aliased HEAD deletion was probed before the periodic deadline"
    );
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "the aliased control endpoint did not take full recovery"
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_alias_for_a_different_entry_is_neither_head_retry_nor_dismissed() {
    let f = failed_head("alias-different-entry", |root| {
        put(root, "not-a-git-directory/HEAD", "notgit\n");
        common::set_short_name(&root.join("not-a-git-directory"), "GITMETA");
    });
    assert_eq!(
        f.root_handle.disk_rel("GITMETA").as_deref(),
        Some("not-a-git-directory")
    );
    put(&f.root, ".git/HEAD", "changed\n");
    std::fs::remove_file(f.root.join("not-a-git-directory/HEAD")).unwrap();
    let (recovery, head, base) = remove_old_endpoints(f, &["GITMETA/HEAD"]);
    assert_eq!(
        head.as_deref(),
        Some("original"),
        "an alias for another entry retried HEAD before the periodic deadline"
    );
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "an alias-spelled control endpoint was dismissed"
    );
    std::fs::remove_dir_all(base).unwrap();
}

/// One direction of a control parent's alias moving between `.git` and another directory after HEAD failed.
#[cfg(windows)]
fn control_parent_rebinding(case: &str, first: &str, last: &str) {
    let f = failed_head(case, |root| {
        put(root, "other-directory/HEAD", "other\n");
        put(root, "other-directory/gone.toy", "def gone\n");
        common::set_short_name(&root.join(first), "GITMETA");
    });
    put(&f.root, ".git/HEAD", "changed\n");
    std::fs::remove_file(f.root.join("other-directory/gone.toy")).unwrap();
    common::set_short_name(&f.root.join(first), "");
    common::set_short_name(&f.root.join(last), "GITMETA");
    assert_eq!(f.root_handle.disk_rel("GITMETA").as_deref(), Some(last));
    let (recovery, head, base) = remove_old_endpoints(f, &["GITMETA/HEAD", "GITMETA/gone.toy"]);
    assert_eq!(
        head.as_deref(),
        Some("original"),
        "{case}: HEAD was probed before the periodic deadline"
    );
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "{case}: a plausible control endpoint completed without full recovery"
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_rebinding_git_alias_to_other_defers_head() {
    control_parent_rebinding("rebind-git-to-other", ".git", "other-directory");
}

#[cfg(windows)]
#[test]
fn revision15_rebinding_other_alias_to_git_defers_head() {
    control_parent_rebinding("rebind-other-to-git", "other-directory", ".git");
}

#[cfg(windows)]
#[test]
fn revision15_unresolvable_old_control_parent_escalates_with_deferred_check() {
    let f = failed_head("unresolvable-control-parent", |root| {
        common::set_short_name(&root.join(".git"), "GITMETA");
    });
    put(&f.root, ".git/HEAD", "changed\n");
    common::set_short_name(&f.root.join(".git"), "");
    assert_eq!(f.root_handle.disk_rel("GITMETA"), None);
    let (recovery, head, base) = remove_old_endpoints(f, &["GITMETA/HEAD"]);
    assert_eq!(
        head.as_deref(),
        Some("original"),
        "the deferred control check ran before the periodic deadline"
    );
    assert_eq!(
        conclusive(recovery),
        Observed::Recovering,
        "an unresolvable control parent did not take full recovery"
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_unrelated_short_shaped_old_path_never_probes_head() {
    use notify::event::RemoveKind;

    let base = common::temp_fixture("unrelated-short-old-path");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "original\n");
    put(&root, "a.toy", "def removeda\n");
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let (send, stop, worker) = toy_watch(&root_handle, &data, Duration::from_secs(60));
    let mut reader = Reader::open(&data).unwrap();
    let held = fail_head(&send, &root_handle, &mut reader);
    drop(held);
    assert!(
        reader
            .read(store::dump)
            .unwrap()
            .value
            .contains("\"removeda\""),
        "fixture: the removed file was not indexed"
    );
    put(&root, ".git/HEAD", "changed\n");
    std::fs::remove_file(root.join("a.toy")).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    // No ordinary sentinel edit, which may read HEAD: the cut is the removal's own publication.
    send.send(Ok(event(
        notify::EventKind::Remove(RemoveKind::Any),
        &root_handle,
        &["a.toy"],
    )))
    .unwrap();
    let (head, dump) = removal_cut(&mut reader);
    finish(stop, worker);
    common::evidence(&base, &format!("head: {head:?}\ndump:\n{dump}\n"));
    assert_eq!(
        head.as_deref(),
        Some("original"),
        "an unrelated old path probed HEAD early:\n{dump}"
    );
    assert!(
        dump.contains(OLD_CANARY_SYMBOL),
        "an unrelated old path forced full recovery:\n{dump}"
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}

/// Regression 1: A's alias moves to another owner after A's same-stat rewrite; one name-only batch then names the
/// alias spelling and the sentinel. Returns the cut, an independent full build and, with a hook, whether full
/// recovery ran.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn rebinding(
    case: &str,
    files: &[(&str, &str)],
    owner: &str,
    alias: &str,
    a: (&str, &str),
    rebind: impl FnOnce(&Path, &Root),
    event_rel: &str,
    hook: Option<&Hook>,
) -> (Cut, String, Option<Observed>, std::path::PathBuf) {
    let base = common::temp_fixture(case);
    let (root, data) = (base.join("root"), base.join("data"));
    for (rel, text) in files {
        put(&root, rel, text);
    }
    put(&root, SENTINEL, "def initial\n");
    common::set_short_name(&root.join(owner), alias);
    let root_handle = Root::new(&root).unwrap();
    assert_eq!(root_handle.disk_rel(alias).as_deref(), Some(owner));
    let (send, stop, worker) = match hook {
        Some(hook) => paused_watch(&root_handle, &data, hook, Duration::from_secs(30)),
        None => toy_watch(&root_handle, &data, Duration::from_secs(30)),
    };
    let mut reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join(a.0), a.1);
    rebind(&root, &root_handle);
    put(&root, SENTINEL, "def published\n");
    let batch = || {
        send.send(Ok(event(
            modify_data(),
            &root_handle,
            &[event_rel, SENTINEL],
        )))
        .unwrap()
    };
    let recovery = match hook {
        Some(hook) => Some(recovery_during_graph_work(&mut reader, hook, batch)),
        None => {
            batch();
            None
        }
    };
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    let full = full_dump(&root, &base.join("full"));
    drop(reader);
    common::evidence(
        &base,
        &format!(
            "alias {alias} -> {:?}\nevent {event_rel} -> {:?}\nrecovery observed: {recovery:?}\ncut: {cut:?}\nfull:\n{full}\n",
            root_handle.disk_rel(alias),
            root_handle.disk_rel(event_rel)
        ),
    );
    (cut, full, recovery, base)
}

#[cfg(windows)]
fn move_short_name(root: &Path, root_handle: &Root, from: &str, to: &str, alias: &str) {
    common::set_short_name(&root.join(from), "");
    common::set_short_name(&root.join(to), alias);
    assert_eq!(root_handle.disk_rel(alias).as_deref(), Some(to));
}

#[cfg(windows)]
#[test]
fn revision15_name_only_alias_rebound_to_ignored_b_recovers_same_stat_a() {
    let (cut, full, _, base) = rebinding(
        "rebound-ignored-b",
        &[
            (".gitignore", "ignored_b.toy\n"),
            ("longfilename_a.toy", "def aold\n"),
            ("ignored_b.toy", "def bignored\n"),
        ],
        "longfilename_a.toy",
        "SHORT.TOY",
        ("longfilename_a.toy", "def anew\n"),
        |root, root_handle| {
            move_short_name(
                root,
                root_handle,
                "longfilename_a.toy",
                "ignored_b.toy",
                "SHORT.TOY",
            )
        },
        "SHORT.TOY",
        None,
    );
    assert!(
        cut.dump.contains("\"anew\""),
        "A was not reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_alias_rebound_to_admitted_b_recovers_same_stat_a() {
    let (cut, full, _, base) = rebinding(
        "rebound-admitted-b",
        &[
            ("longfilename_a.toy", "def aold\n"),
            ("admitted_b.toy", "def bseed\n"),
        ],
        "longfilename_a.toy",
        "SHORT.TOY",
        ("longfilename_a.toy", "def anew\n"),
        |root, root_handle| {
            move_short_name(
                root,
                root_handle,
                "longfilename_a.toy",
                "admitted_b.toy",
                "SHORT.TOY",
            )
        },
        "SHORT.TOY",
        None,
    );
    assert!(
        cut.dump.contains("\"anew\""),
        "A was not reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_literal_short_toy_takes_the_alias_and_a_is_recovered() {
    let (cut, full, _, base) = rebinding(
        "rebound-literal",
        &[("longfilename_a.toy", "def aold\n")],
        "longfilename_a.toy",
        "SHORT.TOY",
        ("longfilename_a.toy", "def anew\n"),
        |root, root_handle| {
            common::set_short_name(&root.join("longfilename_a.toy"), "");
            put(root, "SHORT.TOY", "def literal\n");
            assert_eq!(
                root_handle.disk_rel("SHORT.TOY").as_deref(),
                Some("SHORT.TOY")
            );
        },
        "SHORT.TOY",
        None,
    );
    assert!(
        cut.dump.contains("\"anew\""),
        "A was not reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_name_only_parent_alias_moves_recovers_the_same_stat_child() {
    let (cut, full, _, base) = rebinding(
        "rebound-parent",
        &[
            ("longdirectory_a/item.toy", "def itemaold\n"),
            ("otherdir_b/item.toy", "def itembseed\n"),
        ],
        "longdirectory_a",
        "SHORTDIR",
        ("longdirectory_a/item.toy", "def itemanew\n"),
        |root, root_handle| {
            move_short_name(
                root,
                root_handle,
                "longdirectory_a",
                "otherdir_b",
                "SHORTDIR",
            )
        },
        "SHORTDIR/item.toy",
        None,
    );
    assert!(
        cut.dump.contains("\"itemanew\""),
        "A's child was not reread:\n{}",
        cut.dump
    );
    assert_eq!(cut.dump, full);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_busy_stat_transfer_holds_publication() {
    use notify::event::RemoveKind;

    let base = common::temp_fixture("busy-stat-transfer");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.toy", "def removeda\n");
    put(&root, CANARY, OLD_CANARY);
    put(&root, SENTINEL, "def initial\n");
    let root_handle = Root::new(&root).unwrap();
    let mut ix = Indexer::new(
        root_handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        Toy,
    );
    let tx = ix.writer().begin().unwrap();
    tx.conn().busy_timeout(Duration::ZERO).unwrap();
    tx.commit().unwrap();
    let (send, stop, worker) = start_watch(ix, Duration::from_millis(1500), true);
    let mut reader = Reader::open(&data).unwrap();
    let previous = reader.read(store::dump).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    std::fs::remove_file(root.join("a.toy")).unwrap();
    put(&root, SENTINEL, "def published\n");
    let lock = Connection::open(data.join("graph.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    send.send(Ok(event(
        notify::EventKind::Remove(RemoveKind::Any),
        &root_handle,
        &["a.toy"],
    )))
    .unwrap();
    send.send(Ok(event(modify_data(), &root_handle, &[SENTINEL])))
        .unwrap();
    // Hold the write lock while the batch is consumed: nothing may publish.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(reader.read(store::dump).unwrap(), previous);
    lock.execute_batch("ROLLBACK").unwrap();
    let cut = cut_at(&mut reader, "published", true);
    finish(stop, worker);
    assert!(!cut.dump.contains("\"removeda\""), "{}", cut.dump);
    assert!(
        !cut.recovery_sampled,
        "a snapshot had watch recovery pending"
    );
    assert_eq!(
        cut.stat, None,
        "the covering commit kept stat health pending"
    );
    assert!(
        cut.dump.contains(OLD_CANARY_SYMBOL),
        "the unreported same-stat canary was reread:\n{}",
        cut.dump
    );
    // Equality with the restored tree: the withheld canary bytes are put back with the same stat.
    rewrite_same_stat(&root.join(CANARY), OLD_CANARY);
    assert_eq!(cut.dump, full_dump(&root, &base.join("full")));
    drop(reader);
    // ROLLBACK ends the lock's transaction but keeps its database handles open until the connection closes.
    drop(lock);
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn revision15_unrelated_long_name_edit_commits_while_stat_health_stays_pending() {
    use provemap_engine::store::InputFailure;
    use provemap_engine::typescript::TypeScript;
    use std::os::windows::fs::OpenOptionsExt;

    let base = common::temp_fixture("long-name-edit-stat-pending");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"x":["./a.ts"]}}}"#,
    );
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    put(&root, "a.ts", "export function f() {}\n");
    let mut ix = common::ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let mut tx = ix.writer().begin().unwrap();
    tx.set_meta("watch_stat_pending", "true").unwrap();
    tx.commit().unwrap();
    drop(ix);
    let declaration = "node_modules/lib/index.d.ts";
    put(&root, declaration, "export {};\ndeclare module 'x' {}\n");
    let held = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.join(declaration))
        .unwrap();
    let root_handle = Root::new(&root).unwrap();
    let ix = Indexer::new(
        root_handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        TypeScript::default(),
    );
    let (send, stop, worker) = start_watch(ix, Duration::from_secs(60), false);
    let mut reader = Reader::open(&data).unwrap();
    wait(|| {
        reader
            .read(completion)
            .unwrap()
            .value
            .failed_inputs
            .get("node_modules")
            == Some(&InputFailure::ScanIoError)
    });
    put(&root, "unrelated-longname.ts", "export const fresh = 1;\n");
    send.send(Ok(event(
        modify_data(),
        &root_handle,
        &["unrelated-longname.ts"],
    )))
    .unwrap();
    let cut = cut_at(&mut reader, "fresh", false);
    let min = MinVersion {
        db_epoch: reader.read(|_| Ok(())).unwrap().db_epoch,
        graph_version: cut.graph_version,
    };
    let raw = reader.read_min(&min, Duration::ZERO, completion).unwrap();
    let current = reader.read_current(|_, _| Ok(()));
    finish(stop, worker);
    drop(held);
    assert_eq!(
        cut.completion.failed_inputs.get("node_modules"),
        Some(&InputFailure::ScanIoError),
        "{cut:?}"
    );
    assert_eq!(cut.stat.as_deref(), Some("true"), "{cut:?}");
    assert_eq!(raw.reached, Some(false), "{raw:?}");
    assert!(
        matches!(current, Err(StoreError::InputPending(_))),
        "{current:?}"
    );
    drop(reader);
    std::fs::remove_dir_all(base).unwrap();
}
