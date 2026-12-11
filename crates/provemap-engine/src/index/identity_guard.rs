//! Revision-15 stage-4 regressions of the native identity guard (plan v3 §4 R2 and R4 Q8) and of metadata-only
//! commits entering the checkpoint protocol (R10), as `mod identity_guard` of the indexer.

use super::{AttemptOptions, Indexer};
use crate::confine::Root;
use crate::store::native::{Kind, Role};
use crate::store::{Reader, StoreError, Writer};
use crate::test_fixtures::{evidence, rewrite_same_stat, temp_fixture};
use crate::toy::Toy;
use crate::watch::identity_tests::{
    canary_quiet, create_file, debt, endpoint, file_line, has_symbol, read_of, replace_same_stat,
    session, session_with, verified,
};
use crate::watch::revision15_tests::{meta, modify_data, never, put, recovery_route, remove_any};
use crate::watch::trace::WatchTrace;
use rusqlite::{Connection, ffi};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::{Path, PathBuf};

const A: &str = "alpha-longname.toy";

/// R2: a record carrying A's identity at another path fails the guard once A's mapped path no longer holds A.
#[test]
fn revision15_simulated_reuse_at_a_different_path_fails_the_guard() {
    const C: &str = "charlie-longname.toy";
    let mut s = session(
        "reuse-other-path",
        &[(A, "def alphaone\n"), (C, "def charlieone\n")],
        never,
    );
    let a = endpoint(&s.path(A), Role::Content);
    std::fs::remove_file(s.path(A)).unwrap();
    s.send(modify_data(), &[(C, a)]);
    let seen = s.quiet(1, "the reused identity");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(file_line(&snap.dump, A).is_none(), "{report}");
    assert!(has_symbol(&snap.dump, C, "charlieone"), "{report}");
}

/// R2: an equal identity at its committed path replaces that path's facts through the verified read.
#[test]
fn revision15_equal_id_at_the_same_path_replaces_that_paths_facts() {
    let mut s = session("equal-id-same-path", &[(A, "def alphaone\n")], never);
    let a = endpoint(&s.path(A), Role::Content);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    let mark = s.mark();
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the content record");
    let (snap, reads, rows) = (s.snap(), s.reads_since(mark), s.native_rows());
    let report = format!("{seen:?}\nreads {reads:?}\nrows {rows:?}");
    s.close(&report);
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(rows.contains(&(A.to_string(), a.id)), "{report}");
    assert!(canary_quiet(&snap, &reads), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R2: a live link count above one makes the native fast path ambiguous: full recovery, while the ordinary read of a
/// hard-linked file stays supported.
#[test]
fn revision15_hard_link_count_above_one_is_ambiguous() {
    let mut s = session("hard-link-ambiguous", &[(A, "def alphaone\n")], never);
    std::fs::hard_link(s.path(A), s.path("alpha-link-longname.toy")).unwrap();
    let a = endpoint(&s.path(A), Role::Content);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the linked content record");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
}

/// R2: a map that no attested native full read made valid proves no absence: an unmapped identity is full recovery.
#[test]
fn revision15_invalid_or_rolled_back_map_is_not_proof() {
    const D: &str = "delta-longname.toy";
    let mut s = session_with("invalid-map", &[], Toy, never, false);
    *s.attested.lock().unwrap() = Some(s.sim.registration());
    put(&s.root, D, "def deltaone\n");
    let d = endpoint(&s.path(D), Role::Content);
    s.send(modify_data(), &[(D, d)]);
    let seen = s.quiet(1, "the unmapped record");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, D, "deltaone"), "{report}");
}

/// R2: with a complete map, an unmapped identity of an admitted single-link file is read through the verified handle.
#[test]
fn revision15_complete_map_without_a_row_reads_an_unindexed_single_link_target() {
    const D: &str = "delta-longname.toy";
    let mut s = session("complete-map-unindexed", &[], never);
    put(&s.root, D, "def deltaone\n");
    let d = endpoint(&s.path(D), Role::Content);
    let mark = s.mark();
    s.send(modify_data(), &[(D, d)]);
    let seen = s.quiet(1, "the unmapped record");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    let report = format!("{seen:?}\nreads {reads:?}");
    s.close(&report);
    assert_eq!(verified(&reads, D), 1, "{report}");
    assert!(has_symbol(&snap.dump, D, "deltaone"), "{report}");
    assert!(canary_quiet(&snap, &reads), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R2: an unmapped identity of an ignored artifact stays ignored and unread.
#[test]
fn revision15_complete_map_without_a_row_keeps_ignored_artifacts_ignored() {
    const I: &str = "ignored-longdir/build.toy";
    let mut s = session(
        "complete-map-ignored",
        &[(".gitignore", "ignored-longdir/\n")],
        never,
    );
    put(&s.root, I, "def built\n");
    let i = endpoint(&s.path(I), Role::Content);
    let mark = s.mark();
    s.send(modify_data(), &[(I, i)]);
    let seen = s.quiet(1, "the ignored record");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    let report = format!("{seen:?}\nreads {reads:?}");
    s.close(&report);
    assert!(file_line(&snap.dump, I).is_none(), "{report}");
    assert!(!read_of(&reads, I), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R2: a complete map's missing row cannot hide an admitted source replaced by a new object at an indexed path.
#[test]
fn revision15_complete_map_absence_cannot_hide_an_admitted_source() {
    let mut s = session("complete-map-replaced", &[(A, "def alphaone\n")], never);
    replace_same_stat(&s.path(A), "def alphatwo\n");
    let a = endpoint(&s.path(A), Role::Content);
    let mark = s.mark();
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the replaced source");
    let (snap, reads, rows) = (s.snap(), s.reads_since(mark), s.native_rows());
    let report = format!("{seen:?}\nreads {reads:?}\nrows {rows:?}");
    s.close(&report);
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert!(rows.contains(&(A.to_string(), a.id)), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R2: the negatives of the unindexed branch recover: a second link and a kind mismatch.
/// Stage-4 A1 plan r2, V1 (A1 §10 :427, the named approved-expectation change): the `vanished` case (create D, capture
/// its tuple, delete D, then send the record) changes from recovery to Absent. Its witness is taken after the
/// candidate's registration; it asserts A1's positive assertions for an LH fixture, no D line and zero reads at D.
#[test]
fn revision15_unindexed_branch_negatives_recover() {
    use crate::watch::a1_matrix::{Class, a1_held, a1_plus, observe};
    const D: &str = "delta-longname.toy";
    let mut report = String::new();
    let mut failures = vec![];
    for case in ["hard-link", "vanished", "kind-mismatch"] {
        let vanished = case == "vanished";
        let mut s = session(
            &format!("unindexed-negative-{case}"),
            &[],
            if vanished { a1_held } else { never },
        );
        put(&s.root, D, "def deltaone\n");
        let mut d = endpoint(&s.path(D), Role::Content);
        match case {
            "hard-link" => {
                std::fs::hard_link(s.path(D), s.path("delta-link-longname.toy")).unwrap()
            }
            "vanished" => std::fs::remove_file(s.path(D)).unwrap(),
            _ => d.kind = Kind::Dir,
        }
        if vanished {
            let mark = s.mark();
            s.send(modify_data(), &[(D, d)]);
            let run = observe(
                s,
                mark,
                D,
                &[D],
                1,
                None,
                None,
                &mut |_, _, _| 0,
                &mut |_| vec![],
            );
            let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                a1_plus(run, D, Class::Lh, |run| {
                    if let Some(line) = file_line(&run.snap.dump, D) {
                        Some(format!("D has a line: {line}"))
                    } else if read_of(&run.reads, D) {
                        Some("a content read at D".into())
                    } else {
                        None
                    }
                })
            }));
            if let Err(panic) = verdict {
                let text = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                failures.push(format!("{case}: {}", text.lines().next().unwrap_or("")));
                report += &format!("{case}: {text}\n");
            }
            continue;
        }
        s.send(modify_data(), &[(D, d)]);
        let seen = s.quiet(1, "the negative record");
        report += &format!("{case}: {seen:?}\n");
        let base = s.close(&report);
        if recovery_route(&seen).is_empty() {
            failures.push(case.to_string());
        } else {
            std::fs::remove_dir_all(base).unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// C-B1 (reviews 65, 68): the unindexed Content branch and the FileTarget branch prove the event object at the name
/// before classification may discard its duty. A record carrying admitted X's identity at an ignored name that holds
/// another object is full recovery; a record carrying the ignored object's own identity stays ignored.
/// Stage-4 A1 plan r2, S7c (review 76 R1 decision): when the ignored name is gone (`content-missing-ignored`,
/// `target-missing-ignored`), the exact Missing on unmapped X under a valid map registers I's own candidate duty (A1
/// §4.3, :173–177), which is eligible (:23–40) and covered by a verified absence (Effect of Absent, :67–68, :154–163;
/// P10, :426): no recovery from that duty. X's own indexing is diagnostic only: this fixture omits X's record.
#[test]
fn revision15_unindexed_and_target_branches_prove_the_event_object_first() {
    const I: &str = "ignored-longname.toy";
    const X: &str = "admitted-longname.toy";
    fn a1_held(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::Registered {
                busy: false,
                fits: true
            } | WatchTrace::AbsenceCovered { .. }
        )
    }
    /// I's committed debt row: (generation, file ID, parent ID, roles).
    type Row = (i64, Vec<u8>, Vec<u8>, i64);
    fn i_row(reader: &mut Reader) -> Option<Row> {
        reader
            .read(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT generation, file_id, parent_id, roles FROM native_debt WHERE identity = ?1",
                        [super::path_identity(I)],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .ok())
            })
            .unwrap()
            .value
    }
    let mut report = String::new();
    let mut failures = vec![];
    for case in [
        "content-other-ignored",
        "target-other-ignored",
        "content-missing-ignored",
        "target-missing-ignored",
        "target-matching-ignored",
    ] {
        let missing = case.contains("missing");
        let mut s = session(
            &format!("prove-event-object-{case}"),
            &[
                (".gitignore", "ignored-longname.toy\n"),
                (I, "def ignoredone\n"),
            ],
            if missing { a1_held } else { never },
        );
        let valid = s
            .reader
            .read(|conn| meta(conn, "native_map_valid"))
            .unwrap()
            .value;
        assert!(
            valid.is_some(),
            "fixture precondition: {case}: the map is not valid after the attested startup"
        );
        put(&s.root, X, "def xray\n");
        let role = if case.starts_with("content") {
            Role::Content
        } else {
            Role::FileTarget
        };
        let event = if case.starts_with("content") {
            modify_data()
        } else {
            create_file()
        };
        let carried = if case == "target-matching-ignored" {
            endpoint(&s.path(I), role)
        } else {
            endpoint(&s.path(X), role)
        };
        if missing {
            std::fs::remove_file(s.path(I)).unwrap();
        }
        let mark = s.mark();
        s.send(event, &[(I, carried)]);
        if !missing {
            let seen = s.quiet(1, "the record at the ignored name");
            let (snap, reads) = (s.snap(), s.reads_since(mark));
            report += &format!("{case}: {seen:?}\nreads {reads:?}\n");
            let base = s.close(&report);
            let ok = if case == "target-matching-ignored" {
                recovery_route(&seen).is_empty()
                    && !read_of(&reads, I)
                    && file_line(&snap.dump, I).is_none()
            } else {
                !recovery_route(&seen).is_empty() && has_symbol(&snap.dump, X, "xray")
            };
            if ok {
                std::fs::remove_dir_all(base).unwrap();
            } else {
                failures.push(case.to_string());
            }
            continue;
        }
        // I's own-duty Registered witness with the debt-load facts, and the held post-COMMIT snapshot.
        let live = s.sim.registration().generation as i64;
        let (mut own, mut covered) = (None, None);
        let reader = &mut s.reader;
        let seen = s.watch.interval(
            |e, p| p.absorbed == 1 && crate::watch::revision15_tests::idle(e),
            &mut |e| match e {
                WatchTrace::Registered { .. } if own.is_none() => {
                    if let Some(row) = i_row(reader) {
                        let (valid, x_rows) = reader
                            .read(|conn| {
                                let valid = meta(conn, "native_map_valid")?;
                                let rows: i64 = conn.query_row(
                                    "SELECT count(*) FROM native_ids WHERE volume = ?1 AND file_id = ?2",
                                    rusqlite::params![carried.id.volume, carried.id.file_id],
                                    |r| r.get(0),
                                )?;
                                Ok((valid, rows))
                            })
                            .unwrap()
                            .value;
                        own = Some((row, valid, x_rows));
                    }
                }
                WatchTrace::AbsenceCovered { identities } if covered.is_none() => {
                    covered = Some((identities.clone(), i_row(reader)));
                }
                _ => {}
            },
        );
        let seen = match seen {
            Ok(seen) => seen,
            Err(inconclusive) => {
                report += &format!("{case}: observer inconclusive: {inconclusive:?}\n");
                s.close(&report);
                failures.push(format!("{case}: observer inconclusive (interval)"));
                continue;
            }
        };
        let (snap, reads) = (s.snap(), s.reads_since(mark));
        report += &format!(
            "{case}: own {own:?}\ncovered {covered:?}\n{seen:?}\nreads {reads:?}\nX indexed (diagnostic only) {}\n",
            has_symbol(&snap.dump, X, "xray")
        );
        let base = s.close(&report);
        let identity = super::path_identity(I);
        let outcome = match &own {
            None => Some("observer inconclusive: own-duty witness not reached"),
            Some(((generation, file_id, parent_id, roles), valid, x_rows)) => {
                if valid.as_deref() != Some("true") {
                    Some("native_map_valid is not exactly \"true\" at I's registration")
                } else if *x_rows != 0 {
                    Some("a native_ids row for X's identity")
                } else if *file_id != carried.id.file_id.to_vec()
                    || *parent_id != carried.parent_id.to_vec()
                    || *generation != live
                    || roles & role as i64 == 0
                {
                    Some("I's duty does not carry X's live tuple, parent and role")
                } else if !recovery_route(&seen).is_empty() {
                    Some("recovery_route is not empty")
                } else if !seen.iter().any(|e| {
                    matches!(e, WatchTrace::AbsenceObserved { identity: i, absent: true } if *i == identity)
                }) {
                    Some("no AbsenceObserved { I, absent: true }")
                } else if !covered
                    .as_ref()
                    .is_some_and(|(ids, row)| ids.contains(&identity) && row.is_none())
                {
                    Some("no held post-COMMIT snapshot with I's duty covered")
                } else if !canary_quiet(&snap, &reads) {
                    Some("the canary was read")
                } else {
                    None
                }
            }
        };
        match outcome {
            Some(outcome) => failures.push(format!("{case}: {outcome}")),
            None => std::fs::remove_dir_all(base).unwrap(),
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// R2: equal bytes under a new identity commit only the identity, in a metadata-only commit.
#[test]
fn revision15_same_hash_with_changed_identity_commits_identity_only() {
    let mut s = session("same-hash-new-identity", &[(A, "def alphaone\n")], never);
    replace_same_stat(&s.path(A), "def alphaone\n");
    let a = endpoint(&s.path(A), Role::Content);
    let before = s.snap().graph_version;
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the copied source");
    let (snap, rows) = (s.snap(), s.native_rows());
    let report = format!(
        "{seen:?}\nrows {rows:?}\nversion {before} -> {}",
        snap.graph_version
    );
    s.close(&report);
    assert_eq!(snap.graph_version, before, "{report}");
    assert!(rows.contains(&(A.to_string(), a.id)), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R2: an old record of a replaced source is stat work; the current occupant is read as a current observation only and
/// never takes the old identity.
#[test]
fn revision15_replaced_source_at_the_old_name_is_current_observation_only() {
    let mut s = session("replaced-old-name", &[(A, "def alphaone\n")], never);
    let old = endpoint(&s.path(A), Role::Old);
    replace_same_stat(&s.path(A), "def alphatwo\n");
    s.send(remove_any(), &[(A, old)]);
    let seen = s.quiet(1, "the old record");
    let (snap, rows) = (s.snap(), s.native_rows());
    let report = format!("{seen:?}\nrows {rows:?}\n{}", snap.dump);
    s.close(&report);
    assert!(
        seen.contains(&WatchTrace::StatTransfer { busy: false }),
        "{report}"
    );
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert!(!rows.contains(&(A.to_string(), old.id)), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R2: a failed read restores no identity and leaves the map invalid.
#[test]
fn revision15_failed_read_or_parse_restores_no_identity() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut s = session("failed-read-identity", &[(A, "def alphaone\n")], never);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    let a = endpoint(&s.path(A), Role::Content);
    let lock = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(s.path(A))
        .unwrap();
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the locked source");
    let rows = s.native_rows();
    let valid = s
        .reader
        .read(|conn| meta(conn, "native_map_valid"))
        .unwrap()
        .value;
    drop(lock);
    let report = format!("{seen:?}\nrows {rows:?}\nvalid {valid:?}");
    s.close(&report);
    assert!(!rows.iter().any(|(path, _)| path == A), "{report}");
    assert_eq!(valid, None, "{report}");
}

/// R4 Q8: a sweep promoted while native debt is pending keeps one queue row and one debt row per identity. The hold is
/// the actual promotion (`SweepPromoted`), after the decision and before the walk; the ignore event is sent while the
/// loop is held at the absorption of A's native batch, so both are pending for the same attempt (review 64 B2).
#[test]
fn revision15_promoted_sweep_with_native_debt_keeps_no_duplicate_payload() {
    fn held(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::SweepPromoted | WatchTrace::Absorbed { .. }
        )
    }
    let mut s = session(
        "promoted-sweep-debt",
        &[(A, "def alphaone\n"), (".gitignore", "x\n")],
        held,
    );
    let a = endpoint(&s.path(A), Role::Content);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    std::fs::write(s.path(".gitignore"), "y\n").unwrap();
    let ignore = crate::watch::revision15_tests::event(modify_data(), &s.handle, &[".gitignore"]);
    s.send(modify_data(), &[(A, a)]);
    let (mut sent, mut held) = (false, None);
    let reader = &mut s.reader;
    let send = &s.watch.send;
    let identity = super::path_identity(A);
    let seen = s.watch.interval(
        |e, p| p.absorbed == 2 && crate::watch::revision15_tests::idle(e),
        &mut |e| match e {
            WatchTrace::Absorbed { paths, .. } if !sent && paths.iter().any(|p| p.ends_with(A)) => {
                send.send(Ok(ignore.clone())).unwrap();
                sent = true;
            }
            WatchTrace::SweepPromoted if held.is_none() => {
                let rows = debt(reader);
                let queued: i64 = reader
                    .read(|conn| {
                        Ok(conn.query_row(
                            "SELECT count(*) FROM queue WHERE identity = ?1",
                            [&identity],
                            |r| r.get(0),
                        )?)
                    })
                    .unwrap()
                    .value;
                held = Some((rows, queued));
            }
            _ => {}
        },
    );
    let snap = s.snap();
    let report = format!("{seen:?}\nheld {held:?}\n{}", snap.dump);
    s.close(&report);
    let Some((rows, queued)) = held else {
        panic!("observer inconclusive: the promoted sweep was not reached\n{report}");
    };
    let ours = rows.iter().filter(|(id, ..)| *id == identity).count();
    if ours == 0 {
        panic!(
            "observer inconclusive: A's native debt was not pending at the promoted sweep\n{report}"
        );
    }
    assert_eq!(queued, 1, "{report}");
    assert_eq!(ours, 1, "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
}

/// C-B2 (reviews 65, 68), a direct guard regression: a named watch update (`update_with`, the function a watch attempt
/// runs, entered here on the test thread without the watcher, `run_attempt` or a sweep) binds a Content duty's read to
/// the identity of the spelling the duty names. A persisted spelling that an 8.3 alias now redirects to another object,
/// before the lookup or inside the verified read's window, is a guard failure with no bytes read; a case-only spelling
/// and a target duty whose ID maps to an older path still read once.
#[test]
fn revision15_obligation_identity_binds_the_duty_read() {
    use crate::test_fixtures::{set_short_name, short_name};
    use crate::watch::identity_tests::registration_of;
    const LITERAL: &str = "ALPHAL~1.TOY";
    const MOVED: &str = "alphalongname-moved.toy";
    const NEW: &str = "alphalongname-new.toy";
    fn alias(path: &Path, name: &str) {
        if std::panic::catch_unwind(|| set_short_name(path, name)).is_err() {
            panic!("fixture precondition: the 8.3 alias {name:?} could not be set on {path:?}");
        }
    }
    let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
    crate::watch::trace::install_counters(counters.clone());
    let mut report = String::new();
    let mut failures = vec![];
    for case in [
        "redirected-before",
        "redirected-in-window",
        "case-only",
        "target-rename",
    ] {
        let (committed, duty, role) = match case {
            "case-only" => ("Alpha-LongName.toy", "alpha-longname.toy", Role::Content),
            "target-rename" => (
                "alpha-old-longname.toy",
                "alpha-new-longname.toy",
                Role::FileTarget,
            ),
            _ => (LITERAL, LITERAL, Role::Content),
        };
        let (base, data, mut ix) = indexer(
            &format!("obligation-identity-{case}"),
            &[(committed, "def xone\n")],
        );
        let root = base.join("root");
        if case == "target-rename" {
            std::fs::rename(root.join(committed), root.join(duty)).unwrap();
        }
        let tuple = endpoint(
            &root.join(if case == "case-only" { committed } else { duty }),
            role,
        );
        let mut tx = ix.writer().begin().unwrap();
        assert!(
            tx.register_native(&[(duty.to_string(), registration_of(&root, 1), tuple)])
                .unwrap()
        );
        tx.finish().unwrap();
        let ran = std::rc::Rc::new(std::cell::Cell::new(false));
        match case {
            "redirected-before" => {
                std::fs::rename(root.join(LITERAL), root.join(MOVED)).unwrap();
                alias(&root.join(MOVED), "");
                put(&root, NEW, "def yone\n");
                alias(&root.join(NEW), LITERAL);
                assert_eq!(short_name(&root.join(NEW)), LITERAL, "fixture precondition");
            }
            "redirected-in-window" => {
                let (root, ran) = (root.clone(), ran.clone());
                crate::confine::BEFORE_VERIFIED_OPEN.set(Some(Box::new(move || {
                    ran.set(true);
                    std::fs::rename(root.join(LITERAL), root.join(MOVED)).unwrap();
                    alias(&root.join(MOVED), LITERAL);
                    assert_eq!(
                        short_name(&root.join(MOVED)),
                        LITERAL,
                        "fixture precondition"
                    );
                })));
            }
            _ => {}
        }
        let stored = ix.writer().files().unwrap();
        let old = ix.writer().progress().unwrap();
        counters.reads.lock().unwrap().clear();
        let result = ix.update_with(&[], &stored, &old, true, None).map(|_| ());
        let _ = crate::confine::BEFORE_VERIFIED_OPEN.take();
        let reads = std::mem::take(&mut *counters.reads.lock().unwrap());
        report += &format!(
            "{case}: {result:?}, hook ran {}, reads {reads:?}\n",
            ran.get()
        );
        evidence(&base, &report);
        drop((ix, data));
        let read = |names: &[&str]| {
            reads
                .iter()
                .filter(|(rel, _, _)| names.iter().any(|n| rel.eq_ignore_ascii_case(n)))
                .count()
        };
        let ok = match case {
            "redirected-before" => {
                matches!(result, Err(StoreError::WatchUnverified))
                    && read(&[LITERAL, MOVED, NEW]) == 0
            }
            "redirected-in-window" => {
                ran.get()
                    && matches!(result, Err(StoreError::WatchUnverified))
                    && read(&[LITERAL, MOVED]) == 0
            }
            _ => {
                result.is_ok()
                    && reads
                        .iter()
                        .filter(|(rel, _, verified)| *verified && rel.eq_ignore_ascii_case(duty))
                        .count()
                        == 1
            }
        };
        if ok {
            std::fs::remove_dir_all(base).unwrap();
        } else {
            failures.push(case);
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// Review 103 §3 rank 2 (100-B1, a deterministic pair): a named watch update's native verified read on its reader thread,
/// with the BEFORE_VERIFIED_OPEN and AFTER_VERIFIED_READ hooks. The stable mate keeps the expected object, one link, its
/// parent and its admission across both hooks and must cover the Content duty with one verified read; a different object
/// at the duty's spelling before the open, or a second link after the read, must refuse with the deciding proof fact,
/// read no bytes of the other object and cover nothing (the refusal is the watch loop's full recovery).
#[test]
fn a1_w1_native_proof_stable_and_mismatch_pair() {
    use crate::index::path_identity;
    use crate::watch::identity_tests::registration_of;
    use std::cell::Cell;
    use std::rc::Rc;
    const T: &str = "pair-target-longname.toy";
    const TWIN: &str = "pair-twin-longname.toy";
    let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
    crate::watch::trace::install_counters(counters.clone());
    let mut report = String::new();
    let mut failures = vec![];
    for case in ["stable", "replaced", "linked"] {
        let (base, data, mut ix) = indexer(&format!("a1-w1-pair-{case}"), &[(T, "def pairone\n")]);
        let root = base.join("root");
        let key = base.file_name().unwrap().to_string_lossy().into_owned();
        crate::index::absence::diag(|| format!("native proof pair under {key}"));
        let tuple = endpoint(&root.join(T), Role::Content);
        let mut tx = ix.writer().begin().unwrap();
        assert!(
            tx.register_native(&[(T.to_string(), registration_of(&root, 1), tuple)])
                .unwrap()
        );
        tx.finish().unwrap();
        let (opened, read) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let (at_open, at_read) = (opened.clone(), read.clone());
        let (open_root, read_root) = (root.clone(), root.clone());
        crate::confine::BEFORE_VERIFIED_OPEN.set(Some(Box::new(move || {
            at_open.set(true);
            if case == "replaced" {
                put(&open_root, "pair-staged-longname.toy", "def pairtwo\n");
                std::fs::rename(
                    open_root.join("pair-staged-longname.toy"),
                    open_root.join(T),
                )
                .unwrap();
            }
        })));
        crate::confine::AFTER_VERIFIED_READ.set(Some(Box::new(move || {
            at_read.set(true);
            if case == "linked" {
                std::fs::hard_link(read_root.join(T), read_root.join(TWIN)).unwrap();
            }
        })));
        let stored = ix.writer().files().unwrap();
        let old = ix.writer().progress().unwrap();
        counters.reads.lock().unwrap().clear();
        let result = ix.update_with(&[], &stored, &old, true, None);
        let _ = crate::confine::BEFORE_VERIFIED_OPEN.take();
        let _ = crate::confine::AFTER_VERIFIED_READ.take();
        let reads = std::mem::take(&mut *counters.reads.lock().unwrap());
        let lines = crate::index::absence::diags_for(&key).join("\n");
        let identity = path_identity(T);
        let covered = match &result {
            Ok((attempt, _)) => Some((
                attempt.covered.get(&identity).copied().unwrap_or(0),
                attempt.absent.is_empty(),
            )),
            Err(_) => None,
        };
        let unverified = matches!(result, Err(StoreError::WatchUnverified));
        drop(result);
        let at = |verified: bool| {
            reads
                .iter()
                .filter(|(rel, _, v)| rel.eq_ignore_ascii_case(T) && (*v || !verified))
                .count()
        };
        report += &format!(
            "{case}: covered {covered:?}, unverified {unverified}, hooks (open {}, read {}), reads {reads:?}\n{lines}\n",
            opened.get(),
            read.get()
        );
        evidence(&base, &report);
        drop((ix, data));
        let refused = |proof: &str| {
            lines.contains(&format!("native proof failed: identity: {T}: {proof}"))
                && lines.contains("refusal WatchUnverified at consider/verified-read")
        };
        let (fired, ok) = match case {
            "stable" => (
                opened.get() && read.get(),
                covered.is_some_and(|(roles, none_absent)| {
                    roles & Role::Content as u8 != 0 && none_absent
                }) && at(true) == 1
                    && !lines.contains("native proof failed"),
            ),
            "replaced" => (
                opened.get(),
                unverified
                    && !read.get()
                    && at(false) == 0
                    && refused("volume true, file ID false, links not evaluated, parent true"),
            ),
            _ => (
                opened.get() && read.get(),
                unverified && refused("volume true, file ID true, links 2, parent true"),
            ),
        };
        if !fired {
            failures.push(format!(
                "{case}: observer inconclusive: a hook did not fire"
            ));
        } else if !ok {
            failures.push(format!("{case}: RED"));
        } else {
            std::fs::remove_dir_all(base).unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// A Toy indexer over a fresh fixture holding `files`, built once.
fn indexer(name: &str, files: &[(&str, &str)]) -> (PathBuf, PathBuf, Indexer<Toy>) {
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    for (rel, text) in files {
        put(&root, rel, text);
    }
    let mut ix = Indexer::new(
        Root::new(&root).unwrap(),
        Writer::open(&data).unwrap().unwrap(),
        Toy,
    );
    ix.sweep().unwrap();
    (base, data, ix)
}

/// Grows the WAL past the checkpoint threshold with metadata-only commits, as the store's `Padded` fixture does: a
/// reader snapshot is pinned first, so the WAL cannot wrap, and every round changes all of its bytes. Returns the pin.
fn pad_wal(ix: &mut Indexer<Toy>, data: &Path) -> Connection {
    let held = pin(data);
    let mut rounds: u32 = 0;
    while std::fs::metadata(data.join("graph.db-wal")).map_or(0, |m| m.len())
        <= crate::store::WAL_CHECKPOINT_BYTES + (4 << 20)
    {
        rounds += 1;
        assert!(rounds <= 200, "the WAL did not grow past the threshold");
        // SQLite rewrites only the changed bytes of a same-size value, so every round changes all of them.
        let fill = char::from(b'a' + (rounds % 26) as u8);
        let mut tx = ix.writer().begin().unwrap();
        tx.set_meta("revision15_padding", &fill.to_string().repeat(1 << 20))
            .unwrap();
        tx.finish().unwrap();
    }
    held
}

fn set_stat(ix: &mut Indexer<Toy>) {
    let mut tx = ix.writer().begin().unwrap();
    tx.set_stat_pending(true).unwrap();
    tx.finish().unwrap();
}

/// A reader snapshot held open, so a RESTART checkpoint is deferred.
fn pin(data: &Path) -> Connection {
    let pin = Connection::open(data.join("graph.db")).unwrap();
    pin.execute_batch("BEGIN").unwrap();
    pin.query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0))
        .unwrap();
    pin
}

fn stat_marker(data: &Path) -> (Option<String>, u64) {
    let mut reader = Reader::open(data).unwrap();
    let answer = reader
        .read(|conn| meta(conn, "watch_stat_pending"))
        .unwrap();
    (answer.value, answer.graph_version)
}

/// A stat reconciliation of the watch, with no loss at its sample.
fn stat_attempt(ix: &mut Indexer<Toy>) -> crate::store::Result<crate::index::Report> {
    ix.run_attempt(
        &[],
        AttemptOptions {
            sweep: true,
            stat_reconcile: true,
            watch_cut: Some(&mut || false),
            ..AttemptOptions::default()
        },
        &mut || true,
    )
}

/// R10: a stat clear that publishes no version still hands the committed version to the checkpoint protocol.
#[test]
fn revision15_stat_clear_without_version_enters_the_checkpoint_protocol() {
    let (base, data, mut ix) = indexer("stat-clear-checkpoint", &[(A, "def alphaone\n")]);
    set_stat(&mut ix);
    let held = pad_wal(&mut ix, &data);
    let report = stat_attempt(&mut ix);
    let owed = ix.checkpoint_owed();
    drop(held);
    let (marker, version) = stat_marker(&data);
    let text = format!("{report:?}\nowed {owed:?}\nmarker {marker:?} version {version}");
    drop(ix);
    evidence(&base, &text);
    assert!(report.is_ok(), "{text}");
    assert_eq!(marker, None, "{text}");
    assert_eq!(owed, Some(version), "{text}");
    std::fs::remove_dir_all(base).unwrap();
}

type Authorizer = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
) -> c_int;

/// Installs `authorizer` on the writer's connection (None removes it).
fn authorize(handle: usize, authorizer: Option<Authorizer>) {
    // SAFETY: the handle is the open writer connection of this thread; the callbacks read only their arguments.
    let code = unsafe {
        ffi::sqlite3_set_authorizer(
            handle as *mut ffi::sqlite3,
            authorizer,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(code, ffi::SQLITE_OK);
}

fn writer_handle(ix: &mut Indexer<Toy>) -> usize {
    let tx = ix.writer().begin().unwrap();
    // SAFETY: only the pointer value is taken; it stays valid for the writer's lifetime.
    unsafe { tx.conn().handle() as usize }
}

/// Denies a statement whose action is `action` and whose first argument is `arg`.
fn arg_is(arg: *const c_char, expected: &str) -> bool {
    // SAFETY: SQLite passes NUL-terminated strings or null.
    !arg.is_null()
        && unsafe { CStr::from_ptr(arg) }
            .to_str()
            .is_ok_and(|a| a.eq_ignore_ascii_case(expected))
}

unsafe extern "C" fn deny_checkpoint(
    _: *mut c_void,
    action: c_int,
    arg: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
) -> c_int {
    if action == ffi::SQLITE_PRAGMA && arg_is(arg, "wal_checkpoint") {
        ffi::SQLITE_DENY
    } else {
        ffi::SQLITE_OK
    }
}

unsafe extern "C" fn deny_commit(
    _: *mut c_void,
    action: c_int,
    arg: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
) -> c_int {
    if action == ffi::SQLITE_TRANSACTION && arg_is(arg, "COMMIT") {
        ffi::SQLITE_DENY
    } else {
        ffi::SQLITE_OK
    }
}

/// R10: a post-COMMIT maintenance failure keeps the metadata-only commit that cleared the stat marker and names it.
#[test]
fn revision15_metadata_only_post_commit_maintenance_keeps_the_commit() {
    let (base, data, mut ix) = indexer("stat-clear-maintenance", &[(A, "def alphaone\n")]);
    set_stat(&mut ix);
    // The pin holds until the attempt's cut, so the attempt's earlier commits cannot checkpoint and reset the WAL (whose
    // reset truncates it to journal_size_limit, the threshold itself); released there, no reader defers maintenance.
    let held = pad_wal(&mut ix, &data);
    let handle = writer_handle(&mut ix);
    super::AFTER_WATCH_CUT.set(Some(Box::new(move || {
        drop(held);
        authorize(handle, Some(deny_checkpoint));
    })));
    let report = stat_attempt(&mut ix);
    authorize(handle, None);
    let _ = super::AFTER_WATCH_CUT.take();
    let (marker, version) = stat_marker(&data);
    let text = format!("{report:?}\nmarker {marker:?} version {version}");
    drop(ix);
    evidence(&base, &text);
    assert!(
        matches!(&report, Err(StoreError::Maintenance { version: v, .. }) if *v == version),
        "{text}"
    );
    assert_eq!(marker, None, "{text}");
    std::fs::remove_dir_all(base).unwrap();
}

/// R10: a pre-COMMIT failure of a stat reconciliation rolls back and keeps the marker.
#[test]
fn revision15_metadata_only_pre_commit_failure_keeps_the_marker() {
    let (base, data, mut ix) = indexer("stat-clear-pre-commit", &[(A, "def alphaone\n")]);
    set_stat(&mut ix);
    let (_, before) = stat_marker(&data);
    let handle = writer_handle(&mut ix);
    super::AFTER_WATCH_CUT.set(Some(Box::new(move || authorize(handle, Some(deny_commit)))));
    let report = stat_attempt(&mut ix);
    authorize(handle, None);
    let _ = super::AFTER_WATCH_CUT.take();
    let (marker, version) = stat_marker(&data);
    let text = format!("{report:?}\nmarker {marker:?} version {before} -> {version}");
    drop(ix);
    evidence(&base, &text);
    assert!(report.is_err(), "{text}");
    assert_eq!(marker.as_deref(), Some("true"), "{text}");
    assert_eq!(version, before, "{text}");
    std::fs::remove_dir_all(base).unwrap();
}

/// R10: an identity-only commit (equal bytes, new identity) hands its version to the checkpoint protocol.
#[test]
fn revision15_identity_only_commit_enters_the_checkpoint_protocol() {
    let (base, data, mut ix) = indexer("identity-only-checkpoint", &[(A, "def alphaone\n")]);
    let root = base.join("root");
    replace_same_stat(&root.join(A), "def alphaone\n");
    let held = pad_wal(&mut ix, &data);
    let report = ix.update(&[A.to_string()]);
    let owed = ix.checkpoint_owed();
    drop(held);
    let (_, version) = stat_marker(&data);
    // The identity half: the committed row of A carries the replacement's identity.
    let id = endpoint(&root.join(A), Role::Content).id;
    let mut reader = Reader::open(&data).unwrap();
    let mapped = reader
        .read(|conn| crate::store::native::native_paths(conn, id))
        .unwrap()
        .value;
    drop(reader);
    let text = format!(
        "{report:?}\nowed {owed:?} version {version}\nreplacement {id:?} mapped to {mapped:?}"
    );
    drop(ix);
    evidence(&base, &text);
    assert!(report.is_ok(), "{text}");
    assert_eq!(owed, Some(version), "{text}");
    assert_eq!(mapped, [A], "{text}");
    std::fs::remove_dir_all(base).unwrap();
}
