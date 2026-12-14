//! The provemap engine: discovery, parsing, extraction, resolution and storage of the code and docs graph
//! (docs/architecture.md).

pub mod confine;
pub mod data_dir;
pub mod data_name;
pub mod detect;
pub mod discover;
pub mod fresh;
pub mod git_index;
pub mod index;
pub mod markdown;
pub mod model;
mod pin;
mod placement;
pub mod rust;
pub mod store;
pub mod toy;
pub mod typescript;
pub mod watch;
