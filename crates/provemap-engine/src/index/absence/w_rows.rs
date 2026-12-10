//! Stage-4 A1 plan r2, S6 W rows, revised by review 80: failure-first rows for invariant W on every writer path.
//! Non-watch attempts follow A1's interim rule (A1:220–222): with native debt in their snapshot they delete
//! `native_map_valid` in their final COMMIT; the public `WriteTxn` commit boundary is a writer of its own.

use super::*;
use crate::confine::Root;
use crate::index::{Attempt, AttemptOptions, Indexer, InputFailure, path_identity};
use crate::store::native::{Endpoint, Kind, Role};
use crate::store::{Reader, StoreError, Writer};
use crate::test_fixtures::temp_fixture;
use crate::toy::Toy;
use crate::watch::trace::WatchTrace;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const LIVE: Registration = Registration {
    volume: [1, 0, 0, 0, 0, 0, 0, 0],
    root_id: [2; 16],
    generation: 3,
};

fn tuple(role: Role, n: u8) -> Endpoint {
    Endpoint {
        role,
        id: NativeId {
            volume: [1, 0, 0, 0, 0, 0, 0, 0],
            file_id: [n; 16],
        },
        parent_id: [4; 16],
        kind: Kind::File,
    }
}

/// `keep.toy`, `other.toy` and `gone.toy` indexed with identity rows under a valid map, then `gone.toy` deleted from
/// disk; `debt` registers persisted WATCH native debt.
fn w_store(name: &str, debt: &[(&str, Role)]) -> (PathBuf, PathBuf, Indexer<Toy>) {
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    std::fs::create_dir_all(&root).unwrap();
    for (rel, text) in [
        ("keep.toy", "def keep\n"),
        ("other.toy", "def other\n"),
        ("gone.toy", "def gone\n"),
    ] {
        std::fs::write(root.join(rel), text).unwrap();
    }
    let mut ix = Indexer::new(
        Root::new(&root).unwrap(),
        Writer::open(&data).unwrap().unwrap(),
        Toy,
    );
    ix.sweep().unwrap();
    let mut tx = ix.writer.begin().unwrap();
    tx.conn()
        .execute_batch(
            "INSERT OR REPLACE INTO native_ids (path, volume, file_id) VALUES
                 ('keep.toy', x'0100000000000000', x'11111111111111111111111111111111'),
                 ('other.toy', x'0100000000000000', x'22222222222222222222222222222222'),
                 ('gone.toy', x'0100000000000000', x'33333333333333333333333333333333');
             INSERT OR REPLACE INTO meta (key, value) VALUES ('native_map_valid', 'true');",
        )
        .unwrap();
    for (n, (rel, role)) in debt.iter().enumerate() {
        assert!(
            tx.register_native(&[(rel.to_string(), LIVE, tuple(*role, 0x50 + n as u8))])
                .unwrap()
        );
    }
    tx.finish().unwrap();
    std::fs::remove_file(root.join("gone.toy")).unwrap();
    (base, data, ix)
}

/// (`native_map_valid`, files rows of `gone.toy`, every debt row as (identity, generation, file ID, roles)).
type WState = (Option<String>, i64, Vec<(String, i64, Vec<u8>, i64)>);

fn w_state(data: &Path) -> WState {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let valid = c
                .query_row(
                    "SELECT value FROM meta WHERE key = 'native_map_valid'",
                    [],
                    |r| r.get(0),
                )
                .ok();
            let gone = c.query_row(
                "SELECT count(*) FROM files WHERE path = 'gone.toy'",
                [],
                |r| r.get(0),
            )?;
            let mut stmt = c.prepare(
                "SELECT identity, generation, file_id, roles FROM native_debt ORDER BY identity",
            )?;
            let debt = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok((valid, gone, debt))
        })
        .unwrap()
        .value
}

fn finish(base: PathBuf, ix: Indexer<Toy>) {
    drop(ix);
    crate::store::retire_test_dir(&base);
}

#[test]
fn a1_w_b_non_watch_update_committing_a_removal_under_debt_deletes_validity() {
    let (base, data, mut ix) = w_store("a1-w-update", &[("far.toy", Role::Content)]);
    let report = ix.update(&["gone.toy".into()]).unwrap();
    let after = w_state(&data);
    println!("report {report:?}; state {after:?}");
    assert!(
        report.version.is_some() && after.1 == 0,
        "fixture: the update committed the removal"
    );
    assert_eq!(after.0, None, "native_map_valid deleted in the same COMMIT");
    assert_eq!(after.2.len(), 1, "the persisted duty kept");
    finish(base, ix);
}

#[test]
fn a1_w_b_non_watch_metadata_only_commit_under_debt_deletes_validity() {
    let (base, data, mut ix) = w_store("a1-w-metadata", &[("far.toy", Role::Content)]);
    let report = ix.update(&["keep.toy".into()]).unwrap();
    let after = w_state(&data);
    println!("report {report:?}; state {after:?}");
    assert!(
        report.version.is_none() && report.committed.is_some(),
        "fixture: a metadata-only final COMMIT"
    );
    assert_eq!(after.0, None, "native_map_valid deleted in the same COMMIT");
    finish(base, ix);
}

#[test]
fn a1_w_b_non_watch_sweep_committing_under_debt_deletes_validity() {
    let (base, data, mut ix) = w_store("a1-w-sweep", &[("far.toy", Role::Old)]);
    let report = ix.sweep().unwrap();
    let after = w_state(&data);
    println!("report {report:?}; state {after:?}");
    assert!(
        report.version.is_some() && after.1 == 0,
        "fixture: the sweep committed the removal"
    );
    assert_eq!(after.0, None, "native_map_valid deleted in the same COMMIT");
    finish(base, ix);
}

#[test]
fn a1_w_b_non_watch_refusal_keeps_validity() {
    let (base, data, mut ix) = w_store("a1-w-refusal", &[("gone.toy", Role::Content)]);
    let before = w_state(&data);
    let result = ix.update(&["gone.toy".into()]);
    let after = w_state(&data);
    println!("result {result:?}; state {after:?}");
    assert!(
        matches!(result, Err(StoreError::WatchUnverified)),
        "fixture: the refusal"
    );
    assert_eq!(
        after, before,
        "no final graph or provenance COMMIT: validity, facts and debt unchanged"
    );
    finish(base, ix);
}

#[test]
fn a1_w_b_non_watch_commit_without_debt_keeps_validity() {
    let (base, data, mut ix) = w_store("a1-w-no-debt", &[]);
    let report = ix.update(&["gone.toy".into()]).unwrap();
    let after = w_state(&data);
    println!("report {report:?}; state {after:?}");
    assert!(
        report.version.is_some() && after.1 == 0,
        "fixture: the update committed the removal"
    );
    assert_eq!(
        after.0.as_deref(),
        Some("true"),
        "no debt: validity unchanged"
    );
    finish(base, ix);
}

#[test]
fn a1_w_b_public_transaction_removal_under_debt_deletes_validity() {
    let (base, data, mut ix) = w_store("a1-w-public", &[("far.toy", Role::Content)]);
    let mut tx = ix.writer().begin().unwrap();
    tx.remove_file("gone.toy").unwrap();
    tx.commit().unwrap();
    let after = w_state(&data);
    println!("state {after:?}");
    assert_eq!(after.1, 0, "fixture: the removal committed");
    assert_eq!(after.0, None, "native_map_valid deleted in the same COMMIT");
    finish(base, ix);
}

#[test]
fn a1_w_b_public_transaction_removal_without_debt_keeps_validity() {
    let (base, data, mut ix) = w_store("a1-w-public-no-debt", &[]);
    let mut tx = ix.writer().begin().unwrap();
    tx.remove_file("gone.toy").unwrap();
    tx.commit().unwrap();
    let after = w_state(&data);
    println!("state {after:?}");
    assert_eq!(after.1, 0, "fixture: the removal committed");
    assert_eq!(
        after.0.as_deref(),
        Some("true"),
        "no debt: validity unchanged"
    );
    finish(base, ix);
}

#[test]
fn a1_w_b_watch_attempt_keeps_an_inactive_duty_and_validity() {
    let (base, data, mut ix) = w_store("a1-w-watch-kept", &[("far.toy", Role::Content)]);
    // A later batch deactivates the persisted duty's WATCH row.
    assert!(
        ix.writer
            .register_watch(&BTreeSet::from(["gone.toy".to_string()]))
            .unwrap()
    );
    let before = w_state(&data);
    let report = ix
        .run_attempt(
            &[],
            AttemptOptions {
                watch_cut: Some(&mut || false),
                watch_paths: true,
                ..AttemptOptions::default()
            },
            &mut || true,
        )
        .unwrap();
    let after = w_state(&data);
    println!("before {before:?}; report {report:?}; after {after:?}");
    assert!(
        report.version.is_some() && after.1 == 0,
        "fixture: the watch attempt committed the removal"
    );
    assert_eq!(
        after.2, before.2,
        "the inactive duty kept: tuple and roles unchanged"
    );
    assert_eq!(
        after.0.as_deref(),
        Some("true"),
        "a watch attempt is not invalidated by the interim rule"
    );
    finish(base, ix);
}

#[test]
fn a1_w_c_completion_keeps_a_duty_registered_after_the_load() {
    let (base, data, mut ix) = w_store("a1-w-late", &[]);
    assert!(
        ix.writer
            .register_watch(&BTreeSet::from(["gone.toy".to_string()]))
            .unwrap()
    );
    let old = ix.writer.progress().unwrap();
    let stored = ix.writer.files().unwrap();
    let (attempt, inputs) = ix.update_with(&[], &stored, &old, true, None).unwrap();
    // A duty registered after the attempt's debt load.
    let mut tx = ix.writer.begin().unwrap();
    assert!(
        tx.register_native(&[("late.toy".into(), LIVE, tuple(Role::Content, 0x60))])
            .unwrap()
    );
    tx.finish().unwrap();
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
        .filter(|(_, f)| **f != InputFailure::ScanIoError)
        .map(|(p, _)| path_identity(p))
        .collect();
    let attempted: BTreeSet<String> = paths.iter().map(|p| path_identity(p)).collect();
    let mut cut = || false;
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
    .unwrap();
    let after = w_state(&data);
    println!("state {after:?}");
    assert!(
        after
            .2
            .iter()
            .any(|(id, _, _, roles)| *id == path_identity("late.toy")
                && roles & Role::Content as i64 != 0),
        "the completion removed a duty it never loaded"
    );
    finish(base, ix);
}

/// W-a: between an attempt's start (its debt load follows) and its COMMIT nothing registers or changes WATCH or
/// native-debt rows except that attempt: a batch sent while the attempt is held is registered only after its Written.
#[test]
fn a1_w_a_nothing_registers_between_an_attempts_load_and_its_commit() {
    use crate::watch::identity_tests::{create_file, debt, endpoint, session};
    use crate::watch::revision15_tests::{idle, put};
    const ONE: &str = "wa-batch-one.toy";
    const TWO: &str = "wa-batch-two.toy";
    fn held(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::AttemptStarted { .. } | WatchTrace::Written { .. }
        )
    }
    let mut s = session("a1-w-a", &[], held);
    put(&s.root, ONE, "def one\n");
    s.send(
        create_file(),
        &[(ONE, endpoint(&s.path(ONE), Role::FileTarget))],
    );
    let (sim, reader, root) = (&s.sim, &mut s.reader, s.root.clone());
    let (mut at_start, mut at_written, mut sent) = (None, None, false);
    let seen = s.watch.interval(
        |e, p| p.absorbed == 2 && p.written && idle(e),
        &mut |e| match e {
            WatchTrace::AttemptStarted { .. } if !sent => {
                at_start = Some(debt(reader));
                put(&root, TWO, "def two\n");
                let two = root.join(TWO);
                sim.send_endpoints(
                    create_file(),
                    &[(two.clone(), endpoint(&two, Role::FileTarget))],
                )
                .unwrap();
                sent = true;
            }
            WatchTrace::Written { .. } if sent && at_written.is_none() => {
                at_written = Some(debt(reader))
            }
            _ => {}
        },
    );
    let report = format!("{seen:?}\nat start {at_start:?}\nat written {at_written:?}");
    let seen = match seen {
        Ok(seen) => seen,
        Err(inconclusive) => {
            s.close(&report);
            panic!("observer inconclusive: {inconclusive:?}");
        }
    };
    let snap = s.snap();
    s.close(&report);
    let start = seen
        .iter()
        .position(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
        .unwrap();
    let end = start
        + seen[start..]
            .iter()
            .position(|e| {
                matches!(
                    e,
                    WatchTrace::Written { .. } | WatchTrace::AttemptFailed { .. }
                )
            })
            .unwrap();
    let between: Vec<_> = seen[start..end]
        .iter()
        .filter(|e| {
            matches!(
                e,
                WatchTrace::Registered { .. }
                    | WatchTrace::StatTransfer { .. }
                    | WatchTrace::LossMarked { .. }
            )
        })
        .collect();
    assert!(
        between.is_empty(),
        "a write between the attempt's start and its COMMIT: {between:?}\n{report}"
    );
    let (at_start, at_written) = (at_start.unwrap(), at_written.unwrap());
    let two = path_identity(TWO);
    assert!(
        at_written.iter().all(|row| at_start.contains(row))
            && !at_written.iter().any(|(id, ..)| *id == two),
        "the attempt's COMMIT holds a row registered after its load\n{report}"
    );
    assert!(
        crate::watch::identity_tests::has_symbol(&snap.dump, TWO, "two"),
        "the held batch was not indexed later\n{report}"
    );
}
