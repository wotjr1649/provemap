//! Language detection (0002 S5; docs/changes/0002-multilang/spec.md B1). This step holds the data only: the types of the
//! generated table of GitHub Linguist's languages, extensions, file names, interpreters and heuristics (`table`, MIT; see
//! `data/linguist/PIN.toml` and NOTICE) and the constants of the detector. The detection function comes with the next step.

#[rustfmt::skip]
pub mod table;

use std::sync::{LazyLock, OnceLock};

/// Bumped by every change of the detector's rules or data; part of the engine identity from the step that stores labels.
pub const DETECTOR_VERSION: u32 = 1;
/// A rule sees at most this many bytes of a file (spec B1).
pub const HEAD_BYTES: usize = 4096;
/// The language of a file nothing decides.
pub const UNKNOWN: &str = "unknown";

/// Linguist's `type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Programming,
    Data,
    Markup,
    Prose,
}

/// One language: `id` is its frozen id (`data/linguist/ids.json`), `name` Linguist's current name.
#[derive(Debug, PartialEq, Eq)]
pub struct Lang {
    pub id: &'static str,
    pub name: &'static str,
    pub language_id: u32,
    pub kind: Kind,
}

impl Kind {
    /// Linguist's `type` as the status reports it.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Programming => "programming",
            Kind::Data => "data",
            Kind::Markup => "markup",
            Kind::Prose => "prose",
        }
    }
}

/// The ids of the live languages of the table, sorted bytewise (the ids [detect] can answer, besides [UNKNOWN]).
pub static LANGUAGES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut ids: Vec<&'static str> = table::LANGS.iter().map(|l| l.id).collect();
    ids.sort_unstable();
    ids
});

/// The kind of a live language id.
pub fn kind_of(id: &str) -> Option<Kind> {
    // the table is ordered as Linguist names them, not by id bytes
    table::LANGS.iter().find(|l| l.id == id).map(|l| l.kind)
}

/// A heuristics test; `Pattern` and `NotPattern` index `table::PATTERNS`; `Never` is a rule with a pattern that does not compile.
#[derive(Debug, PartialEq, Eq)]
pub enum Test {
    Never,
    Always,
    Pattern(u16),
    NotPattern(u16),
    And(&'static [Test]),
}

/// The first rule of a group whose test holds names `langs` (indices into `table::LANGS`).
#[derive(Debug, PartialEq, Eq)]
pub struct Rule {
    pub langs: &'static [u16],
    pub test: Test,
}

/// The rules of Linguist's heuristics for the (lowercased) extensions `exts`, in the data's order.
#[derive(Debug, PartialEq, Eq)]
pub struct Group {
    pub exts: &'static [&'static str],
    pub rules: &'static [Rule],
}

/// A pattern of the data that does not compile; its rule never matches (`Test::Never`).
#[derive(Debug, PartialEq, Eq)]
pub struct Uncompiled {
    pub exts: &'static [&'static str],
    pub rule: u16,
    pub pattern: &'static str,
    pub error: &'static str,
}

/// The one builder of a pattern of the table: bytes, ASCII classes (Ruby's `\w`, `\d`, `\s`, `\b`), default size limits.
pub fn build_regex(pattern: &str) -> Result<regex::bytes::Regex, regex::Error> {
    regex::bytes::RegexBuilder::new(pattern)
        .unicode(false)
        .build()
}

/// Development-only switches (design S5-8): each disables one rule of [detect_with]. No command or protocol reaches them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Linguist's file name strategy.
    Filename,
    /// The shebang (interpreter) strategy.
    Shebang,
    /// The extension strategy.
    Extension,
    /// The generic list: extensions too common to name a language alone.
    Generic,
    /// The heuristics of the extension's group.
    Heuristics,
    /// Rules read the whole text instead of its first [HEAD_BYTES].
    HeadBound,
    /// The case policy of the five spellings of the two tier-2 languages (checked before every strategy).
    PathGate,
    /// A final `rust` or `typescript` only for the exact spellings its owner claims.
    ResultGate,
}

/// The spellings whose other cases are `unknown` (the owner's choice, design Q2): the paths a tier-2 owner claims.
const GATED: [&str; 5] = [".rs", ".ts", ".mts", ".cts", ".tsx"];

/// The language id of a file (a pure function of the root-relative `/`-separated path and the decoded, BOM-less text), or
/// [UNKNOWN]. Ownership by an extractor is not consulted here.
pub fn detect(path: &str, text: &str) -> &'static str {
    detect_with(path, text, None)
}

/// [detect] with one rule switched off (development only).
pub fn detect_with(path: &str, text: &str, off: Option<Switch>) -> &'static str {
    let on = |s: Switch| off != Some(s);
    let base = path.rsplit('/').next().unwrap_or(path);
    let lname = base.to_ascii_lowercase();
    if on(Switch::PathGate)
        && GATED
            .iter()
            .any(|e| lname.ends_with(e) && !base.ends_with(e))
    {
        return UNKNOWN;
    }
    let head = if on(Switch::HeadBound) {
        head(text)
    } else {
        text
    };
    let id = decide(base, &lname, head, &on).map_or(UNKNOWN, |i| table::LANGS[usize::from(i)].id);
    let exact = match id {
        "rust" => base.ends_with(".rs"),
        "typescript" => [".ts", ".mts", ".cts"].iter().any(|e| base.ends_with(e)),
        _ => true,
    };
    if on(Switch::ResultGate) && !exact {
        UNKNOWN
    } else {
        id
    }
}

/// The longest prefix of at most [HEAD_BYTES] bytes that ends at a char boundary.
fn head(text: &str) -> &str {
    let mut n = crate::settings::get()
        .graph
        .detect
        .head_bytes
        .min(text.len());
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    &text[..n]
}

fn find<'a>(rows: &'a [(&str, &[u16])], key: &str) -> Option<&'a [u16]> {
    rows.binary_search_by(|(k, _)| (*k).cmp(key))
        .ok()
        .map(|i| rows[i].1)
}

/// Linguist's narrowing: `found` (intersected with the candidates when there are some) names the answer when it is one language,
/// becomes the candidates when it is several, and changes nothing when it is empty.
fn narrow(candidates: &mut Vec<u16>, found: &[u16], intersect: bool) -> Option<u16> {
    let found: Vec<u16> = if intersect && !candidates.is_empty() {
        found
            .iter()
            .copied()
            .filter(|f| candidates.contains(f))
            .collect()
    } else {
        found.to_vec()
    };
    match found.len() {
        0 => None,
        1 => Some(found[0]),
        _ => {
            *candidates = found;
            None
        }
    }
}

fn decide(base: &str, lname: &str, head: &str, on: &dyn Fn(Switch) -> bool) -> Option<u16> {
    let mut candidates = Vec::new();
    if on(Switch::Filename)
        && let Some(found) = find(table::FILENAMES, base)
        && let Some(answer) = narrow(&mut candidates, found, true)
    {
        return Some(answer);
    }
    if on(Switch::Shebang)
        && let Some(found) = interpreter(head).and_then(|i| find(table::INTERPRETERS, i))
        && let Some(answer) = narrow(&mut candidates, found, true)
    {
        return Some(answer);
    }
    let generic = on(Switch::Generic) && table::GENERIC.iter().any(|g| lname.ends_with(g));
    if on(Switch::Extension) && !generic {
        // the suffixes that start at a dot, longest first
        let found = lname
            .match_indices('.')
            .find_map(|(i, _)| find(table::EXTENSIONS, &lname[i..]));
        if let Some(found) = found
            && let Some(answer) = narrow(&mut candidates, found, true)
        {
            return Some(answer);
        }
    }
    if on(Switch::Heuristics)
        && let Some(group) = table::GROUPS
            .iter()
            .find(|g| g.exts.iter().any(|e| lname.ends_with(e)))
        && let Some(rule) = group.rules.iter().find(|r| holds(&r.test, head.as_bytes()))
    {
        // as Linguist, the rule's languages are not intersected with the candidates
        return narrow(&mut candidates, rule.langs, false);
    }
    None
}

/// The interpreter name of a first line (design S5-2 rule 2): bytes exact, no quote, escape or variable is interpreted.
fn interpreter(head: &str) -> Option<&str> {
    fn script(token: &str) -> &str {
        token.rsplit('/').next().unwrap_or(token)
    }
    let line = head.split('\n').next()?;
    let line = line.strip_suffix('\r').unwrap_or(line);
    let tokens: Vec<&str> = line
        .strip_prefix("#!")?
        .split([' ', '\t'])
        .filter(|t| !t.is_empty())
        .collect();
    let mut at = 0;
    let mut name = script(tokens.first()?);
    if name == "env" {
        at = 1;
        while tokens
            .get(at)
            .is_some_and(|t| *t == "-S" || *t == "-i" || assignment(t))
        {
            at += 1;
        }
        let token = tokens.get(at)?;
        if token.starts_with('-') {
            return None;
        }
        name = script(token);
    }
    // one trailing .<digits> is a version, removed before the osascript exception
    let name = match name.rsplit_once('.') {
        Some((stem, digits))
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            stem
        }
        _ => name,
    };
    if name == "osascript" && tokens.get(at + 1).is_some_and(|t| t.starts_with("-l")) {
        return None;
    }
    Some(name)
}

/// NAME=value with NAME of [A-Za-z_][A-Za-z0-9_]*.
fn assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(n, _)| {
        n.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// The compiled patterns of the table, each built the first time a file needs it; one that does not compile never matches.
fn pattern(i: u16) -> Option<&'static regex::bytes::Regex> {
    static COMPILED: LazyLock<Vec<OnceLock<Option<regex::bytes::Regex>>>> =
        LazyLock::new(|| table::PATTERNS.iter().map(|_| OnceLock::new()).collect());
    COMPILED[usize::from(i)]
        .get_or_init(|| build_regex(table::PATTERNS[usize::from(i)]).ok())
        .as_ref()
}

fn holds(test: &Test, head: &[u8]) -> bool {
    match test {
        Test::Never => false,
        Test::Always => true,
        Test::Pattern(i) => pattern(*i).is_some_and(|r| r.is_match(head)),
        Test::NotPattern(i) => pattern(*i).is_some_and(|r| !r.is_match(head)),
        Test::And(parts) => parts.iter().all(|t| holds(t, head)),
    }
}
