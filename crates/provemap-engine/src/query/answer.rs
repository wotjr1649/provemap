//! The plain-text answers of `explore` (architecture §14; change 0003, step 1c). It reads the graph inside the caller's
//! read transaction and the files the answer shows from disk. Nothing is stored.

mod cache;
mod drift;
mod lex;
mod listing;
mod outline;
mod path;
mod places;
mod render;
mod source;
mod subject;
mod text;
mod uses;
mod views;

pub use cache::Cache;

use super::*;

/// What an answer lists. `explore` without a view comes with the word search.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Users,
    Impact,
    Uses,
    Path,
    Outline,
    Drift,
}

impl View {
    pub fn as_str(self) -> &'static str {
        match self {
            View::Users => "users",
            View::Impact => "impact",
            View::Uses => "uses",
            View::Path => "path",
            View::Outline => "outline",
            View::Drift => "drift",
        }
    }
}

/// How a query ended (spec 0003, "Answers"): the CLI exits with 0, 3 and 4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Answered,
    Several,
    Nothing,
}

#[derive(Debug)]
pub struct Reply {
    pub text: String,
    pub outcome: Outcome,
}

/// Characters of an answer with a view: 1,000 tokens (spec 0003, "Budget").
const BUDGET: usize = 4000;

/// Answers `view` of `query` from the graph in `c`'s read transaction and the files of `root`, keeping what it read
/// in `cache`.
pub fn answer(
    c: &Connection,
    root: &Root,
    cache: &Cache,
    query: &str,
    view: View,
) -> Result<Reply> {
    let (_, version) = store::read_version(c)?;
    if version == 0 {
        return Err(invalid("the graph is not built yet"));
    }
    // What the indexer has yet to do: the graph says nothing sure about these files.
    let done = store::completion(c)?;
    let building = store::meta(c, "startup")?.as_deref() == Some("1")
        || done.discovery_pending
        || !done.full_sweep_seen;
    let behind: BTreeSet<&str> = done
        .queued
        .iter()
        .chain(done.failed_inputs.keys())
        .chain(&done.retryable_parses)
        .map(String::as_str)
        .collect();
    let mut files = source::Files::new(c, root, cache);
    if !matches!(view, View::Users | View::Impact) {
        let asked = views::Asked {
            query,
            view,
            version,
            building,
            stale: !behind.is_empty() || done.rehash_owed.is_some(),
        };
        let warnings = source::Warnings {
            queued: behind.iter().map(|path| (*path).to_owned()).collect(),
            ..source::Warnings::default()
        };
        return views::answer(&mut files, &asked, warnings);
    }
    let subject = subject::find(c, query)?;
    if subject.defs.is_empty() {
        let state = state(building, !behind.is_empty() || done.rehash_owed.is_some());
        let mut text = render::header(query, view, version, state);
        text += &format!("nothing matches {}; try rg\n", render::query_token(query));
        return Ok(Reply {
            text,
            outcome: Outcome::Nothing,
        });
    }
    let mut found = places::Places {
        several: subject.defs.len() > 1,
        ..places::Places::default()
    };
    found.warnings.queued = behind.iter().map(|path| (*path).to_owned()).collect();
    let bound = subject::bindings(&files, &subject)?;
    let targets: Vec<(Key, usize)> = subject
        .targets()
        .into_iter()
        .map(|(key, of)| (key.clone(), of))
        .chain(bound.iter().map(|b| (b.key.clone(), b.of)))
        .collect();
    places::linked(c, &mut files, &targets, &mut found)?;
    let lone = match view {
        View::Impact => places::indirect(c, &mut files, &targets, &mut found)?,
        _ => vec![],
    };
    // A name of a definition is searched everywhere, and so is one an export gives it, which any file can use; the name
    // an import gives is its own file's.
    let exported = |b: &&subject::Bound| b.key.kind == crate::typescript::kind::EXPORT;
    let names: BTreeSet<String> = subject
        .defs
        .iter()
        .map(|d| d.name.clone())
        .chain(bound.iter().filter(exported).map(|b| b.name.clone()))
        .collect();
    let mut own: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for b in bound.iter().filter(|b| !names.contains(&b.name)) {
        own.entry(b.key.path.clone())
            .or_default()
            .insert(b.name.clone());
    }
    let known: HashSet<Key> = targets.into_iter().map(|t| t.0).collect();
    // A name every definition of which is a member, and the types they belong to.
    let members: BTreeSet<String> = names
        .iter()
        .filter(|name| {
            subject
                .defs
                .iter()
                .filter(|d| d.name == **name)
                .all(|d| subject::container(&d.key).is_some())
                && subject.defs.iter().any(|d| d.name == **name)
        })
        .cloned()
        .collect();
    let containers: BTreeSet<String> = subject
        .defs
        .iter()
        .filter_map(|d| subject::container(&d.key))
        .map(str::to_owned)
        .collect();
    // a definition that is no member is the one an import can name
    let mut defs: Vec<_> = subject.defs.iter().collect();
    defs.sort_by_key(|d| subject::container(&d.key).is_none());
    let shown = defs
        .iter()
        .map(|d| (d.name.clone(), subject::display(&d.key)))
        .collect();
    let member = text::Members {
        names: members,
        containers,
        shown,
    };
    text::search(&mut files, &names, &own, &member, &known, &mut found)?;
    text::ends(&files, lone, &mut found)?;
    let mut head = vec![];
    for def in &subject.defs {
        head.push(subject::line(&mut files, def, &mut found.warnings)?);
    }
    head.extend(subject::notes(&mut files, &subject, &mut found.warnings)?);
    // The answer says these after it knows which files it lists.
    for def in &subject.bound {
        let line = def.line(&mut files, &mut found.warnings)?;
        found.bound.push((def.key.path.clone(), line));
    }
    head.extend(bound.into_iter().filter_map(|b| b.note));
    let stale = found.warnings.stale || !behind.is_empty() || done.rehash_owed.is_some();
    let state = state(building, stale);
    found.unsure = state != "current";
    let head = format!(
        "{}{}\n",
        render::header(query, view, version, state),
        head.join("\n")
    );
    Ok(Reply {
        text: render::fit(&head, &found, view, BUDGET),
        outcome: if subject.defs.len() > 1 {
            Outcome::Several
        } else {
            Outcome::Answered
        },
    })
}

fn state(building: bool, stale: bool) -> &'static str {
    match (building, stale) {
        (true, _) => "building",
        (false, true) => "stale",
        (false, false) => "current",
    }
}
