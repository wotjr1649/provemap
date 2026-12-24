//! A query that names nothing is matched word by word against the names of definitions, the headings and, at half
//! weight, the file names (spec 0003, "Words").

use super::free::{BODIES, Bodies, users};
use super::places::rank;
use super::source::{Files, Warnings};
use super::subject;
use super::*;
use std::fmt::Write as _;

/// Definitions listed, and the users listed of each of the first ones.
const SHOWN: usize = 30;
const USERS: usize = 5;
/// Words a question is made of and names are not.
const STOP: [&str; 24] = [
    "where", "is", "are", "the", "a", "an", "of", "from", "how", "what", "which", "does", "do",
    "in", "to", "and", "or", "by", "for", "it", "its", "on", "be", "as",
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
    file: BTreeSet<String>,
}

/// Every definition and heading a word can find.
fn items(c: &Connection) -> Result<Vec<Item>> {
    let mut items = vec![];
    let file_words = |path: &str| {
        let file = path.rsplit('/').next().unwrap_or(path);
        words(file.rsplit_once('.').map_or(file, |f| f.0))
    };
    let mut statement = c.prepare_cached(&format!(
        "SELECT s.path, s.kind, s.qualified_name, s.ordinal, s.name, f.role
         FROM symbols AS s JOIN files AS f ON f.path = s.path
         WHERE f.role <> 'data' AND NOT {}
             AND s.kind NOT IN ('parameter', 'type_parameter', 'property', 'field', 'variant', 'enum_member',
                 'module', 'mod', 'crate', 'package', 'dependency', 'config', 'reference', 'impl')",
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
        if is_binding(&key.kind) {
            continue;
        }
        let (name, role): (String, String) = (r.get(4)?, r.get(5)?);
        items.push(Item {
            path: key.path.clone(),
            rank: rank(&role),
            name: words(&name),
            file: file_words(&key.path),
            what: What::Symbol(key),
        });
    }
    let mut statement = c.prepare_cached(
        "SELECT a.path, a.start, a.text, f.role FROM anchors AS a JOIN files AS f ON f.path = a.path
         WHERE a.text IS NOT NULL AND f.role <> 'data' ORDER BY a.path, a.start",
    )?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let (path, text, role): (String, String, String) = (r.get(0)?, r.get(2)?, r.get(3)?);
        items.push(Item {
            path: path.clone(),
            rank: rank(&role),
            name: words(&text),
            file: file_words(&path),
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
        .filter(|i| !asked.is_disjoint(&i.name))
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
    matched.sort_by(|a, b| {
        (a.1.rank.cmp(&b.1.rank))
            .then(b.0.total_cmp(&a.0))
            .then_with(|| links(b.1).cmp(&links(a.1)))
            .then_with(|| a.1.path.cmp(&b.1.path))
    });

    // each definition as its line, the first ones with their bodies
    let mut listed = vec![];
    let mut used = vec![];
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
            }
            What::Heading(path, start, text) => {
                files.check(path, &mut warnings)?;
                let line = format!(
                    "{}  heading  {}:{}",
                    render::name_token(text),
                    render::path_token(path),
                    files.stored_line(path, *start)?
                );
                listed.push((line, vec![]));
            }
        }
    }
    let mut users = vec![];
    for (name, key) in used {
        users.extend(users_of(files, key, &name, &mut warnings)?);
    }

    let mut text = header(warnings.stale);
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
    let mut warned = String::new();
    for line in render::warning_lines(&warnings, |_| false, true) {
        let _ = writeln!(warned, "{line}");
    }
    // what the lines of the definitions and the warnings leave of the budget: first the users, then the bodies
    let length = |s: &str| s.chars().count() + 1;
    let mut left = budget.saturating_sub(
        length(&text) + length(&warned) + listed.iter().map(|l| length(&l.0)).sum::<usize>(),
    );
    let mut taken = |lines: &[String]| {
        let takes: usize = lines.iter().map(|l| length(l)).sum();
        let fits = takes <= left;
        if fits {
            left -= takes;
        }
        fits
    };
    let users: Vec<&Vec<String>> = users.iter().filter(|u| taken(u)).collect();
    for (line, body) in &listed {
        let _ = writeln!(text, "{line}");
        if taken(body) {
            body.iter().for_each(|l| {
                let _ = writeln!(text, "{l}");
            });
        }
    }
    for line in users.into_iter().flatten() {
        let _ = writeln!(text, "{line}");
    }
    text += &warned;
    if text.chars().count() > budget {
        text = render::truncate(&text, budget);
    }
    Ok(Some(Reply {
        text,
        outcome: Outcome::Answered,
    }))
}

/// `users of name:` and the definitions around the sites that lead to `key`, as one section; none when nothing does.
fn users_of(
    files: &mut Files,
    key: &Key,
    name: &str,
    warnings: &mut Warnings,
) -> Result<Option<Vec<String>>> {
    let users = users(files, &[key], warnings)?;
    let mut lines = vec![format!("users of {}:", render::name_token(name))];
    for (level, def) in users.iter().take(USERS) {
        let line = subject::line(files, def, warnings)?;
        lines.push(format!("{line}  {level}"));
    }
    if users.len() > USERS {
        let rest = render::plural(users.len() - USERS, "user");
        lines.push(rest.replacen(' ', " more ", 1));
    }
    Ok((lines.len() > 1).then_some(lines))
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
