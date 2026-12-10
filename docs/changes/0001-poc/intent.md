# 0001-poc — Intent

Status: **approved** (revision 6, 2026-12-03; see status.md for the approval record)

## Goal

Prove that a local Rust engine can give AI coding agents a graph of code and Markdown documents that is **correct
before complete**, **verifiable** (every answer names the graph version it read) and **current within about a second
of a file save** on Windows, for Rust, TypeScript/TSX, T-SQL and Markdown, including TypeScript → T-SQL and
Markdown → code relations, served to Claude Code and Codex over MCP.

## Why

Existing tools (CodeGraph, Graphify; see the [research note](../../research/2026-12-03-landscape.md)) answer from
heuristic name matching, cannot say which graph version an answer came from, and either measure or show drift between
incremental updates and full rebuilds. Neither connects developer documents to code deterministically, and neither
treats T-SQL as a first-class language. provemap's value depends on doing exactly these things, so the proof of
concept must measure them before anything else is built.

## Users and impact

- The owner's own work with Claude Code and Codex on Rust, TypeScript, T-SQL and Markdown repositories on Windows.
- Agents use fewer file reads and greps for structural questions, and can list documents that point at files,
  headings or symbols that no longer exist (the `drift` tool).
- No change to other repositories. The owner's grammar repositories are consumed by pinned git tags, unmodified.

## Requirements

| ID | Requirement |
|---|---|
| R1 | Correct relations first: `resolved` only when proven; otherwise `candidate` or `unresolved` with a reason. |
| R2 | Freshness: file save to first correct answer measured as p50/p95 on Windows; target about 1 s for a single-file edit. |
| R3 | Verifiability: answers name the `graph_version` they read; relations and version commit in one transaction; snapshot reads during writes. |
| R4 | Incremental equals full rebuild, checked by a differential test in CI. |
| R5 | Agent usability: at most four read-only MCP tools, token-budgeted output, hooks for Claude Code and Codex. |
| R6 | Windows-native single binary, local only, no telemetry, no Node or Python runtime. |
| R7 | Languages: Rust, TypeScript/TSX, T-SQL, Markdown; TypeScript → T-SQL and Markdown → code relations. |
| R8 | Safety: read-only MCP, path confinement, bounded parsing, repository text treated as untrusted data. |
| R9 | Maintainability: small codebase, deterministic output, accuracy measured against oracles. |

## Decisions this change relies on

Owner decisions: D-001 to D-010. Design decisions to be approved with this intent: D-011 to D-024
(see [docs/decisions.md](../../decisions.md)).

## Limits

- Not a type checker: method calls on values stay `candidate` unless a rule proves the receiver.
- No LLM, embeddings, visualisation, framework routes, synthesized callback edges or cross-repository graphs.
- Markdown covers links, anchors, paths and symbol mentions; code-to-document citations, decision-record links and
  fenced examples are deferred.
- Windows is the only supported platform; Linux and macOS only need to compile.
- Rust resolution is measured on code without build scripts or proc macros; method calls stay `candidate`.
- TypeScript → T-SQL resolves only `mssql` and `tedious` calls whose receiver is proven inside the file.
- No releases or registry publishing in this change.
- Oracle runs on untrusted Rust code wait for MXC (D-008, plan step P11). The CodeGraph comparison runs under D-028
  and needs no MXC.

## Done when

All acceptance criteria in [spec.md](spec.md) pass on Windows with recorded evidence, and the owner accepts the
evaluation report.

## O-5 amendment — approved revision 12

This amendment was approved by the owner at proposal commit `3d197c1`, as recorded in status.md on 2026-12-09,
with architecture section 13 and o5-design.md. Implementation requires the post-approval independent re-review.
All other requirements remain unchanged.

- **R1:** Resolution proofs refer to the named graph snapshot. A published snapshot with committed transient
  unavailable inputs withdraws the extractor's proofs as unresolved/input_pending. A retained graph under unknown
  discovery is historical only and is not advertised as current by structural tools.
- **R3:** Graph facts and their committed unavailable set are versioned together. Scheduled work and discovery
  health are unversioned but read with the graph in the same transaction. Reached is per requested input/min_version,
  not global completeness; discovery_pending prevents a current structural answer. SQL COMMIT publishes a version;
  synchronous=NORMAL does not promise stronger power-loss durability.
- **R4:** Complete admitted readable inputs require byte-identical incremental and full graphs. An incomplete read
  is not a successful full build: unexpected incompleteness fails an ordinary acceptance run, rather than being
  excluded. Fault tests assert unavailable-state behavior and require full equality after recovery on the same bytes.
- **R8:** Preserve confinement and permanent refusal behavior; distinguish transient input I/O and cooperative parse
  cancellation from successful empty extraction. Retry only the defined recoverable cases. Native/abort/FFI failures
  remain fatal; no new process isolation, network access, dependency or host setting is introduced.

## Watcher queue amendment — approved revision 13

The owner approved exact proposal `53b76480acd72297fd12eb536143e101ddde95bb` on 2026-12-09 (status.md), including
the intent/spec/plan/architecture amendments and [watch-queue-contract.md](watch-queue-contract.md). Independent
post-approval review of these applied records precedes implementation. Revision 12 otherwise remains in force.

After the bounded A1 verdict repair, bound watcher-owned event/path debt and recover event loss conservatively.
Incremental facts must still equal an independent full rebuild. Other development and report-only preliminary
measurements continue; formal gates and their venues remain unchanged. The new watcher-global recovery obligation
is an explicit exception to R3's ordinary per-request reached behavior: minimum-only and freshness requests cannot
report reached while that obligation is set. Other O-5 per-path semantics remain unchanged. This is a queue-only
amendment; O-8/O-10's remaining settings ranges and identity work do not block it or become implicitly approved.

## Store admission amendment — approved revision 14

The owner approved exact proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae` on 2026-12-09 (status.md), including
the intent/spec/plan/architecture/queue-contract amendments in
[watch-store-admission-revision14.md](watch-store-admission-revision14.md). Independent review of the applied records
precedes S1 implementation. Preserve existing main-DB/WAL contents and the immutable label before compatibility
admission. Only after matching provenance and an existing regular main pass the pre-SQLite guards may SQLite
manage coordination sidecars during read-only admission. This narrowly replaces revision 13's pre-meta no-write
promise and strengthens journal-inclusive legacy/orphan preservation guards. Other work and formal gates remain.

## Watcher path identity amendment — approved revision 15

The owner approved exact proposal `3b06cc3d34d9d444ba102e5b02307a097422cc19` (file SHA-256 `6a9491c8bb886d4b05f406b91d85def046c15f58c10cf05bb8382963d3a9012d`)
on 2026-12-10 (status.md) and, after the assessment delivered the same day, selected applying its records with
independent applied-record review before code. The complete [watch-path-identity-revision15.md](watch-path-identity-revision15.md) is normative; its
file stays byte-for-byte frozen, including its historical pre-approval status line. Preserve native event
provenance through path admission, actual byte reading and transactional completion. A present-day name or an
equal file ID alone is not historical identity. An ordinary verified file removal or rename keeps its applicable
stat/target handling without silently forcing every file's bytes. Unknown content identity, including name-only
input that could be an 8.3 alias, keeps conservative recovery and claims no native guarantee. Every existing
correctness and performance gate remains. Revisions 13 and 14 stay in force except where this amendment says so.

Amendment A1, [watch-path-identity-revision15-a1.md](watch-path-identity-revision15-a1.md), approved by the owner on
2026-12-10 (status.md, with its exact file SHA-256), amends revision 15 only in the clauses its section 9 lists.
Revision 15's file stays byte-for-byte frozen. Under A1, a non-mapped native duty whose own name is proved absent by its
typed observation is covered by that absence. Any doubt remains full recovery, and no duty is covered by another path's
read.
