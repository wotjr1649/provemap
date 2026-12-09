# Watcher resource bounds and O-8/O-10 alignment proposal

Status: **proposed, not approved for implementation**, 2026-12-09. Prepared under the owner's selection of
accuracy/cleanup repairs with CI and design in parallel. This document changes no approved record, default, gate,
dependency, host configuration or measurement venue. The Reader/watch-lifetime repairs and test/helper cleanup
proceed separately under the existing contracts. A complete approved-record revision and independent review are
required before implementing the new contracts below.

## Current evidence and scope

The design baseline is engine source `922bb00`, parent head `a1df0bc`. P4r's Rust speed component passed at
`607ee58`; revision 11 removed preliminary freshness completion as a dependency. The latest audit found unbounded
callback, pending-path and BUSY-deferred storage, plus separate watcher and Reader lifetime defects. The existing
64 MiB journal-size target is not an in-transaction WAL cap. A4 remains strict `< 256 MiB` in Windows CI;
formal performance and held-out work retain their current prerequisites and venues.

## Proposed watcher contract

- Replace unbounded ingress with nonblocking bounded transport, using the existing standard library. A producer
  must not wait for indexing or call SQLite. Retain a compact owned classification payload, not a raw `Event`
  whose path vector, spare capacity and metadata may be unbounded.
- Proposed defaults for owner review: **256 queued batches**, **16 paths and 16 KiB encoded native path data per
  batch**, and **4,096 paths / 4 MiB combined** across pending, deferred and active path storage. Transfer ownership
  between collections and account for temporary copies. Count limits also bound per-entry overhead. The ingress
  path-payload ceiling is 4 MiB; this is not a bound on the OS backend, graph/indexer allocations or process peak.
- Persisted scheduled watcher paths are another budget: `Writer::register` can succeed before a later BUSY, and
  loading `writer.queued()` can grow memory again. Bound watcher-admitted persisted path debt with the same path
  budget, atomically subsuming excess unattempted watcher paths into a durable full-recovery obligation before
  admitting more. Do not delete committed `failed_inputs` or lose other callers' queued work. The implementation
  must distinguish these origins and use bounded loading; existing graph-proportional facts/failed inputs are
  outside the watcher budget. Test post-registration BUSY with multiple disjoint batches and process restart.
  Prefer the approved discovery-health representation where sufficient; any new durable field is an explicit
  approved-record amendment, not an implementation detail silently added to the store.
- Full ingress, oversize batch, backend error or rescan flag loses the whole batch and sets an out-of-band sticky
  loss flag. Do not preserve only a rename's second path. Path-set exhaustion subsumes accumulated paths into the
  same recovery obligation. Pending and deferred sets must not independently bypass the bound.
- The consumer takes producer loss into a separate in-flight/retry obligation **before** recovery. New producer
  loss during recovery survives the successful pass; success never blindly clears the producer flag. Use bounded
  draining and check debounce, stop and periodic deadlines between batches. Preserve 50/300/1,000 ms debounce,
  eight quick paths, 10 s sweep and 100 ms stop polling. BUSY/incomplete recovery waits for its independent retry
  deadline rather than spinning or starving behind ordinary events.
- Recover with the existing confined root, verified watch coverage, fresh package scans, HEAD probe and a full
  hash sweep even when HEAD or size/mtime is unchanged. Persist existing discovery health when loss is consumed;
  historical results must not be advertised current. Clear the recovery obligation only after committed known
  admission with no failed inputs or outstanding rehash; an unchanged graph need not invent a version.
- Recovery health must have writer-owned lifetime: ordinary known-admission sweeps may not clear it. Once the
  writer consumes loss, persist the health gate before ordinary publication; BUSY while persisting the gate holds
  ordinary work rather than bypassing it. At the publication boundary take newly observed loss into the recovery
  obligation; recovery completion clears only its own generation in the same transaction as reconciliation.
  Test an ordinary sweep and a concurrent reader while health persistence is BUSY and while recovery commits.
- Visibility is explicitly snapshot-based, not an instantaneous cross-process observation of a producer atomic.
  Before the writer consumes/persists a new loss, another process may read the previous named ready snapshot;
  already-started read transactions may finish their previous snapshot. A new loss after a recovery commit has the
  same window. Local serving on watcher startup/lease takeover must await persisted recovery health before using
  cached ready data. Require owner review of this boundary: a zero-window guarantee for other existing readers
  would need an additional durable/shared admission protocol, not a claim that an in-memory flag provides it.
- Coverage follows the existing availability boundary: an unavailable ancestor package watch is supported by
  rescanning that package entry on every sweep. Such confirmed polling fallback does not block completion forever.
  Root loss/refusal and unknown admission remain visible health; do not confuse them with this supported fallback.
  Test failed ancestor registration through recovery and a subsequent internal package change.
- A memory flag cannot cover a crash before the writer persists it. Recommended crash-safe policy for approval:
  hash the full admitted tree when starting/restarting a watcher, with no reparse/root-authority expansion. Record
  its actual startup cost separately; do not turn it into a relaxed performance gate or introduce a durable marker
  without a separate contract. Missing/refused roots retain historical state and visible health, not empty success.
- Required regressions: production ingress seam at every bound, oversized multi-path events, same-stat edits,
  dropped HEAD/ignore/package edits, same-path root replacement, new loss during recovery, continuous traffic,
  BUSY and admission faults, restart before consumed loss. Recovery must equal an independent full build.

## O-8 alignment

1. Include extractor and resolver versions alongside schema in engine identity; today's `COMPONENTS` contains only
   schema. Reject incompatible metadata before using a database and keep different identities in separate stores.
2. Align the recorded Rust/TypeScript bounded recursive walks with actual cutoff/order and tests. Iterative
   rewriting is not silently included. Discovery already uses a stack. Preserve O-5 statuses `ok`,
   `unsupported_encoding`, `parse_timeout`, `parse_error`, `parse_panic`; TypeScript edge reason `parse_error` is
   distinct. Existing `error_ranges` is empty; implementing ranges needs an explicit semantics proposal.
3. Test `attribute_refusal` for OFFLINE and both recall bits. A Windows file/directory fixture sets and reads back
   OFFLINE, then exercises confined reads, discovery, updates, freshness and TypeScript probes. No placeholder
   content may support a resolved proof. Restore task-owned attributes; use no real cloud folder or host setting.
4. Run development A1 in required Windows CI using all approved pinned development entries with committed goldens
   (currently 12 Rust and 10 TypeScript). Reuse the release evaluator and A2 crawdad primary fetch, preserving A2's
   alternate input/seeds/mutations. Pin the trusted base manifest/golden provenance and verify language, corpus,
   repository, commit and tree digest. Fetch only reviewed regular files into runner temporary storage; never run
   corpus code, install dependencies or run oracles. Scope the existing read-only token to fetch, then evaluate
   already-present inputs in a local-only mode that errors on a missing tree. Do not add CI caching initially.
   Freeze exact expected corpus IDs and counts, goldens and `eval/kinds.toml` from an independently trusted base SHA,
   not HEAD-editable manifest/checksum/kind files. Missing goldens or trees, duplicates, empty cohorts, absent gates or
   mismatched provenance fail the run; no filtering may shrink the expected cohort. A corpus/golden transition
   in the same PR needs its own explicit owner-reviewed expected-cohort transition.
   Required gates mean only those applicable under the unchanged spec: below-threshold kinds remain report-only.
5. The current A1 reporter can print `FAILS` and return success. Add a typed aggregate verdict and strict CI exit
   without grepping text or changing normal report callers, metric math or thresholds. Tests must force an A1 gate
   failure and observe nonzero status. Bind all CI proof to the actual checkout/run/attempt. Held-out remains P9.

## O-10 loading and trust

The product startup layer reads the owner's `settings.json` once from the approved home/`PROVEMAP_HOME` location;
the engine accepts validated values and never reads settings. Missing file uses defaults. A present unreadable,
oversized or invalid file fails before writer/database activity. No repository configuration, merge layers, live
reload or schema-URL fetching. Evaluation supplies defaults explicitly and ignores the user's file.

Use typed `serde_json` decoding with defaults, unknown-field rejection at every level, duplicate rejection including
`$schema`, exact numeric types/units and checked size/duration conversions. Avoid a permissive `Value` preparse.
Generate editor schema with the already-planned `schemars`; test schema/runtime agreement. Errors identify key and
constraint without echoing the user's settings contents. `$schema` is optional editor metadata only.

Proposed trust policy: resolve an absolute local owner-selected directory, refuse repository-sourced settings
including aliases, and refuse reparse traversal. Define how an explicit override inside a worktree is refused;
the repository cannot become trusted merely through an environment override. No configuration is written by setup.

## Inventory to freeze with the approved revision

This is the identified baseline inventory, not a claim that every inline limit has been enumerated. The approved
schema requires a completed source/caller inventory and concrete allowed ranges for every operational key.
The [source-backed companion inventory](settings-limit-inventory.md) records the proposed keys, current units and
caller coupling, including distinct byte thresholds, declaration sentinels and project-reference limits.

| Group | Implemented baseline / source |
|---|---|
| Source admission | 4 MiB source cap (`confine`/`discover`/`look`); 8 KiB binary probe (`index`) |
| Input text | 64 KiB config/ignore/exclude thresholds; inventory each separate caller and byte unit |
| Parse/extract | 10 s deadline; 128-depth Rust/TS walks; Rust path links 32; 16 MiB worker stacks |
| Resolution | Work 4,096 / nesting 64; TS chain/declaration/candidate bounds and extends 64 need key-by-key inventory |
| Ambient scan | 1,000,000 entries, 200,000 files, 1 GiB total, 32 MiB/file, 30 s per unread entry |
| Scheduling | 50/300/1,000 ms, quick paths 8, sweep 10 s, stop poll 100 ms; proposed queue bounds above |
| Workers/batching | logical cores minus one clamped to 1..8; 64 MiB read batch plus at most one source file |
| Storage tuning | 32 MiB writer page cache; 32 cached statements; 5 s BUSY; 64 MiB checkpoint/journal target |
| Implemented answers | wait 0..2,000 ms, 16 freshness paths, 10 ms poll; confined per-file cap still applies |
| Future consumers | Architecture rehash, tokens, pages, depth and hook output limits: not yet active in stub main |

Acceptance targets, such as 100 ms hook p95 or A3/A4 limits, are gates and never configuration knobs. Schema/format
versions, grammar/language facts, identifier spellings and Windows attribute bits remain definitions. All tuning,
graph-content limits and answer limits are classified under D-030; no operational literal is silently exempted.
Future consumer keys must either be explicitly approved in the schema or introduced with that feature, not accepted
while ignored. Proposed safety-sensitive ranges initially retain existing hard ceilings; any larger envelope needs
its own evidence and explicit owner approval. Validate quick <= quiet <= max_delay, defaults within maxima, ambient
files <= entries and per-file <= total, and checked aggregate allocations.

## Identity and implementation order

Canonicalize effective graph settings after defaults in a versioned stable typed order, domain-separated from schema,
extractor and resolver versions. Keep the existing BLAKE3 directory convention and persist the full canonical identity
and effective graph settings in metadata. A mismatch is an explicit incompatibility outcome for readers and
writers before corruption/reset code can erase or replace a different identity. Omitted/explicit defaults and key order yield the same identity. Tuning
and answer settings reuse the graph; graph settings/component changes select another identity and full initial build.
Recommended A→B→A policy for approval: independently reconcile the reused A store with a forced complete hash sweep
before serving it current, gating cached reads with persisted startup health; never delete the old identity's data.
This retains the explicitly declared cross-process snapshot visibility boundary above. Metadata mismatch fails closed.

Before implementation, settle and review: the complete key/range inventory, settings trust/reparse behavior, queue
capacities and restart policy, trusted CI manifest/golden wiring and cold-run limits, and A→B→A semantics. Then
prepare the exact intent/spec/plan/architecture revision, obtain owner approval and independent re-review. Land
O-8/O-10 before P4d. Correctness repairs, safe cleanup and current-head CI preparation continue while this proposal
is reviewed; formal timing environment preparation remains separate from development.

Primary references: [Rust channels](https://doc.rust-lang.org/std/sync/mpsc/fn.channel.html),
[nonblocking bounded sends](https://doc.rust-lang.org/std/sync/mpsc/struct.SyncSender.html),
[Serde field policy](https://serde.rs/container-attrs.html),
[SQLite WAL growth](https://www.sqlite.org/wal.html),
[journal size limit](https://www.sqlite.org/pragma.html#pragma_journal_size_limit).
