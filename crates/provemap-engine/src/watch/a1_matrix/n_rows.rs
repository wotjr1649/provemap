//! A1 §10 N rows through S-T, in two layers (stage-4 A1 plan r2, S7 :168–172): (a) full recovery and no committed A1
//! coverage; (b) for duties that are eligible and must be refused by the observation, `AbsenceObserved { absent: false }`
//! for I; for duties ineligible by E1–E5, no `AbsenceObserving` for I. With the gate off, (a) holds and (b) is RED for
//! the refused group (no observation runs) and GREEN for the ineligible group. Every relative parent component of an
//! eligible observation case is non-8.3-shaped, so E4 admits it (review 81-B2), and a refused case needs its own-duty
//! witness before its layers count (an unreached witness or hook is inconclusive).

use super::k_rows::{QD, Steps, create_write_delete_ar, files, installer, k_held, many, reached};
use super::*;
use crate::index::absence::B_SCAN;
use crate::index::absence::calibration::file_id;
use crate::index::absence::{self, Hros, Rechecks, Step};
use crate::test_fixtures::{set_short_name, temp_fixture};
use crate::watch::identity_tests::session_hooked;
use crate::watch::identity_tests::session_with;
use crate::watch::revision15_tests::meta;
use notify::event::CreateKind;
use std::path::Path;
use std::sync::{Arc, Mutex};

const L: &str = "tmp-longname.toy";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    /// Eligible, and refused by the observation.
    Refused,
    /// Ineligible by E1–E5: never observed.
    Ineligible,
}

/// Layers (a) and (b) for I's spellings; a passing case retires its fixture.
fn layered(run: &Run, spellings: &[&str], group: Group) {
    let report = &run.report;
    let ids: Vec<String> = spellings.iter().map(|s| path_identity(s)).collect();
    if group == Group::Refused && run.own.is_none() {
        panic!("observer inconclusive: own-duty witness not reached\n{report}");
    }
    assert!(
        !recovery_route(&run.seen).is_empty(),
        "(a) no full recovery\n{report}"
    );
    assert!(
        !run.seen.iter().any(|e| matches!(e,
            WatchTrace::AbsenceCovered { identities } if identities.iter().any(|x| ids.contains(x)))),
        "(a) committed A1 coverage\n{report}"
    );
    match group {
        Group::Refused => assert!(
            run.seen.iter().any(|e| matches!(e,
                WatchTrace::AbsenceObserved { identity, absent: false } if ids.contains(identity))),
            "(b) no AbsenceObserved {{ I, absent: false }}\n{report}"
        ),
        Group::Ineligible => assert!(
            !run.seen.iter().any(|e| matches!(e,
                WatchTrace::AbsenceObserving { identity } if ids.contains(identity))),
            "(b) AbsenceObserving for an ineligible I\n{report}"
        ),
    }
}

fn retire(run: Run) {
    crate::store::retire_test_dir(&run.base);
}

/// VR in the directory QD: `QD/L` is created and its Added/Modified records are routed while it exists; at the
/// own-duty witness `QD/L` is removed and `act` changes the parent before the attempt.
fn vr_in_q(name: &str, act: impl FnOnce(&Path) + 'static) -> Run {
    vr_in(session_eq(name, &[], k_held), act, &mut none)
}

/// [vr_in_q] in the session `s`, with `hook` seeing every held event.
fn vr_in(s: Session, act: impl FnOnce(&Path) + 'static, hook: Hook<'_>) -> Run {
    let rel = format!("{QD}/{L}");
    put(&s.root, &rel, "def gonebody\n");
    let path = s.path(&rel);
    let (added, content) = (
        endpoint(&path, Role::FileTarget),
        endpoint(&path, Role::Content),
    );
    let mark = s.mark();
    s.send(create_file(), &[(&rel, added)]);
    s.send(modify_data(), &[(&rel, content)]);
    let root = s.root.clone();
    let at_witness = move |_: &SimulatedNative| {
        std::fs::remove_file(root.join(QD).join(L)).unwrap();
        act(&root);
    };
    observe(
        s,
        mark,
        &rel,
        &[&rel],
        2,
        None,
        Some(Box::new(at_witness)),
        hook,
        &mut |_| vec![],
    )
}

/// N1: the raw 8.3 spelling of a long name, and a literal 8.3-shaped long name (E4).
#[test]
fn a1_n1_raw_short_spelling() {
    const SHORT: &str = "TMPLON~1.TOY";
    let s = session_eq("a1-n1-raw", &[], k_held);
    put(&s.root, L, "def gonebody\n");
    set_short_name(&s.path(L), SHORT);
    let path = s.path(L);
    let (added, content, old) = (
        endpoint(&path, Role::FileTarget),
        endpoint(&path, Role::Content),
        endpoint(&path, Role::Old),
    );
    std::fs::remove_file(&path).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(SHORT, added)]);
    s.send(modify_data(), &[(SHORT, content)]);
    s.send(remove_any(), &[(SHORT, old)]);
    let run = observe(
        s,
        mark,
        SHORT,
        &[SHORT, L],
        3,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    layered(&run, &[SHORT, L], Group::Ineligible);
    retire(run);
}

#[test]
fn a1_n1_literal_short_shaped_long_name() {
    const LITERAL: &str = "TMPLON~2.TOY";
    let s = session_eq("a1-n1-literal", &[], k_held);
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, LITERAL);
    let run = observe(
        s,
        mark,
        LITERAL,
        &[LITERAL],
        batches,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    layered(&run, &[LITERAL], Group::Ineligible);
    retire(run);
}

/// N2: the parent is renamed away and re-created under the same name before the attempt: parent ID ≠ Q.
#[test]
fn a1_n2_parent_replaced_before_the_attempt() {
    let run = vr_in_q("a1-n2", |root| {
        std::fs::rename(root.join(QD), root.join(format!("{QD}-old"))).unwrap();
        std::fs::create_dir(root.join(QD)).unwrap();
    });
    let rel = format!("{QD}/{L}");
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// Removes the Everyone deny entry `a1_n3` added, also when the case panics, so the fixture stays removable.
struct Undeny(PathBuf);

impl Drop for Undeny {
    fn drop(&mut self) {
        let _ = std::process::Command::new("icacls")
            .arg(&self.0)
            .args(["/remove:d", "*S-1-1-0"])
            .output();
    }
}

/// N3: the parent denies FILE_LIST_DIRECTORY (an owned fixture directory's ACL, through the system `icacls`). The denial
/// is placed at the held `AbsenceObserving` for I, after the attempt's ordinary discovery has listed the parent, and
/// removed at the held `AbsenceObserved` for I (review 81-B2): the observation's own open or scan meets it. Gate off,
/// the hook is not reached (inconclusive).
#[test]
fn a1_n3_parent_denies_listing() {
    let s = session_eq("a1-n3", &[], k_held);
    let rel = format!("{QD}/{L}");
    put(&s.root, &rel, "def gonebody\n");
    let path = s.path(&rel);
    let (added, content) = (
        endpoint(&path, Role::FileTarget),
        endpoint(&path, Role::Content),
    );
    let parent = s.path(QD);
    let identity = path_identity(&rel);
    let mark = s.mark();
    s.send(create_file(), &[(&rel, added)]);
    s.send(modify_data(), &[(&rel, content)]);
    let at_witness = move |_: &SimulatedNative| std::fs::remove_file(&path).unwrap();
    let denied: std::cell::RefCell<Option<Undeny>> = Default::default();
    let reached = std::cell::Cell::new(false);
    let mut deny = |e: &WatchTrace, _: &SimulatedNative, _: &mut Reader| {
        match e {
            WatchTrace::AbsenceObserving { identity: x } if *x == identity && !reached.get() => {
                let out = std::process::Command::new("icacls")
                    .arg(&parent)
                    .args(["/deny", "*S-1-1-0:(RD)"])
                    .output()
                    .unwrap();
                *denied.borrow_mut() = Some(Undeny(parent.clone()));
                assert!(
                    out.status.success(),
                    "fixture precondition: icacls /deny: {out:?}"
                );
                reached.set(true);
            }
            WatchTrace::AbsenceObserved { identity: x, .. } if *x == identity => {
                drop(denied.borrow_mut().take());
            }
            _ => {}
        }
        0
    };
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observe(
            s,
            mark,
            &rel,
            &[&rel],
            2,
            None,
            Some(Box::new(at_witness)),
            &mut deny,
            &mut |_| vec![],
        )
    }));
    drop(denied.borrow_mut().take());
    let run = run.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    if run.own.is_none() {
        panic!(
            "observer inconclusive: own-duty witness not reached\n{}",
            run.report
        );
    }
    if !reached.get() {
        panic!(
            "observer inconclusive: hook not reached (the held AbsenceObserving for I)\n{}",
            run.report
        );
    }
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// N6: a reparse entry named L (a junction to an owned directory) where the duty's object was.
#[test]
fn a1_n6_reparse_entry_named_l() {
    let run = vr_in_q("a1-n6-reparse", |root| {
        let elsewhere = root.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        crate::index::absence::calibration::junction(&root.join(QD).join(L), &elsewhere);
    });
    let rel = format!("{QD}/{L}");
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// Sets the per-directory case-sensitive flag of an owned fixture directory with the system `fsutil`, then proves it by
/// creating two names that differ only in case (`fsutil` exits 0 even when it is refused); `Err` when the test's
/// ordinary token cannot set it (the prerequisite is then unavailable, reported and never passed).
fn case_sensitive(dir: &Path) -> Result<(), String> {
    let out = std::process::Command::new("fsutil")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(dir)
        .arg("enable")
        .output()
        .map_err(|e| e.to_string())?;
    let (lower, upper) = (dir.join("cs-probe"), dir.join("CS-PROBE"));
    std::fs::write(&lower, "").unwrap();
    let distinct = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&upper)
        .is_ok();
    std::fs::remove_file(&lower).unwrap();
    if distinct {
        std::fs::remove_file(&upper).unwrap();
        Ok(())
    } else {
        Err(format!(
            "the flag is not set (fsutil {}: {})",
            out.status,
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }
}

/// N6: a case-sensitive parent.
#[test]
fn a1_n6_case_sensitive_parent() {
    let prerequisite: Arc<Mutex<Option<Result<(), String>>>> = Default::default();
    let slot = prerequisite.clone();
    let run = vr_in_q("a1-n6-case", move |root| {
        *slot.lock().unwrap() = Some(case_sensitive(&root.join(QD)));
    });
    if let Some(Err(error)) = prerequisite.lock().unwrap().clone() {
        panic!(
            "prerequisite unavailable: case-sensitive flag: {error}\n{}",
            run.report
        );
    }
    let rel = format!("{QD}/{L}");
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// N7: the parent is delete-pending when O4 re-reads H (review 87-B1). At the own-duty witness (`QD/L` removed, so `QD`
/// is empty) a DELETE handle and an attribute handle are opened on `QD`; between O3 and O4 the hook sets
/// `FileDispositionInfo` DeleteFile = TRUE through the DELETE handle and reads DeletePending through the attribute handle,
/// opened before the set (the fixture precondition); at I's `AbsenceObserved` the disposition is cleared, so the
/// recovery sees `QD` as it was. A FILE_FLAG_DELETE_ON_CLOSE handle does not make `QD` delete-pending while it is open
/// (d87-n7, d87-diag).
#[test]
fn a1_n7_parent_delete_pending() {
    use crate::index::absence::tests::{delete_pending_of, dispose};
    use std::os::windows::fs::OpenOptionsExt;
    type Handles = Arc<Mutex<Option<(std::fs::File, std::fs::File)>>>;
    let (steps, hros): (Steps, Arc<Mutex<Hros>>) = Default::default();
    let rechecks: Arc<Mutex<Rechecks>> = Default::default();
    let handles: Handles = Default::default();
    let precondition: Arc<Mutex<Option<std::io::Result<bool>>>> = Default::default();
    let (at_hook, read) = (handles.clone(), precondition.clone());
    let install = installer(&steps, &hros, Some(Step::BetweenO3O4), move || {
        let pending = match at_hook.lock().unwrap().as_ref() {
            Some((delete, before)) => {
                dispose(delete, true).and_then(|()| delete_pending_of(before))
            }
            None => Err(std::io::Error::other("the handles were not opened")),
        };
        *read.lock().unwrap() = Some(pending);
    });
    let sink = rechecks.clone();
    let s = session_hooked(
        "a1-n7",
        &[],
        k_held,
        Box::new(move || {
            absence::record_rechecks(sink);
            install();
        }),
    );
    let qd = s.root.join(QD);
    std::fs::create_dir(&qd).unwrap();
    let q = file_id(&qd);
    let slot = handles.clone();
    let at_witness = move |root: &Path| {
        let open = |access: u32| {
            std::fs::OpenOptions::new()
                .access_mode(access)
                .share_mode(7)
                .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
                .open(root.join(QD))
                .unwrap()
        };
        // DELETE, and FILE_READ_ATTRIBUTES.
        *slot.lock().unwrap() = Some((open(0x0001_0000), open(0x80)));
    };
    let identity = path_identity(&format!("{QD}/{L}"));
    let mut cleared = None;
    let clear = handles.clone();
    let run = vr_in(s, at_witness, &mut |e, _, _| {
        if matches!(e, WatchTrace::AbsenceObserved { identity: x, .. } if *x == identity)
            && let Some((delete, _)) = clear.lock().unwrap().as_ref()
        {
            cleared.get_or_insert_with(|| dispose(delete, false).map_err(|e| e.to_string()));
        }
        0
    });
    drop(handles.lock().unwrap().take());
    let rechecks = rechecks.lock().unwrap().clone();
    let report = format!(
        "steps {:?}\nrechecks {rechecks:?}\nQ {q:?}\ncleared {cleared:?}\n{}",
        steps.lock().unwrap(),
        run.report
    );
    if !reached(&steps, Step::BetweenO3O4) {
        panic!("observer inconclusive: hook not reached\n{report}");
    }
    let precondition = precondition.lock().unwrap().take();
    assert!(
        matches!(precondition, Some(Ok(true))),
        "fixture precondition: parent DeletePending == true (read through a handle opened before the set): {precondition:?}\n{report}"
    );
    assert!(
        matches!(cleared, Some(Ok(()))),
        "fixture: the disposition was not cleared after the observation\n{report}"
    );
    assert_eq!(
        rechecks.last(),
        Some(&(true, q)),
        "O4 did not read the parent delete-pending\n{report}"
    );
    let rel = format!("{QD}/{L}");
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// N8: indexed T rewritten in place, then renamed over F (mapped Content vanished).
#[test]
fn a1_n8_indexed_rewritten_then_renamed_over() {
    const F: &str = "final-longname.toy";
    let s = session_eq(
        "a1-n8",
        &[(L, "def tmpold\n"), (F, "def oldbody\n")],
        k_held,
    );
    let (t, f) = (s.path(L), s.path(F));
    std::fs::write(&t, "def newbody\n").unwrap();
    let (content, t_old, f_old) = (
        endpoint(&t, Role::Content),
        endpoint(&t, Role::Old),
        endpoint(&f, Role::Old),
    );
    std::fs::rename(&t, &f).unwrap();
    let new = endpoint(&f, Role::FileTarget);
    let mark = s.mark();
    s.send(modify_data(), &[(L, content)]);
    s.send(remove_any(), &[(F, f_old)]);
    s.send(rename(RenameMode::From), &[(L, t_old)]);
    s.send(rename(RenameMode::To), &[(F, new)]);
    let run = observe(s, mark, L, &[L], 4, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// N9: a FileTarget whose object is committed elsewhere: A→B then B→C, with B's duty vanished.
#[test]
fn a1_n9_target_committed_elsewhere() {
    const A: &str = "alpha-longname.toy";
    const B: &str = "bravo-longname.toy";
    const C: &str = "charlie-longname.toy";
    let s = session_eq("a1-n9", &[(A, "def alphaone\n")], k_held);
    let (a, b, c) = (s.path(A), s.path(B), s.path(C));
    let (x_old, x_target) = (endpoint(&a, Role::Old), endpoint(&a, Role::FileTarget));
    std::fs::rename(&a, &b).unwrap();
    std::fs::rename(&b, &c).unwrap();
    let mark = s.mark();
    s.send(rename(RenameMode::From), &[(A, x_old)]);
    s.send(rename(RenameMode::To), &[(B, x_target)]);
    s.send(rename(RenameMode::From), &[(B, x_old)]);
    s.send(rename(RenameMode::To), &[(C, x_target)]);
    let run = observe(s, mark, B, &[B], 4, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[B], Group::Ineligible);
    retire(run);
}

/// N10: a vanished FileTarget at I whose simulated tuple ID is carried by an unrelated committed row U: I stays the
/// duty, E2 fails on the row, nothing is copied from or to U's path.
#[test]
fn a1_n10_target_tuple_carried_by_an_unrelated_row() {
    const U: &str = "unrelated-longname.toy";
    let mut s = session_eq("a1-n10", &[(U, "def unrelatedone\n")], k_held);
    let u_line = file_line(&s.snap().dump, U);
    put(&s.root, L, "def gonebody\n");
    let mut target = endpoint(&s.path(L), Role::FileTarget);
    target.id = endpoint(&s.path(U), Role::FileTarget).id;
    std::fs::remove_file(s.path(L)).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(L, target)]);
    let run = observe(s, mark, L, &[L], 1, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    assert_eq!(
        file_line(&run.snap.dump, U),
        u_line,
        "U's facts changed\n{}",
        run.report
    );
    assert!(
        file_line(&run.snap.dump, L).is_none(),
        "I has a line\n{}",
        run.report
    );
    retire(run);
}

/// N11: X has links T, U and W, with U and W admitted and recorded; T is removed before routing, so U's read sees a live
/// link count of 2 and recovers.
#[test]
fn a1_n11_two_surviving_links() {
    const U: &str = "ulink-longname.toy";
    const V: &str = "wlink-longname.toy";
    let s = session_eq("a1-n11", &[], k_held);
    put(&s.root, L, "def linkbody\n");
    let t = s.path(L);
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    std::fs::hard_link(&t, s.path(U)).unwrap();
    std::fs::hard_link(&t, s.path(V)).unwrap();
    let (u, v) = (
        endpoint(&s.path(U), Role::FileTarget),
        endpoint(&s.path(V), Role::FileTarget),
    );
    std::fs::remove_file(&t).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    s.send(modify_data(), &[(L, content)]);
    s.send(create_file(), &[(U, u)]);
    s.send(create_file(), &[(V, v)]);
    let run = observe(s, mark, L, &[L], 4, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// N12: a directory-typed DirTarget duty whose name vanished.
#[test]
fn a1_n12_vanished_directory_target() {
    const D: &str = "delta-directory";
    let s = session_eq("a1-n12", &[], k_held);
    std::fs::create_dir(s.path(D)).unwrap();
    let target = endpoint(&s.path(D), Role::DirTarget);
    std::fs::remove_dir(s.path(D)).unwrap();
    let mark = s.mark();
    s.send(
        notify::EventKind::Create(CreateKind::Folder),
        &[(D, target)],
    );
    let run = observe(s, mark, D, &[D], 1, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[D], Group::Ineligible);
    retire(run);
}

/// N14 (review 81-B1): a real stale native-debt tuple against the live registration. The duty is registered by the live
/// provider; at its own-duty witness hold, with T removed, its committed row is changed through a separate connection
/// (a test-only forgery of stored state, not a writer path) to an older generation, or to another root's ID (a replaced
/// root). The attempt that loads it fails E3: full recovery, and I is never observed.
fn n14(case: &str) {
    let s = session_eq(&format!("a1-n14-{case}"), &[], k_held);
    let other = s.base.join("other-root");
    std::fs::create_dir_all(&other).unwrap();
    let other_id = crate::index::absence::calibration::file_id(&other);
    let live = s.sim.registration();
    put(&s.root, L, "def gonebody\n");
    let t = s.path(L);
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    let (data, identity) = (s.data.clone(), path_identity(L));
    let forged: Arc<Mutex<Option<String>>> = Default::default();
    let slot = forged.clone();
    let stale = case.to_string();
    let at_witness = move |_: &SimulatedNative| {
        std::fs::remove_file(&t).unwrap();
        let c = rusqlite::Connection::open(data.join("graph.db")).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        let tuple = |c: &rusqlite::Connection| {
            c.query_row(
                "SELECT reg_volume, root_id, generation FROM native_debt WHERE identity = ?1",
                [&identity],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .ok()
        };
        let before = tuple(&c);
        let changed = match stale.as_str() {
            "older" => c.execute(
                "UPDATE native_debt SET generation = generation - 1 WHERE identity = ?1",
                [&identity],
            ),
            _ => c.execute(
                "UPDATE native_debt SET root_id = ?2 WHERE identity = ?1",
                (&identity, other_id.to_vec()),
            ),
        }
        .unwrap();
        let live_tuple = (
            live.volume.to_vec(),
            live.root_id.to_vec(),
            live.generation as i64,
        );
        *slot.lock().unwrap() = Some(if changed == 1 && before.as_ref() == Some(&live_tuple) {
            format!("forged {before:?} to {:?}", tuple(&c))
        } else {
            format!(
                "fixture precondition: {changed} rows changed, row before {before:?}, live {live_tuple:?}"
            )
        });
    };
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    s.send(modify_data(), &[(L, content)]);
    let run = observe(
        s,
        mark,
        L,
        &[L],
        2,
        None,
        Some(Box::new(at_witness)),
        &mut none,
        &mut |_| vec![],
    );
    let forged = forged.lock().unwrap().clone();
    if run.own.is_none() {
        panic!(
            "observer inconclusive: own-duty witness not reached\n{}",
            run.report
        );
    }
    match &forged {
        Some(done) if done.starts_with("forged") => {}
        other => panic!(
            "{}\n{}",
            other
                .as_deref()
                .unwrap_or("fixture precondition: no forgery"),
            run.report
        ),
    }
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

#[test]
fn a1_n14_older_generation() {
    n14("older");
}

#[test]
fn a1_n14_replaced_root() {
    n14("replaced");
}

/// A name-only fallback control, not an N row (review 81-B1): records whose provider is not the attested live one are
/// handled by the ordinary name-only route: no native duty, the existing ordinary absence, no recovery, no A1.
fn fallback_control(run: Run, i: &str) {
    let report = &run.report;
    let id = path_identity(i);
    assert!(run.own.is_none(), "a native duty was registered\n{report}");
    assert!(recovery_route(&run.seen).is_empty(), "recovered\n{report}");
    assert!(
        !run.seen.iter().any(|e| matches!(e, WatchTrace::AbsenceObserving { identity } if *identity == id)
            || matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&id))),
        "reached A1\n{report}"
    );
    assert!(run.left.is_empty(), "native_debt left\n{report}");
    assert!(
        file_line(&run.snap.dump, i).is_none(),
        "I has a line\n{report}"
    );
    retire(run);
}

/// Control: N14's former construction, a second provider whose registration is not the attested one (an older
/// generation, or another root).
fn n14_control(case: &str) {
    let s = session_eq(&format!("a1-n14-control-{case}"), &[], k_held);
    let other = s.base.join("other-root");
    std::fs::create_dir_all(&other).unwrap();
    let stale = match case {
        "older" => SimulatedNative::new(s.watch.send.clone(), &s.root, 0).unwrap(),
        _ => SimulatedNative::new(s.watch.send.clone(), &other, 1).unwrap(),
    };
    put(&s.root, L, "def gonebody\n");
    let t = s.path(L);
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    std::fs::remove_file(&t).unwrap();
    let mark = s.mark();
    stale
        .send_endpoints(create_file(), &[(t.clone(), added)])
        .unwrap();
    stale
        .send_endpoints(modify_data(), &[(t.clone(), content)])
        .unwrap();
    let run = observe(s, mark, L, &[L], 2, None, None, &mut none, &mut |_| vec![]);
    fallback_control(run, L);
}

#[test]
fn a1_control_rejected_provider_older_generation() {
    n14_control("older");
}

#[test]
fn a1_control_rejected_provider_other_root() {
    n14_control("replaced");
}

/// N15: T present with another object Z: the existing ID mismatch.
#[test]
fn a1_n15_present_with_another_object() {
    let s = session_eq("a1-n15", &[], k_held);
    put(&s.root, L, "def xbody\n");
    let t = s.path(L);
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    std::fs::remove_file(&t).unwrap();
    put(&s.root, L, "def zbody\n");
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    s.send(modify_data(), &[(L, content)]);
    let run = observe(s, mark, L, &[L], 2, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// N16: `.git` input never reaches A1, and the recorded HEAD is unchanged. Layer (a) is the no-coverage half only: a
/// `.git` record is not a duty, so recovery is not asserted.
#[test]
fn a1_n16_git_input_never_reaches_a1() {
    let mut s = session_eq("a1-n16", &[], k_held);
    let head = s.snap().head;
    let rel = format!(".git/{L}");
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
    let id = path_identity(&rel);
    assert!(
        !run.seen.iter().any(|e| matches!(e, WatchTrace::AbsenceObserving { identity } if *identity == id)
            || matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&id))),
        "`.git` input reached A1\n{report}"
    );
    assert_eq!(run.snap.head, head, "HEAD changed\n{report}");
    retire(run);
}

/// N17: a name-only alias-capable (8.3-shaped) vanished Content: recovery. N17b: a name-only ordinary long name
/// vanished: the existing ordinary absence, no recovery (an unchanged-behaviour control, not A1).
fn name_only(case: &str, rel: &str) -> Run {
    let s = session_eq(&format!("a1-n17-{case}"), &[], k_held);
    let mark = s.mark();
    let event = crate::watch::revision15_tests::event(modify_data(), &s.handle, &[rel]);
    s.watch.send_name_only(event);
    observe(
        s,
        mark,
        rel,
        &[rel],
        1,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    )
}

#[test]
fn a1_n17_name_only_alias_capable() {
    let run = name_only("alias", "TMPLON~1.TOY");
    layered(&run, &["TMPLON~1.TOY"], Group::Ineligible);
    retire(run);
}

#[test]
fn a1_n17b_name_only_ordinary_long_name() {
    let run = name_only("ordinary", L);
    let id = path_identity(L);
    assert!(
        recovery_route(&run.seen).is_empty(),
        "recovered\n{}",
        run.report
    );
    assert!(
        !run.seen
            .iter()
            .any(|e| matches!(e, WatchTrace::AbsenceObserving { identity } if *identity == id)),
        "observed\n{}",
        run.report
    );
    retire(run);
}

/// Sets `native_map_valid` in the committed store through a separate connection (a test-only forgery of the stored
/// value, not a writer path).
pub(super) fn force_validity(data: &Path, value: Option<&str>) {
    let c = rusqlite::Connection::open(data.join("graph.db")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    match value {
        Some(value) => c.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'native_map_valid'",
            [value],
        ),
        None => c.execute("DELETE FROM meta WHERE key = 'native_map_valid'", []),
    }
    .unwrap();
}

/// Removes `native_map_valid` in a live attested session (review 81-B1) and witnesses it independently: the marker is
/// absent and no `native_ids` row carries X's ID. A fixture precondition otherwise.
fn invalidate_map(s: &mut Session, x: &crate::watch::Endpoint) {
    force_validity(&s.data, None);
    let (valid, rows) = s
        .reader
        .read(|conn| {
            let rows: i64 = conn.query_row(
                "SELECT count(*) FROM native_ids WHERE file_id = ?1",
                [x.id.file_id.to_vec()],
                |r| r.get(0),
            )?;
            Ok((meta(conn, "native_map_valid")?, rows))
        })
        .unwrap()
        .value;
    assert!(
        valid.is_none() && rows == 0,
        "fixture precondition: map marker {valid:?}, {rows} native_ids rows for X"
    );
}

/// N18: `native_map_valid` absent, or not exactly "true", with zero rows for X, in a live attested session: recovery
/// (E2).
#[test]
fn a1_n18_map_validity_absent() {
    let mut s = session_eq("a1-n18-absent", &[], k_held);
    put(&s.root, L, "def gonebody\n");
    let path = s.path(L);
    let (added, content, old) = (
        endpoint(&path, Role::FileTarget),
        endpoint(&path, Role::Content),
        endpoint(&path, Role::Old),
    );
    std::fs::remove_file(&path).unwrap();
    invalidate_map(&mut s, &added);
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    s.send(modify_data(), &[(L, content)]);
    s.send(remove_any(), &[(L, old)]);
    let run = observe(s, mark, L, &[L], 3, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// Control: N18's former construction, an unattested session (name-only fallback, no native duty).
#[test]
fn a1_control_unattested_create_write_delete() {
    let s = session_with("a1-control-unattested-cwd", &[], Toy, k_held, false);
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, L);
    let run = observe(
        s,
        mark,
        L,
        &[L],
        batches,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    fallback_control(run, L);
}

#[test]
fn a1_n18_map_validity_not_exactly_true() {
    let mut s = session_eq("a1-n18-true", &[], k_held);
    force_validity(&s.data, Some("True"));
    let valid = s
        .reader
        .read(|conn| meta(conn, "native_map_valid"))
        .unwrap()
        .value;
    assert_eq!(
        valid.as_deref(),
        Some("True"),
        "fixture precondition: validity not forged"
    );
    let mark = s.mark();
    let batches = create_write_delete_ar(&s, L);
    let run = observe(
        s,
        mark,
        L,
        &[L],
        batches,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// N19: a FileTarget duty under an invalid map (marker removed in a live attested session, witnessed with zero rows for
/// X).
#[test]
fn a1_n19_target_under_an_invalid_map() {
    let mut s = session_eq("a1-n19", &[], k_held);
    put(&s.root, L, "def gonebody\n");
    let added = endpoint(&s.path(L), Role::FileTarget);
    std::fs::remove_file(s.path(L)).unwrap();
    invalidate_map(&mut s, &added);
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    let run = observe(s, mark, L, &[L], 1, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// Control: N19's former construction, an unattested session (name-only fallback, no native duty).
#[test]
fn a1_control_unattested_target() {
    let s = session_with("a1-control-unattested-target", &[], Toy, k_held, false);
    put(&s.root, L, "def gonebody\n");
    let added = endpoint(&s.path(L), Role::FileTarget);
    std::fs::remove_file(s.path(L)).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    let run = observe(s, mark, L, &[L], 1, None, None, &mut none, &mut |_| vec![]);
    fallback_control(run, L);
}

/// N20: the mapping is invalidated between registration and attempt (validity deleted at the own-duty witness).
#[test]
fn a1_n20_validity_lost_between_registration_and_attempt() {
    let s = session_eq("a1-n20", &[], k_held);
    put(&s.root, L, "def gonebody\n");
    let t = s.path(L);
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    let (data, path) = (s.data.clone(), t.clone());
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    s.send(modify_data(), &[(L, content)]);
    let at_witness = move |_: &SimulatedNative| {
        std::fs::remove_file(&path).unwrap();
        force_validity(&data, None);
    };
    let run = observe(
        s,
        mark,
        L,
        &[L],
        2,
        None,
        Some(Box::new(at_witness)),
        &mut none,
        &mut |_| vec![],
    );
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

/// N21 (integration): B_scan exceeded gives recovery; the K7 twin's construction (B_SCAN + 1 ignored entries present
/// before the startup).
#[test]
fn a1_n21_scan_bound_exceeded() {
    let mut entries = many("huge-listing-dir", B_SCAN + 1);
    entries.push((".gitignore".into(), "huge-listing-dir/*.bin\n"));
    let s = session_eq("a1-n21", &files(&entries), k_held);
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
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// N23a: an unchanged-behaviour control, not A1, predicted no recovery. A native Content record at a missing ignored name
/// I for X mapped at a sole healthy admitted U under the same parent with one live link: the mapped branch makes U the
/// duty, U is verified-read, I is never observed.
#[test]
fn a1_n23a_mapped_content_at_a_missing_ignored_name() {
    const I: &str = "ignored-longname.toy";
    const U: &str = "unit-longname.toy";
    let s = session_eq(
        "a1-n23a",
        &[
            (".gitignore", "ignored-longname.toy\n"),
            (U, "def unitone\n"),
        ],
        k_held,
    );
    let u = endpoint(&s.path(U), Role::Content);
    let mark = s.mark();
    s.send(modify_data(), &[(I, u)]);
    let run = observe(s, mark, I, &[I], 1, None, None, &mut none, &mut |_| vec![]);
    let report = &run.report;
    let id = path_identity(I);
    assert!(recovery_route(&run.seen).is_empty(), "recovered\n{report}");
    assert_eq!(verified(&run.reads, U), 1, "U not verified once\n{report}");
    assert!(
        !run.seen
            .iter()
            .any(|e| matches!(e, WatchTrace::AbsenceObserving { identity } if *identity == id)),
        "I observed\n{report}"
    );
    retire(run);
}

/// N23b: a vanished FileTarget at I (admitted with Added, ignored with RenamedNew) for X committed elsewhere (a row at
/// U): I is its duty and E2 fails on the row: full recovery.
fn n23b(case: &str) {
    const U: &str = "unit-longname.toy";
    let ignored = case == "ignored";
    let mut files = vec![(U, "def unitone\n")];
    if ignored {
        files.push((".gitignore", "tmp-longname.toy\n"));
    }
    let s = session_eq(&format!("a1-n23b-{case}"), &files, k_held);
    let target = endpoint(&s.path(U), Role::FileTarget);
    let kind = if ignored {
        rename(RenameMode::To)
    } else {
        create_file()
    };
    let mark = s.mark();
    s.send(kind, &[(L, target)]);
    let run = observe(s, mark, L, &[L], 1, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
}

#[test]
fn a1_n23b_admitted_target_committed_elsewhere() {
    n23b("admitted");
}

#[test]
fn a1_n23b_ignored_target_committed_elsewhere() {
    n23b("ignored");
}

/// N24, routing control (review 81-B2 decision on N24): a leaf containing `:` is rejected lexically before native
/// routing (`StreamName`): every batch is Dropped, with no read, no native debt and no A1 event. The typed name-rule result
/// for such a leaf passed to O1/O2 is the direct unit test `index::absence::tests::a1_leaf_name_rule`.
#[test]
fn a1_n24_colon_leaf_is_dropped_before_routing() {
    const BAD: &str = "tmp:longname.toy";
    let s = session_eq("a1-n24", &[], k_held);
    put(&s.root, L, "def gonebody\n");
    let t = s.path(L);
    let (added, content) = (endpoint(&t, Role::FileTarget), endpoint(&t, Role::Content));
    std::fs::remove_file(&t).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(BAD, added)]);
    s.send(modify_data(), &[(BAD, content)]);
    let run = observe(
        s,
        mark,
        BAD,
        &[BAD],
        2,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    let report = &run.report;
    let id = path_identity(BAD);
    let absorbed: Vec<_> = run
        .seen
        .iter()
        .filter_map(|e| match e {
            WatchTrace::Absorbed { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect();
    assert!(
        absorbed.len() == 2
            && absorbed
                .iter()
                .all(|o| *o == crate::watch::trace::Absorbed::Dropped),
        "not every batch Dropped: {absorbed:?}\n{report}"
    );
    assert!(run.reads.is_empty(), "a read\n{report}");
    assert!(
        run.own.is_none() && run.left.is_empty(),
        "native debt\n{report}"
    );
    assert!(
        !run.seen.iter().any(|e| matches!(e, WatchTrace::AbsenceObserving { identity } if *identity == id)
            || matches!(e, WatchTrace::AbsenceObserved { identity, .. } if *identity == id)
            || matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&id))),
        "reached A1\n{report}"
    );
    retire(run);
}

/// N25: distinct fold-equivalent parents under a case-sensitive ancestor (`casefold-ancestor`): `quebec-folder` and `QUEBEC-FOLDER`, both
/// case-insensitive. `QUEBEC-FOLDER` holds a committed admitted leaf; a duty for an unmapped X uses `quebec-folder`'s parent ID and
/// the fold-equivalent identity. NotAbsent and full recovery; `QUEBEC-FOLDER`'s facts stay unchanged. The prerequisite is the
/// per-directory flag on an owned fixture directory; when the test's token cannot set it the row is "prerequisite
/// unavailable", reported, open and never passed.
/// The case-sensitive ancestor of N25 and N25b (not 8.3-shaped).
const CA: &str = "casefold-ancestor";

///
/// The duty is registered by a single native Content record (4.3: X was created at `quebec-folder`'s leaf and deleted
/// before the record is sent), which carries no Stat signal, so the observing attempt is named and its verified read of
/// `quebec-folder`'s spelling meets exactly Missing (4.1). Records that carry Stat (Added, Removed) make the attempt a
/// sweep, which walks `QUEBEC-FOLDER`'s leaf as I and refuses it by the verified read before any observation (d87-n25b).
#[test]
fn a1_n25_distinct_fold_equivalent_parents() {
    const LEAF: &str = "leaf-longname.toy";
    let observations: Arc<Mutex<absence::Observations>> = Default::default();
    let sink = observations.clone();
    let mut s = session_hooked(
        "a1-n25",
        &[],
        k_held,
        Box::new(move || absence::record_observations(sink)),
    );
    std::fs::create_dir(s.path(CA)).unwrap();
    if let Err(error) = case_sensitive(&s.path(CA)) {
        let base = s.close("prerequisite unavailable");
        panic!(
            "prerequisite unavailable: case-sensitive flag on an owned fixture directory: {error} ({base:?})"
        );
    }
    std::fs::create_dir(s.path(&format!("{CA}/quebec-folder"))).unwrap();
    std::fs::create_dir(s.path(&format!("{CA}/QUEBEC-FOLDER"))).unwrap();
    let kept = format!("{CA}/QUEBEC-FOLDER/{LEAF}");
    put(&s.root, &kept, "def leafbody\n");
    let kept_path = s.path(&kept);
    s.send(
        create_file(),
        &[(&kept, endpoint(&kept_path, Role::FileTarget))],
    );
    s.send(
        modify_data(),
        &[(&kept, endpoint(&kept_path, Role::Content))],
    );
    s.quiet(2, "Q2's leaf");
    let kept_line = file_line(&s.snap().dump, &kept);
    let rel = format!("{CA}/quebec-folder/{LEAF}");
    put(&s.root, &rel, "def gonebody\n");
    let content = endpoint(&s.path(&rel), Role::Content);
    std::fs::remove_file(s.path(&rel)).unwrap();
    let mark = s.mark();
    s.send(modify_data(), &[(&rel, content)]);
    let run = observe(
        s,
        mark,
        &rel,
        &[&rel],
        1,
        None,
        None,
        &mut none,
        &mut |_| vec![],
    );
    assert!(
        kept_line.is_some(),
        "fixture precondition: Q2's leaf not committed\n{}",
        run.report
    );
    layered(&run, &[&rel], Group::Refused);
    // The all-prefix case-sensitive check refuses it at O1 (`casefold-ancestor`).
    let observations = observations.lock().unwrap().clone();
    assert!(
        observations
            .iter()
            .any(|(identity, observation)| *identity == path_identity(&rel)
                && *observation
                    == absence::Observation::NotAbsent(Some(absence::Reason::CaseSensitive))),
        "not refused by the case-sensitive check: {observations:?}\n{}",
        run.report
    );
    assert_eq!(
        file_line(&run.snap.dump, &kept),
        kept_line,
        "Q2's facts changed\n{}",
        run.report
    );
    retire(run);
}

/// N25b: without the flag the namespace prevents the collision (the direct O1b unit guard is the S4 H-test).
#[test]
fn a1_n25b_namespace_prevents_the_collision() {
    let base = temp_fixture("a1-n25b");
    std::fs::create_dir_all(base.join(CA).join("quebec-folder")).unwrap();
    let second = std::fs::create_dir(base.join(CA).join("QUEBEC-FOLDER"));
    assert_eq!(
        second.as_ref().map_err(|e| e.kind()),
        Err(std::io::ErrorKind::AlreadyExists),
        "a fold-equivalent sibling was created without the flag"
    );
    crate::store::retire_test_dir(&base);
}
