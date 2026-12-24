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

pub(super) fn rows(files: &mut Files, path: &str, warnings: &mut Warnings) -> Result<Vec<Row>> {
    let c = files.c;
    let mut p = vec![Sql::Text(path.to_owned())];
    let reasons: Vec<String> = DRIFT_REASONS.iter().map(|r| (*r).to_owned()).collect();
    let reasons = in_list(&mut p, &reasons);
    let edges = edge_rows(
        c,
        &format!(
            "SELECT {EDGE_COLS} FROM edges e WHERE e.site_path = ?1 AND e.status = 'unresolved'
             AND e.kind IN ('doc_link', 'doc_file', 'doc_symbol') AND e.reason IN ({reasons}) {BY_SITE}"
        ),
        p,
    )?;
    let doc = files.check(path, warnings)?;
    let mut rows = vec![];
    for edge in edges {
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
            level: what(edge.reason.as_deref().unwrap_or_default()).to_owned(),
            target: String::new(),
            source: doc
                .as_deref()
                .map_or_else(String::new, |d| render::source(d, line)),
        });
    }
    Ok(rows)
}
