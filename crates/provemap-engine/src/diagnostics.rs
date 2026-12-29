//! Opt-in local measurements. Call sites supply only fixed labels and typed measurements.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static EPOCH: OnceLock<Instant> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn enable_from_env() {
    if std::env::var_os("PROVEMAP_INDEX_DIAGNOSTICS").is_some_and(|value| value == "1") {
        EPOCH.get_or_init(Instant::now);
    }
}

pub fn enabled() -> bool {
    EPOCH.get().is_some()
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
pub struct Stamp {
    instant: Instant,
    unix_ns: Option<u64>,
}

impl Stamp {
    pub fn now() -> Option<Self> {
        enabled().then(|| Self {
            instant: Instant::now(),
            unix_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| d.as_nanos().try_into().ok()),
        })
    }

    pub fn unix_ns(self) -> Option<u64> {
        self.unix_ns
    }

    pub fn elapsed_ns(self) -> u64 {
        self.instant.elapsed().as_nanos() as u64
    }

    pub fn since_ns(self, start: Self) -> u64 {
        self.instant
            .saturating_duration_since(start.instant)
            .as_nanos() as u64
    }
}

pub fn emit(event: &'static str, stamp: Stamp, fields: Value) {
    let Some(epoch) = EPOCH.get() else {
        return;
    };
    let record = json!({
        "schema": 1,
        "pid": std::process::id(),
        "event": event,
        "elapsed_ns": stamp.instant.saturating_duration_since(*epoch).as_nanos() as u64,
        "unix_ns": stamp.unix_ns,
        "data": fields
    });
    let _ = writeln!(io::stderr().lock(), "provemap-index-diagnostic {record}");
}

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn graph_epoch(epoch: &str) -> Option<&str> {
    (epoch.len() == 16 && epoch.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(epoch)
}

#[derive(Default)]
struct Metrics {
    id: u64,
    phases: BTreeMap<&'static str, u64>,
    counts: BTreeMap<&'static str, u64>,
}

thread_local! {
    static METRICS: RefCell<Vec<Metrics>> = const { RefCell::new(Vec::new()) };
}

pub fn activity_id() -> Option<u64> {
    METRICS.with_borrow(|stack| stack.last().map(|metrics| metrics.id))
}

pub struct Activity {
    event: &'static str,
    start: Stamp,
    parent_id: Option<u64>,
    fields: Value,
}

impl Activity {
    pub fn start(event: &'static str) -> Option<Self> {
        let start = Stamp::now()?;
        let parent_id = activity_id();
        METRICS.with_borrow_mut(|stack| {
            stack.push(Metrics {
                id: next_id(),
                ..Metrics::default()
            });
        });
        Some(Self {
            event,
            start,
            parent_id,
            fields: json!({"outcome": "error"}),
        })
    }

    pub fn finish(&mut self, fields: Value) {
        self.fields = fields;
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        let Some(end) = Stamp::now() else { return };
        let metrics = METRICS.with_borrow_mut(|stack| stack.pop().expect("active measurements"));
        emit(
            self.event,
            end,
            json!({
                "id": metrics.id,
                "parent_id": self.parent_id,
                "start_unix_ns": self.start.unix_ns(),
                "duration_ns": end.since_ns(self.start),
                "phases_ns": metrics.phases,
                "counts": metrics.counts,
                "result": self.fields
            }),
        );
    }
}

pub struct Phase {
    name: &'static str,
    start: Instant,
}

pub fn phase(name: &'static str) -> Option<Phase> {
    (enabled() && activity_id().is_some()).then(|| Phase {
        name,
        start: Instant::now(),
    })
}

impl Drop for Phase {
    fn drop(&mut self) {
        add_time(self.name, self.start.elapsed().as_nanos() as u64);
    }
}

pub fn add_time(name: &'static str, nanoseconds: u64) {
    add(|metrics| &mut metrics.phases, name, nanoseconds);
}

pub fn count(name: &'static str, number: u64) {
    add(|metrics| &mut metrics.counts, name, number);
}

fn add(
    table: impl FnOnce(&mut Metrics) -> &mut BTreeMap<&'static str, u64>,
    name: &'static str,
    number: u64,
) {
    if enabled() {
        METRICS.with_borrow_mut(|stack| {
            if let Some(metrics) = stack.last_mut() {
                *table(metrics).entry(name).or_default() += number;
            }
        });
    }
}
