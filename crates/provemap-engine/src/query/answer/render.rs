//! The lines of the text form (architecture §14) and what is cut when they do not fit the budget (spec 0003, "Many
//! places").

use super::places::{LineAt, Places};
use super::source::{Doc, Warnings};
use super::*;
use crate::role;
use std::fmt::Write as _;

/// Characters of a source line an answer quotes before it cuts it.
const SOURCE_CHARS: usize = 200;
/// Functions with no user that an impact answer names before it counts the rest, and open ends likewise.
const NO_USER_SHOWN: usize = 8;
const ENDS_SHOWN: usize = 12;
/// Files one warning line names before it counts the rest, and in an answer that has to be cut; the second is also how
/// many it names at least, whether or not it lists them.
pub(super) const UNREAD_SHOWN: usize = 8;
pub(super) const FEW_SHOWN: usize = 3;

/// A name or a path as one token: bare, or a JSON string.
fn token(s: &str, quote_colon: bool) -> String {
    let shown = crate::display_text(s);
    if shown.is_empty() || shown != s || s.contains([' ', '"']) || quote_colon && s.contains(':') {
        json!(shown).to_string()
    } else {
        shown
    }
}

pub(super) fn name_token(name: &str) -> String {
    token(name, false)
}

pub(super) fn path_token(path: &str) -> String {
    token(path, true)
}

pub(super) fn query_token(query: &str) -> String {
    let shown = crate::display_text(query);
    if shown != query || query.contains(['"', '=']) || query.contains("  ") {
        json!(shown).to_string()
    } else {
        shown
    }
}

/// What the answer could not take from the graph or the disk: one line for the files that changed or wait to be
/// indexed, and one for each reason a file was not read. A line names a few files and counts the rest, so that no list
/// crowds out the answer; an answer that has to be `cut` names fewer. The files the answer lists are named first.
pub(super) fn warning_lines(
    warnings: &Warnings,
    listed: impl Fn(&str) -> bool,
    cut: bool,
) -> Vec<String> {
    let most = if cut { FEW_SHOWN } else { UNREAD_SHOWN };
    let mut lines = vec![];
    let looked_at = |path: &str| warnings.changed.contains(path) || warnings.queued.contains(path);
    let changed: BTreeSet<&String> = (warnings.changed.iter())
        .chain(&warnings.queued)
        .chain(&warnings.differs)
        .collect();
    if !changed.is_empty() {
        // the files the answer shows come first, then those it looked at, then the rest
        let (mut named, mut rest): (Vec<&String>, Vec<&String>) =
            changed.iter().partition(|path| listed(path));
        rest.sort_by_key(|path| !looked_at(path));
        if changed.len() <= most {
            named.extend(rest);
        } else {
            named.truncate(most);
            let short = FEW_SHOWN.saturating_sub(named.len());
            named.extend(rest.into_iter().take(short));
        }
        let named = named.iter().map(|path| path_token(path)).collect();
        lines.push(format!(
            "changed since indexed: {}",
            list(named, changed.len())
        ));
    }
    for (why, paths) in &warnings.unread {
        let shown = paths.iter().take(most).cloned().collect();
        lines.push(format!("not read ({why}): {}", list(shown, paths.len())));
    }
    if warnings.index_unknown {
        lines.push("not read (git index): tracked, ignored files may be missing".into());
    }
    if !warnings.skipped.is_empty() {
        let skipped = warnings.skipped.iter().take(most);
        let shown = skipped
            .map(|(path, why)| format!("{} ({why})", path_token(path)))
            .collect();
        lines.push(format!(
            "fresh paths skipped: {}",
            list(shown, warnings.skipped.len())
        ));
    }
    lines
}

/// The files a warning line names, and how many of its `of` it only counts.
fn list(shown: Vec<String>, of: usize) -> String {
    match of - shown.len() {
        0 => shown.join(", "),
        more => format!("{}, {more} more", shown.join(", ")),
    }
}

/// The warning lines of a cut answer that has those of `own` and then reads more, which `all` has: each line keeps the
/// files `own` names, and of the others names as many as fill `most`, one at least where it names none yet, the
/// shortest where `most` is one. Its reason and its total stay.
pub(super) fn warning_lines_beside(own: &Warnings, all: &Warnings, most: usize) -> Vec<String> {
    // the head and the files of each line that lists files, in the order [warning_lines] names them
    let lists = |warnings: &Warnings| {
        let changed: BTreeSet<&String> = (warnings.changed.iter())
            .chain(&warnings.queued)
            .chain(&warnings.differs)
            .collect();
        let mut changed: Vec<&String> = changed.into_iter().collect();
        changed.sort_by_key(|&path| {
            !warnings.changed.contains(path) && !warnings.queued.contains(path)
        });
        let mut lists: Vec<(String, Vec<String>)> = vec![];
        if !changed.is_empty() {
            let changed = changed.iter().map(|path| path_token(path)).collect();
            lists.push(("changed since indexed".into(), changed));
        }
        let unread = warnings.unread.iter();
        lists
            .extend(unread.map(|(why, paths)| {
                (format!("not read ({why})"), paths.iter().cloned().collect())
            }));
        lists
    };
    let own = lists(own);
    let listed = lists(all);
    let mut lines: Vec<String> = (listed.iter())
        .map(|(head, files)| {
            let mine = own.iter().find(|o| o.0 == *head).map_or(&[][..], |o| &o.1);
            let mut shown: Vec<String> = mine.iter().take(FEW_SHOWN).cloned().collect();
            let more = most.saturating_sub(shown.len());
            let mut others: Vec<&String> = files.iter().filter(|f| !mine.contains(f)).collect();
            if most == 1 {
                // stable: the order of the line breaks a tie
                others.sort_by_key(|f| f.chars().count());
            }
            shown.extend(others.into_iter().take(more).cloned());
            format!("{head}: {}", list(shown, files.len()))
        })
        .collect();
    // reading more files gives no other line
    lines.extend(
        warning_lines(all, |_| false, true)
            .into_iter()
            .skip(listed.len()),
    );
    lines
}

/// The line that follows one saying there is nothing, where the graph is behind the files.
pub(super) const QUALIFIER: &str = "NOT complete, the index is behind the files";

/// Whether `line` says that there is nothing. A quoted line of a file is indented, so none is taken for such a sentence.
fn says_none(line: &str) -> bool {
    const STARTS: [&str; 7] = [
        "reached through them: 0 definitions ",
        "nothing matches ",
        "no line names ",
        "no definition of ",
        "no linked path from ",
        "no drift in ",
        "no indexed file under ",
    ];
    const WHOLE: [&str; 5] = [
        super::free::NO_USER,
        super::free::NO_LINK,
        "0 names used",
        "0 definitions",
        "0 headings",
    ];
    WHOLE.contains(&line) || STARTS.iter().any(|start| line.starts_with(start))
}

/// What the line that [`qualify`] puts under `line` takes of a budget, where the graph is `behind` the files.
pub(super) fn qualifier_room(behind: bool, line: &str) -> usize {
    if behind && says_none(line) {
        QUALIFIER.len() + 1
    } else {
        0
    }
}

/// What says that there is nothing does not stand as a plain fact where the graph is behind the files: the line after
/// it says so.
pub(super) fn qualify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let _ = writeln!(out, "{line}");
        if says_none(line) {
            let _ = writeln!(out, "{QUALIFIER}");
        }
    }
    out
}

/// The command that finds the lines holding `query`: `rg` with the longest piece of it that every shell takes as it is
/// written, so with no quote of any kind, no backslash and no line break, and not starting like a path or an option.
pub(super) fn literal_search(query: &str) -> Option<String> {
    // PowerShell takes typographic quotes for quotes too
    const QUOTES: [char; 12] = [
        '\'', '"', '`', '\\', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}', '\u{201c}',
        '\u{201d}', '\u{201e}', '\u{201f}',
    ];
    let unsafe_in_a_line = |c: char| {
        let c_as_text = c.to_string();
        QUOTES.contains(&c) || crate::display_text(&c_as_text) != c_as_text
    };
    query
        .split(unsafe_in_a_line)
        .map(|piece| piece.trim_start_matches(['/', '-', ' ']).trim_end())
        .rev()
        // of pieces as long, the first
        .max_by_key(|piece| piece.chars().count())
        .filter(|piece| !piece.is_empty())
        .map(|piece| format!("literal search: rg -n -F -- '{piece}'"))
}

pub(super) fn header(query: &str, view: Option<View>, version: u64, state: &str) -> String {
    let view = view.map_or_else(String::new, |v| format!(" view={}", v.as_str()));
    format!(
        "explore {}{view}  graph {version}, {state}\n",
        query_token(query)
    )
}

/// A line of a file as an answer quotes it: one physical line, escaped and cut.
pub(super) fn source(doc: &Doc, line: usize) -> String {
    quoted(doc, &doc.line_text(line).replace('\t', " "))
}

/// A line of a body, which keeps its indentation: without it the structure of some code is lost.
pub(super) fn body_line(doc: &Doc, line: usize) -> String {
    quoted(doc, &doc.raw_line(line).trim_end().replace('\t', "    "))
}

/// The one way a line of a file gets into an answer: of a data file none does.
fn quoted(doc: &Doc, text: &str) -> String {
    if doc.info.role == role::DATA {
        return String::new();
    }
    let shown = crate::display_text(text);
    match shown.char_indices().nth(SOURCE_CHARS) {
        Some((end, _)) => format!("{}...", &shown[..end]),
        None => shown,
    }
}

pub(super) fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub(super) fn numbers(lines: &[usize]) -> String {
    let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
    lines.join(",")
}

/// How much is left out, one field for each step of "Many places", in its order.
#[derive(Clone, Copy, Default)]
struct Cut {
    /// Places from the end of the list that lose their source line.
    source: usize,
    /// Uses from the end that lose the name of the definition around them.
    names: usize,
    /// Indirect users left out, the farthest first.
    indirect: usize,
    /// 1: the functions on the way with no linked user are left out.
    walk: usize,
    /// 1: the lines that only name it, the lines that only import it and the unproven imports of test files are left out.
    mentions: usize,
    /// How many of `IN_TURN` have been done to the test lines.
    tests: usize,
    /// `possible` uses left out.
    possible: usize,
    /// Test files whose counts are left out.
    test_files: usize,
    /// Other unlinked lines that become a count per directory.
    unlinked: usize,
    /// Direct uses left out.
    direct: usize,
}

/// One way the test lines get shorter.
#[derive(PartialEq)]
enum Turn {
    /// The lines of a level become a count per file.
    Count(&'static str),
    /// The `text` lines are listed by number, without their reasons and source.
    ByNumber,
}

/// The level of a line of a file that is read but too large to be indexed.
pub(super) const UNINDEXED: &str = "text, not indexed (too_large)";

/// The order in which the test lines get shorter. A proven line needs no second look, so a count says enough of it; an
/// unproven one is what the reader has to open, so its number is kept longest.
const IN_TURN: [Turn; 7] = [
    Turn::Count("exact"),
    Turn::Count("scoped"),
    Turn::ByNumber,
    Turn::Count("possible"),
    Turn::Count("text"),
    Turn::Count(UNINDEXED),
    Turn::Count("text only"),
];

/// Whether a line of `level` is or may be a use, as every level but `import` is: what `omitted` books under uses.
fn may_be_use(level: &'static str) -> bool {
    IN_TURN.contains(&Turn::Count(level))
}

/// Adds a line to the row of its `key`, which is new for the first line: lines listed without their source share a row.
fn merge<K: PartialEq>(rows: &mut Vec<(K, Vec<usize>)>, key: K, line: usize) {
    match rows.iter_mut().find(|row| row.0 == key) {
        Some(row) => row.1.push(line),
        None => rows.push((key, vec![line])),
    }
}

/// Counts per level, then per file or directory.
type Counted = BTreeMap<&'static str, BTreeMap<String, usize>>;

/// A line of a use with its number among all the lines, and among those that only name it.
type Numbered<'a> = (usize, usize, &'a LineAt);

struct Rendered<'a> {
    found: &'a Places,
    cut: Cut,
    out: String,
    tests: Counted,
    /// Whether any test line was given as a count.
    counted_tests: bool,
    others: Counted,
    /// The `text` test lines listed by number: rank and path, then the lines.
    by_number: BTreeMap<(u8, &'a str), Vec<usize>>,
    /// The files with a line number in the answer.
    listed: BTreeSet<&'a str>,
    /// Uses and other lines that are neither listed nor counted.
    omitted: (usize, usize),
}

impl<'a> Rendered<'a> {
    fn line(&mut self, line: impl AsRef<str>) {
        self.out.push_str(line.as_ref());
        self.out.push('\n');
    }

    fn omit(&mut self, level: &'static str, n: usize) {
        if may_be_use(level) {
            self.omitted.0 += n;
        } else {
            self.omitted.1 += n;
        }
    }

    /// Whether this way of shortening the test lines has had its turn.
    fn done(&self, turn: &Turn) -> bool {
        IN_TURN[..self.cut.tests].contains(turn)
    }

    /// Whether the test lines of `level` are counted instead of listed.
    fn counts(&self, level: &'static str) -> bool {
        self.done(&Turn::Count(level))
    }

    /// A test line given as a count is one not listed with its number, so it is omitted too.
    fn count_test(&mut self, level: &'static str, path: &str) {
        self.omit(level, 1);
        self.counted_tests = true;
        let files = self.tests.entry(level).or_default();
        *files.entry(path.to_owned()).or_default() += 1;
    }

    /// The proven uses and import lines, or the lines of a text answer, under their files.
    fn uses(&mut self, several: bool) {
        let found = self.found;
        let mut files: BTreeMap<(u8, &str), Vec<Numbered>> = BTreeMap::new();
        // `j` counts the lines that only name it, which a text answer has among its rows
        let mut j = 0;
        for (i, (at, used)) in found.uses.iter().enumerate() {
            files.entry((at.0, &at.1)).or_default().push((i, j, at));
            j += usize::from(used.other);
        }
        for (rank, path) in found.imports.keys() {
            files.entry((*rank, path)).or_default();
        }
        let (total, others) = (found.uses.len(), j);
        for ((rank, path), lines) in files {
            let mut rows = vec![];
            let mut merged: Vec<((String, String), Vec<usize>)> = vec![];
            for (i, j, at) in lines {
                let used = &found.uses[at];
                // `exact:1,2` for a line that uses two of the definitions asked about
                let level = if several {
                    let which: Vec<String> =
                        used.which.iter().map(|w| (w + 1).to_string()).collect();
                    format!("{}:{}", used.level, which.join(","))
                } else {
                    used.level.to_owned()
                };
                // under `users` such lines are all left out at once; here they go from the end, as needed
                if used.other && j + self.cut.mentions >= others {
                    self.omitted.1 += 1;
                    continue;
                }
                if used.test && !used.other && self.counts(used.level) {
                    self.count_test(used.level, path);
                    continue;
                }
                if used.test && !used.other && used.level == "text" && self.done(&Turn::ByNumber) {
                    self.listed.insert(path);
                    self.by_number.entry((rank, path)).or_default().push(at.2);
                    continue;
                }
                if i >= total - self.cut.direct {
                    self.omit(if used.other { "document" } else { used.level }, 1);
                    // a text line has no link: it is counted per directory, as other unlinked lines are
                    if used.level.starts_with("text") {
                        let directory = at.1.rsplit_once('/').map_or(".", |d| d.0);
                        let files = self.others.entry(used.level).or_default();
                        *files.entry(directory.to_owned()).or_default() += 1;
                    }
                    continue;
                }
                let named: Vec<&str> = (used.owners.iter())
                    .map(String::as_str)
                    .filter(|&owner| owner != "-")
                    .collect();
                let owner = if i >= total - self.cut.names || named.is_empty() {
                    "-".to_owned()
                } else {
                    named.join(",")
                };
                if i >= total + found.open.len() - self.cut.source {
                    merge(&mut merged, (owner, level), at.2);
                } else {
                    let owner = name_token(&owner);
                    rows.push(format!("  {owner}  {}  {level}  {}", at.2, used.source));
                }
            }
            for ((owner, level), lines) in merged {
                let owner = name_token(&owner);
                rows.push(format!("  {owner}  {}  {level}", numbers(&lines)));
            }
            if let Some(imports) = found.imports.get(&(rank, path.to_owned())) {
                if self.cut.mentions > 0 {
                    self.omitted.1 += imports.len();
                } else {
                    let lines: Vec<usize> = imports.iter().copied().collect();
                    rows.push(format!("  -  {}  import", numbers(&lines)));
                }
            }
            if !rows.is_empty() {
                self.listed.insert(path);
                self.line(path_token(path));
                rows.iter().for_each(|row| self.line(row));
            }
        }
    }

    fn summary(&mut self) {
        let found = self.found;
        let owners: BTreeSet<(&str, &str)> = (found.uses.iter())
            .flat_map(|(at, u)| u.owners.iter().map(|o| (at.1.as_str(), o.as_str())))
            .filter(|owner| owner.1 != "-")
            .collect();
        let tests = found.uses.values().filter(|u| u.test).count();
        self.line(format!(
            "{}, {}, {tests} of them in tests",
            plural(owners.len(), "definition"),
            plural(found.uses.len(), "line")
        ));
    }

    /// The status line, and the open places below it.
    fn open(&mut self, view: View) {
        let found = self.found;
        let cut = &self.cut;
        let counted = found.uses.values().any(|u| u.test && self.counts(u.level))
            || found.open.values().any(|o| o.test && self.counts(o.level));
        let left_out =
            cut.indirect + cut.walk + cut.possible + cut.test_files + cut.unlinked + cut.direct > 0
                || cut.mentions > 0 && !(found.mentions.is_empty() && found.imports.is_empty())
                || counted
                || found.elsewhere > 0;
        // places are left out by the cut, and by a file that could not be read
        let left_out =
            left_out || !found.warnings.unread.is_empty() || found.warnings.index_unknown;
        if !found.open.is_empty() {
            self.line(format!(
                "NOT complete, {} open:",
                plural(found.open.len(), "line")
            ));
        } else if left_out {
            // the header says that the graph is behind, where it is: this is what it does not say
            self.line("NOT complete, places left out");
        } else if found.unsure || !found.warnings.is_empty() {
            self.line(QUALIFIER);
        } else if found.uses.is_empty() {
            self.line("no users");
        } else if view == View::Impact {
            self.line("complete by name, direct users");
        } else {
            self.line("complete by name");
        }
        let possible = found
            .open
            .values()
            .filter(|o| o.level == "possible")
            .count();
        let unlinked = found.open.len() - possible;
        let mut merged: Vec<((String, &str), Vec<usize>)> = vec![];
        let (mut seen_possible, mut seen_unlinked) = (0, 0);
        // Lines are dropped from the end, so those of files that name a member's type go first.
        let mut in_order: Vec<_> = found.open.iter().collect();
        in_order.sort_by_key(|(at, _)| (!found.near.contains(&at.1), *at));
        for (i, (at, open)) in in_order.into_iter().enumerate() {
            let is_possible = open.level == "possible";
            let dropped = if is_possible {
                seen_possible += 1;
                seen_possible > possible - self.cut.possible
            } else {
                seen_unlinked += 1;
                false
            };
            if open.test && open.level == "import" && self.cut.mentions > 0 {
                // no use either way: it goes with the other lines that import or name it
                self.omitted.1 += 1;
            } else if open.test && self.counts(open.level) {
                self.count_test(open.level, &at.1);
            } else if open.test && open.level == "text" && self.done(&Turn::ByNumber) {
                self.listed.insert(&at.1);
                self.by_number.entry((at.0, &at.1)).or_default().push(at.2);
            } else if dropped {
                self.omit(open.level, 1);
            } else if !is_possible && seen_unlinked > unlinked - self.cut.unlinked {
                let directory = at.1.rsplit_once('/').map_or(".", |d| d.0);
                self.omit(open.level, 1);
                let files = self.others.entry(open.level).or_default();
                *files.entry(directory.to_owned()).or_default() += 1;
            } else {
                self.listed.insert(&at.1);
                let level = match open.reason {
                    Some(reason) => format!("{}, {reason}", open.level),
                    None => open.level.to_owned(),
                };
                if i + self.cut.source >= found.open.len() {
                    merge(&mut merged, (level, at.1.as_str()), at.2);
                } else {
                    self.line(format!(
                        "  {level}  {}:{}  {}",
                        path_token(&at.1),
                        at.2,
                        open.source
                    ));
                }
            }
        }
        for ((level, path), lines) in merged {
            self.line(format!(
                "  {level}  {}:{}",
                path_token(path),
                numbers(&lines)
            ));
        }
    }

    fn counted(&mut self) {
        let tests = std::mem::take(&mut self.tests);
        let files: BTreeSet<&String> = tests.values().flat_map(BTreeMap::keys).collect();
        let mut files: Vec<&String> = files.into_iter().collect();
        files.sort_by_key(|path| (!self.found.near.contains(*path), *path));
        let hidden: BTreeSet<&String> = files
            .iter()
            .rev()
            .take(self.cut.test_files)
            .copied()
            .collect();
        for (head, groups) in [
            ("test lines", &tests),
            ("unlinked lines", &std::mem::take(&mut self.others)),
        ] {
            for (level, places) in groups {
                let mut rows = vec![];
                for (path, &n) in places {
                    // already among the omitted, as every counted line is
                    if head != "test lines" || !hidden.contains(path) {
                        rows.push(format!("  {}  {}", path_token(path), plural(n, "line")));
                    }
                }
                if !rows.is_empty() {
                    self.line(format!("{head}, {level}:"));
                    rows.iter().for_each(|row| self.line(row));
                }
            }
            if head == "test lines" && !self.by_number.is_empty() {
                self.line("test lines, text:");
                for ((_, path), lines) in std::mem::take(&mut self.by_number) {
                    self.line(format!("  {}  {}", path_token(path), numbers(&lines)));
                }
            }
        }
    }

    fn indirect(&mut self) {
        let all = &self.found.indirect;
        let mut kept: Vec<_> = all.iter().collect();
        kept.sort_by_key(|u| (u.hop, u.cut, &u.path, u.line));
        kept.truncate(all.len() - self.cut.indirect);
        kept.sort_by_key(|u| (u.rank, &u.path, u.hop, u.line));
        if !kept.is_empty() {
            self.line("indirect users:");
            let mut path = "";
            for user in kept {
                self.listed.insert(&user.path);
                if user.path != path {
                    path = &user.path;
                    self.line(path_token(path));
                }
                self.line(format!(
                    "  {}  {}  {}  via {}",
                    name_token(&user.owner),
                    user.line,
                    user.level,
                    name_token(&user.via)
                ));
            }
        }
        if self.cut.indirect > 0 {
            self.line(format!(
                "{} not listed",
                plural(self.cut.indirect, "more indirect user")
            ));
        }
        if self.cut.walk == 0 {
            self.walk_lists();
        }
    }

    fn walk_lists(&mut self) {
        let found = self.found;
        let users = &found.no_user;
        if !users.is_empty() {
            // where the graph is behind the files, none is said to have no user
            let what = if found.unsure {
                "no linked user, and the index is behind the files"
            } else {
                "no user"
            };
            self.line(format!("{what} ({}):", users.len()));
            for row in users.iter().take(NO_USER_SHOWN) {
                self.line(format!("  {row}"));
            }
            if users.len() > NO_USER_SHOWN {
                self.line(format!("  {} more", users.len() - NO_USER_SHOWN));
            }
        }
        let ends = &found.open_ends;
        if !ends.is_empty() {
            let what = if found.blind {
                "no linked user, and not every file was read"
            } else {
                "no linked user, a member or named on other lines"
            };
            let shown: Vec<&str> = ends.iter().take(ENDS_SHOWN).map(String::as_str).collect();
            let more = match ends.len() - shown.len() {
                0 => String::new(),
                n => format!(", {n} more"),
            };
            self.line(format!(
                "{what}: {}: {}{more}",
                ends.len(),
                shown.join(", ")
            ));
        }
    }

    fn tail(&mut self) {
        let found = self.found;
        if self.cut.mentions > 0 {
            self.omitted.1 += found.mentions.len();
        } else if !found.mentions.is_empty() {
            self.line("comments, strings and documents:");
            let mut merged: BTreeMap<(u8, &str, &str), Vec<usize>> = BTreeMap::new();
            for (at, kind) in &found.mentions {
                self.listed.insert(&at.1);
                merged.entry((at.0, &at.1, kind)).or_default().push(at.2);
            }
            for ((_, path, kind), lines) in merged {
                self.line(format!(
                    "  {kind}  {}:{}",
                    path_token(path),
                    numbers(&lines)
                ));
            }
        }
        self.omitted.1 += found.elsewhere;
        // what was taken for another item is said, so that it can be checked
        for (what, &lines) in &found.another {
            self.line(format!(
                "another item: {} of {}",
                plural(lines, "line"),
                name_token(what)
            ));
        }
        // only where place lines are dropped: until then the names are worth their room
        let cut = self.cut.unlinked > 0 || self.cut.direct > 0;
        for warning in warning_lines(&found.warnings, |path| self.listed.contains(path), cut) {
            self.line(warning);
        }
        let (lines, files) = found.data;
        if lines > 0 {
            self.line(format!(
                "data files: {} in {}, not quoted",
                plural(lines, "line"),
                plural(files, "file")
            ));
        }
    }

    /// The alias notes, which go at `at`, behind the definitions.
    fn alias_notes(&mut self, at: usize) {
        let mut notes = String::new();
        // another name is told where a line that may hold it is listed
        for (_, alias) in self
            .found
            .aliases
            .iter()
            .filter(|a| self.listed.contains(a.0.as_str()))
        {
            let _ = writeln!(notes, "{alias}");
        }
        self.out.insert_str(at, &notes);
    }

    fn footer(&mut self) {
        let applied = [
            (self.cut.source, "source lines"),
            (self.cut.names, "definition names"),
            (self.cut.indirect, "indirect users"),
            (self.cut.walk, "functions without users"),
            (self.cut.mentions, "other lines"),
            (
                usize::from(self.counted_tests),
                "test lines (counted per file)",
            ),
            (self.cut.possible, "possible uses"),
            (self.cut.test_files, "test files"),
            (self.cut.unlinked, "unlinked lines (counted per directory)"),
            (
                self.cut.direct,
                if (self.found.uses.values()).any(|u| u.level.starts_with("text")) {
                    "unlinked lines (counted per directory)"
                } else {
                    "direct uses"
                },
            ),
        ];
        let what: Vec<_> = applied.iter().filter(|a| a.0 > 0).map(|a| a.1).collect();
        if !what.is_empty() {
            let what = what.join(", ");
            self.line(format!(
                "cut: dropped {what}; lines of one file: rg -n -w NAME FILE"
            ));
        }
        let (uses, others) = self.omitted;
        if uses + others > 0 {
            self.line(format!(
                "omitted {}, {}",
                plural(uses, "use"),
                plural(others, "other line")
            ));
        }
    }
}

fn render(head: &str, found: &Places, view: Option<View>, cut: Cut) -> String {
    let mut r = Rendered {
        found,
        cut,
        out: head.to_owned(),
        tests: Counted::new(),
        counted_tests: false,
        others: Counted::new(),
        by_number: BTreeMap::new(),
        listed: BTreeSet::new(),
        omitted: (0, 0),
    };
    r.uses(found.several);
    // a text answer, which has no view, sums up no links and claims nothing
    if let Some(view) = view {
        r.summary();
        r.open(view);
    }
    r.counted();
    r.indirect();
    r.tail();
    r.alias_notes(head.len());
    r.footer();
    r.out
}

/// The answer within `budget` characters: detail is dropped before places, each step only as far as needed.
pub(super) fn fit(head: &str, found: &Places, view: Option<View>, budget: usize) -> String {
    let measured = |cut: Cut| {
        let text = render(head, found, view, cut);
        let length = text.chars().count();
        (text, length)
    };
    let mut cut = Cut::default();
    // `over` is the length of the answer as `cut` stands, which does not fit
    let (text, mut over) = measured(cut);
    if over <= budget {
        return text;
    }
    let possible = found
        .open
        .values()
        .filter(|o| o.level == "possible")
        .count();
    let test_files: BTreeSet<&str> = (found
        .uses
        .iter()
        .filter(|u| u.1.test)
        .map(|u| u.0.1.as_str()))
    .chain(
        found
            .open
            .iter()
            .filter(|o| o.1.test)
            .map(|o| o.0.1.as_str()),
    )
    .collect();
    type Step = (fn(&mut Cut) -> &mut usize, usize);
    let walk = usize::from(!found.no_user.is_empty() || !found.open_ends.is_empty());
    // what the stage `other lines` has to drop
    let mentioned = !found.mentions.is_empty()
        || !found.imports.is_empty()
        || found.open.values().any(|o| o.test && o.level == "import");
    // and, of a text answer, the rows that only name it
    let others = found.uses.values().filter(|u| u.other).count();
    let steps: [Step; 10] = [
        (|c| &mut c.source, found.uses.len() + found.open.len()),
        (|c| &mut c.names, found.uses.len()),
        (|c| &mut c.indirect, found.indirect.len()),
        // The lists of the walk go with the indirect users they are about.
        (|c| &mut c.walk, walk),
        (|c| &mut c.mentions, others.max(usize::from(mentioned))),
        (|c| &mut c.tests, IN_TURN.len()),
        (|c| &mut c.possible, possible),
        (|c| &mut c.test_files, test_files.len()),
        (|c| &mut c.unlinked, found.open.len() - possible),
        (|c| &mut c.direct, found.uses.len()),
    ];
    for (field, most) in steps {
        // Counting can lengthen an answer (a file only counted brings its note back), so a short ladder is tried
        // level by level, and the steps after it build on its shortest level.
        if most <= IN_TURN.len() {
            let mut shortest = (usize::MAX, most);
            for level in 1..=most {
                *field(&mut cut) = level;
                let (text, length) = measured(cut);
                if length <= budget {
                    return text;
                }
                if length < shortest.0 {
                    shortest = (length, level);
                }
            }
            if shortest.0 < usize::MAX {
                (*field(&mut cut), over) = (shortest.1, shortest.0);
            }
            continue;
        }
        *field(&mut cut) = most;
        let (mut best, mut under) = measured(cut);
        if under > budget {
            over = under;
            continue;
        }
        // The smallest step that fits. The length falls about evenly with the step, so every other probe is guessed
        // from the two ends, which needs far fewer renders than halving alone.
        let (mut low, mut high, mut guess) = (0, most, true);
        while low + 1 < high {
            let middle = if guess {
                low + (over - budget) * (high - low) / (over - under)
            } else {
                usize::midpoint(low, high)
            };
            guess = !guess;
            *field(&mut cut) = middle.clamp(low + 1, high - 1);
            let (text, length) = measured(cut);
            if length <= budget {
                (best, under, high) = (text, length, *field(&mut cut));
            } else {
                (low, over) = (*field(&mut cut), length);
            }
        }
        return best;
    }
    truncate(&render(head, found, view, cut), budget)
}

/// What the answer could not read and what it does not answer for: the lines of [`warning_lines`] and `not answered
/// for`. A cut from the end never takes them.
fn warns(line: &str) -> bool {
    [
        "changed since indexed: ",
        "not read (",
        "fresh paths skipped: ",
        "not answered for ",
    ]
    .iter()
    .any(|start| line.starts_with(start))
}

/// The last resort, for an answer whose headings alone pass the budget: whole lines, and no claim of completeness. The
/// header, the warnings, a status and the `cut:` line have their room before any other line.
pub(super) fn truncate(text: &str, budget: usize) -> String {
    const LEFT_OUT: &str = "NOT complete, places left out";
    let note = "cut: dropped everything below; lines of one file: rg -n -w NAME FILE\n";
    let length = |line: &str| line.chars().count() + 1;
    // what the stages left out is still counted
    let omitted = text
        .lines()
        .rfind(|line| {
            line.starts_with("omitted ")
                && (line.ends_with(" other line") || line.ends_with(" other lines"))
        })
        .map(|line| (line, format!("{line}\n")));
    let status = |line: &str| {
        line.starts_with("complete by name")
            || line.starts_with("NOT complete, ")
            || line == "no users"
    };
    let header = text.lines().next().unwrap_or_default();
    let mut used = length(header)
        + note.len()
        + omitted.as_ref().map_or(0, |o| o.1.len())
        + if text.lines().any(status) {
            length(LEFT_OUT)
        } else {
            0
        };
    let mut warnings = String::new();
    for line in text.lines().skip(1).filter(|line| warns(line)) {
        if used + length(line) <= budget {
            used += length(line);
            let _ = writeln!(warnings, "{line}");
        }
    }
    let mut out = format!("{header}\n");
    // the line that says so is written once, in its place or after what is left
    let (mut stated, mut said) = (text.lines().any(status), false);
    let mut lines = text
        .lines()
        .skip(1)
        .filter(|line| {
            !warns(line)
                && !line.starts_with("cut: ")
                && omitted.as_ref().is_none_or(|o| o.0 != *line)
        })
        .peekable();
    while let Some(line) = lines.next() {
        // a verdict that what is cut may qualify does not stand bare
        let verdict = ["nothing matches ", "no line names ", "no definition of "];
        let bare = line.starts_with("no linked path from ")
            || line.ends_with("; try rg") && verdict.iter().any(|v| line.starts_with(v));
        // the answer is cut now: that is what a status is to say
        let qualifies =
            line.starts_with("complete by name") || line == "no users" || line == QUALIFIER;
        let line = if qualifies {
            LEFT_OUT.to_owned()
        } else if bare {
            lines.next_if_eq(&QUALIFIER);
            format!("{line}\n{LEFT_OUT}")
        } else {
            line.to_owned()
        };
        // the room of one status is taken already
        let held = if status(&line) && !said {
            length(LEFT_OUT)
        } else {
            0
        };
        let takes = length(&line).saturating_sub(held);
        if used + takes > budget {
            break;
        }
        used += takes;
        said |= line.contains("NOT complete, ");
        let _ = writeln!(out, "{line}");
    }
    stated &= !said;
    if stated {
        let _ = writeln!(out, "{LEFT_OUT}");
    }
    out + &warnings + note + &omitted.map_or_else(String::new, |o| o.1)
}

#[cfg(test)]
mod tests {
    /// A verdict that the cut lines may qualify does not stand bare.
    #[test]
    fn the_last_resort_leaves_no_verdict_bare() {
        for verdict in [
            "nothing matches x; try rg",
            "no line names a.txt; try rg",
            "no definition of x; try rg",
            "no linked path from a to b",
        ] {
            let text = format!(
                "head\n{verdict}\nnot read (too_large): {}\n",
                "a".repeat(500)
            );
            let cut = super::truncate(&text, 200);
            let kept = format!("head\n{verdict}\nNOT complete, places left out\ncut: ");
            assert!(cut.starts_with(&kept), "{cut}");
            // beside a graph behind the files it still says one thing, and that is that it was cut
            let cut = super::truncate(&super::qualify(&text), 200);
            assert!(cut.starts_with(&kept), "{cut}");
        }
        let status = format!(
            "head\n{}\nnot read (too_large): {}\n",
            super::QUALIFIER,
            "a".repeat(500)
        );
        let cut = super::truncate(&status, 200);
        assert!(
            cut.starts_with("head\nNOT complete, places left out\ncut: "),
            "{cut}"
        );
    }
}
