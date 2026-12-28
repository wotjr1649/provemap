//! Python on tree-sitter-python v0.25.0 (tier-1 adapter contract §2). Upstream `tags.scm` has exactly four patterns: a module-level
//! assignment to an identifier, a class, a function and a call whose function is an identifier or the last identifier of an
//! attribute. The adapter adds one pattern, for every assignment: at module level (in an `if`, `try`, `with` or loop block too) each
//! name it binds is a constant. The rules below say the scopes, those names and the receiver.

use super::{Rules, Spec, StaticQuery};
use crate::model::EdgeKind;
use tree_sitter::Node;

pub static SPEC: Spec = Spec {
    id: "python",
    extensions: &[".py", ".pyi", ".pyw"],
    language: || tree_sitter_python::LANGUAGE.into(),
    grammar_commit: "293fdc02038ee2bf0e2e206711b69c90ac0d413f",
    tags: tree_sitter_python::TAGS_QUERY,
    extra: Some("(assignment left: (_) @name) @definition.constant\n"),
    defs: &[
        ("definition.class", "class"),
        ("definition.function", "function"),
        ("definition.constant", "constant"),
    ],
    refs: &[(
        "reference.call",
        EdgeKind::Calls,
        &["function", "method", "class"],
    )],
    ignored: &[],
    decider: "py.name",
    rules: &PythonRules,
    extractor_version: 2,
    resolver_version: 1,
};

pub fn extractor() -> StaticQuery {
    StaticQuery::new(&SPEC)
}

/// The compiled `tags.scm` (a test reads its patterns and predicates).
pub fn query() -> tree_sitter::Query {
    SPEC.query()
}

struct PythonRules;

impl Rules for PythonRules {
    fn scope_name<'t>(&self, node: Node<'t>, text: &'t str) -> Option<&'t str> {
        if !matches!(node.kind(), "class_definition" | "function_definition") {
            return None;
        }
        let name = node.child_by_field_name("name")?;
        if name.has_error() || name.is_missing() {
            return None;
        }
        text.get(name.byte_range()).filter(|n| !n.is_empty())
    }

    /// An identifier, or the identifiers of a tuple or list target; an attribute or a subscript binds no name.
    fn bound<'t>(&self, name: Node<'t>) -> Vec<Node<'t>> {
        let mut names = vec![];
        let mut stack = vec![name];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "identifier" => names.push(node),
                "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" => {
                    let mut cursor = node.walk();
                    let parts: Vec<Node> = node.named_children(&mut cursor).collect();
                    stack.extend(parts.into_iter().rev());
                }
                _ => {}
            }
        }
        names
    }

    /// A function's names are locals and a class body's are attributes.
    fn holds_locals(&self, node: Node<'_>, _parent: Option<Node<'_>>) -> bool {
        matches!(node.kind(), "class_definition" | "function_definition")
    }

    /// A `def` directly in a class body is a method; blocks (`if`, `for`, `with`) are not Python scopes.
    fn symbol_kind(
        &self,
        default: &'static str,
        _item: Node<'_>,
        enclosing: Option<Node<'_>>,
    ) -> &'static str {
        match (default, enclosing.map(|n| n.kind())) {
            ("function", Some("class_definition")) => "method",
            _ => default,
        }
    }

    /// The receiver of `a.b.m()` is `a.b` when it is a dotted chain of identifiers; any other receiver has none.
    fn qualifier(&self, name: Node<'_>, parent: Option<Node<'_>>, text: &str) -> Option<String> {
        let parent = parent.filter(|p| p.kind() == "attribute")?;
        if parent.child_by_field_name("attribute")?.id() != name.id() {
            return None;
        }
        let mut parts: Vec<&str> = vec![];
        let mut node = parent.child_by_field_name("object")?;
        loop {
            match node.kind() {
                "identifier" => {
                    parts.push(text.get(node.byte_range())?);
                    break;
                }
                "attribute" => {
                    parts.push(text.get(node.child_by_field_name("attribute")?.byte_range())?);
                    node = node.child_by_field_name("object")?;
                }
                _ => return None,
            }
        }
        parts.reverse();
        Some(parts.join("."))
    }
}
