//! Language conformance (design 2.4, spec B3, row 4), the mixed seeded lane: both languages' mutations in one script on the mixed fixture and on the JavaScript
//! transition fixture. The Tier 1 mixed fixture's seeded test has its own binary (`conformance_mixed_tier1_seeded`): a seeded test uses every core, so each of
//! the three is held in a binary with at most one other (owner item 11, the 60-second rule, B11).

mod common;
mod conformance;

use conformance::javascript_adapter::JavaScriptAdapter;
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::ops;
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

/// The JavaScript transition fixture: JavaScript beside Rust, TypeScript and Markdown, where the TypeScript resolver reads the ambient
/// modules and the references of JavaScript files (tier-1 adapter contract §3, "JavaScript ownership transition").
#[test]
fn mixed_js_incremental_equals_full() {
    ops::seeds_parallel(
        &[
            &RustAdapter,
            &TypeScriptAdapter,
            &MarkdownAdapter,
            &JavaScriptAdapter,
        ],
        "mixed-js",
        "mixed_js_incremental",
    )
    .unwrap();
}
