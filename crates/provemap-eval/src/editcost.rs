//! Edit fan-out and commit time (plan step P3): how many sites one edit of a definition re-resolves, and how long its
//! commit takes, on a scratch copy of a fetched corpus.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use provemap_engine::confine::Root;
use provemap_engine::index::Indexer;
use provemap_engine::rust::Rust;
use provemap_engine::store::{Reader, completion};

use crate::differential::{Files, items, put, writer};

/// Prints, for every definition named `name` and each edit (a signature change, a rename), the sites re-resolved and
/// the commit times of `reps` repetitions; each edit is reverted, unmeasured, before the next.
pub fn run(tree: &Files, name: &str, reps: usize, scratch: &Path) -> Result<()> {
    let _ = std::fs::remove_dir_all(scratch);
    let (root, data) = (scratch.join("root"), scratch.join("data"));
    for (p, bytes) in tree {
        put(&root, p, bytes)?;
    }
    let mut ix = Indexer::new(Root::new(&root)?, writer(&data)?, Rust);
    let t = Instant::now();
    ix.sweep()?;
    let full = t.elapsed();
    let mut reader = Reader::open(&data)?;
    let sites: i64 = reader
        .read(|c| {
            completion(c)?.require_ready()?;
            Ok(c.query_row("SELECT count(*) FROM sites", [], |r| r.get(0))?)
        })?
        .value;
    println!(
        "full build: {sites} sites, {:.1} ms",
        full.as_secs_f64() * 1e3
    );
    for (path, bytes) in tree.iter().filter(|(p, _)| p.ends_with(".rs")) {
        let text = String::from_utf8_lossy(bytes).into_owned();
        for it in items(&text).into_iter().filter(|it| it.name == name) {
            let line = text[..it.name_at].matches('\n').count() + 1;
            let own: i64 = reader
                .read(|c| {
                    completion(c)?.require_ready()?;
                    Ok(
                        c.query_row("SELECT count(*) FROM sites WHERE path = ?1", [path], |r| {
                            r.get(0)
                        })?,
                    )
                })?
                .value;
            let after = &text[it.name_at + name.len()..];
            let Some(open) = after.find('(').filter(|i| {
                after[..*i].trim().is_empty() || after[..*i].trim_start().starts_with('<')
            }) else {
                continue;
            };
            let at = it.name_at + name.len() + open + 1;
            let sep = if text[at..].trim_start().starts_with(')') {
                ""
            } else {
                ", "
            };
            let edits = [
                (
                    "signature",
                    format!("{}_pm: u8{sep}{}", &text[..at], &text[at..]),
                ),
                (
                    "rename",
                    format!(
                        "{}{name}_pm{}",
                        &text[..it.name_at],
                        &text[it.name_at + name.len()..]
                    ),
                ),
            ];
            for (what, edited) in edits {
                let mut resolved = vec![];
                let mut ms = vec![];
                for _ in 0..reps {
                    put(&root, path, edited.as_bytes())?;
                    let t = Instant::now();
                    let r = ix.update(std::slice::from_ref(path))?;
                    ms.push(t.elapsed().as_secs_f64() * 1e3);
                    reader.read(|c| completion(c)?.require_ready())?;
                    resolved.push(r.resolved);
                    put(&root, path, bytes)?;
                    ix.update(std::slice::from_ref(path))?;
                    reader.read(|c| completion(c)?.require_ready())?;
                }
                ms.sort_by(f64::total_cmp);
                println!(
                    "{path}:{line} {what}: {:?} sites re-resolved ({own} in the edited file, {sites} in all); commit ms median {:.1}, min {:.1}, max {:.1} ({reps} runs)",
                    resolved,
                    ms[ms.len() / 2],
                    ms[0],
                    ms[ms.len() - 1]
                );
            }
        }
    }
    drop((reader, ix));
    let _ = std::fs::remove_dir_all(scratch);
    Ok(())
}
