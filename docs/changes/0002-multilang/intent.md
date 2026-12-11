# 0002-multilang — Intent

Status: **approved** (revision 2, 2026-12-11; approved with the change's revision-4 record set — see status.md)

## Goal

Give AI coding agents one verifiable graph per repository that covers **every language detected in it** and maps the
repository's documents to the code they describe, with answers that are proven where a rule proves them, honest
where it cannot, identical after incremental update, full build or deleting the graph and rebuilding it, and
measurably faster than CodeGraph and graphify on every comparable task, on Windows.

## Why

0001-poc proved proof-based resolution for Rust and TypeScript/TSX on single-language corpora, but the indexer takes
exactly one extractor, so a repository that mixes languages cannot be indexed; Markdown, T-SQL and queries are not
built; and only Rust has seeded incremental-equals-full coverage. Most engineering time since went into one watcher
optimisation (revision 15 and amendment A1), whose tests now dominate run time while its acceptance is still open.
The owner's direction on 2026-12-11 (status.md Log): build the multi-language map, document-to-code mapping and
queries first; freeze revision 15/A1 and compare it against main before deciding its fate; test in tiers; work in
small vertical slices.

Upstream re-examination (2026-12-11, CodeGraph v1.6.7 and graphify 0.9.129 read from source, not run): both already
put several languages into one graph per repository, and graphify already links Markdown to code and extracts
T-SQL-flavoured SQL. Breadth is therefore not a differentiator. provemap's identity is what neither does:

- **Verifiable answers:** every relation is `resolved` only by proof, otherwise `candidate` or `unresolved` with a
  reason; every answer names the graph version it read.
- **Rebuild identity:** incremental update, full build and delete-and-rebuild give the same semantic graph, checked
  per language in CI.
- **Documents that stay true:** document-to-code relations by proof, and `drift` lists references that broke.
- **T-SQL, Windows and local only:** T-SQL catalog-level resolution and TypeScript → T-SQL; Windows first; no network,
  telemetry or LLM at run time.

## Users and impact

- The owner's work with Claude Code and Codex on repositories that mix Rust, TypeScript, T-SQL and Markdown, and on
  repositories in languages provemap has no proof rules for yet (they still get an honest partial map).
- No change to the analysed repositories: provemap writes nothing into them unless a root is explicitly opted into
  the in-repository data mode (R14).

## Requirements

R1–R9 of [0001-poc](../0001-poc/intent.md) carry over unchanged, except R7, which R10 replaces.

| ID | Requirement |
|---|---|
| R10 | Languages by capability tier: every discovered file is assigned a language or `unknown`, and each language has a declared tier — 0 detected only, 1 symbols (definitions and references by name, never `resolved`), 2 proof rules (`resolved` allowed). Rust and TypeScript/TSX are tier 2 now; Markdown, T-SQL and TypeScript → T-SQL become tier 2 in this change. Status reports the tier and counts per language. |
| R11 | Mixed repositories: one graph and one `graph_version` per root, partitioned by language inside one store; a change in one language re-resolves only the sites its rules can reach, and a relation between languages exists only through an explicit cross-language rule. |
| R12 | Rebuild identity: deleting a root's graph data and rebuilding from the same bytes gives the same canonical semantic dump as the incremental graph and a fresh full build, whatever the enumeration order or thread count. |
| R13 | Speed and memory: on every comparable cell of a registered matrix (language × corpus × operation), provemap beats each compared tool separately by the margins in spec B7, with no loss of correctness; memory is measured first and then capped (spec B8). |
| R14 | Graph data is never tracked by git: by default it lives outside every analysed root and outside any discoverable git worktree; a root may opt into one owned in-repository directory that ignores itself and is admitted only when the git index shows nothing tracked under it. |
| R15 | Fast feedback: a pull request's required checks finish within 10 minutes; longer obligations run in named tiers and are never dropped silently. |

## Decisions this change relies on

Accepted: D-001 to D-031. Proposed with this intent: D-032 to D-038 ([decisions](../../decisions.md)).

## Limits

- Tier 1 never produces `resolved`. No tier-1 language is added before S9; each later one that needs a new grammar
  crate is an owner question (a new direct dependency).
- No cross-repository graph, no LLM, embeddings or visualisation; no runtime grammar download or repository-supplied
  plugin.
- Revision 15/A1 is frozen, not deleted: its branch and evidence are kept, and 0001's open items are carried
  (status.md, Carried from 0001). This change neither closes nor weakens any of them.
- Windows is the only supported platform.

## Done when

Every acceptance criterion in [spec.md](spec.md) passes on Windows with recorded evidence, and the owner accepts the
report.
