//! A private copy of a pinned tree and a `provemap serve` on it, spoken to as an MCP client over stdio.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

/// The longest a build may take before the run gives up.
const READY: Duration = Duration::from_secs(1200);

/// A directory of this run, removed with what is in it.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Result<Scratch> {
        let dir = std::env::temp_dir().join(format!("provemap-eval-{}-{name}", std::process::id()));
        std::fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("left {}: {e}", self.0.display());
        }
    }
}

/// Clones `repo` (a local git repository) into `dir` and checks `commit` out. Nothing of the tree is run.
pub fn checkout(repo: &Path, commit: &str, dir: &Path) -> Result<()> {
    let repo = std::path::absolute(repo)?;
    let git = |args: &[&std::ffi::OsStr]| -> Result<()> {
        let status = Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf"])
            .args(args)
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .status()
            .context("running git")?;
        ensure!(
            status.success(),
            "git failed for {}: {status}",
            repo.display()
        );
        Ok(())
    };
    git(&[
        "clone".as_ref(),
        "--quiet".as_ref(),
        "--no-checkout".as_ref(),
        repo.as_os_str(),
        dir.as_os_str(),
    ])?;
    git(&[
        "-C".as_ref(),
        dir.as_os_str(),
        "checkout".as_ref(),
        "--quiet".as_ref(),
        "--detach".as_ref(),
        commit.as_ref(),
    ])
}

/// The product binary with its settings and data below `state`, away from the user's own.
pub fn provemap(bin: &Path, state: &Path) -> Command {
    let mut c = Command::new(bin);
    c.env("PROVEMAP_HOME", state.join("home"))
        .env("LOCALAPPDATA", state.join("local"));
    c
}

pub struct Session {
    pub child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Session {
    pub fn start(bin: &Path, root: &Path, state: &Path) -> Result<Session> {
        let mut child = provemap(bin, state)
            .args(["serve", "--root"])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", bin.display()))?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("no stdout")?);
        let mut s = Session {
            child,
            stdin,
            stdout,
            next: 0,
        };
        s.request(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
                   "clientInfo":{"name":"provemap-eval","version":env!("CARGO_PKG_VERSION")}}),
        )?;
        s.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(s)
    }

    fn send(&mut self, message: Value) -> Result<()> {
        writeln!(self.stdin, "{message}")?;
        self.stdin.flush()?;
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let mut line = String::new();
        loop {
            line.clear();
            ensure!(
                self.stdout.read_line(&mut line)? > 0,
                "provemap serve ended"
            );
            let mut reply: Value = serde_json::from_str(&line)?;
            if reply["id"] == id {
                if let Some(e) = reply.get("error") {
                    bail!("{method}: {e}");
                }
                return Ok(reply["result"].take());
            }
        }
    }

    /// The text of a tool's answer, and whether the tool refused.
    pub fn call(&mut self, tool: &str, args: &Value) -> Result<(String, bool)> {
        let result = self.request("tools/call", json!({"name":tool,"arguments":args}))?;
        let text = result["content"][0]["text"]
            .as_str()
            .context("an answer without text")?
            .to_owned();
        Ok((text, result["isError"] == true))
    }

    /// Waits until the first build is finished and nothing is pending.
    pub fn ready(&mut self) -> Result<()> {
        let start = Instant::now();
        loop {
            let (text, _) = self.call("status", &json!({}))?;
            let s: Value = serde_json::from_str(&text).unwrap_or_default();
            if s["index_state"] == "ready"
                && s["discovery_pending"] == false
                && s["pending"]["count"] == 0
            {
                return Ok(());
            }
            ensure!(start.elapsed() < READY, "not ready after {READY:?}: {text}");
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
