//! Fixtures for the git index tests: an index writer (any version, any malformed shape the tests need) and the git
//! command line with an isolated configuration. Shared by tests/git_index.rs and tests/in_repository.rs.
#![allow(dead_code)]

use provemap_engine::git_index::sha1;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const REGULAR: u32 = 0o100644;
pub const SYMLINK: u32 = 0o120000;
pub const GITLINK: u32 = 0o160000;

/// One index entry as the tests write it.
#[derive(Clone, Debug)]
pub struct E {
    pub name: Vec<u8>,
    pub stage: u8,
    pub mode: u32,
    /// Extended flags (version 3 and 4); setting it sets the extended bit.
    pub ext: Option<u16>,
    pub assume_valid: bool,
    /// Overrides the 12-bit name length field.
    pub len_field: Option<u16>,
}

impl E {
    pub fn new(name: impl AsRef<[u8]>) -> E {
        E {
            name: name.as_ref().to_vec(),
            stage: 0,
            mode: REGULAR,
            ext: None,
            assume_valid: false,
            len_field: None,
        }
    }
    pub fn stage(mut self, s: u8) -> E {
        self.stage = s;
        self
    }
    pub fn mode(mut self, m: u32) -> E {
        self.mode = m;
        self
    }
    pub fn ext(mut self, x: u16) -> E {
        self.ext = Some(x);
        self
    }
    pub fn len_field(mut self, l: u16) -> E {
        self.len_field = Some(l);
        self
    }
}

pub fn varint(mut v: u64) -> Vec<u8> {
    let mut buf = vec![(v & 127) as u8];
    v >>= 7;
    while v != 0 {
        v -= 1;
        buf.push(128 | (v & 127) as u8);
        v >>= 7;
    }
    buf.reverse();
    buf
}

/// Offset of the first entry in a body, of its mode and of its flags.
pub const FIRST: usize = 12;
pub const MODE_AT: usize = FIRST + 24;
pub const FLAGS_AT: usize = FIRST + 60;

pub fn encode(version: u32, prev: &[u8], e: &E, out: &mut Vec<u8>) {
    let start = out.len();
    out.extend([0u8; 24]);
    out.extend(e.mode.to_be_bytes());
    out.extend([0u8; 12]);
    out.extend([0xab; 20]);
    let field = e.len_field.unwrap_or(e.name.len().min(0xFFF) as u16);
    let mut flags = (field & 0xFFF) | (u16::from(e.stage) << 12);
    if e.assume_valid {
        flags |= 0x8000;
    }
    if e.ext.is_some() {
        flags |= 0x4000;
    }
    out.extend(flags.to_be_bytes());
    if let Some(x) = e.ext {
        out.extend(x.to_be_bytes());
    }
    if version == 4 {
        let common = prev.iter().zip(&e.name).take_while(|(a, b)| a == b).count();
        out.extend(varint((prev.len() - common) as u64));
        out.extend(&e.name[common..]);
        out.push(0);
    } else {
        out.extend(&e.name);
        let n = out.len() - start;
        out.resize(start + ((n + 8) & !7), 0);
    }
}

/// An index without its checksum.
pub fn body(version: u32, entries: &[E], exts: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = b"DIRC".to_vec();
    out.extend(version.to_be_bytes());
    out.extend((entries.len() as u32).to_be_bytes());
    let mut prev: Vec<u8> = Vec::new();
    for e in entries {
        encode(version, &prev, e, &mut out);
        prev = e.name.clone();
    }
    for (sig, payload) in exts {
        out.extend(*sig);
        out.extend((payload.len() as u32).to_be_bytes());
        out.extend(payload);
    }
    out
}

/// A version 4 index built from edits, so that names of megabytes never exist in the test: the first entry is `first`,
/// every next one strips `strip` bytes of the name before it and appends `suffix`. Names must be in order.
pub fn v4_edits(first: &[u8], edits: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"DIRC".to_vec();
    out.extend(4u32.to_be_bytes());
    out.extend((edits.len() as u32 + 1).to_be_bytes());
    let mut len = first.len();
    let entry = |strip: usize, suffix: &[u8], len: usize, out: &mut Vec<u8>| {
        out.extend([0u8; 24]);
        out.extend(REGULAR.to_be_bytes());
        out.extend([0u8; 12]);
        out.extend([0xab; 20]);
        out.extend((len.min(0xFFF) as u16).to_be_bytes());
        out.extend(varint(strip as u64));
        out.extend(suffix);
        out.push(0);
    };
    entry(0, first, len, &mut out);
    for (strip, suffix) in edits {
        len = len - strip + suffix.len();
        entry(*strip, suffix, len, &mut out);
    }
    seal(out)
}

/// Appends the SHA-1 trailer.
pub fn seal(mut body: Vec<u8>) -> Vec<u8> {
    let sum = sha1(&body);
    body.extend(sum);
    body
}

/// A sealed index of regular files with these names (sorted by the caller).
pub fn index(version: u32, names: &[&str]) -> Vec<u8> {
    let entries: Vec<E> = names.iter().map(E::new).collect();
    seal(body(version, &entries, &[]))
}

/// Runs git in `dir` with no user or system configuration and no inherited repository variables; panics on failure.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_raw(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn git_raw(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.autocrlf=false",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git is installed")
}

/// A fresh directory under the system temporary directory (never inside the checkout, which is itself a repository).
pub fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir()
        .join(format!("provemap-s3c-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A repository with one commit holding these files.
pub fn repo(dir: &Path, files: &[(&str, &str)]) {
    git(dir, &["init", "-q"]);
    for (rel, text) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "one"]);
}
