//! Offline tests of the history retrieval and replay: synthetic trees only, a counting fake downloader, no network and
//! no real corpus. Fixtures are new directories under a dedicated folder of the system temporary directory; a failing
//! test leaves its fixture in place and names it. "setup:" in a panic marks a fixture that could not be built, which is
//! never evidence of behaviour.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use super::*;
use crate::fetch::{self, Tree};
use crate::{FetchArgs, Paths, fetch_cmd};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A new fixture directory, deleted when dropped unless the test is failing. Read-only files that a test made itself
/// are registered with `set_readonly` and are the only ones restored before the deletion.
struct Fx {
    root: PathBuf,
    owner: bool,
    readonly: RefCell<Vec<PathBuf>>,
}

/// Claims a new directory below `base` with the first generated name that is still unused. A name that exists (a root a
/// process left behind, perhaps with a reused process id) is skipped and never touched; any other error is a setup failure.
fn claim_root(base: &Path, mut next: impl FnMut() -> String) -> PathBuf {
    for _ in 0..64 {
        let root = base.join(next());
        match fs::create_dir(&root) {
            Ok(()) => return root,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("setup: creating the fixture root {}: {e}", root.display()),
        }
    }
    panic!("setup: no unused fixture name after 64 attempts");
}

impl Fx {
    fn new(name: &str) -> Fx {
        let base = std::env::temp_dir().join("provemap-eval-history-tests");
        fs::create_dir_all(&base).expect("setup: base");
        let root = claim_root(&base, || {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            format!(
                "{}-{nanos}-{}-{name}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )
        });
        Fx {
            root,
            owner: true,
            readonly: RefCell::default(),
        }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Makes a file this test owns read-only and remembers it for the cleanup.
    fn set_readonly(&self, path: &Path) {
        assert!(
            fs::symlink_metadata(path)
                .expect("setup: file to protect")
                .is_file(),
            "setup: {} is not a plain file",
            path.display()
        );
        let mut perm = fs::metadata(path).expect("setup: metadata").permissions();
        perm.set_readonly(true);
        fs::set_permissions(path, perm).expect("setup: set read-only");
        self.readonly.borrow_mut().push(path.to_path_buf());
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !self.owner {
            return;
        }
        if std::thread::panicking() {
            eprintln!("fixture kept: {}", self.root.display());
            return;
        }
        for p in self.readonly.borrow().iter() {
            clear_readonly(p);
        }
        fs::remove_dir_all(&self.root)
            .unwrap_or_else(|e| panic!("setup: removing the fixture {}: {e}", self.root.display()));
    }
}

/// Clears the read-only attribute of one plain file; never follows or changes a link.
#[allow(
    clippy::permissions_set_readonly_false,
    reason = "a Windows file attribute of a fixture file the test made read-only itself"
)]
fn clear_readonly(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => {
            let mut perm = m.permissions();
            perm.set_readonly(false);
            fs::set_permissions(path, perm)
                .unwrap_or_else(|e| panic!("setup: clearing read-only of {}: {e}", path.display()));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => panic!("setup: cannot observe {}: {e}", path.display()),
    }
}

/// True when the path is there (a link counts as there); any error other than absence is a setup failure.
fn present(p: &Path) -> bool {
    match fs::symlink_metadata(p) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => panic!("setup: cannot observe {}: {e}", p.display()),
    }
}

fn absent(p: &Path) {
    assert!(!present(p), "{} must be absent", p.display());
}

/// The names in a directory, sorted; an unreadable directory is a setup failure.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("setup: read_dir {}: {e}", dir.display()))
        .map(|e| {
            e.unwrap_or_else(|e| panic!("setup: entry of {}: {e}", dir.display()))
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    v.sort();
    v
}

/// A file of a synthetic tree.
type Files<'a> = &'a [(&'a str, &'a [u8])];

fn put(dir: &Path, files: Files) {
    for (rel, bytes) in files {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).expect("setup: parent");
        fs::write(&p, bytes).expect("setup: file");
    }
}

/// The documented tree digest, computed here and not by any production routine.
fn digest_of(files: Files) -> String {
    digest_with(files, " ")
}

fn digest_with(files: Files, separator: &str) -> String {
    let mut sorted = files.to_vec();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut records = Vec::new();
    for (path, bytes) in sorted {
        records.extend(blake3::hash(bytes).to_hex().as_bytes());
        records.extend(separator.as_bytes());
        records.extend(path.as_bytes());
        records.push(b'\n');
    }
    blake3::hash(&records).to_hex().to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn full(c: char) -> String {
    c.to_string().repeat(40)
}

/// What a path in a listing is. A link is recorded as such: it is neither followed nor read.
#[derive(Debug, PartialEq, Eq, Clone)]
enum Node {
    Dir,
    File(Vec<u8>),
    Link,
}

fn is_link(m: &fs::Metadata) -> bool {
    m.file_type().is_symlink() || attributes(m) & 0x400 != 0
}

/// Every entry below `dir` by relative path with the bytes of each file: the state a refusal must leave alone. Any
/// error while observing is a setup failure, never an empty or missing entry.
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

// ---- the synthetic corpus list --------------------------------------------------------------------------------

const DOCS: &str = "markdown-docs";
const HELD: &str = "markdown-held";
const PLAIN: &str = "markdown-plain";
const RUST: &str = "rust-dev";
const PAIRS: &str = "markdown-pairs";

/// The files of the trees of the default list, by commit character.
fn tree_files(c: char) -> Vec<(&'static str, &'static [u8])> {
    match c {
        'a' => vec![
            ("README.md", b"# one\n"),
            ("docs/a.md", b"alpha\n"),
            ("docs/old.md", b"old\n"),
            ("keep.md", b"keep\n"),
            ("src/lib.rs", b"fn a() {}\n"),
        ],
        'b' => vec![
            ("README.md", b"# one\n"),
            ("docs/a.md", b"alphb\n"),
            ("docs/new.md", b"new\n"),
            ("keep.md", b"keep\n"),
            ("src/lib.rs", b"fn a() {}\n"),
        ],
        'c' => vec![
            ("README.md", b"# one\n"),
            ("docs/a.md", b"alphb\n"),
            ("docs/deep/x/y.md", b"deep\n"),
            ("keep.md", b"keep2\n"),
            ("src/lib.rs", b"fn a() {}\n"),
        ],
        'd' | 'e' => vec![("a.md", b"same\n"), ("b/c.md", b"same too\n")],
        'f' => vec![("x.md", b"held\n")],
        '1' => vec![("src/lib.rs", b"fn x() {}\n")],
        _ => vec![("p.md", b"plain\n")],
    }
}

fn dig(c: char) -> String {
    digest_of(&tree_files(c))
}

type Owned = Vec<(String, Vec<u8>)>;

fn owned(files: Files) -> Owned {
    files
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_vec()))
        .collect()
}

fn refs(o: &Owned) -> Vec<(&str, &[u8])> {
    o.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect()
}

/// One entry of a synthetic list with the trees of all its pins.
#[derive(Clone)]
struct Ent {
    id: String,
    language: &'static str,
    held_out: bool,
    commit: char,
    alt: Option<char>,
    endpoints: Vec<char>,
    pairs: Vec<(char, char)>,
    trees: BTreeMap<char, Owned>,
}

fn ent(id: &str, language: &'static str, held_out: bool, commit: char) -> Ent {
    Ent {
        id: id.into(),
        language,
        held_out,
        commit,
        alt: None,
        endpoints: vec![],
        pairs: vec![],
        trees: BTreeMap::from([(commit, owned(&tree_files(commit)))]),
    }
}

/// A Markdown entry whose first tree pins the primary commit and whose others are endpoints, with the given pairs.
fn multi_ent(trees: &[(char, Files)], pairs: &[(char, char)]) -> Ent {
    let mut e = ent(PAIRS, "markdown", false, trees[0].0);
    e.endpoints = trees[1..].iter().map(|t| t.0).collect();
    e.pairs = pairs.to_vec();
    e.trees = trees.iter().map(|(c, f)| (*c, owned(f))).collect();
    e
}

fn pair_ent(a: Files, b: Files) -> Ent {
    multi_ent(&[('a', a), ('b', b)], &[('a', 'b')])
}

impl Ent {
    fn dig(&self, c: char) -> String {
        digest_of(&refs(&self.trees[&c]))
    }

    fn pins(&self) -> Vec<char> {
        std::iter::once(self.commit)
            .chain(self.alt)
            .chain(self.endpoints.iter().copied())
            .collect()
    }
}

fn toml_of(ents: &[Ent]) -> String {
    let mut s = String::new();
    for e in ents {
        let name = e.id.strip_prefix("markdown-").unwrap_or(&e.id);
        s += &format!(
            "[[corpus]]\nid = '{}'\nlanguage = '{}'\nrepository = 'https://github.com/o/{name}'\ncommit = '{}'\ntree_digest = '{}'\n",
            e.id,
            e.language,
            full(e.commit),
            e.dig(e.commit)
        );
        if let Some(a) = e.alt {
            s += &format!(
                "alt_commit = '{}'\nalt_tree_digest = '{}'\n",
                full(a),
                e.dig(a)
            );
        }
        s += &format!(
            "licence = 'MIT'\nheld_out = {}\nbatch = 2\nexecutes = []\nstripped = []\nreviewer = 'fixture'\nreviewed = 2026-12-14\n",
            e.held_out
        );
        for c in &e.endpoints {
            s += &format!(
                "[[corpus.history.endpoint]]\ncommit = '{}'\ntree_digest = '{}'\nlicence = 'MIT'\nexecutes = []\nstripped = []\nreviewer = 'fixture'\nreviewed = 2026-12-14\n",
                full(*c),
                e.dig(*c)
            );
        }
        for (b, a) in &e.pairs {
            s += &format!(
                "[[corpus.history.pair]]\nbefore = '{}'\nafter = '{}'\n",
                full(*b),
                full(*a)
            );
        }
    }
    s
}

/// The development Markdown entry with three pairs: list order is not sorted and tree b is shared by two pairs.
fn docs_entry() -> Ent {
    let mut e = ent(DOCS, "markdown", false, 'a');
    e.alt = Some('b');
    e.endpoints = vec!['c', 'd', 'e'];
    e.pairs = vec![('b', 'c'), ('a', 'b'), ('d', 'e')];
    for c in ['b', 'c', 'd', 'e'] {
        e.trees.insert(c, owned(&tree_files(c)));
    }
    e
}

fn default_ents() -> Vec<Ent> {
    vec![
        docs_entry(),
        ent(HELD, "markdown", true, 'f'),
        ent(RUST, "rust", false, '1'),
        ent(PLAIN, "markdown", false, '2'),
    ]
}

/// A list, its cache (one tree for every pin) and the directories of one test.
struct World {
    fx: Rc<Fx>,
    list: PathBuf,
    dest: PathBuf,
    temp: PathBuf,
    ents: Vec<Ent>,
}

impl World {
    fn new(name: &str) -> World {
        World::with(name, default_ents(), true)
    }

    fn with(name: &str, ents: Vec<Ent>, trees: bool) -> World {
        let w = World::at(Rc::new(Fx::new(name)), ents);
        fs::write(&w.list, toml_of(&w.ents)).expect("setup: list");
        fs::create_dir(&w.temp).expect("setup: temp");
        if trees {
            w.cache();
        }
        w
    }

    fn at(fx: Rc<Fx>, ents: Vec<Ent>) -> World {
        World {
            list: fx.p("list.toml"),
            dest: fx.p("dest"),
            temp: fx.p("temp"),
            fx,
            ents,
        }
    }

    /// A tree for every pin of the list: no pin can reach a downloader, and a missing tree fails here.
    fn cache(&self) {
        for e in &self.ents {
            for c in e.pins() {
                let dir = self.tree(&e.id, c);
                fs::create_dir_all(&dir).expect("setup: tree");
                put(&dir, &refs(&e.trees[&c]));
            }
        }
        self.assert_complete();
    }

    fn assert_complete(&self) {
        for e in &self.ents {
            for c in e.pins() {
                assert!(
                    self.tree(&e.id, c).is_dir(),
                    "setup: no tree for {}@{c}",
                    e.id
                );
            }
        }
    }

    fn tree(&self, id: &str, c: char) -> PathBuf {
        self.dest.join(id).join(full(c))
    }

    fn list_sha(&self) -> String {
        sha256_hex(&fs::read(&self.list).unwrap())
    }
}

// ---- the counting fake downloader and the commands --------------------------------------------------------------

/// Writes a synthetic tree where the real fetcher would, and counts its calls; it never touches the network.
struct Dl {
    calls: RefCell<Vec<PathBuf>>,
    files: Vec<(&'static str, &'static [u8])>,
    during: RefCell<Option<Box<dyn Fn(&Path)>>>,
}

impl Dl {
    fn new(files: Vec<(&'static str, &'static [u8])>) -> Dl {
        Dl {
            calls: RefCell::default(),
            files,
            during: RefCell::default(),
        }
    }

    fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    fn call(&self, _repository: &str, _commit: &str, dir: &Path) -> anyhow::Result<Tree> {
        self.calls.borrow_mut().push(dir.to_path_buf());
        if let Some(f) = &*self.during.borrow() {
            f(dir);
        }
        // the downloader creates its destination before it extracts, so an archive without files leaves an empty one
        fs::create_dir_all(dir).expect("setup: the fake creates its destination");
        put(dir, &self.files);
        Ok(Tree {
            digest: digest_of(&self.files),
            files: self.files.len(),
            stripped: vec![],
            links: vec![],
        })
    }
}

fn pin_cmd(
    w: &World,
    ids: &[&str],
    commit: &str,
    approved: bool,
    dl: &Dl,
    h: &Hooks,
) -> (anyhow::Result<()>, String) {
    let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    let paths = Paths {
        corpora: w.list.clone(),
        dest: Some(w.dest.clone()),
    };
    let args = FetchArgs {
        ids: &ids,
        alt: false,
        held_out_approved: approved,
        pin: Some(commit),
        paths: &paths,
    };
    let mut out = Vec::new();
    let r = fetch_cmd(&args, &|r, c, d| dl.call(r, c, d), h, &mut out);
    (r, String::from_utf8(out).unwrap())
}

fn legacy_cmd(w: &World, id: &str, approved: bool, dl: &Dl) -> (anyhow::Result<()>, String) {
    let ids = [id.to_string()];
    let paths = Paths {
        corpora: w.list.clone(),
        dest: Some(w.dest.clone()),
    };
    let args = FetchArgs {
        ids: &ids,
        alt: false,
        held_out_approved: approved,
        pin: None,
        paths: &paths,
    };
    let mut out = Vec::new();
    let r = fetch_cmd(&args, &|r, c, d| dl.call(r, c, d), &Hooks::real(), &mut out);
    (r, String::from_utf8(out).unwrap())
}

fn err_text(r: &anyhow::Result<()>) -> String {
    match r {
        Ok(()) => panic!("expected a refusal, got success"),
        Err(e) => e.to_string(),
    }
}

/// What a successful `--pin` prints, from the fixture and independent digests.
fn pin_out(w: &World, id: &str, c: char) -> String {
    let n = tree_files(c).len();
    format!(
        "list-sha256 {}\n{id}@{} digest {} files {n} verified\n",
        w.list_sha(),
        full(c),
        dig(c)
    )
}

struct Replay {
    result: anyhow::Result<()>,
    out: String,
    err: String,
}

fn replay_with(w: &World, id: &str, temp: &Path, h: &Hooks) -> Replay {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let result = history_replay_cmd(id, &w.list, &w.dest, temp, &mut out, &mut err, h);
    Replay {
        result,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn replay(w: &World, id: &str) -> Replay {
    replay_with(w, id, &w.temp, &Hooks::real())
}

// ---- retrieval: fetch <ID> --pin <COMMIT> through fetch_cmd and a counting fake -----------------------------------

/// A refusal: exact text, nothing printed, zero downloads and a recursive listing of the fixture identical.
fn refused(w: &World, ids: &[&str], commit: &str, approved: bool, h: &Hooks, want: &str) {
    let dl = Dl::new(vec![]);
    let before = listing(&w.fx.root);
    let (r, out) = pin_cmd(w, ids, commit, approved, &dl, h);
    assert_eq!(err_text(&r), want);
    assert_eq!(dl.count(), 0, "a refusal must precede any download");
    assert!(out.is_empty(), "stdout of a refusal: {out:?}");
    assert_eq!(
        listing(&w.fx.root),
        before,
        "a refusal leaves the file system as found"
    );
}

#[test]
fn pin_serves_primary_alternate_and_endpoint_from_the_cache() {
    let w = World::new("pin-ok");
    let before = listing(&w.fx.root);
    for c in ['a', 'b', 'c'] {
        let dl = Dl::new(vec![]);
        let (r, out) = pin_cmd(&w, &[DOCS], &full(c), false, &dl, &Hooks::real());
        r.expect("a pin of the entry");
        assert_eq!(out, pin_out(&w, DOCS, c));
        assert_eq!(dl.count(), 0);
        assert!(
            !out.contains(&*w.fx.root.to_string_lossy()),
            "no host path on stdout"
        );
    }
    assert_eq!(listing(&w.fx.root), before, "the cache is untouched");
}

#[test]
fn pin_refuses_a_commit_the_entry_does_not_pin() {
    let w = World::new("pin-scope");
    for (what, c) in [
        ("another entry's pin", full('1')),
        ("an unlisted commit", full('9')),
        ("a held-out entry's pin", full('f')),
    ] {
        let want = format!("{DOCS} does not pin {c}");
        refused(&w, &[DOCS], &c, false, &Hooks::real(), &want);
        let _ = what;
    }
}

#[test]
fn pin_refuses_a_held_out_entry_with_or_without_the_flag_and_serves_a_development_one_either_way() {
    let w = World::new("pin-held");
    let want = format!("{HELD} is held out: --pin serves development corpora only");
    for approved in [false, true] {
        refused(&w, &[HELD], &full('f'), approved, &Hooks::real(), &want);
    }
    let mut outs = vec![];
    for approved in [false, true] {
        let dl = Dl::new(vec![]);
        let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), approved, &dl, &Hooks::real());
        r.expect("a development entry");
        assert_eq!(dl.count(), 0);
        outs.push(out);
    }
    assert_eq!(outs[0], outs[1]);
    assert_eq!(outs[0], pin_out(&w, DOCS, 'a'));
}

#[test]
fn pin_takes_exactly_one_id_and_checks_the_list_after_that() {
    let w = World::new("pin-multi");
    refused(
        &w,
        &[DOCS, PLAIN],
        &full('a'),
        false,
        &Hooks::real(),
        "--pin takes exactly one corpus id",
    );
    let bad = World::with("pin-list", vec![docs_entry(), docs_entry()], false);
    refused(
        &bad,
        &[DOCS],
        &full('a'),
        false,
        &Hooks::real(),
        &format!("{DOCS} is listed twice"),
    );
    refused(
        &bad,
        &[DOCS, PLAIN],
        &full('a'),
        false,
        &Hooks::real(),
        "--pin takes exactly one corpus id",
    );
    refused(
        &w,
        &["nope"],
        &full('a'),
        false,
        &Hooks::real(),
        "nope is not listed",
    );
}

#[test]
fn pin_commit_must_be_a_full_lowercase_sha() {
    let w = World::new("pin-shape");
    for bad in [
        "a".repeat(39),
        "a".repeat(41),
        "A".repeat(40),
        "g".repeat(40),
        String::new(),
        "aaaaaaaa".to_owned(),
    ] {
        refused(
            &w,
            &[DOCS],
            &bad,
            false,
            &Hooks::real(),
            &format!("{bad} is not a full lowercase commit SHA"),
        );
    }
    let dl = Dl::new(vec![]);
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("the lowercase pin is accepted");
}

#[test]
fn pin_chain_is_resolved_without_creating_or_canonicalising_what_is_absent() {
    // dest/<id> is absent below an existing dest: created through the existing prefix
    let w = World::with("pin-chain-a", default_ents(), false);
    fs::create_dir(&w.dest).unwrap();
    let dl = Dl::new(tree_files('a'));
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("dest exists, dest/id absent");
    assert_eq!((dl.count(), out), (1, pin_out(&w, DOCS, 'a')));
    // a wholly absent chain below a deeper dest
    let mut deep = World::with("pin-chain-b", default_ents(), false);
    deep.dest = deep.fx.p("one/two/three");
    let dl = Dl::new(tree_files('a'));
    let (r, _) = pin_cmd(&deep, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("an absent dest chain is created, never canonicalised");
    assert!(deep.tree(DOCS, 'a').is_dir());
    // dest/<id> with a simulated reparse attribute, with ordinary attributes as the control
    let w = World::new("pin-chain-c");
    let link = move |p: &Path, m: &fs::Metadata| {
        if p.file_name().is_some_and(|n| n == DOCS) {
            0x400
        } else {
            attributes(m)
        }
    };
    let h = Hooks {
        attributes: Box::new(link),
        ..Hooks::real()
    };
    refused(
        &w,
        &[DOCS],
        &full('a'),
        false,
        &h,
        &format!("{DOCS}: not a plain directory (reparse_point)"),
    );
    let plain = |_: &Path, m: &fs::Metadata| if m.is_dir() { 0x10 } else { 0x20 };
    let h = Hooks {
        attributes: Box::new(plain),
        ..Hooks::real()
    };
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &Dl::new(vec![]), &h);
    r.expect("ordinary attributes are accepted");
    // an existing dest that is a file
    let f = World::with("pin-chain-d", default_ents(), false);
    fs::write(&f.dest, b"a file").unwrap();
    let dl = Dl::new(tree_files('a'));
    let before = listing(&f.fx.root);
    let (r, _) = pin_cmd(&f, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    assert!(err_text(&r).contains("not a plain directory"), "{r:?}");
    assert_eq!((dl.count(), listing(&f.fx.root)), (0, before));
}

#[test]
fn pin_of_an_existing_tree_is_verified_and_never_repaired() {
    let w = World::new("pin-exists");
    let tampered = w.tree(DOCS, 'a').join("keep.md");
    fs::write(&tampered, b"tampered").unwrap();
    let before = listing(&w.fx.root);
    let want = format!("{DOCS}@{}: tree digest", full('a'));
    for _ in 0..2 {
        let dl = Dl::new(tree_files('a'));
        let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
        let e = err_text(&r);
        assert!(
            e.starts_with(&want)
                && e.contains(&format!("differs from the listed {}", dig('a')))
                && e.ends_with("; kept"),
            "{e}"
        );
        assert_eq!((dl.count(), out.as_str()), (0, ""));
        assert_eq!(
            listing(&w.fx.root),
            before,
            "the wrong tree is kept as it is"
        );
    }
}

#[test]
fn pin_refuses_an_empty_tree_whatever_the_pin_says() {
    let mut e = ent("markdown-empty", "markdown", false, 'f');
    e.trees.insert('f', vec![]);
    let w = World::with("pin-empty", vec![e], false);
    fs::create_dir_all(w.tree("markdown-empty", 'f')).unwrap();
    let dl = Dl::new(vec![]);
    let (r, _) = pin_cmd(
        &w,
        &["markdown-empty"],
        &full('f'),
        false,
        &dl,
        &Hooks::real(),
    );
    assert!(err_text(&r).contains("empty-tree"), "{r:?}");
    assert_eq!(dl.count(), 0);
}

#[test]
fn pin_cold_download_goes_through_a_private_stage_and_publishes_a_verified_tree() {
    let w = World::with("pin-cold", default_ents(), false);
    let parent = w.dest.join(DOCS);
    let target = w.tree(DOCS, 'a');
    let seen: Rc<RefCell<Option<(bool, bool, PathBuf)>>> = Rc::default();
    let dl = Dl::new(tree_files('a'));
    {
        let (p, t, seen) = (parent.clone(), target.clone(), seen.clone());
        *dl.during.borrow_mut() = Some(Box::new(move |dir| {
            *seen.borrow_mut() = Some((p.is_dir(), !present(&t), dir.to_path_buf()))
        }));
    }
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("a cold retrieval");
    let (parent_present, target_absent, download_dir) =
        seen.borrow().clone().expect("one download");
    assert!(
        parent_present,
        "the parent <dest>/<id> exists when the download starts"
    );
    assert!(target_absent, "the target must not be created by planning");
    let stage = download_dir.parent().unwrap();
    assert!(
        stage
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".stage-")
    );
    assert_eq!(
        fs::canonicalize(stage.parent().unwrap()).unwrap(),
        fs::canonicalize(&parent).unwrap()
    );
    assert_eq!(
        download_dir.file_name().unwrap().to_string_lossy(),
        full('a')
    );
    assert_eq!((dl.count(), out), (1, pin_out(&w, DOCS, 'a')));
    assert_eq!(
        listing(&target),
        listing_of(&tree_files('a')),
        "final matching bytes"
    );
    assert_eq!(names(&parent), [full('a')], "the stage is removed");
}

/// The listing a tree of these files must have.
fn listing_of(files: Files) -> BTreeMap<String, Node> {
    let fx = Fx::new("listing-of");
    put(&fx.root, files);
    listing(&fx.root)
}

#[test]
fn pin_cold_wrong_tree_keeps_the_stage_and_leaves_the_target_absent() {
    let w = World::with("pin-cold-wrong", default_ents(), false);
    let parent = w.dest.join(DOCS);
    fs::create_dir_all(parent.join(".stage-old")).unwrap();
    fs::write(parent.join(".stage-old/f.txt"), b"foreign stage").unwrap();
    fs::write(parent.join(format!(".part-{}", full('a'))), b"foreign part").unwrap();
    let foreign = listing(&parent);
    let dl = Dl::new(tree_files('b'));
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    let e = err_text(&r);
    assert!(
        e.contains("differs from the listed") && e.contains(".stage-"),
        "{e}"
    );
    assert_eq!((dl.count(), out.as_str()), (1, ""));
    absent(&w.tree(DOCS, 'a'));
    let stages: Vec<_> = names(&parent)
        .into_iter()
        .filter(|n| n.starts_with(".stage-") && n != ".stage-old")
        .collect();
    assert_eq!(stages.len(), 1, "the failing tree is kept in its stage");
    let now = listing(&parent);
    for (k, v) in foreign {
        assert_eq!(now.get(&k), Some(&v), "foreign entry {k} untouched");
    }
}

/// The foreign target of the claim: created exactly at the publication operation.
fn claim(kind: &str) -> (World, anyhow::Result<()>, Dl) {
    let w = World::with(&format!("pin-claim-{kind}"), default_ents(), false);
    let target = w.tree(DOCS, 'a');
    let k = kind.to_owned();
    let before_claim = move |t: &Path| match k.as_str() {
        "empty" => fs::create_dir(t).unwrap(),
        "full" => {
            fs::create_dir(t).unwrap();
            fs::write(t.join("foreign.txt"), b"foreign").unwrap();
        }
        "file" => fs::write(t, b"i am a file").unwrap(),
        _ => put(t, &tree_files('a')),
    };
    let h = Hooks {
        before_claim: Box::new(before_claim),
        ..Hooks::real()
    };
    let dl = Dl::new(tree_files('a'));
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &h);
    assert_eq!(dl.count(), 1);
    let _ = target;
    (w, r, dl)
}

#[test]
fn pin_claim_never_replaces_or_fills_a_foreign_target() {
    for kind in ["empty", "full", "file"] {
        let (w, r, _) = claim(kind);
        let e = err_text(&r);
        assert!(
            e.contains("does not verify") && e.contains(".stage-"),
            "{kind}: {e}"
        );
        let t = w.tree(DOCS, 'a');
        match kind {
            "empty" => assert!(
                t.is_dir() && names(&t).is_empty(),
                "the empty foreign target is still empty"
            ),
            "full" => assert_eq!(
                listing(&t),
                listing_of(&[("foreign.txt", b"foreign")]),
                "a non-empty foreign target is unchanged"
            ),
            _ => assert_eq!(fs::read(&t).unwrap(), b"i am a file"),
        }
        let stage = names(&w.dest.join(DOCS))
            .into_iter()
            .find(|n| n.starts_with(".stage-"))
            .expect("the verified stage is kept");
        assert!(
            w.dest
                .join(DOCS)
                .join(stage)
                .join(full('a'))
                .join("keep.md")
                .is_file()
        );
    }
    // a complete correct target created at that moment verifies, and the run's own stage is removed
    let (w, r, _) = claim("complete");
    r.expect("a correct tree created by another run verifies");
    assert_eq!(names(&w.dest.join(DOCS)), [full('a')]);
}

#[test]
fn pin_target_created_during_the_download_is_verified_not_overwritten() {
    let w = World::with("pin-cold-race", default_ents(), false);
    let dl = Dl::new(tree_files('a'));
    let t = w.tree(DOCS, 'a');
    *dl.during.borrow_mut() = Some(Box::new(move |_| put(&t, &tree_files('a'))));
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("verified");
    assert_eq!((dl.count(), out), (1, pin_out(&w, DOCS, 'a')));
}

#[test]
fn pin_fill_never_overwrites_and_the_final_proof_reads_the_disk_again() {
    let w = World::with("pin-fill-a", default_ents(), false);
    let t = w.tree(DOCS, 'a');
    let tt = t.clone();
    // directories are created just before their first file, so the foreign file is a later root-level path
    let collide = move |k: usize, dir: &Path| {
        if k == 1 {
            fs::write(dir.join("keep.md"), b"foreign")?;
        }
        let _ = &tt;
        Ok(())
    };
    let h = Hooks {
        fill_step: Box::new(collide),
        ..Hooks::real()
    };
    let dl = Dl::new(tree_files('a'));
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &h);
    r.expect_err("a colliding file must fail the fill");
    assert_eq!(fs::read(t.join("keep.md")).unwrap(), b"foreign");
    // a foreign directory where the fill needs to create one is an error as well: nothing is reused or overwritten
    let w = World::with("pin-fill-c", default_ents(), false);
    let dir_collide = |k: usize, dir: &Path| {
        if k == 1 {
            fs::create_dir(dir.join("docs"))?;
            fs::write(dir.join("docs/a.md"), b"foreign")?;
        }
        Ok(())
    };
    let h = Hooks {
        fill_step: Box::new(dir_collide),
        ..Hooks::real()
    };
    let dl = Dl::new(tree_files('a'));
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &h);
    r.expect_err("a foreign directory must fail the fill");
    assert_eq!(
        fs::read(w.tree(DOCS, 'a').join("docs/a.md")).unwrap(),
        b"foreign"
    );
    let w = World::with("pin-fill-b", default_ents(), false);
    let append = |k: usize, dir: &Path| {
        if k == 1 {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(dir.join("README.md"))?;
            io::Write::write_all(&mut f, b"!")?;
        }
        Ok(())
    };
    let h = Hooks {
        fill_step: Box::new(append),
        ..Hooks::real()
    };
    let (r, out) = pin_cmd(
        &w,
        &[DOCS],
        &full('a'),
        false,
        &Dl::new(tree_files('a')),
        &h,
    );
    assert!(err_text(&r).contains("differs from the listed"), "{r:?}");
    assert!(out.is_empty());
}

#[test]
fn pin_stage_name_is_exclusive() {
    let w = World::new("pin-name");
    fs::remove_dir_all(w.tree(DOCS, 'a')).unwrap();
    let existing = w.dest.join(DOCS).join(".stage-fixed");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("sentinel.txt"), b"sentinel").unwrap();
    let h = Hooks {
        next_name: Box::new(|_| ".stage-fixed".to_owned()),
        ..Hooks::real()
    };
    let dl = Dl::new(tree_files('a'));
    let before = listing(&w.fx.root);
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &h);
    r.expect_err("an existing stage name is an error");
    assert_eq!(
        (dl.count(), fs::read(existing.join("sentinel.txt")).unwrap()),
        (0, b"sentinel".to_vec())
    );
    assert_eq!(listing(&w.fx.root), before);
}

#[test]
fn an_interrupted_claim_leaves_a_partial_target_that_nothing_accepts() {
    let w = World::new("interrupt-pin");
    fs::remove_dir_all(w.tree(DOCS, 'a')).unwrap();
    let h = Hooks {
        fill_step: Box::new(|k, _| {
            if k == 1 {
                Err(io::Error::other("interrupted"))
            } else {
                Ok(())
            }
        }),
        ..Hooks::real()
    };
    let dl = Dl::new(tree_files('a'));
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &h);
    r.expect_err("the interrupted fill fails");
    assert!(out.is_empty());
    let t = w.tree(DOCS, 'a');
    assert!(t.join("README.md").is_file(), "a partial target is left");
    absent(&t.join("src/lib.rs"));
    let after_first = listing(&w.fx.root);
    let dl2 = Dl::new(tree_files('a'));
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl2, &Hooks::real());
    assert!(err_text(&r).contains("differs from the listed"), "{r:?}");
    assert_eq!(
        (dl2.count(), listing(&w.fx.root)),
        (0, after_first),
        "nothing is repaired, reused or downloaded"
    );
    let rp = replay(&w, DOCS);
    assert!(
        err_text(&rp.result).contains("differs from the listed"),
        "{:?}",
        rp.result
    );
    assert!(rp.out.is_empty());
}

#[test]
fn directory_names_of_an_id_are_checked_on_the_function() {
    let d = Path::new("dest");
    for (id, reason) in [
        ("x.", "trailing_dot_or_space"),
        ("x ", "trailing_dot_or_space"),
        (".x", "leading dot"),
        ("a/b", "syntax"),
        ("a\\b", "syntax"),
        ("..", "syntax"),
        ("candidates", "candidates"),
        ("CANDIDATES", "candidates"),
        ("Candidates", "candidates"),
        ("CON", "reserved_name"),
    ] {
        let e = corpus_dir(d, id, &full('a')).expect_err(id);
        assert!(e.contains(reason), "{id}: {e}");
    }
    for id in ["markdown-x", "markdown-candidates", "x.y", "a-b_c"] {
        assert_eq!(
            corpus_dir(d, id, &full('a')).unwrap(),
            d.join(id).join(full('a')),
            "{id}"
        );
    }
}

#[test]
fn a_listed_id_that_cannot_be_a_directory_name_is_refused_by_the_command() {
    let mut e = ent("candidates", "rust", false, '1');
    e.id = "candidates".into();
    let w = World::with("pin-id", vec![e], false);
    refused(
        &w,
        &["candidates"],
        &full('1'),
        false,
        &Hooks::real(),
        "candidates: not usable as a directory name (candidates is reserved)",
    );
}

#[test]
fn legacy_approved_fetch_still_reaches_the_download_and_keeps_its_line() {
    let w = World::new("legacy-approved");
    fs::remove_dir_all(w.dest.join(HELD)).unwrap();
    let dl = Dl::new(tree_files('f'));
    let (r, out) = legacy_cmd(&w, HELD, true, &dl);
    r.expect("the approved branch downloads");
    let dir = w.tree(HELD, 'f');
    assert_eq!(
        out,
        format!(
            "{HELD}@{}: 1 files, digest ok: {}\n",
            full('f'),
            dir.display()
        )
    );
    assert_eq!(dl.count(), 1);
    let dl = Dl::new(tree_files('f'));
    let (r, out) = legacy_cmd(&w, HELD, false, &dl);
    assert_eq!(
        err_text(&r),
        format!(
            "{HELD} is held out: it is fetched only with the owner's approval (--held-out-approved)"
        )
    );
    assert_eq!((dl.count(), out.as_str()), (0, ""));
    let dl = Dl::new(tree_files('a'));
    fs::remove_dir_all(&dir).unwrap();
    let (r, _) = legacy_cmd(&w, HELD, true, &dl);
    let want = format!(
        "{HELD}@{}: tree digest {} differs from the listed {}",
        full('f'),
        dig('a'),
        dig('f')
    );
    assert_eq!((err_text(&r), dl.count()), (want, 1));
}

#[test]
fn the_list_is_read_once_and_hashed_as_raw_bytes() {
    let w = World::new("snap");
    let raw = fs::read(&w.list).unwrap();
    let calls = Rc::new(Cell::new(0));
    let (c2, first) = (calls.clone(), raw.clone());
    let read = move |_: &Path| {
        c2.set(c2.get() + 1);
        Ok(if c2.get() == 1 {
            first.clone()
        } else {
            b"[[corpus]]\nid = 'changed'\n".to_vec()
        })
    };
    let h = Hooks {
        read: Box::new(read),
        ..Hooks::real()
    };
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &Dl::new(vec![]), &h);
    r.expect("entries come from the first read");
    assert_eq!(calls.get(), 1);
    assert_eq!(out, pin_out(&w, DOCS, 'a'));
    // CRLF and trailing spaces: the hash is of the raw bytes, not of a normalised string
    let crlf: String = String::from_utf8(raw).unwrap().replace('\n', "  \r\n");
    let h = Hooks {
        read: {
            let b = crlf.clone().into_bytes();
            Box::new(move |_| Ok(b.clone()))
        },
        ..Hooks::real()
    };
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &Dl::new(vec![]), &h);
    r.expect("a CRLF list parses");
    let first_line = out.lines().next().unwrap();
    assert_eq!(
        first_line,
        format!("list-sha256 {}", sha256_hex(crlf.as_bytes()))
    );
    assert_ne!(
        first_line,
        format!(
            "list-sha256 {}",
            sha256_hex(crlf.replace("  \r\n", "\n").as_bytes())
        )
    );
}

// ---- replay: history-replay <ID> ---------------------------------------------------------------------------------

fn header(w: &World, id: &str) -> String {
    format!(
        "history-replay {id}\nlist-sha256 {}\nplatform {}-{}\n",
        w.list_sha(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// The expected block of pair `k` of entry `e` from independent digests; `counts` = added, removed, modified, unchanged.
fn blk(
    e: &Ent,
    k: usize,
    before: char,
    after: char,
    changes: &[&str],
    counts: [usize; 4],
) -> String {
    let mut s = format!(
        "pair {k} {} {}\n  before {} files {}\n  after {} files {}\n",
        full(before),
        full(after),
        e.dig(before),
        e.trees[&before].len(),
        e.dig(after),
        e.trees[&after].len()
    );
    for c in changes {
        s += &format!("  {c}\n");
    }
    if changes.is_empty() {
        s += "  no change\n";
    } else {
        s += &format!(
            "  counts added {} removed {} modified {} unchanged {}\n",
            counts[0], counts[1], counts[2], counts[3]
        );
    }
    s + "  verified: before digest, applied, after digest, bytes equal\n"
}

fn want_docs(w: &World) -> String {
    let e = docs_entry();
    header(w, DOCS)
        + &blk(
            &e,
            1,
            'b',
            'c',
            &["A docs/deep/x/y.md", "D docs/new.md", "M keep.md"],
            [1, 1, 1, 3],
        )
        + &blk(
            &e,
            2,
            'a',
            'b',
            &["M docs/a.md", "A docs/new.md", "D docs/old.md"],
            [1, 1, 1, 3],
        )
        + &blk(&e, 3, 'd', 'e', &[], [0, 0, 0, 2])
        + "result ok pairs 3 no-change 1\n"
}

/// The line grammar of the design: allowed line starts, exactly one anchored `result ` line and it is the last.
fn grammar(out: &str) -> &str {
    let lines: Vec<&str> = out.lines().collect();
    for l in &lines {
        assert!(
            [
                "history-replay ",
                "list-sha256 ",
                "platform ",
                "pair ",
                "  ",
                "result "
            ]
            .iter()
            .any(|p| l.starts_with(p)),
            "line {l:?}"
        );
        if let Some(rest) = l.strip_prefix("  ") {
            let word = rest.split(' ').next().unwrap();
            assert!(
                [
                    "before",
                    "after",
                    "no",
                    "counts",
                    "verified:",
                    "M",
                    "A",
                    "D"
                ]
                .contains(&word),
                "line {l:?}"
            );
        }
    }
    let results: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("result "))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        results,
        [lines.len() - 1],
        "exactly one result line, and it is last"
    );
    let last = lines[lines.len() - 1];
    let number = |s: &str| s.parse::<usize>().is_ok();
    if let Some(r) = last.strip_prefix("result ok pairs ") {
        let (p, z) = r.split_once(" no-change ").expect("ok line");
        assert!(number(p) && number(z), "{last}");
    } else {
        let r = last
            .strip_prefix("result FAILED pairs ")
            .expect("a result line");
        let parts: Vec<&str> = r.split(' ').collect();
        assert!(
            parts.len() == 5
                && number(parts[0])
                && parts[1] == "failed"
                && number(parts[2])
                && parts[3] == "codes"
                && parts[4].split(',').all(|c| !c.is_empty()),
            "{last}"
        );
    }
    last
}

fn ok(r: &Replay) {
    if let Err(e) = &r.result {
        panic!("replay failed: {e}\nstdout:\n{}\nstderr:\n{}", r.out, r.err);
    }
}

fn roots(w: &World) -> Vec<String> {
    names(&w.temp)
        .into_iter()
        .filter(|n| n.starts_with("provemap-replay-"))
        .collect()
}

fn read_only_all(w: &World) {
    for e in &w.ents {
        for c in e.pins() {
            for (rel, _) in &e.trees[&c] {
                w.fx.set_readonly(&w.tree(&e.id, c).join(rel));
            }
        }
    }
}

#[test]
fn replay_every_pair_in_list_order_with_exact_output() {
    let w = World::new("replay");
    read_only_all(&w);
    let cache = listing(&w.dest);
    let r = replay(&w, DOCS);
    ok(&r);
    assert_eq!(r.out, want_docs(&w));
    assert_eq!(grammar(&r.out), "result ok pairs 3 no-change 1");
    assert!(
        r.out.contains("platform ")
            && (!cfg!(windows)
                || r.out.contains("platform windows-x86_64\n")
                || std::env::consts::ARCH != "x86_64")
    );
    assert!(
        names(&w.temp).is_empty(),
        "the private root of a successful run is removed: {:?}",
        names(&w.temp)
    );
    assert_eq!(listing(&w.dest), cache, "the cache is untouched");
    assert!(
        fs::metadata(w.tree(DOCS, 'a').join("keep.md"))
            .unwrap()
            .permissions()
            .readonly(),
        "and still read-only"
    );
}

#[test]
fn the_change_set_is_by_exact_path_and_by_content_hash() {
    let h = |s: &str| blake3::hash(s.as_bytes());
    let m = |v: &[(&str, &str)]| -> BTreeMap<String, blake3::Hash> {
        v.iter().map(|(p, c)| (p.to_string(), h(c))).collect()
    };
    let c = diff(
        &m(&[
            ("Readme.md", "x"),
            ("same.md", "aa"),
            ("size.md", "aa"),
            ("gone.md", "g"),
        ]),
        &m(&[
            ("README.md", "x"),
            ("same.md", "aa"),
            ("size.md", "ab"),
            ("new.md", "n"),
        ]),
    );
    assert_eq!(c.added, ["README.md", "new.md"]);
    assert_eq!(c.removed, ["Readme.md", "gone.md"]);
    assert_eq!(
        c.modified,
        ["size.md"],
        "same size, different content is modified"
    );
    assert_eq!(c.unchanged, 1);
    let none = diff(&m(&[("a", "1")]), &m(&[("a", "1")]));
    assert_eq!(
        (
            none.added.len(),
            none.removed.len(),
            none.modified.len(),
            none.unchanged
        ),
        (0, 0, 0, 1)
    );
}

#[test]
fn replay_applies_nested_edits_additions_and_deletions() {
    // the default list covers an edit of a same-size file, an addition and a deletion, and a nested addition
    let w = World::new("apply");
    let r = replay(&w, DOCS);
    ok(&r);
    assert!(
        r.out.contains("  M docs/a.md\n")
            && r.out.contains("  A docs/deep/x/y.md\n")
            && r.out.contains("  D docs/old.md\n")
    );
    // an added file whose bytes differ from the before tree's same-named file in another place
    let a: Files = &[("k.md", b"k\n"), ("a/x.md", b"one\n")];
    let b: Files = &[("k.md", b"k\n"), ("a/x.md", b"two\n"), ("b/x.md", b"one\n")];
    let w = World::with("apply2", vec![pair_ent(a, b)], true);
    let e = pair_ent(a, b);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert_eq!(
        r.out,
        header(&w, PAIRS)
            + &blk(&e, 1, 'a', 'b', &["M a/x.md", "A b/x.md"], [1, 0, 1, 1])
            + "result ok pairs 1 no-change 0\n"
    );
}

fn case_insensitive_probe(fx: &Fx) {
    fs::write(fx.p("Probe.txt"), b"p").expect("setup: probe");
    assert!(
        fx.p("pROBE.TXT").is_file(),
        "the file system must be case-insensitive for this Windows test"
    );
}

#[cfg(windows)]
#[test]
fn replay_case_only_rename_and_directory_case_rename() {
    case_insensitive_probe(&Fx::new("case-probe"));
    let a: Files = &[("README.md", b"x\n"), ("other.md", b"o\n")];
    let b: Files = &[("Readme.md", b"x\n"), ("other.md", b"o\n")];
    let e = pair_ent(a, b);
    let w = World::with("case-rename", vec![e.clone()], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert_eq!(
        r.out,
        header(&w, PAIRS)
            + &blk(
                &e,
                1,
                'a',
                'b',
                &["D README.md", "A Readme.md"],
                [1, 1, 0, 1]
            )
            + "result ok pairs 1 no-change 0\n"
    );
    let a: Files = &[("Docs/x.md", b"x\n"), ("other.md", b"o\n")];
    let b: Files = &[("docs/x.md", b"x\n"), ("other.md", b"o\n")];
    let e = pair_ent(a, b);
    let w = World::with("dir-case", vec![e.clone()], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert_eq!(
        r.out,
        header(&w, PAIRS)
            + &blk(
                &e,
                1,
                'a',
                'b',
                &["D Docs/x.md", "A docs/x.md"],
                [1, 1, 0, 1]
            )
            + "result ok pairs 1 no-change 0\n"
    );
}

#[test]
fn replay_file_to_directory_and_back() {
    let a: Files = &[("docs", b"i am a file\n"), ("k.md", b"k\n")];
    let b: Files = &[("docs/x.md", b"in a directory\n"), ("k.md", b"k\n")];
    let c: Files = &[("docs", b"a file again\n"), ("k.md", b"k\n")];
    let e = multi_ent(&[('a', a), ('b', b), ('c', c)], &[('a', 'b'), ('b', 'c')]);
    let w = World::with("file-dir", vec![e.clone()], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert_eq!(
        r.out,
        header(&w, PAIRS)
            + &blk(&e, 1, 'a', 'b', &["D docs", "A docs/x.md"], [1, 1, 0, 1])
            + &blk(&e, 2, 'b', 'c', &["A docs", "D docs/x.md"], [1, 1, 0, 1])
            + "result ok pairs 2 no-change 0\n"
    );
}

#[test]
fn replay_keeps_every_byte_pattern() {
    let pattern =
        |n: usize, shift: usize| -> Vec<u8> { (0..n).map(|i| ((i + shift) % 251) as u8).collect() };
    let mut a: Owned = vec![
        ("crlf.txt".into(), b"a\r\nb\r\n".to_vec()),
        ("bom.txt".into(), vec![0xEF, 0xBB, 0xBF, b'x']),
        ("binary.dat".into(), vec![0, 1, 0, 2]),
        ("empty.txt".into(), vec![]),
    ];
    let mut b: Owned = vec![
        ("crlf.txt".into(), b"a\r\nc\r\n".to_vec()),
        ("bom.txt".into(), vec![0xEF, 0xBB, 0xBF, b'y']),
        ("binary.dat".into(), vec![0, 1, 0, 3]),
        ("empty.txt".into(), b"now\n".to_vec()),
    ];
    for n in [0usize, 1, 65_535, 65_536, 65_537, 131_073] {
        a.push((format!("f{n}"), pattern(n, 0)));
        b.push((format!("f{n}"), pattern(n, 1)));
    }
    let e = multi_ent(&[('a', &refs(&a)), ('b', &refs(&b))], &[('a', 'b')]);
    let w = World::with("bytes", vec![e], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert!(
        r.out
            .contains("  counts added 0 removed 0 modified 9 unchanged 1\n"),
        "{}",
        r.out
    );
    assert!(
        r.out
            .contains("  verified: before digest, applied, after digest, bytes equal\n")
    );
}

#[test]
fn replay_prints_hangul_and_normalisation_variants_as_ascii() {
    let long = format!(
        "{}/{}/{}.md",
        "d".repeat(100),
        "e".repeat(100),
        "f".repeat(100)
    );
    let nfc = "\u{e9}.md";
    let nfd = "e\u{301}.md";
    let a: Files = &[
        ("한글/문서.md", b"a\n"),
        (nfc, b"a\n"),
        (nfd, b"a\n"),
        ("a b.md", b"a\n"),
        (&long, b"a\n"),
    ];
    let b: Files = &[
        ("한글/문서.md", b"b\n"),
        (nfc, b"b\n"),
        (nfd, b"b\n"),
        ("a b.md", b"b\n"),
        (&long, b"b\n"),
    ];
    let w = World::with("hangul", vec![pair_ent(a, b)], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert!(r.out.is_ascii(), "stdout must be ASCII-escaped");
    assert!(
        r.out
            .contains("  M \\u{d55c}\\u{ae00}/\\u{bb38}\\u{c11c}.md\n")
    );
    assert!(
        r.out.contains("  M \\u{e9}.md\n") && r.out.contains("  M e\\u{301}.md\n"),
        "NFC and NFD are different paths"
    );
    assert!(r.out.contains("  M a b.md\n"));
    assert!(r.out.contains(&format!("  M {long}\n")));
}

#[test]
fn copy_hashed_and_copy_tree_hash_what_they_write() {
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let (mut dst, mut b) = (Vec::new(), Budget::new(LIMITS));
    let h = copy_hashed(&data[..], &mut dst, &mut b).expect("copy");
    assert_eq!(dst, data);
    assert_eq!(h, blake3::hash(&data));
    let fx = Fx::new("copy-tree");
    let files = tree_files('a');
    put(&fx.p("src"), &files);
    fs::create_dir(fx.p("dst")).unwrap();
    let h = Hooks::real();
    let s = scan(&fx.p("src"), &h).expect("scan");
    let map = copy_tree(&s, &fx.p("dst"), &h).expect("copy tree");
    assert_eq!(map.len(), files.len());
    for (rel, hash) in &map {
        let written = fs::read(fx.p("dst").join(rel)).unwrap();
        assert_eq!(*hash, blake3::hash(&written), "{rel}");
    }
    assert_eq!(fetch::digest(&map), digest_of(&files));
}

#[test]
fn the_tree_digest_has_one_definition_and_the_documented_format() {
    // F8-A: "a" is a directory only, "aa" is the regular file; the path-byte order differs from component order
    let files: Files = &[
        ("a.b", b"one"),
        ("a/b", b"two"),
        ("B", b"three"),
        ("aa", b"four"),
        ("é", b"five"),
        ("한글", b"six"),
    ];
    let fx = Fx::new("digest-same");
    put(&fx.p("t"), files);
    let found: Vec<String> = listing(&fx.p("t"))
        .into_iter()
        .filter(|(_, n)| matches!(n, Node::File(_)))
        .map(|(p, _)| p)
        .collect();
    assert_eq!(found.len(), 6, "setup: the exact path inventory");
    let mut order: Vec<&str> = files.iter().map(|f| f.0).collect();
    order.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    assert_eq!(order, ["B", "a.b", "a/b", "aa", "é", "한글"]);
    let want = digest_of(files);
    let h = Hooks::real();
    assert_eq!(
        read_tree(&fx.p("t"), &h).expect("history digest").digest,
        want
    );
    assert_eq!(
        fetch::existing(&fx.p("t")).expect("legacy digest").digest,
        want
    );
    assert_ne!(
        digest_with(files, "  "),
        want,
        "the reference detects a changed separator"
    );
}

#[test]
fn verification_is_by_digest_and_by_bytes_independently() {
    let fx = Fx::new("verify");
    let mut one = vec![7u8; 131_073];
    let mut two = one.clone();
    two[131_072] = 8;
    one[0] = 7;
    put(&fx.p("one"), &[("f.bin", &one), ("g.txt", b"g")]);
    put(&fx.p("two"), &[("f.bin", &two), ("g.txt", b"g")]);
    put(&fx.p("three"), &[("f.bin", &one), ("g.txt", b"g")]);
    put(&fx.p("four"), &[("f.bin", &one), ("h.txt", b"g")]);
    let h = Hooks::real();
    let s = |n: &str| scan(&fx.p(n), &h).expect("scan");
    let e = verify_equal(&s("one"), &s("two"), &h).expect_err("a last-byte difference");
    assert_eq!(e.code, "verify");
    assert_eq!(
        verify_equal(&s("one"), &s("four"), &h)
            .expect_err("a path difference")
            .code,
        "verify"
    );
    verify_equal(&s("one"), &s("three"), &h).expect("equal trees");
    let want = digest_of(&[("f.bin", &one), ("g.txt", b"g")]);
    verify_digest(&s("three"), &want, &h).expect("right digest");
    assert_eq!(
        verify_digest(&s("two"), &want, &h)
            .expect_err("wrong tree")
            .code,
        "verify"
    );
}

#[test]
fn empty_tree_and_empty_dir_are_two_refusals() {
    let fx = Fx::new("empty");
    let h = Hooks::real();
    fs::create_dir(fx.p("none")).unwrap();
    assert_eq!(
        scan(&fx.p("none"), &h).expect_err("no file").code,
        "empty-tree"
    );
    fs::create_dir_all(fx.p("only-dirs/sub")).unwrap();
    assert_eq!(
        scan(&fx.p("only-dirs"), &h)
            .expect_err("no file anywhere")
            .code,
        "empty-tree"
    );
    put(&fx.p("nested"), &[("a.md", b"a")]);
    scan(&fx.p("nested"), &h).expect("a tree with a file");
    fs::create_dir_all(fx.p("nested/x/y")).unwrap();
    assert_eq!(
        scan(&fx.p("nested"), &h)
            .expect_err("an empty directory")
            .code,
        "empty-dir"
    );
}

#[test]
fn replay_refuses_empty_trees_and_empty_directories_in_the_cache() {
    let a: Files = &[("a.md", b"a\n")];
    let w = World::with("empty-side", vec![pair_ent(a, &[])], true);
    let r = replay(&w, PAIRS);
    assert!(err_text(&r.result).contains("empty-tree"), "{:?}", r.result);
    assert!(r.out.is_empty() && names(&w.temp).is_empty());
    // a nested empty directory is invisible to the digest, so the legacy reader accepts the tree
    let w = World::new("empty-dir");
    let dir = w.tree(DOCS, 'a');
    fs::create_dir_all(dir.join("hollow/inner")).unwrap();
    assert_eq!(fetch::existing(&dir).unwrap().digest, dig('a'));
    let r = replay(&w, DOCS);
    assert!(err_text(&r.result).contains("empty-dir"), "{:?}", r.result);
    assert!(r.out.is_empty() && names(&w.temp).is_empty());
}

#[test]
fn retrieval_refuses_an_empty_stage_and_a_stage_with_an_empty_directory() {
    let e = {
        let mut e = ent("markdown-empty", "markdown", false, 'f');
        e.trees.insert('f', vec![]);
        e
    };
    let w = World::with("stage-empty", vec![e], false);
    let dl = Dl::new(vec![]);
    let (r, _) = pin_cmd(
        &w,
        &["markdown-empty"],
        &full('f'),
        false,
        &dl,
        &Hooks::real(),
    );
    assert!(err_text(&r).contains("empty-tree"), "{r:?}");
    absent(&w.tree("markdown-empty", 'f'));
    let w = World::with("stage-hollow", default_ents(), false);
    let dl = Dl::new(tree_files('a'));
    *dl.during.borrow_mut() = Some(Box::new(|dir| {
        fs::create_dir_all(dir.join("hollow")).expect("setup: hollow")
    }));
    let (r, _) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    assert!(err_text(&r).contains("empty-dir"), "{r:?}");
    absent(&w.tree(DOCS, 'a'));
}

fn tgz(entries: &[(&str, bool, &[u8])]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut b = tar::Builder::new(gz);
    for (path, is_dir, data) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(if *is_dir {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_path(path).expect("setup: path");
        h.set_cksum();
        b.append(&h, *data).expect("setup: entry");
    }
    b.into_inner()
        .expect("setup: finish")
        .finish()
        .expect("setup: gzip")
}

#[test]
fn extraction_leaves_no_empty_directory() {
    let a = tgz(&[
        ("o-r-1/", true, b""),
        ("o-r-1/docs/", true, b""),
        ("o-r-1/docs/a.md", false, b"a"),
        ("o-r-1/empty/", true, b""),
        ("o-r-1/only/AGENTS.md", false, b"stripped"),
    ]);
    let fx = Fx::new("extract-dirs");
    fs::create_dir(fx.p("t")).unwrap();
    fetch::extract(&a[..], &fx.p("t")).expect("extract");
    assert_eq!(names(&fx.p("t")), ["docs"]);
    scan(&fx.p("t"), &Hooks::real()).expect("no empty directory, no empty tree");
}

#[test]
fn attribute_words_are_classified_and_an_ordinary_one_is_the_control() {
    use provemap_engine::confine::attribute_refusal;
    for word in [0x400u32, 0x1000, 0x4_0000, 0x40_0000] {
        assert!(attribute_refusal(word, 0).is_some(), "{word:#x}");
    }
    for word in [0x20u32, 0x10] {
        assert!(attribute_refusal(word, 0).is_none(), "{word:#x}");
    }
    let fx = Fx::new("attr-sim");
    put(&fx.p("t"), &[("d/x.md", b"x"), ("y.md", b"y")]);
    for victim in ["d", "y.md"] {
        for word in [0x400u32, 0x1000, 0x4_0000, 0x40_0000] {
            let v = victim.to_owned();
            let sim = move |p: &Path, m: &fs::Metadata| {
                if p.file_name().is_some_and(|n| *n == *v) {
                    word
                } else {
                    attributes(m)
                }
            };
            let h = Hooks {
                attributes: Box::new(sim),
                ..Hooks::real()
            };
            assert_eq!(
                scan(&fx.p("t"), &h).expect_err(victim).code,
                "scan",
                "{victim} {word:#x}"
            );
        }
    }
    let ordinary = |_: &Path, m: &fs::Metadata| if m.is_dir() { 0x10 } else { 0x20 };
    let h = Hooks {
        attributes: Box::new(ordinary),
        ..Hooks::real()
    };
    scan(&fx.p("t"), &h).expect("ordinary attributes are accepted");
}

#[test]
fn removal_confirms_a_plain_directory_first() {
    let fx = Fx::new("remove-tree");
    put(&fx.p("victim"), &[("x.md", b"x")]);
    let calls = Rc::new(Cell::new(0));
    let counted = |c: &Rc<Cell<i32>>| {
        let c = c.clone();
        Box::new(move |p: &Path| {
            c.set(c.get() + 1);
            fs::remove_dir_all(p)
        }) as Box<dyn Fn(&Path) -> io::Result<()>>
    };
    let victim = fx.p("victim");
    let v = victim.clone();
    let h = Hooks {
        attributes: Box::new(move |p, m| if p == v { 0x400 } else { attributes(m) }),
        remove_all: counted(&calls),
        ..Hooks::real()
    };
    assert_eq!(
        remove_tree(&victim, &h)
            .expect_err("a link-like directory")
            .code,
        "scan"
    );
    assert!(victim.is_dir() && calls.get() == 0, "nothing was removed");
    fs::write(fx.p("file"), b"f").unwrap();
    let h = Hooks {
        remove_all: counted(&calls),
        ..Hooks::real()
    };
    remove_tree(&fx.p("file"), &h).expect_err("a file is not a plain directory");
    assert_eq!(calls.get(), 0);
    remove_tree(&victim, &h).expect("a plain directory");
    absent(&victim);
    assert_eq!(calls.get(), 1);
}

#[cfg(windows)]
#[test]
fn real_links_are_refused_and_never_followed() {
    // Needs the right to create a symbolic link: where it is absent (Windows error 1314) this fails in setup, is
    // neither skipped nor retried, and earns no credit; the simulated rows above and the CI run carry it.
    let fx = Fx::new("attr-real");
    put(&fx.p("t"), &[("x.md", b"x")]);
    put(&fx.p("elsewhere"), &[("keep.md", b"keep")]);
    std::os::windows::fs::symlink_dir(fx.p("elsewhere"), fx.p("t/link"))
        .expect("setup: creating a symbolic link");
    let h = Hooks::real();
    assert_eq!(
        scan(&fx.p("t"), &h).expect_err("a link in the tree").code,
        "scan"
    );
    assert_eq!(
        remove_tree(&fx.p("t/link"), &h)
            .expect_err("a link is not removed")
            .code,
        "scan"
    );
    assert_eq!(fs::read(fx.p("elsewhere/keep.md")).unwrap(), b"keep");
    let before = listing(&fx.p("t"));
    assert_eq!(before.get("link"), Some(&Node::Link));
}

#[test]
fn names_that_differ_only_in_case_clash() {
    let v = |a: &str, b: &str| vec![a.to_owned(), b.to_owned()];
    assert!(fold_clash(&v("A.md", "a.md")).is_some());
    assert!(fold_clash(&v("É", "é")).is_some());
    assert!(fold_clash(&v("docs/Readme.md", "docs/README.md")).is_some());
    assert!(fold_clash(&v("a.md", "b.md")).is_none());
}

fn tiny() -> Limits {
    Limits {
        file: 1000,
        total: 10_000,
        entries: 10,
        dirs: 10,
        path: 100,
    }
}

#[test]
fn bounds_are_checked_from_metadata_before_any_file_is_opened() {
    let fx = Fx::new("limits-pre");
    let opens = Rc::new(Cell::new(0));
    let hooks = |limits: Limits, opens: &Rc<Cell<usize>>| {
        let o = opens.clone();
        Hooks {
            limits,
            open: Box::new(move |p| {
                o.set(o.get() + 1);
                Ok(Box::new(fs::File::open(p)?))
            }),
            ..Hooks::real()
        }
    };
    put(&fx.p("t"), &[("a", b"1"), ("b", b"2"), ("c", b"3")]);
    let h = hooks(tiny(), &opens);
    read_tree(&fx.p("t"), &h).expect("in bounds");
    assert_eq!(opens.get(), 3, "an in-bounds tree opens every file once");
    opens.set(0);
    put(&fx.p("dirs"), &[("a/x", b"1"), ("b/y", b"2")]);
    put(&fx.p("long"), &[("a-rather-long-name", b"1")]);
    put(&fx.p("big"), &[("a", b"12345678901")]);
    put(&fx.p("sum"), &[("a", b"123456"), ("b", b"123456")]);
    let cases: [(&str, &str, Limits); 5] = [
        (
            "t",
            "entries",
            Limits {
                entries: 2,
                ..tiny()
            },
        ),
        ("dirs", "dirs", Limits { dirs: 1, ..tiny() }),
        ("long", "path", Limits { path: 10, ..tiny() }),
        ("big", "file", Limits { file: 10, ..tiny() }),
        (
            "sum",
            "total",
            Limits {
                total: 10,
                ..tiny()
            },
        ),
    ];
    for (tree, what, limits) in cases {
        let e = read_tree(&fx.p(tree), &hooks(limits, &opens)).expect_err(what);
        assert_eq!(e.code, "limit", "{what}: {e}");
        assert_eq!(opens.get(), 0, "{what}: a refused tree is never opened");
    }
    // the same bounds in the command: refused before a root exists, nothing printed
    let w = World::new("limits-pre-cmd");
    let h = Hooks {
        limits: Limits { file: 5, ..tiny() },
        ..Hooks::real()
    };
    let r = replay_with(&w, DOCS, &w.temp, &h);
    assert!(err_text(&r.result).contains("limit"), "{:?}", r.result);
    assert!(r.out.is_empty() && names(&w.temp).is_empty());
}

/// The most bytes one `Endless` reader ever hands out, whatever the code under test does with its limits: a guard that
/// regressed reads at most this much, never an unbounded stream and never an unbounded file on disk.
const PHYSICAL_CAP: u64 = 64 << 10;
/// What the reader fails with once its physical cap is reached; no production message contains it.
const SENTINEL: &str = "TEST-SENTINEL: the reader's physical cap was reached";

/// Hands out `x` up to `PHYSICAL_CAP` bytes, counts what it handed out in the shared counter and then fails with
/// `SENTINEL`; the second field is what this reader has handed out itself.
struct Endless(Rc<Cell<u64>>, u64);

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let room = PHYSICAL_CAP.saturating_sub(self.1);
        if room == 0 {
            return Err(io::Error::other(SENTINEL));
        }
        let n = buf.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        buf[..n].fill(b'x');
        self.1 += n as u64;
        self.0.set(self.0.get() + n as u64);
        Ok(n)
    }
}

fn open_with(
    f: impl Fn(&Path) -> Option<io::Result<Box<dyn Read>>> + 'static,
) -> Box<dyn Fn(&Path) -> io::Result<Box<dyn Read>>> {
    Box::new(move |p| f(p).unwrap_or_else(|| Ok(Box::new(fs::File::open(p)?))))
}

#[test]
fn every_stream_is_bounded_by_the_same_budget() {
    let fx = Fx::new("limits-copy");
    let x = vec![b'x'; 100];
    for t in ["one", "two"] {
        put(&fx.p(t), &[("f.bin", &x)]);
    }
    let limits = Limits {
        file: 100,
        total: 1000,
        ..tiny()
    };
    let handed = Rc::new(Cell::new(0u64));
    let endless = |under: PathBuf, handed: &Rc<Cell<u64>>| {
        let h = handed.clone();
        open_with(move |p| {
            p.starts_with(&under)
                .then(|| Ok(Box::new(Endless(h.clone(), 0)) as Box<dyn Read>))
        })
    };
    let check = |what: &str, e: Fail, handed: &Rc<Cell<u64>>| {
        assert!(
            !e.msg.contains(SENTINEL),
            "{what}: the physical cap was reached: {e}"
        );
        assert_eq!(e.code, "limit", "{what}: {e}");
        assert!(
            handed.get() <= 101,
            "{what}: the reader handed out {} bytes",
            handed.get()
        );
        handed.set(0);
    };
    let real = Hooks {
        limits,
        ..Hooks::real()
    };
    let (s1, s2) = (
        scan(&fx.p("one"), &real).unwrap(),
        scan(&fx.p("two"), &real).unwrap(),
    );
    let h = Hooks {
        limits,
        open: endless(fx.p("one"), &handed),
        ..Hooks::real()
    };
    check(
        "hash_files",
        hash_files(&s1, &h).expect_err("hash_files"),
        &handed,
    );
    fs::create_dir(fx.p("copy")).unwrap();
    check(
        "copy_tree",
        copy_tree(&s1, &fx.p("copy"), &h).expect_err("copy_tree"),
        &handed,
    );
    assert!(
        fs::metadata(fx.p("copy/f.bin")).unwrap().len() <= 100,
        "no more than the limit is written"
    );
    check(
        "verify_equal (first stream)",
        verify_equal(&s1, &s2, &h).expect_err("a"),
        &handed,
    );
    let h = Hooks {
        limits,
        open: endless(fx.p("two"), &handed),
        ..Hooks::real()
    };
    check(
        "verify_equal (second stream)",
        verify_equal(&s1, &s2, &h).expect_err("b"),
        &handed,
    );
    // copy_hashed itself: the read spans the allowance, and no more than limit+1 bytes are taken
    let (mut sink, mut b) = (Vec::new(), Budget::new(limits));
    let e = copy_hashed(Endless(handed.clone(), 0), &mut sink, &mut b).expect_err("endless source");
    check("copy_hashed", e, &handed);
    assert!(sink.len() <= 100);
    // a counter close to the end of u64 errors instead of wrapping
    let huge = Limits {
        file: u64::MAX,
        total: u64::MAX,
        ..tiny()
    };
    let mut b = Budget::new(huge);
    b.total = u64::MAX - 1;
    copy_hashed(&b"abc"[..], &mut Vec::new(), &mut b).expect_err("total near the end of u64");
    let mut b = Budget::new(huge);
    b.file = u64::MAX - 1;
    copy_hashed(&b"abc"[..], &mut Vec::new(), &mut b)
        .expect_err("file counter near the end of u64");
    // more files than the bound in one tree
    let mut b = Budget::new(Limits {
        entries: 1,
        ..tiny()
    });
    copy_hashed(&b"a"[..], &mut Vec::new(), &mut b).expect("the first file");
    copy_hashed(&b"a"[..], &mut Vec::new(), &mut b).expect_err("the second file exceeds entries");
}

/// A refusal before anything is created: the fixture (every file with its bytes) is identical afterwards.
fn untouched(w: &World, id: &str, temp: &Path, h: &Hooks, want: &str) {
    let before = listing(&w.fx.root);
    let r = replay_with(w, id, temp, h);
    let e = err_text(&r.result);
    assert!(e.contains(want), "wanted {want:?} in {e}");
    assert!(r.out.is_empty(), "stdout of a refusal: {:?}", r.out);
    let after = listing(&w.fx.root);
    assert_eq!(after, before);
    assert!(!after.keys().any(|k| k.contains("provemap-replay-")));
}

#[test]
fn refusals_leave_the_file_system_exactly_as_found() {
    let real = Hooks::real();
    let w = World::new("effects-dest");
    let t = w.dest.join("scratch");
    fs::create_dir(&t).unwrap();
    untouched(&w, DOCS, &t, &real, "overlaps");
    let w = World::new("effects-cache");
    let t = w.tree(DOCS, 'a').join("scratch");
    fs::create_dir(&t).unwrap();
    untouched(&w, DOCS, &t, &real, "overlaps");
    let w = World::new("effects-reparse");
    let temp = w.temp.clone();
    let h = Hooks {
        attributes: Box::new(move |p, m| if p == temp { 0x400 } else { attributes(m) }),
        ..Hooks::real()
    };
    untouched(&w, DOCS, &w.temp, &h, "reparse_point");
    let w = World::new("effects-missing");
    untouched(
        &w,
        DOCS,
        &w.fx.p("no-such-temp"),
        &real,
        "scratch directory",
    );
    let w = World::with("effects-absent-dest", default_ents(), false);
    let want = format!(
        "{DOCS}@{} is not retrieved: run fetch {DOCS} --pin {}",
        full('b'),
        full('b')
    );
    untouched(&w, DOCS, &w.temp, &real, &want);
    absent(&w.dest);
    // a TEMP that contains dest is allowed: the root is one fresh component below it
    let w = World::new("effects-contains");
    let before = listing(&w.fx.root);
    let r = replay_with(&w, DOCS, &w.fx.root, &real);
    ok(&r);
    assert_eq!(listing(&w.fx.root), before);
}

#[test]
fn replay_refusals_precede_everything() {
    let w = World::new("replay-refusals");
    untouched(&w, "nope", &w.temp, &Hooks::real(), "nope is not listed");
    untouched(
        &w,
        HELD,
        &w.temp,
        &Hooks::real(),
        &format!("{HELD} is held out: its history is never replayed"),
    );
    untouched(
        &w,
        PLAIN,
        &w.temp,
        &Hooks::real(),
        &format!("{PLAIN} has no history pairs"),
    );
    untouched(
        &w,
        RUST,
        &w.temp,
        &Hooks::real(),
        &format!("{RUST} has no history pairs"),
    );
    let bad = World::with("replay-list", vec![docs_entry(), docs_entry()], false);
    untouched(
        &bad,
        DOCS,
        &bad.temp,
        &Hooks::real(),
        &format!("{DOCS} is listed twice"),
    );
    let mut e = pair_ent(&[("a.md", b"a")], &[("a.md", b"b")]);
    e.id = "candidates".into();
    e.language = "rust";
    let c = World::with("replay-id", vec![e], false);
    untouched(
        &c,
        "candidates",
        &c.temp,
        &Hooks::real(),
        "candidates: not usable as a directory name (candidates is reserved)",
    );
    fs::write(w.tree(DOCS, 'a').join("keep.md"), b"tampered").unwrap();
    let want = format!("{DOCS}@{}: tree digest", full('a'));
    untouched(&w, DOCS, &w.temp, &Hooks::real(), &want);
}

#[test]
fn the_private_root_is_exclusive_owned_and_below_the_canonical_scratch_parent() {
    let w = World::new("root-exists");
    let existing = w.temp.join("provemap-replay-fixed");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("sentinel.txt"), b"sentinel").unwrap();
    let h = Hooks {
        next_name: Box::new(|_| "provemap-replay-fixed".to_owned()),
        ..Hooks::real()
    };
    let before = listing(&w.fx.root);
    let r = replay_with(&w, DOCS, &w.temp, &h);
    r.result.expect_err("an existing root name is an error");
    assert_eq!(
        listing(&w.fx.root),
        before,
        "the sentinel and everything else is intact"
    );
    // the revalidation of the created root
    let fx = Fx::new("root-parent");
    fs::create_dir_all(fx.p("temp/name")).unwrap();
    fs::create_dir_all(fx.p("elsewhere/name")).unwrap();
    fs::write(fx.p("file"), b"f").unwrap();
    let parent = fs::canonicalize(fx.p("temp")).unwrap();
    let h = Hooks::real();
    check_root(
        &fs::canonicalize(fx.p("temp/name")).unwrap(),
        &parent,
        "name",
        &h,
    )
    .expect("below the canonical parent");
    check_root(
        &fs::canonicalize(fx.p("elsewhere/name")).unwrap(),
        &parent,
        "name",
        &h,
    )
    .expect_err("another parent");
    check_root(
        &fs::canonicalize(fx.p("file")).unwrap(),
        &parent,
        "file",
        &h,
    )
    .expect_err("not below, not a directory");
}

#[cfg(windows)]
#[test]
fn a_root_created_through_a_link_is_refused_and_removed() {
    // Needs the right to create a symbolic link (see real_links_are_refused_and_never_followed).
    let w = World::new("root-link");
    fs::create_dir(w.fx.p("elsewhere")).unwrap();
    std::os::windows::fs::symlink_dir(w.fx.p("elsewhere"), w.temp.join("link"))
        .expect("setup: creating a symbolic link");
    let h = Hooks {
        next_name: Box::new(|_| "link\\provemap-replay-x".to_owned()),
        ..Hooks::real()
    };
    let r = replay_with(&w, DOCS, &w.temp, &h);
    r.result.expect_err("a root below a link");
    assert!(
        names(&w.fx.p("elsewhere")).is_empty(),
        "the empty root created through the link was removed"
    );
}

fn apply_failure() -> Hooks {
    // the apply step reads each added file from the private copy of the after tree: make that read fail
    let open = open_with(|p| {
        let in_after = p.components().any(|c| c.as_os_str() == "after");
        (in_after && p.file_name().is_some_and(|n| n == "new.md"))
            .then(|| Err(io::Error::other("injected")))
    });
    Hooks {
        open,
        ..Hooks::real()
    }
}

#[test]
fn a_failed_pair_keeps_its_directory_and_the_root_and_later_pairs_still_run() {
    let w = World::new("keep");
    let r = replay_with(&w, DOCS, &w.temp, &apply_failure());
    r.result.expect_err("a failed pair fails the run");
    assert!(r.out.contains("pair 2 FAILED apply\n"), "{}", r.out);
    assert_eq!(
        r.out.matches("  verified:").count(),
        2,
        "the other pairs ran and verified"
    );
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 1 codes apply"
    );
    let rs = roots(&w);
    assert_eq!(rs.len(), 1, "the root is kept");
    assert_eq!(
        names(&w.temp.join(&rs[0])),
        [".owner", "2"],
        "only the failed pair's directory is kept"
    );
    assert!(
        r.err.contains(&rs[0]) && r.err.contains("kept"),
        "the kept path is named on stderr: {}",
        r.err
    );
}

#[test]
fn every_failure_has_its_code() {
    // before-digest and after-digest: a cache tree changes after pair 1
    let w = World::new("codes-digest");
    let (a, e) = (w.tree(DOCS, 'a'), w.tree(DOCS, 'e'));
    let tamper = move |k: usize, _: &Path| {
        if k == 1 {
            fs::write(a.join("keep.md"), b"changed").expect("setup: tamper");
            fs::write(e.join("a.md"), b"changed").expect("setup: tamper");
        }
        ControlFlow::Continue(())
    };
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            after_pair: Box::new(tamper),
            ..Hooks::real()
        },
    );
    r.result.expect_err("tampered cache");
    assert!(
        r.out.contains("pair 2 FAILED before-digest\n")
            && r.out.contains("pair 3 FAILED after-digest\n"),
        "{}",
        r.out
    );
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 2 codes before-digest,after-digest,cache-changed"
    );
    // verify: the apply step writes bytes that are not the after tree's
    let w = World::new("codes-verify");
    let n = Rc::new(Cell::new(0));
    let open = open_with(move |p| {
        let hit = p.components().any(|c| c.as_os_str() == "after")
            && p.file_name().is_some_and(|f| f == "keep.md");
        if hit {
            n.set(n.get() + 1);
        }
        (hit && n.get() == 1)
            .then(|| Ok(Box::new(io::Cursor::new(b"keep3\n".to_vec())) as Box<dyn Read>))
    });
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            open,
            ..Hooks::real()
        },
    );
    r.result.expect_err("altered bytes");
    assert!(r.out.contains("pair 1 FAILED verify\n"), "{}", r.out);
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 1 codes verify"
    );
    // limit: a file of a cache tree grows after the preflight
    let w = World::new("codes-limit");
    let handed = Rc::new(Cell::new(0));
    let n = Rc::new(Cell::new(0));
    let (h2, d) = (handed.clone(), full('d'));
    let open = open_with(move |p| {
        let hit = p.to_string_lossy().contains(&d) && p.file_name().is_some_and(|f| f == "a.md");
        if hit {
            n.set(n.get() + 1);
        }
        (hit && n.get() == 2).then(|| Ok(Box::new(Endless(h2.clone(), 0)) as Box<dyn Read>))
    });
    let limits = Limits {
        file: 64,
        total: 4096,
        entries: 100,
        dirs: 100,
        path: 200,
    };
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            open,
            limits,
            ..Hooks::real()
        },
    );
    r.result.expect_err("a file that grew");
    assert!(
        !r.err.contains(SENTINEL) && !r.out.contains(SENTINEL),
        "the physical cap was reached"
    );
    assert!(
        r.out.contains("pair 3 FAILED limit\n")
            && !r.out.contains("pair 3 FAILED limit\n  verified"),
        "{}",
        r.out
    );
    assert!(
        handed.get() <= 65,
        "no more than the bound plus one byte was taken: {}",
        handed.get()
    );
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 1 codes limit"
    );
}

#[test]
fn a_removal_error_is_a_failure_and_the_directory_is_kept() {
    let fail = |name: &'static str| -> Box<dyn Fn(&Path) -> io::Result<()>> {
        Box::new(move |p| {
            if p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(name) || n == name)
            {
                Err(io::Error::other("denied"))
            } else {
                fs::remove_dir_all(p)
            }
        })
    };
    // (a) the private directory of a verified pair
    let w = World::new("cleanup-pair");
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            remove_all: fail("2"),
            ..Hooks::real()
        },
    );
    r.result.expect_err("cleanup");
    assert!(r.out.contains("pair 2 FAILED cleanup\n"), "{}", r.out);
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 1 codes cleanup"
    );
    assert!(w.temp.join(&roots(&w)[0]).join("2").is_dir());
    // (b) the root at the end
    let w = World::new("cleanup-root");
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            remove_all: fail("provemap-replay-"),
            ..Hooks::real()
        },
    );
    r.result.expect_err("cleanup");
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 0 codes cleanup"
    );
    assert!(!r.out.contains("result ok") && r.err.contains(&roots(&w)[0]));
    // (c) the stage of a retrieval: the tree is verified and a second call succeeds without a download
    let w = World::with("cleanup-stage", default_ents(), false);
    let dl = Dl::new(tree_files('a'));
    let (r, out) = pin_cmd(
        &w,
        &[DOCS],
        &full('a'),
        false,
        &dl,
        &Hooks {
            remove_all: fail(".stage-"),
            ..Hooks::real()
        },
    );
    assert!(err_text(&r).contains("cleanup") && out.is_empty(), "{r:?}");
    assert_eq!(
        listing(&w.tree(DOCS, 'a')),
        listing_of(&tree_files('a')),
        "the tree is verified and intact"
    );
    let stage = names(&w.dest.join(DOCS))
        .into_iter()
        .find(|n| n.starts_with(".stage-"))
        .expect("the stage is kept");
    let before = listing(&w.fx.root);
    let dl = Dl::new(tree_files('a'));
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("a second call succeeds");
    assert_eq!((dl.count(), out), (0, pin_out(&w, DOCS, 'a')));
    assert_eq!(
        listing(&w.fx.root),
        before,
        "{stage} and everything else is untouched"
    );
}

#[test]
fn the_private_copy_does_not_carry_the_read_only_attribute() {
    // F8-B: observe the destination itself, before anything is modified or removed
    let fx = Fx::new("readonly-copy");
    let files: Files = &[
        ("ro.md", b"read-only source\n"),
        ("rw.md", b"writable source\n"),
        ("d/ro2.md", b"nested\n"),
    ];
    put(&fx.p("src"), files);
    fx.set_readonly(&fx.p("src/ro.md"));
    fx.set_readonly(&fx.p("src/d/ro2.md"));
    let ro = |p: PathBuf| {
        fs::metadata(&p)
            .unwrap_or_else(|e| panic!("the private copy {} must exist: {e}", p.display()))
            .permissions()
            .readonly()
    };
    assert!(
        ro(fx.p("src/ro.md")) && ro(fx.p("src/d/ro2.md")),
        "setup: the source files are read-only"
    );
    assert!(!ro(fx.p("src/rw.md")), "setup: the writable-source control");
    fs::write(fx.p("control.txt"), b"c").unwrap();
    assert!(!ro(fx.p("control.txt")), "an ordinary new file is writable");
    fs::create_dir(fx.p("dst")).unwrap();
    let h = Hooks::real();
    let s = scan(&fx.p("src"), &h).expect("scan");
    let map = copy_tree(&s, &fx.p("dst"), &h).expect("copy");
    for rel in ["ro.md", "d/ro2.md", "rw.md"] {
        assert!(
            !ro(fx.p("dst").join(rel)),
            "the private copy of {rel} must be writable"
        );
        assert_eq!(
            fs::read(fx.p("dst").join(rel)).unwrap(),
            fs::read(fx.p("src").join(rel)).unwrap()
        );
    }
    assert_eq!(fetch::digest(&map), digest_of(files));
    assert!(
        ro(fx.p("src/ro.md")) && ro(fx.p("src/d/ro2.md")),
        "the source stays read-only"
    );
    assert_eq!(fs::read(fx.p("src/ro.md")).unwrap(), b"read-only source\n");
}

#[test]
fn a_changed_cache_fails_the_run_after_the_pairs_verified() {
    let w = World::new("cache-changed");
    let c = w.tree(DOCS, 'c');
    for rel in ["keep.md"] {
        w.fx.set_readonly(&c.join(rel));
    }
    let tamper = move |k: usize, _: &Path| {
        if k == 1 {
            clear_readonly(&c.join("keep.md"));
            fs::write(c.join("keep.md"), b"changed after the pair").expect("setup: tamper");
        }
        ControlFlow::Continue(())
    };
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            after_pair: Box::new(tamper),
            ..Hooks::real()
        },
    );
    r.result.expect_err("cache-changed");
    assert_eq!(
        r.out.matches("  verified:").count(),
        3,
        "every pair printed verified"
    );
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 0 codes cache-changed"
    );
    assert!(!r.out.contains("result ok"));
}

#[test]
fn a_rewritten_owner_marker_keeps_the_root() {
    let w = World::new("root-owner");
    let rewrite = |k: usize, root: &Path| {
        if k == 1 {
            fs::write(root.join(".owner"), b"somebody else").expect("setup: rewrite");
        }
        ControlFlow::Continue(())
    };
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            after_pair: Box::new(rewrite),
            ..Hooks::real()
        },
    );
    r.result.expect_err("owner mismatch");
    assert_eq!(
        grammar(&r.out),
        "result FAILED pairs 3 failed 0 codes cleanup"
    );
    assert_eq!(roots(&w).len(), 1, "the root is kept");
}

#[test]
fn success_is_printed_once_and_only_when_everything_succeeded() {
    for (name, h) in [
        ("apply", apply_failure()),
        (
            "cleanup",
            Hooks {
                remove_all: Box::new(|_| Err(io::Error::other("denied"))),
                ..Hooks::real()
            },
        ),
    ] {
        let w = World::new(&format!("result-last-{name}"));
        let r = replay_with(&w, DOCS, &w.temp, &h);
        r.result.expect_err(name);
        assert!(grammar(&r.out).starts_with("result FAILED"), "{name}");
        assert!(!r.out.lines().any(|l| l.starts_with("result ok")), "{name}");
    }
}

#[test]
fn a_path_cannot_forge_a_result_line_and_names_are_escaped() {
    let a: Files = &[("k.md", b"k\n")];
    let b: Files = &[("k.md", b"k\n"), ("result ok pairs 1", b"x\n")];
    let w = World::with("grammar", vec![pair_ent(a, b)], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert!(r.out.lines().any(|l| l == "  A result ok pairs 1"));
    assert_eq!(grammar(&r.out), "result ok pairs 1 no-change 0");
    let line = change_line('A', "a\nb\u{1b}[0m");
    assert_eq!(line, "  A a\\nb\\u{1b}[0m");
    assert!(!line.contains('\n'));
}

#[test]
fn the_output_repeats_and_names_no_host_path() {
    let w = World::new("repeat-1");
    let (first, second) = (replay(&w, DOCS), replay(&w, DOCS));
    ok(&first);
    assert_eq!(first.out, second.out, "two runs");
    let copy = World::new("repeat-2");
    assert_eq!(
        replay(&copy, DOCS).out,
        first.out,
        "a copy of the fixture at another location"
    );
    let user = std::env::var("USERNAME").unwrap_or_default();
    let fx = w.fx.root.to_string_lossy().into_owned();
    assert!(!first.out.contains(&fx) && (user.is_empty() || !first.out.contains(&user)));
    assert!(
        first.err.is_empty(),
        "a clean run has nothing on stderr: {}",
        first.err
    );
    // a kept root is named on stderr only
    let w = World::new("no-paths-kept");
    let r = replay_with(&w, DOCS, &w.temp, &apply_failure());
    assert!(
        r.err.contains("provemap-replay-")
            && !r.out.contains("provemap-replay-")
            && !r.out.contains(&*w.fx.root.to_string_lossy())
    );
}

#[test]
fn an_interrupted_run_leaves_its_root_and_a_later_run_makes_its_own() {
    let w = World::new("interrupt-replay");
    let stop = |k: usize, _: &Path| {
        if k == 1 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let r = replay_with(
        &w,
        DOCS,
        &w.temp,
        &Hooks {
            after_pair: Box::new(stop),
            ..Hooks::real()
        },
    );
    r.result.expect_err("interrupted");
    assert!(
        !r.out.lines().any(|l| l.starts_with("result ")),
        "no result line"
    );
    let first = roots(&w);
    assert_eq!(first.len(), 1);
    let kept = listing(&w.temp.join(&first[0]));
    assert!(
        kept.contains_key("1") && kept.contains_key(".owner"),
        "{kept:?}"
    );
    let r = replay(&w, DOCS);
    ok(&r);
    assert_eq!(
        roots(&w),
        first,
        "the second run created and removed its own root only"
    );
    assert_eq!(
        listing(&w.temp.join(&first[0])),
        kept,
        "the first root is untouched"
    );
}

/// The child of `a_killed_run_leaves_its_root_and_a_later_run_never_touches_it`. It does nothing unless the parent names
/// a fixture. It publishes its root's name through an exclusive temporary file renamed to the vacant `ready`, blocks until
/// `go` appears (the parent never creates it) and gives up on its own after a finite deadline.
#[test]
fn kill_child_worker() {
    let Some(root) = std::env::var_os("PROVEMAP_HISTORY_KILL_ROOT") else {
        return;
    };
    let w = World::at(
        Rc::new(Fx {
            root: PathBuf::from(root),
            owner: false,
            readonly: RefCell::default(),
        }),
        default_ents(),
    );
    let (ready, go) = (w.fx.p("ready"), w.fx.p("go"));
    let publish = w.fx.p("ready.tmp");
    let block = move |_: usize, r: &Path| {
        assert!(!present(&ready), "worker: ready must be vacant");
        let mut f = fs::File::create_new(&publish).expect("worker: exclusive temporary file");
        io::Write::write_all(&mut f, r.to_string_lossy().as_bytes()).expect("worker: write");
        drop(f);
        fs::rename(&publish, &ready).expect("worker: publish ready");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !present(&go) {
            if std::time::Instant::now() > deadline {
                return ControlFlow::Break(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ControlFlow::Continue(())
    };
    let mut out = fs::File::create(w.fx.p("child.out")).expect("worker: out");
    let h = Hooks {
        after_pair: Box::new(block),
        ..Hooks::real()
    };
    let r = history_replay_cmd(
        DOCS,
        &w.list,
        &w.dest,
        &w.temp,
        &mut out,
        &mut io::sink(),
        &h,
    );
    fs::write(w.fx.p("child-finished"), format!("{:?}", r.is_ok())).expect("worker: finished");
}

/// Kills and reaps the child on every exit of the parent test, a panic included.
struct Reap(std::process::Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_killed_run_leaves_its_root_and_a_later_run_never_touches_it() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let w = World::new("kill-child");
    let mut child = Reap(
        Command::new(std::env::current_exe().expect("setup: exe"))
            .args([
                "--exact",
                "history::tests::kill_child_worker",
                "--test-threads=1",
            ])
            .env("PROVEMAP_HISTORY_KILL_ROOT", &w.fx.root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("setup: spawn the child test"),
    );
    let ready = w.fx.p("ready");
    // a bounded wait well below the 60 s warning of the PR tier; a child that exits first fails at once
    let deadline = Instant::now() + Duration::from_secs(20);
    let root = loop {
        if let Some(status) = child.0.try_wait().expect("setup: polling the child") {
            panic!("the child never reached the interruption point: it exited with {status}");
        }
        if present(&ready) {
            let s = fs::read_to_string(&ready).expect("setup: ready");
            let root = PathBuf::from(&s);
            let marker = fs::read_to_string(root.join(".owner"))
                .expect("the published root has its owner marker");
            assert_eq!(
                Some(marker.as_str()),
                root.file_name().and_then(|n| n.to_str()),
                "the published path is the root's"
            );
            break root;
        }
        assert!(
            Instant::now() < deadline,
            "the child never reached the interruption point within 20 s"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    child.0.kill().expect("kill");
    child.0.wait().expect("the child has exited");
    assert!(root.join("1").is_dir() && root.join(".owner").is_file());
    let out = fs::read_to_string(w.fx.p("child.out")).expect("child output");
    assert!(
        !out.lines().any(|l| l.starts_with("result ")),
        "no result line was produced"
    );
    absent(&w.fx.p("child-finished"));
    let kept = listing(&root);
    let r = replay(&w, DOCS);
    ok(&r);
    assert_eq!(
        roots(&w),
        [root.file_name().unwrap().to_string_lossy().into_owned()]
    );
    assert_eq!(listing(&root), kept, "the killed run's root is untouched");
}

// ---- ancestors of the cache trees and writer failures (found by orchestrator inspection of implementation 1) -----------------------

/// Replay checks dest and dest/<id> as plain directories before it opens anything, each independently of the other.
#[test]
fn replay_refuses_a_link_like_ancestor_of_the_cache_before_reading_anything() {
    for (name, ancestor) in [("dest", 0usize), ("dest-id", 1)] {
        let w = World::new(&format!("replay-ancestor-{name}"));
        let target = if ancestor == 0 {
            w.dest.clone()
        } else {
            w.dest.join(DOCS)
        };
        let opens = Rc::new(std::cell::Cell::new(0usize));
        let counted = opens.clone();
        let hit = target.clone();
        let h = Hooks {
            attributes: Box::new(move |p, m| if p == hit { 0x400 } else { attributes(m) }),
            open: Box::new(move |p| {
                counted.set(counted.get() + 1);
                Ok(Box::new(File::open(p)?))
            }),
            ..Hooks::real()
        };
        let before = listing(&w.fx.root);
        let r = replay_with(&w, DOCS, &w.temp, &h);
        let e = err_text(&r.result);
        assert!(
            e.contains("not a plain directory (reparse_point)"),
            "{name}: {e}"
        );
        assert!(r.out.is_empty(), "{name}: stdout {:?}", r.out);
        assert_eq!(opens.get(), 0, "{name}: no tree file was opened");
        assert_eq!(listing(&w.fx.root), before, "{name}: nothing was created");
        // the control: the same hook aimed at a path that is no ancestor does not refuse
        let w = World::new(&format!("replay-ancestor-control-{name}"));
        let elsewhere = w.fx.p("elsewhere");
        let h = Hooks {
            attributes: Box::new(move |p, m| if p == elsewhere { 0x400 } else { attributes(m) }),
            ..Hooks::real()
        };
        ok(&replay_with(&w, DOCS, &w.temp, &h));
    }
    // an absent pin tree is still its own refusal, with the ancestors plain
    let w = World::new("replay-ancestor-absent");
    fs::remove_dir_all(w.tree(DOCS, 'c')).unwrap();
    let r = replay(&w, DOCS);
    assert!(
        err_text(&r.result).contains(&format!("{DOCS}@{} is not retrieved", full('c'))),
        "{:?}",
        r.result
    );
}

/// A writer that fails once the text it is given contains `needle` (a write), or on the first flush after that.
struct Failing {
    needle: &'static str,
    on_flush: bool,
    seen: bool,
    got: Vec<u8>,
}

impl Failing {
    fn on_write(needle: &'static str) -> Failing {
        Failing {
            needle,
            on_flush: false,
            seen: false,
            got: vec![],
        }
    }

    fn on_flush(needle: &'static str) -> Failing {
        Failing {
            needle,
            on_flush: true,
            seen: false,
            got: vec![],
        }
    }
}

impl io::Write for Failing {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let hit = String::from_utf8_lossy(b).contains(self.needle);
        if hit && !self.on_flush {
            return Err(io::Error::other("the writer refuses"));
        }
        self.seen |= hit;
        self.got.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.on_flush && self.seen {
            return Err(io::Error::other("the flush refuses"));
        }
        Ok(())
    }
}

fn replay_into(w: &World, out: &mut dyn io::Write) -> (anyhow::Result<()>, String) {
    let mut err = Vec::new();
    let r = history_replay_cmd(
        DOCS,
        &w.list,
        &w.dest,
        &w.temp,
        out,
        &mut err,
        &Hooks::real(),
    );
    (r, String::from_utf8_lossy(&err).into_owned())
}

#[test]
fn a_write_error_only_on_the_result_line_or_its_flush_is_a_failed_run() {
    for (what, mut out) in [
        ("the result line", Failing::on_write("result ok")),
        (
            "the flush after the result line",
            Failing::on_flush("result ok"),
        ),
    ] {
        let w = World::new("write-result");
        let (r, _) = replay_into(&w, &mut out);
        let e = err_text(&r);
        assert!(e.contains("write"), "{what}: {e}");
        assert!(
            !String::from_utf8_lossy(&out.got).contains("result FAILED"),
            "{what}: the failure is the exit status, not a second result line"
        );
        // the pairs verified and were cleaned before the result line: nothing was retracted or kept
        assert!(roots(&w).is_empty(), "{what}");
    }
}

#[test]
fn an_earlier_write_error_keeps_the_root_and_fails_the_run_with_the_write_code() {
    let w = World::new("write-early");
    let mut out = Failing::on_write("pair 1 ");
    let (r, err) = replay_into(&w, &mut out);
    let e = err_text(&r);
    assert!(e.contains("codes write"), "{e}");
    let got = String::from_utf8_lossy(&out.got).into_owned();
    assert_eq!(grammar(&got), "result FAILED pairs 3 failed 0 codes write");
    assert!(!got.contains("result ok"));
    assert!(
        got.contains("pair 2 ") && got.contains("pair 3 "),
        "later pairs still ran: {got}"
    );
    assert_eq!(roots(&w).len(), 1, "the root is kept: {err}");
    assert!(err.contains(&roots(&w)[0]));
}

#[test]
fn a_writer_error_after_a_successful_retrieval_is_a_failed_command() {
    for (what, make) in [
        ("write", Failing::on_write as fn(&'static str) -> Failing),
        ("flush", Failing::on_flush),
    ] {
        let w = World::with(&format!("pin-writer-{what}"), default_ents(), false);
        let dl = Dl::new(tree_files('a'));
        let ids = vec![DOCS.to_string()];
        let paths = Paths {
            corpora: w.list.clone(),
            dest: Some(w.dest.clone()),
        };
        let args = FetchArgs {
            ids: &ids,
            alt: false,
            held_out_approved: false,
            pin: Some(&full('a')),
            paths: &paths,
        };
        let mut out = make("verified");
        let r = fetch_cmd(&args, &|r, c, d| dl.call(r, c, d), &Hooks::real(), &mut out);
        assert!(
            r.is_err(),
            "{what}: a writer that fails is a failed command"
        );
        // the tree itself is retrieved and verified: the command reports what it could not say
        assert_eq!(dl.count(), 1, "{what}");
        assert!(
            w.tree(DOCS, 'a').is_dir(),
            "{what}: the pinned tree is retrieved"
        );
        assert_eq!(
            listing(&w.tree(DOCS, 'a'))
                .values()
                .filter(|n| matches!(n, Node::File(_)))
                .count(),
            tree_files('a').len(),
            "{what}"
        );
    }
}

/// A reserved Windows stem is refused whatever its extension (the control of the embedded-NUL-content row, which uses a
/// valid name).
#[test]
fn scan_refuses_a_reserved_name_stem_with_an_extension() {
    let fx = Fx::new("reserved");
    for name in ["nul.bin", "con.txt", "aux", "com1.md"] {
        let dir = fx.p(&format!("t-{name}"));
        put(&dir, &[(name, b"x")]);
        let e = scan(&dir, &Hooks::real()).expect_err(name);
        assert_eq!(e.code, "scan", "{name}");
        assert!(e.msg.contains("reserved_name"), "{name}: {}", e.msg);
    }
}

// ---- additions after the first mutation pass (survivors R18, R22c, R27 partial, R33e) ---------------------------------

/// The original wholly-absent-parent success witness stays in the cold test; this is a second, independent success case
/// in which the parent of the target already holds foreign stage and part entries.
#[test]
fn pin_success_keeps_foreign_stage_and_part_sentinels_byte_for_byte() {
    let w = World::new("pin-sentinels");
    fs::remove_dir_all(w.tree(DOCS, 'a')).unwrap();
    let parent = w.dest.join(DOCS);
    let part = format!(".part-{}", full('a'));
    let sentinels: Vec<(PathBuf, &[u8])> = vec![
        (parent.join(".stage-old/s.txt"), b"stage sentinel\n"),
        (
            parent.join(".stage-1-2-3/deep/n.txt"),
            b"nested\r\nsentinel",
        ),
        (parent.join(format!("{part}/p.txt")), b"part sentinel"),
        (
            parent.join(format!("{part}.tar.gz")),
            b"\x1f\x8b archive sentinel\x00",
        ),
    ];
    for (p, bytes) in &sentinels {
        fs::create_dir_all(p.parent().unwrap()).expect("setup: sentinel directory");
        fs::write(p, bytes).expect("setup: sentinel file");
    }
    let dl = Dl::new(tree_files('a'));
    let (r, out) = pin_cmd(&w, &[DOCS], &full('a'), false, &dl, &Hooks::real());
    r.expect("a cold retrieval beside foreign entries succeeds");
    assert_eq!((dl.count(), out), (1, pin_out(&w, DOCS, 'a')));
    for (p, bytes) in &sentinels {
        assert_eq!(&fs::read(p).unwrap(), bytes, "{} is untouched", p.display());
    }
    let listed = names(&parent);
    let with = |prefix: &str| -> Vec<String> {
        let mut v: Vec<String> = listed
            .iter()
            .filter(|n| n.starts_with(prefix))
            .cloned()
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        with(".stage-"),
        [".stage-1-2-3", ".stage-old"],
        "only this run's own stage is gone"
    );
    assert_eq!(with(".part-"), [part.clone(), format!("{part}.tar.gz")]);
    assert_eq!(
        listing(&w.tree(DOCS, 'a')).len(),
        listing_of(&tree_files('a')).len()
    );
}

/// Pairs that share an endpoint are all replayed, once each and in list order: a before shared by two pairs, an after
/// shared by two pairs and a chain link, with distinct commits and a distinct change set for every pair.
#[test]
fn pairs_sharing_endpoints_are_all_replayed_once_each_in_list_order() {
    let ta: Files = &[("a.md", b"a\n"), ("k.md", b"k\n")];
    let tb: Files = &[("a.md", b"b\n"), ("k.md", b"k\n")];
    let tc: Files = &[("a.md", b"c\n"), ("k.md", b"k\n"), ("n.md", b"n\n")];
    let td: Files = &[("d.md", b"d\n")];
    let e = multi_ent(
        &[('a', ta), ('b', tb), ('c', tc), ('d', td)],
        &[('a', 'b'), ('a', 'c'), ('d', 'c'), ('b', 'c')],
    );
    let w = World::with("shared-endpoints", vec![e.clone()], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert_eq!(
        r.out,
        header(&w, PAIRS)
            + &blk(&e, 1, 'a', 'b', &["M a.md"], [0, 0, 1, 1])
            + &blk(&e, 2, 'a', 'c', &["M a.md", "A n.md"], [1, 0, 1, 1])
            + &blk(
                &e,
                3,
                'd',
                'c',
                &["A a.md", "D d.md", "A k.md", "A n.md"],
                [3, 1, 0, 0]
            )
            + &blk(&e, 4, 'b', 'c', &["M a.md", "A n.md"], [1, 0, 1, 1])
            + "result ok pairs 4 no-change 0\n"
    );
}

/// A directory that really disappears (no file below it in the after tree) is removed by the apply step and is not
/// recreated: the final proof would refuse an emptied directory left behind.
#[test]
fn a_directory_that_disappears_is_removed_and_not_recreated() {
    let a: Files = &[
        ("keep.md", b"k\n"),
        ("gone/y.md", b"y\n"),
        ("gone/deep/x.md", b"x\n"),
    ];
    let b: Files = &[("keep.md", b"k\n")];
    let e = pair_ent(a, b);
    let w = World::with("dir-gone", vec![e.clone()], true);
    let r = replay(&w, PAIRS);
    ok(&r);
    assert_eq!(
        r.out,
        header(&w, PAIRS)
            + &blk(
                &e,
                1,
                'a',
                'b',
                &["D gone/deep/x.md", "D gone/y.md"],
                [0, 2, 0, 1]
            )
            + "result ok pairs 1 no-change 0\n"
    );
}

/// The case-fold rule is applied to the walk a scan collected (the call site, not only `fold_clash` alone); two names
/// that differ only in case cannot be created side by side on a case-insensitive file system, so the collected walk is
/// given directly.
#[test]
fn scan_refuses_the_case_fold_duplicates_of_its_walk() {
    // as the walk collects them: every entry, directories included, in `rels`
    let walk = |names: &[&str]| -> (Vec<(String, u64)>, BTreeSet<String>, Vec<String>) {
        let files: Vec<(String, u64)> = names.iter().map(|s| (s.to_string(), 1u64)).collect();
        let mut dirs = BTreeSet::new();
        for (r, _) in &files {
            for (i, _) in r.match_indices('/') {
                dirs.insert(r[..i].to_owned());
            }
        }
        let rels = files
            .iter()
            .map(|f| f.0.clone())
            .chain(dirs.iter().cloned())
            .collect();
        (files, dirs, rels)
    };
    let (files, dirs, rels) = walk(&["Docs/a.md", "docs/b.md"]);
    let e = finish_scan(Path::new("t"), files, &dirs, &rels)
        .expect_err("a case-fold duplicate directory");
    assert_eq!(e.code, "scan");
    assert!(e.msg.contains("differ only in case"), "{}", e.msg);
    let (files, dirs, rels) = walk(&["a.md", "A.MD"]);
    let e =
        finish_scan(Path::new("t"), files, &dirs, &rels).expect_err("a case-fold duplicate file");
    assert!(e.msg.contains("differ only in case"), "{}", e.msg);
    let (files, dirs, rels) = walk(&["Docs/a.md", "docs2/b.md"]);
    finish_scan(Path::new("t"), files, &dirs, &rels).expect("distinct names are accepted");
}

// ---- fixture identity: retained roots of an earlier process with the same id and counter (OS error 183) --------------

/// A retained fixture root whose name an older scheme would reuse (same process id and counter, as after a process id is
/// reused) does not break a new fixture: the new one claims an unused name and never touches the retained root.
#[test]
fn a_retained_fixture_root_with_the_same_process_id_and_counter_does_not_break_a_new_fixture() {
    let base = std::env::temp_dir().join("provemap-eval-history-tests");
    fs::create_dir_all(&base).expect("setup: base");
    let start = NEXT.load(Ordering::Relaxed);
    let mut kept = vec![];
    for k in start..start + 512 {
        let p = base.join(format!("{}-{k}-fixture-collision", std::process::id()));
        match fs::create_dir(&p) {
            Ok(()) => {
                fs::write(p.join("sentinel.txt"), b"retained").expect("setup: sentinel");
                kept.push(p);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("setup: creating {}: {e}", p.display()),
        }
    }
    let fx = Fx::new("fixture-collision");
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

/// A forced collision: the first generated names exist (one a directory with content, one a plain file); the claim skips
/// both, returns the first unused name and leaves what it found byte for byte as it was.
#[test]
fn claiming_a_fixture_root_skips_every_existing_name_and_touches_none() {
    let base = Fx::new("claim-base");
    let (dir, file) = (base.p("taken-dir"), base.p("taken-file"));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("sentinel.txt"), b"retained dir").unwrap();
    fs::write(&file, b"retained file").unwrap();
    let mut names = ["taken-dir", "taken-file", "fresh"].into_iter();
    let before = listing(&base.root);
    let got = claim_root(&base.root, || names.next().expect("a name").to_owned());
    assert_eq!(got, base.p("fresh"));
    assert!(got.is_dir());
    let mut want = before;
    want.insert("fresh".to_owned(), Node::Dir);
    assert_eq!(listing(&base.root), want, "nothing else changed");
    assert_eq!(fs::read(dir.join("sentinel.txt")).unwrap(), b"retained dir");
    assert_eq!(fs::read(&file).unwrap(), b"retained file");
}

/// Apply replaces a modified path by deleting it and creating a new file, never by writing into the old one: a second
/// hard link (a sibling sentinel in the owned scratch) keeps the old bytes and the new path holds the new ones.
#[test]
fn apply_replaces_a_modified_file_and_never_writes_into_the_old_one() {
    let fx = Fx::new("apply-hard-link");
    let (before, after, sentinel) = (fx.p("before"), fx.p("after"), fx.p("sentinel"));
    for d in [&before, &after, &sentinel] {
        fs::create_dir(d).unwrap();
    }
    fs::write(before.join("k.md"), b"old bytes\n").unwrap();
    fs::write(after.join("k.md"), b"new\n").unwrap();
    fs::hard_link(before.join("k.md"), sentinel.join("k.md"))
        .expect("setup: a hard link inside the owned scratch");
    let ch = Changes {
        modified: vec!["k.md".to_owned()],
        ..Changes::default()
    };
    apply(&before, &after, &ch, &Hooks::real()).expect("apply");
    assert_eq!(fs::read(before.join("k.md")).unwrap(), b"new\n");
    assert_eq!(
        fs::read(sentinel.join("k.md")).unwrap(),
        b"old bytes\n",
        "the old file was not written into"
    );
}

/// The real name source: the prefix, the process id and a counter that never repeats within the process.
#[test]
fn real_names_carry_the_prefix_and_the_process_id_and_never_repeat() {
    let next = Hooks::real().next_name;
    let (a, b) = (next("pre"), next("pre"));
    assert_ne!(a, b);
    for n in [&a, &b] {
        assert!(
            n.starts_with(&format!("pre-{}-", std::process::id())),
            "{n}"
        );
    }
}
