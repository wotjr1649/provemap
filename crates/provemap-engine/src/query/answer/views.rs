//! The views that list other things than users: `uses`, `path`, `outline` and `drift`.

use super::listing::{Listing, Row};
use super::source::{Files, Warnings};
use super::subject::{self, Def, Subject};
use super::*;
use std::fmt::Write as _;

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

    fn nothing(&self, query: &str) -> Reply {
        let line = format!("nothing matches {}; try rg\n", render::query_token(query));
        self.says(&line, Outcome::Nothing)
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
    let subject = subject::find(files.c, answer.asked.query)?;
    if subject.defs.is_empty() {
        return Ok(answer.nothing(answer.asked.query));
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
        return Ok(answer.nothing(query));
    };
    // The graph says nothing sure about what is in a file that changed.
    if files.check(path, &mut answer.warnings)?.is_none() {
        let line = not_answered(BTreeSet::from([render::path_token(path)]));
        return Ok(answer.says(&line, Outcome::Answered));
    }
    let (rows, summary) = if answer.asked.view == View::Outline {
        let rows = super::outline::rows(files, path, &mut answer.warnings)?;
        let summary = format!("{}\n", render::plural(rows.len(), "definition"));
        (rows, summary)
    } else {
        let (rows, unsure) = super::drift::rows(files, path, &mut answer.warnings)?;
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
        return Ok(answer.nothing(query));
    };
    let (from, to) = (from.trim(), to.trim());
    let (a, b) = (subject::find(files.c, from)?, subject::find(files.c, to)?);
    for (side, subject) in [(from, &a), (to, &b)] {
        if subject.defs.is_empty() {
            return Ok(answer.nothing(side));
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
