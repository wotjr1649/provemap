//! Revision-15 fixture support for crate-private tests (the counterpart of tests/common for integration tests).

use std::path::{Path, PathBuf};

/// A new fixture directory under %TEMP%, whose volume must keep 8.3 short names. Its name is unique to this run and an
/// existing directory is never reused or removed; a test removes its fixture only after all its assertions passed.
pub(crate) fn temp_fixture(name: &str) -> PathBuf {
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

/// Writes what a test observed, before it asserts, next to the fixture's inputs; a write error is ignored.
pub(crate) fn evidence(base: &Path, text: &str) {
    let _ = std::fs::write(base.join("evidence.txt"), text);
}

/// Sets a file's content while keeping its size and modification time, and checks that both were kept.
pub(crate) fn rewrite_same_stat(path: &Path, text: &str) {
    let before = std::fs::metadata(path).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before.modified().unwrap())
        .unwrap();
    let after = std::fs::metadata(path).unwrap();
    assert_eq!(before.len(), after.len(), "{path:?}");
    assert_eq!(
        before.modified().unwrap(),
        after.modified().unwrap(),
        "{path:?}"
    );
}

/// The final component of the 8.3 short form of `path`, or its long name when it has none.
pub(crate) fn short_name(path: &Path) -> String {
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
pub(crate) fn set_short_name(path: &Path, name: &str) {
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
