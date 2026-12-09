//! Indexing a corpus with provemap's engine, for the comparisons.

use std::path::Path;

use anyhow::{Context, Result};
use provemap_engine::confine::Root;
use provemap_engine::index::{Extractor, Indexer};
use provemap_engine::store::{Reader, Writer, completion};

use crate::a1::{Edge, Target};

/// A full build of `tree` in a scratch data directory, then every edge with its targets' name spans, and how long the
/// build took.
pub fn edges<E: Extractor>(tree: &Path, extractor: E) -> Result<(Vec<Edge>, std::time::Duration)> {
    let data = std::env::temp_dir().join(format!("provemap-eval-a1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let mut took = std::time::Duration::ZERO;
    let result = (|| -> Result<Vec<Edge>> {
        let writer =
            Writer::open(&data)?.context("another writer holds the scratch data directory")?;
        let started = std::time::Instant::now();
        let mut ix = Indexer::new(Root::new(tree)?, writer, extractor);
        ix.sweep()?;
        took = started.elapsed();
        drop(ix);
        let answer = Reader::open(&data)?.read(|conn| {
            completion(conn)?.require_ready()?;
            let mut stmt = conn.prepare(
                "SELECT e.site_path, e.site_start, e.site_end, e.status, e.reason, s.path, s.name_start, s.name_end
                 FROM edges e LEFT JOIN edge_targets t
                   ON t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end
                  AND t.site_kind = e.site_kind
                 LEFT JOIN symbols s
                   ON s.path = t.path AND s.kind = t.kind AND s.qualified_name = t.qualified_name AND s.ordinal = t.ordinal
                 ORDER BY 1, 2, 3, 6, 7",
            )?;
            let mut edges: Vec<Edge> = vec![];
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                ))
            })?;
            for row in rows {
                let (path, start, end, status, reason, tpath, ts, te) = row?;
                let (start, end) = (start as usize, end as usize);
                let target = match (tpath, ts, te) {
                    (Some(p), Some(s), Some(e)) => Some(Target { path: p, start: s as usize, end: e as usize }),
                    _ => None,
                };
                match edges.last_mut() {
                    Some(last) if last.path == path && last.start == start && last.end == end => {
                        last.targets.extend(target)
                    }
                    _ => edges.push(Edge { path, start, end, status, reason, targets: target.into_iter().collect() }),
                }
            }
            Ok(edges)
        })?;
        Ok(answer.value)
    })();
    if result.is_ok() {
        let _ = std::fs::remove_dir_all(&data);
    }
    Ok((result?, took))
}

/// A corpus file's text and its tree-sitter tree (Rust, or TypeScript with its TSX grammar for `.tsx`), for
/// classifying sites (`None` when it cannot be read).
pub fn parse(tree: &Path, path: &str) -> (String, Option<tree_sitter::Tree>) {
    let Ok(bytes) = std::fs::read(tree.join(path)) else {
        return (String::new(), None);
    };
    let text =
        String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned();
    let mut p = tree_sitter::Parser::new();
    let lang = if path.ends_with(".tsx") {
        tree_sitter_typescript::LANGUAGE_TSX
    } else if path.ends_with(".rs") {
        tree_sitter_rust::LANGUAGE
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    };
    if p.set_language(&lang.into()).is_err() {
        return (text, None);
    }
    let t = p.parse(&text, None);
    (text, t)
}

#[cfg(all(test, windows))]
mod tests {
    use super::edges;
    use provemap_engine::typescript::TypeScript;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn a_corpus_with_unavailable_input_returns_no_edges_for_metrics() {
        let tree = std::env::temp_dir().join(format!("provemap-o5-a1-{}", std::process::id()));
        std::fs::create_dir(&tree).unwrap();
        let source = tree.join("a.ts");
        std::fs::write(&source, "export function f() {}\n").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(source)
            .unwrap();
        let result = edges(&tree, TypeScript::default());
        drop(held);
        std::fs::remove_dir_all(&tree).unwrap();

        let error = result.expect_err("an incomplete corpus produced metrics inputs");
        assert!(error.to_string().contains("incomplete index"));
        assert!(error.to_string().contains("a.ts"));
        let data = std::env::temp_dir().join(format!("provemap-eval-a1-{}", std::process::id()));
        std::fs::remove_dir_all(data).unwrap();
    }
}
