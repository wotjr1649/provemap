//! The plain-text answers of `explore` (architecture §14; change 0003, step 1c). It reads the graph inside the caller's
//! read transaction and the files the answer shows from disk. Nothing is stored.

mod places;
mod render;
mod source;
mod subject;

use super::*;

/// What an answer lists. `explore` without a view comes with the word search.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Users,
    Impact,
}

impl View {
    pub fn as_str(self) -> &'static str {
        match self {
            View::Users => "users",
            View::Impact => "impact",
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

/// Answers `view` of `query` from the graph in `c`'s read transaction and the files of `root`.
pub fn answer(c: &Connection, root: &Root, query: &str, view: View) -> Result<Reply> {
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
    let mut files = source::Files::new(c, root);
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
    for path in &behind {
        found.warnings.insert(format!(
            "changed since indexed: {}",
            render::path_token(path)
        ));
    }
    places::linked(c, &mut files, &subject, &mut found)?;
    if view == View::Impact {
        places::indirect(c, &mut files, &subject, &mut found)?;
    }
    let mut head = vec![];
    for def in &subject.defs {
        head.push(subject::line(&mut files, def, &mut found.warnings)?);
    }
    head.extend(subject::notes(&mut files, &subject, &mut found.warnings)?);
    let stale = !found.warnings.is_empty() || done.rehash_owed.is_some();
    // Until the text search joins the links, an answer cannot know that nothing is left out.
    found.unsure = true;
    let head = format!(
        "{}{}\n",
        render::header(query, view, version, state(building, stale)),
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
