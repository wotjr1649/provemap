//! `view=drift`: the references of a document that no longer hold, each with why.

use super::listing::Row;
use super::source::{Files, Warnings};
use super::*;

fn what(reason: &str) -> &'static str {
    match reason {
        "missing_file" => "file not found",
        "missing_anchor" => "anchor not found",
        "case_mismatch" => "case differs",
        "line_out_of_range" => "line out of range",
        _ => "target not found",
    }
}

/// The rows of one document, and whether a file one of its links leads into could not be read as it was indexed.
pub(super) fn rows(
    files: &mut Files,
    path: &str,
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
        for target in edge_targets(c, &edge)? {
            // a link to a file holds whatever the file says; one to something in it may not once the file changed
            let held = match files.load(&target.path)? {
                Ok(doc) => target == Key::file(&target.path) || !doc.changed,
                Err(why) => why != "missing",
            };
            if !held {
                files.check(&target.path, warnings)?;
                unsure = true;
            }
        }
        let reason = edge.reason.as_deref().unwrap_or_default();
        if edge.status != "unresolved" || !DRIFT_REASONS.contains(&reason) {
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
        let line = files.stored_line(path, edge.start)?;
        rows.push(Row {
            file: render::path_token(path),
            name: render::name_token(&name),
            lines: vec![line],
            level: what(reason).to_owned(),
            target: String::new(),
            source: doc
                .as_deref()
                .map_or_else(String::new, |d| render::source(d, line)),
        });
    }
    Ok((rows, unsure))
}
