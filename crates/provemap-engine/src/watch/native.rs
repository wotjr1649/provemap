//! The Windows native producer (docs/architecture.md §4, §14): `ReadDirectoryChangesExW` extended records read
//! through one I/O completion port, each bound to its checked registration and delivered with the name-only path batch
//! notify would build for it. Only a positive local-NTFS answer admits it; otherwise the name-only producer runs.
// Stage-3 seam: inert until the adapter lands; nothing here is reachable from production yet.
#![allow(dead_code)]

use super::ingress::{EventSender, NativeBatch};
use crate::store::native::{Endpoint, NativeId};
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
    let len = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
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
        && path[prefix.len()..prefix.len() + 36]
            .iter()
            .all(|&unit| unit == u16::from(b'-') || char::from_u32(unit.into()).is_some_and(|c| c.is_ascii_hexdigit()))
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
        if name_len % 2 != 0 {
            return Err(DecodeError::OddName { at });
        }
        if next != 0 {
            if at + next >= bytes.len() {
                return Err(DecodeError::PastEnd { at });
            }
            if next % 4 != 0 {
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
        self.name
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect()
    }

    /// The name as the OS reported it, unpaired surrogates included.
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

/// Validates a whole completion, then sends each record as its own batch: the path notify would report for it and
/// its endpoint. A malformed completion is loss and sends nothing.
pub(crate) fn deliver(
    sender: &EventSender,
    dir: &Path,
    registration: Registration,
    bytes: &[u8],
) -> Result<usize, DecodeError> {
    use std::os::windows::ffi::OsStringExt;
    let records = decode(bytes).inspect_err(|_| sender.raise_loss())?;
    for record in &records {
        let units = record.units();
        // notify trims leading separators before joining the name to the registered path.
        let start = units
            .iter()
            .position(|&unit| unit != u16::from(b'\\') && unit != u16::from(b'/'))
            .unwrap_or(units.len());
        let path = dir.join(std::ffi::OsString::from_wide(&units[start..]));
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
        };
        // A closed consumer is noticed by the loop that owns this producer; nothing is lost by stopping here.
        if sender
            .send_native(notify::Event::new(record.event_kind()).add_path(path), native)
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
        let endpoint = Endpoint {
            role,
            id: NativeId {
                volume: info.VolumeSerialNumber.to_le_bytes(),
                file_id: info.FileId.Identifier,
            },
            parent_id: parent.FileId.Identifier,
            kind: if path.is_dir() { Kind::Dir } else { Kind::File },
        };
        let native = NativeBatch {
            registration: self.registration,
            endpoints: Box::new([endpoint]),
        };
        self.sender
            .send_native(notify::Event::new(kind).add_path(path.to_path_buf()), native)
            .map_err(io::Error::other)
    }
}
