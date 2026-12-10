//! Revision-15 stage-3 regressions for the native producer (stage3-plan-v4.md §3 with its delta). Buffers are
//! synthesized here; real-adapter cases use owned fixtures on the local NTFS temp volume. Every case that poisons the
//! process-wide native admission runs only as a child process (S-X) started by
//! `revision15_poison_children_run_isolated`; in an ordinary run those entries are dispatch-only empty passes.

use super::*;
use crate::confine::Root;
use crate::index::Indexer;
use crate::store::native::Endpoint;
use crate::store::{self, Reader, StoreError, Writer};
use crate::test_fixtures::{
    ChildCase, child_test, crate_relative, evidence, nonce, run_child, spawn_child, temp_fixture,
    validate,
};
use crate::toy::Toy;
use crate::watch::ingress::{Batch, Events, event_channel};
use crate::watch::trace::{self, Tracer, WatchTrace};
use crate::watch::{Directory, Producer, Timing, watch_producer};
use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, Watcher};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    ERROR_ABANDONED_WAIT_0, ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
    ERROR_NOT_FOUND, ERROR_NOT_SUPPORTED, ERROR_NOTIFY_ENUM_DIR, ERROR_OPERATION_ABORTED,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
    FILE_ACTION_RENAMED_OLD_NAME, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY,
};
use windows_sys::Win32::System::WindowsProgramming::{
    DRIVE_CDROM, DRIVE_FIXED, DRIVE_NO_ROOT_DIR, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
    DRIVE_UNKNOWN,
};

const CHILD_PROBE: &str = "watch::native::tests::revision15_child_dispatch_probe";
const CHILD_TEARDOWN: &str =
    "watch::native::tests::revision15_child_teardown_failure_reaches_watch";
const CHILD_BOTH: &str =
    "watch::native::tests::revision15_child_loop_error_and_teardown_failure_keep_both";
const CHILD_HANDOFF: &str =
    "watch::native::tests::revision15_child_handoff_refused_when_drain_fails";
const CHILD_UNWIND: &str =
    "watch::native::tests::revision15_child_unwind_with_drain_timeout_poisons";
const CHILD_RETIRE: &str =
    "watch::native::tests::revision15_child_unproven_retirement_fails_and_poisons";
const CHILD_PANIC: &str =
    "watch::native::tests::revision15_child_worker_panic_is_not_a_proven_drain";
const CHILD_PORT_FAILURE: &str =
    "watch::native::tests::revision15_child_port_failure_unproves_registrations";
const CHILD_RETIRE_AFTER_PANIC: &str =
    "watch::native::tests::revision15_child_retirement_after_a_panic_fails_at_once";
const CHILD_RETIRE_AFTER_FATAL: &str =
    "watch::native::tests::revision15_child_retirement_after_a_fatal_status_fails_at_once";
const CHILD_WATCHES_LEAK: &str =
    "watch::native::tests::revision15_child_watches_retire_a_leaking_registration";

/// One record as the OS lays it out; `name_len` may disagree with `name` to build malformed input.
struct Raw {
    next: u32,
    action: u32,
    attributes: u32,
    file_id: u64,
    parent_id: u64,
    name_len: u32,
    name: Vec<u8>,
}

impl Raw {
    fn new(action: u32, attributes: u32, file_id: u64, parent_id: u64, name: &[u16]) -> Self {
        let name: Vec<u8> = name.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        Self {
            next: 0,
            action,
            attributes,
            file_id,
            parent_id,
            name_len: name.len() as u32,
            name,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0; PREFIX];
        out[0..4].copy_from_slice(&self.next.to_le_bytes());
        out[4..8].copy_from_slice(&self.action.to_le_bytes());
        out[56..60].copy_from_slice(&self.attributes.to_le_bytes());
        out[64..72].copy_from_slice(&self.file_id.to_le_bytes());
        out[72..80].copy_from_slice(&self.parent_id.to_le_bytes());
        out[80..84].copy_from_slice(&self.name_len.to_le_bytes());
        out.extend_from_slice(&self.name);
        out
    }
}

/// A well-formed completion: each record DWORD-aligned, chained by `NextEntryOffset`.
fn completion(records: &[Raw]) -> Vec<u8> {
    let mut out = vec![];
    for (i, record) in records.iter().enumerate() {
        let mut bytes = record.bytes();
        if i + 1 < records.len() {
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            let next = bytes.len() as u32;
            bytes[0..4].copy_from_slice(&next.to_le_bytes());
        }
        out.extend_from_slice(&bytes);
    }
    out
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

const ACTIONS: [u32; 5] = [
    FILE_ACTION_ADDED,
    FILE_ACTION_REMOVED,
    FILE_ACTION_MODIFIED,
    FILE_ACTION_RENAMED_OLD_NAME,
    FILE_ACTION_RENAMED_NEW_NAME,
];
const ATTRIBUTES: [u32; 3] = [FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, 0];

fn some_registration() -> Registration {
    Registration {
        volume: 0x1122_3344_5566_7788u64.to_le_bytes(),
        root_id: [7; 16],
        generation: 3,
    }
}

fn receive_all(events: &Events) -> Vec<Batch> {
    let mut batches = vec![];
    while let Ok(batch) = events.receive(Duration::ZERO) {
        batches.push(batch);
    }
    batches
}

#[test]
fn revision15_decoder_rejects_malformed_and_truncated_records() {
    let good = || {
        Raw::new(
            FILE_ACTION_ADDED,
            FILE_ATTRIBUTE_ARCHIVE,
            5,
            6,
            &wide("a.toy"),
        )
    };
    let two = completion(&[good(), good()]);
    let second = u32::from_le_bytes(two[0..4].try_into().unwrap()) as usize;
    let with = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = two.clone();
        edit(&mut bytes);
        bytes
    };
    let set = |bytes: &mut Vec<u8>, at: usize, value: u32| {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    let cases: Vec<(&str, Vec<u8>, DecodeError)> = vec![
        (
            "prefix shorter than 84 bytes",
            good().bytes()[..PREFIX - 1].to_vec(),
            DecodeError::Truncated { at: 0 },
        ),
        (
            "second prefix truncated",
            two[..second + PREFIX - 1].to_vec(),
            DecodeError::Truncated { at: second },
        ),
        (
            "next offset past the end",
            with(&|b| set(b, 0, two.len() as u32)),
            DecodeError::PastEnd { at: 0 },
        ),
        (
            "next offset looping (wraps in 32 bits)",
            with(&|b| set(b, 0, 0xFFFF_FFFC)),
            DecodeError::PastEnd { at: 0 },
        ),
        (
            "next offset not DWORD-aligned",
            with(&|b| set(b, 0, second as u32 - 2)),
            DecodeError::Misaligned { at: 0 },
        ),
        (
            "next record overlapping this prefix",
            with(&|b| set(b, 0, 4)),
            DecodeError::Overlap { at: 0 },
        ),
        (
            "odd FileNameLength",
            with(&|b| set(b, 80, 9)),
            DecodeError::OddName { at: 0 },
        ),
        (
            "FileNameLength past the end",
            with(&|b| set(b, second + 80, 4096)),
            DecodeError::NameOverrun { at: second },
        ),
        (
            "FileNameLength overlapping the next record",
            with(&|b| set(b, 80, second as u32 - PREFIX as u32 + 4)),
            DecodeError::Overlap { at: 0 },
        ),
        (
            "unknown action",
            with(&|b| set(b, second + 4, 9)),
            DecodeError::UnknownAction {
                at: second,
                action: 9,
            },
        ),
        (
            "zero action",
            with(&|b| set(b, 4, 0)),
            DecodeError::UnknownAction { at: 0, action: 0 },
        ),
    ];
    let mut failures = vec![];
    for (case, bytes, expected) in &cases {
        let decoded = decode(bytes);
        if decoded.as_ref().err() != Some(expected) {
            failures.push(format!(
                "{case}: expected {expected:?}, decoded {decoded:?}"
            ));
        }
        // The whole completion is loss: nothing is delivered, not even a valid first record.
        let (send, events) = event_channel();
        let delivered = deliver(&send, Path::new(r"C:\w"), some_registration(), bytes);
        let batches = receive_all(&events).len();
        if delivered.is_ok() || batches != 0 || !events.take_loss() {
            failures.push(format!(
                "{case}: delivery {delivered:?} sent {batches} batch(es); the completion must be loss with nothing sent"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn revision15_decoder_preserves_ids_roles_and_names() {
    let mut records = vec![];
    let mut expected = vec![];
    for (i, &action) in ACTIONS.iter().enumerate() {
        for (j, &attributes) in ATTRIBUTES.iter().enumerate() {
            let id = (i * 3 + j) as u64 | 0x8000_0000_0000_0000;
            let name = wide(&format!("n{i}{j}.toy"));
            records.push(Raw::new(action, attributes, id, !id, &name));
            let kind = match attributes {
                0 => Kind::Unknown,
                a if a & FILE_ATTRIBUTE_DIRECTORY != 0 => Kind::Dir,
                _ => Kind::File,
            };
            let target = if kind == Kind::Dir {
                Role::DirTarget
            } else {
                Role::FileTarget
            };
            let role = match action {
                FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME => target,
                FILE_ACTION_MODIFIED => Role::Content,
                _ => Role::Old,
            };
            expected.push((id, attributes, role, kind, name));
        }
    }
    let names: [Vec<u16>; 3] = [
        wide("ün漢字😀.toy"),
        vec![0xd800, 0x61, 0xdc00, 0x2e, 0x74],
        vec![0x61, 0xdfff],
    ];
    for name in &names {
        records.push(Raw::new(
            FILE_ACTION_MODIFIED,
            FILE_ATTRIBUTE_ARCHIVE,
            1,
            !1,
            name,
        ));
        expected.push((
            1,
            FILE_ATTRIBUTE_ARCHIVE,
            Role::Content,
            Kind::File,
            name.clone(),
        ));
    }
    let bytes = completion(&records);
    let decoded = decode(&bytes).unwrap();
    assert_eq!(decoded.len(), expected.len(), "record count");
    for (record, (id, attributes, role, kind, name)) in decoded.iter().zip(&expected) {
        assert_eq!(record.file_id, *id);
        assert_eq!(record.parent_id, !*id);
        assert_eq!(record.attributes, *attributes);
        assert_eq!(record.role_kind(), (*role, *kind), "{record:?}");
        assert_eq!(
            record.name().as_encoded_bytes(),
            OsString::from_wide(name).as_encoded_bytes(),
            "{record:?}"
        );
    }
}

#[test]
fn revision15_identity_encodings_are_full_width() {
    let high = 0x8000_0000_0000_0001u64;
    let mut expected = [0u8; 16];
    expected[..8].copy_from_slice(&high.to_le_bytes());
    assert_eq!(file_id_bytes(high), expected);
    assert_eq!(file_id_bytes(u64::MAX), {
        let mut all = [0u8; 16];
        all[..8].fill(0xff);
        all
    });
    // The NTFS FILE_ID_INFO form of a real file equals its 64-bit file index, zero-extended.
    let base = temp_fixture("native-encoding");
    let path = base.join("a.toy");
    std::fs::write(&path, "def a\n").unwrap();
    let handle = open_for_identity(&path).unwrap();
    let info = file_id_info(&handle).unwrap();
    let index = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut by_handle = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open and `by_handle` is writable storage.
        assert_ne!(
            unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut by_handle) },
            0
        );
        assert_eq!(
            by_handle.dwVolumeSerialNumber,
            info.VolumeSerialNumber as u32
        );
        (u64::from(by_handle.nFileIndexHigh) << 32) | u64::from(by_handle.nFileIndexLow)
    };
    drop(handle);
    assert_eq!(file_id_bytes(index), info.FileId.Identifier);
    // The registration volume is the full 64-bit serial; a 32-bit serial with the same low half never matches.
    let volume = 0xdead_beef_0123_4567u64;
    let registration = registration(volume, [1; 16], 9);
    assert_eq!(registration.volume, volume.to_le_bytes());
    assert_eq!(registration.root_id, [1; 16]);
    assert_eq!(registration.generation, 9);
    assert_ne!(registration.volume, u64::from(volume as u32).to_le_bytes());
    assert_ne!(
        registration.volume,
        (volume ^ 0x0100_0000_0000_0000).to_le_bytes()
    );
    crate::store::retire_test_dir(&base);
}

/// notify 9.0.0's mapping of the same record (`src/windows.rs` 805-834), as the name-only oracle.
fn notify_kind(action: u32, attributes: u32) -> EventKind {
    let dir = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    match action {
        FILE_ACTION_ADDED => EventKind::Create(if dir {
            CreateKind::Folder
        } else {
            CreateKind::File
        }),
        FILE_ACTION_REMOVED => EventKind::Remove(if dir {
            RemoveKind::Folder
        } else {
            RemoveKind::File
        }),
        FILE_ACTION_MODIFIED => EventKind::Modify(ModifyKind::Any),
        FILE_ACTION_RENAMED_OLD_NAME => EventKind::Modify(ModifyKind::Name(RenameMode::From)),
        _ => EventKind::Modify(ModifyKind::Name(RenameMode::To)),
    }
}

#[test]
fn revision15_native_batches_match_the_name_only_event_mapping() {
    let dir = Path::new(r"\\?\C:\watched\root");
    let mut records = vec![];
    let mut oracle = vec![];
    let (notify_send, notify_events) = event_channel();
    for &action in &ACTIONS {
        for &attributes in &ATTRIBUTES {
            for name in [r"sub\é.toy", r"\\lead.toy"] {
                records.push(Raw::new(action, attributes, 4, 5, &wide(name)));
                let trimmed = name.trim_start_matches('\\');
                notify_send
                    .send(Ok(
                        Event::new(notify_kind(action, attributes)).add_path(dir.join(trimmed))
                    ))
                    .unwrap();
                oracle.push(notify_events.receive(Duration::ZERO).unwrap());
            }
        }
    }
    let (send, events) = event_channel();
    let sent = deliver(&send, dir, some_registration(), &completion(&records));
    let batches = receive_all(&events);
    assert_eq!(sent, Ok(records.len()));
    assert_eq!(batches.len(), records.len(), "one send per record");
    assert!(!events.take_loss());
    for (batch, expected) in batches.iter().zip(&oracle) {
        assert_eq!(batch.paths, expected.paths);
        assert_eq!(batch.modified, expected.modified, "{:?}", batch.paths);
        let native = batch.native.as_ref().expect("native evidence attached");
        assert_eq!(native.registration, some_registration());
        assert_eq!(native.endpoints.len(), batch.paths.len());
    }
}

#[test]
fn revision15_identity_bearing_bounds() {
    use crate::store::native::NativeId;
    use crate::watch::ingress::{BATCHES, BYTES, NativeBatch, PATHS};
    let endpoint = Endpoint {
        role: Role::Content,
        id: NativeId {
            volume: [1; 8],
            file_id: [2; 16],
        },
        parent_id: [3; 16],
        kind: Kind::File,
    };
    let batch = |paths: usize, len: usize, endpoints: usize| {
        let mut event = Event::new(EventKind::Modify(ModifyKind::Any));
        for i in 0..paths {
            let name = format!("{i:02}");
            event = event.add_path(PathBuf::from(name.repeat(len / 2)));
        }
        let native = NativeBatch {
            registration: some_registration(),
            endpoints: vec![endpoint; endpoints].into_boxed_slice(),
            simulated: false,
        };
        (event, native)
    };
    let (send, events) = event_channel();
    // Positive control at the exact bounds: 16 paths, 16 KiB, 16 endpoints.
    let (event, native) = batch(PATHS, BYTES / PATHS, PATHS);
    send.send_native(event, native).unwrap();
    let accepted = events
        .receive(Duration::ZERO)
        .expect("exact bounds accepted");
    assert_eq!(accepted.native.as_ref().unwrap().endpoints.len(), PATHS);
    assert!(!events.take_loss());
    drop(accepted);
    for (case, paths, len, endpoints) in [
        ("fewer endpoints than paths", 2, 2, 1),
        ("more endpoints than paths", 1, 2, 2),
        ("more than 16 endpoints", PATHS, 2, PATHS + 1),
        ("more than 16 paths", PATHS + 1, 2, PATHS + 1),
        ("more than 16 KiB", PATHS, BYTES / PATHS + 2, PATHS),
    ] {
        let (event, native) = batch(paths, len, endpoints);
        send.send_native(event, native).unwrap();
        assert!(events.take_loss(), "{case}: must be loss");
        assert!(
            events.receive(Duration::ZERO).is_err(),
            "{case}: nothing retained"
        );
    }
    // Fixed metadata: at most 64 B per endpoint and per batch, so at most 272 KiB at the limits.
    assert!(size_of::<Endpoint>() <= 64, "{}", size_of::<Endpoint>());
    assert!(
        size_of::<NativeBatch>() <= 64,
        "{}",
        size_of::<NativeBatch>()
    );
    assert_eq!(BATCHES * (PATHS * 64 + 64), 272 * 1024);
    // The decoder allocates once, for exactly the records it validated; names stay in the buffer.
    let bytes = completion(&[
        Raw::new(FILE_ACTION_ADDED, 0, 1, 2, &wide("a")),
        Raw::new(FILE_ACTION_REMOVED, 0, 1, 2, &wide("b")),
    ]);
    let decoded = decode(&bytes).unwrap();
    assert_eq!((decoded.len(), decoded.capacity()), (2, 2));
    let range = bytes.as_ptr_range();
    assert!(
        decoded
            .iter()
            .all(|record| range.contains(&record.name.as_ptr()))
    );
}

#[test]
fn revision15_zero_byte_completion_and_enum_dir_are_loss() {
    assert_eq!(completion_outcome(0, 0), Outcome::Overflow);
    assert_eq!(
        completion_outcome(ERROR_NOTIFY_ENUM_DIR, 0),
        Outcome::Overflow
    );
    assert_eq!(
        completion_outcome(ERROR_NOTIFY_ENUM_DIR, 4096),
        Outcome::Overflow
    );
    assert_eq!(completion_outcome(0, 4096), Outcome::Records);
    // Live: each injected outcome raises the sticky loss and the read is armed again.
    let base = temp_fixture("native-overflow");
    let (send, events) = event_channel();
    let mut watcher = NativeWatcher::start(send, Hooks::default()).expect("native admission");
    let dir = Directory::probe(&base).unwrap().unwrap();
    watcher
        .install(&base, &dir, RecursiveMode::Recursive)
        .unwrap();
    let injector = watcher.injector();
    for (i, (error, bytes)) in [(0, 0), (ERROR_NOTIFY_ENUM_DIR, 0)].into_iter().enumerate() {
        // CancelIoEx finds no request when the kernel already completed the read and its packet waits on the port
        // (a straggling record of the previous write): retry until the cancel reaches an outstanding read.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !injector.inject(&base, error, bytes) {
            assert_eq!(injector.fatal(), None, "injection {i}: the adapter failed");
            assert!(
                Instant::now() < deadline,
                "fixture precondition: injection {i} never reached a pending read"
            );
            let _ = receive_all(&events);
            std::thread::sleep(Duration::from_millis(10));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !events.take_loss() {
            assert!(Instant::now() < deadline, "injection {i}: no sticky loss");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Records of the previous write may still be queued; only a record for the new path proves the rearm.
        let _ = receive_all(&events);
        let path = base.join(format!("after{i}.toy"));
        std::fs::write(&path, "def x\n").unwrap();
        assert!(
            !endpoints_for(&events, &path, 1).is_empty(),
            "injection {i}: the read was not armed again"
        );
    }
    assert_eq!(
        watcher
            .shutdown(Instant::now() + Duration::from_secs(2))
            .ok(),
        Some(())
    );
    drop(dir);
    crate::store::retire_test_dir(&base);
}

#[test]
fn revision15_completion_packets_are_classified() {
    assert_eq!(
        classify_completion(false, false, 0, 0, WAIT_TIMEOUT),
        Packet::Timeout
    );
    assert_eq!(
        classify_completion(false, false, 0, 0, ERROR_ABANDONED_WAIT_0),
        Packet::PortFailed(ERROR_ABANDONED_WAIT_0)
    );
    assert_eq!(
        classify_completion(false, true, 7, 0, ERROR_OPERATION_ABORTED),
        Packet::Completed {
            key: 7,
            bytes: 0,
            error: ERROR_OPERATION_ABORTED
        }
    );
    assert_eq!(
        classify_completion(false, true, 7, 0, ERROR_NOTIFY_ENUM_DIR),
        Packet::Completed {
            key: 7,
            bytes: 0,
            error: ERROR_NOTIFY_ENUM_DIR
        }
    );
    assert_eq!(classify_completion(true, false, WAKE, 0, 0), Packet::Wake);
    assert_eq!(
        classify_completion(true, true, 7, 120, 0),
        Packet::Completed {
            key: 7,
            bytes: 120,
            error: 0
        }
    );
    // A cancellation request, answered either way, is never the read's completion.
    assert_eq!(cancel_outcome(true, 0), Cancel::Requested);
    assert_eq!(cancel_outcome(false, ERROR_NOT_FOUND), Cancel::NotFound);
    assert_eq!(
        cancel_outcome(false, ERROR_ACCESS_DENIED),
        Cancel::Failed(ERROR_ACCESS_DENIED)
    );
    assert_eq!(
        completion_outcome(ERROR_OPERATION_ABORTED, 0),
        Outcome::Aborted
    );
    assert_eq!(completion_outcome(ERROR_ACCESS_DENIED, 0), Outcome::Denied);
    for code in [
        ERROR_INVALID_FUNCTION,
        ERROR_NOT_SUPPORTED,
        ERROR_INVALID_PARAMETER,
    ] {
        assert_eq!(completion_outcome(code, 0), Outcome::Unsupported(code));
    }
    assert_eq!(completion_outcome(64, 0), Outcome::Failed(64));
}

static VOLUME_CALLS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static DRIVE_ROOTS: Mutex<Vec<Vec<u16>>> = Mutex::new(Vec::new());
const GUID_ROOT: &str = r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\";

fn answer(buffer: &mut [u16], text: &str) -> io::Result<u32> {
    let units = wide(text);
    if buffer.len() <= units.len() {
        return Ok(units.len() as u32 + 1);
    }
    buffer[..units.len()].copy_from_slice(&units);
    buffer[units.len()] = 0;
    Ok(units.len() as u32)
}

#[test]
fn revision15_capability_requires_a_positive_local_answer() {
    let base = temp_fixture("native-capability");
    let handle = open_for_identity(&base).unwrap();
    let is = |steps: Steps| probe(&handle, &steps);
    // Missing export first: the inert seam already answers this one.
    assert!(matches!(
        is(Steps {
            api: || None,
            ..Steps::OS
        }),
        Capability::Unsupported(Reason::MissingApi)
    ));
    // Positive control: the real local NTFS fixture.
    let real = is(Steps::OS);
    assert!(matches!(real, Capability::Native(_)), "{real:?}");
    let mut failures = vec![];
    let check = |case: &str, got: Capability, ok: fn(&Capability) -> bool| {
        (!ok(&got)).then(|| format!("{case}: {got:?}"))
    };
    failures.extend(check(
        "GUID-path query error",
        is(Steps {
            volume_path: |_, _| Err(io::Error::from_raw_os_error(1)),
            ..Steps::OS
        }),
        |c| {
            matches!(
                c,
                Capability::Unsupported(Reason::ProbeFailed(Step::VolumePath, _))
            )
        },
    ));
    failures.extend(check(
        "volume-information failure",
        is(Steps {
            file_system: |_| Err(io::Error::from_raw_os_error(5)),
            ..Steps::OS
        }),
        |c| {
            matches!(
                c,
                Capability::Unsupported(Reason::ProbeFailed(Step::FileSystem, _))
            )
        },
    ));
    for name in ["ReFS", "FAT32", "exFAT", "ntfs"] {
        let steps = match name {
            "ReFS" => Steps {
                file_system: |_| Ok("ReFS".into()),
                ..Steps::OS
            },
            "FAT32" => Steps {
                file_system: |_| Ok("FAT32".into()),
                ..Steps::OS
            },
            "exFAT" => Steps {
                file_system: |_| Ok("exFAT".into()),
                ..Steps::OS
            },
            _ => Steps {
                file_system: |_| Ok("ntfs".into()),
                ..Steps::OS
            },
        };
        failures.extend(check(name, is(steps), |c| {
            matches!(c, Capability::Unsupported(Reason::NotNtfs(_)))
        }));
    }
    failures.extend(check(
        "FileIdInfo failure",
        is(Steps {
            file_id: |_| Err(io::Error::from_raw_os_error(1)),
            ..Steps::OS
        }),
        |c| {
            matches!(
                c,
                Capability::Unsupported(Reason::ProbeFailed(Step::FileId, _))
            )
        },
    ));
    let drives: [(u32, Steps); 5] = [
        (
            DRIVE_REMOTE,
            Steps {
                drive_type: |_| DRIVE_REMOTE,
                ..Steps::OS
            },
        ),
        (
            DRIVE_CDROM,
            Steps {
                drive_type: |_| DRIVE_CDROM,
                ..Steps::OS
            },
        ),
        (
            DRIVE_RAMDISK,
            Steps {
                drive_type: |_| DRIVE_RAMDISK,
                ..Steps::OS
            },
        ),
        (
            DRIVE_UNKNOWN,
            Steps {
                drive_type: |_| DRIVE_UNKNOWN,
                ..Steps::OS
            },
        ),
        (
            DRIVE_NO_ROOT_DIR,
            Steps {
                drive_type: |_| DRIVE_NO_ROOT_DIR,
                ..Steps::OS
            },
        ),
    ];
    for (drive, steps) in drives {
        let got = is(steps);
        if !matches!(got, Capability::Unsupported(Reason::NotLocal(t)) if t == drive) {
            failures.push(format!("drive type {drive}: {got:?}"));
        }
    }
    for (drive, steps) in [
        (
            DRIVE_FIXED,
            Steps {
                drive_type: |_| DRIVE_FIXED,
                ..Steps::OS
            },
        ),
        (
            DRIVE_REMOVABLE,
            Steps {
                drive_type: |_| DRIVE_REMOVABLE,
                ..Steps::OS
            },
        ),
    ] {
        let got = is(steps);
        if !matches!(got, Capability::Native(_)) {
            failures.push(format!("drive type {drive} refused: {got:?}"));
        }
    }
    // A GUID path longer than the buffer is grown and passed whole, with its trailing backslash and NUL.
    VOLUME_CALLS.lock().unwrap().clear();
    DRIVE_ROOTS.lock().unwrap().clear();
    let grown = is(Steps {
        volume_path: |_, buffer| {
            VOLUME_CALLS.lock().unwrap().push(buffer.len());
            if buffer.len() < 300 {
                Ok(300)
            } else {
                answer(buffer, GUID_ROOT)
            }
        },
        drive_type: |root| {
            DRIVE_ROOTS.lock().unwrap().push(root.to_vec());
            DRIVE_FIXED
        },
        ..Steps::OS
    });
    let calls = VOLUME_CALLS.lock().unwrap().clone();
    let roots = DRIVE_ROOTS.lock().unwrap().clone();
    let mut expected_root = wide(GUID_ROOT);
    expected_root.push(0);
    if !matches!(grown, Capability::Native(_))
        || calls.len() < 2
        || calls.last().is_none_or(|&len| len < 300)
        || roots != [expected_root]
    {
        failures.push(format!(
            "grown GUID path: {grown:?}, buffer sizes {calls:?}, drive roots {roots:?}"
        ));
    }
    failures.extend(check(
        "GUID path beyond 32768 units",
        is(Steps {
            volume_path: |_, _| Ok(40_000),
            ..Steps::OS
        }),
        |c| {
            matches!(
                c,
                Capability::Unsupported(Reason::ProbeFailed(Step::VolumePath, _))
            )
        },
    ));
    failures.extend(check(
        "not a volume GUID path",
        is(Steps {
            volume_path: |_, buffer| answer(buffer, r"\\?\UNC\server\share\"),
            ..Steps::OS
        }),
        |c| {
            matches!(
                c,
                Capability::Unsupported(Reason::ProbeFailed(Step::VolumePath, _))
            )
        },
    ));
    drop(handle);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    crate::store::retire_test_dir(&base);
}

/// The name-only producer with each successful registration recorded.
pub(in crate::watch) struct Recording(notify::RecommendedWatcher);

static INSTALLED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static REPLACEMENTS: AtomicUsize = AtomicUsize::new(0);

impl Watcher for Recording {
    fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
        unreachable!()
    }

    fn kind() -> notify::WatcherKind {
        notify::WatcherKind::ReadDirectoryChangesWatcher
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
        self.0.watch(path, mode)?;
        INSTALLED.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        self.0.unwatch(path)
    }

    fn watched_paths(&self) -> notify::Result<Vec<notify::WatchedPath>> {
        self.0.watched_paths()
    }
}

pub(in crate::watch) fn recording(tx: EventSender) -> notify::Result<Recording> {
    REPLACEMENTS.fetch_add(1, Ordering::SeqCst);
    crate::watch::name_only(tx).map(Recording)
}

fn failing(tx: EventSender) -> notify::Result<Recording> {
    drop(tx);
    Err(notify::Error::generic(
        "injected replacement construction failure",
    ))
}

fn installed_under(base: &Path) -> Vec<PathBuf> {
    INSTALLED
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.starts_with(base))
        .cloned()
        .collect()
}

#[test]
fn revision15_unsupported_identity_keeps_the_live_name_only_producer() {
    let base = temp_fixture("native-unsupported-root");
    let (root, data) = (base.join("root"), base.join("data"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.toy"), "def a\n").unwrap();
    let root = Root::new(&root).unwrap();
    let refs = || Hooks {
        steps: Some(Steps {
            file_system: |_| Ok("ReFS".into()),
            ..Steps::OS
        }),
        ..Hooks::default()
    };
    let (tx, _events) = event_channel();
    let mut producer = Producer::start_with(root.path(), tx, refs(), recording).unwrap();
    assert!(
        producer.native_stats().is_none(),
        "an unsupported root must not start the adapter"
    );
    let coverage = crate::watch::Backend::resync(&mut producer);
    assert!(
        coverage.root_available && !coverage.poll_root,
        "the name-only registration succeeded"
    );
    drop(producer);
    let session = Session::start(&root, &data, refs(), recording, never, false);
    session.until(Duration::from_secs(20), "startup", idle, &mut |_| {});
    let path = root.path().join("b.toy");
    std::fs::write(&path, "def b\n").unwrap();
    let seen = session.until(Duration::from_secs(10), "the event", published, &mut |_| {});
    assert!(absorbed(&seen, &path), "{seen:?}");
    session.finish().unwrap();
    crate::store::retire_test_dir(&base);
}

#[test]
fn revision15_registration_binds_volume_root_and_generation() {
    let base = temp_fixture("native-registration");
    let (a, b) = (base.join("a"), base.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (send, events) = event_channel();
    let mut watcher = NativeWatcher::start(send, Hooks::default()).expect("native admission");
    let dir_a = Directory::probe(&a).unwrap().unwrap();
    let dir_b = Directory::probe(&b).unwrap().unwrap();
    // The overlapped handle must be the checked directory: B's check does not admit A's path.
    assert!(matches!(
        watcher.install(&a, &dir_b, RecursiveMode::NonRecursive),
        Err(InstallError::Unavailable(_))
    ));
    let first = watcher
        .install(&a, &dir_a, RecursiveMode::NonRecursive)
        .unwrap();
    evidence(
        &base,
        &format!(
            "a: volume {:x} id {:x}\nfirst registration: {first:?}\n",
            dir_a.id.0, dir_a.id.1
        ),
    );
    assert_eq!(first.volume, dir_a.id.0.to_le_bytes());
    assert_eq!(first.root_id, dir_a.id.1.to_ne_bytes());
    let second = watcher
        .install(&a, &dir_a, RecursiveMode::NonRecursive)
        .unwrap();
    assert_eq!(second.generation, first.generation + 1);
    std::fs::write(a.join("x.toy"), "def x\n").unwrap();
    let batch = events.receive(Duration::from_secs(5)).expect("a record");
    assert_eq!(batch.native.as_ref().unwrap().registration, second);
    std::thread::sleep(Duration::from_millis(300));
    let stale: Vec<_> = receive_all(&events)
        .into_iter()
        .filter(|batch| batch.native.as_ref().unwrap().registration != second)
        .map(|batch| batch.native.as_ref().unwrap().registration)
        .collect();
    assert!(
        stale.is_empty(),
        "older-generation records were delivered: {stale:?}"
    );
    assert!(
        watcher.stats().stale.load(Ordering::SeqCst) >= 1,
        "the older read's completion was dropped"
    );
    assert_eq!(
        watcher
            .shutdown(Instant::now() + Duration::from_secs(2))
            .ok(),
        Some(())
    );
    let (send, _events) = event_channel();
    let mut overflowing = NativeWatcher::start(
        send,
        Hooks {
            generation: Some(u64::MAX),
            ..Hooks::default()
        },
    )
    .expect("native admission");
    assert!(matches!(
        overflowing.install(&b, &dir_b, RecursiveMode::NonRecursive),
        Err(InstallError::GenerationOverflow)
    ));
    assert_eq!(
        overflowing
            .shutdown(Instant::now() + Duration::from_secs(2))
            .ok(),
        Some(())
    );
    drop((dir_a, dir_b));
    crate::store::retire_test_dir(&base);
}

/// The endpoints delivered for `path` until `count` arrived or 5 s passed.
fn endpoints_for(events: &Events, path: &Path, count: usize) -> Vec<(Endpoint, bool)> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut found = vec![];
    while found.len() < count && Instant::now() < deadline {
        if let Ok(batch) = events.receive(Duration::from_millis(50)) {
            for (i, seen) in batch.paths.iter().enumerate() {
                if &**seen == path {
                    let native = batch.native.as_ref().expect("native evidence");
                    found.push((native.endpoints[i], batch.modified));
                }
            }
        }
    }
    found
}

/// Lets the records of the previous step arrive and discards them, so the next step reads only its own.
fn settle(events: &Events) {
    std::thread::sleep(Duration::from_millis(300));
    let _ = receive_all(events);
}

#[test]
fn revision15_real_adapter_reports_fixture_ids() {
    let base = temp_fixture("native-real-ids");
    let (send, events) = event_channel();
    let mut watcher = NativeWatcher::start(send, Hooks::default()).expect("native admission");
    let dir = Directory::probe(&base).unwrap().unwrap();
    watcher
        .install(&base, &dir, RecursiveMode::Recursive)
        .unwrap();
    let root_id = file_id_info(&open_for_identity(&base).unwrap()).unwrap();
    let (a, b) = (base.join("a.toy"), base.join("b.toy"));
    std::fs::write(&a, "def a\n").unwrap();
    let pinned = open_for_identity(&a).unwrap();
    let id = file_id_info(&pinned).unwrap();
    let log = std::cell::RefCell::new(format!(
        "root: volume {:x} id {:?}\na.toy: volume {:x} id {:?}\n",
        root_id.VolumeSerialNumber,
        root_id.FileId.Identifier,
        id.VolumeSerialNumber,
        id.FileId.Identifier
    ));
    evidence(&base, &log.borrow());
    let expect = |found: &[(Endpoint, bool)], role: Role, what: &str| {
        log.borrow_mut().push_str(&format!("{what}: {found:?}\n"));
        evidence(&base, &log.borrow());
        assert!(!found.is_empty(), "{what}: no record");
        for (endpoint, _) in found {
            assert_eq!(endpoint.role, role, "{what}");
            assert_eq!(
                endpoint.id.volume,
                id.VolumeSerialNumber.to_le_bytes(),
                "{what}"
            );
            assert_eq!(endpoint.id.file_id, id.FileId.Identifier, "{what}");
            assert_eq!(endpoint.parent_id, root_id.FileId.Identifier, "{what}");
        }
    };
    let created = endpoints_for(&events, &a, 1);
    expect(&created, Role::FileTarget, "create");
    assert_eq!(created[0].0.kind, Kind::File);
    settle(&events);
    crate::test_fixtures::rewrite_same_stat(&a, "def b\n");
    let modified = endpoints_for(&events, &a, 1);
    expect(&modified, Role::Content, "same-stat modify");
    assert!(modified.iter().all(|(_, modified)| *modified));
    settle(&events);
    std::fs::rename(&a, &b).unwrap();
    expect(
        &endpoints_for(&events, &a, 1),
        Role::Old,
        "rename (old name)",
    );
    expect(
        &endpoints_for(&events, &b, 1),
        Role::FileTarget,
        "rename (new name)",
    );
    drop(pinned);
    settle(&events);
    std::fs::remove_file(&b).unwrap();
    expect(&endpoints_for(&events, &b, 1), Role::Old, "delete");
    assert_eq!(
        watcher
            .shutdown(Instant::now() + Duration::from_secs(2))
            .ok(),
        Some(())
    );
    drop(dir);
    crate::store::retire_test_dir(&base);
}

#[test]
fn revision15_cancel_drain_join_before_successful_teardown() {
    let base = temp_fixture("native-drain");
    std::fs::create_dir_all(base.join("sub")).unwrap();
    let (send, _events) = event_channel();
    let mut watcher = NativeWatcher::start(send, Hooks::default()).expect("native admission");
    let stats = watcher.stats();
    for (path, mode) in [
        (base.clone(), RecursiveMode::Recursive),
        (base.join("sub"), RecursiveMode::NonRecursive),
    ] {
        let dir = Directory::probe(&path).unwrap().unwrap();
        watcher.install(&path, &dir, mode).unwrap();
    }
    assert_eq!(
        stats.pending.load(Ordering::SeqCst),
        2,
        "two outstanding reads"
    );
    assert_eq!(
        watcher
            .shutdown(Instant::now() + Duration::from_secs(2))
            .ok(),
        Some(())
    );
    assert_eq!(
        stats.cancels.load(Ordering::SeqCst),
        2,
        "each pending read was cancelled"
    );
    assert_eq!(
        stats.completions.load(Ordering::SeqCst),
        stats.armed.load(Ordering::SeqCst),
        "every armed read's own completion packet was observed"
    );
    assert_eq!(stats.pending.load(Ordering::SeqCst), 0);
    assert_eq!(stats.leaked.load(Ordering::SeqCst), 0);
    assert!(stats.joined.load(Ordering::SeqCst), "the worker was joined");
    assert!(!admission_poisoned());
    // Terminal and idempotent.
    assert_eq!(watcher.shutdown(Instant::now()).ok(), Some(()));
    crate::store::retire_test_dir(&base);
}

#[test]
fn revision15_unwatch_cancels_only_its_registration() {
    let base = temp_fixture("native-unwatch");
    let (a, b) = (base.join("a"), base.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (send, events) = event_channel();
    let mut watcher = NativeWatcher::start(send, Hooks::default()).expect("native admission");
    let stats = watcher.stats();
    for path in [&a, &b] {
        let dir = Directory::probe(path).unwrap().unwrap();
        watcher
            .install(path, &dir, RecursiveMode::NonRecursive)
            .unwrap();
    }
    watcher.unwatch(&a).unwrap();
    assert_eq!(
        stats.pending.load(Ordering::SeqCst),
        1,
        "only A's read was drained"
    );
    assert_eq!(stats.completions.load(Ordering::SeqCst), 1);
    assert!(matches!(
        watcher.unwatch(&a).unwrap_err().kind,
        notify::ErrorKind::WatchNotFound
    ));
    assert!(matches!(
        watcher.unwatch(&base.join("never")).unwrap_err().kind,
        notify::ErrorKind::WatchNotFound
    ));
    std::fs::write(a.join("quiet.toy"), "def q\n").unwrap();
    let path = b.join("live.toy");
    std::fs::write(&path, "def l\n").unwrap();
    let mut seen = vec![];
    let deadline = Instant::now() + Duration::from_secs(5);
    while !seen.contains(&path) && Instant::now() < deadline {
        if let Ok(batch) = events.receive(Duration::from_millis(50)) {
            seen.extend(batch.paths.iter().map(|p| p.to_path_buf()));
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    seen.extend(
        receive_all(&events)
            .into_iter()
            .flat_map(|b| b.paths.into_vec())
            .map(|p| p.into_path_buf()),
    );
    assert!(seen.contains(&path), "B kept delivering: {seen:?}");
    assert!(
        !seen.iter().any(|p| p.starts_with(&a)),
        "A was retired: {seen:?}"
    );
    assert_eq!(
        watcher
            .shutdown(Instant::now() + Duration::from_secs(2))
            .ok(),
        Some(())
    );
    crate::store::retire_test_dir(&base);
}

fn never(_: &WatchTrace) -> bool {
    false
}

fn idle(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Waiting {
            pending: false,
            lost: false,
            recovering: false,
            blocked: false,
            ..
        }
    )
}

/// The startup recovery's commit, which comes before the ready callback.
fn recovered(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Written {
            recovery: Some(false),
            ..
        }
    )
}

fn handed_off(event: &WatchTrace) -> bool {
    matches!(event, WatchTrace::HandedOff { .. })
}

/// An ordinary (non-recovery) attempt published a graph version.
fn published(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Written {
            version: Some(_),
            recovery: None | Some(false)
        }
    )
}

fn absorbed(seen: &[WatchTrace], path: &Path) -> bool {
    seen.iter().any(|event| matches!(event, WatchTrace::Absorbed { paths, .. } if paths.iter().any(|p| p == path)))
}

fn recovery_marked(data: &Path) -> bool {
    Reader::open(data)
        .unwrap()
        .read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT value FROM meta WHERE key = 'watch_recovery_pending'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .ok())
        })
        .unwrap()
        .value
        .as_deref()
        == Some("true")
}

type Replace = fn(EventSender) -> notify::Result<Recording>;

/// A watch loop over a native-capable producer, on its own thread with the trace installed there.
pub(in crate::watch) struct Session {
    trace: mpsc::Receiver<WatchTrace>,
    held: fn(&WatchTrace) -> bool,
    release: mpsc::Sender<()>,
    ready: mpsc::Receiver<()>,
    stop: Arc<AtomicBool>,
    sender: EventSender,
    stats: Option<Arc<Stats>>,
    injector: Option<Injector>,
    worker: std::thread::JoinHandle<store::Result<()>>,
    pub(in crate::watch) counters: Arc<trace::Counters>,
    _stop_on_drop: StopOnDrop,
}

/// Stops a session's loop when the session is dropped, also on a failed assertion, so it adds no traffic and changes
/// no retained state afterwards; the dropped release sender frees a held event.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Session {
    pub(in crate::watch) fn start(
        root: &Root,
        data: &Path,
        hooks: Hooks,
        replace: Replace,
        held: fn(&WatchTrace) -> bool,
        panic_ready: bool,
    ) -> Self {
        Self::start_with(root, data, hooks, replace, held, panic_ready, false)
    }

    fn start_with(
        root: &Root,
        data: &Path,
        hooks: Hooks,
        replace: Replace,
        held: fn(&WatchTrace) -> bool,
        panic_ready: bool,
        busy_fails_at_once: bool,
    ) -> Self {
        let (tx, events) = event_channel();
        let producer = Producer::start_with(root.path(), tx.clone(), hooks, replace).unwrap();
        let (stats, injector) = (producer.native_stats(), producer.native_injector());
        let mut ix = Indexer::new(root.clone(), Writer::open(data).unwrap().unwrap(), Toy);
        if busy_fails_at_once {
            let tx = ix.writer().begin().unwrap();
            tx.conn().busy_timeout(Duration::ZERO).unwrap();
            tx.commit().unwrap();
        }
        let (traced, trace) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let counters = Arc::new(trace::Counters::default());
        let worker = {
            let (stop, counters) = (stop.clone(), counters.clone());
            std::thread::spawn(move || {
                trace::install(Tracer {
                    send: traced,
                    hold: Some((held, hold)),
                });
                trace::install_counters(counters);
                let timing = Timing {
                    sweep_every: Duration::from_secs(60),
                    ..Timing::default()
                };
                watch_producer(&mut ix, events, &timing, &stop, producer, move || {
                    assert!(!panic_ready, "injected panic in the ready callback");
                    let _ = ready_tx.send(());
                })
            })
        };
        Self {
            trace,
            held,
            release,
            ready,
            _stop_on_drop: StopOnDrop(stop.clone()),
            stop,
            sender: tx,
            stats,
            injector,
            worker,
            counters,
        }
    }

    /// Reads the trace up to the first event `end` accepts, within `limit`; a held event goes to `at_hold` first.
    pub(in crate::watch) fn until(
        &self,
        limit: Duration,
        phase: &str,
        end: impl Fn(&WatchTrace) -> bool,
        at_hold: &mut dyn FnMut(&WatchTrace),
    ) -> Vec<WatchTrace> {
        trace::collect(
            &self.trace,
            Instant::now() + limit,
            self.held,
            end,
            &mut |event| {
                at_hold(event);
                let _ = self.release.send(());
            },
        )
        .unwrap_or_else(|inconclusive| panic!("observer inconclusive at {phase}: {inconclusive:?}"))
    }

    fn stats(&self) -> &Stats {
        self.stats
            .as_deref()
            .expect("the session must start the native adapter")
    }

    fn injector(&self) -> &Injector {
        self.injector
            .as_ref()
            .expect("the session must start the native adapter")
    }

    pub(in crate::watch) fn finish(self) -> store::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.release);
        drop(self.trace);
        self.worker.join().unwrap()
    }
}

/// A fixture in an owned venue under the workspace's `target` directory instead of the shared temporary directory:
/// the name-only producer watches every ancestor of the root, and other tests and processes writing in the
/// temporary directory reach a session there through that ancestor watch (run 3.11-workspace).
pub(in crate::watch) fn fixture(name: &str) -> (PathBuf, Root, PathBuf) {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/<name> sits in the workspace");
    let venue = workspace.join("target").join("r15-native-venue");
    std::fs::create_dir_all(&venue).unwrap();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = venue.join(format!("{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let (root, data) = (base.join("root"), base.join("data"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.toy"), "def a\n").unwrap();
    (base, Root::new(&root).unwrap(), data)
}

/// Waits for readiness and the first idle cut after it.
pub(in crate::watch) fn ready_and_idle(session: &Session) {
    session.until(Duration::from_secs(20), "startup", idle, &mut |_| {});
    session
        .ready
        .recv_timeout(Duration::from_secs(5))
        .expect("the startup recovery called ready");
}

#[test]
fn revision15_unsupported_read_at_an_idle_cut_hands_off_promptly() {
    for (code, busy) in [
        (ERROR_INVALID_FUNCTION, false),
        (ERROR_NOT_SUPPORTED, false),
        (ERROR_INVALID_PARAMETER, false),
        (ERROR_INVALID_FUNCTION, true),
    ] {
        let (base, root, data) = fixture(&format!("native-idle-handoff-{code}-{busy}"));
        let session = Session::start_with(
            &root,
            &data,
            Hooks::default(),
            recording,
            handed_off,
            false,
            busy,
        );
        ready_and_idle(&session);
        let lock = busy.then(|| {
            let lock = rusqlite::Connection::open(data.join("graph.db")).unwrap();
            lock.execute_batch("BEGIN IMMEDIATE").unwrap();
            lock
        });
        let sent_before = session.stats().sent.load(Ordering::SeqCst);
        assert!(
            session.injector().inject(root.path(), code, 0),
            "injected into the root's pending read"
        );
        let mut at_handoff = None;
        let seen = session.until(
            Duration::from_secs(1),
            "the handoff",
            handed_off,
            &mut |_| {
                at_handoff = Some((
                    session.stats().joined.load(Ordering::SeqCst),
                    session.stats().pending.load(Ordering::SeqCst),
                ));
            },
        );
        assert_eq!(
            seen.last(),
            Some(&WatchTrace::HandedOff { ok: true }),
            "{code}/{busy}: {seen:?}"
        );
        assert!(
            seen.contains(&WatchTrace::LossMarked { busy }),
            "{code}/{busy}: {seen:?}"
        );
        assert_eq!(
            at_handoff,
            Some((true, 0)),
            "{code}/{busy}: drained and joined before notify was installed"
        );
        let sent_after = session.stats().sent.load(Ordering::SeqCst);
        if let Some(lock) = lock {
            let held = session.until(
                Duration::from_secs(2),
                "the held loss",
                |event| {
                    matches!(
                        event,
                        WatchTrace::Waiting {
                            lost: true,
                            blocked: true,
                            ..
                        }
                    )
                },
                &mut |_| {},
            );
            assert!(
                !held.iter().any(|event| matches!(
                    event,
                    WatchTrace::Written {
                        version: Some(_),
                        ..
                    }
                )),
                "{held:?}"
            );
            drop(lock);
        } else {
            session.until(
                Duration::from_secs(20),
                "the recovery after the handoff",
                idle,
                &mut |_| {},
            );
            let parent = root.path().parent().unwrap();
            assert!(
                installed_under(parent).contains(&root.path().to_path_buf()),
                "notify reinstalled the root"
            );
            let path = root.path().join("after.toy");
            std::fs::write(&path, "def after\n").unwrap();
            let seen = session.until(
                Duration::from_secs(10),
                "the ordinary event",
                published,
                &mut |_| {},
            );
            assert!(absorbed(&seen, &path), "{seen:?}");
        }
        assert_eq!(
            session.stats().sent.load(Ordering::SeqCst),
            sent_after,
            "no native record after the handoff"
        );
        assert!(sent_after >= sent_before);
        session.finish().unwrap();
        crate::store::retire_test_dir(&base);
    }
}

#[test]
fn revision15_unsupported_secondary_hands_the_session_to_notify() {
    for at in ["ancestor", "node_modules"] {
        let (base, root, data) = fixture(&format!("native-secondary-{at}"));
        std::fs::create_dir_all(base.join("node_modules")).unwrap();
        // Registrations use the root handle's spelling of its ancestors.
        let parent = root.path().parent().unwrap().to_path_buf();
        let unsupported = if at == "ancestor" {
            parent.clone()
        } else {
            parent.join("node_modules")
        };
        let hooks = Hooks {
            unsupported_at: Some(unsupported.clone()),
            ..Hooks::default()
        };
        let session = Session::start(&root, &data, hooks, recording, handed_off, false);
        let mut at_handoff = None;
        let seen = session.until(
            Duration::from_secs(20),
            "the handoff",
            handed_off,
            &mut |_| {
                at_handoff = Some(session.stats().joined.load(Ordering::SeqCst));
            },
        );
        assert_eq!(
            seen.last(),
            Some(&WatchTrace::HandedOff { ok: true }),
            "{at}: {seen:?}"
        );
        assert!(
            seen.contains(&WatchTrace::LossMarked { busy: false }),
            "{at}: {seen:?}"
        );
        assert_eq!(
            at_handoff,
            Some(true),
            "{at}: drained and joined before notify was installed"
        );
        ready_and_idle(&session);
        let installed = installed_under(&parent);
        for path in [
            root.path().to_path_buf(),
            parent.clone(),
            parent.join("node_modules"),
        ] {
            assert!(
                installed.contains(&path),
                "{at}: {} reinstalled under notify: {installed:?}",
                path.display()
            );
        }
        let path = root.path().join("after.toy");
        std::fs::write(&path, "def after\n").unwrap();
        let seen = session.until(
            Duration::from_secs(10),
            "the ordinary event",
            published,
            &mut |_| {},
        );
        assert!(absorbed(&seen, &path), "{at}: {seen:?}");
        session.finish().unwrap();
        crate::store::retire_test_dir(&base);
    }
}

fn ordinary_attempt(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::AttemptStarted {
            recovery: false,
            watch_paths: true,
            ..
        }
    )
}

#[test]
fn revision15_unsupported_read_during_an_ordinary_attempt_reaches_its_final_cut() {
    for busy in [false, true] {
        let (base, root, data) = fixture(&format!("native-inflight-{busy}"));
        let session = Session::start_with(
            &root,
            &data,
            Hooks::default(),
            recording,
            ordinary_attempt,
            false,
            busy,
        );
        ready_and_idle(&session);
        std::fs::write(root.path().join("edit.toy"), "def edit\n").unwrap();
        let mut lock = None;
        session.until(
            Duration::from_secs(10),
            "the ordinary attempt",
            ordinary_attempt,
            &mut |_| {
                assert!(
                    session
                        .injector()
                        .inject(root.path(), ERROR_INVALID_FUNCTION, 0)
                );
                let deadline = Instant::now() + Duration::from_secs(5);
                while session.injector().fatal().is_none() {
                    assert!(
                        Instant::now() < deadline,
                        "the read failure was not reported"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                if busy {
                    let conn = rusqlite::Connection::open(data.join("graph.db")).unwrap();
                    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                    lock = Some(conn);
                }
            },
        );
        let seen = session.until(
            Duration::from_secs(5),
            "the handoff",
            handed_off,
            &mut |_| {},
        );
        let attempt_end = seen
            .iter()
            .find(|event| {
                matches!(
                    event,
                    WatchTrace::Written { .. } | WatchTrace::AttemptFailed { .. }
                )
            })
            .cloned();
        if busy {
            assert_eq!(
                attempt_end,
                Some(WatchTrace::AttemptFailed { busy: true }),
                "{seen:?}"
            );
            assert!(
                seen.contains(&WatchTrace::LossMarked { busy: true }),
                "{seen:?}"
            );
        } else {
            assert!(
                matches!(
                    attempt_end,
                    Some(WatchTrace::Written {
                        recovery: Some(true),
                        ..
                    })
                ),
                "{seen:?}"
            );
            assert!(
                seen.contains(&WatchTrace::LossMarked { busy: false }),
                "{seen:?}"
            );
            assert!(recovery_marked(&data));
        }
        assert_eq!(
            seen.last(),
            Some(&WatchTrace::HandedOff { ok: true }),
            "{seen:?}"
        );
        if let Some(lock) = lock {
            let held = session.until(
                Duration::from_secs(2),
                "the held loss",
                |event| {
                    matches!(
                        event,
                        WatchTrace::Waiting {
                            lost: true,
                            blocked: true,
                            ..
                        }
                    )
                },
                &mut |_| {},
            );
            assert!(
                !held.iter().any(|event| matches!(
                    event,
                    WatchTrace::Written {
                        version: Some(_),
                        ..
                    }
                )),
                "{held:?}"
            );
            drop(lock);
        }
        session.finish().unwrap();
        crate::store::retire_test_dir(&base);
    }
}

#[test]
fn revision15_replacement_construction_failure_keeps_the_loss() {
    let (base, root, data) = fixture("native-replacement-fails");
    let session = Session::start(&root, &data, Hooks::default(), failing, never, false);
    ready_and_idle(&session);
    assert!(
        session
            .injector()
            .inject(root.path(), ERROR_NOT_SUPPORTED, 0)
    );
    let seen = session.until(
        Duration::from_secs(5),
        "the failed handoff",
        handed_off,
        &mut |_| {},
    );
    assert_eq!(
        seen.last(),
        Some(&WatchTrace::HandedOff { ok: false }),
        "{seen:?}"
    );
    let stats = session.stats.clone().unwrap();
    let error = session
        .finish()
        .expect_err("the session ends with the failed replacement");
    let StoreError::WatchBackend(error) = error else {
        panic!("not a WatchBackend error: {error:?}");
    };
    assert!(
        matches!(error.cause(), store::BackendCause::ReplacementFailed(_)),
        "{error}"
    );
    assert!(error.marker().is_none(), "{error}");
    assert!(recovery_marked(&data), "the watch loss is persisted");
    assert!(
        stats.joined.load(Ordering::SeqCst),
        "no producer left running"
    );
    assert_eq!(stats.pending.load(Ordering::SeqCst), 0);
    crate::store::retire_test_dir(&base);
}

#[test]
fn revision15_panicking_ready_callback_still_drains_and_joins() {
    let (base, root, data) = fixture("native-ready-panic");
    let session = Session::start(&root, &data, Hooks::default(), recording, never, true);
    let stats = session
        .stats
        .clone()
        .expect("the session must start the native adapter");
    let stop = session.stop.clone();
    drop(session.release);
    drop(session.trace);
    let outcome = session.worker.join();
    stop.store(true, Ordering::Relaxed);
    assert!(
        outcome.is_err(),
        "the ready callback's panic unwound the loop"
    );
    assert!(
        stats.joined.load(Ordering::SeqCst),
        "the worker was joined during unwinding"
    );
    assert_eq!(stats.pending.load(Ordering::SeqCst), 0);
    assert_eq!(stats.leaked.load(Ordering::SeqCst), 0);
    assert!(!admission_poisoned());
    crate::store::retire_test_dir(&base);
}

fn suppressed() -> Hooks {
    Hooks {
        suppress_cancel: true,
        ..Hooks::default()
    }
}

/// After an unproven drain no new native session starts in this process, for any root.
fn assert_admission_refused(base: &Path, root: &Root) {
    assert!(admission_poisoned());
    let (tx, _events) = event_channel();
    assert!(matches!(
        NativeWatcher::start(tx.clone(), Hooks::default()),
        Err(Reason::Poisoned)
    ));
    let other = base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    for path in [root.path(), other.as_path()] {
        let producer = Producer::start_with(path, tx.clone(), Hooks::default(), recording).unwrap();
        assert!(
            producer.native_stats().is_none(),
            "{} started natively after the poison",
            path.display()
        );
    }
}

child_test!(revision15_child_dispatch_probe, CHILD_PROBE, {
    assert_eq!(1 + 1, 2);
});

child_test!(
    revision15_child_teardown_failure_reaches_watch,
    CHILD_TEARDOWN,
    {
        let (base, root, data) = fixture("child-teardown");
        let session = Session::start(&root, &data, suppressed(), recording, never, false);
        ready_and_idle(&session);
        let stats = session.stats.clone().unwrap();
        let error = session
            .finish()
            .expect_err("teardown failure reaches watch");
        let StoreError::WatchBackend(error) = error else {
            panic!("not a WatchBackend error: {error:?}");
        };
        let store::BackendCause::DrainTimeout { unproven } = *error.cause() else {
            panic!("{error}");
        };
        assert!(
            unproven > 0 && error.during().is_none() && error.marker().is_none(),
            "{error}"
        );
        assert!(recovery_marked(&data), "the watch loss is persisted");
        assert!(stats.joined.load(Ordering::SeqCst));
        assert_eq!(
            stats.leaked.load(Ordering::SeqCst),
            unproven,
            "unproven requests are retained"
        );
        assert_admission_refused(&base, &root);
    }
);

child_test!(
    revision15_child_loop_error_and_teardown_failure_keep_both,
    CHILD_BOTH,
    {
        let (base, root, data) = fixture("child-both");
        let session = Session::start(&root, &data, suppressed(), recording, never, false);
        ready_and_idle(&session);
        let conn = rusqlite::Connection::open(data.join("graph.db")).unwrap();
        conn.execute_batch(
        "CREATE TRIGGER injected_loss_failure BEFORE UPDATE ON meta WHEN NEW.key = 'watch_recovery_pending'
         BEGIN SELECT RAISE(ABORT, 'injected loss-marker failure'); END;
         CREATE TRIGGER injected_loss_insert BEFORE INSERT ON meta WHEN NEW.key = 'watch_recovery_pending'
         BEGIN SELECT RAISE(ABORT, 'injected loss-marker failure'); END;",
    )
    .unwrap();
        drop(conn);
        session.sender.raise_loss();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !session.worker.is_finished() {
            assert!(
                Instant::now() < deadline,
                "the loop error did not end the session"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let error = session.finish().expect_err("both failures are reported");
        let StoreError::WatchBackend(error) = error else {
            panic!("not a WatchBackend error: {error:?}");
        };
        assert!(
            matches!(error.cause(), store::BackendCause::DrainTimeout { .. }),
            "{error}"
        );
        assert!(error.during().is_some(), "the loop error is kept: {error}");
        assert!(
            error.marker().is_some(),
            "the failed marker write is reported: {error}"
        );
        assert_admission_refused(&base, &root);
    }
);

child_test!(
    revision15_child_handoff_refused_when_drain_fails,
    CHILD_HANDOFF,
    {
        let (base, root, data) = fixture("child-handoff");
        let session = Session::start(&root, &data, suppressed(), recording, never, false);
        ready_and_idle(&session);
        let replacements = REPLACEMENTS.load(Ordering::SeqCst);
        assert!(
            session
                .injector()
                .inject(root.path(), ERROR_INVALID_FUNCTION, 0)
        );
        let seen = session.until(
            Duration::from_secs(5),
            "the refused handoff",
            handed_off,
            &mut |_| {},
        );
        assert_eq!(
            seen.last(),
            Some(&WatchTrace::HandedOff { ok: false }),
            "{seen:?}"
        );
        let error = session
            .finish()
            .expect_err("the refused handoff ends the session");
        let StoreError::WatchBackend(error) = error else {
            panic!("not a WatchBackend error: {error:?}");
        };
        assert!(
            matches!(error.cause(), store::BackendCause::DrainTimeout { .. }),
            "{error}"
        );
        assert_eq!(
            REPLACEMENTS.load(Ordering::SeqCst),
            replacements,
            "no notify installed"
        );
        assert!(recovery_marked(&data), "the watch loss is persisted");
        assert_admission_refused(&base, &root);
    }
);

child_test!(
    revision15_child_unwind_with_drain_timeout_poisons,
    CHILD_UNWIND,
    {
        let (base, root, data) = fixture("child-unwind");
        let session = Session::start(&root, &data, suppressed(), recording, recovered, true);
        let stats = session.stats.clone().unwrap();
        // The lower bound runs from a held point before the ready callback (the startup recovery's commit), not from
        // after `Session::start` returned, which preemption can delay past the start of the drain.
        let mut started = None;
        session.until(
            Duration::from_secs(20),
            "the startup commit",
            recovered,
            &mut |_| {
                started = Some(Instant::now());
            },
        );
        let started = started.expect("the startup commit was held");
        drop(session.release);
        drop(session.trace);
        assert!(
            session.worker.join().is_err(),
            "the ready callback's panic unwound the loop"
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed >= crate::watch::DRAIN
                && elapsed < crate::watch::DRAIN + Duration::from_secs(4),
            "teardown waited for the drain deadline and no longer: {elapsed:?}"
        );
        assert!(
            stats.joined.load(Ordering::SeqCst),
            "the worker was joined within the deadline"
        );
        assert!(
            stats.leaked.load(Ordering::SeqCst) > 0,
            "unproven requests are retained"
        );
        assert_admission_refused(&base, &root);
    }
);

child_test!(
    revision15_child_unproven_retirement_fails_and_poisons,
    CHILD_RETIRE,
    {
        let (base, root, _data) = fixture("child-retire");
        let (tx, events) = event_channel();
        let mut watcher = NativeWatcher::start(tx, suppressed()).expect("native admission");
        let stats = watcher.stats();
        let dir = Directory::probe(root.path()).unwrap().unwrap();
        watcher
            .install(root.path(), &dir, RecursiveMode::Recursive)
            .unwrap();
        let started = Instant::now();
        assert!(
            !crate::watch::Registrar::retire(&mut watcher, root.path()),
            "a retirement whose read never completed is not a success"
        );
        assert!(
            started.elapsed() >= crate::watch::DRAIN,
            "it waited for its own completion until the deadline"
        );
        assert!(
            admission_poisoned(),
            "the poison is published as soon as the retirement is unproven"
        );
        assert!(watcher.fatal().is_some(), "the session asks to be replaced");
        assert!(events.take_loss(), "the loss is raised");
        assert!(
            !crate::watch::Registrar::retire(&mut watcher, root.path()),
            "the failed retirement is kept, so no replacement installs over it"
        );
        assert_eq!(
            stats.leaked.load(Ordering::SeqCst),
            1,
            "the unproven request is retained"
        );
        let outcome = watcher.shutdown(Instant::now() + crate::watch::DRAIN);
        assert!(
            matches!(
                outcome,
                Err(store::BackendCause::DrainTimeout { unproven: 1 })
            ),
            "{outcome:?}"
        );
        assert!(stats.joined.load(Ordering::SeqCst));
        drop(dir);
        assert_admission_refused(&base, &root);
    }
);

child_test!(
    revision15_child_worker_panic_is_not_a_proven_drain,
    CHILD_PANIC,
    {
        let (base, root, _data) = fixture("child-panic");
        let (tx, events) = event_channel();
        let mut watcher = NativeWatcher::start(tx, Hooks::default()).expect("native admission");
        let stats = watcher.stats();
        let dir = Directory::probe(root.path()).unwrap().unwrap();
        watcher
            .install(root.path(), &dir, RecursiveMode::Recursive)
            .unwrap();
        assert!(watcher.injector().inject(root.path(), PANIC, 0));
        let deadline = Instant::now() + Duration::from_secs(5);
        while watcher.fatal().is_none() {
            assert!(
                Instant::now() < deadline,
                "a worker panic raised no fatal status"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(events.take_loss(), "a worker panic raises the loss");
        let outcome = watcher.shutdown(Instant::now() + crate::watch::DRAIN);
        assert!(
            matches!(outcome, Err(store::BackendCause::DrainTimeout { .. })),
            "a panicked worker proves no drain: {outcome:?}"
        );
        assert!(stats.joined.load(Ordering::SeqCst));
        drop(dir);
        assert_admission_refused(&base, &root);
    }
);

/// A backend whose fatal status comes with a loss raised after the loop's pass took the ingress loss, as the
/// worker's `fail` can: the loss first, then the fatal status.
struct Racy {
    inner: Producer<Recording>,
    sender: EventSender,
    fire: Arc<AtomicBool>,
}

impl crate::watch::Backend for Racy {
    fn resync(&mut self) -> crate::watch::Coverage {
        crate::watch::Backend::resync(&mut self.inner)
    }

    fn poll_fatal(&self) -> Option<crate::watch::Fatal> {
        self.fire.swap(false, Ordering::SeqCst).then(|| {
            self.sender.raise_loss();
            crate::watch::Fatal::Unsupported
        })
    }

    fn handoff(&mut self) -> Result<(), store::BackendCause> {
        Ok(())
    }
}

/// Stops and joins a loop when dropped, also after a failed assertion; it releases a held event first. Cleanup only.
struct LoopGuard {
    stop: Arc<AtomicBool>,
    release: Option<mpsc::Sender<()>>,
    worker: Option<std::thread::JoinHandle<store::Result<()>>>,
}

impl LoopGuard {
    fn join(mut self) -> store::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.release.take());
        self.worker.take().unwrap().join().unwrap()
    }
}

impl Drop for LoopGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.release.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[test]
fn revision15_a_loss_raised_with_the_fatal_does_not_outlive_the_handoff() {
    let (base, root, data) = fixture("native-loss-race");
    let (tx, events) = event_channel();
    let fire = Arc::new(AtomicBool::new(false));
    let mut backend = Racy {
        inner: Producer::notify(root.path(), recording(tx.clone()).unwrap()),
        sender: tx,
        fire: fire.clone(),
    };
    let mut ix = Indexer::new(root.clone(), Writer::open(&data).unwrap().unwrap(), Toy);
    let (traced, trace) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            trace::install(Tracer {
                send: traced,
                hold: None,
            });
            let timing = Timing {
                sweep_every: Duration::from_secs(60),
                ..Timing::default()
            };
            crate::watch::run_with(&mut ix, events, &timing, &stop, &mut backend, || {})
        })
    };
    let guard = LoopGuard {
        stop,
        release: None,
        worker: Some(worker),
    };
    let until = |limit: Duration, phase: &str, end: fn(&WatchTrace) -> bool| {
        trace::collect(&trace, Instant::now() + limit, never, end, &mut |_| {}).unwrap_or_else(
            |inconclusive| panic!("observer inconclusive at {phase}: {inconclusive:?}"),
        )
    };
    until(Duration::from_secs(20), "startup", idle);
    fire.store(true, Ordering::SeqCst);
    let seen = until(Duration::from_secs(5), "the handoff", handed_off);
    assert_eq!(
        seen.last(),
        Some(&WatchTrace::HandedOff { ok: true }),
        "{seen:?}"
    );
    let seen = until(
        Duration::from_secs(5),
        "the recovery after the handoff",
        |event| {
            matches!(
                event,
                WatchTrace::Written {
                    recovery: Some(_),
                    ..
                }
            )
        },
    );
    assert!(
        matches!(
            seen.last(),
            Some(WatchTrace::Written {
                recovery: Some(false),
                ..
            })
        ),
        "a loss the adapter raised before the handoff was sampled at the covering recovery's cut: {seen:?}"
    );
    // Well before the 60 s periodic sweep: the recovery itself cleared the health.
    until(Duration::from_secs(5), "idle after the recovery", idle);
    guard.join().unwrap();
    drop(trace);
    crate::store::retire_test_dir(&base);
}

const CHILDREN: [ChildCase; 6] = [
    ChildCase {
        name: CHILD_TEARDOWN,
        id: "teardown",
    },
    ChildCase {
        name: CHILD_BOTH,
        id: "both",
    },
    ChildCase {
        name: CHILD_HANDOFF,
        id: "handoff",
    },
    ChildCase {
        name: CHILD_UNWIND,
        id: "unwind",
    },
    ChildCase {
        name: CHILD_RETIRE,
        id: "retire",
    },
    ChildCase {
        name: CHILD_PANIC,
        id: "panic",
    },
];

#[test]
fn revision15_poison_children_run_isolated() {
    let mut failures = vec![];
    for case in &CHILDREN {
        let run = run_child(case);
        let verdict = validate(case, &run);
        println!(
            "=== child {} ({}): {verdict:?}\n{}",
            case.id,
            case.name,
            run.report()
        );
        if let Err(reason) = verdict {
            failures.push(format!("{}: {reason}\n{run:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn revision15_child_harness_accepts_only_proven_runs() {
    let probe = ChildCase {
        name: CHILD_PROBE,
        id: "probe",
    };
    assert_eq!(
        crate_relative(concat!(module_path!(), "::revision15_child_dispatch_probe")),
        CHILD_PROBE,
        "the canonical name is crate-relative"
    );
    let run = run_child(&probe);
    validate(&probe, &run)
        .unwrap_or_else(|reason| panic!("positive control rejected: {reason}\n{run:?}"));
    drop(run);
    let base = temp_fixture("child-harness");
    let mut failures = vec![];
    let mut reject = |case: &str, filter: &str, selector: &str, nonce: &str| {
        let dir = base.join(case);
        std::fs::create_dir_all(&dir).unwrap();
        let run = spawn_child(
            filter,
            selector,
            &dir,
            &base.join("shared-record.txt"),
            nonce,
        );
        if run.exit != Some(0) {
            failures.push(format!("{case}: the control itself failed: {run:?}"));
        } else if validate(&probe, &run).is_ok() {
            failures.push(format!(
                "{case}: accepted although it proves nothing: {run:?}"
            ));
        }
    };
    reject(
        "crate-prefixed",
        &format!("provemap_engine::{CHILD_PROBE}"),
        CHILD_PROBE,
        &nonce(),
    );
    reject(
        "nonexistent",
        "watch::native::tests::revision15_child_no_such_entry",
        CHILD_PROBE,
        &nonce(),
    );
    reject("selector-mismatch", CHILD_PROBE, CHILD_TEARDOWN, &nonce());
    // A record left by an earlier invocation never proves a later one.
    let earlier = nonce();
    let dir = base.join("stale-first");
    std::fs::create_dir_all(&dir).unwrap();
    let first = spawn_child(
        CHILD_PROBE,
        CHILD_PROBE,
        &dir,
        &base.join("shared-record.txt"),
        &earlier,
    );
    assert_eq!(first.exit, Some(0), "{first:?}");
    reject("stale-nonce", CHILD_PROBE, CHILD_TEARDOWN, &nonce());
    drop(first);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    crate::store::retire_test_dir(&base);
}

/// R7 F4 (4.6c): through the real adapter, a same-stat content change reaches the consumer's guard: the bytes are read
/// through the verified handle on a native batch.
#[test]
fn revision15_real_adapter_delivers_checked_ids_through_the_guard() {
    let (base, root, data) = fixture("native-guard");
    let session = Session::start(&root, &data, Hooks::default(), recording, never, false);
    ready_and_idle(&session);
    let a = root.path().join("a.toy");
    let id = file_id_info(&open_for_identity(&a).unwrap()).unwrap();
    let mark = session.counters.reads.lock().unwrap().len();
    crate::test_fixtures::rewrite_same_stat(&a, "def b\n");
    let seen = session.until(
        Duration::from_secs(10),
        "the same-stat edit",
        published,
        &mut |_| {},
    );
    let reads = session.counters.reads.lock().unwrap()[mark..].to_vec();
    let dump = Reader::open(&data)
        .unwrap()
        .read(store::dump)
        .unwrap()
        .value;
    let report = format!(
        "a.toy: volume {:x} id {:?}\n{seen:?}\nreads {reads:?}\n{dump}",
        id.VolumeSerialNumber, id.FileId.Identifier
    );
    evidence(&base, &report);
    session.finish().unwrap();
    assert!(
        reads
            .iter()
            .any(|(rel, label, verified)| rel == "a.toy" && *label == "native" && *verified),
        "{report}"
    );
    assert!(
        dump.contains("symbol\t\"a.toy\"\t\"toy_def\"\t\"b\""),
        "{report}"
    );
    crate::store::retire_test_dir(&base);
}

/// One atomic save of a.toy through the real adapter (C-B5 R5): new bytes staged outside the root and renamed over
/// a.toy (`same_dir` false), or staged beside it as a.toy.tmp and renamed over it at the hold of the tmp absorption.
/// Every record the adapter delivered under the root is dumped to the evidence and to stderr before any assertion.
struct Save {
    base: PathBuf,
    seen: Vec<WatchTrace>,
    reads: Vec<(String, &'static str, bool)>,
    dump: String,
    report: String,
    /// The tmp still existed at the hold (same-directory case).
    held_present: Option<bool>,
    /// An old endpoint (`Removed` or `RenamedOld`) arrived with attributes 0: the F5c trigger.
    unknown_old: bool,
    /// Same-directory case: the committed debt at the first held registration that owes the tmp duty (A1 own-duty
    /// witness).
    own: Option<DebtRows>,
    /// Same-directory case: at the held `AbsenceCovered`, its identities, the committed debt and the tmp's facts rows.
    covered: Option<Covered>,
}

/// Debt rows as `identity_tests::debt` reads them: (identity, generation, roles).
type DebtRows = Vec<(String, i64, i64)>;
/// At the held `AbsenceCovered`: its identities, the committed debt and the tmp's facts rows.
type Covered = (Vec<String>, DebtRows, i64);

/// The tmp's identity owes Content or FileTarget in `rows`.
fn owes_tmp(rows: &[(String, i64, i64)]) -> bool {
    let identity = crate::index::path_identity("a.toy.tmp");
    let duty = (Role::Content as i64) | (Role::FileTarget as i64);
    rows.iter()
        .any(|(id, _, roles)| *id == identity && roles & duty != 0)
}

fn atomic_save(name: &str, same_dir: bool) -> Save {
    use crate::watch::revision15_tests::{CANARY, OLD_CANARY};
    fn tmp_absorbed(event: &WatchTrace) -> bool {
        matches!(event, WatchTrace::Absorbed { paths, .. }
            if paths.iter().any(|p| p.to_string_lossy().ends_with("a.toy.tmp")))
    }
    fn same_dir_held(event: &WatchTrace) -> bool {
        tmp_absorbed(event)
            || matches!(
                event,
                WatchTrace::Registered {
                    busy: false,
                    fits: true
                } | WatchTrace::AbsenceCovered { .. }
            )
    }
    let (base, root, data) = fixture(name);
    std::fs::write(root.path().join(CANARY), OLD_CANARY).unwrap();
    let held = if same_dir { same_dir_held } else { never };
    let session = Session::start(&root, &data, Hooks::default(), recording, held, false);
    ready_and_idle(&session);
    let a = root.path().join("a.toy");
    let tmp = root.path().join("a.toy.tmp");
    TAPS.lock()
        .unwrap()
        .push((root.path().to_path_buf(), Vec::new()));
    let mark = session.counters.reads.lock().unwrap().len();
    if same_dir {
        std::fs::write(&tmp, "def b\n").unwrap();
    } else {
        let staging = base.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("a.toy"), "def b\n").unwrap();
        std::fs::rename(staging.join("a.toy"), &a).unwrap();
    }
    let mut held_present = None;
    let (mut own, mut covered) = (None, None);
    let mut reader = Reader::open(&data).unwrap();
    let (saw_a, written) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
    let seen = session.until(
        Duration::from_secs(10),
        "the atomic save",
        |event| {
            match event {
                WatchTrace::Absorbed { paths, .. } if paths.contains(&a) => {
                    saw_a.set(true);
                    written.set(false);
                }
                WatchTrace::Written { .. } if saw_a.get() => written.set(true),
                _ => {}
            }
            written.get() && crate::watch::revision15_tests::idle(event)
        },
        &mut |event| match event {
            WatchTrace::Registered { .. } => {
                if own.is_none() {
                    let rows = crate::watch::identity_tests::debt(&mut reader);
                    if owes_tmp(&rows) {
                        own = Some(rows);
                    }
                }
            }
            WatchTrace::AbsenceCovered { identities } => {
                if covered.is_none() {
                    let facts = reader
                        .read(|conn| {
                            Ok(conn.query_row(
                                "SELECT count(*) FROM files WHERE path = 'a.toy.tmp'",
                                [],
                                |r| r.get::<_, i64>(0),
                            )?)
                        })
                        .unwrap()
                        .value;
                    let rows = crate::watch::identity_tests::debt(&mut reader);
                    covered = Some((identities.clone(), rows, facts));
                }
            }
            _ => {
                if held_present.is_none() {
                    held_present = Some(tmp.exists());
                    if tmp.exists() {
                        std::fs::rename(&tmp, &a).unwrap();
                    }
                }
            }
        },
    );
    let reads = session.counters.reads.lock().unwrap()[mark..].to_vec();
    let records = {
        let mut taps = TAPS.lock().unwrap();
        let at = taps
            .iter()
            .position(|(under, _)| under == root.path())
            .unwrap();
        taps.remove(at).1
    };
    let dump = Reader::open(&data)
        .unwrap()
        .read(store::dump)
        .unwrap()
        .value;
    let unknown_old = records.iter().any(|tap| {
        matches!(tap.action, Action::Removed | Action::RenamedOld) && tap.attributes == 0
    });
    let records: String = records
        .iter()
        .map(|tap| {
            format!(
                "{:?} attributes {:#x} id {:#x} {}\n",
                tap.action,
                tap.attributes,
                tap.file_id,
                tap.path.display()
            )
        })
        .collect();
    eprintln!("{name}: records\n{records}");
    let report = format!(
        "records\n{records}held present {held_present:?}\nunknown old {unknown_old}\nown-duty snapshot {own:?}\npost-COMMIT snapshot {covered:?}\n{seen:?}\nreads {reads:?}\n{dump}"
    );
    evidence(&base, &report);
    drop(reader);
    session.finish().unwrap();
    Save {
        base,
        seen,
        reads,
        dump,
        report,
        held_present,
        unknown_old,
        own,
        covered,
    }
}

/// The canary was neither read nor re-indexed during the save.
fn canary_kept(save: &Save) -> bool {
    use crate::watch::revision15_tests::{CANARY, OLD_CANARY_SYMBOL};
    save.dump.contains(OLD_CANARY_SYMBOL) && !save.reads.iter().any(|(rel, _, _)| rel == CANARY)
}

fn native_reads_of_a(save: &Save) -> usize {
    save.reads
        .iter()
        .filter(|(rel, label, verified)| rel == "a.toy" && *label == "native" && *verified)
        .count()
}

/// C-B5 R5: through the real adapter, a cross-directory atomic save over a.toy publishes the new bytes through the
/// verified handle, without full recovery and without reading the canary.
#[test]
fn revision15_real_adapter_cross_directory_atomic_save_keeps_the_target_branch() {
    let save = atomic_save("native-cross-directory-save", false);
    let report = &save.report;
    assert!(
        save.dump.contains("symbol\t\"a.toy\"\t\"toy_def\"\t\"b\""),
        "{report}"
    );
    assert!(
        crate::watch::revision15_tests::recovery_route(&save.seen).is_empty(),
        "{report}"
    );
    assert!(canary_kept(&save), "{report}");
    assert!(native_reads_of_a(&save) >= 1, "{report}");
    crate::store::retire_test_dir(&save.base);
}

/// C-B5 R5, documented gap G-1 through the real adapter, adapted to A1's witness (stage-4 A1 plan r2, S7b): a.toy.tmp
/// written in the root and renamed over a.toy at the hold of its absorption, so the tmp name is gone before routing (AR
/// by construction). E0 decision for this operation (a rename over the existing a.toy, MoveFileExW-replace shape): A1+
/// under held AR (P7 expectations r3, §3). Witnesses first (the tmp present at the hold, then the own-duty Registered
/// snapshot, else inconclusive), then correctness, then the requirement and A1's positive evidence. `g1_route` is
/// diagnostic only; the real records are dumped to the evidence.
#[test]
fn revision15_real_adapter_same_directory_atomic_save_gap_g1() {
    let save = atomic_save("native-same-directory-save", true);
    let report = &save.report;
    let start = save.seen.iter().position(|e| {
        matches!(e, WatchTrace::Absorbed { paths, .. }
            if paths.iter().any(|p| p.to_string_lossy().ends_with("a.toy.tmp")))
    });
    let route = start.and_then(|start| crate::watch::identity_tests::g1_route(&save.seen, start));
    if save.held_present != Some(true) {
        panic!(
            "observer inconclusive: the tmp was not present at the hold of its absorption\n{report}"
        );
    }
    if save.own.is_none() {
        panic!(
            "observer inconclusive: own-duty witness not reached (diagnostic route: {route:?}, unknown old endpoints: {})\n{report}",
            save.unknown_old
        );
    }
    assert!(
        save.dump.contains("symbol\t\"a.toy\"\t\"toy_def\"\t\"b\""),
        "{report}"
    );
    assert!(!save.dump.contains("\"a.toy.tmp\""), "{report}");
    assert!(
        crate::watch::revision15_tests::recovery_route(&save.seen).is_empty(),
        "G-1 (diagnostic route: {route:?}, unknown old endpoints: {}): {report}",
        save.unknown_old
    );
    assert!(canary_kept(&save), "{report}");
    assert_eq!(native_reads_of_a(&save), 1, "{report}");
    let identity = crate::index::path_identity("a.toy.tmp");
    assert!(
        save.seen.iter().any(|e| matches!(e, WatchTrace::AbsenceObserved { identity: i, absent: true } if *i == identity)),
        "no AbsenceObserved {{ tmp, absent: true }}: {report}"
    );
    assert!(
        save.covered
            .as_ref()
            .is_some_and(|(ids, rows, facts)| ids.contains(&identity)
                && !owes_tmp(rows)
                && *facts == 0),
        "no held post-COMMIT snapshot with the tmp duty covered and its spellings retired: {report}"
    );
    crate::store::retire_test_dir(&save.base);
}

fn recovery_started(event: &WatchTrace) -> bool {
    matches!(event, WatchTrace::AttemptStarted { recovery: true, .. })
}

/// Reviews 55/56 (negative control for the loss race): a loss raised after the handoff's discard, while the covering
/// recovery runs, is not discarded: that recovery's final cut samples it.
#[test]
fn revision15_a_loss_raised_after_the_handoff_is_sampled_at_the_cut() {
    let (base, root, data) = fixture("native-loss-after-handoff");
    let (tx, events) = event_channel();
    let fire = Arc::new(AtomicBool::new(false));
    let mut backend = Racy {
        inner: Producer::notify(root.path(), recording(tx.clone()).unwrap()),
        sender: tx.clone(),
        fire: fire.clone(),
    };
    let mut ix = Indexer::new(root.clone(), Writer::open(&data).unwrap().unwrap(), Toy);
    let (traced, trace) = mpsc::channel();
    let (release, hold) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            trace::install(Tracer {
                send: traced,
                hold: Some((recovery_started, hold)),
            });
            let timing = Timing {
                sweep_every: Duration::from_secs(60),
                ..Timing::default()
            };
            crate::watch::run_with(&mut ix, events, &timing, &stop, &mut backend, || {})
        })
    };
    let guard = LoopGuard {
        stop,
        release: Some(release.clone()),
        worker: Some(worker),
    };
    // Every phase is written to evidence.txt as it ends, so an inconclusive phase leaves its prefix.
    let log = std::cell::RefCell::new(String::new());
    let until =
        |limit: Duration, phase: &str, end: fn(&WatchTrace) -> bool, at_hold: &mut dyn FnMut()| {
            let outcome = trace::collect(
                &trace,
                Instant::now() + limit,
                recovery_started,
                end,
                &mut |_| {
                    at_hold();
                    let _ = release.send(());
                },
            );
            log.borrow_mut()
                .push_str(&format!("{phase}: {outcome:?}\n"));
            evidence(&base, &log.borrow());
            outcome.unwrap_or_else(|inconclusive| {
                panic!("observer inconclusive at {phase}: {inconclusive:?}")
            })
        };
    until(Duration::from_secs(20), "startup", idle, &mut || {});
    fire.store(true, Ordering::SeqCst);
    let handoff = until(
        Duration::from_secs(5),
        "the handoff",
        handed_off,
        &mut || {},
    );
    let mut raised = false;
    let covering = until(
        Duration::from_secs(5),
        "the covering recovery",
        |event| {
            matches!(
                event,
                WatchTrace::Written {
                    recovery: Some(_),
                    ..
                }
            )
        },
        &mut || {
            if !raised {
                tx.raise_loss();
                raised = true;
            }
        },
    );
    // A loss sampled at a recovery's cut keeps the marker; the loop stays recovering and runs the next recovery at the
    // periodic sweep (60 s here), so the next wait is a recovering one, not idle.
    let next = until(
        Duration::from_secs(5),
        "the wait after the covering recovery",
        |event| matches!(event, WatchTrace::Waiting { .. }),
        &mut || {},
    );
    let marked = recovery_marked(&data);
    log.borrow_mut()
        .push_str(&format!("raised {raised}\nmarker after the cut {marked}\n"));
    let report = log.borrow().clone();
    evidence(&base, &report);
    guard.join().unwrap();
    drop(trace);
    assert_eq!(
        handoff.last(),
        Some(&WatchTrace::HandedOff { ok: true }),
        "{report}"
    );
    assert!(raised, "{report}");
    assert!(
        matches!(
            covering.last(),
            Some(WatchTrace::Written {
                recovery: Some(true),
                ..
            })
        ),
        "a loss raised after the handoff was not sampled at the covering recovery's cut: {report}"
    );
    assert!(
        matches!(
            next.last(),
            Some(WatchTrace::Waiting {
                recovering: true,
                ..
            })
        ),
        "the sampled loss did not keep the loop recovering: {report}"
    );
    assert!(
        marked,
        "the sampled loss did not keep the full-recovery marker: {report}"
    );
    crate::store::retire_test_dir(&base);
}

/// Runs each child alone and accepts only proven passes.
fn run_children(cases: &[ChildCase]) {
    let mut failures = vec![];
    for case in cases {
        let run = run_child(case);
        let verdict = validate(case, &run);
        println!(
            "=== child {} ({}): {verdict:?}\n{}",
            case.id,
            case.name,
            run.report()
        );
        if let Err(reason) = verdict {
            failures.push(format!("{}: {reason}\n{run:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn wait_fatal(watcher: &NativeWatcher) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while watcher.fatal().is_none() {
        assert!(Instant::now() < deadline, "fixture: no fatal status");
        std::thread::sleep(Duration::from_millis(10));
    }
}

child_test!(
    revision15_child_port_failure_unproves_registrations,
    CHILD_PORT_FAILURE,
    {
        let (base, root, _data) = fixture("child-port-failure");
        let (tx, events) = event_channel();
        let mut watcher = NativeWatcher::start(tx, Hooks::default()).expect("native admission");
        let dir = Directory::probe(root.path()).unwrap().unwrap();
        watcher
            .install(root.path(), &dir, RecursiveMode::Recursive)
            .unwrap();
        watcher.injector().fail_port(ERROR_INVALID_PARAMETER);
        wait_fatal(&watcher);
        let started = Instant::now();
        let retired = watcher.unwatch(root.path());
        let elapsed = started.elapsed();
        let poisoned = admission_poisoned();
        evidence(
            &base,
            &format!("unwatch {retired:?} in {elapsed:?}, poisoned {poisoned}\n"),
        );
        assert!(
            retired.is_err(),
            "a registration the failed port never completed was retired"
        );
        assert!(
            poisoned,
            "native admission stayed open after the port failed"
        );
        assert!(events.take_loss(), "the loss is raised");
        let outcome = watcher.shutdown(Instant::now() + crate::watch::DRAIN);
        assert!(
            matches!(outcome, Err(store::BackendCause::DrainTimeout { .. })),
            "{outcome:?}"
        );
        drop(dir);
        assert_admission_refused(&base, &root);
    }
);

/// Reviews 55/56 (4.7): after `Packet::PortFailed` every registered path is unproven and admission is poisoned.
#[test]
fn revision15_port_failure_moves_registered_paths_to_unproven() {
    run_children(&[ChildCase {
        name: CHILD_PORT_FAILURE,
        id: "port-failure",
    }]);
}

/// After `fatal` hits the root's read, a further retirement in the same reconciliation fails at once.
fn retirement_after(name: &str, fatal: impl FnOnce(&Injector, &Path)) {
    let (base, root, _data) = fixture(name);
    let other = base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let (tx, _events) = event_channel();
    let mut watcher = NativeWatcher::start(tx, suppressed()).expect("native admission");
    let (dir, other_dir) = (
        Directory::probe(root.path()).unwrap().unwrap(),
        Directory::probe(&other).unwrap().unwrap(),
    );
    watcher
        .install(root.path(), &dir, RecursiveMode::Recursive)
        .unwrap();
    watcher
        .install(&other, &other_dir, RecursiveMode::Recursive)
        .unwrap();
    fatal(&watcher.injector(), root.path());
    wait_fatal(&watcher);
    let started = Instant::now();
    let retired = crate::watch::Registrar::retire(&mut watcher, &other);
    let elapsed = started.elapsed();
    evidence(&base, &format!("retired {retired} in {elapsed:?}\n"));
    assert!(!retired, "a retirement after a fatal status succeeded");
    assert!(
        elapsed < Duration::from_millis(500),
        "the retirement waited {elapsed:?} for a read the failed session cannot prove drained"
    );
    let _ = watcher.shutdown(Instant::now() + crate::watch::DRAIN);
    drop((dir, other_dir));
}

child_test!(
    revision15_child_retirement_after_a_panic_fails_at_once,
    CHILD_RETIRE_AFTER_PANIC,
    {
        retirement_after("child-retire-after-panic", |injector, root| {
            assert!(injector.inject(root, PANIC, 0));
        });
    }
);

child_test!(
    revision15_child_retirement_after_a_fatal_status_fails_at_once,
    CHILD_RETIRE_AFTER_FATAL,
    {
        retirement_after("child-retire-after-fatal", |injector, root| {
            assert!(injector.inject(root, ERROR_INVALID_PARAMETER, 0));
        });
    }
);

/// Reviews 55/56 (4.7): after a fatal status or a worker panic, a further retirement fails at once instead of waiting
/// its full drain deadline.
#[test]
fn revision15_retirement_after_a_fatal_fails_at_once() {
    run_children(&[
        ChildCase {
            name: CHILD_RETIRE_AFTER_PANIC,
            id: "retire-after-panic",
        },
        ChildCase {
            name: CHILD_RETIRE_AFTER_FATAL,
            id: "retire-after-fatal",
        },
    ]);
}

child_test!(
    revision15_child_watches_retire_a_leaking_registration,
    CHILD_WATCHES_LEAK,
    {
        let (base, root, _data) = fixture("child-watches-leak");
        let (tx, events) = event_channel();
        let mut watcher = NativeWatcher::start(tx, suppressed()).expect("native admission");
        let stats = watcher.stats();
        let mut watches = crate::watch::Watches::default();
        let initial = watches.resync(&mut watcher, root.path(), Directory::probe);
        assert!(initial.root_available, "fixture: the root was not watched");
        std::fs::rename(root.path(), base.join("moved")).unwrap();
        std::fs::create_dir(root.path()).unwrap();
        let replaced = watches.resync(&mut watcher, root.path(), Directory::probe);
        let again = watches.resync(&mut watcher, root.path(), Directory::probe);
        let registered = crate::watch::Registrar::registered(&watcher);
        let leaked = stats.leaked.load(Ordering::SeqCst);
        evidence(
            &base,
            &format!(
                "replaced: available {} replaced {} poll {}\nagain: available {} replaced {} poll {}\nregistered {registered:?}\nleaked {leaked}\n",
                replaced.root_available,
                replaced.root_replaced,
                replaced.poll_root,
                again.root_available,
                again.root_replaced,
                again.poll_root
            ),
        );
        assert_eq!(leaked, 1, "the leaking retirement was not kept unproven");
        assert!(
            registered.iter().all(|watched| watched.path != root.path()),
            "a registration was installed over the retiring path: {registered:?}"
        );
        assert!(admission_poisoned(), "native admission stayed open");
        assert!(
            watcher.fatal().is_some() && events.take_loss(),
            "the session did not ask to be replaced"
        );
        let outcome = watcher.shutdown(Instant::now() + crate::watch::DRAIN);
        assert!(
            matches!(outcome, Err(store::BackendCause::DrainTimeout { .. })),
            "{outcome:?}"
        );
    }
);

/// Reviews 55/56: `Watches` over a native retirement that leaks keeps the path retiring, installs nothing over it,
/// poisons admission, and the session ends with `DrainTimeout`.
#[test]
fn revision15_watches_retires_a_leaking_native_registration() {
    run_children(&[ChildCase {
        name: CHILD_WATCHES_LEAK,
        id: "watches-leak",
    }]);
}

/// A1 E0: the real adapter's records for six owned save-and-delete operations, dumped with every field, and the routing
/// each produced. Calibration, run explicitly; it asserts only validity (success returns, native capability, the
/// terminal record, IDs captured before the operation) and is inconclusive otherwise.
#[test]
#[ignore = "A1 calibration E0: run explicitly"]
fn a1_e0_real_adapter_record_dump() {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileRenameInfoEx, MOVEFILE_REPLACE_EXISTING, MoveFileExW, OPEN_EXISTING,
        ReplaceFileW, SetFileInformationByHandle,
    };
    // Documented FILE_RENAME_INFO flags for FileRenameInfoEx.
    const REPLACE_IF_EXISTS: u32 = 0x1;
    const POSIX_SEMANTICS: u32 = 0x2;
    fn wide(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().chain([0]).collect()
    }
    fn id_of(path: &Path) -> [u8; 16] {
        let handle = open_for_identity(path).unwrap();
        let id = file_id_info(&handle).unwrap().FileId.Identifier;
        drop(handle);
        id
    }
    fn rename_info_ex(from: &Path, to: &Path) -> bool {
        let name: Vec<u16> = wide(to).into_iter().take_while(|&u| u != 0).collect();
        let header = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let size = header + name.len() * 2 + 2;
        let mut buffer = vec![0u64; size.div_ceil(8)];
        // SAFETY: the buffer is 8-byte aligned and holds the header and the name with its terminator.
        unsafe {
            let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
            (*info).Anonymous.Flags = REPLACE_IF_EXISTS | POSIX_SEMANTICS;
            (*info).RootDirectory = std::ptr::null_mut();
            (*info).FileNameLength = (name.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                (&raw mut (*info).FileName).cast::<u16>(),
                name.len(),
            );
            let handle = CreateFileW(
                wide(from).as_ptr(),
                DELETE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            assert_ne!(
                handle, INVALID_HANDLE_VALUE,
                "open the staging file for DELETE"
            );
            let ok = SetFileInformationByHandle(
                handle,
                FileRenameInfoEx,
                buffer.as_ptr().cast(),
                size as u32,
            ) != 0;
            CloseHandle(handle);
            ok
        }
    }
    let ops = [
        "movefileex-replace-existing",
        "renameinfoex-replace-posix",
        "replacefile-no-backup",
        "replacefile-backup-not-admitted",
        "replacefile-backup-admitted",
        "create-write-delete",
    ];
    let mut problems = vec![];
    for op in ops {
        let (base, root, data) = fixture(&format!("a1-e0-{op}"));
        let session = Session::start(&root, &data, Hooks::default(), recording, never, false);
        ready_and_idle(&session);
        let _native = session.stats();
        let (t, f) = (root.path().join("a.toy"), root.path().join("a.toy.tmp"));
        TAPS.lock()
            .unwrap()
            .push((root.path().to_path_buf(), Vec::new()));
        let root_id = id_of(root.path());
        let t_id = id_of(&t);
        let delete = op == "create-write-delete";
        std::fs::write(&f, "def b\n").unwrap();
        let f_id = id_of(&f);
        // SAFETY: each call gets NUL-terminated paths that outlive it.
        let ok = unsafe {
            match op {
                "movefileex-replace-existing" => {
                    MoveFileExW(
                        wide(&f).as_ptr(),
                        wide(&t).as_ptr(),
                        MOVEFILE_REPLACE_EXISTING,
                    ) != 0
                }
                "renameinfoex-replace-posix" => rename_info_ex(&f, &t),
                "replacefile-no-backup"
                | "replacefile-backup-not-admitted"
                | "replacefile-backup-admitted" => {
                    let backup = match op {
                        "replacefile-backup-not-admitted" => Some(root.path().join("a.toy.bak")),
                        "replacefile-backup-admitted" => Some(root.path().join("a-backup.toy")),
                        _ => None,
                    };
                    let backup = backup.map(|b| wide(&b));
                    ReplaceFileW(
                        wide(&t).as_ptr(),
                        wide(&f).as_ptr(),
                        backup.as_ref().map_or(std::ptr::null(), |b| b.as_ptr()),
                        0,
                        std::ptr::null(),
                        std::ptr::null(),
                    ) != 0
                }
                _ => std::fs::remove_file(&f).is_ok(),
            }
        };
        let error = std::io::Error::last_os_error();
        // The terminal record: F's object named at T, or F's removal in the delete case.
        let terminal = |tap: &Tap| {
            file_id_bytes(tap.file_id) == f_id
                && if delete {
                    tap.path == f && tap.action == Action::Removed
                } else {
                    tap.path == t
                }
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut complete = false;
        while ok && !complete && Instant::now() < deadline {
            complete = TAPS
                .lock()
                .unwrap()
                .iter()
                .any(|(under, seen)| under == root.path() && seen.iter().any(terminal));
            std::thread::sleep(Duration::from_millis(20));
        }
        let absorbed = |event: &WatchTrace, path: &Path| matches!(event, WatchTrace::Absorbed { paths, .. } if paths.iter().any(|p| p == path));
        let last = if delete { f.clone() } else { t.clone() };
        let seen_last = std::cell::Cell::new(false);
        let seen = if complete {
            session.until(
                Duration::from_secs(30),
                op,
                |event| {
                    if absorbed(event, &last) {
                        seen_last.set(true);
                    }
                    seen_last.get() && crate::watch::revision15_tests::idle(event)
                },
                &mut |_| {},
            )
        } else {
            vec![]
        };
        let records = {
            let mut taps = TAPS.lock().unwrap();
            let at = taps
                .iter()
                .position(|(under, _)| under == root.path())
                .unwrap();
            taps.remove(at).1
        };
        let name = |id: [u8; 16]| {
            if id == t_id {
                "T"
            } else if id == f_id {
                "F"
            } else if id == root_id {
                "root"
            } else {
                "other"
            }
        };
        let dump: String = records
            .iter()
            .map(|tap| {
                format!(
                    "completion {} index {}: {:?} attributes {:#x} file {:#x} ({}) parent {:#x} ({}) {}\n",
                    tap.completion,
                    tap.index,
                    tap.action,
                    tap.attributes,
                    tap.file_id,
                    name(file_id_bytes(tap.file_id)),
                    tap.parent_id,
                    name(file_id_bytes(tap.parent_id)),
                    tap.path.strip_prefix(root.path()).unwrap_or(&tap.path).display()
                )
            })
            .collect();
        let start = seen.iter().position(|e| absorbed(e, &f));
        let route = start.and_then(|start| crate::watch::identity_tests::g1_route(&seen, start));
        let shape = match route {
            Some("routing") => "AR (F missing at routing, then recovery)",
            Some(_) => "VR (attempt, then recovery)",
            None => "no recovery for F",
        };
        let handed_off = seen
            .iter()
            .any(|e| matches!(e, WatchTrace::HandedOff { .. }));
        let report = format!(
            "E0 {op}\nsuccess {ok} ({error})\nT {t_id:02x?}\nF {f_id:02x?}\nroot {root_id:02x?}\nterminal record seen {complete}\nhanded off {handed_off}\nshape {shape}\nrecovery route {:?}\nrecords\n{dump}trace {seen:?}\n",
            crate::watch::revision15_tests::recovery_route(&seen)
        );
        println!("{report}");
        evidence(&base, &report);
        if !ok || !complete || handed_off || records.is_empty() {
            problems.push(format!(
                "{op}: success {ok}, terminal {complete}, handed off {handed_off}, records {}",
                records.len()
            ));
        }
        session.finish().unwrap();
    }
    assert!(problems.is_empty(), "E0 inconclusive: {problems:#?}");
}

/// The P7 Waiting hold (A1 P7 expectations r3, §2): armed by the case, taken by the emitter on the first `Waiting` it
/// emits after arming, and acknowledged by the collector only on that same event (both sides count `Waiting` events from
/// the session's start), so the hold the test acts in is one the loop actually held.
static P7_ARMED: AtomicBool = AtomicBool::new(false);
static P7_EMITTED: AtomicUsize = AtomicUsize::new(0);
static P7_COLLECTED: AtomicUsize = AtomicUsize::new(0);
static P7_HELD_AT: AtomicUsize = AtomicUsize::new(usize::MAX);

fn p7_held(event: &WatchTrace) -> bool {
    match event {
        WatchTrace::Waiting { .. } => {
            if trace::installed() {
                let n = P7_EMITTED.fetch_add(1, Ordering::SeqCst) + 1;
                let armed = P7_ARMED.swap(false, Ordering::SeqCst);
                if armed {
                    P7_HELD_AT.store(n, Ordering::SeqCst);
                }
                armed
            } else {
                let n = P7_COLLECTED.fetch_add(1, Ordering::SeqCst) + 1;
                P7_HELD_AT.load(Ordering::SeqCst) == n
            }
        }
        WatchTrace::Registered { busy: false, .. }
        | WatchTrace::AbsenceCovered { .. }
        | WatchTrace::AttemptStarted { .. } => true,
        _ => false,
    }
}

/// One native_debt row: (reg_volume, root_id, generation, file_id, parent_id, roles).
type P7Debt = (Vec<u8>, Vec<u8>, i64, Vec<u8>, Vec<u8>, i64);

fn p7_debt(reader: &mut Reader, rel: &str) -> Option<P7Debt> {
    reader
        .read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT reg_volume, root_id, generation, file_id, parent_id, roles FROM native_debt
                     WHERE identity = ?1",
                    [crate::index::path_identity(rel)],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .ok())
        })
        .unwrap()
        .value
}

fn p7_native_rows(reader: &mut Reader, id: [u8; 16]) -> i64 {
    reader
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT count(*) FROM native_ids WHERE file_id = ?1",
                [id.to_vec()],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value
}

fn p7_meta(reader: &mut Reader, key: &str) -> Option<String> {
    reader
        .read(|conn| crate::watch::revision15_tests::meta(conn, key))
        .unwrap()
        .value
}

fn p7_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn p7_id(path: &Path) -> [u8; 16] {
    let handle = open_for_identity(path).unwrap();
    let id = file_id_info(&handle).unwrap().FileId.Identifier;
    drop(handle);
    id
}

/// Runs E0's operation `op` from the staging name `f` onto `t` (or deletes `f`); its success return.
fn p7_operation(op: &str, root: &Path, t: &Path, f: &Path) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileRenameInfoEx, MOVEFILE_REPLACE_EXISTING, MoveFileExW, OPEN_EXISTING,
        ReplaceFileW, SetFileInformationByHandle,
    };
    const REPLACE_IF_EXISTS: u32 = 0x1;
    const POSIX_SEMANTICS: u32 = 0x2;
    // SAFETY: each call gets NUL-terminated paths that outlive it; the rename buffer is 8-byte aligned and holds the
    // header and the name with its terminator.
    unsafe {
        match op {
            "movefileex-replace-existing" => {
                MoveFileExW(
                    p7_wide(f).as_ptr(),
                    p7_wide(t).as_ptr(),
                    MOVEFILE_REPLACE_EXISTING,
                ) != 0
            }
            "renameinfoex-replace-posix" => {
                let name: Vec<u16> = p7_wide(t).into_iter().take_while(|&u| u != 0).collect();
                let header = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
                let size = header + name.len() * 2 + 2;
                let mut buffer = vec![0u64; size.div_ceil(8)];
                let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
                (*info).Anonymous.Flags = REPLACE_IF_EXISTS | POSIX_SEMANTICS;
                (*info).RootDirectory = std::ptr::null_mut();
                (*info).FileNameLength = (name.len() * 2) as u32;
                std::ptr::copy_nonoverlapping(
                    name.as_ptr(),
                    (&raw mut (*info).FileName).cast::<u16>(),
                    name.len(),
                );
                let handle = CreateFileW(
                    p7_wide(f).as_ptr(),
                    DELETE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                );
                if handle == INVALID_HANDLE_VALUE {
                    return false;
                }
                let ok = SetFileInformationByHandle(
                    handle,
                    FileRenameInfoEx,
                    buffer.as_ptr().cast(),
                    size as u32,
                ) != 0;
                CloseHandle(handle);
                ok
            }
            "replacefile-no-backup"
            | "replacefile-backup-not-admitted"
            | "replacefile-backup-admitted" => {
                let backup = match op {
                    "replacefile-backup-not-admitted" => Some(p7_wide(&root.join("a.toy.bak"))),
                    "replacefile-backup-admitted" => Some(p7_wide(&root.join("a-backup.toy"))),
                    _ => None,
                };
                ReplaceFileW(
                    p7_wide(t).as_ptr(),
                    p7_wide(f).as_ptr(),
                    backup.as_ref().map_or(std::ptr::null(), |b| b.as_ptr()),
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                ) != 0
            }
            _ => std::fs::remove_file(f).is_ok(),
        }
    }
}

/// P7 (A1 §10; P7 expectations r3, SHA-256 a7fcc50e…f97b): each E0 operation through the real adapter under the held
/// AR construction. The loop is held at an armed `Waiting`; the case performs the whole operation including F's
/// creation, waits for its terminal record, checks that F is gone and releases. The five positives are A1+ (witness:
/// F's own-duty registration with F's ID; the observing attempt's debt-load snapshot with a valid map, no row for F's
/// ID, the live registration and parent; then no recovery, `AbsenceObserved { F, absent: true }`, `AbsenceCovered`
/// naming F before its `Written`, the held post-COMMIT snapshot, the canary unread and unchanged, zero reads at F, the
/// case's target assertions, EQ). ReplaceFileW without backup is the recovery control with its pre-registered
/// discriminator. Each case is reported separately.
#[test]
fn a1_p7_real_adapter_operations() {
    use crate::watch::revision15_tests::{CANARY, OLD_CANARY, OLD_CANARY_SYMBOL, recovery_route};
    let ops = [
        "movefileex-replace-existing",
        "renameinfoex-replace-posix",
        "replacefile-backup-not-admitted",
        "replacefile-backup-admitted",
        "create-write-delete",
        "replacefile-no-backup",
    ];
    let mut outcomes = vec![];
    for op in ops {
        let outcome = p7_case(op, CANARY, OLD_CANARY, OLD_CANARY_SYMBOL, recovery_route);
        outcomes.push(format!(
            "{op}: {}",
            outcome.as_ref().map_or_else(|e| e.clone(), |ok| ok.clone())
        ));
    }
    let report = outcomes.join("\n");
    println!("P7 outcomes\n{report}");
    assert!(
        outcomes.iter().all(|o| o.contains(": GREEN")),
        "P7:\n{report}"
    );
}

type Route = fn(&[WatchTrace]) -> Vec<&WatchTrace>;

/// One step after P7's release, as the no-backup discriminator reads it (P7 expectations r4 §2).
#[derive(Clone, Debug)]
enum P7Step {
    /// A native absorption matched to its tap: rel, action, file ID, parent ID, kind, and whether it was Lost.
    Record(
        String,
        Action,
        [u8; 16],
        [u8; 16],
        crate::store::native::Kind,
        bool,
    ),
    /// Any other absorption (name-only, or another registration of the adapter): its rels, and whether it was Lost.
    Other(Vec<String>, bool),
    LossMarked,
    /// A held `Registered { busy: false, fits }`; in its snapshot, the recovery marker and whether U has a debt row.
    Registered {
        fits: bool,
        recovery: Option<String>,
        u_row: bool,
    },
    /// A held `AttemptStarted`; in its one snapshot, U's own row (file ID, roles) and the `native_ids` count for T's
    /// ID; and the reads-counter length.
    Attempt {
        u_row: Option<(Vec<u8>, i64)>,
        t_mapped: i64,
        reads: usize,
    },
    /// An event on the recovery route.
    Recovery,
    /// `AbsenceObserving` for this identity.
    Observing(String),
}

/// What the no-backup discriminator decides on (P7 expectations r4 §2).
struct P7Evidence {
    steps: Vec<P7Step>,
    /// The first broken record correspondence, if any.
    broken: Option<String>,
    /// U's rel: the first Added tap at `a.toy~RF…`.
    u: Option<String>,
    /// The WATCH queue's (count, bytes) and the identities with `native_debt` rows, at the release hold.
    usage: (i64, i64),
    stored: Vec<String>,
    t_id: [u8; 16],
}

/// The reached branch of the no-backup discriminator, or `observer inconclusive:` with the reached phase.
fn p7_no_backup_branch(ev: &P7Evidence, gate: bool) -> Result<&'static str, String> {
    use crate::store::native::Kind;
    use crate::store::queue::{MAX_BYTES, MAX_PATHS};
    use std::collections::{BTreeMap, BTreeSet};
    let ident = crate::index::path_identity;
    if let Some(why) = &ev.broken {
        return Err(format!(
            "observer inconclusive: record correspondence broken ({why})"
        ));
    }
    let u = ev.u.as_deref().map(ident);
    let lossy = |s: &P7Step| {
        matches!(
            s,
            P7Step::Record(.., true) | P7Step::Other(_, true) | P7Step::LossMarked
        )
    };
    let mut reached = vec![];
    // Branch 1 (r4 §2, 1.1–1.6): the first collapse at registration, caused by U's two FileTarget tuples.
    if let Some(c) = ev
        .steps
        .iter()
        .position(|s| matches!(s, P7Step::Registered { fits: false, .. }))
    {
        let before = &ev.steps[..c];
        let (mut tuples, mut u_targets) = (BTreeMap::<String, BTreeSet<_>>::new(), BTreeSet::new());
        let mut paths = BTreeMap::<String, usize>::new();
        for step in before {
            match step {
                P7Step::Record(rel, action, id, parent, kind, lost) => {
                    paths.insert(ident(rel), rel.len());
                    let target = matches!(action, Action::Added | Action::RenamedNew);
                    // r4 1.3: the tuple is (file ID, parent ID, kind), over records of every kind.
                    if !lost && (target || *action == Action::Modified) {
                        tuples
                            .entry(ident(rel))
                            .or_default()
                            .insert((*id, *parent, *kind as u8));
                        if *kind == Kind::File && target && Some(ident(rel)) == u {
                            u_targets.insert(*id);
                        }
                    }
                }
                P7Step::Other(rels, _) => {
                    for rel in rels {
                        paths.insert(ident(rel), rel.len());
                    }
                }
                _ => {}
            }
        }
        let conflicting: Vec<&String> = tuples
            .iter()
            .filter(|(_, t)| t.len() > 1)
            .map(|(i, _)| i)
            .collect();
        let checks = [
            (
                "a loss or an attempt precedes the collapse",
                !before
                    .iter()
                    .any(|s| lossy(s) || matches!(s, P7Step::Attempt { .. })),
            ),
            (
                "U's FileTarget tuples with Z's and T's IDs were not both absorbed",
                u_targets.contains(&ev.t_id) && u_targets.iter().any(|id| *id != ev.t_id),
            ),
            (
                "U is not the only conflicting identity",
                u.is_some() && conflicting == [u.as_ref().unwrap()],
            ),
            (
                "an absorbed duty identity had a stored row at the release",
                !tuples.keys().any(|i| ev.stored.contains(i)),
            ),
            (
                "queue pressure is not excluded",
                ev.usage.0 + paths.len() as i64 <= MAX_PATHS as i64
                    && ev.usage.1 + paths.values().sum::<usize>() as i64 <= MAX_BYTES as i64,
            ),
            (
                "the collapse snapshot lacks recovery or keeps U's row",
                matches!(&ev.steps[c], P7Step::Registered { recovery, u_row: false, .. } if recovery.as_deref() == Some("true")),
            ),
        ];
        match checks.iter().find(|(_, ok)| !ok) {
            None => return Ok("branch 1 (collapse at registration)"),
            Some((why, _)) => reached.push(format!("branch 1: {why}")),
        }
    } else {
        reached.push("branch 1: no Registered { fits: false } after the release".into());
    }
    // Branch 2 (r4 §2): E2 defeat, only with the gate on.
    let duty = (Role::Content as i64) | (Role::FileTarget as i64);
    let loaded = ev.steps.iter().position(|s| {
        matches!(s, P7Step::Attempt { u_row: Some((id, roles)), t_mapped, .. }
            if *id == ev.t_id.to_vec() && roles & duty != 0 && *t_mapped >= 1)
    });
    match (gate, loaded) {
        (false, _) => reached.push("branch 2: the gate is off".into()),
        (true, None) => {
            reached.push("branch 2: no attempt loaded U's own row with T's ID and T mapped".into())
        }
        (true, Some(a)) => {
            let next = ev.steps[a + 1..]
                .iter()
                .position(|s| matches!(s, P7Step::Attempt { .. }))
                .map_or(ev.steps.len(), |n| a + 1 + n);
            let checks = [
                (
                    "a loss or a collapse precedes the attempt",
                    !ev.steps[..a]
                        .iter()
                        .any(|s| lossy(s) || matches!(s, P7Step::Registered { fits: false, .. })),
                ),
                (
                    "the attempt does not end in recovery",
                    ev.steps[a + 1..next]
                        .iter()
                        .any(|s| matches!(s, P7Step::Recovery)),
                ),
                (
                    "U was observed",
                    !ev.steps[a..]
                        .iter()
                        .any(|s| matches!(s, P7Step::Observing(i) if Some(i) == u.as_ref())),
                ),
            ];
            match checks.iter().find(|(_, ok)| !ok) {
                None => return Ok("branch 2 (E2 defeat)"),
                Some((why, _)) => reached.push(format!("branch 2: {why}")),
            }
        }
    }
    let first = |f: fn(&P7Step) -> bool| ev.steps.iter().find(|s| f(s)).cloned();
    Err(format!(
        "observer inconclusive: no discriminator branch witnessed ({}; first Lost {:?}; first LossMarked {}; first collapse {:?})",
        reached.join("; "),
        first(|s| matches!(s, P7Step::Record(.., true) | P7Step::Other(_, true))),
        ev.steps.iter().any(|s| matches!(s, P7Step::LossMarked)),
        first(|s| matches!(s, P7Step::Registered { fits: false, .. })),
    ))
}

/// The case verdict's common path (r4 §2(b)): the armed hold and the record correspondence are observer preconditions
/// of every case, checked before the control's branch or a positive's premises (the delete positive's included).
fn p7_case_verdict(
    hold: &Option<Result<(), String>>,
    ev: &P7Evidence,
    premises: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    match hold {
        None => return Err("observer inconclusive: the armed Waiting hold was not reached".into()),
        Some(Err(why)) => return Err(format!("observer inconclusive: {why}")),
        Some(Ok(())) => {}
    }
    if let Some(why) = &ev.broken {
        return Err(format!(
            "observer inconclusive: record correspondence broken ({why})"
        ));
    }
    premises()
}

/// Review 85-B1 self-check: a broken record correspondence makes a case inconclusive before its premises run, however
/// acceptable a positive's premises would be. The premises are opaque here, so this holds for every positive operation,
/// the delete positive included.
#[test]
fn a1_p7_case_verdict_checks_correspondence_first() {
    let evidence = |broken: Option<&str>| P7Evidence {
        steps: vec![],
        broken: broken.map(Into::into),
        u: None,
        usage: (0, 0),
        stored: vec![],
        t_id: [0; 16],
    };
    let held = Some(Ok(()));
    assert_eq!(
        p7_case_verdict(&held, &evidence(None), || Ok("GREEN".into())),
        Ok("GREEN".into()),
        "otherwise acceptable positive evidence is accepted"
    );
    for premises in [
        Ok("GREEN".to_string()),
        Err("observer inconclusive: own-duty witness not reached".to_string()),
    ] {
        let ran = std::cell::Cell::new(false);
        let verdict = p7_case_verdict(
            &held,
            &evidence(Some("absorbed path differs from its tap")),
            || {
                ran.set(true);
                premises.clone()
            },
        );
        assert_eq!(
            verdict,
            Err("observer inconclusive: record correspondence broken (absorbed path differs from its tap)".into()),
            "premises {premises:?}"
        );
        assert!(
            !ran.get(),
            "the premises ran before the correspondence check"
        );
    }
    assert_eq!(
        p7_case_verdict(&None, &evidence(Some("x")), || Ok("GREEN".into())),
        Err("observer inconclusive: the armed Waiting hold was not reached".into()),
        "the hold stays the first precondition"
    );
}

/// Evaluator self-check (P7 expectations r4 §2, rows D1–D9; D10–D11 for review 85 N1, the tuple's kind).
#[test]
fn a1_p7_no_backup_discriminator_rows() {
    use crate::store::native::Kind;
    const U: &str = "a.toy~RF1a2b.TMP";
    let (t, z, f, parent) = ([1u8; 16], [2u8; 16], [3u8; 16], [9u8; 16]);
    let rec = |rel: &str, action, id, lost| {
        P7Step::Record(rel.into(), action, id, parent, Kind::File, lost)
    };
    let evidence = |steps: Vec<P7Step>| P7Evidence {
        steps,
        broken: None,
        u: Some(U.into()),
        usage: (0, 0),
        stored: vec![],
        t_id: t,
    };
    let collapse = || P7Step::Registered {
        fits: false,
        recovery: Some("true".into()),
        u_row: false,
    };
    let conflict = |extra: Vec<P7Step>| {
        let mut steps = vec![
            rec(U, Action::Added, z, false),
            rec(U, Action::Removed, z, false),
            rec("a.toy", Action::RenamedOld, t, false),
            rec(U, Action::RenamedNew, t, false),
        ];
        steps.extend(extra);
        steps.extend([collapse(), P7Step::Recovery]);
        steps
    };
    let e2 = |u_row| {
        vec![
            P7Step::Attempt {
                u_row,
                t_mapped: 1,
                reads: 0,
            },
            P7Step::Recovery,
        ]
    };
    let mut d4 = evidence(conflict(vec![]));
    d4.usage = (4096, 0);
    let mut d6 = evidence(conflict(vec![]));
    d6.broken = Some("absorbed path differs from its tap".into());
    let duty = Some((t.to_vec(), Role::FileTarget as i64));
    // (row, evidence, gate, expected branch; None is inconclusive)
    let rows: Vec<(&str, P7Evidence, bool, Option<&str>)> = vec![
        (
            "D1 routing loss, then an empty successful registration",
            evidence(vec![
                rec("a.toy.tmp", Action::Added, f, true),
                P7Step::LossMarked,
                P7Step::Recovery,
                P7Step::Registered {
                    fits: true,
                    recovery: Some("true".into()),
                    u_row: false,
                },
            ]),
            false,
            None,
        ),
        (
            "D2 genuine conflict",
            evidence(conflict(vec![])),
            false,
            Some("branch 1"),
        ),
        (
            "D3 conflict after an earlier loss",
            evidence(conflict(vec![P7Step::LossMarked])),
            false,
            None,
        ),
        ("D4 pressure possible", d4, false, None),
        (
            "D5 a second conflicting identity",
            evidence(conflict(vec![
                rec("a.toy", Action::RenamedNew, f, false),
                rec("a.toy", Action::Added, z, false),
            ])),
            false,
            None,
        ),
        ("D6 broken correspondence", d6, false, None),
        (
            "D7 E2 shape, gate off",
            evidence(e2(duty.clone())),
            false,
            None,
        ),
        ("D8 E2, gate on", evidence(e2(duty)), true, Some("branch 2")),
        ("D9 E2, the wrong identity", evidence(e2(None)), true, None),
        (
            "D10 a second conflicting identity of another kind",
            evidence(conflict(vec![
                P7Step::Record(
                    "sub".into(),
                    Action::Added,
                    [5; 16],
                    parent,
                    Kind::Dir,
                    false,
                ),
                P7Step::Record(
                    "sub".into(),
                    Action::RenamedNew,
                    [6; 16],
                    parent,
                    Kind::Dir,
                    false,
                ),
            ])),
            false,
            None,
        ),
        (
            "D11 a second identity whose tuples differ only in kind",
            evidence(conflict(vec![
                P7Step::Record(
                    "b.toy".into(),
                    Action::Modified,
                    f,
                    parent,
                    Kind::File,
                    false,
                ),
                P7Step::Record(
                    "b.toy".into(),
                    Action::Modified,
                    f,
                    parent,
                    Kind::Unknown,
                    false,
                ),
            ])),
            false,
            None,
        ),
    ];
    for (row, ev, gate, expected) in rows {
        let result = p7_no_backup_branch(&ev, gate);
        assert_eq!(
            result.as_ref().ok().map(|b| &b[..8]),
            expected,
            "{row}: {result:?}"
        );
        if let Err(why) = &result {
            assert!(why.starts_with("observer inconclusive:"), "{row}: {why}");
        }
    }
}

fn p7_case(
    op: &str,
    canary: &str,
    old_canary: &str,
    canary_symbol: &str,
    recovery_route: Route,
) -> Result<String, String> {
    let control = op == "replacefile-no-backup";
    let delete = op == "create-write-delete";
    let (base, root, data) = fixture(&format!("a1-p7-{op}"));
    std::fs::write(root.path().join(canary), old_canary).unwrap();
    if op == "replacefile-backup-not-admitted" {
        // Review 90 (90-B1): the backup is genuinely excluded, by a local rule in place before the session starts.
        std::fs::write(root.path().join(".gitignore"), "/a.toy.bak\n").unwrap();
        let admission = crate::discover::Rules::new(&root).admit("a.toy.bak");
        if admission != crate::discover::Admission::Ignored {
            return Err(format!(
                "fixture precondition: a.toy.bak is not excluded ({admission:?})"
            ));
        }
    }
    for counter in [&P7_EMITTED, &P7_COLLECTED] {
        counter.store(0, Ordering::SeqCst);
    }
    P7_HELD_AT.store(usize::MAX, Ordering::SeqCst);
    P7_ARMED.store(false, Ordering::SeqCst);
    let session = Session::start(&root, &data, Hooks::default(), recording, p7_held, false);
    ready_and_idle(&session);
    let (t, f) = (root.path().join("a.toy"), root.path().join("a.toy.tmp"));
    let root_id = p7_id(root.path());
    let volume = file_id_info(&open_for_identity(root.path()).unwrap())
        .unwrap()
        .VolumeSerialNumber
        .to_le_bytes()
        .to_vec();
    let t_id = p7_id(&t);
    TAPS.lock()
        .unwrap()
        .push((root.path().to_path_buf(), Vec::new()));
    let mark = session.counters.reads.lock().unwrap().len();
    let mut reader = Reader::open(&data).unwrap();
    let mut f_id = [0u8; 16];
    let mut hold: Option<Result<(), String>> = None;
    let mut released_taps: Vec<(Action, PathBuf)> = vec![];
    let (mut own, mut load, mut covered) = (None, None, None);
    let mut written_after_cover = None;
    // P7 expectations r4 §2: the steps after the release, built in collection order.
    let steps = std::cell::RefCell::new(Vec::<P7Step>::new());
    let snapshot = std::cell::RefCell::new(None::<P7Step>);
    let (release_next, released) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
    let (natives, broken) = (
        std::cell::Cell::new(0usize),
        std::cell::RefCell::new(None::<String>),
    );
    let (mut usage, mut stored) = ((0i64, 0i64), Vec::<String>::new());
    // The root's own registration (any generation); the adapter also registers the root's ancestors.
    let root_volume: [u8; 8] = volume.clone().try_into().unwrap();
    let root_reg = std::cell::Cell::new(None::<crate::store::native::Registration>);
    let rel_of = |path: &Path| {
        path.strip_prefix(root.path())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.to_string_lossy().into_owned())
    };
    let u_rel = |taps: &[(Action, PathBuf)]| {
        taps.iter()
            .find(|(action, p)| {
                *action == Action::Added && p.to_string_lossy().contains("a.toy~RF")
            })
            .map(|(_, p)| rel_of(p))
    };
    let f_rel = "a.toy.tmp";
    let last = if delete { f.clone() } else { t.clone() };
    let saw_last = std::cell::Cell::new(false);
    P7_ARMED.store(true, Ordering::SeqCst);
    let seen = session.until(
        Duration::from_secs(30),
        op,
        |event| {
            if matches!(event, WatchTrace::Absorbed { paths, .. } if paths.contains(&last)) {
                saw_last.set(true);
            }
            if release_next.get() {
                // The armed Waiting hold just passed: what follows is after the release.
                if matches!(event, WatchTrace::Waiting { .. }) {
                    release_next.set(false);
                    released.set(true);
                }
            } else if released.get() {
                let mut steps = steps.borrow_mut();
                match event {
                    WatchTrace::Absorbed {
                        paths,
                        native: Some(registration),
                        outcome,
                    } if registration.volume == root_volume && registration.root_id == root_id => {
                        // r4 §2(b): one batch per record, FIFO, so the k-th absorption under the root's registration
                        // is the k-th tap below the root (a record of the root itself comes from its parent's).
                        let k = natives.get();
                        natives.set(k + 1);
                        if root_reg.get().is_none() {
                            root_reg.set(Some(*registration));
                        }
                        let tap = TAPS
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|(under, _)| under == root.path())
                            .flat_map(|(_, seen)| seen.iter().filter(|tap| tap.path != root.path()).nth(k).map(|tap| (tap.path.clone(), tap.action, tap.file_id, tap.parent_id, tap.attributes)))
                            .next();
                        match tap {
                            Some((path, action, id, parent, attributes))
                                if Some(*registration) == root_reg.get() && *paths == [path.clone()] =>
                            {
                                let kind = match attributes {
                                    0 => crate::store::native::Kind::Unknown,
                                    a if a & FILE_ATTRIBUTE_DIRECTORY != 0 => crate::store::native::Kind::Dir,
                                    _ => crate::store::native::Kind::File,
                                };
                                steps.push(P7Step::Record(
                                    rel_of(&path),
                                    action,
                                    file_id_bytes(id),
                                    file_id_bytes(parent),
                                    kind,
                                    *outcome == trace::Absorbed::Lost,
                                ));
                            }
                            other => {
                                broken.borrow_mut().get_or_insert(format!(
                                    "native absorption {k} {paths:?} under {registration:?} against tap {other:?}"
                                ));
                            }
                        }
                    }
                    WatchTrace::Absorbed { paths, outcome, .. } => steps.push(P7Step::Other(
                        paths.iter().map(|p| rel_of(p)).collect(),
                        *outcome == trace::Absorbed::Lost,
                    )),
                    WatchTrace::LossMarked { .. } => steps.push(P7Step::LossMarked),
                    WatchTrace::Registered { busy: false, .. } | WatchTrace::AttemptStarted { .. } => {
                        if let Some(step) = snapshot.borrow_mut().take() {
                            steps.push(step);
                        }
                    }
                    WatchTrace::AbsenceObserving { identity } => {
                        steps.push(P7Step::Observing(identity.clone()))
                    }
                    _ => {}
                }
                if crate::watch::revision15_tests::full_route(event) {
                    steps.push(P7Step::Recovery);
                }
            }
            saw_last.get() && crate::watch::revision15_tests::idle(event)
        },
        &mut |event| match event {
            WatchTrace::Waiting { .. } => {
                std::fs::write(&f, "def b\n").unwrap();
                f_id = p7_id(&f);
                let ok = p7_operation(op, root.path(), &t, &f);
                let error = if ok {
                    String::new()
                } else {
                    std::io::Error::last_os_error().to_string()
                };
                let terminal = |tap: &Tap| {
                    file_id_bytes(tap.file_id) == f_id
                        && if delete {
                            tap.path == f && tap.action == Action::Removed
                        } else {
                            tap.path == t
                        }
                };
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut complete = false;
                while ok && !complete && Instant::now() < deadline {
                    complete = TAPS
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|(under, seen)| under == root.path() && seen.iter().any(terminal));
                    std::thread::sleep(Duration::from_millis(20));
                }
                released_taps = TAPS
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(under, _)| under == root.path())
                    .flat_map(|(_, seen)| seen.iter().map(|tap| (tap.action, tap.path.clone())))
                    .collect();
                hold = Some(if !ok {
                    Err(format!("the operation failed: {error}"))
                } else if !complete {
                    Err("the terminal record did not arrive before the release".into())
                } else if f.exists() {
                    Err("F still exists at the release".into())
                } else {
                    Ok(())
                });
                // r4 §2(a): the WATCH queue usage and the stored debt identities at the release.
                (usage, stored) = reader
                    .read(|conn| {
                        let usage = conn.query_row(
                            "SELECT count(*), coalesce(sum(length(CAST(path AS BLOB))), 0) FROM queue
                             WHERE origins & ?1 != 0",
                            [crate::store::queue::WATCH],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        let mut stored = conn.prepare("SELECT identity FROM native_debt")?;
                        let stored = stored
                            .query_map([], |r| r.get(0))?
                            .collect::<rusqlite::Result<Vec<String>>>()?;
                        Ok((usage, stored))
                    })
                    .unwrap()
                    .value;
                release_next.set(true);
            }
            WatchTrace::Registered { fits, .. } if hold.is_some() => {
                if *fits
                    && own.is_none()
                    && let Some(row) = p7_debt(&mut reader, f_rel)
                {
                    let duty = (Role::Content as i64) | (Role::FileTarget as i64);
                    if row.5 & duty != 0 && row.3 == f_id.to_vec() {
                        own = Some(row);
                    }
                }
                // r4 §2(c): recovery and U's row in the registration's committed snapshot.
                let u = u_rel(&released_taps);
                let (recovery, u_row) = reader
                    .read(|conn| {
                        let recovery =
                            crate::watch::revision15_tests::meta(conn, "watch_recovery_pending")?;
                        let u_row = match &u {
                            Some(u) => conn.query_row(
                                "SELECT count(*) FROM native_debt WHERE identity = ?1",
                                [crate::index::path_identity(u)],
                                |r| r.get::<_, i64>(0),
                            )? > 0,
                            None => false,
                        };
                        Ok((recovery, u_row))
                    })
                    .unwrap()
                    .value;
                *snapshot.borrow_mut() = Some(P7Step::Registered {
                    fits: *fits,
                    recovery,
                    u_row,
                });
            }
            WatchTrace::AttemptStarted { .. } if hold.is_some() => {
                if own.is_some() && load.is_none() {
                    load = Some((
                        p7_meta(&mut reader, "native_map_valid"),
                        p7_native_rows(&mut reader, f_id),
                    ));
                }
                // r4 §2(d): U's own row and T's mapping in one read transaction; r4 §3: the reads cut.
                let u = u_rel(&released_taps);
                let (u_row, t_mapped) = reader
                    .read(|conn| {
                        use rusqlite::OptionalExtension;
                        let u_row = match &u {
                            Some(u) => conn
                                .query_row(
                                    "SELECT file_id, roles FROM native_debt WHERE identity = ?1",
                                    [crate::index::path_identity(u)],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?,
                            None => None,
                        };
                        let t_mapped = conn.query_row(
                            "SELECT count(*) FROM native_ids WHERE file_id = ?1",
                            [t_id.to_vec()],
                            |r| r.get::<_, i64>(0),
                        )?;
                        Ok((u_row, t_mapped))
                    })
                    .unwrap()
                    .value;
                *snapshot.borrow_mut() = Some(P7Step::Attempt {
                    u_row,
                    t_mapped,
                    reads: session.counters.reads.lock().unwrap().len(),
                });
            }
            WatchTrace::AbsenceCovered { identities } if covered.is_none() => {
                let facts = reader
                    .read(|conn| {
                        Ok(conn.query_row(
                            "SELECT count(*) FROM files WHERE path = ?1",
                            [f_rel],
                            |r| r.get::<_, i64>(0),
                        )?)
                    })
                    .unwrap()
                    .value;
                covered = Some((identities.clone(), p7_debt(&mut reader, f_rel), facts));
                written_after_cover = Some(false);
            }
            _ => {}
        },
    );
    let all_reads = session.counters.reads.lock().unwrap().clone();
    let reads = all_reads[mark..].to_vec();
    let ev = P7Evidence {
        steps: steps.into_inner(),
        broken: broken.into_inner(),
        u: u_rel(&released_taps),
        usage,
        stored,
        t_id,
    };
    let dump = Reader::open(&data)
        .unwrap()
        .read(store::dump)
        .unwrap()
        .value;
    drop(reader);
    TAPS.lock()
        .unwrap()
        .retain(|(under, _)| under != root.path());
    session.finish().unwrap();
    let f_identity = crate::index::path_identity(f_rel);
    let cover_at = seen.iter().position(|e| matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&f_identity)));
    if let Some(at) = cover_at {
        written_after_cover = Some(
            seen[at..]
                .iter()
                .any(|e| matches!(e, WatchTrace::Written { .. })),
        );
    }
    let full = crate::watch::revision15_tests::full_dump(root.path(), &base.join("full"), Toy);
    let report = format!(
        "P7 {op}\nhold {hold:?}\ntaps before release {released_taps:?}\nT {t_id:02x?}\nF {f_id:02x?}\nroot {root_id:02x?}\nown {own:?}\nload {load:?}\ncovered {covered:?}\nrelease usage {:?} stored {:?} U {:?}\nsteps {:?}\nbroken {:?}\n{seen:?}\nreads {reads:?}\n{dump}",
        ev.usage, ev.stored, ev.u, ev.steps, ev.broken
    );
    evidence(&base, &report);
    let verdict = p7_case_verdict(&hold, &ev, || {
        if control {
            let branch = p7_no_backup_branch(&ev, crate::index::absence::VERIFIED_ABSENCE_ACTIVE)?;
            if dump != full {
                return Err(format!("RED: not equal to a full build ({branch})"));
            }
            return Ok(format!("GREEN, {branch}"));
        }
        let Some((reg_volume, reg_root, generation, _, parent, _)) = &own else {
            return Err("observer inconclusive: own-duty witness not reached".into());
        };
        if *reg_volume != volume
            || *reg_root != root_id.to_vec()
            || Some(*generation as u64) != root_reg.get().map(|r| r.generation)
            || *parent != root_id.to_vec()
        {
            return Err(
                "observer inconclusive: the own duty is not under the live registration and parent"
                    .into(),
            );
        }
        match &load {
            Some((Some(valid), 0)) if valid == "true" => {}
            other => {
                return Err(format!(
                    "observer inconclusive: debt-load snapshot precondition {other:?}"
                ));
            }
        }
        if !recovery_route(&seen).is_empty() {
            return Err("RED: recovery_route is not empty".into());
        }
        if !seen.iter().any(|e| matches!(e, WatchTrace::AbsenceObserved { identity, absent: true } if *identity == f_identity)) {
            return Err("RED: no AbsenceObserved { F, absent: true }".into());
        }
        if written_after_cover != Some(true) {
            return Err("RED: no AbsenceCovered naming F before its Written".into());
        }
        let duty = (Role::Content as i64) | (Role::FileTarget as i64);
        if !covered.as_ref().is_some_and(|(ids, row, facts)| {
            ids.contains(&f_identity) && row.as_ref().is_none_or(|r| r.5 & duty == 0) && *facts == 0
        }) {
            return Err(
                "RED: no held post-COMMIT snapshot with F covered and no spelling of F".into(),
            );
        }
        if !dump.contains(canary_symbol) || reads.iter().any(|(rel, _, _)| rel == canary) {
            return Err("RED: the canary was read or changed".into());
        }
        if reads.iter().any(|(rel, _, _)| rel == f_rel) {
            return Err("RED: a content read at F".into());
        }
        // r4 §3 (T1–T3): native verified reads of a.toy, partitioned at the held AttemptStarted cuts; each reading
        // attempt reads it once, after its own absorbed a.toy duty record with F's ID.
        let a_read = |(rel, label, verified): &(String, &str, bool)| {
            rel == "a.toy" && *label == "native" && *verified
        };
        let a_reads = reads.iter().filter(|r| a_read(r)).count();
        let (mut cuts, mut duty_since) = (vec![], false);
        for step in &ev.steps {
            match step {
                P7Step::Record(
                    rel,
                    Action::Added | Action::RenamedNew | Action::Modified,
                    id,
                    _,
                    crate::store::native::Kind::File,
                    false,
                ) if rel == "a.toy" && *id == f_id => duty_since = true,
                P7Step::Attempt { reads, .. } => {
                    cuts.push((*reads, duty_since));
                    duty_since = false;
                }
                _ => {}
            }
        }
        let unattributed = all_reads[mark..cuts.first().map_or(all_reads.len(), |c| c.0)]
            .iter()
            .filter(|r| a_read(r))
            .count();
        let per_attempt: Vec<(usize, bool)> = (0..cuts.len())
            .map(|i| {
                let end = cuts.get(i + 1).map_or(all_reads.len(), |c| c.0);
                let n = all_reads[cuts[i].0..end]
                    .iter()
                    .filter(|r| a_read(r))
                    .count();
                (n, cuts[i].1)
            })
            .collect();
        let target_ok = if delete {
            !reads.iter().any(|(rel, _, _)| rel == "a.toy")
                && dump.contains("symbol\t\"a.toy\"\t\"toy_def\"\t\"a\"")
        } else {
            a_reads >= 1
                && unattributed == 0
                && per_attempt
                    .iter()
                    .all(|&(n, duty)| n <= 1 && (n == 0 || duty))
                && dump.contains("symbol\t\"a.toy\"\t\"toy_def\"\t\"b\"")
        };
        let backup_ok = match op {
            "replacefile-backup-not-admitted" => !dump.contains("\"a.toy.bak\""),
            "replacefile-backup-admitted" => {
                dump.contains("symbol\t\"a-backup.toy\"\t\"toy_def\"\t\"a\"")
            }
            _ => true,
        };
        if !target_ok || !backup_ok {
            return Err(format!(
                "RED: target assertions (target {target_ok}, backup {backup_ok}, native reads of a.toy {a_reads}, before the first attempt {unattributed}, per attempt (reads, own duty) {per_attempt:?})"
            ));
        }
        if dump != full {
            return Err("RED: not equal to a full build".into());
        }
        Ok("GREEN".into())
    });
    // Review 90 (90-B1): equality with the same-tree full build is compared and reported whatever the verdict.
    let equal = dump == full;
    let verdict = verdict.map_err(|why| format!("{why} (equal to a full build: {equal})"));
    match &verdict {
        Ok(_) => crate::store::retire_test_dir(&base),
        Err(why) => eprintln!("{op}: {why}\n{report}"),
    }
    verdict
}
