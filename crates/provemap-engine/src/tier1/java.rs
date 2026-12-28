//! Java on the owner fork of tree-sitter-java v3.1.0 (tier-1 adapter contract §3, row `java`). Upstream `tags.scm` has seven patterns:
//! a class, a method, a method invocation (the `@reference` capture is its argument list), an interface, the types of a `type_list`
//! (`implements`, an interface's `extends`), the type of an object creation and a superclass. The adapter adds two patterns, for an
//! `enum` and a `record`; the rules below say the package and nesting, the receiver and which edge kind a `reference.class` is.

use super::{Rules, Spec, StaticQuery};
use crate::model::EdgeKind;
use tree_sitter::Node;

pub static SPEC: Spec = Spec {
    id: "java",
    extensions: &[".java", ".jav", ".jsh"],
    language: || tree_sitter_java::LANGUAGE.into(),
    grammar_commit: "e4705f1491030829f80bd0792acbe31a2e0d0c2f",
    tags: tree_sitter_java::TAGS_QUERY,
    extra: Some(
        "(enum_declaration name: (identifier) @name) @definition.enum\n(record_declaration name: (identifier) @name) @definition.record\n",
    ),
    defs: &[
        ("definition.class", "class"),
        ("definition.method", "method"),
        ("definition.interface", "interface"),
        ("definition.enum", "enum"),
        ("definition.record", "record"),
    ],
    refs: &[
        ("reference.call", EdgeKind::Calls, &["method"]),
        (
            "reference.implementation",
            EdgeKind::Implements,
            &["interface"],
        ),
        // a construction (the first row, the default) and a superclass (picked by the rules) share one capture; a record can be
        // made and not extended, an enum neither
        ("reference.class", EdgeKind::TypeRef, &["class", "record"]),
        ("reference.class", EdgeKind::Extends, &["class"]),
    ],
    ignored: &[],
    decider: "java.name",
    rules: &JavaRules,
    extractor_version: 2,
    resolver_version: 2,
};

pub fn extractor() -> StaticQuery {
    StaticQuery::new(&SPEC)
}

/// The compiled `tags.scm` (a test reads its patterns and predicates).
pub fn query() -> tree_sitter::Query {
    SPEC.query()
}

/// The declarations whose names qualify what lies inside them; methods and constructors are scopes too, so that an ERROR in one body
/// marks the sites of that body only (and a local class is named under its method).
const SCOPES: &[&str] = &[
    "class_declaration",
    "interface_declaration",
    "enum_declaration",
    "record_declaration",
    "annotation_type_declaration",
    "method_declaration",
    "constructor_declaration",
];

struct JavaRules;

impl Rules for JavaRules {
    fn scope_name<'t>(&self, node: Node<'t>, text: &'t str) -> Option<&'t str> {
        if !SCOPES.contains(&node.kind()) {
            return None;
        }
        let name = node.child_by_field_name("name")?;
        if name.has_error() || name.is_missing() {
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

    /// Every local declaration of Java is in a block, a constructor body or a switch block: those of methods,
    /// constructors, initializers and lambdas.
    fn holds_locals(&self, node: Node<'_>, _parent: Option<Node<'_>>) -> bool {
        matches!(node.kind(), "block" | "constructor_body" | "switch_block")
    }

    /// The package, when the file has an intact package declaration.
    fn prefix(&self, root: Node<'_>, text: &str) -> Option<String> {
        let mut cursor = root.walk();
        let decl = root
            .named_children(&mut cursor)
            .find(|n| n.kind() == "package_declaration")?;
        if decl.has_error() || decl.is_missing() {
            return None;
        }
        let mut cursor = decl.walk();
        let name = decl
            .named_children(&mut cursor)
            .find(|n| matches!(n.kind(), "scoped_identifier" | "identifier"))?;
        let package: String = text
            .get(name.byte_range())?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        (!package.is_empty()).then_some(package)
    }

    /// A `permits` list is a `type_list` as well, so the pinned `implements` pattern matches it; its names are no implemented interfaces.
    fn name<'t>(
        &self,
        name: Node<'t>,
        def: bool,
        parent: Option<Node<'t>>,
        text: &'t str,
    ) -> Option<&'t str> {
        if !def
            && let Some(list) = parent.filter(|p| p.kind() == "type_list")
            && list.parent().is_some_and(|p| p.kind() == "permits")
        {
            return None;
        }
        text.get(name.byte_range())
    }

    /// The superclass of a class is an `extends` site; the type of a construction is a `type_ref`.
    fn ref_edge(
        &self,
        suffix: &str,
        _name: Node<'_>,
        parent: Option<Node<'_>>,
    ) -> Option<EdgeKind> {
        (suffix == "reference.class" && parent.is_some_and(|p| p.kind() == "superclass"))
            .then_some(EdgeKind::Extends)
    }

    /// The receiver of `a.b.m()` is `a.b` when it is a chain of identifiers and fields (or `this`, `super`); any other object has none.
    fn qualifier(&self, name: Node<'_>, parent: Option<Node<'_>>, text: &str) -> Option<String> {
        let parent = parent.filter(|p| p.kind() == "method_invocation")?;
        if parent.child_by_field_name("name")?.id() != name.id() {
            return None;
        }
        let mut parts: Vec<&str> = vec![];
        let mut node = parent.child_by_field_name("object")?;
        loop {
            match node.kind() {
                "identifier" | "this" | "super" => {
                    parts.push(text.get(node.byte_range())?);
                    break;
                }
                "field_access" => {
                    parts.push(text.get(node.child_by_field_name("field")?.byte_range())?);
                    node = node.child_by_field_name("object")?;
                }
                _ => return None,
            }
        }
        parts.reverse();
        Some(parts.join("."))
    }
}
