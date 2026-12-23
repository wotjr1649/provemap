//! The question files, eval/questions/<tree>.toml (format: eval/questions/README.md).

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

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
    /// `recorded` (of the 2026-12-22 evaluation), `added` or `owner`.
    #[serde(default)]
    pub group: String,
    /// Q1 to Q8 of spec.md.
    #[serde(rename = "type")]
    pub kind: String,
    /// The step whose rules must answer it; 0 when none is assigned.
    #[serde(default)]
    pub step: u8,
    /// The fixed question text.
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub text: String,
    pub query: String,
    pub view: Option<String>,
    /// `<answer file>/<call id>` of the recorded evaluation.
    pub recorded: Option<String>,
    pub today: Option<Call>,
    /// The number of uses, where the question asks for all of them.
    pub total: Option<u64>,
    #[allow(dead_code, reason = "recorded for reviewers")]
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
    /// One of several right answers, such as one of two shortest paths: every fact of one route is enough.
    pub route: Option<String>,
    #[allow(dead_code, reason = "recorded for reviewers")]
    #[serde(default)]
    pub found: String,
}

/// A test file and how many of its lines use the name, where a question has more than 30 uses.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileUses {
    pub path: String,
    pub uses: u64,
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
            route: None,
            found: String::new(),
        }
    }
}

impl Question {
    /// The call today's tools get: the recorded one, or the one the view stands for. Today has no path or outline.
    pub fn call(&self) -> Option<Call> {
        if let Some(c) = &self.today {
            return Some(c.clone());
        }
        let relations = |mut args: Value| {
            args["target"] = json!(self.query);
            Some(Call {
                tool: "relations".into(),
                args,
            })
        };
        match self.view.as_deref() {
            None if self.kind == "Q8" => {
                relations(json!({"direction":"in","kinds":["doc_symbol","doc_file","doc_link"]}))
            }
            None => Some(Call {
                tool: "explore".into(),
                args: json!({"query": self.query}),
            }),
            Some("users") => relations(json!({"direction":"in"})),
            Some("uses") => relations(json!({"direction":"out"})),
            Some("impact") => relations(json!({"direction":"in","depth":2})),
            Some("drift") => Some(Call {
                tool: "drift".into(),
                args: json!({"paths":[self.query]}),
            }),
            Some(_) => None,
        }
    }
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
    }
    Ok(s)
}

/// The question files of `dir` (every `.toml` but the records) and the files given besides.
pub fn load(dir: &Path, more: &[std::path::PathBuf]) -> Result<Vec<Suite>> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let p = entry?.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.ends_with(".toml") && name != "baseline.toml" && name != "cost.toml" {
            paths.push(p);
        }
    }
    paths.sort();
    paths.extend_from_slice(more);
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        let text =
            std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let mut suite = parse(&text).with_context(|| p.display().to_string())?;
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
