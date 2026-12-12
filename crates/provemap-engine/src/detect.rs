//! Language detection (0002 S5; docs/changes/0002-multilang/spec.md B1). This step holds the data only: the types of the
//! generated table of GitHub Linguist's languages, extensions, file names, interpreters and heuristics (`table`, MIT; see
//! `data/linguist/PIN.toml` and NOTICE) and the constants of the detector. The detection function comes with the next step.

#[rustfmt::skip]
pub mod table;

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

/// Development-only switches (design S5-8): each disables one rule of [detect_with].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Filename,
    Shebang,
    Extension,
    Generic,
    Heuristics,
    HeadBound,
    PathGate,
    ResultGate,
}

/// STUB (commit A): everything is unknown.
pub fn detect(path: &str, text: &str) -> &'static str {
    detect_with(path, text, None)
}

/// STUB (commit A): everything is unknown.
pub fn detect_with(_path: &str, _text: &str, _off: Option<Switch>) -> &'static str {
    UNKNOWN
}
