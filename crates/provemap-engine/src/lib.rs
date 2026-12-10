//! The provemap engine: discovery, parsing, extraction, resolution and storage of the code and docs graph
//! (docs/architecture.md).

pub mod confine;
pub mod data_dir;
pub mod discover;
pub mod fresh;
pub mod index;
pub mod model;
pub mod rust;
pub mod store;
#[cfg(all(test, windows))]
mod test_fixtures;
pub mod toy;
pub mod typescript;
pub mod watch;
