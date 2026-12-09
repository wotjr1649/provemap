//! Helpers shared by the indexing tests.
#![allow(dead_code)]

use provemap_engine::confine::Root;
use provemap_engine::index::{Extractor, Indexer};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, Writer};
use provemap_engine::toy::Toy;
use provemap_engine::typescript::TypeScript;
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

fn indexer_with<E: Extractor>(root: &Path, data: &Path, extractor: E) -> Indexer<E> {
    let _ = std::fs::remove_dir_all(data);
    let writer = Writer::open(data).unwrap().expect("lease");
    Indexer::new(Root::new(root).unwrap(), writer, extractor)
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
