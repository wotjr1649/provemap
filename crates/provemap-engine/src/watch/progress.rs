//! Review 97 §5 (test-only): the counters of the W1 progress diagnostic, which runs W1's unchanged route under the same
//! caps and gates to show where it is when its child bound is reached.
//!
//! The counters stay off unless the diagnostic calls [enable]. Then every hook is a few atomic loads and stores, with no
//! lock, allocation, formatting or output. A disabled hook changes nothing; an enabled one makes the run an instrumented
//! reproduction. Only the [Reporter] thread formats and writes: it samples the counters and the WAL file length, without
//! SQLite, and flushes one line to stderr about every five seconds. A sample's fields are read one by one, so it is a
//! diagnostic sample, not a consistent snapshot.
#![cfg_attr(not(windows), allow(dead_code))] // The W1 diagnostic is Windows-only.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// W1's route stages, in order.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Stage {
    Start,
    StartupSettle,
    Baseline,
    Absence,
    SubphaseSettle,
    GroupSettle,
    Rewrite,
    RewriteSettle,
    HeldEnd,
    PinCommit,
    Released,
    ReleasedSettle,
    Reset,
    Cleanup,
}

const STAGES: [&str; 14] = [
    "start",
    "startup settle",
    "baseline",
    "absence phase",
    "subphase settle",
    "group settle",
    "rewrite and audit",
    "rewrite settle",
    "held end scan",
    "pin commit",
    "released replace",
    "released settle",
    "reset check",
    "cleanup",
];

/// The counters, indexed by the constants below.
static C: [AtomicU64; 25] = [const { AtomicU64::new(0) }; 25];
const STAGE: usize = 0;
const STAGE_AT: usize = 1;
const WAVE: usize = 2;
const GROUP: usize = 3;
const PART: usize = 4;
const PHASES: usize = 5;
const AUDIT_COMMITS: usize = 6;
const AUDIT_EXTENT: usize = 7;
const PINNED: usize = 8;
const CP_ENTERED: usize = 9;
const CP_RETURNED: usize = 10;
const CP_DEFERRED: usize = 11;
const CP_ERRORS: usize = 12;
const RS_ISSUED: usize = 13;
const RS_RETURNED: usize = 14;
const RS_DONE: usize = 15;
const RS_BUSY_ROW: usize = 16;
const RS_BUSY_ERROR: usize = 17;
const RS_ERRORS: usize = 18;
const RS_LAST_AT: usize = 19;
const RS_LAST_NS: usize = 20;
const RS_MAX_NS: usize = 21;
const RS_TOTAL_NS: usize = 22;
const RS_LAST_RESULT: usize = 23;
const RELEASED_AT: usize = 24;

fn get(i: usize) -> u64 {
    C[i].load(Ordering::SeqCst)
}

fn set(i: usize, v: u64) {
    C[i].store(v, Ordering::SeqCst);
}

fn add(i: usize) {
    C[i].fetch_add(1, Ordering::SeqCst);
}

/// Nanoseconds since [enable], or `None` while disabled.
fn now() -> Option<u64> {
    if !ENABLED.load(Ordering::SeqCst) {
        return None;
    }
    EPOCH.get().map(|e| e.elapsed().as_nanos() as u64)
}

/// Resets the counters and turns them on (before the session starts).
pub(crate) fn enable() {
    EPOCH.get_or_init(Instant::now);
    for c in &C {
        c.store(0, Ordering::SeqCst);
    }
    ENABLED.store(true, Ordering::SeqCst);
}

pub(crate) fn disable() {
    ENABLED.store(false, Ordering::SeqCst);
}

/// The test thread enters `stage` at wave `wave`, outer group `group` and part `part` (first target indices).
pub(crate) fn stage(stage: Stage, wave: usize, group: usize, part: usize) {
    if let Some(t) = now() {
        for (i, v) in [(WAVE, wave), (GROUP, group), (PART, part)] {
            set(i, v as u64);
        }
        set(STAGE, stage as u64);
        set(STAGE_AT, t);
    }
}

/// An absence phase returned; the audit has decoded `commits` commits up to WAL offset `extent`.
pub(crate) fn phase_done(commits: usize, extent: u64) {
    if now().is_some() {
        add(PHASES);
        audit(commits, extent);
    }
}

pub(crate) fn audit(commits: usize, extent: u64) {
    if now().is_some() {
        set(AUDIT_COMMITS, commits as u64);
        set(AUDIT_EXTENT, extent);
    }
}

/// The explicit pin is held (`true`) or was committed and dropped.
pub(crate) fn pinned(held: bool) {
    if let Some(t) = now() {
        set(PINNED, u64::from(held));
        if !held {
            set(RELEASED_AT, t);
        }
    }
}

/// The writer entered its post-commit checkpoint maintenance (`Writer::checkpoint`).
pub(crate) fn checkpoint_entered() {
    if now().is_some() {
        add(CP_ENTERED);
    }
}

/// The maintenance returned: `Ok(true)` deferred, `Ok(false)` not needed or done, `Err` failed.
pub(crate) fn checkpoint_returned<E>(result: &Result<bool, E>) {
    if now().is_some() {
        add(CP_RETURNED);
        match result {
            Ok(true) => add(CP_DEFERRED),
            Ok(false) => {}
            Err(_) => add(CP_ERRORS),
        }
    }
}

/// `PRAGMA wal_checkpoint(RESTART)` is about to run; returns its start for [restart_returned].
pub(crate) fn restart_entered() -> Option<u64> {
    let t = now()?;
    set(RS_LAST_AT, t);
    add(RS_ISSUED);
    Some(t)
}

/// What a RESTART returned: 0 done, 1 its busy column was set, 2 SQLITE_BUSY or SQLITE_LOCKED, 3 another error.
pub(crate) fn outcome(result: &rusqlite::Result<i64>) -> u64 {
    match result {
        Ok(0) => 0,
        Ok(_) => 1,
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            2
        }
        Err(_) => 3,
    }
}

pub(crate) fn restart_returned(started: Option<u64>, result: &rusqlite::Result<i64>) {
    let (Some(started), Some(t)) = (started, now()) else {
        return;
    };
    let took = t.saturating_sub(started);
    let kind = outcome(result);
    add([RS_DONE, RS_BUSY_ROW, RS_BUSY_ERROR, RS_ERRORS][kind as usize]);
    set(RS_LAST_RESULT, kind);
    set(RS_LAST_NS, took);
    C[RS_MAX_NS].fetch_max(took, Ordering::SeqCst);
    C[RS_TOTAL_NS].fetch_add(took, Ordering::SeqCst);
    add(RS_RETURNED);
}

/// One sample line: the counters at `t` ns since [enable] and the WAL length `wal`.
fn line(t: u64, wal: Option<u64>) -> String {
    let s = |ns: u64| format!("{:.3}", ns as f64 / 1e9);
    let (issued, returned) = (get(RS_ISSUED), get(RS_RETURNED));
    let released = get(RELEASED_AT);
    format!(
        "W1 progress sample at {} s: stage {:?} for {} s (wave {}, group {}, part {}); {} absence phases done; audit {} commits, extent {}; pin {}; WAL {}; checkpoints entered {}, returned {}, deferred {}, failed {}; RESTART issued {}, returned {} (done {}, busy column {}, busy error {}, other error {}), in flight {}, last issued {} s ago, last {} s with result {}, max {} s, total {} s",
        s(t),
        STAGES.get(get(STAGE) as usize).unwrap_or(&"?"),
        s(t.saturating_sub(get(STAGE_AT))),
        get(WAVE),
        get(GROUP),
        get(PART),
        get(PHASES),
        get(AUDIT_COMMITS),
        get(AUDIT_EXTENT),
        if get(PINNED) == 1 {
            "held".to_string()
        } else if released > 0 {
            format!("released at {} s", s(released))
        } else {
            "not held".to_string()
        },
        wal.map_or("unreadable".to_string(), |w| format!("{w} bytes")),
        get(CP_ENTERED),
        get(CP_RETURNED),
        get(CP_DEFERRED),
        get(CP_ERRORS),
        issued,
        returned,
        get(RS_DONE),
        get(RS_BUSY_ROW),
        get(RS_BUSY_ERROR),
        get(RS_ERRORS),
        issued.saturating_sub(returned),
        if issued > 0 {
            s(t.saturating_sub(get(RS_LAST_AT)))
        } else {
            "-".into()
        },
        s(get(RS_LAST_NS)),
        get(RS_LAST_RESULT),
        s(get(RS_MAX_NS)),
        s(get(RS_TOTAL_NS)),
    )
}

/// The joined sampling thread: one line on start, about every five seconds, and on [Reporter::stop].
pub(crate) struct Reporter {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl Reporter {
    /// Starts sampling; `wal` is the WAL file whose length is read with file metadata.
    pub(crate) fn start(wal: PathBuf) -> Reporter {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let sample = || {
                let t = EPOCH.get().map_or(0, |e| e.elapsed().as_nanos() as u64);
                eprintln!("{}", line(t, std::fs::metadata(&wal).ok().map(|m| m.len())));
            };
            let mut next = Instant::now();
            while !stopped.load(Ordering::SeqCst) {
                if Instant::now() >= next {
                    sample();
                    next += Duration::from_secs(5);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            sample();
        });
        Reporter { stop, thread }
    }

    /// Stops and joins the thread after its last sample; a panic in it becomes the error.
    pub(crate) fn stop(self) -> Result<(), String> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread
            .join()
            .map_err(|_| "the progress reporter panicked".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review 97 self-check: the RESTART outcomes are told apart, and the reporter stops and joins.
    #[test]
    fn restart_outcomes_and_the_reporter_join() {
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            None,
        );
        let other = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
            None,
        );
        assert_eq!(
            [
                outcome(&Ok(0)),
                outcome(&Ok(1)),
                outcome(&Err(busy)),
                outcome(&Err(other))
            ],
            [0, 1, 2, 3]
        );
        assert!(line(0, None).starts_with("W1 progress sample at 0.000 s"));
        let reporter = Reporter::start(PathBuf::from("no-such-graph.db-wal"));
        assert_eq!(reporter.stop(), Ok(()));
    }
}
