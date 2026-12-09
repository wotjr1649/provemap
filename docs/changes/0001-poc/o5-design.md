# O-5 — Parse limits and failure isolation

Status: **design investigation**, 2026-12-09. Not an approved contract or permission to implement the proposals below.
Code inspected at `65707e3`; no product code has changed. This work proceeds alongside revision 11's preliminary
freshness measurement, without waiting for its report.

## Existing decisions and implementation gaps

O-5 combines the 10 s parsing safety limit with file I/O failure isolation (H2) and writer-loop failure handling
(H3). The owner's 2026-12-06 decisions and their reviewed limits remain in `status.md`.

- `index::Extractor::extract` returns only symbols and sites. Rust and TypeScript create a tree-sitter parser for
  each file and return empty vectors if language setup or parsing fails. `Indexer::facts` records decoded text as
  `parse_status = ok` regardless. A failed parse is therefore indistinguishable from a successful empty file.
- `Indexer::consider` propagates `look`'s file I/O errors. Both a sweep and an incremental update stop at that file;
  the healthy files accumulated for that transaction do not commit. A failed directory walk is a separate case:
  treating an incompletely enumerated subtree as deleted would destroy facts.
- `watch::run_with` postpones I/O failures to the periodic sweep and returns on other errors. An extraction panic
  can unwind out of the Rayon work and stop the writer. Catching all errors and continuing would also hide database
  corruption, broken invariants or lost writer ownership, so error categories must remain explicit.
- `Writer::set_queue` already exposes unversioned pending paths. `FileRecord` already has `parse_status`, and the
  store's transaction rolls back on drop. Reuse these contracts before adding storage or another worker service.
- `StoredFile` exposes only hash, size and mtime. Both the sweep's stat shortcut and the read's matching-hash shortcut
  can prevent a failed file from being retried. `fresh::pending_of` checks only the hash; adding parse-failure rows
  without updating that reader could incorrectly report `reached = true` for a failed extraction.

## Smallest proposed implementation

1. Give extraction a fallible result, distinguishing successful empty output from `parse_timeout` and a defined
   parse failure. Update Rust, TypeScript/TSX, Toy and test extractors together. Catch Rust extraction panics at the
   per-file worker boundary, discard that file's partial output and record a distinct status. Do not catch a whole
   transaction and pretend it succeeded.
2. Use the pinned tree-sitter 0.27.2 `Parser::parse_with_options` and `ParseOptions::progress_callback`. The callback
   returns `ControlFlow::Break(())` when the deadline has elapsed; it must not allocate, log or panic across FFI.
   A per-parse `Instant` and the existing worker pool suffice; no new dependency or detached timeout thread is needed.
   This is cooperative cancellation of parsing, not a hard kill of native code or a bound on later Rust AST walks.
3. Handle a file read failure before it can abort healthy files. Preserve that path's previous facts and expose it
   as pending, including a new file with no previous row. Keep the last successfully indexed hash rather than mark
   unread bytes current. Do not delete unseen descendants after a directory enumeration failure; retain the previous
   graph for that failed sweep and retry through the existing loop.
4. Maintain failed/pending paths across the next commit and sweep. A recovered file must be retried despite unchanged
   stats or a matching hash. Define the freshness result for failed parsing before storing a new hash with no facts;
   the existing hash-only check cannot be reused unchanged. Persistent failures must not create a hot retry loop.
5. Recover only the explicitly designed transient cases. Database corruption, lost ownership and invariant failures
   stay visible and fail closed. Decide transaction-level transient errors and cache recovery before changing the
   writer loop; a blanket `Err(_) => continue` or `catch_unwind` around the loop is insufficient.

## Decisions to settle before implementation

- **Unavailable-input equality:** retaining old facts is the existing preferred I/O policy, but an incremental graph
  with old facts differs from a new full build that has never read that path. Specify what is comparable while a read
  is unavailable; prove recovery equals a full rebuild on the same readable inputs. Do not describe that recovery
  proof as equality during the fault, or silently relax the product's incremental-equals-full requirement.
- **Parse-failure visibility and retry:** define statuses, `pending`/`skipped`, `reached`, retry cadence and treatment
  of old facts together. Failure cannot masquerade as a successfully parsed empty file. Parsing a different file
  must not be blocked by a retry. Syntax-error recovery trees are distinct from parser cancellation or failure.
- **Recovery boundary:** enumerate recoverable store errors and any indexer state to reset after rollback. Native
  crashes and panics crossing FFI remain process-fatal; Rust `catch_unwind` does not isolate them. No process-isolation
  system is proposed by this investigation.

These are proposed contracts for an owner-approved revision with independent review, not additional prerequisites
for continuing preliminary measurements. O-9 evidence at `8235403` remains required before a storage redesign.

## Change reach and checks

Implementation reaches `index.rs`, `rust/{mod,extract}.rs`, `typescript/{mod,extract}.rs`, `toy.rs`, `watch.rs`,
`store.rs`, `fresh.rs`, affected test extractors, and evaluation paths which currently compare dumps without checking
parse failures. Update architecture sections 3, 4, 5, 8 and 10, the applicable approved records and the engine's
component identity before changing stored output. Coordinate that identity change with O-8/O-10.

- Windows regression: hold one file with sharing denied, change another, observe the healthy commit and pending
  locked file, release the lock, then compare the recovered graph with a fresh rebuild. Include initial indexing,
  an existing indexed file, unchanged-stat recovery, and a failed directory enumeration.
- Deterministic extraction tests: inject cancellation and a Rust panic without a 10 s sleep; discard partial facts,
  keep other files processing, expose failure and prove retry plus freshness behavior. Exercise the real parser's
  cancellation wiring with a controlled callback, in addition to the production deadline callback.
- Transaction regression: transient failure rolls back completely and recovers on the designed cadence; fatal
  corruption still terminates visibly. No graph version claims an uncommitted change.
- Existing A1, differential and equality checks must reject unexpected `parse_timeout` rather than compare two
  truncated graphs as a pass. Measure the progress callback's cost once, bound to commit, inputs and platform;
  concurrent-load timing is report only. Do not retry a failed acceptance run to obtain a passing result.

No tests in this list have been implemented or run for O-5. The current session's baseline Windows confinement
tests fail during symlink fixture creation with OS error 1314 under a non-administrator token; this is recorded in
`status.md`, not bypassed or fixed by changing host security settings.
