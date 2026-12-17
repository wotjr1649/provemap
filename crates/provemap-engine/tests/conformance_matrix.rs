//! Language conformance (design 2.4, spec B3, row 4), the one-rule-off lane: the mutation matrix of each fixture as data (owner Q6).

mod common;
mod conformance;

use conformance::adapter::{Adapter, Rule};
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::ops;
use conformance::python_adapter::PythonAdapter;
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
fn python_mutation_matrix() {
    ops::matrix(
        &[&PythonAdapter],
        "python",
        "python_mutation",
        &PythonAdapter.mutation_rules(),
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

/// The Tier 1 fixture runs only the rules Python's own table marks `MustFail` (1 and 2): they have Python witnesses in it. Rules 3 to 5
/// are Rust's and TypeScript's, already required to fail a seed by `rust_mutation_matrix`, `typescript_mutation_matrix` and
/// `mixed_mutation_matrix`, so repeating them here (the three slowest lanes) only re-ran the same witnesses (deviation 8).
#[test]
fn mixed_tier1_mutation_matrix() {
    let rules: Vec<(u8, Rule)> = PythonAdapter
        .mutation_rules()
        .into_iter()
        .filter(|(_, expect)| *expect == Rule::MustFail)
        .collect();
    ops::matrix(
        &[
            &RustAdapter,
            &TypeScriptAdapter,
            &MarkdownAdapter,
            &PythonAdapter,
        ],
        "mixed-tier1",
        "mixed_tier1_mutation",
        &rules,
    );
}
