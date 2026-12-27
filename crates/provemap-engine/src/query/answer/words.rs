//! A query that names nothing is matched word by word against the names of definitions, the headings and, at half
//! weight, the file names (spec 0003, "Words").

use super::free::{
    BODIES, Bodies, LINKS, NO_LINK, NO_USER, among, is_name, is_word, mentions, reach, users,
};
use super::places::{Places, offset, rank, role_at};
use super::source::{Files, Warnings};
use super::subject;
use super::views;
use super::*;
use std::fmt::Write as _;
use std::rc::Rc;

/// Definitions listed, and the users listed of each of the first ones.
const SHOWN: usize = 30;
const USERS: usize = 5;
/// Words a question is made of and names are not.
const STOP: [&str; 27] = [
    "where", "is", "are", "the", "a", "an", "of", "from", "how", "what", "which", "does", "do",
    "in", "to", "and", "or", "by", "for", "it", "its", "on", "be", "as", "who", "why", "when",
];

/// A word without its ending, so that `merged` finds `merge`.
fn stem(word: &str) -> String {
    for ending in ["ation", "ions", "ion", "ing", "ed", "es", "s", "e"] {
        if let Some(stem) = word.strip_suffix(ending)
            && stem.chars().count() >= 3
        {
            return stem.to_owned();
        }
    }
    word.to_owned()
}

/// The words of a name, split at case changes, digits and whatever is no letter, each without its ending.
fn words(name: &str) -> BTreeSet<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = BTreeSet::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let before = word.chars().next_back();
        // `aB` and `1B` begin a word, and so does the last capital of `ABc`
        let begins = before.is_some_and(|p| {
            p.is_ascii_digit() != c.is_ascii_digit()
                || c.is_uppercase()
                    && (!p.is_uppercase() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()))
        });
        if (begins || !c.is_alphanumeric()) && !word.is_empty() {
            words.insert(stem(&word.to_lowercase()));
            word.clear();
        }
        if c.is_alphanumeric() {
            word.push(c);
        }
    }
    if !word.is_empty() {
        words.insert(stem(&word.to_lowercase()));
    }
    words
}

enum What {
    Symbol(Key),
    Heading(String, i64, String),
}

struct Item {
    what: What,
    path: String,
    rank: u8,
    name: BTreeSet<String>,
    file: Rc<BTreeSet<String>>,
}

/// Every definition and heading a word can find.
fn items(c: &Connection) -> Result<Vec<Item>> {
    // What a file gives each definition and heading in it, read once for each file: a join reads the row of a large
    // file, with all its line ends before its role, once for every definition in it.
    type Of = (String, Vec<(usize, usize)>, Rc<BTreeSet<String>>);
    let mut files: HashMap<String, Of> = HashMap::new();
    let mut statement =
        c.prepare_cached("SELECT path, role, test_spans FROM files WHERE role <> 'data'")?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let (path, role): (String, String) = (r.get(0)?, r.get(1)?);
        let file = path.rsplit('/').next().unwrap_or(&path);
        let named = Rc::new(words(file.rsplit_once('.').map_or(file, |f| f.0)));
        let tests = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
        files.insert(path, (role, tests, named));
    }
    let mut items = vec![];
    // in the order of the key, which decides between equals
    let mut statement = c.prepare_cached(&format!(
        "SELECT s.path, s.kind, s.qualified_name, s.ordinal, s.name, s.name_start FROM symbols AS s
         WHERE NOT {}
             AND s.kind NOT IN ('parameter', 'type_parameter', 'property', 'field', 'variant', 'enum_member',
                 'module', 'mod', 'crate', 'package', 'dependency', 'config', 'reference', 'impl')
         ORDER BY s.path, s.kind, s.qualified_name, s.ordinal",
        local_sql("s")
    ))?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let key = Key {
            path: r.get(0)?,
            kind: r.get(1)?,
            qualified_name: r.get(2)?,
            ordinal: r.get(3)?,
        };
        let Some((role, tests, file)) = files.get(&key.path) else {
            continue;
        };
        if is_binding(&key.kind) {
            continue;
        }
        let name: String = r.get(4)?;
        items.push(Item {
            path: key.path.clone(),
            // of the place it stands at, not of its file
            rank: rank(role_at(role, tests, offset(r.get(5)?))),
            name: words(&name),
            file: file.clone(),
            what: What::Symbol(key),
        });
    }
    let mut statement = c.prepare_cached(
        "SELECT path, start, text FROM anchors WHERE text IS NOT NULL ORDER BY path, start",
    )?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let (path, text): (String, String) = (r.get(0)?, r.get(2)?);
        let Some((role, _, file)) = files.get(&path) else {
            continue;
        };
        items.push(Item {
            path: path.clone(),
            rank: rank(role),
            name: words(&text),
            file: file.clone(),
            what: What::Heading(path, r.get(1)?, text),
        });
    }
    Ok(items)
}

/// How many links from other files lead to each definition.
fn inbound(c: &Connection) -> Result<HashMap<Key, i64>> {
    let mut statement = c.prepare_cached(
        "SELECT path, kind, qualified_name, ordinal, count(*) FROM edge_targets WHERE path <> site_path
         GROUP BY path, kind, qualified_name, ordinal",
    )?;
    let rows = statement
        .query_map([], |r| {
            let key = Key {
                path: r.get(0)?,
                kind: r.get(1)?,
                qualified_name: r.get(2)?,
                ordinal: r.get(3)?,
            };
            Ok((key, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The stage of the `cut:` line for the sections of users that did not fit.
const USERS_CUT: &str = "users sections (view=users)";

fn cut_line(dropped: &[&str]) -> String {
    format!(
        "cut: dropped {}; lines of one file: rg -n -w NAME FILE",
        dropped.join(", ")
    )
}

/// The rows of `documents` that `room` characters hold, under their head, and the lines of those they do not.
fn fitting(documents: &[(String, usize)], room: usize) -> (String, usize) {
    const HEAD: &str = "documents:\n";
    let mut rows = String::new();
    let mut left = room.saturating_sub(HEAD.len());
    let mut omitted = 0;
    for (row, lines) in documents {
        let takes = row.chars().count() + 1;
        if takes <= left {
            left -= takes;
            let _ = writeln!(rows, "{row}");
        } else {
            omitted += lines;
        }
    }
    if !rows.is_empty() {
        rows.insert_str(0, HEAD);
    }
    (rows, omitted)
}

fn omitted_line(lines: usize) -> String {
    format!("omitted 0 uses, {}", render::plural(lines, "other line"))
}

/// The definitions the words of `query` find, best first, with the first bodies and who uses those; nothing when no
/// name holds one of the words.
pub(super) fn answer(
    files: &mut Files,
    query: &str,
    header: impl Fn(bool) -> String,
    mut warnings: Warnings,
    budget: usize,
) -> Result<Option<Reply>> {
    let typed: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty() && !STOP.contains(&w.to_lowercase().as_str()))
        .map(str::to_owned)
        .collect();
    let asked: BTreeSet<String> = typed.iter().flat_map(|w| words(w)).collect();
    if asked.is_empty() {
        return Ok(None);
    }
    let items = items(files.c)?;
    // a word that few names hold says more than one that many do
    let mut held: HashMap<&str, usize> = HashMap::new();
    for word in items.iter().flat_map(|i| &i.name) {
        if asked.contains(word) {
            *held.entry(word).or_default() += 1;
        }
    }
    let count = |n: usize| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
    let worth = |word: &String| {
        let holding = held.get(word.as_str()).copied().unwrap_or_default();
        (count(items.len()) / count(1 + holding)).ln().max(0.1)
    };
    let inbound = inbound(files.c)?;
    let links = |item: &Item| match &item.what {
        What::Symbol(key) => inbound.get(key).copied().unwrap_or_default(),
        What::Heading(..) => 0,
    };
    let mut matched: Vec<(f64, &Item)> = items
        .iter()
        .filter(|i| !asked.is_disjoint(&i.name) || !asked.is_disjoint(&i.file))
        .map(|i| {
            let name: f64 = asked.intersection(&i.name).map(worth).sum();
            let file: f64 = asked
                .intersection(&i.file)
                .filter(|w| !i.name.contains(*w))
                .map(worth)
                .sum();
            (name + file / 2.0, i)
        })
        .collect();
    if matched.is_empty() {
        return Ok(None);
    }
    // what only the name of its file finds comes after everything a name finds
    matched.sort_by(|a, b| {
        (asked
            .is_disjoint(&a.1.name)
            .cmp(&asked.is_disjoint(&b.1.name)))
        .then_with(|| a.1.rank.cmp(&b.1.rank))
        .then(b.0.total_cmp(&a.0))
        .then_with(|| links(b.1).cmp(&links(a.1)))
        .then_with(|| a.1.path.cmp(&b.1.path))
    });

    // each definition as its line, the first ones with their bodies
    let mut listed = vec![];
    let mut used = vec![];
    let mut named = vec![];
    let mut bodies = Bodies::default();
    for (i, (_, item)) in matched.iter().take(SHOWN).enumerate() {
        match &item.what {
            What::Symbol(key) => {
                let Some(def) = subject::def_of(files.c, key)? else {
                    continue;
                };
                let line = subject::line(files, &def, &mut warnings)?;
                let body = if i < BODIES {
                    used.push((subject::display(key), key));
                    bodies.of(files, &def, &mut warnings)?
                } else {
                    vec![]
                };
                listed.push((line, body));
                named.push(def);
            }
            What::Heading(path, start, text) => {
                let line = format!(
                    "{}  heading  {}",
                    render::name_token(text),
                    files.place(path, *start, &mut warnings)?
                );
                listed.push((line, vec![]));
            }
        }
    }
    let targets: Vec<(&Key, usize)> = named.iter().map(|d| &d.key).zip(0..).collect();
    let links = if named.len() > 1 {
        among(files, &named, &targets, &mut warnings)?
    } else {
        vec![]
    };
    let mut users = vec![];
    let mut unread = BTreeSet::new();
    let asked_users = !used.is_empty();
    for (name, key) in used {
        let (section, unlisted) = users_of(files, key, &name, &mut warnings)?;
        if let Some(mut section) = section {
            let (head, _) = reach(files, &[(key.clone(), 0)], &mut warnings)?;
            section.push(head);
            users.push(section);
        }
        unread.extend(unlisted);
    }
    let none = asked_users && users.is_empty();
    // one word is also looked for itself: a document can hold it where no name shows it
    let before = warnings.clone();
    let mut found = Places {
        warnings,
        ..Places::default()
    };
    let documents = if is_word(query) && !is_name(query) {
        let word = query.strip_suffix("()").unwrap_or(query);
        mentions(files, word, true, &mut found)?
    } else {
        vec![]
    };
    let warnings = found.warnings;

    let mut text = header(warnings.stale);
    // free text is `rg`'s: what is listed here shares words with it, no more
    if query.split_whitespace().count() >= 3
        && let Some(line) = render::literal_search(query)
    {
        let _ = writeln!(text, "{line}");
    }
    let shown = matched.len().min(SHOWN);
    let matching = if matched.len() == 1 {
        "matches"
    } else {
        "match"
    };
    let _ = writeln!(
        text,
        "{} {matching} {}; the first {shown}:",
        render::plural(matched.len(), "definition"),
        typed.join(" ")
    );
    let warned_of = |warnings: &Warnings| {
        let mut warned = if none {
            format!("{NO_USER}\n")
        } else {
            String::new()
        };
        warned += &views::not_answered(unread.clone());
        for line in render::warning_lines(warnings, |_| false, true) {
            let _ = writeln!(warned, "{line}");
        }
        warned
    };
    // what the lines of the definitions and the warnings leave of the budget: first the users, then the bodies
    let length = |s: &str| s.chars().count() + 1;
    // behind the files, a statement that there is none takes a line more
    let behind = !text
        .lines()
        .next()
        .is_some_and(|l| l.ends_with(", current"));
    let no_link = named.len() > 1 && links.is_empty();
    // what the section of the links says beside its rows
    let heads = if no_link {
        length(NO_LINK) + render::qualifier_room(behind, NO_LINK)
    } else if links.is_empty() {
        0
    } else {
        length("links among them:") + length("999 more links")
    };
    let mut left = budget.saturating_sub(
        length(&text)
            // without what reading the documents found: the answer by words loses nothing to them
            + length(&warned_of(&before))
            // the line that says what did not fit
            + length(&cut_line(&["source lines", "further links", USERS_CUT]))
            + if none {
                render::qualifier_room(behind, NO_USER)
            } else {
                0
            }
            + heads
            + listed.iter().map(|l| length(&l.0)).sum::<usize>(),
    );
    let mut taken = |lines: &[String]| {
        let takes: usize = (lines.iter())
            .map(|l| length(l) + render::qualifier_room(behind, l))
            .sum();
        let fits = takes <= left;
        if fits {
            left -= takes;
        }
        fits
    };
    let linked = (links.iter().take(LINKS))
        .take_while(|row| taken(std::slice::from_ref(row)))
        .count();
    let sections = users.len();
    let users: Vec<&Vec<String>> = users.iter().filter(|u| taken(u)).collect();
    let mut unshown = false;
    for (line, body) in &listed {
        let _ = writeln!(text, "{line}");
        if taken(body) {
            body.iter().for_each(|l| {
                let _ = writeln!(text, "{l}");
            });
        } else {
            unshown = true;
        }
    }
    if linked > 0 {
        let _ = writeln!(text, "links among them:");
        for row in &links[..linked] {
            let _ = writeln!(text, "{row}");
        }
        if linked < links.len() {
            let rest = render::plural(links.len() - linked, "link");
            let _ = writeln!(text, "{}", rest.replacen(' ', " more ", 1));
        }
    } else if no_link {
        let _ = writeln!(text, "{NO_LINK}");
    }
    let mut dropped = vec![];
    if unshown {
        dropped.push("source lines");
    }
    if linked < links.len().min(LINKS) {
        dropped.push("further links");
    }
    if users.len() < sections {
        dropped.push(USERS_CUT);
    }
    for line in users.into_iter().flatten() {
        let _ = writeln!(text, "{line}");
    }
    // the documents take what the answer by words leaves
    let warned = warned_of(&warnings);
    let cut = |dropped: &[&str]| match dropped {
        [] => 0,
        _ => length(&cut_line(dropped)),
    };
    let qualifiers: usize = (text.lines().chain(warned.lines()))
        .map(|l| render::qualifier_room(behind, l))
        .sum();
    let used = text.chars().count() + warned.chars().count() + cut(&dropped) + qualifiers;
    let room = budget.saturating_sub(used);
    let (mut section, mut omitted) = fitting(&documents, room);
    if omitted > 0 {
        // the lines that say so have their room first; where they have none, the end of the answer makes it
        let without = cut(&dropped);
        dropped.push("further documents");
        let total = documents.iter().map(|d| d.1).sum();
        let note = cut(&dropped) - without + length(&omitted_line(total));
        (section, omitted) = fitting(&documents, room.saturating_sub(note));
    }
    text += &section;
    text += &warned;
    if !dropped.is_empty() {
        let _ = writeln!(text, "{}", cut_line(&dropped));
    }
    if omitted > 0 {
        let _ = writeln!(text, "{}", omitted_line(omitted));
    }
    if text.chars().count() > budget {
        text = render::truncate(&text, budget);
    }
    Ok(Some(Reply {
        text,
        outcome: Outcome::Answered,
    }))
}

/// `users of name:` and the definitions around the sites that lead to `key`, as one section, none when nothing does;
/// and the files whose links could not be read.
fn users_of(
    files: &mut Files,
    key: &Key,
    name: &str,
    warnings: &mut Warnings,
) -> Result<(Option<Vec<String>>, BTreeSet<String>)> {
    let (users, unread) = users(files, &[key], warnings)?;
    let mut lines = vec![format!("users of {}:", render::name_token(name))];
    for (level, def) in users.iter().take(USERS) {
        let line = subject::line(files, def, warnings)?;
        lines.push(format!("{line}  {level}"));
    }
    if users.len() > USERS {
        let rest = render::plural(users.len() - USERS, "user");
        lines.push(rest.replacen(' ', " more ", 1));
    }
    Ok(((lines.len() > 1).then_some(lines), unread))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_split_at_case_changes_digits_and_marks_and_its_words_lose_their_endings() {
        let of = |name| words(name).into_iter().collect::<Vec<_>>();
        assert_eq!(of("buildDefaultIgnore"), ["build", "default", "ignor"]);
        assert_eq!(
            of("getSpannerSchemaDDL"),
            ["ddl", "get", "schema", "spanner"]
        );
        assert_eq!(of("HTTPServer2_merged"), ["2", "http", "merg", "server"]);
        assert_eq!(
            of("Where ignored files are"),
            ["are", "fil", "ignor", "wher"]
        );
    }
}
