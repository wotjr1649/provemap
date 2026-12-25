//! `view=drift`: the references of a document that no longer hold, each with why.

use super::listing::Row;
use super::places::{Places, level_of, why};
use super::source::{Doc, Files, Warnings};
use super::views::{self, Named};
use super::*;
use std::sync::Arc;

fn what(reason: &str) -> &'static str {
    match reason {
        "missing_file" => "file not found",
        "missing_anchor" => "anchor not found",
        "case_mismatch" => "case differs",
        "line_out_of_range" => "line out of range",
        _ => "target not found",
    }
}

/// What the files as they are say of a reference the graph could not follow.
enum Now {
    /// It is broken, and why.
    Broken(&'static str),
    /// What it names is there after all, although the graph has no link to it.
    Held,
    /// A file changed since indexing may hold it.
    Unknown,
    /// What it names is there, but not looked into, and nothing says it changed.
    Unchecked,
}

/// The files that are not what the graph was built from, new ones included.
fn behind<'f>(files: &'f mut Files, warnings: &mut Warnings) -> Result<&'f [Arc<Doc>]> {
    if files.behind.is_none() {
        let mut found = Places {
            warnings: std::mem::take(warnings),
            ..Places::default()
        };
        let docs = super::text::load(files, &mut found)?;
        *warnings = found.warnings;
        files.behind = Some(docs.into_iter().filter(|d| d.changed).collect());
    }
    Ok(files.behind.as_deref().unwrap_or_default())
}

/// A reference written in `from` that the graph could not follow: `name` as written, a link or a mention.
fn now(
    files: &mut Files,
    from: &str,
    link: bool,
    name: &str,
    reason: &str,
    warnings: &mut Warnings,
) -> Result<Now> {
    let broken = Now::Broken(what(reason));
    let (base, fragment) = name
        .split_once('#')
        .map_or((name, None), |(base, fragment)| (base, Some(fragment)));
    // a name the graph found no definition for: a file that changed, or a new one, may have it now
    if reason == "no_such_target" && !(link && fragment.is_some()) {
        let word = name
            .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
            .find(|word| !word.is_empty())
            .unwrap_or(name);
        let mut answer = broken;
        for doc in behind(files, warnings)? {
            if super::text::occurrences(doc.text(), word).next().is_some() {
                warnings.changed(&doc.path);
                answer = Now::Unknown;
            }
        }
        return Ok(answer);
    }
    let (base, numbered) = match base.rsplit_once(':') {
        Some((base, line)) if line.parse::<usize>().is_ok() => (base, true),
        _ => (base, false),
    };
    // A link is read from its document's folder. A mention is looked for there and from the root: the graph links a path
    // in a code span from the root alone, but a file beside the document is not missing.
    let base = decoded(base);
    let folder = from.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut written = vec![match base.as_str() {
        "" => from.to_owned(),
        _ => format!("{folder}/{base}"),
    }];
    if !link {
        written.push(base);
    }
    let mut found = None;
    let mut broken = broken;
    for written in written {
        let written = written.trim_start_matches('/');
        let Some(named) = views::named(files, written)? else {
            continue;
        };
        // the graph may hold what the disk no longer has
        let there = match &named {
            Named::Indexed(path) => !matches!(files.load(path)?, Err("missing")),
            Named::Folder(path) => {
                let path = path.trim_end_matches('/');
                path.is_empty() || files.root.is_dir(path).unwrap_or(false)
            }
            Named::Disk(_) => true,
        };
        if there {
            found = Some((views::relative(files.root, written), named));
            break;
        }
        if let Named::Indexed(path) | Named::Folder(path) = &named {
            warnings.unread(path, "missing");
            broken = Now::Broken(what("missing_file"));
        }
    }
    let Some((wanted, named)) = found else {
        return Ok(broken);
    };
    let (Named::Indexed(path) | Named::Disk(path) | Named::Folder(path)) = &named;
    let absent = matches!(reason, "missing_file" | "case_mismatch");
    let exact = wanted.as_deref() == Some(path.trim_end_matches('/'));
    if !exact && (absent || !matches!(named, Named::Indexed(_))) {
        return Ok(Now::Broken(what("case_mismatch")));
    }
    let within = fragment.is_some() || numbered;
    Ok(match &named {
        // a new file may hold what is named in it; another that the graph does not hold, or a folder, is no drift
        Named::Disk(path) if within && behind(files, warnings)?.iter().any(|d| d.path == *path) => {
            warnings.changed(path);
            Now::Unknown
        }
        Named::Disk(_) | Named::Folder(_) => Now::Held,
        Named::Indexed(_) if absent && !within => Now::Held,
        Named::Indexed(path) => match files.check(path, warnings)? {
            None if files.unproven(path)? => Now::Unchecked,
            None => Now::Unknown,
            // found beside the document, where the graph has no link: the name or line in it is not looked for
            Some(_) if absent => Now::Unchecked,
            Some(doc) => {
                // `#L12` and `#L12-L20` name lines, as the web pages of a repository do; `C5` is a column
                let cited: Option<Vec<usize>> =
                    fragment.and_then(|f| f.strip_prefix('L')).and_then(|f| {
                        f.split('-')
                            .map(|end| end.trim_start_matches('L').split('C').next()?.parse().ok())
                            .collect()
                    });
                match cited {
                    Some(cited) if doc.info.role != crate::role::DOCUMENT => {
                        // the line the text ends in; a lone CR ends one too
                        let last = doc.text().len().checked_sub(1).map_or(0, |at| doc.line(at));
                        if cited.iter().all(|line| (1..=last).contains(line)) {
                            Now::Held
                        } else {
                            Now::Broken(what("line_out_of_range"))
                        }
                    }
                    _ => broken,
                }
            }
        },
    })
}

/// A link target with its `%20` and the like read.
fn decoded(target: &str) -> String {
    let mut bytes = vec![];
    let mut rest = target;
    while let Some((before, after)) = rest.split_once('%') {
        bytes.extend_from_slice(before.as_bytes());
        match after
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(b'%');
                rest = after;
            }
        }
    }
    bytes.extend_from_slice(rest.as_bytes());
    String::from_utf8(bytes).unwrap_or_else(|_| target.to_owned())
}

/// The references of one document, those that no longer hold alone under `drifted`, and whether what one of them leads
/// to, or did not find, may not be as it was indexed.
pub(super) fn rows(
    files: &mut Files,
    path: &str,
    drifted: bool,
    warnings: &mut Warnings,
) -> Result<(Vec<Row>, bool)> {
    let c = files.c;
    let edges = edge_rows(
        c,
        &format!(
            "SELECT {EDGE_COLS} FROM edges e WHERE e.site_path = ?1
             AND e.kind IN ('doc_link', 'doc_file', 'doc_symbol') {BY_SITE}"
        ),
        vec![Sql::Text(path.to_owned())],
    )?;
    let doc = files.check(path, warnings)?;
    let mut rows = vec![];
    let mut unsure = false;
    for edge in edges {
        let targets = edge_targets(c, &edge)?;
        for target in &targets {
            // a link to a file holds while the file is there, whatever it says; one to something in it only while the file
            // can be read as it was indexed
            let whole = *target == Key::file(&target.path);
            let held = match files.load(&target.path)? {
                Ok(doc) => whole || !doc.changed,
                Err(why) => whole && why != "missing",
            };
            if !held {
                files.check(&target.path, warnings)?;
                unsure = true;
            }
        }
        let reason = edge.reason.as_deref().unwrap_or_default();
        let gone = edge.status == "unresolved" && DRIFT_REASONS.contains(&reason);
        if drifted && !gone {
            continue;
        }
        let name: String = c
            .prepare_cached(
                "SELECT name FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4",
            )?
            .query_row(
                params![edge.path, edge.start, edge.end, edge.site_kind],
                |r| r.get(0),
            )?;
        // the graph says what it could not follow; what is said of it now, the files have to bear out
        let broken = match gone {
            true => Some(now(
                files,
                path,
                edge.site_kind == "link",
                &name,
                reason,
                warnings,
            )?),
            false => None,
        };
        let said = match broken {
            None => None,
            Some(Now::Broken(why)) => Some(why),
            Some(Now::Held) if drifted => continue,
            Some(Now::Held) => Some("not linked"),
            Some(now @ (Now::Unknown | Now::Unchecked)) => {
                unsure = true;
                if drifted {
                    continue;
                }
                Some(match now {
                    Now::Unchecked => "not checked",
                    _ => "changed since indexed",
                })
            }
        };
        // `drift` says why in the place of a level and has no target; `uses` has both
        let (level, target) = match (said, targets.as_slice()) {
            (Some(why), _) if drifted => (why.to_owned(), String::new()),
            (Some(why), []) => (format!("text, {why}"), "->-".to_owned()),
            (_, []) => (
                format!("text, {}", why(edge.reason.as_deref())),
                "->-".to_owned(),
            ),
            (_, [first, rest @ ..]) => {
                let level = if edge.status == "resolved" {
                    level_of(&edge.decider)
                } else {
                    "possible"
                };
                let to = if rest.is_empty() {
                    format!("->{}", super::uses::place(files, first, warnings)?)
                } else {
                    format!("->?{}", targets.len())
                };
                (level.to_owned(), to)
            }
        };
        let line = files.stored_line(path, edge.start)?;
        rows.push(Row {
            file: render::path_token(path),
            name: render::name_token(&name),
            lines: vec![line],
            level,
            target,
            source: doc
                .as_deref()
                .map_or_else(String::new, |d| render::source(d, line)),
        });
    }
    Ok((rows, unsure))
}
