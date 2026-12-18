//! Language conformance (design 2.4, spec B3, row 4), the seeded lane of one language each: B4 on its fixture, 50 seeds, every operation
//! checked against a full build. The mixed fixture's seeded test has its own binary (`conformance_mixed_seeded`).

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

#[test]
fn markdown_incremental_equals_full() {
    ops::seeds_parallel(&[&MarkdownAdapter], "markdown", "markdown_incremental").unwrap();
}

#[test]
fn go_incremental_equals_full() {
    ops::seeds_parallel(&[&GoAdapter], "go", "go_incremental").unwrap();
}

#[test]
fn java_incremental_equals_full() {
    ops::seeds_parallel(&[&JavaAdapter], "java", "java_incremental").unwrap();
}

#[test]
fn javascript_incremental_equals_full() {
    ops::seeds_parallel(
        &[&JavaScriptAdapter],
        "javascript",
        "javascript_incremental",
    )
    .unwrap();
}

#[test]
fn python_incremental_equals_full() {
    ops::seeds_parallel(&[&PythonAdapter], "python", "python_incremental").unwrap();
}

#[test]
fn rust_incremental_equals_full() {
    ops::seeds_parallel(&[&RustAdapter], "rust", "rust_incremental").unwrap();
}

#[test]
fn typescript_incremental_equals_full() {
    ops::seeds_parallel(
        &[&TypeScriptAdapter],
        "typescript",
        "typescript_incremental",
    )
    .unwrap();
}
