//! The TypeScript adapter (TS and TSX cases): its fixture is a small package (tests/fixtures/typescript). Its matrix row is the one of
//! design 2.4; entries marked by a run are noted where the run changed them.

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
    fn mutation_rules(&self) -> Vec<(u8, Rule)> {
        vec![
            (1, Rule::MustFail),
            (2, Rule::Redundant),
            (3, Rule::MustFail),
            (4, Rule::MustFail),
            (5, Rule::NoOp),
            (6, Rule::Redundant),
        ]
    }
}
