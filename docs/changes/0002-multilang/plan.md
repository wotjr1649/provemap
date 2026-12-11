# 0002-multilang — Plan

Status: **draft** (revision 1, 2026-12-11; not approved — see status.md)

## Execution

- **Base:** `main` at `51e5c10` (revisions 12–14). Revision 15/A1 (branch `poc/watch-path-identity`, kept unmerged)
  is frozen; S1 measures it against main, and the owner decides from that evidence whether any of it returns, each
  part as its own slice.
- **Slices:** each step is one pull request with one contract, one implementation diff and its tests. Two reviews:
  an independent adversarial review of the step's design before code, and an independent review of the exact head
  before merge (docs/development.md, Review and merge).
- **Status:** status.md keeps the current step, the next action, open items and a Log of owner words; run evidence is
  linked, not pasted.
- **Measurements** run only from a registered plan committed before the run (inputs, builds, tool versions, settings,
  repetitions, stopping rule); results bind to commit, inputs, versions and platform.

## Steps

| Step | Work | Proof |
|---|---|---|
| S0 | These records; decisions D-032 to D-038; docs/development.md condition 2 (D-035); feature-ledger entries. | Adversarial review 0 open findings; owner approval in status.md. |
| S1 | Registered measurements, no product change: (a) qualification probes of CodeGraph v1.6.7 and graphify 0.9.129 under D-028 as amended by D-035 — languages, node and relation kinds, Markdown and SQL handling, watcher reflection per change kind, defaults; (b) main versus the frozen branch: save-to-reflect on rust-oxidedb, headlessui and ts-5000 with stage timings (parse, extract, resolve, store, checkpoint, recovery count); (c) test-time accounting of one full workspace run on main. | Measurement report; owner decisions on the watcher base and test tiers (Log). |
| S2 | Test tiers and CI (B11): split the workspace tests into pull-request, nightly and acceptance tiers by S1(c); the `ci` job keeps the pull-request tier only. Touches `.github/`: owner approval to merge. | B11. |
| S3 | Data location (B10): output admission before the lease in the product constructor; in-repository mode; architecture §2 and §10. | B10 tests on Windows. |
| S4 | Mixed indexing: language ownership on file and site rows, extractor dispatch by language, per-language invalidation reach, language filters in every resolver query; the mixed fixture; B3's runner with the Rust and TypeScript adapters; B5's rebuild test. Architecture §3, §5, §7, §11. | B2, B3, B4 (Rust, TypeScript, mixed), B5 (fixture). |
| S5 | Tier 0 detection and status per language (B1). Tier-1 symbols only after the owner decides the grammar dependency question (status, open question Q2). | B1. |
| S6 | Markdown extractor, document rules, `drift` (0001 P7 contract, A8) as a tier-2 language through B3. | 0001 A8; B3, B4, B5 rows. |
| S7 | Product binary: `index`, `status`, `query`, `serve` with architecture §8's tools (0001 P8 subset), host configuration. | B6; 0001 A9. |
| S8 | Speed and memory matrix (B7, B8, B9) for Rust, TypeScript, Markdown and mixed. A failing cell is a design question, never a re-run. | B7, B8, B9 report; owner caps for B8. |
| S9 | T-SQL extractor and binder, then TypeScript → T-SQL (0001 P5, P6) through B3; B7–B9 rows for T-SQL. | B12; B4, B5, B7–B9 rows. |

0001's P9 (held-out evaluation), P10 (notices, single binary) and P11 (MXC oracles) carry over after S9 unchanged.

## Risks

- Mixed indexing touches the invalidation and commit paths that 0001's equality proofs cover; S4 keeps every existing
  Rust and TypeScript differential and mutation test in the pull-request tier.
- The B7 margins may be unreachable on some cells; that is reported per cell and returns to the owner as a design
  question.
- Tool qualification may fail (dependency closure not provable under D-035); then that tool is not run and the owner
  is told.

## Proof kept

Registered plans, run outputs and review reports under the change's evidence directory or linked from status.md,
bound to commits; failures kept with their inputs.
