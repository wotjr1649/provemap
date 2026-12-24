//! `Cargo.toml` facts for resolution: the library crate name tests, examples and binaries refer to, and the names of
//! dependencies (external crates).

use super::kind;
use crate::model::{Span, Symbol};
use std::collections::HashSet;

/// A line-based reading of the tables resolution needs: `[package]` `name` and `edition`, `[lib]` `name`, the names in
/// the dependency tables, and `[workspace.package]` `edition`. An edition is `workspace` when inherited and `?` when
/// written in a way this reader does not follow. A dependency is named by the segment after its table, whether a header
/// or a dotted key writes it.
// shortcut: inline tables spanning lines and dotted `package.name` or `lib.name` are not read; use a TOML parser if a
// corpus needs them.
pub(super) fn extract(text: &str) -> Vec<Symbol> {
    let mut table = String::new();
    // the segments of the table the lines are in, each with its offset in the file
    let mut header: Vec<(&str, usize)> = vec![];
    let mut package: Option<(String, Span)> = None;
    let mut lib: Option<(String, Span)> = None;
    let mut edition = String::from("2015");
    let mut workspace: Option<(Option<String>, Span)> = None;
    let mut deps = vec![];
    // a table may write one dependency in several lines
    let mut named = HashSet::new();
    let mut dependency = |path: &[(&str, usize)]| {
        let Some(at) = dependency_name(path) else {
            return;
        };
        let table: Vec<&str> = path[..=at].iter().map(|s| s.0).collect();
        let (name, offset) = path[at];
        if named.insert(table.join("\0")) {
            deps.push((name.to_string(), span(offset, name.len())));
        }
    };
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim();
        let body_at = start + (line.len() - line.trim_start().len());
        if body.starts_with('[') {
            let inner = body.trim_start_matches('[');
            (header, _) = segments(inner, body_at + body.len() - inner.len());
            table = joined(&header);
            if (table == "workspace" || table.starts_with("workspace.")) && workspace.is_none() {
                workspace = Some((None, span(start, line.trim_end().len())));
            }
            dependency(&header);
            continue;
        }
        let (keys, rest) = segments(body, body_at);
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        if keys.is_empty() {
            continue;
        }
        dependency(&[header.as_slice(), &keys].concat());
        let key = joined(&keys);
        let value = value.trim();
        let string = || {
            let quote = value.chars().next().filter(|q| matches!(q, '"' | '\''))?;
            let v = &value[1..];
            let v = &v[..v.find(quote)?];
            let at = start + line.find(value).unwrap_or(0) + 1;
            Some((v.to_string(), span(at, v.len())))
        };
        let inherited = || value.replace(' ', "").contains("workspace=true");
        match (table.as_str(), key.as_str()) {
            ("package", "name") => package = string(),
            ("package", "edition") => {
                edition = match string() {
                    Some((e, _)) => e,
                    None if inherited() => "workspace".into(),
                    None => "?".into(),
                }
            }
            ("package", "edition.workspace") if value == "true" => edition = "workspace".into(),
            ("package", k) | ("", k) if k.replace("package.", "").starts_with("edition") => {
                edition = "?".into()
            }
            ("workspace.package", "edition") => {
                if let Some(w) = &mut workspace {
                    w.0 = string().map(|s| s.0);
                }
            }
            ("lib", "name") => lib = string(),
            _ => {}
        }
    }
    let mut out = vec![];
    if let Some((name, at)) = lib.or(package) {
        let name = name.replace('-', "_");
        out.push(Symbol {
            kind: kind::PACKAGE.into(),
            name: name.clone(),
            qualified_name: name,
            name_span: at,
            item_span: at,
            signature: Some(edition),
            visibility: None,
            attributes: vec![],
            parent: None,
        });
    }
    if let Some((edition, at)) = workspace {
        out.push(Symbol {
            kind: kind::WORKSPACE.into(),
            name: "workspace".into(),
            qualified_name: "workspace".into(),
            name_span: at,
            item_span: at,
            signature: edition,
            visibility: None,
            attributes: vec![],
            parent: None,
        });
    }
    for (name, at) in deps {
        let name = name.replace('-', "_");
        out.push(Symbol {
            kind: kind::DEPENDENCY.into(),
            name: name.clone(),
            qualified_name: name,
            name_span: at,
            item_span: at,
            signature: None,
            visibility: None,
            attributes: vec![],
            parent: None,
        });
    }
    out
}

/// The segments of the TOML key that `s` (at offset `at` of the file) begins with, each without its quotes, and what
/// follows the key.
// shortcut: escapes in a quoted segment are not decoded; no package name holds one
fn segments(s: &str, at: usize) -> (Vec<(&str, usize)>, &str) {
    // every rest is a suffix of s
    let offset = |rest: &str| at + s.len() - rest.len();
    let mut out = vec![];
    let mut rest = s.trim_start();
    loop {
        let (segment, start, after) = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => match closing(&rest[1..], quote) {
                Some(end) => (&rest[1..=end], offset(rest) + 1, &rest[end + 2..]),
                None => break,
            },
            _ => {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
                    .unwrap_or(rest.len());
                if end == 0 {
                    break;
                }
                (&rest[..end], offset(rest), &rest[end..])
            }
        };
        out.push((segment, start));
        rest = after.trim_start();
        let Some(next) = rest.strip_prefix('.') else {
            break;
        };
        rest = next.trim_start();
    }
    (out, rest)
}

/// Where the string that `s` continues is closed. In a basic string a backslash takes the next character with it, so an
/// escaped quote closes nothing; a literal string has no escapes.
fn closing(s: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    s.char_indices()
        .find(|&(_, c)| {
            let closes = !escaped && c == quote;
            escaped = !escaped && c == '\\' && quote == '"';
            closes
        })
        .map(|(i, _)| i)
}

fn joined(segments: &[(&str, usize)]) -> String {
    segments.iter().map(|s| s.0).collect::<Vec<_>>().join(".")
}

/// Which segment of a key's full path names a dependency: the one after `dependencies`, `dev-dependencies` or
/// `build-dependencies`, at the top, under `workspace` or under `target.<platform>`.
fn dependency_name(path: &[(&str, usize)]) -> Option<usize> {
    let table = match path.first()?.0 {
        "workspace" => 1,
        "target" => 2,
        _ => 0,
    };
    let dependencies = matches!(
        path.get(table)?.0,
        "dependencies" | "dev-dependencies" | "build-dependencies"
    );
    (dependencies && path.len() > table + 1).then_some(table + 1)
}

fn span(at: usize, len: usize) -> Span {
    Span {
        start: at as u32,
        end: (at + len) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_and_dependency_names_are_symbols() {
        let text = "[package]\nname = \"my-crate\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1\"\n\n[dev-dependencies.rand-core]\nversion = \"1\"\n[target.'cfg(windows)'.dependencies]\nwinapi = \"0.3\"\n[features]\nstd = []\n";
        let s = extract(text);
        let names: Vec<(&str, &str)> = s
            .iter()
            .map(|s| (s.kind.as_str(), s.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("package", "my_crate"),
                ("dependency", "serde"),
                ("dependency", "rand_core"),
                ("dependency", "winapi")
            ]
        );
        let p = &s[0];
        assert_eq!(
            &text[p.name_span.start as usize..p.name_span.end as usize],
            "my-crate"
        );
        assert_eq!(p.signature.as_deref(), Some("2021"));
        let lib = extract("[package]\nname = \"a\"\n[lib]\nname = \"b\"\n");
        assert_eq!(lib[0].name, "b");
    }

    /// `x.workspace = true` is dependency `x`, as `x = { workspace = true }` is, however the key is written.
    #[test]
    fn a_dotted_key_names_the_dependency_before_its_dot() {
        let text = "dependencies.h = \"1\"\n[package]\nname = \"a\"\n[dependencies]\nb-c.workspace = true\nd.path = \"../d\"\nd.features = [\n  \"x=y\",\n]\n\"e\".version = \"1\"\nf . version = \"1\"\n[dependencies.'g']\nversion = \"1\"\n[target.'cfg(target_os = \"linux\")'.dependencies]\ni.version = \"1\"\n[dev-dependencies] # tests\nj = { workspace = true }\n[workspace.dependencies]\nk.version = \"1\"\n";
        let s = extract(text);
        let names: Vec<&str> = s
            .iter()
            .filter(|s| s.kind == kind::DEPENDENCY)
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["h", "b_c", "d", "e", "f", "g", "i", "j", "k"]);
        for s in s.iter().filter(|s| s.kind == kind::DEPENDENCY) {
            let at = &text[s.name_span.start as usize..s.name_span.end as usize];
            assert_eq!(at.replace('-', "_"), s.name);
        }
    }

    /// The ways TOML 1.0 lets a dependency table and a key in it be written, with LF and with CRLF.
    #[test]
    fn every_form_of_a_dependency_table_names_its_dependency() {
        // each text declares the dependency `a` and no other
        let forms = [
            "[dependencies]\na = \"1\"\n",
            "[dev-dependencies]\na = \"1\"\n",
            "[build-dependencies]\na = \"1\"\n",
            "[workspace.dependencies]\na = \"1\"\n",
            "[target.x86_64-pc-windows-msvc.dependencies]\na = \"1\"\n",
            "[target.'cfg(windows)'.dependencies]\na = \"1\"\n",
            "[target.\"cfg(windows)\".dev-dependencies]\na = \"1\"\n",
            // a basic string: a backslash takes the next character with it
            r#"[target."cfg(target_os = \"windows\")".dependencies]
a = "1"
"#,
            r#"[target."cfg(target_os = \"windows\")".dependencies.a]
version = "1"
"#,
            r#"[target."x\\".dependencies]
a = "1"
"#,
            r#"[target."x\\\"".dependencies]
a = "1"
"#,
            r#"target."cfg(x = \"y\")".dependencies.a = "1"
"#,
            // a literal string: it does not
            r#"[target.'x\'.dependencies]
a = "1"
"#,
            "[target.'thumbv8m.main-none-eabi'.dependencies]\na = \"1\"\n",
            "[target.'cfg(feature = \"]\")'.dependencies]\na = \"1\"\n",
            "[target.'cfg(feature = \"#\")'.dependencies] # ]. \"b\"\na = \"1\"\n",
            "[target.\"cfg(feature = 'x.dependencies')\".dependencies]\na = \"1\"\n",
            "[ target . 'cfg(unix)' . dependencies ]\na = \"1\"\n",
            "[\tdependencies\t]\n\ta\t=\t\"1\"\n",
            "[dependencies . a]\nversion = \"1\"\n",
            "[dependencies.\"a\"]\nversion = \"1\"\n",
            "[dependencies.'a']\nversion = \"1\"\nfeatures = [\"f\"]\n",
            "[\"dependencies\"]\na = \"1\"\n",
            "[dependencies]\n\"a\" = \"1\"\n",
            "[dependencies]\n'a' = \"1\"\n",
            "[dependencies]\na . workspace = true\n",
            "[dependencies]\n\"a\".path = \"../a\"\n",
            "dependencies.a = \"1\"\n",
            "[workspace]\ndependencies.a = \"1\"\n",
            "[target.'cfg(unix)']\ndependencies.a = \"1\"\n",
            "[dependencies]\na = { version = \"1\", features = [\"x=y\"] }\n",
            "[dependencies]\na = { version = \"1\", features = [\n    \"x\",\n] }\n",
            "[dependencies] # tests\n# b = \"1\"\na = \"1\" # c = \"2\"\n",
        ];
        for form in forms {
            for text in [form.to_string(), form.replace('\n', "\r\n")] {
                let names: Vec<String> = extract(&text)
                    .into_iter()
                    .filter(|s| s.kind == kind::DEPENDENCY)
                    .map(|s| s.name)
                    .collect();
                assert_eq!(names, ["a"], "{text:?}");
            }
        }
    }

    /// PR #10 review 1, finding 4: editions inherited from the workspace or single-quoted, and unreadable ones.
    #[test]
    fn editions_are_read_or_marked_unknown() {
        let edition = |text: &str| extract(text)[0].signature.clone();
        assert_eq!(
            edition("[package]\nname = 'a'\nedition = '2021'\n").as_deref(),
            Some("2021")
        );
        assert_eq!(
            edition("[package]\nname = \"a\"\n").as_deref(),
            Some("2015")
        );
        for inherited in ["edition.workspace = true", "edition = { workspace = true }"] {
            let text = format!("[package]\nname = \"a\"\n{inherited}\n");
            assert_eq!(edition(&text).as_deref(), Some("workspace"), "{inherited}");
        }
        assert_eq!(
            edition("package.edition = \"2021\"\n[package]\nname = \"a\"\n").as_deref(),
            Some("?")
        );
        let ws =
            extract("[workspace]\nmembers = [\"m\"]\n[workspace.package]\nedition = \"2024\"\n");
        assert_eq!(
            (ws[0].kind.as_str(), ws[0].signature.as_deref()),
            ("workspace", Some("2024"))
        );
    }
}
