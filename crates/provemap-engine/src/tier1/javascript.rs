//! JavaScript on the owner fork of tree-sitter-javascript v6.1.0 (tier-1 adapter contract §3, row `javascript`). Upstream `tags.scm` has eleven
//! patterns: a method (not `constructor`), a class, a named function, a function or arrow bound by a `const`/`let` or `var` declarator, an
//! assignment or an object pair, a call of an identifier (not `require`), a member call (the `@reference` capture is its argument list), a
//! construction and an `export` of an assignment (a constant). The adapter adds patterns for the file-level bindings that hold another value:
//! a `const` or `using` is a constant, a `let` or `var` a variable. The rules below say which nodes are scopes, which names a pattern
//! binds, where a binding is a local, what a construction names and the receiver of a member call. The partition also stores the two side inputs the TypeScript resolver reads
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
    extra: Some(BINDINGS),
    defs: &[
        ("definition.method", "method"),
        ("definition.class", "class"),
        ("definition.function", "function"),
        ("definition.constant", "constant"),
        ("definition.variable", "variable"),
    ],
    refs: &[
        ("reference.call", EdgeKind::Calls, &["function", "method"]),
        ("reference.class", EdgeKind::TypeRef, &["class", "function"]),
    ],
    // the doc comment the pinned patterns capture beside a definition
    ignored: &["doc"],
    decider: "js.name",
    rules: &JavaScriptRules,
    extractor_version: 2,
    resolver_version: 1,
};

/// File level is what the TypeScript extractor does not mark local: a `const`, `let` or `using` of the file itself, and a `var`
/// wherever no function holds it. A binding the pinned patterns capture as a function stays that function, and one they do
/// not, whose value is a function all the same, is a function too ([Rules::symbol_kind]).
const BINDINGS: &str = r#"
(program (lexical_declaration kind: "const" (variable_declarator name: (_) @name) @definition.constant))
(program (lexical_declaration kind: "let" (variable_declarator name: (_) @name) @definition.variable))
(program (export_statement declaration: (lexical_declaration kind: "const" (variable_declarator name: (_) @name) @definition.constant)))
(program (export_statement declaration: (lexical_declaration kind: "let" (variable_declarator name: (_) @name) @definition.variable)))
(program (using_declaration (variable_declarator name: (_) @name) @definition.constant))
(variable_declaration (variable_declarator name: (_) @name) @definition.variable)
"#;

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

/// Whether the value of a declarator is a function in any form of syntax: an arrow, a function or a generator expression,
/// or one of them in parentheses. The pinned patterns see only the first two, bare.
fn function_in_any_form(mut node: Node<'_>) -> bool {
    while node.kind() == "parenthesized_expression" {
        let mut cursor = node.walk();
        let inner = node
            .named_children(&mut cursor)
            .find(|c| c.kind() != "comment");
        let Some(inner) = inner else {
            return false;
        };
        node = inner;
    }
    node.kind() == "generator_function" || function_valued(Some(node))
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
            "variable_declarator" => node
                .child_by_field_name("value")
                .is_some_and(function_in_any_form)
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

    /// The pinned patterns name a body wherever a declarator binds a bare arrow or function; in another form it is named only
    /// where the declarator is a definition, so that what lies in it elsewhere keeps its name.
    fn named_only_as_definition(&self, node: Node<'_>) -> bool {
        node.kind() == "variable_declarator" && !function_valued(node.child_by_field_name("value"))
    }

    /// A binding of one name whose value is a function is a function, in whatever form the value is written.
    fn symbol_kind(
        &self,
        default: &'static str,
        item: Node<'_>,
        _enclosing: Option<Node<'_>>,
    ) -> &'static str {
        let function = item.kind() == "variable_declarator"
            && item
                .child_by_field_name("name")
                .is_some_and(|n| n.kind() == "identifier")
            && item
                .child_by_field_name("value")
                .is_some_and(function_in_any_form);
        if function { "function" } else { default }
    }

    /// The identifiers of an object or array pattern, in source order, without its keys and default values.
    fn bound<'t>(&self, name: Node<'t>) -> Vec<Node<'t>> {
        if !matches!(name.kind(), "object_pattern" | "array_pattern") {
            return vec![name];
        }
        let mut names = vec![];
        let mut stack = vec![name];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "identifier" | "shorthand_property_identifier_pattern" => names.push(node),
                "object_pattern" | "array_pattern" | "rest_pattern" => {
                    let mut cursor = node.walk();
                    let parts: Vec<Node> = node.named_children(&mut cursor).collect();
                    stack.extend(parts.into_iter().rev());
                }
                "pair_pattern" => stack.extend(node.child_by_field_name("value")),
                "assignment_pattern" | "object_assignment_pattern" => {
                    stack.extend(node.child_by_field_name("left"))
                }
                _ => {}
            }
        }
        names
    }

    /// A function or a class static block has its own `var`s, and the initializer of a `for` declares the loop's variables.
    fn holds_locals(&self, node: Node<'_>, parent: Option<Node<'_>>) -> bool {
        match node.kind() {
            "function_declaration"
            | "function_expression"
            | "generator_function_declaration"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "class_static_block" => true,
            "variable_declaration" => parent.is_some_and(|p| {
                p.kind() == "for_statement"
                    && p.child_by_field_name("initializer")
                        .is_some_and(|i| i.id() == node.id())
            }),
            _ => false,
        }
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
