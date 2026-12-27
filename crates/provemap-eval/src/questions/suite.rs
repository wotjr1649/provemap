//! The question files, eval/questions/<tree>.toml (format: eval/questions/README.md).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use provemap_engine::detect::detect;
use serde::Deserialize;
use serde_json::{Value, json};

use super::score::place;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub tree: String,
    pub repository: String,
    pub commit: String,
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "checked against the corpus list")
    )]
    pub licence: String,
    /// The group of every question that names none.
    pub group: Option<String>,
    #[serde(default)]
    pub question: Vec<Question>,
    /// BLAKE3 of the file read.
    #[serde(skip)]
    pub digest: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    /// `recorded` (of the 2026-12-22 evaluation), `added` or `unseen`.
    #[serde(default)]
    pub group: String,
    /// Q1 to Q8 of spec.md.
    #[serde(rename = "type")]
    pub kind: String,
    /// The step whose rules must answer it; 0 when none is assigned.
    pub step: Option<u8>,
    /// The fixed question text.
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub text: String,
    pub query: String,
    pub view: Option<String>,
    pub today: Option<Call>,
    /// The number of uses of what the question asks about, where it asks for all of them (README, "use").
    pub total: Option<u64>,
    pub note: Option<String>,
    #[allow(dead_code, reason = "recorded for reviewers")]
    #[serde(default)]
    pub found: String,
    pub fact: Vec<Fact>,
    #[serde(default)]
    pub file: Vec<FileUses>,
    #[serde(default)]
    pub wrong: Vec<Wrong>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub tool: String,
    pub args: Value,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Need {
    /// A proven link: a rule of the question's step can prove it.
    Link,
    #[default]
    Listed,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    /// `path:line` places, any one of which satisfies the fact; a bare path means anywhere in that file.
    pub at: Vec<String>,
    /// The name at that place.
    pub symbol: String,
    #[serde(default)]
    pub need: Need,
    /// A named definition: it stands before imports, locals and tests.
    #[serde(default)]
    pub first: bool,
    /// The definition a link from `at` must reach, as `path:line`.
    pub to: Option<String>,
    /// One of several right answers, such as one of two shortest paths: every fact of one route is enough.
    pub route: Option<String>,
    #[allow(dead_code, reason = "recorded for reviewers")]
    #[serde(default)]
    pub found: String,
}

/// A test file and its lines that are uses, where a question has more than 30 uses.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileUses {
    pub path: String,
    pub lines: Vec<u64>,
}

/// A place an answer must not show as a link.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wrong {
    pub at: Vec<String>,
    pub symbol: String,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub need: Need,
    #[allow(dead_code, reason = "recorded for reviewers")]
    #[serde(default)]
    pub found: String,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub why: String,
}

impl Wrong {
    pub fn fact(&self) -> Fact {
        Fact {
            at: self.at.clone(),
            symbol: self.symbol.clone(),
            need: Need::Link,
            first: false,
            to: None,
            route: None,
            found: String::new(),
        }
    }
}

impl Question {
    /// The `explore` call of the question. `today` is not asked: it names tools that are gone.
    pub fn call(&self) -> Call {
        let mut args = json!({"query": self.query});
        if let Some(view) = &self.view {
            args["view"] = json!(view);
        }
        Call {
            tool: "explore".into(),
            args,
        }
    }
}

/// Refuses what would drop a question from a count, or a link from its check.
fn check(q: &Question) -> Result<()> {
    let id = &q.id;
    ensure!(
        ["recorded", "added", "unseen"].contains(&q.group.as_str()),
        "{id}: unknown group {}",
        q.group
    );
    ensure!(
        matches!(q.kind.as_bytes(), [b'Q', b'1'..=b'8']),
        "{id}: unknown type {}",
        q.kind
    );
    ensure!(
        q.group != "recorded" || q.step.is_some(),
        "{id}: a recorded question needs step"
    );
    // These types ask for uses: without the number of them a stated `omitted` cannot be checked.
    ensure!(
        !matches!(q.kind.as_str(), "Q2" | "Q4") || q.total.is_some(),
        "{id}: a {} question needs total",
        q.kind
    );
    ensure!(
        q.step != Some(0) || q.note.is_some(),
        "{id}: step = 0 needs a note that says why"
    );
    let mut routes: HashMap<&str, usize> = HashMap::new();
    for route in q.fact.iter().filter_map(|f| f.route.as_deref()) {
        *routes.entry(route).or_default() += 1;
    }
    // A misspelt name would make a route of its own.
    ensure!(
        routes.is_empty() || routes.len() == 2 && routes.values().min() == routes.values().max(),
        "{id}: name no route or two, with as many facts each"
    );
    // Only these answers have rows that show where a link leads (docs/architecture.md, "The text form of an answer").
    let targets = matches!(q.view.as_deref(), None | Some("uses" | "path"));
    for f in &q.fact {
        let hop = q.view.as_deref() == Some("path");
        ensure!(
            f.to.is_some() || !(hop || (q.kind == "Q3" && f.need == Need::Link)),
            "{id}: the link of {} needs `to`",
            f.symbol
        );
        if let Some(to) = &f.to {
            ensure!(
                targets || f.need != Need::Link,
                "{id}: `to` on the link of {}: a row of this view shows no target, so no answer meets it (on a link \
                 `to` stands only in view uses, view path or with no view)",
                f.symbol
            );
            ensure!(
                to.rsplit_once(':')
                    .is_some_and(|(_, line)| line.parse::<u64>().is_ok()),
                "{id}: to = {to} is not path:line"
            );
        }
    }
    check_written_once(q)
}

/// Refuses a use written twice, or both among the facts or `wrong` places and under `file`: the scorer would count its
/// line twice. Places are compared as the scorer compares them. Where `total` is given it is the number of the question's
/// uses: a fact is one line of code, no line stands twice, whatever the names and the targets, and there are no routes.
fn check_written_once(q: &Question) -> Result<()> {
    let id = &q.id;
    let mut files = HashSet::new();
    for file in &q.file {
        ensure!(
            files.insert(file.path.as_str()),
            "{id}: file {} stands twice",
            file.path
        );
        ensure!(
            !file.lines.is_empty(),
            "{id}: file {} lists no line",
            file.path
        );
        let mut listed = HashSet::new();
        ensure!(
            file.lines.iter().all(|line| listed.insert(line)),
            "{id}: a line of {} is listed twice",
            file.path
        );
    }
    let wrong: Vec<(&str, &str)> = q
        .wrong
        .iter()
        .flat_map(|w| w.at.iter().map(|at| (at.as_str(), w.symbol.as_str())))
        .collect();
    let lines = q.total.is_some();
    ensure!(
        !lines || q.fact.iter().all(|f| f.at.len() == 1),
        "{id}: with total, a fact has one place"
    );
    // A total counts the uses of one answer.
    ensure!(
        !lines || q.fact.iter().all(|f| f.route.is_none()),
        "{id}: with total, no route"
    );
    // What provemap reads as a Markdown document holds no use: a shown line of it would count against a true `omitted`.
    let document =
        |path: &str| detect(path, "") == "markdown" || path.to_ascii_lowercase().ends_with(".scd");
    ensure!(
        !lines || !q.file.iter().any(|f| document(&f.path)),
        "{id}: with total, `file` lists a document"
    );
    let facts = q.fact.iter().flat_map(|f| &f.at).map(String::as_str);
    for at in facts.chain(wrong.iter().map(|w| w.0)) {
        ensure!(
            !lines || place(at).1.is_some(),
            "{id}: with total, {at} needs a line"
        );
        ensure!(
            !lines || !document(place(at).0),
            "{id}: with total, {at} is in a document"
        );
        ensure!(
            !q.file.iter().any(|f| {
                let (path, line) = place(at);
                f.path == path && line.is_none_or(|n| f.lines.contains(&n))
            }),
            "{id}: {at} is a line that `file` lists"
        );
    }
    // Two places can be one line: a bare path stands for every line of its file.
    let meet = |a: &str, b: &str| {
        let ((path, line), (other, at)) = (place(a), place(b));
        path == other && (line == at || line.is_none() || at.is_none())
    };
    for (i, f) in q.fact.iter().enumerate() {
        let is_met =
            |name: &str, at: &str| (lines || name == f.symbol) && f.at.iter().any(|a| meet(a, at));
        // Two routes are two answers, and without a total two targets from one line are two uses.
        let twice = q.fact[i + 1..].iter().any(|g| {
            (f.route.is_none() || g.route.is_none() || f.route == g.route)
                && (lines || f.to.as_ref().zip(g.to.as_ref()).is_none_or(|(a, b)| a == b))
                && g.at.iter().any(|at| is_met(&g.symbol, at))
        });
        ensure!(!twice, "{id}: a fact of {} stands twice", f.symbol);
        ensure!(
            !wrong.iter().any(|(at, name)| is_met(name, at)),
            "{id}: a place of {} is both a fact and under `wrong`",
            f.symbol
        );
    }
    for (i, (at, name)) in wrong.iter().enumerate() {
        ensure!(
            !wrong[i + 1..]
                .iter()
                .any(|(other, its)| (lines || its == name) && meet(at, other)),
            "{id}: {at} stands twice under `wrong`"
        );
    }
    if let Some(total) = q.total {
        let of_files: usize = q.file.iter().map(|f| f.lines.len()).sum();
        let written = (q.fact.len() + of_files) as u64;
        ensure!(
            total == written,
            "{id}: total is {total}, but the question has {written} uses"
        );
    }
    Ok(())
}

pub fn parse(text: &str) -> Result<Suite> {
    let mut s: Suite = toml::from_str(text)?;
    ensure!(
        s.commit.len() == 40 && s.commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "commit is not a full SHA"
    );
    let group = s.group.clone().unwrap_or_else(|| "recorded".into());
    for q in &mut s.question {
        if q.group.is_empty() {
            q.group = group.clone();
        }
        ensure!(!q.fact.is_empty(), "{}: no expected fact", q.id);
        if let Some(v) = &q.view
            && !["users", "uses", "impact", "path", "outline", "drift"].contains(&v.as_str())
        {
            bail!("{}: unknown view {v}", q.id);
        }
        check(q)?;
    }
    Ok(s)
}

/// Whether `text`, where it is TOML, is of the group `unseen`, by its own group or that of a question. Asked before the
/// questions are checked, since what refuses one quotes it.
fn of_unseen(text: &str) -> bool {
    let unseen = |t: &toml::Value| t.get("group").and_then(toml::Value::as_str) == Some("unseen");
    toml::from_str::<toml::Value>(text).is_ok_and(|file| {
        let questions = file.get("question").and_then(toml::Value::as_array);
        unseen(&file) || questions.into_iter().flatten().any(unseen)
    })
}

/// The question files of `dir` (every `.toml` but the records) and the files given besides.
pub fn load(dir: &Path, more: &[std::path::PathBuf]) -> Result<Vec<Suite>> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let p = entry?.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.ends_with(".toml") && !["baseline.toml", "cost.toml", "floor.toml"].contains(&name)
        {
            paths.push(p);
        }
    }
    paths.sort();
    let own = paths.len();
    paths.extend_from_slice(more);
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        let text =
            std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
        // The `--suite` directory is the public one: unseen questions come by `--questions` only.
        ensure!(
            i >= own || !of_unseen(&text),
            "a file in the --suite directory has unseen questions: they come by --questions only"
        );
        let mut suite = parse(&text).with_context(|| p.display().to_string())?;
        ensure!(
            i < own
                || suite.group.as_deref() == Some("unseen")
                    && suite.question.iter().all(|q| q.group == "unseen"),
            "{}: a file given with --questions needs group = \"unseen\", for every question",
            p.display()
        );
        suite.digest = blake3::hash(text.as_bytes()).to_hex().to_string();
        for q in &suite.question {
            ensure!(
                ids.insert(q.id.clone()),
                "question id {} is used twice",
                q.id
            );
        }
        out.push(suite);
    }
    Ok(out)
}
