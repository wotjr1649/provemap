//! Review 92 §4, repaired after review 93 (test-only): the provenance of sticky watch losses and of native completions,
//! for the W1 loss-provenance diagnostic.
//!
//! Collection is off unless the diagnostic enables it, and its storage is allocated once by [enable], before any
//! session starts. A hook claims one slot with a single `fetch_add`, whose value is the record's ordinal, writes the
//! slot's atomics and publishes it. It never waits, locks or allocates. It runs just before the loss action it
//! describes, which is unchanged; the record still adds a few atomic operations there, so a result is an instrumented
//! reproduction. A record past the last slot is a counted gap. Records are read only after the session has been
//! stopped and joined, between ordinal cutoffs taken with [mark]: a record claimed before a cutoff has a smaller
//! ordinal. An unpublished slot inside the cutoffs is incomplete.
#![cfg_attr(not(windows), allow(dead_code))] // The native producer and the W1 diagnostic are Windows-only.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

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
    /// Ingress: no retained-batch reservation was free; `a` is the occupancy that refused it.
    ReservationExhausted,
    /// Ingress: the channel was full.
    ChannelFull,
    /// Native: a completion with no records (error 0 and zero bytes, or ERROR_NOTIFY_ENUM_DIR); `a` error, `b` bytes.
    NativeOverflow,
    /// Native: a malformed completion; `a` bytes.
    NativeDecode,
    /// Native: a fatal status (completion, re-arm, port, install or worker); `a` the status, `b` the calling line.
    NativeFatal,
    /// Consumer: the latch was taken at the top of a pass.
    TakeLoss,
    /// Consumer: the backend reported a fatal status; `a` the status.
    FatalPoll,
    /// Consumer: the coverage check found the root unavailable, replaced or due for polling; `a` the flags
    /// root_available 1, root_replaced 2, poll_root 4, periodic 8.
    Coverage,
    /// Consumer: `absorb` refused a batch.
    AbsorbNone,
    /// Consumer: an attempt failed with WatchPayload or WatchUnverified.
    AttemptPayload,
    /// Consumer: the attempt's watch cut took the latch.
    CutLoss,
    /// Consumer: a successful handoff discarded the latch (it does not set `lost`).
    HandoffDiscard,
}

impl Cause {
    const ALL: [Cause; 17] = [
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

    /// A cause at a producer (ingress or native), as opposed to a consumer transition.
    pub(crate) fn producer(self) -> bool {
        (self as usize) <= Cause::NativeFatal as usize
    }
}

/// One record. For the ingress causes other than ReservationExhausted, a Loss's `a` is the retained occupancy sampled
/// just after the refusal and `b` the event's path or endpoint count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Record {
    Loss {
        cause: Cause,
        a: u64,
        b: u64,
    },
    /// A dequeued native completion.
    Completion {
        key: u64,
        generation: u64,
        bytes: u32,
        error: u32,
        retired: bool,
        stale: bool,
    },
    /// The decoding of the completion with ordinal `completion`: its record count, or None when it failed.
    Decoded {
        completion: u64,
        records: Option<u64>,
    },
}

struct Slot {
    words: [AtomicU64; 5],
    published: AtomicBool,
}

/// Preallocated slots and the raw counters.
pub(crate) struct Collector {
    next: AtomicUsize,
    gaps: AtomicUsize,
    slots: Box<[Slot]>,
    offered_native: AtomicUsize,
    offered_name_only: AtomicUsize,
    accepted: AtomicUsize,
    high_water: AtomicUsize,
}

/// The records between two cutoffs, in ordinal order, and whether that capture is complete.
#[derive(Debug)]
pub(crate) struct Interval {
    pub from: usize,
    pub to: usize,
    pub records: Vec<(usize, Record)>,
    /// Ordinals inside the cutoffs whose slots were claimed but not published.
    pub incomplete: Vec<usize>,
    /// Whether a record inside the cutoffs found no slot.
    pub gap: bool,
}

impl Collector {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            next: AtomicUsize::new(0),
            gaps: AtomicUsize::new(0),
            slots: (0..capacity)
                .map(|_| Slot {
                    words: Default::default(),
                    published: AtomicBool::new(false),
                })
                .collect(),
            offered_native: AtomicUsize::new(0),
            offered_name_only: AtomicUsize::new(0),
            accepted: AtomicUsize::new(0),
            high_water: AtomicUsize::new(0),
        }
    }

    /// Claims the next ordinal; the slot is published by [Collector::publish].
    fn claim(&self) -> usize {
        self.next.fetch_add(1, Ordering::AcqRel)
    }

    fn publish(&self, at: usize, record: Record) {
        let Some(slot) = self.slots.get(at) else {
            self.gaps.fetch_add(1, Ordering::AcqRel);
            return;
        };
        let words: [u64; 5] = match record {
            Record::Loss { cause, a, b } => [cause as u64, a, b, 0, 0],
            Record::Completion {
                key,
                generation,
                bytes,
                error,
                retired,
                stale,
            } => [
                1 << 8 | u64::from(retired) << 16 | u64::from(stale) << 17,
                key,
                generation,
                u64::from(bytes),
                u64::from(error),
            ],
            Record::Decoded {
                completion,
                records,
            } => [
                2 << 8 | u64::from(records.is_some()) << 16,
                completion,
                records.unwrap_or(0),
                0,
                0,
            ],
        };
        for (word, value) in slot.words.iter().zip(words) {
            word.store(value, Ordering::Relaxed);
        }
        slot.published.store(true, Ordering::Release);
    }

    /// Records one entry; its ordinal.
    pub(crate) fn record(&self, record: Record) -> usize {
        let at = self.claim();
        self.publish(at, record);
        at
    }

    /// The cutoff before the next record.
    pub(crate) fn mark(&self) -> usize {
        self.next.load(Ordering::Acquire)
    }

    fn decode(words: [u64; 5]) -> Record {
        match words[0] >> 8 & 0xff {
            0 => Record::Loss {
                cause: Cause::ALL[(words[0] & 0xff) as usize],
                a: words[1],
                b: words[2],
            },
            1 => Record::Completion {
                key: words[1],
                generation: words[2],
                bytes: words[3] as u32,
                error: words[4] as u32,
                retired: words[0] >> 16 & 1 == 1,
                stale: words[0] >> 17 & 1 == 1,
            },
            _ => Record::Decoded {
                completion: words[1],
                records: (words[0] >> 16 & 1 == 1).then_some(words[2]),
            },
        }
    }

    /// The records with ordinals in `from..to`; read after every writer has stopped.
    pub(crate) fn read(&self, from: usize, to: usize) -> Interval {
        let mut interval = Interval {
            from,
            to,
            records: vec![],
            incomplete: vec![],
            // Every ordinal at or past the last slot was a gap.
            gap: to > from.max(self.slots.len()),
        };
        for at in from..to.min(self.slots.len()) {
            let slot = &self.slots[at];
            if slot.published.load(Ordering::Acquire) {
                interval.records.push((
                    at,
                    Self::decode(std::array::from_fn(|i| {
                        slot.words[i].load(Ordering::Relaxed)
                    })),
                ));
            } else {
                interval.incomplete.push(at);
            }
        }
        interval
    }

    /// The raw counters (offered native, offered name-only, accepted, retained high-water), each read on its own:
    /// approximate, for cross-checking only.
    pub(crate) fn counters(&self) -> [usize; 4] {
        [
            &self.offered_native,
            &self.offered_name_only,
            &self.accepted,
            &self.high_water,
        ]
        .map(|c| c.load(Ordering::Acquire))
    }
}

/// The preregistered classification of a phase's interval (review 92 §4 as amended by review 93-B2).
pub(crate) fn classify(interval: &Interval) -> String {
    if interval.gap || !interval.incomplete.is_empty() {
        return format!(
            "inconclusive: capture gap {} or incomplete records {:?} inside the cutoffs",
            interval.gap, interval.incomplete
        );
    }
    let losses: Vec<(usize, Cause, u64, u64)> = interval
        .records
        .iter()
        .filter_map(|&(at, record)| match record {
            Record::Loss { cause, a, b } => Some((at, cause, a, b)),
            _ => None,
        })
        .collect();
    let first_producer_before = |limit: usize| {
        losses
            .iter()
            .find(|(at, cause, ..)| cause.producer() && *at < limit)
    };
    let taken = losses
        .iter()
        .find(|(_, cause, ..)| !cause.producer() && *cause != Cause::HandoffDiscard);
    let Some(&(at, transition, a, _)) = taken else {
        return match first_producer_before(usize::MAX) {
            Some((_, cause, ..)) => {
                format!("inconclusive: producer loss {cause:?} not taken before the phase end")
            }
            None => "no loss".into(),
        };
    };
    match transition {
        Cause::Coverage => format!("consumer-origin: Coverage (flags {a:#x})"),
        Cause::AbsorbNone => "consumer-origin: absorb refusal".into(),
        Cause::AttemptPayload => "consumer-origin: attempt WatchPayload/WatchUnverified".into(),
        _ => match first_producer_before(at) {
            None => {
                format!("inconclusive: {transition:?} with no producer cause inside the cutoffs")
            }
            Some(&(_, cause, a, b)) => match cause {
                Cause::ReservationExhausted => format!(
                    "ingress retained-capacity exhaustion (refused at occupancy {a}), taken by {transition:?}"
                ),
                Cause::NativeOverflow => {
                    format!("native overflow (error {a}, bytes {b}), taken by {transition:?}")
                }
                Cause::NativeDecode => {
                    format!("native decode ({a} bytes), taken by {transition:?}")
                }
                Cause::NativeFatal => {
                    format!("native fatal (status {a:#x}, line {b}), taken by {transition:?}")
                }
                other => format!("ingress {other:?} (count {b}), taken by {transition:?}"),
            },
        },
    }
}

/// The losses inside an interval, counted per cause; every category is kept.
pub(crate) fn per_cause(interval: &Interval) -> Vec<(Cause, usize)> {
    Cause::ALL
        .iter()
        .filter_map(|&c| {
            let n = interval
                .records
                .iter()
                .filter(|(_, r)| matches!(r, Record::Loss { cause, .. } if *cause == c))
                .count();
            (n > 0).then_some((c, n))
        })
        .collect()
}

const CAPACITY: usize = 1 << 16;
static ENABLED: AtomicBool = AtomicBool::new(false);
static COLLECTOR: OnceLock<Collector> = OnceLock::new();
static RELEASE: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Allocates the storage and enables collection; called by the diagnostic before its session starts.
pub(crate) fn enable() -> &'static Collector {
    let collector = COLLECTOR.get_or_init(|| Collector::new(CAPACITY));
    ENABLED.store(true, Ordering::Release);
    collector
}

pub(crate) fn disable() {
    ENABLED.store(false, Ordering::Release);
}

fn active() -> Option<&'static Collector> {
    ENABLED
        .load(Ordering::Acquire)
        .then(|| COLLECTOR.get())
        .flatten()
}

pub(crate) fn raised(cause: Cause, a: u64, b: u64) {
    if let Some(c) = active() {
        c.record(Record::Loss { cause, a, b });
    }
}

/// A record offered to the ingress before any bound, native or name-only.
pub(crate) fn offered(native: bool) {
    if let Some(c) = active() {
        if native {
            &c.offered_native
        } else {
            &c.offered_name_only
        }
        .fetch_add(1, Ordering::AcqRel);
    }
}

/// A batch the channel accepted.
pub(crate) fn accepted() {
    if let Some(c) = active() {
        c.accepted.fetch_add(1, Ordering::AcqRel);
    }
}

/// The retained reservations just after one was acquired.
pub(crate) fn occupancy(retained: usize) {
    if let Some(c) = active() {
        c.high_water.fetch_max(retained, Ordering::AcqRel);
    }
}

/// A dequeued completion; its ordinal, for [decoded].
pub(crate) fn completion(
    key: usize,
    generation: u64,
    bytes: u32,
    error: u32,
    retired: bool,
    stale: bool,
) -> Option<usize> {
    active().map(|c| {
        c.record(Record::Completion {
            key: key as u64,
            generation,
            bytes,
            error,
            retired,
            stale,
        })
    })
}

pub(crate) fn decoded(completion: Option<usize>, records: Option<usize>) {
    if let (Some(c), Some(completion)) = (active(), completion) {
        c.record(Record::Decoded {
            completion: completion as u64,
            records: records.map(|n| n as u64),
        });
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

/// The cutoff now, when collection is enabled.
pub(crate) fn mark() -> Option<usize> {
    active().map(Collector::mark)
}

/// Records the release-sampling cutoff (after a phase's operations and checks, before its hold is released); nothing
/// when collection is disabled.
pub(crate) fn mark_release() {
    if let Some(c) = active() {
        RELEASE.store(c.mark(), Ordering::Release);
    }
}

pub(crate) fn release_mark() -> Option<usize> {
    Some(RELEASE.load(Ordering::Acquire)).filter(|&m| m != usize::MAX)
}

pub(crate) fn collector() -> Option<&'static Collector> {
    COLLECTOR.get()
}

/// Review 93 self-checks: capture saturation, gaps, cutoffs and incompleteness, and the classification rules, on a
/// local collector (the global one stays disabled).
#[cfg(test)]
mod tests {
    use super::*;

    fn loss(cause: Cause, a: u64) -> Record {
        Record::Loss { cause, a, b: 0 }
    }

    #[test]
    fn capture_saturates_into_counted_gaps_and_reads_between_cutoffs() {
        let c = Collector::new(4);
        c.record(loss(Cause::Rescan, 0));
        c.record(loss(Cause::TakeLoss, 0));
        let arm = c.mark();
        for _ in 0..3 {
            c.record(loss(Cause::ChannelFull, 0));
        }
        let end = c.mark();
        c.record(loss(Cause::Coverage, 0));
        assert_eq!((arm, end), (2, 5));
        let before = c.read(0, arm);
        assert_eq!(before.records.len(), 2);
        assert!(!before.gap && before.incomplete.is_empty());
        let phase = c.read(arm, end);
        assert_eq!(
            phase.records.iter().map(|(at, _)| *at).collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(
            phase.gap,
            "the record past the slots is a gap inside the cutoffs"
        );
        assert!(classify(&phase).starts_with("inconclusive: capture gap true"));
        assert_eq!(c.gaps.load(Ordering::Acquire), 2);
    }

    #[test]
    fn an_unpublished_slot_inside_the_cutoffs_is_incomplete() {
        let c = Collector::new(8);
        let claimed = c.claim();
        c.record(loss(Cause::ReservationExhausted, 256));
        c.record(loss(Cause::TakeLoss, 0));
        let interval = c.read(0, c.mark());
        assert_eq!(interval.incomplete, [claimed]);
        assert!(classify(&interval).starts_with("inconclusive"));
        c.publish(claimed, loss(Cause::Rescan, 0));
        assert!(c.read(0, c.mark()).incomplete.is_empty());
    }

    #[test]
    fn completions_and_their_decoding_round_trip() {
        let c = Collector::new(4);
        let at = c.record(Record::Completion {
            key: 3,
            generation: 9,
            bytes: 4096,
            error: 0,
            retired: false,
            stale: true,
        });
        c.record(Record::Decoded {
            completion: at as u64,
            records: Some(17),
        });
        c.record(Record::Decoded {
            completion: at as u64,
            records: None,
        });
        let interval = c.read(0, c.mark());
        assert_eq!(
            interval.records.iter().map(|(_, r)| *r).collect::<Vec<_>>(),
            [
                Record::Completion {
                    key: 3,
                    generation: 9,
                    bytes: 4096,
                    error: 0,
                    retired: false,
                    stale: true
                },
                Record::Decoded {
                    completion: 0,
                    records: Some(17)
                },
                Record::Decoded {
                    completion: 0,
                    records: None
                },
            ]
        );
    }

    #[test]
    fn the_classification_rules() {
        let class = |before: &[Record], phase: &[Record]| {
            let c = Collector::new(16);
            for r in before {
                c.record(*r);
            }
            let arm = c.mark();
            for r in phase {
                c.record(*r);
            }
            classify(&c.read(arm, c.mark()))
        };
        let exhausted = loss(Cause::ReservationExhausted, 256);
        assert_eq!(class(&[], &[]), "no loss");
        assert!(
            class(&[], &[exhausted, exhausted, loss(Cause::TakeLoss, 0)])
                .starts_with("ingress retained-capacity exhaustion (refused at occupancy 256)")
        );
        assert!(
            class(
                &[],
                &[
                    loss(Cause::NativeOverflow, 0),
                    exhausted,
                    loss(Cause::TakeLoss, 0)
                ]
            )
            .starts_with("native overflow"),
            "the first producer cause by ordinal decides"
        );
        assert!(
            class(
                &[],
                &[loss(Cause::NativeDecode, 8), loss(Cause::CutLoss, 0)]
            )
            .starts_with("native decode")
        );
        assert!(
            class(&[exhausted], &[loss(Cause::TakeLoss, 0)]).starts_with("inconclusive"),
            "a producer cause before the arm does not explain a phase loss"
        );
        assert!(class(&[], &[loss(Cause::TakeLoss, 0)]).starts_with("inconclusive"));
        assert!(
            class(&[], &[loss(Cause::TakeLoss, 0), exhausted]).starts_with("inconclusive"),
            "a producer cause after the transition does not explain it"
        );
        assert_eq!(
            class(&[], &[loss(Cause::Coverage, 1 | 8)]),
            "consumer-origin: Coverage (flags 0x9)",
            "a witnessed coverage transition needs no producer cause"
        );
        assert!(class(&[], &[exhausted]).starts_with("inconclusive: producer loss"));
        assert!(
            class(&[], &[loss(Cause::HandoffDiscard, 0)]).starts_with("no loss"),
            "a handoff discard sets no loss"
        );
    }
}
