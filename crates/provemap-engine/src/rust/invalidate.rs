//! Invalidation rules 3 and 5 for Rust (docs/architecture.md §3): which sites a change reaches through imports and
//! module files, beyond the sites that write a changed name (rule 2) or target a changed file (rule 6).

use super::extract::{ANY, DEEP_SIG};
use super::{is_crate_root, kind};
use crate::confine::fold_case;
use crate::index::{Reach, SymbolChange};
use crate::store;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

/// Rule 3: a module's export bindings change when one of its globs, its item-level macros or the names those reach
/// change. The sites to re-resolve are those that look the changed names up (under any name a renaming import, type
/// alias, bound, impl or field type gives them) and, when any name of a module may have changed, every site of the
/// modules that import it by glob or are below it, followed through re-exports.
pub(super) fn importers(conn: &Connection, changed: &[SymbolChange]) -> store::Result<Reach> {
    let g = Graph::load(conn)?;
    let rule2: BTreeSet<String> = changed
        .iter()
        .flat_map(|c| c.before.into_iter().chain(c.after))
        .map(|r| r.0.clone())
        .collect();
    let mut names = rule2.clone();
    // modules any of whose names may have changed: (file, the names that reach the module)
    let mut any: Vec<(String, BTreeSet<String>)> = vec![];
    for c in changed {
        for row in c.before.into_iter().chain(c.after) {
            let marker = c.key.kind == kind::MACRO_ITEMS
                && (row.3.as_deref() != Some(DEEP_SIG) || row.0 == ANY);
            let unknown = c.key.kind == kind::USE_GLOB
                && !g.glob_names(&c.key.path, row.3.as_deref().unwrap_or(""), &mut names)?;
            if marker || unknown {
                any.push((
                    c.key.path.clone(),
                    g.module_names(&c.key.path, &c.key.qualified_name),
                ));
            }
        }
    }
    let mut reach = Reach::default();
    g.spread(any, &mut names, &mut reach);
    g.renames(&mut names)?;
    reach.names = names.difference(&rule2).cloned().collect();
    Ok(reach)
}

/// Rule 5: a file added, removed or renamed (compared case-insensitively), or a `mod` declaration whose files changed,
/// reaches the sites that name the module, the sites that name its items or those of the modules below it (through a
/// glob or a path), and every site of the files below it, whose crate, cfg and edition follow the declaration. A crate
/// root reaches every site.
pub(super) fn path_dependents(
    conn: &Connection,
    changed: &[SymbolChange],
    files: &[String],
) -> store::Result<Reach> {
    let mut reach = Reach::default();
    // shortcut: a crate root added or removed re-resolves every site, not only those of its crate; narrow it when a
    // corpus with several crates makes it costly.
    if files.iter().any(|f| f.ends_with(".rs") && is_crate_root(f)) {
        reach.every = true;
        return Ok(reach);
    }
    let g = Graph::load(conn)?;
    let mut targets: Vec<String> = files.to_vec();
    for c in changed.iter().filter(|c| c.key.kind == kind::MOD) {
        for row in c.before.into_iter().chain(c.after) {
            reach.names.insert(row.0.clone());
            if let Some(sig) = &row.3 {
                targets.extend(sig.split('|').map(str::to_string));
            }
        }
    }
    let mut seen = BTreeSet::new();
    // the modules whose files changed, with the names that reach them: what globs of them import changed too
    let mut modules = vec![];
    while let Some(t) = targets.pop() {
        if !seen.insert(fold_case(&t)) {
            continue;
        }
        modules.push((t.clone(), g.declared_as(&t)));
        // the file as stored, in any case, and its symbols before and after
        for f in g.spellings(&t) {
            reach
                .names
                .extend(g.strings("SELECT name FROM symbols WHERE path = ?1", [&f])?);
            reach.files.insert(f);
        }
        for c in changed
            .iter()
            .filter(|c| fold_case(&c.key.path) == fold_case(&t))
        {
            for row in c.before.into_iter().chain(c.after) {
                reach.names.insert(row.0.clone());
                if c.key.kind == kind::MOD
                    && let Some(sig) = &row.3
                {
                    targets.extend(sig.split('|').map(str::to_string));
                }
            }
        }
        targets.extend(g.below(&t));
    }
    let mut names = std::mem::take(&mut reach.names);
    g.spread(modules, &mut names, &mut reach);
    reach.names = names;
    Ok(reach)
}

/// A `use` or glob import, with whether it re-exports.
struct Import {
    path: String,
    kind: String,
    name: String,
    qualified_name: String,
    signature: String,
    exported: bool,
}

/// What the rules read of the graph, loaded once per commit.
struct Graph<'c> {
    conn: &'c Connection,
    /// Stored paths by their case-folded spelling.
    files: BTreeMap<String, Vec<String>>,
    /// File `mod` declarations: (declaring path, name, candidate files).
    decls: Vec<(String, String, Vec<String>)>,
    importing: Vec<Import>,
}

impl<'c> Graph<'c> {
    fn load(conn: &'c Connection) -> store::Result<Self> {
        let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut stmt = conn.prepare_cached("SELECT path FROM files")?;
        for p in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let p = p?;
            files.entry(fold_case(&p)).or_default().push(p);
        }
        let mut decls = vec![];
        let mut stmt = conn.prepare_cached(
            "SELECT path, name, signature FROM symbols WHERE kind = 'mod' AND signature IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (path, name, sig) = row?;
            decls.push((path, name, sig.split('|').map(str::to_string).collect()));
        }
        let mut importing = vec![];
        let mut stmt = conn.prepare_cached(
            "SELECT path, kind, name, qualified_name, signature, visibility FROM symbols WHERE kind IN ('use', 'use_glob') AND signature IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Import {
                path: r.get(0)?,
                kind: r.get(1)?,
                name: r.get(2)?,
                qualified_name: r.get(3)?,
                signature: r.get(4)?,
                exported: r.get::<_, Option<String>>(5)?.is_some(),
            })
        })?;
        for row in rows {
            importing.push(row?);
        }
        Ok(Graph {
            conn,
            files,
            decls,
            importing,
        })
    }

    /// Every site of the modules that see a module's names: the modules below it and those that glob-import it, and,
    /// through re-exports, the same for the modules that re-export it; the names that reach those modules, and the
    /// names of the imports that pass through them, join `names`.
    fn spread(
        &self,
        mut any: Vec<(String, BTreeSet<String>)>,
        names: &mut BTreeSet<String>,
        reach: &mut Reach,
    ) {
        let mut done = BTreeSet::new();
        while let Some((file, via)) = any.pop() {
            if !done.insert((file.clone(), via.clone())) {
                continue;
            }
            names.extend(via.iter().cloned());
            let mut below = self.below(&file);
            // modules that glob-import it, and the imports that pass through it
            for s in &self.importing {
                if !words(&s.signature).iter().any(|w| via.contains(*w)) {
                    continue;
                }
                if s.kind == kind::USE_GLOB {
                    below.extend(self.spellings(&s.path));
                } else {
                    names.insert(s.name.clone());
                }
                if s.exported {
                    any.push((
                        s.path.clone(),
                        self.module_names(&s.path, &s.qualified_name),
                    ));
                }
            }
            for f in below {
                if fold_case(&f) != fold_case(&file) {
                    any.push((f.clone(), self.module_names(&f, "")));
                }
                reach.files.insert(f);
            }
        }
    }

    fn spellings(&self, path: &str) -> Vec<String> {
        self.files
            .get(&fold_case(path))
            .cloned()
            .unwrap_or_default()
    }

    /// The names `mod` declarations give a file.
    fn declared_as(&self, file: &str) -> BTreeSet<String> {
        let f = fold_case(file);
        self.decls
            .iter()
            .filter(|(_, _, c)| c.iter().any(|c| fold_case(c) == f))
            .map(|(_, n, _)| n.clone())
            .collect()
    }

    /// The files of the modules below a file's module, at any depth, as stored.
    fn below(&self, file: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut todo = vec![fold_case(file)];
        while let Some(f) = todo.pop() {
            for (_, _, cands) in self.decls.iter().filter(|(p, _, _)| fold_case(p) == f) {
                for c in cands {
                    for s in self.spellings(c) {
                        if out.insert(s.clone()) {
                            todo.push(fold_case(&s));
                        }
                    }
                }
            }
        }
        out
    }

    /// The names that reach the module a symbol is in: the file's declared names (`crate` for a crate root), and the
    /// inline modules and items around the symbol.
    fn module_names(&self, file: &str, qualified_name: &str) -> BTreeSet<String> {
        let mut out = self.declared_as(file);
        if is_crate_root(file) {
            out.insert("crate".into());
        }
        let prefix = super::module_prefix(file);
        let segs: Vec<&str> = qualified_name.split("::").collect();
        if segs.len() > prefix.len() + 1 {
            out.extend(
                segs[prefix.len()..segs.len() - 1]
                    .iter()
                    .map(|s| s.to_string()),
            );
        }
        out
    }

    fn strings<P: rusqlite::Params>(&self, sql: &str, params: P) -> store::Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params, |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds the names a glob with this target path imports, as the graph holds them, following globs and re-exports
    /// it reaches; false when some target is not in the graph (an external module), so that any name may have changed.
    fn glob_names(
        &self,
        file: &str,
        sig: &str,
        names: &mut BTreeSet<String>,
    ) -> store::Result<bool> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![(file.to_string(), sig.to_string())];
        let mut known = true;
        while let Some((file, sig)) = todo.pop() {
            if !seen.insert((file.clone(), sig.clone())) {
                continue;
            }
            let segs: Vec<&str> = sig.split("::").collect();
            // a glob that starts from a block binding is seen only in its block, in its own file (rule 1)
            if segs.first().is_some_and(|s| s.starts_with('@')) {
                continue;
            }
            let Some(last) = segs.last().copied() else {
                continue;
            };
            // the files whose top-level items it imports, and the symbols whose children it imports
            let mut tops: BTreeSet<String> = BTreeSet::new();
            let mut parents: Vec<(String, String, String, Option<String>)> = vec![];
            match last {
                "crate" => {
                    tops.extend(self.strings("SELECT path FROM symbols WHERE kind = 'crate'", [])?);
                }
                "self" | "super" => {
                    tops.extend(self.spellings(&file));
                    for (p, _, c) in &self.decls {
                        if c.iter().any(|c| fold_case(c) == fold_case(&file)) {
                            tops.insert(p.clone());
                        }
                    }
                }
                s => {
                    for (_, n, cands) in &self.decls {
                        if n == s {
                            for c in cands {
                                tops.extend(self.spellings(c));
                            }
                        }
                    }
                    let mut stmt = self.conn.prepare_cached(
                        "SELECT path, qualified_name, kind, signature FROM symbols WHERE name = ?1 AND kind IN ('mod', 'enum', 'trait', 'struct', 'union', 'type', 'use')",
                    )?;
                    let rows =
                        stmt.query_map([s], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                    for row in rows {
                        parents.push(row?);
                    }
                }
            }
            if tops.is_empty() && parents.is_empty() {
                known = false;
            }
            for f in &tops {
                self.children(
                    "SELECT name, kind, signature FROM symbols WHERE path = ?1 AND parent_kind IS NULL",
                    rusqlite::params![f],
                    f,
                    names,
                    &mut todo,
                )?;
            }
            for (path, q, k, sig) in &parents {
                self.children(
                    "SELECT name, kind, signature FROM symbols WHERE path = ?1 AND qualified_name LIKE ?2 || '::%' AND qualified_name NOT LIKE ?2 || '::%::%'",
                    rusqlite::params![path, q],
                    path,
                    names,
                    &mut todo,
                )?;
                // a re-export or an alias names its target: follow it as a glob would
                if (k == kind::USE || k == kind::TYPE)
                    && let Some(sig) = sig
                {
                    todo.push((path.clone(), sig.clone()));
                }
            }
        }
        Ok(known)
    }

    fn children<P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
        file: &str,
        names: &mut BTreeSet<String>,
        globs: &mut Vec<(String, String)>,
    ) -> store::Result<()> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (name, k, sig) = row?;
            if k == kind::USE_GLOB {
                globs.push((file.to_string(), sig.unwrap_or_default()));
            } else {
                names.insert(name);
            }
        }
        Ok(())
    }

    /// Adds the names under which sites reach the given names: a renaming import, a type alias, a generic parameter
    /// bounded by one, a field of such a type, and the items of an impl for one.
    fn renames(&self, names: &mut BTreeSet<String>) -> store::Result<()> {
        type Row = (String, String, String, String, u32, String);
        let mut stmt = self.conn.prepare_cached(
            "SELECT path, kind, name, qualified_name, ordinal, signature FROM symbols WHERE kind IN ('use', 'type', 'generic', 'impl', 'field') AND signature IS NOT NULL",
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
                    for item in self.strings(
                        "SELECT name FROM symbols WHERE path = ?1 AND parent_kind = 'impl' AND parent_qualified_name = ?2 AND parent_ordinal = ?3",
                        rusqlite::params![path, q, ordinal],
                    )? {
                        if names.insert(item.clone()) {
                            todo.push(item);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn words(sig: &str) -> Vec<&str> {
    sig.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect()
}
