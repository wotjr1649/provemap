//! `questions`: the question suite of change 0003 (spec G1) against a provemap binary, or against recorded answers.

mod score;
mod suite;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde_json::Value;

use crate::serve::{Scratch, Session, checkout};
use score::{PLAIN_CHARS, Score, VIEW_CHARS, Verdict};
pub use suite::Call;
use suite::{Question, Suite};

#[derive(Args)]
pub struct Options {
    /// The question files.
    #[arg(long, default_value = "eval/questions")]
    suite: PathBuf,
    /// Further question files, such as the owner's, kept outside the repository.
    #[arg(long)]
    questions: Vec<PathBuf>,
    /// A local git repository that holds a tree's pinned commit, as `<tree>=<path>`.
    #[arg(long = "repo", value_name = "TREE=PATH")]
    repos: Vec<String>,
    /// The provemap binary to ask.
    #[arg(long, required_unless_present = "answers", conflicts_with = "answers")]
    bin: Option<PathBuf>,
    /// Score the recorded answers of this directory (`ans_<name>.json`) instead of asking.
    #[arg(long)]
    answers: Option<PathBuf>,
    /// Exit with a failure unless the threshold of this step is met. Without it the run is a baseline.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=2))]
    step: Option<u8>,
    /// Write the baseline record here.
    #[arg(long, conflicts_with_all = ["answers", "step"])]
    baseline: Option<PathBuf>,
}

pub fn repositories(given: &[String]) -> Result<HashMap<String, PathBuf>> {
    given
        .iter()
        .map(|r| {
            let (tree, path) = r
                .split_once('=')
                .with_context(|| format!("--repo {r}: expected <tree>=<path>"))?;
            Ok((tree.to_owned(), PathBuf::from(path)))
        })
        .collect()
}

/// The recorded calls of one tree, for the cost profile: what an agent actually asked it.
pub fn recorded_calls(dir: &Path, tree: &str) -> Result<(String, Vec<Call>)> {
    let suite = suite::load(dir, &[])?
        .into_iter()
        .find(|s| s.tree == tree)
        .with_context(|| format!("no question file for {tree}"))?;
    let calls = suite
        .question
        .iter()
        .filter_map(|q| q.today.clone())
        .collect();
    Ok((suite.commit, calls))
}

struct Row<'a> {
    tree: &'a str,
    q: &'a Question,
    score: Score,
}

fn budget(q: &Question) -> usize {
    if q.view.is_some() {
        VIEW_CHARS
    } else {
        PLAIN_CHARS
    }
}

fn judge(q: &Question, tool: &str, text: &str, is_error: bool) -> Score {
    score::score(q, &score::read(tool, text, is_error, budget(q)))
}

fn not_asked(q: &Question, why: &str) -> Score {
    Score {
        verdict: Verdict::None,
        found: 0,
        wanted: q.fact.len() + q.file.len(),
        note: why.to_owned(),
    }
}

fn ask<'a>(suite: &'a Suite, repo: &Path, bin: &Path) -> Result<Vec<Row<'a>>> {
    let scratch = Scratch::new(&format!("questions-{}", suite.tree))?;
    let root = scratch.0.join("tree");
    checkout(repo, &suite.commit, &root)?;
    let mut session = Session::start(bin, &root, &scratch.0)?;
    session.ready()?;
    let mut rows = Vec::new();
    for q in &suite.question {
        let score = match q.call() {
            Some(c) => {
                let (text, is_error) = session.call(&c.tool, &c.args)?;
                judge(q, &c.tool, &text, is_error)
            }
            None => not_asked(q, "today has no such view"),
        };
        rows.push(Row {
            tree: &suite.tree,
            q,
            score,
        });
    }
    Ok(rows)
}

/// The recorded answers of 2026-12-22: `ans_<name>.json` holds `calls.<id>.{text,isError}`.
fn replay<'a>(suites: &'a [Suite], dir: &Path) -> Result<Vec<Row<'a>>> {
    let mut files: BTreeMap<String, Value> = BTreeMap::new();
    let mut rows = Vec::new();
    for suite in suites {
        for q in &suite.question {
            let Some(recorded) = &q.recorded else {
                continue;
            };
            let (name, id) = recorded
                .split_once('/')
                .with_context(|| format!("{}: recorded = {recorded}", q.id))?;
            if !files.contains_key(name) {
                let path = dir.join(format!("ans_{name}.json"));
                let bytes =
                    std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
                files.insert(name.to_owned(), serde_json::from_slice(&bytes)?);
            }
            let answer = &files[name]["calls"][id];
            let text = answer["text"]
                .as_str()
                .with_context(|| format!("{recorded}: no recorded answer"))?;
            let call = q.call().with_context(|| format!("{}: no call", q.id))?;
            rows.push(Row {
                tree: &suite.tree,
                q,
                score: judge(q, &call.tool, text, answer["isError"] == true),
            });
        }
    }
    Ok(rows)
}

fn table(rows: &[Row]) -> String {
    let mut out =
        String::from("id    tree       group     step  view     verdict  facts    note\n");
    for r in rows {
        let _ = writeln!(
            out,
            "{:<5} {:<10} {:<9} {:<5} {:<8} {:<8} {:<8} {}",
            r.q.id,
            r.tree,
            r.q.group,
            r.q.step,
            r.q.view.as_deref().unwrap_or("-"),
            r.score.verdict.name(),
            format!("{}/{}", r.score.found, r.score.wanted),
            r.score.note
        );
    }
    for group in ["recorded", "added", "owner"] {
        let of = |v: Verdict| {
            rows.iter()
                .filter(|r| r.q.group == group && r.score.verdict == v)
                .count()
        };
        if rows.iter().any(|r| r.q.group == group) {
            let _ = writeln!(
                out,
                "{group}: {} correct, {} partial, {} wrong, {} none",
                of(Verdict::Correct),
                of(Verdict::Partial),
                of(Verdict::Wrong),
                of(Verdict::None)
            );
        }
    }
    out
}

/// Why the answers do not meet the threshold of `step` (spec G1); empty when they do.
fn unmet(rows: &[Row], step: u8) -> Vec<String> {
    let mut why = Vec::new();
    for r in rows {
        let due = r.q.group == "recorded" && (1..=step).contains(&r.q.step);
        if due && r.score.verdict != Verdict::Correct {
            why.push(format!("{} is {}", r.q.id, r.score.verdict.name()));
        } else if r.score.verdict == Verdict::Wrong {
            why.push(format!("{} is wrong", r.q.id));
        }
    }
    let share = if step == 1 { 60 } else { 85 };
    for group in ["added", "owner"] {
        let of: Vec<_> = rows.iter().filter(|r| r.q.group == group).collect();
        let correct = of
            .iter()
            .filter(|r| r.score.verdict == Verdict::Correct)
            .count();
        if correct * 100 < of.len() * share {
            why.push(format!(
                "{group}: {correct} of {} correct, {share}% due",
                of.len()
            ));
        }
    }
    why
}

fn output(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))?;
    ensure!(out.status.success(), "{program} {args:?}: {}", out.status);
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// The commit, the state of the product's sources and the tools a measurement is bound to.
pub fn provenance(bin: &Path) -> Result<String> {
    let product = ["crates/provemap", "crates/provemap-engine", "Cargo.lock"];
    let commit = output(
        "git",
        &[&["log", "-1", "--format=%H", "--"][..], &product].concat(),
    )?;
    let changed = output(
        "git",
        &[&["status", "--porcelain", "--"][..], &product].concat(),
    )?;
    ensure!(!commit.is_empty(), "run from the repository root");
    let version = output(&bin.to_string_lossy(), &["--version"])?;
    let q = |s: &str| Value::from(s).to_string();
    Ok(format!(
        "product_commit = {}\nproduct_sources_changed = {}\nprovemap = {}\nrustc = {}\ngit = {}\nplatform = {}\n",
        q(&commit),
        !changed.is_empty(),
        q(&version),
        q(&output("rustc", &["--version"])?),
        q(&output("git", &["--version"])?),
        q(&format!(
            "{} {}",
            std::env::consts::ARCH,
            if cfg!(windows) {
                output("cmd", &["/d", "/c", "ver"])?
            } else {
                std::env::consts::OS.to_owned()
            }
        )),
    ))
}

fn baseline(rows: &[Row], suites: &[Suite], bin: &Path) -> Result<String> {
    let q = |s: &str| Value::from(s).to_string();
    let mut out = String::from(
        "# What today's answers score (change 0003, step 1a). Written by `provemap-eval questions --baseline`.\nstatus = \"BASELINE (not a pass)\"\n",
    );
    out += &provenance(bin)?;
    for s in suites {
        let _ = write!(
            out,
            "\n[[tree]]\nname = {}\nrepository = {}\ncommit = {}\nquestions_blake3 = {}\n",
            q(&s.tree),
            q(&s.repository),
            q(&s.commit),
            q(&s.digest)
        );
    }
    for r in rows {
        let _ = write!(
            out,
            "\n[[result]]\nid = {}\ngroup = {}\nstep = {}\nverdict = {}\nfound = {}\nwanted = {}\nnote = {}\n",
            q(&r.q.id),
            q(&r.q.group),
            r.q.step,
            q(r.score.verdict.name()),
            r.score.found,
            r.score.wanted,
            q(&r.score.note)
        );
    }
    Ok(out)
}

/// Runs the suite. An error when the threshold asked for is not met.
pub fn run(o: &Options) -> Result<()> {
    let suites = suite::load(&o.suite, &o.questions)?;
    let repos = repositories(&o.repos)?;
    let rows = match (&o.answers, &o.bin) {
        (Some(dir), _) => replay(&suites, dir)?,
        (None, Some(bin)) => {
            let bin = std::path::absolute(bin)?;
            let mut rows = Vec::new();
            for suite in &suites {
                let repo = repos
                    .get(&suite.tree)
                    .with_context(|| format!("--repo {}=<path> is needed", suite.tree))?;
                eprintln!("asking {} at {}", suite.tree, suite.commit);
                rows.extend(ask(suite, repo, &bin)?);
            }
            rows
        }
        (None, None) => bail!("--bin or --answers is needed"),
    };
    print!("{}", table(&rows));
    if let (Some(path), Some(bin)) = (&o.baseline, &o.bin) {
        std::fs::write(path, baseline(&rows, &suites, bin)?)?;
    }
    let Some(step) = o.step else {
        println!("BASELINE (not a pass)");
        return Ok(());
    };
    let why = unmet(&rows, step);
    ensure!(why.is_empty(), "step {step} is not met: {}", why.join(", "));
    println!("step {step} is met");
    Ok(())
}

#[cfg(test)]
mod tests;
