//! Smoke tests for the pinned parsers (archive/pre-0003:docs/changes/0001-poc/plan.md, step P0).

use comrak::nodes::{NodeValue, Sourcepos};
use comrak::{Arena, Options, parse_document};
use tree_sitter::{Language, Parser, Tree};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn parse(language: Language, source: &str) -> Tree {
    let mut parser = Parser::new();
    parser.set_language(&language).unwrap();
    parser.parse(source, None).unwrap()
}

#[test]
fn each_pinned_grammar_parses_its_fixture() {
    let cases: [(&str, Language, &str); 4] = [
        ("sample.rs", tree_sitter_rust::LANGUAGE.into(), "impl_item"),
        (
            "sample.ts",
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "interface_declaration",
        ),
        (
            "sample.tsx",
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "jsx_self_closing_element",
        ),
        (
            "sample.sql",
            tree_sitter_mssql::LANGUAGE.into(),
            "create_procedure",
        ),
    ];
    for (name, language, expected) in cases {
        let source = fixture(name);
        let tree = parse(language, &source);
        let sexp = tree.root_node().to_sexp();
        assert!(!tree.root_node().has_error(), "{name}: {sexp}");
        assert!(
            sexp.contains(&format!("({expected}")),
            "{name} has no {expected}: {sexp}"
        );
    }
}

#[test]
fn tree_check_maps_a_literal_exec_back_to_the_source() {
    let source = fixture("sample.sql");
    let tree = parse(tree_sitter_mssql::LANGUAGE.into(), &source);
    let payloads = tree_check::dynamic_sql(&tree, source.as_bytes());
    assert_eq!(payloads.len(), 1);
    let payload = &payloads[0];
    assert_eq!(payload.kind, tree_check::DynamicSqlKind::Exec);
    assert_eq!(
        &source[payload.literal.clone()],
        "'SELECT Name FROM dbo.Users WHERE Name = N''김'''"
    );
    assert_eq!(
        String::from_utf8(payload.text.clone()).unwrap(),
        "SELECT Name FROM dbo.Users WHERE Name = N'김'"
    );
    for (i, byte) in payload.text.iter().enumerate() {
        assert_eq!(source.as_bytes()[payload.offsets[i]], *byte);
    }
}

/// The source bytes of a comrak position: 1-based lines and byte columns, the end column inclusive.
fn byte_range(line_starts: &[usize], pos: Sourcepos) -> std::ops::Range<usize> {
    line_starts[pos.start.line - 1] + pos.start.column - 1
        ..line_starts[pos.end.line - 1] + pos.end.column
}

#[test]
fn comrak_positions_are_bytes_through_multibyte_text_crlf_lists_and_block_quotes() {
    let source = fixture("sample.md");
    assert!(source.contains("\r\n") && !source.is_ascii());
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let arena = Arena::new();
    let root = parse_document(&arena, &source, &Options::default());
    // (enclosing block, is a code span, has non-ASCII text) of every text and code node checked
    let mut seen = Vec::new();
    for node in root.descendants() {
        let ast = node.data.borrow();
        let (expected, code) = match &ast.value {
            NodeValue::Text(text) => (text.to_string(), false),
            NodeValue::Code(span) => {
                let ticks = "`".repeat(span.num_backticks);
                (format!("{ticks}{}{ticks}", span.literal), true)
            }
            _ => continue,
        };
        let range = byte_range(&line_starts, ast.sourcepos);
        assert_eq!(
            &source.as_bytes()[range],
            expected.as_bytes(),
            "{expected:?} at {:?}",
            ast.sourcepos
        );
        let block = node.ancestors().find_map(|a| match a.data.borrow().value {
            NodeValue::Heading(_) => Some("heading"),
            NodeValue::Item(_) => Some("item"),
            NodeValue::BlockQuote => Some("block quote"),
            _ => None,
        });
        seen.push((block, code, !expected.is_ascii()));
    }
    for block in ["heading", "item", "block quote"] {
        assert!(
            seen.contains(&(Some(block), false, true)),
            "no multibyte text in a {block}"
        );
    }
    for block in ["item", "block quote"] {
        assert!(
            seen.contains(&(Some(block), true, true)),
            "no multibyte code span in a {block}"
        );
    }
}
