//! The views that list other things than users: `uses`, `path`, `outline` and `drift`.

use super::listing::{Listing, Row};
use super::places::Places;
use super::source::{Files, Warnings};
use super::subject::{self, Def, Subject};
use super::text;
use super::*;
use crate::discover::{Admission, Rules};
use std::fmt::Write as _;
use std::path::{Component, Path};

/// What an answer is about to say before its rows are known.
pub(super) struct Asked<'a> {
    pub query: &'a str,
    pub view: View,
    pub version: u64,
    pub building: bool,
    /// Files are queued, or their hashes are owed.
    pub stale: bool,
    /// Characters the answer may take.
    pub budget: usize,
}

struct Answer<'a> {
    asked: &'a Asked<'a>,
    warnings: Warnings,
}

impl Answer<'_> {
    fn state(&self) -> &'static str {
        super::state(self.asked.building, self.asked.stale || self.warnings.stale)
    }

    fn header(&self) -> String {
        render::header(
            self.asked.query,
            Some(self.asked.view),
            self.asked.version,
            self.state(),
        )
    }

    /// An answer that says one thing and lists nothing.
    fn says(&self, lines: &str, outcome: Outcome) -> Reply {
        let mut text = self.header() + lines;
        for line in render::warning_lines(&self.warnings, |_| false, false) {
            let _ = writeln!(text, "{line}");
        }
        Reply { text, outcome }
    }

    fn nothing(&mut self, files: &mut Files, query: &str) -> Result<Reply> {
        let line = nothing(files, query, &mut self.warnings)?;
        Ok(self.says(&line, Outcome::Nothing))
    }

    /// The rows under `lines`, with `summary` and the warnings below them.
    fn listing(&self, lines: &[String], rows: &[Row], summary: &str, uses: bool) -> String {
        let mut head = self.header();
        for line in lines {
            let _ = writeln!(head, "{line}");
        }
        let files: HashSet<&str> = rows.iter().map(|r| r.file.as_str()).collect();
        let tail = |cut: bool| {
            let listed = |path: &str| files.contains(render::path_token(path).as_str());
            let mut tail = summary.to_owned();
            for line in render::warning_lines(&self.warnings, listed, cut) {
                let _ = writeln!(tail, "{line}");
            }
            tail
        };
        Listing {
            head: &head,
            rows,
            tail: &tail(false),
            cut_tail: &tail(true),
            uses,
        }
        .fit(self.asked.budget)
    }

    /// The lines that say what is asked about.
    fn about(&mut self, files: &mut Files, subject: &Subject) -> Result<Vec<String>> {
        let mut lines = vec![];
        for def in &subject.defs {
            lines.push(subject::line(files, def, &mut self.warnings)?);
        }
        lines.extend(subject::notes(files, subject, &mut self.warnings)?);
        Ok(lines)
    }
}

pub(super) fn answer(files: &mut Files, asked: &Asked, warnings: Warnings) -> Result<Reply> {
    let mut answer = Answer { asked, warnings };
    match asked.view {
        View::Outline | View::Drift => of_file(files, &mut answer),
        View::Path => path(files, &mut answer),
        _ => uses(files, &mut answer),
    }
}

fn uses(files: &mut Files, answer: &mut Answer) -> Result<Reply> {
    let query = answer.asked.query;
    let subject = subject::find(files.c, query)?;
    if subject.defs.is_empty() {
        return match links_of(files, answer)? {
            Some(reply) => Ok(reply),
            None => answer.nothing(files, query),
        };
    }
    let lines = answer.about(files, &subject)?;
    let rows = super::uses::rows(files, &subject, &mut answer.warnings)?;
    let mut unread = BTreeSet::new();
    for (key, _) in subject.targets() {
        if files.check(&key.path, &mut answer.warnings)?.is_none() {
            unread.insert(render::path_token(&key.path));
        }
    }
    let names: BTreeSet<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    let mut summary = String::new();
    if unread.is_empty() || !names.is_empty() {
        summary = format!("{} used\n", render::plural(names.len(), "name"));
    }
    summary += &not_answered(unread);
    Ok(Reply {
        text: answer.listing(&lines, &rows, &summary, true),
        outcome: several(&subject.defs),
    })
}

/// The folder `query` names, as the start of the paths under it; empty for everything.
fn folder(files: &Files, query: &str) -> Result<Option<String>> {
    let asked = query.trim().replace('\\', "/");
    let asked = asked
        .strip_prefix("./")
        .unwrap_or(&asked)
        .trim_end_matches('/');
    if asked == "." || asked.is_empty() {
        return Ok(Some(String::new()));
    }
    let folder = format!("{asked}/");
    let known = files
        .c
        .prepare_cached("SELECT 1 FROM files WHERE path >= ?1 AND path < ?1 || char(1114111)")?
        .exists([&folder])?;
    let inside = Path::new(asked)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    Ok((known || inside && files.root.path().join(asked).is_dir()).then_some(folder))
}

/// `drift` of the documents under a folder: each one's references that no longer hold.
fn drift_under(files: &mut Files, answer: &mut Answer, folder: &str) -> Result<Reply> {
    // besides the documents, a file of code whose comments link somewhere
    let linking: HashSet<String> = files
        .c
        .prepare_cached(
            "SELECT DISTINCT site_path FROM edges WHERE kind IN ('doc_link', 'doc_file', 'doc_symbol')",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let (mut rows, mut unanswered) = (vec![], BTreeSet::new());
    // every file as it is now, so that a new document is not passed over
    for doc in text::load(files, &mut Places::default())? {
        let document = doc.info.role == crate::role::DOCUMENT || linking.contains(&doc.path);
        if !document || !doc.path.starts_with(folder) {
            continue;
        }
        if doc.unindexed || files.check(&doc.path, &mut answer.warnings)?.is_none() {
            unanswered.insert(render::path_token(&doc.path));
            continue;
        }
        let (found, unsure) = super::drift::rows(files, &doc.path, true, &mut answer.warnings)?;
        if unsure {
            unanswered.insert(render::path_token(&doc.path));
        }
        rows.extend(found);
    }
    let folder = if folder.is_empty() { "." } else { folder };
    let summary = not_answered(unanswered);
    if rows.is_empty() {
        let line = if summary.is_empty() {
            format!("no drift in {}\n", render::path_token(folder))
        } else {
            summary
        };
        return Ok(answer.says(&line, Outcome::Answered));
    }
    Ok(Reply {
        text: answer.listing(&[], &rows, &summary, false),
        outcome: Outcome::Answered,
    })
}

/// `uses` of a document, or of one of its lines: the links written there.
fn links_of(files: &mut Files, answer: &mut Answer) -> Result<Option<Reply>> {
    let query = answer.asked.query;
    let (mut path, mut line) = (file(files.c, query)?, None);
    if path.is_none()
        && let Some((of, at)) = query.rsplit_once(':')
        && let Ok(at) = at.parse::<usize>()
    {
        (path, line) = (file(files.c, of)?, Some(at));
    }
    let Some(path) = path else {
        return Ok(None);
    };
    let Some(doc) = files.check(&path, &mut answer.warnings)? else {
        let lines = not_answered(BTreeSet::from([render::path_token(&path)]));
        return Ok(Some(answer.says(&lines, Outcome::Answered)));
    };
    if doc.info.role != crate::role::DOCUMENT {
        return Ok(None);
    }
    let (mut rows, _) = super::drift::rows(files, &path, false, &mut answer.warnings)?;
    rows.retain(|row| line.is_none_or(|line| row.lines.contains(&line)));
    let names: BTreeSet<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    let summary = format!("{} used\n", render::plural(names.len(), "name"));
    let lines = if rows.is_empty() {
        vec![render::path_token(&path)]
    } else {
        vec![]
    };
    Ok(Some(Reply {
        text: answer.listing(&lines, &rows, &summary, true),
        outcome: Outcome::Answered,
    }))
}

/// A path of the root as `query` writes it, where a file is there.
pub(super) fn on_disk(files: &Files, query: &str) -> Option<String> {
    let asked = query.trim().replace('\\', "/");
    let path = asked.strip_prefix("./").unwrap_or(&asked);
    let inside = Path::new(path)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (inside && !path.is_empty() && files.root.path().join(path).is_file()).then(|| path.to_owned())
}

/// The line that says a file `query` names is there and why the graph does not hold it.
pub(super) fn not_indexed(files: &Files, query: &str) -> Result<Option<String>> {
    if file(files.c, query)?.is_some() {
        return Ok(None);
    }
    let Some(path) = on_disk(files, query) else {
        return Ok(None);
    };
    let skipped = store::meta(files.c, "skipped")?;
    let skipped: Vec<(String, String)> = serde_json::from_str(skipped.as_deref().unwrap_or("[]"))
        .map_err(|e| StoreError::Corrupt(e.to_string()))?;
    let why = match skipped.into_iter().find(|s| s.0 == path) {
        Some((_, why)) => why,
        None => match Rules::new(files.root).admit(&path) {
            Admission::Admitted => "new since indexed".to_owned(),
            Admission::Ignored => "ignored".to_owned(),
            Admission::Skipped(why) => why.as_str().to_owned(),
            Admission::Unavailable => "unavailable".to_owned(),
        },
    };
    let path = render::path_token(&path);
    Ok(Some(format!("not indexed ({why}): {path}\n")))
}

/// What there is to say of a query that no definition, link, word or line answers. It is the one place that says nothing
/// matches, and says so only where neither the graph, the text nor the disk has it.
pub(super) fn nothing(files: &mut Files, query: &str, warnings: &mut Warnings) -> Result<String> {
    if let Some(line) = not_indexed(files, query)? {
        return Ok(line);
    }
    if let Some(path) = file(files.c, query)? {
        let path = render::path_token(&path);
        return Ok(format!("no line names {path}, and no link leads to it\n"));
    }
    let name = query.trim();
    let name = name.strip_suffix("()").unwrap_or(name);
    let mut held = false;
    if !name.is_empty() {
        for doc in text::load(files, &mut Places::default())? {
            if text::occurrences(doc.text(), name).next().is_some() {
                held = true;
                // the graph may not have what the file defines now
                if doc.changed {
                    warnings.changed(&doc.path);
                }
            }
        }
    }
    Ok(if held {
        format!("no definition of {}\n", render::name_token(name))
    } else {
        format!("nothing matches {}; try rg\n", render::query_token(query))
    })
}

/// The line that says which files an answer could not speak for; none when it could for all.
fn not_answered(paths: BTreeSet<String>) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let paths: Vec<String> = paths.into_iter().collect();
    format!("not answered for {}\n", paths.join(", "))
}

fn several(defs: &[Def]) -> Outcome {
    if defs.len() > 1 {
        Outcome::Several
    } else {
        Outcome::Answered
    }
}

/// The one file of the graph that `query` is the path of.
pub(super) fn file(c: &Connection, query: &str) -> Result<Option<String>> {
    let asked = query.trim().replace('\\', "/");
    let (mut found, _) = find_file(c, asked.strip_prefix("./").unwrap_or(&asked))?;
    Ok(found.pop().filter(|_| found.is_empty()))
}

/// `outline` and `drift` are asked about a file.
fn of_file(files: &mut Files, answer: &mut Answer) -> Result<Reply> {
    let query = answer.asked.query;
    let Some(path) = &file(files.c, query)? else {
        if answer.asked.view == View::Drift
            && let Some(folder) = folder(files, query)?
        {
            return drift_under(files, answer, &folder);
        }
        return answer.nothing(files, query);
    };
    // The graph says nothing sure about what is in a file that changed.
    if files.check(path, &mut answer.warnings)?.is_none() {
        let line = not_answered(BTreeSet::from([render::path_token(path)]));
        return Ok(answer.says(&line, Outcome::Answered));
    }
    let (rows, summary) = if answer.asked.view == View::Outline {
        let rows = super::outline::rows(files, path, &mut answer.warnings)?;
        let headings = !rows.is_empty() && rows.iter().all(|row| row.level == "heading");
        let what = if headings { "heading" } else { "definition" };
        let mut summary = format!("{}\n", render::plural(rows.len(), what));
        // of a file that is not read there is nothing to count
        if rows.is_empty() && answer.warnings.unread.contains_key("language not indexed") {
            summary = String::new();
        }
        (rows, summary)
    } else {
        let (rows, unsure) = super::drift::rows(files, path, true, &mut answer.warnings)?;
        // a link into a file that changed or is gone may no longer hold
        let summary = not_answered(if unsure {
            BTreeSet::from([render::path_token(path)])
        } else {
            BTreeSet::new()
        });
        if rows.is_empty() {
            let line = if summary.is_empty() {
                format!("no drift in {}\n", render::path_token(path))
            } else {
                summary
            };
            return Ok(answer.says(&line, Outcome::Answered));
        }
        (rows, summary)
    };
    // a path line stands above the rows, and where there are none
    let lines = if rows.is_empty() {
        vec![render::path_token(path)]
    } else {
        vec![]
    };
    Ok(Reply {
        text: answer.listing(&lines, &rows, &summary, false),
        outcome: Outcome::Answered,
    })
}

fn path(files: &mut Files, answer: &mut Answer) -> Result<Reply> {
    let query = answer.asked.query;
    let Some((from, to)) = query.split_once("->") else {
        return answer.nothing(files, query);
    };
    let (from, to) = (from.trim(), to.trim());
    let (a, b) = (subject::find(files.c, from)?, subject::find(files.c, to)?);
    for (side, subject) in [(from, &a), (to, &b)] {
        if subject.defs.is_empty() {
            return answer.nothing(files, side);
        }
    }
    let mut lines = answer.about(files, &a)?;
    lines.extend(answer.about(files, &b)?);
    let found = super::path::find(files, &a, &b, &mut answer.warnings)?;
    let outcome = Outcome::Answered;
    Ok(match found {
        super::path::Found::Routes { shown, count, more } => {
            let text = routes(answer, &lines, shown, count, more);
            Reply { text, outcome }
        }
        super::path::Found::Open { rows, count } => {
            let mut text = lines.join("\n") + "\n";
            let _ = writeln!(
                text,
                "{}, nearest first:",
                render::plural(count, "open end")
            );
            for row in rows {
                let _ = writeln!(text, "{row}");
            }
            answer.says(&text, outcome)
        }
        super::path::Found::None => {
            let name =
                |subject: &Subject| render::name_token(&subject::display(&subject.defs[0].key));
            let text = format!(
                "{}\nno path from {} to {}\n",
                lines.join("\n"),
                name(&a),
                name(&b)
            );
            answer.says(&text, outcome)
        }
    })
}

/// As many routes as fit, with source lines while they do.
fn routes(
    answer: &Answer,
    lines: &[String],
    shown: Vec<(usize, Vec<Row>)>,
    count: usize,
    more: bool,
) -> String {
    let of = if more {
        format!("{count} or more")
    } else {
        count.to_string()
    };
    let render = |routes: usize, source: bool| {
        let mut text = answer.header();
        for line in lines {
            let _ = writeln!(text, "{line}");
        }
        for (i, (hops, rows)) in shown.iter().take(routes).enumerate() {
            let _ = writeln!(
                text,
                "route {} of {of}, {}:",
                i + 1,
                render::plural(*hops, "hop")
            );
            let mut file = "";
            for row in rows {
                if file != row.file {
                    file = &row.file;
                    let _ = writeln!(text, "{file}");
                }
                let lines: Vec<String> = row.lines.iter().map(usize::to_string).collect();
                let _ = write!(
                    text,
                    "  {}  {}  {}  {}",
                    row.name,
                    lines.join(","),
                    row.level,
                    row.target
                );
                if source && !row.source.is_empty() {
                    let _ = write!(text, "  {}", row.source);
                }
                text.push('\n');
            }
        }
        for line in render::warning_lines(&answer.warnings, |_| true, routes < shown.len()) {
            let _ = writeln!(text, "{line}");
        }
        let mut cut = vec![];
        if !source {
            cut.push("source lines");
        }
        if routes < shown.len() {
            cut.push("further routes");
        }
        if !cut.is_empty() {
            let _ = writeln!(
                text,
                "cut: dropped {}; lines of one file: rg -n -w NAME FILE",
                cut.join(", ")
            );
        }
        text
    };
    let fits = |text: &String| text.chars().count() <= answer.asked.budget;
    let all = render(shown.len(), true);
    if fits(&all) {
        return all;
    }
    (1..=shown.len())
        .rev()
        .map(|routes| render(routes, false))
        .find(fits)
        .unwrap_or_else(|| render::truncate(&render(1, false), answer.asked.budget))
}
