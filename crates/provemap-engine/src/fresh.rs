//! Read your writes with fresh_paths (docs/architecture.md §5 and §13).

use crate::confine::Root;
use crate::discover::Rules;
use crate::index::{Decoded, Look, decode, hash, look, path_identity};
use crate::store::{self, Answer, Completion, MinVersion, Reader, StoreError};
use rusqlite::{Connection, OptionalExtension};
use std::time::{Duration, Instant};

/// At most this many fresh_paths per call (architecture §10).
pub const MAX_FRESH_PATHS: usize = 16;
/// The longest a query waits for the files it names to be indexed.
pub const MAX_WAIT_MS: u64 = 2000;

/// What fresh_paths found in the answer's graph snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Freshness {
    /// The requested paths whose contents could not be confirmed.
    pub pending: Vec<String>,
    /// Ignored, refused or skipped paths, with the reason; never waited for.
    pub skipped: Vec<(String, String)>,
    /// Global graph health, independent of whether this request reached its requested contents.
    pub completion: Completion,
    /// Admission was unavailable to this call or in the persisted snapshot.
    pub discovery_pending: bool,
}

enum Expected {
    Hash(String),
    Absent,
    Unavailable,
}

fn pending_of(
    conn: &Connection,
    expected: &[(String, Expected)],
    completion: &Completion,
) -> store::Result<Vec<String>> {
    let mut exact = conn.prepare_cached("SELECT path, hash FROM files WHERE path = ?1")?;
    let mut variants = conn.prepare_cached(
        "SELECT path, hash FROM files WHERE length(path) = length(?1) ORDER BY path",
    )?;
    let row = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?));
    let mut pending = Vec::new();
    for (rel, want) in expected {
        let id = path_identity(rel);
        let mut have = exact.query_row([rel], row).optional()?;
        if cfg!(windows) && have.is_none() {
            for candidate in variants.query_map([rel], row)? {
                let (path, hash) = candidate?;
                if path_identity(&path) == id {
                    have = Some((path, hash));
                    break;
                }
            }
        }
        let active = completion
            .queued
            .iter()
            .chain(completion.failed_inputs.keys())
            .chain(&completion.retryable_parses)
            .find(|p| path_identity(p) == id);
        let matches = match want {
            Expected::Hash(want) => have.as_ref().is_some_and(|(_, hash)| hash == want),
            Expected::Absent => have.is_none(),
            Expected::Unavailable => false,
        };
        if !matches || active.is_some() {
            let canonical = have.map(|(path, _)| path).or_else(|| active.cloned());
            pending.push(canonical.unwrap_or_else(|| rel.clone()));
        }
    }
    Ok(pending)
}

/// Like [Reader::read_min], but also checks the caller's single filesystem observation of each path.
pub fn read_fresh<T>(
    reader: &mut Reader,
    root: &Root,
    paths: &[String],
    min: Option<&MinVersion>,
    wait: Duration,
    query: impl FnOnce(&Connection) -> store::Result<T>,
) -> store::Result<(Answer<T>, Freshness)> {
    read_fresh_with(reader, root, paths, min, wait, |c, _| query(c))
}

/// Like [read_fresh], for a query that says in its answer what the graph is behind: it is told what was found of the
/// paths in the snapshot it reads.
pub fn read_fresh_with<T>(
    reader: &mut Reader,
    root: &Root,
    paths: &[String],
    min: Option<&MinVersion>,
    wait: Duration,
    query: impl FnOnce(&Connection, &Freshness) -> store::Result<T>,
) -> store::Result<(Answer<T>, Freshness)> {
    let deadline = Instant::now() + wait.min(Duration::from_millis(MAX_WAIT_MS));
    if paths.len() > MAX_FRESH_PATHS {
        return Err(StoreError::Invalid(format!(
            "at most {MAX_FRESH_PATHS} fresh_paths"
        )));
    }
    #[cfg(feature = "index-diagnostics")]
    let freshness_probe = crate::diagnostics::phase("freshness_disk_probe");
    let mut rules = Rules::new(root);
    let mut expected = Vec::new();
    let mut skipped = Vec::new();
    let mut discovery_observed = rules.exclude_unavailable();
    let mut unavailable = false;
    for p in paths {
        let rel = match root.to_rel(p) {
            Ok(rel) => root.disk_rel(&rel).unwrap_or(rel),
            Err(r) => {
                skipped.push((p.clone(), r.as_str().to_string()));
                continue;
            }
        };
        match look(root, &mut rules, &rel) {
            Look::Present(f) => {
                if matches!(decode(&f.bytes), Decoded::Unsupported) {
                    skipped.push((f.rel, "unsupported_encoding".into()));
                } else {
                    expected.push((f.rel, Expected::Hash(hash(&f.bytes))));
                }
            }
            Look::Absent => expected.push((rel, Expected::Absent)),
            Look::Ignored => skipped.push((rel, "ignored".into())),
            Look::Skipped(reason) => skipped.push((rel, reason.into())),
            Look::Binary { .. } => skipped.push((rel, "binary".into())),
            Look::Unavailable => {
                unavailable = true;
                expected.push((rel, Expected::Unavailable));
            }
            Look::DiscoveryUnavailable => {
                discovery_observed = true;
                expected.push((rel, Expected::Unavailable));
            }
        }
    }
    let min_reached = |epoch: &str, version: u64| {
        min.is_none_or(|m| epoch == m.db_epoch && version >= m.graph_version)
    };
    let state = |conn: &Connection| -> store::Result<(Vec<String>, Completion)> {
        let completion = store::completion(conn)?;
        let pending = pending_of(conn, &expected, &completion)?;
        Ok((pending, completion))
    };
    #[cfg(feature = "index-diagnostics")]
    drop(freshness_probe);
    index_measure!("freshness_poll", {
        while !unavailable && !discovery_observed && Instant::now() < deadline {
            let observed = reader.read(state)?;
            let (pending, completion) = &observed.value;
            if (pending.is_empty() && min_reached(&observed.db_epoch, observed.graph_version))
                || completion.discovery_pending
                || min.is_some_and(|m| m.db_epoch != observed.db_epoch)
            {
                break;
            }
            std::thread::sleep(
                crate::settings::poll().min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    });
    let answer = reader.read(|conn| {
        let (pending, completion) = state(conn)?;
        let freshness = Freshness {
            pending,
            skipped,
            discovery_pending: discovery_observed || completion.discovery_pending,
            completion,
        };
        let value = index_measure!("mcp_answer_snapshot", query(conn, &freshness))?;
        Ok((freshness, value))
    })?;
    let (freshness, value) = answer.value;
    let reached = !freshness.discovery_pending
        && freshness.pending.is_empty()
        && min_reached(&answer.db_epoch, answer.graph_version);
    Ok((
        Answer {
            db_epoch: answer.db_epoch,
            graph_version: answer.graph_version,
            reached: Some(reached),
            value,
        },
        freshness,
    ))
}
