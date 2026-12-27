//! `questions`: the question suite of change 0003 (spec G1) against a provemap binary.

mod evidence;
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
use serde_json::{Value, json};

use crate::corpora::{self, Corpus};
use crate::serve::{Scratch, Session, checkout};
use evidence::{Evidence, Private};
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
    /// Keep in this new file, for the one who drew them, what it takes to score each unseen question again, as JSON
    /// Lines. Not taken with `--not-worse-than`: a run that holds a record writes no such file (owner, 2026-12-26).
    #[arg(long, requires = "questions", conflicts_with = "not_worse_than")]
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

/// Whether nothing of the suite but numbers and its digest may be told. A private file with no question is one too.
fn unseen(suite: &Suite) -> bool {
    suite.group.as_deref() == Some(UNSEEN) || suite.question.iter().any(|q| q.group == UNSEEN)
}

/// An error that can quote an unseen question: it goes to the file of the one who drew them, and nowhere else.
fn hidden(evidence: Option<&Evidence>, what: &str, error: &anyhow::Error) -> anyhow::Error {
    let record = json!({"record": "error", "what": what, "error": format!("{error:#}")});
    match evidence.map(|e| e.add(&record)) {
        Some(Ok(())) => anyhow!("{what}; the --detail file says why"),
        Some(Err(unwritten)) => unwritten.context(what.to_owned()),
        None => anyhow!("{what}; --detail <file> says why"),
    }
}

/// `error` as it may be shown: of a private file only `what`.
fn shown(
    private: bool,
    evidence: Option<&Evidence>,
    what: &str,
    error: anyhow::Error,
) -> anyhow::Error {
    if private {
        hidden(evidence, what, &error)
    } else {
        error
    }
}

/// The score of what `call` answers for `q`. An error of an unseen question is not shown: it can quote the question.
/// An unseen question is kept before it is asked, its reply before it is read and its score after.
fn scored(
    q: &Question,
    evidence: Option<&Evidence>,
    call: impl FnOnce(&Call) -> Result<(String, bool)>,
    judge: impl FnOnce(&Question, &str, &str, bool) -> Score,
) -> Result<Score> {
    let _private = Private::enter(q.group == UNSEEN);
    let c = q.call();
    let kept = evidence.filter(|_| q.group == UNSEEN);
    if let Some(e) = kept {
        e.add(&json!({"record": "ask", "id": q.id, "tool": c.tool, "args": c.args}))?;
    }
    match call(&c) {
        Ok((text, is_error)) => {
            if let Some(e) = kept {
                e.add(&json!({
                    "record": "reply", "id": q.id, "text": text, "is_error": is_error, "budget": budget(q),
                }))?;
            }
            let score = judge(q, &c.tool, &text, is_error);
            if let Some(e) = kept {
                e.add(&json!({
                    "record": "score", "id": q.id, "verdict": score.verdict.name(), "found": score.found,
                    "wanted": score.wanted, "note": score.note,
                }))?;
            }
            Ok(score)
        }
        Err(e) => {
            let what = "an unseen question could not be asked";
            Err(shown(q.group == UNSEEN, evidence, what, e))
        }
    }
}

/// `error` with what the server wrote to `log`, which can say why.
fn with_log(error: anyhow::Error, log: Option<&Path>) -> anyhow::Error {
    match log.and_then(|log| std::fs::read(log).ok()) {
        Some(said) if !said.is_empty() => error.context(format!(
            "provemap serve wrote: {}",
            String::from_utf8_lossy(&said)
        )),
        _ => error,
    }
}

fn ask<'a>(
    suite: &'a Suite,
    nth: usize,
    repo: &Path,
    bin: &Path,
    evidence: Option<&Evidence>,
) -> Result<Vec<Row<'a>>> {
    let private = unseen(suite);
    let _private = Private::enter(private);
    // The directory can be printed (`Scratch`), and the tree of a private file is not to be.
    let name = if private {
        format!("questions-unseen-{nth}")
    } else {
        format!("questions-{}", suite.tree)
    };
    let hide = |log: Option<&Path>, e: anyhow::Error| {
        let what = "the tree of the unseen questions could not be set up";
        shown(private, evidence, what, with_log(e, log))
    };
    let scratch = Scratch::new(&name).map_err(|e| hide(None, e))?;
    let root = scratch.0.join("tree");
    checkout(repo, &suite.commit, &root, private).map_err(|e| hide(None, e))?;
    // the server can quote a call, so of an unseen question its stderr goes to a file
    let log = private.then(|| scratch.0.join("serve.log"));
    let log = log.as_deref();
    let mut session = Session::start(bin, &root, &scratch.0, log).map_err(|e| hide(log, e))?;
    session.ready().map_err(|e| hide(log, e))?;
    let mut rows = Vec::new();
    for q in &suite.question {
        let score = scored(
            q,
            evidence,
            |c| session.call(&c.tool, &c.args).map_err(|e| with_log(e, log)),
            judge,
        )?;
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
        // a tree that only a private file names is private too
        let public = suites.iter().any(|p| !unseen(p) && p.tree == s.tree);
        let missing = if public {
            format!("--repo {}=<path>", s.tree)
        } else {
            "--repo <tree>=<path> of a file given with --questions".to_owned()
        };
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

/// Runs the suite. An error when the threshold asked for is not met, or the suite cannot be judged.
pub fn run(o: &Options) -> Result<()> {
    // The files of the suite first: an error of theirs may be shown, one of a file given besides may not.
    suite::load(&o.suite, &[])?;
    let bin = std::path::absolute(&o.bin)?;
    // Made before a file given besides is read: what is wrong with one is written there.
    let evidence = o
        .detail
        .as_deref()
        .map(|path| Evidence::create(path, &o.suite, o.record.as_deref()))
        .transpose()?;
    let evidence = evidence.as_ref();
    if let Some(e) = evidence {
        e.start(&bin, provenance(&bin))?;
    }
    let loaded = {
        let _private = Private::enter(!o.questions.is_empty());
        suite::load(&o.suite, &o.questions)
    };
    let suites = loaded.map_err(|e| {
        let what = "a file given with --questions does not load";
        hidden(evidence, what, &e)
    })?;
    if let Some(e) = evidence {
        for s in suites.iter().filter(|s| unseen(s)) {
            e.add(&json!({"record": "file", "tree": s.tree, "commit": s.commit, "questions_blake3": s.digest}))?;
        }
    }
    let list = corpora::load(&o.corpora)?;
    for s in &suites {
        refuse_held_out(std::slice::from_ref(s), &list).map_err(|e| {
            let what = "the tree of a file given with --questions is refused";
            shown(unseen(s), evidence, what, e)
        })?;
    }
    let repos = repositories(&o.repos).map_err(|e| {
        let what = "a --repo does not read";
        shown(!o.questions.is_empty(), evidence, what, e)
    })?;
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
    let mut rows = Vec::new();
    for (nth, suite) in suites.iter().enumerate() {
        let repo = repos.get(&suite.tree).ok_or_else(|| {
            let what = "a tree of a file given with --questions has no --repo";
            let why = anyhow!("--repo {}=<path> is needed", suite.tree);
            shown(unseen(suite), evidence, what, why)
        })?;
        if unseen(suite) {
            eprintln!("asking the unseen questions");
        } else {
            eprintln!("asking {} at {}", suite.tree, suite.commit);
        }
        rows.extend(ask(suite, nth, repo, &bin, evidence)?);
    }
    // With `--detail` nothing of a verdict is told before the mark, the last that can fail, is written.
    let mut held = String::new();
    let mut tell = |text: &str| match evidence {
        Some(_) => held += text,
        None => print!("{text}"),
    };
    tell(&table(&rows, &suites));
    let judged = o.step.map(|step| (step, unmet(&rows, step)));
    let mut record = None;
    if judged.is_some() || o.record.is_some() {
        let verdict = judged.as_ref().map(|(step, why)| (*step, why.is_empty()));
        let head = head(&suites, &provenance(&bin)?, verdict);
        // A verdict on a step is printed with what it is bound to.
        if verdict.is_some() {
            tell(&head);
        }
        record = o
            .record
            .as_deref()
            .map(|path| (path, head + &results(&rows)));
    }
    keep(floor, &rows, record)?;
    if let Some(e) = evidence {
        let asked = rows.iter().filter(|r| r.q.group == UNSEEN).count();
        e.add(&json!({"record": "complete", "questions": asked}))?;
    }
    print!("{held}");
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
