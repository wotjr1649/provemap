//! Language conformance (design 2.4, spec B3): one runner, one adapter per language. The runner knows only how to build a
//! tree, index it with an adapter's extractor alone or inside `Dispatch`, compare dumps and apply file operations; fixtures,
//! expectations, edit generators and the mutation matrix live in the adapters and under tests/fixtures/<name>/.
//!
//! Rows: 1 parse, 2 extract, 3 resolve, 4 incremental equals full (50 seeds) with the one-rule-off lane, 5 rebuild identity
//! (B5, Windows), 6 query (pending until S7).

mod common;

mod conformance {
    pub mod adapter;
    pub mod b5;
    pub mod ops;
    pub mod rows;
    pub mod rust_adapter;
    pub mod typescript_adapter;
}

use conformance::adapter::{Adapter, Outcome, Rule};
use conformance::rust_adapter::RustAdapter;
use conformance::typescript_adapter::TypeScriptAdapter;
use conformance::{b5, ops, rows};

fn adapters() -> Vec<Box<dyn Adapter>> {
    vec![Box::new(RustAdapter), Box::new(TypeScriptAdapter)]
}

/// Rows 1 to 3 and 6 of one adapter on its own fixture, alone.
fn alone_rows(adapter: &dyn Adapter) -> Vec<(&'static str, Outcome)> {
    vec![
        ("parse", rows::parse(adapter)),
        ("extract", rows::extract(adapter)),
        ("resolve", rows::resolve(adapter)),
        ("query", rows::query()),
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
fn rust_rows_parse_extract_resolve() {
    let pending = assert_rows("rust", &alone_rows(&RustAdapter));
    assert_eq!(pending, [("query", "S7")]);
}

#[test]
fn typescript_rows_parse_extract_resolve() {
    let pending = assert_rows("typescript", &alone_rows(&TypeScriptAdapter));
    assert_eq!(pending, [("query", "S7")]);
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
    ];
    assert!(assert_rows("mixed", &rows).is_empty());
}

#[test]
fn rust_incremental_equals_full() {
    ops::seeds(&[&RustAdapter], "rust", "rust_incremental").unwrap();
}

#[test]
fn typescript_incremental_equals_full() {
    ops::seeds(
        &[&TypeScriptAdapter],
        "typescript",
        "typescript_incremental",
    )
    .unwrap();
}

/// B2(d), B4 on the fixture: both languages' mutations in one script, every operation checked against a full build.
#[test]
fn mixed_incremental_equals_full() {
    ops::seeds(
        &[&RustAdapter, &TypeScriptAdapter],
        "mixed",
        "mixed_incremental",
    )
    .unwrap();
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
        &[&RustAdapter, &TypeScriptAdapter],
        "mixed",
        "mixed_mutation",
        &rules,
    );
}

#[cfg(windows)]
#[test]
fn b5_rebuild_identity() {
    b5::run();
}
