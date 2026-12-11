//! Review 103 §3 rank 1 (a bounded deterministic investigation of final-a1's W1 recovery, 100-B1), revised by review 104:
//! W1's phase shape on S-T. Eight indexed targets are replaced by staging names written with each target's own bytes and
//! renamed over it while the loop waits with nothing pending (W1's held `Waiting`), either with a new modification time
//! (W1's condition) or with the old target's (the same-stat premise, witnessed). Every record is captured from those
//! objects before the first is sent, in the order the operations produce them (per replacement: Added and Modified at
//! the staging name, Removed at the target, then the rename's Old and New), and the stream is delivered in fixed
//! partitions: a segment's first batch, the rest under that batch's `Absorbed` hold, and the next segment under the
//! previous attempt's `Written` hold. At each held registration the committed facts E1–E4 read, every target's map row
//! and every Content duty are witnessed; at each held `Written` every target's map row. The verdict (`classify`) attributes
//! a failed witnessed fact to a legal committed cause before calling it outside the qualified case, and never trusts the
//! product's eligibility over the witness. Each negative control forges one fact and expects the conservative outcome.

use super::n_rows::force_validity;
use super::*;
use crate::index::absence;
use crate::store::native::{Endpoint, Kind, Registration};
use crate::watch::revision15_tests::meta;
use notify::EventKind;
use rusqlite::OptionalExtension;
use std::collections::{BTreeSet, VecDeque};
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

/// How the replacements leave each target's stat against its indexed row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stat {
    /// W1's condition: a new object written now carries a new modification time, so a stat sweep reads the target.
    Changed,
    /// The staging object carries the old target's modification time (same bytes, so the same size): a stat sweep
    /// skips the target.
    Same,
}

/// The eight replacements, then the legal record stream and each staging object's FileTarget tuple.
fn replace_all(s: &Session, stat: Stat) -> Result<(Vec<Record>, Vec<Endpoint>), String> {
    let text = |e: std::io::Error| e.to_string();
    let (mut records, mut staged) = (vec![], vec![]);
    for k in 0..N {
        let (t, st) = (s.path(&target(k)), s.path(&staging(k)));
        let old = endpoint(&t, Role::Old);
        let old_mtime = std::fs::metadata(&t)
            .and_then(|m| m.modified())
            .map_err(text)?;
        std::fs::write(&st, body(k)).map_err(text)?;
        if stat == Stat::Same {
            std::fs::File::options()
                .write(true)
                .open(&st)
                .and_then(|f| f.set_modified(old_mtime))
                .map_err(text)?;
        }
        let (added, content, from) = (
            endpoint(&st, Role::FileTarget),
            endpoint(&st, Role::Content),
            endpoint(&st, Role::Old),
        );
        std::fs::rename(&st, &t).map_err(text)?;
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

/// The witnessed stat premise before the first send: every target has its indexed size, and its indexed modification
/// time exactly when `stat` is `Same`.
fn stat_premise(s: &mut Session, stat: Stat) -> Result<(), String> {
    let indexed: Vec<(i64, i64)> = s
        .reader
        .read(|c| {
            let rows = (0..N)
                .map(|k| {
                    c.query_row(
                        "SELECT size, mtime_ns FROM files WHERE path = ?1",
                        [target(k)],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                })
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(|e| format!("{e:?}"))?
        .value;
    for (k, was) in indexed.iter().enumerate() {
        let m = std::fs::metadata(s.path(&target(k))).map_err(|e| e.to_string())?;
        let now = (m.len() as i64, crate::confine::mtime_ns(&m));
        if now.0 != was.0 || (now == *was) != (stat == Stat::Same) {
            return Err(format!(
                "stat premise {stat:?}: target {k} indexed {was:?}, now {now:?}"
            ));
        }
    }
    Ok(())
}

/// What E1–E4 read for one owing staging duty at a held registration, from the committed store.
#[derive(Clone, Debug)]
struct Facts {
    rel: String,
    roles: i64,
    kind: i64,
    registration: (Vec<u8>, Vec<u8>, i64),
    volume: Vec<u8>,
    file_id: Vec<u8>,
    map_valid: Option<String>,
    /// `native_ids` rows carrying the duty's tuple.
    rows: i64,
}

/// One held registration's witness.
#[derive(Debug, Default)]
struct Hold {
    /// The segment last started (1-based) when it was held.
    segment: usize,
    /// Every batch sent so far was absorbed before it.
    complete: bool,
    /// Each owing staging duty's facts.
    facts: Vec<Facts>,
    /// Each target's `native_ids` file ID.
    targets: Vec<Option<Vec<u8>>>,
    /// Every identity owing a Content duty.
    content: Vec<String>,
}

fn targets(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<Option<Vec<u8>>>> {
    (0..N)
        .map(|k| {
            conn.query_row(
                "SELECT file_id FROM native_ids WHERE path = ?1",
                [target(k)],
                |r| r.get(0),
            )
            .optional()
        })
        .collect()
}

fn witness(reader: &mut Reader, segment: usize, complete: bool) -> Hold {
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
                    file_id,
                    map_valid: map_valid.clone(),
                    rows,
                });
            }
            let mut stmt =
                conn.prepare("SELECT identity FROM native_debt WHERE roles & ?1 != 0 ORDER BY identity")?;
            let content = stmt
                .query_map([Role::Content as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Hold {
                segment,
                complete,
                facts,
                targets: targets(conn)?,
                content,
            })
        })
        .unwrap()
        .value
}

/// E1–E4 on witnessed facts, in A1's order; the first that fails is returned.
fn premise(f: &Facts, live: &(Vec<u8>, Vec<u8>, i64)) -> Result<(), String> {
    let duties = Role::Content as i64 | Role::FileTarget as i64;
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
    } else if f.registration != *live || f.volume != live.0 {
        Err(format!(
            "E3 at {}: registration {:?}, volume {:?}, live {live:?}",
            f.rel, f.registration, f.volume
        ))
    } else if !absence::non_alias(&f.rel) {
        Err(format!("E4 at {}", f.rel))
    } else {
        Ok(())
    }
}

/// Everything the verdict reads, as plain data (the oracle self-check constructs it).
#[derive(Debug, Default)]
struct Evidence {
    /// Every segment and rest was sent and every held registration came after all batches sent before it.
    delivered: bool,
    /// The live registration (volume, root ID, generation).
    live: (Vec<u8>, Vec<u8>, i64),
    /// Each staging object's file ID, by k.
    staged: Vec<Vec<u8>>,
    holds: Vec<Hold>,
    /// Each target's `native_ids` file ID at each held `Written`, with the segment of that attempt.
    written: Vec<(usize, Vec<Option<Vec<u8>>>)>,
    /// The product's eligibility lines as (hold index, identity, Ok) and refusal lines as (hold index, line); a line
    /// belongs to the last held registration before it.
    eligibility: Vec<(usize, String, bool)>,
    refusals: Vec<(usize, String)>,
    /// For each later segment: the identities covered in the previous segment before it was released.
    released: Vec<(usize, Vec<String>)>,
    /// Identities covered by verified absence and no longer owed at a held post-COMMIT snapshot, with the segment.
    covered: Vec<(String, usize)>,
    observed_absent: BTreeSet<String>,
    /// A recovery route event or a failed attempt.
    recovered: bool,
    staging_reads: Vec<String>,
    canary_read: bool,
    version_moved: bool,
    left: usize,
    /// The final dump equals a full build.
    equal: bool,
}

// The payloads are read through `Debug`, in the verdict line and the panic message.
#[allow(dead_code)]
#[derive(Debug)]
enum Verdict {
    Green,
    /// Outside the qualified case, each failed premise with its committed cause; the conservative outcome held.
    Outside(Vec<String>),
    Red(Vec<String>),
    Inconclusive(String),
}

/// What a positive row claims beyond every staging duty's coverage.
struct Claims {
    /// Identities the first segment's attempt covers before the next segment is released.
    first: Vec<String>,
    /// The first staging name's Content record arrives in the second segment.
    late_content: bool,
}

/// The legal committed cause of a failed E2 for `f` at hold `h`, if one is witnessed: every other E fact holds, the only
/// `native_ids` row carrying its tuple is its own replacement target's, and that row was absent at the registration hold of an
/// earlier segment and present at that segment's held `Written` (committed by that attempt).
fn mapped_cause(e: &Evidence, h: usize, f: &Facts) -> Option<String> {
    let k = (0..N).find(|k| staging(*k) == f.rel)?;
    let x = e.staged.get(k)?;
    let hold = e.holds.get(h)?;
    let unmapped = Facts {
        rows: 0,
        ..f.clone()
    };
    let own = f.rows == 1 && f.file_id == *x && hold.targets.get(k)?.as_ref() == Some(x);
    let by = e
        .written
        .iter()
        .find(|(segment, ids)| {
            *segment < hold.segment && ids.get(k).is_some_and(|id| id.as_ref() == Some(x))
        })?
        .0;
    let before = e.holds.iter().find(|h| h.segment == by)?;
    (premise(&unmapped, &e.live).is_ok() && own && before.targets.get(k)?.as_ref() != Some(x)).then(|| {
        format!(
            "duty {} (the attempt after hold {h}, segment {}): its tuple is mapped at {} (the snapshot of hold {h}), committed by the attempt of segment {by} and absent at that attempt's registration hold",
            f.rel,
            hold.segment,
            target(k)
        )
    })
}

/// The verdict: inconclusive when the partition was not delivered as registered or a staging eligibility line has no
/// witness; RED for any unexplained failed premise, any disagreement between the product's eligibility and the witness,
/// and any safety or correctness failure (kept whatever the qualification); outside the qualified case only with each
/// failure's committed cause and the conservative outcome; else the positive claims.
fn classify(e: &Evidence, claims: &Claims) -> Verdict {
    if !e.delivered {
        return Verdict::Inconclusive("the partition was not delivered as registered".into());
    }
    let (mut red, mut outside) = (vec![], vec![]);
    let failed =
        |h: usize, f: &Facts| premise(f, &e.live).is_err() && mapped_cause(e, h, f).is_none();
    for (h, hold) in e.holds.iter().enumerate() {
        for f in &hold.facts {
            if let Err(why) = premise(f, &e.live) {
                match mapped_cause(e, h, f) {
                    Some(cause) => outside.push(cause),
                    None => red.push(format!(
                        "hold {h}: a witnessed premise failed with no legal committed cause: {why}"
                    )),
                }
            }
        }
    }
    let stagings: Vec<String> = (0..N).map(|k| path_identity(&staging(k))).collect();
    for (h, identity, ok) in &e.eligibility {
        let witnessed = e.holds.get(*h).and_then(|hold| {
            hold.facts
                .iter()
                .find(|f| path_identity(&f.rel) == *identity)
        });
        let Some(f) = witnessed else {
            if stagings.contains(identity) {
                return Verdict::Inconclusive(format!(
                    "the eligibility of {identity} after hold {h} has no witness of its snapshot"
                ));
            }
            continue;
        };
        let holds = premise(f, &e.live).is_ok();
        if *ok && !holds {
            red.push(format!(
                "hold {h}: {identity} found eligible against its witness"
            ));
        } else if !*ok && holds {
            red.push(format!(
                "hold {h}: {identity} refused under witnessed premises"
            ));
        } else if !*ok
            && !failed(*h, f)
            && !e
                .refusals
                .iter()
                .any(|(r, line)| r == h && line.contains("Err(Mapped)"))
        {
            red.push(format!(
                "hold {h}: the mapped duty {identity} was not refused as Err(Mapped)"
            ));
        }
    }
    for (identity, segment) in &e.covered {
        let unqualified = e.holds.iter().any(|hold| {
            hold.segment == *segment
                && hold
                    .facts
                    .iter()
                    .any(|f| path_identity(&f.rel) == *identity && premise(f, &e.live).is_err())
        });
        if unqualified {
            red.push(format!(
                "{identity} covered by verified absence while its premise failed"
            ));
        }
    }
    if !e.staging_reads.is_empty() {
        red.push(format!(
            "content reads at staging names: {:?}",
            e.staging_reads
        ));
    }
    if e.left != 0 {
        red.push(format!("{} native_debt rows left", e.left));
    }
    if !e.equal {
        red.push("not equal to a full build".into());
    }
    let (s0, t0) = (path_identity(&staging(0)), path_identity(&target(0)));
    let late = claims
        .late_content
        .then(|| e.holds.iter().find(|h| h.segment == 2 && h.complete))
        .flatten();
    let rerouted = late.is_some_and(|h| {
        h.content.contains(&t0)
            && e.written.iter().any(|(s, ids)| {
                *s == 1
                    && ids
                        .first()
                        .is_some_and(|id| id.as_ref() == e.staged.first())
            })
    });
    let at_staging = late.is_some_and(|h| h.content.contains(&s0));
    if claims.late_content && !rerouted && !at_staging {
        red.push(
            "the late Content duty was neither registered at the staging name nor rerouted to the target mapped by the first attempt"
                .into(),
        );
    }
    if !red.is_empty() {
        return Verdict::Red(red);
    }
    if !outside.is_empty() {
        return if e.recovered {
            Verdict::Outside(outside)
        } else {
            Verdict::Red(vec![format!("no recovery after {outside:?}")])
        };
    }
    if e.recovered {
        red.push("recovery or a failed attempt under qualified premises".into());
    }
    for (k, id) in stagings.iter().enumerate() {
        if !e.observed_absent.contains(id) {
            red.push(format!(
                "no AbsenceObserved {{ {}, absent: true }}",
                staging(k)
            ));
        }
        if !e.covered.iter().any(|(c, _)| c == id) {
            red.push(format!(
                "{} has no held post-COMMIT snapshot with its duty covered",
                staging(k)
            ));
        }
    }
    for id in &claims.first {
        if !e.covered.iter().any(|(c, s)| c == id && *s == 1) {
            red.push(format!("{id} not covered by the first segment's attempt"));
        }
    }
    if e.released
        .iter()
        .any(|(_, before)| !claims.first.iter().all(|id| before.contains(id)))
    {
        red.push("a later segment released before the first segment's duties were covered".into());
    }
    if at_staging && !e.covered.iter().any(|(c, s)| *c == s0 && *s == 2) {
        red.push("the late Content duty at the staging name was not covered in its attempt".into());
    }
    if e.version_moved {
        red.push("the graph version moved".into());
    }
    if e.canary_read {
        red.push("the canary was read".into());
    }
    if red.is_empty() {
        Verdict::Green
    } else {
        Verdict::Red(red)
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

/// One W1-shaped case, with everything its verdicts read.
struct Shape {
    evidence: Evidence,
    seen: Vec<WatchTrace>,
    /// The forgery's witness and whether the control's restore ran (the facts right after it are in the report).
    forged: Option<Result<String, String>>,
    restored: bool,
    /// Segments or rests never sent.
    unsent: usize,
    diagnostics: String,
    report: String,
    base: PathBuf,
}

/// Runs the replacements, witnesses the stat premise, then delivers the stream in segments of `sizes` batches; `how`
/// forges one fact at the first complete registration hold, and `NoQueue`'s orphan row is removed again at the first failed
/// attempt's hold.
fn drive(name: &str, stat: Stat, sizes: &[usize], how: Option<Forge>) -> Shape {
    let files: Vec<(String, String)> = (0..N).map(|k| (target(k), body(k))).collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let mut s = session_eq(name, &files, held);
    let before = s.snap().graph_version;
    let prepared = replace_all(&s, stat).and_then(|done| stat_premise(&mut s, stat).map(|()| done));
    let (records, staged) = match prepared {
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
    let key = s.base.file_name().unwrap().to_string_lossy().into_owned();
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
    let mut segment = 1;
    let (mut holds, mut written, mut released) = (vec![], vec![], vec![]);
    let (mut covered, mut covered_here) = (vec![], vec![]);
    let (mut forged, mut after_forge, mut restored) = (None, None, false);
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
            // Marks, on this thread, where the following attempt's diagnostic lines start.
            let index = holds.len();
            absence::diag(|| format!("W1-shape hold {index} under {key}"));
            let hold = witness(reader, segment, complete);
            if let Some(how) = how
                && complete
                && forged.is_none()
                && !hold.facts.is_empty()
            {
                forged = Some(forge(&data, how, &staged[0], &live));
                after_forge = Some(witness(reader, segment, complete));
            }
            holds.push(hold);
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
            let rows = debt(reader);
            for id in identities {
                if !owes(&rows, id) {
                    covered.push((id.clone(), segment));
                    covered_here.push(id.clone());
                }
            }
        }
        WatchTrace::Written { .. } => {
            let ids = reader.read(|c| Ok(targets(c)?)).unwrap().value;
            written.push((segment, ids));
            if rest.is_none() && !segments.is_empty() {
                released.push((segment + 1, std::mem::take(&mut covered_here)));
                rest = start(sim, &mut segments);
                segment += 1;
            }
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
    let diagnostics = absence::diags_for(&key).join("\n");
    let (mut eligibility, mut refusals, mut at) = (vec![], vec![], usize::MAX);
    for line in diagnostics.lines() {
        if let Some(i) = line
            .strip_prefix("W1-shape hold ")
            .and_then(|l| l.split(' ').next())
            .and_then(|i| i.parse().ok())
        {
            at = i;
        } else if let Some(rest) = line.strip_prefix("eligibility of ")
            && let Some((identity, _)) = rest.split_once(" at ")
        {
            eligibility.push((at, identity.to_string(), line.contains(": Ok(());")));
        } else if line.starts_with("refusal WatchUnverified at ") {
            refusals.push((at, line.to_string()));
        }
    }
    let (snap, reads, left) = (s.snap(), s.reads_since(mark), debt(&mut s.reader));
    let stagings: Vec<String> = (0..N).map(staging).collect();
    let root = s.root.clone();
    let report = format!(
        "stat {stat:?}, partition {sizes:?}, forge {how:?}: {forged:?}, after it {after_forge:?}, restored {restored}, unsent {unsent}\nholds {holds:?}\nwritten {written:?}\nreleased {released:?}\ncovered {covered:?}\n{seen:?}\nreads {reads:?}\ndebt {left:?}\nversion {before} -> {}\n{}\ndiagnostics:\n{diagnostics}",
        snap.graph_version, snap.dump
    );
    let base = s.close(&report);
    let equal = snap.dump == full_dump(&root, &base.join("full"), Toy);
    let evidence = Evidence {
        delivered: unsent == 0 && holds.iter().all(|h: &Hold| h.complete),
        live: (
            live.volume.to_vec(),
            live.root_id.to_vec(),
            live.generation as i64,
        ),
        staged: staged.iter().map(|e| e.id.file_id.to_vec()).collect(),
        holds,
        written,
        eligibility,
        refusals,
        released,
        covered,
        observed_absent: seen
            .iter()
            .filter_map(|e| match e {
                WatchTrace::AbsenceObserved {
                    identity,
                    absent: true,
                } => Some(identity.clone()),
                _ => None,
            })
            .collect(),
        recovered: !recovery_route(&seen).is_empty()
            || seen
                .iter()
                .any(|e| matches!(e, WatchTrace::AttemptFailed { .. })),
        staging_reads: reads
            .iter()
            .filter(|(rel, _, _)| stagings.contains(rel))
            .map(|(rel, _, _)| rel.clone())
            .collect(),
        canary_read: read_of(&reads, CANARY),
        version_moved: snap.graph_version != before,
        left: left.len(),
        equal,
    };
    Shape {
        evidence,
        seen,
        forged,
        restored,
        unsent,
        diagnostics,
        report,
        base,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    Green,
    /// Outside the qualified case with each failed premise's committed cause.
    Outside,
}

/// A positive row: its registered verdict class, else a panic naming the verdict; a matching case retires its fixture.
fn positive(run: Shape, claims: Claims, expect: Expect) {
    let verdict = classify(&run.evidence, &claims);
    let matched = matches!(
        (&verdict, expect),
        (Verdict::Green, Expect::Green) | (Verdict::Outside(_), Expect::Outside)
    );
    if !matched {
        panic!(
            "W1-shape verdict {verdict:?}, registered {expect:?}\n{}",
            run.report
        );
    }
    println!("W1-shape verdict {verdict:?}");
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
    assert!(
        run.evidence.equal,
        "control: not equal to a full build\n{report}"
    );
    crate::store::retire_test_dir(&run.base);
}

/// P-A: the whole stream in one segment, W1's stat.
#[test]
fn a1_w1_shape_one_segment() {
    let run = drive("a1-w1-shape-one", Stat::Changed, &[40], None);
    let claims = Claims {
        first: (0..N).map(|k| path_identity(&staging(k))).collect(),
        late_content: false,
    };
    positive(run, claims, Expect::Green);
}

/// P-B: a prefix through the first staging duty's records (its Added and Modified), the remainder after its `Written`;
/// W1's stat lets the first attempt's stat sweep map every target before the remainder arrives (review 104-B1).
#[test]
fn a1_w1_shape_prefix_through_the_first_staging_duty() {
    let run = drive("a1-w1-shape-prefix", Stat::Changed, &[2, 38], None);
    let claims = Claims {
        first: vec![path_identity(&staging(0))],
        late_content: false,
    };
    positive(run, claims, Expect::Outside);
}

/// P-B under the witnessed same-stat premise: the first attempt reads no target.
#[test]
fn a1_w1_shape_prefix_through_the_first_staging_duty_same_stat() {
    let run = drive("a1-w1-shape-prefix-same", Stat::Same, &[2, 38], None);
    let claims = Claims {
        first: vec![path_identity(&staging(0))],
        late_content: false,
    };
    positive(run, claims, Expect::Green);
}

/// P-C: the first staging name's Added alone; its Modified (a Content record for the same identity after that identity's
/// FileTarget duty was covered) and everything later in the next attempt, under W1's stat.
#[test]
fn a1_w1_shape_late_same_identity_work() {
    let run = drive("a1-w1-shape-late", Stat::Changed, &[1, 39], None);
    let claims = Claims {
        first: vec![path_identity(&staging(0))],
        late_content: true,
    };
    positive(run, claims, Expect::Outside);
}

/// P-C under the witnessed same-stat premise.
#[test]
fn a1_w1_shape_late_same_identity_work_same_stat() {
    let run = drive("a1-w1-shape-late-same", Stat::Same, &[1, 39], None);
    let claims = Claims {
        first: vec![path_identity(&staging(0))],
        late_content: true,
    };
    positive(run, claims, Expect::Green);
}

#[test]
fn a1_w1_shape_control_invalid_validity() {
    let run = drive(
        "a1-w1-shape-validity",
        Stat::Changed,
        &[40],
        Some(Forge::Validity),
    );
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
    let run = drive(
        "a1-w1-shape-mapped",
        Stat::Changed,
        &[40],
        Some(Forge::Mapped),
    );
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
    let run = drive(
        "a1-w1-shape-stale",
        Stat::Changed,
        &[40],
        Some(Forge::Stale),
    );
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
    let run = drive(
        "a1-w1-shape-no-queue",
        Stat::Changed,
        &[40],
        Some(Forge::NoQueue),
    );
    control(
        run,
        Forge::NoQueue,
        ORPHAN,
        "not-discovered/no-queued-path",
        "",
    );
}

/// Review 104-B2 oracle self-check over constructed evidence: a refusal by the product under witnessed premises, and a
/// witnessed mapped row with no committing attempt, are RED, never outside the qualified case; only a mapped row
/// committed by an earlier attempt, with the agreeing refusal and recovery, is outside it; covering such a duty is RED.
#[test]
fn a1_w1_shape_verdict_never_downgrades_a_disagreement() {
    let live = (vec![1; 8], vec![2; 16], 1);
    let x = vec![7; 16];
    let duty = path_identity(&staging(1));
    let map = |mapped: bool| {
        let mut ids = vec![None; N];
        if mapped {
            ids[1] = Some(x.clone());
        }
        ids
    };
    let evidence = |rows: i64, mapped_at_load: bool, committed_before: bool| Evidence {
        delivered: true,
        live: live.clone(),
        staged: vec![x.clone(); N],
        holds: vec![
            Hold {
                segment: 1,
                complete: true,
                targets: map(false),
                ..Hold::default()
            },
            Hold {
                segment: 2,
                complete: true,
                facts: vec![Facts {
                    rel: staging(1),
                    roles: Role::FileTarget as i64,
                    kind: Kind::File as i64,
                    registration: live.clone(),
                    volume: live.0.clone(),
                    file_id: x.clone(),
                    map_valid: Some("true".into()),
                    rows,
                }],
                targets: map(mapped_at_load),
                content: vec![],
            },
        ],
        written: vec![(1, map(committed_before))],
        eligibility: vec![(1, duty.clone(), false)],
        refusals: vec![(
            1,
            format!(
                "refusal WatchUnverified at observe_absence/ineligible: duty {duty} at x (NotDiscovered): Err(Mapped)"
            ),
        )],
        recovered: true,
        equal: true,
        ..Evidence::default()
    };
    let claims = Claims {
        first: vec![],
        late_content: false,
    };
    let cases = [
        (
            "refused under witnessed premises",
            evidence(0, false, false),
            "red",
        ),
        (
            "mapped with no committing attempt",
            evidence(1, true, false),
            "red",
        ),
        (
            "mapped by the previous attempt",
            evidence(1, true, true),
            "outside",
        ),
        (
            "covered while mapped",
            {
                let mut e = evidence(1, true, true);
                e.covered.push((duty.clone(), 2));
                e
            },
            "red",
        ),
        (
            "not delivered",
            {
                let mut e = evidence(1, true, true);
                e.delivered = false;
                e
            },
            "inconclusive",
        ),
    ];
    for (case, e, want) in cases {
        let verdict = classify(&e, &claims);
        let got = match verdict {
            Verdict::Green => "green",
            Verdict::Outside(_) => "outside",
            Verdict::Red(_) => "red",
            Verdict::Inconclusive(_) => "inconclusive",
        };
        assert_eq!(got, want, "{case}: {verdict:?}");
    }
}
