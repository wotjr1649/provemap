//! `questions`: the question suite of change 0003 (spec G1) against a provemap binary.

mod floor;
mod score;
mod suite;
mod text;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::Args;
use serde_json::Value;

use crate::corpora::{self, Corpus};
use crate::serve::{Scratch, Session, checkout};
use provemap_engine::confine::fold_case;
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
    /// Exit with a failure where a recorded or added question scores below this record, which `--record` wrote, or is
    /// missing from it or from the run, or where the questions are not the suite of spec G1.
    #[arg(long, value_name = "RECORD", conflicts_with = "step")]
    not_worse_than: Option<PathBuf>,
    /// Write the verdicts, with what they are bound to, to this file: the baseline, or the record of a step. With
    /// `--not-worse-than` it is written only when that passes.
    #[arg(long)]
    record: Option<PathBuf>,
    /// Write ids, verdicts and notes of the unseen questions to this file, for the one who drew them. It may be neither
    /// the file of `--not-worse-than` nor that of `--record`.
    #[arg(long, requires = "questions")]
    detail: Option<PathBuf>,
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
    // The questions that were recorded from what agents asked.
    let calls = suite
        .question
        .iter()
        .filter(|q| q.today.is_some())
        .map(Question::call)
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

/// The group whose questions the implementer does not see (spec.md): of its answers only numbers are told.
const UNSEEN: &str = "unseen";

fn unseen(suite: &Suite) -> bool {
    suite.question.iter().any(|q| q.group == UNSEEN)
}

/// Writes the `--detail` file as a new one: writing into a file that has a second hard link, as the floor may, would
/// change both.
fn write_anew(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        std::fs::remove_file(path)?;
    }
    std::fs::write(path, text)
}

/// An error that can quote an unseen question: it goes to the file of the one who drew them, and nowhere else.
fn hidden(detail: Option<&Path>, what: &str, error: &anyhow::Error) -> anyhow::Error {
    match detail.map(|path| write_anew(path, &format!("{error:#}\n"))) {
        Some(Ok(())) => anyhow!("{what}; the --detail file says why"),
        _ => anyhow!("{what}; --detail <file> says why"),
    }
}

/// The score of what `call` answers for `q`. An error of an unseen question is not shown: it can quote the question.
fn scored(
    q: &Question,
    detail: Option<&Path>,
    call: impl FnOnce(&Call) -> Result<(String, bool)>,
) -> Result<Score> {
    let c = q.call();
    match call(&c) {
        Ok((text, is_error)) => Ok(judge(q, &c.tool, &text, is_error)),
        Err(e) if q.group == UNSEEN => {
            let what = "an unseen question could not be asked";
            Err(hidden(detail, what, &e))
        }
        Err(e) => Err(e),
    }
}

fn ask<'a>(
    suite: &'a Suite,
    repo: &Path,
    bin: &Path,
    detail: Option<&Path>,
) -> Result<Vec<Row<'a>>> {
    let scratch = Scratch::new(&format!("questions-{}", suite.tree))?;
    let root = scratch.0.join("tree");
    checkout(repo, &suite.commit, &root)?;
    let mut session = Session::start(bin, &root, &scratch.0)?;
    session.ready()?;
    let mut rows = Vec::new();
    for q in &suite.question {
        let score = scored(q, detail, |c| session.call(&c.tool, &c.args))?;
        rows.push(Row {
            tree: &suite.tree,
            q,
            score,
        });
    }
    Ok(rows)
}

/// How many of a group's answers are correct, partial, wrong and none.
fn counts(rows: &[Row], group: &str) -> [usize; 4] {
    [
        Verdict::Correct,
        Verdict::Partial,
        Verdict::Wrong,
        Verdict::None,
    ]
    .map(|v| {
        rows.iter()
            .filter(|r| r.q.group == group && r.score.verdict == v)
            .count()
    })
}

fn table(rows: &[Row], suites: &[Suite]) -> String {
    let mut out =
        String::from("id    tree       group     step  view     verdict  facts    note\n");
    for r in rows.iter().filter(|r| r.q.group != UNSEEN) {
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
    for group in ["recorded", "added", UNSEEN] {
        if rows.iter().any(|r| r.q.group == group) {
            let [correct, partial, wrong, none] = counts(rows, group);
            let _ = writeln!(
                out,
                "{group}: {correct} correct, {partial} partial, {wrong} wrong, {none} none"
            );
        }
    }
    for s in suites.iter().filter(|s| unseen(s)) {
        let _ = writeln!(out, "unseen questions_blake3 = {}", s.digest);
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
        } else if r.score.verdict == Verdict::Wrong && r.q.group != UNSEEN {
            why.push(format!("{} is wrong", r.q.id));
        }
    }
    let [_, _, wrong, _] = counts(rows, UNSEEN);
    if wrong > 0 {
        why.push(format!("{UNSEEN}: {wrong} wrong"));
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

/// What the questions in the repository lack of the suite of spec G1: its 31 recorded and at least 12 added.
fn not_whole(suites: &[Suite]) -> Vec<String> {
    let of = |group: &str| {
        let all = suites.iter().flat_map(|s| &s.question);
        all.filter(|q| q.group == group).count()
    };
    let mut lacks = Vec::new();
    if of("recorded") != 31 {
        lacks.push(format!("recorded: {} of 31", of("recorded")));
    }
    if of("added") < 12 {
        lacks.push(format!("added: {} of at least 12", of("added")));
    }
    lacks
}

/// What `--step` lacks to judge the suite (spec G1); empty when it can.
fn incomplete(suites: &[Suite], repos: &HashMap<String, PathBuf>, step: u8) -> Vec<String> {
    let all: Vec<&Question> = suites.iter().flat_map(|s| &s.question).collect();
    let of = |group: &str| all.iter().filter(|q| q.group == group).count();
    let due = all
        .iter()
        .filter(|q| q.group == "recorded" && (1..=step).contains(&q.step.unwrap_or(0)))
        .count();
    let mut lacks = not_whole(suites);
    let wanted = if step == 1 { 22 } else { 30 };
    if due != wanted {
        lacks.push(format!("due at step {step}: {due} of {wanted}"));
    }
    if of(UNSEEN) < 10 {
        lacks.push(format!("{UNSEEN}: {} of at least 10", of(UNSEEN)));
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
        ":(exclude)eval/questions/floor.toml",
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

fn tree_entry(s: &Suite) -> String {
    let q = |s: &str| Value::from(s).to_string();
    format!(
        "\n[[tree]]\nname = {}\nrepository = {}\ncommit = {}\nquestions_blake3 = {}\n",
        q(&s.tree),
        q(&s.repository),
        q(&s.commit),
        q(&s.digest)
    )
}

fn result_entry(r: &Row) -> String {
    let q = |s: &str| Value::from(s).to_string();
    format!(
        "\n[[result]]\nid = {}\ngroup = {}\nstep = {}\nverdict = {}\nfound = {}\nwanted = {}\nnote = {}\n",
        q(&r.q.id),
        q(&r.q.group),
        r.q.step.unwrap_or(0),
        q(r.score.verdict.name()),
        r.score.found,
        r.score.wanted,
        q(&r.score.note)
    )
}

/// What a record opens with: the verdict, what it is bound to and the question files. `step` is the step judged and
/// whether it is met. Of an unseen file only the digest is told.
fn head(suites: &[Suite], provenance: &str, step: Option<(u8, bool)>) -> String {
    let q = |s: &str| Value::from(s).to_string();
    let (what, status) = match step {
        None => (
            "What today's answers score (change 0003)".to_owned(),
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
        if unseen(s) {
            let _ = write!(out, "\n[[unseen]]\nquestions_blake3 = {}\n", q(&s.digest));
        } else {
            out += &tree_entry(s);
        }
    }
    out
}

fn results(rows: &[Row]) -> String {
    let mut out: String = rows
        .iter()
        .filter(|r| r.q.group != UNSEEN)
        .map(result_entry)
        .collect();
    if rows.iter().any(|r| r.q.group == UNSEEN) {
        let [correct, partial, wrong, none] = counts(rows, UNSEEN);
        let _ = write!(
            out,
            "\n[unseen_answers]\ncorrect = {correct}\npartial = {partial}\nwrong = {wrong}\nnone = {none}\n"
        );
    }
    out
}

/// What the one who drew the unseen questions gets: their trees, ids, verdicts and notes.
fn detail(suites: &[Suite], rows: &[Row]) -> String {
    let mut out = String::from(
        "# The unseen questions of this run, for the one who drew them. The implementer does not read this.\n",
    );
    for s in suites.iter().filter(|s| unseen(s)) {
        out += &tree_entry(s);
    }
    for r in rows.iter().filter(|r| r.q.group == UNSEEN) {
        out += &result_entry(r);
    }
    out
}

/// Holds the marks to the floor, where there is one, and then writes the record, where one is asked for. A run that
/// falls below writes nothing: the file to write may be the floor itself.
fn keep(floor: Option<floor::Floor>, rows: &[Row], record: Option<(&Path, String)>) -> Result<()> {
    if let Some(floor) = floor {
        let marks = rows
            .iter()
            .map(|r| (r.q.id.as_str(), r.q.group.as_str(), r.score.verdict));
        let (report, passed) = floor.compare(marks);
        print!("{report}");
        ensure!(passed, "a question scores below the record, or is missing");
        println!("no question scores below the record");
    }
    if let Some((path, text)) = record {
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// Whether two paths name one file, so that writing one replaces the other: links, `..`, 8.3 aliases and `\\?\` forms
/// are resolved and case is ignored as Windows ignores it. A file not there yet is its folder and its name. A second
/// hard link is not seen: `write_anew` keeps the other one's bytes.
fn one_file(a: &Path, b: &Path) -> bool {
    let named = |path: &Path| {
        let full = std::fs::canonicalize(path).or_else(|_| {
            let path = std::path::absolute(path)?;
            let folder = std::fs::canonicalize(path.parent().unwrap_or(&path))?;
            std::io::Result::Ok(folder.join(path.file_name().unwrap_or_default()))
        });
        full.ok().map(|p| fold_case(&p.to_string_lossy()))
    };
    matches!((named(a), named(b)), (Some(a), Some(b)) if a == b)
}

/// Runs the suite. An error when the threshold asked for is not met, or the suite cannot be judged.
pub fn run(o: &Options) -> Result<()> {
    // before anything is written: the diagnostic of a file that does not load is written first of all
    if let Some(detail) = &o.detail {
        for (other, option) in [
            (&o.not_worse_than, "--not-worse-than"),
            (&o.record, "--record"),
        ] {
            ensure!(
                !other.as_deref().is_some_and(|p| one_file(detail, p)),
                "--detail names the file of {option}; nothing is written"
            );
        }
    }
    // The files of the suite first: an error of theirs may be shown, one of a file given besides may not.
    suite::load(&o.suite, &[])?;
    let suites = suite::load(&o.suite, &o.questions).map_err(|e| {
        let what = "a file given with --questions does not load";
        hidden(o.detail.as_deref(), what, &e)
    })?;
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
    // a record holds marks, not how many questions there are to be: one gone from both would not be missed
    if o.not_worse_than.is_some() {
        let lacks = not_whole(&suites);
        ensure!(
            lacks.is_empty(),
            "the fixed questions are not whole: {}",
            lacks.join(", ")
        );
    }
    // read before the trees are asked, and before `--record` writes
    let floor = o.not_worse_than.as_deref().map(floor::load).transpose()?;
    let bin = std::path::absolute(&o.bin)?;
    let mut rows = Vec::new();
    for suite in &suites {
        let repo = repos
            .get(&suite.tree)
            .with_context(|| format!("--repo {}=<path> is needed", suite.tree))?;
        if unseen(suite) {
            eprintln!("asking the unseen questions");
        } else {
            eprintln!("asking {} at {}", suite.tree, suite.commit);
        }
        rows.extend(ask(suite, repo, &bin, o.detail.as_deref())?);
    }
    print!("{}", table(&rows, &suites));
    if let Some(path) = &o.detail {
        write_anew(path, &detail(&suites, &rows))?;
    }
    let judged = o.step.map(|step| (step, unmet(&rows, step)));
    let mut record = None;
    if judged.is_some() || o.record.is_some() {
        let verdict = judged.as_ref().map(|(step, why)| (*step, why.is_empty()));
        let head = head(&suites, &provenance(&bin)?, verdict);
        // A verdict on a step is printed with what it is bound to.
        if verdict.is_some() {
            print!("{head}");
        }
        record = o
            .record
            .as_deref()
            .map(|path| (path, head + &results(&rows)));
    }
    keep(floor, &rows, record)?;
    let Some((step, why)) = judged else {
        if o.not_worse_than.is_none() {
            println!("BASELINE (not a pass)");
        }
        return Ok(());
    };
    ensure!(why.is_empty(), "step {step} is not met: {}", why.join(", "));
    println!("step {step} is met");
    Ok(())
}

#[cfg(test)]
mod tests;
