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

/// The answer by words with what the documents add to it. `body` and `notes` are of the answer by words and stand before
/// and after the rows, as without documents, and `dropped` are its stages. The rows of `documents`, the lines that say
/// which are left out and the warnings, in one of `forms`, widest first, take what it leaves of `budget`. Only where
/// not even the last form beside a note that counts every row fits does the last resort take lines from the end.
fn with_documents(
    body: &str,
    notes: &str,
    forms: &[Vec<String>],
    dropped: &[&str],
    documents: &[(String, usize)],
    behind: bool,
    budget: usize,
) -> String {
    const HEAD: &str = "documents:";
    let room = |line: &str| line.chars().count() + 1 + render::qualifier_room(behind, line);
    let size = |lines: &[String]| lines.iter().map(|l| room(l)).sum::<usize>();
    let cut_rows = [dropped, &["further documents"]].concat();
    // the lines after the warnings where the rows left out have `omitted` lines
    let footer = |omitted: usize| {
        let stages = if omitted > 0 { &cut_rows } else { dropped };
        let cut = (!stages.is_empty()).then(|| cut_line(stages));
        let counted = (omitted > 0).then(|| omitted_line(omitted));
        cut.into_iter().chain(counted).collect::<Vec<_>>()
    };
    let total: usize = documents.iter().map(|d| d.1).sum();
    let head = if documents.is_empty() { 0 } else { room(HEAD) };
    let all = head + documents.iter().map(|d| room(&d.0)).sum::<usize>();
    let answered: usize = body.lines().chain(notes.lines()).map(room).sum();

    let mut chosen = vec![false; documents.len()];
    let mut omitted = total;
    let mut warnings: &[String] = forms.last().map_or(&[], Vec::as_slice);
    for form in forms {
        let fixed = answered + size(form);
        if fixed + all + size(&footer(0)) <= budget {
            (warnings, omitted) = (form, 0);
            chosen.fill(true);
            break;
        }
        if fixed + size(&footer(total)) > budget {
            continue;
        }
        warnings = form;
        // a row is taken where it fits beside the lines then written; one taken may shorten the count for another
        let (mut used, mut head) = (fixed, head);
        loop {
            let before = omitted;
            for (i, (row, lines)) in documents.iter().enumerate() {
                let takes = head + room(row);
                if !chosen[i] && used + takes + size(&footer(omitted - lines)) <= budget {
                    chosen[i] = true;
                    used += takes;
                    head = 0;
                    omitted -= lines;
                }
            }
            if omitted == before {
                break;
            }
        }
        break;
    }

    let mut text = body.to_owned();
    let rows = documents.iter().zip(&chosen).filter(|&(_, &c)| c);
    let rows: Vec<&str> = rows.map(|(d, _)| d.0.as_str()).collect();
    let mut add = |line: &str| {
        text.push_str(line);
        text.push('\n');
    };
    if !rows.is_empty() {
        add(HEAD);
        rows.into_iter().for_each(&mut add);
    }
    notes.lines().for_each(&mut add);
    warnings.iter().for_each(|l| add(l));
    footer(omitted).iter().for_each(|l| add(l));
    if text.chars().count() > budget {
        render::truncate(&text, budget)
    } else {
        text
    }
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
    full: usize,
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
    // what says, after the answer by words, that there is no user or no answer; then its own warnings
    let mut notes = if none {
        format!("{NO_USER}\n")
    } else {
        String::new()
    };
    notes += &views::not_answered(unread);
    let mut warned = notes.clone();
    for line in render::warning_lines(&before, |_| false, true) {
        let _ = writeln!(warned, "{line}");
    }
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
            + length(&warned)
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
    // the documents take what the answer by words leaves, with the warnings that only reading them gave; they count the
    // qualifying lines that are written, so their limit is the whole one
    let forms =
        [render::FEW_SHOWN, 1].map(|most| render::warning_lines_beside(&before, &warnings, most));
    let text = with_documents(&text, &notes, &forms, &dropped, &documents, behind, full);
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
    fn whatever_is_left_the_documents_take_no_line_of_the_answer_by_words() {
        let body: String = (0..12)
            .map(|i| format!("{i} {}\n", "a".repeat(40)))
            .collect();
        let notes = format!("{NO_USER}\n");
        let warning = |shown: usize| {
            let names: Vec<String> = (0..shown)
                .map(|i| format!("{i}{}", "w".repeat(60)))
                .collect();
            let rest = if shown < 3 {
                format!(", {} more", 3 - shown)
            } else {
                String::new()
            };
            format!("not read (too_large): {}{rest}", names.join(", "))
        };
        let row = |name: &str, lines: usize| (format!("  document  {name}:1"), lines);
        let [long, other] = ["l", "m"].map(|c| c.repeat(150));
        let documents = [
            row(&long, 9),
            row("b.md", 1),
            row(&other, 90),
            row("c.md", 2),
        ];
        let footer = |dropped: &[&str], omitted: usize| {
            let mut stages = dropped.to_vec();
            if omitted > 0 {
                stages.push("further documents");
            }
            let mut lines = vec![];
            if !stages.is_empty() {
                lines.push(cut_line(&stages));
            }
            if omitted > 0 {
                lines.push(omitted_line(omitted));
            }
            lines
        };
        let size = |lines: &[String]| lines.iter().map(|l| l.len() + 1).sum::<usize>();
        // the stages of the answer by words, the rows of the documents, and whether reading them warned
        type Case<'a> = (&'a [&'a str], &'a [(String, usize)], bool);
        let cases: [Case; 4] = [
            (&[], &documents, false),
            (&["source lines"], &documents, true),
            (&[], &documents[..2], false),
            (&[], &[], true),
        ];
        for (dropped, documents, warns) in cases {
            let forms = [3, 1].map(|shown| if warns { vec![warning(shown)] } else { vec![] });
            let total: usize = documents.iter().map(|d| d.1).sum();
            let answered = body.len() + notes.len() + size(&footer(dropped, 0));
            for left in 0..700 {
                let budget = answered + left;
                let text = with_documents(&body, &notes, &forms, dropped, documents, false, budget);
                let at = format!("{left} {dropped:?} {warns}: {text}");
                assert!(text.len() <= budget, "{at}");
                let narrow = answered - size(&footer(dropped, 0)) + size(&forms[1]);
                let rows: usize = documents.iter().map(|d| d.0.len() + 1).sum();
                let head = if documents.is_empty() { 0 } else { 11 };
                let note = narrow + size(&footer(dropped, total)) <= budget;
                let whole = narrow + head + rows + size(&footer(dropped, 0)) <= budget;
                if !note && !whole {
                    continue;
                }
                assert!(text.starts_with(&body) && text.contains(&notes), "{at}");
                if warns {
                    assert!(text.contains("\nnot read (too_large): 0www"), "{at}");
                }
                // each document is listed, or its lines are counted
                let listed: Vec<bool> = (documents.iter())
                    .map(|d| text.contains(&format!("\n{}\n", d.0)))
                    .collect();
                let omitted: usize = (documents.iter().zip(&listed))
                    .filter(|&(_, &l)| !l)
                    .map(|(d, _)| d.1)
                    .sum();
                let counted = text.lines().any(|l| l == omitted_line(omitted));
                assert_eq!(counted, omitted > 0, "{at}");
                // no row left out fits beside the lines that would then be written
                for (d, _) in documents.iter().zip(&listed).filter(|&(_, &l)| !l) {
                    let head = if listed.contains(&true) { 0 } else { 11 };
                    let with = text.len() - size(&footer(dropped, omitted))
                        + head
                        + d.0.len()
                        + 1
                        + size(&footer(dropped, omitted - d.1));
                    assert!(with > budget, "{} fits: {at}", d.0);
                }
            }
        }
    }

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
