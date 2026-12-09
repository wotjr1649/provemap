# Store admission amendment — proposed revision 14

Status: **proposal, not approved**. The owner selected preparation and independent review of this direction on
2026-12-09. That selection does not approve these exact clauses or authorize their implementation. Revision 13
remains binding until the owner approves this proposal commit, the records below are applied and independently
reviewed. All other queue work continues under its existing approval.

## Intent and evidence

Protect an existing store's persistent data before deciding compatibility, while allowing SQLite's own temporary
coordination files. Replace revision 13's strict pre-meta Reader no-write promise only in the matching-label,
existing-regular-main-database case described below. Also strengthen the missing-label artifact guard and the
orphan-WAL/journal refusal rules below. Continue to refuse old or unverifiable provenance before any SQLite open.
Preserve the schema-3 directory split and every existing queue, precision, equality, latency,
confinement and strict `< 256 MiB` A4 criterion and its Windows-CI venue.

Independent source review and retained negative controls found that a read-only SQLite connection can create WAL
sidecars or reconstruct a crashed SHM file before returning `NotInitialized` or rejecting readable foreign metadata.
SQLite documents [read-only WAL operation](https://sqlite.org/wal.html#read_only_databases),
[SHM's temporary coordination role](https://sqlite.org/tempfiles.html#shared_memory_files), and
[checkpoint-on-close configuration](https://sqlite.org/c3ref/c_dbconfig_defensive.html#sqlitedbconfignockptonclose).
The WAL itself can contain committed persistent data; it is not interchangeable with SHM.

The audit uses the existing locked `libsqlite3-sys 0.40.0` bundled SQLite 3.54.1 and rusqlite 0.43.0. Its Windows
VFS opens SHM with `OPEN_ALWAYS`, may rebuild it on first attachment, and shares mappings within a process.
`readonly_shm=1` does not provide a connection-local guarantee and can leave a later writer with a readonly mapping.
`immutable=1` ignores normal locking and applicable WAL state; observing absence before and after cannot close an
intervening writer race. EXCLUSIVE is incompatible with the general concurrent-reader case. None is the default
admission workaround. Reuse the existing filesystem guards, writer lease, ordinary SQLite read transaction,
rusqlite's checked `DbConfig` interface and the normal O-5 recovery protocol; add no dependency or custom VFS.

## Exact intended record amendments

- **intent.md:** Append this amendment: compatibility admission protects existing main-DB/WAL contents and the
  immutable label. After matching provenance and a regular existing main DB are confirmed, SQLite may manage
  coordination sidecars during a read-only admission query. This narrowly replaces the revision-13 pre-meta
  no-write promise. Include the stronger journal-inclusive legacy and orphan-layout preservation guards below;
  other work and formal gates are unchanged.
- **spec.md:** Adopt the complete admission boundary, outcomes and assertions below as revision 14. Leave every
  other revision-13 resource, origin, recovery, freshness and visibility clause unchanged.
- **plan.md:** Implement the guarded read-only admission and exact snapshot metadata classification, keep the old
  failures as changed-requirement evidence, add the preservation/coordination tests below, independently review the
  exact source and run the existing full Windows/corpus/CI checks. Do not substitute filtered focused tests for a
  full gate. No oracle, held-out or formal timing execution is added.
- **architecture.md section 14 and watch-queue-contract.md:** Apply the boundary below to the admission table,
  surrounding rules and proof list: update the pristine/missing-label guard from four artifacts to five by including
  `graph.db-journal`, add the explicit orphan-layout refusals and admitted reset exception, and replace the
  matching-label existing-main preservation wording. Link this complete amendment. Keep the original approval/history distinguishable
  from this revision's exact approval. Apply all five owning records together after approval, then independently
  review their consistency before implementing the changed boundary.

## Admission boundary

1. Before SQLite is opened, keep revision 13's bounded exact `store-format` label check and typed filesystem checks
   for `graph.db`, `graph.db-wal`, `graph.db-shm` and `graph.db.reset`, and include `graph.db-journal` in the same
   artifact guard. Missing-label legacy artifacts (including a rollback journal alone), a malformed,
   oversized or different label, an unexpected artifact type, or inaccessible/indeterminate provenance still refuse
   before SQLite. Preserve their existing names and bytes; create no label or sidecar. Unrelated files are untouched.
2. If the main DB is absent, a Reader still creates no DB or sidecar and, except for the unverifiable layouts below,
   reports the existing not-initialized or reset-in-progress outcome. Writer creation/resumption requires the confirmed-pristine or matching-labelled
   interrupted-initialization/reset state and its writer lease, with these explicit preservation guards:
   - A missing or zero-byte main DB with an existing rollback-journal artifact is unverifiable: refuse before any
     SQLite open/create, preserve all artifacts and do not create a missing main or label, even with a reset marker.
   - A zero-byte main DB with any existing WAL artifact is unverifiable: both Reader and Writer refuse before
     SQLite, preserve all artifacts and do not initialize/reset, even with a reset marker. SQLite's first query can
     delete that WAL independently of read-only and checkpoint-on-close settings, so a later comparison is insufficient.
   - A missing main DB plus an existing WAL and no reset marker is likewise unverifiable; never create a zero-byte
     main beside it. A Writer may resume the existing O-5 reset only with matching valid label, an existing reset
     marker, confirmed absent main and absent rollback journal. That explicitly admitted reset may remove its stale
     WAL/SHM under the lease; it is distinct from a pre-admission Reader probe and adds no new reset authority.
   - A matching-label zero-byte main without WAL/journal, or absent main without WAL/journal/reset, retains the
     interrupted-init path. SHM alone contains no persistent state. A missing-label sidecar/journal-only layout
     remains incompatible under paragraph 1.
   These confirmed unverifiable layouts return `StoreError::Incompatible`, never `Corrupt` or another result that
   authorizes an automatic reset. Inaccessible/indeterminate probing still returns its applicable I/O outcome.
   This adds no permission to manufacture a main after an inspection error.
3. Only a confirmed matching label with an existing regular main DB permits an admission connection. Open the main
   DB read-only with no main-file-create flag. Before any schema/metadata query, set and check the existing
   `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` option. During this admission phase the application performs no write,
   truncation, deletion, initialization, migration, reset, checkpoint, journal-mode change or WAL-frame append to
   the existing main DB or existing WAL, and never changes the label or reset marker.
4. In that phase only, ordinary SQLite may create its needed `-wal`/`-shm` sidecars when absent, and initialize,
   resize, map, update read marks in, rebuild or remove SHM according to its normal locking/lifecycle protocol.
   Creation of an absent WAL does not authorize changing or removing a WAL that already held data. No new
   application sidecar cleanup is introduced. An admission query may therefore leave new coordination files even
   when its result is incompatible, not initialized, BUSY or I/O. This is the explicit exception to revision 13;
   existing persistent main/WAL contents, provenance and unrelated files remain protected.
5. Run all metadata classification in one SQLite read transaction. Require an unambiguous component record with
   exact compiled key/value bytes, independently of declared key/value collations. A matching record cannot hide
   another conflicting record selected by the table's component-key equality. Readable foreign, missing or
   ambiguous component metadata is typed incompatibility before initialization/reset, including with a reset marker.
   A genuinely empty/pre-meta schema yields `NotInitialized` for Reader and permits the existing Writer init path.
   No two-snapshot mixture is treated as a third incompatible state during concurrent initialization.
6. Writer holds its normal lease. For an existing main DB it first uses the guarded read-only metadata admission,
   then explicitly checks probe close/cleanup before the admitted normal RW/init/reset path. Cleanup failure takes
   precedence over a corruption result and cannot authorize reset. Reopen an admitted existing DB without CREATE;
   if it disappeared, return unavailable. Only confirmed initialization or the explicitly admitted O-5 reset
   replacement can create a main DB. Confirmed pristine creation needs no
   unnecessary probe. A Reader may use its one admitted connection; after successful normal admission, restore its
   normal checkpoint-on-close setting as the last fallible setup before returning it. Refused or pre-meta connections retain the protective
   setting through close. Check configuration/transaction cleanup errors and return them without assuming admission.
7. Matching-labelled typed startup corruption retains the existing O-5 rebuild/new-epoch and held-reader protocol.
   Runtime corruption stops the writer. BUSY, permission, transient I/O or a read-only rollback-required outcome
   does not authorize reset or RW hot-journal recovery. A reset marker never overrides readable conflicting metadata.
   The sidecar exception in paragraph 4 is the only preservation exception for such admission failures.
8. Preserve normal Reader/Writer locking, ready/read/min/fresh semantics, post-admission checkpoint policy and the
   A4 workload. For the existing fresh A4 fixture retain one actual writer main open plus four reader main opens;
   an extra read-only preflight for reopening an existing writer is distinct from that workload. Do not modify the
   observer's expected counts or any acceptance assertion to accommodate an implementation defect.

The persistent-content rule constrains writes performed by admission itself. A separately admitted concurrent
writer may commit/checkpoint under its existing protocol; quiescent byte-preservation fixtures do not pretend such
independent writes are admission effects. Admission classification uses SQLite's coherent read snapshot instead of
an immutable unlocked view. The label remains format provenance, not authentication against a cache-rewriting actor.

## Verification and unchanged limits

- Retain the two strict-no-write S1 failures and their exact old source/artifacts as evidence of the superseded
  requirement. Only after exact revision approval may their assertions change for matching-labelled existing DBs:
  assert main-DB/WAL/label/reset and unrelated-file preservation, no init/reset, correct typed outcome, and explicitly
  permit the paragraph-4 sidecar effects. Do not describe that policy change as a previously passing strict test.
- Test closed WAL-mode foreign metadata without sidecars, existing populated WAL with no SHM, and paired crashed
  pre-meta WAL/SHM. Verify actual applicable WAL metadata rather than only main-file bytes. Include foreign metadata
  plus reset; both Reader and Writer must refuse without changing persistent contents or consuming the marker.
- Put matching components in the checkpointed main and conflicting components only in committed WAL frames; a
  main-only/immutable metadata check must fail this negative control. Include zero-byte main plus populated WAL
  with/without reset and main-absent WAL without reset; assert no SQLite open, original names/bytes and no new main.
  Separately assert the existing admitted missing-main reset continuation. Include journal-only legacy and
  matching-labelled zero/missing-main rollback journals, marker/no-marker: no new main/label, no journal deletion.
  Preserve the matching-labelled empty-main/no-WAL/no-journal initialization success.
- Exercise valid reader/writer coexistence in both opening orders and current corruption with held readers. No
  retained readonly SHM mapping may disable a subsequent writer. Preserve the original ordinary A4 stress and
  physical observer assertions; the exact source needs current required Windows CI.
- Keep exact-value, key-collation and duplicate-component negatives (including NOCASE and RTRIM), initialization
  interleaving, SQLite BUSY, unavailable files and current typed corruption outcomes. A hot rollback journal must
  not be recovered by an RW preflight before compatibility is known. Main-absent Readers and any refusal reached
  by the pre-SQLite guards in paragraphs 1-2 keep strict no-create/byte-preservation assertions. The paragraph-4
  coordination exception still applies to refusals after guarded admission begins. Separately verify the admitted
  Writer initialization and matching-labelled interrupted-reset exceptions from paragraph 2.
- Verify failure close cannot checkpoint, truncate or delete existing persistent WAL data. Restore ordinary
  checkpoint behavior only after successful admission. Record any extra existing-writer open and startup work as
  implementation cost; no latency, all-workload WAL cap or universal resource/leak result follows from these tests.
- Run the existing full administrator Windows suite and confinement command on frozen reviewed source, A1 fixed
  development cohorts, A2/mutation and required current-head Windows CI. Keep failures/inputs. Existing dependencies,
  thresholds, pins, seeds, concurrency counts, CI venue, schema-2 isolation, queue caps and other development stay.

The alternative is a separately designed and audited no-create/no-SHM-write VFS boundary. It preserves revision
13's literal promise but adds native lifetime/locking/ABI work. The selected minimal revision instead uses SQLite's
existing protocol with the narrow coordination exception; no VFS, global SQLite override or host setting is added.
