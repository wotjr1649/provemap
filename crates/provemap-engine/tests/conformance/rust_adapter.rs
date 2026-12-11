//! The Rust adapter: its fixture is a small crate (tests/fixtures/rust), its matrix row the existing six-rule gate.

use super::adapter::{Adapter, OverLimit, Rule};
use provemap_engine::index::Extractor;
use provemap_engine::rust::Rust;

pub struct RustAdapter;

impl Adapter for RustAdapter {
    fn name(&self) -> &'static str {
        "rust"
    }
    fn extractor(&self) -> Box<dyn Extractor + Send> {
        Box::new(Rust)
    }
    fn fixture(&self) -> &'static str {
        "rust"
    }
    fn mixed_prefix(&self) -> &'static str {
        ""
    }
    fn over_limit(&self) -> OverLimit {
        OverLimit {
            path: "src/big.rs",
            filler: "// padding padding padding padding padding\n",
            parse_timeout: None,
        }
    }
    fn ignore_candidates(&self) -> &'static [&'static str] {
        &[
            "src/hidden.rs",
            "src/stray.rs",
            "src/legacy.rs",
            "src/aliasuse.rs",
        ]
    }
    fn inputs(&self) -> &'static [&'static str] {
        &["Cargo.toml"]
    }
    fn mutation_rules(&self) -> Vec<(u8, Rule)> {
        // Owner Q6 with item 10: rules 1 to 5 must fail some seed. Rule 6 has no witness in a hand-written fixture (600 seeds, line-level
        // operations and three targeted mutations stayed silent: .scratch/s4/rule6-options.md); the rust-crawdad mutation leg of CI owns it.
        (1..=6)
            .map(|r| {
                (
                    r,
                    if r == 6 {
                        Rule::NoWitness
                    } else {
                        Rule::MustFail
                    },
                )
            })
            .collect()
    }
}
