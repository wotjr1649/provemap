//! The files under the root beside those the graph holds (architecture §8): one walk for each answer, and a query of
//! each file by its path, which for a file a writer holds open, or one with a second hard link, is newer than what the
//! listing of its directory says. Nothing is stored.

use super::source::Warnings;
use super::*;
use crate::confine::{ReadError, mtime_ns};
use crate::discover::{Admission, Rules, refusal_of};
use crate::index::{hash, is_binary};
use rayon::prelude::*;

/// Compares the files the graph holds with those on disk: what was added, removed or changed since the index is noted
/// in `warnings`. A file whose size and write time are as indexed is taken for unchanged, and one that differs in them
/// but not in its content too. Returns the files the walk admits.
pub(super) fn compare(c: &Connection, root: &Root, warnings: &mut Warnings) -> Result<Vec<String>> {
    let mut rules = Rules::new(root);
    let stored: Vec<(String, i64, i64, String)> = c
        .prepare_cached("SELECT path, size, mtime_ns, hash FROM files")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let known: HashSet<&str> = stored.iter().map(|file| file.0.as_str()).collect();
    let (admitted, unlisted) = walk(root, &known, &mut rules, warnings);
    warnings.index_unknown |= rules.tracked_unknown().is_some();
    let listed: HashSet<&str> = admitted.iter().map(String::as_str).collect();
    // what a directory that cannot be listed holds is not said to be gone
    let seen = |path: &str| {
        listed.contains(path) || unlisted.iter().any(|not| path.starts_with(not.as_str()))
    };
    let mut differs: Vec<&str> = stored
        .par_iter()
        .filter(|(path, size, mtime, held)| {
            !seen(path) || changed(root, path, (*size, *mtime), held)
        })
        .map(|(path, ..)| path.as_str())
        .collect();
    let added: Vec<(&str, Option<&str>)> = admitted
        .par_iter()
        .map(String::as_str)
        .filter(|path| !known.contains(path))
        .map(|path| (path, refused(root, path)))
        .collect();
    differs.extend(added.iter().filter(|new| new.1.is_none()).map(|new| new.0));
    warnings.stale |= !differs.is_empty();
    warnings.differs = differs.into_iter().map(str::to_owned).collect();
    // a new file that holds no text holds no use: no answer reads it. One past the cap is read as text (§14)
    let binary: HashSet<String> = (added.iter())
        .filter(|new| new.1 == Some("binary"))
        .map(|new| new.0.to_owned())
        .collect();
    Ok(admitted
        .into_iter()
        .filter(|path| !binary.contains(path))
        .collect())
}

/// Whether a file the graph holds with this size, write time and content is another one now.
fn changed(root: &Root, path: &str, (size, mtime): (i64, i64), held: &str) -> bool {
    let meta = match std::fs::symlink_metadata(root.path().join(path)) {
        Ok(meta) => meta,
        // one that cannot be looked at proves nothing
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    if refusal_of(&meta).is_some() || !meta.is_file() {
        return true;
    }
    if u64::try_from(size) == Ok(meta.len()) && mtime_ns(&meta) == mtime {
        return false;
    }
    !root.read(path).is_ok_and(|file| hash(&file.bytes) == held)
}

/// Why an index would not take a file the graph does not hold, as the index records it; `None` when it would. The one
/// place that decides it of a new file.
pub(super) fn refused(root: &Root, path: &str) -> Option<&'static str> {
    let settings = crate::settings::get();
    let Ok(meta) = std::fs::symlink_metadata(root.path().join(path)) else {
        return Some("missing");
    };
    if let Some(refusal) = refusal_of(&meta) {
        return Some(refusal.as_str());
    }
    if !meta.is_file() {
        return Some("not_a_file");
    }
    if meta.len() > settings.graph.inputs.max_file_bytes {
        return Some("too_large");
    }
    match root.head(path, settings.graph.inputs.binary_probe_bytes) {
        Ok(head) => is_binary(&head).then_some("binary"),
        Err(ReadError::Refused(refusal)) => Some(refusal.as_str()),
        // one that cannot be opened now is one the index has yet to take in
        Err(ReadError::Io(_)) => None,
    }
}

/// The files the ignore rules admit, sorted, and the prefixes of what could not be looked at or listed, which is warned
/// of. Directories only are listed; the rules are asked about a directory and about a file the graph does not hold,
/// from what its directory already is.
fn walk(
    root: &Root,
    known: &HashSet<&str>,
    rules: &mut Rules<'_>,
    warnings: &mut Warnings,
) -> (Vec<String>, Vec<String>) {
    let (mut found, mut unlisted) = (vec![], vec![]);
    // With each directory, whether a rule ignores it. An entry is decided from that, as discovery decides it: asking
    // about its path would decide every directory above it again, which was most of the time of an answer.
    let mut directories = vec![(String::new(), false)];
    while let Some((directory, ignored)) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(root.path().join(&directory)) else {
            warnings.unread(&format!("{directory}/"), "unavailable");
            unlisted.push(if directory.is_empty() {
                directory
            } else {
                directory + "/"
            });
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = if directory.is_empty() {
                name.clone()
            } else {
                format!("{directory}/{name}")
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let is_dir = kind.is_dir();
            // a file the graph holds was admitted; a rule that hides it now is in a file that differs
            if !is_dir && known.contains(path.as_str()) {
                found.push(path);
                continue;
            }
            let (admission, _, ignored) = rules.entry(&path, &name, is_dir, ignored);
            if admission != Admission::Admitted {
                if admission == Admission::Unavailable {
                    let path = if is_dir { format!("{path}/") } else { path };
                    warnings.unread(&path, "unavailable");
                    unlisted.push(path);
                }
                continue;
            }
            if !is_dir {
                found.push(path);
            // a linked or placeholder directory is not entered; its listing already says which it is
            } else if entry.metadata().ok().and_then(|m| refusal_of(&m)).is_none() {
                directories.push((path, ignored));
            }
        }
    }
    found.sort();
    (found, unlisted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_lists_what_the_ignore_rules_admit_at_any_depth() {
        let dir = std::env::temp_dir().join(format!("provemap new files {}", std::process::id()));
        for (path, text) in [
            (".gitignore", "out/\n*.log\n!keep.log\n"),
            ("known.rs", ""),
            ("keep.log", ""),
            ("drop.log", ""),
            ("out/built.rs", ""),
            ("sub/.gitignore", "private.rs\n"),
            ("sub/deep/new.rs", ""),
            ("sub/deep/private.rs", ""),
            ("node_modules/package.js", ""),
            ("nested/.git/HEAD", ""),
            ("nested/other.rs", ""),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let root = Root::new(&dir).unwrap();
        let (found, unlisted) = walk(
            &root,
            &HashSet::new(),
            &mut Rules::new(&root),
            &mut Warnings::default(),
        );
        assert_eq!(
            found,
            [
                ".gitignore",
                "keep.log",
                "known.rs",
                "sub/.gitignore",
                "sub/deep/new.rs"
            ]
        );
        assert!(unlisted.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
