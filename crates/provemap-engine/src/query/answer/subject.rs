//! What a query names (spec 0003, "Any reasonable target works"): a definition, or several. A proven import stands for
//! its definition; one that is not proven is never a match beside a definition.

use super::places;
use super::source::{Files, Warnings};
use super::*;
use crate::role;

pub(super) struct Def {
    pub key: Key,
    pub name: String,
    pub name_start: i64,
    /// The offsets of the whole definition.
    pub item: (i64, i64),
    pub role: String,
    /// The `impl` blocks of a type: no definitions of their own, but a link may lead to one.
    impls: Vec<Key>,
}

impl Subject {
    /// The keys whose edges are uses of the definitions asked about, each with the index of its definition.
    pub fn targets(&self) -> Vec<(&Key, usize)> {
        self.defs
            .iter()
            .enumerate()
            .flat_map(|(i, def)| {
                std::iter::once(&def.key)
                    .chain(&def.impls)
                    .map(move |key| (key, i))
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Subject {
    /// The definitions the answer is about.
    pub defs: Vec<Def>,
    /// The other definitions of the name, which the answer only places.
    pub also: Vec<Def>,
}

/// Definitions listed by `also named` before the rest is only counted.
pub(super) const NAMED_SHOWN: usize = 5;

pub(super) fn find(c: &Connection, query: &str) -> Result<Subject> {
    let (_, keys) = named_targets(c, query)?;
    let mut subject = Subject::default();
    let mut defs = vec![];
    for key in keys {
        let Some(def) = def_of(c, &key)? else {
            continue;
        };
        // an import of the name is a place of it, which the search lists, and no definition
        if !is_binding(&def.key.kind) {
            defs.push(def);
        }
    }
    let (impls, mut defs): (Vec<Def>, Vec<Def>) = defs
        .into_iter()
        .partition(|def| def.key.kind == crate::rust::kind::IMPL);
    for block in impls {
        match type_of(c, &block, &defs)? {
            Some(at) => defs[at].impls.push(block.key),
            // Nothing says which of these it is a block of, or it is of none: it is a definition of its own.
            None => defs.push(block),
        }
    }
    // A definition of the product's code is what is meant before one of a test or a fixture, and a free item before a
    // member of the same name, which is asked for as `Type.member`.
    let group = |def: &Def| {
        let aside = !matches!(def.role.as_str(), role::CODE | role::DOCUMENT);
        (aside, is_member(&def.key))
    };
    let best = defs.iter().map(group).min();
    (subject.defs, subject.also) = defs.into_iter().partition(|def| Some(group(def)) == best);
    Ok(subject)
}

/// The type among `defs` that an `impl` block is a block of: the one the reference in its header means; where the
/// graph proves none, the one its crate has, or its module. Of several that would do, none is taken.
fn type_of(c: &Connection, block: &Def, defs: &[Def]) -> Result<Option<usize>> {
    use crate::rust::kind;
    const TYPES: [&str; 5] = [
        kind::STRUCT,
        kind::ENUM,
        kind::UNION,
        kind::TRAIT,
        kind::TYPE,
    ];
    let mut found: Vec<usize> = (0..defs.len())
        .filter(|&i| {
            let key = &defs[i].key;
            key.path.ends_with(".rs") && TYPES.contains(&key.kind.as_str())
        })
        .collect();
    let at = vec![
        Sql::Text(block.key.path.clone()),
        Sql::Integer(block.name_start),
    ];
    let header = format!(
        "SELECT {EDGE_COLS} FROM edges e WHERE e.site_path = ?1 AND e.site_start = ?2 AND e.kind = 'type_ref'"
    );
    let edge = edge_rows(c, &header, at)?.pop();
    let targets = match &edge {
        Some(edge) => edge_targets(c, edge)?,
        None => vec![],
    };
    if let Some(edge) = &edge {
        // a type the header names by a path, or one outside this repository, is not looked for by its name
        let qualifier: Option<String> = c.query_row(
            "SELECT qualifier FROM sites WHERE path = ?1 AND start = ?2 AND kind = ?3",
            params![edge.path, edge.start, edge.site_kind],
            |r| r.get(0),
        )?;
        let elsewhere = edge.reason.as_deref() == Some("external")
            || !crate::rust::Qual::decode(qualifier.as_deref())
                .path
                .is_empty();
        if targets.is_empty() && elsewhere {
            return Ok(None);
        }
    }
    if targets.is_empty() {
        found.retain(|&i| defs[i].name == block.name);
    } else {
        found.retain(|&i| targets.contains(&defs[i].key));
        if edge.is_some_and(|e| e.status == "resolved") {
            return Ok(found.first().copied());
        }
    }
    // unproven: a type of the block's crate, and of several there the one of its module, in its file before another
    let home = package(c, &block.key.path)?;
    let mut near = vec![];
    for i in found {
        if package(c, &defs[i].key.path)? == home {
            near.push(i);
        }
    }
    let module = |i: &usize| defs[*i].key.qualified_name == block.key.qualified_name;
    if near.iter().any(module) {
        near.retain(module);
    }
    let file = |i: &usize| defs[*i].key.path == block.key.path;
    if near.iter().any(file) {
        near.retain(file);
    }
    Ok(match near[..] {
        [one] => Some(one),
        _ => None,
    })
}

/// The folder of the package a file belongs to: the nearest one above it with a package manifest, else the root.
fn package<'p>(c: &Connection, path: &'p str) -> Result<&'p str> {
    let mut folder = path;
    while let Some((above, _)) = folder.rsplit_once('/') {
        folder = above;
        let held: bool = c
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM symbols WHERE path = ?1 AND kind = 'package')",
            )?
            .query_row([format!("{folder}/Cargo.toml")], |r| r.get(0))?;
        if held {
            return Ok(folder);
        }
    }
    Ok("")
}

/// A proven import, use or export that stands for a definition asked about: its uses are the definition's.
pub(super) struct Bound {
    pub key: Key,
    /// The index of the definition it stands for.
    pub of: usize,
    pub name: String,
    /// The note that says so, when it binds another name.
    pub note: Option<String>,
}

/// The proven bindings of the definitions, followed to a fixed point: a re-export of a renaming renames again.
pub(super) fn bindings(
    files: &mut Files,
    subject: &Subject,
    warnings: &mut Warnings,
) -> Result<Vec<Bound>> {
    let c = files.c;
    let mut known: HashMap<Key, usize> = subject
        .targets()
        .into_iter()
        .map(|(key, of)| (key.clone(), of))
        .collect();
    let mut frontier: Vec<Key> = known.keys().cloned().collect();
    let mut bound = vec![];
    while !frontier.is_empty() {
        let keys: Vec<&Key> = frontier.iter().collect();
        let paths: BTreeSet<String> = places::edges_to(c, &keys)?
            .into_iter()
            .map(|e| e.path)
            .collect();
        if paths.is_empty() {
            break;
        }
        let (stands, _) = alias_definitions(
            c,
            "s.path IN (SELECT value FROM json_each(?1))",
            &[json!(paths).to_string()],
        )?;
        let mut new: Vec<(Key, usize)> = stands
            .into_iter()
            .filter(|(binding, _)| !known.contains_key(binding))
            .filter_map(|(binding, to)| Some((binding, *known.get(&to)?)))
            .collect();
        new.sort();
        frontier = vec![];
        for (key, of) in new {
            known.insert(key.clone(), of);
            frontier.push(key.clone());
            let Some(def) = def_of(c, &key)? else {
                continue;
            };
            // `default` is no name to search for, and a binding of the same name says nothing new.
            let renames = def.name != subject.defs[of].name && def.name != "default";
            let note = if renames {
                Some(format!(
                    "{} is an alias of {} ({})",
                    render::name_token(&def.name),
                    render::name_token(&display(&subject.defs[of].key)),
                    files.place(&key.path, def.name_start, warnings)?
                ))
            } else {
                None
            };
            let name = if def.name == "default" {
                subject.defs[of].name.clone()
            } else {
                def.name
            };
            bound.push(Bound {
                key,
                of,
                name,
                note,
            });
        }
    }
    Ok(bound)
}

pub(super) fn def_of(c: &Connection, key: &Key) -> Result<Option<Def>> {
    Ok(c.prepare_cached(
        "SELECT s.name, s.name_start, f.role, s.item_start, s.item_end, f.test_spans
         FROM symbols AS s JOIN files AS f ON f.path = s.path
         WHERE s.path = ?1 AND s.kind = ?2 AND s.qualified_name = ?3 AND s.ordinal = ?4",
    )?
    .query_row(
        params![key.path, key.kind, key.qualified_name, key.ordinal],
        |r| {
            let name_start = r.get(1)?;
            let (role, spans): (String, String) = (r.get(2)?, r.get(5)?);
            let tests: Vec<(usize, usize)> = serde_json::from_str(&spans).unwrap_or_default();
            Ok(Def {
                key: key.clone(),
                name: r.get(0)?,
                name_start,
                // of the place it stands at, not of its file
                role: places::role_at(&role, &tests, places::offset(name_start)).to_owned(),
                item: (r.get(3)?, r.get(4)?),
                impls: vec![],
            })
        },
    )
    .optional()?)
}

/// Whether the definition belongs to a type. Rust stores a method as `fn` under its type's name.
fn is_member(key: &Key) -> bool {
    matches!(
        key.kind.as_str(),
        "method" | "field" | "variant" | "property" | "enum_member"
    ) || key.kind == "fn"
        && key
            .qualified_name
            .rsplit("::")
            .nth(1)
            .is_some_and(|parent| parent.starts_with(char::is_uppercase))
}

/// The type of a member.
pub(super) fn container(key: &Key) -> Option<&str> {
    let separator = if key.qualified_name.contains("::") {
        "::"
    } else {
        "."
    };
    key.qualified_name
        .rsplit(separator)
        .nth(1)
        .filter(|_| is_member(key))
}

/// The name an answer gives a definition: a member with its type, a module whole, anything else its own.
pub(super) fn display(key: &Key) -> String {
    // the module of a TypeScript file bears the file's name, whose extension is no name of its own
    if key.kind == crate::typescript::kind::MODULE {
        return key.qualified_name.clone();
    }
    let separator = if key.qualified_name.contains("::") {
        "::"
    } else {
        "."
    };
    let parts: Vec<&str> = key.qualified_name.split(separator).collect();
    let shown = if is_member(key) { 2 } else { 1 };
    parts[parts.len().saturating_sub(shown)..].join(separator)
}

fn place(files: &mut Files, def: &Def, warnings: &mut Warnings) -> Result<String> {
    files.place(&def.key.path, def.name_start, warnings)
}

/// `name  kind  path:line`
pub(super) fn line(files: &mut Files, def: &Def, warnings: &mut Warnings) -> Result<String> {
    Ok(format!(
        "{}  {}  {}",
        render::name_token(&display(&def.key)),
        def.key.kind,
        place(files, def, warnings)?
    ))
}

/// The notes about what else has the name.
pub(super) fn notes(
    files: &mut Files,
    subject: &Subject,
    warnings: &mut Warnings,
) -> Result<Vec<String>> {
    let mut notes = vec![];
    if !subject.also.is_empty() {
        let mut shown = vec![];
        for def in subject.also.iter().take(NAMED_SHOWN) {
            shown.push(format!(
                "{}: {}",
                render::name_token(&def.name),
                place(files, def, warnings)?
            ));
        }
        if subject.also.len() > NAMED_SHOWN {
            shown.push(format!("{} more", subject.also.len() - NAMED_SHOWN));
        }
        notes.push(format!("also named {}", shown.join(", ")));
    }
    Ok(notes)
}
