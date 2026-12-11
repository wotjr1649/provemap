# 0002-multilang — Plan

Status: **approved** (revision 3, 2026-12-11; approved with the change's revision-4 record set — see status.md)

## Execution

- **Base:** `main` at `51e5c10`: revision 12 (O-5 failure isolation, PR #29), the A1 quality verdicts (PR #31) and
  the WAL observation (PR #30). Revisions 13 (watch queue) and 14 (watch-store admission) were approved and
  implemented only on the frozen branch `poc/watch-path-identity`, with revision 15/A1; all of it is frozen there.
  S1 measures that branch against main; what may return, and when, is in spec.md, Preservation.
- **Slices:** a step holds one or more pull requests; each has one contract, one implementation diff and its tests,
  an independent adversarial review of its design before code, and an independent review of its exact head before
  merge (docs/development.md, Review and merge). A pull request touching a path AGENTS.md lists needs the owner's
  merge approval.
- **Proof labels:** a step's proof column names what it proves; "partial" marks a criterion whose remaining rows
  arrive in a later step, which the table names.
- **Status:** status.md keeps the current step, next action, open questions, the carry map and a Log of owner words;
  run evidence is linked, not pasted.
- **Measurements** run only from a registered plan (spec, Terms).

## Steps

| Step | Work | Proof |
|---|---|---|
| S0 | These records; decisions D-032 to D-038; docs/development.md condition 2 (D-035); feature-ledger entries; 0001's Stage set to suspended. | Adversarial review 0 open findings; owner approval in status.md. |
| S1 | Registered measurements, no product change: (a) qualification probes of CodeGraph v1.6.7 and graphify 0.9.129 under D-028 as amended by D-035 — languages, entity kinds, Markdown and SQL handling, watcher reflection per change kind, defaults; (b) main versus the frozen branch: save-to-reflect on rust-oxidedb, headlessui and ts-5000 with phase timings and recovery counts; (c) test-time accounting of one workspace run on main. | Report; owner decisions on test tiers (Log). |
| S2 | Test tiers and CI (B11) from S1(c): the tier table, the pull-request tier in `ci`, a scheduled nightly workflow, the acceptance command; docs/development.md Commands and CI updated. | B11 (budget observed on S2's own pull request and later ones). |
| S3 | Data location (B10), new on main's `data_dir.rs` and `store.rs` (no frozen code): output admission, the owner record and lifecycle, the bounded index check and in-repository mode; architecture §2, §3 (the confined index-read exception), §5 and §10. | B10. |
| S4 | Mixed indexing, as several pull requests, each leaving a valid product: (1) engine identity per O-8 (extractor and resolver versions) plus the default graph-content setting values, and language on file and site rows; (2) language filters in every resolver query, with the cross-language negative cases written failure-first; (3) only then extractor dispatch by language (mixed indexing switched on) and per-language invalidation reach, O-5 failure scope kept engine-wide; (4) B3's runner with the Rust and TypeScript adapters, the mixed fixture without Markdown, B5's rebuild test. Architecture §3, §5, §7, §11. | B2 (Rust and TypeScript; Markdown at S6), B3 without query (query at S7), B4 (Rust, TypeScript, mixed), B5 (fixture). |
| S5 | Tier-0 detection, the detection manifest, per-language status in the engine (B1). | B1. |
| S6 | Markdown extractor, document rules, `drift` (0001 P7 contract, A8) as a tier-2 language through B3; Markdown joins the mixed fixture. | 0001 A8; B2–B5 rows for Markdown. |
| S7 | Settings loader per O-10 (configured graph-content values in the engine identity); product binary `index`, `status` and `serve` with architecture §8's tools and host configuration (0001 P8). **First usable checkpoint:** a mixed repository with documents can be indexed and queried. | B6; B3 query rows; 0001 A9. |
| S8 | Speed and memory matrix for Rust, TypeScript, Markdown and mixed: B7, B8(a), B9, the owner's cap table B8(b). Source-bound pre-SQL evidence. A failing cell is a design question, never a re-run. | B7, B8(a)(b), B9 for those languages (partial until S10). |
| S9 | T-SQL extractor and binder, then TypeScript → T-SQL (0001 P5, P6) through B3; T-SQL joins the mixed fixture. | B12; B2–B5 rows for T-SQL. |
| S10 | Final closure at the final head: rows whose inputs or build changed since S8 are measured again under their registered plans, T-SQL rows added; B8(c); B13. Then 0001's P9 held-out A1 run, once; P10; P11 when O-1 allows. | B7–B9, B8(c), B13; 0001 A1 held-out, A11. |

## Risks

- Mixed indexing touches the invalidation and commit paths that 0001's equality proofs cover; S4 keeps every existing
  Rust and TypeScript differential and mutation test in the pull-request tier.
- The B7 margins may be unreachable on some cells; that is reported per cell and returns to the owner as a design
  question.
- Tool qualification may fail because D-035's dependency closure cannot be proven; then that tool is not run and the
  owner is told.
- The bounded index check refuses some legitimate repositories (split or sparse index); in-repository mode is then
  unavailable there, by design.

## Proof kept

Registered plans, run outputs and review reports linked from status.md, bound to commits; failures kept with their
inputs.
