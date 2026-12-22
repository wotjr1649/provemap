//! What a change of TypeScript facts reaches (docs/architecture.md §3, "Invalidation").

use super::extract::DEEP_AT;
use super::resolve::World;
use super::{kind, vis};
use crate::index::{Foreign, Reach, SymbolChange, SymbolRow, SymbolRows};
use crate::model::SymbolKey;
use crate::store;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A symbol's signature and `super:` attributes with each byte offset (a name start in the same file) replaced by
/// `name(offset)`. Only the fields the extractor writes offsets into are read.
fn map_starts(
    kind: &str,
    signature: Option<&str>,
    attributes: &str,
    name: &mut dyn FnMut(u32) -> String,
) -> (Option<String>, String) {
    let mut list = |starts: &str| {
        let each = starts.split(',').map(|s| match s.parse() {
            Ok(at) if at != DEEP_AT => name(at),
            _ => s.to_string(),
        });
        each.collect::<Vec<_>>().join(",")
    };
    let signature = signature.map(|s| {
        let head = match kind {
            kind::EXPORT => &["local\t"][..],
            kind::IMPORT_ALIAS => &[""],
            kind::CLASS | kind::VARIABLE | kind::PARAMETER | kind::PROPERTY => {
                &["extends\t", "type\t", "new\t"]
            }
            _ => &[],
        };
        match head.iter().find_map(|h| Some((h, s.strip_prefix(h)?))) {
            Some((head, rest)) => match rest.split_once('\t') {
                Some((starts, chain)) => format!("{head}{}\t{chain}", list(starts)),
                None => format!("{head}{}", list(rest)),
            },
            None => s.to_string(),
        }
    });
    // `super:<meanings>/<starts>/<chain>` in the JSON array of attributes; no name holds a quote
    let attributes = attributes.split('"').map(|a| {
        a.strip_prefix("super:")
            .and_then(|s| s.split_once('/'))
            .and_then(|(ns, s)| Some((ns, s.split_once('/')?)))
            .map_or_else(
                || a.to_string(),
                |(ns, (starts, chain))| format!("super:{ns}/{}/{chain}", list(starts)),
            )
    });
    (signature, attributes.collect::<Vec<_>>().join("\""))
}

/// Whether a lexical lookup may find a symbol of this kind.
fn bindable(kind: &str) -> bool {
    !matches!(
        kind,
        kind::MODULE
            | kind::CONFIG
            | kind::EXPORT
            | kind::EXPORT_STAR
            | kind::REFERENCE
            | kind::AMBIENT_MODULE
            | kind::METHOD
            | kind::PROPERTY
    )
}

/// Replaces the offsets of one file's symbol rows by the declarations they point at: `<kind name ordinal/n>`, where
/// `n` counts the file's declarations of that name. An edit that only moves text leaves this alone; a lookup that
/// comes to bind another declaration, or one of a name that gains or loses a declaration, changes it.
pub(super) fn comparable(symbols: &mut [(u32, SymbolKey, SymbolRow)]) {
    let mut count: HashMap<&str, u32> = HashMap::new();
    for (_, _, row) in symbols.iter().filter(|s| bindable(&s.1.kind)) {
        *count.entry(&row.0).or_default() += 1;
    }
    let mut at: HashMap<u32, Vec<String>> = HashMap::new();
    for (start, key, row) in symbols.iter().filter(|s| bindable(&s.1.kind)) {
        at.entry(*start).or_default().push(format!(
            "{}/{}>",
            reference(key),
            count[row.0.as_str()]
        ));
    }
    let mut name = |a: u32| at.get(&a).map_or_else(|| a.to_string(), |d| d.join("+"));
    for (_, key, row) in symbols {
        (row.3, row.2) = map_starts(&key.kind, row.3.as_deref(), &row.2, &mut name);
    }
}

/// How [comparable] begins its name of a declaration.
fn reference(key: &SymbolKey) -> String {
    format!("<{} {} {}", key.kind, key.qualified_name, key.ordinal)
}

/// Whether no other file and no other declaration can name a symbol: a local, a parameter or a function inside a
/// function, neither exported nor global nor a member, that no signature or `super:` attribute of its file holds.
/// `held` is what [held] of its file found.
fn local(key: &SymbolKey, row: &SymbolRow, held: &HashSet<String>) -> bool {
    let in_function = matches!(&row.4.0, Some(k) if k == kind::FUNCTION || k == kind::METHOD);
    (matches!(
        key.kind.as_str(),
        kind::VARIABLE | kind::PARAMETER | kind::TYPE_PARAMETER
    ) || (key.kind == kind::FUNCTION && in_function))
        && row.1.is_none()
        && !row.2.contains("\"property\"")
        // a name with these would not be read back from [held]
        && !key.qualified_name.contains(['<', '>', '/'])
        && !held.contains(reference(key).as_str())
}

/// The declarations that the rows of one file, before or after the change, name ([comparable]).
fn held(path: &str, rows: [&SymbolRows; 2]) -> HashSet<String> {
    let first = SymbolKey {
        path: path.to_string(),
        kind: String::new(),
        qualified_name: String::new(),
        ordinal: 0,
    };
    let mut out = HashSet::new();
    for rows in rows {
        for (_, row) in rows.range(&first..).take_while(|(k, _)| k.path == path) {
            for text in [Some(&row.2), row.3.as_ref()].into_iter().flatten() {
                for (at, _) in text.match_indices('<') {
                    if let Some((name, _)) = text[at..]
                        .split_once('>')
                        .and_then(|(r, _)| r.rsplit_once('/'))
                    {
                        out.insert(name.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Whether two rows of an import binding differ only in what a narrowing in the same file may call.
fn only_narrowing(before: &SymbolRow, after: &SymbolRow) -> bool {
    let rest = |a: &str| -> Vec<String> {
        let all: Vec<String> = serde_json::from_str(a).unwrap_or_default();
        all.into_iter()
            .filter(|a| a != "narrowable" && !a.starts_with("guard_call:"))
            .collect()
    };
    (&before.0, &before.1, &before.3, &before.4) == (&after.0, &after.1, &after.3, &after.4)
        && rest(&before.2) == rest(&after.2)
}

/// What rules 2 and 3 act on: the changes some site of another file can see, and of those the ones another file can
/// reach through an import (a member of an object that only its function holds is matched by name alone). `owned`
/// says whether a path is TypeScript's; of a JavaScript file it reads ambient modules and references only.
pub(super) fn seen<'a>(
    owned: &dyn Fn(&str) -> bool,
    changed: Vec<SymbolChange<'a>>,
    before: &SymbolRows,
    after: &SymbolRows,
) -> (Vec<SymbolChange<'a>>, Vec<SymbolChange<'a>>) {
    let mut files: HashMap<&str, HashSet<String>> = HashMap::new();
    let (mut names, mut exports) = (vec![], vec![]);
    for c in changed {
        let path = c.key.path.as_str();
        if !owned(path) {
            if matches!(c.key.kind.as_str(), kind::AMBIENT_MODULE | kind::REFERENCE) {
                names.push(c);
                exports.push(c);
            }
            continue;
        }
        let held = files
            .entry(path)
            .or_insert_with(|| held(path, [before, after]));
        let unseen = match (c.key.kind.as_str(), c.before, c.after) {
            (kind::IMPORT | kind::IMPORT_ALIAS, Some(b), Some(a)) => only_narrowing(b, a),
            _ => c
                .before
                .into_iter()
                .chain(c.after)
                .all(|r| local(c.key, r, held)),
        };
        if unseen {
            continue;
        }
        names.push(c);
        let member = matches!(c.key.kind.as_str(), kind::METHOD | kind::PROPERTY);
        let mut parent = c.after.or(c.before).map(|r| &r.4);
        let mut hidden = false;
        while member && let Some((Some(k), Some(q), Some(o))) = parent {
            let key = SymbolKey {
                path: path.to_string(),
                kind: k.clone(),
                qualified_name: q.clone(),
                ordinal: u32::try_from(*o).unwrap_or(u32::MAX),
            };
            let row = after.get(&key).or_else(|| before.get(&key));
            hidden |= row.is_some_and(|r| local(&key, r, held));
            parent = row.map(|r| &r.4);
        }
        if !hidden {
            exports.push(c);
        }
    }
    (names, exports)
}

/// A symbol of a file as rule 3 reads it after the change.
struct Row {
    key: SymbolKey,
    name: String,
    start: u32,
    signature: Option<String>,
    visibility: Option<String>,
    attributes: String,
    parent: Option<(String, String, u32)>,
}

impl Row {
    fn is_local_variable(&self) -> bool {
        matches!(
            self.key.kind.as_str(),
            kind::VARIABLE | kind::PARAMETER | kind::TYPE_PARAMETER
        ) && self.visibility.is_none()
            && !self.attributes.contains("\"property\"")
    }

    fn is_heir(&self) -> bool {
        matches!(self.key.kind.as_str(), kind::CLASS | kind::INTERFACE)
            && self.attributes.contains("\"super:")
    }
}

fn rows(conn: &Connection, path: &str) -> store::Result<Vec<Row>> {
    let mut stmt = conn.prepare_cached(
        "SELECT kind, qualified_name, ordinal, name, name_start, signature, visibility, attributes, parent_kind,
         parent_qualified_name, parent_ordinal FROM symbols WHERE path = ?1 AND language = 'typescript'",
    )?;
    let rows = stmt.query_map([path], |r| {
        let parent: (Option<String>, Option<String>, Option<u32>) =
            (r.get(8)?, r.get(9)?, r.get(10)?);
        Ok(Row {
            key: SymbolKey {
                path: path.to_string(),
                kind: r.get(0)?,
                qualified_name: r.get(1)?,
                ordinal: r.get(2)?,
            },
            name: r.get(3)?,
            start: r.get(4)?,
            signature: r.get(5)?,
            visibility: r.get(6)?,
            attributes: r.get(7)?,
            parent: match parent {
                (Some(k), Some(q), Some(o)) => Some((k, q, o)),
                _ => None,
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The name starts that a file's rows look up, leaving out the rows only their own file reads: a local variable
/// counts once such a row looks it up. A lookup of another file's site goes through no other row.
fn looked_up(rows: &[Row]) -> HashSet<u32> {
    let mut locals: HashMap<u32, Vec<&Row>> = HashMap::new();
    let mut todo = vec![];
    for row in rows {
        if row.is_local_variable() {
            locals.entry(row.start).or_default().push(row);
        } else {
            todo.push(row);
        }
    }
    let mut out = HashSet::new();
    while let Some(row) = todo.pop() {
        map_starts(
            &row.key.kind,
            row.signature.as_deref(),
            &row.attributes,
            &mut |at| {
                out.insert(at);
                todo.extend(locals.remove(&at).into_iter().flatten());
                at.to_string()
            },
        );
    }
    out
}

/// The rows of a file by their parent's kind, qualified name and ordinal.
type Children<'a> = HashMap<(&'a str, &'a str, u32), Vec<&'a Row>>;

fn members<'c, 'a>(children: &'c Children<'a>, of: &'c Row) -> impl Iterator<Item = &'a Row> + 'c {
    let key = (
        of.key.kind.as_str(),
        of.key.qualified_name.as_str(),
        of.key.ordinal,
    );
    children.get(&key).into_iter().flatten().copied()
}

/// The members of the classes and interfaces that extend or implement something, those in `only` when it is given:
/// what [super::resolve] finds by name among the types that narrow one.
fn heirs(rows: &[Row], only: Option<&HashSet<&SymbolKey>>, into: &mut BTreeSet<String>) {
    let mut children: Children = HashMap::new();
    for row in rows {
        if let Some((k, q, o)) = &row.parent {
            children.entry((k, q, *o)).or_default().push(row);
        }
    }
    for class in rows.iter().filter(|r| match only {
        Some(keys) => keys.contains(&r.key),
        None => r.is_heir(),
    }) {
        for m in members(&children, class) {
            if matches!(m.key.kind.as_str(), kind::METHOD | kind::PROPERTY) {
                into.insert(m.name.clone());
                if m.name == "constructor" {
                    // its parameter properties
                    into.extend(members(&children, m).map(|p| p.name.clone()));
                }
            }
        }
    }
}

/// Each file's rows and [looked_up] of them, read once.
type Loaded = HashMap<String, (Vec<Row>, HashSet<u32>)>;

fn load<'a>(
    cache: &'a mut Loaded,
    conn: &Connection,
    path: &str,
) -> store::Result<&'a (Vec<Row>, HashSet<u32>)> {
    if !cache.contains_key(path) {
        let rows = rows(conn, path)?;
        let looked_up = looked_up(&rows);
        cache.insert(path.to_string(), (rows, looked_up));
    }
    Ok(&cache[path])
}

/// What a file takes from another.
enum Take {
    /// An import binding of `imported`, whose name starts at `at`.
    Import { imported: String, at: u32 },
    /// `export { imported as exported } from`, `*` for `export * as exported from`.
    From { imported: String, exported: String },
    /// `export * from`.
    Star,
}

/// Who takes from each file, by module resolution as the graph now is.
fn takers(
    conn: &Connection,
    world: &mut World,
) -> store::Result<HashMap<String, Vec<(String, Take)>>> {
    let mut stmt = conn.prepare_cached(
        "SELECT path, kind, name, name_start, signature FROM symbols WHERE language = 'typescript'
         AND kind IN (?1, ?2, ?3)",
    )?;
    let mut rows = stmt.query([kind::IMPORT, kind::EXPORT, kind::EXPORT_STAR])?;
    let mut out: HashMap<String, Vec<(String, Take)>> = HashMap::new();
    while let Some(r) = rows.next()? {
        let (from, k, name, at): (String, String, String, u32) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
        let sig: String = r.get::<_, Option<String>>(4)?.unwrap_or_default();
        let (spec, require, take) = match k.as_str() {
            kind::IMPORT => {
                let (imported, spec) = sig.split_once('\t').unwrap_or(("", ""));
                let take = Take::Import {
                    imported: imported.to_string(),
                    at,
                };
                (spec, imported == "=", take)
            }
            kind::EXPORT => {
                let Some((imported, spec)) =
                    sig.strip_prefix("from\t").and_then(|s| s.split_once('\t'))
                else {
                    continue;
                };
                let take = Take::From {
                    imported: imported.to_string(),
                    exported: name,
                };
                (spec, imported == "=", take)
            }
            _ => (sig.as_str(), false, Take::Star),
        };
        if let Some(target) = world.target(&from, spec, require) {
            out.entry(target).or_default().push((from, take));
        }
    }
    Ok(out)
}

/// The names a module's importers may find changed; every name when `None`.
type Names = Option<BTreeSet<String>>;

/// Widens what a file exposes; whether that changed anything.
fn expose(exposed: &mut BTreeMap<String, Names>, path: &str, names: Names) -> bool {
    match exposed.get_mut(path) {
        None => {
            exposed.insert(path.to_string(), names);
            true
        }
        Some(None) => false,
        Some(old @ Some(_)) if names.is_none() => {
            *old = None;
            true
        }
        Some(Some(old)) => {
            let len = old.len();
            old.extend(names.into_iter().flatten());
            old.len() != len
        }
    }
}

/// Rule 3: the files whose sites may answer otherwise through an import of a changed file, and the member names that
/// may answer otherwise wherever a receiver's type is narrowed. Every site when the reach cannot be told: a file
/// added, removed, or read before and not now; a global, ambient or configuration declaration; an augmentation.
pub(super) fn importers(
    conn: &Connection,
    world: &mut Option<World>,
    foreign: &Foreign,
    changed: &[SymbolChange],
    files: &[String],
) -> store::Result<Reach> {
    let every = || {
        Ok(Reach {
            every: true,
            ..Reach::default()
        })
    };
    let wide = |c: &SymbolChange| {
        matches!(
            c.key.kind.as_str(),
            kind::AMBIENT_MODULE | kind::REFERENCE | kind::CONFIG
        ) || c
            .before
            .into_iter()
            .chain(c.after)
            .any(|r| r.1.as_deref() == Some(vis::GLOBAL))
    };
    if !files.is_empty() || changed.iter().any(wide) {
        return every();
    }
    let augments = changed.iter().any(|c| match c.key.kind.as_str() {
        kind::EXPORT_STAR | kind::NAMESPACE | kind::ENUM => true,
        kind::EXPORT => c
            .before
            .into_iter()
            .chain(c.after)
            .any(|r| r.3.as_deref().is_some_and(|s| s.starts_with("from\t"))),
        _ => false,
    });
    if augments && !super::resolve::ambient_modules(conn)?.is_empty() {
        return every();
    }
    // what a file declares globally or for another module is read through no import
    let mut declares = conn.prepare_cached(
        "SELECT 1 FROM symbols WHERE language = 'typescript' AND path = ?1 AND (kind = ?2 OR visibility = ?3) LIMIT 1",
    )?;
    let mut declares = |path: &str| -> store::Result<bool> {
        Ok(declares.exists([path, kind::AMBIENT_MODULE, vis::GLOBAL])?)
    };

    let mut by_path: BTreeMap<&str, Vec<&SymbolChange>> = BTreeMap::new();
    for c in changed {
        by_path.entry(&c.key.path).or_default().push(c);
    }
    let mut exposed: BTreeMap<String, Names> = BTreeMap::new();
    let mut todo = vec![];
    // the names of the members whose narrowing may answer otherwise
    let mut members = BTreeSet::new();
    let mut heirs_of_changed: HashMap<&str, HashSet<&SymbolKey>> = HashMap::new();
    for (path, list) in &by_path {
        if declares(path)? {
            return every();
        }
        // declarations only added or removed, each at the top or inside another such, change the names they have at
        // the top and no other; any other change may change any name
        let came_or_went = |c: &SymbolChange| c.before.is_none() != c.after.is_none();
        let whole: HashSet<(&str, &str, i64)> = list
            .iter()
            .filter(|c| came_or_went(c))
            .map(|c| {
                (
                    c.key.kind.as_str(),
                    c.key.qualified_name.as_str(),
                    i64::from(c.key.ordinal),
                )
            })
            .collect();
        // an interface or a namespace merges with a class or interface of its name in a file that declares something
        // global, whichever file it is in itself
        for c in list.iter().filter(|c| {
            came_or_went(c) && matches!(c.key.kind.as_str(), kind::INTERFACE | kind::NAMESPACE)
        }) {
            let Some(row) = c.after.or(c.before) else {
                continue;
            };
            let merges = conn
                .prepare_cached(
                    "SELECT 1 FROM symbols c WHERE c.language = 'typescript' AND c.name = ?1 AND c.kind IN (?2, ?3)
                     AND EXISTS (SELECT 1 FROM symbols g WHERE g.path = c.path AND g.visibility = ?4) LIMIT 1",
                )?
                .exists([row.0.as_str(), kind::CLASS, kind::INTERFACE, vis::GLOBAL])?;
            if merges {
                return every();
            }
        }
        let mut names = BTreeSet::new();
        let mut any = false;
        for c in list {
            let Some(row) = c.after.or(c.before) else {
                continue;
            };
            any |= !came_or_went(c) || c.key.kind == kind::EXPORT_STAR;
            match &row.4 {
                (Some(k), Some(q), Some(o)) => any |= !whole.contains(&(k, q, *o)),
                _ => {
                    names.insert(row.0.clone());
                }
            }
            if matches!(c.key.kind.as_str(), kind::METHOD | kind::PROPERTY)
                || row.2.contains("\"property\"")
            {
                members.insert(row.0.clone());
            }
            if matches!(c.key.kind.as_str(), kind::CLASS | kind::INTERFACE)
                && c.before
                    .into_iter()
                    .chain(c.after)
                    .any(|r| r.2.contains("\"super:"))
            {
                heirs_of_changed.entry(path).or_default().insert(c.key);
            }
        }
        expose(&mut exposed, path, (!any).then_some(names));
        todo.push(path.to_string());
    }
    if todo.is_empty() {
        return Ok(Reach::default());
    }

    let takers = takers(conn, super::resolve::world(world, conn, foreign)?)?;
    let mut cache = Loaded::new();
    let mut reached = BTreeSet::new();
    for (path, keys) in &heirs_of_changed {
        heirs(&load(&mut cache, conn, path)?.0, Some(keys), &mut members);
    }
    let (mut heired, mut chased) = (HashSet::new(), HashSet::new());
    loop {
        while let Some(f) = todo.pop() {
            let names = exposed[&f].clone();
            let has = |n: &str| names.as_ref().is_none_or(|s| s.contains(n));
            for (from, take) in takers.get(&f).into_iter().flatten() {
                let adds = match take {
                    Take::Import { imported, at } => {
                        if !matches!(imported.as_str(), "*" | "=") && !has(imported) {
                            continue;
                        }
                        reached.insert(from.clone());
                        let (rows, looked_up) = load(&mut cache, conn, from)?;
                        // `export import x = require(…)` gives the binding away itself
                        let given = looked_up.contains(at)
                            || rows.iter().any(|r| {
                                r.start == *at
                                    && r.key.kind == kind::IMPORT
                                    && r.visibility.is_some()
                            });
                        if !given {
                            continue;
                        }
                        None
                    }
                    Take::From { imported, exported } => {
                        if imported != "*" && !has(imported) {
                            continue;
                        }
                        reached.insert(from.clone());
                        Some(BTreeSet::from([exported.clone()]))
                    }
                    Take::Star => {
                        reached.insert(from.clone());
                        names.clone().map(|mut n| {
                            n.remove("default");
                            n
                        })
                    }
                };
                if expose(&mut exposed, from, adds) {
                    todo.push(from.clone());
                }
            }
        }
        // a file that may have changed in any name may have changed what its classes extend
        for (path, _) in exposed.iter().filter(|(_, n)| n.is_none()) {
            if heired.insert(path.clone()) {
                heirs(&load(&mut cache, conn, path)?.0, None, &mut members);
            }
        }
        let new: Vec<String> = members
            .iter()
            .filter(|m| chased.insert((*m).clone()))
            .cloned()
            .collect();
        if new.is_empty() {
            break;
        }
        // an import alias into such a member is read by sites that do not write its name
        let mut stmt = conn.prepare_cached(
            "SELECT path, signature FROM symbols WHERE language = 'typescript' AND kind = ?1",
        )?;
        let mut aliases = stmt.query([kind::IMPORT_ALIAS])?;
        while let Some(r) = aliases.next()? {
            let (path, signature): (String, Option<String>) = (r.get(0)?, r.get(1)?);
            let chain = signature.as_deref().and_then(|s| s.rsplit('\t').next());
            if chain.is_some_and(|c| c.split('.').skip(1).any(|s| new.iter().any(|m| m == s))) {
                reached.insert(path.clone());
                if expose(&mut exposed, &path, None) {
                    todo.push(path);
                }
            }
        }
    }
    for path in &reached {
        if declares(path)? {
            return every();
        }
    }
    Ok(Reach {
        every: false,
        names: members,
        files: reached,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What rule 2 compares of the class `K` in a text.
    fn class_k(text: &str) -> (Option<String>, String) {
        let (symbols, _) = super::super::extract::extract("a.ts", text, false).unwrap();
        let mut ordinals: HashMap<(String, String), u32> = HashMap::new();
        let mut rows: Vec<(u32, SymbolKey, SymbolRow)> = symbols
            .into_iter()
            .map(|s| {
                let n = ordinals
                    .entry((s.kind.clone(), s.qualified_name.clone()))
                    .or_default();
                let key = SymbolKey {
                    path: "a.ts".into(),
                    kind: s.kind,
                    qualified_name: s.qualified_name,
                    ordinal: *n,
                };
                *n += 1;
                let attributes = serde_json::to_string(&s.attributes).unwrap();
                let row = (
                    s.name,
                    s.visibility,
                    attributes,
                    s.signature,
                    (None, None, None),
                );
                (s.name_span.start, key, row)
            })
            .collect();
        comparable(&mut rows);
        let k = rows.into_iter().find(|r| r.2.0 == "K").unwrap().2;
        (k.3, k.2)
    }

    #[test]
    fn a_moved_offset_compares_equal_and_a_rebound_name_does_not() {
        let text = "import { B } from './b';\nexport namespace N { export class K extends B {} }\n";
        assert_eq!(class_k(text), class_k(&format!("// moved\n{text}")));
        // the text of the use stays; `B` now names the inner declaration
        let rebound = text.replace("export class K", "class B {} export class K");
        assert_ne!(class_k(text), class_k(&rebound));
    }
}
