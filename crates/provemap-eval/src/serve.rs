//! A private copy of a pinned tree and a `provemap serve` on it, spoken to as an MCP client over stdio.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

/// The longest a build, or any one reply, may take before the run gives up.
pub const READY: Duration = Duration::from_secs(1200);

/// The exit of `child`, which is killed when it runs past `limit`.
pub fn wait_within(child: &mut Child, limit: Duration) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() > limit {
            child.kill()?;
            child.wait()?;
            bail!("still running after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What `command` writes, which is killed when it runs past `limit`. It writes to the file `to`, so that nothing it
/// says can block it before it ends.
fn output_within(command: &mut Command, limit: Duration, to: &Path) -> Result<Vec<u8>> {
    let out = std::fs::File::create(to).with_context(|| format!("creating {}", to.display()))?;
    let mut child = command.stdout(out).stderr(Stdio::null()).spawn()?;
    wait_within(&mut child, limit)?;
    Ok(std::fs::read(to)?)
}

/// The next line of a reply, waited for no longer than `limit`.
fn next_line(lines: &Receiver<std::io::Result<String>>, limit: Duration) -> Result<String> {
    match lines.recv_timeout(limit) {
        Ok(line) => Ok(line?),
        Err(RecvTimeoutError::Timeout) => bail!("no reply after {limit:?}"),
        Err(RecvTimeoutError::Disconnected) => bail!("provemap serve ended"),
    }
}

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

/// Clones `repo` (a local git repository) into `dir` and checks `commit` out. Nothing of the tree is run. What git
/// writes is shown, or with `quiet` only given in the error.
pub fn checkout(repo: &Path, commit: &str, dir: &Path, quiet: bool) -> Result<()> {
    let repo = std::path::absolute(repo)?;
    let git = |args: &[&std::ffi::OsStr]| -> Result<()> {
        let mut command = Command::new("git");
        command
            .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf"])
            .args(args)
            .env("GIT_LFS_SKIP_SMUDGE", "1");
        let (status, said) = if quiet {
            let out = command.output().context("running git")?;
            (
                out.status,
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        } else {
            (command.status().context("running git")?, String::new())
        };
        ensure!(
            status.success(),
            "git failed for {}: {status}{}{said}",
            repo.display(),
            if said.is_empty() { "" } else { "\n" }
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
    lines: Receiver<std::io::Result<String>>,
    next: u64,
    /// The binary, its tree and its state, for `status`, which only the command line answers.
    bin: PathBuf,
    root: PathBuf,
    state: PathBuf,
}

impl Session {
    /// The server writes its stderr to the file `log`, or where this process writes its own.
    pub fn start(bin: &Path, root: &Path, state: &Path, log: Option<&Path>) -> Result<Session> {
        let mut command = provemap(bin, state);
        if let Some(log) = log {
            let file = std::fs::File::create(log)
                .with_context(|| format!("creating {}", log.display()))?;
            command.stderr(file);
        }
        let mut child = command
            .args(["serve", "--root"])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", bin.display()))?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("no stdout")?);
        // A thread of its own, so that a reply can be waited for with a deadline.
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in stdout.lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut s = Session {
            child,
            stdin,
            lines,
            next: 0,
            bin: bin.to_owned(),
            root: root.to_owned(),
            state: state.to_owned(),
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
        let start = Instant::now();
        loop {
            let line = next_line(&self.lines, READY.saturating_sub(start.elapsed()))?;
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
        std::fs::create_dir_all(&self.state)?;
        loop {
            // Until the server has made the database the command fails and prints nothing.
            let out = output_within(
                provemap(&self.bin, &self.state)
                    .args(["status", "--root"])
                    .arg(&self.root),
                READY.saturating_sub(start.elapsed()),
                &self.state.join("status.json"),
            )?;
            let s: Value = serde_json::from_slice(&out).unwrap_or_default();
            if s["index_state"] == "ready"
                && s["discovery_pending"] == false
                && s["pending"]["count"] == 0
            {
                return Ok(());
            }
            ensure!(
                self.child.try_wait()?.is_none(),
                "provemap serve ended before it was ready"
            );
            ensure!(start.elapsed() < READY, "not ready after {READY:?}: {s}");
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

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::{next_line, output_within, wait_within};

    #[test]
    fn a_run_past_its_deadline_is_killed() {
        // Waits for input that never comes.
        let mut child = Command::new("git")
            .args(["hash-object", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let held = child.stdin.take();
        let out = wait_within(&mut child, Duration::from_millis(200));
        assert!(out.is_err_and(|e| e.to_string().starts_with("still running")));
        assert!(child.try_wait().unwrap().is_some());
        drop(held);
    }

    #[test]
    fn a_command_read_for_its_output_has_a_deadline_too() {
        let dir = super::Scratch::new("test-output-within").unwrap();
        let to = dir.0.join("out");
        let mut hangs = Command::new("git");
        hangs.args(["hash-object", "--stdin"]).stdin(Stdio::piped());
        let out = output_within(&mut hangs, Duration::from_millis(200), &to);
        assert!(out.is_err_and(|e| e.to_string().starts_with("still running")));
        let mut answers = Command::new("git");
        answers.arg("--version");
        let out = output_within(&mut answers, Duration::from_secs(60), &to).unwrap();
        assert!(out.starts_with(b"git version"), "{out:?}");
    }

    #[test]
    fn a_reply_that_never_comes_is_an_error() {
        let (tx, rx) = channel();
        assert!(next_line(&rx, Duration::from_millis(50)).is_err());
        tx.send(Ok("x".to_owned())).unwrap();
        assert_eq!(next_line(&rx, Duration::from_secs(1)).unwrap(), "x");
    }
}
