//! A1 H-tests (stage-4 A1 plan r2, S4): the parser's injections (N5), the name rule (N24), the scan's buffers and
//! budget (K7-static), the O1b parent guard (N25b), plain observations and the HRO smoke. Each negative asserts its
//! typed reason, so a stub that reports none cannot pass it.

use super::*;
use crate::confine::Root;
use crate::test_fixtures::temp_fixture;
use std::mem::offset_of;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::FILE_ID_BOTH_DIR_INFO;

const HEADER: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// One record: header fields as given, the name after the header; `next` 0 marks the buffer's last record.
fn record(next: u32, name_len: u32, name: &[u16], short_len: i8, short: &[u16]) -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER];
    bytes[..4].copy_from_slice(&next.to_le_bytes());
    let at = offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
    bytes[at..at + 4].copy_from_slice(&name_len.to_le_bytes());
    bytes[offset_of!(FILE_ID_BOTH_DIR_INFO, ShortNameLength)] = short_len as u8;
    let at = offset_of!(FILE_ID_BOTH_DIR_INFO, ShortName);
    for (i, unit) in short.iter().enumerate() {
        bytes[at + 2 * i..at + 2 * i + 2].copy_from_slice(&unit.to_le_bytes());
    }
    for unit in name {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// A well-formed buffer holding `names`, each record padded to 8 bytes; the last one terminal.
fn buffer(names: &[&str]) -> Vec<u8> {
    let mut out = vec![];
    for (i, name) in names.iter().enumerate() {
        let name = units(name);
        let size = (HEADER + 2 * name.len()).div_ceil(8) * 8;
        let next = if i + 1 == names.len() { 0 } else { size as u32 };
        let mut rec = record(next, 2 * name.len() as u32, &name, 0, &[]);
        rec.resize(size, 0);
        out.extend(rec);
    }
    out
}

fn parse(bytes: &[u8]) -> Result<usize, Reason> {
    parse_entries(bytes, bytes.len(), &mut |_, _| Ok(()))
}

fn budget() -> ScanBudget {
    ScanBudget {
        entries: B_SCAN,
        payload: crate::watch::budget::Payload::default(),
    }
}

/// Scans `buffers` in order, then reports `end`.
fn scan_buffers(
    buffers: &[Vec<u8>],
    end: u32,
    leaves: &[&str],
    budget: &mut ScanBudget,
) -> Result<usize, Reason> {
    let mut at = 0;
    let mut next = |out: &mut [u64], _restart: bool| {
        let Some(bytes) = buffers.get(at) else {
            return Err(end);
        };
        at += 1;
        for (i, chunk) in bytes.chunks(8).enumerate() {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            out[i] = u64::from_le_bytes(word);
        }
        Ok(bytes.len())
    };
    let leaves: Vec<String> = leaves
        .iter()
        .map(|l| crate::index::path_identity(l))
        .collect();
    scan(&mut next, &leaves, budget, &mut || false)
}

#[test]
fn a1_parser_accepts_a_valid_terminal_buffer() {
    assert_eq!(parse(&buffer(&["one.toy", "two.toy", "three.toy"])), Ok(3));
}

#[test]
fn a1_parser_refuses_a_header_that_does_not_fit() {
    let bytes = buffer(&["one.toy"]);
    assert_eq!(
        parse_entries(&bytes, HEADER - 1, &mut |_, _| Ok(())),
        Err(Reason::HeaderOverrun)
    );
}

#[test]
fn a1_parser_refuses_an_unaligned_next_offset() {
    let mut bytes = buffer(&["one.toy", "two.toy"]);
    let first = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    bytes[..4].copy_from_slice(&(first - 4).to_le_bytes());
    assert_eq!(parse(&bytes), Err(Reason::Unaligned));
}

#[test]
fn a1_parser_refuses_a_next_offset_short_of_its_record() {
    let mut bytes = buffer(&["one.toy", "two.toy"]);
    bytes[..4].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(parse(&bytes), Err(Reason::ZeroProgress));
}

#[test]
fn a1_parser_refuses_a_next_record_out_of_bounds() {
    let mut bytes = buffer(&["one.toy", "two.toy"]);
    let len = bytes.len() as u32;
    bytes[..4].copy_from_slice(&(len.div_ceil(8) * 8).to_le_bytes());
    assert_eq!(parse(&bytes), Err(Reason::OutOfBounds));
}

#[test]
fn a1_parser_refuses_odd_or_overlong_names() {
    let name = units("one.toy");
    let odd = record(0, 2 * name.len() as u32 - 1, &name, 0, &[]);
    assert_eq!(parse(&odd), Err(Reason::NameLength));
    let long = record(0, 2 * name.len() as u32 + 2, &name, 0, &[]);
    assert_eq!(parse(&long), Err(Reason::NameLength));
    // A nonterminal record's name must end before the next record.
    let mut bytes = buffer(&["one.toy", "two.toy"]);
    let at = offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
    let next = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    bytes[at..at + 4].copy_from_slice(&(next - HEADER as u32 + 2).to_le_bytes());
    assert_eq!(parse(&bytes), Err(Reason::NameLength));
}

#[test]
fn a1_parser_refuses_bad_short_name_lengths() {
    let name = units("one.toy");
    for short_len in [-2i8, 25, 3] {
        let bytes = record(0, 2 * name.len() as u32, &name, short_len, &[]);
        assert_eq!(parse(&bytes), Err(Reason::ShortNameLength), "{short_len}");
    }
}

#[test]
fn a1_scan_completes_only_at_no_more_files() {
    assert_eq!(
        scan_buffers(
            &[buffer(&["one.toy"])],
            ERROR_NO_MORE_FILES,
            &["gone.toy"],
            &mut budget()
        ),
        Ok(1)
    );
    assert_eq!(
        scan_buffers(
            &[buffer(&["one.toy"])],
            ERROR_MORE_DATA,
            &["gone.toy"],
            &mut budget()
        ),
        Err(Reason::MoreData)
    );
    assert_eq!(
        scan_buffers(&[buffer(&["one.toy"])], 5, &["gone.toy"], &mut budget()),
        Err(Reason::Enumeration(5))
    );
}

#[test]
fn a1_scan_refuses_ill_formed_and_matching_names() {
    let mut bytes = record(0, 4, &[0xd800, u16::from(b'a')], 0, &[]);
    bytes.resize(bytes.len().div_ceil(8) * 8, 0);
    assert_eq!(
        scan_buffers(&[bytes], ERROR_NO_MORE_FILES, &["gone.toy"], &mut budget()),
        Err(Reason::IllFormedName)
    );
    assert_eq!(
        scan_buffers(
            &[buffer(&["one.toy", "GONE.toy"])],
            ERROR_NO_MORE_FILES,
            &["gone.toy"],
            &mut budget()
        ),
        Err(Reason::NameMatch)
    );
    // A short name is compared too.
    let name = units("long-name-here.toy");
    let short = units("GONE.TOY");
    let mut bytes = record(
        0,
        2 * name.len() as u32,
        &name,
        2 * short.len() as i8,
        &short,
    );
    bytes.resize(bytes.len().div_ceil(8) * 8, 0);
    assert_eq!(
        scan_buffers(&[bytes], ERROR_NO_MORE_FILES, &["gone.toy"], &mut budget()),
        Err(Reason::NameMatch)
    );
}

/// K7-static: at least three buffers each counted, the scan complete at ERROR_NO_MORE_FILES; its twin over the budget
/// stops with the budget reason.
#[test]
fn a1_scan_counts_buffers_and_keeps_its_budget() {
    let names: Vec<String> = (0..400).map(|i| format!("e-{i:04}-k7.toy")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let one = buffer(&refs);
    assert!(one.len() <= BUFFER_WORDS * 8);
    let buffers = vec![one.clone(), one.clone(), one.clone()];
    assert_eq!(
        scan_buffers(&buffers, ERROR_NO_MORE_FILES, &["gone.toy"], &mut budget()),
        Ok(1200)
    );
    let mut small = ScanBudget {
        entries: 1199,
        ..budget()
    };
    assert_eq!(
        scan_buffers(&buffers, ERROR_NO_MORE_FILES, &["gone.toy"], &mut small),
        Err(Reason::Budget)
    );
}

#[test]
fn a1_leaf_name_rule() {
    for bad in [":", "a:b", "a\\b", "a/b", ".", "..", ""] {
        assert_eq!(leaf_name(bad), Err(Reason::LeafName), "{bad:?}");
    }
    assert_eq!(leaf_name("gone-longname.toy"), Ok(()));
}

fn ids(path: &Path) -> (crate::store::native::NativeId, [u8; 16]) {
    let info = crate::watch::file_id_info(&crate::watch::open_for_identity(path).unwrap()).unwrap();
    (
        crate::store::native::NativeId {
            volume: info.VolumeSerialNumber.to_le_bytes(),
            file_id: info.FileId.Identifier,
        },
        info.FileId.Identifier,
    )
}

/// A root with directories `q1` and `q2`; the duty names `q1/<leaf>` with q1 as its parent.
fn duty_fixture(name: &str, leaf: &str, spellings: &[&str]) -> (std::path::PathBuf, Root, Duty) {
    let base = temp_fixture(name);
    let root = base.join("root");
    std::fs::create_dir_all(root.join("q1")).unwrap();
    std::fs::create_dir_all(root.join("q2")).unwrap();
    let (root_id, root_file) = ids(&root);
    let (_, q1) = ids(&root.join("q1"));
    let path = format!("q1/{leaf}");
    let duty = Duty {
        registration: crate::store::native::Registration {
            volume: root_id.volume,
            root_id: root_file,
            generation: 0,
        },
        identity: crate::index::path_identity(&path),
        path,
        spellings: spellings.iter().map(|s| s.to_string()).collect(),
        id: crate::store::native::NativeId {
            volume: root_id.volume,
            file_id: [0x5a; 16],
        },
        parent_id: q1,
    };
    (base, Root::new(&root).unwrap(), duty)
}

#[test]
fn a1_observe_finds_a_gone_leaf_absent() {
    let (base, root, duty) = duty_fixture("a1-observe-absent", "gone-longname.toy", &[]);
    assert_eq!(
        observe(&root, &duty, &mut budget(), &mut || false),
        Observation::Absent
    );
    crate::store::retire_test_dir(&base);
}

#[test]
fn a1_observe_refuses_a_present_leaf() {
    let (base, root, duty) = duty_fixture("a1-observe-present", "here-longname.toy", &[]);
    std::fs::write(root.path().join("q1").join("here-longname.toy"), "def a\n").unwrap();
    assert_eq!(
        observe(&root, &duty, &mut budget(), &mut || false),
        Observation::NotAbsent(Some(Reason::LeafFound))
    );
    crate::store::retire_test_dir(&base);
}

/// N25b's unit guard: a committed spelling whose parent resolves to another directory is never retired by this
/// observation.
#[test]
fn a1_o1b_refuses_a_spelling_under_another_directory() {
    let (base, root, duty) = duty_fixture(
        "a1-o1b-mismatch",
        "leaf-longname.toy",
        &["q2/leaf-longname.toy"],
    );
    assert_eq!(
        observe(&root, &duty, &mut budget(), &mut || false),
        Observation::NotAbsent(Some(Reason::ParentMismatch))
    );
    crate::store::retire_test_dir(&base);
}

#[test]
fn a1_hro_smoke() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = temp_fixture("a1-hro-smoke");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("here-longname.toy"), "def a\n").unwrap();
    // FILE_FLAG_BACKUP_SEMANTICS opens the directory.
    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x0200_0000)
        .open(&base)
        .unwrap();
    assert!(hro(&dir, &units("here-longname.toy")).is_ok());
    assert_eq!(
        hro(&dir, &units("gone-longname.toy")).err(),
        Some(0xC000_0034_u32 as i32)
    );
    drop(dir);
    crate::store::retire_test_dir(&base);
}

/// Review 82-B2: one attempt's observations share B_SCAN across its named phase and the sweep it is promoted to. The
/// named phase observes I in a parent of more than half of B_SCAN entries; the promotion discards that phase's
/// attempt, and the sweep observes the still-owed I again in the same parent. Both scans together exceed B_SCAN, so the
/// second must stop with the budget reason and commit no absence. (With the switch off no run site observes, so the two
/// phases are driven directly, each on a fresh `Attempt` as `update_with` and `sweep_with` build them.)
#[test]
fn a1_scan_budget_spans_the_named_to_sweep_promotion() {
    use crate::index::{Attempt, Indexer};
    use crate::store::native::{Debt, Kind, Role};
    let base = temp_fixture("a1-budget-promotion");
    let (root_path, data) = (base.join("root"), base.join("data"));
    let parent = root_path.join("promotion-longdir");
    std::fs::create_dir_all(&parent).unwrap();
    let entries = B_SCAN / 2 + 1;
    for i in 0..entries {
        std::fs::File::create(parent.join(format!("e-{i:05}-promotion.toy"))).unwrap();
    }
    let (root_id, root_file) = ids(&root_path);
    let (_, q) = ids(&parent);
    let path = "promotion-longdir/gone-longname.toy".to_string();
    let identity = crate::index::path_identity(&path);
    let registration = crate::store::native::Registration {
        volume: root_id.volume,
        root_id: root_file,
        generation: 1,
    };
    let debt = Debt {
        id: crate::store::native::NativeId {
            volume: root_id.volume,
            file_id: [0x5a; 16],
        },
        parent_id: q,
        kind: Kind::File,
        roles: Role::Content as u8,
    };
    let writer = crate::store::Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(Root::new(&root_path).unwrap(), writer, crate::toy::Toy);
    ix.live = Some(registration);
    let sink = std::sync::Arc::new(std::sync::Mutex::new(Observations::new()));
    record_observations(sink.clone());
    let phase = |ix: &mut Indexer<crate::toy::Toy>, trigger: Trigger| {
        let mut attempt = Attempt::default();
        attempt.debt.insert(identity.clone(), debt);
        attempt
            .inputs
            .registrations
            .insert(identity.clone(), registration);
        attempt.inputs.map_valid = Some("true".into());
        attempt.inputs.rows.insert(identity.clone(), 0);
        let result = ix.observe_absence(
            &mut attempt,
            &[(identity.clone(), path.clone(), trigger)],
            crate::watch::budget::Payload::default(),
            None,
        );
        (result, attempt.absent)
    };
    let (named, named_absent) = phase(&mut ix, Trigger::ReadMissing);
    let (swept, swept_absent) = phase(&mut ix, Trigger::NotDiscovered);
    let observed = sink.lock().unwrap().clone();
    println!(
        "entries {entries}; named {named:?} {named_absent:?}; swept {swept:?} {swept_absent:?}; observed {observed:?}"
    );
    assert_eq!(observed.len(), 2, "both phases observed I");
    assert_eq!(
        observed[0].1,
        Observation::Absent,
        "fixture: the named phase's scan fits B_SCAN"
    );
    assert_eq!(
        observed[1].1,
        Observation::NotAbsent(Some(Reason::Budget)),
        "the promoted sweep's scan exceeds the attempt's B_SCAN"
    );
    assert!(
        matches!(swept, Err(crate::store::StoreError::WatchUnverified)),
        "an over-budget observation is full recovery"
    );
    assert!(
        swept_absent.is_empty(),
        "no absence from an over-budget scan"
    );
    drop(ix);
    crate::store::retire_test_dir(&base);
}

/// Review 85-B2 (A1 O6): the scan's buffer, decode and fold copies are charged to the attempt's existing probe-buffer
/// reservation before allocation. With that reservation depleted the scan cannot reserve its buffer, so the duty is not
/// Absent and the attempt is full recovery; the same duty under an empty reservation is Absent.
#[test]
fn a1_o6_scan_charges_the_attempt_reservation() {
    use crate::index::{Attempt, Indexer};
    use crate::store::native::{Debt, Kind, Role};
    use crate::watch::budget::Payload;
    let base = temp_fixture("a1-o6-reservation");
    let (root_path, data) = (base.join("root"), base.join("data"));
    let parent = root_path.join("reserved-longdir");
    std::fs::create_dir_all(&parent).unwrap();
    let (root_id, root_file) = ids(&root_path);
    let (_, q) = ids(&parent);
    let path = "reserved-longdir/gone-longname.toy".to_string();
    let identity = crate::index::path_identity(&path);
    let registration = crate::store::native::Registration {
        volume: root_id.volume,
        root_id: root_file,
        generation: 1,
    };
    let debt = Debt {
        id: crate::store::native::NativeId {
            volume: root_id.volume,
            file_id: [0x5a; 16],
        },
        parent_id: q,
        kind: Kind::File,
        roles: Role::Content as u8,
    };
    let writer = crate::store::Writer::open(&data).unwrap().unwrap();
    let mut ix = Indexer::new(Root::new(&root_path).unwrap(), writer, crate::toy::Toy);
    ix.live = Some(registration);
    let sink = std::sync::Arc::new(std::sync::Mutex::new(Observations::new()));
    record_observations(sink.clone());
    let observe = |ix: &mut Indexer<crate::toy::Toy>, reservation: Payload| {
        let mut attempt = Attempt::default();
        attempt.debt.insert(identity.clone(), debt);
        attempt
            .inputs
            .registrations
            .insert(identity.clone(), registration);
        attempt.inputs.map_valid = Some("true".into());
        attempt.inputs.rows.insert(identity.clone(), 0);
        let result = ix.observe_absence(
            &mut attempt,
            &[(identity.clone(), path.clone(), Trigger::ReadMissing)],
            reservation,
            None,
        );
        (result, attempt.absent)
    };
    let mut depleted = Payload::default();
    assert!(
        depleted.add(crate::store::queue::MAX_PATHS, 0),
        "fixture: the reservation's entries are used up"
    );
    let (empty, empty_absent) = observe(&mut ix, Payload::default());
    let (full, full_absent) = observe(&mut ix, depleted);
    let observed = sink.lock().unwrap().clone();
    println!(
        "empty {empty:?} {empty_absent:?}; depleted {full:?} {full_absent:?}; observed {observed:?}"
    );
    assert_eq!(observed.len(), 2, "both observations ran");
    assert_eq!(
        observed[0].1,
        Observation::Absent,
        "fixture: an empty reservation admits the scan"
    );
    assert!(empty.is_ok(), "fixture: the Absent duty is not recovery");
    assert_eq!(
        observed[1].1,
        Observation::NotAbsent(Some(Reason::Reservation)),
        "the depleted reservation refuses the scan's buffer"
    );
    assert!(
        matches!(full, Err(crate::store::StoreError::WatchUnverified)),
        "a refused observation is full recovery"
    );
    assert!(full_absent.is_empty(), "no absence without a scan");
    drop(ix);
    crate::store::retire_test_dir(&base);
}

/// Review 82-B3: a root-level duty's H is H_0, and O1/O4 check its final path like any other H (A1 O1, O4). After O1
/// the owned root directory is renamed away, with the open H_0 kept, and a replacement directory is created at the old
/// path: the original object is unchanged and still lacks the leaf, but its final path is no longer the root's, so the
/// observation is not Absent.
#[test]
fn a1_o4_refuses_a_root_level_parent_renamed_during_the_observation() {
    let base = temp_fixture("a1-root-rename");
    let root_path = base.join("root");
    std::fs::create_dir_all(&root_path).unwrap();
    let (root_id, root_file) = ids(&root_path);
    let path = "gone-longname.toy".to_string();
    let duty = Duty {
        registration: crate::store::native::Registration {
            volume: root_id.volume,
            root_id: root_file,
            generation: 0,
        },
        identity: crate::index::path_identity(&path),
        path,
        spellings: vec![],
        id: crate::store::native::NativeId {
            volume: root_id.volume,
            file_id: [0x5a; 16],
        },
        parent_id: root_file,
    };
    let root = Root::new(&root_path).unwrap();
    let renamed = std::rc::Rc::new(std::cell::Cell::new(None));
    let (from, to, done) = (
        root_path.clone(),
        base.join("root-moved-away"),
        renamed.clone(),
    );
    install_hook(Box::new(move |step| {
        if step == Step::AfterO1 && done.get().is_none() {
            let moved = std::fs::rename(&from, &to).map_err(|e| e.raw_os_error());
            if moved.is_ok() {
                std::fs::create_dir(&from).unwrap();
            }
            done.set(Some(moved));
        }
    }));
    let observed = observe(&root, &duty, &mut budget(), &mut || false);
    install_hook(Box::new(|_| {}));
    println!("rename after O1 {:?}; observed {observed:?}", renamed.get());
    assert!(
        matches!(renamed.get(), Some(Ok(()))),
        "observer inconclusive: the root was not renamed after O1: {:?}",
        renamed.get()
    );
    assert_eq!(
        observed,
        Observation::NotAbsent(Some(Reason::ParentChanged)),
        "a root-level H whose final path changed is not Absent"
    );
    crate::store::retire_test_dir(&base);
}

/// The control for review 82-B3's check: an unchanged root-level H passes O1 and O4 and its gone leaf is Absent.
#[test]
fn a1_observe_finds_a_root_level_gone_leaf_absent() {
    let base = temp_fixture("a1-root-absent");
    let root_path = base.join("root");
    std::fs::create_dir_all(&root_path).unwrap();
    let (root_id, root_file) = ids(&root_path);
    let path = "gone-longname.toy".to_string();
    let duty = Duty {
        registration: crate::store::native::Registration {
            volume: root_id.volume,
            root_id: root_file,
            generation: 0,
        },
        identity: crate::index::path_identity(&path),
        path,
        spellings: vec![],
        id: crate::store::native::NativeId {
            volume: root_id.volume,
            file_id: [0x5a; 16],
        },
        parent_id: root_file,
    };
    let root = Root::new(&root_path).unwrap();
    assert_eq!(
        observe(&root, &duty, &mut budget(), &mut || false),
        Observation::Absent
    );
    crate::store::retire_test_dir(&base);
}

/// Review 87 diagnostic: `FILE_STANDARD_INFO.DeletePending` of `dir` through a handle opened for it (the attributes
/// only, all share modes), as O4 reads H.
pub(crate) fn delete_pending(dir: &Path) -> Result<bool, std::io::Error> {
    use std::os::windows::fs::OpenOptionsExt;
    let handle = std::fs::OpenOptions::new()
        .access_mode(0x80) // FILE_READ_ATTRIBUTES
        .share_mode(7)
        .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
        .open(dir)?;
    delete_pending_of(&handle)
}

/// `FILE_STANDARD_INFO.DeletePending` through `handle`, which may have been opened before the state changed.
pub(crate) fn delete_pending_of(handle: &std::fs::File) -> Result<bool, std::io::Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: `info` is a writable FILE_STANDARD_INFO of the size passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.DeletePending)
}

/// Review 87 diagnostic (N7): which construction makes an empty directory delete-pending while a handle stays open, read
/// through a handle opened before it, as O4 reads H. It prints what it finds and asserts nothing about it.
#[test]
#[ignore = "review 87 diagnostic"]
fn a1_diag_delete_pending_constructions() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let base = temp_fixture("a1-diag-delete-pending");
    let open = |dir: &Path, access: u32, flags: u32| {
        std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(7)
            .custom_flags(flags)
            .open(dir)
            .unwrap()
    };
    // (1) N7's construction: DELETE access and FILE_FLAG_DELETE_ON_CLOSE, held open.
    let one = base.join("on-close-longdir");
    std::fs::create_dir_all(&one).unwrap();
    let observer = open(&one, 0x80, 0x0200_0000);
    let held = open(&one, 0x0001_0000, 0x0200_0000 | 0x0400_0000);
    println!(
        "DELETE_ON_CLOSE held: DeletePending through the earlier handle {:?}, through a new handle {:?}",
        delete_pending_of(&observer),
        delete_pending(&one)
    );
    drop(held);
    println!(
        "DELETE_ON_CLOSE closed: DeletePending through the earlier handle {:?}",
        delete_pending_of(&observer)
    );
    drop(observer);
    println!(
        "DELETE_ON_CLOSE: directory exists after every handle closed: {}",
        one.exists()
    );
    // (2) The proposed construction: FileDispositionInfo DeleteFile = TRUE on a DELETE handle held open.
    let two = base.join("disposition-longdir");
    std::fs::create_dir_all(&two).unwrap();
    let observer = open(&two, 0x80, 0x0200_0000);
    let held = open(&two, 0x0001_0000, 0x0200_0000);
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: `info` is a readable FILE_DISPOSITION_INFO of the size passed.
    let ok = unsafe {
        SetFileInformationByHandle(
            held.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    println!(
        "disposition set: {} {:?}; DeletePending through the earlier handle {:?}, through a new handle {:?}",
        ok != 0,
        (ok == 0).then(std::io::Error::last_os_error),
        delete_pending_of(&observer),
        delete_pending(&two)
    );
    drop(held);
    drop(observer);
    println!(
        "disposition: directory exists after every handle closed: {}",
        two.exists()
    );
    crate::store::retire_test_dir(&base);
}

/// Review 87 diagnostic (K8 i/ii): whether an ancestor of a directory can be renamed while a handle to that directory is
/// open, as O1 leaves H open (opened by the HRO primitive relative to its parent, whose own handle is then closed).
#[test]
#[ignore = "review 87 diagnostic"]
fn a1_diag_rename_an_ancestor_of_an_open_handle() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = temp_fixture("a1-diag-rename-ancestor");
    let (ancestor, away) = (
        base.join("ancestor-longdir"),
        base.join("ancestor-longdir-away"),
    );
    std::fs::create_dir_all(ancestor.join("parent-longdir")).unwrap();
    let parent = std::fs::OpenOptions::new()
        .access_mode(0x1 | 0x80 | 0x10_0000)
        .share_mode(7)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(&ancestor)
        .unwrap();
    let h = hro(&parent, &units("parent-longdir")).unwrap();
    drop(parent);
    println!(
        "rename with H open: {:?}",
        std::fs::rename(&ancestor, &away)
    );
    drop(h);
    println!(
        "rename after H closed: {:?}",
        std::fs::rename(&ancestor, &away)
    );
    crate::store::retire_test_dir(&base);
}

/// Sets or clears the delete disposition (`FILE_DISPOSITION_INFO.DeleteFile`) through `handle`, opened with DELETE
/// access (N7, review 87-B1).
pub(crate) fn dispose(handle: &std::fs::File, delete: bool) -> Result<(), std::io::Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: `info` is a readable FILE_DISPOSITION_INFO of the size passed.
    let ok = unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Review 87-B2 diagnostic (K8 i/ii): whether any rename API moves an ancestor of a directory held open as O1 holds H.
/// H is opened with O1's own options relative to the ancestor, whose handle is then closed, as `descend` leaves them. Each
/// API's result is printed and nothing is asserted about it.
#[test]
#[ignore = "review 87 diagnostic"]
fn a1_diag_ancestor_substitution_apis() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfo, FileRenameInfoEx, SetFileInformationByHandle,
    };
    let base = temp_fixture("a1-diag-substitution");
    let (ancestor, away) = (
        base.join("ancestor-longdir"),
        base.join("ancestor-longdir-away"),
    );
    std::fs::create_dir_all(ancestor.join("parent-longdir")).unwrap();
    let open = |access: u32| {
        std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(7)
            .custom_flags(0x0200_0000 | 0x0020_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            .open(&ancestor)
    };
    let parent = open(nt::LIST_DIRECTORY | nt::READ_ATTRIBUTES | nt::SYNCHRONIZE).unwrap();
    // O1's open of the next component: list and attributes, a directory (FILE_DIRECTORY_FILE).
    let h = nt::open(
        &parent,
        &units("parent-longdir"),
        nt::LIST_DIRECTORY | nt::READ_ATTRIBUTES | nt::SYNCHRONIZE,
        0x1,
    )
    .unwrap();
    drop(parent);
    println!(
        "MoveFileExW (std::fs::rename) with H open: {:?}",
        std::fs::rename(&ancestor, &away)
    );
    let by_handle = |class, flags: u32| -> Result<(), std::io::Error> {
        let delete = open(0x0001_0000 | nt::SYNCHRONIZE)?; // DELETE
        // The full NT path of the new name (a bare name is taken as another volume: d88-k8diag, error 17).
        let full = away.to_str().unwrap();
        let name = units(&match full.strip_prefix(r"\\?\") {
            Some(rest) => format!(r"\??\{rest}"),
            None => format!(r"\??\{full}"),
        });
        let at = offset_of!(FILE_RENAME_INFO, FileName);
        let size = at + name.len() * 2 + 2;
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let bytes = buffer.as_mut_ptr().cast::<u8>();
        // SAFETY: every write is inside `buffer`, at FILE_RENAME_INFO's field offsets; RootDirectory stays null.
        unsafe {
            bytes.cast::<u32>().write(flags);
            bytes
                .add(offset_of!(FILE_RENAME_INFO, FileNameLength))
                .cast::<u32>()
                .write((name.len() * 2) as u32);
            std::ptr::copy_nonoverlapping(name.as_ptr(), bytes.add(at).cast::<u16>(), name.len());
        }
        // SAFETY: `buffer` holds a FILE_RENAME_INFO of `size` bytes.
        let ok = unsafe {
            SetFileInformationByHandle(delete.as_raw_handle(), class, bytes.cast(), size as u32)
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    println!(
        "FileRenameInfo with H open: {:?}",
        by_handle(FileRenameInfo, 0)
    );
    // FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS
    println!(
        "FileRenameInfoEx POSIX semantics with H open: {:?}",
        by_handle(FileRenameInfoEx, 0x1 | 0x2)
    );
    println!(
        "remove_dir of the ancestor with H open: {:?}",
        std::fs::remove_dir(&ancestor)
    );
    drop(h);
    // The control: the same by-handle rename succeeds once H is closed.
    println!(
        "FileRenameInfo after H closed: {:?}",
        by_handle(FileRenameInfo, 0)
    );
    crate::store::retire_test_dir(&base);
}

/// Review 88 diagnostic (K8 i/ii, the Q-parking construction): with H held as O1 leaves it (H_0 and H open, the ancestor's
/// handle closed), Q itself is parked outside the ancestor on the same volume, the emptied ancestor is renamed away, Q is
/// moved back under it, and the replacement is installed at the ancestor's name: a directory holding Q/L (i), or a junction
/// to an outside directory holding Q/L (ii). Each step's result and the identity and namespace preconditions are printed;
/// nothing is asserted about them.
#[test]
#[ignore = "review 88 diagnostic"]
fn a1_diag_q_parking_substitution() {
    use std::os::windows::fs::OpenOptionsExt;
    const AD: &str = "ancestor-longdir";
    const QD: &str = "parent-longdir";
    const L: &str = "tmp-longname.toy";
    for case in ["i", "ii"] {
        let base = temp_fixture(&format!("a1-diag-parking-{case}"));
        let root = base.join("root");
        let (outside, parking) = (base.join("outside"), base.join("parking"));
        let away = root.join(format!("{AD}-away"));
        std::fs::create_dir_all(root.join(AD).join(QD)).unwrap();
        std::fs::write(
            root.join(AD).join(QD).join("keep-longname.toy"),
            "def keepbody\n",
        )
        .unwrap();
        std::fs::create_dir_all(outside.join(QD)).unwrap();
        std::fs::write(outside.join(QD).join(L), "def outsidebody\n").unwrap();
        std::fs::create_dir(&parking).unwrap();
        let (a_id, q_id) = (
            calibration::file_id(&root.join(AD)),
            calibration::file_id(&root.join(AD).join(QD)),
        );
        let access = nt::LIST_DIRECTORY | nt::READ_ATTRIBUTES | nt::SYNCHRONIZE;
        let h0 = std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(7)
            .custom_flags(0x0200_0000 | 0x0020_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            .open(&root)
            .unwrap();
        // O1's opens (FILE_DIRECTORY_FILE); `descend` keeps only the last component's handle.
        let a = nt::open(&h0, &units(AD), access, 0x1).unwrap();
        let h = nt::open(&a, &units(QD), access, 0x1).unwrap();
        drop(a);
        println!(
            "{case} 1 park Q: {:?}",
            std::fs::rename(root.join(AD).join(QD), parking.join(QD))
        );
        println!(
            "{case} 2 ancestor away: {:?}",
            std::fs::rename(root.join(AD), &away)
        );
        println!(
            "{case} 3 Q back under the moved ancestor: {:?}",
            std::fs::rename(parking.join(QD), away.join(QD))
        );
        let installed = std::panic::catch_unwind(|| {
            if case == "i" {
                std::fs::create_dir_all(root.join(AD).join(QD)).unwrap();
                std::fs::write(root.join(AD).join(QD).join(L), "def substitutebody\n").unwrap();
            } else {
                calibration::junction(&root.join(AD), &outside);
            }
        });
        println!("{case} 4 replacement installed: {}", installed.is_ok());
        let id = |path: &Path| std::panic::catch_unwind(|| calibration::file_id(path)).ok();
        println!(
            "{case} H's ID is Q's: {}",
            crate::watch::file_id_info(&h).is_ok_and(|info| info.FileId.Identifier == q_id)
        );
        println!(
            "{case} the moved-away ancestor is the original: {}",
            id(&away) == Some(a_id)
        );
        println!(
            "{case} Q is under the moved-away ancestor: {}",
            id(&away.join(QD)) == Some(q_id)
        );
        println!(
            "{case} root/prel/L exists: {}",
            root.join(AD).join(QD).join(L).exists()
        );
        println!(
            "{case} root/prel resolves to another directory than Q: {}",
            id(&root.join(AD).join(QD)).is_some_and(|other| other != q_id)
        );
        println!(
            "{case} O2 relative to H: {:?}",
            hro(&h, &units(L)).map(drop)
        );
        println!(
            "{case} H's final path: {:?}",
            crate::confine::final_path(&h)
        );
        drop((h, h0));
        crate::store::retire_test_dir(&base);
    }
}
