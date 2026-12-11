//! Helpers shared by the indexing tests.
#![allow(dead_code)]

use provemap_engine::confine::Root;
use provemap_engine::index::{Dispatch, Extraction, Extractor, Indexer, SiteRow};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, Writer};
use provemap_engine::toy::Toy;
use provemap_engine::typescript::TypeScript;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// A fresh directory under the target tmp dir, with a non-ASCII component.
pub fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("색인")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn put(root: &Path, rel: &str, bytes: impl AsRef<[u8]>) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

/// Sets a file's content while keeping its size and modification time, so only a sweep that hashes every file sees it.
pub fn rewrite_keeping_stats(path: &Path, text: &str) {
    let mtime = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

pub fn indexer(root: &Path, data: &Path) -> Indexer<Toy> {
    indexer_with(root, data, Toy)
}

pub fn rust_indexer(root: &Path, data: &Path) -> Indexer<Rust> {
    indexer_with(root, data, Rust)
}

pub fn ts_indexer(root: &Path, data: &Path) -> Indexer<TypeScript> {
    indexer_with(root, data, TypeScript::default())
}

pub fn indexer_with<E: Extractor>(root: &Path, data: &Path, extractor: E) -> Indexer<E> {
    let _ = std::fs::remove_dir_all(data);
    copy_empty_store(data);
    let writer = Writer::open(data).unwrap().expect("lease");
    Indexer::new(Root::new(root).unwrap(), writer, extractor)
}

/// Puts an empty store in `data`: a byte copy of what `Writer::open` makes in an empty directory (made once per test process by that
/// call, then closed), so the schema creation is not paid by every full build. The writer opened on it is the one that opened a new
/// directory, and the build that follows starts from a store with no version, as before.
fn copy_empty_store(data: &Path) {
    static EMPTY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let template = EMPTY.get_or_init(|| {
        let dir = tmp(&format!("empty-store-{}", std::process::id()));
        drop(Writer::open(&dir).unwrap().expect("lease"));
        dir
    });
    std::fs::create_dir_all(data).unwrap();
    for entry in std::fs::read_dir(template).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), data.join(entry.file_name())).unwrap();
    }
}

pub fn raw_dump(data: &Path) -> String {
    Reader::open(data).unwrap().read(store::dump).unwrap().value
}

pub fn dump(data: &Path) -> String {
    Reader::open(data)
        .unwrap()
        .read(|conn| {
            store::completion(conn)?.require_ready()?;
            store::dump(conn)
        })
        .unwrap()
        .value
}

/// The dump of a fresh full build of `root` in its own data directory.
pub fn full_dump(root: &Path, data: &Path) -> String {
    let mut ix = indexer(root, data);
    ix.sweep().unwrap();
    drop(ix);
    dump(data)
}

/// The same with the Rust extractor.
pub fn rust_full_dump(root: &Path, data: &Path) -> String {
    let mut ix = rust_indexer(root, data);
    ix.sweep().unwrap();
    drop(ix);
    dump(data)
}

/// The same with the TypeScript extractor.
pub fn ts_full_dump(root: &Path, data: &Path) -> String {
    let mut ix = ts_indexer(root, data);
    ix.sweep().unwrap();
    drop(ix);
    dump(data)
}

/// A second test language with the toy's kind names: '.toy2' files, 'def NAME' and 'use NAME', resolved by name among its
/// own definitions only (the way a correct resolver of a second language reads the graph).
pub struct Toy2;

impl Extractor for Toy2 {
    fn name(&self) -> &'static str {
        "toy2"
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        path.ends_with(".toy2").then_some("toy2")
    }
    fn extract(&self, _language: &str, path: &str, text: &str) -> Extraction {
        Toy.extract("toy", path, text)
    }
    fn resolve(
        &self,
        conn: &Connection,
        site: &SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        use provemap_engine::model::{Edge, EdgeKind, Reason, Status, SymbolKey};
        let mut stmt = conn.prepare(
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE kind = 'toy_def' AND name = ?1 AND language = 'toy2'
             ORDER BY path, item_start, ordinal",
        )?;
        let targets: Vec<SymbolKey> = stmt
            .query_map([&site.name], |r| {
                Ok(SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let (status, reason, targets) = match targets.len() {
            0 => (Status::Unresolved, Some(Reason::NoSuchTarget), vec![]),
            1 => (Status::Resolved, None, targets),
            _ => (Status::Candidate, None, targets),
        };
        Ok(Edge {
            site: site.key.clone(),
            kind: EdgeKind::References,
            status,
            reason,
            decider: "toy2.name".into(),
            count: None,
            targets,
        })
    }
}

/// The toy pair under [Dispatch]: '.toy' and '.toy2' partitions in one graph.
pub fn toy_pair() -> Dispatch {
    Dispatch::new(vec![Box::new(Toy), Box::new(Toy2)])
}

pub fn pair_indexer(root: &Path, data: &Path) -> Indexer<Dispatch> {
    indexer_with(root, data, toy_pair())
}

/// The dump of a fresh full build of the toy pair.
pub fn pair_full_dump(root: &Path, data: &Path) -> String {
    let mut ix = pair_indexer(root, data);
    ix.sweep().unwrap();
    drop(ix);
    dump(data)
}
