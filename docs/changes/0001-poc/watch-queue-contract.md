# Watcher queue stability — proposed revision 13

Status: **proposal, not approved for implementation**, 2026-12-09. Engine baseline `edecc6c`; follows the owner's
selected A1-verdict-then-queue order. This queue-only amendment can be reviewed without settling every O-8/O-10
settings range. It introduces no setting loader, repository configuration, dependency or host change. The existing
combined proposal remains background; the concrete queue clauses below supersede its less precise queue wording
only after owner approval and independent post-approval review.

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
schema-2 directory. This isolates old readers that cannot recognize the new recovery state. O-8's extractor/resolver
identity and O-10's graph-setting identity remain separate work.

## Ownership and budgets

| Resource | Proposed default and exact coverage |
|---|---|
| Ingress | 256 compact batches, at most 16 paths and 16 KiB encoded native path payload per batch; at most 4 MiB queued path payload. |
| Consumer | 4,096 owned path entries and 4 MiB encoded path payload combined across pending, deferred, active and temporary copies; transfers do not create an uncharged second copy. |
| Durable watcher debt | At most 4,096 watcher-only rows and 4 MiB UTF-8 normalized relative path payload, checked transactionally. This is a separate disk-debt bound with the same defaults, not an extra unbounded in-memory load. |

Payload storage must shed spare capacity before retention; count entries as well as bytes. Fixed objects, allocator
rounding, the OS/Notify backend's incoming allocation, root/registration state, graph facts, full-walk work and
failed-input diagnostics are outside these payload limits. Make no whole-process peak claim from these numbers.
No batch is partly admitted: an oversized multi-path event, including a rename, becomes one loss obligation.
Use the existing standard library bounded transport with nonblocking producer admission; no new dependency.

## Work origins and store interfaces

- Persist two origin bits for each queue path: `watch` and `other`. A path can carry both. Only direct accepted
  watcher paths enter as watch work; direct library callers, synthetic HEAD work, full-walk work and dependency/
  hard-link expansion enter as other work. Carry origin through registration: do not reclassify a watch seed as
  other merely because an attempt is retried. Actual graph-derived expansion remains graph-proportional work.
- Before watch admission would exceed its quota, atomically persist `watch_recovery_pending = true` and collapse
  watcher-only debt. Remove only the watch bit from overlapping rows; preserve their other bit, all other work and
  committed `failed_inputs`. Reject the excess batch as individual work because the recovery obligation subsumes it.
  A BUSY or failed transaction changes neither debt nor health. Keep the in-memory obligation and retry.
- Public `set_queue` retains its explicit replace-all semantics and marks its input other; it cannot clear recovery
  health. Normal registration preserves existing origin bits. Transactional completion removes only work covered by
  that attempt; queued work or loss observed after its recovery cut must survive.
- Add bounded watcher loading, streamed/pagewise general iteration, queue-existence and requested-path membership
  queries. Normal index/completion/freshness paths must not collect the entire union to inspect watcher debt.
  Preserve the existing Windows path-equivalence rules; SQL ASCII lowercasing is not a replacement.
- Keep full queued-path diagnostics available as an explicit diagnostic operation, separate from bounded normal
  summary/membership operations. Never silently truncate a full diagnostic list or hide pending/failure state.
  Update every internal `queued()`, `completion()` and freshness caller, including repeated loads inside an attempt.

## Recovery state and read visibility

- Add private unversioned persisted `watch_recovery_pending`, distinct from admission `discovery_pending`.
  `Completion`, `Report`, normal reader status and freshness expose effective discovery health as the OR of the
  two reasons; the new reason cannot be cleared by an ordinary known-admission sweep. Read graph and effective
  health in the same SQLite transaction. Effective health means `building` and `reached = false`.
- On overflow, oversize, backend error or rescan, the producer sets an out-of-band sticky atomic loss latch even
  when the channel is full. The consumer transfers it to its own in-flight obligation before recovery. Persist
  recovery health before ordinary publication; BUSY while doing so holds publication and retains the obligation.
- Recovery re-establishes safe root watch coverage or the already-supported polling fallback, refreshes package
  state, probes HEAD and hashes the entire admitted tree, independent of HEAD or file size/mtime equality.
  Missing/refused roots retain historical facts and pending health, never an empty successful replacement.
- Use a separate recovery attempt. Retain the conservative gate until a known-admission full hash commits with
  known HEAD, no `failed_inputs`, no retryable parse and no `rehash_owed`. Partial attempts may commit healthy facts
  and their O-5 failures while retaining recovery health. An unchanged graph may complete without inventing a
  graph version. A post-COMMIT maintenance error remains committed, as O-5 already requires.
- Retry incomplete/BUSY recovery on the existing periodic deadline. Ordinary traffic neither postpones that
  deadline nor repeatedly probes failed HEAD early. Check debounce, stop and periodic deadlines between bounded
  drains. Preserve 50/300/1,000 ms debounce, eight quick paths, 10 s sweep and 100 ms stop polling.
- After graph work, sample newly observed producer loss before deciding whether the recovery commit may clear its
  own marker. A new loss keeps the marker and another recovery obligation; accepted FIFO events remain for the
  next attempt. Do not blindly clear the producer latch on success.
- This is snapshot visibility: a loss after the final sample, or before its health write commits, may coexist with
  an older named ready snapshot in another process. Existing read transactions may finish their old snapshot.
  No atomic cross-process zero-window guarantee is claimed. A later consumer transfer persists the new obligation.
- Starting/restarting or taking over a watcher first persists recovery health and completes the forced full hash
  before that local server serves cached ready data. This covers a crash before the producer latch was persisted.
  Startup cost is measured separately; it does not relax a formal performance gate.

## Required proof

Before implementation, independently review the exact intent/spec/plan/architecture amendment and get owner
approval bound to this proposal commit. Then record that approval, apply the clauses and independently re-review
the approved records before code. During implementation require:

1. Exact-bound and first-over-bound production ingress tests, huge single events, complete renames, combined
   pending/deferred/active copies, disjoint persisted batches, overlapping origins and preserved other work/failures.
2. Loss with unchanged HEAD and same-stat bytes; dropped HEAD, ignore and package edits; live root replacement;
   supported ancestor polling fallback; forced hashing even while HEAD is unavailable without prematurely clearing
   health. Recovery equality uses an independent full build, never the same cached resolver state.
3. BUSY before health persistence and after registration, ordinary sweep while recovery is owed, partial failures,
   newly produced loss during recovery and at the final commit cut, and retry deadlines under continuous traffic.
   Observe readers at each barrier in the same-snapshot protocol.
4. Restart before latch persistence, after marker persistence and after graph commit; startup cached reads gated;
   schema-2/schema-3 directories isolated and old data retained. Test stop/disconnect and successful teardown.
5. Counters proving payload/row bounds and no unfinished task-owned threads/handles after successful recovery.
   A bounded long-run memory/handle diagnostic is report-only and does not establish a universal leak-free claim.

All capacities and the conservative recovery/visibility policy above are proposed decisions. Owner approval is
required; this document does not authorize implementation, merging another PR, host changes or held-out use.
