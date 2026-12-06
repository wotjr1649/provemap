//! Read your writes with `fresh_paths` (docs/architecture.md §5): the reader hashes the paths a caller just
//! changed and waits until the index holds those contents.

use crate::confine::{Root, fold_case};
use crate::discover::Rules;
use crate::index::{Look, hash, look};
use crate::store::{self, Answer, MAX_WAIT, MinVersion, POLL, Reader, StoreError};
use rusqlite::{Connection, OptionalExtension};
use std::time::{Duration, Instant};

/// At most this many `fresh_paths` per call (architecture §10).
pub const MAX_FRESH_PATHS: usize = 16;

/// What `fresh_paths` found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Freshness {
    /// Paths whose content still differs from the index when the answer was read.
    pub pending: Vec<String>,
    /// Ignored, refused or skipped paths, with the reason; never waited for.
    pub skipped: Vec<(String, String)>,
}

/// Expected index state per path: `Some(hash)` for a file, `None` for a path that must not be indexed.
type Expected = Vec<(String, Option<String>)>;

fn pending_of(conn: &Connection, expected: &Expected) -> store::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT hash FROM files WHERE path = ?1")?;
    let mut pending = Vec::new();
    for (rel, want) in expected {
        let have: Option<String> = stmt.query_row([rel], |r| r.get(0)).optional()?;
        if have != *want {
            pending.push(rel.clone());
        }
    }
    Ok(pending)
}

/// Like [`Reader::read_min`], but also waits (up to `wait`, at most 2 s) until every readable path in `paths` has
/// its current content in the index. `reached` is true only when `min` (if any) is reached and nothing is pending.
pub fn read_fresh<T>(
    reader: &mut Reader,
    root: &Root,
    paths: &[String],
    min: Option<&MinVersion>,
    wait: Duration,
    query: impl FnOnce(&Connection) -> store::Result<T>,
) -> store::Result<(Answer<T>, Freshness)> {
    if paths.len() > MAX_FRESH_PATHS {
        return Err(StoreError::Invalid(format!(
            "at most {MAX_FRESH_PATHS} fresh_paths"
        )));
    }
    let mut rules = Rules::new(root);
    let mut expected = Expected::new();
    let mut skipped = Vec::new();
    for p in paths {
        let rel = match root.to_rel(p) {
            Ok(rel) => rel,
            Err(r) => {
                skipped.push((p.clone(), r.as_str().to_string()));
                continue;
            }
        };
        match look(root, &mut rules, &rel)? {
            Look::Present(f) => {
                let h = hash(&f.bytes);
                expected.push((f.rel, Some(h)));
            }
            Look::Absent => expected.push((rel, None)),
            Look::Ignored => skipped.push((rel, "ignored".to_string())),
            Look::Skipped(reason) => skipped.push((rel, reason.to_string())),
            Look::Binary { .. } => skipped.push((rel, "binary".to_string())),
        }
    }
    if cfg!(windows) {
        // an absent path must not be indexed under any spelling the file system takes for it
        let absent: Vec<String> = expected
            .iter()
            .filter(|(_, h)| h.is_none())
            .map(|(r, _)| r.clone())
            .collect();
        let others = reader.read(|c| {
            let mut stmt =
                c.prepare("SELECT path FROM files WHERE length(path) = length(?1) AND path <> ?1")?;
            let mut v = Vec::new();
            for rel in &absent {
                let folded = fold_case(rel);
                for p in stmt.query_map([rel], |r| r.get::<_, String>(0))? {
                    let p = p?;
                    if fold_case(&p) == folded {
                        v.push((p, None));
                    }
                }
            }
            Ok(v)
        })?;
        expected.extend(others.value);
    }
    let min_reached = |epoch: &str, version: u64| {
        min.is_none_or(|m| epoch == m.db_epoch && version >= m.graph_version)
    };
    let deadline = Instant::now() + wait.min(MAX_WAIT);
    loop {
        let state = reader.read(|c| pending_of(c, &expected))?;
        let other_epoch = min.is_some_and(|m| m.db_epoch != state.db_epoch);
        if (state.value.is_empty() && min_reached(&state.db_epoch, state.graph_version))
            || other_epoch
            || Instant::now() >= deadline
        {
            break;
        }
        std::thread::sleep(POLL);
    }
    let answer = reader.read(|c| Ok((pending_of(c, &expected)?, query(c)?)))?;
    let reached = answer.value.0.is_empty() && min_reached(&answer.db_epoch, answer.graph_version);
    let (pending, value) = answer.value;
    Ok((
        Answer {
            db_epoch: answer.db_epoch,
            graph_version: answer.graph_version,
            reached: Some(reached),
            value,
        },
        Freshness { pending, skipped },
    ))
}
