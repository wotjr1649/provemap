//! The ambient modules that files the walk does not read may declare (architecture §7): tsc binds a bare specifier to
//! an ambient module of that name before the file the specifier resolves to, and a script TypeScript file in a
//! package the program loads, or a TypeScript file in an ignored directory or behind a link, may declare one.

use super::modules::{bare, declaration_file, join_inside, outside_root_specifier};
use crate::confine::{ReadError, Root};
use crate::discover::{maybe_dir, package_cache, refusal_of};
use std::collections::BTreeSet;
use std::io;
use std::time::{Duration, Instant};

/// Bounds of one scan (architecture §10); past any of them its names are unknown.
pub(crate) const MAX_ENTRIES: usize = 1_000_000;
pub(crate) const MAX_FILES: usize = 200_000;
pub(crate) const MAX_BYTES: u64 = 1 << 30;
pub(crate) const MAX_FILE_BYTES: u64 = 32 << 20;
pub(crate) const MAX_TIME: Duration = Duration::from_secs(30);

/// How a scan reads a TypeScript file.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source {
    Declaration,
    Script,
    Jsx,
}

/// The prefix of a name a JavaScript file declares, which counts only where a config may set `allowJs`; alone, it
/// says such a file cannot be read or lexed.
pub(super) const JS: &str = "js:";

/// How a file is read, and whether it is a JavaScript file.
fn source(name: &str) -> Option<(Source, bool)> {
    let ends = |es: &[&str]| es.iter().any(|e| name.to_ascii_lowercase().ends_with(e));
    if declaration_file(name) {
        Some((Source::Declaration, false))
    } else if ends(&[".tsx", ".jsx"]) {
        Some((Source::Jsx, ends(&[".jsx"])))
    } else if ends(&[".ts", ".mts", ".cts", ".js", ".mjs", ".cjs"]) {
        Some((Source::Script, ends(&[".js", ".mjs", ".cjs"])))
    } else {
        None
    }
}

fn in_packages(rel: &str) -> bool {
    rel.split('/')
        .any(|c| c.eq_ignore_ascii_case("node_modules"))
}

pub(super) enum ScanError {
    Unknown,
    Io(io::Error),
}

impl From<io::Error> for ScanError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::NotFound {
            Self::Unknown
        } else {
            Self::Io(error)
        }
    }
}

impl From<ReadError> for ScanError {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Io(error) => error.into(),
            ReadError::Refused(_) => Self::Unknown,
        }
    }
}

/// The exact names of the ambient modules the files under `dir` declare (a superset of what tsc loads), or `None` when
/// they cannot all be read: a link or placeholder inside that [`linked`] does not clear, a name, file or text that
/// cannot be read, or a bound passed. Inside a `node_modules` every TypeScript file counts (resolution or a
/// reference may load it; JavaScript there does not, `maxNodeModuleJsDepth` being 0) and [`package_cache`] entries are
/// skipped; a file that names a path outside the root (a module specifier or reference) is unknown; elsewhere (an ignored directory or nested
/// repository) every TypeScript file counts, as tsc's default `include` takes it, and every JavaScript file, whose
/// names (and unknown, [`JS`] alone) are kept apart with the [`JS`] prefix. `.git` and the data directory (`.provemap`, any spelling) are skipped. `dir` may name a
/// single file; `base`: the root is itself a `node_modules` (an ancestor's, scanned with `dir` empty).
pub(super) fn scan(root: &Root, dir: &str, base: bool) -> Result<BTreeSet<String>, ScanError> {
    let start = Instant::now();
    let (mut entries, mut files, mut bytes) = (0usize, 0usize, 0u64);
    let mut names = BTreeSet::new();
    let mut read = |rel: &str, name: &str, len: u64| -> Result<(), ScanError> {
        let package = base || in_packages(rel);
        // a package's `package.json`, or a config a root config may extend, may point resolution out of the root
        if package && name.to_ascii_lowercase().ends_with(".json") {
            files += 1;
            bytes += len;
            if files > crate::settings::get().graph.typescript.ambient_max_files
                || bytes > crate::settings::get().graph.typescript.ambient_max_bytes
            {
                return Err(ScanError::Unknown);
            }
            let f = root.read_up_to(
                rel,
                crate::settings::get()
                    .graph
                    .typescript
                    .ambient_max_file_bytes,
            )?;
            // tsc decodes UTF-16, whose keys no byte search sees
            if f.bytes.starts_with(&[0xFF, 0xFE]) || f.bytes.starts_with(&[0xFE, 0xFF]) {
                return Err(ScanError::Unknown);
            }
            let text = String::from_utf8_lossy(&f.bytes);
            let manifest = name.eq_ignore_ascii_case("package.json");
            // tsc reads a config with its own parser, which takes unquoted and single-quoted names too
            let config = [
                "extends",
                "compilerOptions",
                "files",
                "include",
                "references",
            ];
            // an escape may spell a key
            if !manifest && !text.contains('\\') && !config.iter().any(|k| text.contains(k)) {
                return Ok(());
            }
            match super::modules::parse_jsonc(&text) {
                Some(j) if config_leaves(rel, &j) => return Err(ScanError::Unknown),
                Some(_) => return Ok(()),
                // tsc may read in part what this parser does not
                None => return Err(ScanError::Unknown),
            }
        }
        let Some((kind, js)) = source(name) else {
            return Ok(());
        };
        // in a package, every TypeScript file may be loaded (by an import or a reference); a JavaScript one is not
        // (`maxNodeModuleJsDepth` is 0 for tsc)
        if package && js {
            return Ok(());
        }
        files += 1;
        bytes += len;
        if files > crate::settings::get().graph.typescript.ambient_max_files
            || bytes > crate::settings::get().graph.typescript.ambient_max_bytes
        {
            return Err(ScanError::Unknown);
        }
        let file = match root
            .read_up_to(
                rel,
                crate::settings::get()
                    .graph
                    .typescript
                    .ambient_max_file_bytes,
            )
            .map_err(ScanError::from)
        {
            Ok(file) => Some(file),
            Err(ScanError::Unknown) => None,
            Err(error) => return Err(error),
        };
        let lexed = (|| {
            let f = file?;
            if f.bytes.starts_with(&[0xFF, 0xFE]) || f.bytes.starts_with(&[0xFE, 0xFF]) {
                return None;
            }
            let text = String::from_utf8_lossy(&f.bytes);
            // a file that loads one from outside the root (which no scan reads) may declare any module
            if names_outside(rel, &text) {
                return None;
            }
            // a file without the words (or a `\u` escape, which may spell them in an identifier) declares no ambient
            // module, whatever else fails to lex in it
            if !may_declare(&text) {
                return Some(vec![]);
            }
            ambient_names(&text, kind)
        })();
        // a bound checked per file too, so that one file cannot hold the scan past it
        if start.elapsed()
            > Duration::from_millis(
                crate::settings::get()
                    .graph
                    .typescript
                    .ambient_timeout_ms
                    .into(),
            )
        {
            return Err(ScanError::Unknown);
        }
        match lexed {
            Some(n) if js => names.extend(n.into_iter().map(|n| format!("{JS}{n}"))),
            Some(n) => names.extend(n),
            None if js => {
                names.insert(JS.to_string());
            }
            None => return Err(ScanError::Unknown),
        }
        Ok(())
    };
    if !dir.is_empty() && !root.is_dir(dir)? {
        let len = std::fs::symlink_metadata(root.path().join(dir))?.len();
        read(dir, dir.rsplit('/').next().unwrap_or(dir), len)?;
        return Ok(names);
    }
    let mut stack = vec![dir.to_string()];
    while let Some(d) = stack.pop() {
        let top = match d.rsplit('/').next() {
            Some("") | None => base,
            Some(n) => n.eq_ignore_ascii_case("node_modules"),
        };
        for e in std::fs::read_dir(root.path().join(&d))? {
            let e = e?;
            entries += 1;
            if entries > crate::settings::get().graph.typescript.ambient_max_entries
                || start.elapsed()
                    > Duration::from_millis(
                        crate::settings::get()
                            .graph
                            .typescript
                            .ambient_timeout_ms
                            .into(),
                    )
            {
                return Err(ScanError::Unknown);
            }
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| ScanError::Unknown)?;
            if (top && package_cache(&name))
                || name.eq_ignore_ascii_case(".git")
                || crate::data_name::is_data_component(&name)
            {
                continue;
            }
            let rel = if d.is_empty() {
                name.clone()
            } else {
                format!("{d}/{name}")
            };
            // the entry's own metadata from the listing: a link or placeholder is not followed
            let meta = e.metadata()?;
            if refusal_of(&meta).is_some() {
                if !linked(root, &rel, base, maybe_dir(&meta)) {
                    return Err(ScanError::Unknown);
                }
            } else if meta.is_dir() {
                stack.push(rel);
            } else {
                read(&rel, &name, meta.len())?;
            }
        }
    }
    Ok(names)
}

/// Whether a link or placeholder hides nothing the walk and the scans do not read: it names no TypeScript file and
/// is not a directory, or it points inside the same root (read from its own reparse data, not followed) to an entry
/// that is read there by rules that read at least as much (outside a `node_modules`, unless the link is inside one
/// too; of the same kind of file name; not under `.git` or a [`package_cache`] entry). A placeholder, or a link out
/// of the root, hides what it holds.
pub(super) fn linked(root: &Root, rel: &str, base: bool, maybe_dir: bool) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if !maybe_dir && source(name).is_none() {
        return true;
    }
    let Some(target) = root.link_target(rel) else {
        return false;
    };
    let parts: Vec<&str> = target.split('/').collect();
    let cache = (base && package_cache(parts[0]))
        || parts
            .windows(2)
            .any(|w| w[0].eq_ignore_ascii_case("node_modules") && package_cache(w[1]));
    !cache
        && !parts
            .iter()
            .any(|p| p.eq_ignore_ascii_case(".git") || crate::data_name::is_data_component(p))
        && (base || in_packages(rel) || !in_packages(&target))
        && source(name) == source(parts[parts.len() - 1])
}

/// What a file is to tsc, as far as its ambient modules go.
#[derive(Debug, PartialEq)]
pub(super) enum Lexed {
    /// An external module (tsc's `isAnExternalModuleIndicatorNode`): its `declare module` augments a module.
    Module,
    /// A script, with the exact names of the ambient modules it declares at its top level (`declare module "x"`; a
    /// pattern with `*` never wins over a resolved file).
    Script(Vec<String>),
}

/// Reads a file as tsc decides script against module and finds its ambient modules, or `None` when anything is not
/// clearly one of the forms modelled. A module is a file with a top-level `export` other than `export as namespace`,
/// or an `import` other than `import(…)`, `import.meta` and an alias `import a = N.b`, each at a clear statement
/// start (the file's start, after `;` or `}`, or after a line break that follows a name, string, `)` or `]`); the
/// word after `.` is a property. `None`: such a word elsewhere, a comment inside the tokens that decide it, an
/// unterminated comment, string or template, unbalanced braces, a name with an escape, a `\` outside a string,
/// template or comment (an escaped keyword), or a byte there that is neither printable ASCII nor a space, tab, CR or LF
/// (other whitespace tsc accepts, such as NBSP or a form feed, is not modelled). Strings, comments and templates are
/// skipped; a declaration file holds no regular expression literal. A module is told as soon as it is seen.
pub(super) fn lex(text: &str, kind: Source) -> Option<Lexed> {
    let b = text.strip_prefix('\u{FEFF}').unwrap_or(text).as_bytes();
    let (mut i, mut depth) = (0usize, 0usize);
    // the depths at which a template's hole opened
    let mut holes: Vec<usize> = vec![];
    // the last two tokens, and whether a line break came after the last one
    let mut prev: [&[u8]; 2] = [b"", b""];
    let mut nl = false;
    let mut names = vec![];
    while i < b.len() {
        let c = b[i];
        let token: &[u8] = match c {
            b' ' | b'\t' | b'\r' | b'\n' => {
                nl |= c != b' ' && c != b'\t';
                i += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                // a CR ends the comment too; U+2028 and U+2029 (which also would) are not modelled
                while i < b.len() && b[i] != b'\n' && b[i] != b'\r' {
                    if b[i..].starts_with("\u{2028}".as_bytes())
                        || b[i..].starts_with("\u{2029}".as_bytes())
                    {
                        return None;
                    }
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = i + 2 + b[i + 2..].windows(2).position(|w| w == b"*/")? + 2;
                nl |= b[i..end].iter().any(|c| matches!(c, b'\r' | b'\n'));
                i = end;
                continue;
            }
            b'\'' | b'"' => {
                let start = i + 1;
                i += 1;
                loop {
                    match *b.get(i)? {
                        b'\\' => i += 2,
                        b'\n' | b'\r' => return None,
                        q if q == c => break,
                        _ => i += 1,
                    }
                }
                let literal = &b[start..i];
                i += 1;
                if depth == 0 && prev[1] == b"module" {
                    if literal.contains(&b'\\') {
                        return None;
                    }
                    if !literal.contains(&b'*') {
                        names.push(String::from_utf8_lossy(literal).into_owned());
                    }
                }
                b"\""
            }
            b'`' => {
                i = template(b, i + 1, &mut holes, &mut depth)?;
                b"`"
            }
            b'{' => {
                depth += 1;
                i += 1;
                b"{"
            }
            b'}' => {
                depth = depth.checked_sub(1)?;
                i += 1;
                if holes.last() == Some(&depth) {
                    holes.pop();
                    i = template(b, i, &mut holes, &mut depth)?;
                }
                b"}"
            }
            c if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' => {
                let start = i;
                i = ident_end(b, i);
                let word = &b[start..i];
                if depth == 0 && (word == b"export" || word == b"import") && prev[1] != b"." {
                    let indicates = if word == b"export" {
                        export_indicates(b, i)?
                    } else {
                        import_indicates(b, i)?
                    };
                    let last = prev[1];
                    let after_name = last.first().is_some_and(|c| {
                        c.is_ascii_alphanumeric()
                            || matches!(c, b'_' | b'$' | b'"' | b')' | b']' | b'`' | b'>' | b'!')
                    });
                    let start =
                        last.is_empty() || last == b";" || last == b"}" || (nl && after_name);
                    if indicates && !start {
                        return None;
                    }
                    if indicates {
                        return Some(Lexed::Module);
                    }
                }
                word
            }
            // an escaped keyword, or whitespace and identifier characters tsc reads that this lexer does not
            c if c == b'\\' || c >= 0x7F || (c < 0x20 && !matches!(c, b'\t' | b'\r' | b'\n')) => {
                return None;
            }
            // outside a declaration file a `/` may start a regular expression and a `<` JSX text, either of which
            // may hold a quote: such a file is not lexed
            b'/' if kind != Source::Declaration => return None,
            b'<' if kind == Source::Jsx => return None,
            _ => {
                i += 1;
                &b[i - 1..i]
            }
        };
        prev = [prev[1], token];
        nl = false;
    }
    if depth != 0 || !holes.is_empty() {
        return None;
    }
    Some(Lexed::Script(names))
}

/// The names [`lex`] finds: none for a module.
pub(super) fn ambient_names(text: &str, kind: Source) -> Option<Vec<String>> {
    Some(match lex(text, kind)? {
        Lexed::Module => vec![],
        Lexed::Script(names) => names,
    })
}

/// The `/// <reference path|types="…">` directives in a text as tsc 7.0.2 reads them (`extractPragmas`: `///`, blanks,
/// `<reference`, then attributes with names in any case, blanks around `=` and a quoted value; `no-default-lib="true"`
/// makes it nothing, `types` comes before `lib`, which loads nothing of the root's, and `lib` before `path`), after
/// any `///` (tsc reads only the file's leading comments: a superset).
pub(super) fn references(text: &str) -> Vec<(&'static str, String)> {
    let mut out = vec![];
    // each line once, so a long line of `///` stays linear
    for full in text.split(['\n', '\r']) {
        for (at, _) in full.match_indices("///") {
            let line = &full[at..];
            let b = line.as_bytes();
            let blanks = |mut p: usize| {
                while p < b.len() && (b[p] == b' ' || b[p] == b'\t') {
                    p += 1;
                }
                p
            };
            let name = |p: usize| {
                let p = p.min(b.len());
                let e = p + b[p..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphabetic() || **c == b'-')
                    .count();
                (line[p..e].to_ascii_lowercase(), e)
            };
            let mut p = blanks(3);
            if b.get(p) != Some(&b'<') {
                continue;
            }
            let (tag, e) = name(p + 1);
            if tag != "reference" {
                continue;
            }
            p = e;
            let mut args = std::collections::HashMap::new();
            loop {
                p = blanks(p);
                if line[p..].starts_with("/>") {
                    break;
                }
                let (arg, e) = name(p);
                if arg.is_empty() {
                    break;
                }
                p = blanks(e);
                if b.get(p) != Some(&b'=') {
                    break;
                }
                p = blanks(p + 1);
                let Some(&q) = b.get(p).filter(|q| matches!(q, b'\'' | b'"')) else {
                    break;
                };
                // ends at the next quote of its kind, which a later directive would open: linear
                let Some(len) = line[p + 1..].find(q as char) else {
                    break;
                };
                args.insert(arg, line[p + 1..p + 1 + len].to_string());
                p += len + 2;
            }
            if args.get("no-default-lib").is_some_and(|v| v == "true") {
                continue;
            }
            if let Some(v) = args.remove("types") {
                out.push(("types", v));
            } else if !args.contains_key("lib")
                && let Some(v) = args.remove("path")
            {
                out.push(("path", v));
            }
        }
    }
    out
}

/// The sorted byte offsets of some needles in a text, collected once on first use, and the first at or after a
/// position by binary search: linear whatever order the positions come in, and no slicing at a char boundary.
struct Positions<'a> {
    hay: &'a [u8],
    needles: &'a [&'a [u8]],
    list: Option<Vec<u32>>,
}

impl<'a> Positions<'a> {
    fn new(hay: &'a [u8], needles: &'a [&'a [u8]]) -> Self {
        Positions {
            hay,
            needles,
            list: None,
        }
    }

    fn at(&mut self, p: usize) -> Option<usize> {
        let (hay, needles) = (self.hay, self.needles);
        let list = self.list.get_or_insert_with(|| {
            // a text is at most 32 MiB
            (0..hay.len())
                .filter(|&i| needles.iter().any(|n| hay[i..].starts_with(n)))
                .map(|i| i as u32)
                .collect()
        });
        list.get(list.partition_point(|&x| (x as usize) < p))
            .map(|&x| x as usize)
    }
}

/// What ends a line comment for tsc: LF, CR, U+2028 and U+2029.
const LINE_ENDS: [&[u8]; 4] = [b"\n", b"\r", "\u{2028}".as_bytes(), "\u{2029}".as_bytes()];

/// The length of the whitespace or line break tsc 7.0.2 reads at `p` (`IsWhiteSpaceSingleLine`, `IsLineBreak`):
/// space, tab, VT, FF, CR, LF, U+0085, NBSP, U+1680, U+2000 to U+200B, U+2028, U+2029, U+202F, U+205F, U+3000 and
/// U+FEFF.
fn space(b: &[u8], p: usize) -> Option<usize> {
    let c = *b.get(p)?;
    if c < 0x80 {
        return matches!(c, b' ' | b'\t' | 0x0B | 0x0C | b'\n' | b'\r').then_some(1);
    }
    let n = match c {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    };
    let ch = std::str::from_utf8(b.get(p..p + n)?).ok()?.chars().next()?;
    matches!(
        ch,
        '\u{85}' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200B}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
    .then_some(n)
}

/// From `p`, past what tsc skips between tokens ([`space`], comments: a line comment ending at any of
/// [`LINE_ENDS`], an unterminated block comment at the end, and the first `*` after a line break, which tsc skips at
/// the start of a line in a JSDoc type and which is skipped anywhere here, a superset) and, when `paren`, one `(`: the
/// position of the next byte.
fn skip(
    b: &[u8],
    mut p: usize,
    ends: &mut Positions,
    close: &mut Positions,
    mut paren: bool,
) -> usize {
    let mut line = false;
    loop {
        match b.get(p) {
            Some(b'*') if line => (p, line) = (p + 1, false),
            Some(b'/') if b.get(p + 1) == Some(&b'/') => p = ends.at(p).unwrap_or(b.len()),
            Some(b'/') if b.get(p + 1) == Some(&b'*') => {
                p = close.at(p + 2).map_or(b.len(), |x| x + 2)
            }
            Some(b'(') if paren => (p, paren) = (p + 1, false),
            _ => match space(b, p) {
                Some(n) => {
                    line |= LINE_ENDS.iter().any(|e| b[p..].starts_with(e));
                    p += n
                }
                None => return p,
            },
        }
    }
}

/// Whether a byte after a keyword starts an escape, which may spell anything: what follows cannot be told. (Another
/// byte that [`space`] does not take is an identifier character, so the word is no keyword, or a character tsc
/// rejects, after which tsc 7.0.2 reads no specifier.)
fn unmodelled(c: u8) -> bool {
    c == b'\\'
}

/// Whether a text may declare an ambient module, so that it needs lexing: it has a `\u` escape (which may spell the
/// keyword), or a `module` that, past what tsc skips ([`skip`]), comes before a quote or a backslash. `module.exports`
/// and `module: 1` name none.
pub(super) fn may_declare(text: &str) -> bool {
    if text.contains("\\u") {
        return true;
    }
    let b = text.as_bytes();
    let (mut ends, mut close) = (Positions::new(b, &LINE_ENDS), Positions::new(b, &[b"*/"]));
    text.match_indices("module").any(|(at, _)| {
        let p = skip(b, at + "module".len(), &mut ends, &mut close, false);
        b.get(p)
            .is_some_and(|c| matches!(c, b'\'' | b'"') || unmodelled(*c))
    })
}

/// Whether a text may hold a module specifier that leaves the root, as raw text that cannot miss one: a `..`, a
/// backslash (an escape may spell anything), or a quote before `/`, a drive letter or `file:`.
fn may_leave(b: &[u8]) -> bool {
    b.windows(2).any(|w| w == b".." || w[0] == b'\\')
        || b.last() == Some(&b'\\')
        || b.windows(3).any(|w| {
            matches!(w[0], b'\'' | b'"' | b'`')
                && (w[1] == b'/' || (w[1].is_ascii_alphabetic() && w[2] == b':'))
        })
        || b.windows(6)
            .any(|w| matches!(w[0], b'\'' | b'"' | b'`') && w[1..].eq_ignore_ascii_case(b"file:"))
}

/// The module specifiers a text may name: the string after `from`, `module` (an augmentation resolves its name),
/// `import` or `import(`, or `require(`, past what [`skip`] passes, wherever the word stands, cut at its quote or a
/// line break (also at U+2028 or U+2029, both kept); and `<source>/jsx-runtime` for each `@jsxImportSource <source>`
/// (tsc's pragma, in any case). A superset. `None` when one cannot be told, in a text that [`may_leave`] (elsewhere
/// nothing it hides can leave the root): an escape after a word or in a specifier, or, after `import` or `require`,
/// any token but those tsc 7.0.2 was shown to read no specifier after: `import` before `,`, `;`, `-`, `=`, `!`, `?`,
/// `:`, `)`, `|`, `/` (no comment), `.meta` or `.` and no name, or an identifier, `{` or `*` (a clause whose specifier follows
/// `from`); `require` before an identifier, `.` and a name (`.resolve`, `.call`, `.main`), `<`, `!`, `)`, `-`, `:`,
/// `=`, `,` or `/`; either before a character tsc rejects (TS1127) or the end. So `import<…>(…)`,
/// `import.defer(…)` and `require?.(…)`, which tsc reads, are unknown.
pub(super) fn specifiers(text: &str) -> Option<Vec<String>> {
    let b = text.as_bytes();
    let gated = may_leave(b);
    let ident = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$');
    let (mut ends, mut close) = (Positions::new(b, &LINE_ENDS), Positions::new(b, &[b"*/"]));
    let mut out = vec![];
    for word in ["from", "import", "require", "module"] {
        for (at, _) in text.match_indices(word) {
            let e = at + word.len();
            if at.checked_sub(1).is_some_and(|i| ident(&b[i])) || b.get(e).is_some_and(ident) {
                continue;
            }
            let mut p = skip(b, e, &mut ends, &mut close, false);
            // the word after `.`, past what tsc skips; empty when none starts there
            let mut member = || {
                let m = skip(b, p + 1, &mut ends, &mut close, false);
                &b[m..ident_end(b, m)]
            };
            // after `import` and `require`, no specifier only after the tokens tsc 7.0.2 was shown to read none after
            // (or a character it rejects, or one in an identifier); any other token cannot be told
            let unclear = match (word, b.get(p).copied()) {
                (_, Some(c)) if unmodelled(c) => true,
                ("import" | "require", Some(b'(')) => {
                    p = skip(b, p + 1, &mut ends, &mut close, false);
                    false
                }
                (_, None | Some(b'\'' | b'"' | b'`')) | ("from" | "module", _) => false,
                (_, Some(c)) if !(0x20..0x7F).contains(&c) => false,
                // `import.meta`, or no name (TS1003); `import.defer(…)` is read
                ("import", Some(b'.')) => !matches!(member(), b"" | b"meta"),
                // `require.resolve`, `.call`, `.main` or any member
                ("require", Some(b'.')) => member().is_empty(),
                (_, Some(c)) if c.is_ascii_alphabetic() || matches!(c, b'_' | b'$') => false,
                ("import", Some(c)) => !matches!(
                    c,
                    b'{' | b'*'
                        | b','
                        | b';'
                        | b'-'
                        | b'='
                        | b'!'
                        | b'?'
                        | b':'
                        | b')'
                        | b'|'
                        | b'/'
                ),
                (_, Some(c)) => !matches!(c, b'<' | b'!' | b')' | b'-' | b':' | b'=' | b',' | b'/'),
            };
            if unclear {
                if gated {
                    return None;
                }
                continue;
            }
            let Some(&q) = b.get(p) else { continue };
            if !matches!(q, b'\'' | b'"' | b'`') {
                continue;
            }
            // what one string scans, the next does not (it ends at the next quote of its kind)
            // a template may span lines
            let len = b[p + 1..]
                .iter()
                .position(|c| *c == q || (q != b'`' && matches!(c, b'\n' | b'\r')))
                .unwrap_or(b.len() - p - 1);
            let s = &b[p + 1..p + 1 + len];
            if s.contains(&b'\\') {
                if gated {
                    return None;
                }
                continue;
            }
            let cut = s
                .windows(3)
                .position(|w| w == "\u{2028}".as_bytes() || w == "\u{2029}".as_bytes());
            if let Some(c) = cut {
                out.push(String::from_utf8_lossy(&s[..c]).into_owned());
            }
            out.push(String::from_utf8_lossy(s).into_owned());
        }
    }
    for (at, _) in text.match_indices('@') {
        let name = b"jsximportsource";
        if !b[at + 1..]
            .get(..name.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let mut p = at + 1 + name.len();
        while matches!(b.get(p), Some(b' ' | b'\t')) {
            p += 1;
        }
        let len = b[p..]
            .iter()
            .position(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
            .unwrap_or(b.len() - p);
        let source = &b[p..p + len];
        let source = source.strip_suffix(b"*/").unwrap_or(source);
        out.push(format!("{}/jsx-runtime", String::from_utf8_lossy(source)));
    }
    Some(out)
}

/// Whether a name written in the file `rel` may load a file outside the root, for every name tsc resolves (a module
/// specifier, a `types` reference or `compilerOptions.types` entry, a `jsxImportSource`, an `extends`): an absolute
/// or drive path or `file:` URL, a relative one that leaves, or a bare one with a `..` segment, which tsc joins to a
/// `node_modules` (or `node_modules/@types`) and normalises; a `path` (a `/// <reference path>`, a config's `files`)
/// is relative even without `./`.
pub(super) fn leaves(rel: &str, spec: &str, path: bool) -> bool {
    let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
    let spec = spec.replace('\\', "/");
    // a bare specifier is joined to a `node_modules` and normalised (without `exports`), so `..` may leave the root
    let up = || spec.split('/').any(|c| c == "..");
    outside_root_specifier(&spec)
        || if path || !bare(&spec) {
            join_inside(dir, &spec).is_none()
        } else {
            up()
        }
}

/// Whether a file names something outside the root by a specifier or reference, or cannot be told.
fn names_outside(rel: &str, text: &str) -> bool {
    specifiers(text).is_none_or(|s| s.iter().any(|s| leaves(rel, s, false)))
        || references(text).iter().any(|(attr, v)| match *attr {
            "path" => leaves(rel, v, true),
            _ => leaves_anywhere(v),
        })
}

/// [`leaves`] for a name tsc resolves from a base it does not fix (a `types` name, joined to each `typeRoots` entry
/// or the directory of the config a program opens with; a `jsxImportSource`, from each JSX file): checked from the
/// root, which leaves whenever a base at or below it would.
pub(super) fn leaves_anywhere(name: &str) -> bool {
    leaves("", name, false)
}

/// Whether a config at `rel` names a path that leaves the root: for a `package.json`, a string under the fields
/// resolution reads (`types`, `typings`, `main`, `exports`, `imports`, `typesVersions`; its `files` are npm's);
/// for another config, a `files`, `include`, `references` path or `compilerOptions` `typeRoots`, `paths` (from its
/// own directory and from `baseUrl`), `baseUrl` or `rootDirs` entry; or an `extends`, `types` or `jsxImportSource`
/// name (see [`leaves`]).
pub(super) fn config_leaves(rel: &str, j: &serde_json::Value) -> bool {
    use serde_json::Value;
    // every string under a value (an `exports` or `paths` map)
    fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
            Value::Object(o) => o.values().for_each(|v| strings(v, out)),
            _ => {}
        }
    }
    let all = |vs: &[&'_ Value]| {
        let mut out = vec![];
        vs.iter().for_each(|v| strings(v, &mut out));
        out.into_iter()
            .map(|s| s.replace('\\', "/"))
            .collect::<Vec<_>>()
    };
    let out = |file: &str, v: &str| leaves(file, v, true);
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    if name == "package.json" {
        let fields = [
            "types",
            "typings",
            "main",
            "exports",
            "imports",
            "typesVersions",
        ];
        return all(&fields.map(|f| &j[f])).iter().any(|v| out(rel, v));
    }
    let o = &j["compilerOptions"];
    let refs: Vec<&Value> = j["references"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| &r["path"])
        .collect();
    let paths = all(&[&o["paths"]]);
    let from_base = o["baseUrl"].as_str().map(|b| {
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        join_inside(dir, &b.replace('\\', "/")).map(|d| format!("{d}/_"))
    });
    all(&[
        &j["files"],
        &j["include"],
        &o["typeRoots"],
        &o["baseUrl"],
        &o["rootDirs"],
    ])
    .iter()
    .chain(&paths)
    .chain(&all(&refs))
    .any(|v| out(rel, v))
        || all(&[&j["extends"]]).iter().any(|v| leaves(rel, v, false))
        || all(&[&o["types"]]).iter().any(|v| leaves_anywhere(v))
        || o["jsxImportSource"]
            .as_str()
            .is_some_and(|s| leaves_anywhere(&format!("{s}/jsx-runtime")))
        || match from_base {
            Some(Some(base)) => paths.iter().any(|v| out(&base, v)),
            Some(None) => true,
            None => false,
        }
}

fn ident_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
        i += 1;
    }
    i
}

/// The next identifier after `i`, past ASCII whitespace, and the index after it; `None` when a comment comes first
/// (the next token cannot be told cheaply).
fn next_word(b: &[u8], i: usize) -> Option<(&[u8], usize)> {
    let s = i + b[i..]
        .iter()
        .take_while(|c| c.is_ascii_whitespace())
        .count();
    if b.get(s) == Some(&b'/') {
        return None;
    }
    let e = ident_end(b, s);
    Some((&b[s..e], e))
}

/// The byte after ASCII whitespace from `i`.
fn next_byte(b: &[u8], i: usize) -> Option<u8> {
    b[i..].iter().find(|x| !x.is_ascii_whitespace()).copied()
}

/// After `export`: whether the statement makes a module, which `export as namespace` (a UMD global) does not.
fn export_indicates(b: &[u8], i: usize) -> Option<bool> {
    let (w, e) = next_word(b, i)?;
    Some(w != b"as" || next_word(b, e)?.0 != b"namespace")
}

/// After `import`: whether the statement makes a module: an import declaration or `import x = require(…)` does;
/// `import(…)`, `import.meta` and an alias `import a = N.b` do not.
fn import_indicates(b: &[u8], i: usize) -> Option<bool> {
    if matches!(next_byte(b, i), Some(b'(' | b'.')) {
        return Some(false);
    }
    let (w, mut e) = next_word(b, i)?;
    if w == b"type" && next_byte(b, e) != Some(b'=') {
        let (w, e2) = next_word(b, e)?;
        if w.is_empty() {
            return Some(true); // `import type { … }`
        }
        e = e2;
    } else if w.is_empty() {
        return Some(true); // `import { … }`, `import * as`, `import "x"`
    }
    if next_byte(b, e) != Some(b'=') {
        return Some(true);
    }
    let eq = e + b[e..].iter().position(|c| *c == b'=')? + 1;
    let (r, e) = next_word(b, eq)?;
    Some(r == b"require" && next_byte(b, e) == Some(b'('))
}

/// Scans a template literal from `i` (after its backtick, or after the `}` that closes a hole): the index after
/// its closing backtick, or after the ${ that opens a hole (its depth pushed on `holes`).
fn template(b: &[u8], mut i: usize, holes: &mut Vec<usize>, depth: &mut usize) -> Option<usize> {
    loop {
        match *b.get(i)? {
            b'\\' => i += 2,
            b'`' => return Some(i + 1),
            b'$' if b.get(i + 1) == Some(&b'{') => {
                holes.push(*depth);
                *depth += 1;
                return Some(i + 2);
            }
            _ => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Source, ambient_names};

    #[test]
    fn only_a_module_before_a_string_needs_lexing() {
        use super::may_declare;
        for t in [
            "module 'x' {}",
            "declare module\n  \"x\" {}",
            "module /* c */ 'x' {}",
            "module // c\r'x' {}",
            "module // c\u{2028}'x' {}",
            "module\u{A0}'x' {}",
            "mod\\u0075le 'x' {}",
        ] {
            assert!(may_declare(t), "{t:?}");
        }
        for t in [
            "module.exports = 1 / 2;",
            "const o = { module: 'x' };",
            "module /* 'x' */.a",
            "/module/",
        ] {
            assert!(!may_declare(t), "{t:?}");
        }
    }

    #[test]
    fn positions_answer_the_first_needle_at_or_after_any_position() {
        let hay = "a*/bb/*é*/c*/".as_bytes();
        let mut close = super::Positions::new(hay, &[b"*/"]);
        for p in [2, 0, 1, 4, 13, 3, 7, 8, 9, 0, 12, 5] {
            let want = (p..hay.len()).find(|&i| hay[i..].starts_with(b"*/"));
            assert_eq!(close.at(p), want, "{p}");
        }
    }

    #[test]
    fn script_files_declare_exact_ambient_module_names() {
        let names = |t| ambient_names(t, Source::Declaration);
        assert_eq!(
            names("declare module 'x' { export function f(): 1; }\ndeclare module \"y\";\n"),
            Some(vec!["x".to_string(), "y".to_string()])
        );
        // patterns, nested declarations, comments, strings and templates
        assert_eq!(
            names(
                "declare module 'x*';\n// declare module 'a'\n/* declare module 'b' */\ndeclare const s: 'declare module \"c\"';\ntype T = `${'{'}declare module 'd'`;\ndeclare namespace N { module 'e' {} }\n"
            ),
            Some(vec![])
        );
        // a module file augments
        assert_eq!(names("export {};\ndeclare module 'x' {}\n"), Some(vec![]));
        assert_eq!(names("import 'z';\ndeclare module 'x' {}\n"), Some(vec![]));
        // a type import does not make a module
        assert_eq!(
            names("declare module 'x' { const a: import('y').T; }\n"),
            Some(vec!["x".to_string()])
        );
        // what does not lex is unknown
        for t in [
            "/* open",
            "declare module 'x",
            "{",
            "}",
            "`${",
            "declare module 'a\\x62' {}",
        ] {
            assert_eq!(names(t), None, "{t}");
        }
        // tsc's external-module indicator: `export as namespace` and an alias import leave a script (review 10)
        let x = Some(vec!["x".to_string()]);
        for t in [
            "export as namespace Foo;\ndeclare module 'x' {}\n",
            "declare namespace N { const b: number; }\nimport a = N.b;\ndeclare module 'x' {}\n",
            "import type t = N.b;\ndeclare module 'x' {}\n",
            "declare const m: typeof import('y');\ndeclare module 'x' {}\n",
        ] {
            assert_eq!(names(t), x, "{t}");
        }
        for t in [
            "import a = require('y');\ndeclare module 'x' {}\n",
            "import type a = require('y');\ndeclare module 'x' {}\n",
            "import type { T } from 'y';\ndeclare module 'x' {}\n",
            "import * as y from 'y';\ndeclare module 'x' {}\n",
            "import 'y';\ndeclare module 'x' {}\n",
            "export = y;\ndeclare module 'x' {}\n",
            "export import a = N.b;\ndeclare module 'x' {}\n",
            "export declare const c: 1;\ndeclare module 'x' {}\n",
        ] {
            assert_eq!(names(t), Some(vec![]), "{t}");
        }
        // what a comment hides between the tokens, other whitespace, escapes and lone CRs (review 10)
        for t in [
            "import /* c */ a = N.b;\ndeclare module 'x' {}\n",
            "export /* c */ as namespace F;\ndeclare module 'x' {}\n",
            "declare module\u{A0}'x' {}\n",
            "declare module\u{C}'x' {}\n",
            "declare mod\\u0075le 'x' {}\n",
            "// c\u{2028}declare module 'x' {}\n",
            "declare module 'x\r' {}\n",
        ] {
            assert_eq!(names(t), None, "{t:?}");
        }
        assert_eq!(names("\u{FEFF}// \u{e9}\ndeclare module 'x' {}\n"), x);
        assert_eq!(names("// a\rdeclare module 'x' {}\n"), x);
        // outside a declaration file, what may be a regular expression or JSX text is unknown
        let ts = "declare module 'x' {}\n";
        assert_eq!(
            ambient_names(ts, Source::Script),
            Some(vec!["x".to_string()])
        );
        assert_eq!(ambient_names(ts, Source::Jsx), Some(vec!["x".to_string()]));
        assert_eq!(
            ambient_names("const r = /'/;\ndeclare module 'x' {}\n", Source::Script),
            None
        );
        assert_eq!(
            ambient_names(
                "const e = <p>it's</p>;\ndeclare module 'x' {}\n",
                Source::Jsx
            ),
            None
        );
    }
}
