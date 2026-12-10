//! Stage-4 A1 plan r2, S7a: direct unit rows for eligibility (E1–E6), the routing candidate (4.3) and the Effect of
//! Absent through the crate-private apply.

use super::*;
use crate::confine::Root;
use crate::index::{Attempt, Indexer, InputFailure, Report, path_identity};
use crate::store::native::{Endpoint, Kind, Role, STAT_PENDING};
use crate::store::{Reader, Writer};
use crate::test_fixtures::temp_fixture;
use crate::toy::Toy;
use std::collections::BTreeSet;
use std::path::PathBuf;

const LIVE: Registration = Registration {
    volume: [1, 0, 0, 0, 0, 0, 0, 0],
    root_id: [2; 16],
    generation: 3,
};
const X: NativeId = NativeId {
    volume: [1, 0, 0, 0, 0, 0, 0, 0],
    file_id: [0x5a; 16],
};

fn debt(roles: u8, kind: Kind) -> Debt {
    Debt {
        id: X,
        parent_id: [4; 16],
        kind,
        roles,
    }
}

/// The eligible baseline: unmapped Content of a File under a valid map, live registration, W, and a Missing read.
fn eligibility(
    path: &str,
    debt: &Debt,
    change: impl FnOnce(&mut Facts<'_>),
) -> Result<(), Ineligible> {
    let mut facts = Facts {
        path,
        debt,
        registration: LIVE,
        live: Some(LIVE),
        map_valid: Some("true"),
        rows: Some(0),
        writer: true,
        trigger: Some(Trigger::ReadMissing),
    };
    change(&mut facts);
    eligible(&facts)
}

const PATH: &str = "sources-dir/gone-file.toy";

#[test]
fn a1_e_eligible_rows() {
    let content = debt(Role::Content as u8, Kind::File);
    assert_eq!(
        eligibility(PATH, &content, |_| {}),
        Ok(()),
        "unmapped Content, Missing read"
    );
    assert_eq!(
        eligibility(PATH, &content, |f| f.trigger = Some(Trigger::NotDiscovered)),
        Ok(()),
        "unmapped Content, not discovered by the sweep"
    );
    let target = debt(Role::FileTarget as u8, Kind::File);
    assert_eq!(
        eligibility(PATH, &target, |_| {}),
        Ok(()),
        "File FileTarget"
    );
    let both = debt(Role::Content as u8 | Role::FileTarget as u8, Kind::File);
    assert_eq!(
        eligibility(PATH, &both, |_| {}),
        Ok(()),
        "Content and FileTarget"
    );
}

#[test]
fn a1_e_ineligible_rows() {
    let content = debt(Role::Content as u8, Kind::File);
    let rows: Vec<(&str, Result<(), Ineligible>)> = vec![
        (
            "E1 no uncovered role",
            eligibility(PATH, &debt(0, Kind::File), |_| {}),
        ),
        (
            "E1 Old role present",
            eligibility(
                PATH,
                &debt(Role::Content as u8 | Role::Old as u8, Kind::File),
                |_| {},
            ),
        ),
        (
            "E1 DirTarget",
            eligibility(PATH, &debt(Role::DirTarget as u8, Kind::File), |_| {}),
        ),
        (
            "E1 Dir type",
            eligibility(PATH, &debt(Role::Content as u8, Kind::Dir), |_| {}),
        ),
        (
            "E1 Unknown type",
            eligibility(PATH, &debt(Role::Content as u8, Kind::Unknown), |_| {}),
        ),
        (
            "E2 map missing",
            eligibility(PATH, &content, |f| f.map_valid = None),
        ),
        (
            "E2 map not exactly true",
            eligibility(PATH, &content, |f| f.map_valid = Some("TRUE")),
        ),
        (
            "E2 map with a trailing space",
            eligibility(PATH, &content, |f| f.map_valid = Some("true ")),
        ),
        (
            "E2 a row for X",
            eligibility(PATH, &content, |f| f.rows = Some(1)),
        ),
        (
            "E2 no reserving lookup result",
            eligibility(PATH, &content, |f| f.rows = None),
        ),
        (
            "E3 no live context",
            eligibility(PATH, &content, |f| f.live = None),
        ),
        (
            "E3 older generation",
            eligibility(PATH, &content, |f| {
                f.registration.generation = LIVE.generation - 1
            }),
        ),
        (
            "E3 persisted tuple after restart (an earlier session's later generation)",
            eligibility(PATH, &content, |f| {
                f.registration.generation = LIVE.generation + 5
            }),
        ),
        (
            "E3 replaced root",
            eligibility(PATH, &content, |f| f.registration.root_id = [9; 16]),
        ),
        (
            "E3 other volume",
            eligibility(PATH, &content, |f| f.registration.volume = [8; 8]),
        ),
        (
            "E4 8.3-shaped leaf",
            eligibility("sources-dir/GONE-F~1.TOY", &content, |_| {}),
        ),
        (
            "E4 8.3-shaped directory",
            eligibility("PROGRA~1/gone-file.toy", &content, |_| {}),
        ),
        (
            "E4 literal .git",
            eligibility(".git/gone-file.toy", &content, |_| {}),
        ),
        (
            "E5 writer invariant",
            eligibility(PATH, &content, |f| f.writer = false),
        ),
        (
            "E6 no trigger",
            eligibility(PATH, &content, |f| f.trigger = None),
        ),
    ];
    for (row, result) in rows {
        println!("{row}: {result:?}");
        assert!(result.is_err(), "{row}: eligible");
    }
}

#[test]
fn a1_c_candidate_rows() {
    assert_eq!(
        candidate(Role::Content, Kind::File, true, true, PATH).as_deref(),
        Some(PATH),
        "exact Missing on unmapped Content under a valid map"
    );
    assert_eq!(
        candidate(Role::FileTarget, Kind::File, true, false, PATH).as_deref(),
        Some(PATH),
        "exact Missing on a File FileTarget"
    );
}

#[test]
fn a1_c_no_candidate_rows() {
    let rows = [
        (
            "another refusal, Content",
            candidate(Role::Content, Kind::File, false, true, PATH),
        ),
        (
            "another refusal, FileTarget",
            candidate(Role::FileTarget, Kind::File, false, true, PATH),
        ),
        (
            "mapped Content",
            candidate(Role::Content, Kind::File, true, false, PATH),
        ),
        (
            "E4 8.3-shaped spelling",
            candidate(
                Role::Content,
                Kind::File,
                true,
                true,
                "sources-dir/GONE-F~1.TOY",
            ),
        ),
        (
            "E4 literal .git",
            candidate(Role::Content, Kind::File, true, true, ".git/gone-file.toy"),
        ),
        (
            "Dir kind",
            candidate(Role::FileTarget, Kind::Dir, true, true, PATH),
        ),
        (
            "Unknown kind",
            candidate(Role::Content, Kind::Unknown, true, true, PATH),
        ),
        (
            "DirTarget role",
            candidate(Role::DirTarget, Kind::File, true, true, PATH),
        ),
        (
            "Old role",
            candidate(Role::Old, Kind::File, true, true, PATH),
        ),
    ];
    for (row, result) in rows {
        assert_eq!(result, None, "{row}");
    }
}

/// A committed store for the Effect rows: `keep.toy`, and `gone.toy` with a second committed spelling `GONE.toy`
/// (facts and identity rows) when `with_facts`; a valid map, `watch_stat_pending` set, and an active WATCH Content duty
/// for `gone.toy` with tuple X (unmapped). The file is gone from disk.
fn effect_fixture(name: &str, with_facts: bool) -> (PathBuf, PathBuf, Indexer<Toy>, Duty) {
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("keep.toy"), "def keep\n").unwrap();
    if with_facts {
        std::fs::write(root.join("gone.toy"), "def gone\n").unwrap();
    }
    let mut writer = Writer::open(&data).unwrap().unwrap();
    let tx = writer.begin().unwrap();
    tx.conn().busy_timeout(std::time::Duration::ZERO).unwrap();
    tx.finish().unwrap();
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, Toy);
    ix.sweep().unwrap();
    let mut tx = ix.writer.begin().unwrap();
    if with_facts {
        tx.conn()
            .execute_batch(
                "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges)
                 SELECT 'GONE.toy', language, encoding, size, mtime_ns, hash, parse_status, error_ranges
                 FROM files WHERE path = 'gone.toy';
                 INSERT OR REPLACE INTO native_ids (path, volume, file_id) VALUES
                     ('gone.toy', x'0100000000000000', x'11111111111111111111111111111111'),
                     ('GONE.toy', x'0100000000000000', x'22222222222222222222222222222222');",
            )
            .unwrap();
    }
    tx.conn()
        .execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('native_map_valid', 'true'), (?1, 'true')",
            [STAT_PENDING],
        )
        .unwrap();
    let endpoint = Endpoint {
        role: Role::Content,
        id: X,
        parent_id: [4; 16],
        kind: Kind::File,
    };
    assert!(
        tx.register_native(&[("gone.toy".into(), LIVE, endpoint)])
            .unwrap()
    );
    tx.finish().unwrap();
    if with_facts {
        std::fs::remove_file(root.join("gone.toy")).unwrap();
    }
    let duty = Duty {
        registration: LIVE,
        identity: path_identity("gone.toy"),
        path: "gone.toy".into(),
        spellings: if with_facts {
            vec!["GONE.toy".into(), "gone.toy".into()]
        } else {
            vec![]
        },
        id: X,
        parent_id: [4; 16],
    };
    (base, data, ix, duty)
}

/// One attempt's tail as `run_attempt` performs it, with `duty` observed Absent and the final cut sampling `loss`.
fn run_effect(ix: &mut Indexer<Toy>, duty: &Duty, loss: bool) -> crate::store::Result<Report> {
    let old = ix.writer.progress()?;
    let stored = ix.writer.files()?;
    let mut attempt = Attempt::new(&stored);
    attempt.debt = ix.writer.native_debt()?;
    attempt.apply_absent(duty, Observation::Absent);
    let debt_loaded = !attempt.debt.is_empty();
    let Attempt {
        changes,
        skipped,
        paths,
        failed,
        witnesses,
        covered,
        absent,
        ..
    } = attempt;
    let mut new = old.clone();
    new.failed_inputs = failed;
    let failed_ids: BTreeSet<String> = new
        .failed_inputs
        .iter()
        .filter(|(_, failure)| **failure != InputFailure::ScanIoError)
        .map(|(path, _)| path_identity(path))
        .collect();
    let attempted: BTreeSet<String> = paths.iter().map(|p| path_identity(p)).collect();
    let inputs = ix.writer.meta("walk_inputs")?.unwrap_or_default();
    let mut cut = || loss;
    ix.apply(
        changes,
        (
            witnesses,
            covered,
            false,
            BTreeSet::new(),
            absent,
            debt_loaded,
        ),
        skipped,
        None,
        inputs,
        &old,
        new,
        &attempted,
        &failed_ids,
        false,
        false,
        false,
        true,
        Some(&mut cut),
    )
}

/// Installs a trace on this thread and returns what `run` emitted (review 82-B5: the real I4 emitter).
fn traced<R>(run: impl FnOnce() -> R) -> (R, Vec<crate::watch::trace::WatchTrace>) {
    let (send, trace) = std::sync::mpsc::channel();
    crate::watch::trace::install(crate::watch::trace::Tracer { send, hold: None });
    let result = run();
    // Non-vacuity (review 83, Claude N4): the tracer installed before `run` still captures after it.
    crate::watch::trace::emit(|| crate::watch::trace::WatchTrace::SweepPromoted);
    let mut events: Vec<_> = trace.try_iter().collect();
    assert_eq!(
        events.pop(),
        Some(crate::watch::trace::WatchTrace::SweepPromoted),
        "the tracer did not capture the probe: {events:?}"
    );
    (result, events)
}

/// W1 delta, I4 rows: one `AbsenceCovered` naming exactly I, after the COMMIT and before `Written`.
fn assert_covered_once(events: &[crate::watch::trace::WatchTrace], identity: &str) {
    use crate::watch::trace::WatchTrace;
    let covered: Vec<usize> = (0..events.len())
        .filter(|&i| matches!(events[i], WatchTrace::AbsenceCovered { .. }))
        .collect();
    assert_eq!(covered.len(), 1, "one AbsenceCovered: {events:?}");
    assert!(
        matches!(&events[covered[0]], WatchTrace::AbsenceCovered { identities } if *identities == [identity.to_string()]),
        "AbsenceCovered names exactly I: {events:?}"
    );
    let written = events
        .iter()
        .position(|e| matches!(e, WatchTrace::Written { .. }));
    assert!(
        written.is_some_and(|w| covered[0] < w),
        "AbsenceCovered before Written: {events:?}"
    );
}

/// W1 delta, I4 rows: a discarded result emits no `AbsenceCovered`.
fn assert_not_covered(events: &[crate::watch::trace::WatchTrace], row: &str) {
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, crate::watch::trace::WatchTrace::AbsenceCovered { .. })),
        "{row}: AbsenceCovered emitted: {events:?}"
    );
}

/// (files rows of I's spellings, identity rows of I's spellings, I's debt roles, `keep.toy` facts, stat pending)
type State = (usize, usize, Option<u8>, bool, bool);

fn state(data: &std::path::Path, identity: &str) -> State {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let count = |sql: &str| -> crate::store::Result<usize> {
                Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize)
            };
            let roles = c
                .query_row(
                    "SELECT roles FROM native_debt WHERE identity = ?1",
                    [identity],
                    |r| r.get::<_, u8>(0),
                )
                .ok();
            Ok((
                count("SELECT count(*) FROM files WHERE path IN ('gone.toy', 'GONE.toy')")?,
                count("SELECT count(*) FROM native_ids WHERE path IN ('gone.toy', 'GONE.toy')")?,
                roles,
                count("SELECT count(*) FROM files WHERE path = 'keep.toy'")? == 1,
                crate::store::watch_stat_pending(c)?,
            ))
        })
        .unwrap()
        .value
}

#[test]
fn a1_x_absent_retires_every_spelling_and_covers_in_one_commit() {
    let (base, data, mut ix, duty) = effect_fixture("a1-x-commit", true);
    assert_eq!(
        state(&data, &duty.identity),
        (2, 2, Some(Role::Content as u8), true, true),
        "fixture"
    );
    let (report, events) = traced(|| run_effect(&mut ix, &duty, false));
    let report = report.unwrap();
    assert_covered_once(&events, &duty.identity);
    let after = state(&data, &duty.identity);
    println!("report {report:?}; state {after:?}");
    assert_eq!(
        (after.0, after.1),
        (0, 0),
        "every committed spelling of I retired, facts and identity rows"
    );
    assert_eq!(after.2, None, "I's Content duty covered");
    assert_eq!(
        report.absent,
        vec![duty.identity.clone()],
        "coverage kind verified absence"
    );
    assert!(
        report.version.is_some(),
        "the retirement published a version"
    );
    assert!(after.3, "other facts unchanged");
    assert!(after.4, "watch_stat_pending left as it was");
    drop(ix);
    crate::store::retire_test_dir(&base);
}

#[test]
fn a1_x_absent_without_facts_is_a_metadata_only_commit() {
    let (base, data, mut ix, duty) = effect_fixture("a1-x-metadata", false);
    assert_eq!(
        state(&data, &duty.identity),
        (0, 0, Some(Role::Content as u8), true, true),
        "fixture"
    );
    let (report, events) = traced(|| run_effect(&mut ix, &duty, false));
    let report = report.unwrap();
    assert_covered_once(&events, &duty.identity);
    let after = state(&data, &duty.identity);
    println!("report {report:?}; state {after:?}");
    assert_eq!(
        report.absent,
        vec![duty.identity.clone()],
        "coverage kind verified absence"
    );
    assert_eq!(after.2, None, "I's Content duty covered");
    assert_eq!(report.version, None, "no version published");
    assert!(
        report.committed.is_some(),
        "Report.committed for a metadata-only COMMIT"
    );
    assert!(
        after.3 && after.4,
        "other facts and watch_stat_pending unchanged"
    );
    drop(ix);
    crate::store::retire_test_dir(&base);
}

fn assert_untouched(data: &std::path::Path, duty: &Duty, row: &str) {
    let after = state(data, &duty.identity);
    assert_eq!(
        after,
        (2, 2, Some(Role::Content as u8), true, true),
        "{row}: duty uncovered and nothing retired"
    );
}

#[test]
fn a1_x_loss_at_the_final_cut_discards_the_effect() {
    let (base, data, mut ix, duty) = effect_fixture("a1-x-loss", true);
    let (result, events) = traced(|| run_effect(&mut ix, &duty, true));
    assert_not_covered(&events, "loss at the final cut");
    // The run itself was traced: the re-commit without A1's effect reports its write.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, crate::watch::trace::WatchTrace::Written { .. })),
        "loss at the final cut: no Written traced: {events:?}"
    );
    println!("result {result:?}");
    // The sampled loss marks full recovery, whose queue reset subsumes I's debt row (queue::set_recovery).
    let after = state(&data, &duty.identity);
    assert_eq!(
        result.unwrap().absent,
        Vec::<String>::new(),
        "no A1 coverage at a lossy cut"
    );
    assert_eq!(
        (after.0, after.1, after.3, after.4),
        (2, 2, true, true),
        "nothing retired"
    );
    let recovery = Reader::open(&data)
        .unwrap()
        .read(|c| {
            Ok(c.query_row(
                "SELECT value FROM meta WHERE key = 'watch_recovery_pending'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok())
        })
        .unwrap()
        .value;
    assert_eq!(
        recovery.as_deref(),
        Some("true"),
        "watch_recovery_pending set"
    );
    drop(ix);
    crate::store::retire_test_dir(&base);
}

#[test]
fn a1_x_busy_discards_the_effect() {
    let (base, data, mut ix, duty) = effect_fixture("a1-x-busy", true);
    let blocker = rusqlite::Connection::open(data.join("graph.db")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (result, events) = traced(|| run_effect(&mut ix, &duty, false));
    blocker.execute_batch("ROLLBACK").unwrap();
    assert_not_covered(&events, "BUSY");
    drop(blocker);
    println!("result {result:?}");
    assert!(
        result.as_ref().is_err_and(|e| e.is_busy()),
        "BUSY: {result:?}"
    );
    assert_untouched(&data, &duty, "BUSY");
    drop(ix);
    crate::store::retire_test_dir(&base);
}

#[test]
fn a1_x_error_before_commit_discards_the_effect() {
    let (base, data, mut ix, duty) = effect_fixture("a1-x-error", true);
    crate::index::AFTER_WATCH_CUT.set(Some(Box::new(|| panic!("injected error before COMMIT"))));
    let (result, events) = traced(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_effect(&mut ix, &duty, false)
        }))
    });
    assert_not_covered(&events, "error before COMMIT");
    assert!(
        result.is_err(),
        "the injected error did not stop the attempt"
    );
    assert_untouched(&data, &duty, "error before COMMIT");
    drop(ix);
    crate::store::retire_test_dir(&base);
}

/// Review 85-B2 (A1 E2, R15:150–154): pressure in the debt load's reserving lookup follows the existing whole-batch
/// rule: the attempt fails with `WatchPayload`, which the watch loop turns into full recovery, instead of one duty
/// becoming ineligible. The committed name mapped to X is too long for the lookup's reservation.
#[test]
fn a1_e2_lookup_pressure_is_whole_batch_pressure() {
    use crate::watch::budget::Payload;
    // The effect fixture's "gone.toy" is 8.3-shaped (E4), so this duty has a long name.
    let base = temp_fixture("a1-e2-pressure");
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    let writer = Writer::open(&base.join("data")).unwrap().unwrap();
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, Toy);
    ix.sweep().unwrap();
    let path = "gone-longname.toy";
    let mut tx = ix.writer.begin().unwrap();
    tx.conn()
        .execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('native_map_valid', 'true')",
            [],
        )
        .unwrap();
    let endpoint = Endpoint {
        role: Role::Content,
        id: X,
        parent_id: [4; 16],
        kind: Kind::File,
    };
    assert!(
        tx.register_native(&[(path.into(), LIVE, endpoint)])
            .unwrap()
    );
    tx.finish().unwrap();
    let mut attempt = Attempt::default();
    (attempt.debt, attempt.inputs) = ix.debt_snapshot(Payload::default()).unwrap();
    assert_eq!(
        attempt.eligibility(&path_identity(path), path, Trigger::ReadMissing, Some(LIVE)),
        Ok(()),
        "fixture: X is unmapped and eligible before the long name"
    );
    let long = "p".repeat(200_000);
    assert!(
        !Payload::default().reserve_probe(long.as_bytes(), ix.root.path().as_os_str().len()),
        "fixture: the name exceeds an empty reservation"
    );
    let tx = ix.writer.begin().unwrap();
    // native_ids.path references files.path; the facts row's other columns are not read by the debt load.
    tx.conn()
        .execute(
            "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges)
             VALUES (?1, NULL, 'utf-8', 0, 0, '', 'ok', '[]')",
            [&long],
        )
        .unwrap();
    tx.conn()
        .execute(
            "INSERT INTO native_ids (path, volume, file_id) VALUES (?1, ?2, ?3)",
            rusqlite::params![long, X.volume, X.file_id],
        )
        .unwrap();
    tx.finish().unwrap();
    let loaded = ix.debt_snapshot(Payload::default());
    assert!(
        matches!(loaded, Err(crate::store::StoreError::WatchPayload)),
        "lookup pressure: {:?}",
        loaded.as_ref().map(|_| ())
    );
    drop(ix);
    crate::store::retire_test_dir(&base);
}
