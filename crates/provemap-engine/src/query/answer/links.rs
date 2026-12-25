//! The links to a document target: a heading (`path#anchor`), or a file no definition of the query's name stands for.
//! A document that names a definition only mentions it; one that leads to a heading or a file uses it.

use super::listing::{Listing, Row};
use super::places::{self, offset, rank, why};
use super::source::{Files, Warnings};
use super::views::{self, Named};
use super::*;
use crate::role;

/// The keys of what `query` names as the target of a link: a heading of one file, or a file with its headings, where
/// `named` is what the whole query names as a path.
fn target(files: &Files, query: &str, named: Option<&Named>) -> Result<Vec<Key>> {
    let c = files.c;
    for (i, _) in query.match_indices('#') {
        let part = views::named(files, &query[..i])?;
        let (Some(Named::Indexed(path)), anchor) = (part, &query[i + 1..]) else {
            continue;
        };
        if !anchor_spans(c, &path, anchor)?.is_empty() {
            return Ok(vec![Key {
                kind: "@anchor".into(),
                qualified_name: anchor.into(),
                ordinal: 0,
                path,
            }]);
        }
    }
    let Some(Named::Indexed(path)) = named else {
        return Ok(vec![]);
    };
    let path = path.clone();
    let mut keys = vec![Key::file(&path)];
    let mut statement =
        c.prepare_cached("SELECT DISTINCT anchor FROM anchors WHERE path = ?1 ORDER BY anchor")?;
    for anchor in statement.query_map([&path], |r| r.get::<_, String>(0))? {
        keys.push(Key {
            path: path.clone(),
            kind: "@anchor".into(),
            qualified_name: anchor?,
            ordinal: 0,
        });
    }
    // a link that cites a line of the file leads to it too
    let mut statement = c.prepare_cached(
        "SELECT DISTINCT ordinal FROM edge_targets WHERE path = ?1 AND kind = '@line' ORDER BY ordinal",
    )?;
    for line in statement.query_map([&path], |r| r.get(0))? {
        keys.push(Key {
            kind: "@line".into(),
            ordinal: line?,
            ..Key::file(&path)
        });
    }
    Ok(keys)
}

pub(super) fn is_heading(files: &Files, query: &str) -> Result<bool> {
    let keys = target(files, query, None)?;
    Ok(keys.first().is_some_and(|key| key.kind == "@anchor"))
}

/// The files with a link to the file at `path` that no longer hold what the graph was built from.
pub(super) fn unsearched(
    files: &mut Files,
    path: &str,
    warnings: &mut Warnings,
) -> Result<BTreeSet<String>> {
    let keys = target(files, path, Some(&Named::Indexed(path.to_owned())))?;
    let mut unsearched = BTreeSet::new();
    for edge in places::edges_to(files.c, &keys.iter().collect::<Vec<_>>())? {
        if files.check(&edge.path, warnings)?.is_none() {
            unsearched.insert(render::path_token(&edge.path));
        }
    }
    Ok(unsearched)
}

/// The lines that link to what `query` names, as rows under their files. Nothing when it names no target or no link
/// leads there.
pub(super) fn answer(
    files: &mut Files,
    query: &str,
    named: Option<&Named>,
    header: impl Fn(bool) -> String,
    mut warnings: Warnings,
    budget: usize,
) -> Result<Option<Reply>> {
    let keys = target(files, query, named)?;
    // what is listed leads into this file: one that is not as it was indexed makes the answer say so
    if let Some(key) = keys.first() {
        files.check(&key.path, &mut warnings)?;
    }
    let mut rows: BTreeMap<(u8, String, usize), Row> = BTreeMap::new();
    for edge in places::edges_to(files.c, &keys.iter().collect::<Vec<_>>())? {
        let Some(doc) = files.check(&edge.path, &mut warnings)? else {
            continue;
        };
        if doc.info.role == role::DATA {
            continue;
        }
        let line = doc.line(offset(edge.start));
        let level = match (edge.status.as_str(), edge.kind == "imports") {
            ("resolved", false) => places::level_of(&edge.decider).to_owned(),
            ("resolved", true) => "import".to_owned(),
            (_, true) => "import, not proven".to_owned(),
            _ => format!("possible, {}", why(edge.reason.as_deref())),
        };
        rows.entry((rank(&doc.info.role), edge.path.clone(), line))
            .or_insert_with(|| Row {
                file: render::path_token(&edge.path),
                name: "-".into(),
                lines: vec![line],
                level,
                target: String::new(),
                source: render::source(&doc, line),
            });
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let rows: Vec<Row> = rows.into_values().collect();
    let head = format!(
        "{}links to {}:\n",
        header(warnings.stale),
        render::query_token(query)
    );
    let listed: HashSet<&str> = rows.iter().map(|r| r.file.as_str()).collect();
    let tail = |cut: bool| {
        let listed = |path: &str| listed.contains(render::path_token(path).as_str());
        render::warning_lines(&warnings, listed, cut)
            .into_iter()
            .map(|line| line + "\n")
            .collect::<String>()
    };
    let text = Listing {
        head: &head,
        rows: &rows,
        tail: &tail(false),
        cut_tail: &tail(true),
        uses: true,
        partial: false,
    }
    .fit(budget);
    Ok(Some(Reply {
        text,
        outcome: Outcome::Answered,
    }))
}
