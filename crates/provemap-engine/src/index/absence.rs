//! Amendment A1: verified absence of a non-mapped native duty (docs/changes/0001-poc/watch-path-identity-revision15-a1.md).
//! Every piece here is private and tested directly; only the three run sites (routing rule 4.3, the verified-read arm
//! 4.1 and the missing-duty guard 4.2) read [VERIFIED_ABSENCE_ACTIVE].
// The run sites are wired behind the switch at I5; until then the pieces are reached only by their tests.
#![allow(dead_code)]

#[cfg(all(test, windows))]
mod tests;

use crate::store::native::{Debt, NativeId, Registration};

/// The single switch: false until invariant W, K0–K2, C1 and E0 hold (stage-4 A1 plan r2 §1). No test overrides it.
pub(crate) const VERIFIED_ABSENCE_ACTIVE: bool = false;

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
    /// Not implemented yet (stage-4 A1 stubs, removed at H1).
    Stub,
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
    let _ = (buffer, valid, visit);
    Err(Reason::Stub)
}

/// O3 and O6 over one directory: every buffer `next` returns until ERROR_NO_MORE_FILES, each name decoded and compared
/// under `path_identity` with `leaves` (already folded); the entries examined.
pub(crate) fn scan(
    next: Next<'_>,
    leaves: &[String],
    budget: &mut ScanBudget,
    stop: &mut dyn FnMut() -> bool,
) -> Result<usize, Reason> {
    let _ = (next, leaves, budget, stop);
    Err(Reason::Stub)
}

/// Whether `leaf` is one name component the observation may look up (N24).
pub(crate) fn leaf_name(leaf: &str) -> Result<(), Reason> {
    let _ = leaf;
    Err(Reason::Stub)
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
pub(crate) fn observe(
    root: &crate::confine::Root,
    duty: &Duty,
    budget: &mut ScanBudget,
    stop: &mut dyn FnMut() -> bool,
) -> Observation {
    let _ = (root, duty, budget, stop);
    Observation::NotAbsent(None)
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
    /// The reserving identity lookup's rows for the tuple; `None` is lookup pressure.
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
    Pressure,
    Registration,
    Alias,
    Writer,
    Trigger,
    /// Not implemented yet (stage-4 A1 stubs, removed at I2).
    Stub,
}

/// E1–E6 for one loaded debt row.
pub(crate) fn eligible(facts: &Facts<'_>) -> Result<(), Ineligible> {
    let _ = facts;
    Err(Ineligible::Stub)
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
    let _ = (role, kind, missing, unmapped_under_valid_map, rel);
    None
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
type Hook = Box<dyn FnMut(Step)>;

/// Each HRO made on a thread: its RootDirectory's file ID, the component and the NTSTATUS (K8).
#[cfg(test)]
type Hros = Vec<([u8; 16], Vec<u16>, i32)>;

#[cfg(test)]
std::thread_local! {
    static HOOK: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
    static HROS: std::cell::RefCell<Option<Hros>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn install_hook(hook: Hook) {
    HOOK.set(Some(hook));
}

#[cfg(test)]
pub(crate) fn step(at: Step) {
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(at);
        }
    });
}

#[cfg(test)]
pub(crate) fn record_hros() {
    HROS.set(Some(vec![]));
}

#[cfg(test)]
pub(crate) fn recorded_hros() -> Hros {
    HROS.with_borrow(|hros| hros.clone().unwrap_or_default())
}

#[cfg(test)]
pub(crate) fn hro_made(root_dir: [u8; 16], component: &[u16], status: i32) {
    HROS.with_borrow_mut(|hros| {
        if let Some(hros) = hros {
            hros.push((root_dir, component.to_vec(), status));
        }
    });
}

/// The HRO primitive: `NtOpenFile` of one component relative to `dir`, case-insensitive and not following reparse
/// points; the NTSTATUS on failure.
#[cfg(windows)]
pub(crate) fn hro(dir: &std::fs::File, component: &[u16]) -> Result<std::fs::File, i32> {
    let _ = (dir, component);
    // STATUS_NOT_IMPLEMENTED until H1.
    Err(0xC000_0002_u32 as i32)
}
