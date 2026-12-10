//! A1 W1 (stage-4 A1 plan r2, delta for S7f answering review 77): the item-10 metadata-only WAL workload, written again
//! as a lib test with the same constants and gates, where each held group's targets are replaced by fresh staging names
//! renamed over them while the consumer is held at `Waiting`, in fixed held subphases of 8 targets settled one at a
//! time (the owner-approved workload revision after review 92). Each staging name is an absence duty; the claim is
//! committed verified-absence coverage per staging identity of each phase, read from the WAL audit at the consumer's
//! `Written` holds, with zero content reads at any staging path. The unchanged `tests/wal_audit` and
//! `tests/wal_observer` modules are included as they are. The workload runs in a child process of this test binary,
//! because the observer registers a default VFS process-wide.

use super::loss_provenance;
use super::native::tests::{Session, fixture, ready_and_idle, recording};
use super::native::{Hooks, file_id_info, open_for_identity};
use super::progress::{self, Stage};
use super::trace::{self, WatchTrace};
use crate::confine::Root;
use crate::index::path_identity;
use crate::store::{Reader, WAL_CHECKPOINT_BYTES};
use crate::test_fixtures::{ChildCase, child_test, run_child_within, validate};
use rusqlite::Connection;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../tests/wal_audit/mod.rs"]
mod wal_audit;
#[allow(dead_code, unused_imports)]
#[path = "../../tests/wal_observer/mod.rs"]
mod wal_observer;

use wal_audit::State;

const CONTENT: i64 = 1;
const FILE_TARGET: i64 = 2;

/// The W1 hold: the emitter (the loop thread, where the trace is installed) holds the first `Waiting` after `ARMED`
/// is set, and every `Written` while `PHASE` is set, recording each held event's ordinal among the
/// `Waiting` and `Written` events; the collector counts the same events and acknowledges exactly those
/// ordinals. The holds the test acts in are therefore the ones the loop took.
static ARMED: AtomicBool = AtomicBool::new(false);
static PHASE: AtomicBool = AtomicBool::new(false);
static EMITTED: AtomicUsize = AtomicUsize::new(0);
static COLLECTED: AtomicUsize = AtomicUsize::new(0);
static HELD: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());

fn w1_held(event: &WatchTrace) -> bool {
    let written = matches!(event, WatchTrace::Written { .. });
    if !written && !matches!(event, WatchTrace::Waiting { .. }) {
        return false;
    }
    if trace::installed() {
        let n = EMITTED.fetch_add(1, Ordering::SeqCst) + 1;
        let hold = if written {
            PHASE.load(Ordering::SeqCst)
        } else {
            ARMED.swap(false, Ordering::SeqCst)
        };
        if hold {
            HELD.lock().unwrap().insert(n);
        }
        hold
    } else {
        let n = COLLECTED.fetch_add(1, Ordering::SeqCst) + 1;
        HELD.lock().unwrap().remove(&n)
    }
}

/// What one absence phase recorded: the audited commits from its `Waiting` hold on, its events, each held `Written`
/// (its index in `events` and how many commits were audited at its hold), and the content reads from the arm to the last
/// held `Written`.
#[derive(Default)]
struct PhaseObs {
    commits: Vec<State>,
    events: Vec<WatchTrace>,
    holds: Vec<(usize, usize)>,
    reads: Vec<String>,
}

/// The commit-class discriminator for one staging identity, its five checks in order; the first that fails is returned.
fn discriminate(obs: &PhaseObs, identity: &str, rel: &str) -> Result<(), String> {
    if let Some(at) = obs.commits.iter().position(|c| c.recovery) {
        return Err(format!(
            "check 1: audited commit {at} of {} of the phase holds watch_recovery_pending",
            obs.commits.len()
        ));
    }
    if obs.events.iter().any(|e| {
        matches!(
            e,
            WatchTrace::Written {
                recovery: Some(true),
                ..
            }
        )
    }) {
        return Err("check 1: a Written { recovery: Some(true) } in the phase".into());
    }
    let Some(registered) = obs.commits.iter().position(|c| {
        c.debt
            .get(identity)
            .is_some_and(|(_, roles)| roles & (CONTENT | FILE_TARGET) != 0)
    }) else {
        return Err(
            "check 2: no audited commit holds its debt row with Content or FileTarget".into(),
        );
    };
    let Some(audited) = obs.events.iter().enumerate().find_map(|(at, e)| match e {
        WatchTrace::AbsenceCovered { identities } if identities.iter().any(|i| i == identity) => {
            obs.holds
                .iter()
                .find(|(held, _)| *held == at + 1)
                .map(|(_, audited)| *audited)
        }
        _ => None,
    }) else {
        return Err("check 3: no AbsenceCovered naming it followed by the held Written".into());
    };
    let gone =
        (registered + 1..obs.commits.len()).find(|&c| !obs.commits[c].debt.contains_key(identity));
    if audited == 0 || gone != Some(audited - 1) {
        return Err(format!(
            "check 4: the newest audited commit at that hold is {:?}, registered at {registered}, first gone at {gone:?}",
            audited.checked_sub(1)
        ));
    }
    if obs.reads.iter().any(|r| r == rel) {
        return Err("check 5: a content read at its path".into());
    }
    Ok(())
}

fn object_id(path: &Path) -> [u8; 16] {
    file_id_info(&open_for_identity(path).unwrap())
        .unwrap()
        .FileId
        .Identifier
}

fn open_db(dir: &Path, vfs: usize) -> Connection {
    let conn = Connection::open(dir.join("graph.db")).unwrap();
    wal_observer::check_connection(&conn, vfs);
    conn
}

/// The source names of the metadata-only workload.
fn metadata_names() -> Vec<String> {
    (0..1024)
        .map(|i| format!("{i:04}-{}.toy", "m".repeat(48)))
        .collect()
}

/// The settle conditions of one snapshot (as the item-10 driver evaluates them).
struct Assessment {
    ready: bool,
    debt: i64,
    missing: usize,
    mismatched: usize,
    report: String,
}

impl Assessment {
    fn settled(&self) -> bool {
        self.ready && self.debt == 0 && self.missing == 0 && self.mismatched == 0
    }
}

fn assess(
    conn: &Connection,
    names: &[String],
    ids: Option<&[[u8; 16]]>,
) -> crate::store::Result<Assessment> {
    use rusqlite::OptionalExtension;
    let ready = crate::store::completion(conn)?.index_state() == "ready";
    let debt: i64 = conn.query_row("SELECT count(*) FROM native_debt", [], |r| r.get(0))?;
    let markers: Vec<(String, Option<String>)> = conn
        .prepare(
            "SELECT key, substr(CAST(value AS TEXT), 1, 200) FROM meta WHERE key IN ('watch_recovery_pending', \
             'watch_stat_pending', 'native_map_valid', 'discovery_pending') ORDER BY key",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let (mut missing, mut mismatched) = (0, 0);
    if let Some(ids) = ids {
        let mut row = conn.prepare_cached("SELECT file_id FROM native_ids WHERE path = ?1")?;
        for (name, id) in names.iter().zip(ids) {
            match row
                .query_row([name], |r| r.get::<_, Vec<u8>>(0))
                .optional()?
            {
                Some(found) if found == id[..] => {}
                Some(_) => mismatched += 1,
                None => missing += 1,
            }
        }
    }
    Ok(Assessment {
        ready,
        debt,
        missing,
        mismatched,
        report: format!(
            "ready {ready}, native_debt {debt}, missing {missing}, mismatched {mismatched}, meta {markers:?}"
        ),
    })
}

/// The audited held interval (as W6's proof) with the scan returning the committed states.
struct Audited {
    audit: wal_audit::Audit,
    last: State,
    registrations: u64,
    coverings: u64,
    debt_bytes: u64,
    phases: u64,
}

impl Audited {
    fn scan(&mut self, what: &str) -> Result<Vec<State>, String> {
        let commits = self.audit.scan().map_err(|e| format!("{e} ({what})"))?;
        Ok(commits
            .into_iter()
            .map(|commit| {
                let (old, new) = (&self.last.debt, &commit.state.debt);
                let registered = new
                    .iter()
                    .any(|(k, (f, r))| old.get(k).is_none_or(|(of, or)| of != f || r & !or != 0));
                let covered = old
                    .iter()
                    .any(|(k, (_, or))| new.get(k).is_none_or(|(_, r)| or & !r != 0));
                self.registrations += u64::from(registered);
                self.coverings += u64::from(covered);
                if old != new {
                    self.debt_bytes += commit.bytes;
                }
                self.last = commit.state.clone();
                commit.state
            })
            .collect())
    }

    /// The commits since the last scan, outside an absence phase: an audited recovery marker stops the workload, as in
    /// W6.
    fn scan_checked(&mut self, what: &str) -> Vec<State> {
        let states = self
            .scan(what)
            .unwrap_or_else(|e| panic!("observer inconclusive: {e}"));
        assert!(
            !states.iter().any(|s| s.recovery),
            "W1 {what}: an audited commit holds watch_recovery_pending"
        );
        states
    }

    /// W6's phase evidence for the rewrite step (unchanged): every identity of `group` registered with `role` and its
    /// expected file ID, then a later commit holding none of them, within 60 s.
    fn phase(&mut self, group: &[String], ids: &[[u8; 16]], role: i64, what: &str) {
        let identities: Vec<String> = group
            .iter()
            .map(|name| crate::confine::fold_case(name))
            .collect();
        let mut seen = BTreeSet::new();
        let t0 = Instant::now();
        loop {
            for state in self.scan_checked(what) {
                if seen.len() < identities.len() {
                    for (identity, id) in identities.iter().zip(ids) {
                        if state
                            .debt
                            .get(identity)
                            .is_some_and(|(file, roles)| roles & role != 0 && file[..] == id[..])
                        {
                            seen.insert(identity);
                        }
                    }
                } else if identities.iter().all(|i| !state.debt.contains_key(i)) {
                    return;
                }
            }
            assert!(
                t0.elapsed() < Duration::from_secs(60),
                "W1 {what}: committed debt evidence unproven in 60 s: {} of {} identities registered with role {role}",
                seen.len(),
                identities.len()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// One absence phase for the group `targets` (indices from `first`): arm; at the held `Waiting` write each fresh
/// staging name and rename it over its target, check that every staging name is gone and every target exists, then
/// release; at each held `Written` scan the audit. The phase ends at the first held `Written` that shows a recovery, or
/// at which every staging identity was registered and is gone. Returns the targets' new IDs.
fn absence_phase(
    session: &Session,
    audited: &mut Audited,
    sources: &Path,
    targets: &[String],
    first: usize,
    wave: usize,
    what: &str,
) -> Vec<[u8; 16]> {
    let staged: Vec<String> = (0..targets.len())
        .map(|k| format!("w{wave:03}-g{first:04}-{k:02}-staging.toy"))
        .collect();
    let identities: Vec<String> = staged.iter().map(|s| path_identity(s)).collect();
    audited.scan_checked(&format!("{what}, before the phase"));
    let mark = session.counters.reads.lock().unwrap().len();
    let mut obs = PhaseObs::default();
    let (mut released, mut audit_error, mut ids) =
        (None::<Result<(), String>>, None::<String>, vec![]);
    let (count, done) = (Cell::new(0usize), Cell::new(false));
    crate::index::absence::diag(|| phase_marker(what, sources));
    ARMED.store(true, Ordering::SeqCst);
    let seen = session.until(
        Duration::from_secs(60),
        what,
        |_| {
            count.set(count.get() + 1);
            done.get()
        },
        &mut |event| match event {
            WatchTrace::Waiting { .. } => {
                PHASE.store(true, Ordering::SeqCst);
                let mut failed = None;
                for (k, (target, stage)) in targets.iter().zip(&staged).enumerate() {
                    let written = fs::write(sources.join(stage), format!("def f{}\n", first + k))
                        .and_then(|()| fs::rename(sources.join(stage), sources.join(target)));
                    if let Err(e) = written {
                        failed = Some(e.to_string());
                        break;
                    }
                }
                let gone = staged.iter().all(|s| {
                    matches!(fs::symlink_metadata(sources.join(s)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                });
                let present = targets.iter().all(|t| sources.join(t).is_file());
                let check = match failed {
                    Some(e) => Err(format!("an operation failed: {e}")),
                    None if !gone => Err("a staging name exists at the release".into()),
                    None if !present => Err("a target is missing at the release".into()),
                    None => Ok(()),
                };
                if check.is_ok() {
                    ids = targets
                        .iter()
                        .map(|t| object_id(&sources.join(t)))
                        .collect();
                } else {
                    PHASE.store(false, Ordering::SeqCst);
                    done.set(true);
                }
                loss_provenance::mark_release();
                released = Some(check);
            }
            WatchTrace::Written { recovery, .. } => {
                match audited.scan(what) {
                    Ok(states) => obs.commits.extend(states),
                    Err(e) => {
                        audit_error = Some(e);
                        PHASE.store(false, Ordering::SeqCst);
                        done.set(true);
                        return;
                    }
                }
                obs.holds.push((count.get(), obs.commits.len()));
                obs.reads = session.counters.reads.lock().unwrap()[mark..]
                    .iter()
                    .map(|(rel, _, _)| rel.clone())
                    .collect();
                let recovered = *recovery == Some(true) || obs.commits.iter().any(|c| c.recovery);
                let newest = obs.commits.last();
                let settled = identities.iter().all(|i| {
                    obs.commits.iter().any(|c| c.debt.contains_key(i))
                        && newest.is_some_and(|c| !c.debt.contains_key(i))
                });
                if recovered || settled {
                    PHASE.store(false, Ordering::SeqCst);
                    done.set(true);
                }
            }
            _ => {}
        },
    );
    obs.events = seen;
    match released {
        None => panic!("observer inconclusive: {what}: the armed Waiting hold was not reached"),
        Some(Err(e)) => panic!("observer inconclusive: {what}: {e}"),
        Some(Ok(())) => {}
    }
    if let Some(e) = audit_error {
        panic!("observer inconclusive: {what}: {e}");
    }
    for (stage, identity) in staged.iter().zip(&identities) {
        if let Err(check) = discriminate(&obs, identity, stage) {
            let recovery_commits: Vec<usize> = (0..obs.commits.len())
                .filter(|&c| obs.commits[c].recovery)
                .collect();
            panic!(
                "W1 RED at {check}\n{what}, staging {stage}: the Waiting hold was reached; every staging name was gone and every target present before the release; {} audited commits in the phase (with the recovery marker: {recovery_commits:?}); held Writtens (event, commits audited) {:?}; {} content reads in the phase\nevents {:?}",
                obs.commits.len(),
                obs.holds,
                obs.reads.len(),
                obs.events
            );
        }
    }
    audited.phases += 1;
    ids
}

/// W1's start: the 1,024 sources, then the session over them.
fn start_w1(sources: &Path, data: &Path) -> Session {
    for (i, name) in metadata_names().iter().enumerate() {
        fs::write(sources.join(name), format!("def f{i}\n")).unwrap();
    }
    let root = Root::new(sources).unwrap();
    Session::start(&root, data, Hooks::default(), recording, w1_held, false)
}

/// The W1 workload on `session`; its connections drop as it returns or unwinds, and [full_route] joins the session.
fn workload(sources: &Path, data: &Path, staging: &Path, vfs: usize, session: &Session) {
    const WAVES: usize = 400;
    const GROUP: usize = 64;
    // The owner-approved W1 workload revision (plan-r2-delta-w1, after review 92): each outer group's targets are held in
    // fixed subphases of 8, each settled before the next.
    const SUBPHASE: usize = 8;
    let names = metadata_names();
    let text = |i: usize| format!("def f{i}\n");
    let wal = || fs::metadata(data.join("graph.db-wal")).map_or(0, |m| m.len());
    progress::stage(Stage::StartupSettle, 0, 0, 0);
    ready_and_idle(session);
    let mut reader = Reader::open(data).unwrap();
    let mut wait = |group: &[String], ids: Option<&[[u8; 16]]>, what: &str| -> u64 {
        let t0 = Instant::now();
        loop {
            let answer = reader
                .read(|conn| {
                    wal_observer::check_connection(conn, vfs);
                    assess(conn, group, ids)
                })
                .unwrap();
            if answer.value.settled() {
                return answer.graph_version;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(60),
                "W1 {what} did not settle in 60 s: WAL {} bytes, graph version {}\n{}",
                wal(),
                answer.graph_version,
                answer.value.report
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Rewrites in place with the same bytes and modification time (W6's content step, unchanged).
    let rewrite = |range: std::ops::Range<usize>| {
        for (name, i) in names[range.clone()].iter().zip(range) {
            let target = sources.join(name);
            let before = fs::metadata(&target).unwrap();
            fs::write(&target, text(i)).unwrap();
            fs::File::options()
                .write(true)
                .open(&target)
                .and_then(|f| f.set_modified(before.modified()?))
                .unwrap();
        }
    };
    // Replaces with new objects from the separate staging directory (the released wave, unchanged).
    let replace = |range: std::ops::Range<usize>| -> Vec<[u8; 16]> {
        names[range.clone()]
            .iter()
            .zip(range)
            .map(|(name, i)| {
                let target = sources.join(name);
                let before = fs::metadata(&target).unwrap();
                let staged = staging.join(name);
                fs::write(&staged, text(i)).unwrap();
                fs::File::options()
                    .write(true)
                    .open(&staged)
                    .and_then(|f| f.set_modified(before.modified()?))
                    .unwrap();
                fs::rename(&staged, &target).unwrap();
                object_id(&target)
            })
            .collect()
    };
    let version = wait(&[], None, "the startup build");
    progress::stage(Stage::Baseline, 0, 0, 0);
    let mut fence = open_db(data, vfs);
    let pin = open_db(data, vfs);
    let (audit, base, pinned, fenced) = wal_audit::establish(Some(&mut fence), &pin, data, || {})
        .unwrap_or_else(|e| panic!("observer inconclusive: {e}"));
    drop(fence);
    assert!(
        base == pinned,
        "observer inconclusive: the audit baseline ({} rows) differs from the pin's view ({} rows)",
        base.debt.len(),
        pinned.debt.len()
    );
    assert!(
        audit.baseline != "H",
        "observer inconclusive: an H baseline is not counted"
    );
    let baseline = audit.baseline;
    progress::pinned(true);
    progress::audit(audit.commits, audit.extent());
    let mut audited = Audited {
        audit,
        last: base,
        registrations: 0,
        coverings: 0,
        debt_bytes: 0,
        phases: 0,
    };
    let mut waves = 0;
    while wal() <= WAL_CHECKPOINT_BYTES {
        waves += 1;
        assert!(
            waves <= WAVES,
            "W1: {WAVES} waves left the WAL at {} bytes",
            wal()
        );
        for start in (0..names.len()).step_by(GROUP) {
            let range = start..(start + GROUP).min(names.len());
            let what = format!("held wave {waves}, group at {start}");
            let mut ids = Vec::with_capacity(range.len());
            for sub in range.clone().step_by(SUBPHASE) {
                let part = sub..(sub + SUBPHASE).min(range.end);
                let what = format!("{what}, subphase at {sub}");
                progress::stage(Stage::Absence, waves, start, sub);
                let part_ids = absence_phase(
                    session,
                    &mut audited,
                    sources,
                    &names[part.clone()],
                    sub,
                    waves,
                    &what,
                );
                progress::phase_done(audited.audit.commits, audited.audit.extent());
                progress::stage(Stage::SubphaseSettle, waves, start, sub);
                assert_eq!(
                    wait(&names[part], Some(&part_ids), &what),
                    version,
                    "W1: a metadata-only wave moved the graph version"
                );
                ids.extend(part_ids);
            }
            progress::stage(Stage::GroupSettle, waves, start, start);
            assert_eq!(
                wait(&names[range.clone()], Some(&ids), &what),
                version,
                "W1: a metadata-only wave moved the graph version"
            );
            let what = format!("held wave {waves}, group at {start} rewritten");
            progress::stage(Stage::Rewrite, waves, start, start);
            audited.scan_checked(&what);
            rewrite(range.clone());
            audited.phase(&names[range.clone()], &ids, CONTENT, &what);
            progress::audit(audited.audit.commits, audited.audit.extent());
            progress::stage(Stage::RewriteSettle, waves, start, start);
            assert_eq!(
                wait(&names[range], Some(&ids), &what),
                version,
                "W1: a metadata-only wave moved the graph version"
            );
        }
    }
    progress::stage(Stage::HeldEnd, waves, 0, 0);
    audited.scan_checked("the end of the held interval");
    progress::audit(audited.audit.commits, audited.audit.extent());
    let deferred = wal();
    progress::stage(Stage::PinCommit, waves, 0, 0);
    pin.execute_batch("COMMIT").unwrap();
    drop(pin);
    progress::pinned(false);
    for start in (0..names.len()).step_by(GROUP) {
        let range = start..(start + GROUP).min(names.len());
        progress::stage(Stage::Released, waves, start, start);
        let ids = replace(range.clone());
        progress::stage(Stage::ReleasedSettle, waves, start, start);
        assert_eq!(
            wait(&names[range.clone()], Some(&ids), "the released wave"),
            version,
            "W1: a metadata-only wave moved the graph version"
        );
        rewrite(range.clone());
        assert_eq!(
            wait(&names[range], Some(&ids), "the released wave, rewritten"),
            version,
            "W1: a metadata-only wave moved the graph version"
        );
    }
    progress::stage(Stage::Reset, waves, 0, 0);
    let after = wal();
    eprintln!(
        "W1 diagnostic: {waves} held waves, deferred at {deferred} bytes, {after} bytes after release; audit baseline {baseline}, fence waited {:?} and held {:?}, {} absence phases proven, {} audited commits ({} registration, {} covering), {} logical WAL bytes in commits that changed native_debt",
        fenced.waited,
        fenced.held,
        audited.phases,
        audited.audit.commits,
        audited.registrations,
        audited.coverings,
        audited.debt_bytes
    );
    assert!(
        after <= WAL_CHECKPOINT_BYTES,
        "W1: the deferred checkpoint did not reset the WAL: {deferred} bytes held, {after} after release"
    );
    drop(reader);
}

/// The W1 route's session cleanup: clears the holds, then stops, releases and joins the session (`Session::finish`).
/// A failure or panic is returned, never raised.
fn join_session(session: Option<Session>) -> Vec<String> {
    ARMED.store(false, Ordering::SeqCst);
    PHASE.store(false, Ordering::SeqCst);
    session
        .and_then(|s| {
            guarded("session finish (stop, release, join)", || {
                s.finish().map_err(|e| format!("{e:?}"))
            })
        })
        .into_iter()
        .collect()
}

/// The line [absence_phase] writes as it arms, which [failure_tail] uses to find the failing phase.
fn phase_marker(what: &str, sources: &Path) -> String {
    format!("W1 phase start: {what} under {}", sources.display())
}

/// Review 100 §4, repaired after review 101-B1: the watch refusal that caused the failing phase's recovery, with its
/// typed error and up to [TAIL] diagnostic lines before it, from the threads whose lines named `key` (the fixture's
/// unique directory). The failing phase is the last one [absence_phase] started; the target is the first
/// `WatchPayload` or `WatchUnverified` attempt failure after its start, so an earlier BUSY retry or an earlier
/// phase's refusal cannot take its place. Counts of every failure are kept. Called from the route's report, after the
/// join.
fn failure_tail(key: &str) -> String {
    const TAIL: usize = 60;
    let lines = crate::index::absence::diags_for(key);
    let failed = |l: &String| l.starts_with("attempt failed under ");
    let refused = |l: &String| {
        failed(l) && (l.ends_with(": WatchPayload") || l.ends_with(": WatchUnverified"))
    };
    let phase = lines
        .iter()
        .rposition(|l| l.starts_with("W1 phase start: "));
    let since = phase.unwrap_or(0);
    let count =
        |from: usize, f: &dyn Fn(&String) -> bool| lines[from..].iter().filter(|l| f(l)).count();
    let mut out = format!(
        "W1 attempt failures: {} ({} WatchPayload/WatchUnverified); since the last absence phase started{}: {} ({} \
         WatchPayload/WatchUnverified)",
        count(0, &failed),
        count(0, &refused),
        if phase.is_none() {
            " (none recorded: from the start)"
        } else {
            ""
        },
        count(since, &failed),
        count(since, &refused),
    );
    match lines[since..].iter().position(refused) {
        None => {
            out += "\nW1 no WatchPayload/WatchUnverified attempt failure since the last absence phase started"
        }
        Some(at) => {
            let at = since + at;
            let from = at.saturating_sub(TAIL).max(since);
            out += &format!(
                "\nW1 the first WatchPayload/WatchUnverified attempt failure since that start, after {} lines before it \
                 ({} earlier lines of the phase omitted):",
                at - from,
                from - since
            );
            if let Some(p) = phase.filter(|&p| p < from) {
                out += &format!("\nW1 diag| {}", lines[p]);
            }
            for l in &lines[from..=at] {
                out += &format!("\nW1 diag| {l}");
            }
        }
    }
    out
}

/// Review 95-B1: the full W1 route's lifecycle on both result arms.
/// 1. `start` writes the sources and starts the session.
/// 2. `body` runs the workload on it. Its connections drop as it returns or unwinds, and its result (a panic is data)
///    is kept.
/// 3. `cleanup` (W1's [join_session]) stops, releases and joins the session.
/// 4. `restore` ends and restores the observer.
/// 5. The report is emitted and an original failure re-raised ([end_diagnostic]).
///
/// Returns the cleanup and restore failures of a successful workload, which the caller rejects.
fn full_route(
    start: impl FnOnce() -> Session,
    body: impl FnOnce(&Session),
    cleanup: impl FnOnce(Option<Session>) -> Vec<String>,
    restore: impl FnOnce() -> Vec<String>,
    report: impl FnOnce(&std::thread::Result<()>, &[String]) -> String,
) -> Vec<String> {
    let (session, result) = match catch_unwind(AssertUnwindSafe(start)) {
        Ok(session) => {
            let result = catch_unwind(AssertUnwindSafe(|| body(&session)));
            (Some(session), result)
        }
        Err(panic) => (None, Err(panic)),
    };
    end_diagnostic(result, || cleanup(session), restore, report)
}

/// W1's full route. With `progressed` (the review 97 progress diagnostic only) the [progress] counters are enabled
/// before the session starts and a [progress::Reporter] samples them until the session is joined; otherwise neither
/// exists and every [progress] hook is a no-op.
fn observed(progressed: bool) {
    for counter in [&EMITTED, &COLLECTED] {
        counter.store(0, Ordering::SeqCst);
    }
    HELD.lock().unwrap().clear();
    ARMED.store(false, Ordering::SeqCst);
    PHASE.store(false, Ordering::SeqCst);
    let (base, root, _) = fixture("a1-w1");
    let sources = root.path().to_path_buf();
    fs::remove_file(sources.join("a.toy")).unwrap();
    let (data, staging): (PathBuf, PathBuf) = (base.join("metadata-only"), base.join("staging"));
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let installation = wal_observer::Installation::install();
    let vfs = installation.address();
    wal_observer::start(&data);
    let reporter = progressed.then(|| {
        progress::enable();
        progress::stage(Stage::Start, 0, 0, 0);
        progress::Reporter::start(data.join("graph.db-wal"))
    });
    let proof = std::cell::RefCell::new(None);
    let key = base.file_name().unwrap().to_string_lossy().into_owned();
    let failures = full_route(
        || start_w1(&sources, &data),
        |session| workload(&sources, &data, &staging, vfs, session),
        |session| {
            progress::stage(Stage::Cleanup, 0, 0, 0);
            let mut failures = join_session(session);
            if let Some(reporter) = reporter {
                failures.extend(guarded("progress reporter stop", || reporter.stop()));
                progress::disable();
            }
            failures
        },
        || {
            let mut failures: Vec<String> = guarded("observer finish", || {
                *proof.borrow_mut() = Some(wal_observer::finish());
                Ok(())
            })
            .into_iter()
            .collect();
            failures.extend(guarded("observer restore", || {
                installation.finish();
                Ok(())
            }));
            failures
        },
        |_, failures| {
            let wal = match &*proof.borrow() {
                Some(proof) => format!(
                    "peak {} bytes, file peaks {:?}, {:?}",
                    proof.peak(),
                    proof.file_peaks(),
                    proof.counts()
                ),
                None => "not finished".into(),
            };
            format!(
                "W1 WAL metadata-only/graph.db-wal: {wal}\nW1 cleanup and restore failures: {failures:?}\n{}",
                failure_tail(&key)
            )
        },
    );
    assert!(
        failures.is_empty(),
        "W1: cleanup or restore failed: {failures:?}"
    );
    let proof = proof.into_inner().expect("the observer finished");
    assert!(
        proof.complete(),
        "observer inconclusive: incomplete WAL observation"
    );
    assert!(
        proof.peak() > WAL_CHECKPOINT_BYTES,
        "W1: the workload never passed the checkpoint threshold: {} bytes",
        proof.peak()
    );
    assert!(
        proof.peak() < 256 << 20,
        "W1: physical WAL reached {} bytes",
        proof.peak()
    );
    crate::store::retire_test_dir(&base);
}

const W1_CHILD: &str = "watch::wal_w1_tests::a1_w1_child_workload";

child_test!(a1_w1_child_workload, W1_CHILD, { observed(false) });

/// W1: the workload alone in a child of this test binary, bounded at 60 minutes (the owner-approved review-97 deadline
/// revision; every other child wait is unchanged); the child's own verdict lines lead the failure message.
#[test]
fn a1_w1_metadata_only_absence() {
    let case = ChildCase {
        name: W1_CHILD,
        id: "a1-w1",
    };
    let run = run_child_within(&case, Duration::from_secs(60 * 60));
    let verdict = validate(&case, &run);
    println!("=== child a1-w1: {verdict:?}\n{}", run.report());
    if let Err(reason) = verdict {
        let lines: Vec<&str> = run
            .stderr
            .lines()
            .chain(run.stdout.lines())
            .filter(|l| l.starts_with("W1 ") || l.starts_with("observer inconclusive"))
            .collect();
        panic!("{}\n(child: {reason})\n{run:?}", lines.join("\n"));
    }
}

/// Review 93-B3: the order of the diagnostic's end on both result arms. `phase` is the kept phase result (a panic is
/// data). `cleanup` releases the holds, stops and joins the session and drops every connection; `restore` restores the
/// observer. Only then is the report emitted and a phase panic re-raised. Cleanup and restore failures are listed apart
/// and never replace the phase result.
fn end_diagnostic(
    phase: std::thread::Result<()>,
    cleanup: impl FnOnce() -> Vec<String>,
    restore: impl FnOnce() -> Vec<String>,
    report: impl FnOnce(&std::thread::Result<()>, &[String]) -> String,
) -> Vec<String> {
    let mut failures = cleanup();
    failures.extend(restore());
    eprintln!("{}", report(&phase, &failures));
    if let Err(panic) = phase {
        std::panic::resume_unwind(panic);
    }
    failures
}

fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "(a panic without text)".into())
}

/// Runs `f`; an error or a panic becomes a failure named `what`.
fn guarded(what: &str, f: impl FnOnce() -> Result<(), String>) -> Option<String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(format!("{what}: {e}")),
        Err(panic) => Some(format!("{what} panicked: {}", panic_text(&*panic))),
    }
}

/// The diagnostic's connections, owned outside the phase so that its end drops them after the join on both arms.
#[derive(Default)]
struct Connections {
    reader: Option<Reader>,
    pin: Option<Connection>,
    audited: Option<Audited>,
}

/// The diagnostic report (review 93-B2): the phase result, then the records between the arm and the phase-end cutoffs,
/// read after the join, with their classification; the raw counters are approximate and only for cross-checking.
fn diag_report(
    phase: &std::thread::Result<()>,
    reached: bool,
    arm: Option<usize>,
    release: Option<usize>,
    end: Option<usize>,
    failures: &[String],
    wal: &str,
) -> String {
    let mut out = match (phase, reached) {
        (Ok(()), _) => "W1 diag phase: passed (no check failed)".to_string(),
        (Err(panic), true) => format!(
            "W1 diag phase: failed in the phase:\n{}",
            panic_text(&**panic)
        ),
        (Err(panic), false) => format!(
            "W1 diag phase: inconclusive, failed before the phase was armed:\n{}",
            panic_text(&**panic)
        ),
    };
    out += &format!("\nW1 diag cleanup and restore failures: {failures:?}\nW1 diag WAL: {wal}");
    let (Some(collector), Some(arm), Some(end)) = (loss_provenance::collector(), arm, end) else {
        out += &format!("\nW1 diag provenance: not captured (arm {arm:?}, end {end:?})");
        return out;
    };
    let interval = collector.read(arm, end);
    let completions: Vec<_> = interval
        .records
        .iter()
        .filter(|(_, r)| matches!(r, loss_provenance::Record::Completion { .. }))
        .collect();
    let decoded = |records: Option<bool>| {
        interval
            .records
            .iter()
            .filter(|(_, r)| {
                matches!(r, loss_provenance::Record::Decoded { records: n, .. } if records.is_none_or(|some| n.is_some() == some))
            })
            .count()
    };
    let record_count: u64 = interval
        .records
        .iter()
        .filter_map(|(_, r)| match r {
            loss_provenance::Record::Decoded { records, .. } => *records,
            _ => None,
        })
        .sum();
    out += &format!(
        "\nW1 diag cutoffs: arm {arm}, release sample {release:?} (after the operations and checks, before the hold is released), phase end {end}; interval {}..{}\nW1 diag classification: {}\nW1 diag losses per cause inside the cutoffs: {:?}\nW1 diag completions inside the cutoffs: {} ({} before the release sample), decoded {} ({} failed), {} records; with an error {}, with zero bytes {}\nW1 diag raw counters at the end (approximate; offered native, offered name-only, accepted, retained high-water): {:?}\nW1 diag records inside the cutoffs: {:?}\nW1 diag incomplete {:?}, gap {}",
        interval.from,
        interval.to,
        loss_provenance::classify(&interval),
        loss_provenance::per_cause(&interval),
        completions.len(),
        completions
            .iter()
            .filter(|(at, _)| release.is_some_and(|r| *at < r))
            .count(),
        decoded(None),
        decoded(Some(false)),
        record_count,
        completions
            .iter()
            .filter(|(_, r)| matches!(r, loss_provenance::Record::Completion { error, .. } if *error != 0))
            .count(),
        completions
            .iter()
            .filter(|(_, r)| matches!(r, loss_provenance::Record::Completion { bytes: 0, .. }))
            .count(),
        collector.counters(),
        interval.records,
        interval.incomplete,
        interval.gap,
    );
    out
}

/// Review 92 §4, repaired after review 93 (diagnostic, never W1 evidence): W1's unchanged prefix up to its first absence
/// phase, in the same fixture and observer as `observed`: the 1,024-source startup, the audit baseline, and wave 1's
/// first group of 64 under the same hold, operations and checks. Collection is enabled before the session starts. The
/// arm cutoff precedes the phase and the phase-end cutoff follows it, before any cleanup. Its end follows
/// [end_diagnostic]. The fixture is kept.
fn diagnosed() {
    const GROUP: usize = 64; // W1's
    for counter in [&EMITTED, &COLLECTED] {
        counter.store(0, Ordering::SeqCst);
    }
    HELD.lock().unwrap().clear();
    ARMED.store(false, Ordering::SeqCst);
    PHASE.store(false, Ordering::SeqCst);
    let (base, root, _) = fixture("a1-w1");
    let sources = root.path().to_path_buf();
    fs::remove_file(sources.join("a.toy")).unwrap();
    let data = base.join("metadata-only");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(base.join("staging")).unwrap();
    loss_provenance::enable();
    let installation = wal_observer::Installation::install();
    let vfs = installation.address();
    wal_observer::start(&data);
    let names = metadata_names();
    for (i, name) in names.iter().enumerate() {
        fs::write(sources.join(name), format!("def f{i}\n")).unwrap();
    }
    let root = Root::new(&sources).unwrap();
    let session = Session::start(&root, &data, Hooks::default(), recording, w1_held, false);
    let mut held = Connections::default();
    let (reached, arm) = (Cell::new(false), Cell::new(None::<usize>));
    let phase = catch_unwind(AssertUnwindSafe(|| {
        ready_and_idle(&session);
        let reader = held.reader.insert(Reader::open(&data).unwrap());
        let t0 = Instant::now();
        while !reader
            .read(|conn| {
                wal_observer::check_connection(conn, vfs);
                assess(conn, &[], None)
            })
            .unwrap()
            .value
            .settled()
        {
            assert!(
                t0.elapsed() < Duration::from_secs(60),
                "W1 diag: the startup build did not settle in 60 s"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut fence = open_db(&data, vfs);
        let pin = held.pin.insert(open_db(&data, vfs));
        let (audit, base, pinned, _) = wal_audit::establish(Some(&mut fence), pin, &data, || {})
            .unwrap_or_else(|e| panic!("observer inconclusive: {e}"));
        drop(fence);
        assert!(
            base == pinned && audit.baseline != "H",
            "observer inconclusive: the audit baseline"
        );
        let audited = held.audited.insert(Audited {
            audit,
            last: base,
            registrations: 0,
            coverings: 0,
            debt_bytes: 0,
            phases: 0,
        });
        arm.set(loss_provenance::mark());
        reached.set(true);
        absence_phase(
            &session,
            audited,
            &sources,
            &names[..GROUP],
            0,
            1,
            "held wave 1, group at 0",
        );
    }));
    let end = loss_provenance::mark();
    let release = loss_provenance::release_mark();
    let wal = std::cell::RefCell::new(String::from("not finished"));
    end_diagnostic(
        phase,
        || {
            ARMED.store(false, Ordering::SeqCst);
            PHASE.store(false, Ordering::SeqCst);
            let failures = guarded("session finish (stop, release, join)", || {
                session.finish().map_err(|e| format!("{e:?}"))
            });
            drop(held);
            loss_provenance::disable();
            failures.into_iter().collect()
        },
        || {
            let mut failures: Vec<String> = guarded("observer finish", || {
                let proof = wal_observer::finish();
                *wal.borrow_mut() = format!(
                    "peak {} bytes, complete {}, {:?}",
                    proof.peak(),
                    proof.complete(),
                    proof.counts()
                );
                Ok(())
            })
            .into_iter()
            .collect();
            failures.extend(guarded("observer restore", || {
                installation.finish();
                Ok(())
            }));
            failures
        },
        |phase, failures| {
            diag_report(
                phase,
                reached.get(),
                arm.get(),
                release,
                end,
                failures,
                &wal.borrow(),
            )
        },
    );
}

const W1_PROGRESS_CHILD: &str = "watch::wal_w1_tests::a1_w1_diag_child_progress";

child_test!(a1_w1_diag_child_progress, W1_PROGRESS_CHILD, {
    observed(true)
});

/// Review 97 §5 progress diagnostic (never W1 acceptance): W1's full route with its caps and gates unchanged, in a child
/// bounded at the same 15 minutes, with the progress samples on the child's stderr; the whole child output is printed. It
/// fails when the child fails.
#[test]
#[ignore = "review 97 diagnostic"]
fn a1_w1_diag_progress() {
    let case = ChildCase {
        name: W1_PROGRESS_CHILD,
        id: "a1-w1-progress",
    };
    let run = run_child_within(&case, Duration::from_secs(15 * 60));
    let verdict = validate(&case, &run);
    println!("=== child a1-w1-progress: {verdict:?}\n{}", run.report());
    if let Err(reason) = verdict {
        panic!("W1 progress child: {reason}");
    }
}

const W1_DIAG_CHILD: &str = "watch::wal_w1_tests::a1_w1_diag_child_first_phase";

child_test!(a1_w1_diag_child_first_phase, W1_DIAG_CHILD, { diagnosed() });

/// Review 92 §4 loss-provenance diagnostic: W1's first absence phase alone in a child, bounded at 15 minutes, its whole
/// output printed. It fails when the child fails; neither outcome is W1 evidence.
#[test]
#[ignore = "review 92 diagnostic"]
fn a1_w1_diag_loss_provenance() {
    let case = ChildCase {
        name: W1_DIAG_CHILD,
        id: "a1-w1-diag",
    };
    let run = run_child_within(&case, Duration::from_secs(15 * 60));
    let verdict = validate(&case, &run);
    println!("=== child a1-w1-diag: {verdict:?}\n{}", run.report());
    if let Err(reason) = verdict {
        panic!("W1 diag child: {reason}");
    }
}

fn never_held(_: &WatchTrace) -> bool {
    false
}

/// Review 93 self-check: on a forced phase panic, the diagnostic's end joins a real session and drops its connections
/// before the restore, emits the report after both, keeps a cleanup failure apart, and re-raises the original panic.
#[test]
fn a1_w1_diag_end_order_on_a_forced_phase_panic() {
    let (base, root, data) = fixture("a1-w1-diag-order");
    let session = Session::start(&root, &data, Hooks::default(), recording, never_held, false);
    ready_and_idle(&session);
    let reader = Reader::open(&data).unwrap();
    let order = std::cell::RefCell::new(Vec::<&str>::new());
    let report = std::cell::RefCell::new(String::new());
    let phase = catch_unwind(AssertUnwindSafe(|| panic!("W1 RED at check 1: forced")));
    let ended = catch_unwind(AssertUnwindSafe(|| {
        end_diagnostic(
            phase,
            || {
                let joined = session.finish();
                order.borrow_mut().push("joined");
                drop(reader);
                order.borrow_mut().push("dropped");
                vec![
                    format!("cleanup: {joined:?}"),
                    "forced cleanup failure".into(),
                ]
            },
            || {
                order.borrow_mut().push("restored");
                vec![]
            },
            |phase, failures| {
                order.borrow_mut().push("report");
                let text = format!(
                    "phase {:?}, failures {failures:?}",
                    phase.as_ref().map_err(|p| panic_text(&**p))
                );
                *report.borrow_mut() = text.clone();
                text
            },
        )
    }));
    let raised = ended.expect_err("the phase panic is re-raised");
    assert_eq!(panic_text(&*raised), "W1 RED at check 1: forced");
    assert_eq!(*order.borrow(), ["joined", "dropped", "restored", "report"]);
    let report = report.borrow();
    assert!(
        report.contains("W1 RED at check 1: forced")
            && report.contains("cleanup: Ok(())")
            && report.contains("forced cleanup failure"),
        "{report}"
    );
    crate::store::retire_test_dir(&base);
}

fn control_held(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Registered { .. } | WatchTrace::Written { .. }
    )
}

/// W1 binary-read control (an evaluator check, not A1 evidence): a new admitted name whose bytes contain NUL, present
/// when the consumer reads it, through the real watcher. The committed states are snapshots at the held
/// `Registered` and `Written` events. The discriminator must reject absence; the shape must be one content read at its
/// path, its debt registered then cleared, no `AbsenceCovered` for it and no recovery. A verdict of verified absence is a stop.
#[test]
fn a1_w1_binary_read_control() {
    const REL: &str = "binary-control.toy";
    let (base, root, data) = fixture("a1-w1-binary");
    let session = Session::start(
        &root,
        &data,
        Hooks::default(),
        recording,
        control_held,
        false,
    );
    ready_and_idle(&session);
    let mut reader = Reader::open(&data).unwrap();
    let mark = session.counters.reads.lock().unwrap().len();
    let path = root.path().join(REL);
    let mut obs = PhaseObs::default();
    let (count, saw, written) = (Cell::new(0usize), Cell::new(false), Cell::new(false));
    fs::write(&path, b"def a\0b\n").unwrap();
    let seen = session.until(
        Duration::from_secs(20),
        "the binary control",
        |e| {
            count.set(count.get() + 1);
            match e {
                WatchTrace::Absorbed { paths, .. } if paths.contains(&path) => saw.set(true),
                WatchTrace::Written { .. } if saw.get() => written.set(true),
                _ => {}
            }
            written.get() && crate::watch::revision15_tests::idle(e)
        },
        &mut |event| {
            let state = reader
                .read(|conn| Ok(wal_audit::view(conn)?))
                .unwrap()
                .value;
            obs.commits.push(state);
            if matches!(event, WatchTrace::Written { .. }) {
                obs.holds.push((count.get(), obs.commits.len()));
            }
        },
    );
    obs.events = seen;
    obs.reads = session.counters.reads.lock().unwrap()[mark..]
        .iter()
        .map(|(rel, _, _)| rel.clone())
        .collect();
    drop(reader);
    session.finish().unwrap();
    let identity = path_identity(REL);
    let verdict = discriminate(&obs, &identity, REL);
    let reads = obs.reads.iter().filter(|r| *r == REL).count();
    let registered = obs
        .commits
        .iter()
        .position(|c| c.debt.contains_key(&identity));
    let cleared = registered.is_some_and(|r| {
        obs.commits[r..]
            .iter()
            .any(|c| !c.debt.contains_key(&identity))
    });
    let covered = obs
        .events
        .iter()
        .any(|e| matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&identity)));
    let recovered = !crate::watch::revision15_tests::recovery_route(&obs.events).is_empty()
        || obs.commits.iter().any(|c| c.recovery);
    let report = format!(
        "verdict {verdict:?}\nreads at it {reads}, registered at {registered:?}, cleared {cleared}, covered {covered}, recovered {recovered}\ncommits {:?}\nholds {:?}\nevents {:?}\nreads {:?}",
        obs.commits, obs.holds, obs.events, obs.reads
    );
    println!("{report}");
    assert!(
        verdict.is_err(),
        "W1 control: the evaluator accepted a binary read as verified absence (stop)\n{report}"
    );
    assert_eq!(reads, 1, "not one content read at its path\n{report}");
    assert!(
        registered.is_some() && cleared,
        "its debt was not registered then cleared\n{report}"
    );
    assert!(!covered, "AbsenceCovered for it\n{report}");
    assert!(!recovered, "recovery\n{report}");
    crate::store::retire_test_dir(&base);
}

/// A workload connection that logs its drop (the forced-failure check below).
struct LoggedReader<'a>(Option<Reader>, &'a std::cell::RefCell<Vec<&'static str>>);

impl Drop for LoggedReader<'_> {
    fn drop(&mut self) {
        drop(self.0.take());
        self.1.borrow_mut().push("connection dropped");
    }
}

/// Review 95-B1 self-check: W1's own route ([full_route] with [join_session]) on a real native session with a forced
/// workload failure. The workload's connection drops and the session is joined before the restore; the report follows;
/// a restore failure is kept apart; the original failure is re-raised.
#[test]
fn a1_w1_full_route_joins_before_restore_on_a_forced_failure() {
    let (base, root, data) = fixture("a1-w1-route");
    let order = std::cell::RefCell::new(Vec::<&'static str>::new());
    let report = std::cell::RefCell::new(String::new());
    let ended = catch_unwind(AssertUnwindSafe(|| {
        full_route(
            || Session::start(&root, &data, Hooks::default(), recording, never_held, false),
            |session| {
                ready_and_idle(session);
                let _connection = LoggedReader(Some(Reader::open(&data).unwrap()), &order);
                panic!("W1 RED at check 1: forced");
            },
            |session| {
                assert!(session.is_some(), "the started session reaches the cleanup");
                let failures = join_session(session);
                order.borrow_mut().push("joined");
                failures
            },
            || {
                order.borrow_mut().push("restored");
                vec!["forced restore failure".into()]
            },
            |result, failures| {
                order.borrow_mut().push("report");
                let text = format!(
                    "result {:?}, failures {failures:?}",
                    result.as_ref().map_err(|p| panic_text(&**p))
                );
                *report.borrow_mut() = text.clone();
                text
            },
        )
    }));
    let raised = ended.expect_err("the workload failure is re-raised");
    assert_eq!(panic_text(&*raised), "W1 RED at check 1: forced");
    assert_eq!(
        *order.borrow(),
        ["connection dropped", "joined", "restored", "report"]
    );
    let report = report.borrow();
    assert!(
        report.contains("W1 RED at check 1: forced")
            && report.contains("forced restore failure")
            && !report.contains("session finish"),
        "the session joined cleanly and the restore failure is listed apart: {report}"
    );
    crate::store::retire_test_dir(&base);
}

/// Review 100 self-check, extended after review 101-B1: W1's route with a forced failure reports, after the join, the
/// failing phase's first WatchPayload/WatchUnverified attempt failure with its refusal line, even after an earlier BUSY
/// retry in that phase and an earlier phase's refusal; it counts all of them and re-raises the original failure.
#[test]
fn a1_w1_failure_report_tail_after_join() {
    let (base, root, data) = fixture("a1-w1-tail");
    let key = base.file_name().unwrap().to_string_lossy().into_owned();
    let order = std::cell::RefCell::new(Vec::<&'static str>::new());
    let report = std::cell::RefCell::new(String::new());
    let ended = catch_unwind(AssertUnwindSafe(|| {
        full_route(
            || Session::start(&root, &data, Hooks::default(), recording, never_held, false),
            |session| {
                ready_and_idle(session);
                let (key, marker) = (
                    key.clone(),
                    phase_marker("forced phase", &base.join("root")),
                );
                std::thread::spawn(move || {
                    let diag = |line: String| crate::index::absence::diag(|| line);
                    diag(format!("attempt failed under {key}: WatchPayload"));
                    diag(marker);
                    diag("step before".into());
                    diag(format!(
                        "attempt failed under {key}: Sqlite(SqliteFailure(Error {{ code: DatabaseBusy, extended_code: 5 }}, None))"
                    ));
                    crate::index::absence::refusal("WatchUnverified", "forced", || "duty x".into());
                    diag(format!("attempt failed under {key}: WatchUnverified"));
                    diag("after the failure".into());
                })
                .join()
                .unwrap();
                panic!("W1 RED at check 1: forced");
            },
            |session| {
                let failures = join_session(session);
                order.borrow_mut().push("joined");
                failures
            },
            || {
                order.borrow_mut().push("restored");
                vec![]
            },
            |_, _| {
                order.borrow_mut().push("report");
                let text = failure_tail(&key);
                *report.borrow_mut() = text.clone();
                text
            },
        )
    }));
    let raised = ended.expect_err("the workload failure is re-raised");
    assert_eq!(panic_text(&*raised), "W1 RED at check 1: forced");
    assert_eq!(*order.borrow(), ["joined", "restored", "report"]);
    let report = report.borrow();
    assert!(
        report.starts_with(
            "W1 attempt failures: 3 (2 WatchPayload/WatchUnverified); since the last absence phase started: 2 (1 \
             WatchPayload/WatchUnverified)"
        ) && report.contains("W1 diag| W1 phase start: forced phase under ")
            && report.contains("W1 diag| step before")
            && report.contains("DatabaseBusy")
            && report.contains("W1 diag| refusal WatchUnverified at forced: duty x")
            && report.ends_with(&format!("W1 diag| attempt failed under {key}: WatchUnverified"))
            && !report.contains(&format!("W1 diag| attempt failed under {key}: WatchPayload"))
            && !report.contains("after the failure"),
        "{report}"
    );
    crate::store::retire_test_dir(&base);
}

/// Review 101-B2 self-check: a refused native identity proof reports the link count that decided it (a file with two
/// links, its own ID), and a proof that short-circuited before the link count reports it as not evaluated.
#[test]
fn a1_w1_native_identity_diag_keeps_the_deciding_observation() {
    use crate::store::native::{Kind, NativeId};
    let base = crate::test_fixtures::temp_fixture("a1-w1-proof");
    let dir = base.join("root");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("linked.toy"), "def a\n").unwrap();
    fs::hard_link(dir.join("linked.toy"), dir.join("twin.toy")).unwrap();
    let info = file_id_info(&open_for_identity(&dir.join("linked.toy")).unwrap()).unwrap();
    let id = NativeId {
        volume: info.VolumeSerialNumber.to_le_bytes(),
        file_id: info.FileId.Identifier,
    };
    let key = base.file_name().unwrap().to_string_lossy().into_owned();
    crate::index::absence::diag(|| format!("native identity check under {key}"));
    let root = Root::new(&dir).unwrap();
    let linked = root.verify_native("linked.toy", id, None, Kind::File);
    let other = NativeId {
        file_id: [0xff; 16],
        ..id
    };
    let short = root.verify_native("linked.toy", other, None, Kind::File);
    let lines = crate::index::absence::diags_for(&key).join("\n");
    let unverified = |r: &Result<String, crate::confine::ReadError>| {
        matches!(
            r,
            Err(crate::confine::ReadError::Refused(
                crate::confine::Refusal::Unverified
            ))
        )
    };
    assert!(
        unverified(&linked) && unverified(&short),
        "{linked:?} {short:?}"
    );
    assert!(
        lines.contains("native proof failed: identity: linked.toy: volume true, file ID true, links 2, parent true")
            && lines.contains(
                "native proof failed: identity: linked.toy: volume true, file ID false, links not evaluated, parent true"
            ),
        "{lines}"
    );
    crate::store::retire_test_dir(&base);
}

/// Evaluator unit rows over constructed phases (harness self-checks).
mod evaluator {
    use super::*;

    const I: &str = "w001-g0000-00-staging.toy";

    fn state(debt: &[(&str, i64)], recovery: bool) -> State {
        State {
            debt: debt
                .iter()
                .map(|(rel, roles)| (path_identity(rel), (vec![1; 16], *roles)))
                .collect(),
            recovery,
        }
    }

    fn written() -> WatchTrace {
        WatchTrace::Written {
            version: Some(1),
            recovery: None,
        }
    }

    fn covered() -> WatchTrace {
        WatchTrace::AbsenceCovered {
            identities: vec![path_identity(I)],
        }
    }

    fn verdict(
        commits: Vec<State>,
        events: Vec<WatchTrace>,
        holds: Vec<(usize, usize)>,
        reads: &[&str],
    ) -> Result<(), String> {
        let obs = PhaseObs {
            commits,
            events,
            holds,
            reads: reads.iter().map(|r| r.to_string()).collect(),
        };
        discriminate(&obs, &path_identity(I), I)
    }

    fn owed() -> State {
        state(&[(I, CONTENT | FILE_TARGET)], false)
    }

    #[test]
    fn a1_w1_evaluator_accepts_an_absence() {
        let observed = WatchTrace::AbsenceObserved {
            identity: path_identity(I),
            absent: true,
        };
        assert_eq!(
            verdict(
                vec![state(&[], false), owed(), state(&[], false)],
                vec![written(), observed, covered(), written()],
                vec![(0, 2), (3, 3)],
                &[]
            ),
            Ok(())
        );
    }

    #[test]
    fn a1_w1_evaluator_rejects_a_binary_read() {
        let v = verdict(
            vec![state(&[], false), owed(), state(&[], false)],
            vec![written(), written()],
            vec![(0, 2), (1, 3)],
            &[I],
        );
        assert!(v.as_ref().is_err_and(|e| e.starts_with("check 3")), "{v:?}");
    }

    #[test]
    fn a1_w1_evaluator_rejects_observed_without_covered() {
        let observed = WatchTrace::AbsenceObserved {
            identity: path_identity(I),
            absent: true,
        };
        let v = verdict(
            vec![state(&[], false), owed(), state(&[], false)],
            vec![written(), observed, written()],
            vec![(0, 2), (2, 3)],
            &[],
        );
        assert!(v.as_ref().is_err_and(|e| e.starts_with("check 3")), "{v:?}");
    }

    #[test]
    fn a1_w1_evaluator_rejects_a_held_commit_still_holding_the_debt() {
        let v = verdict(
            vec![state(&[], false), owed(), owed()],
            vec![written(), covered(), written()],
            vec![(0, 2), (2, 3)],
            &[],
        );
        assert!(v.as_ref().is_err_and(|e| e.starts_with("check 4")), "{v:?}");
    }

    #[test]
    fn a1_w1_evaluator_rejects_debt_gone_in_an_earlier_commit() {
        let v = verdict(
            vec![
                owed(),
                state(&[], false),
                state(&[("other-name.toy", CONTENT)], false),
            ],
            vec![written(), covered(), written()],
            vec![(0, 1), (2, 3)],
            &[],
        );
        assert!(v.as_ref().is_err_and(|e| e.starts_with("check 4")), "{v:?}");
    }
}
