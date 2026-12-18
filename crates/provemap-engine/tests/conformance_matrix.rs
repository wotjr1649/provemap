//! Language conformance (design 2.4, spec B3, row 4), the one-rule-off lane: the mutation matrix of each fixture as data (owner Q6). This binary holds the
//! Rust, TypeScript and Markdown group; the Tier 1 languages and the Tier 1 mixed fixtures have their own binaries (`conformance_matrix_tier1`,
//! `conformance_matrix_mixed`), so that no binary holds more CPU-bound tests than four cores carry (the 60-second rule, B11).

mod common;
mod conformance;

use conformance::adapter::{Adapter, Rule};
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::ops;
use conformance::rust_adapter::RustAdapter;
use conformance::typescript_adapter::TypeScriptAdapter;

#[test]
fn markdown_mutation_matrix() {
    ops::matrix(
        &[&MarkdownAdapter],
        "markdown",
        "markdown_mutation",
        &MarkdownAdapter.mutation_rules(),
    );
}

#[test]
fn rust_mutation_matrix() {
    ops::matrix(
        &[&RustAdapter],
        "rust",
        "rust_mutation",
        &RustAdapter.mutation_rules(),
    );
}

#[test]
fn typescript_mutation_matrix() {
    ops::matrix(
        &[&TypeScriptAdapter],
        "typescript",
        "typescript_mutation",
        &TypeScriptAdapter.mutation_rules(),
    );
}

/// The mixed lane runs Rust's matrix: Rust's witnesses stay visible under per-partition reach, and rules 1 to 5 must fail a seed (rule 6: no witness in the fixture, owner item 10).
#[test]
fn mixed_mutation_matrix() {
    let rules: Vec<(u8, Rule)> = RustAdapter.mutation_rules();
    ops::matrix(
        &[&RustAdapter, &TypeScriptAdapter, &MarkdownAdapter],
        "mixed",
        "mixed_mutation",
        &rules,
    );
}
