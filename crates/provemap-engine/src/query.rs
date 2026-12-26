//! Graph queries behind the four MCP tools (architecture §8): `explore`, `relations`, `drift` and `status`.
//!
//! [page] runs inside the caller's read transaction (`Reader::read`) and returns raw graph JSON with byte spans. Request
//! validation, the envelope, health, freshness, snippets, line numbers, budgets, escaping and cursors belong to the caller.
//! Every page also carries `_more` (whether a row exists past the page) and, for the files that contributed, `_hashes`
//! (path to the indexed BLAKE3) and `_sizes` (path to the indexed byte size), so the caller can re-hash within its budget.

use crate::confine::{Root, fold_case};
use crate::store::{self, Result, StoreError};
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::{Map, Value, json};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub mod answer;

/// The reasons `drift` reports (architecture §8); the same five as `markdown::drift`.
const DRIFT_REASONS: [&str; 5] = [
    "missing_file",
    "missing_anchor",
    "case_mismatch",
    "line_out_of_range",
    "no_such_target",
];
/// Candidates listed for an ambiguous target.
const MAX_CANDIDATES: usize = 20;

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::Invalid(message.into())
}

/// One page of `tool` (`explore`, `relations`, `drift` or `status`) over the snapshot of `c`: rows `offset..offset + limit`
/// of the tool's total order. `args` holds the tool's own inputs, already validated by the caller.
pub fn page(
    c: &Connection,
    tool: &str,
    args: &Value,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    if limit == 0 {
        return Err(invalid("limit must be at least 1"));
    }
    let mut paths = BTreeSet::new();
    let (mut body, more) = match tool {
        "explore" => explore(c, args, offset, limit, &mut paths)?,
        "relations" => relations(c, args, offset, limit, &mut paths)?,
        "drift" => drift(c, args, offset, limit, &mut paths)?,
        "status" => (status(c)?, false),
        other => return Err(invalid(format!("unknown tool {other:?}"))),
    };
    let (mut hashes, mut sizes) = (Map::new(), Map::new());
    let mut stmt = c.prepare_cached("SELECT hash, size FROM files WHERE path = ?1")?;
    for path in paths {
        let row = stmt.query_row([&path], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        });
        match row {
            Ok((hash, size)) => {
                hashes.insert(path.clone(), json!(hash));
                sizes.insert(path, json!(size));
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {}
            Err(e) => return Err(e.into()),
        }
    }
    body.insert("_more".into(), json!(more));
    body.insert("_hashes".into(), Value::Object(hashes));
    body.insert("_sizes".into(), Value::Object(sizes));
    Ok(Value::Object(body))
}

// ---------------------------------------------------------------------------------------------------------------------
// shared pieces

fn span(start: i64, end: i64) -> Value {
    json!({"start_byte": start, "end_byte": end})
}

fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{name} must be a string")))
}

/// A string or an array of strings; absent or null is empty.
fn list_arg(args: &Value, name: &str) -> Result<Vec<String>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid(format!("{name} must hold strings")))
            })
            .collect(),
        Some(_) => Err(invalid(format!(
            "{name} must be a string or a list of strings"
        ))),
    }
}

/// Every `path` string in `v`: the files a result's spans and keys point into.
fn collect_paths(v: &Value, paths: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                match x {
                    Value::String(s) if k == "path" => {
                        paths.insert(s.clone());
                    }
                    _ => collect_paths(x, paths),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_paths(x, paths)),
        _ => {}
    }
}

fn bind(params: &mut Vec<Sql>, value: Sql) -> String {
    params.push(value);
    format!("?{}", params.len())
}

fn in_list(params: &mut Vec<Sql>, values: &[String]) -> String {
    let marks: Vec<String> = values
        .iter()
        .map(|v| bind(params, Sql::Text(v.clone())))
        .collect();
    marks.join(",")
}

/// A symbol key, or the key of a document target (kinds `@file`, `@anchor`, `@line`; architecture §3 "Identity").
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Key {
    path: String,
    kind: String,
    qualified_name: String,
    ordinal: i64,
}

impl Key {
    fn file(path: &str) -> Key {
        Key {
            path: path.into(),
            kind: "@file".into(),
            qualified_name: path.into(),
            ordinal: 0,
        }
    }

    fn json(&self) -> Value {
        json!({"path": self.path, "kind": self.kind, "qualified_name": self.qualified_name, "ordinal": self.ordinal})
    }

    fn from_json(v: &Value) -> Option<Key> {
        Some(Key {
            path: v.get("path")?.as_str()?.into(),
            kind: v.get("kind")?.as_str()?.into(),
            qualified_name: v.get("qualified_name")?.as_str()?.into(),
            ordinal: v.get("ordinal")?.as_i64()?,
        })
    }
}

fn counts_json(resolved: i64, candidate: i64, unresolved: Option<i64>) -> Value {
    match unresolved {
        Some(u) => json!({"resolved": resolved, "candidate": candidate, "unresolved": u}),
        None => json!({"resolved": resolved, "candidate": candidate}),
    }
}

fn add_status(counts: &mut [i64; 3], status: &str, n: i64) {
    match status {
        "resolved" => counts[0] += n,
        "candidate" => counts[1] += n,
        _ => counts[2] += n,
    }
}

/// The edges that target `key`, by status (an `unresolved` edge has no target).
fn in_counts(c: &Connection, key: &Key) -> Result<Value> {
    let mut stmt = c.prepare_cached(
        "SELECT e.status, count(*) FROM edge_targets t JOIN edges e ON e.site_path = t.site_path AND e.site_start = t.site_start
         AND e.site_end = t.site_end AND e.site_kind = t.site_kind
         WHERE t.path = ?1 AND t.kind = ?2 AND t.qualified_name = ?3 AND t.ordinal = ?4 GROUP BY e.status",
    )?;
    let mut counts = [0; 3];
    let mut rows = stmt.query(params![key.path, key.kind, key.qualified_name, key.ordinal])?;
    while let Some(r) = rows.next()? {
        add_status(&mut counts, &r.get::<_, String>(0)?, r.get(1)?);
    }
    Ok(counts_json(counts[0], counts[1], None))
}

// ---------------------------------------------------------------------------------------------------------------------
// locals and bindings

/// The condition on a `symbols` row `t` that it is a local or a parameter. Such a row is stored for the resolvers, is no
/// search result, and shows in an answer only when it is asked for by position.
fn local_sql(t: &str) -> String {
    use crate::{rust::kind as rust, typescript::kind as ts};
    format!(
        "({t}.kind IN ('{}', '{}', '{}') OR {t}.kind = '{}' AND {t}.attributes NOT LIKE '%\"property\"%'
         OR {t}.kind = '{}' AND {t}.attributes LIKE '%\"local\"%')",
        rust::LOCAL,
        rust::GENERIC,
        ts::TYPE_PARAMETER,
        ts::PARAMETER,
        ts::VARIABLE
    )
}

/// The condition on the symbol kind `column` that it only binds a name to something declared elsewhere.
fn binding_sql(column: &str) -> String {
    format!("{column} IN ('{}')", bindings().join("', '"))
}

fn is_binding(kind: &str) -> bool {
    bindings().contains(&kind)
}

/// The symbol kinds that only bind a name: an import, a use or an export of something.
fn bindings() -> [&'static str; 6] {
    use crate::{rust::kind as rust, typescript::kind as ts};
    [
        rust::USE,
        rust::USE_GLOB,
        ts::IMPORT,
        ts::IMPORT_ALIAS,
        ts::EXPORT,
        ts::EXPORT_STAR,
    ]
}

fn is_local(c: &Connection, key: &Key) -> Result<bool> {
    let sql = format!(
        "SELECT {} FROM symbols AS s WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
        local_sql("s")
    );
    Ok(c.prepare_cached(&sql)?
        .query_row(
            params![key.path, key.kind, key.qualified_name, key.ordinal],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// The symbols of files, for the innermost definition around a site.
#[derive(Default)]
struct Owners {
    /// A local may own a site only when the answer was asked for by position.
    locals: bool,
    files: HashMap<String, Vec<(Key, i64, i64)>>,
}

impl Owners {
    fn symbols(&mut self, c: &Connection, path: &str) -> Result<&Vec<(Key, i64, i64)>> {
        if !self.files.contains_key(path) {
            let hidden = if self.locals {
                String::new()
            } else {
                format!(" AND NOT {}", local_sql("s"))
            };
            let mut stmt = c.prepare_cached(&format!(
                "SELECT kind, qualified_name, ordinal, item_start, item_end FROM symbols AS s WHERE path = ?1{hidden}"
            ))?;
            let rows = stmt
                .query_map([path], |r| {
                    Ok((
                        Key {
                            path: path.into(),
                            kind: r.get(0)?,
                            qualified_name: r.get(1)?,
                            ordinal: r.get(2)?,
                        },
                        r.get(3)?,
                        r.get(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            self.files.insert(path.into(), rows);
        }
        Ok(&self.files[path])
    }

    /// The definition with the smallest item span that contains the site (ties: the later start, then key order).
    fn owner(&mut self, c: &Connection, path: &str, start: i64, end: i64) -> Result<Option<Key>> {
        Ok(self
            .symbols(c, path)?
            .iter()
            .filter(|(_, s, e)| *s <= start && end <= *e)
            .min_by_key(|(k, s, e)| (e - s, Reverse(*s), k.clone()))
            .map(|(k, _, _)| k.clone()))
    }
}

/// A target's key with its spans: a symbol's name and item span, an anchor's heading span; none for files and lines.
fn target_json(c: &Connection, key: &Key, paths: &mut BTreeSet<String>) -> Result<Value> {
    paths.insert(key.path.clone());
    let mut out = json!({"key": key.json(), "path": key.path, "span": null, "item_span": null});
    match key.kind.as_str() {
        "@file" | "@line" => {}
        "@anchor" => {
            // an id defined twice has no one heading span
            if let [(s, e)] = anchor_spans(c, &key.path, &key.qualified_name)?[..] {
                out["span"] = span(s, e);
            }
        }
        _ => {
            let row = c
                .prepare_cached(
                    "SELECT name_start, name_end, item_start, item_end FROM symbols
                     WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
                )?
                .query_row(
                    params![key.path, key.kind, key.qualified_name, key.ordinal],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            if let Some((ns, ne, is, ie)) = row {
                out["span"] = span(ns, ne);
                out["item_span"] = span(is, ie);
            }
        }
    }
    Ok(out)
}

/// The paths of `files` equal to `path`: the exact path, else the case-folded matches (architecture §10, case-insensitive names).
fn find_file(c: &Connection, path: &str) -> Result<(Vec<String>, bool)> {
    let exact: Option<String> = c
        .prepare_cached("SELECT path FROM files WHERE path = ?1")?
        .query_row([path], |r| r.get(0))
        .optional()?;
    if let Some(p) = exact {
        return Ok((vec![p], false));
    }
    let mut stmt =
        c.prepare_cached("SELECT path FROM files WHERE folded_path = ?1 ORDER BY path")?;
    let found = stmt
        .query_map([fold_case(path)], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok((found, true))
}

/// The spans of the headings and tags that define anchor id `anchor` in `path`: one for an id that names a heading, more for an id
/// that occurs twice (the resolver gives a link to it `ambiguous_name`), none for a missing one.
fn anchor_spans(c: &Connection, path: &str, anchor: &str) -> Result<Vec<(i64, i64)>> {
    let mut stmt = c.prepare_cached(
        "SELECT start, end FROM anchors WHERE path = ?1 AND anchor = ?2 ORDER BY start",
    )?;
    Ok(stmt
        .query_map(params![path, anchor], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// A target resolution as JSON, with the one key it names.
type Resolution = (Value, Option<Key>);

/// The ambiguous resolution of an anchor id that `n` places in one file define: the key listed once for each.
fn duplicate_anchor(
    ambiguous: &dyn Fn(&str, Vec<Key>) -> Resolution,
    key: &Key,
    n: usize,
) -> Resolution {
    let (mut resolution, none) = ambiguous("anchor", vec![key.clone(); n]);
    resolution["reason"] = json!("duplicate_anchor");
    (resolution, none)
}

// ---------------------------------------------------------------------------------------------------------------------
// explore

/// Where a hit's role puts it: code, documents, tests, then fixtures and generated files, then data. A definition in a
/// test range of its file (`files.test_spans`) is a test.
const ROLE_ORDER: &str = "max(CASE f.role WHEN 'code' THEN 0 WHEN 'document' THEN 1 WHEN 'test' THEN 2
         WHEN 'fixture' THEN 3 WHEN 'generated' THEN 3 ELSE 4 END,
     CASE WHEN hit.t = 's' AND f.test_spans <> '[]' AND EXISTS (SELECT 1 FROM json_each(f.test_spans) AS m
         WHERE hit.start >= json_extract(m.value, '$[0]') AND hit.start < json_extract(m.value, '$[1]')) THEN 2 ELSE 0 END)";

/// The FTS5 trigram query of `text`: its words of at least three characters, each quoted, all required. `None` when no word
/// is long enough (trigram search needs 3; shorter names match by exact and prefix lookups only).
fn fts_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split_whitespace()
        .filter(|w| w.chars().count() >= 3)
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" AND "))
}

fn explore(
    c: &Connection,
    args: &Value,
    offset: usize,
    limit: usize,
    paths: &mut BTreeSet<String>,
) -> Result<(Map<String, Value>, bool)> {
    let q = text_arg(args, "query")?;
    let languages = list_arg(args, "languages")?;
    let mut p: Vec<Sql> = vec![];
    let (pq, phi, pfold) = (
        bind(&mut p, Sql::Text(q.into())),
        bind(&mut p, Sql::Text(format!("{q}\u{10FFFF}"))),
        bind(&mut p, Sql::Text(fold_case(q))),
    );
    // `name()` asks for `name`
    let called = q.strip_suffix("()").unwrap_or(q);
    let (ps, pshi) = (
        bind(&mut p, Sql::Text(called.into())),
        bind(&mut p, Sql::Text(format!("{called}\u{10FFFF}"))),
    );
    let sym = |rank: u8, cond: String| {
        format!(
            "SELECT 's', path, kind, qualified_name, ordinal, name_start, {rank} FROM symbols AS s
             WHERE ({cond}) AND NOT {}",
            local_sql("s")
        )
    };
    let mut hits = vec![
        sym(0, format!("qualified_name = {ps}")),
        sym(1, format!("name = {ps}")),
        sym(2, format!("name >= {ps} AND name < {pshi}")),
        sym(
            2,
            format!("qualified_name >= {ps} AND qualified_name < {pshi}"),
        ),
        format!(
            "SELECT 'f', path, '@file', path, 0, 0, CASE WHEN path = {pq} THEN 0 ELSE 1 END FROM files WHERE folded_path = {pfold}"
        ),
        format!(
            "SELECT 'f', path, '@file', path, 0, 0, 2 FROM files WHERE path >= {pq} AND path < {phi}"
        ),
    ];
    let (name, dotted) = spoken(called);
    if name != called {
        let cond = spoken_sql(
            &bind(&mut p, Sql::Text(name)),
            &bind(&mut p, Sql::Text(dotted)),
        );
        hits.push(sym(1, cond));
    }
    if let Some((file, rest)) = file_form(called) {
        let (name, dotted) = spoken(rest);
        let cond = format!(
            "{} AND {}",
            spoken_sql(
                &bind(&mut p, Sql::Text(name)),
                &bind(&mut p, Sql::Text(dotted))
            ),
            file_sql(
                "path",
                &bind(&mut p, Sql::Text(fold_case(&file.replace('\\', "/"))))
            )
        );
        hits.push(sym(1, cond));
    }
    // an import alias stands for its definition, by every form of the text that `relations` reads a binding by
    let (cond, named) = alias_condition(called);
    let aliased: bool = c
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM symbols AS s WHERE ({cond}) AND {})",
            may_alias_sql("s")
        ))?
        .query_row(params_from_iter(&named), |r| r.get(0))?;
    let aliases = if aliased {
        alias_definitions(c, &cond, &named)?.0
    } else {
        HashMap::new()
    };
    let definitions: BTreeSet<&Key> = aliases.values().collect();
    if !definitions.is_empty() {
        // one arm for all of them: a compound SELECT holds at most 500
        let list = bind(&mut p, Sql::Text(keys_json(definitions)));
        hits.push(format!(
            "SELECT 's', s.path, s.kind, s.qualified_name, s.ordinal, s.name_start, 1
             FROM json_each({list}) AS j CROSS JOIN {KEY_SYMBOL}"
        ));
    }
    // path#anchor: every split at a '#', since a path may contain one
    for (i, _) in q.match_indices('#') {
        let (path, anchor) = (&q[..i], &q[i + 1..]);
        if path.is_empty() || anchor.is_empty() {
            continue;
        }
        let (pp, pf, pa) = (
            bind(&mut p, Sql::Text(path.into())),
            bind(&mut p, Sql::Text(fold_case(path))),
            bind(&mut p, Sql::Text(anchor.into())),
        );
        hits.push(format!(
            "SELECT 'a', a.path, '@anchor', a.anchor, 0, a.start, CASE WHEN a.path = {pp} THEN 0 ELSE 1 END
             FROM anchors a JOIN files f ON f.path = a.path WHERE f.folded_path = {pf} AND a.anchor = {pa}"
        ));
    }
    if fts_query(q).is_none() {
        // no trigram search under three characters: headings by exact and prefix text (a scan of the anchors; shorter names are
        // few, and the B-tree indexes only serve symbols and paths)
        hits.push(format!(
            "SELECT 'a', path, '@anchor', anchor, 0, start, CASE WHEN text = {pq} THEN 1 ELSE 2 END
             FROM anchors WHERE text >= {pq} AND text < {phi}"
        ));
    }
    if let Some(fts) = fts_query(q) {
        let pm = bind(&mut p, Sql::Text(fts));
        let from = "FROM names_fts JOIN names n ON n.id = names_fts.rowid";
        hits.push(format!(
            "SELECT 's', s.path, s.kind, s.qualified_name, s.ordinal, s.name_start, 3 {from}
             JOIN symbols s ON s.path = n.path AND (s.name = n.text OR s.qualified_name = n.text) WHERE names_fts MATCH {pm}
             AND NOT {}",
            local_sql("s")
        ));
        hits.push(format!(
            "SELECT 'a', a.path, '@anchor', a.anchor, 0, a.start,
             CASE WHEN a.text = {pq} THEN 1 WHEN a.text >= {pq} AND a.text < {phi} THEN 2 ELSE 3 END
             {from} JOIN anchors a ON a.path = n.path AND a.text = n.text WHERE names_fts MATCH {pm}"
        ));
        hits.push(format!(
            "SELECT 'f', n.path, '@file', n.path, 0, 0, 3 {from} WHERE n.text = n.path AND names_fts MATCH {pm}"
        ));
    }
    let lang = if languages.is_empty() {
        String::new()
    } else {
        format!(" AND f.language IN ({})", in_list(&mut p, &languages))
    };
    let (pl, po) = (
        bind(&mut p, Sql::Integer(limit as i64 + 1)),
        bind(&mut p, Sql::Integer(offset as i64)),
    );
    // a hit is found by several arms: they are grouped first, so the file is read and the order computed once for each
    let sql = format!(
        "WITH hit(t, path, kind, qn, ord, start, rank) AS ({}),
         one AS MATERIALIZED (SELECT t, path, kind, qn, ord, start, min(rank) AS r FROM hit
             GROUP BY t, path, kind, qn, ord, start)
         SELECT hit.t, hit.path, hit.kind, hit.qn, hit.ord, hit.start, {ROLE_ORDER} AS o
         FROM one AS hit JOIN files f ON f.path = hit.path{lang}
         ORDER BY max(hit.r, 1), {}, o, hit.r, hit.path, hit.start, hit.kind, hit.qn, hit.ord, hit.t LIMIT {pl} OFFSET {po}",
        hits.join(" UNION ALL "),
        // Ranks 0 (an exact qualified name or path) and 1 (every other match of the full name) are one rank: within it the
        // definitions come before the bindings, then the role orders, and only then the exact one goes first.
        binding_sql("hit.kind")
    );
    let rows = c
        .prepare(&sql)?
        .query_map(params_from_iter(p), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > limit;
    let mut owners = Owners::default();
    let mut items = vec![];
    for (t, path, kind, qn, ord, start) in rows.into_iter().take(limit) {
        paths.insert(path.clone());
        let file_language: String = c
            .prepare_cached("SELECT language FROM files WHERE path = ?1")?
            .query_row([&path], |r| r.get(0))?;
        let key = Key {
            path: path.clone(),
            kind: kind.clone(),
            qualified_name: qn.clone(),
            ordinal: ord,
        };
        let mut item = match t.as_str() {
            "s" => {
                let (name, language, ns, ne, is, ie, signature): (String, String, i64, i64, i64, i64, Option<String>) = c
                    .prepare_cached(
                        "SELECT name, language, name_start, name_end, item_start, item_end, signature FROM symbols
                         WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
                    )?
                    .query_row(params![path, kind, qn, ord], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                    })?;
                json!({"kind": kind, "name": name, "qualified_name": qn, "language": language,
                       "span": span(ns, ne), "item_span": span(is, ie),
                       // a config's holds what resolution reads of the file, which is not for an answer
                       "signature": signature.filter(|_| kind != crate::typescript::kind::CONFIG)})
            }
            "a" => {
                let (text, end): (Option<String>, i64) = c
                    .prepare_cached("SELECT text, end FROM anchors WHERE path = ?1 AND anchor = ?2 AND start = ?3")?
                    .query_row(params![path, qn, start], |r| Ok((r.get(0)?, r.get(1)?)))?;
                json!({"kind": "anchor", "name": text.unwrap_or_else(|| qn.clone()), "qualified_name": format!("{path}#{qn}"),
                       "language": file_language, "span": span(start, end), "item_span": span(start, end), "signature": null})
            }
            _ => {
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                json!({"kind": "file", "name": name, "qualified_name": path, "language": file_language,
                       "span": span(0, 0), "item_span": span(0, 0), "signature": null})
            }
        };
        item["key"] = key.json();
        item["path"] = json!(path);
        item["edge_counts"] = out_counts(c, &mut owners, &key, t == "a")?;
        item["in_counts"] = in_counts(c, &key)?;
        items.push(item);
    }
    let mut body = Map::new();
    body.insert("items".into(), Value::Array(items));
    Ok((body, more))
}

/// The condition on `symbols`, and its parameters, that a row is named `called`: as a name, and for a text with a
/// separator also as a qualified name, a `Type::method` / `Type.method` ending and `file:name`. Each term is read by the
/// index of the name or of the qualified name.
fn alias_condition(called: &str) -> (String, Vec<String>) {
    let mut cond = "name = ?1".to_owned();
    let mut p = vec![called.to_owned()];
    if called.contains(['.', ':']) {
        let (name, dotted) = spoken(called);
        cond += &format!(" OR qualified_name = ?1 OR ({})", spoken_sql("?2", "?3"));
        p.extend([name, dotted]);
    }
    if let Some((file, rest)) = file_form(called) {
        let (name, dotted) = spoken(rest);
        cond += &format!(
            " OR ({} AND {})",
            spoken_sql("?4", "?5"),
            file_sql("path", "?6")
        );
        p.extend([name, dotted, fold_case(&file.replace('\\', "/"))]);
    }
    (cond, p)
}

/// The outgoing edges of `key` by status: for a file all its sites, for a definition the sites it owns (the innermost definition).
fn out_counts(c: &Connection, owners: &mut Owners, key: &Key, anchor: bool) -> Result<Value> {
    let mut counts = [0; 3];
    match key.kind.as_str() {
        _ if anchor => {}
        "@file" => {
            let mut stmt = c.prepare_cached(
                "SELECT status, count(*) FROM edges WHERE site_path = ?1 GROUP BY status",
            )?;
            let mut rows = stmt.query([&key.path])?;
            while let Some(r) = rows.next()? {
                add_status(&mut counts, &r.get::<_, String>(0)?, r.get(1)?);
            }
        }
        "@line" => {}
        _ => {
            for e in owned_edges(c, owners, key, &EdgeFilter::default(), usize::MAX)? {
                add_status(&mut counts, &e.status, 1);
            }
        }
    }
    Ok(counts_json(counts[0], counts[1], Some(counts[2])))
}

// ---------------------------------------------------------------------------------------------------------------------
// relations

#[derive(Clone, Debug)]
struct EdgeRow {
    path: String,
    start: i64,
    end: i64,
    site_kind: String,
    kind: String,
    status: String,
    reason: Option<String>,
    decider: String,
    count: Option<i64>,
}

impl EdgeRow {
    fn site(&self) -> (&str, i64, i64, &str) {
        (&self.path, self.start, self.end, &self.site_kind)
    }
}

const EDGE_COLS: &str = "e.site_path, e.site_start, e.site_end, e.site_kind, e.kind, e.status, e.reason, e.decider, e.count";

#[derive(Default)]
struct EdgeFilter {
    kinds: Vec<String>,
    statuses: Vec<String>,
    /// Whether edges that lead only to locals are wanted.
    locals: bool,
}

impl EdgeFilter {
    /// ` AND …` clauses on the edge alias `e`, binding after the parameters already in `p`.
    fn clauses(&self, p: &mut Vec<Sql>) -> String {
        let mut out = String::new();
        if !self.kinds.is_empty() {
            out += &format!(" AND e.kind IN ({})", in_list(p, &self.kinds));
        }
        if !self.statuses.is_empty() {
            out += &format!(" AND e.status IN ({})", in_list(p, &self.statuses));
        }
        if !self.locals {
            out += &without_local_edges();
        }
        out
    }
}

/// The clause on the edge alias `e` that drops an edge whose targets are all locals.
fn without_local_edges() -> String {
    const SITE: &str =
        "x.site_path = e.site_path AND x.site_start = e.site_start AND x.site_end = e.site_end
         AND x.site_kind = e.site_kind";
    format!(
        " AND (NOT EXISTS (SELECT 1 FROM edge_targets x WHERE {SITE}) OR EXISTS (SELECT 1 FROM edge_targets x
         LEFT JOIN symbols y ON y.path = x.path AND y.kind = x.kind AND y.qualified_name = x.qualified_name
              AND y.ordinal = x.ordinal WHERE {SITE} AND NOT coalesce({}, 0)))",
        local_sql("y")
    )
}

fn edge_rows(c: &Connection, sql: &str, p: Vec<Sql>) -> Result<Vec<EdgeRow>> {
    // cached: a walk asks for the edges of thousands of definitions with one statement
    Ok(c.prepare_cached(sql)?
        .query_map(params_from_iter(p), |r| {
            Ok(EdgeRow {
                path: r.get(0)?,
                start: r.get(1)?,
                end: r.get(2)?,
                site_kind: r.get(3)?,
                kind: r.get(4)?,
                status: r.get(5)?,
                reason: r.get(6)?,
                decider: r.get(7)?,
                count: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

const BY_SITE: &str = "ORDER BY e.site_path, e.site_start, e.site_end, e.site_kind";

/// Edges whose targets include `key`, in site order, at most `need`.
fn in_edges(c: &Connection, key: &Key, filter: &EdgeFilter, need: usize) -> Result<Vec<EdgeRow>> {
    let mut p = vec![
        Sql::Text(key.path.clone()),
        Sql::Text(key.kind.clone()),
        Sql::Text(key.qualified_name.clone()),
        Sql::Integer(key.ordinal),
    ];
    let tail = filter.clauses(&mut p);
    let limit = bind(&mut p, Sql::Integer(need.min(i64::MAX as usize) as i64));
    edge_rows(
        c,
        &format!(
            "SELECT {EDGE_COLS} FROM edge_targets t JOIN edges e ON e.site_path = t.site_path AND e.site_start = t.site_start
             AND e.site_end = t.site_end AND e.site_kind = t.site_kind
             WHERE t.path = ?1 AND t.kind = ?2 AND t.qualified_name = ?3 AND t.ordinal = ?4{tail} {BY_SITE} LIMIT {limit}"
        ),
        p,
    )
}

/// Edges of the sites `key`'s definition owns (not those of a definition nested in it), in site order, at most `need`.
fn owned_edges(
    c: &Connection,
    owners: &mut Owners,
    key: &Key,
    filter: &EdgeFilter,
    need: usize,
) -> Result<Vec<EdgeRow>> {
    let item: Option<(i64, i64)> = c
        .prepare_cached(
            "SELECT item_start, item_end FROM symbols WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
        )?
        .query_row(params![key.path, key.kind, key.qualified_name, key.ordinal], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((start, end)) = item else {
        return Ok(vec![]);
    };
    let mut p = vec![
        Sql::Text(key.path.clone()),
        Sql::Integer(start),
        Sql::Integer(end),
    ];
    let tail = filter.clauses(&mut p);
    let rows = edge_rows(
        c,
        &format!(
            "SELECT {EDGE_COLS} FROM edges e WHERE e.site_path = ?1 AND e.site_start >= ?2 AND e.site_start <= ?3{tail} {BY_SITE}"
        ),
        p,
    )?;
    let mut out = vec![];
    for e in rows {
        if e.end <= end && owners.owner(c, &e.path, e.start, e.end)?.as_ref() == Some(key) {
            out.push(e);
            if out.len() >= need {
                break;
            }
        }
    }
    Ok(out)
}

/// Edges leaving `key`: a file's every site, a definition's owned sites, a line's sites within `line` (its byte range, from the
/// caller), nothing for an anchor.
fn out_edges(
    c: &Connection,
    owners: &mut Owners,
    key: &Key,
    filter: &EdgeFilter,
    need: usize,
    line: Option<(i64, i64)>,
) -> Result<Vec<EdgeRow>> {
    let limit = need.min(i64::MAX as usize) as i64;
    match key.kind.as_str() {
        "@anchor" => Ok(vec![]),
        "@file" | "@line" => {
            let mut p = vec![Sql::Text(key.path.clone())];
            let mut range = String::new();
            if key.kind == "@line" {
                let Some((s, e)) = line else {
                    return Ok(vec![]);
                };
                range = format!(
                    " AND e.site_start < {} AND e.site_end > {}",
                    bind(&mut p, Sql::Integer(e)),
                    bind(&mut p, Sql::Integer(s))
                );
            }
            let tail = filter.clauses(&mut p);
            let pl = bind(&mut p, Sql::Integer(limit));
            edge_rows(
                c,
                &format!(
                    "SELECT {EDGE_COLS} FROM edges e WHERE e.site_path = ?1{range}{tail} {BY_SITE} LIMIT {pl}"
                ),
                p,
            )
        }
        _ => owned_edges(c, owners, key, filter, need),
    }
}

/// The targets an answer lists: without the locals, unless it was asked for by position.
fn shown_targets(c: &Connection, e: &EdgeRow, locals: bool) -> Result<Vec<Key>> {
    let mut out = vec![];
    for key in edge_targets(c, e)? {
        if locals || !is_local(c, &key)? {
            out.push(key);
        }
    }
    Ok(out)
}

fn edge_targets(c: &Connection, e: &EdgeRow) -> Result<Vec<Key>> {
    let mut stmt = c.prepare_cached(
        "SELECT path, kind, qualified_name, ordinal FROM edge_targets
         WHERE site_path = ?1 AND site_start = ?2 AND site_end = ?3 AND site_kind = ?4
         ORDER BY path, kind, qualified_name, ordinal",
    )?;
    Ok(stmt
        .query_map(params![e.path, e.start, e.end, e.site_kind], |r| {
            Ok(Key {
                path: r.get(0)?,
                kind: r.get(1)?,
                qualified_name: r.get(2)?,
                ordinal: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// How `target` names a node of the graph: `(resolution JSON, the one key)`. Order: a key object (or its JSON text), `path#anchor`,
/// `path:line`, a path, a qualified name. More than one match is `ambiguous` and has no key.
fn resolve_target(c: &Connection, args: &Value) -> Result<(Value, Option<Key>)> {
    let ambiguous = |how: &str, keys: Vec<Key>| {
        let count = keys.len();
        let listed: Vec<Value> = keys.iter().take(MAX_CANDIDATES).map(Key::json).collect();
        (
            json!({"how": how, "status": "ambiguous", "key": null, "candidates": listed, "candidate_count": count}),
            None,
        )
    };
    let found = |how: &str, key: Key| {
        (
            json!({"how": how, "status": "resolved", "key": key.json(), "candidates": []}),
            Some(key),
        )
    };
    let missing = |reason: &str| {
        (
            json!({"how": "none", "status": "not_found", "key": null, "candidates": [], "reason": reason}),
            None,
        )
    };
    let target = args
        .get("target")
        .ok_or_else(|| invalid("target is required"))?;
    let object = match target {
        Value::Object(_) => Some(target.clone()),
        Value::String(s) if s.trim_start().starts_with('{') => {
            serde_json::from_str::<Value>(s).ok()
        }
        _ => None,
    };
    if let Some(v) = object {
        let key = Key::from_json(&v)
            .ok_or_else(|| invalid("target key needs path, kind, qualified_name and ordinal"))?;
        let exists = match key.kind.as_str() {
            "@file" => {
                key.ordinal == 0
                    && key.qualified_name == key.path
                    && find_file(c, &key.path)?.0 == [key.path.clone()]
            }
            "@line" => {
                key.qualified_name == key.path
                    && c.prepare_cached("SELECT line_count FROM files WHERE path = ?1")?
                        .query_row([&key.path], |r| r.get::<_, i64>(0))
                        .optional()?
                        .is_some_and(|n| (1..=n).contains(&key.ordinal))
            }
            "@anchor" => {
                if key.ordinal != 0 {
                    false
                } else {
                    // an id that occurs more than once names no one heading
                    let n = anchor_spans(c, &key.path, &key.qualified_name)?.len();
                    if n > 1 {
                        return Ok(duplicate_anchor(&ambiguous, &key, n));
                    }
                    n == 1
                }
            }
            _ => c
                .prepare_cached("SELECT count(*) FROM symbols WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4")?
                .query_row(params![key.path, key.kind, key.qualified_name, key.ordinal], |r| r.get::<_, i64>(0))?
                > 0,
        };
        return Ok(if exists {
            found("key", key)
        } else {
            missing("no_such_target")
        });
    }
    let text = target
        .as_str()
        .ok_or_else(|| invalid("target must be a string or a key object"))?;
    let mut reason = "no_such_target";
    // path#anchor
    for (i, _) in text.match_indices('#') {
        let (path, anchor) = (&text[..i], &text[i + 1..]);
        let (files, _) = find_file(c, path)?;
        if path.is_empty() || anchor.is_empty() || files.is_empty() {
            continue;
        }
        let mut hits = vec![];
        for f in files {
            let n = anchor_spans(c, &f, anchor)?.len();
            let key = Key {
                path: f,
                kind: "@anchor".into(),
                qualified_name: anchor.into(),
                ordinal: 0,
            };
            if n > 1 {
                return Ok(duplicate_anchor(&ambiguous, &key, n));
            }
            if n == 1 {
                hits.push(key);
            }
        }
        match hits.len() {
            0 => reason = "missing_anchor",
            1 => return Ok(found("anchor", hits.remove(0))),
            _ => return Ok(ambiguous("anchor", hits)),
        }
    }
    // path:line
    if let Some((path, line)) = text.rsplit_once(':')
        && !path.is_empty()
        && !line.is_empty()
        && line.bytes().all(|b| b.is_ascii_digit())
    {
        let (files, _) = find_file(c, path)?;
        match files.as_slice() {
            [] => {}
            [f] => {
                let lines: i64 = c
                    .prepare_cached("SELECT line_count FROM files WHERE path = ?1")?
                    .query_row([f], |r| r.get(0))?;
                return Ok(match line.parse::<i64>() {
                    Ok(n) if (1..=lines).contains(&n) => found(
                        "line",
                        Key {
                            path: f.clone(),
                            kind: "@line".into(),
                            qualified_name: f.clone(),
                            ordinal: n,
                        },
                    ),
                    _ => missing("line_out_of_range"),
                });
            }
            many => {
                return Ok(ambiguous(
                    "line",
                    many.iter().map(|f| Key::file(f)).collect(),
                ));
            }
        }
    }
    // a path
    let (files, folded) = find_file(c, text)?;
    match files.as_slice() {
        [] => {}
        [f] => {
            let (mut resolution, key) = found("path", Key::file(f));
            resolution["case_insensitive"] = json!(folded);
            return Ok((resolution, key));
        }
        many => {
            return Ok(ambiguous(
                "path",
                many.iter().map(|f| Key::file(f)).collect(),
            ));
        }
    }
    // a name, in any of the forms an agent writes it
    let (how, mut keys) = named_targets(c, text)?;
    Ok(match keys.len() {
        0 => missing(reason),
        1 => found(how, keys.remove(0)),
        _ => ambiguous(how, keys),
    })
}

/// The condition of `Type::method`, `Type.method` or a bare name on `symbols`: the name `?1`, and the qualified name
/// ends with the dotted form `?2` (see [spoken]).
fn spoken_sql(name: &str, dotted: &str) -> String {
    format!(
        "name = {name} AND (replace(qualified_name, '::', '.') = {dotted}
         OR substr(replace(qualified_name, '::', '.'), -length({dotted}) - 1) = '.' || {dotted})"
    )
}

/// The name and the dotted form of a target written `Type::method`, `Type.method` or `method`.
fn spoken(text: &str) -> (String, String) {
    let dotted = text.replace("::", ".");
    let name = dotted.rsplit('.').next().unwrap_or_default().to_owned();
    (name, dotted)
}

/// `file:name`, split at the last `:` that is not part of a `::`.
fn file_form(text: &str) -> Option<(&str, &str)> {
    let b = text.as_bytes();
    let at = (1..b.len()).rev().find(|&i| {
        b[i] == b':' && b[i - 1] != b':' && b.get(i + 1).is_some_and(|&next| next != b':')
    })?;
    Some((&text[..at], &text[at + 1..]))
}

/// The condition that `column` holds the path of an indexed file that `folded` names in full or by its last parts.
fn file_sql(column: &str, folded: &str) -> String {
    format!(
        "{column} IN (SELECT path FROM files WHERE folded_path = {folded}
         OR substr(folded_path, -length({folded}) - 1) = '/' || {folded})"
    )
}

/// Whether [`alias_definitions`] can find anything for the symbol: a `use` or an export may have its reference elsewhere in
/// the statement, another binding only at its own name. Asked first, as the statement is costly and most names bound in a
/// thousand files are a package's, which lead nowhere.
fn may_alias_sql(symbol: &str) -> String {
    format!(
        "{} AND ({symbol}.kind IN ('{}', '{}') OR EXISTS (SELECT 1 FROM edge_targets t WHERE t.site_path = {symbol}.path
             AND t.site_start = {symbol}.name_start AND t.site_end = {symbol}.name_end))",
        binding_sql(&format!("{symbol}.kind")),
        crate::rust::kind::USE,
        crate::typescript::kind::EXPORT,
    )
}

/// The definitions and bindings (never locals) that meet `cond`, and whether one of them [may
/// stand](may_alias_sql) for a definition.
fn symbol_keys(c: &Connection, cond: &str, p: &[String]) -> Result<(Vec<Key>, bool)> {
    let sql = format!(
        "SELECT path, kind, qualified_name, ordinal, {}
         FROM symbols AS s WHERE ({cond}) AND NOT {}
         -- `+path`: ordered by the key itself, SQLite reads the whole table rather than the index of the name
         ORDER BY +path, name_start, kind, ordinal",
        may_alias_sql("s"),
        local_sql("s")
    );
    let mut aliased = false;
    let keys = c
        .prepare_cached(&sql)?
        .query_map(params_from_iter(p), |r| {
            aliased |= r.get::<_, bool>(4)?;
            Ok(Key {
                path: r.get(0)?,
                kind: r.get(1)?,
                qualified_name: r.get(2)?,
                ordinal: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((keys, aliased))
}

/// The whole path of the Rust site `site` as written: the segments its qualifier holds before the first tag, and its name.
/// `::` alone is the qualifier of a path that starts with it.
fn site_path_sql(site: &str) -> String {
    let before = format!(
        "substr(coalesce({site}.qualifier, ''), 1, instr(coalesce({site}.qualifier, '') || '.', '.') - 1)"
    );
    format!("iif({before} IN ('', '::'), {before}, {before} || '::') || {site}.name")
}

/// The definition each import, use or export binding that meets `cond` stands for: the proven target of the binding's own
/// site, or for `export default` of a declaration the declared item. A binding whose own site is not proven has no entry.
/// With them, the bindings that lead somewhere in the repository: the own site has a `resolved` or `candidate` edge, or for
/// a renamed `use a::{self as c}` the segment before `self` has one or is `self`, `super` or `crate`.
/// One statement, as a name can be bound in a thousand files.
fn alias_definitions(
    c: &Connection,
    cond: &str,
    p: &[String],
) -> Result<(HashMap<Key, Key>, HashSet<Key>)> {
    // the reference at the binding's own name
    const NAMED: &str = "x.path = b.path AND x.start = b.name_start AND x.end = b.name_end";
    // a declaration inside the binding's own statement that its signature points at
    const DECLARED: &str = "d.path = b.path AND b.signature = 'local' || char(9) || d.name_start
        AND d.name_start >= b.item_start AND d.name_start < b.item_end AND d.kind NOT IN ('export', 'export_star')";
    let sql = format!(
        "WITH every AS NOT MATERIALIZED (SELECT * FROM symbols AS s WHERE ({cond}) AND {}),
         -- the forms whose reference may be elsewhere in the statement; an import's is always at its name
         b AS MATERIALIZED (SELECT * FROM every WHERE kind IN ('{use_}', '{export}')),
         -- `use a::{{self as c}}`: with the segment before `self`, where `c` is another name
         -- `prefix` is the path before `self` as written, without the mark of a block, and `module` its last segment
         renamed(path, kind, qn, ord, name, name_start, prefix, module) AS (
             SELECT path, kind, qualified_name, ordinal, name, name_start, prefix,
                 substr(prefix, length(rtrim(prefix, replace(prefix, ':', ''))) + 1)
             FROM (SELECT *, iif(written LIKE '@%', substr(written, instr(written, '::') + 2), written) AS prefix
                 FROM (SELECT *, substr(signature, 1, length(signature) - length('::self')) AS written FROM b
                     WHERE kind = '{use_}' AND signature LIKE '%::self'))),
         -- `stands`: whether the reference can make the binding stand for its target, or only lead somewhere
         own(path, kind, qn, ord, site_path, site_start, site_end, site_kind, stands) AS (
             -- an import, an export specifier and a `use` without `as` have the reference at their own name; a name
             -- that leads nowhere, as of a package, has no row in edge_targets, which is asked first
             SELECT b.path, b.kind, b.qualified_name, b.ordinal, t.site_path, t.site_start, t.site_end, t.site_kind, 1
             FROM every AS b CROSS JOIN edge_targets t
                 ON t.site_path = b.path AND t.site_start = b.name_start AND t.site_end = b.name_end
             UNION ALL
             -- `use a::b as c`: the last segment of the path, the one of that name closest before `as`
             SELECT b.path, b.kind, b.qualified_name, b.ordinal, y.path, y.start, y.end, y.kind, 1
             FROM b JOIN sites y ON y.path = b.path AND y.start >= b.item_start AND y.start < b.name_start
                 AND y.name = substr(b.signature, length(rtrim(b.signature, replace(b.signature, ':', ''))) + 1)
             WHERE b.kind = 'use' AND NOT EXISTS (SELECT 1 FROM sites x WHERE {NAMED})
                 AND NOT EXISTS (SELECT 1 FROM sites z WHERE z.path = y.path AND z.start > y.start
                     AND z.start < b.name_start AND z.name = y.name)
             UNION ALL
             -- `export default x` and `export = x`: the one reference the statement holds
             SELECT b.path, b.kind, b.qualified_name, b.ordinal, y.path, y.start, y.end, y.kind, 1
             FROM b JOIN sites y ON y.path = b.path AND y.start >= b.item_start AND y.start < b.item_end
             WHERE b.kind = 'export' AND b.signature IS NOT 'none' AND NOT EXISTS (SELECT 1 FROM sites x WHERE {NAMED})
                 AND NOT EXISTS (SELECT 1 FROM symbols d WHERE {DECLARED})
                 AND (SELECT count(*) FROM sites z WHERE z.path = b.path AND z.start >= b.item_start
                     AND z.start < b.item_end) = 1
             UNION ALL
             -- the segment before a renamed `self`: the site closest before the new name whose whole path is the one
             -- before `self`, so never one of another member of the group, as of `inner::a` beside `a`
             SELECT r.path, r.kind, r.qn, r.ord, y.path, y.start, y.end, y.kind, 0
             FROM renamed AS r JOIN sites y ON y.path = r.path AND y.start < r.name_start AND y.name = r.module
                 AND {path_y} = r.prefix
             WHERE r.name <> r.module AND NOT EXISTS (SELECT 1 FROM sites z WHERE z.path = y.path AND z.start > y.start
                 AND z.start < r.name_start AND z.name = y.name AND {path_z} = r.prefix)),
         target(path, kind, qn, ord, proven, to_path, to_kind, to_qn, to_ord) AS (
             SELECT own.path, own.kind, own.qn, own.ord, own.stands AND e.status = 'resolved', t.path, t.kind,
                 t.qualified_name, t.ordinal
             FROM own JOIN edges e ON e.site_path = own.site_path AND e.site_start = own.site_start
                 AND e.site_end = own.site_end AND e.site_kind = own.site_kind
                 AND e.status IN ('resolved', 'candidate')
             JOIN edge_targets t ON t.site_path = e.site_path AND t.site_start = e.site_start
                 AND t.site_end = e.site_end AND t.site_kind = e.site_kind
             UNION ALL
             -- `export default function f() {{}}`: the declaration itself
             SELECT b.path, b.kind, b.qualified_name, b.ordinal, 1, d.path, d.kind, d.qualified_name, d.ordinal
             FROM b JOIN symbols d ON {DECLARED} WHERE b.kind = 'export'
             UNION ALL
             -- `self`, `super` and `crate` have no reference and always name a module of the crate; the target is not read
             SELECT path, kind, qn, ord, 0, path, kind, qn, ord FROM renamed
             WHERE name <> module AND module IN ('self', 'super', 'crate'))
         SELECT target.path, target.kind, qn, ord, proven AND NOT {} AND NOT coalesce({}, 0), to_path, to_kind, to_qn,
             to_ord
         FROM target LEFT JOIN symbols y
             ON y.path = to_path AND y.kind = to_kind AND y.qualified_name = to_qn AND y.ordinal = to_ord",
        binding_sql("s.kind"),
        binding_sql("to_kind"),
        local_sql("y"),
        path_y = site_path_sql("y"),
        path_z = site_path_sql("z"),
        use_ = crate::rust::kind::USE,
        export = crate::typescript::kind::EXPORT,
    );
    let key = |r: &rusqlite::Row, i: usize| -> rusqlite::Result<Key> {
        Ok(Key {
            path: r.get(i)?,
            kind: r.get(i + 1)?,
            qualified_name: r.get(i + 2)?,
            ordinal: r.get(i + 3)?,
        })
    };
    let rows = c
        .prepare_cached(&sql)?
        .query_map(params_from_iter(p), |r| {
            Ok((key(r, 0)?, r.get::<_, bool>(4)?, key(r, 5)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // a binding with two different targets stands for neither
    let mut targets: HashMap<Key, Option<Key>> = HashMap::new();
    let mut leads = HashSet::new();
    for (binding, stands, to) in rows {
        leads.insert(binding.clone());
        if !stands {
            continue;
        }
        let entry = targets.entry(binding).or_insert_with(|| Some(to.clone()));
        if entry.as_ref() != Some(&to) {
            *entry = None;
        }
    }
    let stands = targets
        .into_iter()
        .filter_map(|(binding, to)| Some((binding, to?)))
        .collect();
    Ok((stands, leads))
}

/// `keys` as a JSON array for `json_each`: `[path, kind, qualified name, ordinal]` each.
fn keys_json<'a>(keys: impl IntoIterator<Item = &'a Key>) -> String {
    let rows: Vec<_> = keys
        .into_iter()
        .map(|k| (&k.path, &k.kind, &k.qualified_name, k.ordinal))
        .collect();
    json!(rows).to_string()
}

/// The join of `json_each(..) AS j` over [keys_json] with the symbol each entry names.
const KEY_SYMBOL: &str = "symbols AS s ON s.path = j.value ->> 0 AND s.kind = j.value ->> 1
     AND s.qualified_name = j.value ->> 2 AND s.ordinal = j.value ->> 3";

/// Orders the definitions a bare `name` found: exact qualified names first, then by role, then path and position.
fn order_definitions(c: &Connection, name: &str, keys: &mut Vec<Key>) -> Result<()> {
    let sql = format!(
        "WITH hit(t, path, kind, qn, ord, start) AS (
             SELECT iif(s.path IS NULL, 'f', 's'), j.value ->> 0, j.value ->> 1, j.value ->> 2, j.value ->> 3, s.name_start
             FROM json_each(?1) AS j LEFT JOIN {KEY_SYMBOL})
         SELECT hit.path, hit.kind, hit.qn, hit.ord FROM hit JOIN files f ON f.path = hit.path
         ORDER BY hit.qn != ?2, {ROLE_ORDER}, hit.path, hit.start, hit.kind, hit.ord"
    );
    *keys = c
        .prepare_cached(&sql)?
        .query_map(params![keys_json(keys.iter()), name], |r| {
            Ok(Key {
                path: r.get(0)?,
                kind: r.get(1)?,
                qualified_name: r.get(2)?,
                ordinal: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(())
}

/// What a name names. A bare name is every definition of that name; a longer one is its exact qualified name, and with
/// none that declares something also a `Type::method` / `Type.method` ending; with none of those, `file:name`. An import,
/// use or export binding with a proven definition stands for it, whatever its qualified name; one without stays a match
/// of its own. It is left out only when it is found by its name only, beside a declared one, and it leads nowhere in the
/// repository (see [alias_definitions]). Definitions come before bindings, and nothing is chosen among several.
fn named_targets(c: &Connection, text: &str) -> Result<(&'static str, Vec<Key>)> {
    let text = text.strip_suffix("()").unwrap_or(text);
    let bare = !text.contains(['.', ':']);
    let declared = |keys: &[Key]| {
        keys.iter()
            .any(|k| k.qualified_name == text && !is_binding(&k.kind))
    };
    let mut cond = "qualified_name = ?1".to_owned();
    let mut p = vec![text.to_owned()];
    let (mut keys, mut aliased) = if bare {
        (vec![], false)
    } else {
        symbol_keys(c, &cond, &p)?
    };
    let mut declares = declared(&keys);
    if bare || !declares {
        if bare {
            // every symbol of the name; an exact qualified name without a separator has that name
            cond = "name = ?1".to_owned();
        } else {
            let (name, dotted) = spoken(text);
            cond = format!("qualified_name = ?1 OR {}", spoken_sql("?2", "?3"));
            p.extend([name, dotted]);
        }
        (keys, aliased) = symbol_keys(c, &cond, &p)?;
        // exact qualified names first
        keys.sort_by_key(|k| k.qualified_name != text);
        declares = declared(&keys);
    }
    let mut how = if keys.iter().any(|k| k.qualified_name == text) {
        "qualified_name"
    } else {
        "name"
    };
    if keys.is_empty()
        && let Some((file, rest)) = file_form(text)
    {
        how = "file_name";
        let (name, dotted) = spoken(rest);
        cond = format!("{} AND {}", spoken_sql("?1", "?2"), file_sql("path", "?3"));
        p = vec![name, dotted, fold_case(&file.replace('\\', "/"))];
        (keys, aliased) = symbol_keys(c, &cond, &p)?;
    }
    let (aliases, leads) = if aliased {
        alias_definitions(c, &cond, &p)?
    } else {
        Default::default()
    };
    let (mut definitions, mut bindings) = (vec![], vec![]);
    let mut seen = HashSet::new();
    for mut key in keys {
        let mut bound = is_binding(&key.kind);
        if bound {
            match aliases.get(&key) {
                Some(definition) => (key, bound) = (definition.clone(), false),
                // found by its name only, beside a declared one, and leading nowhere in the repository
                None if declares && key.qualified_name != text && !leads.contains(&key) => continue,
                None => {}
            }
        }
        if seen.insert(key.clone()) {
            if bound {
                bindings.push(key);
            } else {
                definitions.push(key);
            }
        }
    }
    if bare && definitions.len() > 1 {
        order_definitions(c, text, &mut definitions)?;
    }
    definitions.append(&mut bindings);
    Ok((how, definitions))
}

/// A reference site: path, start, end, site kind, in the order the store sorts them.
type Site = (String, i64, i64, String);

fn site_of(e: &EdgeRow) -> Site {
    (e.path.clone(), e.start, e.end, e.site_kind.clone())
}

struct Hop {
    row: EdgeRow,
    depth: i64,
    outgoing: bool,
}

fn relations(
    c: &Connection,
    args: &Value,
    offset: usize,
    limit: usize,
    paths: &mut BTreeSet<String>,
) -> Result<(Map<String, Value>, bool)> {
    let direction = match args.get("direction") {
        None | Some(Value::Null) => "both",
        Some(v) => v
            .as_str()
            .filter(|d| ["in", "out", "both"].contains(d))
            .ok_or_else(|| invalid("direction must be in, out or both"))?,
    };
    let depth = match args.get("depth") {
        None | Some(Value::Null) => 1,
        Some(v) => v
            .as_i64()
            .filter(|d| (1..=3).contains(d))
            .ok_or_else(|| invalid("depth must be 1 to 3"))?,
    };
    let mut filter = EdgeFilter {
        kinds: list_arg(args, "kinds")?,
        statuses: list_arg(args, "status")?,
        locals: false,
    };
    let line = args
        .get("line_span")
        .and_then(|v| Some((v.get("start_byte")?.as_i64()?, v.get("end_byte")?.as_i64()?)));
    let (resolution, root) = resolve_target(c, args)?;
    // a file, a line of it, or the key of either or of a local: the place itself is asked about
    let by_position = match &root {
        Some(key) => matches!(key.kind.as_str(), "@file" | "@line") || is_local(c, key)?,
        None => false,
    };
    filter.locals = by_position;
    collect_paths(&resolution, paths);
    let mut body = Map::new();
    body.insert("target_resolution".into(), resolution);
    let Some(root) = root else {
        body.insert("edges".into(), json!([]));
        return Ok((body, false));
    };
    paths.insert(root.path.clone());
    let need = offset + limit + 1;
    let mut owners = Owners {
        locals: by_position,
        ..Owners::default()
    };
    let mut hops: Vec<Hop> = vec![];
    let mut seen_sites: HashSet<Site> = HashSet::new();
    let mut visited: HashSet<Key> = HashSet::from([root.clone()]);
    let mut frontier = vec![root.clone()];
    for level in 1..=depth {
        // Each node gives at most `fetch` edges. A node that gave that many may have more past its last site, so only the sites up
        // to the earliest such last site are known to be complete; if they do not fill the page, fetch more. This keeps a page the
        // same whichever offset it was asked at.
        let mut fetch = need;
        let layer = loop {
            let mut layer: Vec<Hop> = vec![];
            let mut complete_to: Option<Site> = None;
            for node in &frontier {
                let line = (level == 1).then_some(line).flatten();
                let mut gathered = vec![];
                if direction != "out" {
                    gathered.push((false, in_edges(c, node, &filter, fetch)?));
                }
                if direction != "in" {
                    gathered.push((true, out_edges(c, &mut owners, node, &filter, fetch, line)?));
                }
                for (outgoing, rows) in gathered {
                    if rows.len() >= fetch
                        && let Some(last) = rows.last().map(site_of)
                        && complete_to.as_ref().is_none_or(|w| last < *w)
                    {
                        complete_to = Some(last);
                    }
                    layer.extend(rows.into_iter().map(|row| Hop {
                        row,
                        depth: level,
                        outgoing,
                    }));
                }
            }
            let Some(limit_site) = complete_to else {
                break layer;
            };
            layer.retain(|h| site_of(&h.row) <= limit_site);
            let fresh: HashSet<Site> = layer
                .iter()
                .map(|h| site_of(&h.row))
                .filter(|s| !seen_sites.contains(s))
                .collect();
            if hops.len() + fresh.len() >= need {
                break layer;
            }
            fetch = fetch.saturating_mul(2);
        };
        let mut layer = layer;
        layer.sort_by(|a, b| (a.row.site(), a.outgoing).cmp(&(b.row.site(), b.outgoing)));
        // the next layer starts from everything this one reached, whether or not its site is listed again: the targets of an
        // outgoing edge, the owner of an incoming one
        let mut next: BTreeSet<Key> = BTreeSet::new();
        if level < depth {
            for hop in &layer {
                if hop.outgoing {
                    if hop.row.status != "unresolved" {
                        next.extend(shown_targets(c, &hop.row, by_position)?);
                    }
                } else {
                    next.insert(
                        owners
                            .owner(c, &hop.row.path, hop.row.start, hop.row.end)?
                            .unwrap_or_else(|| Key::file(&hop.row.path)),
                    );
                }
            }
        }
        // a site is listed once, at the first layer and direction that reach it
        for hop in layer {
            if seen_sites.insert(site_of(&hop.row)) {
                hops.push(hop);
            }
        }
        if hops.len() >= need || level == depth {
            break;
        }
        frontier = next
            .into_iter()
            .filter(|k| visited.insert(k.clone()))
            .collect();
        if frontier.is_empty() {
            break;
        }
    }
    let more = hops.len() > offset + limit;
    let mut edges = vec![];
    for hop in hops.into_iter().skip(offset).take(limit) {
        let e = &hop.row;
        paths.insert(e.path.clone());
        let (name, qualifier): (String, Option<String>) = c
            .prepare_cached("SELECT name, qualifier FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4")?
            .query_row(params![e.path, e.start, e.end, e.site_kind], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let owner = owners.owner(c, &e.path, e.start, e.end)?;
        let mut edge = json!({
            "depth": hop.depth, "direction": if hop.outgoing { "out" } else { "in" },
            "kind": e.kind, "status": e.status, "reason": e.reason, "decider": e.decider,
            "from": {"path": e.path, "span": span(e.start, e.end), "site_kind": e.site_kind, "name": name,
                     "qualifier": qualifier, "owner": owner.as_ref().map(Key::json)},
        });
        if let Some(n) = e.count {
            edge["count"] = json!(n);
        }
        let targets = shown_targets(c, e, by_position)?;
        match e.status.as_str() {
            "resolved" => {
                let key = targets
                    .first()
                    .ok_or_else(|| StoreError::Corrupt("a resolved edge has no target".into()))?;
                edge["to"] = target_json(c, key, paths)?;
            }
            "candidate" => {
                let listed = targets
                    .iter()
                    .map(|k| target_json(c, k, paths))
                    .collect::<Result<Vec<_>>>()?;
                edge["candidates"] = Value::Array(listed);
            }
            _ => {}
        }
        edges.push(edge);
    }
    body.insert("edges".into(), Value::Array(edges));
    Ok((body, more))
}

// ---------------------------------------------------------------------------------------------------------------------
// path:line

/// The byte range of physical line `n` (one-based) in `text` without its line ending, and the number of lines. CRLF, LF and a
/// lone CR each end one line; a trailing ending adds no line (architecture §5, schema 6).
fn line_bounds(text: &str, n: i64) -> (Option<(i64, i64)>, i64) {
    let bytes = text.as_bytes();
    let (mut line, mut start, mut i, mut found) = (1_i64, 0_usize, 0_usize, None);
    while i < bytes.len() {
        let width = match (bytes[i], bytes.get(i + 1)) {
            (b'\r', Some(b'\n')) => 2,
            (b'\r' | b'\n', _) => 1,
            _ => {
                i += 1;
                continue;
            }
        };
        if line == n {
            found = Some((start as i64, i as i64));
        }
        line += 1;
        i += width;
        start = i;
    }
    if start < bytes.len() {
        if line == n {
            found = Some((start as i64, bytes.len() as i64));
        }
        (found, line)
    } else {
        (found, line - 1)
    }
}

/// The byte range of the line a `path:line` `target` names, for `relations`' outgoing edges of that line (the caller passes it back
/// as `line_span: {start_byte, end_byte}`). The index keeps no line offsets, so the file is read once through `root`'s confined
/// access, and the answer is given only if what was read is what the graph indexed: the same canonical path, the same BLAKE3,
/// the same line count. It returns the canonical path, the decoded text the spans are positions in, and the span JSON.
///
/// `None` when `target` is not a line of an indexed file, when the indexed size is above `max_bytes` (nothing is read then:
/// the caller's rehash budget), or when the read is refused, fails or no longer matches the index.
pub fn line_span(
    c: &Connection,
    root: &Root,
    args: &Value,
    max_bytes: u64,
) -> Result<Option<(String, String, Value)>> {
    let (_, key) = resolve_target(c, args)?;
    let Some(key) = key.filter(|k| k.kind == "@line") else {
        return Ok(None);
    };
    let (hash, size, lines): (String, i64, i64) = c
        .prepare_cached("SELECT hash, size, line_count FROM files WHERE path = ?1")?
        .query_row([&key.path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    if u64::try_from(size).map_or(true, |size| size > max_bytes) {
        return Ok(None);
    }
    let Ok(read) = root.read_up_to(&key.path, size as u64) else {
        return Ok(None);
    };
    if read.rel != key.path || crate::index::hash(&read.bytes) != hash {
        return Ok(None);
    }
    let crate::index::Decoded::Text { text, .. } = crate::index::decode(&read.bytes) else {
        return Ok(None);
    };
    match line_bounds(&text, key.ordinal) {
        (Some((start, end)), total) if total == lines => {
            Ok(Some((read.rel, text, span(start, end))))
        }
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// drift

fn drift(
    c: &Connection,
    args: &Value,
    offset: usize,
    limit: usize,
    paths: &mut BTreeSet<String>,
) -> Result<(Map<String, Value>, bool)> {
    let mut reasons = list_arg(args, "reasons")?;
    if reasons.is_empty() {
        reasons = DRIFT_REASONS.iter().map(|r| (*r).to_owned()).collect();
    }
    if let Some(bad) = reasons
        .iter()
        .find(|r| !DRIFT_REASONS.contains(&r.as_str()))
    {
        return Err(invalid(format!("{bad:?} is not a drift reason")));
    }
    let mut p: Vec<Sql> = vec![];
    let reason_list = in_list(&mut p, &reasons);
    let mut scope = vec![];
    for given in list_arg(args, "paths")? {
        let folded = fold_case(given.replace('\\', "/").trim_end_matches('/'));
        let (exact, lo, hi) = (
            bind(&mut p, Sql::Text(folded.clone())),
            bind(&mut p, Sql::Text(format!("{folded}/"))),
            bind(&mut p, Sql::Text(format!("{folded}0"))),
        );
        // a document, or a folder: '/' and '0' are adjacent bytes, so the range is the folder's subtree
        scope.push(format!(
            "f.folded_path = {exact} OR (f.folded_path >= {lo} AND f.folded_path < {hi})"
        ));
    }
    let scope = if scope.is_empty() {
        String::new()
    } else {
        format!(" AND ({})", scope.join(" OR "))
    };
    let (pl, po) = (
        bind(&mut p, Sql::Integer(limit as i64 + 1)),
        bind(&mut p, Sql::Integer(offset as i64)),
    );
    let sql = format!(
        "SELECT {EDGE_COLS}, (SELECT s.name FROM sites s WHERE s.path = e.site_path AND s.start = e.site_start
                              AND s.end = e.site_end AND s.kind = e.site_kind),
                             (SELECT s.qualifier FROM sites s WHERE s.path = e.site_path AND s.start = e.site_start
                              AND s.end = e.site_end AND s.kind = e.site_kind)
         FROM edges e JOIN files f ON f.path = e.site_path
         WHERE e.kind IN ('doc_link', 'doc_file', 'doc_symbol') AND e.status = 'unresolved' AND e.reason IN ({reason_list}){scope}
         {BY_SITE} LIMIT {pl} OFFSET {po}"
    );
    let rows = c
        .prepare(&sql)?
        .query_map(params_from_iter(p), |r| {
            Ok((
                EdgeRow {
                    path: r.get(0)?,
                    start: r.get(1)?,
                    end: r.get(2)?,
                    site_kind: r.get(3)?,
                    kind: r.get(4)?,
                    status: r.get(5)?,
                    reason: r.get(6)?,
                    decider: r.get(7)?,
                    count: r.get(8)?,
                },
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > limit;
    let items: Vec<Value> = rows
        .into_iter()
        .take(limit)
        .map(|(e, name, qualifier)| {
            paths.insert(e.path.clone());
            let mut item = json!({"path": e.path, "span": span(e.start, e.end), "site_kind": e.site_kind, "name": name,
                                  "qualifier": qualifier, "kind": e.kind, "reason": e.reason, "decider": e.decider});
            if let Some(n) = e.count {
                item["count"] = json!(n);
            }
            item
        })
        .collect();
    let mut body = Map::new();
    body.insert("items".into(), Value::Array(items));
    Ok((body, more))
}

// ---------------------------------------------------------------------------------------------------------------------
// status

fn status(c: &Connection) -> Result<Map<String, Value>> {
    let languages = store::language_status(c)?;
    let meta = |key: &str| -> Result<Option<String>> {
        match c.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let mut counts = [0; 3];
    let mut stmt = c.prepare_cached("SELECT status, count(*) FROM edges GROUP BY status")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        add_status(&mut counts, &r.get::<_, String>(0)?, r.get(1)?);
    }
    let mut parse_status = BTreeMap::new();
    let mut stmt = c.prepare_cached(
        "SELECT parse_status, count(*) FROM files WHERE parse_status <> 'ok' GROUP BY parse_status",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        parse_status.insert(r.get::<_, String>(0)?, r.get::<_, i64>(1)?);
    }
    let files: i64 = c.query_row("SELECT count(*) FROM files", [], |r| r.get(0))?;
    let mut body = Map::new();
    body.insert("index_state".into(), json!(languages.index_state));
    body.insert("partitions".into(), json!(languages.partitions));
    body.insert(
        "languages".into(),
        Value::Array(
            languages
                .languages
                .iter()
                .map(|l| json!({"language": l.language, "kind": l.kind, "tier": l.tier, "files": l.files}))
                .collect(),
        ),
    );
    body.insert("files".into(), json!(files));
    let mut roles = BTreeMap::<String, BTreeMap<String, i64>>::new();
    let mut stmt =
        c.prepare_cached("SELECT language, role, count(*) FROM files GROUP BY language, role")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        roles
            .entry(r.get(0)?)
            .or_default()
            .insert(r.get(1)?, r.get(2)?);
    }
    body.insert("roles".into(), json!(roles));
    body.insert(
        "edge_counts".into(),
        counts_json(counts[0], counts[1], Some(counts[2])),
    );
    body.insert("parse_status".into(), json!(parse_status));
    if let Some(why) = store::tracked_unknown(c)? {
        body.insert(
            "tracked_files".into(),
            json!(format!(
                "tracked files that an ignore rule matches may be missing: {why}"
            )),
        );
    }
    body.insert("head".into(), json!(meta("head")?));
    body.insert("components".into(), json!(meta("components")?));
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::{fts_query, line_bounds};

    #[test]
    fn line_bounds_follow_the_store_line_rules() {
        assert_eq!(line_bounds("", 1), (None, 0));
        assert_eq!(line_bounds("a\r\nbb\rc\n", 2), (Some((3, 5)), 3));
        assert_eq!(line_bounds("a\r\nbb\rc\n", 3), (Some((6, 7)), 3));
        assert_eq!(line_bounds("a\n\nz", 2), (Some((2, 2)), 3));
        assert_eq!(line_bounds("a\nz", 3), (None, 2));
    }

    #[test]
    fn fts_query_quotes_words_and_drops_short_ones() {
        assert_eq!(
            fts_query("parse config").as_deref(),
            Some("\"parse\" AND \"config\"")
        );
        assert_eq!(fts_query("a b cd"), None);
        // the quotes count: a quoted letter is a three-character token
        assert_eq!(fts_query("a \"b\" cd").as_deref(), Some("\"\"\"b\"\"\""));
        assert_eq!(
            fts_query("say \"hi\" 한글이름").as_deref(),
            Some("\"say\" AND \"\"\"hi\"\"\" AND \"한글이름\"")
        );
    }
}
