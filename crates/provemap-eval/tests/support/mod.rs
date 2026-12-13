//! Shared by the integration tests that need a fixture directory. This is an ordinary module of those test crates (Cargo
//! discovers only `tests/*.rs` and `tests/*/main.rs` as test targets), not a target of its own.
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

static CLAIM: Mutex<()> = Mutex::new(());

/// Held by a fixture constructor from its first line to its end, so that no other thread of the process looks up or
/// creates a root between a look-up and the exclusive creation; a test that plants leftovers holds it while it does.
pub fn claim_lock() -> MutexGuard<'static, ()> {
    CLAIM.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many names (the candidate and `-1` to `-63` after it) are tried before the setup gives up.
const TRIES: u32 = 64;

/// The first of `candidate`, `candidate-1`, `candidate-2`, ... that does not exist. The look-up is read-only and never
/// follows a link; a path that exists (a root an earlier process left behind, perhaps one whose process id was reused)
/// is skipped and never touched; any error but "not found" and an exhausted search are setup failures. The caller still
/// creates the directory exclusively, so a name taken in between fails loudly.
pub fn unused(candidate: PathBuf) -> PathBuf {
    for k in 0..TRIES {
        let mut name = candidate.clone().into_os_string();
        if k > 0 {
            name.push(format!("-{k}"));
        }
        let path = PathBuf::from(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return path,
            Ok(_) => {}
            Err(e) => panic!("setup: cannot look up {}: {e}", path.display()),
        }
    }
    panic!(
        "setup: no unused name after {TRIES} tries from {}",
        candidate.display()
    );
}
