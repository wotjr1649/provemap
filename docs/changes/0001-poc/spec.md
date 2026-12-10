# 0001-poc — Spec

Status: **approved** (revision 6, 2026-12-03; see status.md for the approval record). Implements [intent.md](intent.md). Contracts are owned by
[docs/architecture.md](../../architecture.md).

## Venues

Every result is recorded in the evaluation report with the commit, corpus pins and tool versions.

- **CI:** GitHub Actions `windows-2025` (Windows Server). Runs everything that compares against committed files.
- **Development machine:** the owner's Windows 11 x64 machine (NTFS). Runs what needs real hosts, long runs, oracle
  tools or stable timing. The report records a machine class (cores, memory, disk type) and whether real-time antivirus
  scanning was on, not identifying details.

## Acceptance criteria

| ID | Criterion | Venue | Requirement |
|---|---|---|---|
| A1 | **Resolution quality** for Rust, TypeScript/TSX and T-SQL against the oracle goldens (contract below), per language and gated kind: precision of `resolved` edges ≥ 0.99 with a Wilson 95% lower bound ≥ 0.98; resolved recall ≥ the floor (Rust 0.50, TypeScript 0.60, T-SQL 0.80); candidate coverage (the oracle target is the resolved target or in the candidate set) ≥ 0.85; mean candidate-set size ≤ 3. A `resolved` edge counts as wrong when the oracle gives another target, an external target or no target at a covered site. Edges that are `unresolved` with `ambiguous_name` count as misses. The same gates apply to each language as a whole; a language's held-out part must hold at least 2,000 oracle edges at covered sites, checked from the oracle output before provemap's held-out run (the owner adds corpora if fewer), and a run that then yields fewer than 1,000 `resolved` edges counts as failed; and a kind is gated individually only with at least 1,000 `resolved` edges there (the Wilson bound cannot reach 0.98 with fewer than about 190 edges even without errors); smaller kinds are reported. Rust method-call sites are excluded from Rust's recall and coverage denominators and reported separately; precision counts every `resolved` edge. Gated Rust kinds: `imports`, `type_ref`, `implements` and path-qualified `calls`; method calls are reported separately. For T-SQL, `table_read` and `table_write` are compared together as `table_use`. **Held-out:** each language's corpus list, including the held-out third (chosen by corpus-id hash), is frozen before its extractor is written. Held-out goldens are generated only at P9; until then only the corpus list and tree digests are committed. At P9 the harness prints aggregate metrics only for the held-out part; per-edge results are written after the A1 decision is recorded. Acceptance is decided on the held-out part. Each language's held-out run happens once; its result, pass or fail, stays in the report. A failed run consumes that held-out part, and a retry needs new held-out corpora chosen by the owner. Corpora added to reach a minimum are chosen by the owner and fixed before the run. Each language's corpus entries are merged before that language's first extractor pull request. The floors may only be lowered by an owner-approved spec revision. Rust results describe corpora without build scripts or proc macros; the share of `macro_unexpanded` sites on the owner's own Rust repositories is reported. | CI | R1, R9 |
| A2 | **Incremental equals full:** for one corpus per language, 1,000 seeded edit scripts (architecture §11) leave the incremental dump byte-identical to a fresh full build's dump after every operation. The invalidator mutation test passes. CI runs 50 seeds per PR on small corpora (at most 300 files each); the development machine runs all 1,000 seeds on the full corpora before acceptance. | CI + dev | R4 |
| A3 | **Freshness** on a pinned mixed corpus of about 5,000 files (composition recorded): over at least 200 edits per variant, save-to-first-correct-answer p95 ≤ 1,000 ms for single-file in-place saves, ≤ 1,500 ms for five-file edits and for atomic rename-saves; common-name fan-out edits are reported. With watcher events suppressed, answers become correct within 11 s through the periodic sweep. *First correct answer:* the harness, acting as an MCP client, writes and closes the file(s) at t0, then polls `relations` every 10 ms; t1 is the first response whose edges equal the expected edges and whose `pending.files` contains none of the edited files. | dev | R2 |
| A4 | **Consistency:** (a) a writer commits at least 2,000 versions while four readers query continuously; no answer mixes versions (each test version has a checksum readers verify); every answer carries `db_epoch` and `graph_version`; with `min_version` or `fresh_paths` an answer is never older without `reached: false`; the WAL stays below 256 MiB. (b) Two `serve` processes on one root: one writes, one reads; after the writer is killed the other takes the lease within 3 s and versions continue in the same `db_epoch`. (c) Two builds with different engine ids on one root use separate directories and never rebuild each other. | CI | R3 |
| A5 | **Scenario:** two Rust functions with the same name in different modules; a file switches `use a::f as g` to `use b::f as g`, saves, then deletes the call — once with the import and call in one file, once with the import re-exported from another module. After each save the old edge is gone, the new edge points at the right definition and name span, and the dump equals a full build. | CI | R1, R4 |
| A6 | **T-SQL:** on the comparable edge set (contract below), `resolved` object dependencies agree with SQL Server's catalog with precision ≥ 0.99 and resolved recall ≥ 0.80, over at least 1,000 comparable object edges, with at most 10% of each corpus's batches skipped by the deployment rules; at least 20 literal dynamic SQL cases yield `candidate` with `dynamic_sql_literal` and at least 20 variable-built cases yield `unresolved` with `dynamic_sql_variable`. Edges outside the comparable set are reported by kind. | CI | R1, R7 |
| A7 | **TypeScript → T-SQL:** on a labelled set with at least 20 cases each for mssql and tedious and 10 each for Prisma raw, knex.raw and sequelize.query, plus at least 20 failure cases (cross-module receivers, interpolated identifiers, unknown procedures), every edge has the labelled status and reason. Labels are written before the extractor code and checked by a separate read-only reviewer. Recall of `resolved` calls on the node-mssql test suite is reported. | CI | R1, R7 |
| A8 | **Markdown:** on a labelled set with at least 200 expected-`resolved`, 50 expected-`candidate` and 50 expected-`unresolved` cases, precision of `resolved` document edges ≥ 0.98 and every expected-`unresolved` case is not `resolved`. Drift: at least 100 injected cases (20 each: renamed file, removed heading, renamed heading, deleted definition that is the last segment or the object of a mention of the first three shapes in architecture §7, line beyond end of file) plus at least 20 real commit pairs replayed from the corpora; `drift` finds the broken references with recall ≥ 0.95 and zero false alarms on unchanged documents; the classes provemap cannot detect (architecture §7) are listed in the report. Heading anchors equal GitHub's for 100% of a golden set of at least 100 synthetic headings including Korean, mixed scripts, punctuation, emoji, duplicates and empty headings, taken from this repository's synthetic heading file rendered by the GitHub contents API (HTML media type), with the date recorded. Labels are written before the extractor code and checked by a separate read-only reviewer; at least 50 of the expected-`resolved` cases come from real documents (this repository and a pinned open-source repository). | CI | R1, R7 |
| A9 | **Hosts:** the Claude Code plugin loads with `--plugin-dir`; `tools/list` shows exactly the four tools, each with `readOnlyHint: true`; the tools answer within the budgets and page sizes of architecture §10; `explore` returns the queried definition at rank 1 for at least 95% of 200 sampled exact qualified-name queries; the hooks run; the Codex configuration from `host-config codex` and its hooks work after `/hooks` trust; hook p95 ≤ 100 ms and output ≤ 1,000 characters with no repository-derived text; a client on MCP 2025-11-25 and one on 2026-07-28 both get correct answers. | dev (host runs) + CI (protocol tests) | R5 |
| A10 | **Safety:** the confined module and every caller (discovery, `gitdir:`, ignore files, `oxc_resolver`'s file system, Markdown path lookups, re-hashing) reject UNC and device paths, symlinks, junctions, 8.3 aliases, alternate data streams, reserved device names and trailing dots or spaces, with a test per caller; absolute and UNC import specifiers and `tsconfig` `extends`/`paths` are `outside_root`, and UNC or device `gitdir:` targets are refused; cloud placeholders are skipped without being opened; automatic root detection without a `.git` ancestor, drive roots and the profile directory are refused; a worktree's outside `gitdir:` is read only for `HEAD` and `commondir`; the escaping set of architecture §10 is tested on every repository-derived field; each limit in §10 has a test that exceeds it and stops within it; reader connections reject writes; the product crates contain no banned crate or `std::net`/`tokio::net` use; a `serve` process running the full tool suite owns no TCP or UDP endpoint. Tests that need administrator rights or a cloud-synced folder run on the development machine. | CI + dev | R8, R6 |
| A11 | **Licences, supply chain and build:** `cargo deny check licenses sources` passes with the licence allow-list MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, CC0-1.0, ISC, Zlib, Unicode-3.0, Unicode-DFS-2016, BSL-1.0 and Unlicense, `unknown-git` and `unknown-registry` denied, and git sources limited to the three grammar repository URLs; the grammar dependencies use `rev` commit SHAs in `Cargo.toml` and CI builds with `--locked`; lockfile changes list each new or changed package with its publication date in the pull request (D-023 applies); third-party notices are generated from every `Cargo.lock` package's own licence files, shipped next to `provemap.exe`, and regenerated and diffed by CI; `provemap.exe` links the C runtime statically and `dumpbin /dependents` (in an MSVC developer environment) shows no `VCRUNTIME` or `MSVCP`. | CI | R6, R9 |

## Oracle contract

Goldens live in `eval/goldens/<language>/<corpus>.jsonl`, one JSON object per oracle edge, with a header line
recording corpus repository and commit, oracle tool and version, platform and generation date; their SHA-256 sums are
in `eval/goldens/SHA256SUMS`. Corpora come only from the reviewed allow-list (plan §Inputs). Held-out goldens are
generated at P9 (see A1).

- **Edge identity:** `(site path, site start byte, site end byte) → (target path, target name-span start, target
  name-span end)` for Rust and TypeScript, in UTF-8 byte offsets (LSP UTF-16 positions and SCIP line/character
  positions are converted using the file text after removing a BOM; provemap spans are also relative to the BOM-less
  text); `(referencing object, referenced object)` with schema-qualified names
  for T-SQL.
- **Covered site:** a site at a node type of a handled kind. At covered sites, an oracle answer of "external" or
  "none" is a real answer: a `resolved` edge there is wrong.
- **Kind of an oracle edge:** from the tree-sitter node type at the site with the table provemap uses (call position
  → `calls`, import/use → `imports`, type position → `type_ref`, `impl … for` / `implements` → `implements`,
  `extends` → `extends`, otherwise `references`); the table lives in `eval/kinds.toml`, is fixed in P0, and changes only with the owner's approval (D-023).
- **Recall denominator:** all oracle edges at covered sites, whether or not provemap extracted the site, so skipping
  sites lowers recall.
- **Rust:** `rust-analyzer scip` on reviewed corpora that have no non-standard-library dependencies, no build scripts
  and no proc macros, run offline with an empty `CARGO_HOME`; occurrences without the definition role are sites; the
  target is the definition occurrence of the same symbol.
- **TypeScript:** `tsc --lsp --stdio` (TypeScript 7, version recorded) answers `textDocument/definition` at every
  identifier at a covered node type; a provemap target is correct when it is in the returned set.
- **T-SQL:** a development-only .NET runner in `eval/oracles/tsql-catalog/` (Microsoft.Data.SqlClient and ScriptDom,
  NuGet lock file, outside `cargo deny`), run on the development machine, creates a fresh LocalDB instance per corpus
  and deletes it afterwards. It classifies each `GO`-separated batch with ScriptDom and deploys only an allow-list:
  `CREATE`/`ALTER` of `SCHEMA`, `TYPE`, `TABLE`, `VIEW`, `FUNCTION`, `PROCEDURE`, `INDEX`, `SEQUENCE` and `SYNONYM`,
  DML triggers `ON <table>`, and `SET` options — in the order schemas, types, tables, views, functions, procedures,
  triggers, retrying failed batches until no progress. A batch is deployed only if every statement in it is on the
  allow-list; every other batch is skipped and counted (decided by the oracle side only, never by whether provemap
  parses it), and a corpus with more than 10% skipped batches is excluded. It then reads `sys.sql_expression_dependencies` joined with `sys.objects` and `sys.schemas`.
  The **comparable set** is references with a non-NULL `referenced_id` from procedures, functions, views and DML
  triggers to procedures, functions, tables and views; provemap's site edges are lifted to the enclosing definition
  and compared on that set. A provemap `resolved` edge whose target is a deployed object but which is missing from the
  catalog counts as wrong; one at a site the catalog records with a NULL `referenced_id` (caller-dependent names) is
  counted as unverifiable, and unverifiable edges must stay below 5% of resolved T-SQL edges. Edges whose source or target object sits in a skipped batch are reported as "undeployed" and excluded from precision and recall. The oracle kind comes from the referenced object's type.

## Contracts

- Process model, root resolution, data directory, `db_epoch`, writer lease, confined filesystem access, identity,
  invalidation, storage protocol, edge model, reason codes, language rules, MCP tools and envelope, hooks, safety and
  limits: [docs/architecture.md](../../architecture.md) §2–§11.
- The evaluation report, `eval/reports/0001-poc.md`, lists every criterion with venue, inputs, result and failures.

## Preservation

New repository; nothing existing changes. The owner's grammar repositories are only consumed by pinned commits.

## Non-goals

As in [intent.md](intent.md) §Limits.

## O-5 amendment — approved revision 12

These qualifications to A1/A2/A4/A10 were approved by the owner at proposal commit `3d197c1`, as recorded in
status.md on 2026-12-09, with intent revision 12, architecture section 13 and o5-design.md. All numeric thresholds,
corpora, held-out restrictions and existing trust boundaries remain unchanged.

- **A1 and evaluation eligibility:** Before computing normal corpus metrics, assert persisted completion with the
  same graph snapshot. Unexpected queue/failed input, discovery_pending/rehash_owed, an unfinished first sweep or retryable
  files.parse_status is a failed run with retained inputs, not an omitted corpus or zero-fact pass. A legitimate
  TypeScript edge reason parse_error remains an ordinary resolver outcome, distinct from files.parse_status.
  This check applies only to consumers of a provemap graph, not independent rust-analyzer/tsc oracle generation.
- **A2:** On complete readable admitted inputs retain the existing seed counts, mutation checks and byte equality.
  Any unexpected incomplete normal run fails before comparing dumps. Additional fault-injection tests verify queued
  vs committed failures, historical discovery state, conservative proof withdrawal and recovery to an independent
  full rebuild; they do not replace any existing A2 gate or consume held-out inputs.
- **A4:** Read graph/committed failed set and live health in one transaction; versions name graph facts/proofs.
  Scheduled work/discovery health may change without a graph version, as explicitly reported. Never present a
  post-COMMIT maintenance error as rollback of that version. Confirm rollback before retrying pre-COMMIT BUSY.
  Existing WAL, snapshot, epoch and lease requirements stay; concurrent sampled O-9 observations alone cannot prove
  the hard WAL cap or satisfy a formal latency gate.
- **A10:** Add Windows faults for locked source/config/ignore/HEAD/package inputs, new and case-variant fresh_paths,
  continuous-event retry, parser cancellation/unwind and transaction/maintenance outcomes. Preserve current path,
  encoding, placeholder/reparse, deadline, result-budget and no-network checks; do not change host privileges or
  security settings to turn a failing fixture into a pass.

## Watcher queue amendment — approved revision 13

The owner approved exact proposal `53b76480acd72297fd12eb536143e101ddde95bb` on 2026-12-09 (status.md), together
with the intent, plan and architecture amendments. The resource, origin, recovery, visibility, store-admission
matrix and required-proof clauses of [watch-queue-contract.md](watch-queue-contract.md) are normative parts of
A2/A4/A10. Independent post-approval review precedes implementation.

- Bound retained ingress at 256 compact batches, 16 paths/16 KiB backing payload per batch; count producer and
  handoff reservations. Bound combined consumer path payload/copies at 4,096 entries/4 MiB, and independently bound
  durable watch-tagged debt at 4,096 rows/4 MiB including overlaps. These are watcher bounds, not process-memory gates.
- Preserve origins, other work and failures when collapsing watcher debt into persisted recovery. Known admission,
  forced full hashing and settled HEAD policy must complete before clearing recovery. Every ready-publication cut
  incorporates observed loss. Newer accepted FIFO events keep ordinary debounce behavior; cross-process visibility
  remains explicitly snapshot-based. Reached/status/structural outcomes follow the same-snapshot recovery gate.
- Preserve schema-2 stores and O-5's current-format startup corruption recovery. Schema component 3 and its
  immutable format-provenance label obey every state and error distinction in the store-admission matrix.
- Exercise every required-proof case in that contract, including origin overlap/promoted sweeps, consumer and
  durable overflow, BUSY, same-stat edits, HEAD refusal/I/O, ordinary/recovery commit cuts, reader gates and restart.
  Retain existing A1 thresholds, corpus/golden pins, A2 seeds/mutations, A4 consistency/WAL and Windows confinement.
  No oracle or held-out run is authorized; long-run resource diagnostics remain report-only.

## Store admission amendment — approved revision 14

The owner approved exact proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae` on 2026-12-09 (status.md). The complete
admission boundary, typed outcomes, persistent-content protection, limited SQLite coordination exception and
verification clauses of [watch-store-admission-revision14.md](watch-store-admission-revision14.md), reflected in
the [queue admission table](watch-queue-contract.md), are normative A2/A4/A10 criteria. Apply them with the matching
intent/plan/architecture amendments and independently review the applied records before S1 code. Every other
revision-13 resource/origin/recovery/freshness/visibility clause, existing gate and CI venue remains unchanged.

## Watcher path identity amendment — approved revision 15

The owner approved exact proposal `3b06cc3d34d9d444ba102e5b02307a097422cc19` on 2026-12-10 (status.md). The transport/support, roles and namespace
order, committed identity map and actual read, queue debt/publication/readers, bounds/compatibility and proof
clauses of [watch-path-identity-revision15.md](watch-path-identity-revision15.md) are normative A2/A4/A10 criteria, reflected in the
[queue contract](watch-queue-contract.md). Completion, Report, current structural reads and `read_fresh` read
effective health (admission OR stat OR full) in the same SQLite snapshot as their facts and version.
Amendment A1, [watch-path-identity-revision15-a1.md](watch-path-identity-revision15-a1.md), is normative for the clauses
its section 9 lists, and its regression 12 is an A2/A4/A10 criterion. Its new bound B_scan (65,536 entries per attempt)
adds a limit and relaxes none.
`Reader::read_min` keeps admission-only pending out of its reached result, as before, and reports reached = false
while stat or full recovery is pending, read in its final snapshot with epoch/version unchanged. Formal precision,
latency, A1/A2, seed budgets, corpus pins, the original physical-WAL workload (2,000 versions, four readers, strict
`< 256 MiB`), the Windows CI venue and every original capacity assertion remain unchanged; the metadata-only
physical-WAL workload is additional and does not replace it. No oracle, held-out run or formal timing is added.
