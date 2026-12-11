//! The product's data location (docs/architecture.md §2, spec B10): default-mode placement and refusals, the pin, the
//! initialization protocol, the owner record, admission and the placed writer and reader. Windows only (the product
//! refuses placement elsewhere).
//!
//! Trees live under the system temporary directory, not the checkout: default mode refuses git locations.
#![cfg(windows)]

use provemap_engine::confine::Root;
use provemap_engine::data_dir::{
    COMPONENTS, Hooks, INIT_WINDOW, Kind, OWNER_RECORD, Placement, Point, ProbeResult, Reason,
    data_dir, engine_id, overlaps, owner_record, repo_id,
};
use provemap_engine::store::{Reader, StoreError, Writer};
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, mpsc};
use std::time::{Duration, Instant};

#[allow(dead_code)]
mod store_support;
use store_support::{commit_version, facts_version};

struct Case {
    top: PathBuf,
    root: PathBuf,
    base: PathBuf,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

fn case(name: &str) -> Case {
    let top = std::env::temp_dir()
        .join(format!("provemap-s3-{}", std::process::id()))
        .join(name);
    let _ = fs::remove_dir_all(&top);
    let (root, base) = (top.join("root"), top.join("base"));
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&base).unwrap();
    fs::write(root.join("a.txt"), "x").unwrap();
    Case { top, root, base }
}

impl Case {
    fn root(&self) -> Root {
        Root::new(&self.root).unwrap()
    }
    fn placement(&self) -> Placement {
        Placement::External {
            base: self.base.clone(),
        }
    }
    fn engine(&self) -> String {
        engine_id(COMPONENTS)
    }
    fn data(&self) -> PathBuf {
        data_dir(
            &self.base,
            &self.root().path().to_string_lossy(),
            &self.engine(),
        )
    }
    fn record(&self) -> Vec<u8> {
        owner_record(
            &repo_id(&self.root().path().to_string_lossy()),
            &self.engine(),
        )
    }
    fn open(&self) -> Result<Option<Writer>, StoreError> {
        Writer::open_placed(&self.root(), &self.placement(), &self.engine())
    }
    fn open_as(&self, engine: &str) -> Result<Option<Writer>, StoreError> {
        Writer::open_placed(&self.root(), &self.placement(), engine)
    }
    fn open_with(&self, hooks: &Hooks<'_>) -> Result<Option<Writer>, StoreError> {
        Writer::open_placed_with(&self.root(), &self.placement(), &self.engine(), hooks)
    }
}

fn reason<T>(result: &Result<T, StoreError>) -> Option<Reason> {
    match result {
        Err(StoreError::Placement(p)) => p.reason(),
        _ => None,
    }
}

#[track_caller]
fn assert_refused<T>(result: Result<T, StoreError>, want: Reason) {
    let shown = match &result {
        Ok(_) => "opened".to_string(),
        Err(e) => e.to_string(),
    };
    assert_eq!(reason(&result), Some(want), "got {shown}");
}

/// Every entry under `dir`, with file bytes; a link or junction is listed, never followed. Any I/O failure panics:
/// two equal snapshots must come from reading everything, not from failing to read.
fn snapshot(dir: &Path) -> Vec<(String, String)> {
    snapshot_with(dir, &|_| false)
}

/// Like [`snapshot`], but a path for which `skip` is true is listed as skipped and neither read nor entered (a
/// directory a creator holds exclusively, a file SQLite keeps mapped).
fn snapshot_with(dir: &Path, skip: &dyn Fn(&Path) -> bool) -> Vec<(String, String)> {
    fn walk(dir: &Path, rel: &str, skip: &dyn Fn(&Path) -> bool, out: &mut Vec<(String, String)>) {
        let entries = fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("snapshot: cannot list {}: {e}", dir.display()));
        for e in entries {
            let e = e.unwrap();
            let name = format!("{rel}/{}", e.file_name().to_string_lossy());
            let meta = fs::symlink_metadata(e.path()).unwrap();
            if skip(&e.path()) {
                out.push((name, "skipped".into()));
            } else if meta.file_attributes() & 0x400 != 0 {
                out.push((name, "link".into()));
            } else if meta.is_dir() {
                out.push((name.clone(), "dir".into()));
                walk(&e.path(), &name, skip, out);
            } else {
                let bytes = fs::read(e.path()).unwrap_or_else(|err| {
                    panic!("snapshot: cannot read {}: {err}", e.path().display())
                });
                out.push((name, format!("file {bytes:?}")));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", skip, &mut out);
    out.sort();
    out
}

fn same(a: &Path, b: &Path) -> bool {
    let f = |p: &Path| {
        p.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_lowercase()
    };
    f(a) == f(b)
}

fn junction(link: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    let status = Command::new("pwsh")
        .args(["-NoProfile", "-Command"])
        .arg(format!(
            "New-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",
            link.display(),
            target.display()
        ))
        .status()
        .unwrap();
    assert!(status.success(), "junction fixture");
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_lowercase())
        .collect();
    v.sort();
    v
}

#[test]
fn a1_a_clean_machine_gets_the_base_the_repo_dir_and_a_labelled_engine_dir() {
    let c = case("a1");
    let w = c.open().unwrap().expect("lease");
    let data = c.data();
    assert_eq!(
        fs::read(c.base.join("provemap").join(".gitignore")).unwrap(),
        b"*\n"
    );
    assert_eq!(fs::read(data.join(OWNER_RECORD)).unwrap(), c.record());
    assert_eq!(
        names(&data),
        [
            "graph.db",
            "graph.db-shm",
            "graph.db-wal",
            "owner.record",
            "writer.lock"
        ]
    );
    drop(w);
}

#[test]
fn a3_an_existing_base_is_used_as_found() {
    let c = case("a3");
    fs::create_dir_all(c.base.join("provemap").join("mine")).unwrap();
    fs::write(c.base.join("provemap").join("note.txt"), "keep").unwrap();
    let w = c.open().unwrap().expect("lease");
    drop(w);
    assert_eq!(
        fs::read(c.base.join("provemap").join("note.txt")).unwrap(),
        b"keep"
    );
    assert!(c.base.join("provemap").join("mine").is_dir());
    assert!(
        !c.base.join("provemap").join(".gitignore").exists(),
        "an existing base gets no first file"
    );
}

#[test]
fn a4_a_data_location_inside_the_root_is_refused_and_nothing_is_created() {
    let mut c = case("a4");
    c.base = c.root.join("inner");
    fs::create_dir_all(&c.base).unwrap();
    let before = snapshot(&c.top);
    assert_refused(c.open(), Reason::InsideRoot);
    assert_refused(
        Reader::open_placed(&c.root(), &c.placement(), &c.engine()),
        Reason::InsideRoot,
    );
    assert_eq!(snapshot(&c.top), before);
}

#[test]
fn a5_overlap_is_equal_contains_or_inside_by_folded_components() {
    let p = |s: &str| PathBuf::from(s);
    assert!(overlaps(&p(r"C:\A\B"), &p(r"c:\a\b")).unwrap());
    assert!(overlaps(&p(r"C:\A\B\C"), &p(r"C:\A\B")).unwrap());
    assert!(overlaps(&p(r"C:\A"), &p(r"C:\a\b")).unwrap());
    assert!(!overlaps(&p(r"C:\A\B"), &p(r"C:\A\BC")).unwrap());
    assert!(!overlaps(&p(r"C:\A"), &p(r"D:\A")).unwrap());
    assert!(overlaps(&p(r"\\?\C:\A\B"), &p(r"C:\a")).unwrap());
    assert!(overlaps(&p(r"\\server\share\a"), &p(r"C:\a")).is_err());
}

#[test]
fn a6_a_git_marker_on_the_base_or_an_ancestor_refuses() {
    for (name, make) in [
        (
            "dir",
            (|p: &Path| fs::create_dir_all(p.join(".git")).unwrap()) as fn(&Path),
        ),
        ("file", |p: &Path| {
            fs::write(p.join(".git"), "gitdir: elsewhere\n").unwrap()
        }),
        ("upper", |p: &Path| {
            fs::create_dir_all(p.join(".GIT")).unwrap()
        }),
    ] {
        for deep in [false, true] {
            let mut c = case(&format!("a6_{name}_{deep}"));
            let holder = c.top.join("holder");
            c.base = if deep {
                holder.join("x").join("y")
            } else {
                holder.clone()
            };
            fs::create_dir_all(&c.base).unwrap();
            make(&holder);
            let before = snapshot(&c.top);
            assert_refused(c.open(), Reason::InGitWorktree);
            assert_eq!(snapshot(&c.top), before, "{name} {deep}");
        }
    }
}

#[test]
fn a7_a_repository_directory_refuses_and_a_lone_head_does_not() {
    let mut c = case("a7");
    let holder = c.top.join("repo.git");
    c.base = holder.clone();
    fs::create_dir_all(holder.join("objects")).unwrap();
    fs::create_dir_all(holder.join("refs")).unwrap();
    fs::write(holder.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let before = snapshot(&c.top);
    assert_refused(c.open(), Reason::RepositoryDir);
    assert_eq!(snapshot(&c.top), before);

    let mut d = case("a7b");
    d.base = d.top.join("lone");
    fs::create_dir_all(&d.base).unwrap();
    fs::write(d.base.join("HEAD"), "x").unwrap();
    assert!(d.open().unwrap().is_some());
}

#[test]
fn a10_a_junction_on_the_data_path_refuses_before_any_pin_and_touches_nothing() {
    for on_base in [true, false] {
        let mut c = case(&format!("a10_{on_base}"));
        let elsewhere = c.top.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        if on_base {
            let link = c.top.join("link");
            junction(&link, &elsewhere);
            c.base = link;
        } else {
            fs::create_dir_all(c.base.join("provemap")).unwrap();
            junction(&c.base.join("provemap").join("repos"), &elsewhere);
        }
        let before = snapshot(&c.top);
        let pinned = std::cell::Cell::new(false);
        let at = |p: Point| {
            if matches!(p, Point::BeforePin(_)) {
                pinned.set(true);
            }
            Ok(())
        };
        let hooks = Hooks {
            at: &at,
            ..Hooks::none()
        };
        assert_refused(c.open_with(&hooks), Reason::Undecidable);
        assert!(
            !pinned.get(),
            "no pin is opened while a component is a link"
        );
        assert_eq!(snapshot(&c.top), before);
    }
}

#[test]
fn a11_a_probe_that_says_reparse_point_refuses_without_creating() {
    let c = case("a11");
    let base = c.base.clone();
    let probe = move |p: &Path| (p == base).then_some(Ok(Some((0x410u32, 0xA000_000Cu32))));
    let hooks = Hooks {
        probe: &probe,
        ..Hooks::none()
    };
    let before = snapshot(&c.top);
    assert_refused(c.open_with(&hooks), Reason::Undecidable);
    assert_eq!(snapshot(&c.top), before);
}

#[test]
fn a12_a_probe_error_is_unknown_never_absent() {
    let c = case("a12");
    // every `.git` probe fails, wherever the fixture lives (no ACL, privilege or 8.3 spelling is involved)
    let probed = std::cell::Cell::new(0);
    let probe = |p: &Path| {
        p.file_name().is_some_and(|n| n == ".git").then(|| {
            probed.set(probed.get() + 1);
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        })
    };
    let hooks = Hooks {
        probe: &probe,
        ..Hooks::none()
    };
    let before = snapshot(&c.top);
    assert_refused(c.open_with(&hooks), Reason::Undecidable);
    assert!(probed.get() > 0, "the injected probe error was reached");
    assert_eq!(snapshot(&c.top), before);
}

#[test]
fn a13_relative_drive_relative_unc_and_device_locations_are_undecidable() {
    let c = case("a13");
    let before = snapshot(&c.top);
    for base in [
        r"relative\dir",
        r"D:relative",
        r"D:",
        r"C:x\y",
        r"\rooted\x",
        r"\\?\UNC\server\share\x",
        r"\\.\C:\x",
        r"\\server\share\x",
    ] {
        let p = Placement::External {
            base: PathBuf::from(base),
        };
        // no pin may be attempted: the form is refused before anything is opened
        let pins = std::cell::Cell::new(0);
        let at = |pt: Point| {
            if matches!(pt, Point::BeforePin(_)) {
                pins.set(pins.get() + 1);
            }
            Ok(())
        };
        let hooks = Hooks {
            at: &at,
            ..Hooks::none()
        };
        let w = Writer::open_placed_with(&c.root(), &p, &c.engine(), &hooks);
        assert_refused(w, Reason::Undecidable);
        let r = Reader::open_placed_with(&c.root(), &p, &c.engine(), &hooks);
        assert_refused(r, Reason::Undecidable);
        assert_eq!(pins.get(), 0, "{base}: a pin was attempted");
        assert_eq!(snapshot(&c.top), before, "{base}");
    }
}

#[test]
fn a14_an_owned_directory_opens_again() {
    let c = case("a14");
    drop(c.open().unwrap().expect("first"));
    let before = fs::read(c.data().join(OWNER_RECORD)).unwrap();
    drop(c.open().unwrap().expect("second"));
    assert_eq!(fs::read(c.data().join(OWNER_RECORD)).unwrap(), before);
}

#[test]
fn a15_a_record_that_is_not_exactly_ours_refuses_and_stays_as_found() {
    let c = case("a15");
    drop(c.open().unwrap());
    let good = c.record();
    let text = String::from_utf8(good.clone()).unwrap();
    let variants: Vec<Vec<u8>> = vec![
        vec![],
        text.replace('\n', "\r\n").into_bytes(),
        text.replace("version=1", "version=2").into_bytes(),
        format!("{text}extra=1\n").into_bytes(),
        good[..good.len() - 1].to_vec(),
        text.replacen("repo-id=", "repo-id=0", 1).into_bytes(),
        owner_record(&"0".repeat(16), &c.engine()),
        owner_record(
            &repo_id(&c.root().path().to_string_lossy()),
            &"f".repeat(16),
        ),
    ];
    for v in variants {
        fs::write(c.data().join(OWNER_RECORD), &v).unwrap();
        let before = snapshot(&c.top);
        assert_refused(c.open(), Reason::NotOwned);
        assert_eq!(snapshot(&c.top), before);
    }
}

#[test]
fn a16_an_unlabelled_engine_directory_refuses_and_stays() {
    let c = case("a16");
    fs::create_dir_all(c.data()).unwrap();
    let empty = snapshot(&c.top);
    assert_refused(c.open(), Reason::NotOwned);
    assert_eq!(snapshot(&c.top), empty);
    fs::write(c.data().join("graph.db"), b"data").unwrap();
    let before = snapshot(&c.top);
    assert_refused(c.open(), Reason::NotOwned);
    assert_eq!(snapshot(&c.top), before);
}

#[test]
fn a17_a_foreign_entry_in_the_engine_directory_refuses_and_stays() {
    for (name, make) in [
        (
            "file",
            (|d: &Path| fs::write(d.join("notes.txt"), "x").unwrap()) as fn(&Path),
        ),
        ("dir_named_like_ours", |d: &Path| {
            fs::remove_file(d.join("graph.db")).unwrap();
            fs::create_dir(d.join("graph.db")).unwrap()
        }),
        ("nested_repo", |d: &Path| {
            fs::create_dir_all(d.join("sub").join(".git")).unwrap()
        }),
        ("stream_like", |d: &Path| {
            fs::write(d.join("owner.record.bak"), "x").unwrap()
        }),
    ] {
        let c = case(&format!("a17_{name}"));
        drop(c.open().unwrap());
        make(&c.data());
        let before = snapshot(&c.top);
        assert_refused(c.open(), Reason::ForeignEntry);
        assert_eq!(snapshot(&c.top), before, "{name}");
    }
}

#[test]
fn a18_a_crash_at_each_point_leaves_a_state_the_next_call_decides_without_a_clock() {
    // (point, what the next call answers)
    let points = [
        (Point::DirCreated(Kind::Base), None),
        (Point::FirstFileOpen(Kind::Base), None),
        (Point::HandOver(Kind::Base), None),
        (Point::DirCreated(Kind::Engine), Some(Reason::NotOwned)),
        (Point::FirstFileOpen(Kind::Engine), Some(Reason::NotOwned)),
        (Point::HandOver(Kind::Engine), None),
    ];
    for (i, (point, then)) in points.into_iter().enumerate() {
        let c = case(&format!("a18_{i}"));
        let at = |p: Point| {
            if p == point {
                Err(io::Error::other("creator died"))
            } else {
                Ok(())
            }
        };
        let hooks = Hooks {
            at: &at,
            ..Hooks::none()
        };
        assert!(c.open_with(&hooks).is_err(), "{point:?}");
        match then {
            None => assert!(c.open().unwrap().is_some(), "{point:?}"),
            Some(r) => {
                let before = snapshot(&c.top);
                assert_refused(c.open(), r);
                assert_eq!(snapshot(&c.top), before, "{point:?}");
            }
        }
    }
}

/// Runs a creator that stops at `point`, then a follower (`f`, given hooks that count its contacts with the held directory `held`).
/// The creator is released only after the follower has reached the held directory, has retried and is still pending.
fn with_stopped_creator<R: Send>(
    c: &Case,
    point: Point,
    held: &Path,
    f: impl FnOnce(&Hooks<'_>) -> R + Send,
) -> (Result<Option<Writer>, StoreError>, R) {
    let (stopped_tx, stopped_rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel::<()>();
    let tries = AtomicUsize::new(0);
    std::thread::scope(|s| {
        // owned by this closure: if an assertion below panics, `go_tx` is dropped while unwinding, which releases the
        // creator (its `recv` returns an error) before the scope joins it; otherwise the test would hang
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let creator = s.spawn(move || {
            let at = move |p: Point| {
                if p == point {
                    stopped_tx.send(()).unwrap();
                    let _ = go_rx.recv();
                }
                Ok(())
            };
            c.open_with(&Hooks {
                at: &at,
                ..Hooks::none()
            })
        });
        stopped_rx.recv().unwrap();
        // a second actor can neither list the held directory nor find a lock in it
        let listed = fs::read_dir(held).expect_err("a held directory cannot be listed");
        assert_eq!(listed.raw_os_error(), Some(32), "{listed}");
        assert!(!held.join("writer.lock").exists());
        let (tries, seen_tx) = (&tries, &seen_tx);
        let follower = s.spawn(move || {
            let touched = || {
                if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                    let _ = seen_tx.send(());
                }
            };
            let at = |p: Point| {
                if let Point::BeforePin(path) = &p
                    && same(path, held)
                {
                    touched();
                }
                Ok(())
            };
            let probe = |p: &Path| -> Option<ProbeResult> {
                if p.parent().is_some_and(|d| same(d, held)) {
                    touched();
                }
                None
            };
            f(&Hooks {
                at: &at,
                probe: &probe,
                ..Hooks::none()
            })
        });
        seen_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the follower reached the held directory");
        std::thread::sleep(Duration::from_millis(250));
        assert!(!follower.is_finished(), "the follower is still waiting");
        assert!(tries.load(Ordering::SeqCst) >= 2, "the follower retried");
        let _ = go_tx.send(());
        (creator.join().unwrap(), follower.join().unwrap())
    })
}

#[test]
fn a19_a_creator_that_outlives_the_window_makes_a_follower_refuse_init_incomplete() {
    let c = case("a19");
    let data = c.data();
    let (stopped_tx, stopped_rx) = mpsc::channel();
    std::thread::scope(|s| {
        // owned by this closure, so a failed assertion releases the creator while unwinding instead of hanging
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let creator = s.spawn(|| {
            let at = move |p: Point| {
                if p == Point::FirstFileOpen(Kind::Engine) {
                    stopped_tx.send(()).unwrap();
                    let _ = go_rx.recv();
                }
                Ok(())
            };
            c.open_with(&Hooks {
                at: &at,
                ..Hooks::none()
            })
        });
        stopped_rx.recv().unwrap();
        // the creator's own directory is not entered; everything else must stay as it is
        let skip = |p: &Path| same(p, &data);
        let before = snapshot_with(&c.top, &skip);
        let started = Instant::now();
        let r = c.open();
        assert!(started.elapsed() >= INIT_WINDOW, "waited the whole window");
        assert!(started.elapsed() < INIT_WINDOW + Duration::from_secs(2));
        assert_refused(r, Reason::InitIncomplete);
        assert_eq!(
            snapshot_with(&c.top, &skip),
            before,
            "the follower wrote nothing"
        );
        go_tx.send(()).unwrap();
        assert!(
            creator.join().unwrap().unwrap().is_some(),
            "the creator finishes"
        );
    });
}

#[test]
fn a25_a_follower_waits_for_a_creator_that_holds_the_base() {
    let other_engine = "b".repeat(16);
    for point in [
        Point::DirCreated(Kind::Base),
        Point::FirstFileOpen(Kind::Base),
    ] {
        let c = case("a25");
        let held = c.base.join("provemap");
        let (creator, follower) = with_stopped_creator(&c, point.clone(), &held, |h| {
            Writer::open_placed_with(&c.root(), &c.placement(), &other_engine, h)
        });
        assert!(creator.unwrap().is_some(), "{point:?}");
        assert!(follower.unwrap().is_some(), "{point:?}");
        assert_eq!(fs::read(held.join(".gitignore")).unwrap(), b"*\n");
        assert_eq!(fs::read(c.data().join(OWNER_RECORD)).unwrap(), c.record());
    }
}

#[test]
fn a26_a_follower_waits_for_a_creator_that_holds_the_engine_directory() {
    for point in [
        Point::DirCreated(Kind::Engine),
        Point::FirstFileOpen(Kind::Engine),
    ] {
        let c = case("a26");
        let held = c.data();
        let (creator, follower) =
            with_stopped_creator(&c, point.clone(), &held, |h| c.open_with(h));
        // after the hand-over both are admitted and both go for the lease; the design (§2.3 step 7: the caller takes the
        // lease after admission) does not give it to the creator, so either may win: exactly one holds it, the other
        // finds it taken, neither fails
        let (creator, follower) = (creator.unwrap(), follower.unwrap());
        assert_eq!(
            usize::from(creator.is_some()) + usize::from(follower.is_some()),
            1,
            "{point:?}"
        );
        assert_eq!(fs::read(held.join(OWNER_RECORD)).unwrap(), c.record());
    }
}

#[test]
fn a27_a_placed_reader_waits_for_a_creator_and_never_creates() {
    for point in [
        Point::DirCreated(Kind::Engine),
        Point::FirstFileOpen(Kind::Engine),
    ] {
        let c = case("a27");
        let held = c.data();
        let (creator, reader) = with_stopped_creator(&c, point.clone(), &held, |h| {
            Reader::open_placed_with(&c.root(), &c.placement(), &c.engine(), h)
        });
        assert!(creator.unwrap().is_some(), "{point:?}");
        // admitted after the hand-over; the database is there or not yet, never an init or pin error
        match reader {
            Ok(_) => {}
            Err(e) => assert_eq!(reason(&Err::<(), _>(e)), Some(Reason::NotCreated)),
        }
    }
}

#[test]
fn a20_the_pin_blocks_rename_and_delete_of_the_directory_and_its_ancestors_until_it_is_dropped() {
    let c = case("a20");
    let w = c.open().unwrap().unwrap();
    let data = c.data();
    assert!(fs::rename(&data, data.with_file_name("moved")).is_err());
    assert!(fs::remove_dir_all(&data).is_err());
    let repos = data.parent().unwrap().parent().unwrap().to_path_buf();
    assert!(fs::rename(&repos, repos.with_file_name("repos2")).is_err());
    assert!(fs::rename(c.base.join("provemap"), c.base.join("provemap2")).is_err());
    assert!(fs::rename(&c.base, c.top.join("base2")).is_err());
    drop(w);
    fs::rename(&data, data.with_file_name("moved")).unwrap();
}

#[test]
fn a21_a_path_swapped_for_a_junction_before_the_pin_is_refused() {
    let c = case("a21");
    let elsewhere = c.top.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let done = std::cell::Cell::new(false);
    let base = c.base.clone();
    let at = |p: Point| {
        if let Point::BeforePin(path) = &p
            && *path == base
            && !done.replace(true)
        {
            fs::remove_dir(&base)?;
            junction(&base, &elsewhere);
        }
        Ok(())
    };
    assert_refused(
        c.open_with(&Hooks {
            at: &at,
            ..Hooks::none()
        }),
        Reason::Undecidable,
    );
    assert!(done.get());
    assert!(
        snapshot(&elsewhere).is_empty(),
        "nothing was created through the link"
    );
}

#[test]
fn a23_the_pin_checks_its_own_handle_even_when_the_probe_was_fooled() {
    let c = case("a23");
    let elsewhere = c.top.join("elsewhere");
    let link = c.top.join("link");
    junction(&link, &elsewhere);
    let mut d = case("a23b");
    d.base = link.clone();
    let l = link.clone();
    // the probe reports a plain directory for the junction; the handle says otherwise
    let probe = move |p: &Path| (p == l).then_some(Ok(Some((0x10u32, 0u32))));
    assert_refused(
        d.open_with(&Hooks {
            probe: &probe,
            ..Hooks::none()
        }),
        Reason::Undecidable,
    );
    assert!(snapshot(&elsewhere).is_empty());
}

#[test]
fn a29_eight_racing_writers_make_one_directory_and_one_wins_the_lease() {
    let c = case("a29");
    let barrier = Barrier::new(8);
    let results: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    c.open()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut some = 0;
    for r in &results {
        match r {
            Ok(Some(_)) => some += 1,
            Ok(None) => {}
            Err(e) => panic!("a racing writer failed: {e}"),
        }
    }
    assert_eq!(some, 1);
    assert_eq!(fs::read(c.data().join(OWNER_RECORD)).unwrap(), c.record());
}

#[test]
fn a31_readers_never_create_a_directory() {
    let c = case("a31");
    let before = snapshot(&c.top);
    assert_refused(
        Reader::open_placed(&c.root(), &c.placement(), &c.engine()),
        Reason::NotCreated,
    );
    assert_eq!(snapshot(&c.top), before);
    fs::create_dir_all(c.base.join("provemap").join("repos")).unwrap();
    let before = snapshot(&c.top);
    assert_refused(
        Reader::open_placed(&c.root(), &c.placement(), &c.engine()),
        Reason::NotCreated,
    );
    assert_eq!(snapshot(&c.top), before);
}

#[test]
fn a32_a_placed_reader_reads_and_adds_only_sqlite_sidecars() {
    let c = case("a32");
    drop(c.open().unwrap());
    let mut r = Reader::open_placed(&c.root(), &c.placement(), &c.engine()).unwrap();
    let a = r.read(|_| Ok(())).unwrap();
    assert_eq!(a.graph_version, 0);
    let allowed = [
        "graph.db",
        "graph.db-shm",
        "graph.db-wal",
        "owner.record",
        "writer.lock",
    ];
    for n in names(&c.data()) {
        assert!(allowed.contains(&n.as_str()), "{n}");
    }
}

#[test]
fn a34_a_damaged_database_in_an_owned_directory_is_reset_as_before() {
    let c = case("a34");
    drop(c.open().unwrap());
    fs::write(c.data().join("graph.db"), vec![0xAB; 8192]).unwrap();
    let _ = fs::remove_file(c.data().join("graph.db-wal"));
    let _ = fs::remove_file(c.data().join("graph.db-shm"));
    let w = c.open().unwrap().expect("reset and open");
    drop(w);
    assert_eq!(fs::read(c.data().join(OWNER_RECORD)).unwrap(), c.record());
}

#[test]
fn a36_the_low_level_constructors_keep_their_explicit_paths() {
    let c = case("a36");
    let dir = c.top.join("explicit").join("deep");
    let w = Writer::open(&dir).unwrap().expect("lease");
    assert!(!dir.join(OWNER_RECORD).exists());
    drop(w);
    assert!(Reader::open(&dir).is_ok());
}

#[test]
fn a37_a_directory_swapped_during_the_hand_over_is_never_adopted() {
    for kind in [Kind::Base, Kind::Engine] {
        let c = case("a37");
        let (held, first, bytes) = match kind {
            Kind::Base => (c.base.join("provemap"), ".gitignore", b"*\n".to_vec()),
            Kind::Engine => (c.data(), OWNER_RECORD, c.record()),
            Kind::ProvemapDir => {
                unreachable!("default mode never creates .provemap (see in_repository.rs)")
            }
        };
        let moved = c.top.join("moved");
        let at = |p: Point| {
            if p == Point::HandOver(kind) {
                // nothing holds the new directory in this gap: put a look-alike, first file and all, in its place
                fs::rename(&held, &moved)?;
                fs::create_dir(&held)?;
                fs::write(held.join(first), &bytes)?;
            }
            Ok(())
        };
        assert_refused(
            c.open_with(&Hooks {
                at: &at,
                ..Hooks::none()
            }),
            Reason::Undecidable,
        );
        assert_eq!(
            names(&held),
            [first],
            "{kind:?}: the look-alike was not written into"
        );
        assert_eq!(
            fs::read(moved.join(first)).unwrap(),
            bytes,
            "{kind:?}: the creator's file is intact"
        );
    }
}

/// A22: at every point where a creator holds its new directory (exclusively, with its first file open or not), nobody
/// can rename it away, delete it or put another directory at its path; so the directory the creator labels is the one it
/// created. (The gap after the exclusive handle is closed is A37.)
#[test]
fn a22_a_directory_held_by_its_creator_cannot_be_replaced_and_is_the_one_labelled() {
    for point in [
        Point::DirCreated(Kind::Base),
        Point::FirstFileOpen(Kind::Base),
        Point::DirCreated(Kind::Engine),
        Point::FirstFileOpen(Kind::Engine),
    ] {
        let c = case("a22");
        let held = match &point {
            Point::DirCreated(Kind::Base) | Point::FirstFileOpen(Kind::Base) => {
                c.base.join("provemap")
            }
            _ => c.data(),
        };
        let moved = c.top.join("moved");
        let attempts = std::cell::RefCell::new(Vec::new());
        let at = |p: Point| {
            if p == point {
                let mut a = attempts.borrow_mut();
                a.push(("rename away", fs::rename(&held, &moved).is_err()));
                a.push(("delete", fs::remove_dir(&held).is_err()));
                a.push(("replace", fs::create_dir(&held).is_err()));
            }
            Ok(())
        };
        let w = c
            .open_with(&Hooks {
                at: &at,
                ..Hooks::none()
            })
            .unwrap();
        assert!(w.is_some(), "{point:?}");
        let attempts = attempts.into_inner();
        assert_eq!(attempts.len(), 3, "{point:?}: the hook ran");
        for (what, refused) in attempts {
            assert!(
                refused,
                "{point:?}: the {what} of a held directory must fail"
            );
        }
        assert!(!moved.exists(), "{point:?}");
        assert_eq!(fs::read(c.data().join(OWNER_RECORD)).unwrap(), c.record());
        assert_eq!(
            fs::read(c.base.join("provemap").join(".gitignore")).unwrap(),
            b"*\n"
        );
        drop(w);
    }
}

/// A33: a placed reader that has to reconnect (the writer's reset marker made it drop its connection) creates no
/// directory, record, lock or database, with no writer alive; SQLite may add its own sidecars in the admitted directory.
#[test]
fn a33_the_placed_readers_reconnect_creates_nothing_but_sqlite_sidecars() {
    let c = case("a33");
    drop(c.open().unwrap().expect("writer"));
    let data = c.data();
    let mut r = Reader::open_placed(&c.root(), &c.placement(), &c.engine()).unwrap();
    r.read(|_| Ok(())).unwrap();
    // the writer is gone; a replacement is marked as in progress, so the reader lets go ...
    fs::write(data.join("graph.db.reset"), b"").unwrap();
    assert!(r.read(|_| Ok(())).is_err());
    fs::remove_file(data.join("graph.db.reset")).unwrap();
    let sidecar = |n: &str| n.ends_with("-shm") || n.ends_with("-wal");
    let stable = || -> Vec<_> {
        snapshot(&c.top)
            .into_iter()
            .filter(|(n, _)| !sidecar(n))
            .filter(|(n, _)| !n.ends_with("graph.db"))
            .collect()
    };
    let before = stable();
    // ... and the next read reconnects; look at the directory during the read
    let allowed = [
        "graph.db",
        "graph.db-shm",
        "graph.db-wal",
        "owner.record",
        "writer.lock",
    ];
    let during = std::cell::RefCell::new(Vec::new());
    r.read(|_| {
        *during.borrow_mut() = names(&data);
        Ok(())
    })
    .unwrap();
    for n in during.into_inner() {
        assert!(allowed.contains(&n.as_str()), "{n}");
    }
    assert_eq!(stable(), before, "no entry but a sidecar appeared");
    assert!(
        fs::symlink_metadata(data.join("graph.db"))
            .unwrap()
            .is_file(),
        "the database is the one that was there"
    );
}

/// A35 (spec B10(d)): an owned store holding graph.db.reset after a replacement blocked by a reader; the next admitted
/// placed writer completes it. Windows only, like the store regression it reuses.
#[test]
fn a35_a_replacement_blocked_by_a_reader_is_completed_by_the_next_admitted_writer() {
    let c = case("a35");
    let mut w = c.open().unwrap().expect("writer");
    let epoch = w.db_epoch().unwrap();
    for _ in 0..5 {
        commit_version(&mut w);
    }
    drop(w);
    let data = c.data();
    let mut r = Reader::open_placed(&c.root(), &c.placement(), &c.engine()).unwrap();
    assert_eq!(r.read(facts_version).unwrap().value, 5);
    // damage the schema b-tree on page 1 while the reader holds the file open
    let mut bytes = fs::read(data.join("graph.db")).unwrap();
    bytes[100..4096].fill(0x5a);
    fs::write(data.join("graph.db"), bytes).unwrap();
    assert_eq!(
        r.read(facts_version).unwrap().value,
        5,
        "the reader's page cache"
    );

    let started = Instant::now();
    assert!(
        c.open().is_err(),
        "the writer must not open while the reader holds the damaged file"
    );
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(data.join("graph.db.reset").exists());

    let e = r.read(facts_version).unwrap_err();
    assert!(provemap_engine::store::is_corrupt(&e), "{e}");

    // the marker is one of the allow-listed names: the next admission accepts the directory and finishes the job
    let mut w = c.open().unwrap().expect("replaced");
    assert!(!data.join("graph.db.reset").exists());
    let fresh = w.db_epoch().unwrap();
    assert_ne!(fresh, epoch);
    commit_version(&mut w);
    let a = r.read(facts_version).unwrap();
    assert_eq!((a.db_epoch, a.graph_version, a.value), (fresh, 1, 1));
    assert_eq!(fs::read(data.join(OWNER_RECORD)).unwrap(), c.record());
}

/// An engine id of an earlier build (schema 2, no language partitions): its directory stays as it was.
const PREVIOUS: &str = "aaaaaaaaaaaaaaaa";

#[test]
fn identity_change_leaves_previous_engine_directory_untouched() {
    let c = case("identity_change");
    let mut old = c.open_as(PREVIOUS).unwrap().expect("the previous engine");
    commit_version(&mut old);
    drop(old);
    let old_dir = c.data().parent().unwrap().join(PREVIOUS);
    let before = snapshot(&old_dir);
    assert!(before.iter().any(|(n, _)| n.ends_with("graph.db")));
    // the build with the new identity opens, writes and reads beside it
    let mut w = c.open().unwrap().expect("the new engine");
    commit_version(&mut w);
    assert!(Reader::open_placed(&c.root(), &c.placement(), &c.engine()).is_ok());
    drop(w);
    assert_ne!(c.engine(), PREVIOUS);
    assert!(c.data().join("graph.db").is_file());
    assert_eq!(
        snapshot(&old_dir),
        before,
        "no file of the old directory changed, appeared or went"
    );
}
