# O-5 — Proposed contract and execution plan

Status: **owner-approved contract**, O-5 revision 12, 2026-12-09, at proposal commit `3d197c1` (status.md).
Implementation follows the required post-approval independent re-review. O-9 observations remain separate evidence.

## Exact approval package

The normative contract is [architecture section 13](../../architecture.md#13-o-5-failure-isolation-amendment-approved-revision-12),
with the revision-12 additions in intent.md, spec.md and plan.md. The owner approved these exact record edits and
this execution plan at `3d197c1`; they require post-approval independent re-review before implementation. No record
change is deferred for invention during coding.

## Why these boundaries are needed

At inspected commit `65707e3`, extraction returns only facts, parser failure can look like empty success and decoded
text is marked ok. One file I/O failure aborts healthy work. The queue has no production reader/caller, fresh_paths
hashes before its deadline and propagates read I/O, and reader completion ignores failed parse state. Ignore/existence
and HEAD probes can erase read errors into absence. Unknown package scan results can stay cached after a lock releases.
The periodic retry can be starved by event traffic, rollback errors are ignored and checkpoint busy results are lost.

The revised proposal therefore distinguishes scheduled work, committed input failures and discovery health; preserves
old facts without claiming them current; withdraws proofs conservatively during known transient failures; and keeps
SQL publication distinct from later checkpoint maintenance. It retains existing permanent-unknown resolver behavior.

## Interfaces and implementation order

1. Add a fallible extraction result and defined file outcomes. Update Rust/TypeScript/TSX, Toy and test extractors
   together. Use the installed parser's progress callback for the existing 10 s parse limit; catch ordinary Rust
   extraction unwinds at the per-file boundary. No dependency, timer thread, native-crash isolation or range recorder.
2. Add typed input/admission/HEAD/scan failures through confine.rs, discover.rs, index.rs, watch.rs, fresh.rs and
   TypeScript modules/packages. Keep known absence, refusal and transient failure distinct, including existing
   ancestor scans. Do not expand filesystem authority. Reuse existing scan identities and packages_changed retries.
3. Connect queue/failed_inputs/full_sweep_seen/rehash_owed/discovery health to the store and Report. Queue work is unversioned;
   failed_inputs/facts/proofs publish together. Same-hash or missing recovery and an empty first sweep must finish
   without a mandatory file replacement. Bump the existing compatibility/schema component; no DDL redesign.
4. Separate publication from checkpoint outcomes. Confirm rollback/autocommit before BUSY retry; explicitly reset
   TypeScript World and all attempted index state at rollback. Add a default no-op extractor cache-reset hook, with
   TypeScript clearing its existing World, rather than a new cache framework. Preserve committed version on a fatal
   post-COMMIT maintenance error and inspect the checkpoint row's busy flag. Keep startup rebuild vs runtime fatal
   corruption distinct.
5. Apply committed-failure transitions to invalidation, using existing Reach machinery. While any transient observed
   input remains unavailable, the extractor's sites are unresolved/input_pending. Existing cfg_unknown and edge
   parse_error semantics apply only when that gate is inactive. Rebind unchanged importers on entry and recovery.
6. Implement requested-only freshness with latched read-unavailable outcomes, same-snapshot status/queue/health,
   Windows path identity and permanent skips. Expose discovery health; current structural tools must not advertise
   retained historical relations as fresh. Keep the existing deadline, path count, budget and confinement limits.
7. Add a shared persisted-completion assessment and reuse it in evaluation index/edges, A1, differential dumps and
   other provemap-graph consumers. Independent oracle generation remains independent, with existing validation.
   A returning Ok or two empty failed parses cannot pass a normal corpus gate. Include the proposed canonical
   semantics and keep every threshold/held-out rule unchanged.

## Required fault and regression matrix

| Boundary | Assertion |
|---|---|
| Read error plus healthy edit | Healthy facts commit, prior unreadable facts/hash retained, new unreadable path pending; proofs withheld; release recovers to full equality. |
| Same-hash/missing/refused recovery | Failed state and work clear atomically without a replacement; security refusals remain safe; no invented current hash. |
| Queue registration/restart | Scheduled-but-unattempted and committed failures stay distinct; first failure with no fact changes withdraws proofs. |
| Parser outcomes | Successful empty, cancellation, unexpected failure and ordinary unwind differ; partial facts never survive; real callback wiring tested without sleeping 10 s. |
| Rules/discovery | Locked ignore/exclude/nested marker causes no unknown-admission publication or deletion, including a later ordinary edit before recovery. |
| Resolution and scans | New/retained JSON config, JavaScript under known/unknown allowJs, path-only input, Rust/Cargo and package declaration lock; unchanged importers rebind after recovery without an emitted event. |
| Retry and HEAD | Continuous events do not starve retry; after a failed rehash, unrelated edits use incremental work instead of immediately retrying the same debt; locked HEAD and changed-during-rehash remain owed; no immediate BUSY loop. |
| Transactions/maintenance | Failed rollback is fatal; cache state resets; graph/failed-set/queue cleanup atomic; busy checkpoint defers and fatal post-publication error names its committed version. |
| Reader | Mixed healthy/new-unreadable/case-variant/permanent-skip request, latched call vs subsequent recovery request, same-snapshot global health, real deadline and current limits. |
| Completion/equality | Empty first sweep ready; unexpected incomplete corpus run fails before metrics/dump; legitimate TS edge parse_error remains allowed; fault recovery equals independent full rebuild. |

Run focused Windows regressions, then applicable A1/A2/equality and repository checks for implemented code. Measure
callback overhead once in a declared diagnostic run, recording source/inputs/platform and failures. No retry to
obtain a preferred verdict. Native/abort/FFI/payload-disposal panics are outside recovery and remain explicitly fatal.

## Review and implementation boundary

Independent review 1 at `fe4e12b` found 8 open contract gaps, covered by architecture section 13 and this revised plan:
state distinction; typed discovery and historical health; failure classification/reason precedence; scan retry;
periodic/HEAD recovery; confirmed rollback and checkpoint results; bounded reader semantics; exact approved-record
and evaluation eligibility changes. The final proposal review at `3d197c1` had 0 open findings; owner approval
followed in this session. A new independent review now verifies the approved records before implementation.

O-9 observations use unchanged engine commit `8235403` and do not certify a hard WAL/latency gate. O-5 does not wait
for preliminary freshness completion. Existing local full-suite failure (four Windows symlink fixtures, OS 1314)
remains open: focused tests or hosted CI cannot be reported as that local suite passing. No host/security changes,
or test weakening is authorized by this contract. O-5 implementation is authorized only under the approved contract and its
post-approval independent review.
