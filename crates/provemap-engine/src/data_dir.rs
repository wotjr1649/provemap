//! Where a root's graph lives and who may write it (docs/architecture.md §2).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// The schema of graph.db; part of the engine id.
pub const SCHEMA_VERSION: u32 = 1;

/// Every component whose output the graph stores, with its version. Bump a version whenever its output changes, so
/// builds that store different graphs use different directories.
pub const COMPONENTS: &[(&str, u32)] = &[("schema", SCHEMA_VERSION)];

fn short_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex()[..16].to_string()
}

/// First 16 hex digits of BLAKE3 over the schema and every extractor and resolver version.
pub fn engine_id(components: &[(&str, u32)]) -> String {
    short_hash(
        &components
            .iter()
            .map(|(name, version)| format!("{name}={version}\n"))
            .collect::<String>(),
    )
}

/// First 16 hex digits of BLAKE3 over the canonical root path, case-folded on Windows.
/// The caller passes the root as root resolution canonicalised it.
pub fn repo_id(canonical_root: &str) -> String {
    if cfg!(windows) {
        // One-to-one simple upper-casing, like NTFS's case table (no "ß" → "SS" expansion).
        let folded: String = canonical_root
            .chars()
            .map(|c| {
                let mut upper = c.to_uppercase();
                match (upper.next(), upper.next()) {
                    (Some(u), None) => u,
                    _ => c,
                }
            })
            .collect();
        short_hash(&folded)
    } else {
        short_hash(canonical_root)
    }
}

/// `<base>\provemap\repos\<repo-id>\<engine-id>`; `base` is %LOCALAPPDATA% in production.
pub fn data_dir(base: &Path, canonical_root: &str, engine_id: &str) -> PathBuf {
    base.join("provemap")
        .join("repos")
        .join(repo_id(canonical_root))
        .join(engine_id)
}

/// %LOCALAPPDATA%.
pub fn default_base() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))
}

/// The writer lease: an exclusive OS lock on `writer.lock`, released when the process exits.
#[derive(Debug)]
pub struct Lease {
    _file: File,
}

impl Lease {
    /// Takes the lease, or returns `None` while another process or handle holds it.
    pub fn try_acquire(dir: &Path) -> io::Result<Option<Lease>> {
        fs::create_dir_all(dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("writer.lock"))?;
        match fs4::FileExt::try_lock(&file) {
            Ok(()) => Ok(Some(Lease { _file: file })),
            Err(fs4::TryLockError::WouldBlock) => Ok(None),
            Err(fs4::TryLockError::Error(e)) => Err(e),
        }
    }
}
