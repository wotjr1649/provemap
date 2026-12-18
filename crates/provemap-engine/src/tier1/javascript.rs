//! JavaScript on the owner fork of tree-sitter-javascript v6.1.0 (tier-1 adapter contract §3, row `javascript`). Upstream `tags.scm` has eleven
//! patterns: a method (not `constructor`), a class, a named function, a function or arrow bound by a `const`/`let` or `var` declarator, an
//! assignment or an object pair, a call of an identifier (not `require`), a member call (the `@reference` capture is its argument list), a
//! construction and an `export` of an assignment (a constant). The adapter adds no pattern; the rules below say which nodes are scopes, what a
//! construction names and the receiver of a member call. The partition also stores the two side inputs the TypeScript resolver reads
//! from JavaScript files (`ambient_module`, `reference`), made by the TypeScript module's own functions.

use super::{Rules, Spec, StaticQuery};
use crate::model::{EdgeKind, Symbol};
use tree_sitter::Node;

pub static SPEC: Spec = Spec {
    id: "javascript",
    extensions: &[".js", ".jsx", ".mjs", ".cjs"],
    language: || tree_sitter_javascript::LANGUAGE.into(),
    grammar_commit: "63a6eb56334b0f7a9045426e49986db1708a21b6",
    tags: tree_sitter_javascript::TAGS_QUERY,
    extra: None,
    defs: &[
        ("definition.method", "method"),
        ("definition.class", "class"),
        ("definition.function", "function"),
        ("definition.constant", "constant"),
    ],
    refs: &[
        ("reference.call", EdgeKind::Calls, &["function", "method"]),
        ("reference.class", EdgeKind::TypeRef, &["class", "function"]),
    ],
    // the doc comment the pinned patterns capture beside a definition
    ignored: &["doc"],
    decider: "js.name",
    rules: &JavaScriptRules,
    extractor_version: 1,
    resolver_version: 1,
};

pub fn extractor() -> StaticQuery {
    StaticQuery::new(&SPEC)
}

/// The compiled `tags.scm` (a test reads its patterns and predicates).
pub fn query() -> tree_sitter::Query {
    SPEC.query()
}

struct JavaScriptRules;

/// The value of a function-valued binding the pinned patterns capture (an arrow or a function expression).
fn function_valued(node: Option<Node<'_>>) -> bool {
    node.is_some_and(|n| matches!(n.kind(), "arrow_function" | "function_expression"))
}

fn intact(n: Node<'_>) -> bool {
    !(n.has_error() || n.is_error() || n.is_missing())
}

impl Rules for JavaScriptRules {
    /// A class, a function, a method (a constructor too: an ERROR in its body marks it alone), and a binding of an arrow or function
    /// expression by a declarator, an object pair or an assignment, named as the pinned patterns name them.
    fn scope_name<'t>(&self, node: Node<'t>, text: &'t str) -> Option<&'t str> {
        let name = match node.kind() {
            "class_declaration"
            | "class"
            | "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function" => node
                .child_by_field_name("name")
                .filter(|n| n.kind() == "identifier"),
            "method_definition" => node.child_by_field_name("name").filter(|n| {
                matches!(
                    n.kind(),
                    "property_identifier" | "private_property_identifier"
                )
            }),
            "variable_declarator" => function_valued(node.child_by_field_name("value"))
                .then(|| node.child_by_field_name("name"))
                .flatten()
                .filter(|n| n.kind() == "identifier"),
            "pair" => function_valued(node.child_by_field_name("value"))
                .then(|| node.child_by_field_name("key"))
                .flatten()
                .filter(|n| n.kind() == "property_identifier"),
            "assignment_expression" => function_valued(node.child_by_field_name("right"))
                .then(|| node.child_by_field_name("left"))
                .flatten()
                .and_then(|l| match l.kind() {
                    "identifier" => Some(l),
                    "member_expression" => l
                        .child_by_field_name("property")
                        .filter(|p| p.kind() == "property_identifier"),
                    _ => None,
                }),
            _ => None,
        }?;
        if !intact(name) {
            return None;
        }
        text.get(name.byte_range()).filter(|n| !n.is_empty())
    }

    fn symbol_kind(
        &self,
        default: &'static str,
        _item: Node<'_>,
        _enclosing: Option<Node<'_>>,
    ) -> &'static str {
        default
    }

    /// A construction names the last identifier of its constructor (`new a.B()` names `B`); a constructor that is any other expression
    /// gives no fact (the calls inside it are sites of their own).
    fn name<'t>(
        &self,
        name: Node<'t>,
        def: bool,
        parent: Option<Node<'t>>,
        text: &'t str,
    ) -> Option<&'t str> {
        let node = if !def && parent.is_some_and(|p| p.kind() == "new_expression") {
            match name.kind() {
                "identifier" => name,
                "member_expression" => name
                    .child_by_field_name("property")
                    .filter(|p| p.kind() == "property_identifier")?,
                _ => return None,
            }
        } else {
            name
        };
        text.get(node.byte_range())
    }

    /// The receiver of `a.b.m()` or of `new a.b.M()` is `a.b` when it is a chain of identifiers and properties (or `this`, `super`); any
    /// other object has none.
    fn qualifier(&self, name: Node<'_>, parent: Option<Node<'_>>, text: &str) -> Option<String> {
        let member = match name.kind() {
            "member_expression" => name,
            _ => {
                let p = parent.filter(|p| p.kind() == "member_expression")?;
                if p.child_by_field_name("property")?.id() != name.id() {
                    return None;
                }
                p
            }
        };
        let mut parts: Vec<&str> = vec![];
        let mut node = member.child_by_field_name("object")?;
        loop {
            match node.kind() {
                "identifier" | "this" | "super" => {
                    parts.push(text.get(node.byte_range())?);
                    break;
                }
                "member_expression" => {
                    let p = node.child_by_field_name("property")?;
                    if p.kind() != "property_identifier" {
                        return None;
                    }
                    parts.push(text.get(p.byte_range())?);
                    node = node.child_by_field_name("object")?;
                }
                _ => return None,
            }
        }
        parts.reverse();
        Some(parts.join("."))
    }

    /// Only the four extensions the TypeScript extractor read them from before the transition (a `.es6` file never had them).
    fn side_symbols(&self, path: &str, text: &str) -> Vec<Symbol> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if !SPEC.extensions.iter().any(|e| name.ends_with(e)) {
            return vec![];
        }
        let mut symbols = crate::typescript::javascript_symbols(path, text);
        symbols.extend(crate::typescript::reference_symbols(path, text, true));
        symbols
    }
}
