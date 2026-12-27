//! The reader of the plain-text answer form of change 0003 (docs/architecture.md, "The text form of an answer"). It
//! knows the form from that section only and shares no code with what writes it.

use super::score::{Answer, Claim, noisy};

/// The stages of a cut that leave every place listed with its line number.
const HARMLESS_CUTS: [&str; 3] = [
    "source lines",
    "definition names",
    "source lines, definition names",
];

/// What the rows indented by two spaces are, as the last line at the left edge said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rows {
    /// Places under the path of their file.
    Places,
    Indirect,
    Open,
    /// Lines given as a count; with the level when they are uses in test files.
    Counted(Option<bool>),
    /// Under `test lines, text:`: a count, or the numbers of open lines.
    TestText,
    NoUser,
    Mentions,
    /// Under `links among them:`: a caller, a callee and the lines that link them.
    Links,
    /// Under the line that counts what reaches them: files and how many definitions of each, which are no places.
    Reached,
    /// Under `routes N-M also pass:`: definitions of the routes that are not printed.
    Passed,
}

struct Reader {
    a: Answer,
    view: String,
    query: String,
    /// The names of the definitions asked about, in order, as their lines write them.
    subjects: Vec<String>,
    /// Whether a subject line still names what is asked about, and not an entry of a list.
    heading: bool,
    /// Every definition a line at the left edge lists: its name as written, and its place.
    listed: Vec<(String, String, u64)>,
    /// Aliases a note names: the alias, the definition as the note writes it, and the file that binds the alias.
    aliases: Vec<(String, String, String)>,
    path: String,
    rows: Rows,
    /// The last subject line, which the body lines below it belong to.
    body: Option<usize>,
    refusal: bool,
    placed: bool,
}

/// One token at the start of `s`: a JSON string, or the run up to the next space. With what follows it.
fn token(s: &str) -> Option<(String, &str)> {
    if s.starts_with('"') {
        let mut stream = serde_json::Deserializer::from_str(s).into_iter::<String>();
        let value = stream.next()?.ok()?;
        return Some((value, &s[stream.byte_offset()..]));
    }
    let end = s.find(' ').unwrap_or(s.len());
    (end > 0).then(|| (s[..end].to_owned(), &s[end..]))
}

/// What follows the two or more spaces that `s` starts with.
fn gap(s: &str) -> Option<&str> {
    s.starts_with("  ").then(|| s.trim_start_matches(' '))
}

/// The field at the start of `s`, which may hold single spaces, and what follows its gap.
fn field(s: &str) -> (&str, &str) {
    match s.find("  ") {
        Some(at) => (&s[..at], s[at..].trim_start_matches(' ')),
        None => (s, ""),
    }
}

fn numbers(s: &str) -> Option<Vec<u64>> {
    s.split(',').map(|n| n.parse().ok()).collect()
}

/// The line numbers of a place, which a list of places may follow with a comma.
fn lines_of(s: &str) -> Option<Vec<u64>> {
    numbers(s.strip_suffix(',').unwrap_or(s))
}

/// `path:line{,line}` at the start of `s`, and what follows it.
fn place(s: &str) -> Option<(String, Vec<u64>, &str)> {
    let (first, rest) = token(s)?;
    if s.starts_with('"') {
        let (lines, rest) = token(rest.strip_prefix(':')?)?;
        return Some((first, lines_of(&lines)?, rest));
    }
    let (path, lines) = first.rsplit_once(':')?;
    Some((path.to_owned(), lines_of(lines)?, rest))
}

/// `N noun` or `N nouns` at the start of `s`.
fn count(s: &str, noun: &str) -> Option<u64> {
    let (n, rest) = s.split_once(' ')?;
    rest.starts_with(noun).then(|| n.parse().ok())?
}

/// `s` cut before its first `, `.
fn item(s: &str) -> (&str, &str) {
    s.split_at(s.find(", ").unwrap_or(s.len()))
}

/// The entries of `path{, path}[, N more]`; nothing when the list is not of that form. When `ranged`, a path may be
/// followed by `:` and the list of its lines, which is returned as written; a bare path holds no `:` of its own.
fn unread(mut list: &str, ranged: bool) -> Option<Vec<(String, Option<&str>)>> {
    let mut entries = vec![];
    loop {
        let (path, lines, rest) = if list.starts_with('"') {
            let (path, rest) = token(list)?;
            match rest.strip_prefix(':').filter(|_| ranged) {
                Some(lines) => {
                    let (lines, rest) = item(lines);
                    (path, Some(lines), rest)
                }
                None => (path, None, rest),
            }
        } else {
            let (entry, rest) = item(list);
            let (path, lines) = match entry.split_once(':').filter(|_| ranged) {
                Some((path, lines)) => (path, Some(lines)),
                None => (entry, None),
            };
            if path.is_empty() || entry.contains(' ') {
                return None;
            }
            (path.to_owned(), lines, rest)
        };
        entries.push((path, lines));
        if rest.is_empty() {
            return Some(entries);
        }
        list = rest.strip_prefix(", ")?;
        // What is only counted is not named.
        if let Some(n) = list.strip_suffix(" more")
            && n.parse::<u64>().is_ok()
        {
            // A count of lines is a positive number in digits: with another the entry says nothing.
            if lines.is_some() && positive(n).is_none() {
                entries.pop();
            }
            return Some(entries);
        }
    }
}

/// A positive number written in digits only: `parse` alone would take a sign.
fn positive(s: &str) -> Option<u64> {
    let digits = s.bytes().all(|b| b.is_ascii_digit());
    s.parse().ok().filter(|&n| digits && n > 0)
}

/// The ranges of `N{,N}`, where an item may be `N-M`; nothing when one is no line or no range of lines.
fn ranges(list: &str) -> Option<Vec<(u64, u64)>> {
    list.split(',')
        .map(|range| {
            let (first, last) = range.split_once('-').unwrap_or((range, range));
            Some((positive(first)?, positive(last)?)).filter(|(first, last)| first <= last)
        })
        .collect()
}

/// The name a fact writes: the last segment of a qualified one.
fn short(name: &str) -> String {
    let last = name.rsplit([':', '.']).next().unwrap_or(name);
    if last.is_empty() { name } else { last }.to_owned()
}

/// The name a fact writes for a definition of `kind`: the whole text of a heading, else the last segment of a name of
/// code. `heading` with anything added as to a level is no kind, and names nothing.
fn defined(name: &str, kind: &str) -> Option<String> {
    match kind.strip_prefix("heading") {
        Some("") => Some(name.to_owned()),
        Some(more) if more.starts_with([':', ',']) => None,
        _ => Some(short(name)),
    }
}

/// Whether the level says a proven link.
fn links(level: &str) -> bool {
    matches!(level, "exact" | "scoped" | "import")
}

impl Reader {
    fn header(&mut self, line: &str) {
        let Some(rest) = line.strip_prefix("explore ") else {
            return;
        };
        let (query, rest) = match token(rest) {
            Some((q, after)) if rest.starts_with('"') => (q, after),
            _ => {
                let end = rest
                    .find(" view=")
                    .or_else(|| rest.find("  graph "))
                    .unwrap_or(rest.len());
                (rest[..end].to_owned(), &rest[end..])
            }
        };
        self.query = query;
        if let Some(view) = rest.trim_start().strip_prefix("view=") {
            self.view = token(view).map(|t| t.0).unwrap_or_default();
        }
    }

    /// The names a row under no name of its own stands for: the definition its level numbers, or each one, and the
    /// aliases the file binds for them.
    fn asked(&self, path: &str, which: &[u64]) -> Vec<String> {
        let subject = |i: &u64| self.subjects.get(usize::try_from(*i).ok()?.checked_sub(1)?);
        let mut of: Vec<&String> = which.iter().filter_map(subject).collect();
        // a number that names no definition: the row stands for each one
        if of.len() < which.len() {
            of.clear();
        }
        let mut names: Vec<String> = if of.is_empty() {
            self.subjects.iter().map(|s| short(s)).collect()
        } else {
            of.iter().map(|s| short(s)).collect()
        };
        if names.is_empty() {
            names.push(self.query.clone());
        }
        // A numbered row takes an alias only when the note names that subject as its line writes it. Two written the
        // same share it: the note cannot say which.
        let of_one = |name: &String| of.is_empty() || of.contains(&name);
        names.extend(
            self.aliases
                .iter()
                .filter(|(_, name, bound)| bound == path && of_one(name))
                .map(|(alias, ..)| alias.clone()),
        );
        names.sort();
        names.dedup();
        names
    }

    fn claim(&mut self, path: &str, line: u64, name: &str, link: bool, noise: bool, text: &str) {
        self.a.claims.push(Claim {
            mention: false,
            path: path.to_owned(),
            line,
            name: name.to_owned(),
            link,
            noise: noise || noisy("", path),
            to: None,
            site: true,
            text: text.to_owned(),
        });
    }

    /// `  name  lines  level  [->target]  [source]`, under the path of the file.
    fn place_row(&mut self, row: &str) -> Option<()> {
        let (name, rest) = token(row)?;
        let (lines, rest) = field(gap(rest)?);
        let (level, rest) = field(rest);
        // In an outline the field is the definition's kind, which is read whole.
        let outlined = defined(&name, level);
        if self.view == "outline" && outlined.is_none() {
            return Some(());
        }
        let (level, reason) = level.split_once(", ").unwrap_or((level, ""));
        // `exact:1,2`: the line uses each of the definitions numbered
        let (level, which) = match level.split_once(':') {
            Some((level, list)) => (level, numbers(list).unwrap_or_default()),
            None => (level, vec![]),
        };
        // A proven level keeps its link with a note after it; an import that is not proven is none.
        let proven = links(level) && !reason.ends_with("not proven");
        // A row of a view of uses that is no link is a place left open.
        self.a.open |=
            !proven && matches!(self.view.as_str(), "users" | "uses" | "impact" | "path");
        self.placed = true;
        // Only the view says whether a row has a target.
        let mut target = None;
        if matches!(self.view.as_str(), "uses" | "path")
            && let Some(to) = rest.strip_prefix("->")
        {
            // `->?N` and `->-` name no place.
            target = place(to).map(|(path, lines, _)| (path, lines[0]));
        }
        let path = self.path.clone();
        // A name kept without its lines shows no place.
        let lines = match numbers(lines) {
            Some(lines) => lines,
            None => {
                count(lines, "line")?;
                self.a.cut = true;
                vec![0]
            }
        };
        let via = rest.strip_prefix("via ").and_then(token).map(|t| t.0);
        let names = match (self.view.as_str(), self.rows) {
            // The name at an indirect user's line is the one it comes through.
            (_, Rows::Indirect) => via.map(|v| vec![short(&v)]).unwrap_or_default(),
            ("outline", _) => outlined.into_iter().collect(),
            ("uses" | "path", _) => vec![short(&name)],
            // A drift row names the reference as written.
            ("drift", _) => vec![name],
            _ => self.asked(&path, &which),
        };
        for line in lines {
            for name in &names {
                let linking = self.view != "outline" && self.view != "drift" && proven;
                let noise = level == "import" || noisy("", &path);
                self.claim(&path, line, name, linking, noise, row);
                self.a.claims.last_mut()?.to = target.clone();
                if let Some((to, at)) = &target {
                    self.claim(to, *at, name, linking, false, "");
                    self.a.claims.last_mut()?.site = false;
                }
            }
        }
        Some(())
    }

    /// `  level[, reason]  path:lines  [->target]  [source]`: a place no link accounts for.
    fn open_row(&mut self, row: &str) -> Option<()> {
        let (level, rest) = field(row);
        let level = level.split_once(", ").map_or(level, |l| l.0);
        let (path, lines, _) = place(rest)?;
        self.placed = true;
        self.a.open = true;
        for line in lines {
            for name in self.asked(&path, &[]) {
                self.claim(&path, line, &name, false, level == "import", row);
            }
        }
        Some(())
    }

    /// `  path  N lines`, a count, or `  path  N{,N}`: places no link accounts for, as open rows of level `text`.
    fn test_text_row(&mut self, row: &str) -> Option<()> {
        let (path, rest) = token(row)?;
        // A count there is no list of numbers, so it names no line.
        let lines = numbers(gap(rest)?).filter(|lines| !lines.contains(&0))?;
        self.placed = true;
        self.a.open = true;
        for line in lines {
            for name in self.asked(&path, &[]) {
                self.claim(&path, line, &name, false, false, row);
            }
        }
        Some(())
    }

    /// `  kind  path:lines`: lines that only name what is asked about.
    fn mention_row(&mut self, row: &str) -> Option<()> {
        let (kind, rest) = field(row);
        let (path, lines, _) = place(rest)?;
        self.placed = true;
        for line in lines {
            for name in self.asked(&path, &[]) {
                self.claim(&path, line, &name, false, false, kind);
                self.a.claims.last_mut()?.mention = true;
            }
        }
        Some(())
    }

    /// `  caller -> callee  path:lines  level[  ->path:line]`: links of the callee at those lines, between definitions
    /// the answer lists. They lead where the row says, else to the one definition listed by that name.
    fn link_row(&mut self, row: &str) -> Option<()> {
        let (caller, rest) = token(row)?;
        let (callee, rest) = token(rest.strip_prefix(" -> ")?)?;
        let (path, lines, rest) = place(gap(rest)?)?;
        let (level, rest) = field(gap(rest)?);
        let to = match rest.strip_prefix("->") {
            Some(to) => place(to).map(|(path, lines, _)| (path, lines[0])),
            None => {
                let mut named = self.listed.iter().filter(|d| d.0 == callee);
                match (named.next(), named.next()) {
                    (Some(one), None) => Some((one.1.clone(), one.2)),
                    _ => None,
                }
            }
        };
        let listed = |name: &str| self.listed.iter().any(|d| d.0 == name);
        if !listed(&caller) || !listed(&callee) {
            return Some(());
        }
        self.placed = true;
        for line in lines {
            self.claim(&path, line, &short(&callee), links(level), false, row);
            self.a.claims.last_mut()?.to = to.clone();
        }
        Some(())
    }

    /// `  name  path:line  N route(s)`: a definition of the routes that are not printed.
    fn passed_row(&mut self, row: &str) -> Option<()> {
        let (name, rest) = token(row)?;
        let (path, lines, rest) = place(gap(rest)?)?;
        count(gap(rest)?, "route")?;
        self.claim(&path, lines[0], &short(&name), false, false, row);
        Some(())
    }

    fn row(&mut self, row: &str) -> Option<()> {
        let read = match self.rows {
            Rows::Places | Rows::Indirect => self.place_row(row),
            Rows::Open => self.open_row(row),
            Rows::Mentions => self.mention_row(row),
            Rows::Counted(uses) => {
                let (path, rest) = token(row)?;
                let n = count(gap(rest)?, "line")?;
                if let Some(scoped) = uses {
                    // One row per file and level: a repeat says nothing new.
                    self.a.counted.entry((path, scoped)).or_insert(n);
                }
                Some(())
            }
            Rows::TestText => self.test_text_row(row),
            Rows::Links => self.link_row(row),
            Rows::Passed => self.passed_row(row),
            Rows::Reached => {
                let (_, rest) = token(row)?;
                count(gap(rest)?, "definition").map(|_| ())
            }
            Rows::NoUser => {
                let (name, rest) = token(row)?;
                let (path, lines, _) = place(gap(rest)?)?;
                self.claim(&path, lines[0], &short(&name), false, false, row);
                Some(())
            }
        };
        // A row this section cannot read may be an open row: dropped, it would let `complete` pass beside it.
        read.or_else(|| self.open_row(row))
    }

    /// `name  kind  path:line  [level]`: a definition.
    fn subject(&mut self, line: &str) -> Option<()> {
        let (name, rest) = token(line)?;
        let (kind, rest) = field(gap(rest)?);
        let (path, lines, _) = place(rest)?;
        let noise = noisy(kind, &path);
        // A line that names nothing has no body either.
        self.body = None;
        let named = defined(&name, kind)?;
        self.listed.push((name.clone(), path.clone(), lines[0]));
        if self.heading {
            self.subjects.push(name.clone());
        }
        self.claim(&path, lines[0], &named, false, noise, line);
        self.body = Some(self.a.claims.len() - 1);
        Some(())
    }

    /// `name: path:line{, name: path:line}[, N more]`: other definitions of the name, listed.
    fn also_named(&mut self, mut rest: &str) {
        while let Some((name, after)) = token(rest)
            && let Some((path, lines, after)) = place(after.trim_start_matches([':', ' ']))
        {
            let name = name.trim_end_matches(':');
            self.claim(&path, lines[0], &short(name), false, false, rest);
            rest = after.trim_start_matches(' ');
        }
    }

    /// A line at the left edge: the path of a file when it is one token, a definition when two spaces follow its first
    /// token, else a statement or the head of a section.
    fn line(&mut self, line: &str) {
        match token(line) {
            Some((path, "")) if line.starts_with('"') || !line.ends_with(':') => {
                self.path = path;
                if self.rows != Rows::Indirect {
                    self.rows = Rows::Places;
                }
            }
            Some((_, rest)) if rest.starts_with("  ") => {
                self.subject(line);
            }
            _ => self.statement(line),
        }
    }

    /// `alias is an alias of name (path:line)`.
    fn alias(&mut self, line: &str) -> Option<()> {
        let (alias, rest) = token(line)?;
        let rest = rest.strip_prefix(" is an alias of ")?;
        let (of, rest) = token(rest)?;
        let (path, ..) = place(rest.strip_prefix(" (")?.strip_suffix(')')?)?;
        self.aliases.push((short(&alias), of, path));
        Some(())
    }

    /// The files of a warning's list; a file it gives lines of is warned at those lines only.
    fn warn(&mut self, list: &str, ranged: bool) {
        for (path, lines) in unread(list, ranged).into_iter().flatten() {
            match lines {
                None => self.a.warned.push(path),
                Some(lines) => {
                    for (first, last) in ranges(lines).into_iter().flatten() {
                        self.a.warned_lines.push((path.clone(), first, last));
                    }
                }
            }
        }
    }

    fn statement(&mut self, line: &str) {
        // Before the words a statement starts with: an alias may be named like one.
        if self.alias(line).is_some() {
            return;
        }
        if let Some(rest) = line.strip_prefix("NOT complete, ") {
            self.a.open = true;
            if rest.ends_with("open:") {
                self.rows = Rows::Open;
            } else {
                self.a.cut = true;
            }
        } else if line.starts_with("complete by name") || line == "no users" {
            self.a.complete = true;
        } else if let Some(level) = line.strip_prefix("test lines, ") {
            self.rows = match level {
                "exact:" => Rows::Counted(Some(false)),
                "scoped:" => Rows::Counted(Some(true)),
                "text:" => Rows::TestText,
                _ => Rows::Counted(None),
            };
            self.a.cut = true;
        } else if line.starts_with("unlinked lines, ") {
            self.rows = Rows::Counted(None);
            self.a.cut = true;
        } else if line == "indirect users:" {
            self.rows = Rows::Indirect;
        } else if line == "links among them:" && self.view.is_empty() {
            // the blocks that only an answer without a view prints are read nowhere else
            self.rows = Rows::Links;
        } else if line.ends_with(" more link") || line.ends_with(" more links") {
            self.a.cut = true;
        } else if line.starts_with("reached through them: ") && self.view.is_empty() {
            self.rows = Rows::Reached;
        } else if (line.ends_with(" also pass:") || line.ends_with(" also passes:"))
            && matches!(self.view.as_str(), "" | "path")
        {
            self.rows = Rows::Passed;
        } else if count(line, "more indirect user").is_some() {
            // Anchored at the start: the path of a warning may hold the words.
            self.a.cut = true;
        } else if line.starts_with("no user (") {
            self.rows = Rows::NoUser;
        } else if line == "comments, strings and documents:" || line == "documents:" {
            self.rows = Rows::Mentions;
        } else if count(line, "open end").is_some() && line.ends_with(':') {
            self.rows = Rows::Open;
        } else if let Some(rest) = line.strip_prefix("also named ") {
            self.also_named(rest);
        } else if let Some(rest) = line.strip_prefix("not read (") {
            self.a.open = true;
            if let Some((why, list)) = rest.split_once("): ") {
                self.warn(list, why == "unparsed");
            }
        } else if let Some(list) = line.strip_prefix("changed since indexed: ") {
            self.a.open = true;
            self.warn(list, false);
        } else if let Some(path) = line.strip_prefix("not read: ") {
            self.a.open = true;
            self.a.warned.extend(token(path).map(|t| t.0));
        } else if line.starts_with("cut: ") {
            let dropped = line
                .strip_prefix("cut: dropped ")
                .and_then(|r| r.split_once(';'));
            // Any stage this reader does not know left a place out.
            self.a.cut |= !dropped.is_some_and(|d| HARMLESS_CUTS.contains(&d.0));
        } else if let Some(rest) = line.strip_prefix("omitted ") {
            self.a.omitted = count(rest, "use");
            self.a.other = rest
                .split_once(", ")
                .and_then(|r| count(r.1, "other line"))
                .unwrap_or(0);
            self.a.cut = true;
        } else if line.starts_with("nothing matches") || line.starts_with("several definitions;") {
            self.refusal = true;
        } else if line.starts_with("also starting with it:")
            || line.starts_with("users of ")
            || line.starts_with("users: ")
            || line.starts_with("no definition of ")
            || line.contains(" definitions match ")
            || line.contains(" definition matches ")
        {
            // The definitions below are entries of a list, not what is asked about.
            self.heading = false;
        } else if let Some(total) = summary(line) {
            self.a.total = Some(total);
        }
    }
}

/// The linked lines of `N definitions, M lines, K of them in tests`.
fn summary(line: &str) -> Option<u64> {
    let (_, rest) = line.strip_suffix(" of them in tests")?.split_once(", ")?;
    count(rest, "line")
}

/// Reads a plain-text answer. A line counts only when it ends within `budget` characters, its newline included; a
/// last line without its newline is a torn one and does not count.
pub fn read_text(text: &str, budget: usize) -> Answer {
    let mut r = Reader {
        a: Answer::default(),
        view: String::new(),
        query: String::new(),
        subjects: Vec::new(),
        heading: true,
        listed: Vec::new(),
        aliases: Vec::new(),
        path: String::new(),
        rows: Rows::Places,
        body: None,
        refusal: false,
        placed: false,
    };
    let mut used = 0;
    for (i, raw) in text
        .split_inclusive('\n')
        .map_while(|line| line.strip_suffix('\n'))
        .enumerate()
    {
        used += raw.chars().count() + 1;
        if used > budget {
            break;
        }
        let line = raw.trim_end_matches('\r');
        if i == 0 {
            r.header(line);
        } else if line.starts_with("    ") {
            // A body line: what the definition above it shows.
            if let Some(c) = r.body.and_then(|i| r.a.claims.get_mut(i)) {
                c.text.push('\n');
                c.text.push_str(line);
            }
        } else if let Some(row) = line.strip_prefix("  ") {
            r.row(row);
        } else {
            r.line(line);
        }
    }
    // An answer that only says why it lists nothing is a refusal.
    if r.refusal && !r.placed {
        r.a.claims.clear();
        r.a.refused = true;
    }
    r.a
}
