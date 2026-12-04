//! The kind table for oracle edges, `eval/kinds.toml` (spec, "Oracle contract"): whether a site is covered, and its
//! kind. The rule semantics are in the file's header.

use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use tree_sitter::{Node, Tree};

#[derive(Deserialize)]
pub struct Table {
    pub rust: Lang,
    // shortcut: [typescript] and [tsql] are not read until P4 and P5 add their goldens
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lang {
    sites: Vec<String>,
    default: String,
    #[serde(default)]
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    kind: String,
    site: Option<Vec<String>>,
    #[serde(default)]
    path: Vec<String>,
    has_field: Option<String>,
    within: Option<String>,
    #[serde(default)]
    method_call: bool,
}

/// The kind of a covered site.
#[derive(Debug, PartialEq)]
pub struct Kind<'a> {
    pub kind: &'a str,
    pub method_call: bool,
}

pub fn load(path: &Path) -> Result<Table> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(toml::from_str(&text)?)
}

impl Lang {
    /// Whether a node type is a covered site type.
    pub fn is_site(&self, kind: &str) -> bool {
        self.sites.iter().any(|s| s == kind)
    }

    /// The kind of the site at `start..end`, or `None` when the deepest named node with exactly that span is not
    /// covered.
    pub fn classify(&self, tree: &Tree, start: usize, end: usize) -> Option<Kind<'_>> {
        let node = tree
            .root_node()
            .named_descendant_for_byte_range(start, end)?;
        if node.start_byte() != start || node.end_byte() != end || !self.is_site(node.kind()) {
            return None;
        }
        Some(match self.rules.iter().find(|r| r.matches(node)) {
            Some(r) => Kind {
                kind: &r.kind,
                method_call: r.method_call,
            },
            None => Kind {
                kind: &self.default,
                method_call: false,
            },
        })
    }
}

impl Rule {
    fn matches(&self, node: Node) -> bool {
        if let Some(types) = &self.site
            && !types.iter().any(|t| t == node.kind())
        {
            return false;
        }
        let mut cur = node;
        for step in &self.path {
            let (ty, field) = match step.split_once('.') {
                Some((t, f)) => (t, Some(f)),
                None => (step.as_str(), None),
            };
            let Some(parent) = cur.parent() else {
                return false;
            };
            if parent.kind() != ty {
                return false;
            }
            if let Some(f) = field {
                let mut c = parent.walk();
                if !parent
                    .children_by_field_name(f, &mut c)
                    .any(|ch| ch.id() == cur.id())
                {
                    return false;
                }
            }
            cur = parent;
        }
        if let Some(f) = &self.has_field
            && cur.child_by_field_name(f).is_none()
        {
            return false;
        }
        if let Some(w) = &self.within {
            let mut a = node.parent();
            while let Some(p) = a {
                if p.kind() == w {
                    return true;
                }
                a = p.parent();
            }
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_sites_get_the_kinds_of_the_table() {
        let table =
            load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/kinds.toml")).unwrap();
        let src = "use a::b as c;\nimpl T for S { fn f(&self) { g(); m::h(); self.k(); let y: Y = s.n; S { n }; } }\n";
        let mut p = tree_sitter::Parser::new();
        p.set_language(&tree_sitter_rust::LANGUAGE.into()).unwrap();
        let tree = p.parse(src, None).unwrap();
        // the needle inside the first match of its context
        let at = |ctx: &str, needle: &str| {
            let s = src.find(ctx).unwrap() + ctx.find(needle).unwrap();
            table.rust.classify(&tree, s, s + needle.len())
        };
        let k = |kind, method_call| Some(Kind { kind, method_call });
        assert_eq!(at("a::b", "b"), k("imports", false));
        assert_eq!(at("as c", "c"), k("imports", false));
        assert_eq!(at("impl T", "T"), k("implements", false));
        assert_eq!(at("for S", "S"), k("type_ref", false));
        assert_eq!(at("g()", "g"), k("calls", false));
        assert_eq!(at("m::h", "h"), k("calls", false));
        assert_eq!(at("m::h", "m"), k("references", false));
        assert_eq!(at(".k()", "k"), k("calls", true));
        assert_eq!(at(": Y", "Y"), k("type_ref", false));
        assert_eq!(at("s.n", "n"), k("references", false)); // field access
        assert_eq!(at("{ n }", "n"), k("references", false)); // shorthand field
        assert_eq!(at("self.k", "self"), None); // `self` is not a covered node type
        assert_eq!(table.rust.classify(&tree, 0, 3), None); // a keyword span
    }
}
