//! The kind table for oracle edges, `eval/kinds.toml` (spec, "Oracle contract"): whether a site is covered, and its
//! kind. The rule semantics are in the file's header.

use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use tree_sitter::{Node, Tree};

#[derive(Deserialize)]
pub struct Table {
    pub rust: Lang,
    pub typescript: Lang,
    // shortcut: [tsql] is not read until P5 adds its goldens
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

    #[test]
    fn typescript_sites_get_the_kinds_of_the_table() {
        let table =
            load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/kinds.toml")).unwrap();
        let src = "import { ia as ib } from \"m\";\nimport X = N.Y;\nexport { ea as eb } from \"m\";\nexport { loc };\n\
            class A extends Base implements I1, n1.I2, I3<T1>, n2.I4<T2> { #p() {} q() { this.#p(); } }\n\
            class B extends n3.Base2 {}\n\
            interface K extends L1, n4.L2, L3<T3>, n5.L4<T4> {}\n\
            f(); o.g(); new C1(); new n6.C2(); let v: Z = w.u; ({ s });\n";
        let mut p = tree_sitter::Parser::new();
        p.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            .unwrap();
        let tree = p.parse(src, None).unwrap();
        let at = |ctx: &str, needle: &str| {
            let s = src.find(ctx).unwrap() + ctx.find(needle).unwrap();
            table.typescript.classify(&tree, s, s + needle.len())
        };
        let k = |kind| {
            Some(Kind {
                kind,
                method_call: false,
            })
        };
        assert_eq!(at("ia as", "ia"), k("imports"));
        assert_eq!(at("as ib", "ib"), k("imports"));
        assert_eq!(at("X = N.Y", "X"), k("imports"));
        assert_eq!(at("N.Y", "Y"), k("imports"));
        assert_eq!(at("ea as", "ea"), k("imports"));
        assert_eq!(at("as eb", "eb"), k("references")); // only the exported name is an import
        assert_eq!(at("{ loc }", "loc"), k("references")); // no source
        assert_eq!(at("implements I1", "I1"), k("implements"));
        assert_eq!(at("n1.I2", "I2"), k("implements"));
        assert_eq!(at("n1.I2", "n1"), k("references"));
        assert_eq!(at("I3<T1>", "I3"), k("implements"));
        assert_eq!(at("I3<T1>", "T1"), k("type_ref"));
        assert_eq!(at("n2.I4", "I4"), k("implements"));
        assert_eq!(at("extends Base", "Base"), k("extends"));
        assert_eq!(at("n3.Base2", "Base2"), k("extends"));
        assert_eq!(at("n3.Base2", "n3"), k("references"));
        assert_eq!(at("extends L1", "L1"), k("extends"));
        assert_eq!(at("n4.L2", "L2"), k("extends"));
        assert_eq!(at("L3<T3>", "L3"), k("extends"));
        assert_eq!(at("L3<T3>", "T3"), k("type_ref"));
        assert_eq!(at("n5.L4", "L4"), k("extends"));
        assert_eq!(at("f()", "f"), k("calls"));
        assert_eq!(at("o.g()", "g"), k("calls"));
        assert_eq!(at("o.g()", "o"), k("references"));
        assert_eq!(at("this.#p()", "#p"), k("calls"));
        assert_eq!(at("new C1", "C1"), k("calls"));
        assert_eq!(at("n6.C2", "C2"), k("calls"));
        assert_eq!(at(": Z", "Z"), k("type_ref"));
        assert_eq!(at("w.u", "u"), k("references"));
        assert_eq!(at("{ s }", "s"), k("references")); // shorthand property
        assert_eq!(at("this.#p", "this"), None); // `this` is not a covered node type
        // the TSX grammar shares the table
        let mut p = tree_sitter::Parser::new();
        p.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let jsx = "<D e={h()} />;\n";
        let tree = p.parse(jsx, None).unwrap();
        assert_eq!(table.typescript.classify(&tree, 1, 2), k("references"));
        assert_eq!(table.typescript.classify(&tree, 6, 7), k("calls"));
    }
}
