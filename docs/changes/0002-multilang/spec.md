# 0002-multilang — Spec

Status: **draft** (revision 2, 2026-12-11; not approved — see status.md)

Venues, the oracle contract, contracts and preservation rules of [0001-poc/spec.md](../0001-poc/spec.md) apply unless
a criterion below says otherwise. 0001's A1, A4, A6, A7, A8, A10 and A11 carry over as written; A2 and A3 are
extended by B4 and B9; A5 stays as a Rust scenario; A9 is the host acceptance of B6. Criteria are numbered B to keep
them apart from 0001's A criteria.

## Terms

- **Language partition:** every file row and every site row carries the language that owns it. Rules of one language
  read and write only their own partition; a cross-language rule names both languages and is listed in
  architecture §7.
- **Canonical semantic dump:** the dump of architecture §11 as it stands, including O-5 completion state, deciders
  and candidate sets, plus each row's language; never `db_epoch`, `graph_version`, row ids or timestamps.
- **Qualified tool:** a compared tool qualifies for a language and operation by D-029's rule — one of its local modes
  extracts that language's named entities (definitions for Rust and TypeScript, objects for T-SQL, headings for
  Markdown), and for save-to-reflect its watcher reflects that kind of change — settled per installation by a
  probe run with code locations as evidence, agreed by the independent reviewer before timing. A probe that fails to
  run is a blocker reported to the owner, never a "not qualified".
- **Registered plan:** a measurement plan committed and independently reviewed before its first run; it fixes
  inputs (with bytes, file and graph sizes), builds, tool versions and settings, sample counts per operation and
  variant, query cases with expected answers, the quantile estimator (nearest rank), warm-up and cache procedure,
  tool order, timeout and failure handling, and the stopping rule. Every started unit is kept; an unchanged failed
  cell is never run again, and a new attempt needs an implementation change and a new registration.

## Acceptance criteria

| ID | Criterion | Venue | Requirement |
|---|---|---|---|
| B1 | **Detection and tiers:** a committed detection manifest lists expected files and languages: every supported extension, at least three known unsupported languages (Python, Go and C#), files of no known language, and ambiguous cases decided by a content check that reads at most the first 4 KiB. On it, every admitted file gets exactly the expected language (or `unknown`) and tier; adding and removing a file of a language updates the per-language counts at the next version; generated and vendored paths follow discovery's existing ignore rules; the engine's status lists each language with tier and count; a tier-0 or tier-1 language never yields a `resolved` relation (a test per tier). | CI | R10, R1 |
| B2 | **Mixed repository:** a pinned mixed fixture (composition recorded; Rust, TypeScript/TSX and Markdown, then T-SQL in S9) indexes into one graph. (a) Same-named definitions in different languages never bind across languages except through a listed cross-language rule: a negative case per pair of tier-2 languages, including a Rust `type` beside a TypeScript type of the same name. (b) With every input healthy, editing a file of one language re-resolves no site of another language unless a cross-language rule reaches it; an engine counter shows it. (c) Failure scope stays as O-5 defines it for the whole engine: a transient unavailable input withdraws the proofs of every partition until recovery, and unknown discovery still blocks current answers; a mixed locked-input case asserts the withdrawal and, after recovery on the same bytes, full equality. Narrowing withdrawal to one partition needs its own approved amendment. (d) Mixed incremental equals full under B4. | CI | R11, R4 |
| B3 | **Conformance runner:** one runner drives every tier-2 language through the same rows — parse (valid, error-recovered, over-limit, CRLF/BOM/non-ASCII positions), extract, resolve (positive and negative fixtures per rule), incremental equals full, rebuild identity, and query once B6 exists — using per-language fixtures and an adapter, with no language-specific test logic in the runner. A language is tier 2 only when it passes every row. | CI | R1, R4, R9, R10 |
| B4 | **Incremental equals full, every tier-2 language:** 0001's A2 applies to each tier-2 language and to the mixed fixture, not to Rust alone: 50 seeds per language on small corpora (at most 300 files) per pull request; 1,000 seeds per language on the full corpora before acceptance; each language's invalidator mutation test passes. | CI + dev | R4 |
| B5 | **Rebuild identity:** on the mixed fixture and one development corpus per tier-2 language, inside a data base created by the test: after an incremental run, stop every process of that instance, delete that instance's data directory for the root and engine, rebuild from the same bytes, and compare canonical dumps — equal to the incremental graph and to a fresh full build. Repeat with reversed enumeration order and with 1 and N worker threads. No other directory is touched. A mismatch is kept with its inputs. | CI (fixture) + dev (corpora) | R12 |
| B6 | **Query:** the product binary serves architecture §8's tools over MCP; each answer carries `db_epoch` and `graph_version`; exact name, path and anchor lookups, incoming and outgoing relations, candidates with reasons and `drift` work on the mixed fixture. For the same query, settings and snapshot with unchanged health, the graph-derived payload (relations, definitions, anchors, reasons) is byte-identical; live envelope fields (pending, sweep age, freshness of snippets) are tested under their existing contracts. | CI + dev | R3, R5 |
| B7 | **Speed:** a registered matrix — tier-2 languages and the mixed fixture × development corpora × operations: full index from an empty data directory with a warm file cache (cold cache reported when the plan registers a repeatable procedure); save-to-reflect for in-place save, atomic rename-save, add, delete and five-file edit; and query latency for registered equivalent lookups (definition by name, incoming references) — against each qualified tool at the versions D-035 names, each tool's default settings deciding and smallest-wait settings reported. Every D-029-required comparison stays in the matrix. Non-qualified cells are published with their evidence and never count as wins. On every qualified cell, against each tool separately: full index, at least 5 runs per cell, provemap's median at most one half of the tool's; save-to-reflect, at least 200 edits per variant per cell, and query, at least 200 registered queries per cell, provemap's median at most one half and its p95 at most 1/1.5 of the tool's. B4 and 0001's development A1 hold on the same build. 0001's A3 limits and D-029's 1.10 floor stay. | dev | R13, R2 |
| B8 | **Memory and storage**, in three parts: (a) baseline: for every B7 cell, the peak of the summed working set of the whole process tree (sampled every 100 ms, sampling limit stated), the resident memory of a watching writer 10 minutes after its last change (for tools with such a mode; otherwise marked not applicable), and the total size of every file each tool writes for its graph, are measured; (b) the owner approves a cap table from that evidence — at most each qualified tool's peak per cell, plus absolute caps bound to pinned corpus bytes and graph sizes — as an approved-record revision with its independent review; (c) the verdict on the final inputs. B8 is not passed before (c); a cap is never changed after a failure. | dev | R13 |
| B9 | **Save-to-reflect limits:** 0001's A3 limits apply per tier-2 language and to the mixed fixture (in-place p95 ≤ 1,000 ms; five-file and rename-save p95 ≤ 1,500 ms; at least 200 edits per variant; periodic sweep within 11 s with events suppressed), with B6's query as the observer. | dev | R2 |
| B10 | **Data location** (D-034). (a) **Default mode.** Before any file is created (base directory, lock, format label, database or sidecar), the writer resolves the data directory's canonical path and refuses when it equals, contains or lies inside the analysed root; when it or an ancestor up to the volume root contains `.git` (a directory, or a file naming a gitdir) or is itself a repository directory (holds `HEAD`, `objects` and `refs`); or when that cannot be decided (a reparse point, a UNC or device path, an unreadable ancestor). Worktrees selected only through `GIT_DIR`, `GIT_WORK_TREE` or `core.worktree`, and repositories created around the directory later, are documented limits. When provemap creates its base directory, it writes a `.gitignore` of `*` there first. (b) **In-repository mode**, enabled explicitly per root through the launch configuration: the only write location in the root is `<root>/.provemap/`. At creation, provemap reads the root's git index (the `.git` directory, or the gitdir a `.git` file names) and refuses if any entry is `.provemap` or lies under it; index versions 2 to 4 are read; a split or sparse index, another version, a failed checksum, an unreadable or absent index is "unknown" and refuses. Then it creates the directory exclusively, with `.gitignore` of `*` as its first file. (c) **Lifecycle, both modes:** a missing directory is created as above; an existing one is opened only when it holds provemap's own format label (store-format) for that root and engine, and its `.gitignore` (in-repository mode) is unchanged; anything else, including an empty directory left by a crash, is refused with a message, never repaired or deleted. Readers open only a directory an admitted writer created and never create one. The `.provemap` subtree is excluded from discovery, the watcher, resolver package scans and queries, and writes into it never trigger an update. No automatic switch between modes; provemap never edits a repository's `.gitignore`, index or git configuration; `git add -f` after creation is a documented limit. (d) Table-driven Windows tests for each case above, including an index entry under `.provemap/` whose file is absent, asserting that no file exists after a refusal. | CI | R14, R8 |
| B11 | **Test tiers:** every run of the required `ci` job on a pull request finishes within 10 minutes of wall time, setup included; a run over budget fails B11 and is recorded, never re-run for time. A committed table maps every test and obligation to the pull-request, nightly or acceptance tier with its trigger and command; the nightly tier is scheduled and its failures block the next merge until fixed or the owner decides; the acceptance tier runs at the exact head before any acceptance claim. No 0001 obligation leaves the pull-request tier without the owner's approval recorded in status.md. | CI | R15 |
| B12 | **T-SQL and TypeScript → T-SQL:** 0001's A6 and A7 on the mixed fixture and their corpora, through B3's runner. | CI | R10 |
| B13 | **Evidence matrix:** at the final head, one report lists every language detected in the development corpora and the mixed fixture with its tier; for tier 2, B3's rows, provemap's phase timings (parse, extract, resolve, store, from engine counters) and B7–B9's results; for tiers 0 and 1, the reason each row is not applicable. Competitor phase timings are reported only where a tool exposes the same boundary. Rows whose inputs or build changed after they were measured are measured again under their registered plan before the report. | dev | R10, R13 |

## Contracts

- **One store, one version:** all partitions commit in one transaction and one `graph_version`; there is no
  per-language database (D-032).
- **Tier rules:** tier-1 extraction uses static queries compiled into the binary; it never loads code or grammars
  from the analysed tree or the network. No tier-1 language is added in this change before S9 (status Log).
- **Data location:** B10's checks run before `Lease::try_acquire` in the product's writer constructor; low-level
  library constructors used by tests keep explicit paths and are documented as not enforcing product placement.
- **Engine identity:** the engine id covers the schema, every extractor's and resolver's version and the
  graph-content settings (0001 O-8, O-10) before the first mixed graph is published.

## Preservation

- 0001's approved records, decisions and evidence stay as they are; a criterion of 0001 is changed only by a revision
  the owner approves.
- The frozen revision-15/A1 branch and its evidence are kept; it may be measured against main only under a
  registered plan, and none of its code returns while 100-B1 or another of its obligations is open, whatever a
  timing shows.

## Non-goals

Cross-repository graphs, type checking, framework routes, LLM features, visualisation, a command-line query surface
beside MCP, languages without a pinned grammar, and Linux or macOS support.
