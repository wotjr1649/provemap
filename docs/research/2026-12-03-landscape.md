# Research note — 2026-12-03

Static research behind provemap's design: primary sources were read; nothing third-party was installed or run.
Facts can drift; re-check versions before relying on them.

## 1. CodeGraph (colbymchenry/codegraph)

- TypeScript/Node with an optional Rust napi kernel (tree-sitter 0.25) and a WASM fallback; MIT; v1.6.7 on
  2026-11-30; about 79k stars. SQLite (WAL, FTS5) in `.codegraph/`.
- One main MCP tool (`codegraph_explore`) returning source, call flow and impact; Claude Code `UserPromptSubmit` hook
  and, since v1.6.7, a Codex prompt hook.
- Watcher on `fs.watch` (ReadDirectoryChangesW on Windows): 300 ms quick path for one or two files, 2 s default.
  The published "save to graph update about 0.3–0.4 s" numbers are for a 4,400-file project and the
  27,000-file Swift compiler; the machine is not stated and it measures sync work, not save-to-answer.
- Resolution is heuristic name matching with ranking. Its own drift study (`docs/benchmarks/index-drift-cg33.md`)
  found 4.3% of edges differing between a long-running incremental index and a rebuild; after fixes, an 80-commit
  replay still left 361 differing edges. Answers carry no graph version; freshness is a per-file hash check.
- Benchmarks: 7 repositories, one question each — fewer tool calls, tokens and cost; no edge-precision metric.

## 2. Graphify (Graphify-Labs/graphify, PyPI `graphifyy`)

- Python, py-tree-sitter, networkx, a JSON graph file; Apache-2.0; 0.9.125 on 2026-12-02; about 156k stars;
  roughly 291 versions in 8 months.
- Deterministic AST pass for code; a separate LLM pass for documents, PDFs, images and media.
- Edge labels EXTRACTED / INFERRED (the README shows these two; AMBIGUOUS appeared in an earlier read of its docs); fail-closed receiver rules; Leiden communities; `GRAPH_REPORT.md`;
  shrink guard; about a dozen MCP tools; Claude `PreToolUse` nudges, Codex through AGENTS.md.
- Accuracy evidence is thin (a manual check of 12 edges); open issues report missing inheritance edges. Windows
  advisories were fixed in 0.9.115.

## 3. RelateDB (relatedb/relate)

- "Relate by Neo4j": Rust, Apache-2.0, embedded graph database with Cypher 25; public since 2026-11-04, v1.5.0 on
  2026-12-01; about 700 ADRs; breaking changes after 1.0.
- Whole graph in RAM; WAL plus Parquet checkpoints; MVCC with a commit-sequence bookmark returned by writes only.
- A second process reads through `--read-only=live`, polling the WAL every 50 ms (ADR-0306) with a full in-memory
  copy; an earlier read of its code suggested it may apply frames before the writer syncs them (not confirmed). Open issue #1163: two-hop queries slow down sharply on nodes with 256 or
  more outgoing edges.

## 4. Storage decision and RelateDB revisit triggers

SQLite (rusqlite, WAL) gives one-transaction writes of relations plus `graph_version` and snapshot reads with no extra
process. Revisit RelateDB when any of these holds: reads expose the snapshot or commit id they saw, or follower reads
are bounded by durable commits; six months of releases without breaking changes in minors; our measurements show
recursive SQLite queries over budget at 1M edges; Windows CI covers follow mode and the hub-node planner issue is
fixed; measured memory per 1M edges fits with two reader processes. Not chosen: SurrealDB (BSL licence, wall-clock
version queries), Kuzu (archived), CozoDB (dormant), sled (stale).

## 5. Microsoft Execution Containers (microsoft/mxc)

- MIT; v1.1.0 on 2026-11-15; ProcessContainer backend; Rust crate `mxc-sdk` and `wxc-exec.exe` CLI.
- Needs Windows 11 24H2/25H2 build .9278 or later; the development machine was below it on 2026-12-03.
- Required telemetry in routed builds; building from source with an empty `MXC_TELEMETRY_COMPONENT_PATH` makes an
  unrouted build. Its source sets only kill-on-close on the job object (CPU and memory limits are open requests), and
  an open issue reports ordinary named pipes failing inside the container, so CodeGraph's daemon would need its
  no-daemon mode. Both from an earlier source read; re-check before P11.
- Use: development and evaluation harness only (CodeGraph comparison; rust-analyzer on untrusted corpora).
  2026-12-06: the CodeGraph comparison no longer needs MXC (D-028).

## 6. Oracles and resolution

- Rust: rust-analyzer `scip` CLI emits definitions and occurrences but always runs build scripts and proc macros
  (issue #23710), so it is used only on trusted corpora; `ra_ap_*` crates are too unstable to embed.
- TypeScript: TypeScript 7.0 shipped on 2026-07-08 without a programmatic API (promised for 7.1); `tsc --lsp` serves
  definition and references; scip-typescript still depends on TypeScript 6. `oxc_resolver` handles module resolution
  including tsconfig `paths`; `oxc-project/tsrs` (a Rust port of the TypeScript checker) is pre-release.
- T-SQL: SQL Server catalog views (`sys.sql_expression_dependencies`, `sys.dm_sql_referenced_entities`) as ground
  truth; DacFx/ScriptDom as a secondary oracle. The owner's `tree-check` crate extracts literal dynamic SQL with an
  offset map.
- TypeScript → T-SQL: no prior art found; mssql, tedious, Prisma raw, knex.raw and sequelize.query patterns.

## 7. Markdown and document graphs

- tree-sitter-md 0.5.4 was evaluated locally on 2026-12-03 (raw data not in this repository): block structure agreed
  with CommonMark on 99.1% of spec examples, inline parsing on only 94.9–96.5%; emphasis was wrong in 1.7% of Korean
  files; a 40 KB pathological input ran over 30 s and a deeply nested 64 KB input overflowed a 1 MiB stack. Hence
  comrak, byte positions and the parse limits in the architecture.
- comrak 1.3.0 (BSD-2-Clause): byte-based source positions by default, `cjk_friendly_emphasis` option, a hidden
  anchorizer. provemap writes its own slugger and pins it with headings rendered by GitHub.
- Closest prior art: sjarmak/livedocs (Go, tree-sitter claims in SQLite, MCP drift tools) and getmaat/maat
  (front-matter `related_code` plus git history). lychee (Rust link checker) is a design reference, not a dependency.
- Same-concept projects to watch: `verigraph` (PyPI, "a code knowledge graph where every edge is correct"),
  `TaoMachina/truemap`, `kyanosq/groundgraph`.

## 8. Platform facts used by the plan

- MCP: stable revision 2026-07-28 (stateless, `server/discover`); rmcp 3.12.1 serves it and 2025-11-25. Claude Code
  negotiates the newer revision on recent versions and keeps the older one; Codex pins rmcp 3.6.0 in its client.
- Claude Code: tool definitions load on demand; server instructions are cut at 4,096 characters; `anthropic/alwaysLoad`
  and `anthropic/maxResultSizeChars` tool metadata; hooks' `additionalContext` capped at 10,000 characters;
  exec-form hooks need a real `.exe` on Windows.
- Codex: `[mcp_servers.NAME]` with per-tool `output_token_limit` and approval modes; `hooks.json` trusted through
  `/hooks`; file edits arrive as `apply_patch`.
- Evidence on retrieval: source slices beat summaries; agents often skip graph tools without a hook nudge; dense
  embeddings show little advantage over a fair lexical baseline for code navigation.

## 9. Lessons from code-map-memo (discarded)

Worth keeping as ideas: resolved/candidate/unresolved with reasons; version and coverage fields in every answer;
cursors bound to a version; output caps; oracles fixed before implementation. Costly and not repeated: evidence and
retention machinery unrelated to the requirements, schema migrations for a derived cache, and full-snapshot rescans
without incremental updates.
