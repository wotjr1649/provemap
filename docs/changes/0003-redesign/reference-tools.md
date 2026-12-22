# Reference tools: goals, concepts, and what provemap takes

Read as source on 2026-12-22: CodeGraph v1.6.7 (`1dd70eb`), Graphify v0.9.132 (`2229fd5`), Spanner Code Graph
v0.1.19 (`4ef0fe2`; it has tags but no GitHub Release). Nothing from them was run. Paths are relative to each
repository. Vendor numbers are claims unless marked otherwise.

## 1. Summary

| | CodeGraph | Graphify | Spanner Code Graph (SpannerCG) |
|---|---|---|---|
| **Goal** | Hand the agent the exact code it needs in one call | A map of code, docs, SQL and media for agents and people | One shared graph for a whole team, no indexing per engineer |
| **Core bet** | An agent stops reading files when one answer is sufficient | A zero-setup graph plus agent instructions beats raw search | Index once in CI with compiler data, serve everyone |
| **Direction** | Fewer tools, denser answers, more dynamic flows | More inputs, more hosts, always-on product | Enterprise, many repositories, managed service |
| **Precision comes from** | Heuristics with ranking and hand-set confidence | Heuristics labelled EXTRACTED or INFERRED | SCIP edges over CodeGraph's heuristics |
| **Agent surface** | One listed MCP tool, `codegraph_explore` | Skill, CLI, 13 MCP tools, hooks | `explore`, plus `list_repos` when shared |
| **Languages** | about 36 | about 40, plus SQL, Markdown, config | the CodeGraph list; SCIP for 9 language groups |
| **Main weakness** | A resolver that grows without bound | Guessing patched from bug reports | Certainty hidden from the agent |

SpannerCG is a fork of CodeGraph: its LICENSE carries both copyrights and it keeps `codegraph-kernel/`. Treat it as
"CodeGraph plus SCIP plus a server", not as a third independent design.

## 2. CodeGraph

**Intent.** The maintainer optimises wall-clock time and tool calls, not tokens, and states the rule that shaped the
product: adapt the tool to the agent, do not try to change the agent (`AGENTS.md`, "Adapt the tool to the agent").

**Concepts**

| Concept | How it works | Where |
|---|---|---|
| Sufficiency | One call returns source grouped by file, the call path among the named symbols, and dependents | `src/mcp/tools.ts` |
| Structural ranking | Random walk with restart from the matched symbols, so a text-only match ranks low | `src/mcp/tools.ts:4515` |
| Budget allocation | Character budget by repository size, split per file by relevance | `src/mcp/tools.ts` |
| Identifier segments | `OrderStateMachine` is searchable by its words, without embeddings | `src/index.ts:2818` |
| Blast radius | Bounded reverse traversal, included without being asked | `src/graph/traversal.ts:635` |
| Synthesised edges | Callbacks, events and interface dispatch become labelled edges | `src/resolution/callback-synthesizer.ts` |
| Errors as guidance | One or two error results teach an agent to stop using a tool | `AGENTS.md` |

**Strengths.** The answer is designed around what makes an agent stop reading; changes are tested with agents;
failures are published.

**Weaknesses.** `name-matcher.ts` alone is 39,259 lines. Its own study found 4.3% of distinct edges wrong after
incremental sync (`docs/benchmarks/index-drift-cg33.md`). Its benchmark asks one question per repository and does not
score correctness. Telemetry is on by default.

**Take:** sufficiency, structural ranking, budgets, segments, blast radius, errors as guidance.
**Leave:** the name matcher, numeric confidence, two extractors kept in parity, telemetry, installers for 18 hosts, web UI.

## 3. Graphify

**Intent.** Orientation first: a first run gives a report, a graph and a query command. It guesses, labels the guess,
and fixes field reports quickly.

**Concepts**

| Concept | How it works | Where |
|---|---|---|
| Labelled edges | EXTRACTED (in the source) or INFERRED (derived); a path is as certain as its weakest hop | `graphify/export.py`, `graphify/serve.py` |
| Terse lookups | `callers`, `callees`, `importers`, `tests`, `outline` print `file:line` lines only | `graphify/terse.py` |
| Text cross-check | `callers` compares the graph with `rg` and lists call lines the graph missed | `graphify/terse.py:14` |
| Overview | Hubs, subsystems, cycles and gaps in one report | `graphify/report.py`, `graphify/analyze.py` |
| Rationale | `NOTE`/`WHY` comments and ADR or RFC citations become nodes | `graphify/extract.py` |
| Documents to code | Links, plus backtick mentions resolved only when unique or cited in the same section | `graphify/markdown_resolution.py:276` |
| Language table | A language starts as a table of node types and field names | `graphify/extractors/models.py:15` |
| SQL | Tables, routines, reads and writes; `GO` handled | `graphify/extractors/sql.py` |

**Strengths.** Time to first value, breadth, honest coverage notes, and lookups as cheap as `rg`.

**Weaknesses.** The "generic" engine is 17,849 lines of per-language branches. Ambiguity is usually dropped, not
shown. No precision suite was found; CI runs on Ubuntu only. For SQL, no `EXEC` call edge and no application-code link
were found.

**Take:** weakest-hop certainty, terse lookups, text cross-check, overview, rationale, section-scoped mentions,
coverage notes. **Leave:** LLM and media passes, whole-graph JSON, exporters, deny-style hooks, fixed confidence numbers.

## 4. Spanner Code Graph

**Intent.** A platform team indexes; engineers only ask, even about repositories they never cloned.

**Concepts**

| Concept | How it works | Usable locally |
|---|---|---|
| SCIP overlay | tree-sitter makes the nodes; compiler data supplies cross-file edges (`src/extraction/scip-adapter.ts:8`) | Yes, with a file the user supplies |
| Dispatch from facts | SCIP override facts give interface-to-implementation edges | Yes |
| Census | Counts files by language and role before indexing and proposes excludes (`src/census/census.ts`) | Yes |
| Downgrade guard | Refuses to replace a SCIP-covered graph with a heuristic one | Yes |
| Shared registry, job ledger, portal | Multi-repository serving | No; out of scope |

**Strengths.** Precision without a resolver per language; a census that keeps fixtures from poisoning names.

**Weaknesses.** Edges are one flat set at read time by design (`scip-adapter.ts` header), so the agent cannot tell a
compiler edge from a guess. The cross-repository read is marked "minimal, for validation"
(`src/registry/registry-store.ts:634`). No Windows CI. An open issue reports that Rust `impl` calls are dropped (#28).

**Take:** optional SCIP input, census, downgrade guard. **Leave:** servers, registries, Terraform, "do not re-verify"
instructions, deleting local references because an external file covers them.

## 5. Do these graphs help an agent?

The evidence is mixed, and it decides what provemap should be.

| Evidence | Result | Source |
|---|---|---|
| CodeGraph v0.9.9 on 287 SWE-bench tasks (Verified, Pro), university study | Tool calls −27%, −31%; tokens −2%, −0.4%; cost **+8%, +12%**; success within noise | [codegraph#3650](https://github.com/colbymchenry/codegraph/issues/3650), arXiv 2609.30725 |
| Same study repeated with v1.6.7 | Tool calls −44%, −42%; tokens −20%, −6%; cost **−0.6%, +6%**; success within noise; median answer about 5,700 tokens | same issue, comment of 2026-12-07 |
| CodeGraph v1.6.7, 17 newer tasks, by a contributor | Cost +6.6% (95% interval −1.9 to +16.1); +2.8% with answers capped at 8,000 characters, not significant | same issue, comment of 2026-12-11 |
| Graphify, 24 controlled builds, user report | Plain search used fewer tokens at equal pass rates | [graphify#5640](https://github.com/Graphify-Labs/graphify/issues/5640) |
| Same contributor, agent told to use CodeGraph as its primary tool | Called it in 50 of 51 runs; cost **+48%** (95% interval +21 to +76); fixes not graded | same comment, edit of 2026-12-21 |
| CodeCompass, one small repository | Hidden-dependency tasks 99% against 76–78%; no gain on lookups; most trials with the graph available never called it | [arXiv 2602.20048](https://arxiv.org/html/2602.20048v1) (figures not re-checked) |
| CodeGraph's own benchmark | On 7 architecture questions, 62% fewer tokens and 44% lower cost; about 80% more retrieval text left in context; correctness not scored | CodeGraph `README.md` |

Consequences for provemap:

1. The value is in **flow, impact and cross-artefact** questions. Lookups must be as cheap as `rg`.
2. **Answer size** is a main cost lever: fewer calls did not mean lower cost.
3. An incomplete answer that looks complete is the worst failure.
4. Agents may not call the tool at all, and pushing them to use it can cost more. Instructions and outcomes must be
   measured, not inferred from graph quality.

## 6. What the combination looks like

| provemap part | From CodeGraph | From Graphify | From SpannerCG | provemap's own |
|---|---|---|---|---|
| Answer | One sufficient call, budget, ranking | Terse form, text cross-check | — | States graph version and what it could not see |
| Certainty | — | Weakest hop | Compiler edges as a source | Evidence per edge; ambiguity kept and counted |
| Linking | Import and name strategies, without the veto pile | Language tables | SCIP overlay | Incremental equals full |
| Scope | — | Documents, SQL, rationale | Census | T-SQL objects, code-to-SQL links, drift |
| Platform | — | — | — | Windows, one binary, no network |
