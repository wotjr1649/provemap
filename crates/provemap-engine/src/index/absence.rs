//! Amendment A1: verified absence of a non-mapped native duty (docs/changes/0001-poc/watch-path-identity-revision15-a1.md).
//! Every piece here is private and tested directly; only the three run sites (routing rule 4.3, the verified-read arm
//! 4.1 and the missing-duty guard 4.2) read [VERIFIED_ABSENCE_ACTIVE].

#[cfg(all(test, windows))]
pub(crate) mod calibration;
#[cfg(all(test, windows))]
mod rows;
#[cfg(all(test, windows))]
pub(crate) mod tests;
#[cfg(all(test, windows))]
mod w_rows;

use crate::store::native::{Debt, NativeId, Registration};

/// The single switch: false until invariant W, K0–K2, C1 and E0 hold (stage-4 A1 plan r2 §1). No test overrides it.
pub(crate) const VERIFIED_ABSENCE_ACTIVE: bool = true;

/// The attempt-wide directory-scan budget, in entries (A1 §3, O3).
pub(crate) const B_SCAN: usize = 65_536;

/// Why an observation is not Absent; every one is full recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// O1: a parent component could not be opened relative to its proved directory.
    ParentOpen(i32),
    /// O1 or O1b: a parent component, or a committed spelling's parent, is not the expected directory.
    ParentMismatch,
    /// O1: a component is a reparse point or not a directory.
    ParentNotDirectory,
    /// O1: a component's directory is case-sensitive.
    CaseSensitive,
    /// O2: a leaf lookup found an entry.
    LeafFound,
    /// O2: a leaf lookup failed with a status other than not-found.
    LeafStatus(i32),
    /// O3: the enumeration returned ERROR_MORE_DATA.
    MoreData,
    /// O3: the enumeration failed with an error other than ERROR_NO_MORE_FILES.
    Enumeration(u32),
    /// O3: a non-terminal NextEntryOffset is not 8-byte aligned.
    Unaligned,
    /// O3: a non-terminal NextEntryOffset makes no progress past the record header.
    ZeroProgress,
    /// O3: a record header does not fit in the bytes returned.
    HeaderOverrun,
    /// O3: a NextEntryOffset points past the bytes returned.
    OutOfBounds,
    /// O3: FileNameLength is odd or runs past its record.
    NameLength,
    /// O3: ShortNameLength is odd, over 24 bytes or negative.
    ShortNameLength,
    /// O3: a name is not well-formed UTF-16.
    IllFormedName,
    /// O3: an entry's name folds to the duty's identity.
    NameMatch,
    /// O3: the attempt's scan budget ran out.
    Budget,
    /// O4: the parent changed during the observation.
    ParentChanged,
    /// The leaf is not a valid single name component (N24).
    LeafName,
    /// The attempt was asked to stop.
    Stopped,
    /// The probe buffers could not be reserved.
    Reservation,
    /// No observation on this platform.
    #[cfg_attr(windows, allow(dead_code))] // Constructed only off Windows.
    Unsupported,
}

/// An observation's result: Absent only when every step O1–O6 succeeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Observation {
    Absent,
    /// `None` only from a stub that reports no typed reason.
    NotAbsent(Option<Reason>),
}

/// Win32 errors the enumeration distinguishes.
pub(crate) const ERROR_NO_MORE_FILES: u32 = 18;
pub(crate) const ERROR_MORE_DATA: u32 = 234;

/// The enumeration buffer: 64 KiB, 8-byte aligned.
pub(crate) const BUFFER_WORDS: usize = 8 * 1024;

/// One enumeration call into `buffer` (`restart` for the first): the bytes it returned, or the Win32 error read after
/// a FALSE return.
pub(crate) type Next<'a> = &'a mut dyn FnMut(&mut [u64], bool) -> Result<usize, u32>;

/// Receives one record's long and short name (UTF-16 units).
pub(crate) type Visit<'a> = &'a mut dyn FnMut(&[u16], &[u16]) -> Result<(), Reason>;

/// Validates one FileIdBothDirectoryInfo buffer of `valid` bytes, passing each record's long and short name (UTF-16
/// units) to `visit`; the number of records (A1 §3, O3 parser rules (i)–(v)).
pub(crate) fn parse_entries(
    buffer: &[u8],
    valid: usize,
    visit: Visit<'_>,
) -> Result<usize, Reason> {
    use std::mem::offset_of;
    use windows_sys::Win32::Storage::FileSystem::FILE_ID_BOTH_DIR_INFO as Info;
    const HEADER: usize = offset_of!(Info, FileName);
    let valid = valid.min(buffer.len());
    let u32_at = |at: usize| u32::from_le_bytes(buffer[at..at + 4].try_into().unwrap());
    let units = |at: usize, len: usize| -> Vec<u16> {
        buffer[at..at + len]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    };
    let (mut at, mut count) = (0usize, 0usize);
    loop {
        // (i) the whole fixed header first.
        if at + HEADER > valid {
            return Err(Reason::HeaderOverrun);
        }
        let next = u32_at(at + offset_of!(Info, NextEntryOffset)) as usize;
        let name_len = u32_at(at + offset_of!(Info, FileNameLength)) as usize;
        let short_len = buffer[at + offset_of!(Info, ShortNameLength)] as i8;
        // (v) a signed CCHAR, checked before it becomes a length; inside the 12-unit array.
        if short_len < 0 || short_len % 2 != 0 || short_len > 24 {
            return Err(Reason::ShortNameLength);
        }
        // (iv) an even name inside the buffer.
        if !name_len.is_multiple_of(2) || at + HEADER + name_len > valid {
            return Err(Reason::NameLength);
        }
        if next != 0 {
            // (iii) aligned, past the header, past the name, and a whole next header inside the buffer.
            if !next.is_multiple_of(8) {
                return Err(Reason::Unaligned);
            }
            if next < HEADER {
                return Err(Reason::ZeroProgress);
            }
            if next < HEADER + name_len {
                return Err(Reason::NameLength);
            }
            if at + next + HEADER > valid {
                return Err(Reason::OutOfBounds);
            }
        }
        let name = units(at + HEADER, name_len);
        let short = units(at + offset_of!(Info, ShortName), short_len as usize);
        visit(&name, &short)?;
        count += 1;
        // (ii) the buffer's final record.
        if next == 0 {
            return Ok(count);
        }
        at += next;
    }
}

/// O3 and O6 over one directory: every buffer `next` returns until ERROR_NO_MORE_FILES, each name decoded and compared
/// under `path_identity` with `leaves` (already folded); the entries examined.
pub(crate) fn scan(
    next: Next<'_>,
    leaves: &[String],
    budget: &mut ScanBudget,
    stop: &mut dyn FnMut() -> bool,
) -> Result<usize, Reason> {
    // The buffer plus at most two 255-unit decode copies and their folds, charged before allocation (O6).
    let mut probe = budget.payload;
    if !probe.add(1, BUFFER_WORDS * 8 + 4 * 1024) {
        return Err(Reason::Reservation);
    }
    let mut words = vec![0u64; BUFFER_WORDS];
    let (mut restart, mut total, mut buffers) = (true, 0usize, 0usize);
    loop {
        let valid = match next(&mut words, restart) {
            Ok(valid) => valid,
            Err(ERROR_NO_MORE_FILES) => return Ok(total),
            Err(ERROR_MORE_DATA) => return Err(Reason::MoreData),
            Err(error) => return Err(Reason::Enumeration(error)),
        };
        restart = false;
        // SAFETY: a u64 array is readable as bytes, with the same length in bytes and a stricter alignment.
        let bytes =
            unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 8) };
        let check = |units: &[u16]| -> Result<(), Reason> {
            let name = String::from_utf16(units).map_err(|_| Reason::IllFormedName)?;
            if leaves.contains(&crate::index::path_identity(&name)) {
                return Err(Reason::NameMatch);
            }
            Ok(())
        };
        let remaining = &mut budget.entries;
        let visited = parse_entries(bytes, valid, &mut |long, short| {
            // An entry over the attempt's budget is never examined, and every later observation fails at once.
            if *remaining == 0 {
                return Err(Reason::Budget);
            }
            *remaining -= 1;
            check(long)?;
            if !short.is_empty() {
                check(short)?;
            }
            Ok(())
        });
        let visited = visited.inspect_err(|reason| {
            if *reason == Reason::Budget {
                budget.entries = 0;
            }
        })?;
        total += visited;
        buffers += 1;
        #[cfg(test)]
        step(Step::AfterBuffer(buffers));
        let _ = buffers;
        if stop() {
            return Err(Reason::Stopped);
        }
    }
}

/// Whether `leaf` is one name component the observation may look up (N24).
pub(crate) fn leaf_name(leaf: &str) -> Result<(), Reason> {
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.contains(['\\', '/', ':']) {
        return Err(Reason::LeafName);
    }
    Ok(())
}

/// The scan budget and probe reservation left to an attempt's observations.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScanBudget {
    pub entries: usize,
    pub payload: crate::watch::budget::Payload,
}

/// An eligible duty as the observation needs it: its logical identity and path, every committed spelling of that
/// identity (C_I) and its tuple.
#[derive(Clone, Debug)]
pub(crate) struct Duty {
    /// The live registration (L_A): its volume and root ID check the root handle.
    pub registration: Registration,
    pub identity: String,
    pub path: String,
    pub spellings: Vec<String>,
    pub id: NativeId,
    pub parent_id: [u8; 16],
}

/// The typed absence observation O1–O6 of `duty` under `root`.
#[cfg(test)]
pub(crate) fn observe(
    root: &crate::confine::Root,
    duty: &Duty,
    budget: &mut ScanBudget,
    stop: &mut dyn FnMut() -> bool,
) -> Observation {
    observe_all(root, std::slice::from_ref(duty), budget, stop)[0]
}

/// I3: observes `duties` grouped by their expected parent (V, Q), one O3 scan per group under the shared `budget`,
/// with `AbsenceObserving` before each group and `AbsenceObserved` after it; the results in `duties` order.
pub(crate) fn observe_all(
    root: &crate::confine::Root,
    duties: &[Duty],
    budget: &mut ScanBudget,
    stop: &mut dyn FnMut() -> bool,
) -> Vec<Observation> {
    let mut groups: std::collections::BTreeMap<([u8; 8], [u8; 16]), Vec<usize>> =
        std::collections::BTreeMap::new();
    for (i, duty) in duties.iter().enumerate() {
        groups
            .entry((duty.id.volume, duty.parent_id))
            .or_default()
            .push(i);
    }
    let mut results = vec![Observation::NotAbsent(None); duties.len()];
    for members in groups.values() {
        #[cfg(test)]
        for &i in members {
            crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::AbsenceObserving {
                identity: duties[i].identity.clone(),
            });
        }
        let group: Vec<&Duty> = members.iter().map(|&i| &duties[i]).collect();
        #[cfg(windows)]
        let observed = nt::observe_group(root, &group, budget, stop);
        #[cfg(not(windows))]
        let observed = {
            let _ = (root, &budget, &stop);
            vec![Err(Reason::Unsupported); group.len()]
        };
        for (&i, result) in members.iter().zip(observed) {
            let observation = match result {
                Ok(()) => Observation::Absent,
                Err(reason) => Observation::NotAbsent(Some(reason)),
            };
            results[i] = observation;
            #[cfg(test)]
            diag(|| format!("observed {}: {observation:?}", duties[i].identity));
            #[cfg(test)]
            OBSERVATIONS.with_borrow(|sink| {
                if let Some(sink) = sink {
                    sink.lock()
                        .unwrap()
                        .push((duties[i].identity.clone(), observation));
                }
            });
            #[cfg(test)]
            crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::AbsenceObserved {
                identity: duties[i].identity.clone(),
                absent: observation == Observation::Absent,
            });
        }
    }
    #[cfg(test)]
    if results.contains(&Observation::Absent) {
        step(Step::AfterObserved);
    }
    results
}

/// What triggered an observation (E6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// The attempt's verified read of the duty returned exactly `Refused(Missing)`.
    ReadMissing,
    /// The attempt's sweep did not discover the duty's identity (section 4.2).
    NotDiscovered,
}

/// Everything E1–E6 read for one loaded debt row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Facts<'a> {
    /// The duty's logical path.
    pub path: &'a str,
    pub debt: &'a Debt,
    /// The registration its tuple was reported under.
    pub registration: Registration,
    /// The live registration the watch loop passed to the attempt (L_A), if any.
    pub live: Option<Registration>,
    /// `native_map_valid` as read in the debt-load snapshot.
    pub map_valid: Option<&'a str>,
    /// The reserving identity lookup's rows for the tuple; `None` when the debt load made no lookup for it (lookup
    /// pressure fails the whole load before eligibility).
    pub rows: Option<usize>,
    /// Invariant W holds for this cache (E5).
    pub writer: bool,
    pub trigger: Option<Trigger>,
}

/// Why a loaded debt row is not eligible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ineligible {
    Roles,
    Kind,
    MapInvalid,
    Mapped,
    NoLookup,
    Registration,
    Alias,
    Writer,
    Trigger,
}

/// E4: no component of `path` is 8.3-shaped (the existing `short_name_prefix` rule) and its first component is not a
/// literal `.git`.
pub(crate) fn non_alias(path: &str) -> bool {
    crate::watch::short_name_prefix(path.as_bytes()) == 0
        && !path
            .split('/')
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case(".git"))
}

/// E1–E6 for one loaded debt row (A1 §2), in that order; the first that fails is the reason.
pub(crate) fn eligible(facts: &Facts<'_>) -> Result<(), Ineligible> {
    use crate::store::native::{Kind, Role};
    let duties = Role::Content as u8 | Role::FileTarget as u8;
    let debt = facts.debt;
    if debt.roles == 0 || debt.roles & !duties != 0 {
        return Err(Ineligible::Roles);
    }
    if debt.kind != Kind::File {
        return Err(Ineligible::Kind);
    }
    if facts.map_valid != Some("true") {
        return Err(Ineligible::MapInvalid);
    }
    match facts.rows {
        None => return Err(Ineligible::NoLookup),
        Some(0) => {}
        Some(_) => return Err(Ineligible::Mapped),
    }
    if facts.live != Some(facts.registration) || debt.id.volume != facts.registration.volume {
        return Err(Ineligible::Registration);
    }
    if !non_alias(facts.path) {
        return Err(Ineligible::Alias);
    }
    if !facts.writer {
        return Err(Ineligible::Writer);
    }
    if facts.trigger.is_none() {
        return Err(Ineligible::Trigger);
    }
    Ok(())
}

/// Routing rule 4.3: the own-name candidate duty path for an exact `Refused(Missing)` of a File FileTarget, or of
/// unmapped Content under a valid map, at an E4 spelling; `None` keeps today's full recovery.
pub(crate) fn candidate(
    role: crate::store::native::Role,
    kind: crate::store::native::Kind,
    missing: bool,
    unmapped_under_valid_map: bool,
    rel: &str,
) -> Option<String> {
    use crate::store::native::{Kind, Role};
    let own = match role {
        Role::Content => unmapped_under_valid_map,
        Role::FileTarget => true,
        Role::DirTarget | Role::Old => false,
    };
    (missing && own && kind == Kind::File && non_alias(rel)).then(|| rel.to_string())
}

/// A step inside an observation where a test may act (A1 §10 hook points).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    AfterO1,
    BetweenO2O3,
    AfterBuffer(usize),
    BetweenO3O4,
    /// After `AbsenceObserved { absent: true }`, before the attempt's final cut (N13).
    AfterObserved,
}

#[cfg(test)]
pub(crate) type Hook = Box<dyn FnMut(Step)>;

/// Each HRO made on a thread: its RootDirectory's file ID, the component and the NTSTATUS (K8).
#[cfg(test)]
pub(crate) type Hros = Vec<([u8; 16], Vec<u16>, i32)>;

/// Each observation's identity and result on a thread, with its typed reason (K7, N21).
#[cfg(test)]
pub(crate) type Observations = Vec<(String, Observation)>;

/// Each O1/O4 re-check of H on a thread: the delete-pending state it read and H's file ID (N7, review 87-B1).
#[cfg(test)]
pub(crate) type Rechecks = Vec<(bool, [u8; 16])>;

/// Each successful observation open on a thread, before any check of it: the component, the opened object's own file ID,
/// its attributes and its reparse tag (K8 iii, review 87-B3).
#[cfg(test)]
pub(crate) type Opened = Vec<(Vec<u16>, [u8; 16], u32, u32)>;

/// Each eligible duty an observation was entered for on a thread, with its trigger (4.1 or 4.2; review 87-B6).
#[cfg(test)]
pub(crate) type Triggers = Vec<(String, Trigger)>;

#[cfg(test)]
type Sink<T> = std::cell::RefCell<Option<std::sync::Arc<std::sync::Mutex<Vec<T>>>>>;

#[cfg(test)]
fn sink_push<T: 'static>(sink: &'static std::thread::LocalKey<Sink<T>>, item: impl FnOnce() -> T) {
    sink.with_borrow(|sink| {
        if let Some(sink) = sink {
            sink.lock().unwrap().push(item());
        }
    });
}

/// Records every re-check of H this thread makes into `sink`.
#[cfg(test)]
pub(crate) fn record_rechecks(sink: std::sync::Arc<std::sync::Mutex<Rechecks>>) {
    RECHECKS.set(Some(sink));
}

/// Records every successful observation open this thread makes into `sink`.
#[cfg(test)]
pub(crate) fn record_opened(sink: std::sync::Arc<std::sync::Mutex<Opened>>) {
    OPENED.set(Some(sink));
}

/// Records every duty this thread enters an observation for, with its trigger, into `sink`.
#[cfg(test)]
pub(crate) fn record_triggers(sink: std::sync::Arc<std::sync::Mutex<Triggers>>) {
    TRIGGERS.set(Some(sink));
}

#[cfg(test)]
pub(crate) fn trigger_made(identity: &str, trigger: Trigger) {
    sink_push(&TRIGGERS, || (identity.to_string(), trigger));
}

/// Records every observation this thread makes into `sink`, which another thread may read.
#[cfg(test)]
pub(crate) fn record_observations(sink: std::sync::Arc<std::sync::Mutex<Observations>>) {
    OBSERVATIONS.set(Some(sink));
}

#[cfg(test)]
std::thread_local! {
    static HOOK: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
    static HROS: std::cell::RefCell<Option<std::sync::Arc<std::sync::Mutex<Hros>>>> = const { std::cell::RefCell::new(None) };
    static OBSERVATIONS: std::cell::RefCell<Option<std::sync::Arc<std::sync::Mutex<Observations>>>> = const { std::cell::RefCell::new(None) };
    static RECHECKS: Sink<(bool, [u8; 16])> = const { std::cell::RefCell::new(None) };
    static OPENED: Sink<(Vec<u16>, [u8; 16], u32, u32)> = const { std::cell::RefCell::new(None) };
    static TRIGGERS: Sink<(String, Trigger)> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn install_hook(hook: Hook) {
    HOOK.set(Some(hook));
}

/// Review 87 diagnostics (test-only): lines from observations and their attempts, each tagged with its thread.
#[cfg(test)]
static DIAGS: std::sync::Mutex<Vec<(std::thread::ThreadId, String)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn diag(line: impl FnOnce() -> String) {
    let line = line();
    DIAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((std::thread::current().id(), line));
}

/// Review 100 (test-only): a refused attempt's variant and originating site, with bounded detail.
#[cfg(test)]
pub(crate) fn refusal(variant: &str, site: &str, detail: impl FnOnce() -> String) {
    diag(|| format!("refusal {variant} at {site}: {}", detail()));
}

/// Takes the diagnostic lines of every thread that named `key` in one of its lines.
#[cfg(test)]
pub(crate) fn diags_for(key: &str) -> Vec<String> {
    let mut all = DIAGS.lock().unwrap_or_else(|e| e.into_inner());
    let threads: Vec<_> = all
        .iter()
        .filter(|(_, line)| line.contains(key))
        .map(|(thread, _)| *thread)
        .collect();
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *all)
        .into_iter()
        .partition(|(thread, _)| threads.contains(thread));
    *all = rest;
    mine.into_iter().map(|(_, line)| line).collect()
}

#[cfg(test)]
pub(crate) fn step(at: Step) {
    diag(|| format!("step {at:?}"));
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(at);
        }
    });
}

#[cfg(test)]
/// Records every HRO this thread makes into `sink`, which another thread may read.
pub(crate) fn record_hros(sink: std::sync::Arc<std::sync::Mutex<Hros>>) {
    HROS.set(Some(sink));
}

#[cfg(test)]
pub(crate) fn hro_made(root_dir: [u8; 16], component: &[u16], status: i32) {
    diag(|| {
        format!(
            "open {:?} relative to directory {root_dir:02x?}: NTSTATUS {status:#010x}",
            String::from_utf16_lossy(component)
        )
    });
    HROS.with_borrow_mut(|hros| {
        if let Some(hros) = hros {
            hros.lock()
                .unwrap()
                .push((root_dir, component.to_vec(), status));
        }
    });
}

/// The HRO primitive for a leaf lookup (O2): `NtOpenFile` of one component relative to `dir`, attribute-only,
/// case-insensitive and not following reparse points; the NTSTATUS on failure.
#[cfg(windows)]
pub(crate) fn hro(dir: &std::fs::File, component: &[u16]) -> Result<std::fs::File, i32> {
    nt::open(dir, component, nt::READ_ATTRIBUTES | nt::SYNCHRONIZE, 0)
}

#[cfg(windows)]
mod nt {
    use super::{Duty, Reason, ScanBudget};
    use crate::index::path_identity;
    use std::fs::File;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::NtOpenFile;
    use windows_sys::Win32::Foundation::{OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_STANDARD_INFO, FileAttributeTagInfo, FileIdBothDirectoryInfo,
        FileIdBothDirectoryRestartInfo, FileStandardInfo, GetFileInformationByHandleEx,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    pub(super) const LIST_DIRECTORY: u32 = 0x1;
    pub(super) const READ_ATTRIBUTES: u32 = 0x80;
    pub(super) const SYNCHRONIZE: u32 = 0x10_0000;
    const SHARE_ALL: u32 = 7;
    const DIRECTORY_FILE: u32 = 0x1;
    const SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
    const OPEN_REPARSE_POINT: u32 = 0x20_0000;
    const STATUS_OBJECT_NAME_NOT_FOUND: i32 = 0xC000_0034_u32 as i32;
    const ATTRIBUTE_DIRECTORY: u32 = 0x10;
    /// `FileCaseSensitiveInfo` and its per-directory flag.
    const CASE_SENSITIVE_INFO: i32 = 23;
    const CASE_SENSITIVE_DIR: u32 = 0x1;

    /// One `NtOpenFile` of `component` relative to `dir` with all share modes,
    /// `OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE` and `FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT` plus
    /// `options`.
    pub(super) fn open(
        dir: &File,
        component: &[u16],
        access: u32,
        options: u32,
    ) -> Result<File, i32> {
        let bytes = u16::try_from(component.len() * 2).map_err(|_| 0xC000_0033_u32 as i32)?;
        let name = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: component.as_ptr().cast_mut(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: dir.as_raw_handle(),
            ObjectName: &name,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
            SecurityDescriptor: std::ptr::null(),
            SecurityQualityOfService: std::ptr::null(),
        };
        let mut handle = std::ptr::null_mut();
        let mut io = IO_STATUS_BLOCK::default();
        // SAFETY: every pointer refers to a live local; NtOpenFile writes only `handle` and `io`.
        let status = unsafe {
            NtOpenFile(
                &mut handle,
                access,
                &attributes,
                &mut io,
                SHARE_ALL,
                SYNCHRONOUS_IO_NONALERT | OPEN_REPARSE_POINT | options,
            )
        };
        #[cfg(test)]
        super::hro_made(
            crate::watch::file_id_info(dir).map_or([0; 16], |info| info.FileId.Identifier),
            component,
            status,
        );
        if status < 0 {
            return Err(status);
        }
        // SAFETY: a successful NtOpenFile returned a new handle this function now owns.
        let file = unsafe { File::from_raw_handle(handle) };
        #[cfg(test)]
        super::sink_push(&super::OPENED, || {
            let tag: FILE_ATTRIBUTE_TAG_INFO =
                info(&file, FileAttributeTagInfo).unwrap_or_default();
            let id =
                crate::watch::file_id_info(&file).map_or([0; 16], |info| info.FileId.Identifier);
            (component.to_vec(), id, tag.FileAttributes, tag.ReparseTag)
        });
        Ok(file)
    }

    fn info<T: Default>(file: &File, class: i32) -> Result<T, Reason> {
        let mut value = T::default();
        // SAFETY: `value` is a writable T of the size passed, the layout the class names.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                class,
                (&raw mut value).cast(),
                size_of::<T>() as u32,
            )
        };
        if ok == 0 {
            return Err(Reason::ParentOpen(
                std::io::Error::last_os_error().raw_os_error().unwrap_or(-1),
            ));
        }
        Ok(value)
    }

    /// What O1 accepts and O4 re-reads on a directory handle.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct State {
        volume: [u8; 8],
        file_id: [u8; 16],
    }

    /// The per-handle checks: a directory, no reparse point, none of the placeholder, offline or recall attributes, and
    /// the case-sensitive flag clear.
    fn checked(file: &File) -> Result<State, Reason> {
        let tag: FILE_ATTRIBUTE_TAG_INFO = info(file, FileAttributeTagInfo)?;
        #[cfg(test)]
        super::diag(|| {
            format!(
                "checked: attributes {:#x}, reparse tag {:#x}",
                tag.FileAttributes, tag.ReparseTag
            )
        });
        if crate::confine::attribute_refusal(tag.FileAttributes, tag.ReparseTag).is_some()
            || tag.FileAttributes & ATTRIBUTE_DIRECTORY == 0
        {
            return Err(Reason::ParentNotDirectory);
        }
        let case: u32 = info(file, CASE_SENSITIVE_INFO)?;
        if case & CASE_SENSITIVE_DIR != 0 {
            return Err(Reason::CaseSensitive);
        }
        let id = crate::watch::file_id_info(file)
            .map_err(|e| Reason::ParentOpen(e.raw_os_error().unwrap_or(-1)))?;
        Ok(State {
            volume: id.VolumeSerialNumber.to_le_bytes(),
            file_id: id.FileId.Identifier,
        })
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// O1 descent from `start` over `components`, each opened by HRO and checked before the next.
    fn descend(start: &File, components: &[&str]) -> Result<Option<File>, Reason> {
        let mut current: Option<File> = None;
        for component in components {
            super::leaf_name(component)?;
            let parent = current.as_ref().unwrap_or(start);
            let next = open(
                parent,
                &wide(component),
                LIST_DIRECTORY | READ_ATTRIBUTES | SYNCHRONIZE,
                DIRECTORY_FILE,
            )
            .map_err(Reason::ParentOpen)?;
            checked(&next)?;
            current = Some(next);
        }
        Ok(current)
    }

    fn split(path: &str) -> (Vec<&str>, &str) {
        let mut parts: Vec<&str> = path.split('/').collect();
        let leaf = parts.pop().unwrap_or_default();
        (parts, leaf)
    }

    fn final_rel(root: &crate::confine::Root, file: &File) -> Option<String> {
        let path = crate::confine::final_path(file).ok()?;
        root.rel_of(&path).ok()
    }

    /// The O4 view of H: its identity, its checks and its final path.
    fn recheck(
        root: &crate::confine::Root,
        h: &File,
        prel: &[&str],
    ) -> Result<(State, Option<String>), Reason> {
        let state = checked(h)?;
        let standard: FILE_STANDARD_INFO = info(h, FileStandardInfo)?;
        #[cfg(test)]
        super::diag(|| {
            format!(
                "recheck of {prel:?}: DeletePending {}, file ID {:02x?}",
                standard.DeletePending, state.file_id
            )
        });
        #[cfg(test)]
        super::sink_push(&super::RECHECKS, || (standard.DeletePending, state.file_id));
        if standard.DeletePending {
            return Err(Reason::ParentMismatch);
        }
        let rel = if prel.is_empty() {
            // A root-level H is H_0: its final path must still be the root's (review 82-B3).
            let path = crate::confine::final_path(h).map_err(|_| Reason::ParentMismatch)?;
            if !root.is_root(&path) {
                return Err(Reason::ParentMismatch);
            }
            None
        } else {
            let rel = final_rel(root, h).ok_or(Reason::ParentMismatch)?;
            if path_identity(&rel) != path_identity(&prel.join("/")) {
                return Err(Reason::ParentMismatch);
            }
            Some(rel)
        };
        Ok((state, rel))
    }

    /// A prepared duty: its H (`None` is H_0), what O1 accepted and the retained O1b proofs.
    struct Prepared {
        h: Option<File>,
        prel: Vec<String>,
        accepted: State,
        accepted_rel: Option<String>,
        proofs: Vec<(File, State)>,
    }

    /// O1, O1b and O2 for one duty relative to the checked root handle `h0`; its folded leaves are added to `leaves`.
    fn prepare(
        root: &crate::confine::Root,
        h0: &File,
        root_state: State,
        duty: &Duty,
        leaves: &mut Vec<String>,
    ) -> Result<Prepared, Reason> {
        if root_state.volume != duty.registration.volume
            || root_state.file_id != duty.registration.root_id
        {
            return Err(Reason::ParentMismatch);
        }
        let (prel, leaf) = split(&duty.path);
        super::leaf_name(leaf)?;
        // O1: H, with volume V and file ID Q.
        let h = descend(h0, &prel)?;
        let (accepted, accepted_rel) = recheck(root, h.as_ref().unwrap_or(h0), &prel)?;
        if accepted.volume != duty.id.volume || accepted.file_id != duty.parent_id {
            return Err(Reason::ParentMismatch);
        }
        #[cfg(test)]
        super::step(super::Step::AfterO1);
        // O1b: every committed spelling's parent, proved to be the same object (V, Q).
        let mut own = vec![leaf.to_string()];
        let mut proofs = vec![];
        for spelling in &duty.spellings {
            let (prel_s, leaf_s) = split(spelling);
            super::leaf_name(leaf_s)?;
            own.push(leaf_s.to_string());
            if prel_s == prel {
                continue;
            }
            let proof = descend(h0, &prel_s)?;
            let state = match &proof {
                Some(proof) => checked(proof)?,
                None => root_state,
            };
            if state != accepted {
                return Err(Reason::ParentMismatch);
            }
            if let Some(proof) = proof {
                proofs.push((proof, state));
            }
        }
        // O2: every leaf looked up relative to H; only STATUS_OBJECT_NAME_NOT_FOUND is not found.
        for name in &own {
            match super::hro(h.as_ref().unwrap_or(h0), &wide(name)) {
                Ok(found) => {
                    drop(found);
                    return Err(Reason::LeafFound);
                }
                Err(STATUS_OBJECT_NAME_NOT_FOUND) => {}
                Err(status) => return Err(Reason::LeafStatus(status)),
            }
        }
        leaves.extend(own.iter().map(|l| path_identity(l)));
        Ok(Prepared {
            h,
            prel: prel.iter().map(|c| c.to_string()).collect(),
            accepted,
            accepted_rel,
            proofs,
        })
    }

    /// O1–O4 for `duties`, which share one expected parent (V, Q): each is prepared on its own, then one O3 scan of the
    /// accepted directory compares every prepared duty's leaves, and O4 rechecks each. A name match or a scan failure is
    /// every prepared duty's result.
    pub(super) fn observe_group(
        root: &crate::confine::Root,
        duties: &[&Duty],
        budget: &mut ScanBudget,
        stop: &mut dyn FnMut() -> bool,
    ) -> Vec<Result<(), Reason>> {
        use std::os::windows::fs::OpenOptionsExt;
        #[cfg(test)]
        super::diag(|| format!("observe_group under {}", root.path().display()));
        if budget.entries == 0 {
            return vec![Err(Reason::Budget); duties.len()];
        }
        // H_0: the registered root, a checked directory with the live registration's volume and root ID.
        let opened = std::fs::OpenOptions::new()
            .access_mode(LIST_DIRECTORY | READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(SHARE_ALL)
            // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
            .custom_flags(0x0200_0000 | 0x0020_0000)
            .open(root.path())
            .map_err(|e| Reason::ParentOpen(e.raw_os_error().unwrap_or(-1)))
            .and_then(|h0| checked(&h0).map(|state| (h0, state)));
        let (h0, root_state) = match opened {
            Ok(opened) => opened,
            Err(reason) => return vec![Err(reason); duties.len()],
        };
        let mut leaves = Vec::new();
        let prepared: Vec<Result<Prepared, Reason>> = duties
            .iter()
            .map(|duty| prepare(root, &h0, root_state, duty, &mut leaves))
            .collect();
        let Some(first) = prepared.iter().flatten().next() else {
            return prepared.into_iter().map(|p| p.map(|_| ())).collect();
        };
        #[cfg(test)]
        super::step(super::Step::BetweenO2O3);
        // O3: one complete fold scan of the accepted directory.
        let h = first.h.as_ref().unwrap_or(&h0);
        let mut next = |buffer: &mut [u64], restart: bool| {
            let class = if restart {
                FileIdBothDirectoryRestartInfo
            } else {
                FileIdBothDirectoryInfo
            };
            // SAFETY: `buffer` is writable for its whole length in bytes, 8-byte aligned.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    h.as_raw_handle(),
                    class,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * 8) as u32,
                )
            };
            if ok == 0 {
                // Read only after a FALSE return.
                return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1) as u32);
            }
            Ok(buffer.len() * 8)
        };
        let scanned = super::scan(&mut next, &leaves, budget, stop);
        #[cfg(test)]
        super::step(super::Step::BetweenO3O4);
        prepared
            .into_iter()
            .map(|p| {
                let p = p?;
                scanned?;
                // O4: H and every retained H_s unchanged.
                let prel: Vec<&str> = p.prel.iter().map(String::as_str).collect();
                let (again, again_rel) = recheck(root, p.h.as_ref().unwrap_or(&h0), &prel)
                    .map_err(|_| Reason::ParentChanged)?;
                if again != p.accepted || again_rel != p.accepted_rel {
                    return Err(Reason::ParentChanged);
                }
                for (proof, state) in &p.proofs {
                    if checked(proof).map_err(|_| Reason::ParentChanged)? != *state {
                        return Err(Reason::ParentChanged);
                    }
                }
                Ok(())
            })
            .collect()
    }
}
