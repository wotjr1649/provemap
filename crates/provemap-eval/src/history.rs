//! History retrieval and pair replay (docs/development.md, "Corpora and oracles"): `fetch <ID> --pin <COMMIT>` retrieves a
//! pinned commit into the cache and `history-replay <ID>` replays every history pair of a development corpus on
//! private copies of retrieved trees. Replay has no network or process code; retrieval calls an injected downloader
//! (`fetch::fetch` in the binary). Everything here is evaluation tooling, never part of the product.
//!
//! "Cooperative" guarantee: for runs of these two commands on the same destination, at most one run writes below a
//! given target (the one whose exclusive `create_dir` succeeded), no run writes into a target it did not create, no run
//! deletes a target, and no run deletes or reuses a stage or private root it did not create. Arbitrary outside mutation
//! and a concurrent legacy `fetch` of the same commit are not covered; every reader verifies the pin digest.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use provemap_engine::confine::{attribute_refusal, check_component, check_rel, fold_case};

use crate::corpora::{self, Corpus, Pin};
use crate::fetch::{self, LIMITS, Limits, Tree};

/// A failure with a closed code (`limit`, `empty-tree`, `empty-dir`, `scan`, `verify`, `cleanup`, `io`) and its detail.
#[derive(Debug)]
pub struct Fail {
    pub code: &'static str,
    pub msg: String,
}

impl Fail {
    fn new(code: &'static str, detail: impl fmt::Display) -> Fail {
        Fail {
            code,
            msg: format!("{code}: {detail}"),
        }
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Fail {}

pub type Res<T> = std::result::Result<T, Fail>;

/// The marker of a read that crossed a bound; it travels inside an `io::Error` out of `Read::read`.
#[derive(Debug)]
struct LimitHit;

impl fmt::Display for LimitHit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a tree crosses the size bounds")
    }
}

impl std::error::Error for LimitHit {}

fn io_fail(what: impl fmt::Display, e: io::Error) -> Fail {
    if e.get_ref().is_some_and(|i| i.is::<LimitHit>()) {
        Fail::new("limit", what)
    } else {
        Fail::new("io", format!("{what}: {e}"))
    }
}

/// The points where a test acts or observes; the binary passes `Hooks::real()`. None of them is a feature.
pub struct Hooks {
    /// Bounds of every tree this run reads or writes.
    pub limits: Limits,
    /// Reads the corpus list (once).
    pub read: Box<dyn Fn(&Path) -> io::Result<Vec<u8>>>,
    /// Opens a file of a tree for reading.
    pub open: Box<dyn Fn(&Path) -> io::Result<Box<dyn Read>>>,
    /// The Windows file attributes of an entry (0 elsewhere, 0x400 for a link).
    pub attributes: Box<dyn Fn(&Path, &fs::Metadata) -> u32>,
    /// Recursive removal, after the plain-directory check of `remove_tree`.
    pub remove_all: Box<dyn Fn(&Path) -> io::Result<()>>,
    /// A fresh directory name for a prefix.
    pub next_name: Box<dyn Fn(&str) -> String>,
    /// Retrieval, after the stage verified and immediately before the claim `create_dir(T)`.
    pub before_claim: Box<dyn Fn(&Path)>,
    /// Retrieval, after the `k`-th file (1-based) of the fill of `T`.
    pub fill_step: Box<dyn Fn(usize, &Path) -> io::Result<()>>,
    /// Replay, after pair `k` verified and before its private directory is removed; `Break` is an interruption.
    pub after_pair: Box<dyn Fn(usize, &Path) -> ControlFlow<()>>,
}

impl Hooks {
    pub fn real() -> Hooks {
        Hooks {
            limits: LIMITS,
            read: Box::new(|p| fs::read(p)),
            open: Box::new(|p| Ok(Box::new(File::open(p)?))),
            attributes: Box::new(|_, m| attributes(m)),
            remove_all: Box::new(|p| fs::remove_dir_all(p)),
            next_name: Box::new(next_name),
            before_claim: Box::new(|_| {}),
            fill_step: Box::new(|_, _| Ok(())),
            after_pair: Box::new(|_, _| ControlFlow::Continue(())),
        }
    }
}

#[cfg(windows)]
fn attributes(m: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes()
}

#[cfg(not(windows))]
fn attributes(m: &fs::Metadata) -> u32 {
    if m.file_type().is_symlink() { 0x400 } else { 0 }
}

/// `<prefix>-<pid>-<nanos>-<n>` with a process-local counter; no random source.
fn next_name(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{prefix}-{}-{nanos}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// `<dest>/<id>/<commit>` for an id that is one safe path component (a pure function: nothing is touched).
pub fn corpus_dir(dest: &Path, id: &str, commit: &str) -> std::result::Result<PathBuf, String> {
    check_component(id).map_err(|r| r.as_str().to_owned())?;
    if id.starts_with('.') {
        return Err("leading dot".to_owned());
    }
    if fold_case(id) == "CANDIDATES" {
        return Err("candidates is reserved".to_owned());
    }
    Ok(dest.join(id).join(commit))
}

/// Why an entry is not a plain directory or file, from its attributes (a link, a placeholder, another kind).
fn plain_refusal(path: &Path, m: &fs::Metadata, h: &Hooks) -> Option<&'static str> {
    if let Some(r) = attribute_refusal((h.attributes)(path, m), 0) {
        return Some(r.as_str());
    }
    if m.file_type().is_symlink() {
        return Some("reparse_point");
    }
    None
}

// ---- bounded streams ------------------------------------------------------------------------------------------------

/// Charges every byte read from a tree against the bounds: bytes of the tree, and files (the per-file bound is
/// charged by `Limited`).
pub struct Budget {
    pub(crate) limits: Limits,
    pub(crate) files: usize,
    pub(crate) total: u64,
    /// Bytes read of the current file; back to 0 once that file has been read to its end.
    pub(crate) file: u64,
}

impl Budget {
    pub fn new(limits: Limits) -> Budget {
        Budget {
            limits,
            files: 0,
            total: 0,
            file: 0,
        }
    }

    /// Starts the next file of the tree; more than `entries` files cross the bound.
    fn next_file(&mut self) -> Res<()> {
        self.files = self.files.saturating_add(1);
        if self.files > self.limits.entries {
            return Err(Fail::new(
                "limit",
                format!("more than {} files", self.limits.entries),
            ));
        }
        Ok(())
    }
}

/// Reads through a budget: each read is clamped to the remaining allowance plus one byte, so a read that spans the
/// allowance hands out at most one byte too many, and that byte is an error before it is hashed or written.
struct Limited<'a, R> {
    inner: R,
    budget: &'a mut Budget,
}

impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let lim = self.budget.limits;
        let room = lim
            .file
            .saturating_sub(self.budget.file)
            .min(lim.total.saturating_sub(self.budget.total));
        let cap = buf
            .len()
            .min(usize::try_from(room.saturating_add(1)).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..cap])?;
        let bound = || io::Error::other(LimitHit);
        self.budget.file = self.budget.file.checked_add(n as u64).ok_or_else(bound)?;
        self.budget.total = self.budget.total.checked_add(n as u64).ok_or_else(bound)?;
        if self.budget.file > lim.file || self.budget.total > lim.total {
            return Err(bound());
        }
        Ok(n)
    }
}

/// One pass: `src` is read through the budget, the bytes read are hashed and written to `dst`.
pub fn copy_hashed(src: impl Read, mut dst: impl Write, budget: &mut Budget) -> Res<blake3::Hash> {
    budget.next_file()?;
    let mut src = Limited { inner: src, budget };
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|e| io_fail("reading a file", e))?;
        if n == 0 {
            src.budget.file = 0;
            return Ok(hasher.finalize());
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])
            .map_err(|e| io_fail("writing a file", e))?;
    }
}

// ---- trees ------------------------------------------------------------------------------------------------------------

/// A tree's regular files by relative path (sorted by path bytes) and sizes, from metadata only.
#[derive(Debug)]
pub struct Scanned {
    pub root: PathBuf,
    pub files: Vec<(String, u64)>,
}

/// A scanned tree with the BLAKE3 of every file and the tree digest of `fetch::digest`.
#[derive(Debug)]
pub struct Snap {
    pub scanned: Scanned,
    pub hashes: BTreeMap<String, blake3::Hash>,
    pub digest: String,
}

/// A pair of paths that differ only in letter case, if any (the case folding of the confined module).
pub fn fold_clash(rels: &[String]) -> Option<(String, String)> {
    let mut seen: HashMap<String, &String> = HashMap::new();
    for r in rels {
        if let Some(first) = seen.insert(fold_case(r), r) {
            return Some((first.clone(), r.clone()));
        }
    }
    None
}

/// Checks a tree from metadata alone, before any byte is read: plain files and directories only, paths the confined
/// module accepts, no case-fold duplicates, the bounds of `h.limits`, at least one file and no directory without a
/// file below it. A tree over the bounds is refused, never truncated.
pub fn scan(dir: &Path, h: &Hooks) -> Res<Scanned> {
    let lim = h.limits;
    let bad = |rel: &str, why: &dyn fmt::Display| Fail::new("scan", format!("{rel}: {why}"));
    let root = fs::symlink_metadata(dir)
        .map_err(|e| Fail::new("scan", format!("{}: {e}", dir.display())))?;
    if let Some(r) = plain_refusal(dir, &root, h) {
        return Err(bad(&dir.display().to_string(), &r));
    }
    if !root.is_dir() {
        return Err(bad(&dir.display().to_string(), &"not a directory"));
    }
    let (mut files, mut dirs, mut rels) = (
        Vec::<(String, u64)>::new(),
        BTreeSet::<String>::new(),
        Vec::<String>::new(),
    );
    let mut total = 0u64;
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((path, prefix)) = stack.pop() {
        for e in fs::read_dir(&path)
            .map_err(|e| Fail::new("scan", format!("{}: {e}", path.display())))?
        {
            let e = e.map_err(|e| Fail::new("scan", format!("{}: {e}", path.display())))?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| bad(&prefix, &"a name is not UTF-8"))?;
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let p = e.path();
            let m = fs::symlink_metadata(&p).map_err(|e| bad(&rel, &e))?;
            if let Some(r) = plain_refusal(&p, &m, h) {
                return Err(bad(&rel, &r));
            }
            check_rel(&rel).map_err(|r| bad(&rel, &format!("refused path ({})", r.as_str())))?;
            if rel.len() > lim.path {
                return Err(Fail::new(
                    "limit",
                    format!("{rel}: the path is longer than {} bytes", lim.path),
                ));
            }
            rels.push(rel.clone());
            if m.is_dir() {
                dirs.insert(rel.clone());
                if dirs.len() > lim.dirs {
                    return Err(Fail::new(
                        "limit",
                        format!("more than {} directories", lim.dirs),
                    ));
                }
                stack.push((p, rel));
            } else if m.is_file() {
                if files.len() >= lim.entries {
                    return Err(Fail::new(
                        "limit",
                        format!("more than {} files", lim.entries),
                    ));
                }
                total = total.saturating_add(m.len());
                if m.len() > lim.file || total > lim.total {
                    return Err(Fail::new(
                        "limit",
                        format!("{rel}: the tree exceeds the size bounds"),
                    ));
                }
                files.push((rel, m.len()));
            } else {
                return Err(bad(&rel, &"neither a file nor a directory"));
            }
        }
    }
    finish_scan(dir, files, &dirs, &rels)
}

/// The checks of a collected walk: no case-fold duplicates, at least one file and no directory without a file below it.
/// The files come back sorted by path bytes.
fn finish_scan(
    dir: &Path,
    mut files: Vec<(String, u64)>,
    dirs: &BTreeSet<String>,
    rels: &[String],
) -> Res<Scanned> {
    if let Some((a, b)) = fold_clash(rels) {
        return Err(Fail::new(
            "scan",
            format!("{a} and {b} differ only in case"),
        ));
    }
    if files.is_empty() {
        return Err(Fail::new(
            "empty-tree",
            format!("{} has no regular file", dir.display()),
        ));
    }
    let used: BTreeSet<&str> = files
        .iter()
        .flat_map(|(r, _)| r.match_indices('/').map(move |(i, _)| &r[..i]))
        .collect();
    if let Some(d) = dirs.iter().find(|d| !used.contains(d.as_str())) {
        return Err(Fail::new(
            "empty-dir",
            format!("{d} has no regular file below it"),
        ));
    }
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(Scanned {
        root: dir.to_path_buf(),
        files,
    })
}

pub fn hash_files(s: &Scanned, h: &Hooks) -> Res<BTreeMap<String, blake3::Hash>> {
    let mut budget = Budget::new(h.limits);
    let mut map = BTreeMap::new();
    for (rel, _) in &s.files {
        let f = (h.open)(&s.root.join(rel)).map_err(|e| io_fail(format!("opening {rel}"), e))?;
        map.insert(rel.clone(), copy_hashed(f, io::sink(), &mut budget)?);
    }
    Ok(map)
}

/// Scans and hashes a tree from disk.
pub fn read_tree(dir: &Path, h: &Hooks) -> Res<Snap> {
    let scanned = scan(dir, h)?;
    let hashes = hash_files(&scanned, h)?;
    let digest = fetch::digest(&hashes);
    Ok(Snap {
        scanned,
        hashes,
        digest,
    })
}

/// Copies `from` into `to` (an existing empty directory): files in path order with `File::create_new` (a path that exists is an error) and plain attributes, hashing the bytes written. `step` runs after
/// each file (1-based).
fn copy_files(
    from: &Scanned,
    to: &Path,
    h: &Hooks,
    step: &dyn Fn(usize) -> io::Result<()>,
) -> Res<BTreeMap<String, blake3::Hash>> {
    let mut budget = Budget::new(h.limits);
    let mut map = BTreeMap::new();
    let mut made: BTreeSet<&str> = BTreeSet::new();
    for (k, (rel, _)) in from.files.iter().enumerate() {
        // directories are created exclusively and just in time, immediately before their first file; there is no crash
        // guarantee: a process interrupted between creating a directory and writing its file can leave an empty one, which
        // every reader refuses as `empty-dir`
        for (i, _) in rel.match_indices('/') {
            if made.insert(&rel[..i]) {
                fs::create_dir(to.join(&rel[..i]))
                    .map_err(|e| io_fail(format!("creating {}", &rel[..i]), e))?;
            }
        }
        let src =
            (h.open)(&from.root.join(rel)).map_err(|e| io_fail(format!("opening {rel}"), e))?;
        let dst =
            File::create_new(to.join(rel)).map_err(|e| io_fail(format!("creating {rel}"), e))?;
        map.insert(rel.clone(), copy_hashed(src, dst, &mut budget)?);
        step(k + 1).map_err(|e| io_fail(format!("after {rel}"), e))?;
    }
    Ok(map)
}

/// Materialises `from` below `to` with plain attributes, hashing the bytes written (never `fs::copy`, which would carry a
/// read-only attribute).
pub fn copy_tree(from: &Scanned, to: &Path, h: &Hooks) -> Res<BTreeMap<String, blake3::Hash>> {
    copy_files(from, to, h, &|_| Ok(()))
}

pub fn verify_digest(s: &Scanned, want: &str, h: &Hooks) -> Res<()> {
    let got = fetch::digest(&hash_files(s, h)?);
    if got != want {
        return Err(Fail::new(
            "verify",
            format!("tree digest {got} differs from {want}"),
        ));
    }
    Ok(())
}

/// Reads until `buf` is full or the stream ends.
fn fill(r: &mut impl Read, buf: &mut [u8]) -> Res<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r
            .read(&mut buf[n..])
            .map_err(|e| io_fail("reading a file", e))?
        {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// A byte-for-byte comparison of two trees: the same paths and the same bytes, independent of any hash.
pub fn verify_equal(a: &Scanned, b: &Scanned, h: &Hooks) -> Res<()> {
    let paths = |s: &Scanned| s.files.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
    if paths(a) != paths(b) {
        return Err(Fail::new("verify", "the two trees have different paths"));
    }
    let (mut ba, mut bb) = (Budget::new(h.limits), Budget::new(h.limits));
    let (mut xa, mut xb) = (vec![0u8; 64 << 10], vec![0u8; 64 << 10]);
    for (rel, _) in &a.files {
        let open = |s: &Scanned| {
            (h.open)(&s.root.join(rel)).map_err(|e| io_fail(format!("opening {rel}"), e))
        };
        ba.next_file()?;
        bb.next_file()?;
        let mut ra = Limited {
            inner: open(a)?,
            budget: &mut ba,
        };
        let mut rb = Limited {
            inner: open(b)?,
            budget: &mut bb,
        };
        loop {
            let (na, nb) = (fill(&mut ra, &mut xa)?, fill(&mut rb, &mut xb)?);
            if na != nb || xa[..na] != xb[..nb] {
                return Err(Fail::new("verify", format!("{rel} differs")));
            }
            if na == 0 {
                break;
            }
        }
        ba.file = 0;
        bb.file = 0;
    }
    Ok(())
}

/// Removes a directory this run created, after confirming it is a plain directory; what an error leaves stays.
pub fn remove_tree(path: &Path, h: &Hooks) -> Res<()> {
    let m = fs::symlink_metadata(path)
        .map_err(|e| Fail::new("scan", format!("{}: {e}", path.display())))?;
    if !m.is_dir() || plain_refusal(path, &m, h).is_some() {
        return Err(Fail::new(
            "scan",
            format!("{}: not a plain directory", path.display()),
        ));
    }
    (h.remove_all)(path).map_err(|e| Fail::new("cleanup", format!("{}: {e}", path.display())))
}

/// Revalidates a root this run just created: its canonical form must be `parent` joined with `name` and a plain directory.
pub fn check_root(root: &Path, parent: &Path, name: &str, h: &Hooks) -> Res<()> {
    let canonical = fs::canonicalize(root)
        .map_err(|e| Fail::new("scan", format!("{}: {e}", root.display())))?;
    if canonical != parent.join(name) {
        return Err(Fail::new(
            "scan",
            format!(
                "{} is not {name} below the scratch directory",
                root.display()
            ),
        ));
    }
    let m = fs::symlink_metadata(root)
        .map_err(|e| Fail::new("scan", format!("{}: {e}", root.display())))?;
    if !m.is_dir() || plain_refusal(root, &m, h).is_some() {
        return Err(Fail::new(
            "scan",
            format!("{}: not a plain directory", root.display()),
        ));
    }
    Ok(())
}

// ---- change sets and apply --------------------------------------------------------------------------------------------

/// What differs between two trees by exact path: `modified` is a path in both whose file hashes differ.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
    pub unchanged: usize,
}

pub fn diff(
    before: &BTreeMap<String, blake3::Hash>,
    after: &BTreeMap<String, blake3::Hash>,
) -> Changes {
    let mut c = Changes::default();
    for (p, h) in before {
        match after.get(p) {
            None => c.removed.push(p.clone()),
            Some(a) if a == h => c.unchanged += 1,
            Some(_) => c.modified.push(p.clone()),
        }
    }
    c.added = after
        .keys()
        .filter(|p| !before.contains_key(*p))
        .cloned()
        .collect();
    c
}

/// The stdout line of one changed path: two spaces, the code, the path escaped to ASCII.
pub fn change_line(code: char, rel: &str) -> String {
    format!("  {code} {}", rel.escape_default())
}

/// Turns the private copy of the before tree into the after tree: delete the removed and modified paths, the
/// directories that emptied (deepest first), then create the added and modified paths from the private after copy.
/// Nothing is overwritten (an existing path is an error), so case-only and file/directory changes are right on NTFS.
fn apply(before: &Path, after: &Path, ch: &Changes, h: &Hooks) -> Res<()> {
    let fail = |what: &str, e: io::Error| Fail::new("apply", format!("{what}: {e}"));
    let mut gone: Vec<&String> = ch.removed.iter().chain(&ch.modified).collect();
    gone.sort();
    for rel in &gone {
        fs::remove_file(before.join(rel)).map_err(|e| fail(rel, e))?;
    }
    let mut dirs: Vec<&str> = gone
        .iter()
        .flat_map(|r| r.match_indices('/').map(move |(i, _)| &r[..i]))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.matches('/').count()));
    for d in dirs {
        let p = before.join(d);
        if fs::read_dir(&p).map_err(|e| fail(d, e))?.next().is_none() {
            fs::remove_dir(&p).map_err(|e| fail(d, e))?;
        }
    }
    let mut budget = Budget::new(h.limits);
    let mut make: Vec<&String> = ch.added.iter().chain(&ch.modified).collect();
    make.sort();
    for rel in make {
        let to = before.join(rel);
        fs::create_dir_all(to.parent().expect("below the tree")).map_err(|e| fail(rel, e))?;
        let dst = File::create_new(&to).map_err(|e| fail(rel, e))?;
        let src = (h.open)(&after.join(rel)).map_err(|e| fail(rel, e))?;
        copy_hashed(src, dst, &mut budget).map_err(|f| {
            if f.code == "limit" {
                f
            } else {
                Fail::new("apply", f.msg)
            }
        })?;
    }
    Ok(())
}

// ---- retrieval --------------------------------------------------------------------------------------------------------

/// A commit a corpus pins, resolved for retrieval: nothing is created yet.
#[derive(Debug)]
pub struct Plan {
    pub id: String,
    pub commit: String,
    pub digest: String,
    pub repository: String,
    /// `<dest>/<id>` below the canonical existing prefix of `dest`.
    pub parent: PathBuf,
    /// `<dest>/<id>/<commit>`: only the exclusive claim creates it.
    pub target: PathBuf,
}

pub struct Summary {
    pub digest: String,
    pub files: usize,
}

/// Requires an existing component to be a plain directory.
fn plain_dir(p: &Path, h: &Hooks) -> Result<()> {
    let m = fs::symlink_metadata(p).with_context(|| format!("cannot observe {}", p.display()))?;
    let name = p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    match plain_refusal(p, &m, h) {
        Some(r) => bail!("{name}: not a plain directory ({r})"),
        None if !m.is_dir() => bail!("{name}: not a plain directory (not a directory)"),
        None => Ok(()),
    }
}

fn present(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("cannot observe {}", p.display())),
    }
}

/// The existing ancestors of the cache trees of `id` (`dest`, `dest/<id>`) are plain directories; read-only, on the paths
/// as given. An absent one is left to the caller's own refusal.
pub fn check_ancestors(dest: &Path, id: &str, h: &Hooks) -> Result<()> {
    for p in [dest.to_path_buf(), dest.join(id)] {
        if present(&p)? {
            plain_dir(&p, h)?;
        }
    }
    Ok(())
}

/// Rows 3 to 8 of the pre-network refusals: the entry, its role, the commit and the destination chain, read-only.
pub fn plan_pin(list: &[Corpus], id: &str, commit: &str, dest: &Path, h: &Hooks) -> Result<Plan> {
    let c = list
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow!("{id} is not listed"))?;
    if c.held_out {
        bail!("{id} is held out: --pin serves development corpora only");
    }
    if !corpora::hex(commit, 40) {
        bail!("{commit} is not a full lowercase commit SHA");
    }
    let pin = c
        .pins()
        .into_iter()
        .find(|p| p.commit == commit)
        .ok_or_else(|| anyhow!("{id} does not pin {commit}"))?;
    corpus_dir(dest, id, commit)
        .map_err(|r| anyhow!("{id}: not usable as a directory name ({r})"))?;
    // the deepest existing prefix of dest is the operator's own choice and is only canonicalised; every existing
    // component of dest itself and of dest/<id> must be a plain directory; what is absent is never canonicalised
    let (mut existing, mut tail) = (dest.to_path_buf(), Vec::new());
    while !present(&existing)? {
        tail.push(
            existing
                .file_name()
                .ok_or_else(|| anyhow!("{} has no existing prefix", dest.display()))?
                .to_owned(),
        );
        existing = match existing.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
    }
    if tail.is_empty() {
        plain_dir(&existing, h)?;
    }
    let mut parent = fs::canonicalize(&existing)
        .with_context(|| format!("canonicalising {}", existing.display()))?;
    parent.extend(tail.iter().rev());
    parent.push(id);
    if tail.is_empty() && present(&parent)? {
        plain_dir(&parent, h)?;
    }
    Ok(Plan {
        id: id.to_owned(),
        commit: commit.to_owned(),
        digest: pin.digest.to_owned(),
        repository: c.repository.clone(),
        target: parent.join(commit),
        parent,
    })
}

/// A tree that must equal the pin: scanned and hashed read-only; the reason it does not otherwise.
fn verify_target(plan: &Plan, path: &Path, h: &Hooks) -> std::result::Result<Summary, String> {
    let snap = read_tree(path, h).map_err(|f| f.msg)?;
    if snap.digest != plan.digest {
        return Err(format!(
            "tree digest {} differs from the listed {}",
            snap.digest, plan.digest
        ));
    }
    Ok(Summary {
        digest: snap.digest,
        files: snap.hashes.len(),
    })
}

/// Retrieves a planned pin: a present target is verified and never repaired; an absent one is downloaded into a private
/// stage, verified from disk, then claimed with the single exclusive `create_dir` and filled with `create_new` files.
pub fn retrieve_pin(
    plan: &Plan,
    download: &dyn Fn(&str, &str, &Path) -> Result<Tree>,
    h: &Hooks,
) -> Result<Summary> {
    let tag = format!("{}@{}", plan.id, plan.commit);
    if present(&plan.target)? {
        return verify_target(plan, &plan.target, h).map_err(|r| anyhow!("{tag}: {r}; kept"));
    }
    fs::create_dir_all(&plan.parent)
        .with_context(|| format!("{tag}: creating {}", plan.parent.display()))?;
    let stage = plan.parent.join((h.next_name)(".stage"));
    fs::create_dir(&stage)
        .with_context(|| format!("{tag}: creating the stage {}", stage.display()))?;
    let staged = stage.join(&plan.commit);
    download(&plan.repository, &plan.commit, &staged)
        .with_context(|| format!("{tag}: the download failed; stage {} kept", stage.display()))?;
    let snap = read_tree(&staged, h)
        .map_err(|f| anyhow!("{tag}: {}; kept in {}", f.msg, stage.display()))?;
    if snap.digest != plan.digest {
        bail!(
            "{tag}: tree digest {} differs from the listed {}; kept in {}",
            snap.digest,
            plan.digest,
            stage.display()
        );
    }
    (h.before_claim)(&plan.target);
    let kept = |r: String| anyhow!("{tag}: {r}; stage {} kept", stage.display());
    match fs::create_dir(&plan.target) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // another run or the legacy path owns the target: write nothing, accept it only if it verifies
            let s = verify_target(plan, &plan.target, h).map_err(|r| {
                kept(format!(
                    "{} exists and does not verify: {r}",
                    plan.target.display()
                ))
            })?;
            remove_tree(&stage, h).map_err(|f| {
                anyhow!(
                    "{tag}: {}; tree {} verified, stage {} kept",
                    f.msg,
                    plan.target.display(),
                    stage.display()
                )
            })?;
            return Ok(s);
        }
        Err(e) => return Err(kept(format!("claiming {}: {e}", plan.target.display()))),
    }
    let target = plan.target.clone();
    let copied =
        copy_files(&snap.scanned, &target, h, &|k| (h.fill_step)(k, &target)).map_err(|f| {
            kept(format!(
                "filling {}: {}; the partial tree is kept",
                target.display(),
                f.msg
            ))
        })?;
    let again =
        read_tree(&target, h).map_err(|f| kept(format!("{}: {}", target.display(), f.msg)))?;
    for got in [fetch::digest(&copied), again.digest.clone()] {
        if got != plan.digest {
            return Err(kept(format!(
                "tree digest {got} differs from the listed {} after the fill of {}",
                plan.digest,
                target.display()
            )));
        }
    }
    remove_tree(&stage, h).map_err(|f| {
        anyhow!(
            "{tag}: {}; tree {} verified, stage {} kept",
            f.msg,
            target.display(),
            stage.display()
        )
    })?;
    Ok(Summary {
        digest: again.digest,
        files: again.hashes.len(),
    })
}

// ---- replay -----------------------------------------------------------------------------------------------------------

/// `a` equals or lies below `b`, component-wise and case-folded.
fn within(a: &Path, b: &Path) -> bool {
    let parts = |p: &Path| {
        p.components()
            .map(|c| fold_case(&c.as_os_str().to_string_lossy()))
            .collect::<Vec<_>>()
    };
    parts(a).starts_with(&parts(b))
}

/// `history-replay <ID>`: every pair of a development corpus, in list order, on private copies of its retrieved trees.
pub fn history_replay_cmd(
    id: &str,
    corpora_path: &Path,
    dest: &Path,
    temp: &Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
    h: &Hooks,
) -> Result<()> {
    let (list, sha) = corpora::load_snapshot(corpora_path, &*h.read)?;
    let c = list
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow!("{id} is not listed"))?;
    if c.held_out {
        bail!("{id} is held out: its history is never replayed");
    }
    if c.history.as_ref().is_none_or(|h| h.pair.is_empty()) {
        bail!("{id} has no history pairs");
    }
    corpus_dir(dest, id, &c.commit)
        .map_err(|r| anyhow!("{id}: not usable as a directory name ({r})"))?;
    replay(c, &sha, dest, temp, out, err, h)
}

/// The outcome of one pair: digests and file counts of both sides and the change set, or a closed code with its detail.
struct Done {
    before: (String, usize),
    after: (String, usize),
    changes: Changes,
}

/// A pair failure's code: `limit` stays, anything else takes the stage that failed.
fn staged(stage: &'static str) -> impl Fn(Fail) -> (&'static str, String) {
    move |f| (if f.code == "limit" { "limit" } else { stage }, f.msg)
}

fn run_pair(
    dir: &Path,
    cache: (&Path, &Path),
    want: (&str, &str),
    h: &Hooks,
) -> std::result::Result<Done, (&'static str, String)> {
    let (before, after) = (dir.join("before"), dir.join("after"));
    for d in [dir, &before, &after] {
        fs::create_dir(d).map_err(|e| ("apply", format!("creating {}: {e}", d.display())))?;
    }
    let side = |from: &Path, to: &Path, want: &str, stage: &'static str| {
        let map =
            copy_tree(&scan(from, h).map_err(staged(stage))?, to, h).map_err(staged(stage))?;
        let got = fetch::digest(&map);
        if got != want {
            return Err((
                stage,
                format!("tree digest {got} differs from the listed {want}"),
            ));
        }
        Ok(map)
    };
    let (mb, ma) = (
        side(cache.0, &before, want.0, "before-digest")?,
        side(cache.1, &after, want.1, "after-digest")?,
    );
    let changes = diff(&mb, &ma);
    apply(&before, &after, &changes, h).map_err(staged("apply"))?;
    let (sb, sa) = (
        scan(&before, h).map_err(staged("verify"))?,
        scan(&after, h).map_err(staged("verify"))?,
    );
    verify_digest(&sb, want.1, h).map_err(staged("verify"))?;
    verify_equal(&sb, &sa, h).map_err(staged("verify"))?;
    Ok(Done {
        before: (want.0.to_owned(), mb.len()),
        after: (want.1.to_owned(), ma.len()),
        changes,
    })
}

fn pair_text(k: usize, b: &Pin, a: &Pin, done: &Done) -> String {
    let mut s = format!(
        "pair {k} {} {}\n  before {} files {}\n  after {} files {}\n",
        b.commit, a.commit, done.before.0, done.before.1, done.after.0, done.after.1
    );
    let c = &done.changes;
    let mut lines: Vec<(&String, char)> = c
        .added
        .iter()
        .map(|p| (p, 'A'))
        .chain(c.removed.iter().map(|p| (p, 'D')))
        .chain(c.modified.iter().map(|p| (p, 'M')))
        .collect();
    lines.sort();
    if lines.is_empty() {
        s += "  no change\n";
    } else {
        for (p, code) in lines {
            s += &change_line(code, p);
            s.push('\n');
        }
        s += &format!(
            "  counts added {} removed {} modified {} unchanged {}\n",
            c.added.len(),
            c.removed.len(),
            c.modified.len(),
            c.unchanged
        );
    }
    s + "  verified: before digest, applied, after digest, bytes equal\n"
}

fn replay(
    c: &Corpus,
    list_sha: &str,
    dest: &Path,
    temp: &Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
    h: &Hooks,
) -> Result<()> {
    let id = &c.id;
    let mut pairs = vec![];
    for (b, a) in c.pairs() {
        pairs.push((
            b.ok_or_else(|| anyhow!("{id}: a pair side is not pinned"))?,
            a.ok_or_else(|| anyhow!("{id}: a pair side is not pinned"))?,
        ));
    }
    let mut pins: Vec<Pin> = vec![];
    for p in pairs.iter().flat_map(|(b, a)| [*b, *a]) {
        if !pins.iter().any(|q| q.commit == p.commit) {
            pins.push(p);
        }
    }
    // 1. the chain dest, dest/<id>, then every tree: what exists is a plain directory, what is absent is a refusal;
    // nothing is created, opened or canonicalised before this passes
    let dir = |p: &Pin| dest.join(id).join(p.commit);
    check_ancestors(dest, id, h)?;
    for p in &pins {
        if !present(&dir(p))? {
            bail!(
                "{id}@{0} is not retrieved: run fetch {id} --pin {0}",
                p.commit
            );
        }
        plain_dir(&dir(p), h)?;
    }
    // 2. the scratch parent: a plain directory, a link as scratch parent is refused, not followed
    let meta = fs::symlink_metadata(temp)
        .with_context(|| format!("the scratch directory {} cannot be used", temp.display()))?;
    if let Some(r) = plain_refusal(temp, &meta, h) {
        bail!(
            "the scratch directory {} is not a plain directory ({r})",
            temp.display()
        );
    }
    if !meta.is_dir() {
        bail!(
            "the scratch directory {} is not a plain directory (not a directory)",
            temp.display()
        );
    }
    let scratch =
        fs::canonicalize(temp).with_context(|| format!("canonicalising {}", temp.display()))?;
    // 3. overlap, decided on paths before anything is created
    let mut avoid = vec![
        fs::canonicalize(dest)?,
        fs::canonicalize(std::env::current_dir()?)?,
    ];
    for p in &pins {
        avoid.push(fs::canonicalize(dir(p))?);
    }
    if let Some(x) = avoid.iter().find(|x| within(&scratch, x)) {
        bail!(
            "the scratch directory {} overlaps {}",
            scratch.display(),
            x.display()
        );
    }
    // 4. preflight: every distinct pin's tree from disk; only digests are kept
    for p in &pins {
        let tag = format!("{id}@{}", p.commit);
        let snap = read_tree(&dir(p), h).map_err(|f| anyhow!("{tag}: {}; kept", f.msg))?;
        if snap.digest != p.digest {
            bail!(
                "{tag}: tree digest {} differs from the listed {}; kept",
                snap.digest,
                p.digest
            );
        }
    }
    // 5. the private root: exclusive, revalidated, marked
    let name = (h.next_name)("provemap-replay");
    let root = scratch.join(&name);
    fs::create_dir(&root)
        .with_context(|| format!("creating the private root {}", root.display()))?;
    let marked = check_root(&root, &scratch, &name, h)
        .map_err(|f| anyhow!("{}", f.msg))
        .and_then(|()| {
            let mut m =
                File::create_new(root.join(".owner")).context("writing the owner marker")?;
            m.write_all(name.as_bytes())
                .context("writing the owner marker")
        });
    if let Err(e) = marked {
        return Err(match fs::remove_dir(&root) {
            Ok(()) => e,
            Err(r) => anyhow!(
                "{e:#}; the empty root {} could not be removed: {r}",
                root.display()
            ),
        });
    }
    let mut write_failed = false;
    fn say(out: &mut dyn Write, failed: &mut bool, text: &str) {
        *failed |= out
            .write_all(text.as_bytes())
            .and_then(|()| out.flush())
            .is_err();
    }
    say(
        out,
        &mut write_failed,
        &format!(
            "history-replay {id}\nlist-sha256 {list_sha}\nplatform {}-{}\n",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );
    let (mut codes, mut failed, mut no_change) = (Vec::<&'static str>::new(), 0usize, 0usize);
    fn note(codes: &mut Vec<&'static str>, code: &'static str) {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    for (k0, (b, a)) in pairs.iter().enumerate() {
        let k = k0 + 1;
        let kdir = root.join(k.to_string());
        let mut text = String::new();
        let done = run_pair(&kdir, (&dir(b), &dir(a)), (b.digest, a.digest), h);
        match done {
            Ok(done) => {
                if (h.after_pair)(k, &root).is_break() {
                    bail!("interrupted after pair {k}; {} is kept", root.display());
                }
                match remove_tree(&kdir, h) {
                    Ok(()) => {
                        no_change += usize::from(
                            done.changes.added.len()
                                + done.changes.removed.len()
                                + done.changes.modified.len()
                                == 0,
                        );
                        text = pair_text(k, b, a, &done);
                    }
                    Err(f) => {
                        failed += 1;
                        note(&mut codes, "cleanup");
                        text = format!(
                            "pair {k} {} {}\npair {k} FAILED cleanup\n",
                            b.commit, a.commit
                        );
                        let _ = writeln!(err, "pair {k}: {}; kept {}", f.msg, kdir.display());
                    }
                }
            }
            Err((code, detail)) => {
                failed += 1;
                note(&mut codes, code);
                text += &format!(
                    "pair {k} {} {}\npair {k} FAILED {code}\n",
                    b.commit, a.commit
                );
                let _ = writeln!(err, "pair {k}: {detail}; kept {}", kdir.display());
            }
        }
        say(out, &mut write_failed, &text);
    }
    // end of run: the cache is as it was, the root is ours and is removed only when everything succeeded
    for p in &pins {
        let same = read_tree(&dir(p), h).is_ok_and(|s| s.digest == p.digest);
        if !same {
            note(&mut codes, "cache-changed");
            let _ = writeln!(
                err,
                "{id}@{}: the cache tree changed during the run; kept",
                p.commit
            );
        }
    }
    // an earlier write failure keeps the root, like any other failure: it is handled before the success cleanup
    if write_failed {
        note(&mut codes, "write");
    }
    if codes.is_empty() {
        let owner = fs::read_to_string(root.join(".owner")).ok();
        let removed = match owner {
            Some(o) if o == name => remove_tree(&root, h).map_err(|f| f.msg),
            _ => Err("the owner marker changed".to_owned()),
        };
        if let Err(why) = removed {
            note(&mut codes, "cleanup");
            let _ = writeln!(err, "{why}; kept {}", root.display());
        }
    } else {
        let _ = writeln!(err, "the private root {} is kept", root.display());
    }
    if codes.is_empty() {
        say(
            out,
            &mut write_failed,
            &format!("result ok pairs {} no-change {no_change}\n", pairs.len()),
        );
        // the root is already gone and bytes already written cannot be taken back: the exit status is the only report
        if write_failed {
            bail!(
                "write: the result line or the final flush of history-replay {id} failed; the output may be incomplete"
            );
        }
        return Ok(());
    }
    let list = codes.join(",");
    say(
        out,
        &mut write_failed,
        &format!(
            "result FAILED pairs {} failed {failed} codes {list}\n",
            pairs.len()
        ),
    );
    bail!(
        "history-replay {id}: {failed} of {} pairs failed; codes {list}",
        pairs.len()
    )
}

#[cfg(test)]
mod tests;
