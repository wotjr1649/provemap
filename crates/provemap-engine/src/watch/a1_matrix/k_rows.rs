//! A1 §10 K rows (concurrency, covering and confinement) through S-T, failure-first, with per-branch assertions. With the
//! gate off no observation runs: rows whose hook lies inside the observation are "hook not reached"; K5 and the K7 twin
//! stop at the own-duty witness.

use super::*;
use crate::index::absence::calibration::{
    NOT_FOUND, REPARSE_ENCOUNTERED, file_id, junction, units,
};
use crate::index::absence::{self, B_SCAN, Hros, Step};
use crate::watch::identity_tests::session_hooked;
use crate::watch::revision15_tests::meta;
use std::path::Path;
use std::sync::{Arc, Mutex};

const L: &str = "tmp-longname.toy";

/// Holds for K rows: the A1 witnesses, the observation's trace and the attempt's write.
/// Relative parent components of the eligible observation cases: not 8.3-shaped, so E4 admits them (review 81-B2).
pub(super) const QD: &str = "parent-longdir";
pub(super) const AD: &str = "ancestor-longdir";

pub(super) fn k_held(event: &WatchTrace) -> bool {
    a1_held(event)
        || matches!(
            event,
            WatchTrace::AbsenceObserving { .. }
                | WatchTrace::AbsenceObserved { .. }
                | WatchTrace::Written { .. }
        )
}

pub(super) type Steps = Arc<Mutex<Vec<Step>>>;
/// Sends held records; returns how many batches.
type HeldRecords = Box<dyn FnOnce(&SimulatedNative) -> usize>;

/// Runs on the loop thread: records every observation step and the HROs, and runs `act` once at `at`.
pub(super) fn installer(
    steps: &Steps,
    hros: &Arc<Mutex<Hros>>,
    at: Option<Step>,
    act: impl FnOnce() + Send + 'static,
) -> Box<dyn FnOnce() + Send> {
    let (steps, hros) = (steps.clone(), hros.clone());
    Box::new(move || {
        absence::record_hros(hros);
        let mut act = Some(act);
        absence::install_hook(Box::new(move |step| {
            steps.lock().unwrap().push(step);
            if Some(step) == at
                && let Some(act) = act.take()
            {
                act();
            }
        }));
    })
}

/// Create, write and delete `rel` before any record is sent (AR): Added, Modified, Removed. Returns the batch count.
pub(super) fn create_write_delete_ar(s: &Session, rel: &str) -> usize {
    put(&s.root, rel, "def gonebody\n");
    let path = s.path(rel);
    let (added, content, old) = (
        endpoint(&path, Role::FileTarget),
        endpoint(&path, Role::Content),
        endpoint(&path, Role::Old),
    );
    std::fs::remove_file(&path).unwrap();
    s.send(create_file(), &[(rel, added)]);
    s.send(modify_data(), &[(rel, content)]);
    s.send(remove_any(), &[(rel, old)]);
    3
}

/// Records held until after the observing attempt's COMMIT: sent at the first held `AbsenceCovered` or `Written` after
/// I's `AbsenceObserved`; at the next held registration, the committed debt and `watch_recovery_pending` are taken.
struct Delayed {
    identity: String,
    send: Option<HeldRecords>,
    observed: bool,
    sent: bool,
    /// At the delayed records' own registration: (their debt row owes, recovery requested).
    at_own: Option<(bool, bool)>,
}

impl Delayed {
    fn new(identity: &str, send: impl FnOnce(&SimulatedNative) -> usize + 'static) -> Self {
        Delayed {
            identity: path_identity(identity),
            send: Some(Box::new(send)),
            observed: false,
            sent: false,
            at_own: None,
        }
    }

    fn hook<'a>(
        &'a mut self,
        i: &str,
    ) -> impl FnMut(&WatchTrace, &SimulatedNative, &mut Reader) -> usize + 'a {
        let i = path_identity(i);
        move |e, sim, reader| match e {
            WatchTrace::AbsenceObserved { identity, .. } if *identity == i => {
                self.observed = true;
                0
            }
            WatchTrace::AbsenceCovered { .. } | WatchTrace::Written { .. }
                if self.observed && !self.sent =>
            {
                self.sent = true;
                self.send.take().map_or(0, |send| send(sim))
            }
            WatchTrace::Registered { .. } if self.sent && self.at_own.is_none() => {
                let owes = owes(&debt(reader), &self.identity);
                let recovery = reader
                    .read(|conn| meta(conn, "watch_recovery_pending"))
                    .unwrap()
                    .value
                    .as_deref()
                    == Some("true");
                self.at_own = Some((owes, recovery));
                0
            }
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    Either,
    Absent,
    NotAbsent,
}

/// The K verdict: the hook (else "hook not reached"), the own-duty witness, then the branch I's observation took, with
/// A1 §10's per-branch assertions; zero content reads in the observation's interval when `quiet`; EQ equality after
/// quiescence. Returns the run for row-specific evidence.
fn k_verdict(
    run: &Run,
    i: &str,
    hook: Option<bool>,
    expect: Expect,
    delayed: Option<&Delayed>,
    recovery_only: bool,
    quiet: bool,
) {
    let report = &run.report;
    if hook == Some(false) {
        panic!("observer inconclusive: hook not reached\n{report}");
    }
    if run.own.is_none() {
        panic!("observer inconclusive: own-duty witness not reached\n{report}");
    }
    let identity = path_identity(i);
    let observed = run.seen.iter().find_map(|e| match e {
        WatchTrace::AbsenceObserved {
            identity: x,
            absent,
        } if *x == identity => Some(*absent),
        _ => None,
    });
    let Some(absent) = observed else {
        panic!("no AbsenceObserved for I\n{report}");
    };
    if absent {
        assert!(
            expect != Expect::NotAbsent,
            "Absent where NotAbsent is required\n{report}"
        );
        if let Some(delayed) = delayed {
            let at_own = delayed.at_own;
            assert!(
                at_own.is_some_and(|(owes, recovery)| recovery || (owes && !recovery_only)),
                "Absent branch: the delayed record's registration shows no {} ({at_own:?})\n{report}",
                if recovery_only {
                    "recovery request"
                } else {
                    "debt row or recovery request"
                }
            );
        }
    } else {
        assert!(
            expect != Expect::Absent,
            "NotAbsent where Absent is required\n{report}"
        );
        assert!(
            !recovery_route(&run.seen).is_empty(),
            "NotAbsent branch: no full recovery\n{report}"
        );
        assert!(
            !run.seen.iter().any(
                |e| matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&identity))
            ),
            "NotAbsent branch: committed A1 coverage\n{report}"
        );
    }
    if quiet {
        assert!(
            run.observing.as_ref().is_some_and(|reads| reads.is_empty()),
            "content reads in the observation's interval: {:?}\n{report}",
            run.observing
        );
    }
    let full = full_dump(&run.root, &run.base.join("full"), Toy);
    assert_eq!(run.snap.dump, full, "not equal to a full build\n{report}");
}

pub(super) fn reached(steps: &Steps, at: Step) -> bool {
    steps.lock().unwrap().contains(&at)
}

/// `count` non-admitted entries of 40 characters in `dir`, so its enumeration takes several buffers.
pub(super) fn many(dir: &str, count: usize) -> Vec<(String, &'static str)> {
    (0..count)
        .map(|n| (format!("{dir}/{n:0>36}.bin"), ""))
        .collect()
}

pub(super) fn files<'a>(owned: &'a [(String, &'static str)]) -> Vec<(&'a str, &'a str)> {
    owned.iter().map(|(p, t)| (p.as_str(), *t)).collect()
}

/// K3: between scan buffers, an object appears at an equivalent spelling of L and is renamed to L in case only. NotAbsent,
/// or Absent with the Added/RenamedOld/RenamedNew records held until after the COMMIT.
#[test]
fn a1_k3_case_only_rename_between_buffers() {
    let (steps, hros) = Default::default();
    let entries = many("many-entries-dir", 1_200);
    let base_files = files(&entries);
    let slot: Arc<Mutex<Option<PathBuf>>> = Default::default();
    let root_slot = slot.clone();
    let s = session_hooked(
        "a1-k3",
        &base_files,
        k_held,
        installer(&steps, &hros, Some(Step::AfterBuffer(1)), move || {
            let root = root_slot.lock().unwrap().clone().unwrap();
            std::fs::write(
                root.join("many-entries-dir/TMP-LONGNAME.toy"),
                "def zbody\n",
            )
            .unwrap();
            std::fs::rename(
                root.join("many-entries-dir/TMP-LONGNAME.toy"),
                root.join("many-entries-dir").join(L),
            )
            .unwrap();
        }),
    );
    *slot.lock().unwrap() = Some(s.root.clone());
    let rel = format!("many-entries-dir/{L}");
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, &rel);
    let (variant, leaf) = (s.path("many-entries-dir/TMP-LONGNAME.toy"), s.path(&rel));
    let mut delayed = Delayed::new(&rel, move |sim| {
        let z = endpoint(&leaf, Role::FileTarget);
        let old = endpoint(&leaf, Role::Old);
        sim.send_endpoints(create_file(), &[(variant.clone(), z)])
            .unwrap();
        sim.send_endpoints(rename(RenameMode::From), &[(variant.clone(), old)])
            .unwrap();
        sim.send_endpoints(rename(RenameMode::To), &[(leaf.clone(), z)])
            .unwrap();
        3
    });
    let run = observe(
        s,
        mark,
        &rel,
        &[&rel],
        batches,
        None,
        None,
        &mut delayed.hook(&rel),
        &mut |_| vec![],
    );
    k_verdict(
        &run,
        &rel,
        Some(reached(&steps, Step::AfterBuffer(1))),
        Expect::Either,
        Some(&delayed),
        false,
        false,
    );
    crate::store::retire_test_dir(&run.base);
}

/// K4: between O2 and O3, T is re-created as a new object Z. NotAbsent, or Absent with Added/Modified(T, Z) held.
#[test]
fn a1_k4_recreated_between_o2_and_o3() {
    let (steps, hros) = Default::default();
    let slot: Arc<Mutex<Option<PathBuf>>> = Default::default();
    let root_slot = slot.clone();
    let s = session_hooked(
        "a1-k4",
        &[],
        k_held,
        installer(&steps, &hros, Some(Step::BetweenO2O3), move || {
            let root = root_slot.lock().unwrap().clone().unwrap();
            std::fs::write(root.join(L), "def zbody\n").unwrap();
        }),
    );
    *slot.lock().unwrap() = Some(s.root.clone());
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, L);
    let leaf = s.path(L);
    let mut delayed = Delayed::new(L, move |sim| {
        let (z, content) = (
            endpoint(&leaf, Role::FileTarget),
            endpoint(&leaf, Role::Content),
        );
        sim.send_endpoints(create_file(), &[(leaf.clone(), z)])
            .unwrap();
        sim.send_endpoints(modify_data(), &[(leaf.clone(), content)])
            .unwrap();
        2
    });
    let run = observe(
        s,
        mark,
        L,
        &[L],
        batches,
        None,
        None,
        &mut delayed.hook(L),
        &mut |_| vec![],
    );
    k_verdict(
        &run,
        L,
        Some(reached(&steps, Step::BetweenO2O3)),
        Expect::Either,
        Some(&delayed),
        false,
        false,
    );
    crate::store::retire_test_dir(&run.base);
}

/// K5: expected Absent. The same-directory save of P1 with RenamedNew(F, X) held until after A's COMMIT; its own
/// registration shows its debt row or a recovery request, and the next attempt handles it.
#[test]
fn a1_k5_renamed_new_held_until_after_the_commit() {
    const F: &str = "final-longname.toy";
    let s = session_eq("a1-k5", &[(F, "def oldbody\n")], k_held);
    put(&s.root, L, "def newbody\n");
    let (t, f) = (s.path(L), s.path(F));
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    let (f_old, t_old) = (endpoint(&f, Role::Old), endpoint(&t, Role::Old));
    std::fs::rename(&t, &f).unwrap();
    let new = endpoint(&f, Role::FileTarget);
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    s.send(modify_data(), &[(L, content)]);
    s.send(remove_any(), &[(F, f_old)]);
    s.send(rename(RenameMode::From), &[(L, t_old)]);
    let mut delayed = Delayed::new(F, move |sim| {
        sim.send_endpoints(rename(RenameMode::To), &[(f.clone(), new)])
            .unwrap();
        1
    });
    let run = observe(
        s,
        mark,
        L,
        &[L],
        4,
        None,
        None,
        &mut delayed.hook(L),
        &mut |_| vec![],
    );
    k_verdict(&run, L, None, Expect::Absent, Some(&delayed), false, false);
    crate::store::retire_test_dir(&run.base);
}

/// K6: between O3 and O4 the parent Q moves away (`away`), or away and back (`aba`). Away: NotAbsent and recovery;
/// ABA: NotAbsent as Away, or Absent with the directory records held and a full-recovery request at their registration.
/// Zero content reads within the observation's interval.
fn k6(case: &str) {
    let (steps, hros) = Default::default();
    let slot: Arc<Mutex<Option<PathBuf>>> = Default::default();
    let root_slot = slot.clone();
    let back = case == "aba";
    let s = session_hooked(
        &format!("a1-k6-{case}"),
        &[(&format!("{QD}/keep-longname.toy"), "def keepbody\n")],
        k_held,
        installer(&steps, &hros, Some(Step::BetweenO3O4), move || {
            let root = root_slot.lock().unwrap().clone().unwrap();
            std::fs::rename(root.join(QD), root.join(format!("{QD}-away"))).unwrap();
            if back {
                std::fs::rename(root.join(format!("{QD}-away")), root.join(QD)).unwrap();
            }
        }),
    );
    *slot.lock().unwrap() = Some(s.root.clone());
    let rel = format!("{QD}/{L}");
    let (q, away) = (s.path(QD), s.path(&format!("{QD}-away")));
    let (q_old, q_target) = (endpoint(&q, Role::Old), endpoint(&q, Role::DirTarget));
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, &rel);
    let mut delayed = Delayed::new(QD, move |sim| {
        sim.send_endpoints(rename(RenameMode::From), &[(q.clone(), q_old)])
            .unwrap();
        sim.send_endpoints(rename(RenameMode::To), &[(away.clone(), q_target)])
            .unwrap();
        if back {
            sim.send_endpoints(rename(RenameMode::From), &[(away.clone(), q_old)])
                .unwrap();
            sim.send_endpoints(rename(RenameMode::To), &[(q.clone(), q_target)])
                .unwrap();
            4
        } else {
            2
        }
    });
    let run = observe(
        s,
        mark,
        &rel,
        &[&rel],
        batches,
        None,
        None,
        &mut delayed.hook(&rel),
        &mut |_| vec![],
    );
    let expect = if back {
        Expect::Either
    } else {
        Expect::NotAbsent
    };
    k_verdict(
        &run,
        &rel,
        Some(reached(&steps, Step::BetweenO3O4)),
        expect,
        Some(&delayed),
        true,
        true,
    );
    crate::store::retire_test_dir(&run.base);
}

#[test]
fn a1_k6_parent_moved_away() {
    k6("away");
}

#[test]
fn a1_k6_parent_moved_away_and_back() {
    k6("aba");
}

/// K7 integration twin: a parent whose raw entry count exceeds B_SCAN gives NotAbsent with the scan-bound reason, and
/// recovery, with no committed A1 coverage and no later-record witness. The B_SCAN + 1 entries exist before the
/// startup and are ignored through `.gitignore`, so the walk skips them; O3 counts every raw entry it examines,
/// whatever the ignore rules say (A1 §4 O6 :148–150; O3 reads only H's entries, :146; `absence::scan` charges each
/// parsed entry before its name check).
#[test]
fn a1_k7_twin_over_the_scan_bound() {
    let mut entries = many("huge-listing-dir", B_SCAN + 1);
    entries.push((".gitignore".into(), "huge-listing-dir/*.bin\n"));
    let observations: Arc<Mutex<absence::Observations>> = Default::default();
    let sink = observations.clone();
    let s = session_hooked(
        "a1-k7-twin",
        &files(&entries),
        k_held,
        Box::new(move || absence::record_observations(sink)),
    );
    let rel = format!("huge-listing-dir/{L}");
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, &rel);
    let run = observe(
        s,
        mark,
        &rel,
        &[&rel],
        batches,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    let report = &run.report;
    if run.own.is_none() {
        panic!("observer inconclusive: own-duty witness not reached\n{report}");
    }
    let identity = path_identity(&rel);
    let observing = run
        .seen
        .iter()
        .position(|e| matches!(e, WatchTrace::AbsenceObserving { identity: x } if *x == identity));
    if run.seen[..observing.unwrap_or(run.seen.len())]
        .iter()
        .any(|e| matches!(e, WatchTrace::LossMarked { .. }))
    {
        panic!("fixture precondition: a loss before the observing attempt\n{report}");
    }
    let recorded = observations.lock().unwrap().clone();
    assert!(
        recorded.iter().any(|(id, observation)| *id == identity
            && *observation == absence::Observation::NotAbsent(Some(absence::Reason::Budget))),
        "no scan-bound refusal for I: {recorded:?}\n{report}"
    );
    k_verdict(&run, &rel, None, Expect::NotAbsent, None, false, false);
    crate::store::retire_test_dir(&run.base);
}

/// K8: prefix substitution on owned fixture paths, with every HRO recorded (RootDirectory file ID, component,
/// NTSTATUS). (i) Between O1 and O2 the ancestor `a` of Q is moved away and a new `a` holding `q/L` is created:
/// the O2 HRO relative to H returns STATUS_OBJECT_NAME_NOT_FOUND and the result is NotAbsent through O4 (H's final path
/// changed: ParentChanged). (ii) The same with `a` replaced by a junction to an owned directory outside the root that
/// holds `q/L`. (iii) The junction is in place before O1: the descent fails at that component and the outside
/// directories' IDs are never opened. Zero content reads within the observation in all three.
fn k8(case: &str) {
    type Ids = Option<([u8; 16], [u8; 16])>;
    type Outcome = Option<Result<(), String>>;
    let (steps, hros): (Steps, Arc<Mutex<Hros>>) = Default::default();
    let opened: Arc<Mutex<absence::Opened>> = Default::default();
    let observations: Arc<Mutex<absence::Observations>> = Default::default();
    let (sink, observed_sink) = (opened.clone(), observations.clone());
    let slot: Arc<Mutex<Option<PathBuf>>> = Default::default();
    let (ids, outcome): (Arc<Mutex<Ids>>, Arc<Mutex<Outcome>>) = Default::default();
    let (root_slot, id_slot, done) = (slot.clone(), ids.clone(), outcome.clone());
    let substitute = case.to_string();
    let at = (case != "iii").then_some(Step::AfterO1);
    let s = session_hooked(
        &format!("a1-k8-{case}"),
        &[(&format!("{AD}/{QD}/keep-longname.toy"), "def keepbody\n")],
        k_held,
        {
            let install = installer(&steps, &hros, at, move || {
                let root = root_slot.lock().unwrap().clone().unwrap();
                let (a, q) = id_slot.lock().unwrap().unwrap();
                let result =
                    substitute_prefix(&root, &substitute).and_then(|()| substituted(&root, a, q));
                *done.lock().unwrap() = Some(result);
            });
            Box::new(move || {
                absence::record_opened(sink);
                absence::record_observations(observed_sink);
                install();
            })
        },
    );
    *slot.lock().unwrap() = Some(s.root.clone());
    std::fs::create_dir(s.base.join("parking")).unwrap();
    let outside = s.base.join("outside");
    put(&outside, &format!("{QD}/{L}"), "def outsidebody\n");
    let outside_ids = [file_id(&outside), file_id(&outside.join(QD))];
    let h = file_id(&s.path(&format!("{AD}/{QD}")));
    *ids.lock().unwrap() = Some((file_id(&s.path(AD)), h));
    let rel = format!("{AD}/{QD}/{L}");
    let root = s.root.clone();
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, &rel);
    let before_o1: Act<'_> = (case == "iii").then(|| -> Box<dyn FnOnce(&SimulatedNative)> {
        Box::new(move |_| substitute_prefix(&root, "iii").unwrap())
    });
    let run = observe(
        s,
        mark,
        &rel,
        &[&rel],
        batches,
        None,
        before_o1,
        &mut none,
        &mut |_| vec![],
    );
    let recorded = hros.lock().unwrap().clone();
    let opened = opened.lock().unwrap().clone();
    let observations = observations.lock().unwrap().clone();
    let substitution = outcome.lock().unwrap().clone();
    let hook = match at {
        Some(at) => reached(&steps, at),
        None => !recorded.is_empty(),
    };
    let report = format!(
        "HROs {recorded:?}\nopened {opened:?}\nobservations {observations:?}\nsubstitution {substitution:?}\nH {h:?}\noutside {outside_ids:?}\n{}",
        run.report
    );
    if hook {
        let leaf = units(L);
        if case == "iii" {
            // The descent stops at the junction: STATUS_REPARSE_POINT_ENCOUNTERED, or the junction's own object (its ID,
            // with the reparse attribute and the mount-point tag) opened and refused by the checks (review 87-B3).
            let junction = file_id_of_junction(&run.root);
            assert!(
                recorded
                    .iter()
                    .any(|(_, c, status)| *c == units(AD) && *status == REPARSE_ENCOUNTERED)
                    || opened.iter().any(|(c, id, attributes, tag)| {
                        *c == units(AD)
                            && *id == junction
                            && attributes & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
                            && *tag == 0xA000_0003 // IO_REPARSE_TAG_MOUNT_POINT
                    }),
                "the descent did not stop at the junction\n{report}"
            );
            assert!(
                !recorded.iter().any(|(dir, ..)| *dir == junction),
                "a lookup relative to the junction\n{report}"
            );
            assert!(
                !recorded.iter().any(|(dir, ..)| outside_ids.contains(dir))
                    && !opened.iter().any(|(_, id, ..)| outside_ids.contains(id)),
                "an outside directory was opened\n{report}"
            );
        } else {
            assert!(
                matches!(substitution, Some(Ok(()))),
                "fixture precondition: the substitution\n{report}"
            );
            assert!(
                recorded
                    .iter()
                    .any(|(dir, c, status)| *dir == h && *c == leaf && *status == NOT_FOUND),
                "no O2 HRO relative to H returned STATUS_OBJECT_NAME_NOT_FOUND\n{report}"
            );
            assert!(
                observations.iter().any(|(x, o)| *x == path_identity(&rel)
                    && *o == absence::Observation::NotAbsent(Some(absence::Reason::ParentChanged))),
                "O4 did not reject the changed final path\n{report}"
            );
        }
    }
    k_verdict(&run, &rel, Some(hook), Expect::NotAbsent, None, false, true);
    crate::store::retire_test_dir(&run.base);
}

/// Replaces the ancestor `a` of Q at `a`'s name with a new directory holding `q/L` (i), or a junction to the outside
/// directory (ii, iii). Before O1 (iii), `a` is renamed away first. After O1 (i, ii) H is open on Q, and `a` cannot be
/// renamed while Q is below it (d88-k8diag2): Q itself is parked outside `a` on the same volume, the emptied `a` is
/// renamed away, and Q is moved back under it (review 88, d89-park). Returns the first failed step.
fn substitute_prefix(root: &Path, case: &str) -> Result<(), String> {
    let step = |what: &str, done: std::io::Result<()>| done.map_err(|e| format!("{what}: {e:?}"));
    let away = root.join(format!("{AD}-away"));
    let parking = root.parent().unwrap().join("parking");
    let parked = case != "iii";
    if parked {
        step(
            "park Q",
            std::fs::rename(root.join(AD).join(QD), parking.join(QD)),
        )?;
    }
    step(
        "move the ancestor away",
        std::fs::rename(root.join(AD), &away),
    )?;
    if parked {
        step(
            "move Q back under the moved ancestor",
            std::fs::rename(parking.join(QD), away.join(QD)),
        )?;
    }
    if case == "i" {
        put(root, &format!("{AD}/{QD}/{L}"), "def substitutebody\n");
    } else {
        junction(&root.join(AD), &root.parent().unwrap().join("outside"));
    }
    Ok(())
}

/// The identity and namespace preconditions of a post-O1 substitution: the moved-away ancestor is the original `a`, the
/// original Q (H's object) is under it, and `root/prel/L` exists in a directory other than Q.
fn substituted(root: &Path, a: [u8; 16], q: [u8; 16]) -> Result<(), String> {
    let id = |path: &Path| std::panic::catch_unwind(|| file_id(path)).ok();
    let away = root.join(format!("{AD}-away"));
    let prel = root.join(AD).join(QD);
    [
        (
            "the moved-away ancestor is the original",
            id(&away) == Some(a),
        ),
        (
            "Q is under the moved-away ancestor",
            id(&away.join(QD)) == Some(q),
        ),
        ("root/prel/L exists", prel.join(L).exists()),
        (
            "root/prel is a directory other than Q",
            id(&prel).is_some_and(|other| other != q),
        ),
    ]
    .into_iter()
    .find(|(_, holds)| !holds)
    .map_or(Ok(()), |(what, _)| Err(format!("{what}: false")))
}

/// The junction object's own file ID (opened without following it).
fn file_id_of_junction(root: &Path) -> [u8; 16] {
    file_id(&root.join(AD))
}

#[test]
fn a1_k8_ancestor_substituted_by_a_directory() {
    k8("i");
}

#[test]
fn a1_k8_ancestor_substituted_by_a_junction() {
    k8("ii");
}

#[test]
fn a1_k8_junction_in_place_before_o1() {
    k8("iii");
}
