//! The Python adapter (Tier 1, docs/changes/0002-multilang/tier1-adapter.md §2): its fixture is tests/fixtures/python. Tier 1 has no
//! resolver beyond a name lookup, so only rules 1 (changed files) and 2 (names) have witnesses; the others are no-ops.

use super::adapter::{Adapter, OverLimit, Rule};
use provemap_engine::index::Extractor;

pub struct PythonAdapter;

impl Adapter for PythonAdapter {
    fn name(&self) -> &'static str {
        "python"
    }
    fn extractor(&self) -> Box<dyn Extractor + Send> {
        Box::new(provemap_engine::tier1::python::extractor())
    }
    fn fixture(&self) -> &'static str {
        "python"
    }
    fn mixed_prefix(&self) -> &'static str {
        "py/"
    }
    fn over_limit(&self) -> OverLimit {
        OverLimit {
            path: "app/big.py",
            filler: "# padding padding padding padding padding\n",
            parse_timeout: None,
        }
    }
    fn ignore_candidates(&self) -> &'static [&'static str] {
        &["app/legacy.py", "app/main.py"]
    }
    fn inputs(&self) -> &'static [&'static str] {
        // Tier 1 reads no resolution input. The runner's "touch" rewrite needs one file to append a line feed to without changing its
        // meaning, and keeps it out of the moves and deletions: a non-ASCII leaf stands in for it.
        &["app/그래프.py"]
    }
    fn mutation_rules(&self) -> Vec<(u8, Rule)> {
        // 1 to 6 of design 2.4: Tier 1 has no exports, resolution inputs or file-path lookups, so rules 3 to 6 are silent. The name
        // rule (2) must fail a seed, as the contract says; so must rule 1, whose witness is any edit of a file with a call: the
        // contract's "the others NoOp" cannot hold for it (the first run of the matrix failed it at seed 0), and every other adapter
        // marks it MustFail.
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
