# Reference tools: goals, concepts, and what provemap takes

Read as source on 2026-12-22: CodeGraph v1.6.7 (`1dd70eb`), Graphify v0.9.132 (`2229fd5`), Spanner Code Graph v0.1.19
(`4ef0fe2`; it has tags but no GitHub Release). Nothing from them was run. Paths are relative to each repository.
Vendor numbers are claims unless marked otherwise.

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
| One strong tool | A separate trace tool was removed because agents rarely picked it | `AGENTS.md`, `README.md` "MCP Tools" |
| Boundary report | When a flow does not connect, it shows the call where the static path ends and the likely targets | `src/graph/dynamic-boundary-report.ts` |
| Fair coverage | Share of source files with a resolved dependent in another file, per language | `README.md` "Measured cross-file coverage" |
| Code to SQL | Java DAO methods linked to their MyBatis XML statements | `src/extraction/mybatis-extractor.ts` |

**Strengths.** The answer is designed around what makes an agent stop reading; changes are tested with agents; failures
are published.

**Weaknesses.** `name-matcher.ts` alone is 39,259 lines. Its own study found 4.3% of distinct edges wrong after
incremental sync (`docs/benchmarks/index-drift-cg33.md`). Its benchmark asks one question per repository and does not
score correctness. Telemetry is on by default.

What provemap does with each: section 6.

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
| Refuse to guess a name | Several matches are listed, never picked | `README.md` "Using the graph directly" |

**Strengths.** Time to first value, breadth, honest coverage notes, and lookups as cheap as `rg`.

**Weaknesses.** The "generic" engine is 17,849 lines of per-language branches. Ambiguity is usually dropped, not shown.
No precision suite was found; CI runs on Ubuntu only. For SQL, no `EXEC` call edge and no application-code link were
found.

What provemap does with each: section 6.

## 4. Spanner Code Graph

**Intent.** A platform team indexes; engineers only ask, even about repositories they never cloned.

**Concepts**

| Concept | How it works | Usable locally |
|---|---|---|
| SCIP overlay | tree-sitter makes the nodes; compiler data supplies cross-file edges (`src/extraction/scip-adapter.ts:8`) | Yes, with a file the user supplies |
| Dispatch from facts | SCIP override facts give interface-to-implementation edges | Yes |
| Census | Sorts files into code, test, fixture and generated, and proposes excludes, because fixtures poison name resolution (`src/census/census.ts`) | Yes |
| Downgrade guard | Refuses to replace a SCIP-covered graph with a heuristic one (`src/db/scip-guard.ts`) | Only with SCIP input |
| Honest source | Each file body is reported as fresh, drifted or as built (`src/mcp/source-provider.ts`) | Yes |
| Index once, many readers | A publisher indexes; readers never do | Yes: one database per repository, shared by all sessions |
| Shared registry, job ledger, portal | Multi-repository serving | No; out of scope |

**Strengths.** Precision without a resolver per language; a census that keeps fixtures from poisoning names.

**Weaknesses.** Edges are one flat set at read time by design (`scip-adapter.ts` header), so the agent cannot tell a
compiler edge from a guess. The cross-repository read is marked "minimal, for validation"
(`src/registry/registry-store.ts:634`). No Windows CI. An open issue reports that Rust `impl` calls are dropped (#28).

What provemap does with each: section 6.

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
| Language server against `grep`, small study (6 renames over 2–6 files, `requests`) | `grep` 1.00 passed; references as positions only 0.67; with source lines around each 0.83, about five times fewer file reads, 19% fewer tokens. Both graph arms missed the same comment | [arXiv 2608.13568](https://arxiv.org/html/2608.13568), section 6.7 |
| Missing against extra context, 150 tasks per subset | Missing core code is the dominant failure; extra code is tolerated once the core is there | [arXiv 2606.07297](https://arxiv.org/html/2606.07297), section 4.4 |
| CodeGraph's own benchmark | On 7 architecture questions, 62% fewer tokens and 44% lower cost; about 80% more retrieval text left in context; correctness not scored | CodeGraph `README.md` |

**A trial for provemap, 2026-12-22.** Does a better answer remove the agent's extra calls? The same questions, model
(Claude Sonnet, medium effort) and prompt, except for the paragraph on tools. Better answers were written by hand from
checked facts, so this shows what a right answer is worth, not what provemap does today. Averages over four questions
(users of a function, of an aliased function and of a method; impact up to the commands):

| Arm | Runs | Tool calls | Cost, thousand units | Seconds |
|---|---|---|---|---|
| Text search only | 8 | 12.9 | 77 | 46 |
| provemap `0c13d84` and text search | 4 | 45.5 | 98 | 104 |
| Right answer, positions only | 4 | 12.2 | 60 | 45 |
| Right answer, source line of each place, stated ground for "complete" | 8 | 5.9 | 35 | 17 |

A unit is one input token; cache writes count 1.25, cache reads 0.1 and output 5. Every arm found the right places, so
the gain is in effort, not correctness. On a fifth question, a path, there was no such gain: one run each took 18 calls
and 191 units by text search, 30 and 175 with the best answer, which did not show the other routes. One run was left
out and repeated, because its tool failed to start. In two runs the answer left places out and still said
"complete"; both agents found them with `rg`. In two runs it named the places it could not link; both agents checked
those, one of them with many small reads. Limits: one or two runs for each question and arm, one model, the first runs
in parallel on a busy machine, no edit tasks. It shows a direction; G2 decides.

Consequences for provemap:

1. The value is in **flow, impact and cross-artefact** questions. Lookups must be as cheap as `rg`.
2. **Answer size** is a main cost lever: fewer calls did not mean lower cost.
3. An incomplete answer that looks complete is the worst failure.
4. Agents may not call the tool at all, and pushing them to use it can cost more. Instructions and outcomes must be
   measured, not inferred from graph quality.
5. **A right answer is not enough; it must be one the agent need not check.** Source lines, the ground for "complete" and
   named gaps do that. These are rules in [spec.md](spec.md), "Answers".

## 6. How they fit together

**The aims meet in one sentence.** CodeGraph wants the agent to stop reading files. Graphify wants the whole project,
documents and SQL included, with every guess labelled. SpannerCG wants compiler-grade links, indexed once for every
reader. provemap: one answer an agent can act on, over code, SQL and documents, with the proof behind each link named
and the gaps stated, from one local index that serves every session.

**Where they pull apart, one yields**

| Conflict | Decision |
|---|---|
| CodeGraph's rich answer against Graphify's terse one | One tool: rich by default inside a fixed budget, terse with a `view` |
| Breadth by heuristics (both) against proof (SpannerCG, provemap) | Only scope, import and receiver make links. Same-name targets are shown as `possible`, never as links |
| CodeGraph's synthesised edges against "silence beats a wrong edge", its own rule | No synthesised links for now; a path says where and why it stops |
| SpannerCG's compiler index against zero setup (Graphify) and fresh edits (CodeGraph) | Compilers judge the goldens during development; at run time provemap needs no extra file |
| SpannerCG hides fixtures; Graphify and CodeGraph answer "which tests" | Fixtures and tests are indexed and marked by role |
| SpannerCG's flat edges against Graphify's labels | Labels win: the agent sees the level of every link |
| More inputs and hosts (Graphify), more languages (CodeGraph) against depth | A question from Q1 to Q8 decides, one language at a time |

**What happens to each idea.** Sections are those of [spec.md](spec.md), steps those of [plan.md](plan.md).

| Idea | From | Status | Where, or why not |
|---|---|---|---|
| Sufficient answer, named definitions never lost | CodeGraph | Adopted, step 1 | Answers |
| One strong tool | CodeGraph | Adopted, step 1 | Answers |
| Errors as guidance; warnings about changed files | CodeGraph | Adopted, step 1 | Answers |
| Impact with covering tests | CodeGraph | Adopted, step 1 | Answers, Discovery |
| Identifier segments | CodeGraph | Adopted, step 1 | Answers, "Words" |
| Boundary report | CodeGraph | Adopted, step 1 | Answers, "Paths that stop" |
| Structural ranking | CodeGraph | Adapted, step 1 | Rare words, then links from other files, instead of a random walk; a walk only if G1 fails for ranking |
| Budget by repository size | CodeGraph | Adapted, step 1 | Fixed size: answer size is a main cost (section 5) |
| Fair coverage | CodeGraph | Adopted, step 2 | G3 |
| Agent comparison with other tools blocked | CodeGraph | Adopted, step 1 | G2 |
| Cost in proportion to file size | CodeGraph | Adapted, step 4 | G5 limits the total |
| Synthesised edges; MyBatis links | CodeGraph | Later | No question fails without them yet |
| Dead code | CodeGraph | Rejected | None of Q1 to Q8; missing links would make it wrong |
| Configuration text never quoted | CodeGraph | Adopted, ahead of step 1 | Answers |
| Following symbolic links inside the root | CodeGraph | Rejected | The owner's decision (R9); Discovery |
| Name matcher, numeric confidence, two extractors, framework routes, telemetry, installers, web UI | CodeGraph | Rejected | Guesses as links, upkeep, or against local-only |
| Labelled edges, weakest hop | Graphify | Adopted, step 2 | Evidence |
| Terse lookups, refusal to guess a name, exit codes | Graphify | Adopted, step 1 | Answers |
| Text cross-check | Graphify | Adopted, step 1 | Answers |
| Section-scoped mentions | Graphify | Adopted, step 5 | SQL and documents; stricter: uniqueness alone is not enough |
| Language table | Graphify | Adapted, step 2 | Facts and linking: a table plus at most 400 lines |
| SQL objects, reads and writes | Graphify | Adapted, step 5 | Adds `EXEC` and links from code |
| Overview; rationale comments | Graphify | Later | Q6 is served by `outline`; no question needs the rest yet |
| LLM and media passes, exporters, team graphs, saved lessons, deny-style hooks | Graphify | Rejected | Network or LLM use, or outside Q1 to Q8 |
| Pictures and reports for people | Graphify | Rejected | The CLI gives people the same text; the product is for agents |
| File roles (census) | SpannerCG | Adopted, step 1 | Discovery; also limits `possible` targets |
| Honest source: fresh or drifted | SpannerCG | Adopted, step 1 | Answers, last rule |
| Index once, many readers | SpannerCG | Already there | One database per repository, snapshot reads |
| Compiler data | SpannerCG | Adapted, step 2 | Judge of the goldens, not input |
| SCIP input, dispatch from facts, downgrade guard | SpannerCG | Later | Needs an index per language and goes stale with each edit |
| Servers, registries, job ledger, portal, "do not re-verify" | SpannerCG | Rejected | One user, one machine; certainty must stay visible |
