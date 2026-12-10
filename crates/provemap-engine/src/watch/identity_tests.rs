//! Revision-15 stage-4 regressions of the native consumer (plan v3 §4: R1, R3, R4, R5, R6 and the O-12 generation
//! rows), driven by the simulated provider S-T. Everything S-T sends is labelled `simulated`: these tests are evidence
//! about the consumer, never about the adapter.

use super::native::SimulatedNative;
use super::revision15_tests::{
    CANARY, NEW_CANARY, OLD_CANARY, OLD_CANARY_SYMBOL, Snapshot, Watch, idle, inconclusive, meta,
    modify_data, never, put, recovery_route, remove_any, snapshot,
};
use super::trace::{self, WatchTrace};
use crate::confine::Root;
use crate::index::{Extractor, Indexer};
use crate::store::native::{Endpoint, Kind, NativeId, Registration, Role};
use crate::store::{Reader, Writer};
use crate::test_fixtures::{evidence, rewrite_same_stat, set_short_name, temp_fixture};
use crate::toy::Toy;
use notify::EventKind;
use notify::event::{CreateKind, ModifyKind, RenameMode};
use rusqlite::Connection;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// One S-T session: the loop, its simulated provider, the attestation it runs under and a reader.
pub(crate) struct Session {
    pub base: PathBuf,
    pub root: PathBuf,
    pub handle: Root,
    pub data: PathBuf,
    pub watch: Watch,
    pub sim: SimulatedNative,
    pub reader: Reader,
    pub attested: trace::Attested,
    pub seen: Vec<WatchTrace>,
}

/// The ID, volume and registration S-T reports for `root` under `generation`, computed without a loop.
pub(crate) fn registration_of(root: &Path, generation: u64) -> Registration {
    SimulatedNative::new(super::event_channel().0, root, generation)
        .unwrap()
        .registration()
}

pub(crate) fn endpoint(path: &Path, role: Role) -> Endpoint {
    SimulatedNative::endpoint(path, role).unwrap()
}

/// Writes the fixture (a git HEAD, the canary and `files`), starts an S-T session (attested unless `attest` is false)
/// and reads its startup. The canary is then rewritten with the same size and modification time: a full hash reads it,
/// nothing else does.
pub(crate) fn session_with<E: Extractor + Send + 'static>(
    name: &str,
    files: &[(&str, &str)],
    extractor: E,
    held: fn(&WatchTrace) -> bool,
    attest: bool,
) -> Session {
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, CANARY, OLD_CANARY);
    for (rel, text) in files {
        put(&root, rel, text);
    }
    let handle = Root::new(&root).unwrap();
    let ix = Indexer::new(handle.clone(), Writer::open(&data).unwrap().unwrap(), extractor);
    let attested: trace::Attested = Arc::new(Mutex::new(None));
    let (sims, sim) = mpsc::channel();
    let (shared, path) = (attested.clone(), root.clone());
    let (watch, startup) = Watch::start_with(ix, Duration::from_secs(60), held, idle, move |sender| {
        let sim = SimulatedNative::new(sender.clone(), &path, 1).unwrap();
        if attest {
            *shared.lock().unwrap() = Some(sim.registration());
        }
        trace::attest(shared);
        sims.send(sim).unwrap();
    });
    let sim = sim.recv().unwrap();
    let seen = inconclusive("startup", startup);
    let reader = Reader::open(&data).unwrap();
    rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    Session {
        base,
        root,
        handle,
        data,
        watch,
        sim,
        reader,
        attested,
        seen,
    }
}

pub(crate) fn session(name: &str, files: &[(&str, &str)], held: fn(&WatchTrace) -> bool) -> Session {
    session_with(name, files, Toy, held, true)
}

impl Session {
    pub(crate) fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// The number of S-R reads so far, to read only what follows.
    pub(crate) fn mark(&self) -> usize {
        self.watch.counters.reads.lock().unwrap().len()
    }

    pub(crate) fn reads_since(&self, mark: usize) -> Vec<(String, &'static str, bool)> {
        self.watch.counters.reads.lock().unwrap()[mark..].to_vec()
    }

    /// Sends one S-T event whose paths carry `endpoints`.
    pub(crate) fn send(&self, kind: EventKind, endpoints: &[(&str, Endpoint)]) {
        let endpoints: Vec<(PathBuf, Endpoint)> =
            endpoints.iter().map(|(rel, e)| (self.path(rel), *e)).collect();
        self.sim.send_endpoints(kind, &endpoints).unwrap();
    }

    /// Reads until the first idle wait after `batches` batches.
    pub(crate) fn quiet(&mut self, batches: usize, phase: &str) -> Vec<WatchTrace> {
        let seen = inconclusive(
            phase,
            self.watch
                .interval(|e, p| p.absorbed == batches && idle(e), &mut |_| {}),
        );
        self.seen.extend(seen.iter().cloned());
        seen
    }

    pub(crate) fn snap(&mut self) -> Snapshot {
        snapshot(&mut self.reader)
    }

    pub(crate) fn native_rows(&mut self) -> Vec<(String, NativeId)> {
        self.reader
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT path, volume, file_id FROM native_ids ORDER BY path")?;
                let rows = stmt
                    .query_map([], |row| {
                        let (volume, file_id): (Vec<u8>, Vec<u8>) = (row.get(1)?, row.get(2)?);
                        Ok((
                            row.get::<_, String>(0)?,
                            NativeId {
                                volume: volume.try_into().unwrap(),
                                file_id: file_id.try_into().unwrap(),
                            },
                        ))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })
            .unwrap()
            .value
    }

    /// Stops the loop and writes the evidence, before any assertion.
    pub(crate) fn close(self, report: &str) -> PathBuf {
        let Session { base, watch, reader, .. } = self;
        drop(reader);
        let stopped = watch.finish();
        evidence(&base, &format!("{report}\nloop: {stopped:?}\n"));
        stopped.unwrap();
        base
    }
}

pub(crate) fn debt(reader: &mut Reader) -> Vec<(String, i64, i64)> {
    reader
        .read(|conn| {
            let mut stmt =
                conn.prepare("SELECT identity, generation, roles FROM native_debt ORDER BY identity")?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .unwrap()
        .value
}

pub(crate) fn has_symbol(dump: &str, rel: &str, name: &str) -> bool {
    dump.contains(&format!("symbol\t\"{rel}\"\t\"toy_def\"\t\"{name}\""))
}

pub(crate) fn file_line(dump: &str, rel: &str) -> Option<String> {
    let prefix = format!("file\t\"{rel}\"\t");
    dump.lines()
        .find(|line| line.starts_with(&prefix))
        .map(str::to_owned)
}

/// A verified read of `rel` on a simulated batch (S-R).
pub(crate) fn verified(reads: &[(String, &'static str, bool)], rel: &str) -> usize {
    reads
        .iter()
        .filter(|(r, label, v)| r == rel && *label == "simulated" && *v)
        .count()
}

pub(crate) fn read_of(reads: &[(String, &'static str, bool)], rel: &str) -> bool {
    reads.iter().any(|(r, _, _)| r == rel)
}

/// The canary was neither read nor re-indexed since `mark`.
pub(crate) fn canary_quiet(snap: &Snapshot, reads: &[(String, &'static str, bool)]) -> bool {
    snap.dump.contains(OLD_CANARY_SYMBOL) && !read_of(reads, CANARY)
}

pub(crate) fn rename(mode: RenameMode) -> EventKind {
    EventKind::Modify(ModifyKind::Name(mode))
}

pub(crate) fn create_file() -> EventKind {
    EventKind::Create(CreateKind::File)
}

/// Same size and modification time as `like`, different bytes, as a new object (a new file ID) at `path`.
pub(crate) fn replace_same_stat(path: &Path, text: &str) {
    let before = std::fs::metadata(path).unwrap();
    let staged = path.with_extension("staged-replacement");
    std::fs::write(&staged, text).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(before.modified().unwrap())
        .unwrap();
    std::fs::rename(&staged, path).unwrap();
    let after = std::fs::metadata(path).unwrap();
    assert_eq!((before.len(), before.modified().unwrap()), (after.len(), after.modified().unwrap()));
}

/// R1: a native content record whose raw name is an alias now rebound to B resolves its sole mapped canonical path A
/// first: A's same-stat bytes are read through the verified handle, B is not taken for A, the canary stays unread.
#[test]
fn revision15_native_mapped_a_is_verified_before_rebound_raw_name_classification() {
    const A: &str = "alpha-longname.toy";
    const B: &str = "bravo-longname.toy";
    let mut s = session("mapped-a-raw", &[(A, "def alphaone\n"), (B, "def bravoone\n")], never);
    set_short_name(&s.path(A), "ALPHAS.TOY");
    let a = endpoint(&s.path(A), Role::Content);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    set_short_name(&s.path(A), "");
    set_short_name(&s.path(B), "ALPHAS.TOY");
    let mark = s.mark();
    s.send(modify_data(), &[("ALPHAS.TOY", a)]);
    let seen = s.quiet(1, "the rebound content record");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    let report = format!("{seen:?}\nreads {reads:?}\n{}", snap.dump);
    s.close(&report);
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert!(has_symbol(&snap.dump, B, "bravoone"), "{report}");
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(canary_quiet(&snap, &reads), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R1, review 57 B1: the raw alias of mapped A now resolves to B in a package namespace or to an ignored ambient
/// declaration. A's same-stat bytes are still read through the verified handle, B's package or ambient refresh is
/// still done, and the canary stays unread.
#[test]
fn revision15_native_mapped_a_is_verified_before_a_rebound_package_or_ambient_name() {
    use crate::typescript::TypeScript;
    const A: &str = "pkgdir-longname/alpha.d.ts";
    const TS_CANARY: &str = "quiet-canary.ts";
    let mut failures = vec![];
    let mut report = String::new();
    for (case, b_dir) in [("package", "node_modules"), ("ambient", "ambient-ignored")] {
        let b = format!("{b_dir}/alpha.d.ts");
        let mut s = session_with(
            &format!("mapped-a-{case}"),
            &[
                (A, "export declare const alpha: 1;\n"),
                (&b, "export declare const beta: 1;\n"),
                (".gitignore", "ambient-ignored/\n"),
                (TS_CANARY, "export const oldcanary = 1;\n"),
            ],
            TypeScript::default(),
            never,
            true,
        );
        rewrite_same_stat(&s.path(TS_CANARY), "export const newcanary = 1;\n");
        set_short_name(&s.path("pkgdir-longname"), "PKGDIR");
        let a = endpoint(&s.path(A), Role::Content);
        let before = file_line(&s.snap().dump, A);
        rewrite_same_stat(&s.path(A), "export declare const alpha: 2;\n");
        set_short_name(&s.path("pkgdir-longname"), "");
        set_short_name(&s.path(b_dir), "PKGDIR");
        let mark = s.mark();
        s.send(modify_data(), &[("PKGDIR/alpha.d.ts", a)]);
        let seen = s.quiet(1, "the rebound content record");
        let (snap, reads) = (s.snap(), s.reads_since(mark));
        let after = file_line(&snap.dump, A);
        let canary = file_line(&snap.dump, TS_CANARY);
        report += &format!("{case}: before {before:?} after {after:?}\n{seen:?}\nreads {reads:?}\n");
        let base = s.close(&report);
        if before == after
            || verified(&reads, A) != 1
            || !read_of(&reads, &b)
            || read_of(&reads, TS_CANARY)
            || canary.is_none()
            || !recovery_route(&seen).is_empty()
        {
            failures.push(case);
        } else {
            std::fs::remove_dir_all(base).unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// R2 F4: a short-name record whose identity maps to a committed long name charges that name's encoded length to the
/// consumer budget before the owned copy, and the verified read follows.
#[test]
fn revision15_committed_long_name_for_a_short_event_is_reserved_before_copy() {
    // Long, yet short enough that the fixture's absolute path stays under MAX_PATH for GetShortPathNameW.
    let long = format!("long-{}.toy", "x".repeat(120));
    let mut s = session("reserved-long-name", &[(&long, "def longone\n")], never);
    set_short_name(&s.path(&long), "LONGA.TOY");
    let a = endpoint(&s.path(&long), Role::Content);
    rewrite_same_stat(&s.path(&long), "def longtwo\n");
    let (mark, reserved) = (s.mark(), s.watch.counters.reserved.lock().unwrap().len());
    s.send(modify_data(), &[("LONGA.TOY", a)]);
    let seen = s.quiet(1, "the short-name record");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    let charges = s.watch.counters.reserved.lock().unwrap()[reserved..].to_vec();
    let report = format!("{seen:?}\nreads {reads:?}\ncharges {charges:?}");
    s.close(&report);
    let read_at = reads
        .iter()
        .position(|(r, label, v)| *r == long && *label == "simulated" && *v)
        .map(|i| i + mark);
    assert!(read_at.is_some(), "{report}");
    assert!(
        charges
            .iter()
            .any(|(bytes, reads_before)| *bytes >= long.len() && Some(*reads_before) <= read_at),
        "no charge of the committed long name before its read: {report}"
    );
    assert!(has_symbol(&snap.dump, &long, "longtwo"), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R3, review 58 F1: verified From, Both and To roles (the To-only case with the ID still mapped to the absent old path)
/// read the target, remove the old path through stat membership work and keep the canary unread, with no full recovery.
#[test]
fn revision15_verified_file_roles_keep_the_canary() {
    const OLD: &str = "unaliased-longname-old.toy";
    const NEW: &str = "unaliased-longname-new.toy";
    let mut failures = vec![];
    let mut report = String::new();
    for case in ["from-to", "both", "to-only"] {
        let mut s = session(&format!("verified-roles-{case}"), &[(OLD, "def renamedone\n")], never);
        let old = endpoint(&s.path(OLD), Role::Old);
        std::fs::rename(s.path(OLD), s.path(NEW)).unwrap();
        let new = endpoint(&s.path(NEW), Role::FileTarget);
        let mark = s.mark();
        let batches = match case {
            "from-to" => {
                s.send(rename(RenameMode::From), &[(OLD, old)]);
                s.send(rename(RenameMode::To), &[(NEW, new)]);
                2
            }
            "both" => {
                s.send(rename(RenameMode::Both), &[(OLD, old), (NEW, new)]);
                1
            }
            _ => {
                s.send(rename(RenameMode::To), &[(NEW, new)]);
                1
            }
        };
        let seen = s.quiet(batches, "the rename");
        let (snap, reads) = (s.snap(), s.reads_since(mark));
        report += &format!("{case}: {seen:?}\nreads {reads:?}\n");
        let base = s.close(&report);
        if !has_symbol(&snap.dump, NEW, "renamedone")
            || file_line(&snap.dump, OLD).is_some()
            || verified(&reads, NEW) != 1
            || !seen.contains(&WatchTrace::StatTransfer { busy: false })
            || !canary_quiet(&snap, &reads)
            || !recovery_route(&seen).is_empty()
        {
            failures.push(case);
        } else {
            std::fs::remove_dir_all(base).unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// R3: a valid target never covers a content record of the same batch whose mapped path fails verification.
#[test]
fn revision15_target_does_not_cover_failing_content_in_the_same_batch() {
    const A: &str = "alpha-longname.toy";
    const T: &str = "target-longname.toy";
    let mut s = session("target-not-cover", &[(A, "def alphaone\n")], never);
    let a = endpoint(&s.path(A), Role::Content);
    replace_same_stat(&s.path(A), "def alphatwo\n");
    put(&s.root, T, "def target\n");
    let t = endpoint(&s.path(T), Role::FileTarget);
    s.send(EventKind::Any, &[(T, t), (A, a)]);
    let seen = s.quiet(1, "the mixed batch");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert!(has_symbol(&snap.dump, T, "target"), "{report}");
}

/// R3: Unicode and case-only renames retire the old spelling and move the identity to the new one in one commit.
#[test]
fn revision15_unicode_and_case_only_renames_retire_old_spelling_and_identity_atomically() {
    let pairs = [("alpha-longname.toy", "Alpha-LongName.toy"), ("beta-longname.toy", "béta-longname.toy")];
    let mut s = session(
        "unicode-case-renames",
        &[(pairs[0].0, "def alphaone\n"), (pairs[1].0, "def betaone\n")],
        never,
    );
    let before = s.native_rows();
    let mut ids = vec![];
    for (old, new) in pairs {
        let from = endpoint(&s.path(old), Role::Old);
        std::fs::rename(s.path(old), s.path(new)).unwrap();
        let to = endpoint(&s.path(new), Role::FileTarget);
        ids.push(to.id);
        s.send(rename(RenameMode::Both), &[(old, from), (new, to)]);
    }
    let seen = s.quiet(2, "the renames");
    let (snap, rows) = (s.snap(), s.native_rows());
    let report = format!("{seen:?}\nbefore {before:?}\nafter {rows:?}\n{}", snap.dump);
    s.close(&report);
    for ((old, new), id) in pairs.iter().zip(&ids) {
        assert!(file_line(&snap.dump, new).is_some(), "{new}: {report}");
        assert!(file_line(&snap.dump, old).is_none(), "{old}: {report}");
        assert!(rows.contains(&(new.to_string(), *id)), "{new}: {report}");
        assert!(!rows.iter().any(|(path, _)| path == old), "{old}: {report}");
    }
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R3: a same-stat replacement at the same name is a new object: the target is read again and its identity recorded.
#[test]
fn revision15_same_name_replacement_rereads_the_target() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("same-name-replacement", &[(A, "def alphaone\n")], never);
    let old = endpoint(&s.path(A), Role::Old);
    replace_same_stat(&s.path(A), "def alphatwo\n");
    let to = endpoint(&s.path(A), Role::FileTarget);
    let mark = s.mark();
    s.send(rename(RenameMode::Both), &[("alpha-longname.staged-replacement", old), (A, to)]);
    let seen = s.quiet(1, "the replacement");
    let (snap, reads, rows) = (s.snap(), s.reads_since(mark), s.native_rows());
    let report = format!("{seen:?}\nreads {reads:?}\nrows {rows:?}\n{}", snap.dump);
    s.close(&report);
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(rows.contains(&(A.to_string(), to.id)), "{report}");
    assert!(canary_quiet(&snap, &reads), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");
}

/// R3, O-12 same-stat directory-target regression: a native directory target is full recovery (initially
/// conservative), so an existing child rewritten with the same stat before the move is read under its new path.
#[test]
fn revision15_native_directory_target_covers_same_stat_descendants() {
    const OLD: &str = "dir-longname-old";
    const NEW: &str = "dir-longname-new";
    let mut s = session("native-dir-target", &[("dir-longname-old/child.toy", "def childone\n")], never);
    rewrite_same_stat(&s.path("dir-longname-old/child.toy"), "def childtwo\n");
    let from = Endpoint {
        role: Role::Old,
        ..endpoint(&s.path(OLD), Role::Old)
    };
    std::fs::rename(s.path(OLD), s.path(NEW)).unwrap();
    let to = endpoint(&s.path(NEW), Role::DirTarget);
    s.send(rename(RenameMode::Both), &[(OLD, from), (NEW, to)]);
    let seen = s.quiet(1, "the directory move");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, "dir-longname-new/child.toy", "childtwo"), "{report}");
    assert!(file_line(&snap.dump, "dir-longname-old/child.toy").is_none(), "{report}");
}

/// R3: an endpoint of unknown kind takes safe recovery.
#[test]
fn revision15_unknown_roles_use_safe_recovery() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("unknown-role", &[(A, "def alphaone\n")], never);
    let a = Endpoint {
        kind: Kind::Unknown,
        ..endpoint(&s.path(A), Role::Content)
    };
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the unknown endpoint");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
}

/// R3: a verified directory modification reads none of its children; one whose metadata handle does not verify (the
/// directory at that path is no longer the one the record names) is not dismissed: it takes safe recovery, which
/// reads the changed child. The second case is what an implementation that ignores every directory modification, as
/// the name-only route does, fails (the first case alone passed at 4.1: run 4.1-red).
#[test]
fn revision15_verified_directory_modify_reads_no_children() {
    const DIR: &str = "dir-longname";
    const CHILD: &str = "dir-longname/child.toy";
    let mut s = session("verified-dir-modify", &[(CHILD, "def childone\n")], never);
    std::fs::write(s.path(CHILD), "def childone\ndef childmore\n").unwrap();
    let dir = endpoint(&s.path(DIR), Role::Content);
    let mark = s.mark();
    s.send(modify_data(), &[(DIR, dir)]);
    let seen = s.quiet(1, "the directory modification");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    let report = format!("verified: {dir:?}\n{seen:?}\nreads {reads:?}");
    s.close(&report);
    assert!(!read_of(&reads, CHILD), "{report}");
    assert!(canary_quiet(&snap, &reads), "{report}");
    assert!(recovery_route(&seen).is_empty(), "{report}");

    let mut s = session("unverified-dir-modify", &[(CHILD, "def childone\n")], never);
    let stale = endpoint(&s.path(DIR), Role::Content);
    std::fs::rename(s.path(DIR), s.path("moved-longname")).unwrap();
    put(&s.root, CHILD, "def childone\ndef childmore\n");
    let current = endpoint(&s.path(DIR), Role::Content);
    s.send(modify_data(), &[(DIR, stale)]);
    let seen = s.quiet(1, "the unverified directory modification");
    let snap = s.snap();
    let report = format!("stale: {stale:?}\ncurrent: {current:?}\n{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert_ne!(stale.id, current.id, "fixture: the directory was not replaced: {report}");
    assert!(!recovery_route(&seen).is_empty(), "an unverified directory modification was dismissed: {report}");
    assert!(has_symbol(&snap.dump, CHILD, "childmore"), "{report}");
}

fn registered(event: &WatchTrace) -> bool {
    matches!(event, WatchTrace::Registered { busy: false, fits: true })
}

/// R4: native content debt survives a BUSY registration and a restart, and the restart's covering startup clears it.
#[test]
fn revision15_native_debt_survives_busy_and_restart() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("debt-busy-restart", &[(A, "def alphaone\n")], registered);
    let a = endpoint(&s.path(A), Role::Content);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    let lock = Connection::open(s.data.join("graph.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    s.send(modify_data(), &[(A, a)]);
    let busy = inconclusive(
        "the BUSY registration",
        s.watch.interval(
            |e, _| matches!(e, WatchTrace::Registered { busy: true, .. } | WatchTrace::AttemptFailed { busy: true }),
            &mut |_| {},
        ),
    );
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    let mut held_debt = None;
    let reader = &mut s.reader;
    let registration = s.watch.interval(
        |e, _| registered(e),
        &mut |e| {
            if registered(e) && held_debt.is_none() {
                held_debt = Some(debt(reader));
            }
        },
    );
    let registration = inconclusive("the registration after BUSY", registration);
    let seen = s.quiet(0, "the covering attempt");
    let data = s.data.clone();
    let root = s.handle.clone();
    let report = format!("busy {busy:?}\nregistration {registration:?}\ndebt {held_debt:?}\n{seen:?}");
    let base = s.close(&report);
    let ix = Indexer::new(root, Writer::open(&data).unwrap().unwrap(), Toy);
    let (watch, startup) = Watch::start(ix, Duration::from_secs(60), never, idle);
    let startup = inconclusive("the restart", startup);
    let mut reader = Reader::open(&data).unwrap();
    let (snap, after) = (snapshot(&mut reader), debt(&mut reader));
    drop(reader);
    watch.finish().unwrap();
    let report = format!("{report}\nrestart {startup:?}\nafter {after:?}\n{}", snap.dump);
    evidence(&base, &report);
    let held_debt = held_debt.unwrap_or_default();
    assert!(
        held_debt.iter().any(|(id, _, roles)| id == &crate::index::path_identity(A) && roles & Role::Content as i64 != 0),
        "no persisted content debt after BUSY: {report}"
    );
    assert!(after.is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
}

/// R4 (4.6a, failure-first for `queue::complete`): a stat walk's completion clears no unverified content debt.
#[test]
fn revision15_stat_walk_completion_cannot_clear_unverified_content() {
    let base = temp_fixture("stat-walk-content-debt");
    let root = base.join("root");
    put(&root, "alpha-longname.toy", "def alphaone\n");
    let content = endpoint(&root.join("alpha-longname.toy"), Role::Content);
    let mut writer = Writer::open(&base.join("data")).unwrap().unwrap();
    let mut tx = writer.begin().unwrap();
    assert!(
        tx.register_native(&[("alpha-longname.toy".to_string(), registration_of(&root, 1), content)])
            .unwrap()
    );
    tx.finish().unwrap();
    let mut tx = writer.begin().unwrap();
    tx.clear_work(false, true, &BTreeSet::new(), &BTreeSet::new()).unwrap();
    tx.finish().unwrap();
    drop(writer);
    let mut reader = Reader::open(&base.join("data")).unwrap();
    let left = debt(&mut reader);
    drop(reader);
    evidence(&base, &format!("{left:?}\n"));
    assert_eq!(left.len(), 1, "a stat walk cleared unverified content debt: {left:?}");
    assert_eq!(left[0].2 & Role::Content as i64, Role::Content as i64, "{left:?}");
    std::fs::remove_dir_all(base).unwrap();
}

/// R4: a content record whose path disappeared before it was read keeps its debt, which only full recovery covers.
#[test]
fn revision15_path_disappearance_keeps_content_debt() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("path-disappearance", &[(A, "def alphaone\n")], never);
    let a = endpoint(&s.path(A), Role::Content);
    std::fs::remove_file(s.path(A)).unwrap();
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the vanished content record");
    let snap = s.snap();
    let report = format!("{seen:?}\n{}", snap.dump);
    s.close(&report);
    assert!(!recovery_route(&seen).is_empty(), "{report}");
    assert!(file_line(&snap.dump, A).is_none(), "{report}");
}

/// R4: a created target and a later content change, coalesced into one pending set or separated by a settled attempt,
/// are each covered by exactly one verified read per attempt.
#[test]
fn revision15_coalesced_and_separated_create_to_and_modify_cover_once() {
    const D: &str = "delta-longname.toy";
    let mut report = String::new();
    let mut failures = vec![];
    for case in ["coalesced", "separated"] {
        let mut s = session(&format!("cover-once-{case}"), &[], never);
        put(&s.root, D, "def deltaone\n");
        let target = endpoint(&s.path(D), Role::FileTarget);
        let content = endpoint(&s.path(D), Role::Content);
        let mark = s.mark();
        s.send(create_file(), &[(D, target)]);
        let mut seen = vec![];
        if case == "separated" {
            seen.extend(s.quiet(1, "the create"));
        }
        std::fs::write(s.path(D), "def deltatwo\ndef deltamore\n").unwrap();
        s.send(modify_data(), &[(D, content)]);
        seen.extend(s.quiet(if case == "separated" { 1 } else { 2 }, "the modification"));
        let (snap, reads) = (s.snap(), s.reads_since(mark));
        report += &format!("{case}: {seen:?}\nreads {reads:?}\n");
        let base = s.close(&report);
        let expected = if case == "separated" { 2 } else { 1 };
        if verified(&reads, D) != expected
            || !has_symbol(&snap.dump, D, "deltamore")
            || !recovery_route(&seen).is_empty()
        {
            failures.push(case);
        } else {
            std::fs::remove_dir_all(base).unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// Persists native debt for `rel` under generation `generation`, an OTHER queue row and a failed input, as a previous
/// session left them.
fn persist_debt(root: &Path, data: &Path, rel: &str, generation: u64) {
    let mut writer = Writer::open(data).unwrap().unwrap();
    let mut tx = writer.begin().unwrap();
    let content = endpoint(&root.join(rel), Role::Content);
    assert!(
        tx.register_native(&[(rel.to_string(), registration_of(root, generation), content)])
            .unwrap()
    );
    tx.set_meta(
        "failed_inputs",
        r#"[["node_modules","scan_io_error"]]"#,
    )
    .unwrap();
    tx.finish().unwrap();
    writer.register(&["other-longname.toy".to_string()]).unwrap();
    writer.mark_watch_loss().unwrap();
}

/// What the store holds at the first registration of a session: fixture, report, debt rows, full-recovery marker,
/// failed inputs and OTHER queue rows.
type FirstRegistration = (PathBuf, String, Vec<(String, i64, i64)>, Option<String>, Option<String>, i64);

fn at_first_registration(name: &str, generation: u64) -> FirstRegistration {
    const A: &str = "alpha-longname.toy";
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, A, "def alphaone\n");
    put(&root, "other-longname.toy", "def other\n");
    persist_debt(&root, &data, A, generation);
    let handle = Root::new(&root).unwrap();
    let ix = Indexer::new(handle, Writer::open(&data).unwrap().unwrap(), Toy);
    let attested: trace::Attested = Arc::new(Mutex::new(Some(registration_of(&root, generation))));
    let (watch, first) = Watch::start_with(ix, Duration::from_secs(60), registered, |_| true, move |_| {
        trace::attest(attested)
    });
    let first = inconclusive("the first event", first);
    let mut reader = Reader::open(&data).unwrap();
    let mut held = None;
    let until = watch.until(Instant::now() + Duration::from_secs(20), registered, &mut |_| {
        let rows = debt(&mut reader);
        let (recovery, failed, other) = reader
            .read(|conn| {
                Ok((
                    meta(conn, "watch_recovery_pending")?,
                    meta(conn, "failed_inputs")?,
                    conn.query_row(
                        "SELECT count(*) FROM queue WHERE path = 'other-longname.toy' AND origins & 2",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?,
                ))
            })
            .unwrap()
            .value;
        held = Some((rows, recovery, failed, other));
    });
    drop(reader);
    let stopped = watch.finish();
    let report = format!("first {first:?}\nuntil {until:?}\nheld {held:?}\nloop {stopped:?}");
    evidence(&base, &report);
    let (rows, recovery, failed, other) = held.unwrap_or_default();
    (base, report, rows, recovery, failed, other)
}

/// O-12, review 57 B3 (4.6b): a session rewrites every persisted native tuple to generation 0 in one metadata commit
/// before its first registration, keeping roles, OTHER rows and failures, with full-recovery health persisted.
#[test]
fn revision15_session_start_invalidates_persisted_generations() {
    let (base, report, rows, recovery, failed, other) = at_first_registration("generation-reset", 5);
    assert_eq!(rows.len(), 1, "{report}");
    assert_eq!(rows[0].1, 0, "the persisted generation was not reset: {report}");
    assert_eq!(rows[0].2, Role::Content as i64, "{report}");
    assert_eq!(recovery.as_deref(), Some("true"), "{report}");
    assert!(failed.is_some_and(|f| f.contains("node_modules")), "{report}");
    assert_eq!(other, 1, "{report}");
    std::fs::remove_dir_all(base).unwrap();
}

/// O-12 generation restart (4.6c): S-T batches that reuse a persisted generation number never make the persisted debt
/// current: it is reset at session start, and a later record under that number is verified like any other.
#[test]
fn revision15_repeated_generation_never_makes_persisted_debt_current() {
    let (base, report, rows, ..) = at_first_registration("generation-repeat", 1);
    assert!(rows.iter().all(|(_, generation, _)| *generation == 0), "{report}");
    std::fs::remove_dir_all(base).unwrap();

    const A: &str = "alpha-longname.toy";
    let mut s = session("generation-repeat-record", &[(A, "def alphaone\n")], never);
    let a = endpoint(&s.path(A), Role::Content);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    let mark = s.mark();
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the record under the repeated generation");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    let report = format!("{seen:?}\nreads {reads:?}");
    s.close(&report);
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
}

/// R5: a native old endpoint transfers stat health together with its named WATCH and native debt, in one commit.
#[test]
fn revision15_native_stat_transfer_with_named_debt() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("native-stat-transfer", &[(A, "def alphaone\n")], |e| {
        matches!(e, WatchTrace::StatTransfer { busy: false })
    });
    let old = endpoint(&s.path(A), Role::Old);
    std::fs::remove_file(s.path(A)).unwrap();
    s.send(remove_any(), &[(A, old)]);
    let mut held = None;
    let reader = &mut s.reader;
    let transfer = s.watch.interval(
        |e, p| matches!(e, WatchTrace::StatTransfer { busy: false }) || (p.absorbed == 1 && idle(e)),
        &mut |_| {
            held = Some((snapshot(reader).stat, debt(reader)));
        },
    );
    let report = format!("{transfer:?}\nheld {held:?}");
    s.close(&report);
    let (stat, rows) = held.expect("no committed stat transfer");
    assert_eq!(stat.as_deref(), Some("true"), "{report}");
    assert!(
        rows.iter().any(|(id, _, roles)| id == &crate::index::path_identity(A) && roles & Role::Old as i64 != 0),
        "{report}"
    );
}

/// R6: native old input takes the HEAD branch only when its parent is the checked `.git` of the root; a parent proved
/// different is ordinary old work, with no HEAD observation.
#[test]
fn revision15_native_control_parent_identity_selects_head() {
    let mut report = String::new();
    let mut failures = vec![];
    for case in ["git-parent", "other-parent"] {
        let mut s = session(&format!("control-parent-{case}"), &[], never);
        let mut head = endpoint(&s.path(".git/HEAD"), Role::Old);
        if case == "other-parent" {
            head.parent_id = endpoint(&s.root, Role::Old).id.file_id;
        } else {
            std::fs::remove_file(s.path(".git/HEAD")).unwrap();
        }
        let observed = s.watch.counters.control.lock().unwrap().iter().filter(|k| **k == "HEAD").count();
        s.send(remove_any(), &[(".git/HEAD", head)]);
        let seen = s.quiet(1, "the HEAD record");
        let after = s.watch.counters.control.lock().unwrap().iter().filter(|k| **k == "HEAD").count();
        let head_reads = seen.iter().filter(|e| matches!(e, WatchTrace::HeadObserved { .. })).count();
        report += &format!("{case}: HEAD observations {observed} -> {after}, traced {head_reads}\n{seen:?}\n");
        let base = s.close(&report);
        let ok = if case == "git-parent" { head_reads > 0 } else { head_reads == 0 && after == observed };
        if ok {
            std::fs::remove_dir_all(base).unwrap();
        } else {
            failures.push(case);
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

