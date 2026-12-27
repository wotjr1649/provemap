//! The file of `--detail`: what it takes to score each unseen question again, a JSON record a line, added as the run
//! goes and never rewritten (eval/questions/README.md).

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub struct Evidence(pub(super) File);

/// Refuses the file `path` has just made where it is in the work tree that holds `suite`, or is the record. Both are
/// compared as the system names them, which sees through case, `..`, `\\?\` and links.
fn apart(path: &Path, suite: &Path, record: Option<&Path>) -> Result<()> {
    let real = path.canonicalize()?;
    let suite = suite.canonicalize()?;
    if let Some(tree) = suite.ancestors().find(|d| d.join(".git").exists()) {
        ensure!(
            !real.starts_with(tree),
            "--detail must lie outside the work tree of the question suite"
        );
    }
    let record = record.and_then(|r| r.canonicalize().ok());
    ensure!(
        record != Some(real),
        "--detail and --record name the same file"
    );
    Ok(())
}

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
    /// A file that was not there, outside the work tree of the suite.
    pub fn create(path: &Path, suite: &Path, record: Option<&Path>) -> Result<Evidence> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("--detail {} must be a new file", path.display()))?;
        if let Err(e) = apart(path, suite, record) {
            drop(file);
            std::fs::remove_file(path)?;
            return Err(e);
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
        (&self.0)
            .write_all(format!("{record}\n").as_bytes())
            .context("the --detail file could not be written")
    }
}
