//! The answers without a view (spec 0003, "Without `view`" and "A name without a definition"): a definition with its
//! body, documents and users, and a name no definition has, from the text.

use super::listing::{Listing, Row};
use super::places::{Places, edges_to, level_of, owner, rank};
use super::source::{Files, Warnings};
use super::subject::{self, Def, Subject};
use super::text::{is_source, load, occurrences};
use super::views::{self, Named};
use super::*;
use crate::role;
use std::fmt::Write as _;

/// Definitions listed as starting with a name before the rest is only counted.
const PREFIXED: usize = 10;
/// Definitions shown with their bodies.
pub(super) const BODIES: usize = 3;
/// Lines of one body, and characters of all bodies, before the rest is named by its lines.
const BODY_LINES: usize = 30;
const BODY_CHARS: usize = 4000;

/// Whether the query reads as a name: one token that holds a capital letter, a digit, `_`, `-` or `.`, and is no path.
pub(super) fn is_name(query: &str) -> bool {
    !query.contains(|c: char| c.is_whitespace() || c == '/' || c == '\\')
        && query
            .chars()
            .any(|c| c.is_uppercase() || c.is_ascii_digit() || "_-.".contains(c))
}

/// The definitions whose names start with `name` and go on, in the order of the roles.
fn starting_with(c: &Connection, name: &str) -> Result<Vec<Def>> {
    let mut statement = c.prepare_cached(&format!(
        "SELECT s.path, s.kind, s.qualified_name, s.ordinal FROM symbols AS s JOIN files AS f ON f.path = s.path
         WHERE s.name > ?1 AND s.name < ?1 || char(1114111) AND f.role <> 'data' AND NOT {}
         ORDER BY s.name, s.path, s.name_start",
        local_sql("s")
    ))?;
    let keys: Vec<Key> = statement
        .query_map([name], |r| {
            Ok(Key {
                path: r.get(0)?,
                kind: r.get(1)?,
                qualified_name: r.get(2)?,
                ordinal: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut defs = vec![];
    for key in keys.iter().filter(|k| !is_binding(&k.kind)) {
        defs.extend(subject::def_of(c, key)?);
    }
    defs.sort_by_key(|d| rank(&d.role));
    Ok(defs)
}

/// What an answer without a view says where it names a definition and no user of it.
pub(super) const NO_USER: &str =
    "no user listed; view=users of a name lists the lines that are not linked";

/// Definitions with the level of the best link of each, and the files whose links could not be read.
pub(super) type Users = (Vec<(&'static str, Def)>, BTreeSet<String>);

/// The definitions that use one of `keys` through a link, each with the level of its best one: proven ones first,
/// then those a link only may lead from.
pub(super) fn users(files: &mut Files, keys: &[&Key], warnings: &mut Warnings) -> Result<Users> {
    const LEVELS: [&str; 3] = ["exact", "scoped", "possible"];
    let c = files.c;
    let mut owners = Owners::default();
    let mut best: BTreeMap<Key, usize> = BTreeMap::new();
    let mut unread = BTreeSet::new();
    for edge in edges_to(c, keys)? {
        // no stored link of a file that changed, and a document or an import uses nothing
        let Some(doc) = files.check(&edge.path, warnings)? else {
            if edge.kind != "imports" && !edge.kind.starts_with("doc_") {
                unread.insert(render::path_token(&edge.path));
            }
            continue;
        };
        if edge.kind == "imports" || [role::DOCUMENT, role::DATA].contains(&doc.info.role.as_str())
        {
            continue;
        }
        let level = if edge.status == "resolved" {
            level_of(&edge.decider)
        } else {
            "possible"
        };
        let level = LEVELS.iter().position(|l| *l == level).unwrap_or(2);
        if let Some(user) = owner(c, &mut owners, &edge.path, edge.start, edge.end)?
            && !keys.contains(&&user)
        {
            let kept = best.entry(user).or_insert(level);
            *kept = (*kept).min(level);
        }
    }
    let mut users = vec![];
    for (key, level) in best {
        if let Some(def) = subject::def_of(c, &key)? {
            users.push((LEVELS[level], level, def));
        }
    }
    users.sort_by(|a, b| {
        (a.1, rank(&a.2.role), &a.2.key.path, a.2.name_start).cmp(&(
            b.1,
            rank(&b.2.role),
            &b.2.key.path,
            b.2.name_start,
        ))
    });
    Ok((users.into_iter().map(|u| (u.0, u.2)).collect(), unread))
}

/// The lines documents mention `name` on, one row for each document with the number of lines it holds.
fn mentions(files: &mut Files, name: &str, found: &mut Places) -> Result<Vec<(String, usize)>> {
    let mut docs = load(files, found)?;
    docs.retain(|d| d.info.role == role::DOCUMENT);
    let mut rows = vec![];
    for doc in docs {
        let lines: BTreeSet<usize> = occurrences(doc.text(), name)
            .map(|at| doc.line(at))
            .collect();
        if !lines.is_empty() {
            // the lines are those of the file as it is now
            if doc.changed {
                found.warnings.changed(&doc.path);
            }
            let lines: Vec<usize> = lines.into_iter().collect();
            let row = format!(
                "  document  {}:{}",
                render::path_token(&doc.path),
                render::numbers(&lines)
            );
            rows.push((row, lines.len()));
        }
    }
    Ok(rows)
}

/// The answer about definitions asked without a view: their lines with the first bodies, those whose names start with
/// theirs, the documents that mention the name, and the definitions that use them. The first body comes before the
/// documents, the documents before the users, and the users before the other bodies.
pub(super) fn overview(
    files: &mut Files,
    subject: &Subject,
    header: impl Fn(bool) -> String,
    mut warnings: Warnings,
    budget: usize,
) -> Result<Reply> {
    let name = subject.defs[0].name.clone();
    let mut definitions = vec![];
    let mut bodies = Bodies::default();
    for (i, def) in subject.defs.iter().enumerate() {
        let line = subject::line(files, def, &mut warnings)?;
        let body = if i < BODIES {
            bodies.of(files, def, &mut warnings)?
        } else {
            vec![]
        };
        definitions.push((line, body));
    }
    let mut notes = subject::notes(files, subject, &mut warnings)?;
    let bound = subject::bindings(files, subject, &mut warnings)?;
    let mut keys: Vec<&Key> = subject.targets().into_iter().map(|t| t.0).collect();
    keys.extend(bound.iter().map(|b| &b.key));
    let (users, unread) = users(files, &keys, &mut warnings)?;
    notes.extend(bound.iter().filter_map(|b| b.note.clone()));
    let also = prefixed(files, &name, "also starting with it:", &mut warnings)?;
    let mut found = Places {
        warnings,
        ..Places::default()
    };
    let documents = mentions(files, &name, &mut found)?;
    let mut used = vec![];
    for (level, def) in &users {
        let line = subject::line(files, def, &mut found.warnings)?;
        used.push(format!("{line}  {level}"));
    }
    let mut warned = String::new();
    for line in render::warning_lines(&found.warnings, |_| false, true) {
        let _ = writeln!(warned, "{line}");
    }

    let length = |line: &String| line.chars().count() + 1;
    let head = header(found.warnings.stale);
    let must: usize = definitions.iter().map(|d| length(&d.0)).sum::<usize>()
        + notes.iter().chain(&also).map(length).sum::<usize>();
    // room for the heads of the sections and the lines that say what was left out
    let mut left =
        budget.saturating_sub(head.chars().count() + warned.chars().count() + must + 300);
    let mut take = |line: &String| {
        let takes = length(line);
        let fits = takes <= left;
        left = if fits { left - takes } else { 0 };
        fits
    };
    let mut take_body = |body: &Vec<String>| body.iter().all(&mut take);
    let first = definitions.first().is_some_and(|d| take_body(&d.1));
    let documented = documents.iter().take_while(|row| take(&row.0)).count();
    let listed = used.iter().take_while(|line| take(line)).count();
    let others: Vec<bool> = definitions
        .iter()
        .skip(1)
        .map(|d| d.1.iter().all(&mut take))
        .collect();

    let mut text = head;
    let mut line = |l: &str| {
        text.push_str(l);
        text.push('\n');
    };
    for (i, (definition, body)) in definitions.iter().enumerate() {
        line(definition);
        if if i == 0 { first } else { others[i - 1] } {
            body.iter().for_each(|l| line(l));
        }
    }
    notes.iter().chain(&also).for_each(|l| line(l));
    if documented > 0 {
        line("documents:");
        documents[..documented].iter().for_each(|row| line(&row.0));
    }
    if !used.is_empty() {
        line(&format!(
            "users: {}",
            render::plural(used.len(), "definition")
        ));
        used[..listed].iter().for_each(|l| line(l));
        if listed < used.len() {
            let rest = render::plural(used.len() - listed, "user");
            line(&rest.replacen(' ', " more ", 1));
        }
    } else {
        line(NO_USER);
    }
    text += &views::not_answered(unread);
    text += &warned;
    if documented < documents.len() {
        let lines: usize = documents[documented..].iter().map(|row| row.1).sum();
        let _ = writeln!(
            text,
            "cut: dropped further documents; lines of one file: rg -n -w NAME FILE\nomitted 0 uses, {}",
            render::plural(lines, "other line")
        );
    }
    Ok(Reply {
        text: if text.chars().count() > budget {
            render::truncate(&text, budget)
        } else {
            text
        },
        outcome: if subject.defs.len() > 1 {
            Outcome::Several
        } else {
            Outcome::Answered
        },
    })
}

/// The section that lists the definitions starting with `name`, under `head`; nothing when there is none.
fn prefixed(
    files: &mut Files,
    name: &str,
    head: &str,
    warnings: &mut Warnings,
) -> Result<Vec<String>> {
    let defs = starting_with(files.c, name)?;
    if defs.is_empty() {
        return Ok(vec![]);
    }
    let mut lines = vec![head.to_owned()];
    for def in defs.iter().take(PREFIXED) {
        lines.push(subject::line(files, def, warnings)?);
    }
    if defs.len() > PREFIXED {
        lines.push(format!("{} more", defs.len() - PREFIXED));
    }
    Ok(lines)
}

/// The bodies of definitions, one after another, sharing what bodies may take of an answer.
pub(super) struct Bodies {
    left: usize,
}

impl Default for Bodies {
    fn default() -> Self {
        Bodies { left: BODY_CHARS }
    }
}

impl Bodies {
    /// The lines of `def`, and where the rest is when not all of them are shown. A data file is never quoted, and a
    /// file that changed since it was indexed gives no body: its lines are not where the graph has them.
    pub fn of(
        &mut self,
        files: &mut Files,
        def: &Def,
        warnings: &mut Warnings,
    ) -> Result<Vec<String>> {
        let Some(doc) = files.check(&def.key.path, warnings)? else {
            return Ok(vec![]);
        };
        if doc.info.role == role::DATA {
            return Ok(vec![]);
        }
        let first = files.stored_line(&def.key.path, def.item.0)?;
        let last = files.stored_line(&def.key.path, (def.item.1 - 1).max(def.item.0))?;
        let mut lines = vec![];
        for n in first..=last {
            let line = format!("    {n}  {}", render::body_line(&doc, n));
            if n - first == BODY_LINES || line.len() > self.left {
                lines.push(format!(
                    "the rest of {}: {}:{n}-{last}",
                    render::name_token(&subject::display(&def.key)),
                    render::path_token(&def.key.path)
                ));
                break;
            }
            self.left -= line.len();
            lines.push(line);
        }
        Ok(lines)
    }
}

/// The answer about a name no definition has: the definitions that start with it, then the lines that contain it, as
/// rows under their files. Nothing when there is neither.
pub(super) fn text(
    files: &mut Files,
    query: &str,
    named: Option<&Named>,
    header: impl Fn(bool) -> String,
    seen: &mut Warnings,
    budget: usize,
) -> Result<Option<Reply>> {
    let mut warnings = seen.clone();
    // a path is looked for as the graph writes paths
    let path = match named {
        Some(Named::Indexed(path) | Named::Disk(path)) => Some(path.clone()),
        _ => None,
    };
    let name = path
        .as_deref()
        .unwrap_or_else(|| query.strip_suffix("()").unwrap_or(query));
    let mut lines = vec![];
    if path.is_none() {
        lines = prefixed(
            files,
            name,
            "definitions that start with it:",
            &mut warnings,
        )?;
    }
    let mut unindexed = false;
    let mut found = Places {
        warnings,
        ..Places::default()
    };
    let mut docs = load(files, &mut found)?;
    docs.sort_by_key(|d| rank(&d.info.role));
    let (mut rows, mut data) = (vec![], (0, 0));
    let mut owners = Owners::default();
    for doc in &docs {
        let mut at: BTreeMap<usize, usize> = BTreeMap::new();
        for offset in occurrences(doc.text(), name) {
            at.entry(doc.line(offset)).or_insert(offset);
        }
        if at.is_empty() {
            continue;
        }
        if doc.changed {
            found.warnings.changed(&doc.path);
        }
        if doc.info.role == role::DATA {
            if is_source(&doc.path) {
                found.warnings.unread(&doc.path, "language not indexed");
            } else {
                data = (data.0 + at.len(), data.1 + 1);
            }
            continue;
        }
        unindexed |= doc.unindexed;
        let level = if doc.unindexed {
            "text, not indexed (too_large)"
        } else {
            "text"
        };
        for (line, start) in at {
            // the definition around the line, where the graph still knows the lines of the file
            let around = if doc.changed || doc.unindexed {
                None
            } else {
                let end = offset_of(start + name.len());
                owner(files.c, &mut owners, &doc.path, offset_of(start), end)?
            };
            let around = around.map_or_else(|| "-".to_owned(), |k| subject::display(&k));
            rows.push(Row {
                file: render::path_token(&doc.path),
                name: render::name_token(&around),
                lines: vec![line],
                level: level.to_owned(),
                target: String::new(),
                source: render::source(doc, line),
            });
        }
    }
    if rows.is_empty() && lines.is_empty() && data.0 == 0 {
        // what this look met still holds for the answer that comes instead
        seen.index_unknown |= found.warnings.index_unknown;
        return Ok(None);
    }
    if !rows.is_empty() {
        lines.push("lines that contain it:".to_owned());
    }
    let shown = render::name_token(name);
    match (&path, lines.first_mut()) {
        (Some(path), Some(head)) => {
            *head = format!("lines that name {}:", render::path_token(path))
        }
        (None, Some(head)) => {
            let indexed = if unindexed { "indexed " } else { "" };
            *head = format!("no {indexed}definition of {shown}; {head}");
        }
        (_, None) => {}
    }
    if let Some(Named::Disk(path)) = named {
        lines.insert(0, views::not_indexed(files, path)?.trim_end().to_owned());
    }
    let mut head = header(found.warnings.stale);
    for line in &lines {
        let _ = writeln!(head, "{line}");
    }
    let files_listed: HashSet<&str> = rows.iter().map(|r| r.file.as_str()).collect();
    let tail = |cut: bool| {
        let mut tail = String::new();
        if data.0 > 0 {
            let _ = writeln!(
                tail,
                "data files: {} in {}, not quoted",
                render::plural(data.0, "line"),
                render::plural(data.1, "file")
            );
        }
        let listed = |path: &str| files_listed.contains(render::path_token(path).as_str());
        for line in render::warning_lines(&found.warnings, listed, cut) {
            let _ = writeln!(tail, "{line}");
        }
        tail
    };
    let text = Listing {
        head: &head,
        rows: &rows,
        tail: &tail(false),
        cut_tail: &tail(true),
        uses: true,
    }
    .fit(budget);
    Ok(Some(Reply {
        text,
        outcome: Outcome::Answered,
    }))
}

fn offset_of(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
