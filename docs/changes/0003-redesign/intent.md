# Intent: Redesign provemap around answers

Status: **draft**, not approved. Would supersede the open work of 0001-poc and 0002-multilang.

## Problem

provemap proves edges well and answers questions badly. Measured on 2026-12-22 at `0c13d84`, release build, Windows 11
26300, on this repository and the three pinned [reference tools](reference-tools.md):

| Finding | Evidence |
|---|---|
| Natural first questions mostly fail | 32 questions over MCP: 3 correct, 2 partial, 6 wrong, 16 empty or refused, 4 not expressible, 1 invalid |
| Real source is skipped silently | `discover.rs` ignores any directory named `bin`, `build`, `dist`, `obj` or `target`, so `src/bin/*` is never indexed, and production callers disappear |
| Snippets are unreadable | `display_text` escapes newlines and tabs, so code arrives as one line containing `\u{A}` |
| Python has no links | 0 of 108,651 call sites `resolved`, by design: the language tier forbids it and imports are not extracted |
| Method calls have no links in Rust | 0 `resolved` in this repository, by decision |
| Builds and updates are slow | CodeGraph tree (1,969 files): one-line edit visible after 17–65 s (9 edits), full build 85–98 s, database 454 MB for 30 MB of source. This repository (437 files): full build 25–52 s. Cause of the slow edits: three rules reach every TypeScript site when a new local, a new export or a `package.json` description changes |
| One unreadable file blanks the graph | Any failed input marks every edge of every language `input_pending` |
| Files that may hold credentials are quoted | `explore` returned the text of `.env`, and `package.json` as a symbol's signature. Fixed on the branch `fix/config-text-in-answers` (`8f32a71`), not merged |
| A package of the same repository is called `external` | An import by package name between two packages of one workspace, with or without the link in `node_modules` |

**Why it went this way**

1. **The wrong thing was measured.** None of the 24 acceptance criteria of 0001 and 0002 measures whether an agent gets
   a right answer. Precision of proven edges is 1.000 on the development corpora, and that number steered the work.
2. **Certainty was tied to the language, not the edge.** A Python call through an explicit import is reported like a
   guess, while TypeScript received about 7,350 lines of rules, about 43% of them guards at the last measurement.
3. **The headline number overstates the value.** In the CodeGraph tree, 56% of `resolved` edges point at a local
   variable or parameter, 38% at another definition in the same file, and 6% cross a file. The last group is where `rg`
   and reading one file are weakest.
4. **The periphery outgrew the product.** 25.3k lines of hand-written product code carry 49.3k lines of test code. The
   answer layer (`query.rs` and the product binary) is about 2,100 lines. Of 68 merged pull requests, 14 added a
   capability; 35 were measurement or records.
5. **Process replaced feedback.** About 131 review reports and 67 owner-approval comments on pull requests (counted by
   their headings), and 560 KB of status logs. The first MCP client could connect at pull request 61.
6. **The differentiators were never built.** T-SQL and TypeScript-to-T-SQL, the least contested part of the market,
   have no code, while the README lists them in scope.

**What is good and stays:** the store with one version per transaction, incremental equality, the TypeScript and Rust
binding rules, the accuracy goldens, Markdown links and drift, Windows path safety, sub-second freshness on small and
mid-size repositories, and a single local binary.

## Outcome

provemap is a graph of one repository's code and the documents linked to it. An agent asks in its own words and gets, in
one call, what it needs to go on: every place that matters with its source line, how certain each link is, and what
could not be seen. It has no reason to search again.

A trial on 2026-12-22 supports this, under conditions: an accurate answer alone hardly reduced the agent's calls; one
that also showed the source line of each place, and said on what ground it is complete, halved calls and cost
([reference-tools.md](reference-tools.md), section 5). Those conditions are now rules of the [spec](spec.md),
"Answers".

## Affected users and systems

The owner's work with Claude Code and Codex on Windows. Existing graph databases are discarded and rebuilt.

## Constraints

Local only: no network, telemetry or LLM at run time. One Windows binary. Rust. No code copied from the reference
tools. The credential and supply-chain rules of AGENTS.md stay.

## Decisions

The owner chose the direction on 2026-12-22 (selection dialog); this is not yet approval of these documents. R1, R6, R7
and R8: the recommended options, "코어 유지, 답변·연결 재작성" (keep the core, rebuild answers and linking), "Python으로 증명 후 T-SQL"
(prove on Python, then T-SQL) and "기능·테스트·문서·절차 모두" (remove features, tests, documents and process). R5, typed: "절대 한도로
시작해서 점점 속도와 메모리, 효율성을 최적화 해가자." (start from absolute limits, then keep optimising speed, memory and efficiency). R2, R3
and R4 are proposed. So are the parts of R6 and R7 marked *proposed*: they were added after that choice, on the
reviewer's evidence. R9, typed the same day: "symlink 은 provemap에서 지원하지 말자. 관리가 어렵다." (do not support symbolic links;
they are hard to manage).

| # | Proposal | Reason |
|---|---|---|
| R1 | Keep the engine core; rebuild the linking, answer and rules layers; delete the periphery. No rewrite from zero | The failures are above the store. A rewrite would discard measured precision and working Windows handling |
| R2 | Evidence belongs to the link: `exact` or `scoped`. A shared name alone is `possible`, never a link | One rule for every language; replaces "tier 1 never resolves" |
| R3 | One shared linker; a language is a small front end | Python shows the gain: see [spec](spec.md), "Linking" |
| R4 | Success is measured by a question suite and an agent comparison | These are what 0001 and 0002 lacked |
| R5 | Replace "twice as fast as each competitor on every cell" (D-036) and D-029's 1.10 ratio with absolute limits that tighten after every step, for time, memory and size; report comparisons only | An earlier comparison already had provemap ahead on total index time; the open problems are wrong, empty and stale answers |
| R6 | Order: answers; linker, proven on Python; T-SQL; then more languages. Decide whether to continue after the first and the linker. *Proposed:* deletions run beside the linker, and store changes come after it | Cheapest test of each risky assumption first |
| R7 | Archive the records of 0001 and 0002; one short status file. Owner approval stays for build, dependency, workflow, script, plugin and agent-instruction files **and for goldens, expected answers and gate limits**; *proposed:* also for the code that runs and scores the gates; it is dropped for other documents, evaluation code and tests | About 3% of the status text is above its log |
| R8 | Remove in-repository mode, the git index reader and directory pinning | They defend a cache against constructed races |
| R9 | Links in the file system (symbolic links, junctions) are not supported: never followed, never interpreted, only counted | Nothing is lost: a linked file inside the repository is indexed where it really is, and the four trees contain no symbolic link. A workspace package is found by its name instead. The one check that skips a link stays, because Windows would otherwise follow it out of the repository |

## Open questions

1. Approval of intent.md, spec.md and plan.md as written.
2. The *proposed* parts of R6 and R7: the order of deletions and store changes, and approval for changes to scoring
   code.
3. Whether pyright may be installed as a second judge for Python. Without it, blind samples judge (spec, G3).
4. Before step 6: the order of the remaining languages (JavaScript, Go, Java, C#).
5. Before the first G2 run: its size, because it costs tokens, and the existing tool to include.
6. Before step 5: the database libraries the owner's code uses, and whether part of the owner's own T-SQL may serve as a
   test tree. The public corpus is proposed in the spec, "Languages".

## Acceptance criteria

G1 to G5 in [spec.md](spec.md).

## Scope, exclusions, dependencies and permissions

In: everything in spec.md. Out: visualisation, LLM passes, embeddings, servers, multi-repository graphs, installers for
many hosts, framework route catalogues. Needs the owner's authority: archive tag, deletions, new grammar crates,
protected paths, and the token cost of agent comparisons.
