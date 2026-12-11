//! In-repository data location (docs/architecture.md §2, §3; spec B10(b); design C1-C4, C6, C12-C19, C21): the data
//! directory `<root>\.provemap`, created only when git does not track it, with the index read through the confined reader.
//! Windows only (the product refuses placement elsewhere). Trees live under the system temporary directory.
#![cfg(windows)]

mod git_support;
#[allow(dead_code)]
mod store_support;

use git_support::*;
use provemap_engine::confine::Root;
use provemap_engine::data_dir::{
    COMPONENTS, Hooks, OWNER_RECORD, Placement, Point, ProbeResult, Reason, engine_id,
    owner_record, repo_id,
};
use provemap_engine::store::{Reader, StoreError, Writer};
use std::ffi::OsString;
use std::fs;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use store_support::{commit_version, facts_version};

struct Case {
    top: PathBuf,
    root: PathBuf,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

/// A root holding a real repository with one commit.
fn clean(name: &str) -> Case {
    let top = temp(name);
    let root = top.join("root");
    fs::create_dir_all(&root).unwrap();
    repo(&root, &[("a.txt", "a"), ("src/b.txt", "b")]);
    Case { top, root }
}

/// A root whose .git directory holds only this index file.
fn synthetic(name: &str, index: &[u8]) -> Case {
    let top = temp(name);
    let root = top.join("root");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("a.txt"), "a").unwrap();
    fs::write(root.join(".git/index"), index).unwrap();
    Case { top, root }
}

fn names_index(names: &[&str]) -> Vec<u8> {
    index(2, names)
}

impl Case {
    fn root(&self) -> Root {
        Root::new(&self.root).unwrap()
    }
    fn engine(&self) -> String {
        engine_id(COMPONENTS)
    }
    fn prov(&self) -> PathBuf {
        self.root.join(".provemap")
    }
    fn data(&self) -> PathBuf {
        self.prov().join(self.engine())
    }
    fn record_for(&self, engine: &str) -> Vec<u8> {
        owner_record(&repo_id(&self.root().path().to_string_lossy()), engine)
    }
    fn open(&self) -> Result<Option<Writer>, StoreError> {
        self.open_with(&Hooks::none())
    }
    fn open_with(&self, h: &Hooks<'_>) -> Result<Option<Writer>, StoreError> {
        Writer::open_placed_with(&self.root(), &Placement::InRepository, &self.engine(), h)
    }
    fn open_as(&self, engine: &str) -> Result<Option<Writer>, StoreError> {
        Writer::open_placed(&self.root(), &Placement::InRepository, engine)
    }
    fn read(&self) -> Result<Reader, StoreError> {
        Reader::open_placed(&self.root(), &Placement::InRepository, &self.engine())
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

/// Every entry under `dir`, with file bytes; a link or junction is listed, never followed. Any I/O failure panics.
fn snapshot(dir: &Path) -> Vec<(String, String)> {
    snapshot_with(dir, &|_| false)
}

/// Like [`snapshot`], but a path for which `skip` is true is listed as skipped and neither read nor entered (a file
/// the test itself holds open exclusively).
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

fn same(a: &Path, b: &Path) -> bool {
    let f = |p: &Path| {
        p.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_lowercase()
    };
    f(a) == f(b)
}

const EMPTY_BLOB: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

fn track(dir: &Path, path: &str) {
    git(
        dir,
        &[
            "update-index",
            "--add",
            "--info-only",
            "--cacheinfo",
            &format!("100644,{EMPTY_BLOB},{path}"),
        ],
    );
}

fn env_with(var: &'static str, value: &'static str) -> impl Fn(&str) -> Option<OsString> {
    move |n| (n == var).then(|| OsString::from(value))
}

// ---- C1 ----

#[test]
fn c1_creation_in_a_clean_repository_leaves_git_status_clean_and_stages_nothing() {
    let c = clean("c1");
    assert_eq!(git(&c.root, &["status", "--porcelain"]), "");
    let w = c.open().unwrap().expect("lease");
    assert_eq!(fs::read(c.prov().join(".gitignore")).unwrap(), b"*\n");
    assert_eq!(
        fs::read(c.data().join(OWNER_RECORD)).unwrap(),
        c.record_for(&c.engine())
    );
    for f in ["graph.db", "writer.lock"] {
        assert!(c.data().join(f).is_file(), "{f}");
    }
    assert_eq!(
        git(&c.root, &["status", "--porcelain"]),
        "",
        "while the store is open"
    );
    git(&c.root, &["add", "-A"]);
    assert_eq!(
        git(&c.root, &["diff", "--cached", "--name-only"]),
        "",
        "nothing under .provemap is staged"
    );
    drop(w);
    assert_eq!(git(&c.root, &["status", "--porcelain"]), "");
}

// ---- C2, C3 ----

#[test]
fn c2_a_tracked_entry_without_a_file_refuses_and_creates_nothing() {
    let c = clean("c2");
    track(&c.root, ".provemap/x");
    let before = snapshot(&c.top);
    assert_refused(c.open(), Reason::IndexTracked);
    assert!(!c.prov().exists());
    assert_eq!(snapshot(&c.top), before);
}

#[test]
fn c3_every_spelling_of_the_name_refuses_and_a_nested_one_does_not() {
    for (i, name) in [
        ".provemap/x",
        ".PROVEMAP/x",
        ".provemap./x",
        ".provemap /x",
        "PROVEM~1/x",
        "provem~12/x",
        ".provemap:s/x",
        ".provemap::$INDEX_ALLOCATION/x",
        ".provemap\\x",
        ".provemap",
        ".provemap.",
        ".ProveMap:x",
    ]
    .into_iter()
    .enumerate()
    {
        let c = synthetic(&format!("c3_{i}"), &names_index(&[name]));
        let before = snapshot(&c.top);
        assert_refused(c.open(), Reason::IndexTracked);
        assert!(!c.prov().exists(), "{name}");
        assert_eq!(snapshot(&c.top), before, "{name}");
    }
    for (i, name) in [
        "a/.provemap/x",
        ".provemapx",
        "x.provemap",
        "provemap/x",
        ".provem~1/x",
    ]
    .into_iter()
    .enumerate()
    {
        let c = synthetic(&format!("c3n_{i}"), &names_index(&[name]));
        assert!(c.open().unwrap().is_some(), "{name}");
    }
}

// ---- C4 ----

#[test]
fn c4_the_git_environment_refuses_writers_and_readers_even_when_empty() {
    let c = clean("c4");
    let before = snapshot(&c.top);
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        for value in ["", "x"] {
            let env = env_with(var, value);
            let hooks = Hooks {
                env: &env,
                ..Hooks::none()
            };
            assert_refused(c.open_with(&hooks), Reason::EnvGit);
            assert_refused(
                Reader::open_placed_with(&c.root(), &Placement::InRepository, &c.engine(), &hooks),
                Reason::EnvGit,
            );
            assert_eq!(snapshot(&c.top), before, "{var}={value:?}");
        }
    }
    // the control: with none set, the same call works
    assert!(c.open().unwrap().is_some());
}

// ---- C6, C12: what cannot be read is unknown ----

/// Opens, expects `index_unknown`, nothing created and the tree as it was, and that no pin was tried below the root.
#[track_caller]
fn unknown_and_untouched(
    c: &Case,
    hooks: &Hooks<'_>,
    pins: &std::cell::RefCell<Vec<PathBuf>>,
    skip: &dyn Fn(&Path) -> bool,
    strict_pins: bool,
) {
    let before = snapshot_with(&c.top, skip);
    assert_refused(c.open_with(hooks), Reason::IndexUnknown);
    assert!(!c.prov().exists());
    assert_eq!(snapshot_with(&c.top, skip), before);
    let root = c.root().path().to_path_buf();
    for p in pins.borrow().iter().filter(|_| strict_pins) {
        assert!(same(p, &root), "a pin was tried on {}", p.display());
    }
}

fn run_unknown(c: &Case, probe: &dyn Fn(&Path) -> Option<ProbeResult>) {
    run_unknown_skipping(c, probe, &|_| false, true);
}

fn run_unknown_skipping(
    c: &Case,
    probe: &dyn Fn(&Path) -> Option<ProbeResult>,
    skip: &dyn Fn(&Path) -> bool,
    strict_pins: bool,
) {
    let pins = std::cell::RefCell::new(Vec::new());
    let at = |p: Point| {
        if let Point::BeforePin(path) = p {
            pins.borrow_mut().push(path);
        }
        Ok(())
    };
    let hooks = Hooks {
        at: &at,
        probe,
        ..Hooks::none()
    };
    unknown_and_untouched(c, &hooks, &pins, skip, strict_pins);
}

#[test]
fn c12_an_index_or_git_directory_that_cannot_be_read_is_unknown_and_nothing_is_created() {
    let noprobe = |_: &Path| None;
    let valid = names_index(&["a.txt"]);
    // .git with no index
    let c = synthetic("c12_a", &valid);
    fs::remove_file(c.root.join(".git/index")).unwrap();
    run_unknown(&c, &noprobe);
    // the index is a directory
    let c = synthetic("c12_b", &valid);
    fs::remove_file(c.root.join(".git/index")).unwrap();
    fs::create_dir(c.root.join(".git/index")).unwrap();
    run_unknown(&c, &noprobe);
    // the index is open exclusively
    let c = synthetic("c12_c", &valid);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(c.root.join(".git/index"))
        .unwrap();
    run_unknown_skipping(
        &c,
        &noprobe,
        &|p| p.ends_with("index") && p.parent().is_some_and(|d| d.ends_with(".git")),
        true,
    );
    drop(held);
    // no .git at all; a .git file that is not a gitdir file; a gitdir file with two lines
    let c = synthetic("c12_d", &valid);
    fs::remove_dir_all(c.root.join(".git")).unwrap();
    run_unknown(&c, &noprobe);
    for (i, text) in [
        "hello",
        "gitdir:",
        "gitdir: a\nb\n",
        "gitdir: \u{0}x",
        "gitdir: C:x",
        "gitdir: \\x",
        "gitdir: a/../b",
    ]
    .into_iter()
    .enumerate()
    {
        let c = synthetic(&format!("c12_e{i}"), &valid);
        fs::remove_dir_all(c.root.join(".git")).unwrap();
        fs::write(c.root.join(".git"), text).unwrap();
        run_unknown(&c, &noprobe);
    }
    // the target is a UNC path: refused by form, no pin
    let c = synthetic("c12_f", &valid);
    fs::remove_dir_all(c.root.join(".git")).unwrap();
    fs::write(c.root.join(".git"), "gitdir: \\\\server\\share\\x\n").unwrap();
    run_unknown(&c, &noprobe);
    // a link on the way to the git directory, and the git directory itself a link
    let c = synthetic("c12_g", &valid);
    fs::remove_dir_all(c.root.join(".git")).unwrap();
    let real = c.top.join("real");
    fs::create_dir_all(real.join("gd")).unwrap();
    fs::write(real.join("gd/index"), &valid).unwrap();
    junction(&c.top.join("lnk"), &real);
    fs::write(
        c.root.join(".git"),
        format!("gitdir: {}\n", c.top.join("lnk").join("gd").display()),
    )
    .unwrap();
    run_unknown(&c, &noprobe);
    fs::write(
        c.root.join(".git"),
        format!("gitdir: {}\n", c.top.join("lnk").display()),
    )
    .unwrap();
    fs::write(real.join("index"), &valid).unwrap();
    run_unknown(&c, &noprobe);
    // a reparse point reported by the probe for the git directory's own path (the real one is a plain directory)
    let c = synthetic("c12_h", &valid);
    fs::remove_dir_all(c.root.join(".git")).unwrap();
    let gd = c.top.join("gd");
    fs::create_dir_all(&gd).unwrap();
    fs::write(gd.join("index"), &valid).unwrap();
    fs::write(c.root.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
    let inject = |p: &Path| same(p, &gd).then_some(Ok(Some((0x410u32, 0xA000_0003u32))));
    run_unknown(&c, &inject);
    // a missing target
    fs::remove_dir_all(&gd).unwrap();
    // the deepest existing directory (the parent) is pinned before the missing component is known: not strict
    run_unknown_skipping(&c, &noprobe, &|_| false, false);
    // .git is a junction to a directory that holds a good index
    let c = synthetic("c12_i", &valid);
    fs::remove_dir_all(c.root.join(".git")).unwrap();
    let elsewhere = c.top.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("index"), &valid).unwrap();
    junction(&c.root.join(".git"), &elsewhere);
    run_unknown(&c, &noprobe);
}

/// Review 161 F1: the path after "gitdir: " keeps every byte but the line ending, a leading space included. Git reads the
/// directory " meta"; reading "meta" instead would judge another repository's index.
#[test]
fn c12b_a_gitdir_path_keeps_its_leading_space() {
    for ending in ["\n", "\r\n"] {
        let c = clean("c12b");
        fs::rename(c.root.join(".git"), c.root.join(" meta")).unwrap();
        fs::write(c.root.join(".git"), format!("gitdir:  meta{ending}")).unwrap();
        track(&c.root, ".provemap/absent");
        // a clean index, without the space, where a trimmed path would look
        fs::create_dir(c.root.join("meta")).unwrap();
        fs::write(c.root.join("meta/index"), names_index(&["a.txt"])).unwrap();
        // git's own choice first
        let gd = git(&c.root, &["rev-parse", "--absolute-git-dir"]);
        assert!(gd.trim_end().ends_with("/ meta"), "git chose {gd:?}");
        assert!(git(&c.root, &["ls-files", "--", ".provemap/absent"]).contains(".provemap/absent"));
        let before = snapshot(&c.top);
        assert_refused(c.open(), Reason::IndexTracked);
        assert!(!c.prov().exists());
        assert_eq!(snapshot(&c.top), before);
        // and a gitdir file without the exact prefix is unknown, not another path
        fs::write(c.root.join(".git"), "gitdir:meta\n").unwrap();
        let before = snapshot(&c.top);
        assert_refused(c.open(), Reason::IndexUnknown);
        assert_eq!(snapshot(&c.top), before);
    }
}

#[test]
fn c6_an_index_over_the_limit_is_unknown_by_its_size_alone() {
    for len in [64 * 1024 * 1024 + 1, 248_000_032] {
        let c = synthetic(&format!("c6_{len}"), &[]);
        let f = fs::OpenOptions::new()
            .write(true)
            .open(c.root.join(".git/index"))
            .unwrap();
        f.set_len(len).unwrap();
        drop(f);
        run_unknown(&c, &|_| None);
    }
    // exactly 64 MiB of a valid index is read and judged
    let max = provemap_engine::git_index::MAX_INDEX_BYTES as usize;
    let plain = body(2, &[E::new("a")], &[]);
    let pad = max - plain.len() - 20 - 8;
    let big = seal(body(2, &[E::new("a")], &[(b"ZZZZ", vec![7; pad])]));
    let c = synthetic("c6_max", &big);
    assert!(c.open().unwrap().is_some());
}

// ---- C13: linked worktrees ----

#[test]
fn c13_a_linked_worktree_reads_the_index_of_its_own_git_directory() {
    let top = temp("c13");
    let main = top.join("main");
    fs::create_dir_all(&main).unwrap();
    repo(&main, &[("a.txt", "a")]);
    for (name, extra) in [("wt_abs", None), ("wt_rel", Some("--relative-paths"))] {
        let wt = top.join(name);
        let mut args = vec!["worktree", "add", "-q"];
        args.extend(extra);
        let path = format!("../{name}");
        args.push(&path);
        git(&main, &args);
        let dotgit = fs::read_to_string(wt.join(".git")).unwrap();
        assert!(dotgit.starts_with("gitdir: "), "{dotgit}");
        let target = dotgit["gitdir: ".len()..].trim();
        assert_eq!(
            Path::new(target).is_absolute(),
            extra.is_none(),
            "{name}: {dotgit}"
        );
        // clean: created
        let c = Case {
            top: top.clone(),
            root: wt.clone(),
        };
        let w = c.open().unwrap().expect("lease");
        assert_eq!(
            fs::read(c.prov().join(".gitignore")).unwrap(),
            b"*\n",
            "{name}"
        );
        drop(w);
        std::mem::forget(c);
        fs::remove_dir_all(wt.join(".provemap")).unwrap();
        // tracked in the worktree's own index: refused, though the main repository's index is clean
        track(&wt, ".provemap/x");
        let c = Case {
            top: top.clone(),
            root: wt.clone(),
        };
        assert_refused(c.open(), Reason::IndexTracked);
        assert!(!c.prov().exists(), "{name}");
        std::mem::forget(c);
        assert_eq!(
            git(&main, &["status", "--porcelain"]),
            "",
            "the main index is untouched"
        );
    }
    let _ = fs::remove_dir_all(&top);
}

// ---- C14, C15 ----

#[test]
fn c14_a_directory_that_appears_before_the_create_is_never_adopted() {
    let c = clean("c14");
    let prov = c.prov();
    let at = |p: Point| {
        if p == Point::IndexRead {
            fs::create_dir(&prov).unwrap();
        }
        Ok(())
    };
    let r = c.open_with(&Hooks {
        at: &at,
        ..Hooks::none()
    });
    // it is an empty directory somebody else made: not ours, left alone, and nothing is written into it
    assert_refused(r, Reason::NotOwned);
    assert_eq!(fs::read_dir(&prov).unwrap().count(), 0);
}

#[test]
fn c15_an_existing_data_directory_is_admitted_as_found_or_refused() {
    let c = clean("c15");
    drop(c.open().unwrap().expect("created"));
    // the index is read only when .provemap is created: a later tracked entry does not stop an owned directory
    track(&c.root, ".provemap/x");
    assert!(c.open().unwrap().is_some(), "documented limit: not re-read");
    assert!(c.read().is_ok());
    // a reader never creates
    let d = clean("c15_reader");
    let before = snapshot(&d.top);
    assert_refused(d.read().map(|_| ()), Reason::NotCreated);
    assert_eq!(snapshot(&d.top), before);
    // a plain file named .provemap
    let d = clean("c15_file");
    fs::write(d.prov(), "x").unwrap();
    let before = snapshot(&d.top);
    assert_refused(d.open(), Reason::ForeignEntry);
    assert_refused(d.read().map(|_| ()), Reason::ForeignEntry);
    assert_eq!(snapshot(&d.top), before);
    // a junction
    let d = clean("c15_link");
    junction(&d.prov(), &d.top.join("elsewhere"));
    assert_refused(d.open(), Reason::ForeignEntry);
    assert!(
        fs::read_dir(d.top.join("elsewhere"))
            .unwrap()
            .next()
            .is_none()
    );
    // empty directory; a changed .gitignore
    let d = clean("c15_empty");
    fs::create_dir(d.prov()).unwrap();
    assert_refused(d.open(), Reason::NotOwned);
    let d = clean("c15_ignore");
    drop(d.open().unwrap());
    fs::write(d.prov().join(".gitignore"), "*\n# edited\n").unwrap();
    assert_refused(d.open(), Reason::NotOwned);
    assert_refused(d.read().map(|_| ()), Reason::NotOwned);
}

// ---- C16-C19: the container and its siblings ----

const OTHER: &str = "bbbbbbbbbbbbbbbb";

#[test]
fn c16_an_owned_sibling_of_another_engine_is_admitted_and_never_opened() {
    let c = clean("c16");
    drop(c.open_as(OTHER).unwrap().expect("the other engine"));
    // garbage where a database would be: opening it would fail or change it
    let db = c.prov().join(OTHER).join("graph.db");
    fs::write(&db, b"not a database").unwrap();
    let _ = fs::remove_file(c.prov().join(OTHER).join("graph.db-wal"));
    let _ = fs::remove_file(c.prov().join(OTHER).join("graph.db-shm"));
    let before = snapshot(&c.prov().join(OTHER));
    let w = c.open().unwrap().expect("ours is created beside it");
    assert_eq!(
        snapshot(&c.prov().join(OTHER)),
        before,
        "the sibling is untouched"
    );
    assert!(c.data().join(OWNER_RECORD).is_file());
    drop(w);
}

/// A named way to make a bad container (the name is only for the failure message).
type Cases = Vec<(&'static str, Box<dyn Fn(&Case)>)>;

fn sibling(c: &Case, name: &str, files: &[(&str, &[u8])]) {
    fs::create_dir_all(c.prov().join(name)).unwrap();
    for (f, b) in files {
        fs::write(c.prov().join(name).join(f), b).unwrap();
    }
}

fn container(c: &Case) {
    fs::create_dir_all(c.prov()).unwrap();
    fs::write(c.prov().join(".gitignore"), b"*\n").unwrap();
}

#[test]
fn c17_a_bad_sibling_refuses_the_whole_open_before_our_directory_exists() {
    let repo = |c: &Case| repo_id(&c.root().path().to_string_lossy());
    let cases: Cases = vec![
        ("empty", Box::new(|c| sibling(c, OTHER, &[]))),
        (
            "unlabelled",
            Box::new(|c| sibling(c, OTHER, &[("graph.db", b"x")])),
        ),
        (
            "another root",
            Box::new(move |c| {
                let rec = owner_record("0123456789abcdef", OTHER);
                sibling(c, OTHER, &[(OWNER_RECORD, &rec)]);
            }),
        ),
        (
            "another engine id than its name",
            Box::new(move |c| {
                let rec = owner_record(&repo(c), "cccccccccccccccc");
                sibling(c, OTHER, &[(OWNER_RECORD, &rec)]);
            }),
        ),
    ];
    for (label, make) in cases {
        let c = clean(&format!("c17_{}", label.replace(' ', "_")));
        container(&c);
        make(&c);
        let before = snapshot(&c.top);
        assert_refused(c.open(), Reason::NotOwned);
        assert!(!c.data().exists(), "{label}: our directory was created");
        assert_eq!(snapshot(&c.top), before, "{label}");
        assert_refused(c.read().map(|_| ()), Reason::NotOwned);
    }
    // the control: a labelled sibling passes
    let c = clean("c17_ok");
    container(&c);
    let rec = c.record_for(OTHER);
    sibling(&c, OTHER, &[(OWNER_RECORD, &rec)]);
    assert!(c.open().unwrap().is_some());
}

#[test]
fn c18_foreign_content_in_the_container_or_a_sibling_refuses_and_stays() {
    let c = clean("c18_probe");
    let rec = c.record_for(OTHER);
    drop(c);
    let cases: Cases = vec![
        (
            "a note",
            Box::new(|c| fs::write(c.prov().join("notes.txt"), "keep").unwrap()),
        ),
        (
            "a .git dir",
            Box::new(|c| fs::create_dir(c.prov().join(".git")).unwrap()),
        ),
        (
            "a file named like an id",
            Box::new(|c| fs::write(c.prov().join(OTHER), "x").unwrap()),
        ),
        (
            "a non-hex directory",
            Box::new(|c| fs::create_dir(c.prov().join("not-an-engine")).unwrap()),
        ),
        (
            "an upper-case id",
            Box::new(|c| fs::create_dir(c.prov().join("BBBBBBBBBBBBBBBB")).unwrap()),
        ),
        (
            "a link named like an id",
            Box::new(|c| junction(&c.prov().join(OTHER), &c.top.join("elsewhere"))),
        ),
        (
            "a nested repository in a sibling",
            Box::new(move |c| {
                let rec = c.record_for(OTHER);
                sibling(c, OTHER, &[(OWNER_RECORD, &rec)]);
                fs::create_dir(c.prov().join(OTHER).join(".git")).unwrap();
            }),
        ),
        (
            "a directory in a sibling",
            Box::new(|c| {
                let rec = c.record_for(OTHER);
                sibling(c, OTHER, &[(OWNER_RECORD, &rec)]);
                fs::create_dir(c.prov().join(OTHER).join("sub")).unwrap();
            }),
        ),
    ];
    let _ = rec;
    for (label, make) in cases {
        let c = clean(&format!("c18_{}", label.replace([' ', '.'], "_")));
        container(&c);
        make(&c);
        let before = snapshot(&c.top);
        let r = c.open();
        assert!(
            matches!(reason(&r), Some(Reason::ForeignEntry)),
            "{label}: {:?}",
            r.as_ref().map(|_| ()).map_err(|e| e.to_string())
        );
        assert!(!c.data().exists(), "{label}");
        assert_eq!(snapshot(&c.top), before, "{label}");
    }
}

#[test]
fn c19_a_moved_repository_does_not_adopt_the_old_records() {
    let c = clean("c19");
    drop(c.open().unwrap().expect("created"));
    let moved = c.top.join("moved");
    fs::rename(&c.root, &moved).unwrap();
    let d = Case {
        top: c.top.clone(),
        root: moved,
    };
    std::mem::forget(c);
    assert_refused(d.open(), Reason::NotOwned);
    assert_refused(d.read().map(|_| ()), Reason::NotOwned);
}

/// The hand-over of a new directory (architecture §2): nothing holds it for an instant, and a look-alike put in its place
/// is never adopted, for `.provemap` and for the engine directory.
#[test]
fn c14b_a_directory_swapped_during_the_hand_over_is_never_adopted() {
    use provemap_engine::data_dir::Kind;
    for kind in [Kind::ProvemapDir, Kind::Engine] {
        let c = clean("c14b");
        let (held, first, bytes) = match kind {
            Kind::ProvemapDir => (c.prov(), ".gitignore", b"*\n".to_vec()),
            _ => (c.data(), OWNER_RECORD, c.record_for(&c.engine())),
        };
        let moved = c.top.join("moved");
        let at = |p: Point| {
            if p == Point::HandOver(kind) {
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
        assert!(moved.exists(), "{kind:?}");
    }
}

// ---- C21: replacement of a damaged database in place ----

#[test]
fn c21_a_replacement_marker_in_the_data_directory_is_completed_by_the_next_writer() {
    let c = clean("c21");
    let mut w = c.open().unwrap().expect("writer");
    let epoch = w.db_epoch().unwrap();
    for _ in 0..5 {
        commit_version(&mut w);
    }
    drop(w);
    let data = c.data();
    let mut r = c.read().unwrap();
    assert_eq!(r.read(facts_version).unwrap().value, 5);
    let mut bytes = fs::read(data.join("graph.db")).unwrap();
    bytes[100..4096].fill(0x5a);
    fs::write(data.join("graph.db"), bytes).unwrap();
    assert!(
        c.open().is_err(),
        "the writer must not open while the reader holds the damaged file"
    );
    assert!(data.join("graph.db.reset").exists());
    // the reader sees the marker and lets go of the damaged file
    let e = r.read(facts_version).unwrap_err();
    assert!(provemap_engine::store::is_corrupt(&e), "{e}");
    // the marker is an allow-listed name: the next admission accepts the directory and finishes the job
    let mut w = c.open().unwrap().expect("replaced");
    assert!(!data.join("graph.db.reset").exists());
    assert_ne!(w.db_epoch().unwrap(), epoch);
    commit_version(&mut w);
    assert_eq!(
        fs::read(data.join(OWNER_RECORD)).unwrap(),
        c.record_for(&c.engine())
    );
}

/// An engine id of an earlier build (schema 2, no language partitions): its directory stays as it was.
const PREVIOUS: &str = "aaaaaaaaaaaaaaaa";

#[test]
fn identity_change_leaves_previous_engine_directory_untouched() {
    let c = clean("identity_change");
    let mut old = c.open_as(PREVIOUS).unwrap().expect("the previous engine");
    commit_version(&mut old);
    drop(old);
    let old_dir = c.prov().join(PREVIOUS);
    let before = snapshot(&old_dir);
    assert!(before.iter().any(|(n, _)| n.ends_with("graph.db")));
    // the build with the new identity opens, writes and reads beside it
    let mut w = c.open().unwrap().expect("the new engine");
    commit_version(&mut w);
    assert!(c.read().is_ok());
    drop(w);
    assert_ne!(c.engine(), PREVIOUS);
    assert!(c.data().join("graph.db").is_file());
    assert_eq!(
        snapshot(&old_dir),
        before,
        "no file of the old directory changed, appeared or went"
    );
}
