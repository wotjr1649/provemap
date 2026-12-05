//! The ambient modules that files the walk does not read may declare (architecture §7): tsc binds a bare specifier to
//! an ambient module of that name before the file the specifier resolves to, and a script declaration file in a
//! package the program loads, or a TypeScript file in an ignored directory or behind a link, may declare one.

use super::modules::declaration_file;
use crate::confine::Root;
use crate::discover::{maybe_dir, package_cache, refusal_of};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Bounds of one scan (architecture §10); past any of them its names are unknown.
const MAX_ENTRIES: usize = 1_000_000;
const MAX_FILES: usize = 200_000;
const MAX_BYTES: u64 = 1 << 30;
const MAX_FILE_BYTES: u64 = 32 << 20;
const MAX_TIME: Duration = Duration::from_secs(30);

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

/// The exact names of the ambient modules the files under `dir` declare (a superset of what tsc loads), or `None` when
/// they cannot all be read: a link or placeholder inside that [`linked`] does not clear, a name, file or text that
/// cannot be read, or a bound passed. Inside a `node_modules` only declaration files count (a package's other files
/// are not program files) and [`package_cache`] entries are skipped; elsewhere (an ignored directory or nested
/// repository) every TypeScript file counts, as tsc's default `include` takes it, and every JavaScript file, whose
/// names (and unknown, [`JS`] alone) are kept apart with the [`JS`] prefix. `.git` is skipped. `dir` may name a
/// single file; `base`: the root is itself a `node_modules` (an ancestor's, scanned with `dir` empty).
pub(super) fn scan(root: &Root, dir: &str, base: bool) -> Option<BTreeSet<String>> {
    let start = Instant::now();
    let (mut entries, mut files, mut bytes) = (0usize, 0usize, 0u64);
    let mut names = BTreeSet::new();
    let mut read = |rel: &str, name: &str, len: u64| -> Option<()> {
        let Some((kind, js)) = source(name) else {
            return Some(());
        };
        if (base || in_packages(rel)) && kind != Source::Declaration {
            return Some(());
        }
        files += 1;
        bytes += len;
        if files > MAX_FILES || bytes > MAX_BYTES {
            return None;
        }
        let lexed = (|| {
            let f = root.read_up_to(rel, MAX_FILE_BYTES).ok()?;
            if f.bytes.starts_with(&[0xFF, 0xFE]) || f.bytes.starts_with(&[0xFE, 0xFF]) {
                return None;
            }
            let text = String::from_utf8_lossy(&f.bytes);
            // a file without the words declares no ambient module, whatever else fails to lex in it
            if !text.contains("module") || (js && !text.contains("declare")) {
                return Some(vec![]);
            }
            ambient_names(&text, kind)
        })();
        match lexed {
            Some(n) if js => names.extend(n.into_iter().map(|n| format!("{JS}{n}"))),
            Some(n) => names.extend(n),
            None if js => {
                names.insert(JS.to_string());
            }
            None => return None,
        }
        Some(())
    };
    if !dir.is_empty() && !root.is_dir(dir).ok()? {
        let len = std::fs::symlink_metadata(root.path().join(dir)).ok()?.len();
        read(dir, dir.rsplit('/').next()?, len)?;
        return Some(names);
    }
    let mut stack = vec![dir.to_string()];
    while let Some(d) = stack.pop() {
        let top = match d.rsplit('/').next() {
            Some("") | None => base,
            Some(n) => n.eq_ignore_ascii_case("node_modules"),
        };
        for e in std::fs::read_dir(root.path().join(&d)).ok()? {
            let e = e.ok()?;
            entries += 1;
            if entries > MAX_ENTRIES || start.elapsed() > MAX_TIME {
                return None;
            }
            let name = e.file_name().into_string().ok()?;
            if (top && package_cache(&name)) || name.eq_ignore_ascii_case(".git") {
                continue;
            }
            let rel = if d.is_empty() {
                name.clone()
            } else {
                format!("{d}/{name}")
            };
            // the entry's own metadata from the listing: a link or placeholder is not followed
            let meta = e.metadata().ok()?;
            if refusal_of(&meta).is_some() {
                if !linked(root, &rel, base, maybe_dir(&meta)) {
                    return None;
                }
            } else if meta.is_dir() {
                stack.push(rel);
            } else {
                read(&rel, &name, meta.len())?;
            }
        }
    }
    Some(names)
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
        && !parts.iter().any(|p| p.eq_ignore_ascii_case(".git"))
        && (base || in_packages(rel) || !in_packages(&target))
        && source(name) == source(parts[parts.len() - 1])
}

/// The exact names of the ambient modules a declaration file declares at its top level (`declare module "x"`; a pattern
/// with `*` never wins over a resolved file), none for a module file (a top-level `import` or `export`; its
/// `declare module` augments a module instead), `None` when the text does not lex: an unterminated comment, string or
/// template, unbalanced braces, or a name with an escape. Strings, comments and templates are skipped; a declaration
/// file holds no regular expression literal.
pub(super) fn ambient_names(text: &str, kind: Source) -> Option<Vec<String>> {
    let b = text.as_bytes();
    let (mut i, mut depth) = (0usize, 0usize);
    // the depths at which a template's hole opened
    let mut holes: Vec<usize> = vec![];
    // the last two tokens
    let mut prev: [&[u8]; 2] = [b"", b""];
    let (mut names, mut module) = (vec![], false);
    while i < b.len() {
        let c = b[i];
        let token: &[u8] = match c {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = i + 2 + b[i + 2..].windows(2).position(|w| w == b"*/")? + 2;
                continue;
            }
            b'\'' | b'"' => {
                let start = i + 1;
                i += 1;
                loop {
                    match *b.get(i)? {
                        b'\\' => i += 2,
                        b'\n' => return None,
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
            c if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 => {
                let start = i;
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric()
                        || b[i] == b'_'
                        || b[i] == b'$'
                        || b[i] >= 0x80)
                {
                    i += 1;
                }
                let word = &b[start..i];
                if depth == 0 {
                    let next = b[i..].iter().find(|c| !c.is_ascii_whitespace());
                    // `import(…)` and `import.meta` do not make a module
                    module |= word == b"export"
                        || (word == b"import" && !matches!(next, Some(b'(' | b'.')));
                }
                word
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
    }
    if depth != 0 || !holes.is_empty() {
        return None;
    }
    Some(if module { vec![] } else { names })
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
