# A1 command verdict repair

Status: proposed bounded repair, 2026-12-09. The owner selected "1. A1 판정 신뢰성 → 큐 안정성 순서로
진행하겠다." (A1 verdict reliability, followed by watcher queue stability). Independent adversarial scope review
precedes implementation. This selection does not approve merging PR #29 or PR #30.

## Existing requirement and defect

Spec A1 defines quality gates. `a1::report` calculates them but returns only formatted text; `a1_command` prints
that text and returns success even when a gate says FAILS. This repair enforces those existing gates through the
development CLI exit status. It changes no graph, metric, threshold, golden, corpus pin, held-out rule or product
runtime. It is not the new watcher/settings/identity contract amendment. The existing whole-language aggregate also
incorrectly includes the diagnostic `(uncovered)` row, contrary to the covered-site oracle contract. Correct that
population before enforcing the verdict; keep the separate diagnostic count and all approved formulas/thresholds.

## Scope and reuse

- Reuse the existing A1 counts, formulas, applicability rules, ordering and report formatting, with only the
  evidenced correction excluding `(uncovered)` from the whole aggregate. Produce a typed report and aggregate
  verdict from the same checks, never by parsing printed text. The only production callers are the two CLI branches;
  existing private-module tests inspect the report's text. No second metric implementation or compatibility wrapper.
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
   gate, whole-language failure despite passing kinds, and an eligible kind failing while the whole language passes.
   Also test report-only below-threshold kinds, Rust method-call aggregation, uncovered diagnostic exclusion, empty
   counts and duplicate input rejection. CLI failure checks require the expected failed gate, nonzero exit and
   mismatch record, so an unrelated input error cannot satisfy them. Child processes cannot find `gh` or inherit
   credentials, and process temp files stay within their unique fixture root.
3. Implement once in the shared report/check path, preserve all assertions and show the regressions pass. Confirm
   mismatch output remains available after gate failure and rendered text is unchanged for covered-site counts.
4. Run evaluator tests, workspace formatting/Clippy/licence/source/product-ban checks and existing development A1
   with the original pinned inputs/defaults. Before publication complete the repository's required Windows whole
   suite; the selected separate manual administrator route remains available for privilege-dependent tests.
5. Commit and obtain independent exact-head review. Keep local work on the pinned PR #29 head; wait for PR #29 to
   land before publishing this separate PR into main, so its diff contains only this repair. Refresh the base and
   preserve the validation provenance, then scan unpublished history and publish. Required current-head CI and owner
   merge approval remain mandatory. No push to main or inferred merge approval.

## Deferred boundaries

Trusted complete development cohorts, golden/header provenance, local-only CI evaluation and Windows workflow
wiring remain O-8. Queue capacities, durable loss/recovery, startup visibility and settings/engine identity need
their exact contract amendment and approval. Their design continues while the A1 repair is verified. Formal
timing and held-out evaluation keep their prerequisites; other development continues.
