//! The runner, the adapters and their fixtures, shared by the four conformance test binaries (`conformance_rows`, `conformance_seeded`,
//! `conformance_mixed_seeded`, `conformance_matrix`): each binary is one lane, so that no test competes with another lane for the CPUs and the
//! longest test is the only one in its process (owner item 11). A binary uses part of this code, so the unused part must not warn there.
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
