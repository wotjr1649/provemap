//! The Windows native producer (docs/architecture.md §4, §14): `ReadDirectoryChangesExW` extended records read
//! through one I/O completion port, each bound to its checked registration and delivered with the name-only path batch
//! notify would build for it. Only a positive local-NTFS answer admits it; otherwise the name-only producer runs.

use super::ingress::{EventSender, NativeBatch};
use super::{Directory, Fatal, Registrar};
use crate::store::BackendCause;
use crate::store::native::{Endpoint, NativeId};
use crate::store::native::{Kind, Registration, Role};
use notify::RecursiveMode;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_OPERATION_ABORTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO;
use windows_sys::Win32::System::IO::{
    CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
    PostQueuedCompletionStatus,
};

/// The documented `ReadDirectoryChangesExW` signature, resolved at run time (as pinned notify 9.0.0 does).
pub(crate) type ReadDirectoryChangesExFn = unsafe extern "system" fn(
    windows_sys::Win32::Foundation::HANDLE,
    *mut std::ffi::c_void,
    u32,
    windows_sys::core::BOOL,
    u32,
    *mut u32,
    *mut windows_sys::Win32::System::IO::OVERLAPPED,
    windows_sys::Win32::System::IO::LPOVERLAPPED_COMPLETION_ROUTINE,
    i32,
) -> windows_sys::core::BOOL;

#[derive(Clone, Copy)]
pub(crate) struct Api(pub ReadDirectoryChangesExFn);

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReadDirectoryChangesExW")
    }
}

#[derive(Debug)]
#[allow(dead_code)] // Payloads are diagnostics, read through Debug.
pub(crate) enum Capability {
    Native(Api),
    Unsupported(Reason),
}

#[derive(Debug)]
#[allow(dead_code)] // Payloads are diagnostics, read through Debug.
pub(crate) enum Reason {
    MissingApi,
    NotNtfs(String),
    NotLocal(u32),
    ProbeFailed(Step, io::Error),
    Poisoned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    FileSystem,
    VolumePath,
    FileId,
    /// Creating the completion port or its worker.
    Start,
}

/// The capability probe's OS calls, one per step, so each answer can be injected with every other step real.
#[derive(Clone, Copy)]
pub(crate) struct Steps {
    pub api: fn() -> Option<Api>,
    pub file_system: fn(&File) -> io::Result<String>,
    /// `GetFinalPathNameByHandleW(VOLUME_NAME_GUID)`: the length written without its NUL, or the size needed.
    pub volume_path: fn(&File, &mut [u16]) -> io::Result<u32>,
    pub drive_type: fn(&[u16]) -> u32,
    pub file_id: fn(&File) -> io::Result<FILE_ID_INFO>,
}

impl Steps {
    pub(crate) const OS: Self = Self {
        api: os_api,
        file_system: os_file_system,
        volume_path: os_volume_path,
        drive_type: os_drive_type,
        file_id: file_id_info,
    };
}

/// Resolves `ReadDirectoryChangesExW` once per process; an import would stop the program from starting where it is
/// missing. The module handle is borrowed (`GetModuleHandleW`) and never freed.
fn os_api() -> Option<Api> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    static API: std::sync::OnceLock<Option<Api>> = std::sync::OnceLock::new();
    *API.get_or_init(|| {
        // SAFETY: both strings are NUL-terminated literals; kernel32 stays loaded for the process's lifetime.
        let address = unsafe {
            let module = GetModuleHandleW(windows_sys::w!("kernel32.dll"));
            if module.is_null() {
                return None;
            }
            GetProcAddress(module, windows_sys::s!("ReadDirectoryChangesExW"))?
        };
        // SAFETY: the export of this name has the documented signature `ReadDirectoryChangesExFn` spells.
        Some(Api(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, ReadDirectoryChangesExFn>(
                address,
            )
        }))
    })
}

fn os_file_system(handle: &File) -> io::Result<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationByHandleW;
    let mut name = [0u16; 261];
    // SAFETY: the handle is open; every out pointer is null except the name buffer, passed with its length.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            handle.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let len = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    Ok(String::from_utf16_lossy(&name[..len]))
}

fn os_volume_path(handle: &File, buffer: &mut [u16]) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID};
    // SAFETY: the handle is open and the buffer is writable for the length passed.
    let written = unsafe {
        GetFinalPathNameByHandleW(
            handle.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            VOLUME_NAME_GUID,
        )
    };
    if written == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(written)
}

fn os_drive_type(root: &[u16]) -> u32 {
    assert_eq!(root.last(), Some(&0), "the volume root is NUL-terminated");
    // SAFETY: `root` is a NUL-terminated UTF-16 string.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) }
}

/// The longest final path the probe accepts, in UTF-16 units.
const MAX_FINAL_PATH: usize = 32_768;

/// The handle's volume root, `\\?\Volume{GUID}\` with its trailing backslash and a terminating NUL, read from the
/// handle's own final path. A path longer than the buffer grows it within the bound; nothing is truncated.
fn volume_root(handle: &File, steps: &Steps) -> io::Result<Vec<u16>> {
    let mut buffer = vec![0u16; 64];
    let written = loop {
        let n = (steps.volume_path)(handle, &mut buffer)? as usize;
        if n < buffer.len() {
            break n;
        }
        if n > MAX_FINAL_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the volume GUID path is longer than 32768 units",
            ));
        }
        buffer = vec![0; n.max(buffer.len() + 1)];
    };
    const GUID_PREFIX: &str = "\\\\?\\Volume{";
    let path = &buffer[..written];
    let prefix: Vec<u16> = GUID_PREFIX.encode_utf16().collect();
    // `\\?\Volume{`, a 36-character GUID, `}\`.
    let root_len = prefix.len() + 36 + 2;
    let guid_ok = path.len() >= root_len
        && path.starts_with(&prefix)
        && path[prefix.len()..prefix.len() + 36].iter().all(|&unit| {
            unit == u16::from(b'-')
                || char::from_u32(unit.into()).is_some_and(|c| c.is_ascii_hexdigit())
        })
        && path[root_len - 2] == u16::from(b'}')
        && path[root_len - 1] == u16::from(b'\\');
    if !guid_ok {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the handle has no volume GUID path",
        ));
    }
    let mut root = path[..root_len].to_vec();
    root.push(0);
    Ok(root)
}

/// Decides whether `handle`'s volume gives the identities the adapter reports: the API exists, the file system is
/// exactly NTFS, the handle's own volume GUID root is a fixed or removable drive, and `FileIdInfo` is readable.
pub(crate) fn probe(handle: &File, steps: &Steps) -> Capability {
    use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
    let Some(api) = (steps.api)() else {
        return Capability::Unsupported(Reason::MissingApi);
    };
    let file_system = match (steps.file_system)(handle) {
        Ok(name) => name,
        Err(error) => return Capability::Unsupported(Reason::ProbeFailed(Step::FileSystem, error)),
    };
    if file_system != "NTFS" {
        return Capability::Unsupported(Reason::NotNtfs(file_system));
    }
    let root = match volume_root(handle, steps) {
        Ok(root) => root,
        Err(error) => return Capability::Unsupported(Reason::ProbeFailed(Step::VolumePath, error)),
    };
    let drive = (steps.drive_type)(&root);
    if drive != DRIVE_FIXED && drive != DRIVE_REMOVABLE {
        return Capability::Unsupported(Reason::NotLocal(drive));
    }
    if let Err(error) = (steps.file_id)(handle) {
        return Capability::Unsupported(Reason::ProbeFailed(Step::FileId, error));
    }
    Capability::Native(api)
}

/// The fixed part of `FILE_NOTIFY_EXTENDED_INFORMATION`, which ends where `FileName` starts.
pub(crate) const PREFIX: usize = 84;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Added,
    Removed,
    Modified,
    RenamedOld,
    RenamedNew,
}

/// One validated record; `name` is its UTF-16LE bytes inside the completion buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Record<'a> {
    pub action: Action,
    pub attributes: u32,
    pub file_id: u64,
    pub parent_id: u64,
    pub name: &'a [u8],
}

/// Why a completion was refused as a whole; `at` is the offending record's offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DecodeError {
    Truncated { at: usize },
    PastEnd { at: usize },
    Misaligned { at: usize },
    Overlap { at: usize },
    OddName { at: usize },
    NameOverrun { at: usize },
    UnknownAction { at: usize, action: u32 },
}

/// Validates a whole completion, then returns its records: one allocation, sized by the validation pass.
pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<Record<'_>>, DecodeError> {
    let mut count = 0;
    walk(bytes, |_| count += 1)?;
    let mut records = Vec::with_capacity(count);
    walk(bytes, |record| records.push(record))?;
    Ok(records)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

/// Checks each record's bounds before reading it; offsets are computed in `usize`, so none wraps.
fn walk<'a>(bytes: &'a [u8], mut each: impl FnMut(Record<'a>)) -> Result<(), DecodeError> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
        FILE_ACTION_RENAMED_OLD_NAME,
    };
    let mut at = 0;
    loop {
        if bytes.len() - at < PREFIX {
            return Err(DecodeError::Truncated { at });
        }
        let next = u32_at(bytes, at) as usize;
        let action = match u32_at(bytes, at + 4) {
            FILE_ACTION_ADDED => Action::Added,
            FILE_ACTION_REMOVED => Action::Removed,
            FILE_ACTION_MODIFIED => Action::Modified,
            FILE_ACTION_RENAMED_OLD_NAME => Action::RenamedOld,
            FILE_ACTION_RENAMED_NEW_NAME => Action::RenamedNew,
            action => return Err(DecodeError::UnknownAction { at, action }),
        };
        let name_len = u32_at(bytes, at + 80) as usize;
        if !name_len.is_multiple_of(2) {
            return Err(DecodeError::OddName { at });
        }
        if next != 0 {
            if at + next >= bytes.len() {
                return Err(DecodeError::PastEnd { at });
            }
            if !next.is_multiple_of(4) {
                return Err(DecodeError::Misaligned { at });
            }
            if next < PREFIX + name_len {
                return Err(DecodeError::Overlap { at });
            }
        }
        let name_end = at + PREFIX + name_len;
        if name_end > bytes.len() {
            return Err(DecodeError::NameOverrun { at });
        }
        each(Record {
            action,
            attributes: u32_at(bytes, at + 56),
            file_id: u64_at(bytes, at + 64),
            parent_id: u64_at(bytes, at + 72),
            name: &bytes[at + PREFIX..name_end],
        });
        if next == 0 {
            return Ok(());
        }
        at += next;
    }
}

impl Record<'_> {
    /// Role and kind, as the stage-4 consumer will read them. A record without attributes has an unknown kind, and
    /// a target of unknown kind is reported as a file target.
    pub(crate) fn role_kind(&self) -> (Role, Kind) {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
        let kind = match self.attributes {
            0 => Kind::Unknown,
            attributes if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 => Kind::Dir,
            _ => Kind::File,
        };
        let role = match self.action {
            Action::Added | Action::RenamedNew if kind == Kind::Dir => Role::DirTarget,
            Action::Added | Action::RenamedNew => Role::FileTarget,
            Action::Modified => Role::Content,
            Action::Removed | Action::RenamedOld => Role::Old,
        };
        (role, kind)
    }

    fn units(&self) -> Vec<u16> {
        let (pairs, _) = self.name.as_chunks::<2>();
        pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect()
    }

    /// The name as the OS reported it, unpaired surrogates included.
    #[cfg(test)]
    pub(crate) fn name(&self) -> std::ffi::OsString {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&self.units())
    }

    /// The event notify 9.0.0 builds for this record (`src/windows.rs` 805-834); only its `modified` reading matters.
    fn event_kind(&self) -> notify::EventKind {
        use notify::EventKind;
        use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
        let (_, kind) = self.role_kind();
        match self.action {
            Action::Added => EventKind::Create(match kind {
                Kind::Dir => CreateKind::Folder,
                Kind::File => CreateKind::File,
                Kind::Unknown => CreateKind::Any,
            }),
            Action::Removed => EventKind::Remove(match kind {
                Kind::Dir => RemoveKind::Folder,
                Kind::File => RemoveKind::File,
                Kind::Unknown => RemoveKind::Any,
            }),
            Action::Modified => EventKind::Modify(ModifyKind::Any),
            Action::RenamedOld => EventKind::Modify(ModifyKind::Name(RenameMode::From)),
            Action::RenamedNew => EventKind::Modify(ModifyKind::Name(RenameMode::To)),
        }
    }
}

/// A 64-bit NTFS file reference in the 16-byte `FILE_ID_INFO` form.
pub(crate) fn file_id_bytes(id: u64) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&id.to_le_bytes());
    bytes
}

/// The registration of a checked directory: its full 64-bit volume serial, its file ID and the install generation.
pub(crate) fn registration(volume: u64, root_id: [u8; 16], generation: u64) -> Registration {
    Registration {
        volume: volume.to_le_bytes(),
        root_id,
        generation,
    }
}

/// Records delivered under a tapped directory, for a test's dump: the path, action, attributes and file ID of each.
/// One record a test tap saw: its fields, the process-wide sequence number of the completion that carried it, and its
/// index within that completion.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct Tap {
    pub path: PathBuf,
    pub action: Action,
    pub attributes: u32,
    pub file_id: u64,
    pub parent_id: u64,
    pub completion: usize,
    pub index: usize,
}

#[cfg(test)]
pub(crate) type Tapped = Vec<Tap>;

#[cfg(test)]
static COMPLETIONS: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
pub(crate) static TAPS: std::sync::Mutex<Vec<(PathBuf, Tapped)>> =
    std::sync::Mutex::new(Vec::new());

/// Validates a whole completion, then sends each record as its own batch: the path notify would report for it and
/// its endpoint. A malformed completion is loss and sends nothing.
pub(crate) fn deliver(
    sender: &EventSender,
    dir: &Path,
    registration: Registration,
    bytes: &[u8],
) -> Result<usize, DecodeError> {
    use std::os::windows::ffi::OsStringExt;
    let records = decode(bytes).inspect_err(|_| {
        #[cfg(test)]
        super::loss_provenance::raised(
            super::loss_provenance::Cause::NativeDecode,
            bytes.len() as u64,
            0,
        );
        sender.raise_loss()
    })?;
    #[cfg(test)]
    let completion = COMPLETIONS.fetch_add(1, Ordering::SeqCst);
    // The index is read only by the test tap.
    #[cfg_attr(not(test), allow(clippy::unused_enumerate_index))]
    for (_index, record) in records.iter().enumerate() {
        let units = record.units();
        // notify trims leading separators before joining the name to the registered path.
        let start = units
            .iter()
            .position(|&unit| unit != u16::from(b'\\') && unit != u16::from(b'/'))
            .unwrap_or(units.len());
        let path = dir.join(std::ffi::OsString::from_wide(&units[start..]));
        #[cfg(test)]
        for (under, seen) in TAPS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter_mut()
        {
            if path.starts_with(under) {
                seen.push(Tap {
                    path: path.clone(),
                    action: record.action,
                    attributes: record.attributes,
                    file_id: record.file_id,
                    parent_id: record.parent_id,
                    completion,
                    index: _index,
                });
            }
        }
        let (role, kind) = record.role_kind();
        let endpoint = Endpoint {
            role,
            id: NativeId {
                volume: registration.volume,
                file_id: file_id_bytes(record.file_id),
            },
            parent_id: file_id_bytes(record.parent_id),
            kind,
        };
        let native = NativeBatch {
            registration,
            endpoints: Box::new([endpoint]),
            #[cfg(test)]
            simulated: false,
        };
        // A closed consumer is noticed by the loop that owns this producer; nothing is lost by stopping here.
        if sender
            .send_native(
                notify::Event::new(record.event_kind()).add_path(path),
                native,
            )
            .is_err()
        {
            break;
        }
    }
    Ok(records.len())
}

/// The completion key of the worker's own wake packets; registrations use keys from 1.
pub(crate) const WAKE: usize = 0;

/// What one dequeue from the completion port returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Packet {
    /// Nothing was dequeued before the wait ended.
    Timeout,
    /// The port itself failed: nothing was dequeued.
    PortFailed(u32),
    /// The worker's own control packet, never an I/O completion.
    Wake,
    /// The read with this completion key completed, with its byte count and status.
    Completed { key: usize, bytes: u32, error: u32 },
}

/// Classifies `GetQueuedCompletionStatus`'s answer: without an OVERLAPPED nothing was dequeued (or it is a wake);
/// with one, that read completed, successfully or with `error`.
pub(crate) fn classify_completion(
    dequeued: bool,
    overlapped: bool,
    key: usize,
    bytes: u32,
    error: u32,
) -> Packet {
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    match (dequeued, overlapped) {
        (_, true) => Packet::Completed {
            key,
            bytes,
            error: if dequeued { 0 } else { error },
        },
        (true, false) => Packet::Wake,
        (false, false) if error == WAIT_TIMEOUT => Packet::Timeout,
        (false, false) => Packet::PortFailed(error),
    }
}

/// What `CancelIoEx` answered: never a completion of the read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cancel {
    Requested,
    NotFound,
    Failed(u32),
}

pub(crate) fn cancel_outcome(ok: bool, error: u32) -> Cancel {
    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    match (ok, error) {
        (true, _) => Cancel::Requested,
        (false, ERROR_NOT_FOUND) => Cancel::NotFound,
        (false, error) => Cancel::Failed(error),
    }
}

/// What a completed read means for its registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Records to decode.
    Records,
    /// The details were discarded: loss, then the read is armed again.
    Overflow,
    /// The read ended by cancellation.
    Aborted,
    /// The handle no longer reads (the directory was removed or access was revoked).
    Denied,
    /// The volume cannot answer this read: hand the session off.
    Unsupported(u32),
    /// Any other failure: hand the session off.
    Failed(u32),
}

pub(crate) fn completion_outcome(error: u32, bytes: u32) -> Outcome {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
        ERROR_NOTIFY_ENUM_DIR,
    };
    match error {
        0 if bytes == 0 => Outcome::Overflow,
        0 => Outcome::Records,
        ERROR_NOTIFY_ENUM_DIR => Outcome::Overflow,
        ERROR_OPERATION_ABORTED => Outcome::Aborted,
        ERROR_ACCESS_DENIED => Outcome::Denied,
        ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED | ERROR_INVALID_PARAMETER => {
            Outcome::Unsupported(error)
        }
        _ => Outcome::Failed(error),
    }
}

/// Why an install failed.
#[derive(Debug)]
#[allow(dead_code)] // Payloads are diagnostics, read through Debug.
pub(crate) enum InstallError {
    Unavailable(io::Error),
    Unsupported(Reason),
    GenerationOverflow,
    Failed(u32),
}

/// Test-only injections; production always uses the defaults.
#[derive(Default)]
pub(crate) struct Hooks {
    #[cfg(test)]
    pub steps: Option<Steps>,
    #[cfg(test)]
    pub unsupported_at: Option<std::path::PathBuf>,
    #[cfg(test)]
    pub suppress_cancel: bool,
    #[cfg(test)]
    pub generation: Option<u64>,
}

/// An injected completion error that makes the worker panic.
#[cfg(test)]
pub(crate) const PANIC: u32 = u32::MAX;

/// Counters a test reads after the adapter stopped.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct Stats {
    pub armed: AtomicUsize,
    pub completions: AtomicUsize,
    pub cancels: AtomicUsize,
    pub pending: AtomicUsize,
    pub leaked: AtomicUsize,
    pub sent: AtomicUsize,
    pub stale: AtomicUsize,
    pub joined: std::sync::atomic::AtomicBool,
}

/// One read's buffer size: 64 KiB, the largest a network directory supports, DWORD-aligned.
const BUFFER_WORDS: usize = 16 * 1024;

/// The memory the OS owns while a read is pending: reached only through raw pointers, and freed or reused only after
/// that read's own completion packet.
#[repr(C)]
struct Io {
    overlapped: OVERLAPPED,
    buffer: [u32; BUFFER_WORDS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Pending,
    Completed,
}

/// One registration's request: its own overlapped handle, its `Io` and its state; at most one read outstanding.
struct Slot {
    io: NonNull<Io>,
    handle: File,
    path: PathBuf,
    registration: Registration,
    recursive: bool,
    phase: Phase,
    /// A newer install replaced this registration: its records are dropped and it is not armed again.
    stale: bool,
    /// `unwatch` waits for this read's packet.
    retiring: bool,
}

// SAFETY: `io` is only dereferenced under the state lock or by the OS; the slot moves between threads as a whole.
unsafe impl Send for Slot {}

impl Slot {
    fn overlapped(&self) -> *mut OVERLAPPED {
        // SAFETY: `io` is a live allocation until `release`.
        unsafe { &raw mut (*self.io.as_ptr()).overlapped }
    }

    /// Frees the request: only when no read is pending.
    fn release(self) {
        assert_ne!(
            self.phase,
            Phase::Pending,
            "a pending read's memory is never freed"
        );
        // SAFETY: `io` came from `Box::into_raw` and the OS no longer owns it.
        drop(unsafe { Box::from_raw(self.io.as_ptr()) });
    }

    /// Keeps an unproven request's memory and handle for the rest of the process.
    fn leak(self) {
        std::mem::forget(self);
    }
}

struct Entry {
    key: usize,
    mode: RecursiveMode,
}

#[derive(Default)]
struct State {
    slots: HashMap<usize, Slot>,
    registry: BTreeMap<PathBuf, Entry>,
    stopping: bool,
    deadline: Option<Instant>,
    fatal: Option<Fatal>,
    leaked: usize,
    /// Retirements whose read was never proven drained: they stay failed for the rest of the adapter.
    unproven: BTreeSet<PathBuf>,
    /// The worker panicked: it no longer tracks the requests left in `slots`.
    panicked: bool,
    #[cfg(test)]
    inject: Option<(usize, u32, u32)>,
    /// The next dequeue reports this port failure instead of its packet.
    #[cfg(test)]
    port_failure: Option<u32>,
}

impl State {
    fn pending(&self) -> usize {
        self.slots
            .values()
            .filter(|slot| slot.phase == Phase::Pending)
            .count()
    }
}

struct Port(HANDLE);

// SAFETY: a completion port handle may be used from any thread.
unsafe impl Send for Port {}
// SAFETY: as above; the port's own calls are thread-safe.
unsafe impl Sync for Port {}

struct Shared {
    port: Port,
    api: Api,
    state: Mutex<State>,
    /// Signalled whenever a slot is released or leaked.
    released: Condvar,
    sender: EventSender,
    #[cfg(test)]
    stats: Arc<Stats>,
}

impl Drop for Shared {
    /// The port closes with its last user, unless a read it serves was never proven drained.
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.leaked == 0 && !state.panicked {
            // SAFETY: the worker has exited and every handle associated with the port was closed after its read
            // drained, so no packet can arrive any more.
            unsafe { CloseHandle(self.port.0) };
        }
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn wake(&self) {
        // SAFETY: the port is open while any `Shared` exists; a null OVERLAPPED marks a control packet.
        unsafe { PostQueuedCompletionStatus(self.port.0, 0, WAKE, std::ptr::null()) };
    }

    /// Records a failure the session cannot recover from: sticky ingress loss first, then the status, then a wake.
    #[cfg_attr(test, track_caller)]
    fn fail(&self, state: &mut State, fatal: Fatal) {
        #[cfg(test)]
        super::loss_provenance::raised(
            super::loss_provenance::Cause::NativeFatal,
            super::loss_provenance::fatal(fatal),
            u64::from(std::panic::Location::caller().line()),
        );
        self.sender.raise_loss();
        state.fatal.get_or_insert(fatal);
        self.wake();
    }

    fn arm(&self, state: &mut State, key: usize) -> Result<(), u32> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION,
            FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SECURITY, FILE_NOTIFY_CHANGE_SIZE,
            ReadDirectoryNotifyExtendedInformation,
        };
        // notify 9.0.0's filter (src/windows.rs 650-656).
        const FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_CREATION
            | FILE_NOTIFY_CHANGE_SECURITY;
        let slot = state.slots.get_mut(&key).expect("armed slot exists");
        assert_ne!(slot.phase, Phase::Pending);
        let overlapped = slot.overlapped();
        // SAFETY: no read is pending on this slot, so its `Io` is ours: reset the OVERLAPPED (hEvent null) and pass
        // the buffer, which stays allocated until this read's own completion packet.
        let ok = unsafe {
            overlapped.write(std::mem::zeroed());
            (self.api.0)(
                slot.handle.as_raw_handle(),
                (&raw mut (*slot.io.as_ptr()).buffer).cast(),
                (BUFFER_WORDS * 4) as u32,
                windows_sys::core::BOOL::from(slot.recursive),
                FILTER,
                std::ptr::null_mut(),
                overlapped,
                None,
                ReadDirectoryNotifyExtendedInformation,
            )
        };
        if ok == 0 {
            // SAFETY: reads the calling thread's last error.
            return Err(unsafe { GetLastError() });
        }
        slot.phase = Phase::Pending;
        #[cfg(test)]
        {
            self.stats.armed.fetch_add(1, Ordering::SeqCst);
            self.stats.pending.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    fn cancel(&self, slot: &Slot) -> Cancel {
        // SAFETY: the handle is open and the OVERLAPPED belongs to its pending read; cancelling is only a request.
        let ok = unsafe { CancelIoEx(slot.handle.as_raw_handle(), slot.overlapped()) } != 0;
        // SAFETY: reads the calling thread's last error.
        let outcome = cancel_outcome(ok, if ok { 0 } else { unsafe { GetLastError() } });
        #[cfg(test)]
        self.stats.cancels.fetch_add(1, Ordering::SeqCst);
        outcome
    }

    fn free(&self, state: &mut State, key: usize) {
        if let Some(slot) = state.slots.remove(&key) {
            slot.release();
        }
        self.released.notify_all();
    }

    /// One read's own completion packet.
    fn completed(&self, state: &mut State, key: usize, bytes: u32, error: u32) {
        let Some(slot) = state.slots.get_mut(&key) else {
            return; // a leaked request's late packet: its memory stays leaked
        };
        slot.phase = Phase::Completed;
        #[cfg(test)]
        {
            self.stats.completions.fetch_add(1, Ordering::SeqCst);
            self.stats.pending.fetch_sub(1, Ordering::SeqCst);
        }
        #[cfg(test)]
        let (bytes, error) = match state.inject.take() {
            Some((at, injected, injected_bytes))
                if at == key && error == ERROR_OPERATION_ABORTED && !state.stopping =>
            {
                (injected_bytes, injected)
            }
            other => {
                state.inject = other;
                (bytes, error)
            }
        };
        #[cfg(test)]
        assert_ne!(error, PANIC, "injected worker panic");
        let slot = state.slots.get_mut(&key).expect("slot still present");
        #[cfg(test)]
        let capture = super::loss_provenance::completion(
            key,
            slot.registration.generation,
            bytes,
            error,
            state.stopping || slot.retiring,
            slot.stale,
        );
        if state.stopping || slot.retiring {
            self.free(state, key);
            return;
        }
        if slot.stale {
            #[cfg(test)]
            if bytes != 0 {
                self.stats.stale.fetch_add(1, Ordering::SeqCst);
            }
            self.free(state, key);
            return;
        }
        match completion_outcome(error, bytes) {
            Outcome::Records => {
                let size = (bytes as usize).min(BUFFER_WORDS * 4);
                // SAFETY: the read completed: the OS wrote `bytes` bytes and no longer owns the buffer.
                let completion = unsafe {
                    std::slice::from_raw_parts(
                        (&raw const (*slot.io.as_ptr()).buffer).cast::<u8>(),
                        size,
                    )
                };
                let _sent = deliver(&self.sender, &slot.path, slot.registration, completion);
                #[cfg(test)]
                super::loss_provenance::decoded(capture, _sent.as_ref().ok().copied());
                #[cfg(test)]
                if let Ok(sent) = _sent {
                    self.stats.sent.fetch_add(sent, Ordering::SeqCst);
                }
            }
            Outcome::Overflow => {
                #[cfg(test)]
                super::loss_provenance::raised(
                    super::loss_provenance::Cause::NativeOverflow,
                    u64::from(error),
                    u64::from(bytes),
                );
                self.sender.raise_loss()
            }
            Outcome::Denied if gone(slot) => {
                // As notify: the watched directory is gone; report it and end this registration.
                let path = slot.path.clone();
                let _ = self
                    .sender
                    .send(Ok(notify::Event::new(notify::EventKind::Remove(
                        notify::event::RemoveKind::Folder,
                    ))
                    .add_path(path.clone())));
                if state
                    .registry
                    .get(&path)
                    .is_some_and(|entry| entry.key == key)
                {
                    state.registry.remove(&path);
                }
                self.free(state, key);
                return;
            }
            Outcome::Denied => {}
            Outcome::Aborted => return self.fail(state, Fatal::Failed(error)),
            Outcome::Unsupported(_) => return self.fail(state, Fatal::Unsupported),
            Outcome::Failed(code) => return self.fail(state, Fatal::Failed(code)),
        }
        if let Err(code) = self.arm(state, key) {
            self.fail(state, failure(code));
        }
    }
}

/// Whether the watched directory was removed (or is being removed) under its open handle.
fn gone(slot: &Slot) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle is open and `info` is writable storage of the size passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            slot.handle.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } != 0;
    matches!(slot.path.try_exists(), Ok(false)) || (ok && info.DeletePending)
}

fn failure(code: u32) -> Fatal {
    match completion_outcome(code, 0) {
        Outcome::Unsupported(_) => Fatal::Unsupported,
        _ => Fatal::Failed(code),
    }
}

fn unproven_retirement(path: &Path) -> notify::Error {
    notify::Error::generic("the retired registration's read was not proven drained")
        .add_path(path.to_path_buf())
}

/// The completion-port worker: it owns no request; every request lives in the shared state.
fn worker(shared: Arc<Shared>) {
    use windows_sys::Win32::System::Threading::INFINITE;
    loop {
        let wait = match shared.lock().deadline {
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(u128::from(INFINITE - 1)) as u32,
            None => INFINITE,
        };
        let (mut bytes, mut key, mut overlapped) = (0u32, 0usize, std::ptr::null_mut());
        // SAFETY: the port is open; every out pointer is valid local storage.
        let dequeued = unsafe {
            GetQueuedCompletionStatus(shared.port.0, &mut bytes, &mut key, &mut overlapped, wait)
        } != 0;
        // SAFETY: reads this thread's last error.
        let error = if dequeued {
            0
        } else {
            unsafe { GetLastError() }
        };
        let packet = classify_completion(dequeued, !overlapped.is_null(), key, bytes, error);
        let mut state = shared.lock();
        #[cfg(test)]
        let packet = state.port_failure.take().map_or(packet, Packet::PortFailed);
        match packet {
            Packet::Completed { key, bytes, error } => {
                debug_assert!(
                    state
                        .slots
                        .get(&key)
                        .is_none_or(|slot| slot.overlapped() == overlapped)
                );
                shared.completed(&mut state, key, bytes, error);
            }
            Packet::Wake => {}
            Packet::Timeout | Packet::PortFailed(_) => {
                let expired = state
                    .deadline
                    .is_some_and(|deadline| Instant::now() >= deadline);
                if expired || matches!(packet, Packet::PortFailed(_)) {
                    // No packet proves these reads ended: keep their memory, handles and the port for good.
                    let unproven: Vec<usize> = state
                        .slots
                        .iter()
                        .filter(|(_, slot)| slot.phase == Phase::Pending)
                        .map(|(&key, _)| key)
                        .collect();
                    for key in unproven {
                        state.slots.remove(&key).expect("listed").leak();
                        state.leaked += 1;
                        #[cfg(test)]
                        shared.stats.leaked.fetch_add(1, Ordering::SeqCst);
                    }
                    if let Packet::PortFailed(code) = packet {
                        // No packet can prove any registered read ended: every registration is unproven, so a later
                        // retirement fails, and native admission is refused (lock order: state, then admission).
                        let registered: Vec<PathBuf> = state.registry.keys().cloned().collect();
                        state.unproven.extend(registered);
                        admission().poisoned = true;
                        shared.fail(&mut state, Fatal::Failed(code));
                    }
                    break;
                }
            }
        }
        if state.stopping && state.pending() == 0 {
            break;
        }
    }
    let mut state = shared.lock();
    for key in state.slots.keys().copied().collect::<Vec<_>>() {
        shared.free(&mut state, key);
    }
    shared.released.notify_all();
}

/// The adapter: one completion-port worker and one outstanding read per registration.
pub(crate) struct NativeWatcher {
    shared: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
    sender: Option<EventSender>,
    generation: u64,
    next_key: usize,
    #[cfg_attr(not(test), allow(dead_code))] // Every hook is test-only.
    hooks: Hooks,
    /// The first shutdown's outcome: `Err` holds the number of unproven reads.
    outcome: Option<Result<(), usize>>,
}

/// The process-wide native admission. Starting the adapter and poisoning it are serialized by this lock, which is held
/// only to read or write the state, never across a drain or a join.
struct NativeAdmission {
    /// An adapter could not prove its reads drained: no new adapter starts in this process. Never cleared.
    poisoned: bool,
}

static ADMISSION: Mutex<NativeAdmission> = Mutex::new(NativeAdmission { poisoned: false });

fn admission() -> std::sync::MutexGuard<'static, NativeAdmission> {
    ADMISSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether an unproven teardown in this process has refused every later native admission.
#[cfg(test)]
pub(crate) fn admission_poisoned() -> bool {
    admission().poisoned
}

impl NativeWatcher {
    /// The live registration of the watched directory `path` (A1 L_A): its current, armed slot, never a persisted row.
    pub(crate) fn live_registration(&self, path: &Path) -> Option<Registration> {
        let state = self.shared.lock();
        state
            .slots
            .values()
            .filter(|slot| slot.path == path && !slot.stale && !slot.retiring)
            .map(|slot| slot.registration)
            .max_by_key(|registration| registration.generation)
    }

    /// Admits the adapter unless an earlier teardown in this process could not prove its reads drained.
    pub(crate) fn start(sender: EventSender, hooks: Hooks) -> Result<Self, Reason> {
        let admission = admission();
        if admission.poisoned {
            return Err(Reason::Poisoned);
        }
        #[cfg(test)]
        let api = hooks
            .steps
            .as_ref()
            .map_or(Steps::OS.api, |steps| steps.api);
        #[cfg(not(test))]
        let api = Steps::OS.api;
        let api = api().ok_or(Reason::MissingApi)?;
        // SAFETY: creates a new completion port not yet associated with any handle.
        let port =
            unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return Err(Reason::ProbeFailed(Step::Start, io::Error::last_os_error()));
        }
        let shared = Arc::new(Shared {
            port: Port(port),
            api,
            state: Mutex::default(),
            released: Condvar::new(),
            sender: sender.clone(),
            #[cfg(test)]
            stats: Arc::default(),
        });
        let worker = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("provemap-native-watch".into())
                .spawn(move || {
                    let run = shared.clone();
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker(run)))
                        .is_err()
                    {
                        let mut state = shared.lock();
                        state.panicked = true;
                        shared.fail(&mut state, Fatal::WorkerPanicked);
                    }
                })
                .map_err(|error| Reason::ProbeFailed(Step::Start, error))?
        };
        drop(admission);
        #[cfg(test)]
        let generation = hooks.generation.unwrap_or(0);
        #[cfg(not(test))]
        let generation = 0;
        Ok(Self {
            shared,
            worker: Some(worker),
            sender: Some(sender),
            generation,
            next_key: WAKE + 1,
            hooks,
            outcome: None,
        })
    }

    /// Installs a registration for the checked `dir`, opening and checking its own handle. A newer install at the
    /// same path makes the older read stale: its records are dropped.
    pub(crate) fn install(
        &mut self,
        path: &Path,
        dir: &Directory,
        mode: RecursiveMode,
    ) -> Result<Registration, InstallError> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED,
            FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        if self.outcome.is_some() {
            return Err(InstallError::Unavailable(io::Error::other(
                "the adapter was shut down",
            )));
        }
        let handle = File::options()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OVERLAPPED,
            )
            .open(path)
            .map_err(InstallError::Unavailable)?;
        let info = file_id_info(&handle).map_err(InstallError::Unavailable)?;
        if (
            info.VolumeSerialNumber,
            u128::from_ne_bytes(info.FileId.Identifier),
        ) != dir.id
        {
            return Err(InstallError::Unavailable(io::Error::other(
                "the directory at the path is not the checked one",
            )));
        }
        #[cfg(test)]
        if self.hooks.unsupported_at.as_deref() == Some(path) {
            let mut state = self.shared.lock();
            self.shared.fail(&mut state, Fatal::Unsupported);
            return Err(InstallError::Unsupported(Reason::NotNtfs(
                "injected".into(),
            )));
        }
        #[cfg(test)]
        let steps = self.hooks.steps.unwrap_or(Steps::OS);
        #[cfg(not(test))]
        let steps = Steps::OS;
        // Every registration probes its own handle: one volume answering does not admit another.
        if let Capability::Unsupported(reason) = probe(&handle, &steps) {
            let mut state = self.shared.lock();
            self.shared.fail(&mut state, Fatal::Unsupported);
            return Err(InstallError::Unsupported(reason));
        }
        let Some(generation) = self.generation.checked_add(1) else {
            let mut state = self.shared.lock();
            self.shared.fail(&mut state, Fatal::GenerationOverflow);
            return Err(InstallError::GenerationOverflow);
        };
        self.generation = generation;
        let key = self.next_key;
        self.next_key += 1;
        // SAFETY: associates this open handle with the open port under `key`.
        if unsafe { CreateIoCompletionPort(handle.as_raw_handle(), self.shared.port.0, key, 0) }
            .is_null()
        {
            // SAFETY: reads this thread's last error.
            return Err(InstallError::Failed(unsafe { GetLastError() }));
        }
        let registration =
            registration(info.VolumeSerialNumber, info.FileId.Identifier, generation);
        // SAFETY: OVERLAPPED and u32 are valid when zeroed.
        let io = unsafe { Box::<Io>::new_zeroed().assume_init() };
        let slot = Slot {
            io: NonNull::from(Box::leak(io)),
            handle,
            path: path.to_path_buf(),
            registration,
            recursive: mode == RecursiveMode::Recursive,
            phase: Phase::Idle,
            stale: false,
            retiring: false,
        };
        let shared = &self.shared;
        let mut state = shared.lock();
        state.slots.insert(key, slot);
        if let Err(code) = shared.arm(&mut state, key) {
            shared.free(&mut state, key);
            shared.fail(&mut state, failure(code));
            return Err(InstallError::Failed(code));
        }
        if let Some(old) = state
            .registry
            .insert(path.to_path_buf(), Entry { key, mode })
        {
            let slot = state
                .slots
                .get_mut(&old.key)
                .expect("registered slot exists");
            slot.stale = true;
            if slot.phase != Phase::Pending {
                shared.free(&mut state, old.key);
            }
        }
        Ok(registration)
    }

    /// Retires one registration after its read drained; a read that does not drain by the deadline is kept for good.
    pub(crate) fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        let shared = &self.shared;
        let mut state = shared.lock();
        if state.unproven.contains(path) {
            return Err(unproven_retirement(path));
        }
        let Some(Entry { key, .. }) = state.registry.remove(path) else {
            return Err(notify::Error::watch_not_found());
        };
        let Some(slot) = state.slots.get_mut(&key) else {
            return Ok(());
        };
        if slot.phase != Phase::Pending {
            shared.free(&mut state, key);
            return Ok(());
        }
        if state.fatal.is_some() {
            // After a fatal status or a worker panic no packet is awaited: the read is unproven at once.
            state.slots.remove(&key).expect("present").leak();
            state.leaked += 1;
            #[cfg(test)]
            shared.stats.leaked.fetch_add(1, Ordering::SeqCst);
            state.unproven.insert(path.to_path_buf());
            admission().poisoned = true;
            return Err(unproven_retirement(path));
        }
        state.slots.get_mut(&key).expect("present").retiring = true;
        let slot = state.slots.get(&key).expect("present");
        #[cfg(test)]
        let suppress = self.hooks.suppress_cancel;
        #[cfg(not(test))]
        let suppress = false;
        if !suppress {
            shared.cancel(slot);
        }
        let leaked_before = state.leaked;
        let deadline = Instant::now() + super::DRAIN;
        while state.slots.contains_key(&key) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.slots.remove(&key).expect("present").leak();
                state.leaked += 1;
                #[cfg(test)]
                shared.stats.leaked.fetch_add(1, Ordering::SeqCst);
                break;
            }
            state = shared
                .released
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        if state.leaked == leaked_before {
            return Ok(()); // its own completion packet released it
        }
        // Leaked here or by the worker: no packet proves this read ended. The retirement stays failed, new native
        // admission is refused now (lock order: state, then admission), and the session asks to be replaced.
        state.unproven.insert(path.to_path_buf());
        admission().poisoned = true;
        shared.fail(&mut state, Fatal::Failed(ERROR_OPERATION_ABORTED));
        Err(unproven_retirement(path))
    }

    pub(crate) fn fatal(&self) -> Option<Fatal> {
        self.shared.lock().fatal
    }

    /// Stops rearming, cancels, drains every owned read until `deadline` and joins the worker. Terminal: a later
    /// call returns the first outcome without waiting again.
    pub(crate) fn shutdown(&mut self, deadline: Instant) -> Result<(), BackendCause> {
        if self.outcome.is_none() {
            {
                let mut state = self.shared.lock();
                state.stopping = true;
                state.deadline = Some(deadline);
                #[cfg(test)]
                let suppress = self.hooks.suppress_cancel;
                #[cfg(not(test))]
                let suppress = false;
                if !suppress {
                    for slot in state
                        .slots
                        .values()
                        .filter(|slot| slot.phase == Phase::Pending)
                    {
                        self.shared.cancel(slot);
                    }
                }
            }
            self.shared.wake();
            if let Some(worker) = self.worker.take() {
                // The worker returns by the deadline: its waits are bounded by it.
                if worker.join().is_err() {
                    self.shared.lock().panicked = true;
                }
            }
            #[cfg(test)]
            self.shared.stats.joined.store(true, Ordering::SeqCst);
            let mut state = self.shared.lock();
            if state.panicked {
                // A panicked worker proves nothing about the requests it left: keep them all for good.
                for key in state.slots.keys().copied().collect::<Vec<_>>() {
                    state.slots.remove(&key).expect("listed").leak();
                    state.leaked += 1;
                    #[cfg(test)]
                    self.shared.stats.leaked.fetch_add(1, Ordering::SeqCst);
                }
            }
            let (leaked, proven) = (state.leaked, state.leaked == 0 && !state.panicked);
            drop(state);
            if !proven {
                // Published before this shutdown (or the Drop running it) returns; running healthy adapters go on.
                admission().poisoned = true;
            }
            self.outcome = Some(if proven { Ok(()) } else { Err(leaked) });
        }
        match self.outcome {
            Some(Err(unproven)) => Err(BackendCause::DrainTimeout { unproven }),
            _ => Ok(()),
        }
    }

    /// The retained ingress sender, for the name-only replacement after a proven shutdown.
    pub(crate) fn take_sender(&mut self) -> Option<EventSender> {
        self.sender.take()
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> Arc<Stats> {
        self.shared.stats.clone()
    }

    /// Makes the next completion of `path`'s read report `error` and `bytes` instead of its cancellation.
    #[cfg(test)]
    pub(crate) fn injector(&self) -> Injector {
        Injector(self.shared.clone())
    }
}

impl Drop for NativeWatcher {
    /// On unwinding (or any path that skipped `shutdown`), the same stop, cancel, drain and join.
    fn drop(&mut self) {
        let _ = self.shutdown(Instant::now() + super::DRAIN);
    }
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Injector(Arc<Shared>);

#[cfg(test)]
impl Injector {
    pub(crate) fn inject(&self, path: &Path, error: u32, bytes: u32) -> bool {
        let mut state = self.0.lock();
        let Some(&Entry { key, .. }) = state.registry.get(path) else {
            return false;
        };
        if state
            .slots
            .get(&key)
            .is_none_or(|slot| slot.phase != Phase::Pending)
        {
            return false;
        }
        state.inject = Some((key, error, bytes));
        let slot = state.slots.get(&key).expect("present");
        self.0.cancel(slot) == Cancel::Requested
    }

    pub(crate) fn fatal(&self) -> Option<Fatal> {
        self.0.lock().fatal
    }

    /// Makes the worker's next dequeue report a failure of the completion port itself, and wakes it.
    pub(crate) fn fail_port(&self, error: u32) {
        self.0.lock().port_failure = Some(error);
        self.0.wake();
    }
}

#[cfg(test)]
pub(super) mod tests;

impl Registrar for NativeWatcher {
    fn install(&mut self, path: &Path, dir: &Directory, mode: RecursiveMode) -> bool {
        NativeWatcher::install(self, path, dir, mode).is_ok()
    }

    fn retire(&mut self, path: &Path) -> bool {
        match self.unwatch(path) {
            Ok(()) => true,
            Err(error) => matches!(error.kind, notify::ErrorKind::WatchNotFound),
        }
    }

    fn registered(&self) -> Vec<notify::WatchedPath> {
        self.shared
            .lock()
            .registry
            .iter()
            .map(|(path, entry)| notify::WatchedPath::new(path.clone(), entry.mode))
            .collect()
    }
}

/// Reads a handle's `FILE_ID_INFO`: the full 64-bit volume serial and the 128-bit file ID.
pub(crate) fn file_id_info(handle: &File) -> io::Result<FILE_ID_INFO> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FileIdInfo, GetFileInformationByHandleEx};
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the handle is open and `info` is writable storage of the size passed.
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

/// Opens a file or directory for its identity only: no data access, no reparse point followed.
pub(crate) fn open_for_identity(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// S-T: a simulated native provider for tests. It reports the real `FILE_ID_INFO` of owned handles through
/// `send_native`, and everything it sends is labelled `simulated`: it is never evidence about the adapter.
#[cfg(test)]
#[allow(dead_code)] // S-T: provided for the stage-4 consumer's tests.
pub(crate) struct SimulatedNative {
    pub label: &'static str,
    sender: EventSender,
    registration: Registration,
    /// Batches sent so far, so a test can tell whether all of them were absorbed at a witness (review 82-B4).
    sent: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
#[allow(dead_code)] // S-T: provided for the stage-4 consumer's tests.
impl SimulatedNative {
    pub(crate) fn new(sender: EventSender, root: &Path, generation: u64) -> io::Result<Self> {
        let info = file_id_info(&open_for_identity(root)?)?;
        Ok(Self {
            label: "simulated",
            sender,
            registration: Registration {
                volume: info.VolumeSerialNumber.to_le_bytes(),
                root_id: info.FileId.Identifier,
                generation,
            },
            sent: Default::default(),
        })
    }

    /// The number of batches this provider has sent.
    pub(crate) fn sent(&self) -> usize {
        self.sent.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The registration every batch of this provider is reported under.
    pub(crate) fn registration(&self) -> Registration {
        self.registration
    }

    /// The endpoint `path` has now, read from `path` and its parent, for a later report.
    pub(crate) fn endpoint(path: &Path, role: Role) -> io::Result<Endpoint> {
        let info = file_id_info(&open_for_identity(path)?)?;
        let parent = file_id_info(&open_for_identity(path.parent().unwrap_or(path))?)?;
        Ok(Endpoint {
            role,
            id: NativeId {
                volume: info.VolumeSerialNumber.to_le_bytes(),
                file_id: info.FileId.Identifier,
            },
            parent_id: parent.FileId.Identifier,
            kind: if path.is_dir() { Kind::Dir } else { Kind::File },
        })
    }

    /// Sends one name-only event for `path` with the endpoint read from `path` and its parent.
    pub(crate) fn send(&self, kind: notify::EventKind, path: &Path, role: Role) -> io::Result<()> {
        self.send_endpoints(kind, &[(path.to_path_buf(), Self::endpoint(path, role)?)])
    }

    /// Sends one event whose paths carry the given endpoints, path for endpoint, as captured earlier.
    pub(crate) fn send_endpoints(
        &self,
        kind: notify::EventKind,
        endpoints: &[(PathBuf, Endpoint)],
    ) -> io::Result<()> {
        let mut event = notify::Event::new(kind);
        for (path, _) in endpoints {
            event = event.add_path(path.clone());
        }
        let native = NativeBatch {
            registration: self.registration,
            endpoints: endpoints.iter().map(|(_, e)| *e).collect(),
            simulated: true,
        };
        self.sender
            .send_native(event, native)
            .map_err(io::Error::other)?;
        self.sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}
