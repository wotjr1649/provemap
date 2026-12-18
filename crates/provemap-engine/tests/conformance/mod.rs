//! The runner, the adapters and their fixtures, shared by the conformance test binaries (`conformance_rows`, `conformance_seeded`,
//! `conformance_mixed_seeded`, `conformance_mixed_tier1_seeded`, `conformance_matrix`, `conformance_matrix_tier1`, `conformance_matrix_mixed`): each binary
//! is one lane. The matrix and mixed seeded binaries each hold no more CPU-bound tests than four cores carry, so that the longest test is the only one, or one of few, in its process (owner item 11); `conformance_seeded` (7 tests) and `conformance_rows` are not split that way. A binary uses part of this code, so the unused part must not warn there.
#![allow(dead_code)]

pub mod adapter;
pub mod b5;
pub mod go_adapter;
pub mod java_adapter;
pub mod javascript_adapter;
pub mod markdown_adapter;
pub mod ops;
pub mod python_adapter;
pub mod rows;
pub mod rust_adapter;
pub mod typescript_adapter;
