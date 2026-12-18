//! The Java adapter (Tier 1, docs/changes/0002-multilang/tier1-adapter.md §3): its fixture is tests/fixtures/java. Tier 1 has no
//! resolver beyond a name lookup, so only rules 1 (changed files) and 2 (names) have witnesses; the others are no-ops.

use super::adapter::{Adapter, OverLimit, Rule};
use provemap_engine::index::Extractor;

pub struct JavaAdapter;

impl Adapter for JavaAdapter {
    fn name(&self) -> &'static str {
        "java"
    }
    fn extractor(&self) -> Box<dyn Extractor + Send> {
        Box::new(provemap_engine::tier1::java::extractor())
    }
    fn fixture(&self) -> &'static str {
        "java"
    }
    fn mixed_prefix(&self) -> &'static str {
        "java/"
    }
    fn over_limit(&self) -> OverLimit {
        OverLimit {
            path: "app/Big.java",
            filler: "// padding padding padding padding padding\n",
            parse_timeout: None,
        }
    }
    fn ignore_candidates(&self) -> &'static [&'static str] {
        &["other/Legacy.java", "app/Main.java"]
    }
    fn inputs(&self) -> &'static [&'static str] {
        // Tier 1 reads no resolution input. The runner's "touch" rewrite needs one file to append a line feed to without changing its
        // meaning, and keeps it out of the moves and deletions: a non-ASCII leaf stands in for it.
        &["app/그래프.java"]
    }
    fn mutation_rules(&self) -> Vec<(u8, Rule)> {
        // Rules 1 and 2 of design 2.4 must fail a seed (a name lookup is the whole resolver); 3 to 6 have no witness in a Tier 1 adapter.
        vec![
            (1, Rule::MustFail),
            (2, Rule::MustFail),
            (3, Rule::NoOp),
            (4, Rule::NoOp),
            (5, Rule::NoOp),
            (6, Rule::NoOp),
        ]
    }
}
