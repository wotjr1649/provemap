//! Language conformance (design 2.4, spec B3, row 4), the one-rule-off lane of the Tier 1 languages: Go, Java, JavaScript and Python (split from
//! `conformance_matrix` for the 60-second rule, B11).

mod common;
mod conformance;

use conformance::adapter::Adapter;
use conformance::go_adapter::GoAdapter;
use conformance::java_adapter::JavaAdapter;
use conformance::javascript_adapter::JavaScriptAdapter;
use conformance::ops;
use conformance::python_adapter::PythonAdapter;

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
