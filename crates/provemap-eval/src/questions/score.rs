//! Scoring of one answer (change 0003, spec G1). The rules are in eval/questions/README.md.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use serde_json::Value;

use super::suite::{Fact, Need, Question};

/// A token is four characters (spec, "Budget").
pub const VIEW_CHARS: usize = 1_000 * 4;
pub const PLAIN_CHARS: usize = 3_000 * 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Correct,
    Partial,
    Wrong,
    /// A refusal that says so, or a question today's tools cannot ask.
    None,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Correct => "correct",
            Verdict::Partial => "partial",
            Verdict::Wrong => "wrong",
            Verdict::None => "none",
        }
    }
}

/// One place an answer names.
#[derive(Debug, Clone, Default)]
pub struct Claim {
    pub path: String,
    pub line: u64,
    pub name: String,
    pub link: bool,
    /// An import, a local or something in a test: a named definition must stand before these.
    pub noise: bool,
}

/// What an answer says, as far as the budget reaches.
#[derive(Debug, Default)]
pub struct Answer {
    pub refused: bool,
    pub claims: Vec<Claim>,
    /// Paths a warning of the answer names as not read, skipped or not up to date.
    pub warned: Vec<String>,
    /// The answer says its list of users, uses, impact or references is cut.
    pub cut: bool,
    pub complete: bool,
    pub total: Option<u64>,
}

#[derive(Debug)]
pub struct Score {
    pub verdict: Verdict,
    pub found: usize,
    pub wanted: usize,
    pub note: String,
}

fn noisy(kind: &str, path: &str) -> bool {
    matches!(kind, "import" | "use" | "local" | "parameter")
        || path.split('/').any(|p| p == "tests" || p == "__tests__")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("test_") || f.contains(".test."))
}

fn claim(v: &Value, name: &Value, link: bool) -> Option<Claim> {
    Some(Claim {
        path: v["path"].as_str()?.to_owned(),
        line: v["span"]["start_line"].as_u64().unwrap_or(0),
        name: name.as_str().unwrap_or_default().to_owned(),
        link,
        noise: false,
    })
}

fn claims_of(tool: &str, row: &Value, out: &mut Vec<Claim>) {
    match tool {
        "relations" => {
            let link = row["status"] == "resolved";
            out.extend(claim(&row["from"], &row["from"]["name"], link));
            if row["direction"] == "out" {
                out.extend(claim(&row["to"], &row["to"]["name"], link));
                for c in row["candidates"].as_array().into_iter().flatten() {
                    out.extend(claim(c, &c["name"], false));
                }
            }
        }
        _ => {
            if let Some(mut c) = claim(row, &row["name"], false) {
                c.noise = noisy(row["kind"].as_str().unwrap_or_default(), &c.path);
                out.push(c);
            }
        }
    }
}

/// Reads an answer of today's tools (compact JSON). Only rows that end within `budget` characters count.
pub fn read(tool: &str, text: &str, is_error: bool, budget: usize) -> Answer {
    let mut a = Answer::default();
    let body: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let rows = if tool == "relations" {
        "edges"
    } else {
        "items"
    };
    let empty = body[rows].as_array().is_none_or(Vec::is_empty);
    let unresolved = matches!(
        body["target_resolution"]["status"].as_str(),
        Some("ambiguous" | "not_found")
    );
    if is_error || body.is_null() || body.get("error").is_some() || (empty && unresolved) {
        a.refused = true;
        return a;
    }
    let limit = text
        .char_indices()
        .nth(budget)
        .map_or(text.len(), |(i, _)| i);
    let open = format!("\"{rows}\":[");
    if let Some(at) = text.find(&open) {
        let mut pos = at + open.len();
        loop {
            pos += text[pos..].len() - text[pos..].trim_start_matches([',', ' ']).len();
            let mut stream = serde_json::Deserializer::from_str(&text[pos..]).into_iter::<Value>();
            let Some(Ok(row)) = stream.next() else { break };
            pos += stream.byte_offset();
            if pos > limit {
                break;
            }
            claims_of(tool, &row, &mut a.claims);
        }
    }
    let lists = [
        &body["skipped"]["files"],
        &body["pending"]["files"],
        &body["unchecked"]["files"],
        &body["failed_inputs"],
    ];
    for entry in lists.into_iter().filter_map(Value::as_array).flatten() {
        let path = entry
            .as_str()
            .or_else(|| entry["path"].as_str())
            .or_else(|| entry[0].as_str());
        if let Some(p) = path
            && text
                .find(&Value::from(p).to_string())
                .is_some_and(|i| i < limit)
        {
            a.warned.push(p.to_owned());
        }
    }
    // A cut name search does not say that a user or a definition asked for is among the cut rows.
    a.cut = tool != "explore" && body["truncated"] == true;
    a.complete = body["complete"] == true;
    a.total = body["total"].as_u64();
    a
}

/// `path:line`, or a bare path for a file.
fn place(at: &str) -> (&str, Option<u64>) {
    match at.rsplit_once(':') {
        Some((p, n)) => match n.parse() {
            Ok(n) => (p, Some(n)),
            Err(_) => (at, None),
        },
        None => (at, None),
    }
}

fn matches(c: &Claim, f: &Fact) -> bool {
    f.at.iter().any(|at| match place(at) {
        (p, Some(n)) => c.path == p && c.line == n && c.name == f.symbol,
        (p, None) => c.path == p,
    })
}

fn warned(a: &Answer, path: &str) -> bool {
    a.warned.iter().any(|w| {
        path == w
            || path
                .strip_prefix(w.as_str())
                .is_some_and(|r| r.starts_with('/'))
    })
}

/// The fact sets any one of which answers the question: the facts without a route, joined with one route each.
fn routes(q: &Question) -> Vec<Vec<&Fact>> {
    let names: BTreeSet<&str> = q.fact.iter().filter_map(|f| f.route.as_deref()).collect();
    let set = |name: Option<&str>| {
        q.fact
            .iter()
            .filter(|f| f.route.is_none() || f.route.as_deref() == name)
            .collect()
    };
    if names.is_empty() {
        vec![set(None)]
    } else {
        names.into_iter().map(|n| set(Some(n))).collect()
    }
}

/// How many facts and test files a complete answer has.
pub fn wanted(q: &Question) -> usize {
    routes(q)[0].len() + q.file.len()
}

/// What an answer has of one fact set.
struct Met<'a> {
    wanted: usize,
    found: usize,
    /// Paths of the facts the answer lacks.
    missing: Vec<&'a str>,
    /// The ways it falls short while still naming a fact.
    short: BTreeSet<&'static str>,
}

fn met<'a>(facts: &[&'a Fact], a: &Answer) -> Met<'a> {
    let mut m = Met {
        wanted: facts.len(),
        found: 0,
        missing: Vec::new(),
        short: BTreeSet::new(),
    };
    for f in facts {
        let hit = a.claims.iter().position(|c| matches(c, f));
        let Some(first) = hit else {
            m.missing.extend(f.at.first().map(|at| place(at).0));
            continue;
        };
        if f.need == Need::Link && !a.claims.iter().any(|c| c.link && matches(c, f)) {
            m.short.insert("listed, not linked");
        } else if f.first && a.claims[..first].iter().any(|c| c.noise) {
            m.short.insert("behind imports, locals or tests");
        } else {
            m.found += 1;
        }
    }
    m
}

pub fn score(q: &Question, a: &Answer) -> Score {
    // The route with the most facts met, then the fewest missing, then the first by name.
    let Met {
        wanted: facts,
        mut found,
        mut missing,
        short,
    } = routes(q)
        .iter()
        .map(|facts| met(facts, a))
        .min_by_key(|m| (Reverse(m.found), m.missing.len()))
        .expect("routes is never empty");
    let wanted = facts + q.file.len();
    let done = |verdict, found, note: String| Score {
        verdict,
        found,
        wanted,
        note,
    };
    if a.refused {
        return done(Verdict::None, 0, "refused".into());
    }
    let symbol = q.fact.first().map_or("", |f| f.symbol.as_str());
    for file in &q.file {
        let lines: BTreeSet<u64> = a
            .claims
            .iter()
            .filter(|c| c.path == file.path && c.name == symbol)
            .map(|c| c.line)
            .collect();
        if lines.len() as u64 >= file.uses {
            found += 1;
        } else {
            missing.push(&file.path);
        }
    }
    let mut violations = Vec::new();
    if let Some(w) = q
        .wrong
        .iter()
        .find(|w| a.claims.iter().any(|c| c.link && matches(c, &w.fact())))
    {
        violations.push(format!("wrong link {}", w.at.join(" ")));
    }
    if let (Some(said), Some(real)) = (a.total, q.total)
        && said != real
    {
        violations.push(format!("says {said} in total, not {real}"));
    }
    if a.complete && !missing.is_empty() {
        violations.push("says complete".into());
    }
    if !violations.is_empty() {
        return done(Verdict::Wrong, found, violations.join("; "));
    }
    if missing.is_empty() {
        return match short.is_empty() {
            true => done(Verdict::Correct, found, String::new()),
            false => done(
                Verdict::Partial,
                found,
                short.into_iter().collect::<Vec<_>>().join("; "),
            ),
        };
    }
    if a.cut {
        return done(Verdict::Partial, found, "says it is cut".into());
    }
    if missing.iter().all(|p| warned(a, p)) {
        return done(Verdict::Partial, found, "gap named by a warning".into());
    }
    let what = if a.claims.is_empty() {
        "empty"
    } else {
        "silent miss"
    };
    done(Verdict::Wrong, found, what.into())
}
