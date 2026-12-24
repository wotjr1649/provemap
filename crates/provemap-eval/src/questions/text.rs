//! The reader of the plain-text answer form of change 0003 (docs/architecture.md, "The text form of an answer"). It
//! knows the form from that section only and shares no code with what writes it.

use super::score::{Answer, Claim, noisy};

/// What the rows indented by two spaces are, as the last line at the left edge said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rows {
    /// Places under the path of their file.
    Places,
    Indirect,
    Open,
    /// Lines given as a count; `true` for those of test files.
    Counted(bool),
    NoUser,
    Mentions,
}

struct Reader {
    a: Answer,
    view: String,
    query: String,
    /// The names of the definitions asked about, in order.
    subjects: Vec<String>,
    /// Whether a subject line still names what is asked about, and not an entry of a list.
    heading: bool,
    /// Aliases a note names, with the file that binds each.
    aliases: Vec<(String, String)>,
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

/// `path:line{,line}` at the start of `s`, and what follows it.
fn place(s: &str) -> Option<(String, Vec<u64>, &str)> {
    let (first, rest) = token(s)?;
    if s.starts_with('"') {
        let (lines, rest) = token(rest.strip_prefix(':')?)?;
        return Some((first, numbers(&lines)?, rest));
    }
    let (path, lines) = first.rsplit_once(':')?;
    Some((path.to_owned(), numbers(lines)?, rest))
}

/// `N noun` or `N nouns` at the start of `s`.
fn count(s: &str, noun: &str) -> Option<u64> {
    let (n, rest) = s.split_once(' ')?;
    rest.starts_with(noun).then(|| n.parse().ok())?
}

/// The name a fact writes: the last segment of a qualified one.
fn short(name: &str) -> String {
    let last = name.rsplit([':', '.']).next().unwrap_or(name);
    if last.is_empty() { name } else { last }.to_owned()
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
    /// aliases the file binds.
    fn asked(&self, path: &str, which: Option<usize>) -> Vec<String> {
        let mut names: Vec<String> = match which.and_then(|i| self.subjects.get(i.checked_sub(1)?))
        {
            Some(one) => vec![one.clone()],
            None => self.subjects.clone(),
        };
        if names.is_empty() {
            names.push(self.query.clone());
        }
        names.extend(
            self.aliases
                .iter()
                .filter(|(_, bound)| bound == path)
                .map(|(alias, _)| alias.clone()),
        );
        names.sort();
        names.dedup();
        names
    }

    fn claim(&mut self, path: &str, line: u64, name: &str, link: bool, noise: bool, text: &str) {
        self.a.claims.push(Claim {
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
        let (level, mut rest) = field(rest);
        let (level, which) = match level.split_once(':') {
            Some((level, i)) => (level, i.parse().ok()),
            None => (level, None),
        };
        self.placed = true;
        // Only the view says whether a row has a target.
        let mut target = None;
        if matches!(self.view.as_str(), "uses" | "path")
            && let Some(to) = rest.strip_prefix("->")
        {
            // `->?N` and `->-` name no place.
            match place(to) {
                Some((path, lines, after)) => {
                    target = Some((path, lines[0]));
                    rest = after.trim_start_matches(' ');
                }
                None => rest = field(rest).1,
            }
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
            ("uses" | "path" | "outline", _) => vec![short(&name)],
            // A drift row names the reference as written.
            ("drift", _) => vec![name],
            _ => self.asked(&path, which),
        };
        let kind = if self.view == "outline" { level } else { "" };
        for line in lines {
            for name in &names {
                let linking = self.view != "outline" && self.view != "drift" && links(level);
                let noise = level == "import" || noisy(kind, &path);
                self.claim(&path, line, name, linking, noise, row);
                let last = self.a.claims.last_mut()?;
                last.to = target.clone();
                last.site = line != 0;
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
        for line in lines {
            for name in self.asked(&path, None) {
                self.claim(&path, line, &name, false, level == "import", row);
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
            for name in self.asked(&path, None) {
                self.claim(&path, line, &name, false, false, kind);
            }
        }
        Some(())
    }

    fn row(&mut self, row: &str) -> Option<()> {
        match self.rows {
            Rows::Places | Rows::Indirect => self.place_row(row),
            Rows::Open => self.open_row(row),
            Rows::Mentions => self.mention_row(row),
            Rows::Counted(test) => {
                let (path, rest) = token(row)?;
                let n = count(gap(rest)?, "line")?;
                if test {
                    *self.a.counted.entry(path).or_default() += n;
                }
                Some(())
            }
            Rows::NoUser => {
                let (name, rest) = token(row)?;
                let (path, lines, _) = place(gap(rest)?)?;
                self.claim(&path, lines[0], &short(&name), false, false, row);
                self.a.claims.last_mut()?.site = false;
                Some(())
            }
        }
    }

    /// `name  kind  path:line  [level]`: a definition.
    fn subject(&mut self, line: &str) -> Option<()> {
        let (name, rest) = token(line)?;
        let (kind, rest) = field(gap(rest)?);
        let (path, lines, _) = place(rest)?;
        let noise = noisy(kind, &path);
        if self.heading {
            self.subjects.push(short(&name));
        }
        self.claim(&path, lines[0], &short(&name), false, noise, line);
        self.a.claims.last_mut()?.site = !self.heading;
        self.body = Some(self.a.claims.len() - 1);
        Some(())
    }

    /// A line at the left edge: the path of a file, a definition, or a statement or the head of a section. Only the
    /// first two can hold two spaces in a row or be one token alone.
    fn line(&mut self, line: &str) {
        if let Some((path, "")) = token(line)
            && (line.starts_with('"') || !line.ends_with(':'))
        {
            self.path = path;
            if self.rows != Rows::Indirect {
                self.rows = Rows::Places;
            }
        } else if line.contains("  ") {
            self.subject(line);
        } else {
            self.statement(line);
        }
    }

    fn statement(&mut self, line: &str) {
        if let Some(rest) = line.strip_prefix("NOT complete, ") {
            if rest.ends_with("open:") {
                self.rows = Rows::Open;
            } else {
                self.a.cut = true;
            }
        } else if line.starts_with("complete by name") || line == "no users" {
            self.a.complete = true;
        } else if line.ends_with(':') && line.starts_with("test lines, ") {
            self.rows = Rows::Counted(true);
            self.a.cut = true;
        } else if line.ends_with(':') && line.starts_with("other lines, ") {
            self.rows = Rows::Counted(false);
            self.a.cut = true;
        } else if line == "indirect users:" {
            self.rows = Rows::Indirect;
        } else if line.ends_with(" more indirect users not listed") {
            self.a.cut = true;
        } else if line.starts_with("no user (") && line.ends_with(':') {
            self.rows = Rows::NoUser;
        } else if line == "comments, strings and documents:" || line == "documents:" {
            self.rows = Rows::Mentions;
            self.heading = false;
        } else if line.contains(" open ends") && line.ends_with(':') {
            self.rows = Rows::Open;
        } else if let Some(path) = line
            .strip_prefix("changed since indexed: ")
            .or_else(|| line.strip_prefix("not read: "))
        {
            self.a.warned.extend(token(path).map(|t| t.0));
        } else if line.starts_with("cut: ") {
            self.a.cut = true;
        } else if let Some(rest) = line.strip_prefix("omitted ") {
            self.a.omitted = count(rest, "use");
            self.a.cut = true;
        } else if line.starts_with("nothing matches") || line.starts_with("several definitions;") {
            self.refusal = true;
        } else if line.starts_with("also starting with it:")
            || line.starts_with("users of ")
            || line.starts_with("users: ")
            || line.starts_with("no definition of ")
            || line.contains(" definitions match ")
            || line == "lines that contain it:"
        {
            self.heading = false;
            self.rows = Rows::Places;
        } else if let Some(total) = summary(line) {
            self.a.total = Some(total);
        } else if let Some((alias, rest)) = line.split_once(" is an alias of ")
            && let Some((alias, _)) = token(alias)
            && let Some((path, _, _)) = rest
                .split_once(" (")
                .and_then(|r| place(r.1.trim_end_matches(')')))
        {
            self.aliases.push((short(&alias), path));
        }
    }
}

/// The linked lines of `N definitions, M lines, K of them in tests`.
fn summary(line: &str) -> Option<u64> {
    let (_, rest) = line.strip_suffix(" of them in tests")?.split_once(", ")?;
    count(rest, "line")
}

/// Reads a plain-text answer. A line counts only when all of it ends within `budget` characters.
pub fn read_text(text: &str, budget: usize) -> Answer {
    let mut r = Reader {
        a: Answer::default(),
        view: String::new(),
        query: String::new(),
        subjects: Vec::new(),
        heading: true,
        aliases: Vec::new(),
        path: String::new(),
        rows: Rows::Places,
        body: None,
        refusal: false,
        placed: false,
    };
    let mut used = 0;
    for (i, raw) in text.split('\n').enumerate() {
        let end = used + raw.chars().count();
        if end > budget {
            break;
        }
        used = end + 1;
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
