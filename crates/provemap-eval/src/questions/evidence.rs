//! The file of `--detail`: what it takes to score each unseen question again, a JSON record a line, added as the run
//! goes and never rewritten (eval/questions/README.md). And the guard that keeps a panic from quoting one.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;
use std::sync::Once;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, a panic of this thread on a private file says only that it happened: its message can quote the
/// file or a reply to it. Every other panic is told as usual.
pub struct Private(bool);

impl Private {
    pub fn enter(private: bool) -> Private {
        static HOOK: Once = Once::new();
        HOOK.call_once(|| {
            let usual = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if QUIET.get() {
                    eprintln!("the runner panicked on an unseen question or its file");
                } else {
                    usual(info);
                }
            }));
        });
        Private(QUIET.replace(QUIET.get() || private))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        QUIET.set(self.0);
    }
}

pub struct Evidence(pub(super) File);

fn sha256(path: std::io::Result<std::path::PathBuf>) -> String {
    match path.and_then(std::fs::read) {
        Ok(bytes) => Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        Err(e) => format!("unknown: {e}"),
    }
}

impl Evidence {
    /// A file that was not there, outside the work tree of the suite. Its folder is checked before anything is made.
    /// Whether it is the record only the system can say once both are there: such a file is left, empty, as nothing is
    /// deleted by its path. No error names a path, which can hold the name of a private file. Paths are compared as the
    /// system names them, which sees through case, `..`, `\\?\` and links.
    pub fn create(path: &Path, suite: &Path, record: Option<&Path>) -> Result<Evidence> {
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.unwrap_or(Path::new(".")).canonicalize();
        let folder = folder.context("the folder of --detail could not be resolved")?;
        let suite = suite
            .canonicalize()
            .context("--suite could not be resolved")?;
        for dir in suite.ancestors() {
            if dir.join(".git").try_exists().context("looking for .git")? {
                ensure!(
                    !folder.starts_with(dir),
                    "--detail must lie outside the work tree of the question suite"
                );
                break;
            }
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .context("--detail must be a new file")?;
        match record.map(Path::canonicalize) {
            Some(Ok(record)) => {
                let made = path
                    .canonicalize()
                    .context("--detail could not be resolved")?;
                ensure!(record != made, "--detail and --record name the same file");
            }
            Some(Err(e)) if e.kind() != ErrorKind::NotFound => {
                return Err(e).context("--record could not be resolved");
            }
            _ => {}
        }
        Ok(Evidence(file))
    }

    /// The first record: what asks and what is asked. `sources` is what a record of marks is bound to.
    pub fn start(&self, bin: &Path, sources: Result<String>) -> Result<()> {
        self.add(&json!({
            "record": "start",
            "product_sha256": sha256(Ok(bin.to_owned())),
            "scorer_sha256": sha256(std::env::current_exe()),
            "commits": "the runner cannot tell which commit either executable was built from; `sources` is the state of \
                        the work tree it ran in",
            "sources": sources.unwrap_or_else(|e| format!("unknown: {e:#}")),
        }))
    }

    pub fn add(&self, record: &Value) -> Result<()> {
        // a test's disk that has no room left for the mark
        #[cfg(test)]
        ensure!(
            record["record"] != "complete" || std::env::var_os("PROVEMAP_EVAL_TEST_FULL").is_none(),
            "the --detail file could not be written"
        );
        (&self.0)
            .write_all(format!("{record}\n").as_bytes())
            .context("the --detail file could not be written")
    }
}
