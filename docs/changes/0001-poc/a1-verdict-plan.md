# A1 command verdict repair

Status: proposed bounded repair, 2026-12-09. The owner selected "1. A1 판정 신뢰성 → 큐 안정성 순서로
진행하겠다." (A1 verdict reliability, followed by watcher queue stability). Independent adversarial scope review
precedes implementation. This selection does not approve merging PR #29 or PR #30.

## Existing requirement and defect

Spec A1 defines quality gates. `a1::report` calculates them but returns only formatted text; `a1_command` prints
that text and returns success even when a gate says FAILS. This repair enforces those existing gates through the
development CLI exit status. It changes no graph, metric, threshold, golden, corpus pin, held-out rule or product
runtime. It is not the new watcher/settings/identity contract amendment.

## Scope and reuse

- Reuse the existing A1 counts, formulas, applicability rules, ordering and report formatting. Produce a typed
  aggregate verdict from the same checks that format the report, never by parsing the printed text. Keep the
  `report` text interface for existing report-only callers; no second metric implementation.
- Both existing `a1-rust` and `a1-typescript` commands print their full report and preserve requested mismatch
  output, then return nonzero if any applicable gate fails. Successful commands remain successful. Existing I/O,
  incomplete-index and held-out refusals remain errors. No new CLI switch or dependency is needed.
- Reject duplicate corpus IDs before fetching or indexing; duplicate inputs must not inflate statistical counts.
  Required CLI IDs and aggregate gate failure prevent empty input from becoming success. Selected local subsets
  remain supported; this repair does not certify them as the future full CI cohort.
- Generated CLI regression fixtures use only provemap-created source/text below a unique test-owned directory,
  pre-populated local trees, hand-written golden expectations and existing dependencies. Never execute generated
  source or run an oracle. Prevent network fallback in these tests; preserve failures and clean successful roots.
- Owning files: evaluator A1/report and CLI callers, their focused unit/process regression tests, architecture
  verification notes and this change's status. Do not edit approved intent/spec/plan records or CI configuration.

## Assertions and sequence

1. Independent scope review checks existing-contract authority, every caller, report compatibility, exit plumbing,
   fixture isolation and whether any proposed behavior instead requires an approved-record revision.
2. Before the fix, retain a failing regression that the real executable returns success on a known failing A1
   result. Include successful and failing generated comparisons through both language commands. Test each existing
   gate, whole-language failure despite passing kinds, report-only below-threshold kinds, Rust method-call
   aggregation, empty counts and duplicate input rejection without changing their statistical rules.
3. Implement once in the shared report/check path, preserve all assertions and show the regressions pass. Confirm
   mismatch output remains available after gate failure and report-only callers still receive unchanged text.
4. Run evaluator tests, workspace formatting/Clippy/licence/source/product-ban checks and existing development A1
   with the original pinned inputs/defaults. Before publication complete the repository's required Windows whole
   suite; the selected separate manual administrator route remains available for privilege-dependent tests.
5. Commit, obtain independent exact-head review, scan unpublished history and publish a separate PR into main,
   recording its dependency on PR #29 until that PR merges. Required current-head CI and owner merge approval
   remain mandatory. No push to main or inferred merge approval.

## Deferred boundaries

Trusted complete development cohorts, golden/header provenance, local-only CI evaluation and Windows workflow
wiring remain O-8. Queue capacities, durable loss/recovery, startup visibility and settings/engine identity need
their exact contract amendment and approval. Their design continues while the A1 repair is verified. Formal
timing and held-out evaluation keep their prerequisites; other development continues.
