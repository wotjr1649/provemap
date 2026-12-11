//! A1 acceptance matrix rows (A1 §10; stage-4 A1 plan r2, S7d), driven by the simulated provider S-T. With the gate
//! off, AR rows stop at the own-duty witness (inconclusive) and VR rows reach the attempt and recover (RED at the first
//! A1+ assertion).

use super::identity_tests::{
    Session, canary_quiet, create_file, debt, endpoint, file_line, has_symbol, read_of, rename,
    session, session_eq, verified,
};
use super::native::SimulatedNative;
use super::revision15_tests::{
    CANARY, Snapshot, full_dump, idle, modify_data, put, recovery_route, remove_any,
};
use super::trace::WatchTrace;
use crate::index::path_identity;
use crate::store::Reader;
use crate::store::native::Role;
use crate::toy::Toy;
use notify::event::RenameMode;
use std::path::PathBuf;

mod k_rows;
mod n_rows;
mod w1_rows;

pub(crate) type DebtRows = Vec<(String, i64, i64)>;
/// A fixture action run under a hold, with the session's simulated provider.
pub(crate) type Act<'a> = Option<Box<dyn FnOnce(&SimulatedNative) + 'a>>;
pub(crate) type Reads = Vec<(String, &'static str, bool)>;
/// Sees every held event with the provider and a reader; returns how many batches it sent.
pub(crate) type Hook<'a> = &'a mut dyn FnMut(&WatchTrace, &SimulatedNative, &mut Reader) -> usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Eq,
    Lh,
}

/// The A1 witness holds: the segment's registration and the post-COMMIT coverage event.
pub(crate) fn a1_held(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Registered {
            busy: false,
            fits: true
        } | WatchTrace::AbsenceCovered { .. }
    )
}

/// Whether every batch sent so far was absorbed, given (sent, absorbed) for this session's provider and for name-only
/// batches. The counts are cumulative over the session; a kind's absorptions can never exceed its sends, so equality
/// means every batch of the current segment was absorbed too.
pub(crate) fn segment_absorbed(native: (usize, usize), name_only: (usize, usize)) -> bool {
    native.1 >= native.0 && name_only.1 >= name_only.0
}

/// Evaluator self-check (review 83-B2): one kind's absorptions never stand in for another's.
#[test]
fn a1_segment_witness_counts_each_kind() {
    // (provider sent, provider absorbed), (name-only sent, name-only absorbed), complete
    let rows = [
        ((5, 4), (1, 1), false), // P6 with one provider batch pending: the review's counterexample
        ((5, 5), (1, 0), false), // the name-only trigger pending
        ((5, 5), (1, 1), true),  // a complete mixed segment
        ((3, 2), (0, 0), false), // provider-only, one pending
        ((3, 3), (0, 0), true),  // provider-only, complete
    ];
    for (native, name_only, complete) in rows {
        assert_eq!(
            segment_absorbed(native, name_only),
            complete,
            "provider {native:?}, name-only {name_only:?}"
        );
    }
}

pub(crate) fn owes(rows: &[(String, i64, i64)], identity: &str) -> bool {
    let duty = (Role::Content as i64) | (Role::FileTarget as i64);
    rows.iter()
        .any(|(id, _, roles)| id == identity && roles & duty != 0)
}

/// One observed case, with everything its verdict reads.
pub(crate) struct Run {
    pub seen: Vec<WatchTrace>,
    /// The committed debt at the first held registration that owes I's duty.
    pub own: Option<DebtRows>,
    /// Content reads from that witness to the end of the case.
    pub since_witness: Reads,
    /// At the held `AbsenceCovered`: its identities, the committed debt and the facts rows of I's spellings.
    pub covered: Option<(Vec<String>, DebtRows, i64)>,
    /// Content reads between the held `AbsenceObserving` and `AbsenceObserved` for I (when both are held).
    pub observing: Option<Reads>,
    pub snap: Snapshot,
    pub reads: Reads,
    pub left: DebtRows,
    pub report: String,
    pub base: PathBuf,
    pub root: PathBuf,
}

/// Reads the case until the first idle wait after `batches` batches. `first` runs under the hold of the first
/// `Absorbed` (when the session holds it), so what it sends is pending for the same attempt. At the first held
/// registration that owes I's duty, once every batch sent so far was absorbed before it, counted per kind (the segment's
/// batches; reviews 82-B4 and 83-B2), the witness is taken and `vr` (the VR removal and its records) runs under the hold; an
/// owing registration before that is counted as premature in the report and is not the witness;
/// `hook` sees every held event; `then` runs further segments before the evidence is taken.
#[allow(clippy::too_many_arguments)]
pub(crate) fn observe(
    mut s: Session,
    mark: usize,
    i: &str,
    spellings: &[&str],
    batches: usize,
    mut first: Act<'_>,
    mut vr: Act<'_>,
    hook: Hook<'_>,
    then: &mut dyn FnMut(&mut Session) -> Vec<WatchTrace>,
) -> Run {
    let identity = path_identity(i);
    let (mut own, mut own_mark, mut covered) = (None, None, None);
    let (mut observing_mark, mut observed_mark) = (None, None);
    let sent = std::cell::Cell::new(0);
    let mut premature = 0;
    let spelling_list = spellings
        .iter()
        .map(|p| format!("'{}'", p.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ");
    let (sim, reader, counters) = (&s.sim, &mut s.reader, s.watch.counters.clone());
    let watch = &s.watch;
    let outcome = watch.interval(
        |e, p| p.absorbed == batches + sent.get() && idle(e),
        &mut |e| {
            match e {
                WatchTrace::Absorbed { .. } if first.is_some() => {
                    first.take().unwrap()(sim);
                }
                WatchTrace::Registered { .. } if own.is_none() => {
                    let rows = debt(reader);
                    let complete = segment_absorbed(
                        (sim.sent(), watch.absorbed_from(Some(sim.registration()))),
                        (watch.name_only_sent(), watch.absorbed_from(None)),
                    );
                    if owes(&rows, &identity) && !complete {
                        premature += 1;
                    } else if owes(&rows, &identity) {
                        own = Some(rows);
                        own_mark = Some(counters.reads.lock().unwrap().len());
                        if let Some(vr) = vr.take() {
                            vr(sim);
                        }
                    }
                }
                WatchTrace::AbsenceCovered { identities } if covered.is_none() => {
                    let facts = reader
                        .read(|conn| {
                            Ok(conn.query_row(
                                &format!(
                                    "SELECT count(*) FROM files WHERE path IN ({spelling_list})"
                                ),
                                [],
                                |r| r.get::<_, i64>(0),
                            )?)
                        })
                        .unwrap()
                        .value;
                    covered = Some((identities.clone(), debt(reader), facts));
                }
                WatchTrace::AbsenceObserving { identity: x } if *x == identity => {
                    observing_mark = Some(counters.reads.lock().unwrap().len());
                }
                WatchTrace::AbsenceObserved { identity: x, .. } if *x == identity => {
                    observed_mark = Some(counters.reads.lock().unwrap().len());
                }
                _ => {}
            }
            sent.set(sent.get() + hook(e, sim, reader));
        },
    );
    let mut seen = match outcome {
        Ok(seen) => seen,
        Err(inconclusive) => {
            let report = format!("observer inconclusive: {inconclusive:?}");
            s.close(&report);
            panic!("{report}");
        }
    };
    seen.extend(then(&mut s));
    // Review 87 diagnostics: this session's observation and attempt lines (its loop thread names its base).
    let key = s.base.file_name().unwrap().to_string_lossy().into_owned();
    let diagnostics = crate::index::absence::diags_for(&key).join("\n");
    let (snap, reads, left) = (s.snap(), s.reads_since(mark), debt(&mut s.reader));
    let since_witness = own_mark.map(|m| s.reads_since(m)).unwrap_or_default();
    let observing = observing_mark
        .zip(observed_mark)
        .map(|(from, to)| s.reads_since(from)[..to - from].to_vec());
    let report = format!(
        "own-duty snapshot {own:?} (premature owing registrations {premature})\npost-COMMIT snapshot {covered:?}\n{seen:?}\nreads {reads:?}\ndebt {left:?}\n{}\ndiagnostics:\n{diagnostics}",
        snap.dump
    );
    let root = s.root.clone();
    let base = s.close(&report);
    Run {
        seen,
        own,
        since_witness,
        covered,
        observing,
        snap,
        reads,
        left,
        report,
        base,
        root,
    }
}

/// The verdict of an A1+ case: the own-duty witness (else inconclusive), then `recovery_route` empty (the first A1+
/// assertion), the row's correctness, then A1's remaining positive assertions in the order of A1 §10; the first mismatch
/// panics. A passing case retires its fixture.
pub(crate) fn a1_plus(
    run: Run,
    i: &str,
    class: Class,
    correct: impl FnOnce(&Run) -> Option<String>,
) {
    let report = &run.report;
    if run.own.is_none() {
        panic!("observer inconclusive: own-duty witness not reached\n{report}");
    }
    assert!(
        recovery_route(&run.seen).is_empty(),
        "recovery_route is not empty\n{report}"
    );
    if let Some(wrong) = correct(&run) {
        panic!("{wrong}\n{report}");
    }
    let identity = path_identity(i);
    assert!(run.left.is_empty(), "leftover native_debt\n{report}");
    assert!(
        run.seen
            .iter()
            .any(|e| matches!(e, WatchTrace::AbsenceObserved { identity: x, absent: true } if *x == identity)),
        "no AbsenceObserved {{ I, absent: true }}\n{report}"
    );
    assert!(
        run.covered
            .as_ref()
            .is_some_and(|(ids, rows, facts)| ids.contains(&identity)
                && !owes(rows, &identity)
                && *facts == 0),
        "no held post-COMMIT snapshot with I covered and C_I retired\n{report}"
    );
    assert!(
        !read_of(&run.since_witness, i),
        "a content read at I after the witness\n{report}"
    );
    match class {
        Class::Eq => {
            assert!(
                !read_of(&run.reads, CANARY),
                "the canary was read\n{report}"
            );
            let full = full_dump(&run.root, &run.base.join("full"), Toy);
            assert_eq!(run.snap.dump, full, "not equal to a full build\n{report}");
        }
        Class::Lh => assert!(
            canary_quiet(&run.snap, &run.reads),
            "the canary was read\n{report}"
        ),
    }
    crate::store::retire_test_dir(&run.base);
}

fn none(_: &WatchTrace, _: &SimulatedNative, _: &mut Reader) -> usize {
    0
}

fn no_more(_: &mut Session) -> Vec<WatchTrace> {
    vec![]
}

const T: &str = "tmp-longname.toy";
const F: &str = "final-longname.toy";

/// F has the new symbol, read once through the verified handle, and T has no line.
fn saved(run: &Run) -> Option<String> {
    if !has_symbol(&run.snap.dump, F, "newbody") {
        Some("F does not have the new symbol".into())
    } else if verified(&run.reads, F) != 1 {
        Some("F was not read exactly once through the verified handle".into())
    } else if file_line(&run.snap.dump, T).is_some() {
        Some("T has a line".into())
    } else {
        None
    }
}

/// How the observing attempt of a P6 case becomes a sweep (the promoted variant has its own driver, below).
#[derive(Clone, Copy)]
enum Sweep {
    /// A name-only event at an alias-shaped name transfers stat health, so the next attempt is a stat sweep.
    Stat,
}

fn held_absorbed(event: &WatchTrace) -> bool {
    a1_held(event) || matches!(event, WatchTrace::Absorbed { .. })
}

/// Same-directory save through T of a never-committed admitted object X (P1, P2, P6). AR: T is renamed over F before
/// any record is sent; VR: only Added/Modified(T) are sent, and the rename and the Old/New records follow the witness.
/// With `sweep`, its name-only event is sent first and the records are sent under the hold of its absorption, so they
/// are pending for the same attempt.
fn same_directory_save(name: &str, class: Class, vr: bool, sweep: Option<Sweep>) -> Run {
    let files = [(F, "def oldbody\n")];
    let held = if sweep.is_some() {
        held_absorbed
    } else {
        a1_held
    };
    let s = if class == Class::Eq {
        session_eq(name, &files, held)
    } else {
        session(name, &files, held)
    };
    put(&s.root, T, "def newbody\n");
    let (t, f) = (s.path(T), s.path(F));
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    let (f_old, t_old) = (endpoint(&f, Role::Old), endpoint(&t, Role::Old));
    let mark = s.mark();
    let (t2, f2) = (t.clone(), f.clone());
    let (t3, f3) = (t.clone(), f.clone());
    let operate = move || {
        std::fs::rename(&t3, &f3).unwrap();
        endpoint(&f3, Role::FileTarget)
    };
    let send_rest = move |sim: &SimulatedNative, new| {
        for (kind, path, e) in [
            (remove_any(), &f2, f_old),
            (rename(RenameMode::From), &t2, t_old),
            (rename(RenameMode::To), &f2, new),
        ] {
            sim.send_endpoints(kind, &[(path.clone(), e)]).unwrap();
        }
    };
    let rest = |sim: &SimulatedNative| send_rest(sim, operate());
    let records = move |sim: &SimulatedNative| {
        sim.send_endpoints(create_file(), &[(t.clone(), added)])
            .unwrap();
        sim.send_endpoints(modify_data(), &[(t.clone(), content)])
            .unwrap();
    };
    let Some(sweep) = sweep else {
        if vr {
            records(&s.sim);
            return observe(
                s,
                mark,
                T,
                &[T],
                5,
                None,
                Some(Box::new(rest)),
                &mut none,
                &mut no_more,
            );
        }
        // AR: the disappearance precedes routing by construction (review 82-B4). T is renamed over F (every endpoint was
        // captured before), and only then is every record sent, in the same order.
        let new = operate();
        records(&s.sim);
        send_rest(&s.sim, new);
        return observe(s, mark, T, &[T], 5, None, None, &mut none, &mut no_more);
    };
    let trigger = match sweep {
        Sweep::Stat => super::revision15_tests::event(remove_any(), &s.handle, &["GONE~1.TOY"]),
    };
    s.watch.send_name_only(trigger);
    let all = move |sim: &SimulatedNative| {
        records(sim);
        rest(sim);
    };
    observe(
        s,
        mark,
        T,
        &[T],
        6,
        Some(Box::new(all)),
        None,
        &mut none,
        &mut no_more,
    )
}

#[test]
fn a1_p1_same_directory_save_eq() {
    let run = same_directory_save("a1-p1-eq", Class::Eq, false, None);
    a1_plus(run, T, Class::Eq, saved);
}

#[test]
fn a1_p1_same_directory_save_lh() {
    let run = same_directory_save("a1-p1-lh", Class::Lh, false, None);
    a1_plus(run, T, Class::Lh, saved);
}

#[test]
fn a1_p2_vanished_after_registration_eq() {
    let run = same_directory_save("a1-p2", Class::Eq, true, None);
    a1_plus(run, T, Class::Eq, saved);
}

/// P3: P1 with OLD and NEW in different segments, NEW delivered first.
#[test]
fn a1_p3_old_and_new_in_different_segments_eq() {
    let s = session_eq("a1-p3", &[(F, "def oldbody\n")], a1_held);
    put(&s.root, T, "def newbody\n");
    let (t, f) = (s.path(T), s.path(F));
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    let (f_old, t_old) = (endpoint(&f, Role::Old), endpoint(&t, Role::Old));
    std::fs::rename(&t, &f).unwrap();
    let new = endpoint(&f, Role::FileTarget);
    let mark = s.mark();
    s.send(create_file(), &[(T, added)]);
    s.send(modify_data(), &[(T, content)]);
    s.send(remove_any(), &[(F, f_old)]);
    s.send(rename(RenameMode::To), &[(F, new)]);
    let run = observe(s, mark, T, &[T], 4, None, None, &mut none, &mut |s| {
        s.send(rename(RenameMode::From), &[(T, t_old)]);
        s.quiet(1, "the later OLD segment")
    });
    a1_plus(run, T, Class::Eq, saved);
}

/// P3b: VR control, not A1+. T's duty is covered by a verified read while T exists; T is then renamed over F.
#[test]
fn a1_p3b_covered_duty_then_rename_is_not_observed() {
    let mut s = session_eq(
        "a1-p3b",
        &[(F, "def oldbody\n")],
        super::revision15_tests::never,
    );
    put(&s.root, T, "def newbody\n");
    let (t, f) = (s.path(T), s.path(F));
    let mark1 = s.mark();
    s.send(create_file(), &[(T, endpoint(&t, Role::FileTarget))]);
    s.send(modify_data(), &[(T, endpoint(&t, Role::Content))]);
    let first = s.quiet(2, "segment 1");
    let reads1 = s.reads_since(mark1);
    let (f_old, t_old) = (endpoint(&f, Role::Old), endpoint(&t, Role::Old));
    std::fs::rename(&t, &f).unwrap();
    let new = endpoint(&f, Role::FileTarget);
    let mark2 = s.mark();
    s.send(remove_any(), &[(F, f_old)]);
    s.send(rename(RenameMode::From), &[(T, t_old)]);
    s.send(rename(RenameMode::To), &[(F, new)]);
    let second = s.quiet(3, "segment 2");
    let (snap, reads2) = (s.snap(), s.reads_since(mark2));
    let report = format!(
        "{first:?}\nreads 1 {reads1:?}\n{second:?}\nreads 2 {reads2:?}\n{}",
        snap.dump
    );
    let base = s.close(&report);
    let at_t = |reads: &Reads| reads.iter().filter(|(r, ..)| r == T).count();
    assert_eq!(
        at_t(&reads1),
        1,
        "segment 1: one content read at T\n{report}"
    );
    let identity = path_identity(T);
    assert!(
        !second.iter().any(|e| matches!(e,
            WatchTrace::AbsenceObserving { identity: x } | WatchTrace::AbsenceObserved { identity: x, .. } if *x == identity)),
        "segment 2 observed T\n{report}"
    );
    assert_eq!(at_t(&reads2), 0, "segment 2: a content read at T\n{report}");
    assert_eq!(
        verified(&reads2, F),
        1,
        "segment 2: F not verified once\n{report}"
    );
    assert!(
        recovery_route(&second).is_empty(),
        "segment 2 recovered\n{report}"
    );
    crate::store::retire_test_dir(&base);
}

/// P4: create, write and delete T: Added, Modified, Removed.
fn create_write_delete(name: &str, vr: bool) -> Run {
    let s = session_eq(name, &[], a1_held);
    put(&s.root, T, "def gonebody\n");
    let t = s.path(T);
    let (added, content, old) = (
        endpoint(&t, Role::FileTarget),
        endpoint(&t, Role::Content),
        endpoint(&t, Role::Old),
    );
    let mark = s.mark();
    let t2 = t.clone();
    let send_removed = move |sim: &SimulatedNative| {
        sim.send_endpoints(remove_any(), &[(t2.clone(), old)])
            .unwrap();
    };
    let rest = |sim: &SimulatedNative| {
        std::fs::remove_file(&t).unwrap();
        send_removed(sim);
    };
    if !vr {
        // AR: the disappearance precedes routing by construction (review 82-B4): T is deleted (its endpoints were
        // captured before), and only then are Added, Modified and Removed sent, in that order.
        std::fs::remove_file(s.path(T)).unwrap();
        s.send(create_file(), &[(T, added)]);
        s.send(modify_data(), &[(T, content)]);
        send_removed(&s.sim);
        return observe(s, mark, T, &[T], 3, None, None, &mut none, &mut no_more);
    }
    s.send(create_file(), &[(T, added)]);
    s.send(modify_data(), &[(T, content)]);
    {
        observe(
            s,
            mark,
            T,
            &[T],
            3,
            None,
            Some(Box::new(rest)),
            &mut none,
            &mut no_more,
        )
    }
}

fn no_t(run: &Run) -> Option<String> {
    file_line(&run.snap.dump, T).map(|line| format!("T has a line: {line}"))
}

#[test]
fn a1_p4_create_write_delete_ar() {
    let run = create_write_delete("a1-p4-ar", false);
    a1_plus(run, T, Class::Eq, no_t);
}

#[test]
fn a1_p4_create_write_delete_vr() {
    let run = create_write_delete("a1-p4-vr", true);
    a1_plus(run, T, Class::Eq, no_t);
}

/// P5: a committed T deleted, re-created as a new unmapped object, then renamed over F; T's spelling and identity retire.
#[test]
fn a1_p5_recreated_committed_name_is_retired() {
    let s = session_eq(
        "a1-p5",
        &[(T, "def tmpold\n"), (F, "def oldbody\n")],
        a1_held,
    );
    let (t, f) = (s.path(T), s.path(F));
    let t_gone = endpoint(&t, Role::Old);
    std::fs::remove_file(&t).unwrap();
    put(&s.root, T, "def newbody\n");
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    let (f_old, t_old) = (endpoint(&f, Role::Old), endpoint(&t, Role::Old));
    std::fs::rename(&t, &f).unwrap();
    let new = endpoint(&f, Role::FileTarget);
    let mark = s.mark();
    s.send(remove_any(), &[(T, t_gone)]);
    s.send(create_file(), &[(T, added)]);
    s.send(modify_data(), &[(T, content)]);
    s.send(remove_any(), &[(F, f_old)]);
    s.send(rename(RenameMode::From), &[(T, t_old)]);
    s.send(rename(RenameMode::To), &[(F, new)]);
    let run = observe(s, mark, T, &[T], 6, None, None, &mut none, &mut no_more);
    a1_plus(run, T, Class::Eq, saved);
}

/// The observing attempt is a sweep (the 4.2 guard): for `Stat`, a `StatTransfer` and then an
/// `AttemptStarted { sweep: true }` precede I's observation.
fn observed_in_a_sweep(run: &Run, sweep: Sweep) -> Option<String> {
    let identity = path_identity(T);
    let Some(at) = run
        .seen
        .iter()
        .position(|e| matches!(e, WatchTrace::AbsenceObserving { identity: x } if *x == identity))
    else {
        return Some("no AbsenceObserving for T".into());
    };
    let Some(start) = run.seen[..at]
        .iter()
        .rposition(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
    else {
        return Some("no attempt before the observation".into());
    };
    let swept = match sweep {
        Sweep::Stat => {
            matches!(
                run.seen[start],
                WatchTrace::AttemptStarted { sweep: true, .. }
            ) && run.seen[..start].contains(&WatchTrace::StatTransfer { busy: false })
        }
    };
    if !swept {
        return Some("the observing attempt is not the expected sweep".into());
    }
    saved(run)
}

#[test]
fn a1_p6_observed_by_the_stat_sweep_guard() {
    let run = same_directory_save("a1-p6", Class::Eq, false, Some(Sweep::Stat));
    a1_plus(run, T, Class::Eq, |run| {
        observed_in_a_sweep(run, Sweep::Stat)
    });
}

/// P6's promoted variant as the owner revised it (2026-12-11, review 88 owner question 2): an explicitly Content-only AR
/// promotion case. X is written at T, and T is renamed over F before any record is sent. The name-only `.gitignore`
/// change is sent, and under the hold of its absorption only Modified(T,X): a Content record at the vanished T, the 4.3
/// candidate, with no Stat signal. The observing attempt therefore starts named, and the queued `.gitignore` promotes it
/// to a sweep, whose 4.2 guard observes T. The four Stat-bearing P1 records (Added(T,X), Removed(F,old),
/// RenamedOld(T,X), RenamedNew(F,X)) are not delivered. F is indexed by the promoted walk's ordinary confined read; no F
/// duty is supplied, so there is no verified read of F. Limit: this does not prove the original five-record P1 save
/// through promotion.
#[test]
fn a1_p6_observed_by_a_promoted_sweep() {
    use crate::index::absence::{Trigger, Triggers, record_triggers};
    let triggers: std::sync::Arc<std::sync::Mutex<Triggers>> = Default::default();
    let sink = triggers.clone();
    let s = super::identity_tests::session_hooked(
        "a1-p6-promoted",
        &[(F, "def oldbody\n"), (".gitignore", "x\n")],
        held_absorbed,
        Box::new(move || record_triggers(sink)),
    );
    put(&s.root, T, "def newbody\n");
    let (t, f) = (s.path(T), s.path(F));
    let content = endpoint(&t, Role::Content);
    let x = content.id;
    let mark = s.mark();
    // AR: the disappearance precedes routing by construction.
    std::fs::rename(&t, &f).unwrap();
    std::fs::write(s.path(".gitignore"), "y\n").unwrap();
    s.watch.send_name_only(super::revision15_tests::event(
        modify_data(),
        &s.handle,
        &[".gitignore"],
    ));
    let modified = move |sim: &SimulatedNative| {
        sim.send_endpoints(modify_data(), &[(t.clone(), content)])
            .unwrap();
    };
    let run = observe(
        s,
        mark,
        T,
        &[T],
        2,
        Some(Box::new(modified)),
        None,
        &mut none,
        &mut no_more,
    );
    // F's committed native witness is X.
    let witnessed: i64 = Reader::open(&run.base.join("data"))
        .unwrap()
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT count(*) FROM native_ids WHERE path = ?1 AND volume = ?2 AND file_id = ?3",
                rusqlite::params![F, x.volume.to_vec(), x.file_id.to_vec()],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value;
    let identity = path_identity(T);
    let triggers = triggers.lock().unwrap().clone();
    a1_plus(run, T, Class::Eq, |run| {
        let Some(at) = run.seen.iter().position(
            |e| matches!(e, WatchTrace::AbsenceObserving { identity: x } if *x == identity),
        ) else {
            return Some("no AbsenceObserving for T".into());
        };
        let Some(start) = run.seen[..at]
            .iter()
            .rposition(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
        else {
            return Some("no attempt before the observation".into());
        };
        let mine: Vec<_> = triggers
            .iter()
            .filter(|(x, _)| *x == identity)
            .map(|(_, t)| *t)
            .collect();
        let f_reads = run.reads.iter().filter(|(r, ..)| r == F).count();
        if !matches!(
            run.seen[start],
            WatchTrace::AttemptStarted {
                sweep: false,
                recovery: false,
                ..
            }
        ) {
            Some(format!(
                "the observing attempt did not start named: {:?}",
                run.seen[start]
            ))
        } else if !run.seen[start..at].contains(&WatchTrace::SweepPromoted) {
            Some(
                "no SweepPromoted between the observing attempt's start and the observation".into(),
            )
        } else if mine != [Trigger::NotDiscovered] {
            Some(format!("T's observation triggers: {mine:?}"))
        } else if !has_symbol(&run.snap.dump, F, "newbody") {
            Some("F does not have the new symbol".into())
        } else if f_reads != 1 || verified(&run.reads, F) != 0 {
            Some(format!(
                "F was not read exactly once by an ordinary confined read: {f_reads} reads, {} verified",
                verified(&run.reads, F)
            ))
        } else if witnessed != 1 {
            Some(format!(
                "F's committed native witness is not X ({witnessed} rows)"
            ))
        } else if read_of(&run.reads, T) {
            Some("a read at T".into())
        } else {
            file_line(&run.snap.dump, T).map(|line| format!("T has a line: {line}"))
        }
    });
}

/// P8: BUSY before the observing attempt's COMMIT (an external write lock taken at `AbsenceObserved`, released at the
/// BUSY failure); the duty stays uncovered and a later attempt observes again and covers.
#[test]
fn a1_p8_busy_before_commit_observes_again() {
    fn held(event: &WatchTrace) -> bool {
        a1_held(event)
            || matches!(
                event,
                WatchTrace::AbsenceObserved { absent: true, .. }
                    | WatchTrace::AttemptFailed { busy: true }
            )
    }
    let s = session_eq("a1-p8", &[], held);
    put(&s.root, T, "def gonebody\n");
    let t = s.path(T);
    let (added, content, old) = (
        endpoint(&t, Role::FileTarget),
        endpoint(&t, Role::Content),
        endpoint(&t, Role::Old),
    );
    let db = s.data.join("graph.db");
    let mark = s.mark();
    s.send(create_file(), &[(T, added)]);
    s.send(modify_data(), &[(T, content)]);
    let mut blocker: Option<rusqlite::Connection> = None;
    let (mut busy, mut observations) = (false, 0);
    let run = observe(
        s,
        mark,
        T,
        &[T],
        3,
        None,
        Some(Box::new(move |sim: &SimulatedNative| {
            std::fs::remove_file(&t).unwrap();
            sim.send_endpoints(remove_any(), &[(t.clone(), old)])
                .unwrap();
        })),
        &mut |e, _, _| {
            match e {
                WatchTrace::AbsenceObserved { .. } => {
                    observations += 1;
                    if blocker.is_none() && !busy {
                        let c = rusqlite::Connection::open(&db).unwrap();
                        c.execute_batch("BEGIN IMMEDIATE").unwrap();
                        blocker = Some(c);
                    }
                }
                WatchTrace::AttemptFailed { busy: true } => {
                    busy = true;
                    if let Some(c) = blocker.take() {
                        c.execute_batch("ROLLBACK").unwrap();
                    }
                }
                _ => {}
            }
            0
        },
        &mut no_more,
    );
    let (data, identity) = (run.base.join("data"), path_identity(T));
    a1_plus(run, T, Class::Eq, |run| {
        if !busy || observations < 2 {
            return Some(format!(
                "BUSY {busy}, observations {observations}: the retry was not observed"
            ));
        }
        // Structural, minimum and freshness readers in one snapshot: ready, no T line, no T debt.
        let one = Reader::open(&data)
            .unwrap()
            .read(|conn| {
                let ready = crate::store::completion(conn)?.require_ready().is_ok();
                let line = crate::store::dump(conn)?.contains(&format!("\"{T}\""));
                let owed: i64 = conn.query_row(
                    "SELECT count(*) FROM native_debt WHERE identity = ?1",
                    [&identity],
                    |r| r.get(0),
                )?;
                Ok((ready, line, owed))
            })
            .unwrap()
            .value;
        (one != (true, false, 0))
            .then(|| format!("one-snapshot readers: {one:?}"))
            .or_else(|| no_t(run))
    });
}

/// P9: one surviving hard link. Added(U, X) makes U a second admitted link of X; T is removed before routing, so U's live
/// link count is 1: U is verified-read, T is Absent.
#[test]
fn a1_p9_one_surviving_hard_link() {
    const U: &str = "link-longname.toy";
    let s = session_eq("a1-p9", &[], a1_held);
    put(&s.root, T, "def linkbody\n");
    let (t, u) = (s.path(T), s.path(U));
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    std::fs::hard_link(&t, &u).unwrap();
    let u_added = endpoint(&u, Role::FileTarget);
    std::fs::remove_file(&t).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(T, added)]);
    s.send(modify_data(), &[(T, content)]);
    s.send(create_file(), &[(U, u_added)]);
    let run = observe(s, mark, T, &[T], 3, None, None, &mut none, &mut no_more);
    a1_plus(run, T, Class::Eq, |run| {
        if !has_symbol(&run.snap.dump, U, "linkbody") || verified(&run.reads, U) != 1 {
            Some("U not indexed through one verified read".into())
        } else {
            no_t(run)
        }
    });
}

/// P10: an ignored name I with a native Content record for an unmapped X under a valid map, I gone at routing: the 4.3
/// candidate, then Absent. X's own record is sent too.
#[test]
fn a1_p10_ignored_name_gone_at_routing() {
    const I: &str = "ignored-longname.toy";
    const X: &str = "admitted-longname.toy";
    let s = session_eq(
        "a1-p10",
        &[
            (".gitignore", "ignored-longname.toy\n"),
            (I, "def ignoredone\n"),
        ],
        a1_held,
    );
    put(&s.root, X, "def xray\n");
    let x = endpoint(&s.path(X), Role::Content);
    let x_added = endpoint(&s.path(X), Role::FileTarget);
    std::fs::remove_file(s.path(I)).unwrap();
    let mark = s.mark();
    s.send(modify_data(), &[(I, x)]);
    s.send(create_file(), &[(X, x_added)]);
    let run = observe(s, mark, I, &[I], 2, None, None, &mut none, &mut no_more);
    a1_plus(run, I, Class::Eq, |run| {
        if !has_symbol(&run.snap.dump, X, "xray") {
            Some("X not indexed".into())
        } else {
            file_line(&run.snap.dump, I).map(|line| format!("I has a line: {line}"))
        }
    });
}

/// V1-EQ's operations through the named pipeline (review 87-B6): the single Content record carries no Stat signal, so the
/// observing attempt is not a sweep (`AttemptStarted { sweep: false }` and no `SweepPromoted` before the observation),
/// and D's observation is entered with the trigger ReadMissing, which only the verified read's exact Missing enqueues
/// (4.1); then A1+ as V1-EQ.
#[test]
fn a1_v1_eq_observed_through_the_named_read() {
    const D: &str = "delta-longname.toy";
    let triggers: std::sync::Arc<std::sync::Mutex<crate::index::absence::Triggers>> =
        Default::default();
    let sink = triggers.clone();
    let s = super::identity_tests::session_hooked(
        "a1-v1-eq-named",
        &[],
        a1_held,
        Box::new(move || crate::index::absence::record_triggers(sink)),
    );
    put(&s.root, D, "def deltaone\n");
    let d = endpoint(&s.path(D), Role::Content);
    std::fs::remove_file(s.path(D)).unwrap();
    let mark = s.mark();
    s.send(modify_data(), &[(D, d)]);
    let run = observe(s, mark, D, &[D], 1, None, None, &mut none, &mut no_more);
    let identity = path_identity(D);
    let triggers = triggers.lock().unwrap().clone();
    a1_plus(run, D, Class::Eq, |run| {
        let Some(at) = run.seen.iter().position(
            |e| matches!(e, WatchTrace::AbsenceObserving { identity: x } if *x == identity),
        ) else {
            return Some("no AbsenceObserving for D".into());
        };
        let Some(start) = run.seen[..at]
            .iter()
            .rposition(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
        else {
            return Some("no attempt before the observation".into());
        };
        let named = matches!(
            run.seen[start],
            WatchTrace::AttemptStarted {
                sweep: false,
                recovery: false,
                ..
            }
        ) && !run.seen[start..at].contains(&WatchTrace::SweepPromoted);
        let mine: Vec<_> = triggers
            .iter()
            .filter(|(x, _)| *x == identity)
            .map(|(_, t)| *t)
            .collect();
        if !named {
            Some(format!(
                "the observing attempt is not named: {:?}",
                run.seen[start]
            ))
        } else if mine != [crate::index::absence::Trigger::ReadMissing] {
            Some(format!("D's observation triggers: {mine:?}"))
        } else {
            file_line(&run.snap.dump, D).map(|line| format!("D has a line: {line}"))
        }
    });
}

/// V1-EQ: the operations of V1 (create D, capture its tuple, delete D, then send the record) with an unmodified canary.
#[test]
fn a1_v1_eq_vanished_unindexed_record() {
    const D: &str = "delta-longname.toy";
    let s = session_eq("a1-v1-eq", &[], a1_held);
    put(&s.root, D, "def deltaone\n");
    let d = endpoint(&s.path(D), Role::Content);
    std::fs::remove_file(s.path(D)).unwrap();
    let mark = s.mark();
    s.send(modify_data(), &[(D, d)]);
    let run = observe(s, mark, D, &[D], 1, None, None, &mut none, &mut no_more);
    a1_plus(run, D, Class::Eq, |run| {
        file_line(&run.snap.dump, D).map(|line| format!("D has a line: {line}"))
    });
}
