//! `view=outline`: the definitions of one file, in its order, each with the line that declares it.

use super::lex::Lex;
use super::listing::Row;
use super::render::UNREAD_SHOWN;
use super::source::{Files, Warnings};
use super::text::is_source;
use super::*;
use crate::role;
use regex::Regex;
use std::cell::LazyCell;
use std::collections::HashSet;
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
    // a definition in a part that does not parse, or written among the tokens of a macro call, can be missing from the
    // list, so the answer says where those are
    if let Some(doc) = &doc
        && super::lex::grammar(&doc.info.language).is_some()
    {
        let lex = files.lex(doc);
        let lines = |&(from, to): &(usize, usize)| {
            (doc.line(from), doc.line(to.saturating_sub(1).max(from)))
        };
        let calls = lex.calls.iter();
        let calls = calls.filter(|&&(from, to)| declares(doc.text(), lex, from, to, |_, _| true));
        // the first and last line of each part, and whether something in it does not parse
        let mut spans: Vec<_> = (lex.errors.iter().map(|span| (lines(span), true)))
            .chain(calls.map(|span| (lines(span), false)))
            .collect();
        spans.sort_unstable();
        // parts that share a line are one
        spans.dedup_by(|next, kept| {
            let shared = next.0.0 <= kept.0.1;
            if shared {
                kept.0.1 = kept.0.1.max(next.0.1);
                kept.1 |= next.1;
            }
            shared
        });
        let more = spans.len().saturating_sub(UNREAD_SHOWN);
        // where not all are named, what does not parse keeps its places before the calls
        spans.sort_by_key(|&(at, unparsed)| (!unparsed, at));
        spans.truncate(UNREAD_SHOWN);
        spans.sort_unstable();
        let mut parts: Vec<String> = spans
            .into_iter()
            .map(|((first, last), _)| match last > first {
                true => format!("{first}-{last}"),
                false => first.to_string(),
            })
            .collect();
        if !parts.is_empty() {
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

/// The words that declare.
const WORDS: &str = "fn|struct|enum|union|trait|type|const|static|mod";
/// What may stand between such a word and its name.
const BEFORE_NAME: &str = r"(?:(?:ref|mut)\s+)*(?:r#)?";

/// What a text holds where [declares] can give `name` for it, a comment between the word and the name apart: a test of
/// the text as it is, before it is parsed.
pub(super) fn writing(name: &str) -> Regex {
    let name = regex::escape(name);
    // an escaped name of a query always compiles
    Regex::new(&format!(r"\b(?:{WORDS})\s+{BEFORE_NAME}{name}\b")).unwrap()
}

/// Whether the text from `from` to `to` writes a declaration, its comments and strings apart: a word that declares,
/// a name, and after it what the word's form takes, or nothing more of the call, the group or the argument. A
/// metavariable, a lifetime, a `*const` or `&raw const` pointer and a const parameter of generics declare nothing.
/// `wanted` is given each declaration, by where its name starts and the name without `r#`, until it takes one.
pub(super) fn declares(
    text: &str,
    lex: &Lex,
    from: usize,
    to: usize,
    mut wanted: impl FnMut(usize, &str) -> bool,
) -> bool {
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\b({WORDS})\s+")).unwrap());
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"^{BEFORE_NAME}([^\W\d]\w*)\s*")).unwrap());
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
    let parameters = LazyCell::new(|| const_parameters(&code));
    WORD.captures_iter(&code).any(|found| {
        let (matched, word) = (found.get(0).unwrap(), &found[1]);
        let before = &code[..matched.start()];
        let Some(named) = NAME.captures(&code[matched.end()..]) else {
            return false;
        };
        let after = &code[matched.end() + named[0].len()..];
        let bounded = after
            .strip_prefix("where")
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
        // where nothing follows the name, no form is ruled out; `union` is also an ordinary word
        let ends = after.is_empty() || after.starts_with([')', ']', '}', ',']);
        let formed = ends && word != "union"
            || match word {
                "fn" => after.starts_with(['(', '<']),
                "struct" | "enum" | "union" | "trait" => {
                    bounded || after.starts_with(['{', ';', '(', '<', ':'])
                }
                "type" => bounded || after.starts_with(['=', ';', '<', ':']),
                "mod" => after.starts_with(['{', ';']),
                _ => after.starts_with([':', '=']),
            };
        let spaced = before.trim_end();
        let pointer = word == "const"
            && (spaced.ends_with('*')
                || spaced
                    .strip_suffix("raw")
                    .is_some_and(|rest| rest.trim_end().ends_with('&')));
        formed
            && &named[1] != "_"
            && !before.ends_with(['$', '\'', '#'])
            && !pointer
            && !(word == "const" && parameters.contains(&matched.start()))
            && wanted(
                from + matched.end() + named.get(1).map_or(0, |name| name.start()),
                &named[1],
            )
    })
}

/// Where a `const` of `code` stands directly inside a `<` and its `>`: it is a parameter of generics there. A `<` opens
/// generics only when a `>` closes it before its group or statement ends. The code is gone through once.
fn const_parameters(code: &str) -> HashSet<usize> {
    let mut words = code.match_indices("const").map(|(at, _)| at).peekable();
    let mut parameters = HashSet::new();
    // each open bracket, and for a `<` the places of `const` directly inside it
    let mut open: Vec<(char, Vec<usize>)> = vec![];
    let mut last = ' ';
    for (at, c) in code.char_indices() {
        if words.next_if_eq(&at).is_some()
            && let Some(('<', inside)) = open.last_mut()
        {
            inside.push(at);
        }
        match c {
            '(' | '[' | '{' | '<' => open.push((c, vec![])),
            // the `>` of `->` and `=>` closes nothing
            '>' if !matches!(last, '-' | '=') => {
                if let Some((_, inside)) = open.pop_if(|(bracket, _)| *bracket == '<') {
                    parameters.extend(inside);
                }
            }
            // a `<` still open here compared or shifted
            ')' | ']' | '}' => while open.pop().is_some_and(|(bracket, _)| bracket == '<') {},
            ';' => while open.pop_if(|(bracket, _)| *bracket == '<').is_some() {},
            _ => {}
        }
        last = c;
    }
    parameters
}
