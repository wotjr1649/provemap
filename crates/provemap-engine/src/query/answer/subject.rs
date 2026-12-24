//! What a query names (spec 0003, "Any reasonable target works"): a definition, or several. A proven import stands for
//! its definition; one that is not proven is never a match beside a definition.

use super::source::Files;
use super::*;
use crate::role;

pub(super) struct Def {
    pub key: Key,
    pub name: String,
    name_start: i64,
    role: String,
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
    /// Imports of the name that are not proven.
    pub bound: Vec<Def>,
}

/// Definitions listed by `also named` and unproven imports listed by their note before the rest is only counted.
const NAMED_SHOWN: usize = 5;

pub(super) fn find(c: &Connection, query: &str) -> Result<Subject> {
    let (_, keys) = named_targets(c, query)?;
    let mut subject = Subject::default();
    let mut defs = vec![];
    for key in keys {
        let Some(def) = def_of(c, &key)? else {
            continue;
        };
        if is_binding(&def.key.kind) {
            subject.bound.push(def);
        } else {
            defs.push(def);
        }
    }
    let (impls, mut defs): (Vec<Def>, Vec<Def>) = defs
        .into_iter()
        .partition(|def| def.key.kind == crate::rust::kind::IMPL);
    for block in impls {
        let of = |def: &Def| {
            def.key.kind != crate::rust::kind::IMPL
                && def.key.qualified_name == block.key.qualified_name
        };
        match defs.iter_mut().find(|def| of(def)) {
            Some(def) => def.impls.push(block.key),
            // The type is not of this repository: the block is what there is of it.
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

pub(super) fn def_of(c: &Connection, key: &Key) -> Result<Option<Def>> {
    Ok(c.prepare_cached(
        "SELECT s.name, s.name_start, f.role FROM symbols AS s JOIN files AS f ON f.path = s.path
         WHERE s.path = ?1 AND s.kind = ?2 AND s.qualified_name = ?3 AND s.ordinal = ?4",
    )?
    .query_row(
        params![key.path, key.kind, key.qualified_name, key.ordinal],
        |r| {
            Ok(Def {
                key: key.clone(),
                name: r.get(0)?,
                name_start: r.get(1)?,
                role: r.get(2)?,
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

/// The name an answer gives a definition: a member with its type, anything else its own.
pub(super) fn display(key: &Key) -> String {
    let separator = if key.qualified_name.contains("::") {
        "::"
    } else {
        "."
    };
    let parts: Vec<&str> = key.qualified_name.split(separator).collect();
    let shown = if is_member(key) { 2 } else { 1 };
    parts[parts.len().saturating_sub(shown)..].join(separator)
}

impl Def {
    /// The line the graph has the definition at. A file that changed since is named by a warning.
    pub fn line(&self, files: &mut Files, warnings: &mut BTreeSet<String>) -> Result<usize> {
        files.check(&self.key.path, warnings)?;
        files.stored_line(&self.key.path, self.name_start)
    }
}

fn place(files: &mut Files, def: &Def, warnings: &mut BTreeSet<String>) -> Result<String> {
    Ok(format!(
        "{}:{}",
        render::path_token(&def.key.path),
        def.line(files, warnings)?
    ))
}

/// `name  kind  path:line`
pub(super) fn line(
    files: &mut Files,
    def: &Def,
    warnings: &mut BTreeSet<String>,
) -> Result<String> {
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
    warnings: &mut BTreeSet<String>,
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
    for def in subject.bound.iter().take(NAMED_SHOWN) {
        notes.push(format!(
            "also bound by an import that is not proven: {}",
            place(files, def, warnings)?
        ));
    }
    Ok(notes)
}
