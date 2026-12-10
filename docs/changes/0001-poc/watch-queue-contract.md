# Watcher queue stability — approved revision 13, admission revision 14, identity revision 15

Status: **owner-approved contract**, 2026-12-09, exact proposal
`53b76480acd72297fd12eb536143e101ddde95bb` (owner quote and selection context in status.md). Implementation awaits
independent post-approval review of the applied records. Engine baseline `edecc6c`; follows the owner's selected
A1-verdict-then-queue order. This queue-only amendment proceeds without settling every O-8/O-10
settings range. It introduces no setting loader, repository configuration, dependency or host change. The existing
combined proposal remains background; the concrete queue clauses below supersede its less precise queue wording
under the owner approval and independent post-approval review.

The owner approved exact admission revision-14 proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae` on 2026-12-09
(status.md). The complete [admission amendment](watch-store-admission-revision14.md) is normative and supersedes
only this contract's admission guard/table/preservation/proof clauses as identified there. Other revision-13
clauses remain in force. Independent review of the applied revision-14 records precedes its implementation.

The owner approved exact path identity revision-15 proposal `3b06cc3d34d9d444ba102e5b02307a097422cc19` on 2026-12-10 (status.md).
The complete [identity amendment](watch-path-identity-revision15.md) is normative and supersedes this contract's
schema component 3 (now 4, with a separate cache directory and label; explicit schema-2/3 directories are refused
before SQLite), the producer/role and stat-health clauses it names, and adds its native metadata bound and proof.
Amendment A1 ([watch-path-identity-revision15-a1.md](watch-path-identity-revision15-a1.md)) adds verified-absence
coverage of an eligible duty's own name and its scan bound; transactional completion still removes only work covered by
that attempt.
Other revision-13/14 clauses remain in force. Independent review of the applied revision-15 records precedes code.

## Exact intended amendments

**intent.md:** After the bounded A1 verdict repair, bound watcher-owned event/path debt and recover event loss
conservatively. Incremental facts must still equal an independent full rebuild. Other development and report-only
preliminary measurements continue; formal gates and their venues remain unchanged.

**spec.md:** Add the resource, origin, recovery and visibility rules below to the existing O-5/A2/A4/A10 contract.
These are new queue criteria, not weaker precision, latency, consistency or WAL gates. They bound watcher-owned
payload/debt, not whole-process memory or graph-proportional indexing work.

**plan.md:** Implement the state/budget primitives and failing regressions first, then origin-aware store/indexer
paths, bounded ingress and recovery integration, then all readers and verification. Keep one queue outcome per PR;
publish only after required dependencies have landed and the main diff is scoped. Preserve existing A1/A2/mutation,
Windows confinement and strict A4 assertions. No oracle, held-out run or formal timing is added by this amendment.

**architecture.md §§4/5/8/10/13:** Adopt the interfaces and observable rules below. Store compatibility becomes schema
component **3**, selecting a separate engine-id directory and initial full build; do not migrate, reset or delete a
schema-2 directory. For explicit paths, add a small immutable `store-format` label outside SQLite. Its exact bytes
are `provemap-store-format-v1\n` followed by the compiled `components_text()` bytes, bounded to 4 KiB. Before first
DB initialization, the writer publishes a completed label without replacing an existing one, under its lease.
Readers never write the label. Store admission follows this state matrix, before initialization/reset/readiness:

| Observed state | Required outcome |
|---|---|
| Confirmed missing label and confirmed absence of all five artifacts `graph.db`, `graph.db-wal`, `graph.db-shm`, `graph.db.reset`, `graph.db-journal` | Writer may publish its label, then initialize under the lease. Reader reports not initialized and creates nothing. Preserve unrelated files, as the existing raw-directory API does. |
| Missing label with any of those artifacts, including zero-byte main DB, sidecars/reset without main DB, or an entry of unexpected type | Typed incompatibility; preserve every existing artifact and do not resume reset or create a label. |
| Label malformed, oversized or for another compiled format | Typed incompatibility, even if a reset marker exists or no DB exists; preserve files. |
| Valid matching label, missing or zero-byte main DB with any rollback-journal artifact; or zero-byte main with any WAL artifact | `StoreError::Incompatible` before SQLite, even with a reset marker; preserve all names/bytes, no main/label creation, init or reset. |
| Valid matching label, absent main with WAL and no reset marker | `StoreError::Incompatible` before SQLite; preserve every artifact and create no main DB. |
| Valid matching label, absent main, existing reset marker and absent rollback journal | Reader reports reset in progress without creating files. Writer may resume the existing admitted O-5 reset under its lease, including stale WAL/SHM removal and replacement main creation. |
| Valid matching label, readable matching component metadata | Guarded read-only admission in one snapshot, then normal writer/read protocols under revision 14. |
| Valid matching label, readable conflicting, missing or ambiguous component metadata in an existing meta table | Typed incompatibility before initialization/reset; an existing reset marker cannot override it. Preserve existing persistent DB/WAL contents, label and marker; only the revision-14 coordination exception applies after guarded admission begins. |
| Valid matching label, consistent empty/pre-meta main without a forbidden orphan layout, or absent main without WAL/journal/reset | Writer resumes admitted initialization under the lease. Reader reports not initialized, creates no missing main, and only for an existing regular main may SQLite manage sidecars under revision 14. |
| Valid matching label, typed SQLite header/schema corruption at startup | Preserve O-5 rebuild/new epoch under the lease, including held readers. Runtime corruption still stops the writer. |
| Presence/label probing is inaccessible or indeterminate, or SQLite reports BUSY, permission or transient I/O rather than corruption | Return the applicable unavailable/I/O/BUSY outcome; never authorize initialization/reset from inability to inspect. Pre-SQLite refusals preserve all artifacts. After guarded admission begins, only revision 14's coordination exception applies; existing DB/WAL contents, label and marker remain protected. |

Thus old sidecars/reset/journal state without a main DB is never classified as a pristine store. Interrupted label
publication without DB artifacts does not authorize overriding an invalid final label. Damage to both provenance
and DB fails closed. The label is cache-format provenance, not authentication against an actor who can rewrite the
owner's cache. It contains no root path or settings. Do not treat missing new health in an old store as false. O-8's extractor/resolver
identity and O-10's graph-setting identity remain separate work.

Revision 14's full admission boundary and verification clauses govern the table above. The only no-write exception
is ordinary SQLite WAL/SHM coordination after a matching label and existing regular main pass the pre-SQLite
guards. A read-only main connection has no main-file-create flag and checked `NO_CKPT_ON_CLOSE` before metadata;
refused/pre-meta close cannot checkpoint existing persistent data. Classify exact, unambiguous component bytes in
one SQLite read transaction. Writer checks probe close/cleanup before RW/reset and reopens an admitted existing
main without CREATE; cleanup failure cannot authorize corruption reset. Admitted Reader restores normal close
behavior as its last fallible setup. No immutable, EXCLUSIVE or readonly-SHM workaround replaces normal locking.
Keep missing/invalid provenance strictly unchanged before SQLite. The admitted missing-main reset row is an
explicit post-admission O-5 continuation, not an exception allowing an unverified probe to delete persistent data.

## Ownership and budgets

| Resource | Approved default and exact coverage |
|---|---|
| Ingress | 256 retained compact batches, at most 16 paths and 16 KiB backing encoded path payload per batch; at most 4 MiB retained payload. Count reservation before copying, producer-held batches, queue slots and the consumer handoff together; dequeue alone does not release a reservation. |
| Consumer | 4,096 owned path entries and 4 MiB encoded path payload combined across pending, deferred, active and temporary copies; transfers do not create an uncharged second copy. |
| Durable watcher debt | At most 4,096 watch-tagged rows and 4 MiB UTF-8 normalized relative path payload, including rows tagged both watch and other, checked transactionally. This is a separate disk-debt bound with the same defaults, not an extra unbounded in-memory load. |
| Native metadata (revision 15) | At most 64 bytes per endpoint and 64 bytes per retained batch, at most 272 KiB at the ingress limits; charged with tuples, normalization, folds and concurrent copies against consumer ownership before allocation. Durable: one fixed tuple per watch-tagged row, removed with that origin. Path budgets above are unchanged. |

Payload storage must shed spare capacity before retention; count entries as well as bytes. Charge the retained
representation's backing encoded bytes (including WTF-8 where applicable), never an estimated Windows UTF-16
length. Reserve consumer capacity before normalization or copying; all owned path scratch/copies count. On consumer
exhaustion, reject the whole batch, set the loss obligation and release/subsume pending/deferred watcher-only
memory into recovery. Preserve other-origin work and failures. Recovery requires no allocation of the discarded
individual path set, so a full consumer budget cannot prevent progress. Keep ingress reservations until each
handoff transfers into charged consumer storage or is dropped; release reservations on errors/disconnection too.
Fixed objects, allocator rounding, the OS/Notify backend's incoming allocation, root/registration state,
classification-rule text caches, graph facts, full-walk work and failed-input diagnostics are outside these payload
limits; path-bearing transient classification buffers still count. Make no whole-process peak claim from these numbers.
No batch is partly admitted: an oversized multi-path event, including a rename, becomes one loss obligation.
Use the existing standard library bounded transport with nonblocking producer admission; no new dependency.

## Work origins and store interfaces

- Persist two origin bits for each queue path: `watch` and `other`. A path can carry both. Only direct accepted
  watcher paths enter as watch work; direct library callers, synthetic HEAD work, full-walk work and dependency/
  hard-link expansion enter as other work only for an independent non-watch scheduling reason. Carry origin through
  every registration, including promoted ordinary stat sweeps: an unchanged file scheduled solely because its watch
  seed is queued remains watch-only. Add other only for independent new/stat-changed input, committed failure,
  actual graph-derived expansion or an explicit forced all-tree hash. Merely traversing a directory or retrying a
  watch seed is not an independent reason. Preserve the evidence for both reasons when they overlap. Genuine
  graph-derived/full-hash work remains graph-proportional work outside the watcher quota.
- Before watch admission would exceed its quota, including adding a watch bit to an existing other row, atomically
  persist `watch_recovery_pending = true` and collapse watcher debt. Remove only the watch bit from overlapping rows;
  delete a row only when no other bit remains. Preserve all other work and
  committed `failed_inputs`. Reject the excess batch as individual work because the recovery obligation subsumes it.
  A BUSY or failed transaction changes neither debt nor health. Keep the in-memory obligation and retry.
- Public `set_queue` retains its explicit replace-all semantics and marks its input other. If replacement removes
  any uncompleted watch obligation, it atomically sets recovery health even if the marker was previously false;
  it never clears that health. Normal registration preserves existing origin bits. Transactional completion removes only work covered by
  that attempt; queued work or loss observed after its recovery cut must survive.
- Add bounded watcher loading, streamed/pagewise general iteration, queue-existence and requested-path membership
  queries. Normal index/completion/freshness paths must not collect the entire union to inspect watcher debt.
  Preserve the existing Windows path-equivalence rules; SQL ASCII lowercasing is not a replacement.
- Keep full queued-path diagnostics available as an explicit diagnostic operation, separate from bounded normal
  summary/membership operations. Never silently truncate a full diagnostic list or hide pending/failure state.
  Update every internal `queued()`, `completion()` and freshness caller, including repeated loads inside an attempt.
  When general completion removes an other bit and leaves a watch bit, the remaining row is still quota-charged;
  origin changes cannot bypass the quota. A completed reconciliation may remove both origins only when both were
  included in that attempt's cut.

## Recovery state and read visibility

- Add private unversioned persisted `watch_recovery_pending`, distinct from admission `discovery_pending`.
  `Completion`, `Report`, normal reader status and freshness expose effective discovery health as the OR of the
  two reasons; the new reason cannot be cleared by an ordinary known-admission sweep. Read graph and effective
  health in the same SQLite transaction. Recovery means `building`. `Reader::read_min` explicitly returns
  `reached = false` while the recovery marker is set even when epoch/version match, reading that marker in its final
  query transaction. `read_fresh` applies the same recovery gate. Outside recovery, existing minimum-version and
  O-5 per-path semantics are unchanged. Raw `Reader::read` remains a committed-snapshot primitive, not a promise of
  current filesystem state. Current structural tools read effective health with their facts and return
  `input_pending` plus health while either global marker is set, as O-5 requires. Historical inspection remains on
  the generic snapshot API; do not return the same normal structural payload with only a historical annotation.
  Structural tools cannot bypass this gate through a minimum-only read.
- Normal completion summaries count only named queued work and return an explicit unknown-scope health flag after
  collapse; zero named paths then does not mean no pending work. Normal pending lists are bounded requested-path
  membership results, not a truncated complete list. Full diagnostics remain explicit and exact. Apply the summary
  gate to A1's index-read path and every normal status/structural/freshness consumer without collecting all rows.
- On overflow, oversize, backend error or rescan, the producer sets an out-of-band sticky atomic loss latch even
  when the channel is full. The consumer transfers it to its own in-flight obligation before recovery. Persist
  recovery health before ordinary publication; BUSY while doing so holds publication and retains the obligation.
- Recovery re-establishes safe root watch coverage or the already-supported polling fallback, refreshes package
  state and hashes the entire admitted tree, independent of HEAD or file size/mtime equality. Forced file hashing
  is a separate input to the recovery attempt, not conditional on a successful HEAD probe. HEAD outcomes are known
  present, known absent, stable permanent refusal, or transient I/O. Known absence is settled. The same policy-valid
  permanent refusal at start/end is skipped with its reason, preserves recorded HEAD history, and may settle debt
  as O-5 already specifies. No refused target is followed. A transient I/O outcome retains existing HEAD retry debt.
  Missing/refused roots retain historical facts and pending health, never an empty successful replacement.
- Use a separate recovery attempt. Retain the conservative gate until a known-admission full hash commits with
  a settled HEAD outcome, no `failed_inputs`, no retryable parse and no `rehash_owed`. Partial attempts may commit healthy facts
  and their O-5 failures while retaining recovery health. An unchanged graph may complete without inventing a
  graph version. A post-COMMIT maintenance error remains committed, as O-5 already requires.
- Retry incomplete/BUSY recovery on the existing periodic deadline. Ordinary traffic neither postpones that
  deadline nor repeatedly probes failed HEAD early; newly consumed loss also cannot advance an already scheduled
  failed-HEAD retry. A normal file edit may publish safe O-5 facts while retaining health/debt, without probing HEAD
  early or silently promoting the edit into another full hash. Check debounce, stop and periodic deadlines between bounded
  drains. Preserve 50/300/1,000 ms debounce, eight quick paths, 10 s sweep and 100 ms stop polling.
- Every attempt that may publish ready, ordinary or recovery, samples producer loss at the final commit cut after
  graph work. Newly observed loss atomically sets/retains the marker with that graph publication; if the write is
  BUSY, do not publish ready and retain in-flight debt. A successful recovery clears only its consumed obligation
  when no new loss was observed. Do not blindly clear the producer latch on success.
- Accepted FIFO events that arrive after a file was hashed remain for the next attempt under the existing ordinary
  debounce contract. Ready means committed reconciliation, not linearizability with every accepted event. Recovery
  does not wait for the FIFO to become permanently empty under continuous traffic. Test the accepted event's next
  publication separately and retain the normal per-request filesystem observations for freshness.
- This is snapshot visibility: a loss after the final sample, or before its health write commits, may coexist with
  an older named ready snapshot in another process. Existing read transactions may finish their old snapshot.
  No atomic cross-process zero-window guarantee is claimed. A later consumer transfer persists the new obligation.
- Starting/restarting or taking over a watcher first persists recovery health and completes the forced full hash
  before that local server serves cached ready data. The startup interface exposes a readiness barrier to that
  caller; a future server must await it. This does not turn low-level raw reads into a server admission protocol.
  This covers a crash before the producer latch was persisted.
  Startup cost is measured separately; it does not relax a formal performance gate.

## Required proof

Before implementation, independently review the exact intent/spec/plan/architecture amendment and get owner
approval bound to this proposal commit. Then record that approval, apply the clauses and independently re-review
the approved records before code. During implementation require:

1. Exact-bound and first-over-bound production ingress tests, huge single events, complete renames, combined
   pending/deferred/active copies and normalization, producer reservations through handoff, retained encoding/spare
   capacity, consumer saturation, disjoint persisted batches, overlapping origins/transitions, replace-all setting
   a previously false marker, and preserved other work/failures. Include repeated disjoint watcher-only waves that
   reach registration in a promoted stat sweep and then encounter BUSY: sweep retry must not add an other bit or
   let those waves survive collapse merely because they were traversed.
2. Loss with unchanged HEAD and same-stat bytes; dropped HEAD, ignore and package edits; live root replacement;
   supported ancestor polling fallback; settled absence and permanent HEAD refusal; forced hashing even while HEAD is unavailable without prematurely clearing
   health. Recovery equality uses an independent full build, never the same cached resolver state.
3. BUSY before health persistence and after registration, ordinary sweep while recovery is owed, partial failures,
   newly produced loss during ordinary/recovery work and at both final commit cuts, accepted FIFO events after
   hashing, and retry deadlines under continuous traffic. Observe min-only, freshness and structural readers and
   unknown-scope pending counts at each barrier in the same-snapshot protocol.
4. Restart before latch persistence, after marker persistence and after graph commit; startup cached reads gated;
   schema-2/schema-3 directories isolated, explicit old-directory opens refused before init/reset/ready, and old data
   hashes retained. Test format-label publication interruption, missing/mismatched/oversized labels and readable
   conflicting metadata; damage a current labelled DB's header/schema and require the unchanged O-5 rebuild/new
   epoch assertions, including held readers. Unverifiable double damage must preserve files and fail closed.
   Cover every store-admission matrix row, especially unlabeled reset/WAL/SHM/journal with no main DB, zero-byte legacy DB,
   inaccessible artifact probes, matching label before first DB write and empty/pre-meta initialization, and a
   readable mismatch despite a reset marker. BUSY/permission/I/O must not be mistaken for typed corruption.
   Preserve unrelated raw-directory files through new initialization as before.
   Revision 14 additionally requires the journal/orphan guards, actual conflicting committed WAL over matching
   checkpointed main, closed/paired/unpaired WAL layouts, persistent-byte preservation and admitted coordination
   exception, checked probe close/no-CREATE reopen, both normal opening orders, and explicit admitted init/reset
   positives. Keep the superseded strict S1 RED artifacts. Only owner-approved matching-labelled existing-main
   sidecar expectations change; pre-SQLite refusals and main-absent Readers remain strictly no-create.
   Test stop/disconnect, reservation release and successful teardown.
5. Counters proving payload/row bounds and no unfinished task-owned threads/handles after successful recovery.
   A bounded long-run memory/handle diagnostic is report-only and does not establish a universal leak-free claim.
6. Revision 15's failure-first regressions 1–11 and amendment A1's regression 12 (alias rebinding, ID reuse and hard
   links, verified roles and canaries, persisted native debt, stat-health transfer cuts, control precedence, native
   buffer/teardown, schema-4 admission, raw minimum semantics, metadata-only physical WAL and the name-only live
   fallback), with every existing timing, cut, canary and health assertion retained; regression 4 reads as amended by
   A1.

The owner approved the capacities and conservative recovery/visibility policy at the exact proposal named above.
Implementation begins only after independent post-approval review of the applied records. This approval does not
authorize merging another PR, host changes or held-out use.
