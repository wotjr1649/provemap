# Plan: Redesign provemap around answers

Goal: deliver [spec.md](spec.md) by reusing the core and deleting what does not serve a question. Status: **draft**.

## Keep, change, remove

Line counts are raw `wc -l` at `0c13d84`.

| Part | Lines | Verdict |
|---|---|---|
| `store.rs`, `index.rs`, `fresh.rs` | 4,354 | Keep transactions, versions, batching and freshness. Remove partition checks and engine-wide withdrawal. Integer ids if the profile calls for them |
| `confine.rs`, `discover.rs`, `watch.rs` | 2,635 | Keep. Fix the ignore list; drop the ancestor `node_modules` watches. Links: keep the one check that skips them, remove what interprets them (`link_target`, `Hidden::Link`, and `linked` with `packages.rs`) |
| `rust/*`, `typescript/*` without `packages.rs` | 11,775 | Keep the binding rules, map doubt to a level, prune guards against the goldens |
| `typescript/packages.rs` | 1,052 | Remove: it scans unindexed packages for declarations that might shadow an import. The goldens cannot show the effect, because their corpora have no installed packages; compare one tree with `node_modules` before and after, and record the limit |
| `tier1/*` | 1,145 | Becomes the shared front end |
| `markdown/*` | about 1,155 without tests | Keep |
| `query.rs`, `answer.rs`, `mcp.rs` | 1,737 | Rewrite |
| `detect/table.rs` | 3,982 | Replace with a table of the languages provemap handles, plus "other" |
| `placement.rs`, `pin.rs`, `git_index.rs` | 1,689 | Replace with create, lock and owner-file check; in-repository mode goes. `confine.rs` uses `pin.rs` for settings and needs a small replacement. `git_index.rs`, and the code that finds the index of a linked worktree, stay: discovery needs them (owner, 2026-12-24; this narrows R8 of intent.md) |
| `toy.rs` | 112 | Remove |
| Test code | about 49,300 | About 13,000: see below |
| Eval: `history`, `freshness`, `heading_reference`, `markdown_replay` | 6,017 | Remove |
| Eval: A1, goldens, converters, corpora, differentials | rest | Keep |
| Documents | 8,267 | At most 1,000 |

### Tests that remain

| Property | Test |
|---|---|
| Right answers | The question suite (G1) |
| No wrong links on real code | A1 on the 22 development corpora, plus golden sets for each new language |
| Incremental equals full | One seeded lane, one test per invalidation rule, plus the two corpus differentials |
| Binding rules | One table per language; the `*_update_like_full_builds` cases merge into one |
| MCP contract, Windows paths, crash and lock recovery | `windows.rs`, `confine.rs`, trimmed `store.rs`, `failure.rs`, `data_location.rs` |
| Speed | New: two pinned trees against a recorded baseline |

Removed: the per-language mutation matrices beyond one test per rule, the toy differential, the physical WAL observer,
converter and digest tests, the ownership transition test, per-language copies of the same product run, and tests of
removed features. The 13,000 figure is an estimate from test names and sizes, not from a trial. The 11 held-out corpora
stay unused until the final run.

No test creates a symbolic link: Windows refuses that without a special right, so six tests fail on the owner's machine
today. A junction needs no right and carries the same mark, so it proves the same check for directories; a table test
of `attribute_refusal` proves it for files.

### Documents that remain

README, AGENTS.md (at most 50 lines), architecture, development (at most 100 lines), decisions (live entries),
language-support, STATUS (at most 50 lines), and this change folder. The rest is reachable through the archive tag.

### Rules

| Keep | Change |
|---|---|
| Correct before complete; incremental equals full; local only; Windows first | "Correct" means the evidence level is right, not that only proofs count |
| No untrusted code; no credentials exposed; latest dependency releases (D-055); pins; `--locked`; no secrets, host paths, account data or large binaries in the repository; where isolation is needed, only MXC, and only after the owner says the machine supports it and a harmless trial succeeds; comparison tools run under the conditions of docs/development.md | Text shortened, substance unchanged |
| No direct push to `main`; pull requests enter it by a merge commit, merged with `--match-head-commit <sha>` so that a later push is not merged unseen; no force-push there; released tags stay; `ci` must pass; an agent merges its own pull request only when branch protection is verified, `ci` passed on the head commit, the nightly gate is clear, the review this table asks for left no open finding, and nothing in it needs the owner | One review for changes to the store, linker, answers, MCP surface, path safety, dependencies or gates; none required for the rest |
| Owner approval for workflows, manifests, lockfile, licences, scripts, plugin and agent instructions; for `clippy.toml`, `deny.toml`, `rust-toolchain.toml`, `.cargo/`, `.gitignore`, `.gitattributes` and build scripts; for `.claude/`, `.codex/` and `.mcp.json`, because hooks and servers run code; for docs/development.md, which holds the conditions for running outside tools; for approval entries; for publishing outside the repository, repository settings (valid only when docs/STATUS.md on `main` records it), tags, and deleting branches an agent did not create; and for **gates**: goldens, expected answers, limits, and the code that runs and scores them | Not for other documents, evaluation code or tests. A short "merge #N" is enough; it covers the head commit at that moment, and a later push needs it again |
| Failing gates, checks and tests are not loosened, skipped or re-run until green, and are kept with their inputs; whoever thinks a gate is wrong asks the owner; a wrong link gets a failing test first; a measured claim names its commit, inputs, tool versions and platform, and nothing is called verified without the run that shows it; a comment on a pull request is never approval | CI minutes are not a gate |
| — | Dropped: approved-record revisions, registered measurement plans, the feature-ledger procedure, status logs per pull request |

## Files and order

Each step ends with something the owner can use or a decision.

| Step | Work | Done when |
|---|---|---|
| 0 Reset | Archive tag `archive/pre-0003` (done, at `0c13d84`). A new docs/STATUS.md takes over every owner approval still in force, those of repository settings in the owner's words, and every open obligation; only the owner ends one. Then delete 18 files: the records of 0001 and 0002 except five contracts the present code follows, the feature ledger and the first research note. The five stay until step 3: `tier1-adapter.md`, both `spec.md`, `settings-limit-inventory.md` and `o5-design.md`. Rewrite AGENTS.md, README, decisions and the merge rules of docs/development.md; mend links | The rules above are in force; README claims only what exists; no broken link |
| Before 1 | No data, configuration or key file is quoted: branch `fix/config-text-in-answers` (`8f32a71`), from `main`, independent of this redesign. On top of it, `fix/narrow-invalidation`: an edit re-resolves only the files it can reach, one test per rule. `chore/no-symlink-tests`: no test creates a symbolic link | Each merged with the owner's approval |
| 1 Answers | On the present graph and store: source line of each place, stated completeness, ignore list, file roles, newlines, target forms, word queries, no locals in search, text cross-check, outline, impact, paths that say where they stop, compact text, one tool; a short guidance for agents, compared in G2; the question suite; a profile of build, update and answer time and of memory; initial indexing in 1d (below) | G1's limits for this step; first G2 run on the TypeScript and Rust trees; **the owner decides whether to continue** |
| 2 Levels and Python | On the present store: the levels, first as a mapping of today's states by decider and reason; the state without a macro reason; Rust methods on known receivers; Rust and TypeScript links into another package of the same repository; the linker with Python and its blind sample (spec, G3). Three or four pull requests | G1, G3, G4; second G2 run; **stop rule applied** |
| 3 Remove | The deletions above. A pull request only deletes, or only swaps a part for its smaller replacement. May start once step 1 is decided; step 2 does not wait for it | `ci` green; A1 and equality results unchanged |
| 4 Store and speed | Local failure scope; then the remaining step 4 changes in "What the profile showed". One change per pull request | G5's initial limits; G1, G3 and G4 unchanged |
| 5 SQL | The T-SQL corpus of the spec; T-SQL objects and links, then code to SQL; section-scoped document mentions | Q7 questions added to G1 and passing |
| 6 Breadth and use | Remaining languages in the owner's order, one pull request each; one command that prints host configuration; the guidance of step 1 for further hosts, if G2 showed a gain with it | Used in the owner's daily work; the held-out G3 run |

### Initial indexing in step 1d

These changes use the present store. Each item is reviewed in its own pull request.

- Skip separate invalidation only in a normal initial full scan under the built-in default rules when the attempt can
  prove that its starting graph is empty. Resolve every current site once in the existing order with equivalent
  evidence at every site. Use the existing path for every other attempt.
- Overlap bounded source reads with per-file extraction. Preserve the order in which results and failures are applied
  and the existing failure and cancellation behavior. Bound total in-flight work and memory, including source buffers,
  active extraction and queued results awaiting consumption.
- Reuse identical lookups only within the same indexing attempt and where measurements show a benefit.

For each item, use pinned public development inputs and synthetic fixtures. Compare the graph and per-site evidence
with the pre-change baseline on identical inputs and compare subsequent incremental updates with a fresh full build.
Exercise the path selection, ordering, failure and cancellation behavior, and in-flight bounds as applicable. Report
timings and peak memory with the commit, inputs, tool versions and platform.

The existing gates, step completion decisions, schema and recovery behavior, and pull request and merge approvals
still apply. Open obligations stay in force, including the measurements in O-9 before storage redesign in step 4.

### What the profile showed

CodeGraph tree, `0c13d84`, 2026-12-22, with switchable prototypes. Other work kept up to 13 of 16 cores busy, so whole
times vary about twofold; phase times are firmer. The graph after each edit tried was equal to a full rebuild.

| Change | Effect |
|---|---|
| Reach only importers of a changed export; ignore moved offsets and unread `package.json` fields (**before step 1**) | A new local, a new export or a new description: 37–91 s to 0.3–3 s. An export added to a file with 1,162 importers still takes 12–21 s |
| No separate invalidation on a first build (**step 1d**) | That phase: 22.9 to 3.3 s |
| An index on name, language and kind for Rust | Rust linking: 33.8 to 4.2 s |
| Two indexes created after the first build | Full build: about 20% less |
| No stored references to locals; the locals stay | Database 454 to 303 MB. "Who uses this local" is then answered from the file |
| No stored name-only candidates | Database 454 to 428 MB, full build about 15% less |
| All of them | Full build 48–91 s, database 273 MB, 10 times the source |
| Integer path keys, estimated, not built | Database about 7.7 times the source |

G5's initial limits therefore need all of these. The 45 s build is an extrapolation to an idle machine, and the 2 s edit
is not reached for widely imported files: that needs the reach narrowed to the changed name.

Each risky assumption is tested by the cheapest step that can refute it: whether better answers help at all (step 1),
whether proof beyond one file can be cheap (step 2), whether it can be fast (step 4). Steps 1 and 2 use the present
store, so a failure points at one cause and no schema work is lost. The two open pull requests and the frozen branches
are left alone until the decision after step 1.

## Git

Base `main` at `0c13d84`; drafts on `docs/0003-redesign`. One branch and pull request per row, or per deletion group.

## Inputs and conditions

The four trees: provemap `0c13d84`, CodeGraph `1dd70eb`, Graphify `2229fd5`, SpannerCG `4ef0fe2`, read as text. The 32
questions and answers of 2026-12-22 become fixtures in step 1 with expected facts checked by hand.

## Commands and expected assertions

`cargo fmt --check`, `cargo clippy --locked`, `cargo test --locked --workspace`, the A1 commands and the differentials
all exit 0. The question suite prints its score and fails below the step's threshold.

## CI

One Windows test job, one accuracy and equality job, one lint and licence job. No time gate; the duration is reported.

## Risks

| Risk | Limit |
|---|---|
| The linker adds wrong links in new languages | Only scope, import and receiver make links; goldens before a level is shown; below its floor it is shown as `possible` |
| `possible` lists are long and hide the answer | They are counted and cut before links; G1 scores inside the budget |
| Narrower invalidation or not storing locals changes TypeScript and Rust results | Each is its own change, after a profile, with A1 and equality compared before and after |
| A deletion removes a needed guard | Deletion-only pull requests; goldens and equality must not move; the archive tag keeps the code |
| The question suite is tuned to four trees | The unseen questions of G1 limit tuning to the known questions; for other trees, the held-out run of G3 and the owner's daily work |
| G2 costs tokens | The owner approves each run's size first |
| Language front ends grow like the reference tools' | The 400-line limit is a decision point |

Undo: revert the pull request; graph databases are caches and rebuild. Closing pull requests and deleting branches are
separate, explicit owner decisions.

## Dependencies

Owner approval of this folder; a judge for each language after Python (candidates: gopls, jdtls, `tsc` with
`allowJs`; not yet evaluated); for G2, an existing tool run under the comparison-tool conditions of
docs/development.md.

## Evidence links

The runs of 2026-12-22 are summarised in intent.md and spec.md. The four databases, answers and scripts are kept
outside the repository on the development machine and are not verifiable from here. The edit-to-answer times and the
marks "correct", "partial" and "wrong" come from the evaluator's report, not from a saved log; step 1 measures them
again.

## Decided

The direction, by the owner on 2026-12-22: see intent.md, "Decisions". The documents themselves are not approved.

## Rejected alternatives

| Alternative | Reason |
|---|---|
| Rewrite from zero | Discards precision 1.000 and recall 0.791 (TypeScript development corpora, where CodeGraph 1.6.5 had 0.945 and 0.235) and Windows handling, to rebuild the same store |
| Continue 0002 as planned | Its next steps are a speed matrix and more records; neither changes a wrong answer |
| Copy CodeGraph's resolver breadth | 39,259 lines in one matcher; wrong links are its recurring defect |
| A level for the only definition of a name | Measured: mostly wrong for method calls; see spec.md, "Evidence" |
| Embed language servers | Needs installs and warm-up per language, and some run project code |
| Fork SpannerCG or CodeGraph | A Node runtime and heuristics without visible certainty |
| Stop now and use CodeGraph or Graphify | Possible, and the cheapest. No link from code to T-SQL was found in either (CodeGraph links Java methods to MyBatis XML), and independent tests show little cost gain. Not chosen before one G2 run, which includes an existing tool; the owner may choose it |
| Contribute to CodeGraph | It would bring T-SQL to more users, but visible certainty and no telemetry conflict with its design |
| Thin layer over SCIP | Compiler precision, but the owner must build an index per language and edit; no incremental answer, no T-SQL |
