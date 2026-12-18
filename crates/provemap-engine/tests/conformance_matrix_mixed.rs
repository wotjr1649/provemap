//! Language conformance (design 2.4, spec B3, row 4), the one-rule-off lane of the Tier 1 mixed fixture and of the JavaScript transition fixture
//! (split from `conformance_matrix` for the 60-second rule, B11).

mod common;
mod conformance;

use conformance::adapter::{Adapter, Rule};
use conformance::go_adapter::GoAdapter;
use conformance::java_adapter::JavaAdapter;
use conformance::javascript_adapter::JavaScriptAdapter;
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::ops;
use conformance::python_adapter::PythonAdapter;
use conformance::rust_adapter::RustAdapter;
use conformance::typescript_adapter::TypeScriptAdapter;

/// The Tier 1 fixture runs Rust's matrix as well; the mutations of Go, Java and Python in it carry their own partition.
#[test]
fn mixed_tier1_mutation_matrix() {
    let rules: Vec<(u8, Rule)> = RustAdapter.mutation_rules();
    ops::matrix(
        &[
            &RustAdapter,
            &TypeScriptAdapter,
            &MarkdownAdapter,
            &GoAdapter,
            &JavaAdapter,
            &JavaScriptAdapter,
            &PythonAdapter,
        ],
        "mixed-tier1",
        "mixed_tier1_mutation",
        &rules,
    );
}

/// The transition fixture's one extra rule (7): the invalidator that keeps a TypeScript file's changes in scope when it shares a
/// JavaScript path (`Extractor::shares`) must be needed: without it a seed fails. Rules 1 to 6 are the other lanes' witnesses.
#[test]
fn mixed_js_mutation_matrix() {
    ops::matrix(
        &[
            &RustAdapter,
            &TypeScriptAdapter,
            &MarkdownAdapter,
            &JavaScriptAdapter,
        ],
        "mixed-js",
        "mixed_js_mutation",
        &[(7, Rule::MustFail)],
    );
}
