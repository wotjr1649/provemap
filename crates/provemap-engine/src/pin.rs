//! Directory pins and creation relative to a pin (docs/architecture.md §2, "Data directory"). Windows only: elsewhere
//! every call fails with "unsupported", so the placed constructors refuse.
//!
//! A pin is a directory handle opened without FILE_SHARE_DELETE. While it lives, the directory cannot be renamed or
//! deleted, and neither can any of its ancestors (NTFS refuses to rename a directory that has an open handle below it).
//! A directory provemap creates is created by one NtCreateFile call relative to its parent's pin, so the handle it
//! returns is the directory that call created: nothing provemap makes is ever found again by path before it is pinned.

use std::io;

/// The full identity of a file system object: volume serial number and the 128-bit file id (FILE_ID_INFO). The 64-bit
/// file index of BY_HANDLE_FILE_INFORMATION is not unique on ReFS, so it is never used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct FileId {
    volume: u64,
    id: [u8; 16],
}

impl FileId {
    #[cfg(test)]
    pub(crate) fn new(volume: u64, id: [u8; 16]) -> Self {
        FileId { volume, id }
    }
}

/// Why a pin could not be had.
#[derive(Debug)]
pub(crate) enum PinError {
    /// A sharing violation: another handle holds the directory without sharing (an initialization in progress).
    Busy,
    /// A reparse point, cloud placeholder or something that is not a directory.
    Refused(crate::confine::Refusal),
    /// The handle's final path is not the requested one (a link or an alias on the way).
    Mismatch(String),
    Io(io::Error),
}

impl From<io::Error> for PinError {
    fn from(e: io::Error) -> Self {
        PinError::Io(e)
    }
}

/// Why a relative creation failed.
#[derive(Debug)]
pub(crate) enum CreateError {
    /// The name exists already (STATUS_OBJECT_NAME_COLLISION): somebody else created it.
    Exists,
    Io(io::Error),
}

#[cfg(windows)]
mod imp {
    use super::{CreateError, FileId, PinError};
    use crate::confine::{self, Refusal, attribute_refusal, final_path, long_path, tag_info};
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::{Path, PathBuf};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT,
        FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
    };
    use windows_sys::Win32::Foundation::{
        HANDLE, OBJ_CASE_INSENSITIVE, STATUS_OBJECT_NAME_COLLISION, UNICODE_STRING,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    const ERROR_SHARING_VIOLATION: i32 = 32;
    const FILE_LIST_DIRECTORY: u32 = 0x1;
    const FILE_ADD_FILE: u32 = 0x2;
    const FILE_ADD_SUBDIRECTORY: u32 = 0x4;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const SHARE_READ_WRITE: u32 = 3; // never FILE_SHARE_DELETE

    /// A held directory handle (see the module comment).
    #[derive(Debug)]
    pub(crate) struct Pin {
        file: File,
        path: PathBuf,
    }

    fn same(a: &Path, b: &Path) -> bool {
        confine::fold_case(&confine::strip_verbatim(a).to_string_lossy())
            == confine::fold_case(&confine::strip_verbatim(b).to_string_lossy())
    }

    impl Pin {
        /// Pins an existing directory by path: opened without following a final reparse point and without delete
        /// sharing, then checked on the handle (a directory, no reparse point or placeholder) and by comparing its
        /// final path with the long form of the requested path (a link or an 8.3 alias on the way makes them differ).
        pub(crate) fn open(path: &Path, write: bool) -> Result<Pin, PinError> {
            let mut access = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
            if write {
                access |= FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY;
            }
            let file = match OpenOptions::new()
                .access_mode(access)
                .share_mode(SHARE_READ_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
            {
                Ok(f) => f,
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                    return Err(PinError::Busy);
                }
                Err(e) => return Err(PinError::Io(e)),
            };
            let (attributes, tag) = tag_info(&file)?;
            if let Some(r) = attribute_refusal(attributes, tag) {
                return Err(PinError::Refused(r));
            }
            if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
                return Err(PinError::Refused(Refusal::NotAFile));
            }
            let fin = final_path(&file)?;
            let long = long_path(path)?;
            if !same(&fin, &long) {
                return Err(PinError::Mismatch(format!(
                    "{:?} resolves to {:?}",
                    long.display().to_string(),
                    fin.display().to_string()
                )));
            }
            Ok(Pin {
                file,
                path: confine::strip_verbatim(&fin),
            })
        }

        pub(crate) fn path(&self) -> &Path {
            &self.path
        }

        /// The full identity of the pinned object; an error when the file system cannot give it (the caller refuses:
        /// there is no fallback to the 64-bit file index).
        pub(crate) fn identity(&self) -> io::Result<FileId> {
            let mut info = FILE_ID_INFO::default();
            // SAFETY: `info` is a FILE_ID_INFO of the size passed; the handle is open.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    self.file.as_raw_handle(),
                    FileIdInfo,
                    (&raw mut info).cast(),
                    size_of::<FILE_ID_INFO>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(FileId {
                volume: info.VolumeSerialNumber,
                id: info.FileId.Identifier,
            })
        }

        /// Closes the handle and returns the path (the hand-over of an exclusive creator, docs/architecture.md §2).
        pub(crate) fn into_path(self) -> PathBuf {
            self.path
        }

        /// Creates `name` (one component) in this directory with one NtCreateFile call relative to the pin's handle,
        /// so no path is resolved: the returned pin is the directory this call made. `exclusive` shares nothing, so
        /// nobody can open the new directory until the creator closes it; otherwise it shares read and write.
        pub(crate) fn create_child(&self, name: &str, exclusive: bool) -> Result<Pin, CreateError> {
            let access = FILE_LIST_DIRECTORY
                | FILE_ADD_FILE
                | FILE_ADD_SUBDIRECTORY
                | FILE_READ_ATTRIBUTES
                | SYNCHRONIZE;
            let options =
                FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT;
            let share = if exclusive { 0 } else { SHARE_READ_WRITE };
            let file = self.nt_create(name, access, share, options)?;
            let path = self.path.join(name);
            let child = Pin { file, path };
            // what NtCreateFile returned must be the directory named `name` here (it always is; this is a tripwire)
            let fin = final_path(&child.file).map_err(CreateError::Io)?;
            if !same(&fin, &child.path) {
                return Err(CreateError::Io(io::Error::other(format!(
                    "created directory resolves to {:?}",
                    fin.display().to_string()
                ))));
            }
            Ok(child)
        }

        /// Creates the file `name` in this directory the same way, sharing nothing, for writing.
        pub(crate) fn create_file(&self, name: &str) -> Result<File, CreateError> {
            self.nt_create(
                name,
                GENERIC_WRITE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                0,
                FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
            )
        }

        fn nt_create(
            &self,
            name: &str,
            access: u32,
            share: u32,
            options: u32,
        ) -> Result<File, CreateError> {
            if name.is_empty() || name.contains(['\\', '/', ':', '\0']) {
                return Err(CreateError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a single path component",
                )));
            }
            let mut wide: Vec<u16> = name.encode_utf16().collect();
            let len = u16::try_from(wide.len() * 2).map_err(|_| {
                CreateError::Io(io::Error::new(io::ErrorKind::InvalidInput, "name too long"))
            })?;
            let name_string = UNICODE_STRING {
                Length: len,
                MaximumLength: len,
                Buffer: wide.as_mut_ptr(),
            };
            let attributes = OBJECT_ATTRIBUTES {
                Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
                RootDirectory: self.file.as_raw_handle() as HANDLE,
                ObjectName: &name_string,
                Attributes: OBJ_CASE_INSENSITIVE,
                SecurityDescriptor: std::ptr::null(),
                SecurityQualityOfService: std::ptr::null(),
            };
            let mut handle: HANDLE = std::ptr::null_mut();
            // SAFETY: an all-zero IO_STATUS_BLOCK is a valid output buffer.
            let mut status_block: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
            // SAFETY: every pointer refers to a live local (`name_string` and its buffer `wide` outlive the call); the
            // root directory handle is open; FILE_CREATE makes the call fail rather than open an existing name.
            let status = unsafe {
                NtCreateFile(
                    &mut handle,
                    access,
                    &attributes,
                    &mut status_block,
                    std::ptr::null(),
                    FILE_ATTRIBUTE_NORMAL,
                    share,
                    FILE_CREATE,
                    options,
                    std::ptr::null::<c_void>(),
                    0,
                )
            };
            if status == STATUS_OBJECT_NAME_COLLISION {
                return Err(CreateError::Exists);
            }
            if status < 0 {
                return Err(CreateError::Io(io::Error::other(format!(
                    "NtCreateFile failed with status 0x{:08X}",
                    status as u32
                ))));
            }
            // SAFETY: NtCreateFile returned a new handle that nothing else owns.
            Ok(unsafe { File::from_raw_handle(handle as _) })
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{CreateError, FileId, PinError};
    use std::fs::File;
    use std::io;
    use std::path::{Path, PathBuf};

    #[derive(Debug)]
    pub(crate) struct Pin {
        path: PathBuf,
    }

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "data placement is implemented for Windows only",
        )
    }

    impl Pin {
        pub(crate) fn open(_path: &Path, _write: bool) -> Result<Pin, PinError> {
            Err(PinError::Io(unsupported()))
        }
        pub(crate) fn path(&self) -> &Path {
            &self.path
        }
        pub(crate) fn identity(&self) -> io::Result<FileId> {
            Err(unsupported())
        }
        pub(crate) fn into_path(self) -> PathBuf {
            self.path
        }
        pub(crate) fn create_child(
            &self,
            _name: &str,
            _exclusive: bool,
        ) -> Result<Pin, CreateError> {
            Err(CreateError::Io(unsupported()))
        }
        pub(crate) fn create_file(&self, _name: &str) -> Result<File, CreateError> {
            Err(CreateError::Io(unsupported()))
        }
    }
}

pub(crate) use imp::Pin;

#[cfg(test)]
mod tests {
    use super::FileId;

    /// A ReFS-style identity can differ only in the high 64 bits: the comparison must see all of it.
    #[test]
    fn identities_that_share_their_low_64_bits_are_different() {
        let mut low = [0u8; 16];
        low[..8].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        let mut other = low;
        other[8..].copy_from_slice(&1u64.to_le_bytes());
        assert_ne!(FileId::new(7, low), FileId::new(7, other));
        assert_ne!(FileId::new(7, low), FileId::new(8, low));
        assert_eq!(FileId::new(7, low), FileId::new(7, low));
    }
}
