use super::adapter::{Adapter, OverLimit, Rule};
use provemap_engine::{index::Extractor, markdown::Markdown};

pub struct MarkdownAdapter;

impl Adapter for MarkdownAdapter {
    fn name(&self) -> &'static str {
        "markdown"
    }
    fn extractor(&self) -> Box<dyn Extractor + Send> {
        Box::new(Markdown)
    }
    fn fixture(&self) -> &'static str {
        "markdown"
    }
    fn mixed_prefix(&self) -> &'static str {
        ""
    }
    fn over_limit(&self) -> OverLimit {
        OverLimit {
            path: "big.md",
            filler: "padding\n",
            parse_timeout: None,
        }
    }
    fn ignore_candidates(&self) -> &'static [&'static str] {
        &["target.md", "missing.md"]
    }
    fn inputs(&self) -> &'static [&'static str] {
        &["target.md"]
    }
    fn mutation_rules(&self) -> Vec<(u8, Rule)> {
        // A document-only graph has no code definitions, exports or compiler inputs.
        // Changing the target file is already covered by rule 5.
        vec![
            (1, Rule::MustFail),
            (2, Rule::NoOp),
            (3, Rule::NoOp),
            (4, Rule::NoOp),
            (5, Rule::MustFail),
            (6, Rule::Redundant),
        ]
    }
}
