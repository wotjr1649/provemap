//! The provemap engine: discovery, parsing, extraction, resolution and storage of the code and docs graph
//! (docs/architecture.md).

#[cfg(feature = "index-diagnostics")]
#[doc(hidden)]
pub mod diagnostics;

macro_rules! index_measure {
    ($name:literal, $operation:expr) => {{
        #[cfg(feature = "index-diagnostics")]
        let _measurement = $crate::diagnostics::phase($name);
        $operation
    }};
}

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
pub mod query;
pub mod role;
pub mod rust;
pub mod settings;
pub mod store;
pub mod tier1;
pub mod toy;
pub mod typescript;
pub mod watch;

/// Escape invisible repository text before embedding it in an answer (architecture §10).
pub fn display_text(s: &str) -> String {
    static UNSAFE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[\p{Cc}\p{Cf}\p{Co}\p{Cn}\p{Zl}\p{Zp}\p{Zs}\u3164\uFFA0\u2800\uFE00-\uFE0F\x{E0100}-\x{E01EF}&&[^ ]]").unwrap()
    });
    UNSAFE
        .replace_all(s, |c: &regex::Captures<'_>| {
            format!("\\u{{{:X}}}", c[0].chars().next().unwrap() as u32)
        })
        .into_owned()
}
