//! Language conformance (design 2.4, spec B3, row 4), the one-rule-off lane: the mutation matrix of each fixture as data (owner Q6).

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
fn go_mutation_matrix() {
    ops::matrix(
        &[&GoAdapter],
        "go",
        "go_mutation",
        &GoAdapter.mutation_rules(),
    );
}

#[test]
fn java_mutation_matrix() {
    ops::matrix(
        &[&JavaAdapter],
        "java",
        "java_mutation",
        &JavaAdapter.mutation_rules(),
    );
}

#[test]
fn javascript_mutation_matrix() {
    ops::matrix(
        &[&JavaScriptAdapter],
        "javascript",
        "javascript_mutation",
        &JavaScriptAdapter.mutation_rules(),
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
