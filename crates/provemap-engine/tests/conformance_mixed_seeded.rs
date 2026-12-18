//! Language conformance (design 2.4, spec B3, row 4), the mixed seeded lane: the longest conformance test, alone in its process (owner item 11).

mod common;
mod conformance;

use conformance::go_adapter::GoAdapter;
use conformance::java_adapter::JavaAdapter;
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::ops;
use conformance::python_adapter::PythonAdapter;
use conformance::rust_adapter::RustAdapter;
use conformance::typescript_adapter::TypeScriptAdapter;

/// B2(d), B4 on the fixture: both languages' mutations in one script, every operation checked against a full build.
#[test]
fn mixed_incremental_equals_full() {
    ops::seeds_parallel(
        &[&RustAdapter, &TypeScriptAdapter, &MarkdownAdapter],
        "mixed",
        "mixed_incremental",
    )
    .unwrap();
}

/// The Tier 1 fixture: Go, Java and Python beside Rust, TypeScript and Markdown (Markdown reads their names; they stay below tier 2).
#[test]
fn mixed_tier1_incremental_equals_full() {
    ops::seeds_parallel(
        &[
            &RustAdapter,
            &TypeScriptAdapter,
            &MarkdownAdapter,
            &GoAdapter,
            &JavaAdapter,
            &PythonAdapter,
        ],
        "mixed-tier1",
        "mixed_tier1_incremental",
    )
    .unwrap();
}
