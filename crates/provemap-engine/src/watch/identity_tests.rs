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
use std::sync::atomic::Ordering;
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
    session_timed(
        name,
        files,
        extractor,
        held,
        attest,
        Duration::from_secs(60),
    )
}

/// [session_with] with the loop's periodic interval given.
fn session_timed<E: Extractor + Send + 'static>(
    name: &str,
    files: &[(&str, &str)],
    extractor: E,
    held: fn(&WatchTrace) -> bool,
    attest: bool,
    sweep_every: Duration,
) -> Session {
    session_built(
        name,
        files,
        extractor,
        held,
        attest,
        sweep_every,
        true,
        Box::new(|| {}),
    )
}

/// An attested S-T session for A1's EQ fixtures: the canary is written once and never modified (A1 §10).
pub(crate) fn session_eq(
    name: &str,
    files: &[(&str, &str)],
    held: fn(&WatchTrace) -> bool,
) -> Session {
    session_hooked(name, files, held, Box::new(|| {}))
}

/// [session_eq] whose loop thread runs `install` first (A1 §10 hook points and the HRO recorder are per thread).
pub(crate) fn session_hooked(
    name: &str,
    files: &[(&str, &str)],
    held: fn(&WatchTrace) -> bool,
    install: Box<dyn FnOnce() + Send>,
) -> Session {
    session_built(
        name,
        files,
        Toy,
        held,
        true,
        Duration::from_secs(60),
        false,
        install,
    )
}

#[allow(clippy::too_many_arguments)]
fn session_built<E: Extractor + Send + 'static>(
    name: &str,
    files: &[(&str, &str)],
    extractor: E,
    held: fn(&WatchTrace) -> bool,
    attest: bool,
    sweep_every: Duration,
    rewrite_canary: bool,
    install: Box<dyn FnOnce() + Send>,
) -> Session {
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, CANARY, OLD_CANARY);
    for (rel, text) in files {
        put(&root, rel, text);
    }
    let handle = Root::new(&root).unwrap();
    let ix = Indexer::new(
        handle.clone(),
        Writer::open(&data).unwrap().unwrap(),
        extractor,
    );
    let attested: trace::Attested = Arc::new(Mutex::new(None));
    let (sims, sim) = mpsc::channel();
    let (shared, path) = (attested.clone(), root.clone());
    let (watch, startup) = Watch::start_with(ix, sweep_every, held, idle, move |sender| {
        install();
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
    if rewrite_canary {
        rewrite_same_stat(&root.join(CANARY), NEW_CANARY);
    }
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

pub(crate) fn session(
    name: &str,
    files: &[(&str, &str)],
    held: fn(&WatchTrace) -> bool,
) -> Session {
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
        let endpoints: Vec<(PathBuf, Endpoint)> = endpoints
            .iter()
            .map(|(rel, e)| (self.path(rel), *e))
            .collect();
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
                let mut stmt =
                    conn.prepare("SELECT path, volume, file_id FROM native_ids ORDER BY path")?;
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
        let Session {
            base,
            watch,
            reader,
            ..
        } = self;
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
            let mut stmt = conn
                .prepare("SELECT identity, generation, roles FROM native_debt ORDER BY identity")?;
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
    assert_eq!(
        (before.len(), before.modified().unwrap()),
        (after.len(), after.modified().unwrap())
    );
}

/// R1: a native content record whose raw name is an alias now rebound to B resolves its sole mapped canonical path A
/// first: A's same-stat bytes are read through the verified handle, B is not taken for A, the canary stays unread.
#[test]
fn revision15_native_mapped_a_is_verified_before_rebound_raw_name_classification() {
    const A: &str = "alpha-longname.toy";
    const B: &str = "bravo-longname.toy";
    let mut s = session(
        "mapped-a-raw",
        &[(A, "def alphaone\n"), (B, "def bravoone\n")],
        never,
    );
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
        report +=
            &format!("{case}: before {before:?} after {after:?}\n{seen:?}\nreads {reads:?}\n");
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
        let mut s = session(
            &format!("verified-roles-{case}"),
            &[(OLD, "def renamedone\n")],
            never,
        );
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
    let pairs = [
        ("alpha-longname.toy", "Alpha-LongName.toy"),
        ("beta-longname.toy", "béta-longname.toy"),
    ];
    let mut s = session(
        "unicode-case-renames",
        &[
            (pairs[0].0, "def alphaone\n"),
            (pairs[1].0, "def betaone\n"),
        ],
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

/// C-B3 (review 65): a verified read that fails after a case-only rename forgets every committed spelling of the
/// identity, not only the failure's own spelling, and the map is no longer valid. Separate old and new batches, as the
/// adapter reports them; the rows are read while the new spelling is still locked.
#[test]
fn revision15_failed_read_after_case_only_rename_invalidates_every_spelling() {
    use std::os::windows::fs::OpenOptionsExt;
    const OLD: &str = "alpha-longname.toy";
    const NEW: &str = "Alpha-LongName.toy";
    let mut s = session("case-rename-failed-read", &[(OLD, "def alphaone\n")], never);
    let valid = |s: &mut Session| {
        s.reader
            .read(|conn| meta(conn, "native_map_valid"))
            .unwrap()
            .value
    };
    let before = (s.native_rows(), valid(&mut s));
    assert!(
        before.1.is_some() && before.0.iter().any(|(path, _)| path == OLD),
        "fixture precondition: no valid map with {OLD} after the attested startup: {before:?}"
    );
    let from = endpoint(&s.path(OLD), Role::Old);
    std::fs::rename(s.path(OLD), s.path(NEW)).unwrap();
    let to = endpoint(&s.path(NEW), Role::FileTarget);
    let read_lock = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(s.path(NEW))
        .unwrap();
    s.send(rename(RenameMode::From), &[(OLD, from)]);
    s.send(rename(RenameMode::To), &[(NEW, to)]);
    let seen = s.quiet(2, "the separated case-only rename");
    let (rows, map_valid) = (s.native_rows(), valid(&mut s));
    drop(read_lock);
    let report = format!("before {before:?}\nafter {rows:?}\nmap {map_valid:?}\n{seen:?}");
    s.close(&report);
    let identity = crate::index::path_identity(OLD);
    assert!(
        !rows
            .iter()
            .any(|(path, _)| crate::index::path_identity(path) == identity),
        "a spelling of the failed identity survived: {report}"
    );
    assert_eq!(map_valid, None, "{report}");
}

/// The route of a G-1 recovery, as evidence only (WAL delta §4): bounded by `start` (the case's first tmp absorption
/// or its witnessed hold) and the first committed loss mark after it. `routing`: no attempt started in between;
/// `attempt followed by recovery`: an attempt started and failed without BUSY before the mark. `None`: no witness.
pub(crate) fn g1_route(seen: &[WatchTrace], start: usize) -> Option<&'static str> {
    let end = start
        + seen[start..]
            .iter()
            .position(|e| matches!(e, WatchTrace::LossMarked { busy: false }))?;
    let window = &seen[start..end];
    match window
        .iter()
        .position(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
    {
        None => Some("routing"),
        Some(i) => window[i..]
            .iter()
            .any(|e| matches!(e, WatchTrace::AttemptFailed { busy: false }))
            .then_some("attempt followed by recovery"),
    }
}

/// The scenario's `batches` were all absorbed before the first registration, or the observer is inconclusive.
fn absorbed_before_registration(seen: &[WatchTrace], batches: usize, report: &str) {
    let absorbed: Vec<usize> = seen
        .iter()
        .enumerate()
        .filter(|(_, e)| matches!(e, WatchTrace::Absorbed { .. }))
        .map(|(i, _)| i)
        .collect();
    let first = seen
        .iter()
        .position(|e| matches!(e, WatchTrace::Registered { .. }));
    if absorbed.len() < batches || first.is_some_and(|r| r < absorbed[batches - 1]) {
        panic!(
            "observer inconclusive: not every batch was absorbed before the first registration\n{report}"
        );
    }
}

/// C-B2 realistic sequence (not failure-first; it does not discriminate the defect): a literal short-shaped file X is
/// moved, a new file Y takes X's old spelling as its 8.3 alias and X is edited; the records arrive back-to-back. Only
/// the final graph is asserted, recovery allowed: X's new symbol at its new name, Y indexed, no line for the old
/// spelling, no native debt left.
#[test]
fn revision15_alias_redirect_sequence_ends_correct() {
    use crate::test_fixtures::short_name;
    const LITERAL: &str = "ALPHAL~1.TOY";
    const MOVED: &str = "alpha-moved-longname.toy";
    const NEW: &str = "alphalongname-new.toy";
    let mut s = session("alias-redirect-sequence", &[(LITERAL, "def xone\n")], never);
    let x_old = endpoint(&s.path(LITERAL), Role::Old);
    std::fs::rename(s.path(LITERAL), s.path(MOVED)).unwrap();
    let x_new = endpoint(&s.path(MOVED), Role::FileTarget);
    put(&s.root, NEW, "def yone\n");
    let new = s.path(NEW);
    if std::panic::catch_unwind(|| set_short_name(&new, LITERAL)).is_err()
        || short_name(&new) != LITERAL
    {
        panic!("fixture precondition: {NEW} did not take the alias {LITERAL}");
    }
    let y = endpoint(&s.path(NEW), Role::FileTarget);
    rewrite_same_stat(&s.path(MOVED), "def xtwo\n");
    let x_content = endpoint(&s.path(MOVED), Role::Content);
    s.send(rename(RenameMode::From), &[(LITERAL, x_old)]);
    s.send(rename(RenameMode::To), &[(MOVED, x_new)]);
    s.send(create_file(), &[(NEW, y)]);
    s.send(modify_data(), &[(MOVED, x_content)]);
    let seen = s.quiet(4, "the alias redirect sequence");
    let (snap, left) = (s.snap(), debt(&mut s.reader));
    let report = format!("{seen:?}\ndebt {left:?}\n{}", snap.dump);
    s.close(&report);
    absorbed_before_registration(&seen, 4, &report);
    assert!(left.is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, MOVED, "xtwo"), "{report}");
    assert!(has_symbol(&snap.dump, NEW, "yone"), "{report}");
    assert!(file_line(&snap.dump, LITERAL).is_none(), "{report}");
}

/// C-B5 R5 (review 66): a cross-directory atomic save over A (old object removed, new object added at A) keeps the
/// target branch: the old endpoint is stat work and registers no tuple, so the new object is read once through the
/// verified handle, without the contradiction recovery.
#[test]
fn revision15_cross_directory_atomic_save_keeps_the_target_branch() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("cross-directory-save", &[(A, "def alphaone\n")], never);
    let staging = s.base.join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join(A), "def alphatwo\n").unwrap();
    let old = endpoint(&s.path(A), Role::Old);
    std::fs::rename(staging.join(A), s.path(A)).unwrap();
    let new = endpoint(&s.path(A), Role::FileTarget);
    let mark = s.mark();
    s.send(remove_any(), &[(A, old)]);
    s.send(create_file(), &[(A, new)]);
    let seen = s.quiet(2, "the cross-directory save");
    let (snap, reads, rows, left) = (
        s.snap(),
        s.reads_since(mark),
        s.native_rows(),
        debt(&mut s.reader),
    );
    let report = format!(
        "{seen:?}\nreads {reads:?}\nrows {rows:?}\ndebt {left:?}\n{}",
        snap.dump
    );
    s.close(&report);
    absorbed_before_registration(&seen, 2, &report);
    assert!(recovery_route(&seen).is_empty(), "{report}");
    assert!(has_symbol(&snap.dump, A, "alphatwo"), "{report}");
    assert!(rows.contains(&(A.to_string(), new.id)), "{report}");
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(canary_quiet(&snap, &reads), "{report}");
    assert!(left.is_empty(), "{report}");
}

/// C-B5 R5, documented gap G-1 (owner decision 2026-12-10), adapted to A1's witness (stage-4 A1 plan r2, S7b): a
/// same-directory atomic save (new bytes staged at tmp, then renamed over A) must not recover in full: the vanished tmp
/// duty is covered by a verified absence. Per case: the own-duty witness (else inconclusive), then the correctness of the
/// result, then the requirement, whose first mismatch is reported; each case's outcome is reported separately.
/// `g1_route` is diagnostic evidence only.
#[test]
fn revision15_same_directory_atomic_save_gap_g1() {
    const A: &str = "alpha-longname.toy";
    const TMP: &str = "alpha-longname.toy.tmp";
    fn held(event: &WatchTrace) -> bool {
        matches!(
            event,
            WatchTrace::Absorbed { .. }
                | WatchTrace::Registered {
                    busy: false,
                    fits: true
                }
                | WatchTrace::AbsenceCovered { .. }
        )
    }
    let is_tmp = |e: &WatchTrace| matches!(e, WatchTrace::Absorbed { paths, .. } if paths.iter().any(|p| p.ends_with(TMP)));
    let identity = crate::index::path_identity(TMP);
    let duty = (Role::Content as i64) | (Role::FileTarget as i64);
    let owes = |rows: &[(String, i64, i64)]| {
        rows.iter()
            .any(|(id, _, roles)| *id == identity && roles & duty != 0)
    };
    let mut report = String::new();
    let mut outcomes = vec![];
    for case in ["absent-at-routing", "vanished-after-registration"] {
        let mut s = session(
            &format!("same-directory-save-{case}"),
            &[(A, "def alphaone\n")],
            held,
        );
        put(&s.root, TMP, "def alphatwo\n");
        let (a, tmp) = (s.path(A), s.path(TMP));
        let added = endpoint(&tmp, Role::FileTarget);
        let content = endpoint(&tmp, Role::Content);
        let (a_old, tmp_old) = (endpoint(&a, Role::Old), endpoint(&tmp, Role::Old));
        let mark = s.mark();
        let vanish = case == "vanished-after-registration";
        if !vanish {
            // AR: the name is gone before routing, by construction.
            std::fs::rename(&tmp, &a).unwrap();
        }
        s.send(create_file(), &[(TMP, added)]);
        s.send(modify_data(), &[(TMP, content)]);
        if !vanish {
            let new = endpoint(&a, Role::FileTarget);
            s.send(remove_any(), &[(A, a_old)]);
            s.send(rename(RenameMode::From), &[(TMP, tmp_old)]);
            s.send(rename(RenameMode::To), &[(A, new)]);
        }
        let (sim, reader) = (&s.sim, &mut s.reader);
        // The own-duty Registered snapshot, the removal after it (VR), and the held post-COMMIT snapshot.
        let (mut own, mut removed, mut covered) = (None, false, None);
        let seen = s.watch.interval(
            |e, p| p.absorbed == 5 && crate::watch::revision15_tests::idle(e),
            &mut |e| match e {
                WatchTrace::Registered { .. } if own.is_none() => {
                    let rows = debt(reader);
                    if owes(&rows) {
                        own = Some(rows);
                        if vanish {
                            std::fs::rename(&tmp, &a).unwrap();
                            let new = endpoint(&a, Role::FileTarget);
                            for (kind, path, e) in [
                                (remove_any(), &a, a_old),
                                (rename(RenameMode::From), &tmp, tmp_old),
                                (rename(RenameMode::To), &a, new),
                            ] {
                                sim.send_endpoints(kind, &[(path.clone(), e)]).unwrap();
                            }
                            removed = true;
                        }
                    }
                }
                WatchTrace::AbsenceCovered { identities } if covered.is_none() => {
                    let tmp_facts = reader
                        .read(|conn| {
                            Ok(conn.query_row(
                                "SELECT count(*) FROM files WHERE path = ?1",
                                [TMP],
                                |r| r.get::<_, i64>(0),
                            )?)
                        })
                        .unwrap()
                        .value;
                    covered = Some((identities.clone(), debt(reader), tmp_facts));
                }
                _ => {}
            },
        );
        let seen = match seen {
            Ok(seen) => seen,
            Err(inconclusive) => {
                report += &format!("{case}: observer inconclusive: {inconclusive:?}\n");
                outcomes.push(format!("{case}: observer inconclusive (interval)"));
                s.close(&report);
                continue;
            }
        };
        let (snap, reads, rows, left) = (
            s.snap(),
            s.reads_since(mark),
            s.native_rows(),
            debt(&mut s.reader),
        );
        let start = if vanish {
            seen.iter().position(|e| {
                matches!(
                    e,
                    WatchTrace::Registered {
                        busy: false,
                        fits: true
                    }
                )
            })
        } else {
            seen.iter().position(is_tmp)
        };
        let route = start.and_then(|start| g1_route(&seen, start));
        let entry = format!(
            "{case}: diagnostic route {route:?}\nown-duty snapshot {own:?}\nremoved after it {removed}\npost-COMMIT snapshot {covered:?}\n{seen:?}\nreads {reads:?}\nrows {rows:?}\ndebt {left:?}\n{}\n",
            snap.dump
        );
        report += &entry;
        let base = s.close(&report);
        // 1. The own-duty witness.
        if own.is_none() {
            outcomes.push(format!(
                "{case}: observer inconclusive: own-duty witness not reached"
            ));
            continue;
        }
        // 2. Correctness of the result.
        assert!(has_symbol(&snap.dump, A, "alphatwo"), "{case}: {report}");
        assert!(file_line(&snap.dump, TMP).is_none(), "{case}: {report}");
        assert!(
            rows.contains(&(A.to_string(), added.id)),
            "{case}: {report}"
        );
        assert!(left.is_empty(), "{case}: {report}");
        // 3. The requirement, then A1's positive evidence: the first mismatch is reported.
        let observed = seen.iter().any(|e| {
            matches!(e, WatchTrace::AbsenceObserved { identity: i, absent: true } if *i == identity)
        });
        let gap = if !recovery_route(&seen).is_empty() {
            Some("recovery_route is not empty")
        } else if !canary_quiet(&snap, &reads) {
            Some("the canary was read")
        } else if verified(&reads, A) != 1 {
            Some("A was not read exactly once through the verified handle")
        } else if !observed {
            Some("no AbsenceObserved { tmp, absent: true }")
        } else if !covered
            .as_ref()
            .is_some_and(|(ids, rows, facts)| ids.contains(&identity) && !owes(rows) && *facts == 0)
        {
            Some("no held post-COMMIT snapshot with the tmp duty covered and its spellings retired")
        } else {
            None
        };
        match gap {
            Some(gap) => outcomes.push(format!("{case}: {gap}")),
            None => std::fs::remove_dir_all(base).unwrap(),
        }
    }
    assert!(outcomes.is_empty(), "G-1: {outcomes:?}\n{report}");
}

/// R3: a same-stat replacement at the same name is a new object: the target is read again and its identity recorded.
/// The batch is a consumer two-path shape (old and target endpoints at one name), not an adapter sequence: the adapter
/// reports a same-name replacement as separate records (see the atomic-save tests).
#[test]
fn revision15_same_name_replacement_rereads_the_target() {
    const A: &str = "alpha-longname.toy";
    let mut s = session("same-name-replacement", &[(A, "def alphaone\n")], never);
    let old = endpoint(&s.path(A), Role::Old);
    replace_same_stat(&s.path(A), "def alphatwo\n");
    let to = endpoint(&s.path(A), Role::FileTarget);
    let mark = s.mark();
    s.send(
        rename(RenameMode::Both),
        &[("alpha-longname.staged-replacement", old), (A, to)],
    );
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
    let mut s = session(
        "native-dir-target",
        &[("dir-longname-old/child.toy", "def childone\n")],
        never,
    );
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
    assert!(
        has_symbol(&snap.dump, "dir-longname-new/child.toy", "childtwo"),
        "{report}"
    );
    assert!(
        file_line(&snap.dump, "dir-longname-old/child.toy").is_none(),
        "{report}"
    );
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
    let report = format!(
        "stale: {stale:?}\ncurrent: {current:?}\n{seen:?}\n{}",
        snap.dump
    );
    s.close(&report);
    assert_ne!(
        stale.id, current.id,
        "fixture: the directory was not replaced: {report}"
    );
    assert!(
        !recovery_route(&seen).is_empty(),
        "an unverified directory modification was dismissed: {report}"
    );
    assert!(has_symbol(&snap.dump, CHILD, "childmore"), "{report}");
}

fn registered(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::Registered {
            busy: false,
            fits: true
        }
    )
}

/// R4: native content debt survives a BUSY registration and a restart, and the restart's covering startup clears it.
/// The session sweeps every 2 s, so the BUSY registration's retry at the periodic deadline lies inside one observer
/// interval; a read lock on A (distinct from the database lock) keeps the content duty uncovered through the session's
/// stop, so the restart meets a real persisted tuple (review 64 B3).
#[test]
fn revision15_native_debt_survives_busy_and_restart() {
    use std::os::windows::fs::OpenOptionsExt;
    const A: &str = "alpha-longname.toy";
    let mut s = session_timed(
        "debt-busy-restart",
        &[(A, "def alphaone\n")],
        Toy,
        registered,
        true,
        Duration::from_secs(2),
    );
    let a = endpoint(&s.path(A), Role::Content);
    let expected = tuple_of(A, &s.sim.registration(), &a);
    rewrite_same_stat(&s.path(A), "def alphatwo\n");
    let read_lock = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(s.path(A))
        .unwrap();
    let lock = Connection::open(s.data.join("graph.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    s.send(modify_data(), &[(A, a)]);
    let busy = inconclusive(
        "the BUSY registration",
        s.watch.interval(
            |e, _| {
                matches!(
                    e,
                    WatchTrace::Registered { busy: true, .. }
                        | WatchTrace::AttemptFailed { busy: true }
                )
            },
            &mut |_| {},
        ),
    );
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    let mut held_debt = None;
    let reader = &mut s.reader;
    let registration = s.watch.interval(|e, _| registered(e), &mut |e| {
        if registered(e) && held_debt.is_none() {
            held_debt = Some(debt(reader));
        }
    });
    let registration = inconclusive("the registration after BUSY", registration);
    let seen = s.quiet(0, "the attempt whose verified read is locked");
    let data = s.data.clone();
    let root = s.handle.clone();
    let report =
        format!("busy {busy:?}\nregistration {registration:?}\ndebt {held_debt:?}\n{seen:?}");
    let base = s.close(&report);
    // After the session's stop and join, before the restart: the uncovered content tuple is persisted.
    let mut reader = Reader::open(&data).unwrap();
    let stopped = persisted(&mut reader);
    drop(reader);
    drop(read_lock);
    let ix = Indexer::new(root, Writer::open(&data).unwrap().unwrap(), Toy);
    let (watch, startup) = Watch::start(ix, Duration::from_secs(60), never, idle);
    let startup = inconclusive("the restart", startup);
    let mut reader = Reader::open(&data).unwrap();
    let (snap, after) = (snapshot(&mut reader), debt(&mut reader));
    drop(reader);
    watch.finish().unwrap();
    let report = format!(
        "{report}\nafter stop {stopped:?}\nrestart {startup:?}\nafter {after:?}\n{}",
        snap.dump
    );
    evidence(&base, &report);
    let held_debt = held_debt.unwrap_or_default();
    assert!(
        held_debt
            .iter()
            .any(|(id, _, roles)| id == &crate::index::path_identity(A)
                && roles & Role::Content as i64 != 0),
        "no persisted content debt after BUSY: {report}"
    );
    assert_eq!(stopped.tuples, vec![expected], "{report}");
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
        tx.register_native(&[(
            "alpha-longname.toy".to_string(),
            registration_of(&root, 1),
            content
        )])
        .unwrap()
    );
    tx.finish().unwrap();
    let mut tx = writer.begin().unwrap();
    tx.clear_work(false, true, &BTreeSet::new(), &BTreeSet::new())
        .unwrap();
    tx.finish().unwrap();
    drop(writer);
    let mut reader = Reader::open(&base.join("data")).unwrap();
    let left = debt(&mut reader);
    drop(reader);
    evidence(&base, &format!("{left:?}\n"));
    assert_eq!(
        left.len(),
        1,
        "a stat walk cleared unverified content debt: {left:?}"
    );
    assert_eq!(
        left[0].2 & Role::Content as i64,
        Role::Content as i64,
        "{left:?}"
    );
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

const OTHER: &str = "other-longname.toy";
const FAILED: &str = r#"[["node_modules","scan_io_error"]]"#;

/// One persisted native tuple: identity, registration volume, root ID, generation, volume, file ID, parent ID, kind
/// and role bits.
type Tuple = (
    String,
    Vec<u8>,
    Vec<u8>,
    i64,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    i64,
    i64,
);

fn tuple_of(rel: &str, registration: &Registration, endpoint: &Endpoint) -> Tuple {
    (
        crate::index::path_identity(rel),
        registration.volume.to_vec(),
        registration.root_id.to_vec(),
        registration.generation as i64,
        endpoint.id.volume.to_vec(),
        endpoint.id.file_id.to_vec(),
        endpoint.parent_id.to_vec(),
        endpoint.kind as i64,
        endpoint.role as i64,
    )
}

/// Commits, in one transaction and as a previous session left them, a native tuple for `rel` and, with `extras`, an
/// OTHER queue row and a failed input. No loss is marked. Returns the tuple the store should hold.
fn seed(
    data: &Path,
    rel: &str,
    registration: Registration,
    endpoint: Endpoint,
    extras: bool,
) -> Tuple {
    let mut writer = Writer::open(data).unwrap().unwrap();
    let mut tx = writer.begin().unwrap();
    assert!(
        tx.register_native(&[(rel.to_string(), registration, endpoint)])
            .unwrap()
    );
    if extras {
        assert!(tx.register_other(&[OTHER]).unwrap());
        tx.set_meta("failed_inputs", FAILED).unwrap();
    }
    tx.finish().unwrap();
    drop(writer);
    tuple_of(rel, &registration, &endpoint)
}

/// The committed state a startup boundary is judged by, read in one snapshot.
#[derive(Debug, Default)]
struct Persisted {
    tuples: Vec<Tuple>,
    recovery: Option<String>,
    failed: Option<String>,
    other: i64,
}

fn persisted(reader: &mut Reader) -> Persisted {
    reader
        .read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT identity, reg_volume, root_id, generation, volume, file_id, parent_id, kind, roles
                 FROM native_debt ORDER BY identity",
            )?;
            let tuples = stmt
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Persisted {
                tuples,
                recovery: meta(conn, "watch_recovery_pending")?,
                failed: meta(conn, "failed_inputs")?,
                other: conn.query_row(
                    "SELECT count(*) FROM queue WHERE path = ?1 AND origins & 2",
                    [OTHER],
                    |row| row.get(0),
                )?,
            })
        })
        .unwrap()
        .value
}

fn loss_or_registered(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::LossMarked { .. } | WatchTrace::Registered { .. }
    )
}

/// A registration, an attempt or a commit: progress the startup barrier must hold back until the mark commits.
fn progressed(seen: &[WatchTrace]) -> bool {
    seen.iter().any(|event| {
        matches!(
            event,
            WatchTrace::Registered { .. }
                | WatchTrace::AttemptStarted { .. }
                | WatchTrace::Written { .. }
        )
    })
}

/// One case of the O-12 startup guard (delta r2): a real tuple persisted under generation 5 before the watcher starts,
/// held at the committed loss mark and at the first registration; with `busy`, the first mark meets a held write lock.
/// Returns the fixture after every assertion passed.
fn startup_case(name: &str, busy: bool) -> PathBuf {
    const A: &str = "alpha-longname.toy";
    let base = temp_fixture(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, ".git/HEAD", "ref: refs/heads/main\n");
    put(&root, A, "def alphaone\n");
    put(&root, OTHER, "def other\n");
    let registration = registration_of(&root, 5);
    let expected = seed(
        &data,
        A,
        registration,
        endpoint(&root.join(A), Role::Content),
        true,
    );
    let mut reader = Reader::open(&data).unwrap();
    let before = persisted(&mut reader);
    let mut report = format!("case {name}\nbefore {before:?}\n");
    evidence(&base, &report);
    assert_eq!(
        before.tuples,
        vec![expected.clone()],
        "fixture: the seeded tuple is not persisted: {report}"
    );
    assert_eq!(before.failed.as_deref(), Some(FAILED), "fixture: {report}");
    assert_eq!(before.other, 1, "fixture: {report}");

    let ix = Indexer::new(
        Root::new(&root).unwrap(),
        Writer::open(&data).unwrap().unwrap(),
        Toy,
    );
    let mut lock = busy.then(|| {
        let lock = Connection::open(data.join("graph.db")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        lock
    });
    let attested: trace::Attested = Arc::new(Mutex::new(Some(registration)));
    // The BUSY retry follows the sweep schedule (`loss_retry_at`): 2 s keeps it inside the observer deadline.
    let sweep = Duration::from_secs(if busy { 2 } else { 60 });
    let watch = Watch::spawn(ix, sweep, loss_or_registered, move |_| {
        trace::attest(attested)
    });
    let deadline = || Instant::now() + Duration::from_secs(20);
    let ready = watch.ready.clone();
    let (mut busy_seen, mut busy_waits, mut at_busy) = (None, None, None);
    if busy {
        let seen = watch.until(
            deadline(),
            |e| matches!(e, WatchTrace::LossMarked { busy: true }),
            &mut |e| {
                if matches!(e, WatchTrace::LossMarked { busy: true }) && at_busy.is_none() {
                    at_busy = Some((persisted(&mut reader), ready.load(Ordering::SeqCst)));
                }
            },
        );
        if seen.is_ok() {
            busy_waits = Some(watch.until(
                deadline(),
                |e| matches!(e, WatchTrace::Waiting { .. }),
                &mut |_| {},
            ));
        }
        busy_seen = Some(seen);
    }
    if let Some(lock) = lock.take() {
        lock.execute_batch("ROLLBACK").unwrap();
        drop(lock);
    }
    let (mut at_mark, mut at_registration) = (None, None);
    let registered = watch.until(
        deadline(),
        |e| matches!(e, WatchTrace::Registered { .. }),
        &mut |e| match e {
            WatchTrace::LossMarked { busy: false } if at_mark.is_none() => {
                at_mark = Some((persisted(&mut reader), ready.load(Ordering::SeqCst)));
            }
            WatchTrace::Registered { .. } if at_registration.is_none() => {
                at_registration = Some(persisted(&mut reader))
            }
            _ => {}
        },
    );
    drop(reader);
    let stopped = watch.finish();
    report += &format!(
        "busy mark {busy_seen:?}\nat busy {at_busy:?}\nwait after busy {busy_waits:?}\nto registration {registered:?}\n\
         at mark {at_mark:?}\nat registration {at_registration:?}\nloop {stopped:?}\n"
    );
    evidence(&base, &report);
    stopped.unwrap();

    let mut before_mark = vec![];
    if busy {
        before_mark.extend(inconclusive("the BUSY loss mark", busy_seen.unwrap()));
        let waits = inconclusive("the wait after the BUSY mark", busy_waits.unwrap());
        let (state, ready) = at_busy.unwrap();
        assert_eq!(
            state.tuples,
            vec![expected.clone()],
            "the debt was not physically present at the BUSY mark: {report}"
        );
        assert!(
            !progressed(&before_mark),
            "progress before the BUSY mark: {report}"
        );
        assert!(!ready, "ready before the BUSY mark: {report}");
        assert!(
            matches!(waits.last(), Some(WatchTrace::Waiting { lost: true, .. })),
            "{report}"
        );
        before_mark.extend(waits);
    }
    let registered = inconclusive("the first registration", registered);
    let mark = registered
        .iter()
        .position(|e| matches!(e, WatchTrace::LossMarked { busy: false }));
    let Some(mark) = mark else {
        panic!("no committed loss mark before the first registration: {report}")
    };
    before_mark.extend(registered[..mark].iter().cloned());
    assert!(
        !progressed(&before_mark),
        "registration, attempt or write before the committed mark: {report}"
    );
    let (state, ready) = at_mark.unwrap();
    assert!(
        state.tuples.is_empty(),
        "a persisted tuple survived the committed mark: {report}"
    );
    assert_eq!(state.recovery.as_deref(), Some("true"), "{report}");
    assert_eq!(state.failed.as_deref(), Some(FAILED), "{report}");
    assert_eq!(state.other, 1, "{report}");
    assert!(!ready, "ready before the committed mark: {report}");
    assert!(
        at_registration.unwrap().tuples.is_empty(),
        "a persisted tuple at the first registration: {report}"
    );
    base
}

/// O-12 (delta r2, guard): the startup loss collapse deletes every persisted native tuple in the transaction that
/// persists full-recovery health, before any registration, attempt or readiness; a BUSY mark holds all three back.
#[test]
fn revision15_session_start_invalidates_persisted_generations() {
    let committed = startup_case("generation-reset", false);
    let busy = startup_case("generation-reset-busy", true);
    std::fs::remove_dir_all(committed).unwrap();
    std::fs::remove_dir_all(busy).unwrap();
}

fn startup_commits(event: &WatchTrace) -> bool {
    matches!(
        event,
        WatchTrace::LossMarked { busy: false } | WatchTrace::Written { .. }
    )
}

/// O-12 generation restart (delta r2, 4.6c): on one database and root across two sessions, a tuple persisted under
/// session 1's generation-1 registration is gone after session 2 marks its loss, and a later S-T record under the
/// repeated generation is verified like any other.
#[test]
fn revision15_repeated_generation_never_makes_persisted_debt_current() {
    const A: &str = "alpha-longname.toy";
    let s = session("generation-repeat", &[(A, "def alphaone\n")], never);
    let registration = s.attested.lock().unwrap().unwrap();
    let ready = s.watch.ready.load(Ordering::SeqCst);
    let (root, data) = (s.root.clone(), s.data.clone());
    let mut phases = vec![format!(
        "phase session-1 reached: ready {ready}, registration {registration:?}\n{:?}",
        s.seen
    )];
    let base = s.close(&phases.join("\n"));
    assert!(ready, "fixture: session 1 never reached ready: {phases:?}");

    let expected = seed(
        &data,
        A,
        registration,
        endpoint(&root.join(A), Role::Content),
        false,
    );
    let mut reader = Reader::open(&data).unwrap();
    let before = persisted(&mut reader);
    phases.push(format!("phase seed reached: {before:?}"));
    evidence(&base, &phases.join("\n"));
    assert_eq!(
        before.tuples,
        vec![expected],
        "fixture: the seeded tuple is not persisted: {phases:?}"
    );
    rewrite_same_stat(&root.join(A), "def alphatwo\n");

    let handle = Root::new(&root).unwrap();
    let ix = Indexer::new(handle.clone(), Writer::open(&data).unwrap().unwrap(), Toy);
    let attested: trace::Attested = Arc::new(Mutex::new(None));
    let (sims, sim) = mpsc::channel();
    let (shared, path) = (attested.clone(), root.clone());
    let watch = Watch::spawn(
        ix,
        Duration::from_secs(60),
        startup_commits,
        move |sender| {
            let sim = SimulatedNative::new(sender.clone(), &path, 1).unwrap();
            *shared.lock().unwrap() = Some(sim.registration());
            trace::attest(shared);
            sims.send(sim).unwrap();
        },
    );
    let sim = sim.recv().unwrap();
    let ready = watch.ready.clone();
    let (mut at_mark, mut writes) = (None, vec![]);
    let startup = watch.until(
        Instant::now() + Duration::from_secs(20),
        idle,
        &mut |e| match e {
            WatchTrace::LossMarked { busy: false } if at_mark.is_none() => {
                at_mark = Some(persisted(&mut reader))
            }
            WatchTrace::Written { .. } => writes.push((e.clone(), ready.load(Ordering::SeqCst))),
            _ => {}
        },
    );
    let repeated = *attested.lock().unwrap();
    let mut s = Session {
        base,
        root,
        handle,
        data,
        watch,
        sim,
        reader,
        attested,
        seen: vec![],
    };
    let snap = s.snap();
    phases.push(format!(
        "phase restart reached: registration {repeated:?}\nat mark {at_mark:?}\nwrites (ready at each) {writes:?}\n\
         ready {}\nalphatwo {}\n{startup:?}",
        s.watch.ready.load(Ordering::SeqCst),
        has_symbol(&snap.dump, A, "alphatwo")
    ));
    evidence(&s.base, &phases.join("\n"));
    let startup = inconclusive("the restart", startup);
    assert_eq!(
        repeated,
        Some(registration),
        "fixture: session 2 does not repeat the registration: {phases:?}"
    );
    let at_mark = at_mark.unwrap();
    assert!(
        at_mark.tuples.is_empty(),
        "a persisted tuple survived the restart's mark: {phases:?}"
    );
    assert_eq!(at_mark.recovery.as_deref(), Some("true"), "{phases:?}");
    assert!(
        startup.iter().any(|e| matches!(
            e,
            WatchTrace::AttemptStarted {
                force_hash: true,
                ..
            }
        )),
        "{phases:?}"
    );
    assert!(
        has_symbol(&snap.dump, A, "alphatwo"),
        "the startup hash missed the same-stat rewrite: {phases:?}"
    );
    assert!(
        writes.iter().any(|(e, ready)| matches!(
            e,
            WatchTrace::Written {
                recovery: Some(false),
                ..
            }
        ) && !ready),
        "ready before the covering attempt committed: {phases:?}"
    );
    assert!(
        s.watch.ready.load(Ordering::SeqCst),
        "session 2 never reached ready: {phases:?}"
    );

    let a = endpoint(&s.path(A), Role::Content);
    let mark = s.mark();
    rewrite_same_stat(&s.path(A), "def alphanew\n");
    s.send(modify_data(), &[(A, a)]);
    let seen = s.quiet(1, "the record under the repeated generation");
    let (snap, reads) = (s.snap(), s.reads_since(mark));
    phases.push(format!("phase record reached: {seen:?}\nreads {reads:?}"));
    let report = phases.join("\n");
    let base = s.close(&report);
    assert_eq!(verified(&reads, A), 1, "{report}");
    assert!(has_symbol(&snap.dump, A, "alphanew"), "{report}");
    std::fs::remove_dir_all(base).unwrap();
}

/// A1 N14(c), persisted tuple after restart (review 82, Claude B4), on the repeated-generation construction: session 1
/// leaves an uncovered Content tuple for G under its generation-1 registration; G is then deleted, and session 2 on the
/// same database and root repeats that registration exactly (generation 1), so E3 alone cannot reject the tuple. Layer
/// (a): the restart's committed loss mark deletes the persisted tuple before any registration or attempt. Layer (b): no
/// `AbsenceObserving` for G anywhere in the restart. G has no facts afterwards.
#[test]
fn a1_n14_persisted_tuple_after_restart_is_collapsed_not_observed() {
    const G: &str = "gone-longname.toy";
    let s = session("a1-n14-restart", &[(G, "def goneone\n")], never);
    let registration = s.attested.lock().unwrap().unwrap();
    let ready = s.watch.ready.load(Ordering::SeqCst);
    let (root, data) = (s.root.clone(), s.data.clone());
    let mut phases = vec![format!(
        "phase session-1 reached: ready {ready}, registration {registration:?}\n{:?}",
        s.seen
    )];
    let base = s.close(&phases.join("\n"));
    assert!(ready, "fixture: session 1 never reached ready: {phases:?}");
    let expected = seed(
        &data,
        G,
        registration,
        endpoint(&root.join(G), Role::Content),
        false,
    );
    std::fs::remove_file(root.join(G)).unwrap();
    let mut reader = Reader::open(&data).unwrap();
    let before = persisted(&mut reader);
    phases.push(format!("phase seed reached (G deleted): {before:?}"));
    evidence(&base, &phases.join("\n"));
    assert_eq!(
        before.tuples,
        vec![expected],
        "fixture: the seeded tuple is not persisted: {phases:?}"
    );

    let handle = Root::new(&root).unwrap();
    let ix = Indexer::new(handle.clone(), Writer::open(&data).unwrap().unwrap(), Toy);
    let attested: trace::Attested = Arc::new(Mutex::new(None));
    let (sims, sim) = mpsc::channel();
    let (shared, path) = (attested.clone(), root.clone());
    let watch = Watch::spawn(
        ix,
        Duration::from_secs(60),
        startup_commits,
        move |sender| {
            let sim = SimulatedNative::new(sender.clone(), &path, 1).unwrap();
            *shared.lock().unwrap() = Some(sim.registration());
            trace::attest(shared);
            sims.send(sim).unwrap();
        },
    );
    let sim = sim.recv().unwrap();
    let mut at_mark = None;
    let startup = watch.until(Instant::now() + Duration::from_secs(20), idle, &mut |e| {
        if matches!(e, WatchTrace::LossMarked { busy: false }) && at_mark.is_none() {
            at_mark = Some(persisted(&mut reader));
        }
    });
    let repeated = *attested.lock().unwrap();
    let mut s = Session {
        base,
        root,
        handle,
        data,
        watch,
        sim,
        reader,
        attested,
        seen: vec![],
    };
    let snap = s.snap();
    phases.push(format!(
        "phase restart reached: registration {repeated:?}\nat mark {at_mark:?}\n{startup:?}\n{}",
        snap.dump
    ));
    let report = phases.join("\n");
    let base = s.close(&report);
    let startup = inconclusive("the restart", startup);
    assert_eq!(
        repeated,
        Some(registration),
        "fixture: session 2 does not repeat the registration: {report}"
    );
    let at_mark = at_mark
        .unwrap_or_else(|| panic!("observer inconclusive: no committed loss mark: {report}"));
    assert!(
        at_mark.tuples.is_empty(),
        "(a) a persisted tuple survived the restart's mark: {report}"
    );
    assert_eq!(at_mark.recovery.as_deref(), Some("true"), "(a) {report}");
    let identity = crate::index::path_identity(G);
    assert!(
        !startup
            .iter()
            .any(|e| matches!(e, WatchTrace::AbsenceObserving { identity: x } if *x == identity)),
        "(b) AbsenceObserving for the persisted identity: {report}"
    );
    assert!(file_line(&snap.dump, G).is_none(), "G has facts: {report}");
    std::fs::remove_dir_all(base).unwrap();
}

/// R5: a native old endpoint transfers stat health together with its named WATCH debt, in one commit, and registers no
/// native tuple (review 66 F5a, amendment :185-187).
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
        |e, p| {
            matches!(e, WatchTrace::StatTransfer { busy: false }) || (p.absorbed == 1 && idle(e))
        },
        &mut |_| {
            held = Some((snapshot(reader).stat, debt(reader), watch_rows(reader, A)));
        },
    );
    let report = format!("{transfer:?}\nheld {held:?}");
    s.close(&report);
    let (stat, rows, watch) = held.expect("no committed stat transfer");
    assert_eq!(stat.as_deref(), Some("true"), "{report}");
    assert_eq!(watch, 1, "{report}");
    assert!(
        !rows
            .iter()
            .any(|(id, _, _)| id == &crate::index::path_identity(A)),
        "{report}"
    );
}

/// L-B2 (review 65): a native old HEAD record under a short-shaped first component takes the HEAD branch only when that
/// component resolves to the checked `.git` of the root with the record's parent ID; another directory is ordinary old
/// work, and an alias that resolves to nothing is deferred full recovery that neither observes HEAD nor advances the
/// failed-HEAD retry (amendment :92-101). A failed HEAD read is pending before each record, as in the removal twin.
#[test]
fn revision15_native_old_head_under_an_aliased_parent() {
    use super::revision15_tests::{fail_head, head_observations};
    use crate::test_fixtures::short_name;
    // The HEAD branch, not the periodic retry, observed HEAD: the batch's first attempt is a HEAD retry that neither
    // sweeps nor recovers (a periodic attempt sweeps), no wait before it was a periodic one, no HEAD observation came
    // before it, and the whole interval is bounded by 20 s, inside the session's 60 s periodic deadline.
    fn head_branch(seen: &[WatchTrace]) -> bool {
        let Some(start) = seen
            .iter()
            .position(|e| matches!(e, WatchTrace::AttemptStarted { .. }))
        else {
            return false;
        };
        matches!(
            seen[start],
            WatchTrace::AttemptStarted {
                recovery: false,
                retry_head: true,
                sweep: false,
                ..
            }
        ) && !seen[..start].iter().any(|e| {
            matches!(
                e,
                WatchTrace::HeadObserved { .. }
                    | WatchTrace::Waiting {
                        wake: trace::Wake::Periodic,
                        ..
                    }
            )
        })
    }
    let mut report = String::new();
    let mut failures = vec![];
    let mut unproved = vec![];
    // The literal `.git/HEAD` control's HEAD-observation delta, which the alias case must equal.
    let mut literal = None;
    for case in ["literal-git", "alias-git", "alias-other", "unresolvable"] {
        let mut s = session(&format!("aliased-head-{case}"), &[], never);
        let git_alias = short_name(&s.path(".git"));
        if git_alias.eq_ignore_ascii_case(".git") {
            panic!("fixture precondition: {case}: .git has no 8.3 alias");
        }
        let (rel, head) = match case {
            "alias-other" => {
                put(&s.root, "gitother-longname/HEAD", "original\n");
                let dir = s.path("gitother-longname");
                if std::panic::catch_unwind(|| set_short_name(&dir, "GITOTH~1")).is_err() {
                    panic!("fixture precondition: {case}: the alias GITOTH~1 could not be set");
                }
                (
                    "GITOTH~1/HEAD".to_string(),
                    endpoint(&s.path("gitother-longname/HEAD"), Role::Old),
                )
            }
            "alias-git" => (
                format!("{git_alias}/HEAD"),
                endpoint(&s.path(".git/HEAD"), Role::Old),
            ),
            "literal-git" => (
                ".git/HEAD".to_string(),
                endpoint(&s.path(".git/HEAD"), Role::Old),
            ),
            _ => {
                if s.root.join("GITZZZ~9").exists() {
                    panic!("fixture precondition: {case}: GITZZZ~9 resolves");
                }
                (
                    "GITZZZ~9/HEAD".to_string(),
                    endpoint(&s.path(".git/HEAD"), Role::Old),
                )
            }
        };
        let lock = fail_head(&s.watch, &s.handle, &mut s.reader);
        drop(lock);
        match case {
            "alias-other" => std::fs::remove_file(s.path("gitother-longname/HEAD")).unwrap(),
            "alias-git" | "literal-git" => std::fs::remove_file(s.path(".git/HEAD")).unwrap(),
            _ => {}
        }
        let before = head_observations(&s.watch);
        s.send(remove_any(), &[(rel.as_str(), head)]);
        let seen = if case == "unresolvable" {
            inconclusive(
                "the unresolvable HEAD record",
                s.watch.interval(
                    |e, p| {
                        p.absorbed == 1
                            && matches!(
                                e,
                                WatchTrace::Written { .. } | WatchTrace::AttemptFailed { .. }
                            )
                    },
                    &mut |_| {},
                ),
            )
        } else {
            s.quiet(1, "the aliased HEAD record")
        };
        let after = head_observations(&s.watch);
        let owed = s.snap().completion.rehash_owed;
        let traced = seen
            .iter()
            .filter(|e| matches!(e, WatchTrace::HeadObserved { .. }))
            .count();
        report += &format!(
            "{case}: {rel} HEAD observations {before} -> {after}, traced {traced}, owed {owed:?}\n{seen:?}\n"
        );
        let base = s.close(&report);
        let failed_kept = owed == Some(crate::store::RehashOwed::Unavailable);
        let ok = match case {
            "literal-git" => {
                if traced == 0 || !head_branch(&seen) {
                    unproved.push(format!(
                        "{case}: the literal control did not take the HEAD branch"
                    ));
                }
                literal = Some(after - before);
                true
            }
            "alias-git" => {
                if traced > 0 && !head_branch(&seen) {
                    unproved.push(format!(
                        "{case}: HEAD was observed, but not by the record's HEAD-branch attempt"
                    ));
                }
                traced > 0 && literal == Some(after - before)
            }
            "alias-other" => {
                seen.iter()
                    .any(|e| matches!(e, WatchTrace::StatTransfer { busy: false }))
                    && traced == 0
                    && after == before
                    && recovery_route(&seen).is_empty()
                    && failed_kept
            }
            _ => {
                !recovery_route(&seen).is_empty()
                    && traced == 0
                    && after == before
                    && !seen.iter().any(|e| {
                        matches!(
                            e,
                            WatchTrace::AttemptStarted {
                                retry_head: true,
                                ..
                            }
                        )
                    })
                    && failed_kept
            }
        };
        if ok {
            std::fs::remove_dir_all(base).unwrap();
        } else {
            failures.push(case);
        }
    }
    if !unproved.is_empty() {
        panic!("observer inconclusive: {unproved:?}\n{report}");
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}

/// The committed WATCH queue rows of `rel`'s identity.
pub(crate) fn watch_rows(reader: &mut Reader, rel: &str) -> i64 {
    reader
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT count(*) FROM queue WHERE identity = ?1 AND origins & 1",
                [crate::index::path_identity(rel)],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value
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
        let observed = s
            .watch
            .counters
            .control
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == "HEAD")
            .count();
        s.send(remove_any(), &[(".git/HEAD", head)]);
        let seen = s.quiet(1, "the HEAD record");
        let after = s
            .watch
            .counters
            .control
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == "HEAD")
            .count();
        let head_reads = seen
            .iter()
            .filter(|e| matches!(e, WatchTrace::HeadObserved { .. }))
            .count();
        report += &format!(
            "{case}: HEAD observations {observed} -> {after}, traced {head_reads}\n{seen:?}\n"
        );
        let base = s.close(&report);
        let ok = if case == "git-parent" {
            head_reads > 0
        } else {
            head_reads == 0 && after == observed
        };
        if ok {
            std::fs::remove_dir_all(base).unwrap();
        } else {
            failures.push(case);
        }
    }
    assert!(failures.is_empty(), "{failures:?}\n{report}");
}
