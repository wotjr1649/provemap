//! `Cargo.toml` facts for resolution: the library crate name tests, examples and binaries refer to, and the names of
//! dependencies (external crates).

use super::kind;
use crate::model::{Span, Symbol};

/// A line-based reading of the tables resolution needs: `[package]` `name` and `edition`, `[lib]` `name`, the keys of
/// the dependency tables, and `[workspace.package]` `edition`. An edition is `workspace` when inherited and `?` when
/// written in a way this reader does not follow.
// shortcut: inline tables spanning lines and dotted keys (`package.name = ...`) are not read; use a TOML parser if a
// corpus needs them.
pub(super) fn extract(text: &str) -> Vec<Symbol> {
    let mut table = String::new();
    let mut package: Option<(String, Span)> = None;
    let mut lib: Option<(String, Span)> = None;
    let mut edition = String::from("2015");
    let mut workspace: Option<(Option<String>, Span)> = None;
    let mut deps = vec![];
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim();
        if body.starts_with('[') {
            table = body.trim_matches(['[', ']']).trim().to_string();
            if (table == "workspace" || table.starts_with("workspace.")) && workspace.is_none() {
                workspace = Some((None, span(start, line.trim_end().len())));
            }
            // [dependencies.foo]
            if let Some(name) = dep_table(&table).and_then(|t| t.strip_prefix('.')) {
                let at = start + line.find(name).unwrap_or(0);
                deps.push((name.trim_matches('"').to_string(), span(at, name.len())));
            }
            continue;
        }
        let Some((key, value)) = body.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let key_at = start + line.find(key).unwrap_or(0);
        let string = || {
            let quote = value.chars().next().filter(|q| matches!(q, '"' | '\''))?;
            let v = &value[1..];
            let v = &v[..v.find(quote)?];
            let at = start + line.find(value).unwrap_or(0) + 1;
            Some((v.to_string(), span(at, v.len())))
        };
        let inherited = || value.replace(' ', "").contains("workspace=true");
        match (table.as_str(), key) {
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
            (t, k) if dep_table(t) == Some("") => {
                deps.push((k.trim_matches('"').to_string(), span(key_at, k.len())))
            }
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

/// For a dependency table header, what follows its name: `""` for `dependencies`, `".foo"` for `dependencies.foo`.
fn dep_table(table: &str) -> Option<&str> {
    // [dependencies], [dev-dependencies.foo], [target.'cfg(windows)'.dependencies]
    ["dev-dependencies", "build-dependencies", "dependencies"]
        .iter()
        .find_map(|d| {
            let pos = table.rfind(d)?;
            let rest = &table[pos + d.len()..];
            ((pos == 0 || table[..pos].ends_with('.'))
                && (rest.is_empty() || rest.starts_with('.')))
            .then_some(rest)
        })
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
