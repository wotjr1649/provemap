//! Shared by the integration tests that need a fixture directory. This is an ordinary module of those test crates (Cargo
//! discovers only `tests/*.rs` and `tests/*/main.rs` as test targets), not a target of its own.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Creates a new directory below `base` named `<prefix>-<pid>-<nanos>-<n>`. A name that already exists (a root some
/// process left behind, perhaps one whose process id was reused) is skipped and never touched; any other error is a
/// setup failure. The directory is the caller's to delete.
pub fn new_root(base: &Path, prefix: &str) -> PathBuf {
    fs::create_dir_all(base).expect("setup: the base of the fixture directories");
    for _ in 0..64 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = base.join(format!(
            "{prefix}-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&root) {
            Ok(()) => return root,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!(
                "setup: creating the fixture directory {}: {e}",
                root.display()
            ),
        }
    }
    panic!("setup: no unused fixture name after 64 attempts");
}
