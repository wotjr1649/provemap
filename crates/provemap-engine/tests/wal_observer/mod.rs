//! Physical EOF accounting for the pinned Windows SQLite VFS.
//!
//! winOpen only creates or opens WAL files. winWrite calls WriteFile per attempt, and
//! winTruncate calls SetEndOfFile even for rounded SIZE_HINT preallocation. SHM can also
//! write, truncate and map through the same table, using its own separately tracked file.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard, OnceLock};

use rusqlite::{Connection, ffi};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PATH_NOT_FOUND, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, SetLastError,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OVERLAPPED, FILE_ID_INFO, FILE_SHARE_DELETE, FileIdInfo, GetFileAttributesExW,
    GetFileExInfoStandard, GetFileInformationByHandleEx, GetFileSizeEx, GetFinalPathNameByHandleW,
    OPEN_ALWAYS, OPEN_EXISTING, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows_sys::Win32::System::IO::OVERLAPPED;
use windows_sys::core::BOOL;

mod registration;
pub use registration::{Installation, check_installation_failures};

const SOURCE_ID: &CStr =
    c"2026-10-16 14:45:20 555e07ef33f69a0957d24d8e555b702464a131d6f1607f4c3c1e4551e8e6ca76";
const SOURCE_SHA256: &str = "0c657666d819f261cc4007526ad57e1669de9949df7a8ea847aa284a2bf0ee52";
const VFS_NAME: &CStr = c"provemap-wal-observation";

type Syscall = unsafe extern "C" fn();
type Open = unsafe extern "C" fn(
    *mut ffi::sqlite3_vfs,
    *const c_char,
    *mut ffi::sqlite3_file,
    c_int,
    *mut c_int,
) -> c_int;
// SECURITY_ATTRIBUTES is opaque here. The installed features do not expose its layout.
type Create =
    unsafe extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, HANDLE) -> HANDLE;
type Write =
    unsafe extern "system" fn(HANDLE, *const c_void, u32, *mut u32, *mut OVERLAPPED) -> BOOL;
type FileCall = unsafe extern "system" fn(HANDLE) -> BOOL;
type Delete = unsafe extern "system" fn(*const u16) -> BOOL;
type Mapping =
    unsafe extern "system" fn(HANDLE, *const c_void, u32, u32, u32, *const u16) -> HANDLE;

struct Originals {
    parent: usize,
    open: Open,
    create: Create,
    write: Write,
    truncate: FileCall,
    close: FileCall,
    delete: Delete,
    mapping: Mapping,
}

static ORIGINALS: OnceLock<Originals> = OnceLock::new();
static OBSERVATION: Mutex<Option<Observation>> = Mutex::new(None);

fn originals() -> &'static Originals {
    match ORIGINALS.get() {
        Some(originals) => originals,
        // An installed shim without originals cannot forward safely.
        None => std::process::abort(),
    }
}

fn observation() -> MutexGuard<'static, Option<Observation>> {
    OBSERVATION.lock().unwrap_or_else(|poisoned| {
        let mut guard = poisoned.into_inner();
        if let Some(run) = guard.as_mut() {
            run.counts.lifecycle_errors += 1;
        }
        guard
    })
}

struct LastError(u32);

impl LastError {
    fn capture() -> Self {
        // SAFETY: GetLastError and SetLastError access the calling thread's error slot.
        Self(unsafe { GetLastError() })
    }

    fn forward<T>(&mut self, original: impl FnOnce() -> T) -> T {
        unsafe { SetLastError(self.0) };
        let result = original();
        self.0 = unsafe { GetLastError() };
        result
    }
}

impl Drop for LastError {
    fn drop(&mut self) {
        unsafe { SetLastError(self.0) };
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct FileId(u64, [u8; 16]);

fn file_id(handle: HANDLE) -> Option<FileId> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: buffer type and length match FileIdInfo. The result is used only on success.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    (ok != 0).then_some(FileId(id.VolumeSerialNumber, id.FileId.Identifier))
}

fn file_eof(handle: HANDLE) -> Option<u64> {
    let mut size = 0;
    // SAFETY: the output points to a writable i64. GetFileSizeEx does not change the file position.
    let ok = unsafe { GetFileSizeEx(handle, &raw mut size) };
    (ok != 0 && size >= 0).then_some(size as u64)
}

fn final_path(handle: HANDLE) -> Option<Vec<u16>> {
    let mut path = vec![0; 1024];
    // SAFETY: the length is the buffer's capacity in UTF-16 code units.
    let len = unsafe { GetFinalPathNameByHandleW(handle, path.as_mut_ptr(), path.len() as u32, 0) }
        as usize;
    if len == 0 || len >= path.len() {
        return None;
    }
    path.truncate(len);
    Some(path)
}

fn path_eof(path: &[u16]) -> Result<Option<u64>, u32> {
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: stored path names are NUL-terminated and the output has the standard attribute layout.
    if unsafe { GetFileAttributesExW(path.as_ptr(), GetFileExInfoStandard, (&raw mut data).cast()) }
        == 0
    {
        return match unsafe { GetLastError() } {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            error => Err(error),
        };
    }
    if data.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(0);
    }
    Ok(Some(
        u64::from(data.nFileSizeHigh) << 32 | u64::from(data.nFileSizeLow),
    ))
}

fn same_path(a: &[u16], b: &[u16]) -> bool {
    const VERBATIM: &[u16] = &[92, 92, 63, 92];
    let fold = |ch| match ch {
        47 => 92,
        65..=90 => ch + 32,
        _ => ch,
    };
    a.strip_prefix(VERBATIM)
        .unwrap_or(a)
        .iter()
        .copied()
        .map(fold)
        .eq(b
            .strip_prefix(VERBATIM)
            .unwrap_or(b)
            .iter()
            .copied()
            .map(fold))
}

// SAFETY: name must come from a Win32 API argument with its documented NUL terminator.
unsafe fn wide_name<'a>(name: *const u16) -> &'a [u16] {
    if name.is_null() {
        return &[];
    }
    let mut len = 0;
    unsafe {
        while *name.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(name, len)
    }
}

#[derive(Clone, Copy)]
struct Live {
    generation: u64,
    id: FileId,
    wal: Option<usize>,
    marked: bool,
    closing: bool,
}

struct WalFile {
    id: FileId,
    eof: Option<u64>,
    peak: u64,
}

#[derive(Debug, Default)]
pub struct Counts {
    pub main_opens: u64,
    pub creates: u64,
    pub wal_marks: u64,
    pub writes: u64,
    pub resizes: u64,
    pub closes: u64,
    pub deletes: u64,
    pub samples: u64,
    pub missing: u64,
    pub query_errors: u64,
    pub io_errors: u64,
    pub unknown: u64,
    pub unsupported: u64,
    pub lifecycle_errors: u64,
}

pub struct Observation {
    wal_path: Vec<u16>,
    main_path: Vec<u16>,
    handles: HashMap<usize, Live>,
    files: Vec<WalFile>,
    current: Option<usize>,
    generation: u64,
    closing: u64,
    query_eof: fn(HANDLE) -> Option<u64>,
    peak: u64,
    last_resize: Option<(u64, u64)>,
    counts: Counts,
}

impl Observation {
    fn new(dir: &Path) -> Self {
        let canonical = dir
            .canonicalize()
            .expect("canonical synthetic data directory");
        let wal_path = canonical
            .join("graph.db-wal")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        let main_path = canonical
            .join("graph.db")
            .as_os_str()
            .encode_wide()
            .collect();
        let run = Self {
            wal_path,
            main_path,
            handles: HashMap::new(),
            files: Vec::new(),
            current: None,
            generation: 0,
            closing: 0,
            query_eof: file_eof,
            peak: 0,
            last_resize: None,
            counts: Counts::default(),
        };
        assert_eq!(
            path_eof(&run.wal_path),
            Ok(None),
            "fresh WAL must be absent"
        );
        run
    }

    fn matches_wal(&self, name: &[u16]) -> bool {
        same_path(name, &self.wal_path[..self.wal_path.len() - 1])
    }

    fn record(&mut self, index: usize, eof: u64) {
        if let Some(wal) = self.files.get_mut(index) {
            wal.eof = Some(eof);
            wal.peak = wal.peak.max(eof);
            self.peak = self.peak.max(eof);
            self.counts.samples += 1;
        } else {
            self.counts.lifecycle_errors += 1;
        }
    }

    fn sample(&mut self, index: usize, handle: HANDLE) -> Option<u64> {
        match (self.query_eof)(handle) {
            Some(eof) => {
                self.record(index, eof);
                Some(eof)
            }
            None => {
                self.counts.query_errors += 1;
                None
            }
        }
    }

    fn sample_path(&mut self) -> Option<u64> {
        if let Some(index) = self.current
            && let Some((&handle, _)) = self
                .handles
                .iter()
                .find(|(_, open)| open.wal == Some(index) && !open.closing)
        {
            return self.sample(index, handle as HANDLE);
        }
        match path_eof(&self.wal_path) {
            Ok(Some(eof)) => {
                if let Some(index) = self.current {
                    // Path-only metadata can be stale. The last live-handle sample must agree.
                    if self.files.get(index).and_then(|wal| wal.eof) != Some(eof) {
                        self.counts.lifecycle_errors += 1;
                    }
                    self.record(index, eof);
                } else {
                    self.counts.unknown += 1;
                }
                Some(eof)
            }
            Ok(None) => {
                self.counts.missing += 1;
                if self.current.is_some() {
                    self.counts.lifecycle_errors += 1;
                }
                None
            }
            Err(_) => {
                self.counts.query_errors += 1;
                None
            }
        }
    }

    fn track(&mut self, handle: HANDLE, id: FileId, is_wal: bool) {
        let wal = if is_wal {
            self.counts.creates += 1;
            let index = match self.current {
                Some(index) => {
                    if self.files.get(index).is_none_or(|file| file.id != id) {
                        self.counts.lifecycle_errors += 1;
                    }
                    index
                }
                None => {
                    let index = self.files.len();
                    self.files.push(WalFile {
                        id,
                        eof: None,
                        peak: 0,
                    });
                    self.current = Some(index);
                    index
                }
            };
            if self
                .handles
                .values()
                .any(|open| open.id == id && open.wal != Some(index) && !open.closing)
            {
                self.counts.unknown += 1;
            }
            self.sample(index, handle);
            Some(index)
        } else {
            if self
                .current
                .and_then(|index| self.files.get(index))
                .is_some_and(|wal| wal.id == id)
            {
                self.counts.unknown += 1;
            }
            None
        };
        self.generation += 1;
        let open = Live {
            generation: self.generation,
            id,
            wal,
            marked: false,
            closing: false,
        };
        if self
            .handles
            .insert(handle as usize, open)
            .is_some_and(|old| !old.closing)
        {
            self.counts.lifecycle_errors += 1;
        }
    }

    fn mark_wal(&mut self, handle: HANDLE) {
        if let Some(open) = self.handles.get_mut(&(handle as usize))
            && let Some(index) = open.wal
            && !open.marked
            && !open.closing
            && file_id(handle) == Some(open.id)
        {
            open.marked = true;
            self.counts.wal_marks += 1;
            self.sample(index, handle);
        } else {
            self.counts.unknown += 1;
        }
    }

    fn wal_for_io(&mut self, handle: HANDLE) -> Option<usize> {
        match self.handles.get(&(handle as usize)).copied() {
            Some(Live {
                wal: None,
                closing: false,
                ..
            }) => None,
            Some(Live {
                wal: Some(index),
                marked: true,
                closing: false,
                ..
            }) => Some(index),
            _ => {
                self.counts.unknown += 1;
                None
            }
        }
    }

    fn prepare_close(&mut self, handle: HANDLE) -> Option<Live> {
        let open = self.handles.get_mut(&(handle as usize))?;
        if open.closing {
            self.counts.lifecycle_errors += 1;
            return None;
        }
        open.closing = true;
        self.closing += 1;
        let open = *open;
        if let Some(index) = open.wal {
            if !open.marked {
                self.counts.unknown += 1;
            }
            self.sample(index, handle);
        }
        Some(open)
    }

    fn finish_close(&mut self, handle: HANDLE, open: Live, success: bool) {
        self.closing -= 1;
        let same = self
            .handles
            .get(&(handle as usize))
            .is_some_and(|current| current.generation == open.generation);
        if success {
            if open.wal.is_some() {
                self.counts.closes += 1;
            }
            if same {
                self.handles.remove(&(handle as usize));
            }
        } else {
            if open.wal.is_some() {
                self.counts.io_errors += 1;
            }
            if let Some(current) = self.handles.get_mut(&(handle as usize))
                && same
            {
                current.closing = false;
            } else {
                self.counts.lifecycle_errors += 1;
            }
        }
    }

    pub fn peak(&self) -> u64 {
        self.peak
    }

    pub fn last_resize(&self) -> Option<(u64, u64)> {
        self.last_resize
    }

    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    pub fn file_peaks(&self) -> Vec<u64> {
        self.files.iter().map(|file| file.peak).collect()
    }

    pub fn complete(&self) -> bool {
        let c = &self.counts;
        self.handles.is_empty()
            && self.closing == 0
            && self.current.is_none()
            && c.main_opens > 0
            && c.creates > 0
            && c.creates == c.wal_marks
            && c.creates == c.closes
            && c.deletes as usize == self.files.len()
            && c.writes > 0
            && c.query_errors + c.io_errors + c.unknown + c.unsupported + c.lifecycle_errors == 0
    }
}

pub fn start(dir: &Path) {
    let run = Observation::new(dir);
    let mut active = observation();
    assert!(active.is_none(), "another observation is active");
    *active = Some(run);
}

pub fn peak() -> u64 {
    observation().as_ref().expect("active observation").peak()
}

pub fn last_resize() -> Option<(u64, u64)> {
    observation()
        .as_ref()
        .expect("active observation")
        .last_resize()
}

pub fn finish() -> Observation {
    let mut run = observation().take().expect("active observation");
    run.sample_path();
    run
}

fn native_handle(file: *mut ffi::sqlite3_file) -> Option<HANDLE> {
    let mut handle: HANDLE = null_mut();
    // SAFETY: the caller supplies a live SQLite file. The pinned Win32 file control writes one HANDLE.
    unsafe {
        let methods = file.as_ref()?.pMethods.as_ref()?;
        let control = methods.xFileControl?;
        (control(
            file,
            ffi::SQLITE_FCNTL_WIN32_GET_HANDLE,
            (&raw mut handle).cast(),
        ) == ffi::SQLITE_OK
            && !handle.is_null()
            && handle != INVALID_HANDLE_VALUE)
            .then_some(handle)
    }
}

unsafe extern "C" fn open(
    vfs: *mut ffi::sqlite3_vfs,
    name: *const c_char,
    file: *mut ffi::sqlite3_file,
    flags: c_int,
    out_flags: *mut c_int,
) -> c_int {
    let mut error = LastError::capture();
    let parent = originals();
    // SAFETY: SQLite passes the original xOpen parameters and accepts the same file layout.
    let result = error.forward(|| unsafe {
        (parent.open)(
            parent.parent as *mut ffi::sqlite3_vfs,
            name,
            file,
            flags,
            out_flags,
        )
    });
    let mut active = observation();
    let Some(run) = active.as_mut() else {
        return result;
    };
    if flags & (ffi::SQLITE_OPEN_WAL | ffi::SQLITE_OPEN_MAIN_DB) == 0 {
        return result;
    }
    let name = if name.is_null() {
        Vec::new()
    } else {
        // SAFETY: SQLite xOpen names point to a NUL-terminated UTF-8 pathname.
        unsafe { CStr::from_ptr(name) }
            .to_str()
            .unwrap_or_default()
            .encode_utf16()
            .collect()
    };
    if vfs as usize != registration::wrapper_address() || result != ffi::SQLITE_OK {
        run.counts.lifecycle_errors += 1;
    } else if flags & ffi::SQLITE_OPEN_WAL != 0 {
        if run.matches_wal(&name)
            && let Some(handle) = native_handle(file)
        {
            run.mark_wal(handle);
        } else {
            run.counts.unknown += 1;
        }
    } else if same_path(&name, &run.main_path) {
        run.counts.main_opens += 1;
    } else {
        run.counts.unknown += 1;
    }
    result
}

unsafe extern "system" fn create(
    name: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: HANDLE,
) -> HANDLE {
    let mut error = LastError::capture();
    let mut active = observation();
    let target = active
        .as_ref()
        .is_some_and(|run| run.matches_wal(unsafe { wide_name(name) }));
    if let Some(run) = active.as_mut().filter(|_| target) {
        run.sample_path();
        if flags & (FILE_FLAG_OVERLAPPED | FILE_FLAG_DELETE_ON_CLOSE) != 0
            || share & FILE_SHARE_DELETE != 0
            || !matches!(disposition, CREATE_NEW | OPEN_EXISTING | OPEN_ALWAYS)
        {
            run.counts.unsupported += 1;
        }
    }
    let handle = error.forward(|| unsafe {
        (originals().create)(name, access, share, security, disposition, flags, template)
    });
    if let Some(run) = active.as_mut() {
        if handle == INVALID_HANDLE_VALUE {
            if target {
                run.counts.io_errors += 1;
                run.sample_path();
            }
        } else if let (Some(path), Some(id)) = (final_path(handle), file_id(handle)) {
            let is_wal = run.matches_wal(&path);
            if target != is_wal {
                run.counts.unknown += 1;
            }
            run.track(handle, id, is_wal);
        } else {
            run.counts.query_errors += 1;
        }
    }
    handle
}

fn size_change(handle: HANDLE, resize: bool, original: impl FnOnce() -> BOOL) -> BOOL {
    let mut error = LastError::capture();
    // Hold the observer lock across a size change so its trailing sample precedes any later shrink.
    let mut active = observation();
    let wal = active.as_mut().and_then(|run| run.wal_for_io(handle));
    let before = active
        .as_mut()
        .zip(wal)
        .and_then(|(run, index)| run.sample(index, handle));
    let result = error.forward(original);
    if let Some((run, index)) = active.as_mut().zip(wal) {
        let after = run.sample(index, handle);
        if resize {
            run.counts.resizes += 1;
            run.last_resize = before.zip(after);
        } else {
            run.counts.writes += 1;
        }
        if result == 0 {
            run.counts.io_errors += 1;
            if error.0 == ERROR_IO_PENDING {
                run.counts.unsupported += 1;
            }
        }
    }
    result
}

unsafe extern "system" fn write(
    handle: HANDLE,
    buffer: *const c_void,
    bytes: u32,
    written: *mut u32,
    overlapped: *mut OVERLAPPED,
) -> BOOL {
    // SAFETY: SQLite owns the buffers and optional OVERLAPPED. The original receives them unchanged.
    size_change(handle, false, || unsafe {
        (originals().write)(handle, buffer, bytes, written, overlapped)
    })
}

unsafe extern "system" fn truncate(handle: HANDLE) -> BOOL {
    size_change(handle, true, || unsafe { (originals().truncate)(handle) })
}

unsafe extern "system" fn close(handle: HANDLE) -> BOOL {
    let mut error = LastError::capture();
    let live = observation()
        .as_mut()
        .and_then(|run| run.prepare_close(handle));
    // The OS can immediately reuse a successfully closed numeric handle on another thread.
    let result = error.forward(|| unsafe { (originals().close)(handle) });
    if let Some((run, live)) = observation().as_mut().zip(live) {
        run.finish_close(handle, live, result != 0);
    }
    result
}

unsafe extern "system" fn delete(name: *const u16) -> BOOL {
    let mut error = LastError::capture();
    let mut active = observation();
    let target = active
        .as_ref()
        .is_some_and(|run| run.matches_wal(unsafe { wide_name(name) }));
    if let Some(run) = active.as_mut().filter(|_| target) {
        run.sample_path();
    }
    let result = error.forward(|| unsafe { (originals().delete)(name) });
    if let Some(run) = active.as_mut().filter(|_| target) {
        if result != 0 {
            if run.current.take().is_none()
                || run
                    .handles
                    .values()
                    .any(|open| open.wal.is_some() && !open.closing)
            {
                run.counts.lifecycle_errors += 1;
            }
            run.counts.deletes += 1;
        } else {
            run.counts.io_errors += 1;
        }
        run.sample_path();
    }
    result
}

unsafe extern "system" fn mapping(
    handle: HANDLE,
    security: *const c_void,
    protect: u32,
    high: u32,
    low: u32,
    name: *const u16,
) -> HANDLE {
    let mut error = LastError::capture();
    let mut active = observation();
    let wal = active.as_mut().and_then(|run| run.wal_for_io(handle));
    if let Some((run, index)) = active.as_mut().zip(wal) {
        run.counts.unsupported += 1;
        run.sample(index, handle);
    }
    let result = error
        .forward(|| unsafe { (originals().mapping)(handle, security, protect, high, low, name) });
    if let Some((run, index)) = active.as_mut().zip(wal) {
        run.sample(index, handle);
    }
    result
}

pub fn check_connection(conn: &Connection, expected: usize) {
    let mut actual: *mut ffi::sqlite3_vfs = null_mut();
    // SAFETY: the connection is live and VFS_POINTER writes one VFS pointer.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_VFS_POINTER,
            (&raw mut actual).cast(),
        )
    };
    assert_eq!(rc, ffi::SQLITE_OK, "connection VFS lookup");
    assert_eq!(
        actual as usize, expected,
        "connection used an unobserved VFS"
    );
}

pub fn check_call_failures(dir: &Path) {
    start(dir);
    let handle = 1usize as HANDLE;
    let mut active = observation();
    let run = active.as_mut().unwrap();
    let id = FileId(1, [1; 16]);
    run.files.push(WalFile {
        id,
        eof: Some(0),
        peak: 0,
    });
    run.handles.insert(
        handle as usize,
        Live {
            generation: 1,
            id,
            wal: Some(0),
            marked: true,
            closing: false,
        },
    );
    run.query_eof = |_| {
        unsafe { SetLastError(997) };
        Some(32)
    };
    drop(active);

    let check_forward = |handle, expected, incoming, outgoing| {
        let mut calls = 0;
        unsafe { SetLastError(incoming) };
        let result = size_change(handle, false, || {
            assert_eq!(unsafe { GetLastError() }, incoming);
            calls += 1;
            unsafe { SetLastError(outgoing) };
            expected
        });
        let actual_error = unsafe { GetLastError() };
        assert_eq!((result, actual_error, calls), (expected, outgoing, 1));
    };

    for (expected, incoming, outgoing) in [(17, 43, 33), (0, 71, 5), (0, 91, ERROR_IO_PENDING)] {
        check_forward(handle, expected, incoming, outgoing);
        // The second and third calls exercise a failing observer query as well as failed I/O.
        observation().as_mut().unwrap().query_eof = |_| {
            unsafe { SetLastError(997) };
            None
        };
    }
    check_forward(2usize as HANDLE, 21, 38, 67);
    observation()
        .as_mut()
        .unwrap()
        .handles
        .get_mut(&(handle as usize))
        .unwrap()
        .marked = false;
    check_forward(handle, 0, 48, 7);

    let mut run = finish();
    let unknown = std::mem::take(&mut run.counts.unknown);
    assert_eq!(unknown, 2, "missing and unmarked handles are both unknown");
    assert_eq!(
        run.counts.writes, 3,
        "unknown handles must not use the WAL EOF query"
    );
    assert_eq!(run.counts.query_errors, 4);
    assert_eq!(run.counts.io_errors, 2);
    assert_eq!(run.counts.unsupported, 1);
    assert_eq!(run.peak(), 32, "failed samples cannot reset a valid peak");

    // Establish a complete modeled lifecycle to isolate the reason each failure rejects proof.
    run.handles.clear();
    run.counts.main_opens = 1;
    run.counts.creates = 1;
    run.counts.wal_marks = 1;
    run.counts.closes = 1;
    run.counts.deletes = 1;
    run.counts.io_errors = 0;
    run.counts.unsupported = 0;
    assert!(
        !run.complete(),
        "failed EOF query must reject otherwise complete proof"
    );
    run.counts.query_errors = 0;
    assert!(run.complete());
    run.counts.io_errors = 1;
    assert!(
        !run.complete(),
        "failed WAL I/O must reject otherwise complete proof"
    );
    run.counts.io_errors = 0;
    run.counts.unsupported = 1;
    assert!(
        !run.complete(),
        "unsupported WAL I/O must reject otherwise complete proof"
    );
    run.counts.unsupported = 0;
    assert!(run.complete());
    run.counts.unknown = unknown;
    assert!(
        !run.complete(),
        "unknown handles must reject otherwise complete proof"
    );
    run.counts.unknown = 0;
    assert!(run.complete());
    run.closing = 1;
    assert!(
        !run.complete(),
        "unfinished close must reject otherwise complete proof"
    );
}

pub fn check_close_reuse(dir: &Path) {
    // A deterministic interleaving models the OS reissuing the same numeric handle before
    // the closing thread reacquires the observer lock. No synthetic HANDLE reaches Win32.
    let live_handle = 1usize;
    let other_handle = 2usize;
    let id = FileId(1, [1; 16]);
    let other = FileId(1, [2; 16]);
    let mut run = Observation::new(dir);
    run.query_eof = |_| Some(64);
    run.track(live_handle as HANDLE, id, true);
    run.track(other_handle as HANDLE, id, true);
    run.handles.values_mut().for_each(|open| open.marked = true);
    assert_eq!(run.file_peaks(), [64]);
    let tracked = run.prepare_close(live_handle as HANDLE).unwrap();
    let state = Mutex::new(run);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut run = state.lock().unwrap();
                let second = run.prepare_close(other_handle as HANDLE).unwrap();
                run.finish_close(other_handle as HANDLE, second, true);
                run.current = None;
                run.query_eof = |_| Some(16);
                run.track(live_handle as HANDLE, other, true);
            })
            .join()
            .unwrap();
        let mut run = state.lock().unwrap();
        run.finish_close(live_handle as HANDLE, tracked, true);
        let reopened = run.handles.get(&live_handle).unwrap();
        assert!(reopened.id == other);
        assert_ne!(reopened.generation, tracked.generation);
        assert_eq!(run.file_peaks(), [64, 16]);
        assert_eq!(run.peak(), 64);
        assert_eq!(run.counts.lifecycle_errors, 0);
        assert!(!run.complete(), "unclosed replacement cannot certify");
    });
}
