//! `view=outline`: the definitions of one file, in its order, each with the line that declares it.

use super::lex::Lex;
use super::listing::Row;
use super::render::UNREAD_SHOWN;
use super::source::{Files, Warnings};
use super::text::is_source;
use super::*;
use crate::role;
use regex::Regex;
use std::sync::LazyLock;

/// Kinds that are parts of a definition or of the file itself, not something a file is read for.
const PARTS: &str = "'module', 'mod', 'crate', 'config', 'package', 'dependency', 'impl', 'inner_cfg', 'macro_items', \
                     'property', 'field', 'variant', 'enum_member'";

pub(super) fn rows(files: &mut Files, path: &str, warnings: &mut Warnings) -> Result<Vec<Row>> {
    let c = files.c;
    let keys: Vec<Key> = c
        .prepare_cached(&format!(
            "SELECT kind, qualified_name, ordinal FROM symbols AS s
             WHERE path = ?1 AND kind NOT IN ({PARTS}) AND NOT {} ORDER BY name_start",
            local_sql("s")
        ))?
        .query_map([path], |r| {
            Ok(Key {
                path: path.to_owned(),
                kind: r.get(0)?,
                qualified_name: r.get(1)?,
                ordinal: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let doc = files.check(path, warnings)?;
    let mut rows = vec![];
    for key in keys {
        if is_binding(&key.kind) {
            continue;
        }
        let Some(def) = super::subject::def_of(c, &key)? else {
            continue;
        };
        let line = files.stored_line(path, def.name_start)?;
        rows.push(Row {
            file: render::path_token(path),
            name: render::name_token(&super::subject::display(&key)),
            lines: vec![line],
            level: key.kind,
            target: String::new(),
            source: doc
                .as_deref()
                .map_or_else(String::new, |d| render::source(d, line)),
        });
    }
    // what a document is read for is its headings
    let headings: Vec<(String, i64)> = c
        .prepare_cached(
            "SELECT text, start FROM anchors WHERE path = ?1 AND text IS NOT NULL ORDER BY start",
        )?
        .query_map([path], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (heading, start) in headings {
        let line = files.stored_line(path, start)?;
        rows.push(Row {
            file: render::path_token(path),
            name: render::name_token(&heading),
            lines: vec![line],
            level: "heading".to_owned(),
            target: String::new(),
            source: doc
                .as_deref()
                .map_or_else(String::new, |d| render::source(d, line)),
        });
    }
    rows.sort_by_key(|row| row.lines[0]);
    // a definition in a part that does not parse, or written in a macro call that stands as an item, can be missing
    // from the list, so the answer says where those are
    if let Some(doc) = &doc
        && super::lex::grammar(&doc.info.language).is_some()
    {
        let lex = files.lex(doc);
        let mut spans = lex.errors.clone();
        for (from, to) in item_macro_calls(c, path)? {
            if declares(doc.text(), lex, from, to) {
                spans.push((from, to));
            }
        }
        spans.sort_unstable();
        let mut parts: Vec<String> = spans
            .into_iter()
            .map(|(from, to)| {
                let first = doc.line(from);
                match doc.line(to.saturating_sub(1).max(from)) {
                    last if last > first => format!("{first}-{last}"),
                    _ => first.to_string(),
                }
            })
            .collect();
        parts.dedup();
        if !parts.is_empty() {
            let more = parts.len().saturating_sub(UNREAD_SHOWN);
            parts.truncate(UNREAD_SHOWN);
            if more > 0 {
                parts.push(format!(" {more} more"));
            }
            let line = format!("{}:{}", render::path_token(path), parts.join(","));
            let unparsed = warnings.unread.entry("unparsed".to_owned());
            unparsed.or_default().insert(line);
        }
    }
    if rows.is_empty()
        && let Some(doc) = &doc
        && doc.info.role == role::DATA
        && is_source(path)
    {
        warnings.unread(path, "language not indexed");
    }
    Ok(rows)
}

/// Where the macro calls stand that are items of a Rust module, `impl` or trait: what their tokens declare is not in
/// the graph.
fn item_macro_calls(c: &Connection, path: &str) -> Result<Vec<(usize, usize)>> {
    Ok(c.prepare_cached(
        // a signature marks code past the depth bound, which is no macro call
        "SELECT item_start, item_end FROM symbols WHERE path = ?1 AND kind = ?2 AND signature IS NULL",
    )?
    .query_map(params![path, crate::rust::kind::MACRO_ITEMS], |r| {
        Ok((places::offset(r.get(0)?), places::offset(r.get(1)?)))
    })?
    .collect::<rusqlite::Result<_>>()?)
}

/// Whether the text from `from` to `to` writes a declaration, its comments and strings apart: one of the words that
/// declare before a name. A metavariable, a lifetime, `*const` and a const parameter of generics declare nothing.
fn declares(text: &str, lex: &Lex, from: usize, to: usize) -> bool {
    static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
        let declaration =
            r"\b(fn|struct|enum|union|trait|type|const|static|mod)\s+(?:r#)?([^\W\d]\w*)";
        Regex::new(declaration).unwrap()
    });
    let Some(call) = text.get(from..to) else {
        return false;
    };
    let mut code = call.as_bytes().to_vec();
    for (ranges, filler) in [(&lex.comments, b' '), (&lex.strings, b'"')] {
        let first = ranges.partition_point(|range| range.0 < from);
        for &(start, end) in ranges[first..].iter().take_while(|range| range.0 < to) {
            code[start - from..end.min(to) - from].fill(filler);
        }
    }
    let code = String::from_utf8_lossy(&code);
    DECLARATION.captures_iter(&code).any(|found| {
        let (word, name) = (found.get(1).unwrap(), found.get(2).unwrap());
        let before = &code[..word.start()];
        let spaced = before.trim_end();
        let generic = word.as_str() == "const"
            && spaced.ends_with(['<', ','])
            && code[name.end()..].trim_start().starts_with(':');
        !before.ends_with(['$', '\'', '#'])
            && !spaced.ends_with('*')
            && !generic
            && name.as_str() != "_"
    })
}
