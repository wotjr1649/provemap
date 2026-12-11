//! Review 103 §3 rank 1 (a bounded deterministic investigation of final-a1's W1 recovery, 100-B1): W1's phase shape on
//! S-T. Eight indexed targets are replaced by staging names written with each target's own bytes and renamed over it
//! while the loop waits with nothing pending (W1's held `Waiting`). Every record is captured from those objects
//! before the first is sent, in the order the operations produce them (per replacement: Added and Modified at the
//! staging name, Removed at the target, then the rename's Old and New), and the stream is delivered in fixed partitions:
//! a segment's first batch, the rest under that batch's `Absorbed` hold, and the next segment under the previous attempt's
//! `Written` hold. At each held registration the committed facts E1–E4 read are witnessed for every owing staging duty
//! (E5 holds by construction: nothing else writes; E6 is the product's own eligibility line). The positive rows expect
//! W1's claim; each negative control forges one fact at the registration hold and expects the conservative outcome.

use super::n_rows::force_validity;
use super::*;
use crate::index::absence;
use crate::store::native::{Endpoint, Kind, Registration};
use crate::watch::revision15_tests::meta;
use notify::EventKind;
use std::collections::VecDeque;
use std::path::Path;

const N: usize = 8;
/// The negative control's duty with no queue row.
const ORPHAN: &str = "orphan-duty-longname.toy";

fn target(k: usize) -> String {
    format!("w1-target-{k:02}.toy")
}

fn staging(k: usize) -> String {
    format!("w001-g0000-{k:02}-staging.toy")
}

fn body(k: usize) -> String {
    format!("def f{k}\n")
}

fn held(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Absorbed { .. }
            | WatchTrace::Registered { .. }
            | WatchTrace::AttemptFailed { .. }
            | WatchTrace::Written { .. }
            | WatchTrace::AbsenceCovered { .. }
    )
}

type Record = (EventKind, PathBuf, Endpoint);

/// The eight replacements, then the legal record stream and each staging object's FileTarget tuple.
fn replace_all(s: &Session) -> Result<(Vec<Record>, Vec<Endpoint>), String> {
    let (mut records, mut staged) = (vec![], vec![]);
    for k in 0..N {
        let (t, st) = (s.path(&target(k)), s.path(&staging(k)));
        let old = endpoint(&t, Role::Old);
        std::fs::write(&st, body(k)).map_err(|e| e.to_string())?;
        let (added, content, from) = (
            endpoint(&st, Role::FileTarget),
            endpoint(&st, Role::Content),
            endpoint(&st, Role::Old),
        );
        std::fs::rename(&st, &t).map_err(|e| e.to_string())?;
        let new = endpoint(&t, Role::FileTarget);
        if new.id != added.id || old.id == new.id {
            return Err(format!(
                "replacement {k}: old {:?}, staged {:?}, new {:?}",
                old.id, added.id, new.id
            ));
        }
        records.extend([
            (create_file(), st.clone(), added),
            (modify_data(), st.clone(), content),
            (remove_any(), t.clone(), old),
            (rename(RenameMode::From), st, from),
            (rename(RenameMode::To), t, new),
        ]);
        staged.push(added);
    }
    let gone = (0..N).all(|k| {
        matches!(std::fs::symlink_metadata(s.path(&staging(k))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    });
    let present = (0..N).all(|k| s.path(&target(k)).is_file());
    if !gone || !present {
        return Err(format!(
            "staging names gone {gone}, targets present {present}"
        ));
    }
    Ok((records, staged))
}

/// What E1–E4 read for one owing staging duty at a held registration, from the committed store.
#[derive(Debug)]
struct Facts {
    rel: String,
    roles: i64,
    kind: i64,
    registration: (Vec<u8>, Vec<u8>, i64),
    volume: Vec<u8>,
    map_valid: Option<String>,
    /// `native_ids` rows carrying the duty's tuple.
    rows: i64,
}

fn witness(reader: &mut Reader) -> Vec<Facts> {
    let duties = Role::Content as i64 | Role::FileTarget as i64;
    reader
        .read(|conn| {
            let map_valid = meta(conn, "native_map_valid")?;
            let mut facts = vec![];
            for rel in (0..N).map(staging) {
                let row = conn.query_row(
                    "SELECT roles, kind, reg_volume, root_id, generation, volume, file_id FROM native_debt
                     WHERE identity = ?1",
                    [path_identity(&rel)],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            (r.get(2)?, r.get(3)?, r.get(4)?),
                            r.get::<_, Vec<u8>>(5)?,
                            r.get::<_, Vec<u8>>(6)?,
                        ))
                    },
                );
                let (roles, kind, registration, volume, file_id) = match row {
                    Ok(row) => row,
                    Err(rusqlite::Error::QueryReturnedNoRows) => continue,
                    Err(e) => return Err(e.into()),
                };
                if roles & duties == 0 {
                    continue;
                }
                let rows = conn.query_row(
                    "SELECT count(*) FROM native_ids WHERE volume = ?1 AND file_id = ?2",
                    (&volume, &file_id),
                    |r| r.get(0),
                )?;
                facts.push(Facts {
                    rel,
                    roles,
                    kind,
                    registration,
                    volume,
                    map_valid: map_valid.clone(),
                    rows,
                });
            }
            Ok(facts)
        })
        .unwrap()
        .value
}

/// E1–E4 on witnessed facts, in A1's order; the first that fails is returned.
fn premise(f: &Facts, live: &Registration) -> Result<(), String> {
    let duties = Role::Content as i64 | Role::FileTarget as i64;
    let registered = (
        live.volume.to_vec(),
        live.root_id.to_vec(),
        live.generation as i64,
    );
    if f.roles == 0 || f.roles & !duties != 0 || f.kind != Kind::File as i64 {
        Err(format!(
            "E1 at {}: roles {}, kind {}",
            f.rel, f.roles, f.kind
        ))
    } else if f.map_valid.as_deref() != Some("true") || f.rows != 0 {
        Err(format!(
            "E2 at {}: validity {:?}, {} mapped rows",
            f.rel, f.map_valid, f.rows
        ))
    } else if f.registration != registered || f.volume != live.volume.to_vec() {
        Err(format!(
            "E3 at {}: registration {:?}, volume {:?}, live {registered:?}",
            f.rel, f.registration, f.volume
        ))
    } else if !absence::non_alias(&f.rel) {
        Err(format!("E4 at {}", f.rel))
    } else {
        Ok(())
    }
}

/// One forged fact of a negative control, made at the first complete registration hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Forge {
    /// `native_map_valid` deleted (E2).
    Validity,
    /// The first target's `native_ids` row carries the first staging tuple (E2), as a read of that target would commit.
    Mapped,
    /// The first staging duty's generation one below the live one (E3).
    Stale,
    /// A duty row with no queue row (the not-discovered path lookup).
    NoQueue,
}

/// Makes the forgery through a separate connection (a test-only forgery of stored state, not a writer path) and witnesses
/// it; `Err` is a fixture precondition.
fn forge(data: &Path, how: Forge, x: &Endpoint, live: &Registration) -> Result<String, String> {
    let c = rusqlite::Connection::open(data.join("graph.db")).map_err(|e| e.to_string())?;
    c.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let first = path_identity(&staging(0));
    let count = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<i64, String> {
        c.query_row(sql, p, |r| r.get(0)).map_err(|e| e.to_string())
    };
    let (changed, witnessed) = match how {
        Forge::Validity => {
            force_validity(data, None);
            let valid = meta(&c, "native_map_valid").map_err(|e| e.to_string())?;
            (1, valid.is_none())
        }
        Forge::Mapped => {
            let (volume, file_id) = (x.id.volume.to_vec(), x.id.file_id.to_vec());
            let changed = c
                .execute(
                    "UPDATE native_ids SET volume = ?1, file_id = ?2 WHERE path = ?3",
                    (&volume, &file_id, target(0)),
                )
                .map_err(|e| e.to_string())?;
            let rows = count(
                "SELECT count(*) FROM native_ids WHERE volume = ?1 AND file_id = ?2",
                &[&volume, &file_id],
            )?;
            (changed, rows == 1)
        }
        Forge::Stale => {
            let live_generation = live.generation as i64;
            let changed = c
                .execute(
                    "UPDATE native_debt SET generation = generation - 1 WHERE identity = ?1 AND generation = ?2",
                    (&first, live_generation),
                )
                .map_err(|e| e.to_string())?;
            let stale = count(
                "SELECT count(*) FROM native_debt WHERE identity = ?1 AND generation = ?2",
                &[&first, &(live_generation - 1)],
            )?;
            (changed, stale == 1)
        }
        Forge::NoQueue => {
            let orphan = path_identity(ORPHAN);
            let changed = c
                .execute(
                    "INSERT INTO native_debt SELECT ?1, reg_volume, root_id, generation, volume, ?2, parent_id, kind, roles
                     FROM native_debt WHERE identity = ?3",
                    (&orphan, vec![0xee_u8; 16], &first),
                )
                .map_err(|e| e.to_string())?;
            let queued = count("SELECT count(*) FROM queue WHERE identity = ?1", &[&orphan])?;
            let owed = count(
                "SELECT count(*) FROM native_debt WHERE identity = ?1",
                &[&orphan],
            )?;
            (changed, queued == 0 && owed == 1)
        }
    };
    if changed == 1 && witnessed {
        Ok(format!("forged {how:?}"))
    } else {
        Err(format!(
            "fixture precondition: {how:?}: {changed} rows changed, witnessed {witnessed}"
        ))
    }
}

/// One W1-shaped case, with everything its verdict reads.
struct Shape {
    seen: Vec<WatchTrace>,
    live: Registration,
    /// The facts at each held registration: (complete, owing staging duties).
    witnesses: Vec<(bool, Vec<Facts>)>,
    /// The forgery's witness and whether the control's restore ran (the facts right after it are in the report).
    forged: Option<Result<String, String>>,
    restored: bool,
    /// Segments or rests never sent.
    unsent: usize,
    /// At each held `AbsenceCovered`: its identities and the committed debt.
    covered: Vec<(Vec<String>, DebtRows)>,
    version: (u64, u64),
    snap: Snapshot,
    reads: Reads,
    left: DebtRows,
    diagnostics: String,
    report: String,
    base: PathBuf,
    root: PathBuf,
}

/// Runs the replacements, then delivers the stream in segments of `sizes` batches; `how` forges one fact at the
/// first complete registration hold, and `NoQueue`'s orphan row is removed again at the first failed attempt's hold.
fn drive(name: &str, sizes: &[usize], how: Option<Forge>) -> Shape {
    let files: Vec<(String, String)> = (0..N).map(|k| (target(k), body(k))).collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let mut s = session_eq(name, &files, held);
    let before = s.snap().graph_version;
    let (records, staged) = match replace_all(&s) {
        Ok(done) => done,
        Err(e) => {
            s.close(&e);
            panic!("observer inconclusive: fixture precondition: {e}");
        }
    };
    assert_eq!(
        sizes.iter().sum::<usize>(),
        records.len(),
        "partition sizes"
    );
    let mut segments: VecDeque<Vec<Record>> = VecDeque::new();
    let mut stream = records.into_iter();
    for size in sizes {
        segments.push_back(stream.by_ref().take(*size).collect());
    }
    let total = sizes.iter().sum::<usize>();
    let mark = s.mark();
    let live = s.sim.registration();
    let send = |sim: &SimulatedNative, records: &[Record]| {
        for (kind, path, e) in records {
            sim.send_endpoints(*kind, &[(path.clone(), *e)]).unwrap();
        }
    };
    let start = |sim: &SimulatedNative, segments: &mut VecDeque<Vec<Record>>| {
        let mut head = segments.pop_front()?;
        let rest = head.split_off(1);
        send(sim, &head);
        Some(rest)
    };
    let mut rest = start(&s.sim, &mut segments);
    let (mut witnesses, mut covered) = (vec![], vec![]);
    let (mut forged, mut after_forge, mut restored) = (None, vec![], false);
    let data = s.data.clone();
    let (sim, reader, watch) = (&s.sim, &mut s.reader, &s.watch);
    let outcome = watch.interval(|e, p| p.absorbed == total && idle(e), &mut |e| match e {
        WatchTrace::Absorbed { .. } => {
            if let Some(rest) = rest.take() {
                send(sim, &rest);
            }
        }
        WatchTrace::Registered { .. } => {
            let complete = segment_absorbed(
                (sim.sent(), watch.absorbed_from(Some(live))),
                (watch.name_only_sent(), watch.absorbed_from(None)),
            );
            let facts = witness(reader);
            if let Some(how) = how
                && complete
                && forged.is_none()
                && !facts.is_empty()
            {
                forged = Some(forge(&data, how, &staged[0], &live));
                after_forge = witness(reader);
            }
            witnesses.push((complete, facts));
        }
        WatchTrace::AttemptFailed { .. } if how == Some(Forge::NoQueue) && !restored => {
            let c = rusqlite::Connection::open(data.join("graph.db")).unwrap();
            c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
            restored = c
                .execute(
                    "DELETE FROM native_debt WHERE identity = ?1",
                    [path_identity(ORPHAN)],
                )
                .unwrap()
                == 1;
        }
        WatchTrace::AbsenceCovered { identities } => {
            covered.push((identities.clone(), debt(reader)));
        }
        WatchTrace::Written { .. } if rest.is_none() => {
            rest = start(sim, &mut segments);
        }
        _ => {}
    });
    let unsent = segments.len() + usize::from(rest.is_some_and(|r| !r.is_empty()));
    let seen = match outcome {
        Ok(seen) => seen,
        Err(inconclusive) => {
            let report = format!("observer inconclusive: {inconclusive:?}");
            s.close(&report);
            panic!("{report}");
        }
    };
    let key = s.base.file_name().unwrap().to_string_lossy().into_owned();
    let diagnostics = absence::diags_for(&key).join("\n");
    let (snap, reads, left) = (s.snap(), s.reads_since(mark), debt(&mut s.reader));
    let report = format!(
        "partition {sizes:?}, forge {how:?}: {forged:?}, after it {after_forge:?}, restored {restored}, unsent {unsent}\nwitnesses {witnesses:?}\ncovered {covered:?}\n{seen:?}\nreads {reads:?}\ndebt {left:?}\nversion {before} -> {}\n{}\ndiagnostics:\n{diagnostics}",
        snap.graph_version, snap.dump
    );
    let root = s.root.clone();
    let base = s.close(&report);
    Shape {
        seen,
        live,
        witnesses,
        forged,
        restored,
        unsent,
        covered,
        version: (before, snap.graph_version),
        snap,
        reads,
        left,
        diagnostics,
        report,
        base,
        root,
    }
}

/// The verdict of a positive row: inconclusive unless the partition was delivered as registered and every staging duty
/// was witnessed owing; "premise false" when a witnessed E fact fails (a legal input outside the qualified case); then
/// W1's claim, the first mismatch RED.
fn positive(run: Shape) {
    let report = &run.report;
    if run.unsent != 0 || run.witnesses.iter().any(|(complete, _)| !complete) {
        panic!("observer inconclusive: the partition was not delivered as registered\n{report}");
    }
    for rel in (0..N).map(staging) {
        if !run
            .witnesses
            .iter()
            .any(|(_, facts)| facts.iter().any(|f| f.rel == rel))
        {
            panic!(
                "observer inconclusive: {rel} never witnessed owing at a held registration\n{report}"
            );
        }
    }
    for (_, facts) in &run.witnesses {
        for f in facts {
            if let Err(e) = premise(f, &run.live) {
                panic!("premise false: {e}\n{report}");
            }
        }
    }
    for rel in (0..N).map(staging) {
        let line = format!("eligibility of {} at {rel} ", path_identity(&rel));
        if let Some(refused) = run
            .diagnostics
            .lines()
            .find(|l| l.starts_with(&line) && !l.contains(": Ok(());"))
        {
            panic!("premise false: E5/E6 at the attempt: {refused}\n{report}");
        }
    }
    assert!(
        recovery_route(&run.seen).is_empty()
            && !run
                .seen
                .iter()
                .any(|e| matches!(e, WatchTrace::AttemptFailed { .. })),
        "W1-shape RED: recovery or a failed attempt\n{report}"
    );
    for rel in (0..N).map(staging) {
        let id = path_identity(&rel);
        assert!(
            run.seen.iter().any(|e| matches!(e,
                WatchTrace::AbsenceObserved { identity, absent: true } if *identity == id)),
            "W1-shape RED: no AbsenceObserved {{ {rel}, absent: true }}\n{report}"
        );
        assert!(
            run.covered
                .iter()
                .any(|(ids, rows)| ids.contains(&id) && !owes(rows, &id)),
            "W1-shape RED: {rel} has no held post-COMMIT snapshot with its duty covered\n{report}"
        );
        assert!(
            !read_of(&run.reads, &rel),
            "W1-shape RED: a content read at {rel}\n{report}"
        );
    }
    assert_eq!(
        run.version.0, run.version.1,
        "W1-shape RED: the graph version moved\n{report}"
    );
    assert!(
        run.left.is_empty(),
        "W1-shape RED: leftover native_debt\n{report}"
    );
    assert!(
        !read_of(&run.reads, CANARY),
        "W1-shape RED: the canary was read\n{report}"
    );
    let full = full_dump(&run.root, &run.base.join("full"), Toy);
    assert_eq!(
        run.snap.dump, full,
        "W1-shape RED: not equal to a full build\n{report}"
    );
    crate::store::retire_test_dir(&run.base);
}

/// The verdict of a negative control: inconclusive unless the forgery (and `NoQueue`'s restore) was made and witnessed;
/// then the refusal at `site` with `reason`, full recovery, no observation or A1 coverage of the forged duty
/// `duty`, and convergence to a full build.
fn control(run: Shape, how: Forge, duty: &str, site: &str, reason: &str) {
    let report = &run.report;
    match &run.forged {
        Some(Ok(_)) => {}
        Some(Err(e)) => panic!("observer inconclusive: {e}\n{report}"),
        None => panic!(
            "observer inconclusive: no complete registration hold with an owing staging duty\n{report}"
        ),
    }
    if run.unsent != 0 || (how == Forge::NoQueue && !run.restored) {
        panic!("observer inconclusive: the stream or the restore was not delivered\n{report}");
    }
    let id = path_identity(duty);
    let refusal = format!("refusal WatchUnverified at {site}: duty {id}");
    assert!(
        run.diagnostics
            .lines()
            .any(|l| l.starts_with(&refusal) && l.contains(reason)),
        "control: no {refusal:?} with {reason:?}\n{report}"
    );
    assert!(
        !recovery_route(&run.seen).is_empty(),
        "control: no full recovery\n{report}"
    );
    assert!(
        !run.seen.iter().any(|e| matches!(e,
            WatchTrace::AbsenceObserving { identity } if *identity == id)
            || matches!(e, WatchTrace::AbsenceCovered { identities } if identities.contains(&id))),
        "control: the forged duty was observed or covered\n{report}"
    );
    let full = full_dump(&run.root, &run.base.join("full"), Toy);
    assert_eq!(
        run.snap.dump, full,
        "control: not equal to a full build\n{report}"
    );
    crate::store::retire_test_dir(&run.base);
}

/// P-A: the whole stream in one segment.
#[test]
fn a1_w1_shape_one_segment() {
    positive(drive("a1-w1-shape-one", &[40], None));
}

/// P-B: a prefix through the first staging duty's records (its Added and Modified), the remainder after its `Written`.
#[test]
fn a1_w1_shape_prefix_through_the_first_staging_duty() {
    positive(drive("a1-w1-shape-prefix", &[2, 38], None));
}

/// P-C: the first staging name's Added alone; its Modified (a Content duty on the same identity, after that identity's
/// FileTarget duty was covered) and everything later in the next attempt.
#[test]
fn a1_w1_shape_late_same_identity_work() {
    positive(drive("a1-w1-shape-late", &[1, 39], None));
}

#[test]
fn a1_w1_shape_control_invalid_validity() {
    let run = drive("a1-w1-shape-validity", &[40], Some(Forge::Validity));
    let first = staging(0);
    control(
        run,
        Forge::Validity,
        &first,
        "observe_absence/ineligible",
        "Err(MapInvalid)",
    );
}

#[test]
fn a1_w1_shape_control_mapped_row() {
    let run = drive("a1-w1-shape-mapped", &[40], Some(Forge::Mapped));
    let first = staging(0);
    control(
        run,
        Forge::Mapped,
        &first,
        "observe_absence/ineligible",
        "Err(Mapped)",
    );
}

#[test]
fn a1_w1_shape_control_stale_registration() {
    let run = drive("a1-w1-shape-stale", &[40], Some(Forge::Stale));
    let first = staging(0);
    control(
        run,
        Forge::Stale,
        &first,
        "observe_absence/ineligible",
        "Err(Registration)",
    );
}

#[test]
fn a1_w1_shape_control_no_queued_path() {
    let run = drive("a1-w1-shape-no-queue", &[40], Some(Forge::NoQueue));
    control(
        run,
        Forge::NoQueue,
        ORPHAN,
        "not-discovered/no-queued-path",
        "",
    );
}
