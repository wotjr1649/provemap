//! Corpus fetcher (docs/development.md, "Corpora and oracles"): the GitHub archive of a pinned commit, stripped and
//! checked against its tree digest. Archive entries are untrusted: only regular files with paths the confined module
//! accepts are written, links are skipped and reported, and nothing in the archive is executed.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use provemap_engine::confine::{check_rel, fold_case};
use tar::EntryType;

/// Limits that stop a hostile archive from filling the disk: bytes per file, bytes in all, entries of any type,
/// directories created, and the length of a path.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) file: u64,
    pub(crate) total: u64,
    pub(crate) entries: usize,
    pub(crate) dirs: usize,
    pub(crate) path: usize,
}

pub(crate) const LIMITS: Limits = Limits {
    file: 64 << 20,
    total: 2 << 30,
    entries: 100_000,
    dirs: 20_000,
    path: 1_024,
};

/// Directory and file names removed at any depth (compared case-insensitively): tool and agent configuration that
/// must not load from a corpus.
const STRIPPED: &[&str] = &[
    ".cargo",
    ".npmrc",
    "nuget.config",
    "agents.md",
    "claude.md",
    ".claude",
    ".codex",
    ".mcp.json",
];
const STRIPPED_PREFIXES: &[&str] = &["rust-toolchain", ".yarnrc", "directory.build."];

/// A fetched tree.
#[derive(Debug)]
pub struct Tree {
    /// BLAKE3 (hex) of the lines `<BLAKE3 hex of the file> <relative path>\n` of every kept regular file, sorted by
    /// path bytes; paths use `/`.
    pub digest: String,
    pub files: usize,
    /// Files removed by the strip rules.
    pub stripped: Vec<String>,
    /// Symbolic and hard links in the archive, not written.
    pub links: Vec<String>,
}

/// `(owner, repository)` of a `https://github.com/<owner>/<repository>` URL.
pub fn owner_repo(url: &str) -> Result<(&str, &str)> {
    let rest = url
        .strip_prefix("https://github.com/")
        .context("only https://github.com/ repositories are fetched")?;
    let (owner, repo) = rest
        .split_once('/')
        .context("expected https://github.com/<owner>/<repository>")?;
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if !ok(owner) || !ok(repo) {
        bail!("unexpected repository URL {url}");
    }
    Ok((owner, repo))
}

/// The repository's names on GitHub: its canonical name (renamed or transferred repositories redirect) and, for a
/// fork, its parent and the root of its fork network, as URLs.
pub fn github_names(repository: &str) -> Result<Vec<String>> {
    let (owner, repo) = owner_repo(repository)?;
    let out = Command::new("gh")
        .args([
            "api",
            &format!("repos/{owner}/{repo}"),
            "--jq",
            ".full_name, .parent.full_name, .source.full_name",
        ])
        .output()
        .context("running gh")?;
    if !out.status.success() {
        bail!(
            "gh api failed for {repository}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(name_urls(&String::from_utf8(out.stdout)?))
}

/// URLs of the `owner/name` lines that `gh --jq` printed (`null` for a repository that is not a fork).
fn name_urls(lines: &str) -> Vec<String> {
    lines
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "null")
        .map(|l| format!("https://github.com/{l}"))
        .collect()
}

/// Fetches `commit` of `repository` into `dir`, or checks the tree already there.
pub fn fetch(repository: &str, commit: &str, dir: &Path) -> Result<Tree> {
    let (owner, repo) = owner_repo(repository)?;
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("{commit} is not a full lowercase commit SHA");
    }
    if dir.exists() {
        return existing(dir);
    }
    let parent = dir.parent().context("destination has no parent")?;
    fs::create_dir_all(parent)?;
    let part = parent.join(format!(".part-{commit}"));
    let archive = parent.join(format!(".part-{commit}.tar.gz"));
    for p in [&part, &archive] {
        if p.is_dir() {
            fs::remove_dir_all(p)?;
        } else if p.exists() {
            fs::remove_file(p)?;
        }
    }
    let status = Command::new("gh")
        .args(["api", &format!("repos/{owner}/{repo}/tarball/{commit}")])
        .stdout(File::create(&archive)?)
        .status()
        .context("running gh")?;
    if !status.success() {
        bail!("gh api failed for {repository}@{commit}: {status}");
    }
    fs::create_dir(&part)?;
    let tree = extract(File::open(&archive)?, &part)?;
    fs::remove_file(&archive)?;
    fs::rename(&part, dir)?;
    Ok(tree)
}

/// Writes the archive's regular files below `dir` (an empty directory), without its top-level directory.
pub fn extract(archive: impl Read, dir: &Path) -> Result<Tree> {
    extract_limited(archive, dir, LIMITS)
}

fn extract_limited(archive: impl Read, dir: &Path, limits: Limits) -> Result<Tree> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut top: Option<String> = None;
    let mut spellings: HashMap<String, String> = HashMap::new();
    let mut files = BTreeMap::new();
    let (mut stripped, mut links) = (vec![], vec![]);
    let (mut total, mut dirs) = (0u64, 0usize);
    for (count, entry) in ar.entries()?.enumerate() {
        if count >= limits.entries {
            bail!("the archive has more than {} entries", limits.entries);
        }
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if matches!(
            kind,
            EntryType::XGlobalHeader | EntryType::XHeader | EntryType::GNULongName
        ) {
            continue;
        }
        let path = entry
            .path()?
            .to_str()
            .context("an archive path is not UTF-8")?
            .to_owned();
        let (first, rel) = path.split_once('/').unwrap_or((&path, ""));
        match &top {
            None => top = Some(first.to_owned()),
            Some(t) if t == first => {}
            Some(_) => bail!("{path} is outside the archive's top directory"),
        }
        let rel = rel.trim_end_matches('/');
        if rel.is_empty() || kind == EntryType::Directory {
            continue;
        }
        if is_stripped(rel) {
            stripped.push(rel.to_owned());
            continue;
        }
        match kind {
            EntryType::Regular | EntryType::Continuous => {}
            EntryType::Symlink | EntryType::Link => {
                links.push(rel.to_owned());
                continue;
            }
            other => bail!("{rel}: unsupported archive entry {other:?}"),
        }
        let parts = check_rel(rel).map_err(|r| anyhow!("{rel}: refused path ({})", r.as_str()))?;
        if rel.len() > limits.path {
            bail!("{rel}: the path is longer than {} bytes", limits.path);
        }
        // every prefix must keep one spelling, or the tree would differ between case-insensitive and other file systems
        for i in 1..=parts.len() {
            let spelled = parts[..i].join("/");
            match spellings.entry(fold_case(&spelled)) {
                Entry::Occupied(known) if *known.get() != spelled => {
                    bail!("{rel}: {spelled} and {} differ only in case", known.get())
                }
                Entry::Occupied(_) => {}
                Entry::Vacant(new) => {
                    new.insert(spelled);
                    if i < parts.len() {
                        dirs += 1;
                        if dirs > limits.dirs {
                            bail!("the archive creates more than {} directories", limits.dirs);
                        }
                    }
                }
            }
        }
        let target = parts.iter().fold(dir.to_path_buf(), |p, c| p.join(c));
        fs::create_dir_all(target.parent().expect("below dir"))?;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .with_context(|| rel.to_owned())?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 64 << 10];
        let mut size = 0u64;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            total += n as u64;
            if size > limits.file || total > limits.total {
                bail!("{rel}: the archive exceeds the size limits");
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }
        files.insert(rel.to_owned(), hasher.finalize());
    }
    Ok(Tree {
        digest: digest(&files),
        files: files.len(),
        stripped,
        links,
    })
}

/// The tree already in `dir`; any entry other than a regular file or directory is an error.
pub(crate) fn existing(dir: &Path) -> Result<Tree> {
    fn walk(dir: &Path, rel: &str, files: &mut BTreeMap<String, blake3::Hash>) -> Result<()> {
        for e in fs::read_dir(dir)? {
            let e = e?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| anyhow!("a name below {rel:?} is not UTF-8"))?;
            let r = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let t = e.file_type()?;
            if t.is_dir() {
                walk(&e.path(), &r, files)?;
            } else if t.is_file() {
                let mut h = blake3::Hasher::new();
                h.update_reader(File::open(e.path())?)?;
                files.insert(r, h.finalize());
            } else {
                bail!("{r} is neither a file nor a directory");
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    walk(dir, "", &mut files)?;
    Ok(Tree {
        digest: digest(&files),
        files: files.len(),
        stripped: vec![],
        links: vec![],
    })
}

pub(crate) fn digest(files: &BTreeMap<String, blake3::Hash>) -> String {
    let mut h = blake3::Hasher::new();
    for (path, hash) in files {
        h.update(hash.to_hex().as_bytes());
        h.update(b" ");
        h.update(path.as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

fn is_stripped(rel: &str) -> bool {
    rel.split('/').map(str::to_ascii_lowercase).any(|c| {
        STRIPPED.contains(&c.as_str()) || STRIPPED_PREFIXES.iter().any(|p| c.starts_with(p))
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn archive(entries: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (path, kind, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            if *kind == EntryType::Symlink {
                h.set_link_name("target").unwrap();
            }
            // set_path refuses `..`, so hostile names are written into the header bytes directly
            let name = &mut h.as_old_mut().name;
            name.fill(0);
            name[..path.len()].copy_from_slice(path.as_bytes());
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    /// A scratch directory, deleted when dropped.
    /// A scratch directory deleted on drop, also when a test fails.
    pub struct Tmp(pub std::path::PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("provemap-eval-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    const F: EntryType = EntryType::Regular;

    #[test]
    fn extraction_strips_config_skips_links_and_digests_by_path() {
        let entries: &[(&str, EntryType, &[u8])] = &[
            ("o-r-1/", EntryType::Directory, b""),
            ("o-r-1/Cargo.toml", F, b"[package]\n"),
            ("o-r-1/src/lib.rs", F, b"pub fn f() {}\n"),
            ("o-r-1/.cargo/config.toml", F, b"x"),
            ("o-r-1/sub/Rust-Toolchain.toml", F, b"x"),
            ("o-r-1/sub/NuGet.Config", F, b"x"),
            ("o-r-1/docs/AGENTS.md", F, b"x"),
            ("o-r-1/.Claude/settings.json", F, b"x"),
            ("o-r-1/link", EntryType::Symlink, b""),
        ];
        let d = tmp("strip");
        let t = extract(&archive(entries)[..], &d.0).unwrap();
        assert_eq!(t.files, 2);
        assert_eq!(t.links, ["link"]);
        assert_eq!(
            t.stripped,
            [
                ".cargo/config.toml",
                "sub/Rust-Toolchain.toml",
                "sub/NuGet.Config",
                "docs/AGENTS.md",
                ".Claude/settings.json"
            ]
        );
        assert_eq!(
            fs::read(d.0.join("src").join("lib.rs")).unwrap(),
            b"pub fn f() {}\n"
        );
        assert!(!d.0.join(".cargo").exists() && !d.0.join("link").exists());
        // the digest depends on paths and contents, not on the archive's order, and an existing tree gives the same
        let reordered = [entries[2], entries[1]];
        let d2 = tmp("strip2");
        assert_eq!(
            extract(&archive(&reordered)[..], &d2.0).unwrap().digest,
            t.digest
        );
        assert_eq!(existing(&d.0).unwrap().digest, t.digest);
        let changed = [entries[1], ("o-r-1/src/lib.rs", F, b"pub fn g() {}\n")];
        assert_ne!(
            extract(&archive(&changed)[..], &tmp("strip3").0)
                .unwrap()
                .digest,
            t.digest
        );
    }

    #[test]
    fn hostile_paths_are_refused() {
        for bad in [
            "o-r-1/../x.rs",
            "o-r-1/src/con.rs",
            "o-r-1/a.rs:stream",
            "o-r-1/dir./a.rs",
            "other/a.rs",
        ] {
            let a = archive(&[("o-r-1/ok.rs", F, b"x"), (bad, F, b"x")]);
            assert!(
                extract(&a[..], &tmp("bad").0).is_err(),
                "{bad} was accepted"
            );
        }
        let a = archive(&[("o-r-1/Src/a.rs", F, b"x"), ("o-r-1/src/b.rs", F, b"x")]);
        let e = extract(&a[..], &tmp("case").0).unwrap_err().to_string();
        assert!(e.contains("differ only in case"), "{e}");
    }

    #[test]
    fn limits_stop_large_archives() {
        let small = Limits {
            file: 4,
            total: 6,
            entries: 3,
            dirs: 1,
            path: 12,
        };
        let ok = archive(&[("o-r-1/a", F, b"1234"), ("o-r-1/b", F, b"12")]);
        assert!(extract_limited(&ok[..], &tmp("lim").0, small).is_ok());
        for (bad, why) in [
            (archive(&[("o-r-1/a", F, b"12345")]), "size"),
            (archive(&[("o-r-1/a/b/c", F, b"")]), "directories"),
            (
                archive(&[("o-r-1/a/b", F, b""), ("o-r-1/c/d", F, b"")]),
                "directories",
            ),
            (archive(&[("o-r-1/abcdefghijklm", F, b"")]), "longer"),
            (
                archive(&[("o-r-1/a", F, b"1234"), ("o-r-1/b", F, b"123")]),
                "size",
            ),
            // entries of every type count, skipped ones included
            (
                archive(&[
                    ("o-r-1/", EntryType::Directory, b""),
                    ("o-r-1/a", F, b""),
                    ("o-r-1/l", EntryType::Symlink, b""),
                    ("o-r-1/b", F, b""),
                ]),
                "entries",
            ),
        ] {
            let e = extract_limited(&bad[..], &tmp("lim").0, small)
                .unwrap_err()
                .to_string();
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn a_fork_reports_its_parent_and_source() {
        assert_eq!(
            name_urls("me/fork\nmid/fork\nroot/repo\n"),
            [
                "https://github.com/me/fork",
                "https://github.com/mid/fork",
                "https://github.com/root/repo"
            ]
        );
        assert_eq!(name_urls("o/r\nnull\nnull\n"), ["https://github.com/o/r"]);
    }

    #[test]
    fn repository_urls_are_checked() {
        assert_eq!(
            owner_repo("https://github.com/o-1/r.rs").unwrap(),
            ("o-1", "r.rs")
        );
        for bad in [
            "http://github.com/o/r",
            "https://github.com/o",
            "https://github.com/o/r/x",
            "https://github.com/o/..",
            "https://example.com/o/r",
        ] {
            assert!(owner_repo(bad).is_err(), "{bad}");
        }
    }
}
