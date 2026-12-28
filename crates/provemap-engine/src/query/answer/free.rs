//! The answers without a view (spec 0003, "Without `view`" and "A name without a definition"): a definition with its
//! body, documents and users, and a name no definition has, from the text.

use super::outline::{declares, writing};
use super::places::{Places, Use, edges_to, indirect, level_of, owner, rank};
use super::source::{Doc, Files, Warnings};
use super::subject::{self, Def, Subject};
use super::text::{classify, is_source, load, load_of, occurrences, warn_of_data};
use super::views::{self, Named};
use super::*;
use crate::role;
use std::fmt::Write as _;
use std::sync::Arc;

/// Definitions listed as starting with a name before the rest is only counted.
const PREFIXED: usize = 10;
/// Definitions shown with their bodies.
pub(super) const BODIES: usize = 3;
/// Lines of one body, and characters of all bodies, before the rest is named by its lines.
const BODY_LINES: usize = 30;
const BODY_CHARS: usize = 4000;

/// Rows of links among the definitions listed, and of files that reach them, before the rest is counted.
pub(super) const LINKS: usize = 10;
const REACHING: usize = 5;

/// Which of the definitions listed uses which: a row for a caller, a callee and a level, proven ones first, then in the
/// order the callers are listed. A site is that of the innermost definition listed around it; a definition and what is
/// inside it make no pair. `targets` are the keys a link may lead to, each with the index of its definition.
pub(super) fn among(
    files: &mut Files,
    defs: &[Def],
    targets: &[(&Key, usize)],
    warnings: &mut Warnings,
) -> Result<Vec<String>> {
    let keys: Vec<&Key> = targets.iter().map(|t| t.0).collect();
    let holds = |outer: &Def, start: i64, end: i64| outer.item.0 <= start && end <= outer.item.1;
    // whether one of the two is the other, or a member of it
    let own = |a: &Def, b: &Def| {
        let member = |outer: &Key, inner: &Key| {
            (inner.qualified_name.strip_prefix(&outer.qualified_name))
                .is_some_and(|rest| rest.starts_with("::") || rest.starts_with('.'))
        };
        a.key.path == b.key.path
            && (holds(a, b.item.0, b.item.1)
                || holds(b, a.item.0, a.item.1)
                || member(&a.key, &b.key)
                || member(&b.key, &a.key))
    };
    // not proven, the caller and the callee by their places in the list, and the level
    let mut pairs: BTreeMap<(bool, usize, usize, &str), BTreeSet<usize>> = BTreeMap::new();
    for edge in edges_to(files.c, &keys)? {
        if edge.kind == "imports" || edge.kind.starts_with("doc_") {
            continue;
        }
        let Some(caller) = (0..defs.len())
            .filter(|&i| defs[i].key.path == edge.path && holds(&defs[i], edge.start, edge.end))
            .min_by_key(|&i| defs[i].item.1 - defs[i].item.0)
        else {
            continue;
        };
        let callee = targets[edge.to].1;
        // no stored link of a file that changed
        if own(&defs[caller], &defs[callee]) || files.check(&edge.path, warnings)?.is_none() {
            continue;
        }
        let proven = edge.status == "resolved";
        let level = if proven {
            level_of(&edge.decider)
        } else {
            "possible"
        };
        let line = files.stored_line(&edge.path, edge.start)?;
        (pairs.entry((!proven, caller, callee, level)).or_default()).insert(line);
    }
    let names: Vec<String> = (defs.iter())
        .map(|d| render::name_token(&subject::display(&d.key)))
        .collect();
    let mut rows = vec![];
    for ((_, caller, callee, level), lines) in pairs {
        let lines: Vec<usize> = lines.into_iter().collect();
        let mut row = format!(
            "  {} -> {}  {}:{}  {level}",
            names[caller],
            names[callee],
            render::path_token(&defs[caller].key.path),
            render::numbers(&lines)
        );
        // of two definitions listed under one name, which one the row leads to
        if names.iter().filter(|name| **name == names[callee]).count() > 1 {
            let at = super::uses::place(files, &defs[callee].key, warnings)?;
            let _ = write!(row, "  ->{at}");
        }
        rows.push(row);
    }
    Ok(rows)
}

/// What reaches the definitions of `targets` through their users, by proven links: the line that counts the
/// definitions, and a row for each of their files, those of tests first.
pub(super) fn reach(
    files: &mut Files,
    targets: &[(Key, usize)],
    warnings: &mut Warnings,
) -> Result<(String, Vec<String>)> {
    let mut found = Places {
        warnings: std::mem::take(warnings),
        ..Places::default()
    };
    let walked = indirect(files.c, files, targets, &mut found);
    *warnings = std::mem::take(&mut found.warnings);
    walked?;
    let tests = rank(role::TEST);
    let count = found.indirect.len();
    if count == 0 {
        return Ok((
            "reached through them: 0 definitions by proven links".into(),
            vec![],
        ));
    }
    let head = format!(
        "reached through them: {}, {} of them in tests",
        render::plural(count, "definition"),
        found.indirect.iter().filter(|u| u.cut == tests).count()
    );
    // of each file whether it is not one of tests, and how many
    let mut by: BTreeMap<&str, (bool, usize)> = BTreeMap::new();
    for user in &found.indirect {
        // a file with a test among them stands with the tests
        let file = by.entry(&user.path).or_insert((true, 0));
        file.0 &= user.cut != tests;
        file.1 += 1;
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|&(path, (other, n))| (other, std::cmp::Reverse(n), path));
    let mut rows: Vec<String> = (by.iter().take(REACHING))
        .map(|&(path, (_, n))| {
            let path = render::path_token(path);
            format!("  {path}  {}", render::plural(n, "definition"))
        })
        .collect();
    if by.len() > REACHING {
        rows.push(format!("{} more files", by.len() - REACHING));
    }
    Ok((head, rows))
}

/// Whether the query is one word: one token, no path, that holds a letter or a digit.
pub(super) fn is_word(query: &str) -> bool {
    !query.contains(|c: char| c.is_whitespace() || c == '/' || c == '\\')
        && query.chars().any(char::is_alphanumeric)
}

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

/// What an answer without a view says where none of the definitions it lists uses another.
pub(super) const NO_LINK: &str = "no link among them";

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
        if edge.kind == "imports" || doc.is_document() || doc.info.role == role::DATA {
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
pub(super) fn mentions(
    files: &mut Files,
    name: &str,
    documents_only: bool,
    found: &mut Places,
) -> Result<Vec<(String, usize)>> {
    let mut docs = load_of(files, found, documents_only)?;
    docs.retain(|d| d.is_document());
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
    let targets = subject.targets();
    let links = if subject.defs.len() > 1 {
        among(files, &subject.defs, &targets, &mut warnings)?
    } else {
        vec![]
    };
    let reached = if users.is_empty() {
        None
    } else {
        let targets: Vec<(Key, usize)> = targets.iter().map(|&(k, i)| (k.clone(), i)).collect();
        Some(reach(files, &targets, &mut warnings)?)
    };
    let mut found = Places {
        warnings,
        ..Places::default()
    };
    let documents = mentions(files, &name, false, &mut found)?;
    let mut used = vec![];
    for (level, def) in &users {
        let line = subject::line(files, def, &mut found.warnings)?;
        used.push(format!("{line}  {level}"));
    }
    let mut warned = views::not_answered(unread);
    for line in render::warning_lines(&found.warnings, |_| false, true) {
        let _ = writeln!(warned, "{line}");
    }

    let head = header(found.warnings.stale);
    // behind the files, a statement that there is none takes a line more
    let behind = !head.trim_end().ends_with(", current");
    let length =
        |line: &String| line.chars().count() + 1 + render::qualifier_room(behind, line.as_str());
    let no_link = subject.defs.len() > 1 && links.is_empty();
    let stated = [
        no_link.then_some(NO_LINK),
        users.is_empty().then_some(NO_USER),
    ];
    let must: usize = definitions.iter().map(|d| length(&d.0)).sum::<usize>()
        + notes.iter().chain(&also).map(length).sum::<usize>()
        + (stated.into_iter().flatten())
            .map(|line| render::qualifier_room(behind, line))
            .sum::<usize>();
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
    let linked = links.iter().take(LINKS).take_while(|row| take(row)).count();
    let reaching = reached.as_ref().map(|(head, rows)| {
        let head = take(head).then_some(head);
        head.map(|head| (head, rows.iter().take_while(|row| take(row)).count()))
    });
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
    // whether the source of a definition is not shown: it did not fit, or it came after those that get one
    let mut unshown = false;
    for (i, (definition, body)) in definitions.iter().enumerate() {
        line(definition);
        if if i == 0 { first } else { others[i - 1] } {
            body.iter().for_each(|l| line(l));
            unshown |= i >= BODIES && subject.defs[i].role != role::DATA;
        } else {
            unshown = true;
        }
    }
    notes.iter().chain(&also).for_each(|l| line(l));
    if linked > 0 {
        line("links among them:");
        links[..linked].iter().for_each(|l| line(l));
        if linked < links.len() {
            let rest = render::plural(links.len() - linked, "link");
            line(&rest.replacen(' ', " more ", 1));
        }
    } else if no_link {
        line(NO_LINK);
    }
    if let (Some((_, rows)), Some(Some((head, kept)))) = (&reached, reaching) {
        line(head);
        rows[..kept].iter().for_each(|row| line(row));
    }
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
    text += &warned;
    let mut dropped = vec![];
    if unshown {
        dropped.push("source lines");
    }
    // the rows past the bound are counted where they stand; those that did not fit are a part of the answer left out
    if linked < links.len().min(LINKS) {
        dropped.push("further links");
    }
    if documented < documents.len() {
        dropped.push("further documents");
    }
    // the section of the reach that lost a row, or its head
    if let (Some((_, rows)), Some(kept)) = (&reached, reaching)
        && kept.is_none_or(|(_, kept)| kept < rows.len())
    {
        dropped.push("reach (view=impact)");
    }
    if !dropped.is_empty() {
        let dropped = dropped.join(", ");
        let _ = writeln!(
            text,
            "cut: dropped {dropped}; lines of one file: rg -n -w NAME FILE"
        );
    }
    if documented < documents.len() {
        let lines: usize = documents[documented..].iter().map(|row| row.1).sum();
        let _ = writeln!(
            text,
            "omitted 0 uses, {}",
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
    let docs = load(files, &mut found)?;
    let mut owners = Owners::default();
    // whether a line of some file has the name itself
    let mut held = false;
    // the lines are placed as the uses of a definition are, so that the answer is cut as one of `users` is
    for doc in &docs {
        let mut at: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for offset in occurrences(doc.text(), name) {
            at.entry(doc.line(offset)).or_default().push(offset);
        }
        if at.is_empty() {
            continue;
        }
        held = true;
        if doc.changed {
            found.warnings.changed(&doc.path);
        }
        if doc.info.role == role::DATA {
            if is_source(&doc.path) {
                found.warnings.unread(&doc.path, "language not indexed");
            } else {
                found.data = (found.data.0 + at.len(), found.data.1 + 1);
            }
            continue;
        }
        unindexed |= doc.unindexed;
        let level = if doc.unindexed {
            render::UNINDEXED
        } else {
            "text"
        };
        for (line, starts) in at {
            // the definition around the line, where the graph still knows the lines of the file
            let around = if doc.changed || doc.unindexed {
                None
            } else {
                let end = offset_of(starts[0] + name.len());
                owner(files.c, &mut owners, &doc.path, offset_of(starts[0]), end)?
            };
            let around = around.map_or_else(|| "-".to_owned(), |k| subject::display(&k));
            // a comment, a string, a document or an import on every place of the line: no use of it
            let other = doc.is_document()
                || starts
                    .iter()
                    .all(|&at| matches!(classify(files, doc, at), Ok(_) | Err(("import", _))));
            found.uses.insert(
                (rank(&doc.info.role), doc.path.clone(), line),
                Use {
                    owners: [around].into(),
                    level,
                    which: BTreeSet::new(),
                    test: doc.in_test(starts[0]),
                    source: render::source(doc, line),
                    other,
                },
            );
        }
    }
    // a folder is no name where the text does not hold the word itself: one that only starts with it is another
    let folder = matches!(named, Some(Named::Folder(_))) && !is_name(query);
    if found.uses.is_empty() && lines.is_empty() && found.data.0 == 0 || folder && !held {
        warn_of_data(files, &found.unread_data, &mut found.warnings)?;
        // what this look could not read still holds for the answer that comes instead
        *seen = found.warnings;
        return Ok(None);
    }
    if !found.uses.is_empty() {
        lines.push("lines that contain it:".to_owned());
    }
    let shown = render::name_token(name);
    match (&path, lines.first_mut()) {
        (Some(path), Some(head)) => {
            *head = format!("lines that name {}:", render::path_token(path))
        }
        (None, Some(head)) => {
            // the lines are listed below, so the head takes no more of their room than one place
            let declared = by_macro(files, &docs, name, 1, &mut found.warnings);
            // beside a file that changed, only of the index is it known
            let indexed = unindexed || found.warnings.behind();
            match declared {
                None => {
                    let indexed = if indexed { "indexed " } else { "" };
                    *head = format!("no {indexed}definition of {shown}; {head}");
                }
                // a macro call writes the declaration, so it is not said that there is none
                Some(at) => {
                    let what = if indexed {
                        format!("no indexed definition of {shown}")
                    } else {
                        format!("no definition of {shown} is indexed")
                    };
                    let section =
                        std::mem::replace(head, format!("{what}; a macro may define it: {at}"));
                    lines.insert(1, section);
                }
            }
        }
        (_, None) => {}
    }
    if let Some(Named::Disk(path)) = named {
        lines.insert(
            0,
            views::not_indexed(files, path, &mut found.warnings)?
                .trim_end()
                .to_owned(),
        );
    }
    let mut head = header(found.warnings.stale);
    for line in &lines {
        let _ = writeln!(head, "{line}");
    }
    Ok(Some(Reply {
        text: render::fit(&head, &found, None, budget),
        outcome: Outcome::Answered,
    }))
}

/// The lines of Rust where the tokens of a macro call write a declaration of the name that `query` asks for, as an
/// answer names them, `most` of them, the rest counted: the graph does not have what such a call declares, so this
/// proves no definition. None where no call writes one.
pub(super) fn by_macro(
    files: &Files,
    docs: &[Arc<Doc>],
    query: &str,
    most: usize,
    warnings: &mut Warnings,
) -> Option<String> {
    let (file, name) = match file_form(query) {
        Some((file, name)) => (Some(fold_case(&file.replace('\\', "/"))), name),
        None => (None, query),
    };
    let mut parts = name
        .rsplit(['.', ':'])
        .filter(|part| !part.is_empty())
        .map(|part| part.strip_prefix("r#").unwrap_or(part));
    let name = parts.next()?;
    // the type or module a longer name puts it in: a file whose text and path do not name that holds no part of it
    let owner = parts
        .next()
        .filter(|&owner| !matches!(owner, "crate" | "self" | "super" | "Self"));
    let writing = writing(name);
    let mut found: Vec<(u8, &Doc, BTreeSet<usize>)> = vec![];
    for doc in docs {
        let asked = file.as_ref().is_none_or(|file| {
            let path = fold_case(&doc.path);
            path == *file || path.ends_with(&format!("/{file}"))
        });
        let owned = owner.is_none_or(|owner| {
            occurrences(doc.text(), owner).next().is_some()
                || doc.path.split(['/', '.']).any(|part| part == owner)
        });
        // the text is looked through before it is parsed
        if doc.info.language != "rust"
            || doc.info.role == role::DATA
            || !asked
            || !owned
            || !writing.is_match(doc.text())
        {
            continue;
        }
        let lex = files.lex(doc);
        let mut lines = BTreeSet::new();
        for &(from, to) in &lex.calls {
            declares(doc.text(), lex, from, to, |at, declared| {
                if declared == name {
                    lines.insert(doc.line(at));
                }
                false
            });
        }
        if !lines.is_empty() {
            found.push((rank(&doc.info.role), doc, lines));
        }
    }
    found.sort_by(|a, b| (a.0, &a.1.path).cmp(&(b.0, &b.1.path)));
    let all: usize = found.iter().map(|f| f.2.len()).sum();
    let (mut left, mut parts) = (most, vec![]);
    for (_, doc, lines) in found {
        // the lines are those of the file as it is now
        if doc.changed {
            warnings.changed(&doc.path);
        }
        let lines: Vec<usize> = lines.into_iter().take(left).collect();
        left -= lines.len();
        if !lines.is_empty() {
            let path = render::path_token(&doc.path);
            parts.push(format!("{path}:{}", render::numbers(&lines)));
        }
    }
    if all > most {
        parts.push(format!("{} more", all - most));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn offset_of(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
