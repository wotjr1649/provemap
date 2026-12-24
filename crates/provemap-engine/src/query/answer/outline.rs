//! `view=outline`: the definitions of one file, in its order, each with the line that declares it.

use super::listing::Row;
use super::source::{Files, Warnings};
use super::*;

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
    Ok(rows)
}
