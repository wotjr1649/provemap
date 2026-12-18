//! Language conformance (design 2.4, spec B3), the rows lane: rows 1 to 3 and 6 of each adapter on its own fixture, the mixed rows (composition,
//! extract, resolve, partitions alone) and B5 rebuild identity (Windows). The runner, adapters and fixtures are in tests/conformance/.

mod common;
mod conformance;

use conformance::adapter::{Adapter, Outcome};
#[cfg(windows)]
use conformance::b5;
use conformance::go_adapter::GoAdapter;
use conformance::java_adapter::JavaAdapter;
use conformance::javascript_adapter::JavaScriptAdapter;
use conformance::markdown_adapter::MarkdownAdapter;
use conformance::python_adapter::PythonAdapter;
use conformance::rows;
use conformance::rust_adapter::RustAdapter;
use conformance::typescript_adapter::TypeScriptAdapter;

fn adapters() -> Vec<Box<dyn Adapter>> {
    vec![
        Box::new(RustAdapter),
        Box::new(TypeScriptAdapter),
        Box::new(MarkdownAdapter),
    ]
}

/// Rows 1 to 3 and 6 of one adapter on its own fixture, alone.
fn alone_rows(adapter: &dyn Adapter) -> Vec<(&'static str, Outcome)> {
    vec![
        ("parse", rows::parse(adapter)),
        ("extract", rows::extract(adapter)),
        ("resolve", rows::resolve(adapter)),
        ("query", rows::query(adapter)),
    ]
}

/// A row may pass or be pending on a later step; a failure names its inputs.
#[track_caller]
fn assert_rows(who: &str, rows: &[(&'static str, Outcome)]) -> Vec<(&'static str, &'static str)> {
    let mut pending = vec![];
    for (row, outcome) in rows {
        match outcome {
            Outcome::Pass => {}
            Outcome::Pending(step) => pending.push((*row, *step)),
            Outcome::Fail(why) => panic!("{who}: row {row} failed: {why}"),
        }
    }
    pending
}

#[test]
fn markdown_rows_parse_extract_resolve() {
    let pending = assert_rows("markdown", &alone_rows(&MarkdownAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn rust_rows_parse_extract_resolve() {
    let pending = assert_rows("rust", &alone_rows(&RustAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn go_rows_parse_extract_resolve() {
    let pending = assert_rows("go", &alone_rows(&GoAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn java_rows_parse_extract_resolve() {
    let pending = assert_rows("java", &alone_rows(&JavaAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn javascript_rows_parse_extract_resolve() {
    let pending = assert_rows("javascript", &alone_rows(&JavaScriptAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn python_rows_parse_extract_resolve() {
    let pending = assert_rows("python", &alone_rows(&PythonAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn typescript_rows_parse_extract_resolve() {
    let pending = assert_rows("typescript", &alone_rows(&TypeScriptAdapter));
    assert!(pending.is_empty(), "{pending:?}");
}

#[test]
fn mixed_rows_extract_resolve_and_partitions_alone() {
    let all = adapters();
    let refs: Vec<&dyn Adapter> = all.iter().map(|a| &**a).collect();
    let rows = vec![
        ("composition", rows::composition(&refs)),
        ("extract", rows::mixed_extract(&refs)),
        ("resolve", rows::mixed_resolve(&refs)),
        ("partitions alone", rows::partitions_alone(&refs)),
        ("query", rows::mixed_query(&refs)),
    ];
    assert!(assert_rows("mixed", &rows).is_empty());
}

#[cfg(windows)]
#[test]
fn b5_rebuild_identity() {
    b5::run();
}
