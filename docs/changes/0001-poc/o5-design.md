# O-5 — Proposed failure-isolation contract

Status: **proposed, not approved for implementation**, revision 1, 2026-12-09. Replaces the investigation with a
reviewable contract. The owner selected contract design and independent review, alongside O-9 observations.
The approved intent/spec/plan and architecture are unchanged until this proposal is approved as a revision.
Code references below were inspected at `65707e3`; no product implementation is claimed.

## Problem and scope

`Extractor::extract` currently cannot distinguish empty success from failure. Rust/TypeScript return empty facts
when parsing fails, and `Indexer::facts` marks decoded input `ok`. `consider` propagates a file read error, aborting
healthy work; `watch::run_with` retries I/O through its periodic sweep but returns on other errors. `StoredFile` and
`fresh::pending_of` use hashes/stats without parse-failure state. `read_fresh` propagates read-time I/O for the whole
request. `Writer::set_queue` persists paths but has no production caller or reader yet. O-5 must connect these paths.

Reuse the existing queue, FileRecord, write transaction, periodic sweep, worker pool, pinned parser cancellation API
and TypeScript resolver's `(connection, total_changes)` cache stamp. Add no dependency, process service, separate
storage engine or new tuning system. O-8/O-10 remain subsequent contract/settings work.

## File and graph states

| Attempt outcome | Stored file/facts | Pending and proof |
|---|---|---|
| Successful extraction | Current hash, `parse_status = ok`, complete facts | Remove this path from queue in the graph transaction. |
| Confirmed missing/ignored/refused path | Existing removal/refusal behavior | Do not turn a security refusal into a retry or preserve unsafe facts. |
| Read I/O failure | Keep previous facts/hash, or no row for a new path | Queue the canonical relative path; report `io_error`; never invent a current hash. |
| Parser cancellation at deadline | Current read hash, `parse_timeout`, empty symbols/sites/anchors | Queue for retry; discard partial extraction. |
| Unexpected parser failure after valid language setup | Current read hash, `parse_error`, empty facts | Queue for retry; distinguish successful empty input. |
| Ordinary Rust extraction unwind | Current read hash, `parse_panic`, empty facts | Queue for retry; discard the file's partial output. |
| Unsupported encoding | Existing `unsupported_encoding` behavior | Permanent skip for these bytes, not a new retry loop. |

A parser-produced recovery tree with syntax errors is distinct from cancellation or failure: keep the existing
`ok`/`error_ranges` behavior. Language/grammar setup failure is an initialization/invariant error, not bad file data.

Retained unreadable facts represent the last indexed snapshot and remain visibly pending. They do not certify the
current file. While a supported source or resolution input is unavailable, use a conservative proof boundary:
re-resolve the affected extractor's sites as `unresolved` with reason `input_pending`, without targets, rather than
claim unique resolution from incomplete inputs. Path-only failures do not invalidate unrelated language proofs.
This deliberately sacrifices temporary completeness; healthy files still commit their facts. Narrowing this scope
for speed is outside O-5. Rust Cargo metadata, TypeScript/JavaScript sources, JSON configs and ignore/discovery
inputs must be classified explicitly; an unknown discovery scope uses the failed-sweep rule below.

## Transaction and availability contract

1. Treat queue changes as the existing unversioned pending information. Before an attempt, retain earlier failed
   paths and record the work that is about to be processed. Failure to persist that state is a store error, not a
   successful graph update. Preserve the in-memory work as well until commit or retry.
2. Update facts, queue removals, failure rows and affected relations in the same graph transaction. Extend WriteTxn
   to change the queue through its connection; do not call Writer::set_queue's nested transaction inside it. A rollback
   cannot remove a pending path or claim a file is fresh. Never clear the entire queue just because one file recovered.
3. A changed availability set participates in invalidation even when the retained symbols and file set are unchanged.
   Reuse the existing Reach/invalidation machinery; include these transitions in affected-file inputs. On recovery,
   rebind unchanged importers as well as the recovered file. In particular, TypeScript's existing non-`ok` ambient
   module check and config file system must also honor queued unavailable inputs. Preserve unknown-config errors;
   do not treat an unreadable config as absent and resolve through a fallback.
4. Queue writes contribute to connection total_changes, invalidating TypeScript's existing World cache stamp.
   Still trigger the required re-resolution explicitly; a cache reset alone does not update stored edges.
5. A directory/rule enumeration failure does not prove unseen descendants deleted. Roll back/skip that sweep's graph
   transaction and retain the previous graph. Set `meta.sweep_pending = 1` outside the failed graph transaction and
   retry a full sweep through the existing loop; do not publish healthy updates based on an unknown discovery scope.
   A successful complete sweep clears that flag atomically with its graph work.
6. Reuse `index_state = building|ready`: building while first build, retryable queue entries or sweep_pending remain;
   ready only after a complete sweep and no remaining retryable failure. Older versioned facts may still be read
   during building. Report the failed-sweep state through the library Report/status path even when no path list is
   known; never fabricate an empty-path queue entry.
7. Bump the engine's compatibility/schema component before storing these new status/reason/meta semantics so old
   and new engines do not share a directory. No table-layout change is proposed. O-8 later adds extractor/resolver
   version components; it must not reuse an incompatible identity. This is not a storage redesign.

The SQL COMMIT is the durable boundary. Existing WriteTxn::commit performs checkpoint maintenance afterwards;
an error there cannot roll the graph back. Separate pre-commit errors from post-commit maintenance outcomes and
carry the committed version in any fatal post-commit error. Advance in-memory index state for the committed graph
before handling maintenance. A busy checkpoint is deferred, without reapplying the committed update; a fatal
maintenance error stops the writer while reporting that the version already committed. Never describe it as a
rolled-back attempt. Cover both sides of this boundary in fault-injection tests.

## Reader contract

`fresh_paths` continues to check only its requested paths and min_version when deciding `reached`. A healthy request
must not wait for an unrelated failed file. In its final read transaction, compare requested hashes and retryable
parse statuses, and consult requested queue entries. A requested read I/O failure is pending with `reached = false`,
including a new path with no stored row; mixed healthy/unreadable requests return the available snapshot and both
outcomes rather than fail the whole request. Keep the existing deadline and path-count limits.

Unsupported/ignored/refused paths keep the existing skipped semantics and are not waited for. `reached` is never a
claim that skipped input was successfully parsed. The future MCP envelope additionally reports the writer queue
and global building state as architecture section 5 requires; this utility does not make unrelated queue paths part
of its per-request wait. A healthy file's reached hash does not turn an `input_pending` relation into resolved.

If queue/graph snapshot reads fail, propagate the store error; do not return a guessed successful answer. Read-time
I/O handling must not weaken path confinement, make outside-root probes, or open a placeholder/reparse point.

## Retry and fatal errors

- Retry known failed paths at the next existing periodic sweep (default 10 s), or on a genuine new event for that
  path. Retry despite unchanged stats or a matching failed hash. A stable repeated failure need not create a new
  graph version when facts/status/proof state did not change. No hot-loop retry, new backoff framework or new setting.
- Preserve work owed by a changed HEAD until a successful rehash records it. A failed sweep/rehash cannot advance
  the recorded HEAD or discard pending work. Startup reloads persisted queue/sweep_pending before its first sweep.
- A SQLite BUSY before SQL COMMIT rolls back completely and retries through the existing periodic mechanism, retaining its
  work and invalidating transaction-local resolution caches. Do not sleep/retry inside a failed transaction.
- Do not blanket-retry SQLITE_LOCKED, IOERR, CORRUPT, NOTADB, disk-full, ownership loss or invariant errors. Surface
  them and stop the writer with an error; file-read I/O recovery is a separate typed boundary, not all StoreError::Io.
- Catch ordinary unwinding extraction panics at the per-file worker boundary only. Extraction must remain pure and
  each file uses a new parser. `catch_unwind` does not isolate native crashes, aborting panics, FFI-boundary panics or
  secondary panic while disposing a panic payload. These remain fatal and are not advertised as recovered. The
  parser progress callback must not allocate, log, panic or call fallible external work.
- Use tree-sitter 0.27.2 parse_with_options with an Instant deadline and ControlFlow cancellation after 10 s. This
  cooperatively cancels parsing; it is not a hard native-code kill or a deadline for subsequent Rust AST walks.

## Equality and acceptance

A read-unavailable/failed-extraction input set is incomplete, not a successful full rebuild. An incremental snapshot
may retain facts that a fresh incomplete build never read; do not call those snapshots equal. Do not remove failing
inputs from A1/A2 or compare two empty failed parses as a pass. Every unexpected pending path, failed sweep,
parse_timeout/parse_error/parse_panic fails a normal equality, differential or corpus acceptance run, with its inputs
preserved. Recovery tests remove the injected fault, wait for complete ready state, and require byte equality with
an independently rebuilt graph of those same readable bytes. The existing acceptance thresholds stay unchanged.

## Implementation reach, ordered checks and approval boundary

1. Update Extractor's fallible result, Rust/TypeScript/TSX, Toy and all test extractors together. Add deterministic
   cancellation/panic tests, successful-empty tests and actual parser callback wiring; do not sleep 10 s in tests.
2. Update Indexer/StoredFile, typed file-read errors, Report, transaction queue/health writes, availability invalidation
   and watcher recovery. Test one locked file plus a healthy edit, initial and existing files, unchanged-stat retries,
   missing/refused paths, repeated failures, HEAD changes and failed directory enumeration without lost facts.
3. Update fresh.rs and TypeScript ambient/config consumers. Test new and mixed unreadable fresh_paths, deadline
   enforcement, unchanged bare importers and allowJs under failure/recovery, and conservative Rust resolution inputs.
4. Fault-inject transient BUSY and fatal store errors. Check rollback/queue atomicity, version coherence, retry cadence,
   reader-visible building/pending and recovery to a full rebuild. Native-crash isolation is not introduced.
5. Update architecture sections 2/3/4/5/8/10, approved intent/spec/plan and reason/status/identity definitions in the
   implementation PR after this proposed contract is approved. Run applicable A1/A2/equality and existing Windows
   gates. Measure parser callback overhead once in a declared diagnostic run, with inputs/commit/platform recorded.

O-9 at `8235403` remains evidence before storage redesign. Its concurrent-load observations cannot certify a hard
WAL or latency gate. The current local full-workspace test failure (four symlink fixtures, OS 1314) remains open;
focused O-5 tests cannot be reported as a passing full suite. Do not change host privileges, developer mode, tests
or required gates to hide it. No O-5 code or test implementation is approved by the operating-policy selection.
