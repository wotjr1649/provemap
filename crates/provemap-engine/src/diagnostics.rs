//! Opt-in local measurements. Call sites supply only fixed labels and typed measurements.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RECORD_CAPACITY: usize = 128;
const EXIT_DRAIN: Duration = Duration::from_millis(250);

static OUTPUT: OnceLock<Option<Output>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn enable_from_env() {
    if std::env::var_os("PROVEMAP_INDEX_DIAGNOSTICS").is_some_and(|value| value == "1") {
        OUTPUT.get_or_init(|| stderr_file().and_then(Output::new).ok());
    }
}

pub fn enabled() -> bool {
    output().is_some()
}

/// Call after the writer and the MCP workers have stopped. A blocked sink cannot delay process exit past EXIT_DRAIN.
pub fn shutdown() {
    if let Some(output) = output() {
        output.finish(EXIT_DRAIN);
    }
}

/// Reports a CLI failure through the diagnostic output worker when it is active.
pub fn shutdown_after_failure(reason: Option<crate::data_dir::Reason>) -> bool {
    let Some(output) = output() else {
        return false;
    };
    let _ = output
        .control
        .failure
        .set(reason.map_or("operation failed", |reason| reason.as_str()));
    output.finish(EXIT_DRAIN);
    true
}

fn output() -> Option<&'static Output> {
    OUTPUT.get().and_then(Option::as_ref)
}

#[cfg(windows)]
fn stderr_file() -> io::Result<File> {
    use std::os::windows::io::AsHandle;
    Ok(File::from(io::stderr().as_handle().try_clone_to_owned()?))
}

#[cfg(unix)]
fn stderr_file() -> io::Result<File> {
    use std::os::fd::AsFd;
    Ok(File::from(io::stderr().as_fd().try_clone_to_owned()?))
}

struct Record {
    event: &'static str,
    stamp: Stamp,
    fields: Value,
}

#[derive(Default)]
struct Control {
    stopping: AtomicBool,
    abandoned: AtomicBool,
    dropped: AtomicU64,
    failure: OnceLock<&'static str>,
}

struct Output {
    records: SyncSender<Option<Record>>,
    control: Arc<Control>,
    writer: Mutex<Option<Writer>>,
}

struct Writer {
    done: Receiver<()>,
    thread: JoinHandle<()>,
}

impl Output {
    fn new(sink: impl Write + Send + 'static) -> io::Result<Self> {
        let epoch = Instant::now();
        let (records, pending) = mpsc::sync_channel(RECORD_CAPACITY);
        let (done, finished) = mpsc::channel();
        let control = Arc::new(Control::default());
        let state = Arc::clone(&control);
        let thread = thread::Builder::new()
            .name("provemap-diagnostic-output".into())
            .spawn(move || {
                let _ = write_records(sink, epoch, pending, &state);
                let _ = done.send(());
            })?;
        Ok(Self {
            records,
            control,
            writer: Mutex::new(Some(Writer {
                done: finished,
                thread,
            })),
        })
    }

    fn send(&self, record: Record) {
        if !self.control.stopping.load(Ordering::Acquire)
            && self.records.try_send(Some(record)).is_err()
        {
            self.control.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn finish(&self, timeout: Duration) {
        let writer = self.writer.lock().expect("diagnostic writer lock").take();
        if let Some(writer) = writer {
            self.control.stopping.store(true, Ordering::Release);
            // Wake an idle writer. If its queue is full, it sees stopping after the next write.
            let _ = self.records.try_send(None);
            if writer.done.recv_timeout(timeout).is_err() {
                self.control.abandoned.store(true, Ordering::Release);
            }
            if writer.thread.is_finished() {
                let _ = writer.thread.join();
            }
        }
    }
}

fn write_records(
    mut sink: impl Write,
    epoch: Instant,
    input: Receiver<Option<Record>>,
    control: &Control,
) -> io::Result<()> {
    fn write(sink: &mut impl Write, epoch: Instant, record: Record) -> io::Result<()> {
        let body = json!({
            "schema": 1,
            "pid": std::process::id(),
            "event": record.event,
            "elapsed_ns": record.stamp.instant.saturating_duration_since(epoch).as_nanos() as u64,
            "unix_ns": record.stamp.unix_ns,
            "data": record.fields
        });
        sink.write_all(format!("provemap-index-diagnostic {body}\n").as_bytes())
    }

    while let Ok(Some(record)) = input.recv() {
        if control.abandoned.load(Ordering::Acquire) {
            return Ok(());
        }
        write(&mut sink, epoch, record)?;
        if control.stopping.load(Ordering::Acquire) {
            for pending in input.try_iter().flatten() {
                if control.abandoned.load(Ordering::Acquire) {
                    return Ok(());
                }
                write(&mut sink, epoch, pending)?;
            }
            break;
        }
    }
    if control.stopping.load(Ordering::Acquire)
        && !control.abandoned.load(Ordering::Acquire)
        && let Some(failure) = control.failure.get()
    {
        sink.write_all(format!("provemap: {failure}\n").as_bytes())?;
        if control.abandoned.load(Ordering::Acquire) {
            return Ok(());
        }
        write(
            &mut sink,
            epoch,
            Record {
                event: "cli_error",
                stamp: Stamp::capture(),
                fields: json!({"outcome": "error"}),
            },
        )?;
    }
    if control.stopping.load(Ordering::Acquire) && !control.abandoned.load(Ordering::Acquire) {
        write(
            &mut sink,
            epoch,
            Record {
                event: "trace_end",
                stamp: Stamp::capture(),
                fields: json!({"dropped_records": control.dropped.load(Ordering::Relaxed)}),
            },
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
pub struct Stamp {
    instant: Instant,
    unix_ns: Option<u64>,
}

impl Stamp {
    pub fn now() -> Option<Self> {
        enabled().then(Self::capture)
    }

    fn capture() -> Self {
        Self {
            instant: Instant::now(),
            unix_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| d.as_nanos().try_into().ok()),
        }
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
    if let Some(output) = output() {
        output.send(Record {
            event,
            stamp,
            fields,
        });
    }
}

pub(crate) fn dispatched<T>(
    submitted: Option<Instant>,
    work: impl FnOnce() -> T,
) -> (T, Option<u64>) {
    let wait = submitted.map(|at| at.elapsed().as_nanos() as u64);
    (work(), wait)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_diagnostics_dispatch_stops_at_worker_entry() {
        let submitted = Instant::now();
        let (body_entered, wait) = dispatched(Some(submitted), || {
            let entered = Instant::now();
            while Instant::now() == entered {
                std::hint::spin_loop();
            }
            entered
        });
        assert!(wait.unwrap() as u128 <= body_entered.duration_since(submitted).as_nanos());
        assert_eq!(dispatched(None, || 7), (7, None));
    }

    #[test]
    fn index_diagnostics_failure_does_not_block_on_full_output() {
        struct PausedSink {
            gate: Option<(mpsc::Sender<()>, Receiver<()>)>,
            bytes: Arc<Mutex<Vec<u8>>>,
            closed: mpsc::Sender<()>,
        }
        impl Write for PausedSink {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if let Some((entered, resume)) = self.gate.take() {
                    entered.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(2)).unwrap();
                }
                self.bytes.lock().unwrap().extend_from_slice(data);
                Ok(data.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Drop for PausedSink {
            fn drop(&mut self) {
                let _ = self.closed.send(());
            }
        }

        for can_drain in [false, true] {
            let bytes = Arc::new(Mutex::new(Vec::new()));
            let (at_write, waiting) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            let (closed, finished) = mpsc::channel();
            let output = Output::new(PausedSink {
                gate: Some((at_write, resume)),
                bytes: Arc::clone(&bytes),
                closed,
            })
            .unwrap();
            let record = || Record {
                event: "fixture",
                stamp: Stamp::capture(),
                fields: json!({}),
            };
            output.send(record());
            waiting.recv_timeout(Duration::from_secs(2)).unwrap();
            for _ in 0..=RECORD_CAPACITY {
                output.send(record());
            }
            assert_eq!(output.control.dropped.load(Ordering::Relaxed), 1);
            output.control.failure.set("operation failed").unwrap();
            if can_drain {
                release.send(()).unwrap();
                output.finish(Duration::from_secs(2));
            } else {
                output.finish(Duration::ZERO);
                assert!(output.control.abandoned.load(Ordering::Acquire));
                release.send(()).unwrap();
            }
            finished.recv_timeout(Duration::from_secs(2)).unwrap();
            let bytes = bytes.lock().unwrap();
            let text = std::str::from_utf8(&bytes).unwrap();
            if can_drain {
                let lines: Vec<_> = text.lines().collect();
                assert_eq!(lines.len(), RECORD_CAPACITY + 4);
                assert_eq!(lines[RECORD_CAPACITY + 1], "provemap: operation failed");
                let parse = |line: &str| -> Value {
                    serde_json::from_str(line.strip_prefix("provemap-index-diagnostic ").unwrap())
                        .unwrap()
                };
                assert_eq!(parse(lines[RECORD_CAPACITY + 2])["event"], "cli_error");
                let terminal = parse(lines[RECORD_CAPACITY + 3]);
                assert_eq!(terminal["event"], "trace_end");
                assert_eq!(terminal["data"]["dropped_records"], 1);
            } else {
                assert_eq!(text.lines().count(), 1);
                assert!(!text.contains("trace_end"));
            }
        }
    }
}
