//! The name of the in-repository data directory and its aliases (docs/architecture.md §2, §3; spec B10(b)).
//!
//! Self-contained on purpose: discovery, the TypeScript package scan, the watcher and (later) the git index reader all
//! ask the same question, and none of them may answer it differently.

/// Whether one path component names the data directory `.provemap` as Windows would resolve it: the name is cut at the first
/// `:` (an NTFS alternate data stream, so `.provemap:x` is written inside it), trailing dots and spaces are
/// dropped (Win32 ignores them), and what is left is `.provemap` in any ASCII case, or its 8.3 alias `PROVEM~<digits>`.
///
/// Documented limits: the hashed short names NTFS uses after four collisions are not covered; the letters of
/// `.provemap` have no non-ASCII code point that NTFS upcases to them (a test enumerates the BMP to pin it).
pub fn is_data_name(name: &[u8]) -> bool {
    let cut = name.iter().position(|b| *b == b':').unwrap_or(name.len());
    let mut name = &name[..cut];
    while let [rest @ .., b'.' | b' '] = name {
        name = rest;
    }
    if name.eq_ignore_ascii_case(b".provemap") {
        return true;
    }
    match name.split_at_checked(7) {
        Some((head, tail)) => {
            head.eq_ignore_ascii_case(b"PROVEM~")
                && !tail.is_empty()
                && tail.iter().all(u8::is_ascii_digit)
        }
        None => false,
    }
}

/// [`is_data_name`] for a string component.
pub fn is_data_component(name: &str) -> bool {
    is_data_name(name.as_bytes())
}

/// Whether any component of a path (separated by `/` or ``) is a data name.
pub fn has_data_component(path: &str) -> bool {
    path.split(['/', '\\']).any(is_data_component)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_spellings_of_the_name_match() {
        for yes in [
            ".provemap",
            ".PROVEMAP",
            ".ProveMap",
            ".provemap.",
            ".provemap. .",
            ".provemap ",
            ".provemap:stream",
            ".provemap::$DATA",
            ".PROVEMAP.:x",
            "PROVEM~1",
            "provem~12",
            "PROVEM~1.",
            "PROVEM~1:x",
            "PROVEM~0000000000",
        ] {
            assert!(is_data_component(yes), "{yes:?}");
        }
    }

    #[test]
    fn other_names_do_not() {
        for no in [
            "",
            ".",
            "..",
            ":x",
            "provemap",
            ".provemapx",
            "x.provemap",
            ".provema",
            ".provemap.bak",
            "PROVEM~",
            "PROVEM~a",
            "PROVEM~1a",
            "PROVEM~1.x",
            "PROVEM1",
            "PROVE~1",
            " .provemap",
            ".provem~1",
            "git~1",
        ] {
            assert!(!is_data_component(no), "{no:?}");
        }
    }

    #[test]
    fn a_path_matches_at_any_depth_and_with_either_separator() {
        assert!(has_data_component("a/b/.provemap/c"));
        assert!(has_data_component(r"a\PROVEM~1\x"));
        assert!(has_data_component(".provemap"));
        assert!(!has_data_component("a/provemap/b"));
    }

    /// Nothing but ASCII `p r o v e m a` upcases or folds to the letters of the name, so a byte-wise ASCII
    /// comparison is what NTFS's case table gives (BMP enumeration; NTFS uses simple upcase).
    #[test]
    fn no_other_bmp_character_folds_to_the_letters_of_the_name() {
        for c in (0u32..=0xFFFF).filter_map(char::from_u32) {
            if c.is_ascii() {
                continue;
            }
            let mut up = c.to_uppercase();
            if let (Some(u), None) = (up.next(), up.next()) {
                assert!(
                    !u.is_ascii() || !"PROVEMA".contains(u),
                    "U+{:04X} upcases to {u}",
                    c as u32
                );
            }
        }
    }
}
