//! What a change of TypeScript facts reaches (docs/architecture.md §3, "Invalidation").

use super::extract::DEEP_AT;
use super::kind;
use crate::index::SymbolRow;
use crate::model::SymbolKey;
use std::collections::HashMap;

/// A symbol's signature and `super:` attributes with each byte offset (a name start in the same file) replaced by
/// `name(offset)`. Only the fields the extractor writes offsets into are read.
fn map_starts(
    kind: &str,
    signature: Option<&str>,
    attributes: &str,
    name: &mut dyn FnMut(u32) -> String,
) -> (Option<String>, String) {
    let mut list = |starts: &str| {
        let each = starts.split(',').map(|s| match s.parse() {
            Ok(at) if at != DEEP_AT => name(at),
            _ => s.to_string(),
        });
        each.collect::<Vec<_>>().join(",")
    };
    let signature = signature.map(|s| {
        let head = match kind {
            kind::EXPORT => &["local\t"][..],
            kind::IMPORT_ALIAS => &[""],
            kind::CLASS | kind::VARIABLE | kind::PARAMETER | kind::PROPERTY => {
                &["extends\t", "type\t", "new\t"]
            }
            _ => &[],
        };
        match head.iter().find_map(|h| Some((h, s.strip_prefix(h)?))) {
            Some((head, rest)) => match rest.split_once('\t') {
                Some((starts, chain)) => format!("{head}{}\t{chain}", list(starts)),
                None => format!("{head}{}", list(rest)),
            },
            None => s.to_string(),
        }
    });
    // `super:<meanings>/<starts>/<chain>` in the JSON array of attributes; no name holds a quote
    let attributes = attributes.split('"').map(|a| {
        a.strip_prefix("super:")
            .and_then(|s| s.split_once('/'))
            .and_then(|(ns, s)| Some((ns, s.split_once('/')?)))
            .map_or_else(
                || a.to_string(),
                |(ns, (starts, chain))| format!("super:{ns}/{}/{chain}", list(starts)),
            )
    });
    (signature, attributes.collect::<Vec<_>>().join("\""))
}

/// Whether a lexical lookup may find a symbol of this kind.
fn bindable(kind: &str) -> bool {
    !matches!(
        kind,
        kind::MODULE
            | kind::CONFIG
            | kind::EXPORT
            | kind::EXPORT_STAR
            | kind::REFERENCE
            | kind::AMBIENT_MODULE
            | kind::METHOD
            | kind::PROPERTY
    )
}

/// Replaces the offsets of one file's symbol rows by the declarations they point at: `<kind name ordinal/n>`, where
/// `n` counts the file's declarations of that name. An edit that only moves text leaves this alone; a lookup that
/// comes to bind another declaration, or one of a name that gains or loses a declaration, changes it.
pub(super) fn comparable(symbols: &mut [(u32, SymbolKey, SymbolRow)]) {
    let mut count: HashMap<&str, u32> = HashMap::new();
    for (_, _, row) in symbols.iter().filter(|s| bindable(&s.1.kind)) {
        *count.entry(&row.0).or_default() += 1;
    }
    let mut at: HashMap<u32, Vec<String>> = HashMap::new();
    for (start, key, row) in symbols.iter().filter(|s| bindable(&s.1.kind)) {
        at.entry(*start).or_default().push(format!(
            "{}/{}>",
            reference(key),
            count[row.0.as_str()]
        ));
    }
    let mut name = |a: u32| at.get(&a).map_or_else(|| a.to_string(), |d| d.join("+"));
    for (_, key, row) in symbols {
        (row.3, row.2) = map_starts(&key.kind, row.3.as_deref(), &row.2, &mut name);
    }
}

/// How [comparable] begins its name of a declaration.
fn reference(key: &SymbolKey) -> String {
    format!("<{} {} {}", key.kind, key.qualified_name, key.ordinal)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What rule 2 compares of the class `K` in a text.
    fn class_k(text: &str) -> (Option<String>, String) {
        let (symbols, _) = super::super::extract::extract("a.ts", text, false).unwrap();
        let mut ordinals: HashMap<(String, String), u32> = HashMap::new();
        let mut rows: Vec<(u32, SymbolKey, SymbolRow)> = symbols
            .into_iter()
            .map(|s| {
                let n = ordinals
                    .entry((s.kind.clone(), s.qualified_name.clone()))
                    .or_default();
                let key = SymbolKey {
                    path: "a.ts".into(),
                    kind: s.kind,
                    qualified_name: s.qualified_name,
                    ordinal: *n,
                };
                *n += 1;
                let attributes = serde_json::to_string(&s.attributes).unwrap();
                let row = (
                    s.name,
                    s.visibility,
                    attributes,
                    s.signature,
                    (None, None, None),
                );
                (s.name_span.start, key, row)
            })
            .collect();
        comparable(&mut rows);
        let k = rows.into_iter().find(|r| r.2.0 == "K").unwrap().2;
        (k.3, k.2)
    }

    #[test]
    fn a_moved_offset_compares_equal_and_a_rebound_name_does_not() {
        let text = "import { B } from './b';\nexport namespace N { export class K extends B {} }\n";
        assert_eq!(class_k(text), class_k(&format!("// moved\n{text}")));
        // the text of the use stays; `B` now names the inner declaration
        let rebound = text.replace("export class K", "class B {} export class K");
        assert_ne!(class_k(text), class_k(&rebound));
    }
}
