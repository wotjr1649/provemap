//! Scoring of one answer (change 0003, spec G1). The rules are in eval/questions/README.md.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::suite::{Fact, FileUses, Need, Question};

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
    /// Where a link leads.
    pub to: Option<(String, u64)>,
    /// A use or a name found, which an answer shows at its line; not the target or a candidate of a row.
    pub site: bool,
    /// What the row shows besides its path.
    pub text: String,
    /// A line that only names what is asked about, in a comment, a string or a document.
    pub mention: bool,
}

/// What an answer says, as far as the budget reaches.
#[derive(Debug, Default)]
pub struct Answer {
    pub refused: bool,
    pub claims: Vec<Claim>,
    /// Paths a warning of the answer names as not read, skipped or not up to date.
    pub warned: Vec<String>,
    /// Lines such a warning names instead of a whole file: the path, the first and the last. Text form only.
    pub warned_lines: Vec<(String, u64, u64)>,
    /// The number of places the answer says, within the budget, that it left out.
    pub omitted: Option<u64>,
    /// The other lines it left out beside them, in the text form.
    pub other: u64,
    /// The answer says anywhere that something was cut.
    pub cut: bool,
    pub complete: bool,
    pub total: Option<u64>,
    /// The uses in a test file the answer gives as a count, without their numbers: per file, and whether `scoped`.
    pub counted: BTreeMap<(String, bool), u64>,
    /// The answer itself says that something is open: a warning, or in the text form an open place or `NOT complete`.
    pub open: bool,
}

#[derive(Debug)]
pub struct Score {
    pub verdict: Verdict,
    pub found: usize,
    pub wanted: usize,
    pub note: String,
}

pub(super) fn noisy(kind: &str, path: &str) -> bool {
    matches!(kind, "import" | "use" | "local" | "parameter")
        || path.split('/').any(|p| p == "tests" || p == "__tests__")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("test_") || f.contains(".test."))
}

/// The strings a row shows, without its path and key.
fn shown_text(v: &Value, out: &mut String) {
    match v {
        Value::String(s) => {
            out.push_str(s);
            out.push('\n');
        }
        Value::Array(a) => a.iter().for_each(|x| shown_text(x, out)),
        Value::Object(o) => o
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "path" | "key"))
            .for_each(|(_, x)| shown_text(x, out)),
        _ => {}
    }
}

fn claim(v: &Value, link: bool) -> Option<Claim> {
    let mut text = String::new();
    shown_text(v, &mut text);
    Some(Claim {
        path: v["path"].as_str()?.to_owned(),
        line: v["span"]["start_line"].as_u64().unwrap_or(0),
        name: v["name"].as_str().unwrap_or_default().to_owned(),
        link,
        noise: false,
        to: None,
        site: false,
        text,
        mention: false,
    })
}

fn claims_of(tool: &str, row: &Value, out: &mut Vec<Claim>) {
    match tool {
        "relations" => {
            let link = row["status"] == "resolved";
            let out_going = row["direction"] == "out";
            if let Some(mut c) = claim(&row["from"], link) {
                c.site = true;
                let to = &row["to"];
                if out_going && link {
                    c.to = to["path"]
                        .as_str()
                        .zip(to["span"]["start_line"].as_u64())
                        .map(|(path, line)| (path.to_owned(), line));
                }
                out.push(c);
            }
            if out_going {
                out.extend(claim(&row["to"], link));
                for c in row["candidates"].as_array().into_iter().flatten() {
                    out.extend(claim(c, false));
                }
            }
        }
        _ => {
            if let Some(mut c) = claim(row, false) {
                c.noise = noisy(row["kind"].as_str().unwrap_or_default(), &c.path);
                c.site = true;
                out.push(c);
            }
        }
    }
}

/// The elements of the first array after `key` that opens with `open`, as far as they end within `limit` bytes.
fn within(text: &str, key: &str, open: &str, limit: usize) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(at) = text.find(key) else { return out };
    let Some(open_at) = text[at..].find(open) else {
        return out;
    };
    let mut pos = at + open_at + open.len();
    loop {
        pos += text[pos..].len() - text[pos..].trim_start_matches([',', ' ']).len();
        let mut stream = serde_json::Deserializer::from_str(&text[pos..]).into_iter::<Value>();
        let Some(Ok(element)) = stream.next() else {
            break;
        };
        pos += stream.byte_offset();
        if pos > limit {
            break;
        }
        out.push(element);
    }
    out
}

/// A number or a truth value the answer states under `key`, when the statement ends within `limit` bytes.
fn stated(text: &str, key: &str, limit: usize) -> Option<Value> {
    let name = format!("\"{key}\":");
    let at = text.find(&name)? + name.len();
    let end = at + text[at..].find([',', '}'])?;
    (end <= limit).then(|| serde_json::from_str(&text[at..end]).ok())?
}

/// Reads an answer: the plain-text form when it opens with `explore `, else today's compact JSON. Only what ends within
/// `budget` characters counts.
pub fn read(tool: &str, text: &str, is_error: bool, budget: usize) -> Answer {
    if !is_error && text.starts_with("explore ") {
        return super::text::read_text(text, budget);
    }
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
    for row in within(text, &format!("\"{rows}\":"), "[", limit) {
        claims_of(tool, &row, &mut a.claims);
    }
    let lists = [
        ("\"skipped\":", "\"files\":["),
        ("\"pending\":", "\"files\":["),
        ("\"unchecked\":", "\"files\":["),
        ("\"failed_inputs\":", "["),
    ];
    for (key, open) in lists {
        for entry in within(text, key, open, limit) {
            let path = entry
                .as_str()
                .or_else(|| entry["path"].as_str())
                .or_else(|| entry[0].as_str());
            a.warned.extend(path.map(str::to_owned));
        }
        // Judged on the whole answer, as `complete` is: a warning the budget cut off still says something is open.
        let list = &body[key.trim_matches(['"', ':'])];
        a.open |= list["count"].as_u64().is_some_and(|n| n > 0)
            || list
                .as_array()
                .or_else(|| list["files"].as_array())
                .is_some_and(|l| !l.is_empty());
    }
    a.omitted = stated(text, "omitted", limit).and_then(|v| v.as_u64());
    a.cut = body["truncated"] == true || body["omitted"].as_u64().is_some_and(|n| n > 0);
    a.complete = body["complete"] == true;
    a.total = stated(text, "total", limit).and_then(|v| v.as_u64());
    a
}

/// `path:line`, or a bare path for a file.
pub(super) fn place(at: &str) -> (&str, Option<u64>) {
    match at.rsplit_once(':') {
        Some((p, n)) => match n.parse() {
            Ok(n) => (p, Some(n)),
            Err(_) => (at, None),
        },
        None => (at, None),
    }
}

/// Whether `word` stands in `text` as a whole name.
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word)
        .any(|(i, _)| !text[..i].ends_with(part) && !text[i + word.len()..].starts_with(part))
}

fn matches(c: &Claim, f: &Fact) -> bool {
    f.at.iter().any(|at| match place(at) {
        (p, Some(n)) => c.path == p && c.line == n && c.name == f.symbol,
        (p, None) => c.path == p && (c.name == f.symbol || has_word(&c.text, &f.symbol)),
    })
}

/// How many distinct places the answer shows among the claims `of` picks.
fn shown_places(a: &Answer, of: impl Fn(&Claim) -> bool) -> u64 {
    let places: BTreeSet<(&str, u64)> = a
        .claims
        .iter()
        .filter(|c| of(c))
        .map(|c| (c.path.as_str(), c.line))
        .collect();
    places.len() as u64
}

/// Whether the link of `c` leads where the fact says, or the fact does not say.
fn leads_to(c: &Claim, f: &Fact) -> bool {
    f.to.as_deref().is_none_or(|to| {
        let (path, line) = place(to);
        c.to.as_ref()
            .is_some_and(|(p, n)| p == path && Some(*n) == line)
    })
}

/// The first link that leaves a fact's line for a target no fact of that line names.
fn wrong_target<'a>(q: &Question, a: &'a Answer) -> Option<&'a Claim> {
    a.claims.iter().find(|c| {
        let mut told = q
            .fact
            .iter()
            .filter(|f| f.to.is_some() && matches(c, f))
            .peekable();
        c.link && c.to.is_some() && told.peek().is_some() && !told.any(|f| leads_to(c, f))
    })
}

/// Whether a warning names `path`, or the `line` of it that is missing.
fn warned(a: &Answer, path: &str, line: Option<u64>) -> bool {
    a.warned.iter().any(|w| {
        path == w
            || path
                .strip_prefix(w.as_str())
                .is_some_and(|r| r.starts_with('/'))
    }) || line.is_some_and(|line| {
        a.warned_lines
            .iter()
            .any(|(w, first, last)| path == w && (*first..=*last).contains(&line))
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

/// What an answer has of one fact set.
struct Met<'a> {
    wanted: usize,
    found: usize,
    /// The path of each fact the answer lacks, and its line when the fact gives one place only.
    missing: Vec<(&'a str, Option<u64>)>,
    /// The ways it falls short while still naming a fact.
    short: BTreeSet<&'static str>,
    /// Some fact is named without a link.
    unlinked: bool,
}

/// Only these views list uses, which `complete` says are all linked or accounted for.
fn linking(q: &Question) -> bool {
    matches!(
        q.view.as_deref(),
        Some("users" | "uses" | "impact" | "path")
    )
}

/// Whether `c` can show a use: in a view that lists uses, a line that only names it does not.
fn may_use(q: &Question, c: &Claim) -> bool {
    !(c.mention && linking(q))
}

fn met<'a>(q: &Question, facts: &[&'a Fact], a: &Answer) -> Met<'a> {
    let mut m = Met {
        wanted: facts.len(),
        found: 0,
        missing: Vec::new(),
        short: BTreeSet::new(),
        unlinked: false,
    };
    for f in facts {
        let hit = a.claims.iter().position(|c| may_use(q, c) && matches(c, f));
        let Some(first) = hit else {
            m.missing.extend(f.at.first().map(|at| {
                let (path, line) = place(at);
                (path, line.filter(|_| f.at.len() == 1))
            }));
            continue;
        };
        m.unlinked |= !a.claims.iter().any(|c| c.link && matches(c, f));
        if f.need == Need::Link
            && !a
                .claims
                .iter()
                .any(|c| c.link && matches(c, f) && leads_to(c, f))
        {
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
    // Each route is judged by itself: the best verdict counts, then the most facts found.
    let rank = |v| match v {
        Verdict::Correct => 0,
        Verdict::Partial => 1,
        _ => 2,
    };
    routes(q)
        .iter()
        .map(|facts| judge(q, a, met(q, facts, a)))
        .min_by_key(|s| (rank(s.verdict), Reverse(s.found)))
        .expect("routes is never empty")
}

/// How many of a test file's listed lines the stated counts stand for. They count only when they can be true: with
/// the lines of the file the answer shows, they do not exceed the lines of the file the question knows, as uses or
/// under `wrong`.
fn counted(q: &Question, a: &Answer, file: &FileUses) -> u64 {
    let said = a
        .counted
        .iter()
        .filter(|((path, _), _)| *path == file.path)
        .fold(0u64, |sum, (_, &n)| sum.saturating_add(n));
    let here = |at: &String| {
        let (path, line) = place(at);
        line.filter(|_| path == file.path)
    };
    let known: BTreeSet<u64> = q
        .fact
        .iter()
        .flat_map(|f| &f.at)
        .chain(q.wrong.iter().flat_map(|w| &w.at))
        .filter_map(here)
        .chain(file.lines.iter().copied())
        .collect();
    let shown = shown_places(a, |c| c.path == file.path && known.contains(&c.line));
    if said.saturating_add(shown) > known.len() as u64 {
        return 0;
    }
    said
}

/// The score of an answer against one fact set, of which it has `met`.
fn judge(q: &Question, a: &Answer, met: Met) -> Score {
    let Met {
        wanted: facts,
        mut found,
        mut missing,
        short,
        unlinked,
    } = met;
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
    // Places the answer lacks: a fact is one, a test file as many lines as are short.
    let mut places = missing.len() as u64;
    let mut test_lines = 0;
    let mut test_links = 0;
    let symbol = q.fact.first().map_or("", |f| f.symbol.as_str());
    for file in &q.file {
        // The listed lines of the file the answer shows, and whether each is a link. No other line counts for one.
        let mut lines = BTreeMap::new();
        for c in &a.claims {
            if may_use(q, c)
                && c.path == file.path
                && c.name == symbol
                && file.lines.contains(&c.line)
            {
                *lines.entry(c.line).or_insert(false) |= c.link;
            }
        }
        let uses = file.lines.len() as u64;
        test_lines += lines.len() as u64;
        test_links += lines.values().filter(|link| **link).count() as u64;
        let met = (lines.len() as u64).saturating_add(counted(q, a, file));
        if met >= uses {
            found += 1;
        } else {
            missing.push((&file.path, None));
            places += uses - met;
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
    if let Some(c) = wrong_target(q, a) {
        violations.push(format!("wrong target at {}:{}", c.path, c.line));
    }
    // A stated total counts linked uses: no less than the places of the question the answer itself shows as links, and
    // no more than the question's total, which counts every use.
    let of_fact = |c: &Claim| q.fact.iter().any(|f| matches(c, f));
    let linked = shown_places(a, |c| c.link && of_fact(c)) + test_links;
    if let (Some(said), Some(uses)) = (a.total, q.total)
        && !(linked..=uses).contains(&said)
    {
        violations.push(format!("says {said} in total, not {linked} to {uses}"));
    }
    let listed_only = short.contains("listed, not linked");
    let unlined = a.claims.iter().any(|c| c.site && c.line == 0);
    // A line of a test file is a use as a fact is.
    let unlinked = unlinked || test_links < test_lines;
    if a.complete
        && (!missing.is_empty()
            || a.cut
            || a.open
            || unlined
            || listed_only
            || linking(q) && unlinked)
    {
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
    // Only a stated count excuses a cut, and only one that can be true: with the places the answer shows of the
    // question and under `wrong`, in any status and at any depth, it does not exceed the question's total and its `wrong`
    // places, which that total leaves out.
    let of_wrong = |c: &Claim| q.wrong.iter().any(|w| matches(c, &w.fact()));
    let shown = shown_places(a, |c| of_fact(c) || of_wrong(c)) + test_lines;
    let traps: usize = q.wrong.iter().map(|w| w.at.len()).sum();
    let can_be_true = |n: u64| {
        q.total.is_none_or(|uses| {
            n.checked_add(shown)
                .is_some_and(|sum| sum <= uses + traps as u64)
        })
    };
    // Only the uses left out excuse a missing use; a view that does not list uses may miss any line, so both numbers count.
    let other = if linking(q) { 0 } else { a.other };
    if a.omitted
        .map(|n| n.saturating_add(other))
        .is_some_and(|n| n >= places && can_be_true(n))
    {
        return done(Verdict::Partial, found, "says how many it left out".into());
    }
    if missing.iter().all(|&(path, line)| warned(a, path, line)) {
        return done(Verdict::Partial, found, "gap named by a warning".into());
    }
    let what = if a.claims.is_empty() {
        "empty"
    } else {
        "silent miss"
    };
    done(Verdict::Wrong, found, what.into())
}
