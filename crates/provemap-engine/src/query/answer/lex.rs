//! Which parts of a source file are comments, strings, imports, macro tokens or unparsed: what a line that names
//! something without a stored reference is.

use crate::index::parse;

/// Byte ranges by class, in the order the parse met them.
#[derive(Debug, Default)]
pub(super) struct Lex {
    pub comments: Vec<(usize, usize)>,
    pub strings: Vec<(usize, usize)>,
    pub imports: Vec<(usize, usize)>,
    pub macros: Vec<(usize, usize)>,
    pub errors: Vec<(usize, usize)>,
    /// Object patterns of JavaScript and TypeScript: a name bound there is a member of what is taken apart.
    pub patterns: Vec<(usize, usize)>,
    /// Where the names of the classes with a base start, in JavaScript and Python, whose adapters store none.
    pub based: Vec<usize>,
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
            "object_pattern" => lex.patterns.push(range),
            // `extends` of JavaScript, and the list of bases of Python
            "class_heritage" | "argument_list"
                if node.child(0).is_some_and(|c| c.kind() == "extends")
                    || node.parent().is_some_and(|p| p.kind() == "class_definition")
                        // a keyword, as `metaclass=` is, names no base
                        && node
                            .named_children(&mut node.walk())
                            .any(|c| c.kind() != "keyword_argument") =>
            {
                let name = node.parent().and_then(|p| p.child_by_field_name("name"));
                lex.based.extend(name.map(|name| name.start_byte()));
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
