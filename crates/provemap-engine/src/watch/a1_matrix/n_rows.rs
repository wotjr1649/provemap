//! A1 §10 N rows through S-T, in two layers (stage-4 A1 plan r2, S7 :168–172): (a) full recovery and no committed A1
//! coverage; (b) for duties that are eligible and must be refused by the observation, `AbsenceObserved { absent: false }`
//! for I; for duties ineligible by E1–E5, no `AbsenceObserving` for I. With the gate off, (a) holds and (b) is RED for
//! the refused group (no observation runs) and GREEN for the ineligible group.

use super::k_rows::{create_write_delete_ar, files, k_held, many};
use super::*;
use crate::index::absence::B_SCAN;
use crate::test_fixtures::{set_short_name, temp_fixture};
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

/// VR in the directory `q`: `q/L` is created and its Added/Modified records are routed while it exists; at the
/// own-duty witness `q/L` is removed and `act` changes the parent before the attempt.
fn vr_in_q(name: &str, act: impl FnOnce(&Path) + 'static) -> Run {
    let s = session_eq(name, &[], k_held);
    let rel = format!("q/{L}");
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
        std::fs::remove_file(root.join("q").join(L)).unwrap();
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
        &mut none,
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
        std::fs::rename(root.join("q"), root.join("q-old")).unwrap();
        std::fs::create_dir(root.join("q")).unwrap();
    });
    let rel = format!("q/{L}");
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

/// N3: the parent denies FILE_LIST_DIRECTORY (an owned fixture directory's ACL, through the system `icacls`).
#[test]
fn a1_n3_parent_denies_listing() {
    let denied: Arc<Mutex<Option<Undeny>>> = Default::default();
    let slot = denied.clone();
    let run = vr_in_q("a1-n3", move |root| {
        let q = root.join("q");
        let out = std::process::Command::new("icacls")
            .arg(&q)
            .args(["/deny", "*S-1-1-0:(RD)"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "fixture precondition: icacls /deny: {out:?}"
        );
        *slot.lock().unwrap() = Some(Undeny(q));
    });
    let rel = format!("q/{L}");
    let undeny = denied.lock().unwrap().take();
    let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        layered(&run, &[&rel], Group::Refused)
    }));
    drop(undeny);
    if let Err(panic) = verdict {
        std::panic::resume_unwind(panic);
    }
    retire(run);
}

/// N6: a reparse entry named L (a junction to an owned directory) where the duty's object was.
#[test]
fn a1_n6_reparse_entry_named_l() {
    let run = vr_in_q("a1-n6-reparse", |root| {
        let elsewhere = root.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        crate::index::absence::calibration::junction(&root.join("q").join(L), &elsewhere);
    });
    let rel = format!("q/{L}");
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
        *slot.lock().unwrap() = Some(case_sensitive(&root.join("q")));
    });
    if let Some(Err(error)) = prerequisite.lock().unwrap().clone() {
        panic!(
            "prerequisite unavailable: case-sensitive flag: {error}\n{}",
            run.report
        );
    }
    let rel = format!("q/{L}");
    layered(&run, &[&rel], Group::Refused);
    retire(run);
}

/// N7: the parent is delete-pending (a handle with FILE_FLAG_DELETE_ON_CLOSE held through the attempt).
#[test]
fn a1_n7_parent_delete_pending() {
    use std::os::windows::fs::OpenOptionsExt;
    let held: Arc<Mutex<Option<std::fs::File>>> = Default::default();
    let slot = held.clone();
    let run = vr_in_q("a1-n7", move |root| {
        let handle = std::fs::OpenOptions::new()
            .access_mode(0x0001_0000) // DELETE
            .share_mode(7)
            .custom_flags(0x0200_0000 | 0x0400_0000) // BACKUP_SEMANTICS | DELETE_ON_CLOSE
            .open(root.join("q"))
            .unwrap();
        *slot.lock().unwrap() = Some(handle);
    });
    drop(held.lock().unwrap().take());
    let rel = format!("q/{L}");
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

/// N14: a tuple from an older generation, and from a replaced root (another root's registration).
fn n14(case: &str) {
    let s = session_eq(&format!("a1-n14-{case}"), &[], k_held);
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
    s.watch.send.send(Ok(event)).unwrap();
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
fn force_validity(data: &Path, value: Option<&str>) {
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

/// N18: `native_map_valid` absent (an unattested session), or not exactly "true", with zero rows for X: recovery (E2).
#[test]
fn a1_n18_map_validity_absent() {
    let s = session_with("a1-n18-absent", &[], Toy, k_held, false);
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

/// N19: a FileTarget duty under an invalid map (an unattested session).
#[test]
fn a1_n19_target_under_an_invalid_map() {
    let s = session_with("a1-n19", &[], Toy, k_held, false);
    put(&s.root, L, "def gonebody\n");
    let added = endpoint(&s.path(L), Role::FileTarget);
    std::fs::remove_file(s.path(L)).unwrap();
    let mark = s.mark();
    s.send(create_file(), &[(L, added)]);
    let run = observe(s, mark, L, &[L], 1, None, None, &mut none, &mut |_| vec![]);
    layered(&run, &[L], Group::Ineligible);
    retire(run);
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
    let mut entries = many("huge", B_SCAN + 1);
    entries.push((".gitignore".into(), "huge/*.bin\n"));
    let s = session_eq("a1-n21", &files(&entries), k_held);
    let rel = format!("huge/{L}");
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

/// N24: a leaf that breaks the name rule (contains `:`).
#[test]
fn a1_n24_leaf_breaks_the_name_rule() {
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
    layered(&run, &[BAD], Group::Ineligible);
    retire(run);
}

/// N25: distinct fold-equivalent parents under a case-sensitive ancestor `a`: `a/qdir` and `a/QDIR`, both
/// case-insensitive. `a/QDIR` holds a committed admitted leaf; a duty for an unmapped X uses `a/qdir`'s parent ID and
/// the fold-equivalent identity. NotAbsent and full recovery; `a/QDIR`'s facts stay unchanged. The prerequisite is the
/// per-directory flag on an owned fixture directory; when the test's token cannot set it the row is "prerequisite
/// unavailable", reported, open and never passed.
#[test]
fn a1_n25_distinct_fold_equivalent_parents() {
    const LEAF: &str = "leaf-longname.toy";
    let mut s = session_eq("a1-n25", &[], k_held);
    std::fs::create_dir(s.path("a")).unwrap();
    if let Err(error) = case_sensitive(&s.path("a")) {
        let base = s.close("prerequisite unavailable");
        panic!(
            "prerequisite unavailable: case-sensitive flag on an owned fixture directory: {error} ({base:?})"
        );
    }
    std::fs::create_dir(s.path("a/qdir")).unwrap();
    std::fs::create_dir(s.path("a/QDIR")).unwrap();
    let kept = format!("a/QDIR/{LEAF}");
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
    let rel = format!("a/qdir/{LEAF}");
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
    assert!(
        kept_line.is_some(),
        "fixture precondition: Q2's leaf not committed\n{}",
        run.report
    );
    layered(&run, &[&rel], Group::Refused);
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
    std::fs::create_dir_all(base.join("a/qdir")).unwrap();
    let second = std::fs::create_dir(base.join("a/QDIR"));
    assert_eq!(
        second.as_ref().map_err(|e| e.kind()),
        Err(std::io::ErrorKind::AlreadyExists),
        "a fold-equivalent sibling was created without the flag"
    );
    crate::store::retire_test_dir(&base);
}
