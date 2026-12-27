//! The plain-text answers of `explore` (architecture §14; change 0003, step 1c). It reads the graph inside the caller's
//! read transaction and the files the answer shows from disk. Nothing is stored.

mod cache;
mod disk;
mod drift;
mod free;
mod lex;
mod links;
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
mod words;

pub use cache::Cache;

use super::*;
use crate::fresh::Freshness;

/// What an answer lists. Without one, the query says what is meant.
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
/// Characters of an answer without a view: 3,000 tokens.
const WIDE: usize = 12_000;

/// What a call is told where there is no graph yet.
pub const NOT_BUILT: &str =
    "the index is not built yet: ask again while a server builds it, or run `provemap index`";

/// Answers `query` from the graph in `c`'s read transaction and the files of `root`, keeping what it read in `cache`.
pub fn answer(
    c: &Connection,
    root: &Root,
    cache: &Cache,
    query: &str,
    view: impl Into<Option<View>>,
    seen: &Freshness,
) -> Result<Reply> {
    let view: Option<View> = view.into();
    let budget = if view.is_some() { BUDGET } else { WIDE };
    let mut reply = composed(c, root, cache, query, view, budget, seen)?;
    let head = reply.text.lines().next().unwrap_or_default();
    if !head.ends_with(", current") {
        reply.text = render::qualify(&reply.text);
    }
    // The one way out. Each answer cuts what it can spare; what is still too long, by long names or paths, is cut
    // here from its end.
    if reply.text.chars().count() > budget {
        reply.text = render::truncate(&reply.text, budget);
    }
    Ok(reply)
}

fn composed(
    c: &Connection,
    root: &Root,
    cache: &Cache,
    query: &str,
    asked_view: Option<View>,
    budget: usize,
    seen: &Freshness,
) -> Result<Reply> {
    // a chain asked for without a view is a path
    let view = asked_view.or_else(|| query.contains(" -> ").then_some(View::Path));
    let (_, version) = store::read_version(c)?;
    if version == 0 {
        return Err(invalid(NOT_BUILT));
    }
    // What the indexer has yet to do: the graph says nothing sure about these files.
    let done = store::completion(c)?;
    // A pass that has not finished has its stand-in in the queue (`queued_files` leaves it out of the files).
    let building = store::meta(c, "startup")?.as_deref() == Some("1")
        || seen.discovery_pending
        || done.discovery_pending
        || !done.full_sweep_seen
        || done.queued.iter().any(|path| path == store::HEAD_PATH);
    let behind: BTreeSet<&str> = done
        .queued_files()
        .chain(done.failed_inputs.keys())
        .chain(&done.retryable_parses)
        // what the caller says it changed and the graph does not hold yet, which no queue need name
        .chain(&seen.pending)
        .map(String::as_str)
        .collect();
    let mut files = source::Files::new(c, root, cache);
    let waiting = !behind.is_empty() || done.rehash_owed.is_some();
    let mut warnings = source::Warnings {
        queued: behind.iter().map(|path| (*path).to_owned()).collect(),
        skipped: seen.skipped.clone(),
        index_unknown: store::tracked_unknown(c)?.is_some(),
        ..source::Warnings::default()
    };
    // a link depends on files no answer shows, so every indexed file is compared with the one on disk
    files.admitted = disk::compare(c, root, &mut warnings)?;
    // the budget of an answer that may say there is nothing: with room for the line that then qualifies it
    let room = if building || waiting || warnings.stale {
        budget - render::QUALIFIER.len() - 1
    } else {
        budget
    };
    let of = |view| views::Asked {
        query,
        view,
        version,
        building,
        stale: waiting,
        budget: room,
    };
    // what the query names as a path, found once
    let named = views::named(&files, query)?;
    if let Some(view) = view.filter(|v| !matches!(v, View::Users | View::Impact)) {
        return views::answer(&mut files, &of(view), named, warnings);
    }
    // a path is a path, although a definition can bear its name, as the module of a TypeScript file does
    let indexed = matches!(named, Some(views::Named::Indexed(_)));
    if view.is_none() && indexed && query.contains(['.', '/', '\\']) {
        return views::answer(&mut files, &of(View::Outline), named, warnings);
    }
    let subject = subject::find(c, query)?;
    let header =
        |stale: bool| render::header(query, view, version, state(building, stale || waiting));
    if subject.defs.is_empty() {
        if view.is_none() && indexed {
            return views::answer(&mut files, &of(View::Outline), named, warnings);
        }
        if let Some(reply) = links::answer(
            &mut files,
            query,
            named.as_ref(),
            header,
            warnings.clone(),
            budget,
        )? {
            return Ok(reply);
        }
        // A name no definition has, or a path, is answered from the text, whichever view asks for its users.
        let file = matches!(
            named,
            Some(views::Named::Indexed(_) | views::Named::Disk(_))
        );
        let slashed = !query.contains(char::is_whitespace) && query.contains(['/', '\\']);
        // a plain word is matched against the words of names first: its lines answer it where no name holds it
        let plain = !(file || free::is_name(query) || slashed);
        let by_words = view.is_none() && !file;
        if by_words
            && plain
            && let Some(reply) =
                words::answer(&mut files, query, header, warnings.clone(), room, budget)?
        {
            return Ok(reply);
        }
        if (!plain || free::is_word(query))
            && let Some(reply) = free::text(
                &mut files,
                query,
                named.as_ref(),
                header,
                &mut warnings,
                budget,
            )?
        {
            return Ok(reply);
        }
        if by_words
            && !plain
            && let Some(reply) =
                words::answer(&mut files, query, header, warnings.clone(), room, budget)?
        {
            return Ok(reply);
        }
        let line = views::nothing(&mut files, query, named.as_ref(), &mut warnings)?;
        let mut text = header(warnings.stale) + &line;
        for line in render::warning_lines(&warnings, |_| false, false) {
            text += &line;
            text.push('\n');
        }
        return Ok(Reply {
            text,
            outcome: Outcome::Nothing,
        });
    }
    let Some(view) = view else {
        return free::overview(&mut files, &subject, header, warnings, room);
    };
    let mut found = places::Places {
        several: subject.defs.len() > 1,
        warnings,
        ..places::Places::default()
    };
    let bound = subject::bindings(&mut files, &subject, &mut found.warnings)?;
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
    text::ends(&mut files, lone, &mut found)?;
    let mut head = vec![];
    for def in &subject.defs {
        head.push(subject::line(&mut files, def, &mut found.warnings)?);
    }
    head.extend(subject::notes(&mut files, &subject, &mut found.warnings)?);
    head.extend(bound.into_iter().filter_map(|b| b.note));
    let stale = found.warnings.stale || !behind.is_empty() || done.rehash_owed.is_some();
    let state = state(building, stale);
    found.unsure = state != "current";
    let head = format!(
        "{}{}\n",
        render::header(query, Some(view), version, state),
        head.join("\n")
    );
    Ok(Reply {
        text: render::fit(&head, &found, Some(view), budget),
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
