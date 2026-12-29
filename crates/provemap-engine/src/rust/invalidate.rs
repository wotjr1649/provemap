//! Invalidation rules 3 and 5 for Rust (docs/architecture.md §3): which sites a change reaches through imports and
//! module files, beyond the sites that write a changed name (rule 2) or target a changed file (rule 6).

use super::extract::{ANY, DEEP_SIG};
use super::kind;
use crate::index::{Reach, SymbolChange};
use crate::store;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

/// Rule 3. A change that may alter a module's export bindings under names no site writes re-resolves every site: a glob
/// import, an item-level macro marker (any name of its module), and a `use` whose target is or may be a module, crate,
/// package or enum (globs and paths go through its binding). Any other change reaches sites by its own names (rule 2)
/// and by the names that renaming imports, type aliases, generic bounds, impls and field types give them, added here.
// shortcut: every site, not only the modules that import the changed one: a precise spread missed globs through module
// aliases, the library reached by the package name and `super::super` globs (PR #11 review 1); narrow it only with a
// proof.
pub(super) fn importers(conn: &Connection, changed: &[SymbolChange]) -> store::Result<Reach> {
    let mut reach = Reach::default();
    for c in changed {
        let k = c.key.kind.as_str();
        for row in c.before.into_iter().chain(c.after) {
            if k == kind::USE_GLOB
                || row.0 == ANY
                || (k == kind::MACRO_ITEMS && row.3.as_deref() != Some(DEEP_SIG))
                || (k == kind::USE && may_bind_module(conn, row.3.as_deref())?)
            {
                reach.every = true;
                return Ok(reach);
            }
        }
    }
    let rule2: BTreeSet<String> = changed
        .iter()
        .flat_map(|c| c.before.into_iter().chain(c.after))
        .map(|r| r.0.clone())
        .collect();
    let mut names = rule2.clone();
    renames(conn, &mut names)?;
    reach.names = names.difference(&rule2).cloned().collect();
    Ok(reach)
}

/// Rule 5: a Rust file added or removed (a rename, case-only too, is both), or a changed `mod` declaration or module
/// file `#![cfg]`, re-resolves every site.
// shortcut: every site, not only those that look the module up; the precise reach shared rule 3's holes (module
// aliases, package-name roots), narrow it only with a proof.
pub(super) fn path_dependents(changed: &[SymbolChange], files: &[String]) -> Reach {
    Reach {
        every: files.iter().any(|f| f.ends_with(".rs"))
            || changed
                .iter()
                .any(|c| matches!(c.key.kind.as_str(), kind::MOD | kind::INNER_CFG)),
        ..Reach::default()
    }
}

/// A module declaration can name any indexed file, including one owned by another partition.
pub(crate) fn module_paths_changed(conn: &Connection, files: &[String]) -> store::Result<bool> {
    if files.is_empty() {
        return Ok(false);
    }
    let files: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut stmt = conn.prepare_cached(
        "SELECT signature FROM symbols WHERE language = 'rust' AND kind = 'mod' AND signature IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let signature: String = row.get(0)?;
        if signature.split('|').any(|path| files.contains(path)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a `use` with this target path may bind a module, crate, package or enum: its last segment is `self`,
/// `super` or `crate`, names no symbol of the graph (an extern crate or module), or names such a symbol or another
/// binding.
fn may_bind_module(conn: &Connection, target: Option<&str>) -> store::Result<bool> {
    let last = target.and_then(|t| t.rsplit("::").next()).unwrap_or("");
    if matches!(last, "" | "self" | "super" | "crate") {
        return Ok(true);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT kind FROM symbols WHERE language = 'rust' AND name = ?1",
    )?;
    let kinds = stmt
        .query_map([last], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(kinds.is_empty()
        || kinds.iter().any(|k| {
            matches!(
                k.as_str(),
                kind::MOD
                    | kind::CRATE
                    | kind::PACKAGE
                    | kind::DEPENDENCY
                    | kind::WORKSPACE
                    | kind::ENUM
                    | kind::USE
                    | kind::USE_GLOB
                    | kind::MACRO_ITEMS
            )
        }))
}

/// Adds the names under which sites reach the given names: a renaming import, a type alias, a generic parameter
/// bounded by one, a field of such a type, and the items of an impl for one.
fn renames(conn: &Connection, names: &mut BTreeSet<String>) -> store::Result<()> {
    type Row = (String, String, String, String, u32, String);
    let mut stmt = conn.prepare_cached(
        "SELECT path, kind, name, qualified_name, ordinal, signature FROM symbols WHERE language = 'rust' AND kind IN ('use', 'type', 'generic', 'impl', 'field') AND signature IS NOT NULL",
    )?;
    let rows: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // a worklist over the words each row writes, so that a chain of aliases costs its length, not its square
    let mut by_word: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, row) in rows.iter().enumerate() {
        for w in words(&row.5) {
            if w != row.2 {
                by_word.entry(w).or_default().push(i);
            }
        }
    }
    let mut todo: Vec<String> = names.iter().cloned().collect();
    let mut done = vec![false; rows.len()];
    while let Some(n) = todo.pop() {
        for &i in by_word.get(n.as_str()).into_iter().flatten() {
            if std::mem::replace(&mut done[i], true) {
                continue;
            }
            let (path, k, own, q, ordinal, _) = &rows[i];
            if names.insert(own.clone()) {
                todo.push(own.clone());
            }
            if k == kind::IMPL {
                let mut items = conn.prepare_cached(
                    "SELECT name FROM symbols WHERE language = 'rust' AND path = ?1 AND parent_kind = 'impl' AND parent_qualified_name = ?2 AND parent_ordinal = ?3",
                )?;
                let items = items
                    .query_map(rusqlite::params![path, q, ordinal], |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for item in items {
                    if names.insert(item.clone()) {
                        todo.push(item);
                    }
                }
            }
        }
    }
    Ok(())
}

fn words(sig: &str) -> Vec<&str> {
    sig.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect()
}
