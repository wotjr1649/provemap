//! `view=uses`: what a definition uses, one row for each name and target, under the file of the definition.

use super::listing::Row;
use super::places::{level_of, why};
use super::source::{Files, Warnings};
use super::subject::Subject;
use super::*;

/// Where a row stands: proven, possible, not linked, not linked and of no file of this repository. Rows are left out
/// from the last.
type Order = (u8, usize, String, usize, String, String, String);
/// What one row is about: the file its lines are of (that of an `impl` block can be another than its type's), the name,
/// the level and the target.
type At = (String, String, String, String);
/// Its place among the rows, the first definition it is of, its lines and the source of the first.
type Seen = (u8, usize, BTreeSet<usize>, String);

pub(super) fn rows(
    files: &mut Files,
    subject: &Subject,
    warnings: &mut Warnings,
) -> Result<Vec<Row>> {
    let c = files.c;
    let mut found: BTreeMap<At, Seen> = BTreeMap::new();
    for (key, of) in subject.targets() {
        let Some(doc) = files.check(&key.path, warnings)? else {
            continue;
        };
        for edge in within(c, key)? {
            let targets = edge_targets(c, &edge)?;
            let mut local = !targets.is_empty();
            for target in &targets {
                local &= is_local(c, target)?;
            }
            // a local that is read is no name the definition takes from elsewhere
            if local && edge.kind != "calls" {
                continue;
            }
            let name: String = c
                .prepare_cached("SELECT name FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4")?
                .query_row(params![edge.path, edge.start, edge.end, edge.site_kind], |r| r.get(0))?;
            let line = doc.line(usize::try_from(edge.start).unwrap_or_default());
            let (order, level, target) = match targets.as_slice() {
                [] => {
                    let reason = edge.reason.as_deref();
                    let order = if reason == Some("external") { 3 } else { 2 };
                    (order, format!("text, {}", why(reason)), "->-".to_owned())
                }
                [first, rest @ ..] => {
                    let to = if rest.is_empty() {
                        format!("->{}", place(files, first, warnings)?)
                    } else {
                        format!("->?{}", targets.len())
                    };
                    match edge.status.as_str() {
                        "resolved" if edge.kind == "imports" => (0, "import".to_owned(), to),
                        "resolved" => (0, level_of(&edge.decider).to_owned(), to),
                        _ => (1, "possible".to_owned(), to),
                    }
                }
            };
            let at = (key.path.clone(), render::name_token(&name), level, target);
            let row = found
                .entry(at)
                .or_insert_with(|| (order, of, BTreeSet::new(), render::source(&doc, line)));
            row.2.insert(line);
        }
    }
    let mut rows: Vec<(Order, Row)> = found
        .into_iter()
        .map(
            |((path, name, level, target), (order, of, lines, source))| {
                let lines: Vec<usize> = lines.into_iter().collect();
                // one line's source says one thing; of several lines none stands for the rest
                let source = if lines.len() == 1 {
                    source
                } else {
                    String::new()
                };
                let file = render::path_token(&path);
                let key = (
                    order,
                    of,
                    path,
                    lines[0],
                    name.clone(),
                    level.clone(),
                    target.clone(),
                );
                let row = Row {
                    file,
                    name,
                    lines,
                    level,
                    target,
                    source,
                };
                (key, row)
            },
        )
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows.into_iter().map(|row| row.1).collect())
}

/// The sites inside a definition, those of the definitions inside it included: what they use, it uses.
pub(super) fn within(c: &Connection, key: &Key) -> Result<Vec<EdgeRow>> {
    let span: Option<(i64, i64)> = c
        .prepare_cached(
            "SELECT item_start, item_end FROM symbols WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
        )?
        .query_row(params![key.path, key.kind, key.qualified_name, key.ordinal], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((start, end)) = span else {
        return Ok(vec![]);
    };
    edge_rows(
        c,
        &format!(
            // the bound on the start ends the scan of the key at the definition, not at the end of its file
            "SELECT {EDGE_COLS} FROM edges e
             WHERE e.site_path = ?1 AND e.site_start >= ?2 AND e.site_start <= ?3 AND e.site_end <= ?3 {BY_SITE}"
        ),
        vec![
            Sql::Text(key.path.clone()),
            Sql::Integer(start),
            Sql::Integer(end),
        ],
    )
}

/// `path:line` of a target; a file is its first line.
pub(super) fn place(files: &mut Files, key: &Key, warnings: &mut Warnings) -> Result<String> {
    // a line a document cites: the key holds its number
    let cited = (key.kind == "@line").then_some(key.ordinal);
    if key.kind == "@anchor"
        && let Some(&(start, _)) = anchor_spans(files.c, &key.path, &key.qualified_name)?.first()
    {
        return files.place(&key.path, start, warnings);
    }
    if cited.is_none()
        && let Some(def) = super::subject::def_of(files.c, key)?
    {
        return files.place(&key.path, def.name_start, warnings);
    }
    // of a file that changed or is gone no line is given
    let path = render::path_token(&key.path);
    Ok(match files.check(&key.path, warnings)? {
        Some(_) => format!("{path}:{}", cited.unwrap_or(1)),
        None => path,
    })
}
