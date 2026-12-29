//! Go on tree-sitter-go v0.25.0 (tier-1 adapter contract §3, row `go`). Upstream `tags.scm` has eleven patterns: a function, a
//! method, a call whose function is an identifier or the field of a selector (each also in parentheses), a type, every
//! `type_identifier` as a type reference, and the package, interface, struct, import, var and const patterns, which have no
//! `@definition` or `@reference` capture and give no fact. The adapter adds three patterns, for a package-level `var` or `const`
//! (the blank name is no definition); the rules below say the receiver type, the type kinds and the qualifiers.

use super::{Rules, Spec, StaticQuery};
use crate::model::EdgeKind;
use tree_sitter::Node;

pub static SPEC: Spec = Spec {
    id: "go",
    extensions: &[".go"],
    language: || tree_sitter_go::LANGUAGE.into(),
    grammar_commit: "1547678a9da59885853f5f5cc8a99cc203fa2e2c",
    tags: tree_sitter_go::TAGS_QUERY,
    extra: Some(VALUES),
    defs: &[
        ("definition.function", "function"),
        ("definition.method", "method"),
        ("definition.type", "type"),
        ("definition.constant", "constant"),
        ("definition.variable", "variable"),
    ],
    refs: &[
        ("reference.call", EdgeKind::Calls, &["function", "method"]),
        (
            "reference.type",
            EdgeKind::TypeRef,
            &["type", "struct", "interface"],
        ),
    ],
    // the doc comments the function and method patterns capture
    ignored: &["doc"],
    decider: "go.name",
    rules: &GoRules,
    extractor_version: 2,
    resolver_version: 1,
};

/// Each name of a package-level `const` or `var`, alone or in a group; one inside a function is under no `source_file`.
/// A `const_spec` of this grammar puts its `name` field on the first of several names only, so every identifier directly
/// under it is taken: its type is a `type_identifier` or another type, its values are under an `expression_list`.
const VALUES: &str = r#"
((source_file (const_declaration (const_spec (identifier) @name) @definition.constant))
  (#not-eq? @name "_"))
((source_file (var_declaration (var_spec name: (identifier) @name) @definition.variable))
  (#not-eq? @name "_"))
((source_file (var_declaration (var_spec_list (var_spec name: (identifier) @name) @definition.variable)))
  (#not-eq? @name "_"))
"#;

pub fn extractor() -> StaticQuery {
    StaticQuery::new(&SPEC)
}

/// The compiled `tags.scm` (a test reads its patterns and predicates).
pub fn query() -> tree_sitter::Query {
    SPEC.query()
}

struct GoRules;

impl Rules for GoRules {
    /// A function or a method is a scope: an ERROR in its body marks the sites of that body only.
    fn scope_name<'t>(&self, node: Node<'t>, text: &'t str) -> Option<&'t str> {
        if !matches!(node.kind(), "function_declaration" | "method_declaration") {
            return None;
        }
        let name = node.child_by_field_name("name")?;
        if name.has_error() || name.is_missing() {
            return None;
        }
        text.get(name.byte_range()).filter(|n| !n.is_empty())
    }

    /// The kind of a type comes from its `type` field: a struct, an interface, or any other type.
    fn symbol_kind(
        &self,
        default: &'static str,
        item: Node<'_>,
        _enclosing: Option<Node<'_>>,
    ) -> &'static str {
        if default != "type" {
            return default;
        }
        match item.child_by_field_name("type").map(|t| t.kind()) {
            Some("struct_type") => "struct",
            Some("interface_type") => "interface",
            _ => "type",
        }
    }

    /// The name of a type declaration also matches the reference pattern (every `type_identifier`): it is a definition only.
    fn name<'t>(
        &self,
        name: Node<'t>,
        def: bool,
        parent: Option<Node<'t>>,
        text: &'t str,
    ) -> Option<&'t str> {
        if !def
            && let Some(p) = parent
            && matches!(p.kind(), "type_spec" | "type_alias")
            && p.child_by_field_name("name")
                .is_some_and(|n| n.id() == name.id())
        {
            return None;
        }
        text.get(name.byte_range())
    }

    /// A method is `Recv.M`: the receiver's type name, without a pointer star or type arguments.
    fn owner(&self, node: Node<'_>, text: &str) -> Option<String> {
        if node.kind() != "method_declaration" {
            return None;
        }
        let receiver = node.child_by_field_name("receiver")?;
        let mut cursor = receiver.walk();
        let param = receiver
            .named_children(&mut cursor)
            .find(|n| n.kind() == "parameter_declaration")?;
        let mut ty = param.child_by_field_name("type")?;
        loop {
            match ty.kind() {
                "type_identifier" => return text.get(ty.byte_range()).map(str::to_string),
                "pointer_type" | "parenthesized_type" => ty = ty.named_child(0)?,
                "generic_type" => ty = ty.child_by_field_name("type")?,
                _ => return None,
            }
        }
    }

    /// The receiver of `a.b.m()` is `a.b` when it is a chain of identifiers and fields, and the package of a `pkg.Type`; any other operand has none.
    fn qualifier(&self, name: Node<'_>, parent: Option<Node<'_>>, text: &str) -> Option<String> {
        let parent = parent?;
        match parent.kind() {
            "selector_expression" if parent.child_by_field_name("field")?.id() == name.id() => {
                let mut parts: Vec<&str> = vec![];
                let mut node = parent.child_by_field_name("operand")?;
                loop {
                    match node.kind() {
                        "identifier" => {
                            parts.push(text.get(node.byte_range())?);
                            break;
                        }
                        "selector_expression" => {
                            parts.push(text.get(node.child_by_field_name("field")?.byte_range())?);
                            node = node.child_by_field_name("operand")?;
                        }
                        _ => return None,
                    }
                }
                parts.reverse();
                Some(parts.join("."))
            }
            "qualified_type" if parent.child_by_field_name("name")?.id() == name.id() => text
                .get(parent.child_by_field_name("package")?.byte_range())
                .map(str::to_string),
            _ => None,
        }
    }
}
