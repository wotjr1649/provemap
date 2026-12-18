//! JavaScript on the owner fork of tree-sitter-javascript v6.1.0 (tier-1 adapter contract §3, row `javascript`). STUB: the tables and rules
//! are written after the tests.

use super::{Rules, Spec, StaticQuery};
use tree_sitter::Node;

pub static SPEC: Spec = Spec {
    id: "javascript",
    extensions: &[".js", ".jsx", ".mjs", ".cjs"],
    language: || tree_sitter_javascript::LANGUAGE.into(),
    grammar_commit: "63a6eb56334b0f7a9045426e49986db1708a21b6",
    tags: tree_sitter_javascript::TAGS_QUERY,
    extra: None,
    defs: &[],
    refs: &[],
    ignored: &[],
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

impl Rules for JavaScriptRules {
    fn scope_name<'t>(&self, _node: Node<'t>, _text: &'t str) -> Option<&'t str> {
        None
    }

    fn symbol_kind(
        &self,
        default: &'static str,
        _item: Node<'_>,
        _enclosing: Option<Node<'_>>,
    ) -> &'static str {
        default
    }

    fn qualifier(&self, _name: Node<'_>, _parent: Option<Node<'_>>, _text: &str) -> Option<String> {
        None
    }
}
