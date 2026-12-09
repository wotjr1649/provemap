//! Quiescent registration and exact restoration of SQLite's per-name syscall overrides.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static WRAPPER: AtomicUsize = AtomicUsize::new(0);

pub(super) fn wrapper_address() -> usize {
    WRAPPER.load(Ordering::Acquire)
}

type GetCall = unsafe extern "C" fn(*mut ffi::sqlite3_vfs, *const c_char) -> Option<Syscall>;
type SetCall = unsafe extern "C" fn(*mut ffi::sqlite3_vfs, *const c_char, Option<Syscall>) -> c_int;

const NAMES: [&CStr; 6] = [
    c"CreateFileW",
    c"WriteFile",
    c"SetEndOfFile",
    c"CloseHandle",
    c"DeleteFileW",
    c"CreateFileMappingW",
];

#[derive(Clone, Copy)]
struct Hook {
    name: &'static CStr,
    original: Syscall,
    shim: Syscall,
}

#[derive(Debug, PartialEq, Eq)]
enum InstallFailure {
    Coverage,
    Install,
    Rollback,
    Restore,
    VfsRegistration,
}

fn install_hooks(
    hooks: &[Hook],
    mut update: impl FnMut(&CStr, Syscall) -> bool,
) -> Result<(), InstallFailure> {
    for (index, hook) in hooks.iter().enumerate() {
        if !update(hook.name, hook.shim) {
            // The failed slot may have been written even if reading it back failed.
            return match restore_hooks(&hooks[..=index], update) {
                Ok(()) => Err(InstallFailure::Install),
                Err(_) => Err(InstallFailure::Rollback),
            };
        }
    }
    Ok(())
}

fn restore_hooks(
    hooks: &[Hook],
    mut update: impl FnMut(&CStr, Syscall) -> bool,
) -> Result<(), InstallFailure> {
    let mut verified = true;
    for hook in hooks.iter().rev() {
        verified &= update(hook.name, hook.original);
    }
    if verified {
        Ok(())
    } else {
        Err(InstallFailure::Restore)
    }
}

fn audited_build(source: &CStr, options: &[&str]) -> bool {
    source == SOURCE_ID
        && ["THREADSAFE=1", "MUTEX_W32", "DEFAULT_MMAP_SIZE=0"]
            .iter()
            .all(|required| options.contains(required))
        && (options.contains(&"MAX_MMAP_SIZE=0x7fff0000")
            || options.contains(&"MAX_MMAP_SIZE=2147418112"))
        && !options.iter().any(|option| {
            matches!(
                option.split('=').next(),
                Some("ENABLE_SETLK_TIMEOUT" | "MMAP_READWRITE" | "OMIT_WAL" | "NO_SYNC")
            )
        })
}

struct Syscalls {
    parent: *mut ffi::sqlite3_vfs,
    get: GetCall,
    set: SetCall,
}

impl Syscalls {
    fn get(&self, name: &CStr) -> Option<Syscall> {
        // SAFETY: parent is SQLite's static VFS, and the name is NUL-terminated.
        unsafe { (self.get)(self.parent, name.as_ptr()) }
    }

    fn update(&self, name: &CStr, function: Syscall) -> bool {
        // SAFETY: only this integration test selects handlers, while no connection or thread is active.
        let rc = unsafe { (self.set)(self.parent, name.as_ptr(), Some(function)) };
        let read_back = self.get(name).map(|f| f as usize);
        rc == ffi::SQLITE_OK && read_back == Some(function as usize)
    }
}

pub struct Installation {
    calls: Syscalls,
    hooks: [Hook; NAMES.len()],
    wrapper: *mut ffi::sqlite3_vfs,
}

impl Installation {
    pub fn install() -> Self {
        Self::try_install().expect("install and verify audited SQLite Windows VFS callbacks")
    }

    fn try_install() -> Result<Self, InstallFailure> {
        // SAFETY: only one test in this binary uses SQLite, and it has no connection yet.
        unsafe {
            if ffi::sqlite3_initialize() != ffi::SQLITE_OK {
                return Err(InstallFailure::Coverage);
            }
            let source = CStr::from_ptr(ffi::sqlite3_sourceid());
            let options = (0..)
                .map(|n| ffi::sqlite3_compileoption_get(n))
                .take_while(|p| !p.is_null())
                .map(|p| CStr::from_ptr(p).to_str().unwrap_or_default())
                .collect::<Vec<_>>();
            if ffi::sqlite3_libversion_number() != 3_054_001 || !audited_build(source, &options) {
                return Err(InstallFailure::Coverage);
            }
            let parent = ffi::sqlite3_vfs_find(null());
            let base = parent.as_ref().ok_or(InstallFailure::Coverage)?;
            // The pinned win32 VFS uses MAX_PATH*4 and the mmap-capable winFile layout.
            let (vfs_bytes, file_bytes) = if size_of::<usize>() == 8 {
                (168, 96)
            } else {
                (88, 64)
            };
            if base.iVersion != 3
                || size_of::<ffi::sqlite3_vfs>() != vfs_bytes
                || base.szOsFile != file_bytes
                || base.mxPathname != 1040
                || base.zName.is_null()
                || CStr::from_ptr(base.zName) != c"win32"
                || ffi::sqlite3_vfs_find(c"win32".as_ptr()) != parent
                || !ffi::sqlite3_vfs_find(VFS_NAME.as_ptr()).is_null()
                || base.xNextSystemCall.is_none()
            {
                return Err(InstallFailure::Coverage);
            }
            let calls = Syscalls {
                parent,
                get: base.xGetSystemCall.ok_or(InstallFailure::Coverage)?,
                set: base.xSetSystemCall.ok_or(InstallFailure::Coverage)?,
            };
            if calls.get(c"CreateFileMappingFromApp").is_some() {
                return Err(InstallFailure::Coverage);
            }

            let [
                Some(create_orig),
                Some(write_orig),
                Some(truncate_orig),
                Some(close_orig),
                Some(delete_orig),
                Some(mapping_orig),
            ] = NAMES.map(|name| calls.get(name))
            else {
                return Err(InstallFailure::Coverage);
            };
            let shims = [
                std::mem::transmute::<Create, Syscall>(create),
                std::mem::transmute::<Write, Syscall>(write),
                std::mem::transmute::<FileCall, Syscall>(truncate),
                std::mem::transmute::<FileCall, Syscall>(close),
                std::mem::transmute::<Delete, Syscall>(delete),
                std::mem::transmute::<Mapping, Syscall>(mapping),
            ];
            let saved = [
                create_orig,
                write_orig,
                truncate_orig,
                close_orig,
                delete_orig,
                mapping_orig,
            ];
            let hooks = std::array::from_fn(|i| Hook {
                name: NAMES[i],
                original: saved[i],
                shim: shims[i],
            });
            // Only the erased registration crosses the SQLite table. Calls use the audited WINAPI types.
            ORIGINALS
                .set(Originals {
                    parent: parent as usize,
                    open: base.xOpen.ok_or(InstallFailure::Coverage)?,
                    create: std::mem::transmute::<Syscall, Create>(create_orig),
                    write: std::mem::transmute::<Syscall, Write>(write_orig),
                    truncate: std::mem::transmute::<Syscall, FileCall>(truncate_orig),
                    close: std::mem::transmute::<Syscall, FileCall>(close_orig),
                    delete: std::mem::transmute::<Syscall, Delete>(delete_orig),
                    mapping: std::mem::transmute::<Syscall, Mapping>(mapping_orig),
                })
                .map_err(|_| InstallFailure::Coverage)?;

            let mut copy = *base;
            copy.pNext = null_mut();
            copy.zName = VFS_NAME.as_ptr();
            copy.xOpen = Some(open);
            let wrapper = Box::new(copy);
            install_hooks(&hooks, |name, f| calls.update(name, f))?;

            let wrapper = Box::into_raw(wrapper);
            WRAPPER.store(wrapper as usize, Ordering::Release);
            let mut installation = Self {
                calls,
                hooks,
                wrapper,
            };
            if ffi::sqlite3_vfs_register(wrapper, 1) != ffi::SQLITE_OK
                || ffi::sqlite3_vfs_find(null()) != wrapper
                || ffi::sqlite3_vfs_find(VFS_NAME.as_ptr()) != wrapper
            {
                installation.restore()?;
                return Err(InstallFailure::VfsRegistration);
            }

            let relevant = options
                .iter()
                .filter(|option| {
                    let name = option.split('=').next().unwrap_or_default();
                    matches!(
                        name,
                        "THREADSAFE"
                            | "MUTEX_W32"
                            | "DEFAULT_MMAP_SIZE"
                            | "MAX_MMAP_SIZE"
                            | "ENABLE_SETLK_TIMEOUT"
                            | "MMAP_READWRITE"
                            | "OMIT_WAL"
                            | "NO_SYNC"
                    )
                })
                .collect::<Vec<_>>();
            eprintln!(
                "WAL observer SQLite 3.54.1 {source:?}, source SHA-256 {SOURCE_SHA256}, \
                 parent VFS win32 v3, options {relevant:?}, six named Win32 calls verified"
            );
            eprintln!(
                "WAL observer overhead: the mutex serializes hooked size operations. \
                 Before/after EOF queries, path and file-ID lookups, and bookkeeping add \
                 execution time and memory allocations."
            );
            Ok(installation)
        }
    }

    pub fn address(&self) -> usize {
        self.wrapper as usize
    }

    fn restore(&mut self) -> Result<(), InstallFailure> {
        let wrapper = std::mem::replace(&mut self.wrapper, null_mut());
        let restored = restore_hooks(&self.hooks, |name, f| self.calls.update(name, f));
        // SAFETY: workloads join and drop every connection before this runs. The wrapper
        // allocation was transferred from Box and retained until unregistration is verified.
        let vfs_restored = unsafe {
            let rc = ffi::sqlite3_vfs_unregister(wrapper);
            let restored = rc == ffi::SQLITE_OK
                && ffi::sqlite3_vfs_find(VFS_NAME.as_ptr()).is_null()
                && ffi::sqlite3_vfs_find(null()) == self.calls.parent;
            if restored {
                drop(Box::from_raw(wrapper));
                WRAPPER.store(0, Ordering::Release);
            }
            restored
        };
        if vfs_restored {
            restored
        } else {
            Err(InstallFailure::Restore)
        }
    }

    pub fn finish(mut self) {
        self.restore()
            .expect("restore and verify the exact original SQLite callbacks and default VFS");
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        if !self.wrapper.is_null() && self.restore().is_err() {
            // A second panic would hide the original workload failure. Fail this process closed.
            eprintln!("WAL observer could not verify restoration");
            std::process::abort();
        }
    }
}

pub fn check_installation_failures() {
    const OPTIONS: [&str; 4] = [
        "THREADSAFE=1",
        "MUTEX_W32",
        "DEFAULT_MMAP_SIZE=0",
        "MAX_MMAP_SIZE=0x7fff0000",
    ];
    assert!(audited_build(SOURCE_ID, &OPTIONS));
    assert!(!audited_build(c"unsupported-source", &OPTIONS));
    assert!(!audited_build(SOURCE_ID, &OPTIONS[1..]));
    assert!(!audited_build(
        SOURCE_ID,
        &[OPTIONS.as_slice(), &["MMAP_READWRITE"]].concat()
    ));

    unsafe extern "C" fn original() {
        std::hint::black_box(1);
    }
    unsafe extern "C" fn shim() {
        std::hint::black_box(2);
    }
    let (original, shim): (Syscall, Syscall) = (original, shim);
    let hooks = [
        Hook {
            name: c"first",
            original,
            shim,
        },
        Hook {
            name: c"second",
            original,
            shim,
        },
        Hook {
            name: c"third",
            original,
            shim,
        },
    ];
    let mut table = [original as usize; 3];
    let result = install_hooks(&hooks, |name, f| {
        let slot = hooks.iter().position(|hook| hook.name == name).unwrap();
        table[slot] = f as usize;
        !(slot == 1 && f as usize == shim as usize)
    });
    assert_eq!(result, Err(InstallFailure::Install));
    assert!(table == [original as usize; 3], "callback rollback differs");

    let result = install_hooks(&hooks, |name, f| {
        if name == c"second" {
            return false;
        }
        let slot = hooks.iter().position(|hook| hook.name == name).unwrap();
        table[slot] = f as usize;
        true
    });
    assert_eq!(result, Err(InstallFailure::Rollback));
    assert!(
        table[0] == original as usize,
        "saved callback was not restored"
    );

    let mut attempts = Vec::new();
    let result = restore_hooks(&hooks, |name, _| {
        attempts.push(name.to_owned());
        name != c"second"
    });
    assert_eq!(result, Err(InstallFailure::Restore));
    assert_eq!(
        attempts
            .iter()
            .map(|name| name.as_c_str())
            .collect::<Vec<_>>(),
        [c"third", c"second", c"first"]
    );
}
