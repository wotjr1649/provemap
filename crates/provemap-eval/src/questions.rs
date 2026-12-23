//! `questions`: the question suite of change 0003 (spec G1) against a provemap binary.

mod score;
mod suite;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde_json::Value;

use crate::corpora::{self, Corpus};
use crate::serve::{Scratch, Session, checkout};
use score::{PLAIN_CHARS, Score, VIEW_CHARS, Verdict};
pub use suite::Call;
use suite::{Question, Suite};

#[derive(Args)]
pub struct Options {
    /// The question files.
    #[arg(long, default_value = "eval/questions")]
    suite: PathBuf,
    /// Further question files, such as the unseen ones, kept outside the repository.
    #[arg(long)]
    questions: Vec<PathBuf>,
    /// A local git repository that holds a tree's pinned commit, as `<tree>=<path>`.
    #[arg(long = "repo", value_name = "TREE=PATH")]
    repos: Vec<String>,
    /// The provemap binary to ask.
    #[arg(long)]
    bin: PathBuf,
    /// The corpus list: a tree it holds out is refused.
    #[arg(long, default_value = "eval/corpora.toml")]
    corpora: PathBuf,
    /// Exit with a failure unless the threshold of this step is met. Without it the run is a baseline.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=2))]
    step: Option<u8>,
    /// Write the verdicts, with what they are bound to, to this file: the baseline, or the record of a step.
    #[arg(long)]
    record: Option<PathBuf>,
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
    let list = corpora::load(Path::new("eval/corpora.toml"))?;
    refuse_held_out(std::slice::from_ref(&suite), &list)?;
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
        wanted: score::wanted(q),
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
            r.q.step.unwrap_or(0),
            r.q.view.as_deref().unwrap_or("-"),
            r.score.verdict.name(),
            format!("{}/{}", r.score.found, r.score.wanted),
            r.score.note
        );
    }
    for group in ["recorded", "added", "unseen"] {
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
        let due = r.q.group == "recorded" && (1..=step).contains(&r.q.step.unwrap_or(0));
        if due && r.score.verdict != Verdict::Correct {
            why.push(format!("{} is {}", r.q.id, r.score.verdict.name()));
        } else if r.score.verdict == Verdict::Wrong {
            why.push(format!("{} is wrong", r.q.id));
        }
    }
    let share = if step == 1 { 60 } else { 85 };
    for group in ["added", "unseen"] {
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

/// What `--step` lacks to judge the suite (spec G1); empty when it can.
fn incomplete(suites: &[Suite], repos: &HashMap<String, PathBuf>, step: u8) -> Vec<String> {
    let all: Vec<&Question> = suites.iter().flat_map(|s| &s.question).collect();
    let of = |group: &str| all.iter().filter(|q| q.group == group).count();
    let due = all
        .iter()
        .filter(|q| q.group == "recorded" && (1..=step).contains(&q.step.unwrap_or(0)))
        .count();
    let mut lacks = Vec::new();
    if of("recorded") != 31 {
        lacks.push(format!("recorded: {} of 31", of("recorded")));
    }
    let wanted = if step == 1 { 25 } else { 30 };
    if due != wanted {
        lacks.push(format!("due at step {step}: {due} of {wanted}"));
    }
    for (group, least) in [("added", 12), ("unseen", 10)] {
        if of(group) < least {
            lacks.push(format!("{group}: {} of at least {least}", of(group)));
        }
    }
    for s in suites {
        let missing = format!("--repo {}=<path>", s.tree);
        if !repos.contains_key(&s.tree) && !lacks.contains(&missing) {
            lacks.push(missing);
        }
    }
    lacks
}

/// A tree that the corpus list holds out is never asked.
pub fn refuse_held_out(suites: &[Suite], corpora: &[Corpus]) -> Result<()> {
    for s in suites {
        let held = corpora.iter().find(|c| {
            let one = std::slice::from_ref(*c);
            c.held_out && corpora::listed(one, &s.repository, &s.commit).is_some()
        });
        if let Some(c) = held {
            bail!("{}: {} is a held-out corpus", s.tree, c.id);
        }
    }
    Ok(())
}

fn output(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))?;
    ensure!(out.status.success(), "{program} {args:?}: {}", out.status);
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// The commits and the state of the sources, the binary and the tools a measurement is bound to.
pub fn provenance(bin: &Path) -> Result<String> {
    let product = ["crates/provemap", "crates/provemap-engine", "Cargo.lock"];
    // The scorer and the questions, without the records being written.
    let scorer = [
        "crates/provemap-eval",
        "eval/questions",
        ":(exclude)eval/questions/baseline.toml",
        ":(exclude)eval/questions/cost.toml",
    ];
    let commit = output(
        "git",
        &[&["log", "-1", "--format=%H", "--"][..], &product].concat(),
    )?;
    ensure!(!commit.is_empty(), "run from the repository root");
    let changed = |paths: &[&str]| -> Result<bool> {
        let args = [&["status", "--porcelain", "--"][..], paths].concat();
        Ok(!output("git", &args)?.is_empty())
    };
    let binary = std::fs::read(bin).with_context(|| format!("reading {}", bin.display()))?;
    let q = |s: &str| Value::from(s).to_string();
    Ok(format!(
        "product_last_change = {}\nproduct_sources_changed = {}\neval_commit = {}\neval_sources_changed = {}\nprovemap = {}\nprovemap_blake3 = {}\nrustc = {}\ngit = {}\nplatform = {}\n",
        q(&commit),
        changed(&product)?,
        q(&output("git", &["rev-parse", "HEAD"])?),
        changed(&scorer)?,
        q(&output(&bin.to_string_lossy(), &["--version"])?),
        q(&blake3::hash(&binary).to_hex()),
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

/// What a record opens with: the verdict, what it is bound to and the question files. `step` is the step judged and
/// whether it is met.
fn head(suites: &[Suite], provenance: &str, step: Option<(u8, bool)>) -> String {
    let q = |s: &str| Value::from(s).to_string();
    let (what, status) = match step {
        None => (
            "What today's answers score (change 0003, step 1a)".to_owned(),
            "BASELINE (not a pass)".to_owned(),
        ),
        Some((n, met)) => (
            format!("The answers judged for step {n} (change 0003)"),
            format!("step {n} {}", if met { "met" } else { "not met" }),
        ),
    };
    let mut out = format!(
        "# {what}. Written by `provemap-eval questions --record`.\n# Each question is asked once and an `ambiguous` answer is not followed up, so the answers may be understated.\nstatus = {}\n{provenance}",
        q(&status)
    );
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
    out
}

fn results(rows: &[Row]) -> String {
    let q = |s: &str| Value::from(s).to_string();
    let mut out = String::new();
    for r in rows {
        let _ = write!(
            out,
            "\n[[result]]\nid = {}\ngroup = {}\nstep = {}\nverdict = {}\nfound = {}\nwanted = {}\nnote = {}\n",
            q(&r.q.id),
            q(&r.q.group),
            r.q.step.unwrap_or(0),
            q(r.score.verdict.name()),
            r.score.found,
            r.score.wanted,
            q(&r.score.note)
        );
    }
    out
}

/// Runs the suite. An error when the threshold asked for is not met, or the suite cannot be judged.
pub fn run(o: &Options) -> Result<()> {
    let suites = suite::load(&o.suite, &o.questions)?;
    refuse_held_out(&suites, &corpora::load(&o.corpora)?)?;
    let repos = repositories(&o.repos)?;
    if let Some(step) = o.step {
        let lacks = incomplete(&suites, &repos, step);
        ensure!(
            lacks.is_empty(),
            "step {step} cannot be judged, the suite is not whole: {}",
            lacks.join(", ")
        );
    }
    let bin = std::path::absolute(&o.bin)?;
    let mut rows = Vec::new();
    for suite in &suites {
        let repo = repos
            .get(&suite.tree)
            .with_context(|| format!("--repo {}=<path> is needed", suite.tree))?;
        eprintln!("asking {} at {}", suite.tree, suite.commit);
        rows.extend(ask(suite, repo, &bin)?);
    }
    print!("{}", table(&rows));
    let judged = o.step.map(|step| (step, unmet(&rows, step)));
    if judged.is_some() || o.record.is_some() {
        let verdict = judged.as_ref().map(|(step, why)| (*step, why.is_empty()));
        let head = head(&suites, &provenance(&bin)?, verdict);
        // A verdict on a step is printed with what it is bound to.
        if verdict.is_some() {
            print!("{head}");
        }
        if let Some(path) = &o.record {
            std::fs::write(path, head + &results(&rows))?;
        }
    }
    let Some((step, why)) = judged else {
        println!("BASELINE (not a pass)");
        return Ok(());
    };
    ensure!(why.is_empty(), "step {step} is not met: {}", why.join(", "));
    println!("step {step} is met");
    Ok(())
}

#[cfg(test)]
mod tests;
