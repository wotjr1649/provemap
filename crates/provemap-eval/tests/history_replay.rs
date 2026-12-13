//! The history commands as users run them: the built provemap-eval binary on a synthetic list whose cache holds a
//! tree for every pin, so a fetch that a regressed guard let through would stop at the existing-tree branch and could
//! never reach the network. The working directory, the cache and TEMP are three sibling directories of one fixture.
//! No other program is started; PATH is not set and is not evidence of anything.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
mod support;
const ID: &str = "markdown-docs";

fn full(c: char) -> String {
    c.to_string().repeat(40)
}

type Files = &'static [(&'static str, &'static [u8])];

/// Commit character and tree; a and b are the primary and alternate, c to e endpoints; d and e are equal.
const TREES: &[(char, Files)] = &[
    (
        'a',
        &[
            ("README.md", b"# one\n"),
            ("docs/a.md", b"alpha\n"),
            ("keep.md", b"keep\n"),
        ],
    ),
    (
        'b',
        &[
            ("README.md", b"# one\n"),
            ("docs/a.md", b"alphb\n"),
            ("docs/new.md", b"new\n"),
        ],
    ),
    ('c', &[("README.md", b"# one\n"), ("docs/new.md", b"new\n")]),
    ('d', &[("a.md", b"same\n")]),
    ('e', &[("a.md", b"same\n")]),
];

/// The documented tree digest, independent of the production routines.
fn digest(files: Files) -> String {
    let mut sorted = files.to_vec();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut records = Vec::new();
    for (path, bytes) in sorted {
        records.extend(blake3::hash(bytes).to_hex().as_bytes());
        records.extend(b" ");
        records.extend(path.as_bytes());
        records.push(b'\n');
    }
    blake3::hash(&records).to_hex().to_string()
}

fn list_text() -> String {
    let d = |c: char| digest(TREES.iter().find(|t| t.0 == c).unwrap().1);
    let mut s = format!(
        "[[corpus]]\nid = '{ID}'\nlanguage = 'markdown'\nrepository = 'https://github.com/o/docs'\ncommit = '{}'\ntree_digest = '{}'\n\
         alt_commit = '{}'\nalt_tree_digest = '{}'\nlicence = 'MIT'\nheld_out = false\nbatch = 2\nexecutes = []\nstripped = []\n\
         reviewer = 'fixture'\nreviewed = 2026-12-14\n",
        full('a'),
        d('a'),
        full('b'),
        d('b')
    );
    for c in ['c', 'd', 'e'] {
        s += &format!(
            "[[corpus.history.endpoint]]\ncommit = '{}'\ntree_digest = '{}'\nlicence = 'MIT'\nexecutes = []\nstripped = []\nreviewer = 'fixture'\nreviewed = 2026-12-14\n",
            full(c),
            d(c)
        );
    }
    for (b, a) in [('b', 'c'), ('a', 'b'), ('d', 'e')] {
        s += &format!(
            "[[corpus.history.pair]]\nbefore = '{}'\nafter = '{}'\n",
            full(b),
            full(a)
        );
    }
    s
}

struct Fx {
    root: PathBuf,
}

impl Fx {
    fn new() -> Fx {
        let _claim = support::claim_lock();
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "history-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // a path that exists (a leftover of an earlier process, perhaps with a reused process id) is skipped, never reused
        let root = support::unused(root);
        fs::create_dir_all(root.parent().unwrap()).expect("setup: parent");
        fs::create_dir(&root).expect("setup: the fixture directory must be new");
        for d in ["cwd", "temp"] {
            fs::create_dir(root.join(d)).expect("setup: directory");
        }
        fs::write(root.join("list.toml"), list_text()).expect("setup: list");
        for (c, files) in TREES {
            for (rel, bytes) in *files {
                let p = root.join("dest").join(ID).join(full(*c)).join(rel);
                fs::create_dir_all(p.parent().unwrap()).expect("setup: parent");
                fs::write(p, bytes).expect("setup: file");
            }
            assert!(
                root.join("dest").join(ID).join(full(*c)).is_dir(),
                "setup: a tree for every pin"
            );
        }
        Fx { root }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Runs the binary in `cwd` with TEMP and TMP set to `temp` and nothing else but SystemRoot.
    fn run(&self, temp: &Path, args: &[&str]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_provemap-eval"));
        child
            .current_dir(self.p("cwd"))
            .env_clear()
            .env("TEMP", temp)
            .env("TMP", temp)
            .env("TMPDIR", temp);
        if let Some(v) = std::env::var_os("SystemRoot") {
            child.env("SystemRoot", v);
        }
        // the options belong after the subcommand
        child
            .args(args)
            .args(["--corpora".as_ref(), self.p("list.toml").as_os_str()])
            .args(["--dest".as_ref(), self.p("dest").as_os_str()]);
        child.output().expect("setup: launching the binary")
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("fixture kept: {}", self.root.display());
        } else {
            fs::remove_dir_all(&self.root)
                .unwrap_or_else(|e| panic!("setup: removing the fixture: {e}"));
        }
    }
}

/// What a path in a listing is; a link is recorded as such and is neither followed nor read.
#[derive(Debug, PartialEq, Eq)]
enum Node {
    Dir,
    File(Vec<u8>),
    Link,
}

fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

/// Every entry below `dir` with the bytes of each file. Any error while observing is a setup failure, never an empty
/// or missing entry.
fn listing(dir: &Path) -> BTreeMap<String, Node> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        for e in
            fs::read_dir(dir).unwrap_or_else(|e| panic!("setup: read_dir {}: {e}", dir.display()))
        {
            let p = e
                .unwrap_or_else(|e| panic!("setup: entry of {}: {e}", dir.display()))
                .path();
            let m = fs::symlink_metadata(&p)
                .unwrap_or_else(|e| panic!("setup: metadata {}: {e}", p.display()));
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if is_link(&m) {
                out.insert(rel, Node::Link);
            } else if m.is_dir() {
                out.insert(rel, Node::Dir);
                walk(base, &p, out);
            } else {
                let bytes =
                    fs::read(&p).unwrap_or_else(|e| panic!("setup: reading {}: {e}", p.display()));
                out.insert(rel, Node::File(bytes));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn text(b: &[u8]) -> String {
    String::from_utf8(b.to_vec()).expect("UTF-8 output")
}

#[test]
fn pin_of_a_retrieved_tree_prints_two_lines_and_no_path() {
    let fx = Fx::new();
    let before = listing(&fx.root);
    let out = fx.run(&fx.p("temp"), &["fetch", ID, "--pin", &full('a')]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let list = fs::read(fx.p("list.toml")).unwrap();
    let sha: String = <sha2::Sha256 as sha2::Digest>::digest(&list)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let want = format!(
        "list-sha256 {sha}\n{ID}@{} digest {} files 3 verified\n",
        full('a'),
        digest(TREES[0].1)
    );
    assert_eq!(text(&out.stdout), want);
    assert!(!text(&out.stdout).contains(&*fx.root.to_string_lossy()));
    assert_eq!(listing(&fx.root), before, "nothing was written");
}

#[test]
fn history_replay_verifies_every_pair_and_cleans_up() {
    let fx = Fx::new();
    let cache = listing(&fx.p("dest"));
    let out = fx.run(&fx.p("temp"), &["history-replay", ID]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(!lines.is_empty(), "stdout is empty: {}", text(&out.stderr));
    assert_eq!(lines[0], format!("history-replay {ID}"));
    assert!(lines[1].starts_with("list-sha256 ") && lines[2].starts_with("platform "));
    assert_eq!(lines.last(), Some(&"result ok pairs 3 no-change 1"));
    assert_eq!(lines.iter().filter(|l| l.starts_with("result ")).count(), 1);
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.trim() == "verified: before digest, applied, after digest, bytes equal")
            .count(),
        3
    );
    assert!(lines.contains(&"  no change"));
    assert!(!stdout.contains(&*fx.root.to_string_lossy()));
    assert!(
        fs::read_dir(fx.p("temp")).unwrap().next().is_none(),
        "the private root is removed"
    );
    assert_eq!(listing(&fx.p("dest")), cache);
}

#[test]
fn history_replay_refuses_an_unsafe_scratch_directory_and_changes_nothing() {
    let fx = Fx::new();
    let inside_cwd = fx.p("cwd/overlap-temp");
    let inside_dest = fx.p("dest/overlap-scratch");
    for d in [&inside_cwd, &inside_dest] {
        fs::create_dir(d).expect("setup: scratch");
    }
    let rows: [(&str, PathBuf, &str); 3] = [
        ("TEMP inside the working directory", inside_cwd, "overlaps"),
        ("TEMP inside the cache", inside_dest, "overlaps"),
        ("TEMP missing", fx.p("no-such-temp"), "scratch directory"),
    ];
    for (what, temp, want) in rows {
        let before = listing(&fx.root);
        let out = fx.run(&temp, &["history-replay", ID]);
        assert_eq!(out.status.code(), Some(1), "{what}: {}", text(&out.stderr));
        assert!(
            text(&out.stderr).contains(want),
            "{what}: {}",
            text(&out.stderr)
        );
        assert!(out.stdout.is_empty(), "{what}");
        assert_eq!(listing(&fx.root), before, "{what}");
    }
}

#[test]
fn history_replay_of_an_absent_tree_is_a_refusal_that_creates_nothing() {
    let fx = Fx::new();
    fs::remove_dir_all(fx.p("dest").join(ID).join(full('c'))).expect("setup: remove a tree");
    let before = listing(&fx.root);
    let out = fx.run(&fx.p("temp"), &["history-replay", ID]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains(&format!(
            "{ID}@{} is not retrieved: run fetch {ID} --pin {}",
            full('c'),
            full('c')
        )),
        "{}",
        text(&out.stderr)
    );
    assert!(out.stdout.is_empty());
    assert_eq!(listing(&fx.root), before);
}

/// A retained root whose name an older scheme would reuse (same process id and counter) does not break a new fixture and
/// is never touched.
#[test]
fn a_retained_fixture_root_with_the_same_process_id_and_counter_does_not_break_a_new_fixture() {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&base).expect("setup: base");
    let mut kept = vec![];
    let planting = support::claim_lock();
    for k in 0..64 {
        let p = base.join(format!("history-replay-{}-{k}", std::process::id()));
        match fs::create_dir(&p) {
            Ok(()) => {
                fs::write(p.join("sentinel.txt"), b"retained").expect("setup: sentinel");
                kept.push(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("setup: creating {}: {e}", p.display()),
        }
    }
    drop(planting);
    let fx = Fx::new();
    assert!(fx.root.is_dir() && !kept.contains(&fx.root));
    for p in &kept {
        assert_eq!(
            fs::read(p.join("sentinel.txt")).unwrap(),
            b"retained",
            "{}",
            p.display()
        );
    }
    drop(fx);
    for p in kept {
        fs::remove_dir_all(&p)
            .unwrap_or_else(|e| panic!("setup: removing the test's own root {}: {e}", p.display()));
    }
}

/// A scratch directory of its own for the direct checks of `support::unused`: created exclusively with a plain
/// `create_dir` under a test-local name (these tests must not depend on the helper they challenge). A failing test leaves
/// it in place.
fn probe_dir(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "unused-probe-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(dir.parent().unwrap()).expect("setup: parent");
    fs::create_dir(&dir).expect("setup: the probe directory must be new");
    dir
}

/// The look-up skips what exists (a directory, a plain file) and touches none of it.
#[test]
fn an_unused_name_skips_existing_paths_and_touches_none() {
    let base = probe_dir("skip");
    fs::write(base.join("x"), b"a file").expect("setup: file");
    fs::create_dir(base.join("x-1")).expect("setup: directory");
    fs::write(base.join("x-1").join("sentinel.txt"), b"retained").expect("setup: sentinel");
    assert_eq!(support::unused(base.join("x")), base.join("x-2"));
    assert_eq!(support::unused(base.join("fresh")), base.join("fresh"));
    assert_eq!(fs::read(base.join("x")).unwrap(), b"a file");
    assert_eq!(
        fs::read(base.join("x-1").join("sentinel.txt")).unwrap(),
        b"retained"
    );
    assert!(
        !base.join("x-2").exists() && !base.join("fresh").exists(),
        "the look-up creates nothing"
    );
    fs::remove_dir_all(&base).expect("setup: removing the test's own probe directory");
}

/// The search is bounded: when the candidate and its 63 successors all exist the setup fails instead of looping.
#[test]
fn an_exhausted_search_is_a_setup_failure() {
    let base = probe_dir("exhausted");
    fs::create_dir(base.join("x")).expect("setup: candidate");
    for k in 1..64 {
        fs::create_dir(base.join(format!("x-{k}"))).expect("setup: successor");
    }
    let got = std::panic::catch_unwind(|| support::unused(base.join("x")));
    let payload = got.expect_err("the exhausted search must fail");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .expect("a text panic payload");
    assert!(
        message.starts_with("setup: no unused name after 64 tries"),
        "{message}"
    );
    fs::remove_dir_all(&base).expect("setup: removing the test's own probe directory");
}

/// Windows refuses a name with a reserved character (invalid name, not "not found"): the look-up fails closed and does
/// not take the name as absent.
#[cfg(windows)]
#[test]
fn a_look_up_error_other_than_not_found_is_a_setup_failure() {
    let base = probe_dir("invalid");
    let got = std::panic::catch_unwind(|| support::unused(base.join("a|b")));
    let payload = got.expect_err("the look-up must fail");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .expect("a text panic payload");
    assert!(message.starts_with("setup: cannot look up "), "{message}");
    fs::remove_dir_all(&base).expect("setup: removing the test's own probe directory");
}
