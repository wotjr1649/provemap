//! The Windows native producer (docs/architecture.md §4, §14): `ReadDirectoryChangesExW` extended records read
//! through one I/O completion port, each bound to its checked registration and delivered with the name-only path batch
//! notify would build for it. Only a positive local-NTFS answer admits it; otherwise the name-only producer runs.
// Stage-3 seam: inert until the adapter lands; nothing here is reachable from production yet.
#![allow(dead_code)]

use super::ingress::EventSender;
use super::{Directory, Fatal, Registrar};
use crate::store::BackendCause;
use crate::store::native::{Kind, Registration, Role};
use notify::RecursiveMode;
use std::fs::File;
use std::io;
use std::path::Path;
use std::time::Instant;
use windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO;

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
pub(crate) enum Capability {
    Native(Api),
    Unsupported(Reason),
}

#[derive(Debug)]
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
        api: || None,
        file_system: |_| Err(io::Error::from(io::ErrorKind::Unsupported)),
        volume_path: |_, _| Err(io::Error::from(io::ErrorKind::Unsupported)),
        drive_type: |_| 0,
        file_id: |_| Err(io::Error::from(io::ErrorKind::Unsupported)),
    };
}

/// Decides whether `handle`'s volume gives the identities the adapter reports.
pub(crate) fn probe(_handle: &File, _steps: &Steps) -> Capability {
    Capability::Unsupported(Reason::MissingApi)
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

/// Validates a whole completion, then returns its records.
pub(crate) fn decode(_bytes: &[u8]) -> Result<Vec<Record<'_>>, DecodeError> {
    Ok(vec![])
}

impl Record<'_> {
    /// Role and kind, as the stage-4 consumer will read them.
    pub(crate) fn role_kind(&self) -> (Role, Kind) {
        (Role::Content, Kind::Unknown)
    }

    /// The name as the OS reported it, unpaired surrogates included.
    pub(crate) fn name(&self) -> std::ffi::OsString {
        std::ffi::OsString::new()
    }
}

/// A 64-bit NTFS file reference in the 16-byte `FILE_ID_INFO` form.
pub(crate) fn file_id_bytes(_id: u64) -> [u8; 16] {
    [0; 16]
}

/// The registration of a checked directory: its full 64-bit volume serial, its file ID and the install generation.
pub(crate) fn registration(_volume: u64, _root_id: [u8; 16], _generation: u64) -> Registration {
    Registration {
        volume: [0; 8],
        root_id: [0; 16],
        generation: 0,
    }
}

/// Validates a whole completion, then sends each record as its own batch: the path notify would report for it and
/// its endpoint. A malformed completion is loss and sends nothing.
pub(crate) fn deliver(
    _sender: &EventSender,
    _dir: &Path,
    _registration: Registration,
    _bytes: &[u8],
) -> Result<usize, DecodeError> {
    Ok(0)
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

/// Classifies `GetQueuedCompletionStatus`'s answer.
pub(crate) fn classify_completion(
    _dequeued: bool,
    _overlapped: bool,
    _key: usize,
    _bytes: u32,
    _error: u32,
) -> Packet {
    Packet::Timeout
}

/// What `CancelIoEx` answered: never a completion of the read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cancel {
    Requested,
    NotFound,
    Failed(u32),
}

pub(crate) fn cancel_outcome(_ok: bool, _error: u32) -> Cancel {
    Cancel::Requested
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

pub(crate) fn completion_outcome(_error: u32, _bytes: u32) -> Outcome {
    Outcome::Records
}

/// Why an install failed.
#[derive(Debug)]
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

/// Counters a test reads after the adapter stopped.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct Stats {
    pub armed: std::sync::atomic::AtomicUsize,
    pub completions: std::sync::atomic::AtomicUsize,
    pub cancels: std::sync::atomic::AtomicUsize,
    pub pending: std::sync::atomic::AtomicUsize,
    pub leaked: std::sync::atomic::AtomicUsize,
    pub sent: std::sync::atomic::AtomicUsize,
    pub stale: std::sync::atomic::AtomicUsize,
    pub joined: std::sync::atomic::AtomicBool,
}

/// The adapter: one completion-port worker and one outstanding read per registration.
pub(crate) struct NativeWatcher {
    sender: Option<EventSender>,
}

/// Whether an unproven teardown in this process has refused every later native admission.
pub(crate) fn admission_poisoned() -> bool {
    false
}

impl NativeWatcher {
    /// Admits the adapter unless an earlier teardown in this process could not prove its reads drained.
    pub(crate) fn start(_sender: EventSender, _hooks: Hooks) -> Result<Self, Reason> {
        Err(Reason::MissingApi)
    }

    /// Installs a registration for the checked `dir`, opening and checking its own handle.
    pub(crate) fn install(
        &mut self,
        _path: &Path,
        _dir: &Directory,
        _mode: RecursiveMode,
    ) -> Result<Registration, InstallError> {
        Err(InstallError::Unsupported(Reason::MissingApi))
    }

    /// Retires one registration after its read drained.
    pub(crate) fn unwatch(&mut self, _path: &Path) -> notify::Result<()> {
        Err(notify::Error::watch_not_found())
    }

    pub(crate) fn fatal(&self) -> Option<Fatal> {
        None
    }

    /// Stops rearming, cancels, drains every owned read until `deadline` and joins the worker. Terminal: a later
    /// call returns the first outcome without waiting again.
    pub(crate) fn shutdown(&mut self, _deadline: Instant) -> Result<(), BackendCause> {
        Ok(())
    }

    /// The retained ingress sender, for the name-only replacement after a proven shutdown.
    pub(crate) fn take_sender(&mut self) -> Option<EventSender> {
        self.sender.take()
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> std::sync::Arc<Stats> {
        std::sync::Arc::default()
    }

    /// Makes the next completion of `path`'s read report `error` and `bytes` instead of its cancellation.
    #[cfg(test)]
    pub(crate) fn injector(&self) -> Injector {
        Injector
    }
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Injector;

#[cfg(test)]
impl Injector {
    pub(crate) fn inject(&self, _path: &Path, _error: u32, _bytes: u32) -> bool {
        false
    }

    pub(crate) fn fatal(&self) -> Option<Fatal> {
        None
    }
}

#[cfg(test)]
mod tests;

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
        vec![]
    }
}

/// Reads a handle's `FILE_ID_INFO`: the full 64-bit volume serial and the 128-bit file ID.
fn file_id_info(handle: &File) -> io::Result<FILE_ID_INFO> {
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
fn open_for_identity(path: &Path) -> io::Result<File> {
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
pub(crate) struct SimulatedNative {
    pub label: &'static str,
    sender: EventSender,
    registration: Registration,
}

#[cfg(test)]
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
        })
    }

    /// Sends one name-only event for `path` with the endpoint read from `path` and its parent.
    pub(crate) fn send(&self, kind: notify::EventKind, path: &Path, role: Role) -> io::Result<()> {
        let info = file_id_info(&open_for_identity(path)?)?;
        let parent = file_id_info(&open_for_identity(path.parent().unwrap_or(path))?)?;
        let endpoint = crate::store::native::Endpoint {
            role,
            id: crate::store::native::NativeId {
                volume: info.VolumeSerialNumber.to_le_bytes(),
                file_id: info.FileId.Identifier,
            },
            parent_id: parent.FileId.Identifier,
            kind: if path.is_dir() { Kind::Dir } else { Kind::File },
        };
        let native = super::ingress::NativeBatch {
            registration: self.registration,
            endpoints: Box::new([endpoint]),
        };
        self.sender
            .send_native(notify::Event::new(kind).add_path(path.to_path_buf()), native)
            .map_err(io::Error::other)
    }
}
