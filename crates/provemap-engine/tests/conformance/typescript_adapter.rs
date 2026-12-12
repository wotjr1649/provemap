//! The TypeScript adapter (TS and TSX cases): its fixture is a small package (tests/fixtures/typescript). Its matrix row is the one of
//! design 2.4 as revised by owner item 12 (S4 PR 4b): rule 5 must fail a seed, its witness being the `shadow-extends-target` mutation
//! (an unowned file `base.txt` shadows the `extends` target `base.txt.json` of the root configuration).

use super::adapter::{Adapter, OverLimit, Rule};
use provemap_engine::index::Extractor;
use provemap_engine::typescript::TypeScript;

pub struct TypeScriptAdapter;

impl Adapter for TypeScriptAdapter {
    fn name(&self) -> &'static str {
        "typescript"
    }
    fn extractor(&self) -> Box<dyn Extractor + Send> {
        Box::new(TypeScript::default())
    }
    fn fixture(&self) -> &'static str {
        "typescript"
    }
    fn mixed_prefix(&self) -> &'static str {
        "web/"
    }
    fn over_limit(&self) -> OverLimit {
        OverLimit {
            path: "src/big.ts",
            filler: "// padding padding padding padding padding\n",
            parse_timeout: None,
        }
    }
    fn ignore_candidates(&self) -> &'static [&'static str] {
        &["src/barrel.ts", "src/consumer.ts", "src/ui/", "src/data/"]
    }
    fn inputs(&self) -> &'static [&'static str] {
        &["tsconfig.json", "package.json"]
    }
    fn foreign_probes(&self) -> &'static [(&'static str, &'static str)] {
        // the N8 guard of the mixed fixture: `import x from "./lib.rs"` names a Rust-owned path, and so does the use of `x`
        &[
            (
                "web/src/imp.ts|7|8|imports.import|unresolved|Some(\"cfg_unknown\")|ts.import|None|",
                "web/src/imp.ts|7|8|imports.import|unresolved|Some(\"missing_file\")|ts.import|None|",
            ),
            (
                "web/src/imp.ts|44|45|references.value|unresolved|Some(\"cfg_unknown\")|ts.import|None|",
                "web/src/imp.ts|44|45|references.value|unresolved|Some(\"missing_file\")|ts.import|None|",
            ),
        ]
    }
    fn mutation_rules(&self) -> Vec<(u8, Rule)> {
        vec![
            (1, Rule::MustFail),
            (2, Rule::Redundant),
            (3, Rule::MustFail),
            (4, Rule::MustFail),
            (5, Rule::MustFail),
            (6, Rule::Redundant),
        ]
    }
}
