//! Review 92 §4 (test-only): the provenance of every sticky watch loss, recorded at the call that originates or takes
//! it, and of every native completion the adapter's worker dequeues. It never raises, clears or delays a loss and never
//! blocks a producer. The state is process-wide and monotonic (only the phase high-water is re-armed), so only a
//! diagnostic that runs alone in a child process reads it. Bounded: fixed-size entries, at most `CAP` of each kind
//! kept and the rest counted as dropped.

#![cfg_attr(not(windows), allow(dead_code))] // The native producer and the W1 diagnostic are Windows-only.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Where a loss originated (ingress or native producer), or the consumer transition that took it into `lost`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    /// Ingress: the backend reported an error.
    BackendError,
    /// Ingress: the event asked for a rescan.
    Rescan,
    /// Ingress: more paths than one batch holds.
    TooManyPaths,
    /// Ingress: the native endpoints do not correspond to the paths.
    EndpointMismatch,
    /// Ingress: more path bytes than one batch holds.
    TooManyBytes,
    /// Ingress: no retained-batch reservation was free.
    ReservationExhausted,
    /// Ingress: the channel was full.
    ChannelFull,
    /// Native: a completion with no records (error 0 and zero bytes, or ERROR_NOTIFY_ENUM_DIR).
    NativeOverflow,
    /// Native: a malformed completion.
    NativeDecode,
    /// Native: a fatal status (completion, re-arm, port, install or worker).
    NativeFatal,
    /// Consumer: the latch was taken at the top of a pass.
    TakeLoss,
    /// Consumer: the backend reported a fatal status.
    FatalPoll,
    /// Consumer: the coverage check found the root unavailable, replaced or due for polling.
    Coverage,
    /// Consumer: `absorb` refused a batch.
    AbsorbNone,
    /// Consumer: an attempt failed with WatchPayload or WatchUnverified.
    AttemptPayload,
    /// Consumer: the attempt's watch cut took the latch.
    CutLoss,
    /// Consumer: a successful handoff discarded the latch.
    HandoffDiscard,
}

const CAUSES: usize = Cause::HandoffDiscard as usize + 1;
const CAP: usize = 4096;

/// One loss: its process-wide ordinal and cause, and two fixed details. For an ingress cause, `a` is the retained
/// reservations at that moment and `b` the event's path or endpoint count. For NativeOverflow they are the error and
/// the byte count; for NativeDecode, the byte count. For NativeFatal, `a` is the encoded status and `b` the calling
/// line. For FatalPoll, `a` is the encoded status. For Coverage, `a` holds the flags: root_available 1, root_replaced 2,
/// poll_root 4, periodic 8.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // Read through Debug by the review 92 diagnostic.
pub(crate) struct Loss {
    pub seq: u64,
    pub cause: Cause,
    pub a: u64,
    pub b: u64,
}

/// One dequeued native completion. `records` is the decoded record count, or None when it was not decoded or its
/// decoding failed.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // Read through Debug by the review 92 diagnostic.
pub(crate) struct Completion {
    pub seq: u64,
    pub key: usize,
    pub generation: u64,
    pub bytes: u32,
    pub error: u32,
    pub retired: bool,
    pub stale: bool,
    pub records: Option<usize>,
}

/// The monotonic counters at one moment, except `phase_high_water`, which is the retained-reservation peak since the
/// last [arm].
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)] // Read through Debug by the review 92 diagnostic.
pub(crate) struct Snapshot {
    pub seq: u64,
    pub causes: [usize; CAUSES],
    pub attempted_native: usize,
    pub attempted_name_only: usize,
    pub accepted: usize,
    pub high_water: usize,
    pub phase_high_water: usize,
    pub completions: usize,
    pub losses_dropped: usize,
    pub completions_dropped: usize,
}

static SEQ: AtomicU64 = AtomicU64::new(0);
static COUNTS: [AtomicUsize; CAUSES] = [const { AtomicUsize::new(0) }; CAUSES];
static ATTEMPTED_NATIVE: AtomicUsize = AtomicUsize::new(0);
static ATTEMPTED_NAME_ONLY: AtomicUsize = AtomicUsize::new(0);
static ACCEPTED: AtomicUsize = AtomicUsize::new(0);
static HIGH_WATER: AtomicUsize = AtomicUsize::new(0);
static PHASE_HIGH_WATER: AtomicUsize = AtomicUsize::new(0);
static COMPLETIONS: AtomicUsize = AtomicUsize::new(0);
static LOSSES_DROPPED: AtomicUsize = AtomicUsize::new(0);
static COMPLETIONS_DROPPED: AtomicUsize = AtomicUsize::new(0);
static LOSSES: Mutex<Vec<Loss>> = Mutex::new(Vec::new());
static COMPLETION_LOG: Mutex<Vec<Completion>> = Mutex::new(Vec::new());

fn next() -> u64 {
    SEQ.fetch_add(1, Ordering::SeqCst) + 1
}

pub(crate) fn raised(cause: Cause, a: u64, b: u64) {
    let seq = next();
    COUNTS[cause as usize].fetch_add(1, Ordering::SeqCst);
    let mut log = LOSSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if log.len() < CAP {
        log.push(Loss { seq, cause, a, b });
    } else {
        LOSSES_DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}

/// A record offered to the ingress (before any bound), native or name-only.
pub(crate) fn attempted(native: bool) {
    if native {
        &ATTEMPTED_NATIVE
    } else {
        &ATTEMPTED_NAME_ONLY
    }
    .fetch_add(1, Ordering::SeqCst);
}

/// A batch the channel accepted.
pub(crate) fn accepted() {
    ACCEPTED.fetch_add(1, Ordering::SeqCst);
}

/// The retained reservations just after one was acquired.
pub(crate) fn occupancy(retained: usize) {
    HIGH_WATER.fetch_max(retained, Ordering::SeqCst);
    PHASE_HIGH_WATER.fetch_max(retained, Ordering::SeqCst);
}

/// A dequeued completion; the returned index lets [decoded] add its record count.
pub(crate) fn completion(
    key: usize,
    generation: u64,
    bytes: u32,
    error: u32,
    retired: bool,
    stale: bool,
) -> Option<usize> {
    let seq = next();
    COMPLETIONS.fetch_add(1, Ordering::SeqCst);
    let mut log = COMPLETION_LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if log.len() < CAP {
        log.push(Completion {
            seq,
            key,
            generation,
            bytes,
            error,
            retired,
            stale,
            records: None,
        });
        Some(log.len() - 1)
    } else {
        COMPLETIONS_DROPPED.fetch_add(1, Ordering::SeqCst);
        None
    }
}

pub(crate) fn decoded(at: Option<usize>, records: Option<usize>) {
    if let Some(at) = at {
        COMPLETION_LOG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[at]
            .records = records;
    }
}

/// A fatal status as one fixed value: an OS error as itself, the other statuses above 32 bits.
pub(super) fn fatal(status: super::Fatal) -> u64 {
    match status {
        super::Fatal::Failed(code) => u64::from(code),
        super::Fatal::Unsupported => 1 << 32,
        super::Fatal::GenerationOverflow => 2 << 32,
        super::Fatal::WorkerPanicked => 3 << 32,
    }
}

pub(crate) fn snapshot() -> Snapshot {
    let load = |c: &AtomicUsize| c.load(Ordering::SeqCst);
    Snapshot {
        seq: SEQ.load(Ordering::SeqCst),
        causes: std::array::from_fn(|i| load(&COUNTS[i])),
        attempted_native: load(&ATTEMPTED_NATIVE),
        attempted_name_only: load(&ATTEMPTED_NAME_ONLY),
        accepted: load(&ACCEPTED),
        high_water: load(&HIGH_WATER),
        phase_high_water: load(&PHASE_HIGH_WATER),
        completions: load(&COMPLETIONS),
        losses_dropped: load(&LOSSES_DROPPED),
        completions_dropped: load(&COMPLETIONS_DROPPED),
    }
}

/// Re-arms the phase high-water and returns the snapshot at that moment.
pub(crate) fn arm() -> Snapshot {
    PHASE_HIGH_WATER.store(0, Ordering::SeqCst);
    snapshot()
}

pub(crate) fn losses_after(seq: u64) -> Vec<Loss> {
    LOSSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|l| l.seq > seq)
        .copied()
        .collect()
}

pub(crate) fn completions_after(seq: u64) -> Vec<Completion> {
    COMPLETION_LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|c| c.seq > seq)
        .copied()
        .collect()
}

/// The causes whose counts differ between two snapshots, with the difference.
pub(crate) fn delta(from: &Snapshot, to: &Snapshot) -> Vec<(Cause, usize)> {
    const ALL: [Cause; CAUSES] = [
        Cause::BackendError,
        Cause::Rescan,
        Cause::TooManyPaths,
        Cause::EndpointMismatch,
        Cause::TooManyBytes,
        Cause::ReservationExhausted,
        Cause::ChannelFull,
        Cause::NativeOverflow,
        Cause::NativeDecode,
        Cause::NativeFatal,
        Cause::TakeLoss,
        Cause::FatalPoll,
        Cause::Coverage,
        Cause::AbsorbNone,
        Cause::AttemptPayload,
        Cause::CutLoss,
        Cause::HandoffDiscard,
    ];
    ALL.iter()
        .filter_map(|&c| {
            let n = to.causes[c as usize] - from.causes[c as usize];
            (n > 0).then_some((c, n))
        })
        .collect()
}
