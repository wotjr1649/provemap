# Feature ledger

How provemap decides what to take from other tools, what to build new, what to defer and what to skip — and the
result for the proof of concept. Sources: CodeGraph (colbymchenry/codegraph v1.6.7), Graphify
(Graphify-Labs/graphify 0.9.125), RelateDB 1.5.0 and lessons from the owner's discarded code-map-memo; see the
[research note](research/2026-12-03-landscape.md).

## Procedure

Apply the steps in order; the first that fires decides.

1. **Principle gate (G1).** SKIP if the feature sends code or prompts off the machine, makes a default network call,
   collects telemetry, needs a Node/Python/LLM runtime, adds a write path to MCP, or opens a network listener.
2. **Requirement link.** With no link to R1–R9 ([0001 intent](changes/0001-poc/intent.md)) or R10–R15 ([0002 intent](changes/0002-multilang/intent.md)): SKIP if the cost is large,
   otherwise DEFER.
3. **BUILD** when it serves a core requirement (R1–R4, R7, or Windows path safety under R8) and no tool shows it done
   correctly. "It exists" is not "it is correct": the evidence must show it meeting the requirement.
4. **TAKE** (re-implement the idea in Rust; never copy code) when the evidence grade is at least E1, the cost is small
   or medium, and G1 is clean.
5. Otherwise **DEFER**.

Each entry records:

- **Evidence grade:** E0 none · E1 claim with a mechanism · E2 vendor-measured with data · E3 reproduced by us on
  Windows against our oracle. A TAKE is a hypothesis until E3.
- **Harm gate (G2):** precision of `resolved` edges must not drop and the differential test must stay green.
- **Cost cap (G3):** a large item is only taken as slices of medium size or less. Count the recurring cost per added
  language, not just the first build.
- **Kill criterion:** for example "remove if it does not improve p95 or an oracle metric by X within N days".
- **DEFER trigger and expiry:** an unmet trigger at expiry moves the entry to SKIP or requires a fresh justification.
- **Interaction check:** list accepted entries it conflicts with (example: Graphify's "keep the last good records on
  parse failure" conflicts with incremental-equals-full, so provemap stores the partial facts from the error tree
  instead, identically in both paths).

## Monthly upstream triage (1–2 hours)

1. `gh release list` for both upstreams; diff their changelogs since the last triaged tag (recorded below).
2. Correctness fixes (resolution, incremental drift): turn each into a fixture or differential case here — reuse the
   bug, not the code. Scan new issue titles for false-binding patterns the same way.
3. New features: run the procedure; at most two new TAKEs per month.
4. Re-check DEFER triggers and expiries; record the tags reviewed.
5. Linguist data (0002 S5, D-039): `gh release list --repo github-linguist/linguist`; record the tag reviewed; a bump follows "Linguist data" in docs/development.md and is taken only when a language a user needs is missing, a manifest case is wrong, or the evidence matrix shows a mislabel.

Last triaged: CodeGraph v1.6.7, Graphify 0.9.125 (2026-12-03); Linguist v9.8.1 (pinned 2026-12-12, no triage yet).

## Result for the proof of concept

### BUILD (no tool does it correctly)

| Feature | Requirement |
|---|---|
| `graph_version` committed with the relations; one read transaction per call | R3 |
| `min_version`/`wait_ms` read-your-writes plus answer-time hash check | R2, R3 |
| Differential test: incremental equals full, as canonical dumps, in CI | R4 |
| Oracle precision harness per language, kind, status and decider | R1, R9 |
| Save-to-answer p50/p95 harness on Windows | R2 |
| *(0002)* Delete-and-rebuild identity per language, in CI | R12 |
| *(0002)* Language-agnostic conformance runner for every proof-rule language | R4, R10 |
| Edge status with fixed reason codes and decider | R1 |
| T-SQL object model on the owner's grammar | R7 |
| TypeScript → T-SQL edges | R7 |
| Deterministic Markdown → code edges and the `drift` tool | R7 |
| Windows path confinement (UNC, junctions, 8.3, ADS, device names) | R8 |

### TAKE (idea re-implemented)

| Feature | From | Evidence |
|---|---|---|
| One writer, read-only readers (as an OS file lease, not a daemon) | CodeGraph 1.6.7 | E2 (bug fix #3286) |
| 300 ms quick debounce, full sweep on overflow and startup | CodeGraph | E1 |
| Content-hash cache keyed with extractor version | both | E1 |
| Re-resolve by changed definition names; deterministic tie-break | CodeGraph drift study | E2 |
| Resolver version change → full rebuild, no migrations | CodeGraph, code-map-memo | E1 |
| Line-numbered source slices instead of summaries | CodeGraph | E2 |
| At most four tools, one always loaded | CodeGraph | E2 |
| Token budget with `truncated` and version-bound cursor | CodeGraph, code-map-memo | E1 |
| Factual one-line SessionStart/UserPromptSubmit hooks for Claude Code and Codex | CodeGraph | E1 |
| Unresolved rather than wrong; ambiguous names return candidate lists | Graphify | E1 |
| Output sanitisation of repository text | Graphify | E1 |
| Per-parse time/size/depth limits; fixed thread and memory caps | CodeGraph issues | E2 |
| Skip nested repositories and worktrees inside the root | CodeGraph | E1 |
| `status` tool and command | CodeGraph | E1 |
| Commit-sequence bookmark semantics (as `min_version`) | RelateDB | E1 |
| *(0002)* Several languages in one graph per repository, language as a row attribute (R11; cost: medium, sliced in S4; interacts with O-5 failure scope, kept engine-wide; kill: never, it is the requirement) | CodeGraph 1.6.7, graphify 0.9.129 | E1 (source read 2026-12-11) |
| *(0002)* Symbols by name from tree-sitter `tags.scm` queries for languages without proof rules, only as `candidate` (R10; deferred to after S9, each grammar an owner question; kill: candidates mislead agents in evaluation) | tree-sitter code navigation, GitHub | E1 |
| *(0002)* Self-ignoring `.gitignore` (`*`) as the first file of a provemap data directory (R14; cost: small; defence in depth only, the index check of B10 is the admission) | CodeGraph 1.6.7 (`.codegraph/.gitignore`; issues #484, #492, #788) | E1 |
| *(0002)* **Data, not code:** GitHub Linguist's languages, extensions, file names, interpreters and heuristics as a pinned, vendored, MIT-licensed data set converted at development time into a committed table (R10; G1 clean: no network, runtime or LLM at run time; evidence E1 now, with a mechanical equality check and a hand-written core in CI, and E3 only when B13 reports the labels on the development corpora; cost: medium, sliced in four pull requests; recurring cost per bump: one reindex for every user and one review; **stop-and-escalate trigger** (not a fallback): if two consecutive bumps change the label of more than 2 % of the files of the development corpora without an error being fixed, or the heuristics cannot be kept compilable, no further bump is merged, the last accepted pinned data stays in use and a new design returns to the owner; B1's requirement that ambiguous cases are decided by a content check within 4 KiB stays, and dropping it needs an owner-approved revision of the spec and plan and a new independent review; DEFER trigger for Linguist's classifier: a measured share of `unknown` among files a user cares about; interaction check with accepted entries: none) | GitHub Linguist v9.8.1 | E1 (data and licence read 2026-12-12) |

### DEFER (trigger)

| Feature | Trigger |
|---|---|
| PageRank repository map in `explore` | A1–A4 pass; agent evaluation shows orientation misses |
| `affected` / shortest-path tools | A1–A4 pass |
| Type-aware method resolution (tsrs, oxc_semantic, rust-analyzer in process) | Resolved recall below the A1 floor |
| Synthesized callback and event edges | After type-aware resolution; only as `candidate` |
| PostToolUse edit hook | A3 fails because of missed watcher events |
| Shared daemon for many clients | The file lease fails with two hosts on one repository |
| Agent A/B benchmark | After the proof of concept |
| Framework routes, YAML/JSON config edges | A user need appears |
| salsa for resolution | Resolution time dominates A3 |
| Markdown code-to-document citations, decision-record links, fenced examples | A8 passes |
| A debouncer crate or git library (gix) | The own debounce timer or direct `.git/HEAD` reading proves insufficient |

### SKIP

LLM passes over documents and media; telemetry and update checks; hosted or cloud features; HTTP listeners; HTML
visualisation and community clustering; installers for many agents; git post-commit rebuilds; a JSON graph file;
multi-root `projectPath` queries; query logs; self-upgrade; evidence ledgers, retention and export machinery (the
lesson from code-map-memo); embedded graph databases; raw query-language tools such as Cypher over MCP.
