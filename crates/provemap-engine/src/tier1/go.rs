//! go stub: the Spec tables and rules are filled in by the implementation commit (tier-1 adapter contract §3).

use super::{Rules, Spec, StaticQuery};
use tree_sitter::Node;

pub static SPEC: Spec = Spec {
    id: "go",
    extensions: &[".go"],
    language: || tree_sitter_go::LANGUAGE.into(),
    grammar_commit: "1547678a9da59885853f5f5cc8a99cc203fa2e2c",
    tags: tree_sitter_go::TAGS_QUERY,
    extra: None,
    defs: &[],
    refs: &[],
    ignored: &[],
    decider: "go.name",
    rules: &Stub,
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

struct Stub;

impl Rules for Stub {
    fn scope_name<'t>(&self, _node: Node<'t>, _text: &'t str) -> Option<&'t str> {
        None
    }
    fn symbol_kind(&self, default: &'static str, _enclosing: Option<Node<'_>>) -> &'static str {
        default
    }
    fn qualifier(&self, _name: Node<'_>, _parent: Option<Node<'_>>, _text: &str) -> Option<String> {
        None
    }
}
