//! History retrieval and pair replay (docs/development.md, "Corpora and oracles"): `fetch <ID> --pin <COMMIT>` and
//! `history-replay <ID>`. Stub: the API the tests of this slice are written against; behaviour follows.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::fetch::{LIMITS, Limits};

/// A failure with a closed code (`limit`, `empty-tree`, `empty-dir`, `before-digest`, ...) and its detail.
#[derive(Debug)]
pub struct Fail {
    pub code: &'static str,
    pub msg: String,
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Fail {}

pub type Res<T> = std::result::Result<T, Fail>;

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
            open: Box::new(|p| Ok(Box::new(fs::File::open(p)?))),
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
    Ok(dest.join(id).join(commit))
}

/// Charges every byte read from a tree against the bounds: bytes of the current file, bytes of the tree, files.
pub struct Budget {
    pub(crate) limits: Limits,
    pub(crate) files: usize,
    pub(crate) total: u64,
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
}

/// One pass: `src` is read through the budget, the bytes read are hashed and written to `dst`.
pub fn copy_hashed(_src: impl Read, _dst: impl Write, _budget: &mut Budget) -> Res<blake3::Hash> {
    Ok(blake3::hash(b""))
}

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

pub fn scan(dir: &Path, _h: &Hooks) -> Res<Scanned> {
    Ok(Scanned {
        root: dir.to_path_buf(),
        files: vec![],
    })
}

pub fn hash_files(_s: &Scanned, _h: &Hooks) -> Res<BTreeMap<String, blake3::Hash>> {
    Ok(BTreeMap::new())
}

pub fn read_tree(dir: &Path, h: &Hooks) -> Res<Snap> {
    let scanned = scan(dir, h)?;
    let hashes = hash_files(&scanned, h)?;
    Ok(Snap {
        scanned,
        hashes,
        digest: String::new(),
    })
}

/// Materialises `from` below `to` (an existing empty directory) with plain attributes, hashing the bytes written.
pub fn copy_tree(_from: &Scanned, _to: &Path, _h: &Hooks) -> Res<BTreeMap<String, blake3::Hash>> {
    Ok(BTreeMap::new())
}

pub fn verify_digest(_s: &Scanned, _want: &str, _h: &Hooks) -> Res<()> {
    Ok(())
}

pub fn verify_equal(_a: &Scanned, _b: &Scanned, _h: &Hooks) -> Res<()> {
    Ok(())
}

/// Removes a directory this run created, after confirming it is a plain directory.
pub fn remove_tree(_path: &Path, _h: &Hooks) -> Res<()> {
    Ok(())
}

/// What differs between two trees by exact path: `modified⟧ is a path in both whose file hashes differ.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
    pub unchanged: usize,
}

pub fn diff(
    _before: &BTreeMap<String, blake3::Hash>,
    _after: &BTreeMap<String, blake3::Hash>,
) -> Changes {
    Changes::default()
}

/// A pair of paths that differ only in letter case, if any (the case folding of the confined module).
pub fn fold_clash(_rels: &[String]) -> Option<(String, String)> {
    None
}

/// The stdout line of one changed path: two spaces, the code, the path escaped to ASCII.
pub fn change_line(_code: char, _rel: &str) -> String {
    String::new()
}

/// Revalidates a root this run just created: its canonical form must be `parent⟧ joined with `name⟧ and a plain directory.
pub fn check_root(_root: &Path, _parent: &Path, _name: &str, _h: &Hooks) -> Res<()> {
    Ok(())
}

/// `history-replay <ID>`: every pair of a development corpus, in list order, on private copies of its retrieved trees.
pub fn history_replay_cmd(
    _id: &str,
    _corpora: &Path,
    _dest: &Path,
    _temp: &Path,
    _out: &mut dyn Write,
    _err: &mut dyn Write,
    _h: &Hooks,
) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests;
