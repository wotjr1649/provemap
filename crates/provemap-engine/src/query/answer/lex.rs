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
}

impl Lex {
    pub fn size(&self) -> usize {
        [
            &self.comments,
            &self.strings,
            &self.imports,
            &self.macros,
            &self.errors,
            &self.patterns,
        ]
        .iter()
        .map(|v| v.len() * size_of::<(usize, usize)>())
        .sum()
    }
}

pub(super) fn inside(ranges: &[(usize, usize)], offset: usize) -> bool {
    ranges
        .iter()
        .any(|&(start, end)| start <= offset && offset < end)
}

fn grammar(language: &str) -> Option<tree_sitter::Language> {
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
    loop {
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
            "ERROR" => lex.errors.push(range),
            _ => {}
        }
        if descend && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return lex;
            }
        }
    }
}
