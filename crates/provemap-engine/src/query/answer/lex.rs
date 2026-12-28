//! Which parts of a source file are comments, strings, imports, macro tokens or unparsed: what a line that names
//! something without a stored reference is.

use crate::index::parse;
use regex::{Captures, Regex};
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

/// Byte ranges by class, in the order the parse met them.
#[derive(Debug, Default)]
pub(super) struct Lex {
    pub comments: Vec<(usize, usize)>,
    pub strings: Vec<(usize, usize)>,
    pub imports: Vec<(usize, usize)>,
    pub macros: Vec<(usize, usize)>,
    /// The macro calls of Rust, each from the macro's name to the end of its tokens.
    pub calls: Vec<(usize, usize)>,
    pub errors: Vec<(usize, usize)>,
    /// Object patterns of JavaScript and TypeScript: a name bound there is a member of what is taken apart.
    pub patterns: Vec<(usize, usize)>,
    /// Of the classes of JavaScript and TypeScript: what runs when one is defined, or is held until it is called, and so
    /// not by making one. Ranges can lie inside one another.
    pub apart: Vec<(usize, usize)>,
    /// Where the names start of the members that making one of the class runs nothing of: a field whose whole value is a
    /// function, and a method of what a field holds.
    pub holders: HashSet<usize>,
    /// The functions an instance field holds, as its value, as a part of it or as a member of what it builds. Making one
    /// of the class builds the value and runs none of these.
    pub held: Vec<(usize, usize)>,
    /// Decorators, which run when what they stand at is defined and never when it is used.
    pub decorators: Vec<(usize, usize)>,
    /// The `extends` clauses of classes.
    pub bases: Vec<(usize, usize)>,
}

/// The range that holds `offset`, of ranges that are in order and apart: a binary search, since a file can hold a
/// comment on every line and a name on each.
pub(super) fn holding(ranges: &[(usize, usize)], offset: usize) -> Option<(usize, usize)> {
    let after = ranges.partition_point(|r| r.0 <= offset);
    ranges[..after].last().copied().filter(|r| offset < r.1)
}

pub(super) fn inside(ranges: &[(usize, usize)], offset: usize) -> bool {
    holding(ranges, offset).is_some()
}

pub(super) fn grammar(language: &str) -> Option<tree_sitter::Language> {
    Some(match language {
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        _ => return None,
    })
}

fn in_class(member: tree_sitter::Node) -> bool {
    member.parent().is_some_and(|p| p.kind() == "class_body")
}

/// `written` without the pair of quotes around it, where it has one: a quote at one end only is part of the name.
fn unquoted(written: &str) -> &str {
    let quoted = |quote| written.strip_prefix(quote)?.strip_suffix(quote);
    quoted('"').or_else(|| quoted('\'')).unwrap_or(written)
}

/// What the name of a member spells, bare or in quotes, with its escapes read: the constructor is one however it is
/// written. An escape that spells no letter is left as it is.
fn spelled(written: &str) -> Cow<'_, str> {
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| {
        let escape = r"\\(?:u\{([0-9a-fA-F]+)\}|u([0-9a-fA-F]{4})|x([0-9a-fA-F]{2})|(\r\n|[\r\n\u{2028}\u{2029}])|([^bfnrtvux0-9]))";
        Regex::new(escape).unwrap()
    });
    ESCAPE.replace_all(unquoted(written), |found: &Captures| {
        match (found.get(1).or(found.get(2)).or(found.get(3)), found.get(5)) {
            (Some(hex), _) => u32::from_str_radix(hex.as_str(), 16)
                .ok()
                .and_then(char::from_u32)
                .map_or_else(|| found[0].to_owned(), String::from),
            (None, Some(itself)) => itself.as_str().to_owned(),
            // the string goes on in the next line
            (None, None) => String::new(),
        }
    })
}

/// What stands inside parentheses, a type assertion, `satisfies` and `!`, in any nesting: none of them runs it.
fn bare(mut node: tree_sitter::Node) -> tree_sitter::Node {
    loop {
        let mut cursor = node.walk();
        let mut parts = node.named_children(&mut cursor).filter(|c| !c.is_extra());
        let inner = match node.kind() {
            // `<T>x`: the type comes first
            "type_assertion" => parts.last(),
            "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression" => parts.next(),
            _ => None,
        };
        let Some(inner) = inner else {
            return node;
        };
        node = inner;
    }
}

fn is_function(node: tree_sitter::Node) -> bool {
    matches!(
        node.kind(),
        "arrow_function" | "function_expression" | "generator_function"
    )
}

/// The functions building `value` does not run: every one written in it, whatever form it stands in, but for those
/// below a call, `new` or a template tag, which may run what it calls or is given. A getter of an object literal runs
/// where the literal is spread or read from by its name on the spot.
fn hold(value: tree_sitter::Node, text: &str, lex: &mut Lex) {
    let mut todo = vec![value];
    while let Some(node) = todo.pop() {
        if is_function(node) {
            lex.held.push((node.start_byte(), node.end_byte()));
            continue;
        }
        // from its parameters on: a computed name before them runs when the value is built
        let method = |lex: &mut Lex, member: tree_sitter::Node| {
            let from = member.child_by_field_name("parameters").unwrap_or(member);
            lex.held.push((from.start_byte(), member.end_byte()));
            if let Some(name) = member.child_by_field_name("name") {
                lex.holders.insert(name.start_byte());
            }
        };
        match node.kind() {
            "call_expression" | "new_expression" => continue,
            "method_definition" if !run_on_the_spot(node, text) => {
                method(lex, node);
                continue;
            }
            // a class that is only built: its methods and instance fields wait for one of it, its static parts run
            "class" => {
                let Some(body) = node.child_by_field_name("body") else {
                    continue;
                };
                for member in body.named_children(&mut body.walk()) {
                    if member.kind() == "method_definition" {
                        method(lex, member);
                    } else if let Some(value) = member.child_by_field_name("value") {
                        let fixed = member
                            .children(&mut member.walk())
                            .any(|c| c.kind() == "static");
                        if fixed {
                            todo.push(value);
                        } else {
                            lex.held.push((value.start_byte(), value.end_byte()));
                        }
                    }
                }
                continue;
            }
            _ => {}
        }
        todo.extend(node.named_children(&mut node.walk()));
    }
}

/// Whether `node` only stands around an expression.
fn wraps(node: tree_sitter::Node) -> bool {
    matches!(
        node.kind(),
        "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression"
            | "type_assertion"
    )
}

/// Whether `member` is a getter of an object literal that runs where the literal is written: the literal is spread
/// into another, or a property of the getter's name is read from it there. A name that is not written plainly may be
/// any.
fn run_on_the_spot(member: tree_sitter::Node, text: &str) -> bool {
    if !member
        .children(&mut member.walk())
        .any(|c| c.kind() == "get")
    {
        return false;
    }
    // only a plain identifier and a string without an escape are compared: anything else may spell any name
    let name = |n: Option<tree_sitter::Node>| {
        n.filter(|n| matches!(n.kind(), "property_identifier" | "string"))
            .map(|n| &text[n.byte_range()])
            .filter(|written| !written.contains('\\'))
            .map(unquoted)
    };
    let Some(mut node) = member.parent() else {
        return false;
    };
    while let Some(parent) = node.parent() {
        match parent.kind() {
            _ if wraps(parent) => node = parent,
            // into an array it is iterated, which calls no getter
            "spread_element" => return parent.parent().is_some_and(|p| p.kind() == "object"),
            "member_expression" | "subscript_expression"
                if parent.child_by_field_name("object") == Some(node) =>
            {
                let own = name(member.child_by_field_name("name"));
                let read = name(
                    (parent.child_by_field_name("property"))
                        .or_else(|| parent.child_by_field_name("index")),
                );
                // `x.a = 1` reads nothing, nor does `(x.a) = 1`
                let mut target = parent;
                while let Some(around) = target.parent().filter(|&p| wraps(p)) {
                    target = around;
                }
                let written = target.parent().is_some_and(|p| {
                    p.kind() == "assignment_expression"
                        && p.child_by_field_name("left") == Some(target)
                });
                return !written && (own.is_none() || read.is_none() || own == read);
            }
            _ => return false,
        }
    }
    false
}

/// The classes of `text`. A file that does not parse in time is unparsed as a whole.
pub(super) fn lex(language: &str, text: &str) -> Lex {
    let mut lex = Lex::default();
    let Some(grammar) = grammar(language) else {
        lex.errors.push((0, text.len()));
        return lex;
    };
    let limit =
        std::time::Duration::from_millis(u64::from(crate::settings::get().graph.parse_timeout_ms));
    let Ok(tree) = parse(grammar, text, limit) else {
        lex.errors.push((0, text.len()));
        return lex;
    };
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        let kind = node.kind();
        let range = (node.start_byte(), node.end_byte());
        let mut descend = true;
        match kind {
            _ if kind.contains("comment") => {
                lex.comments.push(range);
                descend = false;
            }
            // The text parts only: code inside a substitution stays code.
            "string" if node.named_child_count() > 0 => {}
            "string"
            | "string_literal"
            | "raw_string_literal"
            | "char_literal"
            | "regex"
            | "string_fragment"
            | "string_content"
            | "interpreted_string_literal"
            | "raw_string"
            | "text_block" => {
                lex.strings.push(range);
                descend = false;
            }
            "import_statement"
            | "import_from_statement"
            | "import_declaration"
            | "use_declaration" => lex.imports.push(range),
            "export_statement" if node.child_by_field_name("source").is_some() => {
                lex.imports.push(range);
            }
            "token_tree" => lex.macros.push(range),
            "macro_invocation" => lex.calls.push(range),
            "object_pattern" => lex.patterns.push(range),
            "decorator" => {
                lex.decorators.push(range);
                lex.apart.push(range);
            }
            "class_static_block" => lex.apart.push(range),
            "extends_clause" => lex.bases.push(range),
            "class_heritage" => {
                lex.apart.push(range);
                // of JavaScript the whole of it; TypeScript has a clause of its own for what is extended
                let typed = |c: tree_sitter::Node| c.kind().ends_with("_clause");
                if !node.named_children(&mut node.walk()).any(typed) {
                    lex.bases.push(range);
                }
            }
            "computed_property_name" if node.parent().is_some_and(in_class) => {
                lex.apart.push(range);
            }
            "public_field_definition" | "field_definition" | "method_definition"
                if in_class(node) =>
            {
                let fixed = node
                    .children(&mut node.walk())
                    .any(|c| c.kind() == "static");
                // nothing of a method but the constructor, and nothing of a function that a field only holds, runs by
                // making one: parameters and their defaults run when it is called
                if kind == "method_definition" {
                    let name = node.child_by_field_name("name");
                    let made = !fixed
                        && name.is_some_and(|n| spelled(&text[n.byte_range()]) == "constructor");
                    if !made {
                        lex.apart.push(range);
                    }
                } else if let Some(value) = node.child_by_field_name("value") {
                    let function = is_function(bare(value));
                    let held = lex.held.len();
                    if !fixed {
                        hold(value, text, &mut lex);
                        if function && let Some(name) = node.child_by_field_name("name") {
                            lex.holders.insert(name.start_byte());
                        }
                    }
                    if fixed || function {
                        lex.apart.push((value.start_byte(), value.end_byte()));
                    } else {
                        lex.apart.extend_from_slice(&lex.held[held..]);
                    }
                }
            }
            "ERROR" => lex.errors.push(range),
            _ => {}
        }
        if descend && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    // A walk gives ranges in the order of their starts, and some hold others, as token trees do.
    for ranges in [
        &mut lex.comments,
        &mut lex.strings,
        &mut lex.imports,
        &mut lex.macros,
        &mut lex.errors,
        &mut lex.patterns,
    ] {
        ranges.dedup_by(|next, kept| {
            let within = next.0 < kept.1;
            if within {
                kept.1 = kept.1.max(next.1);
            }
            within
        });
    }
    lex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_within_a_range_does_not_hide_what_follows_it() {
        let text = "fn f() { m!(a (b) c); }";
        let lex = lex("rust", text);
        for name in ["a", "b", "c"] {
            let at = text.rfind(name).unwrap();
            assert!(inside(&lex.macros, at), "{name}: {:?}", lex.macros);
        }
    }
}
