//! `Cargo.toml` facts for resolution: the library crate name tests, examples and binaries refer to, and the names of
//! dependencies (external crates).

use super::kind;
use crate::model::{Span, Symbol};

/// A line-based reading of the tables resolution needs: `[package]` `name` and `edition`, `[lib]` `name`, and the keys of
/// the dependency tables.
// shortcut: inline tables spanning lines and dotted keys (`package.name = ...`) are not read; use a TOML parser if a
// corpus needs them.
pub(super) fn extract(text: &str) -> Vec<Symbol> {
    let mut table = String::new();
    let mut package: Option<(String, Span)> = None;
    let mut lib: Option<(String, Span)> = None;
    let mut edition = String::from("2015");
    let mut deps = vec![];
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim();
        if body.starts_with('[') {
            table = body.trim_matches(['[', ']']).trim().to_string();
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
            let v = value.strip_prefix('"')?;
            let v = &v[..v.find('"')?];
            let at = start + line.find(value).unwrap_or(0) + 1;
            Some((v.to_string(), span(at, v.len())))
        };
        match (table.as_str(), key) {
            ("package", "name") => package = string(),
            ("package", "edition") => edition = string().map(|s| s.0).unwrap_or(edition),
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
}
