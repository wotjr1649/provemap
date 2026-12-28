//! The views that list other things than users: `uses`, `path`, `outline` and `drift`.

use super::listing::{Listing, Row};
use super::places::Places;
use super::source::{Files, Warnings};
use super::subject::{self, Def, Subject};
use super::text;
use super::*;
use crate::discover::{Admission, Rules};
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
    /// What the whole query names as a path.
    named: Option<Named>,
    warnings: Warnings,
    /// The rows leave out sites that are written elsewhere, so what they count is a lower bound.
    partial: bool,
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

    /// What a view says of a query that names no definition and is not what the view takes: what it is and what takes
    /// it, or that there is nothing.
    fn not_taken(
        &mut self,
        files: &mut Files,
        query: &str,
        named: Option<&Named>,
    ) -> Result<Reply> {
        let takes = match self.asked.view {
            View::Uses => "view=uses takes a definition; view=outline lists the ones in a file",
            View::Path => "view=path takes two definitions; view=outline lists the ones in a file",
            View::Outline => "view=outline takes a file",
            _ => "view=drift takes a file or a folder",
        };
        let line = match named {
            Some(Named::Indexed(path)) => {
                format!("{} is a file; {takes}\n", render::path_token(path))
            }
            _ if super::links::is_heading(files, query)? => format!(
                "{} is a heading; view=users lists the links to it\n",
                render::query_token(query)
            ),
            _ => nothing(files, query, named, &mut self.warnings)?,
        };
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
            partial: self.partial,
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

pub(super) fn answer(
    files: &mut Files,
    asked: &Asked,
    named: Option<Named>,
    warnings: Warnings,
) -> Result<Reply> {
    let mut answer = Answer {
        asked,
        named,
        warnings,
        partial: false,
    };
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
            None => answer.not_taken(files, query, answer.named.clone().as_ref()),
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
    // nothing is counted whole where the sites of a declaration are in another file
    for def in &subject.defs {
        answer.partial |= bodiless(files, &def.key)?;
    }
    let mut summary = String::new();
    if !answer.partial && (unread.is_empty() || !names.is_empty()) {
        summary = format!("{} used\n", render::plural(names.len(), "name"));
    }
    summary += &not_answered(unread);
    Ok(Reply {
        text: answer.listing(&lines, &rows, &summary, true),
        outcome: several(&subject.defs),
    })
}

/// Whether `key` is `mod foo;`, a module declared without its body.
fn bodiless(files: &mut Files, key: &Key) -> Result<bool> {
    if key.kind != "mod" {
        return Ok(false);
    }
    let Some((_, _, start, _, end)) = super::path::item(files.c, key)? else {
        return Ok(false);
    };
    let span = usize::try_from(start).unwrap_or_default()..usize::try_from(end).unwrap_or_default();
    Ok(files
        .load(&key.path)?
        .is_ok_and(|doc| (doc.text().get(span)).is_some_and(|item| item.trim_end().ends_with(';'))))
}

/// `drift` of one document, or of the documents under a folder (`docs/`, or empty for everything): each one's
/// references that no longer hold.
fn drift(files: &mut Files, answer: &mut Answer, scope: &str) -> Result<Reply> {
    let mut unanswered = BTreeSet::new();
    // what the look through a folder could not read: its `not read` line says it, and where nothing is listed this does too
    let mut unread = vec![];
    let documents = if scope.is_empty() || scope.ends_with('/') {
        // besides the documents, a file of code whose comments link somewhere
        let linking: HashSet<String> = files
            .c
            .prepare_cached(
                "SELECT DISTINCT site_path FROM edges WHERE kind IN ('doc_link', 'doc_file', 'doc_symbol')",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        // every file as it is now, so that a new document is not passed over
        let mut found = Places {
            warnings: std::mem::take(&mut answer.warnings),
            ..Places::default()
        };
        let docs = text::load(files, &mut found)?;
        answer.warnings = found.warnings;
        // the look for a name a reference did not find reads the changed ones of these
        files.behind = Some(docs.iter().filter(|d| d.changed).cloned().collect());
        for path in answer.warnings.unread.values().flatten() {
            if path.trim_start_matches('"').starts_with(scope) {
                unread.push(path.clone());
            }
        }
        let mut under = docs.iter().filter(|d| d.path.starts_with(scope)).peekable();
        if under.peek().is_none() && unread.is_empty() {
            let line = format!("no indexed file under {}\n", render::path_token(scope));
            return Ok(answer.says(&line, Outcome::Nothing));
        }
        under
            .filter(|d| d.is_document() || linking.contains(&d.path))
            .map(|d| (d.path.clone(), d.unindexed))
            .collect()
    } else {
        vec![(scope.to_owned(), false)]
    };
    let mut rows = vec![];
    for (path, unindexed) in documents {
        if unindexed || files.check(&path, &mut answer.warnings)?.is_none() {
            unanswered.insert(render::path_token(&path));
            continue;
        }
        let (found, unsure) = super::drift::rows(files, &path, true, &mut answer.warnings)?;
        if unsure {
            unanswered.insert(render::path_token(&path));
        }
        rows.extend(found);
    }
    if rows.is_empty() {
        unanswered.extend(unread);
    }
    let summary = not_answered(unanswered);
    if rows.is_empty() {
        let line = if summary.is_empty() {
            let scope = if scope.is_empty() { "." } else { scope };
            format!("no drift in {}\n", render::path_token(scope))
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
    let (mut path, mut line) = (None, None);
    if let Some(Named::Indexed(named)) = &answer.named {
        path = Some(named.clone());
    } else if let Some((of, at)) = query.rsplit_once(':')
        && let Ok(at) = at.parse::<usize>()
        && let Some(Named::Indexed(of)) = named(files, of)?
    {
        (path, line) = (Some(of), Some(at));
    }
    let Some(path) = path else {
        return Ok(None);
    };
    let Some(doc) = files.check(&path, &mut answer.warnings)? else {
        let lines = not_answered(BTreeSet::from([render::path_token(&path)]));
        return Ok(Some(answer.says(&lines, Outcome::Answered)));
    };
    if !doc.is_document() {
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

/// What a query names as a path of the repository.
#[derive(Clone)]
pub(super) enum Named {
    /// A file the graph holds, as the graph writes it.
    Indexed(String),
    /// A file of the root that the graph does not hold.
    Disk(String),
    /// A folder, as the start of the paths under it; empty for the root.
    Folder(String),
}

/// What `written` names, however the path is written: in the root or with it (`\\?\` too), with either separator, with
/// `.`, `..` and a trailing slash, in another case.
pub(super) fn named(files: &Files, written: &str) -> Result<Option<Named>> {
    let Some(path) = relative(files.root, written) else {
        return Ok(None);
    };
    if path.is_empty() {
        return Ok(Some(Named::Folder(path)));
    }
    let (mut found, _) = find_file(files.c, &path)?;
    if let Some(file) = found.pop()
        && found.is_empty()
    {
        return Ok(Some(Named::Indexed(file)));
    }
    let as_on_disk = || files.root.disk_rel(&path).unwrap_or_else(|| path.clone());
    if files.root.is_file(&path).unwrap_or(false) {
        return Ok(Some(Named::Disk(as_on_disk())));
    }
    // a folder as the graph writes it where it holds files under it, else as the disk does
    let held: Option<String> = files
        .c
        .prepare_cached(
            "SELECT path FROM files WHERE folded_path >= ?1 AND folded_path < ?1 || char(1114111) LIMIT 1",
        )?
        .query_row([format!("{}/", crate::confine::fold_case(&path))], |r| r.get(0))
        .optional()?;
    let depth = path.split('/').count();
    let folder = held
        .map(|file| file.split('/').take(depth).collect::<Vec<_>>().join("/"))
        .or_else(|| files.root.is_dir(&path).unwrap_or(false).then(as_on_disk));
    Ok(folder.map(|folder| Named::Folder(format!("{folder}/"))))
}

/// The path below the root that `written` spells; empty for the root itself, none for what leaves it.
pub(super) fn relative(root: &Root, written: &str) -> Option<String> {
    let written = written.trim().replace('\\', "/");
    let written = written.strip_prefix("//?/").unwrap_or(&written);
    // `.` and `..` by the text, so that neither reaches the disk
    let mut parts: Vec<&str> = vec![];
    for part in written.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            "" if !parts.is_empty() => {}
            part => parts.push(part),
        }
    }
    let path = parts.join("/");
    let whole = root.path().to_string_lossy().replace('\\', "/");
    if crate::confine::fold_case(&path) == crate::confine::fold_case(whole.trim_end_matches('/')) {
        return Some(String::new());
    }
    if path.is_empty() {
        return (!written.starts_with('/')).then_some(path);
    }
    root.to_rel(&path).ok()
}

/// The line that says a file of the root is there and why the graph does not hold it.
pub(super) fn not_indexed(files: &Files, path: &str, warnings: &mut Warnings) -> Result<String> {
    let skipped = store::meta(files.c, "skipped")?;
    let skipped: Vec<(String, String)> = serde_json::from_str(skipped.as_deref().unwrap_or("[]"))
        .map_err(|e| StoreError::Corrupt(e.to_string()))?;
    // a file skipped as binary or missing is read again, and one that was too large may be small now: such a reason is
    // not repeated from the index
    let held = skipped.into_iter().find(|s| s.0 == path).map(|s| s.1);
    let held_before = held.is_some();
    let why = match held.filter(|why| match why.as_str() {
        "binary" | "missing" => false,
        "too_large" => !super::text::within_cap(files.root, path),
        _ => true,
    }) {
        Some(why) => why,
        None => match Rules::new(files.root).admit(path) {
            // one an index would not take is not said to wait for one
            Admission::Admitted => match super::disk::refused(files.root, path) {
                Some(why) => why.to_owned(),
                // it was there, and held no text or could not be found
                None if held_before => "changed since indexed".to_owned(),
                None => "new since indexed".to_owned(),
            },
            Admission::Ignored => "ignored".to_owned(),
            Admission::Skipped(why) => why.as_str().to_owned(),
            Admission::Unavailable => "unavailable".to_owned(),
        },
    };
    warnings.stale |= matches!(why.as_str(), "changed since indexed" | "new since indexed");
    Ok(format!(
        "not indexed ({why}): {}\n",
        render::path_token(path)
    ))
}

/// What there is to say of a query that no definition, link, word or line answers. It is the one place that says nothing
/// matches, and says so only where neither the graph, the text nor the disk has it.
pub(super) fn nothing(
    files: &mut Files,
    query: &str,
    named: Option<&Named>,
    warnings: &mut Warnings,
) -> Result<String> {
    match named {
        Some(Named::Disk(path)) => return not_indexed(files, path, warnings),
        Some(Named::Indexed(path)) => {
            // a link in a file that changed is not searched, so nothing is said of the links then
            let unsearched = super::links::unsearched(files, path, warnings)?;
            let path = render::path_token(path);
            return Ok(if unsearched.is_empty() {
                format!("no line names {path}, and no indexed link leads to it; try rg\n")
            } else {
                format!("no line names {path}; try rg\n{}", not_answered(unsearched))
            });
        }
        _ => {}
    }
    let name = query.trim();
    let name = name.strip_suffix("()").unwrap_or(name);
    let (mut held, mut data, mut declared) = (false, vec![], None);
    if !name.is_empty() {
        let mut found = Places {
            warnings: std::mem::take(warnings),
            ..Places::default()
        };
        let docs = text::load(files, &mut found)?;
        data = std::mem::take(&mut found.unread_data);
        *warnings = found.warnings;
        // no lines are listed, so more places are named
        declared = super::free::by_macro(files, &docs, name, render::UNREAD_SHOWN, warnings);
        for doc in docs {
            if text::occurrences(doc.text(), name).next().is_some() {
                held = true;
                // the graph may not have what the file defines now
                if doc.changed {
                    warnings.changed(&doc.path);
                }
                // nor what a file that no index reads defines
                if doc.info.role == crate::role::DATA && text::is_source(&doc.path) {
                    warnings.unread(&doc.path, "language not indexed");
                }
            }
        }
    }
    // nothing that was read has it: a data file that was not read may
    if !held {
        text::warn_of_data(files, &data, warnings)?;
    }
    // a bare word that the text holds is asked about as a name, although a folder bears it
    if let Some(Named::Folder(folder)) = named
        && (!held || query.contains(['/', '\\']))
    {
        let folder = if folder.is_empty() { "." } else { folder };
        return Ok(format!(
            "{} is a folder; view=drift reads one, the other views take a file or a name\n",
            render::path_token(folder)
        ));
    }
    Ok(match declared {
        // a macro call writes the declaration, so only the index is spoken for
        Some(at) if held => format!(
            "no definition of {} is indexed; a macro may define it: {at}; try rg\n",
            render::name_token(name)
        ),
        Some(at) => format!(
            "nothing matches {} in the index; a macro may define it: {at}; try rg\n",
            render::query_token(query)
        ),
        None if held => format!("no definition of {}; try rg\n", render::name_token(name)),
        None => format!("nothing matches {}; try rg\n", render::query_token(query)),
    })
}

/// The line that says which files an answer could not speak for; none when it could for all.
pub(super) fn not_answered(paths: BTreeSet<String>) -> String {
    if paths.is_empty() {
        return String::new();
    }
    // as many are named as a warning line names
    let more = paths.len().saturating_sub(render::UNREAD_SHOWN);
    let mut paths: Vec<String> = paths.into_iter().take(render::UNREAD_SHOWN).collect();
    if more > 0 {
        paths.push(format!("{more} more"));
    }
    format!("not answered for {}\n", paths.join(", "))
}

fn several(defs: &[Def]) -> Outcome {
    if defs.len() > 1 {
        Outcome::Several
    } else {
        Outcome::Answered
    }
}

/// `outline` and `drift` are asked about a file, and `drift` about a folder too.
fn of_file(files: &mut Files, answer: &mut Answer) -> Result<Reply> {
    let query = answer.asked.query;
    let view = answer.asked.view;
    let named = answer.named.clone();
    let path = &match named {
        Some(Named::Indexed(path)) => path,
        Some(Named::Folder(folder)) if view == View::Drift => return drift(files, answer, &folder),
        _ => {
            if let Some(def) = subject::find(files.c, query)?.defs.first() {
                let line = format!(
                    "{} is a definition in {}; view={} takes a file\n",
                    render::query_token(query),
                    render::path_token(&def.key.path),
                    view.as_str()
                );
                return Ok(answer.says(&line, Outcome::Nothing));
            }
            return answer.not_taken(files, query, named.as_ref());
        }
    };
    if view == View::Drift {
        return drift(files, answer, path);
    }
    // The graph says nothing sure about what is in a file that changed.
    if files.check(path, &mut answer.warnings)?.is_none() {
        let line = not_answered(BTreeSet::from([render::path_token(path)]));
        return Ok(answer.says(&line, Outcome::Answered));
    }
    let rows = super::outline::rows(files, path, &mut answer.warnings)?;
    let headings = !rows.is_empty() && rows.iter().all(|row| row.level == "heading");
    let what = if headings { "heading" } else { "definition" };
    let mut summary = format!("{}\n", render::plural(rows.len(), what));
    // of a file that is not read there is nothing to count
    if rows.is_empty() && answer.warnings.unread.contains_key("language not indexed") {
        summary = String::new();
    }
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
    let (from, to) = query.split_once("->").unwrap_or_default();
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() || to.is_empty() {
        let line = "view=path takes A -> B, two definitions\n";
        return Ok(answer.says(line, Outcome::Nothing));
    }
    let (a, b) = (subject::find(files.c, from)?, subject::find(files.c, to)?);
    for (side, subject) in [(from, &a), (to, &b)] {
        if subject.defs.is_empty() {
            let named = named(files, side)?;
            return answer.not_taken(files, side, named.as_ref());
        }
    }
    let ends = [
        (answer.about(files, &a)?, a.defs.len()),
        (answer.about(files, &b)?, b.defs.len()),
    ];
    let found = super::path::find(files, &a, &b, &mut answer.warnings)?;
    // either end that one name matches several definitions for says so, whatever the graph then finds
    let outcome = if a.defs.len() > 1 || b.defs.len() > 1 {
        Outcome::Several
    } else {
        Outcome::Answered
    };
    // the lines of both ends with at most `most` definitions of each, the others counted
    let lines = |most: usize| -> Vec<String> {
        ends.iter()
            .flat_map(|(lines, defs)| {
                let left = defs.saturating_sub(most);
                let more = (left > 0).then(|| format!("{left} more"));
                // after the definitions come the notes about them, which stay
                let notes = lines[*defs..].iter().cloned();
                lines[..*defs - left]
                    .iter()
                    .cloned()
                    .chain(more)
                    .chain(notes)
            })
            .collect()
    };
    let render = |lines: &[String]| match &found {
        super::path::Found::Routes {
            shown,
            count,
            more,
            rest,
        } => routes(answer, lines, shown, (*count, *more), rest),
        super::path::Found::Unlinked { rows, count } => {
            let name =
                |subject: &Subject| render::name_token(&subject::display(&subject.defs[0].key));
            let mut text = lines.join("\n") + "\n";
            let _ = writeln!(text, "no linked path from {} to {}", name(&a), name(&b));
            if *count > 0 {
                let ends = render::plural(*count, "open end");
                let _ = writeln!(text, "{ends}, nearest first:");
            }
            for row in rows {
                let _ = writeln!(text, "{row}");
            }
            answer.says(&text, outcome).text
        }
    };
    // Every definition while that fits, then fewer: the routes, or what says none was found, are not given up for them.
    // One of each end stays: a count alone would not say what was asked about.
    let mut text = String::new();
    for most in std::iter::once(usize::MAX).chain((1..=subject::NAMED_SHOWN).rev()) {
        text = render(&lines(most));
        if text.chars().count() <= answer.asked.budget {
            break;
        }
    }
    Ok(Reply { text, outcome })
}

/// As many routes as fit, with source lines while they do.
fn routes(
    answer: &Answer,
    lines: &[String],
    shown: &[(usize, String, Vec<Row>)],
    (count, more): (usize, bool),
    rest: &[Vec<String>],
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
        for (i, (hops, goal, rows)) in shown.iter().take(routes).enumerate() {
            let _ = writeln!(
                text,
                "route {} of {of}, {}:{goal}",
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
        for line in &rest[routes - 1] {
            let _ = writeln!(text, "{line}");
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
        .unwrap_or_else(|| render(1, false))
}
