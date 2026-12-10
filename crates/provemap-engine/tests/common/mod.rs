//! Helpers shared by the indexing tests.
#![allow(dead_code)]

use provemap_engine::confine::Root;
use provemap_engine::index::{Extractor, Indexer};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, Writer};
use provemap_engine::toy::Toy;
use provemap_engine::typescript::TypeScript;
use std::path::{Path, PathBuf};

/// A new fixture directory under %TEMP%, whose volume must keep 8.3 short names for revision-15 fixtures. Its name is
/// unique to this run and an existing directory is never reused or removed; a test removes its fixture only after all
/// its assertions passed, so a failing run keeps its inputs.
pub fn temp_fixture(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!(
        "provemap-r15-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir(&d).unwrap();
    d
}

/// Writes what a test observed, before it asserts, next to the fixture's inputs. A write error is ignored so it never
/// replaces the test's own failure.
pub fn evidence(base: &Path, text: &str) {
    let _ = std::fs::write(base.join("evidence.txt"), text);
}

/// The final component of the 8.3 short form of `path`, or its long name when it has none.
#[cfg(windows)]
pub fn short_name(path: &Path) -> String {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: wide is NUL-terminated and buf holds buf.len() writable u16s.
    let len = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
            wide.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    assert!(
        len > 0 && len < buf.len(),
        "GetShortPathNameW({path:?}): {}",
        std::io::Error::last_os_error()
    );
    let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    short.file_name().unwrap().to_str().unwrap().to_string()
}

/// Sets the 8.3 short name of an owned fixture file or directory, or removes it when `name` is empty, through a
/// handle opened with DELETE access and FILE_FLAG_BACKUP_SEMANTICS; then checks the alias state the call left.
#[cfg(windows)]
pub fn set_short_name(path: &Path, name: &str) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, SetFileShortNameW,
    };

    let handle = std::fs::File::options()
        .access_mode(DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the owned fixture handle is open and wide is NUL-terminated.
    let result = unsafe { SetFileShortNameW(handle.as_raw_handle(), wide.as_ptr()) };
    assert_ne!(
        result,
        0,
        "SetFileShortNameW({path:?}, {name:?}): {}",
        std::io::Error::last_os_error()
    );
    drop(handle);
    let long = path.file_name().unwrap().to_str().unwrap();
    let expected = if name.is_empty() { long } else { name };
    let observed = short_name(path);
    assert!(
        observed.eq_ignore_ascii_case(expected),
        "{path:?} has short name {observed:?}, expected {expected:?}"
    );
}

/// The volume serial number and 128-bit file ID (FileIdInfo) of an owned fixture file or directory.
#[cfg(windows)]
pub fn file_id(path: &Path) -> (u64, [u8; 16]) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FileIdInfo,
        GetFileInformationByHandleEx,
    };

    let handle = std::fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap();
    let mut info = std::mem::MaybeUninit::<FILE_ID_INFO>::zeroed();
    // SAFETY: the handle is open and info is writable for size_of::<FILE_ID_INFO>() bytes.
    let result = unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileIdInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    assert_ne!(
        result,
        0,
        "GetFileInformationByHandleEx({path:?}): {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: the call succeeded and filled the structure.
    let info = unsafe { info.assume_init() };
    (info.VolumeSerialNumber, info.FileId.Identifier)
}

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
