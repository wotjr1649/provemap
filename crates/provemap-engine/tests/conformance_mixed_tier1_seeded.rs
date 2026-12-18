//! Language conformance (design 2.4, spec B3, row 4), the mixed seeded lane of the Tier 1 fixture, alone in its process: the longest conformance test
//! (split from `conformance_mixed_seeded` for the 60-second rule, B11).

mod common;
mod conformance;

use conformance::go_adapter::GoAdapter;
use conformance::java_adapter::JavaAdapter;
use conformance::javascript_adapter::JavaScriptAdapter;
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::ops;
use conformance::python_adapter::PythonAdapter;
use conformance::rust_adapter::RustAdapter;
use conformance::typescript_adapter::TypeScriptAdapter;

/// The Tier 1 fixture: Go, Java, JavaScript and Python beside Rust, TypeScript and Markdown (Markdown reads their names; they stay below tier 2).
#[test]
fn mixed_tier1_incremental_equals_full() {
    ops::seeds_parallel(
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
        "mixed_tier1_incremental",
    )
    .unwrap();
}
