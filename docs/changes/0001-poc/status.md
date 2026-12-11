# 0001-poc — Status

## Latest owner direction — 2026-12-10

The owner adopted the exact revision-15 proposal at
`3b06cc3d34d9d444ba102e5b02307a097422cc19` (proposal SHA-256
`6a9491c8bb886d4b05f406b91d85def046c15f58c10cf05bb8382963d3a9012d`), with the words:
`"- 개정 15 제안 3b06cc3d34d9d444ba102e5b02307a097422cc19을 승인하고, 계약 반영·독립 재검토 후 구현한다"를 채택하겠다.`
("I adopt: approve revision-15 proposal 3b06cc3..., then apply the contract, independently re-review and implement.")
The same message immediately limits the next action:
`바로 구현 진행보다. claude에서 현재까지 개발 진행 상황을 판단하고 앞으로 진행 방향을 분석해서 다시 제안하는것으로 한다.`
("Rather than proceeding directly to implementation, Claude should assess development progress, analyze the
future direction and propose it again.") The owner requests a summary handoff to right-pane Claude, checked
for defects and omissions before dispatch. Therefore this update records approval only: no normative record
is applied and no production change starts in this turn. The proposal file remains byte-for-byte frozen,
including its historical pre-approval status text. Exact-head independent design review has 0 open findings;
the separate readiness verdict is READY for proposal approval only, not product delivery. A later execution
still needs applied-record review, final-source proof and separate PR #32 merge approval.

Working handoff. Update it whenever work stops.

| Field | Value |
|---|---|
| Stage | Design in progress (P4; watcher path identity) |
| Approval | Owner, 2026-12-03, in chat: "웹검색과 서브에이전트로 적대적 검토, 검수, 리뷰, 평가후 문제 없으면 승인한다." (approve if an adversarial review with web search and subagents finds no problems). Condition met: the final check of revision 6 was CLEAN (no material findings); its six minor wording fixes were applied afterwards and not re-reviewed. |
| Approved records | intent.md, spec.md, plan.md revision 6 (2026-12-03); decisions D-011 to D-024 accepted. plan.md revision 7 (2026-12-04, toolchain pin 1.100.0 → 1.100.1 only), approved by the owner with the merge of PR #4 (Log). intent.md and plan.md revision 8 (2026-12-06, the CodeGraph comparison runs under D-028 without MXC; nothing else), approved by the owner with the merge of PR #15 (Log). plan.md revision 9 (2026-12-06, step P4s and the speed comparison for D-027; nothing else), approved by the owner with the merge of PR #16 (Log). plan.md revision 10 (2026-12-07, step P4r, the speed comparison for every supported language and the freshness comparison, for D-029; nothing else), approved by the owner with the merge of PR #22 (Log). plan.md revision 11 (2026-12-09, concurrent report-only preliminary measurements and removal of their completion dependency), approved by the owner's operating-policy selection in this session and independently reviewed (Log) |
| Current step | PR #29, A1 PR #31 and WAL PR #30 merged at owner-approved heads; prior administrator/A1/A2/CI successes remain source-bound. Replacement revision-15 proposal 3b06cc3 has exact-input independent design review 0 and a separate design READY. On 2026-12-10 the owner approved that exact proposal but explicitly deferred implementation: hand off to Claude for a fresh assessment of development progress and a new direction proposal first. Approved-record application was deferred during that assessment, which was delivered on 2026-12-10; the owner then selected two tracks (Log). Production source remains 9e7bb23 with its recorded holds; other development continues. |
| O-5 approved records | Revision 12: intent/spec/plan amendments, architecture section 13, and o5-design.md, approved by the owner's words in this session at `3d197c1` (Log). No PR #29 merge or host-setting change is approved by that contract approval. Revision 11's concurrent-measurement policy remains in force. |
| Queue approved records | Revision 13: intent/spec/plan amendments, architecture section 14 and watch-queue-contract.md; owner approved exact proposal `53b76480acd72297fd12eb536143e101ddde95bb` on 2026-12-09 (Log). Applied-record and baseline reviews passed before code. The later PR #30 merge has its own approval; no host change is approved. |
| Admission approved records | Revision 14: owner approved exact proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae` and its independent design READY on 2026-12-09 (Log), including all five owning-record amendments. Applied-record e4d876f review and integration 6a33439 review both had 0 open findings before S1 code. No queue-PR merge or host-setting change is approved. |
| Path identity decision | Revision 15 proposal `3b06cc3d34d9d444ba102e5b02307a097422cc19`, file SHA-256 `6a9491c8bb886d4b05f406b91d85def046c15f58c10cf05bb8382963d3a9012d`, approved by the owner on 2026-12-10 (Log). This is proposal approval, not applied-record or product readiness. The same message directs Claude to analyze progress and propose the next direction before implementation. No PR #32 merge or host-setting change is approved. |
| Verified-absence decision | Owner approved, 2026-12-10, in chat by selecting "승인" ("approve") on a question that named the exact text: verified-absence revision Part I/II, file SHA-256 `062e6fa6d8386e477413c83faabbb826bd0a343c7ad583065514657882c1ef0c` (draft r4, independent review 74: 0 open, 0 blocking), including the V1 expectation change, regression-4 wording, regression 12, B_scan = 65,536, invariant W and its activation requirement, routing rule 4.3, venue assumptions V-H/V-L/V-E with calibrations K0–K2, and the three existing-package windows-sys feature additions. Proposal approval only: the records are not yet applied; application, an independent applied-record review and failure-first implementation follow, and the feature stays disabled until W and K0–K2 hold. No merge or host-setting change is approved. |
| P6 promoted-variant revision | Owner approved, 2026-12-11, in chat by selecting "개정 승인 (추천)" ("approve the revision (recommended)") on a question that described review 88's proposal, with the option stating that it approves the revision exactly as Codex worded it in review 88 (owner question 2): revise only P6's promoted variant of the verified-absence record to an explicitly Content-only AR promotion case (the `.gitignore` event plus Modified(T,X), the four Stat-bearing P1 records not delivered in that positive case), requiring a named start, a real SweepPromoted, T's NotDiscovered observation with its own-duty and S_A prerequisites, Absent, committed coverage and retirement, no recovery, zero canary/name reads and final EQ; requiring F's new facts, one ordinary confined read of F and its committed X witness, without a native-duty verified(F)==1 read; preserving all original P1 and P6-stat assertions; any separate delayed-four control registers the late Added(T,X) mapped-ID refusal and recovery under unchanged E2. The owner accepts that the revised positive does not prove the original five-record P1 save through promotion. No product change to bypass Stat or E2 is approved. The revised record and fixtures are independently reviewed before they run. No merge or host-setting change is approved. |
| W1 workload revision | Owner approved, 2026-12-11, in chat by selecting "개정 승인 (추천)" ("approve the revision (recommended)") on a question that described the d94-diag result (ingress retained-capacity exhaustion at 256 during the held 64-target burst; no other cause) and review 92's proposed revision, with the option stating that it approves the revision exactly as Codex worded it in review 92: a bounded revision of stage-4 A1 W1's workload construction in plan-r2-delta-w1 — retain the 1,024 sources, WAVES=400 and outer GROUP=64, but replace each single 64-target held absence phase with fixed subphases of 8 targets, settled one at a time; preserve the same real-adapter same-root staging/write/rename operation, unique never-reused staging names, armed Waiting/disappearance checks, all five per-identity audit/coverage/read checks, no recovery in every positive phase, unchanged target bytes and fixed graph version, original readers and C/E audit-baseline requirements, 64 MiB trigger, 256 MiB ceiling, checkpoint-reset condition and deadlines; keep all product and capacity rules, A4a/W6 and their assertions unchanged; retain act-w1's original RED and provenance evidence; preregister the revised record-count/occupancy and outcome predictions; independently review the revised record and fixture before one bound execution. Any loss, unmet premise or unexpected result stops the work; no dropped or recovered subphase counts as W1 evidence, and no size tuning or rerun for colour is authorized. This does not close reviews 66 B4, 68 or 70, complete S11 or approve Stage completion. No merge or host-setting change is approved. |
| W1 child-deadline revision | Owner approved, 2026-12-11, in chat by selecting "60분 개정 승인 (추천)" ("approve the 60-minute revision (recommended)") on a question that described the d97-progress result (finite post-trigger RESTART busy backoff, no loss or failure, estimated 33–35 min) and review 97's proposed revision, stating that it approves it exactly as Codex worded it in review 97: a bounded revision of the full stage-4 A1 W1 child deadline from 15 minutes to 60 minutes, and an enclosing jobrun timeout of 3,900 seconds for its one newly predicted execution; applied only to a1_w1_metadata_only_absence and its full workload child; other child waits, including the progress diagnostic's 15-minute bound, unchanged; preserving the 1,024 sources, WAVES=400, GROUP=64, SUBPHASE=8, unique staging names, real-adapter operations, every five-check per-identity requirement, no recovery in positive phases, fixed target bytes/version, readers and C/E baseline, 64 MiB trigger, strict 256 MiB ceiling, checkpoint-reset gate, all existing local startup/hold/settle/audit deadlines, product capacity/loss/busy/checkpoint policies and failure cleanup; retaining the original RED and the act-w1b timeout as failed predictions; preregistering the final source, timing forecast and complete outcome; independently reviewing the applied deadline record and harness before one bound execution. Any loss, failed check, observer/cleanup failure, unmet local premise, new deadline or unexpected result stops work with evidence; no size tuning or rerun for colour. This revises only the whole-child timing premise, does not count a diagnostic as acceptance, does not close reviews 66 B4, 68 or 70, and does not complete S11 or approve Stage completion or merge. |
| Last commit | see `git log` |
| Next action | Revision 15 stage 2 (store, schema component 4) is implemented on `poc/watch-path-identity` per stage-2 plan v3 (Codex review 45 PASS) with the review-46, 47 and 48 corrections (Log). Stage 3 (producer) is implemented on the same branch per stage-3 plan v4 and its delta (Codex review 54 PASS), local commits `5c92484`..`5e0bc10`, with the review-55 corrections after it (Log); its evidence is in the stage-3 ledger outside the repository. Its gate is recorded (Log). Stage 4 (native consumer) is in progress on the same branch per stage-4 plan v3 (Codex review 59 PASS): seams `b2fb9aa`, failure-first tests `2e74f44` and their corrections `a3e9aa4`, behaviour commits 4.2 `a073838`, 4.3a `d83e26d`, 4.3b `a1504e9`, 4.4 `69fc0e0` and 4.5 with their fixture fixes and the review-60 corrections (Log); its evidence is in the stage-4 ledger outside the repository. Correction r3 (Codex review 70 accepted its non-WAL steps) is implemented up to its documents step (Log). Amendment A1 (verified absence) is implemented and active since `307a64a`, with its P6, W1-workload and W1-deadline revisions applied under the owner's 2026-12-11 approvals (rows above; Log). Its post-activation evidence matches its predictions: act-p7b, act-w1c and act-int (stage-4 ledger). Next: the final-source `cargo test --workspace --locked --no-fail-fast` (A1 S12), then the stage-4 adversarial review. The owner's acceptance is not recorded and Stage is not done. Delivery stays one PR after stage 6; nothing is pushed. |

## Open items

| ID | Item | Owner | Unblocks |
|---|---|---|---|
| O-1 | Windows update for MXC (D-008). When the owner says it is done: check `cmd /c ver` against the MXC requirement, then P11 starts by writing the probe procedure from the MXC documentation. Record the owner's message in the Log. | owner | P11 |
| O-2 | Repository security settings, after P0's first CI run: branch protection on `main` requiring the `ci` check, merge commits only, no force-push or deletion, enforced for administrators; read-only default workflow token; approval for fork workflows; secret scanning with push protection; private vulnerability reporting. **Authorized** by the owner on 2026-12-03: the agent applies exactly these settings once the `ci` check has run on the P0 pull request, then records them in the Log. | agent (authorized); done 2026-12-04 (the fork-approval level after PR #3 merged; Log) | D-010 merges |
| O-4 | Reparse points: every reparse point is refused during the PoC (owner decision, 2026-12-04, Log). **Closed** by the owner on 2026-12-06 (Log): cloud-synced folders are not supported in the PoC, so the refusal is not narrowed by tag and no cloud-folder test runs (architecture §10, §12). A10's placeholder rule is tested without a cloud folder in O-8. | owner; closed 2026-12-06 | — |
| O-3 | Tag rulesets on the three grammar repositories, so their tags cannot be moved or deleted. **Authorized** by the owner on 2026-12-06 (an AskUserQuestion selection, quoted with its option text in the Log): once this record is on `main`, the agent creates exactly one ruleset on each of `wotjr1649/tree-sitter-rust`, `wotjr1649/tree-sitter-typescript` and `wotjr1649/tree-sitter-mssql` with `POST /repos/{owner}/{repo}/rulesets` and the body `{"name":"protect-tags","target":"tag","enforcement":"active","bypass_actors":[],"conditions":{"ref_name":{"include":["~ALL"],"exclude":[]}},"rules":[{"type":"update"},{"type":"deletion"}]}`, reads each back and records it in the Log. Creating tags stays allowed, and builds never depend on tags (Cargo.toml pins each `rev`; CI checks the resolved commits). An administrator can still edit or disable a ruleset, so this guards against mistakes and non-administrator credentials only. A mistaken tag is fixed only with the owner's approval: disable the ruleset, fix the tag, enable it again, and record it in the Log. | agent (authorized 2026-12-06); done 2026-12-06 (Log) | supply-chain hardening |
| O-5 | Architecture §10's 10 s wall-clock parse timeout (`parse_timeout`) is not implemented: no extractor bounds a parse (found 2026-12-06 while moving extraction to worker threads). Owner decisions 2026-12-06 (Log): implemented after P4s ends, in one pull request with the failure isolation the 2026-12-06 audit found missing (H2: one I/O error fails a whole sweep or update; H3: any other error, or a panic, ends the writer loop) and the architecture.md change it needs; its design points are in the Log. | agent | §10 conformance |
| O-6 | Since PR #17 a sweep or update reads every changed file before extracting any, so it holds all their bytes at once: each file is capped at 4 MiB, the total is not (Codex's automated review of PR #17, index.rs:696; recorded 2026-12-06). Fix: extract in batches bounded by their total bytes, the facts still recorded in read order, with P4s's graph equality. The owner added H1 to the same pull request (2026-12-06, Log): a file whose mtime changed but whose content did not is read and hashed again at every 10 s sweep, and one skipped as binary is read again. | agent; P4s's second pull request (owner decision 2026-12-06, Log); fixed with H1 in P4s's second pull request (Log) | bounded memory on large repositories |
| O-7 | Repository settings chosen by the owner on 2026-12-06 (an AskUserQuestion selection, quoted with its option text in the Log), applied by the agent once this record is on `main`: Dependabot alerts on (`PUT /repos/wotjr1649/provemap/vulnerability-alerts`; before: off, `GET` answers 404); Dependabot security updates stay off (no automatic pull requests; `GET /repos/wotjr1649/provemap/automated-security-fixes` answers `{"enabled":false,"paused":false}` before and after); Actions permissions `{"enabled":true,"allowed_actions":"all","sha_pinning_required":true}` (`PUT /repos/wotjr1649/provemap/actions/permissions`, every field sent; before: the same with `sha_pinning_required` false). Each of the three is read back and recorded in the Log. Not chosen: cargo-deny advisories in CI, Dependabot security-update pull requests. | agent (authorized 2026-12-06); done 2026-12-06 (Log) | supply-chain hardening |
| O-8 | Contract alignment before P4d (owner decision 2026-12-06, Log), in one pull request after P4s ends, since it changes the canonical dump that P4s's graph equality compares: the engine id with the extractor and resolver versions (architecture §2; `data_dir.rs` has the schema version only); A1's development part in CI (spec.md names CI as A1's place, but CI runs only rust-crawdad's A2; the held-out part still runs once, at P9), which touches `.github/` and so needs the owner's merge approval; tree walks (architecture §10) and parse status (§5 `files`, §8 `status`, §11 canonical dump) aligned with the code (the walks recurse to a depth of 128; `parse_status` is `ok` or `unsupported_encoding`, never a parse error, and `error_ranges` is always empty); and A10's placeholder rule tested without a cloud folder: a unit test of `attribute_refusal` for the offline and both recall attributes (the recall attributes cannot be set with `SetFileAttributesW`), and a Windows test that sets `FILE_ATTRIBUTE_OFFLINE` on a file and on a directory and checks that discovery, updates, `fresh_paths`, the confined read and the TypeScript resolver's probes report or treat them as `placeholder`. | agent | P4d; §2, §10, A1 and A10 conformance |
| O-9 | Measurements before any storage redesign (owner decision 2026-12-06, Log), at the head that ends P4s and never during a speed session: the WAL's peak during a full build (one write transaction, so no checkpoint can finish before it commits), peak memory, and save-to-commit latency, on the largest development corpora and a synthetic tree of 5,000 files, each bound to commit, inputs, tool versions and platform. A4's "WAL under 256 MiB" and the P2b latency figures were measured on a toy graph before PR #17. | agent | A4 evidence; storage decisions |
| O-10 | User settings (owner decisions 2026-12-07, Log; D-030): a settings file, `settings.json` in `%USERPROFILE%\.provemap\` (the folder replaceable by `PROVEMAP_HOME`), holds every tuning value, every limit that changes graph content and every answer limit, with today's values as defaults; definitional constants (schema and format versions, symbol kind names, language facts such as Rust's prelude, Windows attribute bits, the SQL schema) stay in code. A graph-content limit is recorded in the store and the engine identity, and a change to one rebuilds the graph in full; gates and measurements use the defaults. Strict JSON through `serde_json`: an unknown key or an out-of-range value refuses to start, with an error naming the key and the allowed range; a JSON Schema generated with `schemars` serves editors (`$schema`). Only the user's file, read at startup; no file in a repository is read; the engine library takes the values and never reads the file, so tests run on the defaults. Designed after P4r's Rust speed comparison, together with O-8, without waiting for preliminary freshness completion (revision 11), through changes to intent, spec, plan and architecture that the owner approves. | agent | — |
| O-11 | Tiered debounce (owner decision 2026-12-07, Log; D-031): while few files are pending (for example at most 8), commit 50 ms after the last event; otherwise 300 ms, and at most 1,000 ms after the first event, as now. The threshold and waits are fixed by a test of save patterns (in-place and rename saves) and recorded. The watcher change and its architecture §4 update in one pull request, which needs the owner's merge approval, before P4r starts, so that P4r's sessions and its preliminary freshness comparison run with it and P4r's criteria apply unchanged. It changes only the watcher, not the indexer or store a full index runs; its pull request runs P4s's graph-equality checks against the commit it starts from. Reason: with equal 300 ms waits for one file, provemap's lead over CodeGraph rests on the work after the wait (provemap's about 25–40 ms by the P2b and P3 figures; CodeGraph's unmeasured), so a ratio of 1.10 is uncertain. | agent; done in the tiered-debounce pull request (`poc/o11-tiered-debounce`, Log) | the freshness comparison |
| O-12 | Revision 15 stage-1 obligations carried to later stages, each written failure-first before the code it covers (Log 2026-12-10). Coverage not yet exercised: regression 7; regression 4 beyond its store-layer rows (stage 2 ran the debt-tuple persistence, role merge, contradiction collapse and origin-transition rows; the native consumer and role coverage remain); regression 10 beyond its store-layer rows (stage 2 ran the store-level metadata-only checkpoint rows; the indexer and physical metadata-only workloads remain); regression 2 beyond its store-layer rows (stage 2 ran replace/remove identity and map validity; the native/simulated consumer and role coverage remain); the native and simulated rows of 1, 3 and 5 (final-cut loss, restart); regression 3's Unicode/case-only rename, same-name replacement and atomic retirement of old spelling and identity; regression 6's excluded churn, ignore/package inputs and refused/IO/placeholder paths; the live-producer half of 11. Schema-4 init, reset and corruption of 8 ran in the stage-2 store matrix. Stage 3: ingress compaction keeps one `Absorbed` per send or updates `settled(n)` under review. Stage 4: the commit that first emits `StatTransfer`/`StatCleared` adds a trace self-check, and a BUSY transfer emits `StatTransfer { busy: true }` (without it the BUSY regression ends observer-inconclusive); every new writer of either watch marker emits a traced event; a byte-read counter proves no bytes before the alias refusals (nested marker, .gitignore, control reads); name the HEAD-alias outcome chosen; a same-stat directory-target regression (an existing child rewritten with the same stat); `AttemptStarted` uses the same `retry_head`/`sweep` values passed to `run_attempt`. Stage 4: native generations restart with each session (from 1), so a repeated generation never shows persisted debt current; a consumer must not accept persisted debt because a generation matches. Stage 5: the first `ci` run on windows-2025 shows the 8.3 alias setup succeeding; a setup failure there goes to the owner and is never skipped. Disclosed, unchanged: the polled `recovery_sampled` detectors, the 300 ms BUSY sleep and the 1 s removal reads in the integration tests are corroboration; the trace tests are primary. Not yet executed on any source: the 1.17 boundary and edit phases, and the removal twin's window from its covering commit to the first idle wait; their first stage-4 run must show each one reached, not observer-inconclusive, before its colour counts. Finite windows: the removal twin ends at the first idle wait and the integration removal reads sample HEAD 1 s after the removal, so neither proves the absence of a HEAD read or other work after that point; stage 4 adds a check against its actual scheduling. `Waiting` carries no wake time, so an idle wait is not "nothing scheduled": before stage 4 relies on the twin, add a test-only wake field (or end at an idle wait whose wake is the periodic deadline). The stage-4 trace self-check shows every scheduled stat or HEAD follow-up in `Waiting` (as `pending` or a new field) or inside the attempt. If stage 4 changes when the full marker may clear, the indexed-edit regression also asserts `recovery_route(&seen)` is empty. From review 42 (stage-1 gate, non-blocking): the removal twin's post-cover checks see only traced commits and take no snapshot at the idle terminal, so stage 4 either holds that idle wait and checks the five invariants there (removal kept, stat clear, HEAD "original", failed-HEAD debt, old canary) or makes every new commit path, including metadata-only writes of `head` or `rehash_owed`, emit `Written` or a stat event; the stage-4 trace self-check keeps `Waiting` as the last step before `events.receive`, which the 1.17 held-wait injection depends on; 1.17 checks stat retention only at the edit's commit, a finite window like the others; clearing a watch marker means deleting its meta row, never writing "false" or NULL (stage 2 reads a NULL marker as an error), as the stage-1 assertions expect, and any other choice changes those tests only through review. From stage 2 (plan v3 §8), exact conditions, not completed items: until stage 4 changes `queue::complete` failure-first (`revision15_stat_walk_completion_cannot_clear_unverified_content`), a completed active watch row drops its native tuple through the origin trigger without role coverage, so no production path may call `register_native` before that change and the stage-3 transport stays ignored by the old consumer; `native_paths` returns owned strings without an encoded-length reservation, so no production caller may use it until the stage-4 consumer reserves the copy, folds and probe buffers before the first owned allocation (proposal:150–154); stage 2 has no native-debt reader or covered-role mutation, which stage 4 adds with its own tests; the indexer does not yet hand metadata-only outcomes to `checkpoint`/`checkpoint_owed` and `Report` does not yet carry stat health (stage 4); nothing sets `native_map_valid` yet (stage 4); `finish_metadata` refuses a replaced or removed file or a set edge but does not yet check `set_head`, `set_meta` or `set_progress`. This is a constraint, not an open choice: architecture §5 already limits metadata-only commits to native identity, native debt and the stat-health marker, and HEAD, `walk_inputs`, `failed_inputs`, `full_sweep_seen` and `rehash_owed` are versioned, so when stage 4 adopts `finish_metadata` it first adds a failing test and then a refusal for writes of those keys; any other policy needs an owner-approved revision. From the stage-3 reviews 55 and 56 (non-blocking, later-stage obligations): no case yet drives `Producer`/`Watches` over a native retirement that leaks (the adapter child and a fake-registrar Watches case cover the two halves), so stage 4 adds that integration case; after `Packet::PortFailed` the leaked slots keep their registry entries and a later `unwatch` returns Ok without a completion witness (fatal already set; stage 4 moves those paths to the failed-retirement set and poisons, failure-first); after a fatal or panic each further retirement in the same reconciliation still waits its full 2 s (stage 4 fails it at once, failure-first); the loss-race test has no negative control showing that a loss raised after the handoff returns is still sampled at the cut (stage 4 adds it); the unwind child's lower bound measures from after `Session::start` returns and can fail falsely under preemption (stage 4 measures from a held point before `ready`); native session fixtures share `target/r15-native-venue` and follow the checkout's volume, so a ReFS Dev Drive or network checkout refuses admission there (stage 5 records the CI volume and venue); `StopOnDrop` does not join and the standalone loss-race test has no stop guard (test cleanup only); native fixtures write no identity `evidence.txt` before their assertions; the 300 ms settle in `real_adapter_reports_fixture_ids` is corroboration, not a causal barrier; an `ERROR_ACCESS_DENIED` read on a still-present directory re-arms without a loss, as notify does, and a stale slot replaced by a direct install is not cancelled (both kept; stage 4 may change them only failure-first and through review). From stage-4 correction r3 (open): G-1 — a same-directory atomic save whose temporary file is absent at routing or vanishes after its registration takes conservative full recovery; `revision15_same_directory_atomic_save_gap_g1` (simulated) and `revision15_real_adapter_same_directory_atomic_save_gap_g1` stay RED with their routes witnessed, never relabelled GREEN, until the verified-absence revision, if the owner approves it, defines its rule for both sites (the stat or promoted sweep guard, and the named-update read whose verified read is `Missing`) with its own tests, including the negatives of review 66 B1. Since amendment A1 (active from `307a64a`), G-1 is closed only for A1-eligible duties: both G-1 tests carry A1's checks and are GREEN (act-lib2), and every other such record stays conservative full recovery. N22 (a committing non-watch writer between a live registration and its attempt) is not constructible on current source; it stays open and is never passed. L-N2 — a non-watch `sweep` or `update` that meets persisted native debt returns `WatchUnverified`; stage 5 adds a failure-first test and then either subsumes the debt under the unchanged admission, failure, parse and HEAD rules or refuses with a typed, documented error, reviewed then. Stage-5 move list (L-N8): the watch_queue rows that may be RED (`losses_during_ordinary_and_recovery_publication_are_in_the_commit_cut`, `startup_barrier_and_the_fifo_after_hash_have_separate_publications`, `forced_hash_while_head_is_unavailable_does_not_trigger_early_head_retry`) and the three V fixtures (`consumer_reserves_normalization_for_the_entire_rename_or_discards_its_watch_debt`, `ordinary_events_recover_failed_replacement_registration_then_use_stable_polling`, `a_slow_incomplete_recovery_yields_to_the_accepted_event_before_its_periodic_retry`), expected RED until stage 5; `o5_periodic_retry_runs_during_continuous_unrelated_events` stays timing-dependent under the stage-5 determinism obligation. The promoted-sweep hold keeps a residual timing dependence: a missed promotion or missing debt is observer-inconclusive, never GREEN (a test-maintenance limit). Item 10 (W6): the physical metadata-only workload shows, from a fenced WAL audit that never reads `graph.db-shm`, committed native-debt registration with the expected role and file IDs and its later discharge for every held group, with no recovery commit; this is committed class coverage, not per-operation causation (a delayed record about the same IDs would satisfy it equally), and it counts only from a C or an E baseline (an H baseline, or any epoch change, is inconclusive). | agent | revision 15 stages 2–6 |

## Proof

### P0

- Local, at commit `465fd12` (the code after review 1; later P0 commits change only this file), Windows 11 x64 development machine,
  rustc and cargo 1.100.0, cargo-deny 0.22.1, cargo run with `CC`/`CXX` unset: `cargo fmt --all --check` pass;
  `cargo clippy --workspace --all-targets --locked -- -D warnings` pass; `cargo test --workspace --locked` pass
  (3 smoke tests); `cargo deny check licenses sources` "licenses ok, sources ok";
  `cargo deny --workspace --exclude provemap-eval check bans` "bans ok"; `scripts/check-git-revs.ps1` pass;
  `git diff --exit-code Cargo.lock` clean. A throwaway crate under `.scratch/` using `std::net::TcpStream::connect`
  and `std::net::UdpSocket::bind` fails clippy (`disallowed_types`, `disallowed_methods`).
- `eval/kinds.toml`: every node type and field it names exists in the pinned grammars' `node-types.json`
  (rust, typescript and tsx), and each path step's child type is allowed in that field (31 rules).
- CI on `50efe4f`: [run 47227666910](https://github.com/wotjr1649/provemap/actions/runs/47227666910) — `ci` (windows-2025) success, `linux`
  (ubuntu-24.04) success. Latest green run before this status commit, on `1f24f72`:
  [run 47229259035](https://github.com/wotjr1649/provemap/actions/runs/47229259035) — `ci` success, `linux` success.

### Toolchain 1.100.1

- Local, at commit `ee3e171`, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`) and cargo
  1.100.1, cargo-deny 0.22.1, cargo run with `CC`/`CXX` unset: the five development.md commands,
  `scripts/check-git-revs.ps1` and `git diff --exit-code Cargo.lock` all pass; `Cargo.lock` is unchanged.
- CI on `39bc174`: [run 47233799642](https://github.com/wotjr1649/provemap/actions/runs/47233799642) — `ci` success, `linux` success; both runners used 1.100.1
  from `rust-toolchain.toml`.

### P1

- Local, at commit `b230c09`, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run
  with `CC`/`CXX` unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`
  and `cargo test --workspace --locked` pass (`crates/provemap-engine/tests/store.rs`: 16 passed); `Cargo.lock`
  unchanged.
- A4 (a), in process (`a4a_readers_never_see_mixed_versions_while_the_writer_commits_2000_versions`): 2,000
  committed versions while four readers queried continuously. Each version's file hashes, symbol names and edge
  targets carry its version number; every answer derives the version from its data alone, checks that all its data
  agrees, and must equal the `graph_version` the answer carries. About 2,870 answers per reader, about 288 of them
  `min_version` calls with `reached` checked; constant `db_epoch`; versions never go back; largest WAL 4,264,232
  bytes (limit 256 MiB). These numbers come from `cargo test -p provemap-engine --locked --test store -- --nocapture`
  at `b230c09`.
- Mutation checks at `0405d45` (each source change applied alone, the named test run, the source restored): reader
  without `BEGIN`/`COMMIT` → A4 (a) fails ("mixes versions"); version read in one read transaction and the query in
  the next (`COMMIT; BEGIN` between them, review 1) → A4 (a) fails ("answer mixes versions"); `commit` ignoring a
  failed step → `a_failed_step_keeps_the_transaction_from_committing` fails; `quick_check` result ignored →
  `damage_past_the_first_pages_is_found_and_rebuilt` fails. At `868b555`: the in-place reset always failing →
  `a_damaged_database_is_reset_while_readers_hold_it_open` fails on Windows (deleting the file a reader holds open fails
  with OS error 32). At `b230c09`: readers ignoring the replacement mark →
  `a_damaged_schema_page_is_replaced_once_readers_let_go` fails (Windows-only test; Linux runs the other 15).
- A4 (c) (`a4c_different_engine_ids_use_separate_directories_and_never_touch_each_other`): two engine ids on one root
  use separate directories under one repo id, hold both leases at once, and reopening one leaves the other's
  `db_epoch`, version and dump unchanged.
- CI on `56e2684` (before review 1): [run 47239330670](https://github.com/wotjr1649/provemap/actions/runs/47239330670) —
  `ci` success (Windows, store tests 12 passed) and `linux` success (store tests 12 passed). The `ci` check on the
  pull request's head is the merge gate.

### P2a

- Local, at commit `355fe56`, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run
  with `CC`/`CXX` unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked` (new: `confine` 6, `index` 6, `differential` 2 passed; `store` 16 and `smoke` 3
  still pass) and both `cargo deny` commands pass; `Cargo.lock` unchanged.
- A2 harness on the toy extractor (`a2_incremental_equals_full_on_50_seeds`): 50 seeds, 541 operations; after every
  operation the incremental dump equals a fresh full build's dump. Operations run: add 77 (`def` and `use` lines),
  remove 74, rename 26, reorder 40, write 40, delete 24, case-rename 33, move 30, raw bytes 41, re-encode 48,
  `.gitignore` rewrite 38, `.GitIgnore` written and reported in that case 24, nested repository added or removed 28
  (18 drew nothing to do). The dumps showed `resolved`, `candidate`, `unresolved` with `no_such_target` and with
  `ambiguous_name`, and UTF-8, UTF-8 with BOM, UTF-16LE and unsupported encodings; the test asserts this coverage.
- Invalidator mutation test (`invalidator_mutations_are_caught`): rule 1 off → seed 0 fails (the commit is refused:
  a site without an edge); rule 2 off → seed 0 fails at operation 9 (dumps differ); rule 6 off → no seed fails. Rule 6
  cannot fail with the toy language, where a site resolves by name alone, so any change of a target key adds or removes
  a key with that name (rule 2); the test asserts that and Rust exercises rule 6 from P3. Rules 3–5 need imports,
  resolution inputs and file paths and come with the language extractors.
- Harness sensitivity (source change applied alone, test run, source restored): at `93733b1`, an update that does not
  sweep after a `.gitignore` edit fails A2 at seed 0; a binary check that never fires passes A2, as expected, because
  full and incremental builds apply it alike (`a_full_build_applies_every_discovery_rule` checks it). At `355fe56`,
  each review-1 fix undone alone fails a test: no directory check above a read → `the_confined_read_refuses_every_hostile_path`;
  the old sweep trigger (exact `.gitignore`, root `.git` only) → A2; no case-folded expectation for absent paths →
  `a_deleted_file_named_in_another_case`; no re-read of hard-link siblings → `hard_links_stay_equal_to_a_full_build`. At `3da1fdf`, each review-2 fix
  undone alone fails `spellings_and_ignored_links_stay_equal_to_a_full_build`: no stored-spelling lookup in `look` (the
  `fresh_paths` check), a case-sensitive check for indexed files below a path, no siblings for an ignored name. At `ee3e171`, no siblings for a
  skipped name fails `hard_links_stay_equal_to_a_full_build`.
- A10 for the P2 callers (`tests/confine.rs`, Windows): symbolic links to a file and a directory, a directory link to
  a UNC target, junctions inside and outside the root, names ending in a dot or space, `CON.toy`, `COM¹.toy`, `nul`,
  an alternate data stream, `..`, UNC, `\\?\UNC`, `\\.\`, `\\?\GLOBALROOT` and pipe paths, and absolute paths outside
  the root are refused by the confined read, absent from discovery (reported as skipped), never indexed by updates and
  reported as skipped by `fresh_paths`; every directory below the root on a path is checked by its own directory entry
  before anything below it is touched; `\\?\` forms of local paths, other case and backslashes resolve to the same
  file; 8.3 aliases (in TEMP, where 8.3 names exist) resolve to long names for the read, updates and `fresh_paths`.
  Cloud placeholders are decided from directory-entry attributes before any open (`attribute_refusal`); a test with
  real placeholders needs a cloud folder and runs on the development machine with the later A10 work.
- `fresh_paths` (`fresh_paths_wait_for_the_index_and_report_what_they_skip`, `a_deleted_file_named_in_another_case`):
  an up-to-date path answers at once; a saved, unindexed change is pending (`reached: false` after 50 ms) and is
  answered with `reached: true` once the writer commits it; a deleted file named in another case is pending while
  the index holds it; ignored, binary, too-large and `..` paths are reported as skipped; more than 16 paths is an
  error.
- Hard links and spellings (`hard_links_stay_equal_to_a_full_build`, `spellings_and_ignored_links_stay_equal_to_a_full_build`,
  Windows): a file with two names changed through one, by an update naming only that one and by a sweep, and turned
  binary, back to text and too large through one name; a name whose
  ignore pattern matches only another case; case-only renames there and back; a deleted directory named in another
  case; a hard link in an ignored directory changed through that name — each update equals a full build.

### P2b

- Local, at commit `9fc76cc`, Windows 11 Pro x64 (10.0.26200), Intel Core Ultra 9 285H, 31 GB RAM, NTFS volume,
  rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run with `CC`/`CXX` unset: `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (new: `watch` 7
  passed, 1 ignored — the spike; `confine` 6, `index` 6, `differential` 2, `store` 16, `smoke` 3 still pass);
  `Cargo.lock` unchanged.
- **Latency spike** (`latency_spike_5000_files`, `cargo test --release --locked -p provemap-engine --test watch --
  --ignored --nocapture`, at `c3ce3c0`): 5,000 toy files (8 lines each, 3 `def` and 5 `use` over 2,000 names, 50 × 10
  directories, fixed seed) under `target/tmp`; the real watcher with the default timing (300 ms quiet, 1,000 ms cap,
  10 s sweep); 200 single-file in-place saves, then 200 saves through a temporary file renamed over the original, each
  timed from the end of the write (or rename) until a reader sees the new hash, 50–150 ms apart. Startup build 6.63 s.
  Save-to-commit: in-place **p50 324.2 ms, p95 333.5 ms, max 876.7 ms**; rename **p50 325.2 ms, p95 333.3 ms,
  max 337.1 ms** — within the 500 ms gate; the plan continues. The in-place maximum is a single save among 200; its cause
  was not measured (a save that arrives while a periodic sweep runs waits for it); review 3 saw an in-place maximum of
  1,358 ms at `0c1d113` (p95 334.4 ms). The spike is bound to `c3ce3c0`; `9fc76cc` changes only when a sweep reads
  `HEAD`, which no save in the spike runs. (Earlier runs: at `dd6c060`, in-place only, p95 335.9 ms; at `46ff5fa`, in-place p95 332.9 ms and
  rename p95 334.8 ms; review 1 measured rename saves at `fd8bb6f` at p95 407.9 ms, before directory modifications
  were dropped.)
- Watcher (`the_watcher_alone_keeps_the_graph_equal_to_a_full_build`, periodic sweep off): a save, a new file, a
  rename, a move into a new directory, a directory rename, a directory delete, a write in an ignored directory, a
  directory renamed out of an ignored name, a `.gitignore` edit, a delete and a 21-file burst each reach a graph equal
  to a full build (about 280–300 ms each).
- Missed events (injected events): an overflow notice runs a sweep; a `.git/HEAD` change hashes every file (a change
  that keeps size and mtime is found) and the new `HEAD` is stored with the version; a `HEAD` change whose own event
  was lost behind an overflow notice is still found
  (`overflow_head_changes_and_the_periodic_sweep_catch_missed_events`); with no event at all the periodic sweep (2 s in
  the test) brings a change in (same test); a `HEAD` changed while stopped hashes every file at startup
  (`a_head_changed_while_stopped_hashes_every_file_at_startup`); a rehash that fails on a file held without sharing
  stays owed and the periodic sweep completes it (`a_failed_rehash_is_retried_by_the_periodic_sweep`, Windows); a
  rehash records the `HEAD` it read before hashing, so a checkout that ends during it still owes a rehash
  (`a_head_that_changes_during_a_rehash_still_owes_one`).
- Event filter and debounce (`ignored_paths_and_git_churn_are_dropped_before_they_arm_the_timer`,
  `debounce_waits_for_quiet_and_caps_the_delay`): ignored paths and directories (decided as directories), nested
  repositories' files, git's own files and modifications of directories are dropped; `.git/HEAD`, `.git/info/exclude`,
  nested `.git`, `.gitignore` and 8.3 aliases are kept.
- Sensitivity (source change applied alone, `watch` tests run, source restored): at `dd6c060`, a HEAD change that runs
  a stat sweep instead of hashing every file, an ignored overflow notice and no periodic sweep each fail
  `overflow_head_changes_and_the_periodic_sweep_catch_missed_events`, and keeping ignored paths fails the event-filter
  test; at `46ff5fa`, clearing an owed rehash on failure fails `a_failed_rehash_is_retried_by_the_periodic_sweep`, no
  startup comparison fails `a_head_changed_while_stopped_hashes_every_file_at_startup`, and deciding directories as
  files or keeping directory modifications fails the event-filter test; at `c3ce3c0`, no `HEAD` comparison before a
  commit fails the three `HEAD` tests, and dropping rename events of directories fails
  `the_watcher_alone_keeps_the_graph_equal_to_a_full_build`; at `9fc76cc`, reading `HEAD` after hashing fails
  `a_head_that_changes_during_a_rehash_still_owes_one`.
- Not proven here: A3's freshness budgets (P9) and the CI runner's timing; the spike runs only when asked, as the plan
  names the development machine.

## Audit history

| Date | Records | Result |
|---|---|---|
| 2026-12-03 | revision 1 | HOLD (pre-build audit) |
| 2026-12-03 | revision 2 | HOLD (re-audit) |
| 2026-12-03 | revision 3 | Focused audits and confirmations; then an adversarial review (design, facts, security and licences, handoff) found problems |
| 2026-12-03 | revision 4 | Verification review found problems (Wilson-feasible gates, held-out secrecy, T-SQL oracle bias, worktree gitdir, review bound to head SHA, crate-relative mentions, trust-boundary paths, CI corpus fetch) |
| 2026-12-03 | revision 5 | Verification found two material gaps (held-out failure policy, judge files missing from D-023) and minor items |
| 2026-12-03 | revision 6 | Final check CLEAN; six minor wording fixes applied |

### P3a

- Local, at commit `bbaf5c4`, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run
  with `CC`/`CXX` unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked` (new: `provemap-eval` 8 passed) and both `cargo deny` commands pass.
- Fetcher tests (`crates/provemap-eval/src/fetch.rs`, on synthetic archives): the strip list removes `.cargo/`,
  `Rust-Toolchain.toml`, `NuGet.Config`, a nested `AGENTS.md` and `.Claude/` in any letter case; a symbolic link is
  skipped and reported; `..`, a reserved device name (`con.rs`), an alternate data stream, a trailing dot, an entry
  outside the top directory and two paths differing only in case each fail the fetch; the tree digest ignores archive
  order, changes with a file's content, and equals the digest of the tree already on disk; an archive with more entries
  (of any type), more new directories, a longer path, a larger file or more bytes than the limits fails. `eval/corpora.toml` checks
  (`crates/provemap-eval/src/corpora.rs`): the first batch's held-out flags must follow the hash rule, and corpora added
  in a later batch change neither that set nor their own chosen flags; a listed repository is found in any letter case
  and with `.git`. Live: `fetch-candidate` for the held-out `pinecrew/tini`, and for `dguo/strsim-rs` (the former name
  that redirects to `rapidfuzz/strsim-rs`), and for the fork `claudiouzelac/rust-algorithms` at the listed commit of
  `rust-rust-algorithms` and at its own head `d8ab73b` (refused through its fork source `EbTech/rust-algorithms`), is
  refused before anything is fetched. Each of these checks fails with its fix undone (no
  entry, directory or path limit; later batches in the hash rule or in its check; case-sensitive lookup; no commit
  match).
- `eval/corpora.toml`: 18 Rust corpora (Log, 2026-12-04), each fetched with `fetch-candidate` at its pinned commit
  through `gh api` and read statically: one `Cargo.toml`, no dependency entries in any table, no `build` key, no
  `build.rs`, no `proc_macro` use, edition 2018–2024, a licence file. Two use nightly attributes: `reregex`
  (`#![feature(drain_filter)]`) and `json-rust`'s benchmark (`#![feature(test)]`). `rs-case` had
  `rust-toolchain.toml` stripped. Held out by the id-hash rule (checked by `the_committed_list_is_valid`): `rust-emily-language`,
  `rust-json-rust`, `rust-opis-rs`, `rust-rs-case`, `rust-strsim-rs`, `rust-tini`; their candidate copies were
  deleted after their entries were written. The other 12 were re-checked with `provemap-eval fetch` (digest ok), and
  `fetch rust-tini` without `--held-out-approved` is refused. `rust-crawdad` has `alt_commit` `ba78d3a` for the A2 branch
  switch (seven commits earlier and the first without the `bench` member, whose dependencies an older candidate had);
  it meets the same checks, and `fetch rust-crawdad --alt` gives its digest.

### P3b

- Local, at commit `8d939ec`, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run
  with `CC`/`CXX` unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked` (`provemap-eval`: 12 passed) and both `cargo deny` commands pass.
- Converter tests (`crates/provemap-eval/src/scip.rs`, `golden.rs`, `kinds.rs`, on hand-encoded SCIP indexes): a BOM,
  CRLF and a two-byte character before a site give the right byte offsets; a position inside a character fails;
  `local N` symbols are matched within their document only; a file module's target is the name in its `mod x;`,
  which is not a site; a crate root's target is the empty span at the start of its file; a shorthand field site has
  the field and the local as targets; a symbol without a definition marks the edge `external`; sites at
  uncovered node types (literals, primitive types) are dropped; each Rust rule of `eval/kinds.toml` that the test
  source reaches gives its kind; `eval/goldens/SHA256SUMS` equals the sums of the committed goldens.
- Goldens of the 12 development corpora, 2026-12-04: `golden-rust` with rust-analyzer
  `0.3.3130-standalone (37721d1413 2026-11-22)` (release `2026-11-23`), toolchain `1.100.1-x86_64-pc-windows-msvc`,
  on the fetched trees (digests re-checked): 45,231 edges at covered sites. Every site and every target except 19
  crate-root targets (empty spans) is an identifier in the source text, 1,472 targets are names in `mod x;`, no target
  spans a whole file, and outside `imports` a target's name equals the site's (all 45,231 edges checked by a script,
  0 mismatches). A second run into another directory gave the same `SHA256SUMS`.

### P3c

- Local, at commit `42eb4be`, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run
  with `CC`/`CXX` unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`
  and `cargo test --workspace --locked` pass (new: `crates/provemap-engine/tests/rust.rs` 44 passed, including both A5
  cases, the regression tests of reviews 1–6, a deep-file test and Rust update-equals-full tests; `provemap-eval` 15 passed); the differential test and its invalidator mutation test still pass.
- A5 (`crates/provemap-engine/tests/rust.rs`): two functions `f` in modules `a` and `b`; a file switches
  `use a::f as g` to `use b::f as g`, saves, then deletes the call, once with the import and call in one file and
  once with the import re-exported from another module. After each save the old edge is gone, the new edge points at
  the right definition and name span, and the dump equals a full build.
- A1 on the development part (12 corpora, goldens of P3b, `provemap-eval a1-rust`; oracle `external` answers outside
  the recall and coverage denominators, Log 2026-12-04):

```
group            resolved precision  wilson   oracle   recall coverage mean cand  ext agree
calls                1250    1.0000  0.9969     1408   0.8878   0.9815    1.0870     0.8688
calls (method)          0         -  0.0000     3086   0.0000   0.6666    1.6683     0.0000
implements             99    1.0000  0.9626       99   1.0000   1.0000         -     0.8350
imports              2280    1.0000  0.9983     2309   0.9874   0.9887    1.0000     0.9690
references          15078    1.0000  0.9997    19023   0.7926   0.9878    1.2288     0.5951
type_ref             3507    1.0000  0.9989     3520   0.9963   0.9980    1.0000     0.8109
rust (whole)        22214    1.0000  0.9998    26359   0.8427   0.9890    1.3862     0.5205
```

  0 wrong `resolved` edges among 22,214; 0 `resolved` edges at sites the kind table does not cover. Every gate holds
  for Rust as a whole and for `calls` (path-qualified), `imports` and `type_ref`; `implements` (99 resolved edges)
  is reported only. Method calls are reported apart and are never `resolved` (owner decision, Log). The remaining misses are mostly
  sites inside macro arguments (`macro_unexpanded`, 2,657), method calls without a written receiver type, and
  `cfg_unknown` sites (about 150, mainly `feature = "std"` in ct-codecs). This is the development part only;
  acceptance is decided on the held-out part at P9.


### P3d

- Local, at commit `de6449f` (rustc 1.100.1, Windows 11 Pro x86_64, release `provemap-eval`, 4 threads): `differential-rust
  rust-crawdad --seeds 50` (commit `45218a6` and `alt_commit` `ba78d3a`, digests checked): seeds 0..50, 566 operations,
  every dump equal to a full build (81.7 s). `--mutation --seeds 100` (119.1 s): each rule disabled fails a seed — rule 1
  seed 0 op 0, rule 2 seed 0 op 16, rule 3 seed 28 op 17, rule 4 seed 3 op 6, rule 5 seed 4 op 3, rule 6 seed 0 op 12.
- Fan-out and commit time of a definition named `new` (`edit-cost-rust rust-crawdad --name new --reps 7`, release,
  rust-crawdad `45218a6`, 2,152 sites, full build about 108 ms; median [range]):

  | definition | edit | sites re-resolved (edited file / elsewhere) | commit time |
  |---|---|---|---|
  | `builder.rs:52` `Builder::new` | signature | 840 (802 / 38) | 40.0 ms [38.7–48.5] |
  | `builder.rs:52` `Builder::new` | rename | 840 (802 / 38) | 39.6 ms [37.0–50.2] |
  | `mapper.rs:14` `CodeMapper::new` | signature | 160 (118 / 42) | 9.9 ms [9.4–23.5] |
  | `mapper.rs:14` `CodeMapper::new` | rename | 244 (118 / 126) | 12.6 ms [12.0–25.8] |

  Measured by the implementing subagent on the working tree of `937036c`; the lead did not rerun it. After review 1 the
  site counts are unchanged; the subagent's rerun gave slower times on a loaded machine (71/77 ms and 20/25 ms medians).
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace
  --locked` pass (tests/rust.rs 57). A1 on the development part is unchanged (22,214 resolved, 0 wrong).
- CI: the `ci` job runs the same 50 seeds and the mutation test on rust-crawdad fetched into the runner's temporary
  directory (run linked from the pull request).

### P4a

- Local, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run with `CC`/`CXX`
  unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo test --workspace --locked` pass; `the_committed_list_is_valid` checks the TypeScript held-out flags.
- `eval/corpora.toml`: 15 TypeScript corpora (Log, 2026-12-05), each fetched with `fetch-candidate` at its pinned
  commit through `gh api` and read statically: a licence file on the A11 list, the file types, and the `package.json`
  lifecycle scripts (`install`, `postinstall`, `prepare`; recorded as `install_scripts` and never run). The fetcher
  stripped `AGENTS.md` from fluent-reader, vscode-languageserver-node, ky and h3, `CLAUDE.md` from h3 and `.npmrc` from swr
  and ky, and skipped one link in h3. SwitchHosts also holds a Tauri crate with `build.rs` (`build_scripts`; only its
  TypeScript is used); headlessui holds 35 `.vue` files. Held out by the id-hash rule: `typescript-fluent-reader`,
  `typescript-fp-ts`, `typescript-ky`, `typescript-switchhosts`, `typescript-ts-pattern`; their candidate copies were
  deleted after their entries were written. The other 10 were re-fetched with `provemap-eval fetch` (digest ok), and
  `fetch typescript-ky` without `--held-out-approved` is refused.

### P4b

- Local, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), cargo run with `CC`/`CXX` unset:
  `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo test --workspace --locked` pass (`provemap-eval`: 29 tests); `a1-rust` on the 12 Rust development corpora
  still gives 22,214 resolved, precision 1.0000, every gate holding.
- Converter tests (`crates/provemap-eval/src/tsgolden.rs`, `golden.rs`, `kinds.rs`): UTF-16 columns of BOM-less lines, a
  lone CR as a line break, a position inside a character fails, Content-Length framing, `targetSelectionRange` name
  spans, module answers as the empty span at the start of the file, nameless definitions taking the name they are
  assigned to, declarations dropped, sites inside parse errors dropped, both grammars' covered sites, every `[typescript]` rule of `eval/kinds.toml` reached
  in TS and TSX; names of import and export clauses (every form, `declare module` blocks included) checked against tsc
  7.0.2's recorded answers on a synthetic project (79 sites): import bindings are followed to their in-corpus
  definitions, and a clause name tsc cannot follow is a site without targets, never a dropped declaration; the
  `compact-1` format reads back to the same edges and refuses out-of-range indices, short or truncated rows and an
  unknown format. Each fix was undone in turn and its test failed.
- Goldens of the 10 development corpora, 2026-12-05: `golden-typescript` with `tsc --lsp --stdio` 7.0.2 on the fetched
  trees (digests checked before and after; tsc writes nothing there), 1,778 files, 450,316 sites: 360,275 edges, 232,503
  with in-corpus targets and 127,772 without (TypeScript records no external/none split; Log), 10.1 MB in `compact-1`.
  By kind: references 204,663, calls 112,840, type_ref 27,611, imports 14,377, extends 591, implements 193 (the last two
  stay below the 1,000 edges a kind needs to be gated alone). Dropped: 87,343 declarations, 1,543 declarations with
  other definitions and 1,155 sites inside parse errors (`ERROR` nodes in seven files: swr `src/_internal/types.ts`,
  `src/infinite/types.ts`, `src/mutation/types.ts`; mobx `packages/mobx/src/api/action.ts`, `api/computed.ts`,
  `api/observable.ts`, `packages/mobx/src/mobx.ts`); targets inside those regions may still be named by edges from
  other files. Counted from the goldens (site and target texts sliced by UTF-8 byte offsets from the BOM-less file bytes, without newline translation; a target
  is named when its text is an identifier or private name): every site is an identifier or property name; 1,541
  (edge, target) pairs are module (empty) spans; 6,266 pairs have nameless targets (call and construct signatures,
  string names, unnamed functions; 1,365 edges have only such targets); outside `imports`, 1,940 pairs name a target
  other than the site's text (constructors, renamed imports and exports, default imports, value aliases). A second run
  by the lead into another directory gave identical files.

### P4c

- Local, Windows 11 x64 development machine, rustc 1.100.1 (`20ddd0171 2026-11-25`), release build, cargo run with
  `CC`/`CXX` unset: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo test --workspace --locked` pass (`tests/typescript.rs`: 104 tests); `a1-rust` on the 12 Rust development corpora
  is unchanged (22,214 resolved, precision 1.0000).
- A1 on the TypeScript development part (`a1-typescript` on the 10 development corpora against the P4b goldens; rerun by
  the lead with the same result, after review 14): every gate holds, 0 wrong `resolved` edges.

  | group | resolved | precision | Wilson | oracle | recall | coverage | mean cand |
  |---|---|---|---|---|---|---|---|
  | calls | 38,508 | 1.0000 | 0.9999 | 49,068 | 0.7848 | 0.9335 | 2.58 |
  | imports | 8,624 | 1.0000 | 0.9996 | 8,811 | 0.9788 | 0.9788 | – |
  | references | 120,265 | 1.0000 | 1.0000 | 158,125 | 0.7606 | 0.8641 | 1.90 |
  | type_ref | 15,788 | 1.0000 | 0.9998 | 15,842 | 0.9966 | 0.9969 | 1.98 |
  | extends (reported) | 480 | 1.0000 | 0.9921 | 480 | 1.0000 | 1.0000 | – |
  | implements (reported) | 177 | 1.0000 | 0.9788 | 177 | 1.0000 | 1.0000 | – |
  | whole | 183,842 | 1.0000 | 1.0000 | 232,503 | 0.7907 | 0.8925 | 2.16 |

  Full builds take 0.33 s (tsyringe) to 10.1 s (headlessui). Wrong edges found on the way (297, then 15, 5, 0) became
  regression tests in `tests/typescript.rs` before their fixes; with all fixes reverted at once 13 tests failed (the
  implementer's run, not repeated by the lead).
- Module resolution runs `oxc_resolver` over an index-backed file system; a unit test covers each rejected path form
  (absolute, UNC, device, drive-letter, `file:`) as `outside_root` (A10). Invalidation is conservative (shortcut, P4d):
  any TypeScript or JSON symbol change, or any file added or removed, re-resolves every TypeScript site; tests check that
  an update equals a full build after import, barrel and tsconfig changes.

## Log

- 2026-12-03 — Repository workspace created locally; design records drafted from the research in
  [docs/research/2026-12-03-landscape.md](../../research/2026-12-03-landscape.md).
- 2026-12-03 — Design approved (revision 6). These records were pushed as the first commit on `main` of the new public
  repository `wotjr1649/provemap` (Apache-2.0); no CI, branch protection or other settings exist yet.
- 2026-12-03 — Owner, in chat, chose "에이전트 적용 허용 (추천)" (allow the agent to apply the O-2 settings after
  P0's first CI run) and agreed that this record is merged right away.
- 2026-12-04 — Owner decision (session instructions): the `curl.exe` built into Windows may be run, by its full path,
  only for GET requests to `https://crates.io/api/v1/` without `-L`, for publication dates; its Tools-table row in
  `docs/development.md` was committed on `poc/p00-workspace` before the first call. Version used: curl 8.21.0
  (Windows; libcurl 8.21.0, Schannel). Requests sent a generic User-Agent, about one per second.
- 2026-12-04 — P0 versions (newest non-yanked, non-pre-release version whose crates.io `created_at` is at least
  7 × 24 hours before the check at 2026-12-03 23:06 UTC): tree-sitter `=0.27.2`, comrak `=1.2.0`, rusqlite
  `=0.43.0`, rmcp `=3.12.0`, tokio `^1.54.1`, schemars `^1.2.3`, notify `=9.0.0`, blake3 `^1.8.8`, oxc_resolver
  `=11.24.3`, ignore `=0.4.35`, fs4 `=1.1.0` (depends on windows-sys `^0.61`), windows-sys `=0.61.2`, serde
  `=1.0.229`, serde_json `=1.0.154`, clap `=4.6.10`, anyhow `=1.0.105`, thiserror `=2.0.21`, rayon `=1.12.0`. All equal
  the expected pins. The grammar crates use the recorded revs (tags rust v1.0.0, typescript v3.1.0, mssql v2.9.0);
  `tree-check` resolved as a git dependency, so no vendoring; no feature-name fallback was needed.
- 2026-12-04 — `Cargo.lock`: created with `cargo generate-lockfile`; transitive packages newer than 7 days held back
  with `cargo update -p <name>@<version> --precise <older>`: anstream 1.0.1→1.0.0, anstyle 1.0.15→1.0.14,
  anstyle-parse 1.0.1→1.0.0, anstyle-query 1.1.6→1.1.5, anstyle-wincon 3.0.12→3.0.11 (dropping windows-sys and
  windows-link 0.101.0), arrayvec 0.7.9→0.7.8, blake3 1.8.9→1.8.8, cc 1.12.0→1.11.3, colorchoice 1.0.6→1.0.5,
  find-msvc-tools 0.1.16→0.1.15, jiff 1.1.0→1.0.3 (with jiff-static), jiff-core 1.1.0→1.0.2, rmcp-macros
  3.12.1→3.12.0, sha2 0.11.3→0.11.1. Result: 208 packages, none yanked; the list with publication dates is in PR #3.
- 2026-12-04 — Owner decision (AskUserQuestion), quoted: "0.2.19 예외 허용 (추천)" (allow the 0.2.19 exception):
  pin-project-lite 0.2.19, published 2026-12-02, is the one exception to the 7-day rule. tokio 1.54.1 requires
  `^0.2.11`, and 0.2.11–0.2.18 are yanked for a soundness bug fixed in 0.2.19. Static check: its `src/lib.rs` (its only
  compiled file; no build script) is identical to tag `v0.2.19` of `taiki-e/pin-project-lite`, and the change from
  0.2.18 is the documented `macro_rules` fix.
- 2026-12-04 — Tools and actions: rustc and cargo 1.100.0; cargo-deny 0.22.1 (published 2026-11-24; 0.22.2 and 0.22.3
  were too new), installed with `cargo install --locked --version 0.22.1 cargo-deny`; `actions/checkout` v7.0.1
  (published 2026-07-20; a lightweight tag) at commit `3d3c42e5aac5ba805825da76410c181273ba90b1`. The first CI run
  showed that the runners' rustup reads `rust-toolchain.toml` (1.100.0 installed and active on windows-2025 and
  ubuntu-24.04), so the workflow needed no change.
- 2026-12-04 — Readings of the session instructions used in P0: curl sends a generic User-Agent at about one request
  per second, and "published at least 7 days before today" means `created_at` at least 7 × 24 hours before the
  current UTC time; "newest" skips yanked and pre-release versions; `^` entries stay caret requirements with the
  lower bound raised to the chosen version, while fs4, windows-sys and the "exact versions under the policy" use `=`;
  a semver-incompatible result or one conflicting with a decision would have been an owner question (none occurred);
  row P0's "Pins below; `Cargo.lock`" means the whole pin table is declared in `[workspace.dependencies]` and depended
  on now by the crate that will use it; the 7-day rule covers transitive packages; the workflow also runs on pushes
  to `main`; only GitHub's own `actions/*` actions, at their newest release published at least 7 days earlier; O-2
  fields it does not mention stay off or unset; O-2 names no fork-approval level, so the owner was asked.
- 2026-12-04 — Builder choices (plan notes): smoke tests and fixtures live in `crates/provemap-engine`, the crate that
  depends on the parsers; windows-sys is a `cfg(windows)` dependency; the clippy `tokio::net` entries use
  `allow-invalid` because tokio's `net` feature is off and the engine does not depend on tokio; the informational
  Linux job runs all tests; the required check is bound to the GitHub Actions app. In `eval/kinds.toml`: covered Rust
  sites are `identifier`, `type_identifier`, `field_identifier` and `shorthand_field_identifier`, covered
  TypeScript/TSX sites `identifier`, `type_identifier`, `property_identifier`, `private_property_identifier` and
  `shorthand_property_identifier`; every Rust call that is not a method call counts as path-qualified; macro names and
  JSX element names fall under `references`; `new X()` is `calls`; `export { x } from "…"` is `imports`; T-SQL kinds
  map from `sys.objects.type`. Cargo 1.100's `cargo::unused_dependencies` lint warns about pinned crates not used
  yet; it does not fail any check.
- 2026-12-04 — O-2 applied after the `ci` check ran on PR #3 ([run 47227666910](https://github.com/wotjr1649/provemap/actions/runs/47227666910)). Changed:
  merge commits only (squash and rebase merges off); branch protection on `main` requiring the `ci` check (GitHub
  Actions app, `app_id` 15368; branches need not be up to date), enforced for administrators, force pushes and
  deletion off, and no required reviews, linear history, conversation resolution, signatures, push restrictions or
  lock; private vulnerability reporting on. Already as O-2 lists, unchanged: read-only default workflow token
  (`default_workflow_permissions: read`, `can_approve_pull_request_reviews: false`), secret scanning with push
  protection. Read back at 2026-12-03 23:37 UTC: `allow_merge_commit: true`, `allow_squash_merge: false`,
  `allow_rebase_merge: false`, `secret_scanning: enabled`, `secret_scanning_push_protection: enabled`; protection
  `required_status_checks: {strict: false, contexts: ["ci"], checks: [{context: "ci", app_id: 15368}]}`,
  `enforce_admins: true`, `allow_force_pushes: false`, `allow_deletions: false`, required reviews, restrictions,
  linear history, conversation resolution, signatures, lock and block creations all off; workflow token `read`;
  fork approval `first_time_contributors`; private vulnerability reporting `enabled: true`.
- 2026-12-04 — Owner's answer on the fork-workflow approval level (AskUserQuestion; O-2 names no level), quoted:
  "모든 외부 기여자 승인 (추천)" (require approval for all external contributors). Setting: Actions approval for fork
  pull-request workflows (`fork-pr-contributor-approval`) = `all_external_contributors`, replacing
  `first_time_contributors`. It is applied after PR #3 merges, once this record is on `main`.
- 2026-12-04 — Owner, in chat, quoted: "rust가 새로운 버전이 나왔는데 업데이트 하고 진행해도 좋다." (the update to the new
  Rust release may be made). The new release is 1.100.1 (rustup, built 2026-11-25). Not done in P0: plan.md pins the
  toolchain to 1.100.0, a change to it is an approved-record revision, and upgrades go in their own pull requests;
  proposed as a separate pull request after P0.
- 2026-12-04 — Review 1 of PR #3 at `1f24f72` by an independent read-only reviewer agent (report posted verbatim as a
  pull-request comment): 1 minor finding — TypeScript `import X = A.B` parses as `import_alias`, outside
  `import_statement`, so its sites fell through to `references`. Fixed in `465fd12` with an `imports` rule
  `within = "import_alias"` (checked against the typescript and tsx `node-types.json`).
- 2026-12-04 — P0 merged. Owner's merge approval, in chat, quoted: "PR #3 (head 8483f29) 병합을 승인한다" (I approve
  merging PR #3 (head 8483f29)); quoted in a PR #3 comment, then merged with
  `gh pr merge 3 --merge --match-head-commit 8483f29d334827656dec302267d6b399246fa132 --delete-branch`. Merge
  commit `161c888723661b8309b6fe57bd8b0d9c0fe698ff` (2026-12-04 00:03 UTC); branch `poc/p00-workspace` deleted.
- 2026-12-04 — O-2 completed: fork pull-request workflow approval set to `all_external_contributors` after PR #3 merged
  with this choice recorded on `main`; read back 2026-12-04 00:03 UTC: `{"approval_policy":"all_external_contributors"}`.
- 2026-12-04 — Owner, in chat, quoted: "Rust 1.100.1 업데이트 PR 진행해" (go ahead with the Rust 1.100.1 update pull
  request). PR #4 pins `rust-toolchain.toml` to 1.100.1 (rustc `20ddd0171`, built 2026-11-25, installed with
  `rustup toolchain install`) and revises plan.md to revision 7, which changes only the sentence pinning the toolchain.
  The owner's merge approval of PR #4 is the approval of revision 7; an independent review checks it first.
- 2026-12-04 — PR #4 merged. Owner's approval, in chat, quoted: "PR #4 (head 379fd31) 병합과 plan.md revision 7을
  승인한다." (I approve merging PR #4 (head 379fd31) and plan.md revision 7); quoted in a PR #4 comment, then merged
  with `gh pr merge 4 --merge --match-head-commit 379fd311d1191f35d39adcf420e4138fd12b4c4a --delete-branch`. Merge
  commit `ba9cbb55762e7b0bb7c9042bd459962ecd3da8a4` (2026-12-04 00:26 UTC); plan.md revision 7 is approved; branch
  `chore/rust-1.100.1` deleted.
- 2026-12-04 — Owner, in chat, quoted: "P1 시작해" (start P1). Branch `poc/p01-storage` from `ba9cbb5`.
- 2026-12-04 — P1 built in PR #5: `model`, `data_dir` and `store` in `provemap-engine`, tests in
  `crates/provemap-engine/tests/store.rs`. Design notes: edge targets live in their own table (`edge_targets`), so a
  candidate set is a set of symbol keys; `names_fts` uses FTS5's trigram tokenizer, which matches only queries of three
  or more characters, so two-character names (common in Korean) need a separate lookup when search is built; a commit
  is refused while a changed file has a site without an edge or any edge targets a symbol that no longer exists.
- 2026-12-04 — PR #5 review 1 (head `d26a17b`): 3 findings, fixed in `0405d45`. (1) The A4 (a) test did not tie an
  answer's data to the version it carried, so a read protocol with two transactions passed; answers now derive their
  version from their data and must equal `graph_version`. (2) A failed step left partial writes that a later
  `commit` would commit; a `WriteTxn` now records any failed step and refuses to commit. (3) Damage outside the pages
  `open` touches went unnoticed; the writer now runs `PRAGMA quick_check` when it opens the database and offers
  `Writer::rebuild` for damage met later. The dump also orders candidate sets with `json_group_array(… ORDER BY …)`
  instead of relying on subquery order.
- 2026-12-04 — PR #5 review 2 (head `68c33d3`): the three review-1 findings verified fixed; 1 new finding, fixed in
  `868b555`: on Windows, deleting a damaged `graph.db` fails while any reader holds it open, and `rebuild` then lost
  the lease. The writer now empties the file in place (`writable_schema` → delete the schema rows → `VACUUM`, which
  stays in WAL mode and reads only the schema page), falling back to deleting only when that fails (a damaged header or schema page); `rebuild` takes
  `&mut self` and keeps the writer on error. SQLite's `SQLITE_DBCONFIG_RESET_DATABASE` + `VACUUM` was tried first and
  fails with "database is locked" while another connection is open. New test
  `a_damaged_database_is_reset_while_readers_hold_it_open`.
- 2026-12-04 — PR #5 review 3 (head `de8fcf5`): finding 4 verified fixed; 1 new finding, fixed in `b230c09`: when the
  schema page itself is damaged, the in-place reset cannot run and deleting fails on Windows while a reader holds the
  file, and such a reader keeps answering from its page cache without noticing. The writer now writes
  `graph.db.reset` before deleting, retries the delete for up to 2 s, and otherwise fails, leaving the mark so the next
  writer finishes the replacement; readers check for the mark before every read, drop their connection and answer
  with a corruption error, and reopen once the mark is gone. Off Windows the delete succeeds at once and a reader that
  never saw the mark keeps reading the deleted file; this is a `shortcut:` comment in `store.rs`, to handle when a
  second platform is supported. New Windows-only test `a_damaged_schema_page_is_replaced_once_readers_let_go`.
- 2026-12-04 — PR #5 merged. Owner's merge approval, in chat, quoted: "PR #5 (head 7de1897) 병합을 승인한다" (I approve
  merging PR #5 (head 7de1897)); quoted in a PR #5 comment, then merged with
  `gh pr merge 5 --merge --match-head-commit 7de1897e6a070a00b8710e51a78e17797a2acb14 --delete-branch`. Merge commit
  `3be53b6bd4e03a0088b7bb1c6f01438e4d081f11` (2026-12-04 02:21 UTC); branch `poc/p01-storage` deleted.
- 2026-12-04 — Open risk from PR #5 review 4: replacing a damaged database whose schema page is unreadable depends on a
  writer trying again. If every reader stays idle through the writer's 2 s wait, the writer fails and drops the lease,
  and reads fail with the replacement error until a process takes the lease again; the 2 s lease retry of §2 comes
  with `serve`/`index` and must be checked to finish the replacement then.
- 2026-12-04 — P2 split into two pull requests. The agent asked with AskUserQuestion "P2를 어떤 방식으로 진행할까요?" (how
  should P2 proceed?); the owner chose "두 PR로 분할 (추천)" (split into two pull requests (recommended)): P2a — confined
  filesystem module, discovery, hashing, full and incremental indexing, toy extractor, differential harness, mutation
  test, `fresh_paths`; P2b — watcher, debounce, periodic sweep, latency spike. Owner, in chat, quoted: "P2 시작해."
  (start P2). Branch `poc/p02a-indexing` from `3be53b6`.
- 2026-12-04 — P2a built in PR #6 (`confine`, `discover`, `index`, `toy`, `fresh` in `provemap-engine`). Readings of
  architecture §3 and §10 the reviewer and the owner should check: (1) a file that is neither UTF-8 nor UTF-16 with a
  BOM is stored as a path-only record (`parse_status` `unsupported_encoding`, no facts) rather than left out, so later
  links to it can report `unsupported_encoding`; binary files and files above 4 MiB are left out and reported as
  skipped. (2) The NUL-byte binary test does not apply to files that start with a UTF-16 byte order mark. (3) Every
  reparse point is refused, not only symbolic links and mount points (a `shortcut:` comment in `confine.rs`). (4) A path
  reached through a link is refused as `reparse_point` even when the link leads outside the root. (5) An update naming a
  directory, a path with indexed files below it, a `.gitignore` or anything under `.git` runs a full stat sweep. (6) On
  Windows an update removes an indexed path that differs from the file's canonical path only in case.
- 2026-12-04 — PR #6 review 1 (head `6d1efb3`, posted on the pull request) found 4 open findings: a directory link
  above a path was followed (a link to a UNC target reached the network); `update` missed the sweep for nested `.git`
  paths, other spellings of `.gitignore` and 8.3 aliases; `fresh_paths` matched an absent path case-sensitively; a
  file with two hard links went stale. Fixed in `355fe56`: the confined module checks each directory below the root by
  its directory entry before touching anything below it (`read`, `exists`, `is_dir`, and `Rules::admit` as the walk
  does); `update` sweeps when any component folds to `.git` or the last one folds to `.gitignore` after 8.3
  resolution, or when a name with `~` no longer resolves; `fresh_paths` also expects every indexed spelling of an
  absent path to be gone, and `update` removes them; a file with several hard links has its other in-root names read
  too (`FindFirstFileNameW`; a name outside the root is not watched — `shortcut:` comment). Regression tests and two
  differential operations (nested repository, `.GitIgnore`) were added.
- 2026-12-04 — PR #6 review 2 (head `b99e1f2`, posted on the pull request) resolved review 1's findings 1–3 and left 3
  open: hard-link siblings were not read when the changed name is ignored; the removal of other spellings could drop an
  admitted file when the caller's spelling matched an ignore pattern only in its case (a regression of `355fe56`); a
  deleted directory named in another case left its files. Fixed in `3da1fdf`: the confined module looks up the name
  each directory stores (`disk_rel`, from the directory entries, nothing behind a link touched), and `look` and
  `update` decide on it, as the walk does; the check for indexed files below a path compares case-folded keys on
  Windows; an ignored name's admitted hard-link siblings are read. Reading (7), recorded in architecture §3 step 2 in
  this pull request: a change made only through a hard-link name that no event or walk reaches (outside the root, or
  ignored while provemap is stopped) is found only when an admitted name's size or mtime changes or by a sweep that
  hashes every file — the `(size, mtime)` prefilter cannot see it. Ignore patterns match case-sensitively, as the
  `ignore` crate does by default (Git on Windows usually sets `core.ignorecase`); full and incremental builds agree.
- 2026-12-04 — PR #6 review 3 (head `c298ebb`, posted on the pull request) resolved review 2's findings and left 1
  open: a hard-link name skipped as binary or too large did not read its other names. Fixed in `ee3e171` (the
  skipped branch returns the siblings, as the ignored one does), with the cases added to
  `hard_links_stay_equal_to_a_full_build`.
- 2026-12-04 — PR #6 merged into `main` as `09deb66` (head `675b6a0`) after the owner's approval in the session:
  "PR #6 (head 675b6a0) 병합을 승인한다" (quoted on the pull request). P2a is done.
- 2026-12-04 — Owner decision on reparse points (an AskUserQuestion answer, asked after a web search and a local
  check): the question set out that WOF-compressed files no longer appear as reparse points on Windows 11 (checked on
  this machine), that deduplication is Windows Server only, that files and directories in OneDrive folders keep a
  cloud tag after download, that architecture §10 names only symbolic-link and mount-point tags, and that no cloud
  folder exists on this machine. Options: keep the refusal now and narrow it at the A10 cloud test (recommended);
  narrow it by tag now; keep it for good. Answer: "지금 유지, A10 때 좁힘 (추천)". Recorded as O-4 and in
  architecture §10 (in PR #7).
- 2026-12-04 — Owner: "결정후 P2b 진행하자." P2b built in PR #7 (`watch` in `provemap-engine`, `Indexer::rehash` and
  `Indexer::head`, `HEAD` stored with each version). Readings: events naming root `.git` internals other than
  `HEAD` and `info/exclude` are dropped as git's own churn; an overflow notice or a watcher error runs a sweep; an I/O
  error during a commit (a file another process holds without sharing) is retried by the next periodic sweep
  (`shortcut:` comment); a worktree's `.git` file is not followed, so its `HEAD` is not stored (`shortcut:` comment;
  `gitdir:` comes with its A10 caller). Architecture §3's hard-link sentence now says events for ignored paths are
  dropped (§4), so a change made only through an ignored name is found as that sentence describes.
- 2026-12-04 — PR #7 review 1 (head `fd8bb6f`, posted on the pull request) found 3 open findings: a `HEAD` change
  whose rehash failed on an I/O error was then served only by stat sweeps; a `HEAD` changed while stopped was not
  treated as a change; directory events were admitted as files, so a write into a `logs/`-ignored directory armed the
  timer and swept. Fixed in `46ff5fa`: a rehash stays owed until one succeeds; at startup the `HEAD` stored with the last
  version is compared with `.git/HEAD` (a commit now also records a `HEAD` change with no file change, so the stored
  value stays current); directory events are decided as directories, and a directory's modification event is dropped
  because the entry that changed has its own event (created, removed and renamed directories are kept). The spike
  now also measures saves through a renamed temporary file.
- 2026-12-04 — PR #7 review 2 (head `fa4995d`, posted on the pull request) resolved review 1's findings and left 2
  open: a `HEAD` change whose own event was lost (an overflow during a large checkout) was never rehashed, because
  every commit stored the current `HEAD`; and a directory's rename events were dropped as modifications. Fixed in
  `c3ce3c0`: `.git/HEAD` is compared before every commit with the `HEAD` stored by the last sweep that hashed every
  file (a rehash or the first full build), which is now the only commit that stores it, and a difference runs a
  rehash; only content and metadata modifications of a directory are dropped, renames are kept.
- 2026-12-04 — PR #7 review 3 (head `0c1d113`, posted on the pull request) resolved review 2's findings and left 1
  open: a rehash stored the `HEAD` it read after hashing, so a checkout that ended during it was recorded as done.
  Fixed in `9fc76cc`: the sweep reads `HEAD` before it walks and hashes, and stores that value.
- 2026-12-04 — PR #7 merged. Owner's merge approval, in chat, quoted: "PR #7 (head 37abd99) 병합을 승인한다" (I approve
  merging PR #7 (head 37abd99)); quoted in a PR #7 comment, then merged with
  `gh pr merge 7 --merge --match-head-commit 37abd99708bbb46c9eb19e04fa7df31415f37f19 --delete-branch`. Merge commit
  `dc84f052d633fd75cc22eb1484c45de957390b8b`; branch `poc/p02b-watcher` deleted. P2 is done.
- 2026-12-04 — Owner, in chat, quoted: "P3 시작해. 또한 개발중에 내가 선택해야하는것이 있으면 웹검색과 분석후 제안하면서
  진행하라. 내가 결정하겠다." (start P3; propose the choices I must make, after web search and analysis, and I will
  decide). Branch `poc/p03a-corpora` from `dc84f05`. Builder choice (plan note): P3 comes in three pull requests,
  because spec A1 requires each language's corpus entries to be merged before its first extractor pull request —
  P3a the fetcher and the Rust corpus list, P3b the SCIP-to-golden converter and the goldens of the development part,
  P3c the Rust extractor and binder.
- 2026-12-04 — Owner decision (AskUserQuestion), quoted: "flate2+tar 추가 (추천)" (add flate2 and tar): the fetcher
  unpacks GitHub's `.tar.gz` archives with `flate2` `=1.1.11` (`default-features = false`, `rust_backend`) and `tar`
  `=0.4.46` (`default-features = false`), direct dependencies of `provemap-eval` only. Offered instead: `flate2` with an
  in-house tar reader, or fetching with git (a plan revision, since plan.md names archives). Checked: the tar
  advisories RUSTSEC-2018-0002, RUSTSEC-2021-0080 and RUSTSEC-2026-0067 concern links during `unpack`, fixed by 0.4.45;
  the fetcher does not call `unpack` and writes regular files itself.
- 2026-12-04 — Owner decision on the TOML parser for `eval/corpora.toml` and `eval/kinds.toml` (AskUserQuestion).
  Offered first: `basic-toml` 0.1.10 (recommended, one package) or `toml` 1.2.3. The owner answered, quoted:
  "표준 crate를 사용하는게 맞지 않을까? 다른 사람들이 사용하는것을 사용해야 추후 유지보수하기 좋을것 같은데 웹검색과 분석후
  너의 생각을 종합해 다시 제안하라." (shouldn't we use the standard crate, which others use, for later maintenance?
  search, analyse and propose again). Re-checked: `dtolnay/basic-toml` is archived (last push 2025-03-03); `toml` is
  what Cargo itself depends on (`toml = "1.1.5"` in rust-lang/cargo's `Cargo.toml`), 23,394 reverse dependencies,
  repository active. Re-proposed with `toml` recommended; the owner chose, quoted: "toml 1.2.3 (추천)". `toml`
  `=1.2.3` with `default-features = false` and `std`, `serde`, `parse`, in `provemap-eval` only.
- 2026-12-04 — `Cargo.lock`: `cargo update -p provemap-eval` added 13 packages, each published at least 7 days
  earlier (crates.io `created_at`, curl as recorded above): adler2 2.0.1 (2025-06-09), crc32fast 1.5.6 (2026-11-24), filetime 0.2.30 (2026-11-16), flate2 1.1.11 (2026-11-06), miniz_oxide 0.9.1 (2026-03-13), serde_spanned 1.1.3 (2026-11-06), simd-adler32 0.3.10 (2026-07-14), tar 0.4.46 (2026-05-18), toml 1.2.3+spec-1.1.0 (2026-11-25), toml_datetime 1.1.3+spec-1.1.0 (2026-11-06), toml_parser 1.1.7+spec-1.1.0 (2026-11-25), toml_writer 1.2.0+spec-1.1.0 (2026-11-04), winnow 1.0.5 (2026-11-05). No holdback was needed.
- 2026-12-04 — Owner decision (AskUserQuestion), quoted: "18개 전체 (추천)" (all 18): the Rust corpus list. A research
  agent screened about 1,300 GitHub repositories for crates with no dependencies of any kind, no build script, no proc
  macro and a licence on the A11 list; of its 25, 18 were fetched as candidates and read statically (P3a proof).
  Offered instead: 12 better-known repositories, or 15 without `json-rust`, `reregex` (nightly attributes) and
  `OxideDB` (42% of the development part).
- 2026-12-04 — Development machine, for the Rust oracle (P3b): `rust-src` added to toolchain 1.100.1 with
  `rustup component add`; rust-analyzer release `2026-11-23` (the newest at least 7 days old; `rust-analyzer
  0.3.3130-standalone (37721d1413 2026-11-22)`) downloaded with `gh release download`, its zip's SHA-256 equal to the
  release's published digest. A trial on a synthetic crate outside the repository, offline with an empty
  `CARGO_HOME` and build scripts and proc macros off, wrote a SCIP index with UTF-8 positions, local-variable targets
  and external `std` targets.
- 2026-12-04 — PR #8 review 1 (head `fef8da8`, posted on the pull request): 5 findings, fixed in `3d045dd`. (1)
  `fetch-candidate` fetched listed corpora, held-out ones included, without the approval flag; it now refuses any
  repository the list holds, by its given and its canonical GitHub name. (2) It reported an existing destination as a
  fresh fetch (empty strip list); it now refuses an existing destination. (3) The fetcher limited bytes but not entries;
  it now stops after 100,000 entries of any type. (4) Recomputing the held-out third over the whole list would let a
  corpus the owner adds later (spec A1) move a development corpus into the held-out part; entries now carry `batch`,
  the hash rule covers batch 1 (this list), and a later batch keeps the held-out flags the owner chooses. (5) Test
  scratch directories are now deleted.
- 2026-12-04 — PR #8 review 2 (head `e7f6c36`, posted on the pull request): review 1's findings 1, 2, 4 and 5
  resolved; 2 open, fixed in `decca2a`. (3) The entry limit did not bound the directories an entry's path creates; the
  fetcher now also stops after 20,000 new directories or at a path longer than 1,024 bytes. (6) A fork or mirror
  serves a listed commit under another name; `fetch-candidate` now also refuses any listed `commit` or `alt_commit`.
- 2026-12-04 — PR #8 review 3 (head `1b5e7d1`, posted on the pull request): review 2's findings resolved; 1 open,
  fixed in `bbaf5c4`: a GitHub fork of a listed repository at an unlisted commit passed `fetch-candidate`; it now also
  refuses a repository whose fork parent or fork-network root is listed. development.md says that a copy outside
  GitHub's fork network at another commit cannot be recognised.
- 2026-12-04 — PR #8 (P3a) merged at `61fa06c` after the owner wrote "PR #8 (head ecbb851) 병합을 승인한다" (approve
  merging PR #8, head ecbb851); the quote is on the pull request.
- 2026-12-04 — Owner decision on how `eval/goldens/SHA256SUMS` is written and checked (AskUserQuestion; options: `sha2`
  as a direct dependency of `provemap-eval`, or the `sha256sum` tool of Git for Windows): "sha2 직접 의존 (추천)" (sha2
  as a direct dependency, recommended). `sha2 = "=0.11.1"` (published 2026-10-12, MIT OR Apache-2.0) was already in
  `Cargo.lock` through `rmcp`, so no package is added; `provemap-eval` also uses the pinned `tree-sitter` and
  `tree-sitter-rust` to classify sites with `eval/kinds.toml`.
- 2026-12-04 — PR #9 review 1 (head `4ed28c2`, posted on the pull request): 1 open finding, fixed in `8d939ec`: file
  modules had whole-file targets, but edge identity uses name spans. A file module's target is now the name in its
  `mod x;` (which is no longer a site), as docs/architecture.md §3 defines name spans (the identifier token). 19 edges
  name a crate root (`use itree::…` in tests and examples), which has no name token.
- 2026-12-04 — Owner decision on the crate root's name span (AskUserQuestion; options: the empty span at the start of
  the root file, dropping those edges from the goldens with a count, or keeping the whole-file span): "루트 파일 시작의
  빈 span (추천)" (the empty span at the start of the root file, recommended). Recorded in docs/architecture.md §3; the
  goldens use it, and provemap's crate-root symbols must use it too (P3c).
- 2026-12-04 — PR #9 review 2 (head `8cf242d`, posted on the pull request): review 1's finding resolved; 1 open, fixed
  in the next commit: a shell warning had been written into two commit references in this file.
- 2026-12-04 — PR #9 (P3b) merged at `6547cd8` after the owner wrote "PR #9 (head 302db1a) 병합을 승인한다" (approve
  merging PR #9, head 302db1a); the quote is on the pull request.
- 2026-12-04 — Owner decision on how oracle `external` answers count in A1 (AskUserQuestion). The development goldens
  have external answers at 67% of `implements` sites, 51% of path-qualified calls, 47% of `type_ref`, 34% of
  `imports` and 30% overall (method calls apart); provemap does not index the standard library, so with them in the
  recall denominator `implements` (at most 0.33) and path-qualified calls (at most 0.49) could never reach the 0.50
  floor. Options: leave them out of the recall and coverage denominators but count a `resolved` edge there as wrong;
  keep them in the denominator and count `unresolved` with `external` as a hit; or revise the spec. Answer: "분모 제외 +
  정밀도엔 포함 (추천)" (out of the denominators, counted in precision, recommended). This is a reading of the spec's
  "oracle edges" as answers with a target, recorded here without a spec revision; agreement with external answers is
  reported only. `provemap-eval a1-rust` implements it.
- 2026-12-04 — P3 continues in two more pull requests (builder choice): P3c, the Rust extractor and binder with A1 on
  the development part and A5; P3d, the Rust differential test (A2), the invalidation rules it needs, and the fan-out
  of `new`. `Extractor::extract` now also takes the root-relative path (architecture §3 step 4 already defines
  extraction as a function of the file's bytes and path).
- 2026-12-04 — P3c built by a subagent (opus) under the lead's brief and checked by the lead: the A1 table was rerun
  independently with the same result. Invalidation rule 2 now also compares a symbol's signature (a Rust use binding's
  signature is its target path), without which A5's re-export case keeps the old edge; docs/architecture.md §3 and §7
  say so. Rules 3–5 for Rust (use chains, module structure and `Cargo.toml`, types reached indirectly) are left to
  P3d with the differential test.
- 2026-12-04 — PR #10 review 1 (head `214d7c4`, posted on the pull request): 8 blocking findings, each a wrong
  `resolved` edge in a snippet the development corpora do not exercise (method probe order and inherent visibility; a
  smart pointer reached through a field; statement macros defining items in a block; inherited and single-quoted
  editions; `use x::{self}` namespaces; structs with named fields as values; bare `m!` scope; a leading `::` lost in
  the qualifier). Each became a regression test that failed before its fix (checked in a detached worktree at
  `214d7c4`), and siblings of each were fixed with tests; fixed in `0230ee5`. A1 on the development part: 24,040
  resolved edges, still 0 wrong; whole-Rust recall 0.8655 → 0.8583.
- 2026-12-04 — PR #10 review 2 (head `ed9f02d`, posted on the pull request): review 1's 8 findings resolved; 9 new
  blocking findings, 6 of them wrong method-call targets where rustc's method probe picks another method (provided
  methods of standard traits, trait receivers, macro-generated impls, impls through aliases, traits out of scope), and 1
  minor (stale numbers in the pull-request description, since removed from it).
- 2026-12-04 — Owner decision on Rust method calls (AskUserQuestion; options: always `candidate`; keep resolving with a
  written receiver type and fix each case; resolve only when no same-named trait method exists anywhere): "항상
  candidate로 (추천)" (always candidate, recommended) — as the approved architecture first said. Method calls are never
  `resolved`; field accesses still resolve with a written receiver type when the field is visible. Fixed in `585fbc2`,
  with regression tests that failed first for findings 9–17 (including path lookups `T::f` through trait impls). A1 on
  the development part: 22,614 resolved edges, 0 wrong; whole-Rust recall 0.8579.
- 2026-12-04 — PR #10 review 3 (head `c295e52`, posted on the pull request): review 2's findings resolved; 7 new
  blocking findings (imports and statements under unevaluated `cfg`; inherent impls for one instantiation; `pub(in
  path)`; block items shadowing module items in block imports and bounds; identifier patterns that name constants;
  stack overflow and cubic time on deeply nested files) and 1 minor (an architecture clause), fixed in `13778be` with
  regression tests that failed first. The pattern rule is strict: a local is not `resolved` while an item-level macro
  in its module could define a constant of that name, which costs about 330 resolved references (whole-Rust recall
  0.8579 → 0.8453; about 298 of them in num-bigint-simple).
- 2026-12-04 — PR #10 review 4 (head `eff23d2`, posted on the pull request): review 3's findings resolved; 4 new
  blocking findings (bounded inherent impls; code past the depth bound shadowing names; `cfg`'d items deciding
  identifier patterns; incremental ≠ full when a type's parameter count changes), fixed in `732a6a5` with regression
  tests that failed first. Fixing the last one exposed that a changed Rust glob or `mod` declaration was invisible to
  rules 1, 2 and 6; until P3d implements rules 3 and 5, such a change re-resolves every site (architecture §3). Calls
  recall 0.9354 → 0.8878 (bounded inherent impls such as `impl<T: Ord> Node<T>` are no longer proofs).
- 2026-12-04 — PR #10 review 5 (head `66441b3`, posted on the pull request): review 4's findings resolved; 4 new
  blocking findings (shorthand field patterns past the depth bound; the implicit `Sized` bound of impl parameters;
  incremental ≠ full through renamed imports and aliases, and when an item-level macro is added) and 1 minor (linear
  scans), fixed in `d6f9af8` with regression tests that failed first. A new `Extractor::reaches_every_site` hook lets
  Rust re-resolve every site for changes that reach sites by names they do not write, until P3d implements rules 3–5
  (architecture §3). A1 unchanged.
- 2026-12-04 — PR #10 review 6 (head `50b1695`, posted on the pull request): review 5's findings resolved; 3 new
  blocking findings (a glob past the depth bound; the order of `macro_rules!` and `mod` items invisible to
  invalidation; `reaches_every_site` reading only the after-row), fixed in `42eb4be` with regression tests that failed
  first. A1 unchanged.
- 2026-12-04 — PR #10 merged (merge commit `632219f`, head `f188a1b`) after review 7 reported 0 open findings and
  `ci` passed. Owner's approval in the session: "PR #10 (head f188a1b) 병합을 승인한다" (I approve merging PR #10, head
  f188a1b); quoted on the pull request.
- 2026-12-04 — Owner decision on where CI runs the Rust differential test (AskUserQuestion; options: CI fetches
  rust-crawdad, recommended; or CI uses a synthetic in-repository corpus and the real corpus runs locally): "CI가 crawdad
  받기 (추천)" (CI fetches crawdad, recommended). The `ci` job fetches rust-crawdad and its `alt_commit` with the
  pinned fetcher (tree digests checked) and runs 50 seeds and the mutation test per pull request.
- 2026-12-04 — P3d built by the same subagent under the lead's brief and checked by the lead (differential, mutation
  test, tests and A1 rerun independently with the same results). Rules 3–5 are implemented for Rust through extractor
  hooks (`importers`, `resolution_input`, `path_dependents`), replacing `reaches_every_site`; a crate root added or
  removed still re-resolves every site (shortcut). The differential found one real bug (seed 4: a block-level glob of
  a removed module file kept a stale `resolved` edge), turned into a regression test that failed first before rule 5
  was widened.
- 2026-12-04 — PR #11 review 1 (head `980dcf4`, posted on the pull request): 4 blocking incremental ≠ full findings in
  the precise Rust rule 3 (globs through module aliases, the library reached by the package name, `super::super` globs,
  re-pointed module re-exports), 1 minor (the differential could not produce those shapes) and 1 docs nit. Fixed in
  `9f05e80`: rules 3 and 5 for Rust re-resolve every site for module-level changes (shortcut, architecture §3); the
  reviewer's 10 inputs are regression tests that failed first; the generator now makes these shapes (the 980dcf4
  engine fails its seeds 33 and 94). The new generator also found a build failure (an `ambiguous_name` edge without
  candidates), fixed with a regression test. First CI run with the corpus steps (run 47343891061, `980dcf4`): build
  1 min 51 s, fetches 9 s, 50 seeds 1 min 37 s, mutation test 6 min 23 s.
- 2026-12-05 — PR #11 review 2 (head `eb3717f`, posted on the pull request): review 1's findings resolved; 1 blocking
  finding (an impl item moved to another impl block of its type kept its key and compared row, so rule 2 missed it; one
  scenario left a wrong `resolved` edge) and 1 docs finding. Fixed in `7438b3a`: rule 2 also compares a symbol's
  parent (architecture §3), with regression tests that failed first; the generator now meets the shape (the eb3717f
  engine fails seeds 0, 8, 29, 35 and 37) and a rule-6-only macro-order shape.
- 2026-12-05 — PR #11 review 3 (head `81c0125`, posted on the pull request): review 2's findings resolved; 1 blocking
  finding (reordering `mod x;` declarations around a `macro_rules!` changed its textual scope unseen; rule 6 cannot
  reach an `ambiguous_name` edge stored with a count and no targets). Fixed in `de6449f`: a macro's signature lists the
  qualified names of the `mod x;` declarations before it (architecture §3 rules 2 and 6), with regression tests that
  failed first; op 21 now swaps declarations around a 12-definition macro (the 81c0125 engine fails seeds 0, 5, 9, 29
  and 32).
- 2026-12-05 — PR #11 (P3d) merged at `455a303` after the owner wrote "PR #11 (head 590c90f) 병합을 승인한다" (approve
  merging PR #11, head 590c90f); the quote is on the pull request. P3 is complete: A1 on the development part and A2 for
  Rust, and A5 (proof above).
- 2026-12-05 — P4 is built in four pull requests (builder choice, as P3): P4a, the TypeScript corpus list (frozen and
  merged before the extractor, spec A1) and the oracle pin; P4b, the LSP-to-golden converter and the development goldens;
  P4c, the TypeScript/TSX extractor, `oxc_resolver` over the index and the binder, with A1 on the development part; P4d,
  the TypeScript differential test (A2) and the invalidation rules it needs.
- 2026-12-05 — Owner decision on npm dependencies of TypeScript corpora (AskUserQuestion; options: install nothing,
  recommended; `npm ci --ignore-scripts` from a reviewed lockfile; only repositories with no dependencies at all):
  "설치 안 함 (추천)" (install nothing, recommended). Corpora are fetched trees only; the oracle and provemap see the same
  files, imports of packages get no oracle target and, like `external` answers, stay out of the recall and coverage
  denominators (Log, 2026-12-04). Repositories with few runtime dependencies are preferred.
- 2026-12-05 — TypeScript oracle pin: npm `typescript` 7.0.2, published 2026-07-08T15:55:18Z, the only stable 7.x
  release and the `latest` tag (`npm view typescript time` and `dist-tags`, npm 12.2.1 on Node.js v26.13.1).
- 2026-12-05 — Owner decision on the TypeScript corpus list (AskUserQuestion), quoted: "중소형 15개 (추천)" (15 small
  and medium repositories, recommended). A research agent (sonnet) screened about 1,080 GitHub repositories with `gh`
  only and verified 25 plus 17 reserves (licence, 30 to 1,500 TypeScript files, at most 2,000 files, few runtime
  dependencies). Offered instead: 10 small ones, or all 25, whose goldens were estimated above 200 MB (Rust goldens
  hold about 155 bytes per edge and 170 edges per file) and would need another golden format. The 15 hold about 2,470
  TypeScript files; six have substantial TSX.
- 2026-12-05 — PR #12 (P4a) merged at `fe9c63c` after the owner wrote "PR #12 (head 75c70b1) 병합을 승인한다" (approve
  merging PR #12, head 75c70b1); the quote is on the pull request. The TypeScript corpus list is frozen.
- 2026-12-05 — Development machine, for the TypeScript oracle (P4b): npm `typescript` 7.0.2 installed outside the
  repository under `%LOCALAPPDATA%\provemap-eval\tools\typescript-7.0.2` with `npm install --ignore-scripts` (npm 12.2.1,
  Node.js v26.13.1): 2 packages, `typescript` and `@typescript/typescript-win32-x64` (the native `tsc.exe`). `tsc
  --version` prints "Version 7.0.2"; `tsc.exe --lsp --help` lists `-stdio`, `-pipe` and `-socket`, so the spec's
  `tsc --lsp --stdio` applies as written.
- 2026-12-05 — Owner decision on the TypeScript golden format (AskUserQuestion), quoted: "간결한 텍스트 형식 (추천)" (a
  compact text format, recommended). The first converter run wrote the 10 development goldens in the Rust JSONL format:
  361,049 edges, 71.2 MB (about 197 bytes per edge), above the 40 MB told to the owner with the corpus list. Offered
  instead: keep that format (git stores it compressed, about 4 MB per regeneration; over 100 MB of working tree once the
  held-out goldens are added at P9), or gzip-compressed JSONL (3.5 MB, binary, no reviewable diff). TypeScript goldens
  use a path table in the header and one edge per line as an array (about 12.9 MB); Rust goldens are unchanged.
- 2026-12-05 — P4b built by a subagent (opus) under the lead's brief and checked by the lead (goldens regenerated
  independently with the same sums; checks rerun). Converter rules (docs/development.md): a site whose answer includes
  its own span is a declaration and is dropped; an empty answer is a "none" line; a target outside the corpus root
  makes the edge `external`; an import binding tsc cannot follow (a package not installed, a missing file) counts as
  `external`, following the owner's decision to install nothing; a TypeScript module target is the empty span at the
  start of its file, as the owner chose for Rust crate roots (docs/architecture.md §3). `provemap-eval` now also uses
  the pinned `tree-sitter-typescript` (already a workspace dependency; `Cargo.lock` gains one dependency line, no
  package).
- 2026-12-05 — PR #13 review 1 (head `58b611b`, posted on the pull request): 2 open findings, fixed in the next commit.
  (1, blocking) tsc answers a shorthand property with the import binding even when the import resolves, and the
  converter wrote those 145 edges as `external`; it now asks tsc again at an import binding (a binding already seen in
  the chain counts as answering itself; a chain longer than 4 bindings fails the run) and keeps `external` only when the binding answers itself, nothing, or only outside the corpus. (2)
  Empty answers inside imports of unresolved modules were "none" while the bound names were `external`; they are now
  `external` when the module does not resolve. Regression tests failed first; goldens regenerated.
- 2026-12-05 — PR #13 review 2 (head `1476732`, posted on the pull request): review 1's findings resolved; 3 open,
  fixed in the next commit. (3, blocking) A name in `export … from` a package that is not installed answers itself and
  was dropped as a declaration (15 sites); it is now an `external` edge. (4) A missing export of a module was "none" or
  `external` depending on how the import was written; one rule now applies: a name tsc cannot follow is "none" when
  its module resolves to a TypeScript file of the corpus that does not re-export the name from outside, and `external`
  otherwise (a missing file, a non-TypeScript file, a module declared only by `declare module`, a re-export of a
  package); the 125 `imports` edges from `'vscode'` are therefore `external`. (5) Two claims in this file were wrong
  ("62,333 none" was 62,313; a loop of bindings does not fail the run); corrected. Regression tests failed first;
  goldens regenerated (the compact path table renumbers when a file gains its first edge, so the headlessui diff is
  large for one edge).
- 2026-12-05 — PR #13 review 3 (head `1f68d05`, posted on the pull request): review 2's findings resolved; 2 open,
  fixed in the next commit. (6) tsc answers an `export … from` module string with the whole file, not the empty span at
  its start, so every re-export from a corpus file counted as an outside module (no development golden changed; the
  test fixtures did not use tsc's real answer); whole-file answers now count as corpus modules, and the fixtures are
  tsc 7.0.2's recorded answers. (7, blocking) `export { x }` of an import binding tsc cannot follow answered itself and
  was dropped (3 sites in headlessui), and could give the export specifier as a target; such names are now followed to
  their import binding in every export form, with `import x = require(…)` and `import X = a.b` bindings recognised.
  Regression tests failed first; goldens regenerated (3 edges added).
- 2026-12-05 — PR #13 review 4 (head `ffac998`, posted on the pull request): review 3's findings resolved; 4 open:
  (8, blocking) `export { x }` inside a `declare module` was not followed to its import binding and was dropped; (9, 10)
  more alias forms recorded "none" where the definition lies outside the corpus (about 3,200 edges for members of
  namespace imports). Owner decision on findings 9 and 10 (AskUserQuestion; options: merge the two answers for
  TypeScript, recommended, or keep distinguishing and fix each form), quoted: "하나로 합치기 (추천)" (merge them,
  recommended). A1 treats "external" and "none" alike (a `resolved` edge there is wrong; both are outside the recall
  and coverage denominators), and reviews 1–4 found six defects in that split alone; TypeScript goldens now record only
  in-corpus targets, and an edge without one, so the external share is not reported for TypeScript.
- 2026-12-05 — Review 4's findings fixed in the next commit under that decision: the external/none classification is
  removed (about 450 lines of converter code), `compact-1` rows lose the external column, and a name of an import or
  export clause that tsc cannot follow is a site without targets in every form, `declare module` blocks included
  (finding 8, with a regression test). The development goldens keep the same sites and target sets.
- 2026-12-05 — PR #13 review 5 (head `5b3979d`, posted on the pull request): finding 8 resolved, 9 and 10 moot under
  the owner's decision; 3 open, fixed in the next commit. (11, blocking) tree-sitter-typescript misreads interfaces with
  consecutive generic call signatures and wraps the rest of the file in an `ERROR` node, where keywords became sites
  and tsc's answers at them (`const` → the declared variable) became 37 edges; reserved words (the 45 ECMAScript
  reserved and strict-mode reserved words, not contextual keywords) read as `identifier` or `property_identifier` inside
  an `ERROR` node are now dropped and counted, with a regression test. (12) The Next action above was stale. (13) A doc
  comment still described a "none" answer.
- 2026-12-05 — PR #13 review 6 (head `749f2fd`, posted on the pull request): review 5's findings resolved; 2 open. (14,
  blocking) deciding by the word alone inside an `ERROR` node still made edges at contextual keywords (`async` → the
  function) and dropped reserved words used as names (`x.delete`); no development golden had such a case. (15) A count
  in the P4b proof was not updated. Owner decision on finding 14 (AskUserQuestion; options: leave out every site
  inside an `ERROR` node, recommended, or keep words in name positions only), quoted: "ERROR 안 사이트 전부 제외 (추천)"
  (leave out every site inside an `ERROR` node, recommended): node types there are unreliable, so kinds would be too;
  such sites are counted under one dropped reason.
- 2026-12-05 — Review 6's findings fixed in the next commit: every site inside an `ERROR` node is dropped (the
  reserved-word rule is gone; 755 edges removed, none added or changed), and the target counts in the P4b proof are
  recounted from the goldens with the method stated there.
- 2026-12-05 — PR #13 review 7 (head `b0ea8cb`, posted on the pull request): finding 14 resolved; 2 open, fixed in
  the next commit: (15) three recounted numbers had been counted with CRLF turned into LF in the one CRLF file; recounted
  on the file bytes by the lead (6,266, 1,365, 1,940, equal to the reviewer's); (16) the lead's edit had deleted the
  `## Log` heading; restored.
- 2026-12-05 — PR #13 (P4b) merged at `f614e60` after the owner wrote "PR #13 (head c834397) 병합을 승인한다" (approve
  merging PR #13, head c834397); the quote is on the pull request.
- 2026-12-05 — P4c built by a subagent (opus) under the lead's brief and checked by the lead (A1 for both languages and
  the checks rerun). Choices recorded in docs/architecture.md: tsconfig `baseUrl` is not read, as in TypeScript 7 (the
  oracle's version), though a `baseUrl` outside the root still makes bare specifiers `outside_root`; the nearest
  `tsconfig.json` governs a file (shortcut: `include`, `files` and project references are not read); a call is resolved
  to an overload only when one overload fits the argument count.
- 2026-12-05 — Owner decision on the candidate limit for member accesses whose receiver type is unknown (AskUserQuestion;
  options: adopt 6, recommended, or keep 10 and follow more types first): "상한 6 채택 (추천)" (adopt 6, recommended).
  With 10, the mean candidate-set size was 3.22 for calls and 3.51 for references, above the gate of 3; with 6 it is 2.53
  and 2.42, and coverage falls by about 1.1 points (sites over the limit are `unresolved`). The value was chosen on the
  development part; the held-out run at P9 decides, and references coverage (0.864) has the least room.
- 2026-12-05 — PR #14 review 1 (head `94b5d14`, posted on the pull request): 11 open findings, 9 blocking (wrong
  `resolved` edges on synthetic projects the development goldens do not contain: exports of names with several
  meanings, qualified types, imports without the wanted meaning, interfaces merged with classes, type predicates,
  merged namespaces and enums, parameter-initializer scope, explicit exports shadowing `export *`; and a work bound
  that made a site's result depend on cache state, an incremental ≠ full case), 2 minor (quadratic work on repeated
  declarations; case-sensitive module lookup on Windows).
- 2026-12-05 — Review 1's findings fixed in the next commit; 12 regression tests failed on the unfixed code first
  (implementer's run). Where full TypeScript semantics would be large the fix is "not proven" rather than a guess:
  receivers passed to a possible type guard or tested with `instanceof`, classes merged with interfaces in other
  modules, lookups leaving merged namespace bodies. Lookups that exceed the work bound are `unresolved`
  (`ambiguous_name`) independently of cache state. On Windows a specifier that differs from exactly one indexed path
  only in case names it (several matches: `case_mismatch`), so the A10 unit test no longer lists `SRC\A.TS` as refused
  there (architecture §10 compares names case-insensitively). A1 cost: 190 fewer resolved edges (recall 0.8420 →
  0.8412), still 0 wrong.
- 2026-12-05 — PR #14 review 2 (head `d5b8c98`, posted on the pull request): review 1's findings 1–3, 8, 9 and 11
  resolved; 7 open (5 blocking: an interface merged from another namespace body, type guards reached through package
  imports, destructuring or factories, module augmentation of a namespace, body-level function declarations seen from
  parameter initializers, Unicode case folding of module names; 2 minor: quadratic and cubic work on hostile input).
  Fixed in the next commit with regression tests that failed first; the guard rule is inverted (a receiver member is
  proven only when every callee it is passed to in a narrowing position is proven not to be a guard), any possible
  merge or augmentation makes the lookup not proven, and module names fold ASCII case only. A1 cost: recall 0.8412 →
  0.8354, references coverage 0.8602 (gate 0.85), still 0 wrong.
- 2026-12-05 — PR #14 review 3 (head `2743cf9`, posted on the pull request): review 2's findings 4, 5, 7, 10, 12 and 13
  resolved; 6 open (5 blocking: module augmentation through a re-export, interfaces merged by augmentation, narrowing
  through assertion arguments and commas, narrowed element accesses and namespace members, the compile target's effect on
  parameter scope; 2 minor: the architecture text, one unbounded guard search). Lead's decision after three rounds of
  narrowing forms: replace the flow-sensitive guard tracking with a flow-insensitive rule — a member of a declared-type
  receiver is `resolved` only when no subtype in the graph redeclares it, its type chain is in the graph and no merge or
  augmentation can reach it — after checking with tsc 7.0.2 that narrowing can otherwise only add definitions.
- 2026-12-05 — The premise did not hold: tsc 7.0.2 replaces `B.m` by `U2.m` when a receiver declared `B` is narrowed to
  a type structurally assignable to `B` that declares `m`, even without `extends` (checked with real definition answers),
  so no flow-insensitive rule over declared subtypes is sound. Measured on the development part: making typed-receiver
  members name-only candidates (limit 6) drops references coverage to 0.8470 (also with a stricter `this` rule, 0.8461),
  below the gate. Lead's decision: such members are never `resolved`; they are `candidate` with a type-directed set
  (the declared type's member and its redeclarations in subtypes in the graph), which keeps the oracle's usual answer in
  the set; `this` members stay `resolved` when no subclass redeclares them (structural narrowing of `this` keeps the
  class's own member, checked with tsc). The guard-tracking code is removed.
- 2026-12-05 — Review 3's findings fixed in the next commit under that rule: the guard-tracking code is removed (about
  800 lines), so findings 15, 16 and 19 no longer apply; augmentations through re-exports (6) and interfaces merged by
  augmentation (14) fall back to name-only candidates; parameters with `?.`, `??` or object rest make initializer
  lookups that pass the body's declarations not proven (17); architecture §7 states the rules (18). Regression tests
  failed first. A1: recall 0.7937, coverage 0.8934, mean candidates 2.09, 0 wrong. Known limit
  (architecture §7, shortcut): structurally assignable types that are not declared subtypes are not in the candidate set,
  which lowers coverage but adds no `resolved` edge.
- 2026-12-05 — PR #14 review 4 (head `de76e60`, posted on the pull request): review 3's findings 6, 14, 17 and 18
  resolved, 15, 16 and 19 moot; 3 open: (20, blocking) tsc narrows import bindings (namespace, class or namespace imports)
  passed to a type guard, so their members were wrongly `resolved`; (21, blocking) `this` parameters, heritage clauses
  and decorators use another `this`; (22) work grew with the number of classes extending expressions.
- 2026-12-05 — Review 4's findings fixed in the next commit, with regression tests that failed first: an import binding
  used anywhere but as the head of a member access, a callee or its own import clause, or called with a member that may
  be a `this is`/`asserts this` guard (checked with tsc 7.0.2: such calls narrow the binding; member chains are not
  narrowed), makes members through it not proven (20); only member bodies and initializers see the class as `this`, and
  a `this` parameter makes `this` a typed receiver (21); member lookups through subtypes and name-only candidates are
  indexed and shared, with bounded-time tests (22). A1: recall 0.7916, coverage 0.8935, 0 wrong.
- 2026-12-05 — PR #14 review 5 (head `d2ca7e1`, posted on the pull request): review 4's findings 20–22 resolved; 3
  open: (23, blocking) parameter decorators use the enclosing `this`; (24, blocking) tsc treats trailing parameters that
  accept `void` as optional, so overload choice by argument count could pick the wrong signature; (25) a tsconfig
  `extends` target not named `tsconfig*.json` was not read. Fixed in the next commit with regression tests that failed
  first: parameter decorators walk with the enclosing `this`; a trailing parameter with no annotation, a named type or a
  type that may hold `void`, `undefined`, `unknown` or `any` does not raise the minimum argument count; `.json` files
  with `compilerOptions` or `extends` keep their text, and an unreadable `extends` target inside the root makes bare
  specifiers `outside_root`. A1: recall 0.7909, coverage 0.8928, 0 wrong.
- 2026-12-05 — PR #14 review 6 (head `8e3c6b5`, posted on the pull request): review 5's findings 22–25 resolved; 4 open:
  (26, blocking) a tsconfig whose `extends` cannot be loaded fell back to no tsconfig, while tsc keeps its own options;
  (27, blocking) the nearest tsconfig governed files its `files`/`include`/`exclude` leave out; (28, blocking)
  decorators and JSX tags pick overloads like calls; (29) an `extends` target without `compilerOptions` or `extends`
  gave a wrong reason code.
- 2026-12-05 — Review 6's findings fixed in the next commit, each scenario checked with tsc 7.0.2 and covered by a
  regression test that failed first: the governing config is the nearest `tsconfig.json` (else `jsconfig.json`) whose
  `files`/`include`/`exclude` hold the file, or the one project reference that holds it; a file such a config may hold
  only through an import, or patterns that cannot be evaluated, give `cfg_unknown` (27); an `extends` entry that is not
  indexed (missing or ignored, which the index cannot tell apart), a cycle or a parse error leaves bare specifiers
  `parse_error`, and a package `extends` gives `outside_root` (26); decorators and JSX tags choose among overloads
  like calls (28); any `.json` object up to 64 KiB can be extended (29). A1: recall 0.7909, coverage 0.8928, 0 wrong.
- 2026-12-05 — PR #14 review 7 (head `8303efb`, posted on the pull request): review 6's findings 26–29 resolved; 5 open,
  all in module resolution: (30) config files hidden by ignore rules were treated as absent; (31) a file with no config
  above it can belong to a project another file opened; (32) Unicode case folding in tsconfig patterns; (33, older than
  review 6) the governing config's `module`/`moduleResolution`, `moduleSuffixes`, `customConditions` and related
  options and `require`-mode imports were not read; (34) wildcard matching was exponential.
- 2026-12-06 — Review 7's findings fixed in the next commit, each checked with tsc 7.0.2 and covered by a regression
  test that failed first: a config tsc would read that the index may lack (ignored by a `.gitignore` rule or
  `.git/info/exclude`, a built-in ignored name, an unindexed directory, or skipped by the walk; the walk's skipped
  resolution inputs and the exclude text are kept in `meta` as `walk_inputs`) makes the file's specifiers `cfg_unknown`
  (30); a file with no config above it has `cfg_unknown` bare specifiers when any config is indexed (31); non-ASCII
  pattern entries or paths make the match unknown (32); `module`, `moduleResolution`, conditions, `require`-mode imports
  and node16/nodenext extension rules are read from the governing config, and options not modelled make every specifier
  `cfg_unknown` (33); wildcard matching is polynomial (34). jotai's import recall falls from 1.0000 to 0.9574 because a
  `.gitignore` rule there may hide a config. A1: recall 0.7907, coverage 0.8925, 0 wrong.
- 2026-12-06 — PR #14 review 8 (head `b8d62dd`, posted on the pull request): review 7's findings 31, 32 and 34 resolved;
  open: 30 and 33 in narrower forms (case of ignored config names; `resolution-mode` import attributes), and 35–39
  (compiler option names matched case-insensitively; first-longest `paths` pattern; module targets hidden from the
  index; versioned `types@` conditions; self-references into `outDir`). Lead's decision: module resolution becomes an
  allowlist — each option tsc marks as affecting module resolution is either modelled exactly or makes the config's
  specifiers `cfg_unknown`; unmodelled `package.json` conditions and absent probes of paths that may exist unindexed
  make the answer `cfg_unknown`.
- 2026-12-06 — Review 8's findings fixed in the next commit under the allowlist, with regression tests that failed
  first: option names match exactly (35); the first longest `paths` prefix wins (36); a path the index lacks but tsc may
  find (ignored, skipped, built-in name, unindexed directory; ignore rules matched in any case on Windows) counts as
  present, so an answer at or after it in probe order is `cfg_unknown` (30, 37); imports with attributes (33),
  `types@` conditions (38) and package-scope answers under `outDir`/`declarationDir` or in JS (39) are `cfg_unknown`.
  Architecture §7 lists each option tsc 7.0.2 marks as affecting module resolution as modelled, default-only or ignored.
  A1 unchanged: recall 0.7907, coverage 0.8925, 0 wrong.
- 2026-12-06 — PR #14 review 9 (head `e294c23`, posted on the pull request): review 8's findings 30, 33 and 35–39
  resolved; the allowlist matched tsc 7.0.2's `AffectsModuleResolution` options; 6 open: `paths` substitutions with an
  extension tried as written (40), nested repositories probed as directories (41), `allowArbitraryExtensions` (42),
  ambient `declare module` winning over the resolved file (43), dot-prefixed non-relative specifiers (44) and an
  unbounded `extends` chain (45).
- 2026-12-06 — Owner's decision on PR #14 finding 43 (an ambient `declare module` in an installed package wins over the
  file `paths` or a self-reference gives), chosen among judging by the actual `node_modules` state, never proving
  such answers (import recall 0.9788 → 0.9219 measured) and keeping a known gap: "node_modules 실제 상태로 판정". Where
  no `node_modules` exists in the file's directory or its ancestors, tsc sees no package declaration, so the answer stays
  `resolved`; where one exists, the ambient module names declared by its script declaration files make matching bare
  specifiers not proven. Prior art checked: scip-typescript installs dependencies before indexing; colbymchenry/codegraph
  PR #2718 links in-repository ambient modules first; crowbett/codegraph marks edge confidence instead.
- 2026-12-06 — Owner's decision on `node_modules` above the root (architecture §3 confines file access to the root),
  chosen among a read-only exception, treating ancestors as unknown (paths and self-reference answers never proven) and
  assuming none: "읽기 전용 예외 허용". The engine checks each ancestor of the root for `node_modules` and reads only the
  ambient module names of its declaration files, under the §10 bounds, as tsc itself looks there.
- 2026-12-06 — Review 9's findings fixed in the next commit, each checked with tsc 7.0.2 and covered by a regression
  test that failed first: `paths` substitutions with an extension are tried as written (40); nested repositories,
  links and placeholders count as possibly present files and directories (41); `allowArbitraryExtensions` is modelled
  (42); dot-prefixed specifiers follow tsc's relative rule (44); the `extends` chain is capped at 64 (45). Finding 43,
  under the owner's decisions above: a bare specifier answered inside the root is `cfg_unknown` when an ambient module
  of that exact name may be declared by a script file in the root (indexed, ignored or skipped; JavaScript only where a
  config may set `allowJs`) or in any `node_modules` inside the root or above it, or when such a scan is unknown
  (links out of the root, placeholders, bounds, text the lexer cannot read). The watcher follows `node_modules` in and
  above the root. A1 unchanged: recall 0.7907, coverage 0.8925, 0 wrong.
- 2026-12-06 — PR #14 review 10 (head `4d348a2`, posted on the pull request): review 9's findings 40–45 resolved; the
  §3 exception reads nothing beyond ancestor `node_modules` and stores no host path; 7 open, all gaps in the ambient
  module scan: Unicode whitespace and escapes in the lexer (46), tsc's module-indicator rule (47), `checkJs` enabling
  JavaScript (48), program files from outside the root (49), skipped directories and binary-skipped files (50), 8.3
  names in link targets (51), and quadratic work in `walk_inputs` (52).
- 2026-12-06 — Review 10's findings fixed in the next commit, each checked with tsc 7.0.2 and covered by a regression
  test that failed first: the ambient-name lexer treats any backslash or byte other than printable ASCII, space, tab, CR
  or LF outside strings, templates and comments as unknown, and indexed script files tree-sitter may misread go through
  it too (46); module files follow tsc's `isAnExternalModuleIndicatorNode` (47); `checkJs` counts like `allowJs`
  (48); program files from outside the root (`files`, `include`, `typeRoots`, `/// <reference>`) make bare in-root
  answers `cfg_unknown` (49); skipped directories are unknown and binary-skipped files are scanned (50); link targets
  with `~` count as outside the root (51); `walk_inputs` work is linear (52). A1 unchanged: recall 0.7907, 0 wrong.
- 2026-12-06 — PR #14 review 11 (head `3a13403`, posted on the pull request): review 10's findings 46–52 resolved; 5 open,
  remaining forms of the ambient-module check: comments inside `export as namespace` (53), `import`/`export` used as
  property names (54), program files loaded through module resolution from `node_modules` or outside the root (55),
  relative `types` entries and reference-directive spellings (56), and declarations tree-sitter's error recovery drops
  (57). Direction: where the lexer or the script/module decision is not certain, the answer is unknown.
- 2026-12-06 — Review 11's findings fixed in the next commit, each checked with tsc 7.0.2 and covered by a regression
  test that failed first: the lexer and tree-sitter both decide script or module for indexed files, and any doubt or
  disagreement makes the file's ambient names unknown, while names only the lexer saw still count (53, 54, 57); every
  TypeScript file in `node_modules` is scanned, and module specifiers, `package.json` resolution fields and config
  entries that leave the root or the scanned tree make answers unknown (55); relative `types` entries and reference
  directives follow tsc's pragma rules (56). A1 unchanged: recall 0.7907, 0 wrong.
- 2026-12-06 — PR #14 review 12 (head `a3cb46e`, posted on the pull request): review 11's findings 53–57 resolved; 5 open:
  `module 'x'` without `declare` in indexed TypeScript (58) and in JavaScript (59), reference directives in JavaScript
  under `allowJs` (60), bare specifiers with `..` segments leaving the root (61), and quadratic text searches (62).
- 2026-12-06 — Review 12's findings fixed in the next commit, with regression tests that failed first: every TypeScript
  and JavaScript file is lexed when it holds `\u` or a `module` followed by a quote or a byte the lexer does not model,
  with or without `declare` (58, 59; gating on any `module` made jotai's CommonJS config files unreadable and cut its
  import recall to a third, while an ambient module can only be `module` followed by a string); JavaScript references
  count under `allowJs` (60); bare specifiers with `..` segments leave the root (61); the text searches are linear
  and the scan checks its time limit after each file (62). A1 unchanged: recall 0.7907, 0 wrong.
- 2026-12-06 — PR #14 review 13 (head `a6325af`, posted on the pull request): review 12's findings 58–62 resolved; the
  narrower lex gate missed no ambient spelling tsc binds; 4 open: a search helper skipping text after non-ASCII
  characters (63), specifier scanning that missed tsc's whitespace and line terminators (64), a remaining quadratic
  query pattern (65), and `..` in bare names used by `types` references, `compilerOptions.types` and
  `jsxImportSource` (66).
- 2026-12-06 — Review 13's findings fixed in the next commit, with regression tests that failed first: text searches
  use sorted byte positions built once (63, 65); the specifier search skips exactly the whitespace, line terminators and
  comments tsc 7.0.2 skips, and a backslash there makes a text that may leave the root unknown (64); one rule decides
  whether a bare name may leave the root for specifiers, `types` references and options, `extends` and
  `jsxImportSource` (66). The implementer also attacked the change's text helpers itself before handing over.
  A1 unchanged: recall 0.7907, 0 wrong.
- 2026-12-06 — PR #14 review 14 (head `cc46fab`, posted on the pull request): review 13's findings 63–66 resolved; the
  position lists' memory is bounded by the §10 input limits; 3 open: relative `types` and `jsxImportSource` values in
  extended configs (67) and relative `types` references (68) resolved from another base than the one checked, and
  `import.defer(…)` and `require?.(…)` specifiers (69).
- 2026-12-06 — Review 14's findings fixed in the next commit, with regression tests that failed first: relative
  `types` and `jsxImportSource` values and `types` references, whose base tsc does not fix, are also checked from the
  root (67, 68); after `import` or `require`, only tokens tsc 7.0.2 was shown to read no specifier after count as "no
  specifier", and any other token makes a text that may leave the root unknown (69). A1 unchanged: recall 0.7907, 0 wrong.
- 2026-12-06 — PR #14 review 15 (head `570db79`, posted on the pull request): review 14's findings 67–69 resolved; 2 open:
  tsc reads a specifier when `from` is missing (70, TS1005) and past merge-conflict markers (71, TS1185). A
  position-free string scan that covered both cut import recall from 0.9788 to 0.9219; it was withdrawn before commit.
- 2026-12-06 — Comparison with CodeGraph and graphify, asked for by the owner. The owner allowed one run of each in the
  session ("이번만 다른 도구 실행 허용한다": I allow running other tools this once), outside MXC. CodeGraph 1.6.5 (npm, with its
  `codegraph-win32-x64` package, `--ignore-scripts`) and graphify 0.9.123 (PyPI `graphifyy`, wheels only), both
  published at least 7 days before; installed and run outside the repository with a cleared environment (no credentials,
  home directories redirected, telemetry, update checks, daemon and downloads off), on copies of the 10 TypeScript
  development corpora; held-out corpora untouched; their processes stopped afterwards. CodeGraph ran `init` and `sync`,
  graphify `extract --code-only` (its default community clustering included). provemap: `60d34f7`, through a throwaway
  example that fully indexes one corpus (finding 74; a first measurement on a working tree is superseded). All three
  timed as processes by the same wrapper, which clears the environment and samples the process tree's working set every
  150 ms or more, median of 3 runs (the lower of 2 for graphify on swr, whose third run did not finish and was stopped).
  Peak memory is per corpus the highest sampled working set of its runs, and each range runs from the lowest corpus to
  the highest. Windows 11 x64 development machine, Node 26.13.1, Python 3.14.8. One site rule scored all three against
  the tsc 7.0.2 goldens: a tool edge is judged at the golden sites on its line (the column too where the tool gives
  one), and is correct when a golden target's start line lies in the target node's line span.

  | Measure (10 corpora) | provemap `resolved` | CodeGraph | graphify |
  |---|---|---|---|
  | Precision | 1.000 | 0.945 | 0.930 |
  | Recall | 0.791 | 0.235 | 0.058 |
  | Full index, sum of medians | 59 s | 95 s | 108 s |
  | Slowest corpus (headlessui) | 17 s | 7 s | 12 s |
  | Corpora where provemap is slower than CodeGraph | — | 6 of 10 | — |
  | Peak memory (MiB) | 21–190 | 249–1,195 | 121–1,174 |
  | Storage, sum | 247.8 MB | 184.5 MB | 40.6 MB |
  | Edges stored | 353,302 | 115,250 | 48,507 |
  | One-file edit then revert equals full build | 10 of 10 | 10 of 10 | 5 of 10 |

  provemap's equality check compares its store dump byte for byte; each of its updates re-resolved every site (25–45% of
  a full index). provemap's numbers are on the corpora its rules were tuned on. provemap's TypeScript production code is
  about 6,100 lines, about 43% of it guards for edge cases; CodeGraph's resolution code is about 106,000 lines of
  TypeScript.
- 2026-12-06 — Owner decisions (selected in the session from proposed options): TypeScript proof boundary with no new
  guards for constructed cases (D-026), so findings 70 and 71 become assumption 1 of architecture §7 and the
  review-15 change stays withdrawn; after P4c, indexing speed and storage before P4d (D-027). Then, on the third-party
  tool rule: the owner said "모든 외부 도구 실행 금지 규칙이 현재 너무 과한것 같다 … 다른 도구들이랑 비교 테스트 요청을 했을때
  막히는것을 막고 싶다" (the ban on running any external tool seems too strict now; a request for a comparison test with
  other tools should not be blocked) and chose to allow comparison and evaluation tools standing, under fixed safety
  conditions, in a separate pull request.
- 2026-12-06 — The informational `linux` CI job had failed on every PR #14 commit since `e294c23`, unrecorded until
  now: two unit tests in `typescript/modules.rs` still expected `case_mismatch` (and no file) where a directory is
  spelled in another case. On a case-sensitive file system that is another directory, one the index lacks and which
  may exist unindexed (§3), so the answer is `cfg_unknown`; the code is right and the tests' non-Windows expectations
  were stale. They now expect `cfg_unknown` and check `spelling` and `phantom` directly. The required `ci` job
  (Windows) passed on each of those commits but `a6325af`, where the wall-clock test
  `many_recorded_paths_keep_a_sweep_linear` failed (review 17, finding 78).
- 2026-12-06 — PR #14 review 16 (head `644c6db`, posted on the pull request): findings 70 and 71 recorded as limits
  under assumption 1 (every scenario needs text tsc 7.0.2 rejects, TS1005 or TS1185, the JSDoc `@import` without
  `from` included); 4 open: a JSDoc `import(…)` type continued after a line-start `*` (72, valid syntax, a wrong
  `resolved`), "median of 3 runs" where graphify ran twice on swr (73), comparison numbers not bound to a commit or
  an artifact (74), and owner quotes without a translation (75).
- 2026-12-06 — Review 16's findings 72, 73 and 75 fixed in the next commit: the specifier search skips the first `*`
  after a line break, as tsc 7.0.2 does at the start of a line in a JSDoc type (72, with a regression test that failed
  first); §7 names tsc 7.0.2's syntactic diagnostics as the judge of assumption 1; the comparison entry states the
  graphify run count and how peak memory was taken, and the quotes carry translations. A1 unchanged: TypeScript whole
  183,842 resolved, precision 1.0000, recall 0.7907; imports 8,624, recall 0.9788; Rust 22,214. Finding 74: provemap's
  row is measured again at this commit in the next entry.
- 2026-12-06 — Finding 74: provemap measured again at `60d34f7` by the comparison's wrapper and scorer; the
  comparison entry and D-027 now cite those numbers.
- 2026-12-06 — Third-party tool rule. After a one-time run of CodeGraph and graphify for a comparison, the owner wrote:
  "현재 결정에서 추가로 모든 외부 도구 실행 금지 규칙이 현재 너무 과한것 같다. 완화 하는것은 어떤가? 예를 들어 다른 도구들이랑 비교
  테스트 요청을 했을때 막히는것을 막고 싶다." (the ban on running any other tool is too strict; relax it so that a request
  to compare with other tools is not blocked), and chose, from proposed options, standing permission for comparison
  and evaluation tools under fixed conditions (D-028). AGENTS.md, docs/development.md, decisions.md, intent.md and
  plan.md (P11) change accordingly in PR #15; the intent.md and plan.md lines are revision 8 of the
  approved records. The owner's merge approval of PR #15 is the approval of revision 8 and of D-028's text; an
  independent review checks it first. That one-time run and its results are recorded in PR #14's Log entry of the
  same date (on PR #14's branch until it merges).
- 2026-12-06 — PR #15 merged at `c5009bf` after the owner wrote "PR #15 (head 969584c) 병합을 승인한다" (approve
  merging PR #15, head 969584c); the quote is on the pull request. Merged into this branch.
- 2026-12-06 — PR #14 review 17 (head `296f1f3`, posted on the pull request): findings 72–75 resolved; 3 open: the
  claim that `ci` passed on every commit since `e294c23` (76: it failed on `a6325af`), storage in mixed units (77:
  provemap's 236 was MiB; 247.8 MB in decimal units), and the wall-clock bound of
  `many_recorded_paths_keep_a_sweep_linear` failing under load (78).
- 2026-12-06 — Owner decisions: on 78 (AskUserQuestion; options: a ratio of two sizes, recommended; an operation
  counter; keep 8 s): "크기 비율로 검사 (추천)" (check the ratio of sizes, recommended), so the test now times the second
  sweep over 1,500 and over 6,000 recorded paths in one run and requires less than 8 times (4.8 in the lead's release
  run). On D-027, typed: "1. 저장 용량은 타협 해도 된다. 2. corpus는 codegraph와 graphify 보다 provemap이 전부 빨라야
  한다." (storage size may be compromised; provemap must be faster than CodeGraph and graphify on every corpus); D-027
  now states that goal. 76 and 77 fixed in the text.
- 2026-12-06 — PR #14 review 18 (head `6ebe483`, posted on the pull request): 76–78 resolved; 2 open: the peak
  memory row is in MiB (79), and in a release build the 1,500/6,000 ratio gate passed the quadratic code of `4d348a2`
  once (7.4; 10.2 and, in debug, 14.5 otherwise) (80). Fixed in the next commit: the row is labelled MiB, and within the
  owner's ratio choice the test compares 1,000 with 8,000 paths, each the fastest of two sweeps, against 16 times
  (lead's runs at this head: 4.0 in release, 7.4 in debug). D-027 was rewritten in place before reaching `main`.
- 2026-12-06 — PR #14 review 19 (head `cc19f7a`, posted on the pull request): findings 79 and 80 resolved, 0 open.
  The ratio gate of `many_recorded_paths_keep_a_sweep_linear` (1,000 against 8,000 paths, each the fastest of two
  sweeps, bound 16) separated the quadratic code of `4d348a2` from the head in 8 of 8 runs: `4d348a2` 19.5–88.1,
  head 3.4–9.1. The weakest margin was `4d348a2` in release at 19.5, 1.2 times the bound.
- 2026-12-06 — PR #14 merged at `61394b0` after the owner wrote "PR #14 (head cc19f7a) 병합을 승인한다" (approve merging
  PR #14, head cc19f7a); the quote is on the pull request. P4c is done.
- 2026-12-06 — Where a full index spends its time, at `61394b0`, measured to plan P4s (not a comparison): one sweep per
  corpus, release, timers added to a throwaway copy outside the repository, Windows 11 x64, 16 logical cores. On
  headlessui (101,629 sites): reading, hashing and extracting the files 4.40 s, single-threaded; inserting files,
  symbols and sites 1.48 s; loading the sites and computing their reach 0.68 s; resolving 0.73 s; inserting edges
  1.78 s; commit 1.08 s; the whole sweep 10.26 s, the process 11.06 s. On every other development corpus extraction is
  also the largest part (32–55% of the sweep). The store prepares each insert's SQL again for every row. Run-to-run
  noise is large: jotai took 4.63 s and 2.38 s in two runs of the same build.
- 2026-12-06 — Owner decisions (AskUserQuestion, recommended options): "plan PR + 시제품 병행 (추천)" (a pull request for
  the plan revision, while a throwaway prototype outside the repository measures parallel extraction and cached SQL
  statements; product changes wait for the approval), and "3회 중앙값, 10% 이상 (추천)" (three rounds measuring all
  three tools in one session, and on every corpus provemap's median at least 10% faster than the faster other tool's).
  Other options offered: prototype first, then the plan; the plan alone without a prototype; five rounds with a ratio
  above 1.00; three runs reusing the earlier medians of CodeGraph and graphify. plan.md revision 9 states the step and
  the comparison; it names CodeGraph 1.6.5 and graphify 0.9.123, since graphify publishes releases almost daily.
- 2026-12-06 — PR #16 review 1 (head `9c4e4ac`, posted on the pull request): 8 open: a failed competitor run scored as
  1,200 s (1), "session" undefined, so a new session could re-run until green (2), what is timed for CodeGraph, fresh
  home directories and the wrapper's source (3), the dependency cutoff (4), the dump-format exception (5), what the
  dump leaves out (6), how equality is produced and recorded (7), and revision 9 missing from Approved records (8).
  Fixed in the next commit along the review's proposals, the plan stating the stricter rule where there was a choice:
  a failed run of another tool is left out of its median (never scored 1,200 s), and a harness failure voids the
  session. For (3): the earlier CodeGraph times were of `init -y` alone, which builds the full index; the plan says so.
- 2026-12-06 — Prototype for P4s, outside the repository, on a copy of `61394b0` (not a comparison; same platform as
  the timing entry, other work idle): file extraction on min(logical cores − 1, 8) = 8 rayon threads after the
  sequential read, insert statements through `prepare_cached`, and `cache_size` 256 MiB. The canonical dump equalled
  `61394b0`'s on all 10 TypeScript development corpora. headlessui: 4.60 and 4.71 s for the process, and 7.39 s in
  a third run whose commit took 2.02 s instead of 0.5; vscode-languageserver-node 3.80 s, yaml 1.14 s,
  react-window 1.28 s. Ordering the files largest first made parallel extraction slower (2.67 s against 0.59 s on
  headlessui) and was dropped.
- 2026-12-06 — PR #16 review 2 (head `6318e39`, posted on the pull request): 1–8 resolved; 3 open: a competitor
  without a successful run was dropped from the comparison (9), `meta` equality included `components`, whose schema
  number a storage change raises, and the record lacked the `meta`, `names` and schema checks (10), and a void session
  used up the commit's one session (11). Fixed in the next commit: such a corpus has no verdict and the owner decides;
  `components` is left out and the checks are recorded; one more session may follow a void one at the same commit.
- 2026-12-06 — PR #16 review 3 (head `f3b02fd`, posted on the pull request): findings 9–11 resolved, 0 open. `ci`
  passed on that head (run 47622256010). PR #16 merged at `c3ad9a4` after the owner wrote "PR #16 (head f3b02fd) 병합을
  승인한다" (approve merging PR #16, head f3b02fd); the quote is on the pull request. plan.md revision 9 is approved.
- 2026-12-06 — Writer page cache measured for P4s on the prototype (a copy of `61394b0` outside the repository with
  extraction on 8 threads and cached insert statements; the cache size set from outside for the measurement only),
  through the comparison's wrapper, Windows 11 x64, 16 logical cores, other work idle. headlessui, five rounds with the
  sizes interleaved, median seconds and peak tree working set: SQLite's default 5.22 s, 197 MiB; 32 MiB 4.64 s,
  229 MiB; 64 MiB 4.54 s, 265 MiB; 256 MiB 5.09 s, 287 MiB (`61394b0`: 9.57 and 11.21 s, 190 MiB). Two runs each on
  vscode-languageserver-node and h3 gave the same order, with peaks of 152–207 MiB and 97–124 MiB; on yaml,
  react-window and class-validator a 64 MiB cache cost 8–12 MiB and saved 0–0.2 s. SQLite allocates its page cache as
  pages are used, up to `cache_size`, and returns it on `shrink_memory`; a transaction larger than the cache spills
  dirty pages to the WAL before its commit (sqlite.org, pragma and WAL documentation).
- 2026-12-06 — Owner decisions (AskUserQuestion, recommended options): "32 MiB 고정 (추천)" (a fixed 32 MiB writer page
  cache, kept while the writer runs; others offered: 32 MiB returned after each commit with `shrink_memory`, or
  SQLite's default), "한 PR에 모두 (추천)" (extraction on worker threads, cached statements and the cache in one pull
  request; other: two pull requests), and "기록 후 별도 PR (추천)" (the missing parse timeout of architecture §10 is
  recorded as O-5 and implemented in its own pull request; other: in this one).
- 2026-12-06 — P4s, first pull request (`poc/p04s-speed`): files are read as before, then extracted on the worker
  threads of architecture §10 (min(logical cores − 1, 8), 16 MiB stacks; on the calling thread if they cannot start),
  their facts recorded in read order; `Extractor` requires `Sync`; the 18 statements of `replace_file`, `remove_file`
  and `set_edge` go through rusqlite's statement cache (capacity 32; the commit's two checks per touched file are not
  cached); the writer's connection sets `cache_size` to 32 MiB
  (architecture §10 table). A new test checks that every extraction of a sweep and an update runs on a worker thread.
  Graph equality (plan.md, "Speed comparison"), at head `df48c20` against `61394b0`, each built in release from
  a `git archive` with a throwaway example (`zz_eq`: one full sweep into a fresh data directory, then the canonical
  dump, `meta` without `db_epoch`, `commit_time_ms` and `components`, the `names` rows sorted, and
  `sqlite_schema`, each with its BLAKE3): on every development corpus all four are byte-identical. `meta` is
  `graph_version` 1 and `walk_inputs` `{"skipped":[]}` on each; `names` and the schema match too.

  | Corpus | Dump bytes | Dump BLAKE3 (`61394b0` = head) |
  |---|---|---|
  | typescript-jotai | 7,612,577 | `874f884e5b028d0e58fc0baac9b90445758e7c6840cda28484f430876b5f9b9b` |
  | typescript-swr | 6,251,295 | `5f25594e6700accaf724321bd374f814229e19241ce99fd13a71649add4f2710` |
  | typescript-react-window | 6,515,640 | `e219ce9f17e546ca42b229023a34f9000c85ffa9e903038b13f540e10cae9ffe` |
  | typescript-headlessui | 40,057,971 | `fc76efdfef6eaf3cb167ef7f037f0ed1c8c1c1d16166e5f7186c24477bde7087` |
  | typescript-yaml | 6,657,666 | `4d89f6228e93a5091bcda2c37061feba76915351cd201106175e103267ffba0a` |
  | typescript-tsyringe | 1,400,027 | `0d6bfdd5d9cfe7009d96602f9fa78bbc1a4e1f14ba2cd8536457f97679478b7d` |
  | typescript-class-validator | 4,678,777 | `7941c9779887c95797fab2cb736d907dc31b2f1e1cd9e6d0c62b5584f0be3fe2` |
  | typescript-vscode-languageserver-node | 24,523,334 | `86865949d00afc4603d5420c575a93cb7e8ad615e487d623a490e09f9dc7999a` |
  | typescript-mobx | 9,543,269 | `f7183b2b938ea76ccadf67305f18566f0d31ce7c5e41ac6eac44d2799960b67d` |
  | typescript-h3 | 13,778,810 | `51fd1f976b7c647b6e2bf8a29cdd595ba28ee767daf01656641874d8bd258837` |
  | rust-b-trees | 472,196 | `729a2240d547f29e883428eebcc094afffcfa2309ccb8cd0f1a67f5a05461844` |
  | rust-crawdad | 569,726 | `68aea240b4acb3b4f0e7c3f01c7da4cc2241491c9b926596e3ff0e59714413b8` |
  | rust-elfcat | 856,025 | `e4da604696218979dba3530d2a62e743e87e2c645ed7b4ba088884c05dc04550` |
  | rust-generational-lru | 362,719 | `655a6d17452b91d0a756a99fb4ab79d809cdcac9caa561675aa0aa2c22cbf2e6` |
  | rust-itree | 1,019,228 | `afdc1ca6e6622d146dd504565a38d27d456b450e3aab0c8105fa7e64d35d6d49` |
  | rust-num-bigint-simple | 374,467 | `c5ab05c6cbbb72c07a3ed0ba7bde2fabab2b58c8a8cce8bbf97dd9160b06f03b` |
  | rust-oxidedb | 5,912,001 | `61ed5cebf4a4a69afedf627703f0678c08cf19f0b105b649b0f7314f74160d3c` |
  | rust-reregex | 367,979 | `3284d01efd50f03a60b40f11d623021bf6524d51257c48c57c5c7b89ace28a3d` |
  | rust-rua | 509,097 | `8e905136e813251e66ba6acea6857184513807079a6b2736426a150e4aafd039` |
  | rust-rust-algorithms | 1,445,399 | `d9bff90aa48e317d738f674b92acbb9c3f8ae7b0a8d18ccfa82f8dfcc158d99f` |
  | rust-rust-ct-codecs | 387,938 | `5afd9dc33f08d62968872bb06e1eea1b652873c8630e27f360f94eb1ede2410d` |
  | rust-signals2 | 622,704 | `2446b39bd89bc3367f67f70ea80e73520921fcb01971ee126d887e45a8ae9f8c` |

  At the head: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo
  test --workspace --locked` pass (engine: 17 unit, confine 6, differential 2, index 7, rust 57, smoke 3, store 16,
  typescript 105, watch 8 and 1 ignored; eval 29), `cargo deny check licenses sources` and the bans check pass,
  `Cargo.lock` is unchanged. In release: `differential-rust rust-crawdad --seeds 50` — 566 operations, every dump equal
  to a full build; `--mutation --seeds 100` — each of rules 1–6 turned off makes a seed fail. `a1-typescript` on the 10
  development corpora: whole 183,842 resolved, precision 1.0000, recall 0.7907, coverage 0.8925; imports 8,624, recall
  0.9788; 0 resolved edges at uncovered sites; every gate holds. `a1-rust` on the 12: whole 22,214 resolved, precision
  1.0000, recall 0.8427; every gate holds. Speed at the head, through the wrapper, one run per corpus and three on
  headlessui (not a comparison session; the machine's speed varied by up to 1.6 times between runs of the same build
  that hour): jotai 2.574s, swr 1.717s, react-window 1.473s, headlessui 6.327s, 6.101s, 6.08s, yaml 1.258s, tsyringe
  0.545s, class-validator 1.017s, vscode-languageserver-node 4.238s, mobx 2.59s, h3 2.711s; peak memory up to 230 MiB
  (headlessui).
- 2026-12-06 — PR #17 (`poc/p04s-speed`) review 1 (head `e36a682`, posted on the pull request): 3 open: a store.rs
  comment and the Log entry counted the statements as those of the whole write transaction, though the commit's two
  checks per touched file are not cached; "one run per corpus" where headlessui had three; added lines wider than 120
  characters. Fixed in `3880aee`. Review 2 (head `3880aee`, posted on the pull request): 1–3 resolved, 0 open. `ci`
  passed on that head (run 47628978220). PR #17 merged at `4b65929` after the owner wrote "PR #17 (head 3880aee) 병합을
  승인한다" (approve merging PR #17, head 3880aee); the quote is on the pull request. Codex's automated review of `e36a682`
  left one inline comment (index.rs:696, "Bound pending file bytes before starting extraction"): a sweep now holds every
  changed file's bytes until extraction starts, without a bound on the total. It is recorded as O-6, and the comment was
  answered on the pull request on 2026-12-06 with a pointer to O-6.
- 2026-12-06 — P4s speed comparison session (plan.md revision 9, "Speed comparison (P4s, D-027)") at `4b65929`:
  **passed**. On each of the 10 TypeScript development corpora the faster of CodeGraph and graphify took at least 1.10
  times provemap's median: the lowest ratio is 1.5506 (vscode-languageserver-node), then 1.6768 (headlessui). All 90
  runs exited 0 and none was killed, so every median is over three runs. Medians and ratios are computed from the
  unrounded times; the table rounds them.
  - Request (D-028 condition 1): plan.md revision 9, step P4s, "Speed comparison (P4s, D-027)", which names CodeGraph
    1.6.5 and graphify 0.9.123; the owner in the session, 2026-12-06: "정식 속도 비교 세션 시작해" (start the formal speed
    comparison session).
  - Platform: Windows 11 Pro 25H2, build 26200.8873, x64; Intel Core Ultra 9 285H, 16 cores, 16 logical processors, 32
    GB; Node 26.13.1, Python 3.14.8, rustc 1.100.1.
  - provemap: `4b65929` from `git archive`, outside the repository, with the throwaway example `zz_index` below added,
    built with `cargo build --release --locked -p provemap-engine --example zz_index` (`CC` and `CXX` unset).
  - CodeGraph (conditions 2–4): installed on 2026-12-06 for the earlier comparison, and reused, with `npm install
    --ignore-scripts --no-audit --no-fund --before 2026-11-29T00:00:00Z @colbymchenry/codegraph@1.6.5` into its own
    directory (argv from npm's log). Resolved: `@colbymchenry/codegraph` 1.6.5 (published 2026-11-28T04:13Z) and, of its
    six optional platform packages (all 1.6.5, published 2026-11-28), only `@colbymchenry/codegraph-win32-x64`
    (2026-11-28T04:20Z) installed; publication times from the registry metadata in the install's npm cache. That package
    carries its own Node runtime (24.22.1) and bundled modules: commander 14.0.3, fast-string-truncated-width 3.0.3,
    fast-string-width 3.0.2, fast-wrap-ansi 0.2.0, ignore 7.0.14, jsonc-parser 3.3.1, picomatch 4.0.7, sisteransi 1.0.5,
    tree-sitter-wasms 0.1.13, web-tree-sitter 0.25.10, @clack/core 1.3.0 and @clack/prompts 1.3.0.
  - graphify: installed on 2026-12-06 for the earlier comparison, and reused, with uv 0.13.6 `pip install
    --exclude-newer 2026-11-29T00:00:00Z --only-binary :all: graphifyy==0.9.123` into a virtual environment of Python
    3.14.8; uv's cache holds no source distribution. Resolved wheels, each with the first upload of its version (PyPI
    JSON API, read 2026-12-06): graphifyy 0.9.123 (2026-11-28T20:37Z), networkx 3.7 (2026-09-21), numpy 2.5.5
    (2026-11-15), pyyaml 6.0.4 (2026-11-20), rapidfuzz 3.14.6 (2026-08-30), tree-sitter 0.25.2 (2025-09-25), and the
    tree-sitter grammars bash 0.25.1 (2025-12-02), c 0.24.2 (2026-04-22), c-sharp 0.24.0 (2026-11-18), cpp 0.23.4
    (2024-11-11), elixir 0.3.5 (2026-03-02), fortran 0.6.0 (2026-04-24), go 0.25.0 (2025-08-29), groovy 0.1.2
    (2024-11-19), java 0.23.5 (2024-12-21), javascript 0.25.0 (2025-09-01), json 0.24.8 (2024-11-11), julia 0.23.1
    (2024-11-11), kotlin 1.1.0 (2025-01-09), lua 0.5.0 (2026-02-26), objc 3.0.2 (2024-12-16), php 0.24.1 (2025-08-16),
    powershell 0.26.4 (2026-05-04), python 0.25.0 (2025-09-11), ruby 0.23.1 (2024-11-11), rust 0.24.2 (2026-03-27),
    scala 0.26.14 (2026-11-26), swift 0.7.4 (2026-10-04), typescript 0.23.2 (2024-11-11), verilog 1.0.3 (2024-11-10),
    zig 1.1.2 (2024-12-22).
  - Static review (condition 3): the review before the earlier comparison is recorded only as its switches (above); this
    one was done after the session, by reading the installed files without running them, for the install and the
    commands used. CodeGraph: no lifecycle scripts. Telemetry, on by default and sent to its own server, returns before
    sending when `DO_NOT_TRACK` or `CODEGRAPH_TELEMETRY=0` is set; the update check runs only in its MCP server and the
    binary download only in the npm shim, neither on the path used; its `upgrade` and `install` commands, not used, also
    reach the network (a release check and download, a sign-up form, and a global `npm install -g` of the tool); no LLM
    call was found. `init -y` writes only `<copy>\.codegraph\` and Node's compile cache under `TEMP`; it uses worker
    threads, one watchdog `node` child that exits with its parent, and short `git` commands. Its `install`, `uninstall`
    and `upgrade` commands and the command without arguments write agent configuration; `init` installs git hooks only
    when `CODEGRAPH_NO_WATCH` is set or on WSL2, neither the case here. It reads `codegraph.json` and tsconfig files as
    data and executes nothing from the tree. graphify: a pure-Python wheel, nothing runs at install; no telemetry or
    update check; network fetches only in `add`, and `--code-only` keeps `extract` from LLM calls; it writes only under
    `GRAPHIFY_OUT`. `extract` runs itself again as `python -m graphify`, then a process pool (at most 61 workers) and
    short `git` commands. Its `install`, `uninstall` and hook commands change host configuration and were not used, but
    every run first refreshes skill files and plugins graphify installed earlier, under `HOME` and in `.opencode` of the
    working directory; with an empty home and copies holding none, nothing was written (`GRAPHIFY_NO_AUTO_REFRESH=1`
    turns this off). It parses with its fixed grammars and evaluates nothing from the tree. Both: `git` is not on the
    runs' `PATH`, so their `git` commands find no git unless an executable named git is in the working directory; no
    copy has one or a `.git` directory at its root. Native code (the bundled Node, `codegraph-kernel.node`, the WASM
    grammars, the dependency wheels) was not reviewed.
  - Environment (condition 5): each process started by the wrapper below with only `PATH` (the Windows system
    directories and Node's installation directory), `SystemRoot`, `windir`, `ComSpec`, `PATHEXT`,
    `NUMBER_OF_PROCESSORS`, `PROCESSOR_ARCHITECTURE`, `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `TEMP` and `TMP`
    (the last six the run's own new, empty directory), `DO_NOT_TRACK`, and the tool's switches: CodeGraph
    `CODEGRAPH_TELEMETRY`, `CODEGRAPH_NO_UPDATE_CHECK`, `CODEGRAPH_NO_DAEMON` and `CODEGRAPH_NO_DOWNLOAD`; graphify
    `GRAPHIFY_OUT` (its output directory).
  - Commands and inputs (condition 6): only `init -y` and `extract --code-only` ran. Inputs were copies of the 10
    corpora as `fetch` left them, each commit checked against `eval/corpora.toml`, one new copy for every run, deleted
    after it; no held-out corpus was read. Every command line is one of these, with `<copy>` the run's copy (also its
    working directory) and `<out>` its new output directory: provemap `zz_index.exe <copy> <out>`; CodeGraph
    `<pkg>\node.exe --liftoff-only --disable-warning=ExperimentalWarning --max-semi-space-size=16
    <pkg>\lib\dist\bin\codegraph.js init -y <copy>`, the command line of the package's own `bin\codegraph.cmd` (`<pkg>`
    the `codegraph-win32-x64` package), its index written to `<copy>\.codegraph` and moved to `<out>` after the run;
    graphify `<venv>\Scripts\graphify.exe extract <copy> --code-only` with `GRAPHIFY_OUT` set to `<out>`.
  - Before and after (condition 7): snapshots of processes, listening ports, scheduled tasks, services, `Run` keys,
    Startup folders, the user's environment and `PATH`, `git status` and the user's agent, editor, git and shell
    configuration, taken before the tools' first run below (on tsyringe) and after the session: nothing new remained.
    Apart from processes that started or exited outside the runs (processes that closed, among them browser, agent and
    shell processes and a compiler helper; one `svchost.exe` started at the end of round 1; the after-snapshot's own
    shells) and the mDNS port passing from the browser to an `svchost.exe` already running, the only differences were
    state files of Codex, which was already running on the machine, in its own directory. No process of the runs
    remained. The home directories of the runs and of the tool checks held only CodeGraph's `node-compile-cache` and
    were deleted; outputs and logs are kept outside the repository. No snapshot was taken before the installations of
    2026-12-06, which were made for the earlier comparison before D-028; so conditions 3 (a static review before the
    run) and 7 (a snapshot before the install) were not met for this session: the review was done after it and the
    snapshots only around it. The owner accepted the session with these gaps (Log, below).
  - Session: the driver `drive.mjs` below under `jobrun --timeout 7200`, 09:33–09:44 UTC; nothing else the agents
    started ran meanwhile. Three rounds, each over the corpora in the order of the table, each corpus running the tools
    in the round's order: provemap, CodeGraph, graphify; then CodeGraph, graphify, provemap; then graphify, provemap,
    CodeGraph. CPU seconds over 5 s just before each round: Microsoft Defender 5.09, 2.62 and 0.39, no other process
    above 2.0; round 1 was slower in total for each tool.
  - Before the session, as checks of the wrapper and not measurements: the wrapper on `PING.EXE` (3.06 s), on `cmd.exe`
    that starts `PING.EXE` and exits (main process 0.04 s, tree 3.29 s), and with a 2 s limit (killed at 2.20 s); then
    one run of each tool on tsyringe through the driver (provemap 0.790 s, CodeGraph 5.486 s, graphify 7.481 s, while
    Microsoft Defender used 10.70 CPU seconds over 5 s; the session started once it was quiet).
  - Runs in round order, medians, and the ratio of the faster other tool's median to provemap's:

  | Corpus | provemap runs (s) | CodeGraph runs (s) | graphify runs (s) | Medians (s): provemap, CodeGraph, graphify | Ratio |
  |---|---|---|---|---|---|
  | jotai | 3.330, 1.123, 1.180 | 8.323, 3.675, 2.987 | 12.433, 5.096, 4.406 | 1.180, 3.675, 5.096 | 3.1149 (CodeGraph) |
  | swr | 2.473, 1.309, 1.149 | 7.445, 4.076, 3.792 | 14.355, 5.518, 5.324 | 1.309, 4.076, 5.518 | 3.1142 (CodeGraph) |
  | react-window | 2.345, 1.215, 1.330 | 6.952, 3.846, 3.784 | 8.749, 4.833, 4.626 | 1.330, 3.846, 4.833 | 2.8923 (CodeGraph) |
  | headlessui | 9.984, 5.516, 4.882 | 15.232, 8.156, 9.249 | 19.164, 10.230, 8.898 | 5.516, 9.249, 10.230 | 1.6768 (CodeGraph) |
  | yaml | 2.099, 1.048, 1.144 | 5.811, 2.628, 2.721 | 8.240, 3.630, 3.668 | 1.144, 2.721, 3.668 | 2.3780 (CodeGraph) |
  | tsyringe | 0.466, 0.412, 0.242 | 3.490, 1.729, 1.590 | 3.594, 1.654, 1.616 | 0.412, 1.729, 1.654 | 4.0154 (graphify) |
  | class-validator | 1.313, 0.834, 0.829 | 3.830, 2.558, 2.347 | 6.931, 3.788, 3.761 | 0.834, 2.558, 3.788 | 3.0671 (CodeGraph) |
  | vscode-languageserver-node | 5.176, 3.311, 3.677 | 7.704, 5.702, 5.306 | 9.777, 8.987, 8.869 | 3.677, 5.702, 8.987 | 1.5506 (CodeGraph) |
  | mobx | 1.493, 1.365, 1.500 | 35.501, 31.108, 31.165 | 13.941, 12.574, 13.137 | 1.493, 31.165, 13.137 | 8.7972 (graphify) |
  | h3 | 2.104, 1.935, 2.068 | 4.798, 4.439, 4.885 | 7.812, 6.007, 6.326 | 2.068, 4.798, 6.326 | 2.3208 (CodeGraph) |

  - Report only: peak working set of the process tree (the highest sample of the three runs) and storage (median of the
    three runs, decimal MB; provemap's data directory after the store closed, CodeGraph's `.codegraph`, graphify's
    output directory):

  | Corpus | Peak MiB: provemap, CodeGraph, graphify | Storage MB: provemap, CodeGraph, graphify |
  |---|---|---|
  | jotai | 73.2, 391.5, 244.6 | 14.45, 7.99, 1.84 |
  | swr | 64.0, 450.7, 231.5 | 11.61, 7.77, 2.15 |
  | react-window | 64.0, 396.8, 334.1 | 12.70, 5.51, 1.61 |
  | headlessui | 229.8, 627.0, 627.7 | 85.55, 31.64, 5.08 |
  | yaml | 66.7, 286.6, 229.2 | 12.66, 6.06, 1.06 |
  | tsyringe | 21.8, 241.6, 121.4 | 3.03, 2.25, 0.62 |
  | class-validator | 55.5, 317.9, 140.9 | 10.06, 6.65, 1.40 |
  | vscode-languageserver-node | 186.7, 524.4, 533.5 | 51.47, 24.17, 7.36 |
  | mobx | 91.3, 1151.9, 1174.7 | 20.43, 33.70, 6.17 |
  | h3 | 124.6, 395.8, 380.8 | 25.79, 13.50, 1.76 |

  - Observed, not part of the verdict: CodeGraph started one child process in every run and graphify 4 to 17; none
    outlived its main process. CodeGraph writes Node's compile cache into its home directory, so with a new home for
    every run each of its runs started without that cache.
  - The session's programs, throwaway and not committed, as run:

  <details><summary>zz_index.rs, wrap.ps1, drive.mjs, cpu-top.ps1, snap.ps1</summary>

  `zz_index.rs`, in `crates/provemap-engine/examples/` of the archive:

  ```rust
  use std::path::PathBuf;
  use provemap_engine::confine::Root;
  use provemap_engine::index::Indexer;
  use provemap_engine::store::Writer;
  use provemap_engine::typescript::TypeScript;

  // usage: zz_index <tree> <datadir>: one full sweep into a fresh data directory, then closes the store (WAL checkpointed)
  fn main() {
      let a: Vec<String> = std::env::args().collect();
      let (tree, data) = (PathBuf::from(&a[1]), PathBuf::from(&a[2]));
      let writer = Writer::open(&data).unwrap().unwrap();
      let mut ix = Indexer::new(Root::new(&tree).unwrap(), writer, TypeScript::default());
      let r = ix.sweep().unwrap();
      drop(ix);
      println!("{r:?}");
  }
  ```

  `wrap.ps1`, the wrapper:

  ```powershell
  # P4s speed comparison wrapper (plan.md revision 9, "Wrapper"). Runs one process from a JSON spec
  # {exe, args, cwd, home, env}: the environment holds only the variables of D-028 condition 5, with HOME, USERPROFILE,
  # APPDATA, LOCALAPPDATA, TEMP and TMP at spec.home (fresh for every run), and PATH and the tool's switches from spec.env;
  # stdin is closed. Wall time runs from process start to the exit of the whole process tree. A second runspace samples
  # the tree's working set with a pause of 150 ms between samples, so sampling never delays noticing the exit. The tree
  # is killed after 1,200 s.
  param([string]$Spec, [string]$Out)
  $ErrorActionPreference = 'Stop'
  $s = Get-Content -Raw -Encoding utf8 $Spec | ConvertFrom-Json
  $limit = 1200.0
  if ($s.limitSeconds) { $limit = [double]$s.limitSeconds }   # set only by the wrapper's own self-check
  $psi = [System.Diagnostics.ProcessStartInfo]::new($s.exe)
  foreach ($a in $s.args) { $psi.ArgumentList.Add([string]$a) }
  $psi.WorkingDirectory = $s.cwd
  $psi.UseShellExecute = $false
  $psi.RedirectStandardInput = $true
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  $psi.Environment.Clear()
  foreach ($k in 'SystemRoot', 'windir', 'ComSpec', 'PATHEXT', 'NUMBER_OF_PROCESSORS', 'PROCESSOR_ARCHITECTURE') {
    $psi.Environment[$k] = [Environment]::GetEnvironmentVariable($k)
  }
  foreach ($k in 'HOME', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'TEMP', 'TMP') { $psi.Environment[$k] = [string]$s.home }
  $psi.Environment['DO_NOT_TRACK'] = '1'
  foreach ($p in $s.env.PSObject.Properties) { $psi.Environment[$p.Name] = [string]$p.Value }

  $sw = [System.Diagnostics.Stopwatch]::new()
  $shared = [hashtable]::Synchronized(@{ ready = $false; root = 0; rootStart = $null; stop = $false; peak = [int64]0
    samples = 0; last = $null; seen = @{}; error = $null })
  $sampler = [powershell]::Create()
  [void]$sampler.AddScript({
    param($shared, $sw)
    try {
      $null = Get-CimInstance Win32_Process -Filter 'ProcessId = 4' -Property ProcessId   # loads CIM before the clock starts
      $shared.ready = $true
      while ($shared.root -eq 0 -and -not $shared.stop) { Start-Sleep -Milliseconds 2 }
      $root = $shared.root
      while (-not $shared.stop) {
        $t = $sw.Elapsed.TotalSeconds
        $byId = @{}; $kids = @{}
        foreach ($x in Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, WorkingSetSize, CreationDate) {
          $byId[[int]$x.ProcessId] = $x
          $pp = [int]$x.ParentProcessId
          if (-not $kids.ContainsKey($pp)) { $kids[$pp] = [System.Collections.Generic.List[object]]::new() }
          $kids[$pp].Add($x)
        }
        # Walk down from the root. A child keeps its parent's id after the parent exits, and the root's id is not reused
        # while this wrapper holds its handle; a child created before its parent belongs to an earlier holder of that id.
        $sum = [int64]0; $alive = 0
        if ($byId.ContainsKey($root)) { $sum += [int64]$byId[$root].WorkingSetSize }
        $stack = [System.Collections.Generic.Stack[object]]::new()
        $stack.Push(@($root, $shared.rootStart))
        $visited = @{}
        while ($stack.Count -gt 0) {
          $node = $stack.Pop(); $id = [int]$node[0]; $created = $node[1]
          if ($visited.ContainsKey($id)) { continue }
          $visited[$id] = $true
          if (-not $kids.ContainsKey($id)) { continue }
          foreach ($c in $kids[$id]) {
            $cid = [int]$c.ProcessId
            if ($cid -eq $id -or $c.CreationDate -lt $created.AddMilliseconds(-1)) { continue }
            $sum += [int64]$c.WorkingSetSize; $alive++
            $shared.seen[$cid] = $c.CreationDate
            $stack.Push(@($cid, $c.CreationDate))
          }
        }
        if ($sum -gt $shared.peak) { $shared.peak = $sum }
        $shared.samples++
        $shared.last = [pscustomobject]@{ start = $t; alive = $alive }
        Start-Sleep -Milliseconds 150
      }
    } catch { $shared.error = $_.ToString(); $shared.ready = $true }
  })
  [void]$sampler.AddArgument($shared).AddArgument($sw)
  $async = $sampler.BeginInvoke()
  while (-not $shared.ready) { Start-Sleep -Milliseconds 5 }
  if ($shared.error) { throw "sampler: $($shared.error)" }

  $sw.Start()
  $proc = [System.Diagnostics.Process]::Start($psi)
  $shared.rootStart = $proc.StartTime
  $shared.root = $proc.Id
  $proc.StandardInput.Close()
  $o = $proc.StandardOutput.ReadToEndAsync()
  $e = $proc.StandardError.ReadToEndAsync()

  function Stop-Tree {
    & taskkill.exe /T /F /PID $proc.Id 2>&1 | Out-Null
    foreach ($x in Get-CimInstance Win32_Process -Property ProcessId, CreationDate) {
      $id = [int]$x.ProcessId
      if ($shared.seen.ContainsKey($id) -and $shared.seen[$id] -eq $x.CreationDate) {
        Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
      }
    }
  }
  $killed = $false; $outlived = $false; $mainExit = $null
  if ($proc.WaitForExit([int][math]::Max(0, ($limit - $sw.Elapsed.TotalSeconds) * 1000))) {
    $mainExit = $sw.Elapsed.TotalSeconds
    $seconds = $mainExit
    # the tree has exited at the first sample begun after the main process exited that finds no descendant
    while ($true) {
      if ($shared.error) { throw "sampler: $($shared.error)" }
      $l = $shared.last
      if ($null -ne $l -and $l.start -gt $mainExit) {
        if ($l.alive -eq 0) { if ($outlived) { $seconds = $l.start }; break }
        $outlived = $true
      }
      if ($sw.Elapsed.TotalSeconds -gt $limit) { $killed = $true; Stop-Tree; break }
      Start-Sleep -Milliseconds 10
    }
  } else { $killed = $true; Stop-Tree }
  if ($killed) { $seconds = $sw.Elapsed.TotalSeconds }
  $proc.WaitForExit()
  $shared.stop = $true
  [void]$sampler.EndInvoke($async)
  if ($shared.error) { throw "sampler: $($shared.error)" }
  $res = [ordered]@{ exit = $proc.ExitCode; seconds = $seconds; mainSeconds = $mainExit; outlivedMain = $outlived
    killed = $killed; descendants = $shared.seen.Count; samples = $shared.samples; peakTreeMiB = $shared.peak / 1MB }
  $res | ConvertTo-Json -Compress | Set-Content -Encoding utf8 $Out
  [IO.File]::WriteAllText($Out + '.stdout.txt', $o.Result)
  [IO.File]::WriteAllText($Out + '.stderr.txt', $e.Result)
  ```

  `drive.mjs`, the driver:

  ```js
  // P4s speed comparison session driver (plan.md revision 9, "Session"). Each round runs every tool once on every
  // corpus through the wrapper, each run on a fresh copy of the corpus with fresh output and home directories; the tool
  // order rotates from round to round. Usage: node drive.mjs <session-dir> <corpora-dir> <runs-subdir> <rounds> <ids...>
  import fs from 'node:fs';
  import path from 'node:path';
  import { spawnSync } from 'node:child_process';

  const [S, CORPORA, SUB, ROUNDS, ...IDS] = process.argv.slice(2);
  const RES = path.dirname(S);
  const CG = path.join(RES, 'codegraph-run/install/node_modules/@colbymchenry/codegraph-win32-x64');
  const PATHV = 'C:\\Windows\\System32;C:\\Windows;C:\\Program Files\\nodejs';
  const TOOLS = ['provemap', 'codegraph', 'graphify'];
  const spec = {
    provemap: (tree, out) => ({ exe: path.join(S, 'pm-src/target/release/examples/zz_index.exe'), args: [tree, out], env: { PATH: PATHV } }),
    // the command line of the package's own bin/codegraph.cmd
    codegraph: (tree) => ({
      exe: path.join(CG, 'node.exe'),
      args: ['--liftoff-only', '--disable-warning=ExperimentalWarning', '--max-semi-space-size=16',
        path.join(CG, 'lib/dist/bin/codegraph.js'), 'init', '-y', tree],
      env: { PATH: PATHV, CODEGRAPH_TELEMETRY: '0', CODEGRAPH_NO_UPDATE_CHECK: '1', CODEGRAPH_NO_DAEMON: '1', CODEGRAPH_NO_DOWNLOAD: '1' },
    }),
    graphify: (tree, out) => ({ exe: path.join(RES, 'graphify-run/venv/Scripts/graphify.exe'), args: ['extract', tree, '--code-only'], env: { PATH: PATHV, GRAPHIFY_OUT: out } }),
  };
  const du = (p) => {
    if (!fs.existsSync(p)) return null;
    const st = fs.statSync(p);
    if (!st.isDirectory()) return st.size;
    return fs.readdirSync(p).reduce((n, e) => n + (du(path.join(p, e)) ?? 0), 0);
  };
  const src = Object.fromEntries(IDS.map((id) => {
    const d = path.join(CORPORA, 'typescript-' + id);
    const commits = fs.readdirSync(d);
    if (commits.length !== 1) throw new Error(id + ': expected one commit directory');
    return [id, path.join(d, commits[0])];
  }));
  const log = path.join(S, SUB + '.jsonl');
  const cpuTop = (n) => {
    const r = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', path.join(RES, 'cpu-top.ps1')], { encoding: 'utf8' });
    fs.writeFileSync(path.join(S, SUB + '-cpu-' + n + '.txt'), r.stdout + r.stderr);
  };
  for (let round = 1; round <= Number(ROUNDS); round++) {
    cpuTop('before-r' + round);
    const order = TOOLS.slice(round - 1).concat(TOOLS.slice(0, round - 1));
    for (const id of IDS) {
      for (const tool of order) {
        const base = path.join(S, SUB, 'r' + round, id, tool);
        const tree = path.join(base, 'tree'), home = path.join(base, 'home'), out = path.join(base, 'out');
        fs.mkdirSync(home, { recursive: true });
        fs.cpSync(src[id], tree, { recursive: true });
        const before = new Set(fs.readdirSync(tree));
        const t = spec[tool](tree, out);
        const specFile = path.join(base, 'spec.json'), resFile = path.join(base, 'result.json');
        fs.writeFileSync(specFile, JSON.stringify({ exe: t.exe, args: t.args, cwd: tree, home, env: t.env }));
        const at = new Date().toISOString();
        const w = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', path.join(S, 'wrap.ps1'), specFile, resFile], { encoding: 'utf8' });
        if (w.status !== 0 || !fs.existsSync(resFile)) {
          fs.appendFileSync(log, JSON.stringify({ round, corpus: id, tool, at, wrapperFailure: { status: w.status, out: w.stdout + w.stderr } }) + '\n');
          console.log('WRAPPER FAILURE', round, id, tool, w.status, w.stdout + w.stderr);
          process.exit(2);
        }
        const r = JSON.parse(fs.readFileSync(resFile, 'utf8').replace(/^\uFEFF/, ''));
        if (tool === 'codegraph' && fs.existsSync(path.join(tree, '.codegraph'))) fs.renameSync(path.join(tree, '.codegraph'), out);
        const written = fs.readdirSync(tree).filter((n) => !before.has(n));
        const rec = { round, corpus: id, tool, at, ...r, storageBytes: du(out), writtenIntoCopy: written };
        fs.appendFileSync(log, JSON.stringify(rec) + '\n');
        console.log(round, id, tool, r.exit, r.seconds, r.killed ? 'KILLED' : '', written.join(','));
        fs.rmSync(tree, { recursive: true, force: true });
      }
    }
  }
  cpuTop('after');
  console.log('SESSION_DONE');
  ```

  `cpu-top.ps1`, the load sample:

  ```powershell
  [Console]::OutputEncoding = [Text.Encoding]::UTF8
  $a = @{}; Get-Process | ForEach-Object { $a[$_.Id] = $_.CPU }
  Start-Sleep 5
  Get-Process | ForEach-Object { if ($a.ContainsKey($_.Id) -and $_.CPU) { [pscustomobject]@{ Name = $_.ProcessName; Id = $_.Id; Cpu5s = [math]::Round($_.CPU - $a[$_.Id], 2) } } } |
    Sort-Object Cpu5s -Descending | Select-Object -First 12 | Format-Table -AutoSize | Out-String -Width 200
  ```

  `snap.ps1`, the condition 7 snapshot:

  ```powershell
  # D-028 condition 7 snapshot: processes, listening ports, scheduled tasks, services, Run keys, Startup folders, the user's
  # environment (names and value hashes only) and PATH, and hashes of the user's agent, editor, git and shell configuration.
  param([string]$Out)
  $ErrorActionPreference = 'Continue'
  [Console]::OutputEncoding = [Text.Encoding]::UTF8
  function Hash([string]$v) { if ($null -eq $v) { return $null }; [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($v))).Substring(0, 16) }
  $up = [Environment]::GetFolderPath('UserProfile'); $ad = [Environment]::GetFolderPath('ApplicationData'); $docs = [Environment]::GetFolderPath('MyDocuments')
  $files = @("$up\.claude\settings.json", "$up\.claude\settings.local.json", "$up\.claude\CLAUDE.md", "$up\.codex\AGENTS.md",
    "$up\.codex\config.toml", "$up\.gitconfig", "$up\.config\git\config", "$up\.bashrc", "$up\.bash_profile", "$up\.profile",
    "$up\.npmrc", "$up\.cursor\mcp.json", "$up\.gemini\settings.json", "$ad\Code\User\settings.json", "$ad\Code\User\mcp.json",
    "$ad\Cursor\User\settings.json", "$docs\PowerShell\Microsoft.PowerShell_profile.ps1", "$docs\PowerShell\profile.ps1",
    "$docs\WindowsPowerShell\Microsoft.PowerShell_profile.ps1")
  $dirs = @("$up\.claude\skills", "$up\.claude\commands", "$up\.claude\agents", "$up\.claude\hooks", "$up\.codex", "$up\.codex\skills",
    "$up\.cursor", "$up\.config", "$up\.agents", "$up\.gemini", "$ad\Code\User")
  $runKeys = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\RunOnce',
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\RunOnce',
    'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run'
  $snap = [ordered]@{
    at = (Get-Date).ToString('o')
    processes = @(Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId)|$($_.Name)|$($_.ExecutablePath)|$($_.CreationDate.ToString('o'))" })
    tcpListen = @(Get-NetTCPConnection -State Listen | ForEach-Object { "$($_.LocalAddress):$($_.LocalPort)|$($_.OwningProcess)" })
    udp = @(Get-NetUDPEndpoint | ForEach-Object { "$($_.LocalAddress):$($_.LocalPort)|$($_.OwningProcess)" })
    tasks = @(Get-ScheduledTask | ForEach-Object { "$($_.TaskPath)$($_.TaskName)|$($_.State)" })
    services = @(Get-CimInstance Win32_Service | ForEach-Object { "$($_.Name)|$($_.StartMode)|$(Hash $_.PathName)" })
    runKeys = @(foreach ($k in $runKeys) { if (Test-Path $k) { $i = Get-ItemProperty $k; $i.PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object { "$k|$($_.Name)|$(Hash ([string]$_.Value))" } } })
    startup = @(foreach ($d in [Environment]::GetFolderPath('Startup'), [Environment]::GetFolderPath('CommonStartup')) { Get-ChildItem -Force $d -ErrorAction SilentlyContinue | ForEach-Object { "$d|$($_.Name)|$($_.LastWriteTimeUtc.ToString('o'))" } })
    userEnv = @(foreach ($e in [Environment]::GetEnvironmentVariables('User').GetEnumerator()) { "$($e.Key)|$(Hash ([string]$e.Value))" })
    userPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
    machinePathHash = Hash ([Environment]::GetEnvironmentVariable('PATH', 'Machine'))
    configs = @(foreach ($f in $files) { if (Test-Path -LiteralPath $f -PathType Leaf) { "$f|$((Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.Substring(0, 16))" } else { "$f|absent" } })
    configDirs = @(foreach ($d in $dirs) { if (Test-Path -LiteralPath $d) { Get-ChildItem -Force -LiteralPath $d | ForEach-Object { "$d|$($_.Name)|$($_.LastWriteTimeUtc.ToString('o'))" } } else { "$d|absent" } })
  }
  $snap | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 $Out
  ```

  </details>
- 2026-12-06 — Owner decisions on PR #18 (AskUserQuestion, recommended options): "공백 기록 후 인정 (추천)" (the session at
  `4b65929` stands, with the gaps of D-028 conditions 3 and 7 recorded and what was done instead; any later installation
  meets all eight conditions; other: install both tools again under all eight and give P4s's verdict at a new session),
  and "P4s 두 번째 PR (추천)" (O-6 is fixed as P4s's second pull request, with the graph equality, and the speed comparison
  runs again at the head that ends the step; other: P4s ends at `4b65929` and O-6 is fixed in its own pull request after
  it, with no new session). Then, asked whether the session at O-6's head may reuse the same installations, which lack
  the snapshot before the install (condition 7) for good, while the static review now precedes it (condition 3): "다음 세션도
  인정 (추천)" (yes: they are reused, and that session's entry records the condition 7 gap again, with snapshots before and
  after it; other: install both again under all eight conditions before it, departing from plan.md's "installed once for
  the step").
- 2026-12-06 — Two read-only audits of `4b65929` (subagents: one of the engine, one of conformance with the
  architecture and approved records). High: H1, a file whose mtime changed but whose content did not is read and
  hashed again at every 10 s sweep (no stat is written back), and one skipped as binary is read again (it has no
  `files` row); H2, one I/O error (a sharing violation, say) fails a whole sweep or update, and a first build starts
  over every 10 s; H3, any other error, or a panic in an extractor, ends the writer loop (no `catch_unwind`;
  `Writer::rebuild` has no caller outside tests); H4, O-6. Medium: M1, the WAL grows past the database's size during a
  full build, which is one transaction; M2, work per commit or sweep proportional to the graph; M3, the TypeScript
  resolver's cache is kept after each commit; M4, an unbounded watcher channel; M5, extra sweeps (`~` paths, nested
  `.git` churn); M6, a parse that hangs holds the lease (O-5); M7, data directories are never cleaned (§12).
  Conformance: the engine id lacks the extractor and resolver versions; tree walks recurse; no parse error is ever
  recorded; A1 does not run in CI; a worktree's `HEAD` is not followed (a `shortcut:`); the P2b latency and A4 WAL
  figures come from a toy graph; the P4a–P4c proofs name no commit or platform. Owner decisions (AskUserQuestion,
  recommended options; each question set out the findings above): "O-6 + H1 함께 (추천)" (O-6 + H1 together
  (recommended): H1 is fixed with O-6 in P4s's second pull request); "O-5 + 실패 격리 한 PR (추천)" (O-5 + failure
  isolation in one PR (recommended): H2 and H3 with O-5); "측정 먼저 (추천)" (measure first (recommended): O-9);
  "P4d 전에 정합 PR (추천)" (an alignment PR before P4d (recommended): O-8). Design points for O-5's pull request, from
  the independent review of these decisions: a file that cannot be read keeps its previous facts and is listed as
  pending rather than dropped, or full and incremental builds must otherwise still agree, with any new reason code in
  architecture §8; `catch_unwind` covers Rust panics only (a crash in tree-sitter's C code, or a panic in the progress
  callback, which crosses the FFI boundary, aborts the process); a caught panic discards that file's partial facts and
  sets a defined parse status; a `parse_timeout` in an equality or differential run is a failure, since a wall-clock
  limit depends on load; the progress callback's cost is measured once and recorded.
- 2026-12-06 — Owner decisions on the other open items (AskUserQuestion, after a web search and read-only checks).
  O-3: the question set out that the three grammar repositories are the owner's own (not forks), that the pinned
  commits carry the tags `v1.0.0`, `v3.1.0` and `v2.9.0`, that no ruleset exists, that builds are pinned by
  commit and CI checks the resolved commits, so a moved tag changes no build but the tag's provenance could no longer
  be checked, and that GitHub replaced tag protection rules with rulesets in 2024. The owner selected "태그 룰셋 적용
  (추천)" (apply tag rulesets (recommended)), whose option text was: "세 저장소에 태그 룰셋 하나씩: 모든 태그의 이동·삭제를
  금지하고 예외는 두지 않습니다. 새 태그 생성은 허용합니다. 소유자 말씀을 main의 status.md에 기록한 뒤 에이전트가 gh api로
  적용합니다. 무료입니다." (one tag ruleset on each of the three repositories: moving or deleting any tag is forbidden,
  with no exceptions; creating new tags stays allowed; the agent applies it with gh api after the owner's words are
  recorded in status.md on main; it is free). Other options: archive the three repositories; close O-3 as
  unnecessary. Recorded in O-3. O-4: the question set out that this machine has no OneDrive account or process while
  the Cloud Files filter driver runs, that OneDrive uses the same Cloud Files API and reparse tags, and that a local
  sync root like Microsoft's Cloud Mirror sample could make placeholders, unverified for a program without package
  identity. Options: a synthetic sync root after a probe (recommended); a machine with OneDrive; keep refusing every
  reparse point for the PoC. The owner typed instead: "클라우드 기능은 현재 미지원으로 하고 로컬 로만 목표를 잡는다.
  클라우드는 과설계이다." (cloud features are unsupported for now, and the target is local only; cloud is
  over-design). O-4 is closed; architecture §10 and §12 say so. This replaces the P2a proof's note that a test with
  real placeholders runs with the A10 work: A10's placeholder rule is tested without a cloud folder in O-8, and
  spec.md is unchanged. NOTICE: the question set out that the copyright line names the owner, as the commit metadata
  already does. The owner selected "그대로 유지 (추천)" (keep as is (recommended)); NOTICE is unchanged (other option:
  a GitHub handle). Repository settings (several answers allowed): the owner selected "Dependabot 경보 켜기 (추천)"
  (turn on Dependabot alerts (recommended)), whose option text was: "알림만 받고 PR은 자동으로 만들지 않습니다.
  업그레이드는 지금 규칙대로(7일 경과, 업그레이드마다 PR 하나) 진행합니다." (alerts only; no pull request is made
  automatically; upgrades follow the current rules: 7 days after publication, one pull request per upgrade), and "SHA
  고정 강제 (추천)" (enforce SHA pinning (recommended)), whose option text was: "sha_pinning_required를 켭니다. 태그로 참조한
  액션은 실패합니다. 현재 워크플로는 바로 통과합니다." (turns on sha_pinning_required; an action referenced by a tag
  fails; the current workflow passes as it is). Not chosen: cargo-deny advisories in CI (a new advisory could fail
  unrelated pull requests); Dependabot security-update pull requests (Dependabot's cooldown applies to version updates
  only, per GitHub's documentation, so they would skip the 7-day rule). Recorded in O-7.
- 2026-12-06 — An independent adversarial review (subagent, read only, `a905540`) of the decisions above and their
  order. Applied here: O-3 and O-7 name the exact settings, request bodies and values before; closing O-4 keeps A10's
  placeholder rule with tests in O-8; H1's pull request adds tests that a touched but unchanged file is not read
  again, that later edits are still found, that a skipped file is read again when its size or mtime changes and after
  a restart, and settles there whether it changes §5's write rules; O-8 follows P4s because it changes the canonical
  dump; O-9 measures at P4s's final head; O-3 and O-7 are applied outside any speed session.
- 2026-12-06 — PR #19 merged into `main` as `6d06df0` (head `33c8300`) after the owner's approval in the session:
  "PR #19 (head 33c8300) 병합을 승인한다" (I approve merging PR #19, head 33c8300; quoted on the pull request). Its
  reviews: round 1, 10 findings; round 2, 1; round 3, 0 open findings at the head, where `ci` passed.
- 2026-12-06 — O-3 and O-7 applied once their record was on `main` (`6d06df0`), no speed session running. O-3: on
  `wotjr1649/tree-sitter-rust`, `wotjr1649/tree-sitter-typescript` and `wotjr1649/tree-sitter-mssql` each, `GET
  /rulesets` answered `[]`, then `POST /rulesets` with the recorded body created rulesets 28867899, 28867900 and
  28867903; each read back as `protect-tags`, target `tag`, enforcement `active`, no bypass actors
  (`current_user_can_bypass` `never`), `~ALL` included and nothing excluded, rules `update` and `deletion`. O-7:
  `PUT /vulnerability-alerts` and `PUT /actions/permissions` with
  `{"enabled":true,"allowed_actions":"all","sha_pinning_required":true}` each answered 204; read back,
  `GET /vulnerability-alerts` answers 204 (on), `/actions/permissions` is that body,
  `/automated-security-fixes` is `{"enabled":false,"paused":false}` and `security_and_analysis`
  `dependabot_security_updates` is `disabled`.
- 2026-12-06 — P4s, second pull request (`poc/p04s-o6-h1`). O-6: a sweep or update extracts what it has read once that
  holds `batch_bytes` (64 MiB) or more, so it holds at most that plus one file's bytes; facts are still recorded in
  read order, a later batch's facts for a path replacing an earlier one's as before, and every removal still yields to
  facts read (the facts themselves are still held until the commit; architecture §10's new "Read batch" row). H1: the
  indexer keeps in memory, per path, the size and modification time of the latest read when it found the file
  unchanged (its hash the index's) or binary; any other outcome of a later read of that path (absent, ignored,
  skipped, changed) drops the record. A sweep reads such a file again only when the walk shows another size or
  mtime, when the index's hash for it differs from the record's, or in a sweep that hashes every file; a new writer
  starts with no record. Nothing new is written to the store, so architecture §5's write rules are unchanged; §3
  step 2 now names what the `(size, mtime)` prefilter compares with. New tests:
  `extraction_in_batches_equals_one_batch` (every file its own batch, through a sweep, an update and another sweep,
  each equal to a full build); `unchanged_and_binary_files_are_read_again_only_when_their_stat_changes` (touched files
  read by an update and by a sweep, then new content of the same size under the same mtimes, are not read; binary
  files stay reported as skipped; files with another mtime are read and reported as changed; a new writer reads the
  touched file and a binary file turned into text; the end equals a full build); `a_read_record_never_outlives_a_later_read`
  (a binary file an update finds deleted, one an update finds turned into text, and an unchanged file an update finds
  changed, each followed by content of the same size at the recorded mtime, equal a full build: it fails without the
  record's removal, the defect review 1 found). `hard_links_stay_equal_to_a_full_build` and
  `spellings_and_ignored_links_stay_equal_to_a_full_build` now extract every read as its own batch. Graph equality
  (plan.md), with the code of `db749a5` (the later commit changes only this file), built in release from a `git
  archive` with the throwaway `zz_eq` of the first pull request plus an optional batch size: on all 22 development
  corpora the dump, `meta`, `names` and schema are byte-identical to `61394b0`'s, with the default batch size and
  with 1 MiB batches (176 comparisons), so each corpus's dump BLAKE3, with both batch sizes, is the one in the first
  pull request's table (`61394b0` = head). With the code of `db749a5`, in release: `differential-rust rust-crawdad
  --seeds 50` — 566 operations, every dump equal to a full build; `--mutation --seeds 100` — each of rules 1–6 turned
  off makes a seed fail; `a1-typescript` on the 10 development corpora: whole 183,842 resolved, precision 1.0000,
  recall 0.7907, coverage 0.8925, imports 8,624 with recall 0.9788, every gate holds; `a1-rust` on the 12: whole
  22,214 resolved, precision 1.0000, recall 0.8427, every gate holds — the counts and metrics of the first pull
  request. `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` pass
  (`consider` takes eight arguments, allowed as two TypeScript functions are); `cargo test --workspace --locked`
  passes (engine: 17 unit, confine 6, differential 2, index 10, rust 57, smoke 3, store 16, typescript 105, watch 8
  and 1 ignored; eval 29); `cargo deny check licenses sources bans` passes; `Cargo.lock` is unchanged. Windows 11
  Pro 10.0.26200.8873, toolchain 1.100.1.
- 2026-12-06 — Review 1 of PR #20 (head `10adfd2`): 6 findings, all applied. Blocking: a binary record survived an
  update that found the file gone, so a different file created there with the same size and mtime stayed skipped
  (reproduced; now any read outcome other than unchanged or binary drops the record, with a regression test).
  Should-fix: the record's hash check was untested (it guards a record whose path's row changed without a read of
  that path, as after another spelling's read or a failed commit; tested by
  `a_read_record_needs_the_index_hash_it_was_made_against`, which fails without it); the stat test did not show later edits being read or a skipped file read
  after a restart (now asserted); architecture §3 and §10 now name the record and the read batch; the Log gives the
  dumps' digests. Nit: two equality tests run with every read its own batch.
- 2026-12-06 — Review 2 of PR #20 (head `feeb640`): round 1's findings resolved; 1 should-fix, applied: the hash check
  had no test that fails without it (round 1's own test is covered by the record's removal too). Added
  `a_read_record_needs_the_index_hash_it_was_made_against` (Windows: a touched file recorded by a sweep, renamed to
  another case and reported, renamed back; equal to a full build), which fails with the check removed. Only tests
  and this file changed, so the checks above, run with the code of `db749a5`, still apply; `index` now has 11 tests.
- 2026-12-06 — PR #20 merged into `main` as `8235403` (head `ef65bce`) after the owner's approval in the session:
  "PR #20 (head ef65bce) 병합을 승인한다" (I approve merging PR #20, head ef65bce; quoted on the pull request). Its
  reviews: round 1, 6 findings; round 2, 1; round 3, 0 open findings at the head, where `ci` passed.
- 2026-12-06 — P4s speed comparison session (plan.md revision 9, "Speed comparison (P4s, D-027)") at `8235403`, the
  merged head of P4s's second pull request (a commit that changes indexing code since the session at `4b65929`):
  **passed**, so P4s ends here. On each of the 10 TypeScript development corpora the faster of CodeGraph and graphify
  took at least 1.10 times provemap's median: the lowest ratio is 1.3430 (vscode-languageserver-node), then 1.3927
  (headlessui). All 90 runs exited 0, none was killed and none wrote into its copy, so every median is over three
  runs. Medians and ratios are computed from the unrounded times; the tables round them.
  - Request (D-028 condition 1): plan.md revision 9, step P4s, "Speed comparison (P4s, D-027)", which names CodeGraph
    1.6.5 and graphify 0.9.123; the owner's decisions of 2026-12-06 (Log: P4s's second pull request, and the session at
    its head reusing the installations).
  - Platform: unchanged from the session at `4b65929`: Windows 11 Pro 25H2, build 26200.8873, x64; Intel Core Ultra 9
    285H, 16 cores, 16 logical processors, 32 GB; Node 26.13.1, Python 3.14.8, rustc 1.100.1.
  - Tools, installations and resolved packages: those of the session at `4b65929` (Log), reused unchanged (owner
    decision): CodeGraph 1.6.5 and graphify 0.9.123. provemap: `8235403` from `git archive`, outside the repository,
    with the throwaway `zz_index` identical, apart from line endings, to the source text recorded there, built with
    `cargo build --release --locked -p provemap-engine --example zz_index` (`CC` and `CXX` unset).
  - Static review (condition 3): the review recorded in the entry of the session at `4b65929`, of these same installed
    files, now precedes this session. Wrapper, driver, environment and command lines (conditions 5 and 6): the wrapper
    and driver are identical, apart from line endings, to the source text recorded in that entry, so the environment,
    switches and every command line are those recorded there; inputs were copies of the 10 corpora as `fetch` left them,
    one new copy per run, deleted after it; no held-out corpus was read.
  - Before and after (condition 7): the same snapshots, taken before the tools' first run (a smoke run of each tool on
    tsyringe, not part of the session; all three exited 0) and after the session: nothing new remained. The other
    differences were processes that started or exited outside the runs (browser processes; this agent's shells and
    hook processes; the run described next, which exited), the mDNS port passing from an `svchost.exe` to a browser
    process, both already running, and state files of Codex in its own directory. No process of the runs remained.
    `git status --short` of the repository was empty and `HEAD` was `8235403` before and after. The run homes held
    only CodeGraph's `node-compile-cache` and were deleted; outputs and logs are kept outside the repository. As the
    owner decided (Log), the installations still lack a snapshot from before they were made, so condition 7 is not met
    for them; the snapshots above cover this session only.
  - Other work on the machine: plan.md asks that the machine run nothing else that the agents start while a session
    runs. A `codex exec` run for another project, started by another agent session on the machine (not by this task)
    about five minutes before the session, was running during it: by its log, it made tool calls before round 1, then
    waited, then made two short ones during round 3 (a GitHub fetch and `git status`), and it completed before the
    session ended. It did not appear in the CPU samples taken before each round. Owner decision (AskUserQuestion, the
    question setting out these facts and that plan.md voids a session only for a failure of the wrapper or the copies):
    "겹침 기록 후 인정 (추천)" (record the overlap and accept (recommended): the session stands, the load being light and
    the margin large; other option: record the session as void and run one more at the same commit on a cleared
    machine).
  - CPU samples (CPU-seconds in 5 s, highest processes) before round 1: System 0.42, AdguardSvc 0.41, claude 0.38;
    before round 2: MsMpEng 3.17, claude 1.69, chrome 1.52, AdguardSvc 1.05, System 1.03; before round 3: System 0.39,
    Taskmgr 0.33, chrome 0.31. Total seconds per round (1, 2, 3): provemap 14.19, 20.58, 13.16; CodeGraph 60.78,
    56.76, 41.02; graphify 53.97, 62.39, 43.04.
  - Medians (seconds) and ratios, with provemap's peak working set over its three runs (MiB):

  | Corpus | provemap | CodeGraph | graphify | Ratio | provemap peak |
  |---|---|---|---|---|---|
  | jotai | 1.041 | 2.114 | 3.588 | 2.0309 | 72.6 |
  | swr | 1.037 | 2.320 | 3.959 | 2.2363 | 61.7 |
  | react-window | 0.870 | 2.155 | 2.844 | 2.4780 | 60.2 |
  | headlessui | 3.860 | 5.375 | 6.652 | 1.3927 | 229.6 |
  | yaml | 0.714 | 1.610 | 2.612 | 2.2540 | 66.9 |
  | tsyringe | 0.199 | 1.355 | 1.292 | 6.4923 | 19.4 |
  | class-validator | 0.635 | 1.683 | 2.776 | 2.6518 | 51.5 |
  | vscode-languageserver-node | 2.627 | 3.528 | 6.094 | 1.3430 | 186.3 |
  | mobx | 1.133 | 19.726 | 8.468 | 7.4751 | 91.1 |
  | h3 | 1.623 | 2.824 | 5.191 | 1.7400 | 124.1 |

  - Every run (seconds, rounds 1, 2 and 3; every exit 0):

  | Corpus | provemap | CodeGraph | graphify |
  |---|---|---|---|
  | jotai | 1.041, 1.494, 0.832 | 2.017, 5.006, 2.114 | 3.523, 6.519, 3.588 |
  | swr | 1.037, 1.171, 0.891 | 2.265, 3.956, 2.320 | 3.943, 5.902, 3.959 |
  | react-window | 0.840, 1.570, 0.870 | 2.080, 4.221, 2.155 | 2.819, 4.974, 2.844 |
  | headlessui | 3.860, 6.934, 3.836 | 5.375, 8.315, 4.041 | 5.472, 12.905, 6.652 |
  | yaml | 0.709, 2.093, 0.714 | 1.610, 3.127, 1.610 | 2.550, 3.921, 2.612 |
  | tsyringe | 0.192, 0.444, 0.199 | 1.346, 2.143, 1.355 | 1.267, 2.146, 1.292 |
  | class-validator | 0.635, 0.784, 0.619 | 1.652, 2.632, 1.683 | 2.776, 3.544, 2.753 |
  | vscode-languageserver-node | 2.554, 3.359, 2.627 | 3.528, 5.217, 3.189 | 6.094, 9.832, 5.683 |
  | mobx | 1.133, 1.107, 1.148 | 36.016, 19.348, 19.726 | 17.036, 8.341, 8.468 |
  | h3 | 2.194, 1.623, 1.424 | 4.887, 2.794, 2.824 | 8.490, 4.306, 5.191 |

  - Peak working set of the process tree (MiB, highest of three runs) and storage (decimal MB, median of three; report
    only), each for provemap, CodeGraph and graphify:

  | Corpus | Peak MiB | Storage MB |
  |---|---|---|
  | jotai | 72.6, 323.8, 241.1 | 14.45, 7.99, 1.84 |
  | swr | 61.7, 408.0, 225.7 | 11.61, 7.77, 2.15 |
  | react-window | 60.2, 395.0, 328.8 | 12.70, 5.51, 1.61 |
  | headlessui | 229.6, 573.7, 625.7 | 85.55, 31.64, 5.08 |
  | yaml | 66.9, 290.5, 230.8 | 12.66, 6.06, 1.06 |
  | tsyringe | 19.4, 246.6, 119.4 | 3.03, 2.25, 0.62 |
  | class-validator | 51.5, 325.1, 143.2 | 10.06, 6.65, 1.40 |
  | vscode-languageserver-node | 186.3, 457.0, 530.9 | 51.47, 24.17, 7.36 |
  | mobx | 91.1, 1065.4, 1179.8 | 20.43, 33.70, 6.17 |
  | h3 | 124.1, 393.4, 385.2 | 25.79, 13.50, 1.76 |
- 2026-12-07 — PR #21 merged at `3535032` after the owner wrote "PR #21 (head 3907b50) 병합을 승인한다" (approve merging PR
  #21, head 3907b50); the quote is on the pull request. Its later reviews, each posted on the pull request: round 2
  (head `0f3a4b9`) 2 nits, round 3 (`afded2d`) 1, round 4 (`e87c1ea`) 1, round 5 (`3907b50`) 0 open; `ci` passed on
  `3907b50`.
- 2026-12-07 — Scope of the speed proof. Asked whether the speed comparison proved provemap faster in every supported
  language, the agent reported that it covers TypeScript only, D-027's scope: Rust, which provemap supports and both
  tools process, had never been timed, and T-SQL (P5) and Markdown (P7) are not built. It recommended a Rust comparison
  as a new step, starting with a plan revision that extends D-027, before O-9. The owner wrote: "추천대로 진행한다. 결국은
  provemap의 모든 지원 언어를 비교 검증을 할것이고,codegraph, graphify 보다 빠르다는것이 증명되어야 한다. 또한 실시간으로 수정 및 삭제, 추가 되는 것도 감지를 해서 반영되어야 한다.
  codegraph와 graphify에서 실시간 성이 있는것이 있는지 확인한다. 사용자 결정이 필요한 부분이 있으면 UI 선택형으로 제안하라." (proceed as recommended; in the end
  every supported language of provemap is compared and verified, and provemap must be proven faster than CodeGraph and
  graphify; additions, modifications and deletions must also be detected and reflected in real time; check whether
  CodeGraph and graphify have real-time features; propose what needs the owner's decision as selections).
  - Real-time features, found by reading the installed packages of P4s (not by running them) and checked against their
    public pages:
    - CodeGraph 1.6.5: its MCP server (`serve --mcp`) watches the project with a recursive `fs.watch` by default
      (`--no-watch` turns it off) and syncs its index after 300 ms without events while at most 2 files are pending,
      otherwise after its debounce, 2,000 ms by default; `CODEGRAPH_WATCH_DEBOUNCE_MS` accepts 100 to 60,000 and also
      lowers the 300 ms to at most its value (`sync/watcher.js`, `mcp/engine.js`). It can install git hooks
      (`sync/git-hooks.js`), which D-028 condition 6 rules out. Its extractors include Rust and TypeScript and no SQL or
      Markdown (`extraction/languages`).
    - graphify 0.9.123: `graphify watch` (watchdog, from its `watch` extra, which P4s did not install) rebuilds its code
      graph, all code files, with no LLM once 3 s pass without events, checked every 0.5 s (`watch.py`;
      `python -m graphify.watch --debounce` sets the wait, the `graphify watch` command does not); a document change
      also sets a flag asking for an LLM update, and for a graph not built with `--code-only` its rebuild (`update`, the
      watcher) scans Markdown headings without an LLM (`watch.py`), while `extract` without `--code-only` sends
      documents to an LLM, which condition 6 rules out. Its git hooks (`hook install`) are ruled out by condition 6. It
      lists `.rs`, `.ts` and `.sql` as code (`.sql` needs `tree-sitter-sql`, its `sql` extra, not installed) and `.md`
      as a document.
    - provemap: the engine's watcher (architecture §4: `notify`, commit after 300 ms without events and at most 1,000 ms
      after the first, a sweep every 10 s) handles additions, modifications, deletions and renames (P2); A3 bounds
      save-to-answer latency; its MCP server comes at P8.
  - Decisions (AskUserQuestion selections; the chosen option texts verbatim, with translations). A first round asked
    four questions; in it the agent gave CodeGraph's wait as 2 s. Reading on, it found the 300 ms path for at most 2
    pending files, told the owner, and asked the two questions that depend on it again with the correction; the owner
    chose the same options.
    - Languages a tool does not process: "지원 도구와만 비교 (추천)" — "언어마다 그 언어를 로컬 모드로 처리하는 도구와만 비교합니다. 처리하는 도구가 없으면 관문 없이 "비교
      대상 없음"과 근거를 기록합니다. 판정은 P5(T-SQL)·P7(Markdown)에서 그때 설치본으로 합니다." (compare each language only with the tools that
      process it in their local mode; when none does, record "no comparison target" with the evidence, with no gate;
      decided at P5 and P7 with the installations of that time).
    - Freshness gate, as asked again: "관문 유지 (추천)" — "한 파일 추가·수정·삭제·이름변경 저장과 A3의 다섯 파일 동시 수정을 각 코퍼스에서 반복해 중앙값을 비교합니다(≥
      1.10). 지면 설계를 고칩니다(예: provemap 대기 단축, architecture §10 변경). A3 절대 기준도 유지합니다." (keep the gate: single-file add,
      modify, delete and rename saves and A3's five-file edit, repeated on each corpus, medians compared, at least 1.10;
      a loss means revising the design, for example a shorter provemap wait; A3's absolute limits stay). The first
      round's choice was "관문으로 비교 (추천)" (compare as a gate). The option named architecture §10; the wait is in §4.
    - Competitor settings, as asked again: "기본값 관문+최소값 참고 (추천)" — "사용자가 실제로 쓰는 기본값으로 판정하고, 최소 설정 결과는 기록만 합니다. 최소 설정에서 지면
      기록에 남고 설계 재검토 근거가 됩니다." (decide with the defaults users run, and only record the results with the smallest
      settings; a loss there stays on record as a reason to review the design).
    - Timing: "지금 예비+P9 정식 (추천)" — "Rust 속도 비교 다음에 엔진 직접 측정으로 예비 비교(참고 기록)를 해서 설계 위험을 일찍 찾습니다. MCP가 생기면 P9 지연 하네스로 정식
      판정합니다." (after the Rust speed comparison, a preliminary comparison measured on the engine directly, for reference,
      to find design risks early; the verdict with P9's latency harness once the MCP server exists).
  - plan.md revision 10 (step P4r; the speed comparison for every supported language; the freshness comparison; P5, P7
    and P9 name their comparisons) and D-029 record these decisions.
- 2026-12-07 — PR #22 review 1 (head `814d093`, posted on the pull request): 11 open, all resolved in the next commit:
  the language rule narrower than the owner's choice, leaving graphify's local Markdown scan out (1, blocking); the
  smallest-wait loss as a reason to review the design (2); tool versions at P5, P7 and P9 installed then (3); the
  Verdict rule for one compared tool (4); exactly 10 and 20 cycles (5); failed changes, watcher exits, void sessions and
  the wrapper's limit (6); warm-up, t0 as in A3, polls, exact names and the temporary file's extension (7); the
  preliminary's read of provemap's store stated as a bias (8); the harness as a `provemap-eval` command and the inputs
  under condition 6 (9); graphify's watcher rebuilding its whole code graph (10); the preliminary TypeScript figures
  before P4d (11).
- 2026-12-07 — PR #22 review 2 (head `5046ec7`, posted on the pull request): round 1's 11 resolved; 11 new, resolved in
  the next commit after the owner's two decisions below: graphify's watcher does not rebuild for a Markdown add or
  change (1, blocking); after a failed change, the cycle goes on at the next kind (2); a rename-save over a `.pmtmp`
  file may be dropped by graphify's extension filter (3); `python -I` and a working directory outside the copy (4);
  exact matches per tool (5); five-file polls sent together (6); the harness starts every process (7); the same
  `GRAPHIFY_OUT` for `extract` and the watcher (8); the readings of D-028 conditions 5 and 6 as the owner's (9); the
  Next action row (10); a wrap (11).
  - Decisions (AskUserQuestion selections; the chosen option texts verbatim, with translations):
    - A compared tool whose local watcher does not reflect a language or kind of change (graphify's watcher for a
      Markdown add or change; possibly its rename-save, settled only by a run): "그 항목만 비교 제외 (추천)" — "속도 비교에서 고르신 원칙과
      같습니다. 반영하는 도구와만 비교하고, 제외 사실과 근거(코드 위치, 합성 트리 사전 시험 결과)를 기록합니다. 제외는 세션 전에 정하고, 세션 중 실패는 지금처럼 실패로 셉니다. 남는 도구가 없으면 그
      항목은 A3만 적용합니다." (exclude only that item: the principle chosen for speed; compare only with the tools that reflect
      it, recording the exclusion and its evidence, code locations and a probe run on a synthetic tree; exclusions are
      settled before the session, and failures during a session still count as failures; when no tool remains, only A3
      applies to that item).
    - Readings of D-028 conditions 5 and 6 (setting `CODEGRAPH_WATCH_DEBOUNCE_MS=100` for the report-only run; a corpus
      copy with files the harness generates added and removed, the corpus's own files untouched): "개정 10 승인으로 허용 (추천)" —
      "plan.md에 두 해석을 적고, 이 PR의 병합 승인이 그 해석의 승인이라고 기록합니다. development.md는 그대로 둡니다." (allowed by the approval of revision
      10: plan.md states both readings, and this pull request's merge approval approves them; `docs/development.md`
      stays as it is).
- 2026-12-07 — PR #22 review 3 (head `99a2868`, posted on the pull request): round 2's 11 and the owner's two decisions
  resolved; 3 new, resolved in the next commit: how a cycle treats a kind a tool is excluded from (1); exclusions
  settled before each session, for the installation it uses, as the owner's "세션 전에" says (2); every exclusion confirmed
  by a probe run as well as the code, as the owner's option names both as evidence (3).
- 2026-12-07 — PR #22 review 4 (head `b584247`, posted on the pull request): round 3's 3 resolved, the first in part; 1
  new, resolved in the next commit: an excluded change no longer excludes the next kind; its file is set up untimed and
  reflected, as after a failed change, and a later kind is excluded only when no reflected kind can produce its starting
  state, with that reason recorded (1).
- 2026-12-07 — PR #22 merged at `6f9d86d` after the owner wrote "PR #22 (head 0e5cd4d) 병합을 승인한다" (approve merging PR
  #22, head 0e5cd4d); the quote is on the pull request. Review 5 (head `0e5cd4d`) left 0 open findings; `ci` passed on
  that head. plan.md revision 10 and D-029 are approved, with the two readings of D-028 conditions 5 and 6 that plan.md
  states.
- 2026-12-07 — Debounce and user settings. The owner asked for a check before the Rust session, an analysis of whether
  the freshness comparison needs a design change, and a proposal for a settings file: "또한 한 파일 저장에서 CodeGraph와 대기가 같아,
  provemap이 실시간 관문에서 질 수 있습니다. 지면 대기 시간 단축 같은 설계 변경이 필요한 위험이 있는데 사전에 분석후 설계 변경이 필요한 부분이 있다면 알려줘. 나는
  [%USERPROFILE%\.provemap] 같은 폴더를 만들고 settings.json으로 설정값들을 관리할 수 있게 할것이다. 그래서 디폴트 값을 제외하고 하드코딩된 상수값을 전부 없앨것이다. 어떻게 하면
  좋을지 웹검색과 브레인스토밍후 UI 선택형으로 제안하라." (with one file saved, CodeGraph waits as long as provemap, so provemap may lose the
  freshness gate; analyse beforehand whether a design change such as a shorter wait is needed; the owner will keep
  settings in a `settings.json` in a folder such as `%USERPROFILE%\.provemap` and remove every hard-coded constant
  except the defaults; propose how, after a web search and brainstorming, as selections). The path is written with
  `%USERPROFILE%` here; the rest of the message, on the session's timing, and a trailing keyword are left out.
  - Analysis: for one or two pending files CodeGraph 1.6.5 syncs 300 ms after the last event (`sync/watcher.js`), as
    provemap commits (architecture §4); after the wait provemap spent about 25 ms on the P2b toy graph (save-to-commit
    p50 324.2 ms, which leaves out the time to answer a query) and 10–40 ms on rust-crawdad commits (the P3d table,
    measured by a subagent on the working tree of `937036c`; its rerun on a loaded machine gave 71/77 ms and 20/25 ms
    medians), and CodeGraph's work after the wait is unmeasured. With provemap at about 330 ms to commit, a ratio of
    1.10 needs CodeGraph's sync and answer to take at least about 63 ms after its wait (about 57 ms from the p50 of
    324.2 ms), before provemap's own answer time is added. A five-file edit waits 2,000 ms in CodeGraph, so provemap
    leads there. With CodeGraph's smallest wait (100 ms) provemap's 300 ms loses; that run is report only.
  - Constants: the question put to the owner said the engine has 115 constants; that count cannot be reproduced. The two
    product crates have 123 `const` items (100 distinct names), and many tuning values are literal defaults rather than
    named constants (the debounce and sweep in `watch.rs`, the read batch and worker threads in `index.rs`, the page
    cache in `store.rs`), while page sizes and token budgets exist only in architecture §10 so far. The kinds named to
    the owner stand: tuning values (the debounce, the 10 s sweep, the 64 MiB read batch, worker threads, the page cache,
    waits and retries), limits that change graph content (the 4 MiB file size, depth 128, resolution work 4,096,
    candidate counts, the package scan limits), answer limits (page sizes, token budgets, `wait_ms`), and definitional
    constants (the schema version, symbol kind names, Rust's prelude list, Windows attribute bits, the SQL schema). Web
    sources: Windows guidance puts per-user configuration under `%APPDATA%` while many developer tools use a dot folder
    in the profile; strict unknown-key checking with the key and line in the error is common in Rust configuration
    crates; `jsonc-parser` is the usual serde-capable reader of JSON with comments.
  - Decisions (AskUserQuestion selections; the chosen option texts verbatim, with translations):
    - Debounce: "단계형 대기로 지금 변경 (추천)" — "대기 중인 파일이 적으면(예: 8개 이하) 50 ms, 많으면 지금처럼 300 ms를 기다리고, 상한 1,000 ms는 유지합니다. 구조적으로
      약 250 ms 여유가 생깁니다. 값은 저장 패턴 시험(제자리 저장·이름변경 저장)으로 확정합니다. architecture §4 변경이므로 PR에 소유자 병합 승인이 필요하고, 예비 측정 전에 합니다."
      (change to a tiered wait now: with few pending files (for example at most 8) 50 ms, with more 300 ms as now, the
      1,000 ms cap kept; about 250 ms of structural margin; the values fixed by a save-pattern test (in-place and rename
      saves); an architecture §4 change, so its pull request needs the owner's merge approval, made before the
      preliminary measurement).
    - Scope of the settings: "①②③ 설정화, ④는 코드 (추천)" — "정의 상수는 바꾸면 호환성·정확성이 깨지므로 설정이 아닙니다. ②를 바꾸면 그래프 내용이 달라지므로, 그 값을 DB에
      기록하고 바뀌면 전체 재구축합니다(증분=전체 유지). 관문과 측정은 항상 기본값으로 합니다." (tuning values, graph-content limits and answer limits become
      settings, definitional constants stay in code, since changing them breaks compatibility and correctness; a
      graph-content limit is recorded in the store and a change rebuilds the graph in full, so incremental still equals
      full; gates and measurements always use the defaults).
    - Format and validation: "엄격 JSON, 오류면 시작 거부 (추천)" — "새 의존성이 없습니다. 모르는 키나 범위 밖 값은 키 이름과 허용 범위를 담은 오류로 시작을 거부합니다(오타가
      조용히 무시되지 않음). schemars로 JSON Schema를 만들어 "$schema"로 편집기 자동완성을 지원합니다(schemars는 이미 작업공간 의존성)." (strict JSON and
      refusing to start on an error: no new dependency; an unknown key or an out-of-range value refuses to start with an
      error giving the key and the allowed range, so a typo is not silently ignored; a JSON Schema made with schemars,
      already a workspace dependency, gives editors completion through "$schema").
    - Where and when: "전역만, 시작할 때 읽기 (추천)" — "사용자 폴더의 파일 하나만 읽고, 바꾸면 재시작해야 반영됩니다. 저장소 안의 설정 파일은 읽지 않으므로, 남의 저장소가 한도를 바꾸는
      위험이 없습니다." (the user's file only, read at startup: only the one file in the user's folder is read and a change
      needs a restart; no settings file inside a repository is read, so another person's repository cannot change the
      limits).
    - Timing: "P4r 뒤, O-8과 함께 (추천)" — "Rust 속도 세션과 실시간 예비 비교를 먼저 끝내고, 설정 작업을 O-8과 한 묶음으로 설계합니다. intent·spec·plan과
      architecture 변경이므로 승인 절차를 거칩니다." (after P4r, together with O-8: the Rust speed session and the preliminary
      freshness comparison first, then the settings work designed together with O-8, through the approval steps of
      intent, spec, plan and architecture changes).
  - Question texts that O-10 relies on (verbatim, with translations; the first question's content is summarised, and
    corrected, in the analysis above):
    - "설정을 어디서 읽고 언제 반영할까요? 위치는 말씀하신 %USERPROFILE%\.provemap\settings.json으로 하고, 테스트와 격리 실행을 위해 PROVEMAP_HOME 환경 변수로 폴더를
      바꿀 수 있게 합니다. 엔진 라이브러리는 파일을 읽지 않고 설정값만 받으므로, 테스트는 사용자 설정에 영향받지 않습니다." (where to read the settings and when to apply
      them: the location is the owner's `%USERPROFILE%\.provemap\settings.json`, with the folder replaceable through the
      `PROVEMAP_HOME` environment variable for tests and isolated runs; the engine library does not read the file and
      only takes values, so tests are not affected by the user's settings).
    - "설정 파일 작업은 언제 할까요? ② 한도를 DB와 엔진 식별자에 기록하는 일은 O-8(엔진 식별자에 추출기·해석기 버전 넣기)과 같은 곳을 바꿉니다." (when to do the settings
      work: recording graph-content limits in the database and the engine identity changes the same places as O-8 (the
      extractor and resolver versions in the engine identity)).
  - O-10, O-11, D-030 and D-031 record these decisions.
- 2026-12-07 — PR #23 review 1 (head `12044b4`, posted on the pull request): 7 open, resolved in the next commit: the
  count of 115 constants not reproducible, corrected above (1); the question texts behind `PROVEMAP_HOME`, the library
  not reading the file and the engine identity quoted (2); O-11 placed outside P4r's speed work, with the head P4r's
  verdict binds (3); the watcher change and its §4 update in one pull request (4); the sources and limits of the
  analysis figures (5); a missing phrase in a translation, four selections behind D-030, the left-out keyword marked
  (6); the Current step row (7).
- 2026-12-07 — PR #23 review 2 (head `849ef3a`, posted on the pull request): round 1's findings resolved but the third;
  2 open, resolved in the next commit: O-11 now comes before P4r, so P4r's sessions run with it and its criteria apply
  unchanged, and its pull request runs P4s's graph-equality checks against the commit it starts from (1); the first
  question's content described as summarised and corrected, not quoted (2).
- 2026-12-07 — O-11, tiered debounce (`poc/o11-tiered-debounce`, D-031). `Timing` gains `quick` (50 ms) and `few` (8):
  pending work of at most 8 paths and no sweep, `node_modules` change or `HEAD` change is committed 50 ms after its last
  event; other work 300 ms after it; all at most 1,000 ms after the first event (architecture §4). The unit test
  `debounce_waits_for_quiet_and_caps_the_delay` covers both waits, 8 paths on the quick wait and a ninth on the full
  one, the cap, and the full wait with a sweep, packages or `HEAD` pending. Save-pattern test (new, ignored, run in
  release with `cargo test --release --locked -p provemap-engine --test watch -- --ignored save_patterns --nocapture` on
  the code of this entry's commit; 50 saves per pattern on a 207-file toy tree, the watcher at the default timing, a
  second watcher on the same root timing the events of each save; its output, in milliseconds, rounded):

  | Pattern | Save-to-commit p50 / p95 / max (ms) | Largest gap in a save p50 / max (ms) | Start to last event, max (ms) | Events per save | Versions per save |
  |---|---|---|---|---|---|
  | in-place | 62.0 / 68.9 / 69.3 | 0.03 / 0.14 | 0.38 | 2 | 1 |
  | 0.8 MB in 64 KiB writes (80,000 lines) | 3,637.6 / 7,572.2 / 8,542.9 | 0.62 / 3.87 | 12.05 | 2 | 1 |
  | rename-save (`.pmtmp`) | 65.1 / 69.8 / 70.8 | 0.11 / 0.55 | 1.20 | 7–8 | 1 |
  | delete, then rename | 64.6 / 70.2 / 71.8 | 0.12 / 0.32 | 1.69 | 7–8 | 1 |
  | backup rename | 65.3 / 69.4 / 70.1 | 0.32 / 0.73 | 1.42 | 7–9 | 1 |
  | five files | 65.1 / 71.4 / 74.3 | 0.17 / 0.33 | 1.71 | 10 | 1 |

  Every save was committed as one graph version, no save had events 50 ms apart (the test fails if one does), no
  overflow, and the end equals a full build. The 0.8 MB pattern's save-to-commit time is the indexing of its 80,000-line
  file, not the wait, and varied between runs (an earlier run of the same pattern: p50 2.37 s). The largest gap,
  3.87 ms, is about a thirteenth of the quick wait, so 50 ms is kept; 8 is kept as the owner's example, above the
  five-file change of the freshness comparison, so that bursts such as a checkout keep the 300 ms wait. The test times
  only what the file system and watcher add between a program's writes, not an editor's own pauses, and the second
  watcher's timing, not the provemap watcher's. P2's latency spike (5,000 files, 200 saves each) at the default timing,
  on the code of `9ec2180`, which differs from this entry's only in the tests' text: in-place p50 70.3 ms, p95 78.0 ms,
  max 167.4 ms; rename p50 73.4 ms, p95 84.4 ms, max 96.4 ms (P2b: p50 324.2 ms). Both ran while other work used the
  machine (not a session).

  Graph equality (plan.md), at `9ec2180` against `ffeebc4`, the commit this pull request starts from, each built in
  release (the base from a `git archive`) with a throwaway `zz_eq` as in P4s: on all 22 development corpora the dump,
  `meta` (without `db_epoch`, `commit_time_ms` and `components`), `names` and schema are byte-identical
  (88 comparisons), and each dump's BLAKE3 is the one in P4s's first pull request's table. At `9ec2180` (`src/watch.rs`
  as here): `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo test --workspace --locked` pass; `cargo deny check licenses sources bans` passes; `Cargo.lock` is unchanged. In
  release: `differential-rust rust-crawdad --seeds 50`, 566 operations, every dump equal to a full build;
  `--mutation --seeds 100`, each of rules 1–6 turned off makes a seed fail; `a1-typescript` on the 10 development
  corpora: whole 183,842 resolved, precision 1.0000, recall 0.7907, coverage 0.8925, imports 8,624 with recall 0.9788,
  every gate holds; `a1-rust` on the 12: whole 22,214 resolved, precision 1.0000, recall 0.8427, every gate holds. At
  this entry's commit, the watch tests pass (8, and 2 ignored). Windows 11 Pro 10.0.26200.8873, toolchain 1.100.1.
- 2026-12-07 — PR #24 review 1 (head `9ec2180`, posted on the pull request): 4 open, resolved in the next commit: the
  unit test now checks 8 paths on the quick wait (1); a stale comment (2); the large pattern is 0.8 MB, not 1.6 MB, in
  the test and here (3); the save-pattern output is now given in full in the table above, from a new run with the
  corrected label (4).
- 2026-12-07 — PR #24 review 2 (head `92de5c8`, posted on the pull request): round 1's findings resolved; 2 open,
  resolved in the next commit: the graph equality is bound to the commit it ran on, `9ec2180` (1); `src/watch.rs` named
  in place of `watch.rs` (2).
- 2026-12-08 — P4r Rust speed comparison session (plan.md revision 10, "Speed comparison (P4s, D-027; every supported
  language, D-029)") at `607ee58`, the head of `main` when the step started (it includes O-11, PR #24): **passed**. On
  each of the 12 Rust development corpora the faster of CodeGraph and graphify took at least 1.10 times provemap's
  median: the lowest ratio is 1.7885 (oxidedb), then 4.7028 (elfcat). All 108 runs exited 0, none was killed and none
  wrote into its copy, so every median is over three runs. Medians and ratios are computed from the unrounded times; the
  tables round them. P4r has changed no code so far, and this pull request changes none, so the Record's graph-equality
  items (dump digests, the `meta`, `names` and schema checks, A1 and the tests) do not apply to it. Whether the
  `provemap-eval` harness of P4r's preliminary freshness comparison, a code change within the step though not to
  indexing or storage, owes P4r's TypeScript session and graph-equality checks is left to that pull request, as a
  question for the owner.
  - Request (D-028 condition 1): plan.md revision 10, step P4r, which names CodeGraph 1.6.5 and graphify 0.9.123; the
    owner in the session, 2026-12-08: "다른 에이전트 멈췄다. 정식 세션 시작해" (the other agents are stopped; start the formal session),
    after choosing, on 2026-12-07 (AskUserQuestion, the question saying that a session is recorded once and not repeated
    to change its verdict): "지금 준비+예비 측정, 정식은 나중에 (추천)" (prepare now and run a preliminary measurement that is not a
    session and gives no verdict, the formal session later (recommended); other options: prepare only and measure when
    idle; revise plan.md to allow a session beside other work).
  - Platform: unchanged from the P4s sessions: Windows 11 Pro 25H2, build 26200.8873, x64; Intel Core Ultra 9 285H, 16
    cores, 16 logical processors, 32 GB; Node 26.13.1, Python 3.14.8, rustc 1.100.1.
  - Tools, installations and resolved packages: those of the session at `4b65929` (Log), reused unchanged as plan.md's
    "Tools" says: CodeGraph 1.6.5 and graphify 0.9.123. provemap: `607ee58` from `git archive`, outside the repository,
    with the throwaway `zz_index` below (the P4s one with the Rust extractor), built with
    `cargo build --release --locked -p provemap-engine --example zz_index` (`CC` and `CXX` unset) for the preliminary
    run below, and that executable (SHA-256 `70b753825547bec5a9e6b6a97c33583dea9f3d82e779647b8f5c970651276cbb`) copied
    unchanged into the session's own `git archive` of `607ee58`.
  - Static review (condition 3): the review recorded in the entry of the session at `4b65929`, of these installed files
    and of the two commands used, precedes this session; it was not repeated for Rust inputs before the session. After
    it, a read-only look at the Rust-specific code of both tools found that CodeGraph's `cargo-workspace.js` reads
    `Cargo.toml` files as data and `tauri-synthesizer.js` only checks that one exists, and graphify's
    `cargo_introspect.py` (which `extract` uses to read a crate's package name) reads them as data; none starts a
    process itself, and the one path of `cargo_introspect.py` that imports `graphify.detect`, whose `git` commands the
    review at `4b65929` covers, runs only with `--cargo`, which was not used; these paths were not reviewed in full, and
    this look came after the session, so condition 3 is not met for them.
  - Wrapper, driver, environment and command lines (conditions 5 and 6): the wrapper and the snapshot and CPU scripts
    are identical, apart from line endings, to the source text recorded in the entry of the session at `4b65929`; the
    driver differs from it only in its first comment line and in taking each corpus's tree from a JSON map in the
    environment variable `TREES` (corpus to directory), because rust-crawdad's fetched corpus directory holds two commit
    directories; each tree is the commit `eval/corpora.toml` lists. The environment, switches and every command line are
    those recorded there, with `zz_index.exe <copy> <out>` for provemap; inputs were copies of the 12 corpora, one new
    copy per run, deleted after it; no held-out corpus was read. Both changed programs are below.
  - Wrapper self-checks before the session (not measurements): `PING.EXE -n 4` 3.03 s; `cmd.exe` starting `PING.EXE` and
    exiting, main process 0.03 s, tree 3.15 s; a 2 s limit, killed at 2.18 s.
  - Before and after (condition 7): the same snapshots, taken before the tools' first run (a smoke run of each tool on
    crawdad, not part of the session; all three exited 0) and after the session: nothing new remained. The other
    differences were this agent's shells, which started or exited outside the runs, an `svchost.exe` that exited, and
    two state files of Codex in its own directory (a log WAL and a model cache), which Codex, open on the machine, wrote
    itself during the session; no agent started work in it. No process of the runs remained. `git status --short` of the
    repository was empty after the session. The run homes and outputs are kept outside the repository. As the owner
    decided for the P4s sessions (Log), the installations lack a snapshot from before they were made, so condition 7 is
    not met for them; the snapshots above cover this session only.
  - Other work on the machine: the owner stopped the other agents' work before the session; their processes stayed open,
    idle. CPU samples (CPU-seconds in 5 s, highest processes) before round 1: System 0.53, AdguardSvc 0.44, claude 0.30;
    before round 2: AdguardSvc 0.36, System 0.30, dwm 0.12; before round 3: AdguardSvc 0.77, System 0.69, claude 0.27.
    Session on 2026-12-07 from 21:56 to 22:00 UTC under `jobrun --timeout 7200`; the tools ran in the round orders of
    P4s (provemap, CodeGraph, graphify; then CodeGraph, graphify, provemap; then graphify, provemap, CodeGraph). Total
    seconds per round (1, 2, 3): provemap 2.99, 3.04, 3.50; CodeGraph 17.51, 17.79, 17.60; graphify 14.92, 15.50, 13.85.
  - Medians (seconds) and ratios (the faster other tool's median over provemap's), with provemap's peak working set over
    its three runs (MiB):

  | Corpus | provemap | CodeGraph | graphify | Ratio | provemap peak |
  |---|---|---|---|---|---|
  | b-trees | 0.096 | 1.067 | 0.807 | 8.4494 (graphify) | 11.6 |
  | crawdad | 0.116 | 1.346 | 1.053 | 9.0983 (graphify) | 12.2 |
  | elfcat | 0.234 | 1.548 | 1.099 | 4.7028 (graphify) | 10.7 |
  | generational-lru | 0.079 | 1.277 | 0.849 | 10.7736 (graphify) | 10.7 |
  | itree | 0.230 | 1.530 | 1.154 | 5.0139 (graphify) | 7.0 |
  | num-bigint-simple | 0.094 | 1.295 | 0.827 | 8.8166 (graphify) | 11.5 |
  | oxidedb | 1.499 | 2.732 | 2.680 | 1.7885 (graphify) | 52.9 |
  | reregex | 0.082 | 1.248 | 0.848 | 10.3502 (graphify) | 11.4 |
  | rua | 0.119 | 1.309 | 1.117 | 9.4215 (graphify) | 9.3 |
  | rust-algorithms | 0.267 | 1.553 | 2.232 | 5.8093 (CodeGraph) | 9.9 |
  | rust-ct-codecs | 0.098 | 1.328 | 0.911 | 9.3098 (graphify) | 11.9 |
  | signals2 | 0.122 | 1.387 | 0.965 | 7.8862 (graphify) | 9.9 |

  - Every run (seconds, rounds 1, 2 and 3; every exit 0):

  | Corpus | provemap | CodeGraph | graphify |
  |---|---|---|---|
  | b-trees | 0.096, 0.113, 0.094 | 1.067, 1.048, 1.407 | 1.076, 0.807, 0.737 |
  | crawdad | 0.116, 0.115, 0.117 | 1.315, 1.346, 1.360 | 1.053, 1.119, 1.029 |
  | elfcat | 0.234, 0.226, 0.237 | 1.536, 1.584, 1.548 | 1.099, 1.280, 1.052 |
  | generational-lru | 0.079, 0.076, 0.084 | 1.253, 1.277, 1.296 | 0.849, 0.832, 0.858 |
  | itree | 0.230, 0.223, 0.258 | 1.493, 1.530, 1.635 | 1.154, 1.219, 1.100 |
  | num-bigint-simple | 0.094, 0.097, 0.092 | 1.295, 1.343, 1.279 | 0.827, 0.912, 0.785 |
  | oxidedb | 1.450, 1.499, 1.779 | 2.710, 2.732, 2.737 | 2.680, 2.810, 2.626 |
  | reregex | 0.081, 0.084, 0.082 | 1.248, 1.326, 1.167 | 0.848, 1.116, 0.843 |
  | rua | 0.122, 0.119, 0.112 | 1.309, 1.309, 1.305 | 1.117, 1.188, 1.020 |
  | rust-algorithms | 0.267, 0.263, 0.437 | 1.565, 1.553, 1.424 | 2.232, 2.314, 2.070 |
  | rust-ct-codecs | 0.098, 0.101, 0.093 | 1.333, 1.328, 1.199 | 0.911, 0.942, 0.790 |
  | signals2 | 0.122, 0.124, 0.115 | 1.387, 1.410, 1.239 | 1.069, 0.965, 0.941 |

  - Peak working set of the process tree (MiB, highest of three runs) and storage (decimal MB, median of three; report
    only), each for provemap, CodeGraph and graphify:

  | Corpus | Peak MiB | Storage MB |
  |---|---|---|
  | b-trees | 11.6, 176.9, 106.7 | 0.95, 0.63, 0.30 |
  | crawdad | 12.2, 177.1, 106.6 | 1.13, 0.77, 0.31 |
  | elfcat | 10.7, 221.8, 110.6 | 1.72, 1.13, 0.61 |
  | generational-lru | 10.7, 175.0, 108.3 | 0.71, 0.56, 0.21 |
  | itree | 7.0, 210.6, 107.2 | 2.15, 1.11, 0.60 |
  | num-bigint-simple | 11.5, 175.3, 105.6 | 0.75, 0.58, 0.17 |
  | oxidedb | 52.9, 311.0, 116.5 | 12.16, 7.72, 3.72 |
  | reregex | 11.4, 176.0, 104.9 | 0.73, 0.53, 0.13 |
  | rua | 9.3, 172.3, 106.8 | 1.07, 0.87, 0.31 |
  | rust-algorithms | 9.9, 207.9, 107.9 | 2.98, 1.34, 0.65 |
  | rust-ct-codecs | 11.9, 175.7, 106.1 | 0.80, 0.63, 0.20 |
  | signals2 | 9.9, 172.6, 106.4 | 1.21, 0.71, 0.30 |

  - Observed, not part of the verdict: CodeGraph started one child process in every run and graphify four; none outlived
    its main process.
  - Preliminary run, not a session (2026-12-07, 09:02–09:06 UTC, the same programs and build, three rounds, while other
    agents' work, among it a cargo build of another project, ran on the machine; report only, chosen by the owner
    above): all 108 runs exited 0; lowest ratio 1.51 (oxidedb), medians (seconds):

  | Corpus | provemap | CodeGraph | graphify | Ratio |
  |---|---|---|---|---|
  | b-trees | 0.121 | 1.195 | 0.881 | 7.26 (graphify) |
  | crawdad | 0.098 | 1.079 | 0.911 | 9.33 (graphify) |
  | elfcat | 0.205 | 1.134 | 0.862 | 4.21 (graphify) |
  | generational-lru | 0.077 | 1.015 | 0.697 | 9.08 (graphify) |
  | itree | 0.193 | 1.263 | 0.989 | 5.12 (graphify) |
  | num-bigint-simple | 0.081 | 1.075 | 0.678 | 8.39 (graphify) |
  | oxidedb | 1.214 | 1.833 | 2.155 | 1.51 (CodeGraph) |
  | reregex | 0.070 | 1.024 | 0.695 | 9.95 (graphify) |
  | rua | 0.102 | 1.032 | 0.901 | 8.85 (graphify) |
  | rust-algorithms | 0.210 | 1.155 | 1.767 | 5.49 (CodeGraph) |
  | rust-ct-codecs | 0.081 | 1.014 | 0.705 | 8.72 (graphify) |
  | signals2 | 0.101 | 1.049 | 0.889 | 8.81 (graphify) |

  - The session's two changed programs, throwaway and not committed, as run:

  <details><summary>zz_index.rs and drive.mjs</summary>

  `zz_index.rs`, in `crates/provemap-engine/examples/` of the archive:

  ```rust
  use std::path::PathBuf;
  use provemap_engine::confine::Root;
  use provemap_engine::index::Indexer;
  use provemap_engine::store::Writer;
  use provemap_engine::rust::Rust;

  // usage: zz_index <tree> <datadir>: one full sweep into a fresh data directory, then closes the store (WAL checkpointed)
  fn main() {
      let a: Vec<String> = std::env::args().collect();
      let (tree, data) = (PathBuf::from(&a[1]), PathBuf::from(&a[2]));
      let writer = Writer::open(&data).unwrap().unwrap();
      let mut ix = Indexer::new(Root::new(&tree).unwrap(), writer, Rust);
      let r = ix.sweep().unwrap();
      drop(ix);
      println!("{r:?}");
  }
  ```

  `drive.mjs`, the driver:

  ```js
  // P4r preliminary (not a session) Rust speed driver, adapted from the P4s driver: trees come from TREES (JSON id -> dir). Each round runs every tool once on every
  // corpus through the wrapper, each run on a fresh copy of the corpus with fresh output and home directories; the tool
  // order rotates from round to round. Usage: node drive.mjs <session-dir> <corpora-dir> <runs-subdir> <rounds> <ids...>
  import fs from 'node:fs';
  import path from 'node:path';
  import { spawnSync } from 'node:child_process';

  const [S, CORPORA, SUB, ROUNDS, ...IDS] = process.argv.slice(2);
  const RES = path.dirname(S);
  const CG = path.join(RES, 'codegraph-run/install/node_modules/@colbymchenry/codegraph-win32-x64');
  const PATHV = 'C:\\Windows\\System32;C:\\Windows;C:\\Program Files\\nodejs';
  const TOOLS = ['provemap', 'codegraph', 'graphify'];
  const spec = {
    provemap: (tree, out) => ({ exe: path.join(S, 'pm-src/target/release/examples/zz_index.exe'), args: [tree, out], env: { PATH: PATHV } }),
    // the command line of the package's own bin/codegraph.cmd
    codegraph: (tree) => ({
      exe: path.join(CG, 'node.exe'),
      args: ['--liftoff-only', '--disable-warning=ExperimentalWarning', '--max-semi-space-size=16',
        path.join(CG, 'lib/dist/bin/codegraph.js'), 'init', '-y', tree],
      env: { PATH: PATHV, CODEGRAPH_TELEMETRY: '0', CODEGRAPH_NO_UPDATE_CHECK: '1', CODEGRAPH_NO_DAEMON: '1', CODEGRAPH_NO_DOWNLOAD: '1' },
    }),
    graphify: (tree, out) => ({ exe: path.join(RES, 'graphify-run/venv/Scripts/graphify.exe'), args: ['extract', tree, '--code-only'], env: { PATH: PATHV, GRAPHIFY_OUT: out } }),
  };
  const du = (p) => {
    if (!fs.existsSync(p)) return null;
    const st = fs.statSync(p);
    if (!st.isDirectory()) return st.size;
    return fs.readdirSync(p).reduce((n, e) => n + (du(path.join(p, e)) ?? 0), 0);
  };
  const src = JSON.parse(process.env.TREES);
  const log = path.join(S, SUB + '.jsonl');
  const cpuTop = (n) => {
    const r = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', path.join(RES, 'cpu-top.ps1')], { encoding: 'utf8' });
    fs.writeFileSync(path.join(S, SUB + '-cpu-' + n + '.txt'), r.stdout + r.stderr);
  };
  for (let round = 1; round <= Number(ROUNDS); round++) {
    cpuTop('before-r' + round);
    const order = TOOLS.slice(round - 1).concat(TOOLS.slice(0, round - 1));
    for (const id of IDS) {
      for (const tool of order) {
        const base = path.join(S, SUB, 'r' + round, id, tool);
        const tree = path.join(base, 'tree'), home = path.join(base, 'home'), out = path.join(base, 'out');
        fs.mkdirSync(home, { recursive: true });
        fs.cpSync(src[id], tree, { recursive: true });
        const before = new Set(fs.readdirSync(tree));
        const t = spec[tool](tree, out);
        const specFile = path.join(base, 'spec.json'), resFile = path.join(base, 'result.json');
        fs.writeFileSync(specFile, JSON.stringify({ exe: t.exe, args: t.args, cwd: tree, home, env: t.env }));
        const at = new Date().toISOString();
        const w = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', path.join(S, 'wrap.ps1'), specFile, resFile], { encoding: 'utf8' });
        if (w.status !== 0 || !fs.existsSync(resFile)) {
          fs.appendFileSync(log, JSON.stringify({ round, corpus: id, tool, at, wrapperFailure: { status: w.status, out: w.stdout + w.stderr } }) + '\n');
          console.log('WRAPPER FAILURE', round, id, tool, w.status, w.stdout + w.stderr);
          process.exit(2);
        }
        const r = JSON.parse(fs.readFileSync(resFile, 'utf8').replace(/^\uFEFF/, ''));
        if (tool === 'codegraph' && fs.existsSync(path.join(tree, '.codegraph'))) fs.renameSync(path.join(tree, '.codegraph'), out);
        const written = fs.readdirSync(tree).filter((n) => !before.has(n));
        const rec = { round, corpus: id, tool, at, ...r, storageBytes: du(out), writtenIntoCopy: written };
        fs.appendFileSync(log, JSON.stringify(rec) + '\n');
        console.log(round, id, tool, r.exit, r.seconds, r.killed ? 'KILLED' : '', written.join(','));
        fs.rmSync(tree, { recursive: true, force: true });
      }
    }
  }
  cpuTop('after');
  console.log('SESSION_DONE');
  ```

  </details>
- 2026-12-08 — PR #25 review 1 (head `f182cee`, posted on the pull request): every number checked against the raw data;
  5 open, resolved in the next commit: "P4r changes no code" narrowed to "so far", with whether the harness pull request
  owes P4r's TypeScript session and graph-equality checks left to it, as an owner question (1); the session's UTC date
  (2); Codex's two state files described as written during the session (3); the Rust-specific code of both tools, looked
  at after the session, and condition 3's gap for it (4); the owner's choice translated as a preliminary measurement
  that is not a session (5).
- 2026-12-08 — PR #25 review 2 (head `3bae57a`, posted on the pull request): round 1's findings resolved but the fourth
  in part; 1 open, resolved in the next commit: the Rust-specific files described exactly (`tauri-synthesizer.js` only
  checks that a `Cargo.toml` exists; `cargo_introspect.py`'s `--cargo` path, not used, imports `graphify.detect`, whose
  `git` commands the review at `4b65929` covers).
- 2026-12-08 — graphify's `watch` extra installed for P4r's freshness comparison under D-028:
  `graphifyy[watch]==0.9.123` into its existing virtual environment with uv 0.13.6, `--exclude-newer
  2026-11-29T00:00:00Z`, wheels only, in a cleared environment. It added only `watchdog` 7.1.1 (published 2026-11-21;
  the wheel's SHA-256 matched PyPI's), reviewed before it ran: no network calls, and `subprocess` only in `watchmedo`
  and `tricks`, which graphify does not use. The installed files equal the reviewed wheel; the snapshots before and
  after differ only in the agent's own shell processes, and `git status` was unchanged. Gap: the temporary uv cache held
  two files under `sdists-v10` that were deleted with it uninspected.
- 2026-12-08 — Extended static review of both tools' watch paths (condition 3), before any probe run: neither has
  telemetry, network or LLM calls or a listening port, and both run `git` in the copy. graphify's watcher needs
  `GRAPHIFY_NO_AUTO_REFRESH=1` and an absolute `GRAPHIFY_OUT`, scans nothing at start, gives no signal when watching
  stops, and can briefly lack `graph.json` when `os.replace` falls back to a copy. CodeGraph's home must lie outside the
  copy; it waits 300 ms after one or two files and 2,000 ms after five (100 ms for both with
  `CODEGRAPH_WATCH_DEBOUNCE_MS=100`), and its `codegraph_search` is fuzzy, so only exact, case-sensitive names count.
  graphify waits about 4 s by default and about 1 s with `--debounce 0`. Whether graphify reflects a rename-save was
  left to the probe runs.
- 2026-12-08 — Provenance check of the native code both tools run (owner decision below): the
  `@colbymchenry/codegraph-win32-x64` 1.6.5 tarball matched the registry's integrity value, and its unpacked contents
  equal the installed package (70 `.node`, `.exe` and `.wasm` files). All 2,298 `RECORD` entries of graphify's virtual
  environment (62 native files) match their files; a first mismatch on `watchdog/watchmedo.py` was an error of the check
  script, and re-hashing the file gave the recorded value.
- 2026-12-08 — Owner decisions, in chat, among options the agent offered: (1) prepare and measure the preliminary
  freshness comparison now, the formal one later; (2) only changes to `provemap-engine` count as the code change that
  owes P4r's TypeScript speed session and graph-equality checks, so this harness pull request owes neither; (3) the
  preliminary freshness session runs overnight in one go, with the machine otherwise idle; (4) probe runs record the OS
  event sequence of each change; (5) graphify's `graph.json` is opened with full sharing and re-read when missing or
  unparsable, and the re-reads are counted; (6) the tools' native code is covered by the provenance check above plus
  observation of their child processes and ports while they run.
- 2026-12-08 — The freshness harness: `provemap-eval freshness session|probe` (commits `e574564`, `84c6154` and, after
  reviews 1 and 2, `c458169` and `a907734`; its `docs/development.md` entry lists its rules and readings). provemap's
  side is the throwaway `zz_fresh` example (the engine's watcher plus a raw `notify` event log), built from a `git
  archive` of `dc5ee13` and not committed. Checks at `a907734`: fmt, clippy with `-D warnings` and `cargo test
  --workspace --locked` pass.
- 2026-12-08 — Probe runs (report only, not a session): synthetic TypeScript and Rust trees generated by the harness,
  three changes of each kind per tool and language; CodeGraph 1.6.5, graphify 0.9.123 with watchdog 7.1.1, provemap
  `zz_fresh` from `dc5ee13`; release builds; Windows 11 Pro 10.0.26200, with other work possibly running. Earlier runs,
  superseded: default settings at `e574564`, all 90 changes ok; the first min-wait run at `e574564` stopped with a
  sharing violation (OS error 32) when the harness's warm-up delete on the Rust tree hit a file graphify still held open
  (outputs kept), which `84c6154` handles by retrying the harness's own file operations on errors 32 and 33 for up to 2
  s; a min-wait re-run on a build made just before `84c6154` is bound to no commit and settles nothing. The runs that
  settle the exclusions are at `c458169`:

  | Setting | Changes ok | provemap median (ms) | CodeGraph median (ms) | graphify median (ms) | Lowest ratio |
  |---|---|---|---|---|---|
  | default | 90 of 90 | 61.2–72.6 | 313.6–333.1; five-file 2,032.9–2,040.9 | 4,047.3–4,553.9 | 4.5065 (Rust add) |
  | min-wait | 90 of 90 | 62.1–73.1 | 114.5–140.9 | 1,044.2–1,553.6 | 1.7384 (Rust modify) |

  Both runs: no `graph.json` re-reads, no ports opened, nothing left running after a stop, no run ended early, no
  five-file removal unreflected; one sharing-violation retry in all (min-wait, graphify's Rust five-file change). The OS
  events of every rename-save are `Remove` of the target, then the rename pair, and graphify reflected every
  rename-save, so the session excludes no kind for either tool.
- 2026-12-08 — Condition 7 for the probe runs (snapshots taken by the agent before and after each run; none of the
  differences is attributable to the tools, which ran with their own home and data directories). First default and
  min-wait runs: the agent's own shell processes; UDP 5353 moved from one process to the DNS Client service
  (`Dnscache`); a TCP listener on port 2869 owned by System (pid 4, the Windows HTTP stack) gone; an editor's settings
  timestamp; and the BITS service's start type (automatic to manual), which the System log (event 7040, 08:45:39 local)
  shows was changed by `SYSTEM`, not by the agent's user. The pre-`84c6154` min-wait re-run has no after-snapshot.
  Min-wait run at `c458169`: the agent's own shell processes and the Windows Time service's exit (UDP 123). Default run
  at `c458169`: the agent's own shell processes; processes of the owner's other sessions that ended meanwhile, among
  them a Codex process with its loopback TCP listener; the DNS Client service's UDP ports; and new timestamps on five
  Codex state, log and cache files and two such files gone, from that Codex session, whose activity the files' times
  (00:07 to 00:26 UTC) span. The agent's shell, and so each tool, ran with an administrator token; the condition-5
  environment does not reduce it. The probe runs' tool homes, kept until review 2, are deleted after their log files are
  copied out, as the harness now does after each attempt.
- 2026-12-08 — A one-change-per-kind min-wait probe at `a907734` (report only), to try the harness's new deletion of
  each attempt's tool home with the real tools: all 30 changes ok, all six homes deleted (no log files in them), no run
  ended early; the snapshots differ in which processes held UDP 5353, in the agent's own shell, git and tasklist
  processes, and in `node.exe` processes of the system Node installation: some present before the run (started 09:36
  local) had ended by the after-snapshot, and others started during the run (09:39 to 09:40) still ran then; none of
  either group was in a tool tree the samplers observed (CodeGraph runs its own package's `node.exe`), all had ended
  when the agent looked after review 3, and they are taken to be the agent's or the owner's other sessions' tooling. The
  homes of the earlier probe runs were deleted by the agent the same way (0 log files in them).
- 2026-12-08 — PR #26 review 2 (head `d93433b`, posted on the pull request): review 1's findings resolved, the fourth in
  part; 3 open, resolved in the next commits: tool homes kept as evidence relaxed D-028 conditions 6 and 7, so the
  harness now copies out their log files and deletes them (1); the condition 7 record completed (2); start retries
  recorded on every early end through one function (3).
- 2026-12-08 — PR #26 review 1 (head `251370b`, posted on the pull request): checks pass, the numbers match the raw
  data; 8 open, resolved in the next commits: a ratio printed against one tool when another compared tool has no ok
  change, now `no verdict` (1); a harness failure at a tool's start, now `harness-failed`, and summary.txt prints a VOID
  line and lists runs that ended early (2); five-file removals not reflected, now counted in summary.txt (3);
  start-failure retries recorded (4); `--out` must lie under `%LOCALAPPDATA%\provemap-eval\`, and a git that cannot
  start stops the run (5); the min-wait probe re-run at a commit (6); the condition 7 record (7); "no `provemap-engine`
  code" (8).
- 2026-12-08 — PR #26 review 3 (head `2ca582e`, posted on the pull request): review 2's findings resolved; 1 open,
  resolved in the next commit: the r4 snapshot record names the process differences too (1), and a line re-wrapped.
- 2026-12-08 — PR #26 review 4 (head `aa680ff`, posted on the pull request): review 3's finding resolved in part; 1
  open, resolved in the next commit: the two groups of system-Node processes in the r4 snapshots told apart by when they
  started and ended (1).
- 2026-12-08 — PR #26 CI: the `linux` job failed at every head from `d93433b` to `0c9611f` (runs 47954148500,
  47956264159, 47957016707, 47957054512, 47957231489) on one test, `run_directories_lie_under_the_eval_directory`, which
  `c458169` added and which asserts on Windows paths that Linux does not parse as such; the `ci` job passed at each. The
  test now runs on Windows only, where the harness runs, and both jobs pass at `755c285` (run 47959330319).
- 2026-12-08 — PR #26 reviews 5 and 6 (heads `0c9611f` and `755c285`, posted on the pull request): review 5, 0 open;
  review 6, 1 open, resolved in the next commit: the `linux` failures recorded at every head since `c458169` (1).
- 2026-12-09 — Owner-approved plan revision 11. In this session the owner selected:
  "1. 예비 측정 병행 + 개발 즉시 재개으로 진행하겠다." (proceed with preliminary measurement alongside development
  and resume development immediately). This approves the proposed operating policy: freeze the measured commit,
  binaries and inputs; reuse the full preliminary corpus/scenario coverage in development-first batches; preserve
  failures, interruptions and pending coverage; treat concurrent-load timings as report only; remove this report's
  completion dependency on O-9, O-5, O-8/O-10 and P4d. It supersedes only the preliminary comparison's otherwise-idle,
  overnight execution condition and sequencing. The already-recorded speed sessions, correctness gates, D-028 safety
  conditions, O-9's evidence-before-storage-redesign requirement and P9's formal verdict are unchanged. The owner
  accepts no completed implementation or PR merge through this selection. `intent.md` and `spec.md` are unchanged.
  Independent review of the revision and the first frozen-commit batch are next; O-5 design proceeds alongside them.
- 2026-12-09 — Revision 11 independent review 1 at `951003e`: 3 open findings, addressed for a new review:
  retain the Rust speed comparison before O-9/P4d and align O-10/D-030's live prerequisite; define coverage and retry
  accounting per corpus/setting/tool, record starts before launch, seed each batch's tool order from the frozen
  global corpus order and distinguish preliminary retries from P9 void-session retries; retain P9's existing formal
  rules without adding a new decision gate. Historic owner decisions remain in the Log unchanged.
- 2026-12-09 — Revision 11 independent review 2 at `d3d8273`: the sequencing and P9 findings are resolved; 1 open
  finding, addressed for a new review: run one corpus/setting/tool unit per harness invocation so its start is durably
  recorded immediately before launch. Cross-tool ratios are derived afterwards from matching original rows rather
  than the single-tool summaries; failures, partial evidence and missing tool results remain explicit.
- 2026-12-09 — Revision 11 independent review 3 at `b0160b6`: 0 open findings. Measured artifacts were then frozen
  from `git archive` of `65707e3`: the release `provemap-eval` binary and the previously reviewed throwaway `zz_fresh`
  example, built with `--locked`. The example's SHA-256 is
  `330c1222a49c56906aa9797563b260f21d2cf9008ac457584ddab0784c2619c3`;
  the binaries' SHA-256 values are `680a11f30085e2dc577540f6455842b87aad1fadeeba3278c821310b6620ad67`
  (`provemap-eval.exe`) and `8017fde2b1669b01f68c421d45051c1f2a36c176e702c79c876e7999c7e0d36e`
  (`zz_fresh.exe`). The existing installations were checked again: all 1,654 files of CodeGraph's reviewed native
  package match it, and all 2,298 hashed graphify environment RECORD entries match; no installation or upgrade ran.
  The coverage manifest freezes 22 development corpora (Rust and TypeScript interleaved in their listed order),
  2 settings, 3 tools and 10 cycles of 5 changes: 132 units, 6,600 planned timed changes. The first batch is
  `rust-b-trees` and `typescript-jotai`, with each corpus's tool order rotated by its global index. No held-out inputs
  are used. D-028 snapshots and host-load readings accompany the run; ordinary development and O-5 design continue.
- 2026-12-09 — Windows checks on unchanged product code at `b0160b6`: `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo deny check licenses sources`, and
  `cargo deny --workspace --exclude provemap-eval check bans` pass (existing manifest/dependency warnings remain).
  `cargo test --workspace --locked` exits 1: 17 library tests and 2 confinement tests pass, but 4 Windows confinement
  tests fail at `tests/confine.rs:79`, creating a symlink with OS error 1314. The shell's token is not administrator;
  the remaining suites did not run. No retry, test change, skip, privilege elevation or host setting change was made.
  This is a failed local check, not a passing workspace result; review and design can continue, but acceptance proof
  remains incomplete.
- 2026-12-09 — O-5 design resumed alongside measurement. [The design investigation](o5-design.md) maps extraction,
  file I/O, writer and freshness paths, reuses the pinned parser's cancellation API, and identifies the contracts
  to settle before implementation. In particular, pending old facts during an unavailable read need an explicit
  equality contract; a hash-only freshness check cannot treat a failed parse as successfully reached. No O-5 product
  implementation, architecture change or design approval is claimed.
- 2026-12-09 — Independent review at `e72b898`: policy remains clean; 2 O-5 investigation findings, addressed for
  re-review. The draft now distinguishes dormant queue persistence from reader-visible pending and covers read-time
  I/O errors in `fresh_paths`, including new and mixed healthy/unreadable paths. It also includes TypeScript's
  existing non-`ok` ambient-module behavior, resolver-cache invalidation and unchanged-importer failure/recovery tests.
- 2026-12-09 — Independent review at `4e5924b`: 0 open findings, posted verbatim in PR #28. The pull request is a
  draft; no merge is approved. CI run [48194623117](https://github.com/wotjr1649/provemap/actions/runs/48194623117),
  `pull_request`, attempt 1, head `4e5924bfa0343a89b745538c53d89764c049613c`: `ci` (Windows) and `linux` passed.
  This hosted result does not erase the failed local confinement fixtures, and is not proof for a later PR head.
- 2026-12-09 — First concurrent preliminary batch, measured commit `65707e3`, using the frozen artifacts above:
  **partial, report only**. Platform: Windows 11 Pro `10.0.26300`, Intel Core Ultra 9 285H, 16 logical processors,
  31.50 GiB reported physical memory; Node 26.13.1, Python 3.14.8, rustc 1.100.1. Other development was permitted;
  this session ran O-5 design/review and the recorded build/checks alongside the batch. The 10 completed units have
  start/end CPU-load and available-memory samples; the interrupted unit has a start sample only; the 121 unstarted
  units have none. These manifest samples are not used to correct timings. Earlier probe records
  used Windows `10.0.26200`; these are not controlled before/after comparisons.
  - Execution: `jobrun --timeout 1800 -- pwsh -NoProfile -File <run-batch.ps1>`. Each unit invokes
    `<frozen-eval> freshness session <corpus> --setting <default|min-wait> --tools <tool> --cycles 10 --out <unit-dir>
    --provemap <frozen-zz_fresh> --codegraph-pkg <reviewed-package> --graphify-venv <reviewed-venv>
    --corpora <frozen-corpora.toml>`. Exact arguments, source text, hashes, pinned inputs, per-change rows, process/port
    observations and before/after snapshots are retained under `%LOCALAPPDATA%\provemap-eval\research\concurrent-2026-12-09`.
    The wrapper's SHA-256 is `4fc7049de32f75a53372b358a85c331e359f0587c21d1e6a1a764f1a253fdefb`;
    the aggregation script's is `af47972ac6a77ec338cb098204ba912336bc717c870350fc43c6a66570b7fc29`.
    Wrapper manifest validation and aggregation self-checks passed (failed rows excluded from medians; a missing
    tool gives no comparison). No new repository code or dependency was introduced.
  - Coverage: 10 completed units, each with 10 successful changes of each of the 5 kinds: **500 timed changes ok**.
    All tools completed both settings on `rust-b-trees`; all completed default on `typescript-jotai`, and CodeGraph
    completed its minimum-wait unit. The outer 1,800 s limit then ended the batch (jobrun printed timeout and returned
    exit code 1). The `typescript-jotai` minimum-wait graphify unit is **interrupted**, with empty `changes.jsonl` and
    `runs.jsonl`, before its first timed change; no tool home remained there. The minimum-wait provemap unit and
    120 units on the other 20 corpora are **unstarted**. No retry ran; the manifest records 10 completed, 1 interrupted,
    121 unstarted. This is not completion of the planned 6,600 timed changes.

    | Corpus | Setting | Comparable kinds | Lowest observed competitor/provemap median ratio |
    |---|---|---|---|
    | rust-b-trees | default | 5 of 5 | 2.3102 |
    | rust-b-trees | min-wait | 5 of 5 | 1.0167 (add: provemap 112.78 ms, CodeGraph 114.66 ms) |
    | typescript-jotai | default | 5 of 5 | 0.8788 (modify: provemap 377.57 ms, CodeGraph 331.83 ms) |
    | typescript-jotai | min-wait | 0 of 5 | no comparison; missing tool evidence |

    Ratios use unrounded raw medians from matching corpus/setting/kind rows; the table rounds them. All completed
    units have 50 ok rows and no failed/harness-failed change. On jotai, default add, modify and delete were slower
    than CodeGraph; rename-save's ratio was 1.0176. Record these as design risks, without blaming load or stopping
    development. Five-file's ratio was 5.8319. No formal verdict or full-corpus superiority is claimed; provemap still
    uses the engine read path rather than MCP, with the bias already stated in the plan.
  - D-028 condition 7: all completed runs record no remaining child process, no listening port, no sampler error
    and deleted tool homes. After the outer timeout, a fresh process listing found no command naming the task's
    directory; jobrun listed no command remaining under the repository; no tool home remained in the interrupted
    unit. Snapshots show unchanged tasks, services, Run keys, Startup entries, user environment and PATH. Codex state
    and cache timestamps changed, and one agent configuration hash changed (09:28 local). Asked about the latter, the
    owner replied in this session: "hooks를 재승인 했다." (reapproved the hooks). Record that owner action as the
    reported explanation, not byte-level attribution. This task changed no live hooks or host configuration.
  - Handoff: raw evidence is retained; no background run remains. Continue unstarted units only, under revision 11;
    the interrupted unit needs an explicit retry decision. Continue O-5 design independently, settling the contracts
    in `o5-design.md`; its implementation and the measured risks are not declared resolved.
- 2026-12-09 — The owner selected the next package in this session: O-5 failure-isolation contract design and
  independent review first, with O-9 resource observations alongside it; other development continues. This does not
  approve an as-yet unwritten O-5 implementation contract. The owner separately selected:
  "PR #28은 현재 head의 ci 통과와 최신 리뷰 확인 후 merge commit 병합을 승인한다 (추천)" (approve merging PR #28
  after ci passes on the current head and the latest review is confirmed). The approved head was
  `862bbb4e634ea04e94a971519589e716c6dcd877`, recorded verbatim in a PR comment. CI run
  [48199091803](https://github.com/wotjr1649/provemap/actions/runs/48199091803), `pull_request`, passed `ci` and `linux`
  on that head; the latest independent report named it and ended with 0 open findings, with no unresolved review
  thread. `main` protection required `ci` and enforced administrators. PR #28 merged with
  `gh pr merge 28 --merge --match-head-commit 862bbb4e634ea04e94a971519589e716c6dcd877`, as
  `0b62064db61483c1de94f4f8d76d83d62458de58`. Local symlink-fixture failures remain recorded, not erased by CI.
  The [O-9 observation plan](o9-observation-plan.md) and its throwaway example/driver are prepared for independent
  inspection before running; they do not alter the engine or introduce a storage redesign.
- 2026-12-09 — O-9 observer static review at `7bed9bf`: 4 open findings before any measured run: synthetic warm-up
  repeated the indexed bytes; copied inputs and fresh data assumptions needed checks; deadline/failure/child cleanup
  needed explicit handling; WAL sample accounting and the no-formal-speed-session prerequisite needed definition.
  Re-review at `fe4e12b`: those resolved, 1 open finding (post-sweep file-map allocation contaminated peak working
  set), resolved by using the existing full.changed count. Final static review of the plan and frozen artifacts:
  **0 open findings**, then the measured run began. No earlier measured run or retry exists.
  - Frozen commit: `8235403637cfcc2c1922707a5029a71137b7b965`, from git archive; engine source unchanged. Release
    example `zz_o9.rs` SHA-256 `10443ee0836993aa8fe98b905e66b05aad79ae21009125fd098ce082292fc32b`, executable
    `121e1f163c6ca80a3f22bba656f76db911978cf2357c9eeb23be08fe5dc94135`; driver `run-o9.ps1`
    `9e70c4a9929178001ca64e3da9dddae61856cfdc34d7b2fc7fc8cc83bf015151`; pinned evaluation executable
    `09d459a2ecb863d397fc7b9f3b1587eab7b06501a63616916fc98a14ed66c8d1` verifies the copied corpus digests.
    Builds used --locked; observer reflection-predicate and driver-input self-checks passed. An initial preparation
    script could not JSON-serialize a TOML date, before any run; inputs.json was narrowed to the pin fields needed.
  - `jobrun --timeout 1200 -- pwsh -NoProfile -File <run-o9.ps1>`: exit 0. No formal speed session was known/listed
    at launch. Windows 11 Pro `10.0.26300`, Core Ultra 9 285H, 16 logical processors, rustc/cargo 1.100.1;
    ordinary development and O-5 review continued. All child processes exited; jobrun and a fresh task-path process
    check found no remaining process. No host setting, priority, affinity or CPU-cap change.
  - Pinned development corpora were copied without links and verified by the frozen fetcher's tree-digest check.
    The deterministic TypeScript tree had exactly 5,000 files and unique source function names; its full build
    indexed 5,000. Only generated fixtures were saved. Source text, exact commands, pins/digests, generated-file
    hashes, metadata and raw observations are retained under `%LOCALAPPDATA%\provemap-eval\research\o9-8235403-2026-12-09`.

    | Input | Indexed files | Full sweep (ms) | Largest observed full-build WAL (MiB) | Process peak working set (MiB) | Save-to-committed-reader median / sample p95 (ms) |
    |---|---:|---:|---:|---:|---:|
    | rust-oxidedb | 168 | 11610.51 | 11.72 | 52.63 | 124.30 / 137.98 |
    | typescript-headlessui | 473 | 18427.19 | 82.13 | 230.23 | 4618.32 / 12742.56 |
    | typescript-5000 | 5000 | 18963.60 | 7.02 | 53.39 | 342.42 / 393.34 |

    Ten saves per input, all 30 reflected with matching current hash, ok parse status and a newer graph version;
    one-second gaps follow reflection. p95 uses nearest rank (ceil(0.95*n)); with 10 samples it is the sample maximum,
    not a stable population-tail estimate. Timings include the baseline commit's default watcher and 10 ms reader
    polling, not MCP serialization. The example's OS peak includes observation overhead, not just engine allocations.
    Full and final working-set peaks and WAL maxima were equal for each input. WAL is a 2 ms requested-interval
    sample plus phase-boundary reads: 7,414 / 28,298 / 10,095 valid samples respectively; 7 / 45 / 14 absent-file
    readings, 0 metadata errors. These physical-length observations are lower bounds on an unsampled maximum and
    do **not** prove A4's 256 MiB cap. They neither pass nor replace A3/P9's formal latency comparison. Headlessui's
    observed seconds-long reflection is a design risk; no cause or workload correction is claimed.
- 2026-12-09 — O-5 contract review at `fe4e12b`: **8 open findings**, before implementation approval. The proposed
  exact record package now addresses scheduled vs committed failures, typed admission and historical discovery
  health, consistent coarse proof gating, existing hidden/ancestor scan retries, non-starving periodic/HEAD work,
  confirmed rollback and post-publication maintenance, bounded reader observations and evaluation eligibility.
  Architecture section 13 and the proposed intent/spec/plan revision-12 additions are part of the approval package,
  not unspecified future edits. No O-5 product code, test, dependency or live host change has been made.
- 2026-12-09 — O-5 re-review at `6ce4bc1`: the initial state/rollback/scan/reader gaps are resolved; 4 open findings,
  corrected for a new review: retain and defer a failed HEAD rehash debt while processing unrelated healthy updates;
  give discovery health writer-only persistence and atomic recovery, with a reader's own unavailable-admission latch;
  restrict completion assertions to provemap-graph consumers, preserving independent oracle generation; number the
  proposed architecture amendment 13 so existing section 12 non-goal references remain unambiguous. Rehash debt is
  versioned proof state and keeps building/eligibility/proof withdrawal active until a complete rehash clears it.
- 2026-12-09 — O-5 re-review at `ed78611`: substantive findings resolved; 1 remaining plan cross-reference to the
  old section 12, corrected to section 13 for final review. Independent O-9 evidence review at the same head:
  0 open findings; retained files/hashes, copied digests, 5,000 synthetic entries, all 30 reflections and every
  numeric table cell were independently checked without rerunning a measurement. O-5 implementation remains
  unapproved; ordinary preliminary measurement coverage is still 10 completed / 1 interrupted / 121 unstarted.
- 2026-12-09 — Owner approval of O-5 revision 12 in this session, exact words:
  "PR #29의 O-5 개정 12 계약을 승인하고, 승인 기록·독립 재검토 후 구현을 진행한다" (approve PR #29's O-5 revision-12
  contract, then record approval, independently re-review and implement). The approved proposal head is
  `3d197c16a6a50ce8aece670f56b86608c9b59253`, whose independent contract review ended with 0 open findings.
  Scope: intent/spec/plan O-5 amendments, architecture section 13, and o5-design.md. The effective-label changes
  record this approval without changing contract rules; a new independent review precedes product edits. This is
  contract approval, not approval to merge PR #29 or modify live host settings. The owner additionally requested
  web research and proposals to resolve the four local Windows privilege failures and formal performance/WAL
  verification alongside implementation; those environment choices remain undecided.
- 2026-12-09 — Post-approval independent audit at `ea17e1ef0d2e3945f58c77ddc51cc3dc1f84bd7a`, against
  approved proposal `3d197c16a6a50ce8aece670f56b86608c9b59253`: **0 open findings**, implementation may begin.
  The reviewer confirmed no author conversation/prior review transcript in its context and no normative contract
  change. A prior same-context review was explicitly excluded from this gate. No merge or host-setting approval.
  Pre-fix Windows regressions on this unchanged product source, `jobrun --timeout 240 -- cargo test -p provemap-engine --locked
  --test failure`, exited 101 with all four intended failures: mixed healthy/unreadable writer work aborts with
  OS 32; a new unreadable freshness request aborts with OS 32; a locked ignore file permits publication; an empty
  first sweep lacks completion metadata. Raw output is retained in ignored `.scratch/o5-before.log`. No original
  fixture or gate was weakened, and these ordinary-token faults require no symlink privilege.
- 2026-12-09 — Additional Windows/formal-gate investigation: the local token lacks symlink privilege and Developer
  Mode is absent/off; the installed Rust 1.100.1 implementation already passes the unprivileged-create flag. The
  [proposal](windows-gate-readiness.md) compares test-only elevation with Developer Mode, and a dedicated formal
  Windows venue with continued diagnostic-only work when none exists. It also identifies the existing A4 test's
  post-commit WAL sampling gap and proposes independently reviewed full-write-path observation, plus phase-cost
  attribution before P4d changes. No environment choice, new measurement venue, observer implementation, dependency,
  host-setting change or gate result is approved or claimed by this investigation. O-5 implementation continues.
- 2026-12-09 — Windows/formal-gate proposal independent review at `9dcd87d`: 2 open findings, resolved at
  `cd82849e29d684b0ef392310c2a365bc915560e0`, re-reviewed with **0 open findings**: bind observed numbers to their
  original commits/input evidence and preserve A3's development-machine/A4's Windows-CI venues. The private
  administrator validation helper additionally received static review and corrections for exact source inventory,
  fresh protected staging, selected/pinned tools, precise native exits and task-owned cleanup. Final helper SHA-256
  `01e2a5a1b04773673bff415b36367f15e738090325d264f240328c344c25bc0d`: parser 0 errors, independent review
  **0 open findings**; runtime permissions and test results remain unverified. It copies verified bytes into a new
  protected temporary directory, changes only that directory's permissions, runs jobrun-wrapped locked tests and
  cleans only its own stage. No existing ACL, policy, service, Developer Mode or agent elevation change.
- 2026-12-09 — The owner selected in this session:
  "별도 관리자 PowerShell에서 검증만 실행 (추천): 에이전트는 일반 권한으로 유지합니다. 고정된 소스와 검토한 jobrun/cargo test 명령을 준비한 뒤 사용자가 관리자 터미널에서 실행합니다. 영구 설정은 바꾸지 않습니다."
  (test-only manual administrator PowerShell; coding agent stays ordinary; no persistent setting change), and
  "현재 별도 장비가 없다: O-5·성능 개선·WAL 정확 계측을 먼저 진행하고 정식 시간 측정 환경은 준비 과제로 남깁니다. 바쁜 개발 PC의 참고 수치를 정식 통과로 바꾸지 않습니다."
  (no separate machine; continue O-5, performance work and exact WAL observation preparation; formal timing remains
  open). The frozen baseline is `ea17e1e`: 102 archived files, ZIP SHA-256
  `6b7661261f0af42e057e3ac09f26a5ae524dacd3a4c2a82fac06bea35abc4cd7`, manifest SHA-256
  `57613ccb6883d650b02fca2e0c560aa606ad1eb845acc0d2e3f62e6cf244ab91`. The archive lockfile uses Windows CRLF;
  Git normalization matches the committed blob. The owner received the hash-checked, in-memory helper command.
  Expected commands are `jobrun --timeout 600 -- <pinned cargo> test -p provemap-engine --locked --test confine`, then
  only on success `jobrun --timeout 3600 -- <pinned cargo> test --workspace --locked`. No test has yet been observed
  from this helper; no retry or local pass is claimed. A baseline pass will not substitute for the final O-5 head.
- 2026-12-09 — A server restart interrupted the first O-5 worker. Its task-owned crates changes were preserved;
  no jobrun command or task-path process remained on recovery. The empty `.scratch/o5-compile.log` is retained as
  interrupted preparation, not a passed check. A replacement sole worker resumed those edits. The first resumed
  jobrun-wrapped `cargo check --workspace --locked --all-targets` failed on a Rayon closure capturing the
  non-Sync indexer; narrowing the capture to the extractor fixed the cause and the next check passed. The four
  original fault regressions then passed unchanged in `.scratch/o5-resume-fault-1.log`. These are intermediate
  mutable-source results, not final-head verification; the full fault matrix, existing gates and review remain open.
- 2026-12-09 — The [WAL observation design](wal-observation-design.md) received independent static review at
  `8d67b1e`: 3 findings, resolved at `d5e85eeb26a0cffcfff4398c9a5db810a17eb032` and re-reviewed with **0 open
  findings**. The design now specifies the pinned Windows syscall paths and synchronous OVERLAPPED distinction,
  SQLite WAL role/native-handle identity and generation-safe close/delete observation, exact Win32 ABI/error
  preservation and named callback restoration, plus an active-WAL chunk-growth fixture. Source id and checksum
  were independently confirmed. No observer is implemented or measured. The owner received a UI choice for this
  exact follow-on design; implementation approval is pending. O-5 continues under its existing approval.
- 2026-12-09 — The owner approved the exact WAL observation design at
  `d5e85eeb26a0cffcfff4398c9a5db810a17eb032` in the UI question naming that commit, selecting:
  "정확 WAL 관찰 설계를 승인하고 후속 구현 (추천): 기존 의존성과 테스트 전용 관찰기를 사용합니다. 실제 파일 크기 변경·핸들 수명·오류를 검증하고, 누락이 있으면 통과 처리하지 않습니다. O-5와 다른 개발을 계속합니다."
  (approve exact WAL observation design for follow-on implementation, using existing dependencies and test-only
  observation, rejecting missing coverage). The question explicitly places implementation in a separate evaluation
  change after O-5's store work and review, preserving current tests, the 256 MiB criterion and Windows CI venue.
  It approves no PR merge or host-setting change. Record labels change only; a post-approval independent record
  audit precedes implementation. No observer is implemented or measured yet.
- 2026-12-09 — WAL post-approval record audit at `8c95ad403d85e8d00276c28e3993520bdbe68a7f`, against the
  exact approved design `d5e85eeb26a0cffcfff4398c9a5db810a17eb032`: **0 open findings**. Only the approval labels
  and scope/history changed; the design body and assertions match. This enables the separate evaluation work after
  O-5's store implementation and review, not a PR merge or host-setting change.
- 2026-12-09 — O-5 implementation commits `823e6c8`, `1a4fd7b`, `98cf079`, `922bb00`. Independent implementation
  review at `823e6c8`: 5 findings; their reported cases were resolved at `1a4fd7b`, whose review found 2 combined-fault
  gaps. Those were resolved at `98cf079`; its review found one coverage-restoration gap, resolved at
  `922bb004db26dd4e591630829271bc1f6bf02107` and independently re-reviewed with **0 open findings**.
  Corrections retain old facts across a locked case-only rename; preserve hash obligations across discovery/BUSY
  and restart; keep permanent encoding skips out of new scan roots; distinguish HEAD refusal without erasing
  history or inventing retries; check normal graph consumers' completion; synchronize actual promoted sweeps;
  refresh scans across newly established/unavailable watch coverage. Ordinary BUSY cannot postpone the armed
  periodic deadline. Each reproduced failure and its inputs/output remain in ignored `.scratch/o5-*.log` files.
  Intentional incomplete-state assertions and timeout diagnostics use explicit raw dumps; normal corpus gates remain checked.
- 2026-12-09 — Windows 11 Pro `10.0.26300.9974` x64, rustc/cargo 1.100.1, ordinary token:
  - At `98cf0791e7469e733c103bf61e3038b3398de936`,
    `jobrun --timeout 300 -- cargo test -p provemap-engine -p provemap-eval --locked --lib --bins
    --test differential --test failure --test watch --test index --test rust --test typescript --test store`:
    exit 0, **288 passed**, 3 deliberately separate diagnostics ignored (one new callback-cost diagnostic, two
    existing watcher timing diagnostics). The 22 failure tests include combined faults and BUSY rollback.
    Library tests also cover rollback cleanup, checkpoint busy and fatal post-publication maintenance.
    The confinement component-syntax and Windows short-name tests also pass
    individually; the short-name fixture explicitly asserts its intentional building state and requested freshness.
  - At `922bb00`, only watcher production/tests changed from `98cf079`. The affected
    `jobrun --timeout 240 -- cargo test -p provemap-engine --locked --lib --test watch` passes **33 tests**
    (23 library, 10 watcher), with the same 3 separate diagnostics ignored. Locked workspace all-targets check and
    Clippy `-D warnings`, formatting and diff checks pass. No dependency, corpus, threshold, held-out or oracle change.
    The unchanged direct index/store/extractor/evaluation paths reuse the `98cf079` correctness evidence below;
    their corpus timings and counts remain explicitly bound to that parent, not measured again as `922bb00`.
  - Release evaluation executable built with --locked at `98cf079`, SHA-256
    `0028301c80dc72e58cb61988f4d75fe26e119fc3cc4a290e9c8b3deafc04f1c7`. Each following command used
    `jobrun --timeout 420 -- <that executable>`, exit 0, defaults `eval/corpora.toml`, `eval/goldens`,
    `eval/kinds.toml` and the verified development corpus cache; no held-out input:
    `a1-rust` on all 12 listed Rust development corpora (b-trees through signals2), and `a1-typescript` on all 10
    listed TypeScript development corpora (jotai through h3). Rust: 22,214 resolved, precision 1.0000, recall 0.8427,
    coverage 0.9890; TypeScript: 183,842 resolved, precision 1.0000, recall 0.7907, coverage 0.8925; zero uncovered
    resolved in both. All existing per-kind/whole-language gates hold. Exact command lists and output remain in
    `.scratch/o5-98cf-a1-*.log` and the handoff evidence.
    `differential-rust rust-crawdad --seeds 50 --jobs 4`: seeds 0–49, **566 operations**, every dump equal to an
    independent full build. `differential-rust rust-crawdad --mutation --seeds 100 --jobs 4`: all 6 disabled rules
    detected at seeds 0, 0, 28, 3, 4, 0. Earlier-head runs and failures remain separate evidence, not discarded retries.
    License/source checks and product dependency bans pass with the same dependency inputs and existing warnings.
  - Exactly one declared callback diagnostic at `823e6c879e37a6ac9438525897153a5607fac0ad`:
    `jobrun --timeout 240 -- cargo test -p provemap-engine --release --locked --lib
    index::tests::parse_callback_cost -- --exact --ignored --nocapture`, exit 0. Source and deterministic input
    generation are that commit's index.rs test: fixed strings repeated 2,048 times, 21 alternating pairs per grammar.
    Median parser times without/with callback (ns): Rust 61,440 bytes, 41,657,400 / 46,549,400;
    TypeScript 81,920 bytes, 61,737,800 / 63,027,000; TSX 92,160 bytes, 86,976,200 / 93,539,500.
    No launch-time separate input/source hash was recorded. Ordinary development was allowed; these are diagnostic
    observations, not formal latency/speed verdicts, and were not rerun to improve their ratios.
- 2026-12-09 — Fixed-source administrator validation input prepared from `922bb00`, independently audited without
  execution: 105 source files/24 directories match the Git tree, with only Cargo.lock's Windows CRLF normalization.
  ZIP SHA-256 `33b15c43ed61bfaa2c6ab2b0f740bbea95ad6f93ce4cc4b75852324cc45756ac`, manifest
  `eb9215ea263f87aa662112e424085d9ae3ce40ce34d0a1af80836c781e982750`, helper
  `8074e69b7f54c1b039940277af43686dd1f5bf06ba387754b7a979a7b668fa55`. The helper differs from the reviewed
  baseline only in its two manifest hash literals; it still checks exact source inventory, uses new protected
  task-owned staging and locked jobrun tests, preserves exits/logs and cleans only its own staging. Installed
  approved toolchain/cache trust remains; this is input provenance, not host isolation. The owner received the new
  hash-checked in-memory command. No helper execution/result is yet observed, and no old or current local full-suite
  pass is claimed. The earlier `823e6c8` preparation is explicitly marked superseded and was not run. All agent-owned
  implementation processes exited; no O-5 jobrun or task-path process remained at handoff.
- 2026-12-09 — Separate WAL evaluation branch based on the reviewed O-5 work. First static implementation
  `16829a8`: five engine test files only, preserving the original A4(a) assertions in a shared fixture and adding a
  dedicated single-test Windows process. Two independent pre-run audits covered native ABI/lifetimes/call coverage
  and assertion preservation. Findings addressed before any execution: an absent/unmarked-handle rejection
  self-check; qualitative time/memory overhead disclosure; code-only/test-relative failure reporting rather than
  absolute paths; fixed messages rather than raw process addresses. Corrections at `d35849d`, `a6aa5ec`, `00237aa`.
  Both final pre-run reports name `00237aa97a51f7955a897776e5eec9370eab3a1c` and end **0 open findings**.
  No dependency, Cargo feature, product source, CI, instruction, host setting or acceptance threshold changed.
- 2026-12-09 — First local WAL execution, source `00237aa`, Windows 11 Pro `10.0.26300` x64, Core Ultra 9 285H,
  16 logical processors, rustc 1.100.1 (`20ddd0171`), cargo 1.100.1 (`3acc79c0c`), ordinary token. Ordinary
  development was allowed; no formal timing session ran. Both commands used `jobrun --timeout 600 --`:
  `cargo test -p provemap-engine --locked --test store -- --nocapture` (exit 0, 16 passed), followed by
  `cargo test -p provemap-engine --locked --test wal_observation -- --exact
  a4a_observes_the_physical_wal_peak --nocapture --test-threads=1` (exit 0, one owning test passed). No observer
  callback, self-check or measurement ran before the two static reviews, and neither command was repeated.
  - Pinned SQLite 3.54.1 source id and compile options matched the audited bundled source (SHA-256
    `0c657666d819f261cc4007526ad57e1669de9949df7a8ea847aa284a2bf0ee52`), parent VFS `win32` v3. The test checks
    the actual connection VFS, WAL roles and native identities, physical EOF, lifecycle completeness and exact
    callback/default-VFS restoration. The original workload remains 2,000 committed versions, four concurrent
    readers, all snapshot/epoch/version/reached/checksum checks and the strict `< 256 MiB` limit.
  - Instrumented A4 peak: **4,218,912 bytes (about 4.02 MiB)**. Reader answers/min-version waits:
    `(2561,257)`, `(2562,257)`, `(2543,255)`, `(2564,257)`; all original minimums held. Five main/WAL opens,
    five role marks and closes, one deletion, 60,068 native writes and 120,156 EOF observations. Query, I/O,
    unknown-handle, unsupported-operation and lifecycle errors were all zero. Three absent-file checks are the
    expected before-create, after-delete and final absence states, not zero-valued I/O errors. The same run's
    post-commit sample equals its physical high-water mark; the separate uninstrumented run sampled 4,202,432 bytes.
  - Separate generated cases, never substituted for A4: rounded size hint/grow/shrink/delete/reopen peak 131,072
    bytes, subsequent file peak 4,152; held-reader peak 2,682,152 bytes, 651 log frames with only 3 checkpointed;
    large-transaction peak 4,305,432 bytes, growing from 12,392 to 4,082,952 before COMMIT. Each case completed its
    own clean lifecycle with all five error counters zero. Synthetic error/unknown/handle-reuse/install/restore
    self-checks passed in the same owning test and do not reset or truncate the real A4 measurement to force a pass.
  - Observer executable SHA-256 `8abcebd7d13553951550c61bc9333e813265d180c6e1928be9f97f8d9359c3ff`;
    raw observer log `65e2e4b607053071614056368ae059a88c96a2be5bce4c4eb1b0edd4aa8ff5fd`, store log
    `3d3c1ce5c994e894df2bec2e9d030e4884b1b37348533de7559e86d09072a3d6`. Exact context, commands, exits,
    platform, raw lines and derived rows remain in ignored `.scratch/wal-observation-run-2026-12-09`.
    An initial aggregation regex omitted numeric `a4`; its scope-count assertion failed before JSON was written.
    It was corrected and the same retained logs were parsed again; no measurement reran.
  - Independent post-run evidence audit: **0 open findings**. The reviewer verified both log hashes, observer
    binary hash, all four rows/MiB conversions, readers and error counts. Per case, samples equal
    `2*(writes+resizes)+4*WAL_handles`, and absence checks equal `2*deletes+1`, matching the audited call paths.
    The observer serializes hooked size operations and adds EOF/identity queries and bookkeeping allocations;
    instrumented timings do not establish A3 or a speed comparison. This is local size/correctness evidence for
    this workload and build, not an all-input product cap proof or A4 acceptance; the required Windows CI run
    remains pending. The local administrator-dependent full suite and formal performance sessions remain open.
  - `11a99fe` integrates only the parent's corrected status wording, without changing the tested source. Locked
    workspace all-targets Clippy passes with existing manifest warnings; affected test no-run, focused Clippy,
    formatting and diff checks passed. Dependency checks reuse the unchanged pins' recorded proof. No agent-owned
    process remains from these runs; the selected manual administrator helper has no observed execution result yet.
- 2026-12-09 — The owner supplied the result of the fixed-`922bb00` manual administrator validation. Readback of
  `validation-run/context.json` confirms commit `922bb004db26dd4e591630829271bc1f6bf02107`, elevated token,
  Windows `10.0.26300.0`, manifest `eb9215ea263f87aa662112e424085d9ae3ce40ce34d0a1af80836c781e982750`,
  rustc 1.100.1 and cargo 1.100.1. The unchanged helper hash matches the reviewed artifact. The run lasted from
  `04:17:39Z` to `04:21:39Z`. The separate confinement command passed all 6 tests, including the 4 that previously
  failed with OS 1314 under the ordinary token. The workspace log contains 13 successful summaries totaling
  **299 passed, 0 failed, 3 existing ignored diagnostics**; it reaches the final doctest summary. No `error.txt`
  exists. The script reached cleanup after both commands and its post-run source-hash checks, so the nonzero
  overall result does not represent a test failure.
  - `Remove-Item -LiteralPath ... -Recurse -Force` failed on the intentional `confine_discover/root/nul` fixture.
    `tests/confine.rs` creates reserved-name fixtures using a verbatim Windows path. The helper's cleanup catch
    changes a successful exit to 1 and records retained staging. Keep that overall failure and the original logs;
    do not rewrite the result or repeat the passed tests to obtain a different status. Cleanup remains unresolved.
  - SHA-256: confinement log `f6003d66d72ed58abdac904073570015fb7775998550441f275541e41e47fb21`;
    workspace log `6ba9f0a43772f379329cea492096e19750d17305824be3714d2383b199341dad`.
    No test, helper or host configuration changed during this read-only diagnosis; retained elevated staging
    was not deleted. The agent remains ordinary. This establishes the selected administrator test venue for O-5,
    not ordinary-token symlink capability, the subsequent WAL source's full suite, Windows CI acceptance or
    formal performance. No PR merge approval is inferred.
- 2026-12-09 — At the owner's request, performed a read-only defect/resource/coverage audit and primary-source
  research before proposing the next work package. Engine source: `922bb00` at parent head `a1df0bc`; separate WAL
  head `f453eeb`, tested source `00237aa`. Two independent reviewers audited engine and WAL paths; the lead checked
  the cited source, retained logs and fixture inventory. No regression, stress, formal timing or hook run occurred.
  - Watch coverage: `watch.rs:222` retains ancestor package watches by path alone. The pinned notify 9.0.0 Windows
    backend terminates watches on directory deletion/fatal errors. A same-path replacement before resync can leave
    the old path recorded as watched, so later inner changes have no events and `index.rs:860` may reuse the cached
    package scan. Root recursive coverage also has no re-registration after termination. Add same-path replacement
    and terminated-watch regressions, then restore coverage and refresh scans under the existing correctness contract.
  - Reader lifetime: `store.rs:1059` starts a raw transaction and calls the query before manual end/rollback. If a
    caller catches a query panic and retains the Reader, the active transaction survives, subsequent BEGIN fails and
    its snapshot may hold back WAL checkpoints. Add panic/catch/reuse/checkpoint regression and unwind-safe cleanup.
  - Resource bound: `watch.rs:189` uses an unbounded channel; synchronous attempts at `watch.rs:321` do not drain it.
    Bursty events during slow indexing can accumulate without a capacity limit. This is a confirmed unbounded path,
    not a measured persistent allocation leak. Design nonblocking bounded ingress and sticky recovery of lost work
    before implementation; preserve package, HEAD and graph-equality guarantees.
  - WAL fixture: `tests/wal_observation.rs:18,47-76` makes a unique root but has no successful-run deletion. The retained
    first successful local fixture contains 4 databases and one empty lock, 6,492,160 bytes total. Proposed fix: remove
    only the current successful root after connections close, callbacks restore and final assertions pass; preserve
    failed fixtures and retained logs. Test cleanup with small generated fixtures, not stress retries for green.
  - Administrator cleanup: the exact old staging root still exists and is not a reparse point, but its contents cannot
    be enumerated by the ordinary agent (access denied). Directory size and full contents remain unknown. `jobrun --list`
    reports no runs for the project or staging path; ordinary-token process visibility is not a universal handle audit.
    Prepare a separately reviewed cleanup-only action with exact target/ownership/process checks and reparse-safe
    verbatim-path removal. Preserve the old overall exit 1 and append separate test/source/cleanup statuses.
  - Coverage/publication: refreshed PR #29 is still draft at proposal `3d197c1`; local implementation and WAL source
    have no current-head CI result. Existing Windows workflow discovers the WAL test; acceptance needs its actual run.
    The CLI main is still empty, as planned for P8; MCP/lease integration and formal A3/P9 remain future work. No new
    persistent memory, native handle or process leak was established in the checked paths; long-run trends were not
    measured. Prior passing tests/reviews remain historical evidence, not closure of these new audit findings.
    Research supports bounded channel handling, reparse-safe extended-path deletion, native memory/handle counters,
    and retaining the distinction between SQLite journal_size_limit and a physical peak. Owner selection is pending;
    no code, dependencies, host settings, elevated staging or remote resources were changed by this audit.
- 2026-12-09 — The owner selected: "1. 정확성·정리 보완 + CI·설계 병행" (accuracy and cleanup repairs with CI and
  design in parallel), following the audit and UI options in this session. This authorizes the bounded repair package,
  not a PR merge, host-setting change or implementation of unseen queue/O-8/O-10 contract amendments.
  An independent pre-build scope review checked ignored `.scratch/o5-repair-scope.json` against the approved records.
  Its concrete additions are incorporated: checkpoint immediately after caught Reader panic before reconnection;
  autocommit confirmation and connection disposal on failed cleanup; same-path replacement with an old directory
  handle alive, terminated root/ancestor watch coverage and forced hashing after root coverage loss; exact protected
  staging provenance/identity/ACL checks and reparse-safe deletion with old evidence unchanged. Engine and WAL
  implementers have disjoint scopes/worktrees. The agent remains ordinary; the administrator cleanup action is
  prepared for independent review and later manual owner execution only. New contracts remain proposals.
- 2026-12-09 — Repair implementation and independent review: Reader regressions first failed for a caught query
  panic retaining a WAL snapshot and for unconfirmed rollback. Transaction RAII followed by autocommit verification
  now disposes an unconfirmed connection; the checkpoint assertion runs before the next Reader call. Watcher
  regressions first failed for live same-path root/package replacement, second inner edits, backend termination and
  failed ancestor registration. Reconciliation now compares native directory identity and actual backend coverage,
  retaining hash/package recovery through BUSY. A subsequent review rejected metadata-only share-delete fallback;
  after mini design review, two new red regressions proved descendant probing below an unpinnable ancestor and
  falsely successful retirement. Pin failure now stops descendant registration and failed retirement stays pending.
  The final focused Windows run passes **59 tests**, with 3 existing ignored diagnostics; engine Clippy, workspace
  Clippy, fmt, diff, licences/sources and product dependency bans pass. Source blobs: store `a36240c`, watch
  `1aa5bd7`, watch integration tests `184d377`; raw red/green commands/results remain in ignored repair-engine logs.
  Independent source review: **0 open findings in the approved registration/Reader repair scope**. This is not a
  claim of a broader classifier/scanner filesystem-race redesign, a bounded queue or a changed-source full suite.
- 2026-12-09 — Isolated WAL fixture repair at `fbc9b790194e2f1845e5434092494438143b3c23`: successful runs remove only
  their own root after connections/readers close, callback/VFS restoration and final assertions. Failures retain
  evidence; cleanup errors fail. A reviewer found parallel timestamp-only root collisions; a deterministic
  equal-clock regression failed with Windows 183, then passed with a process-local atomic suffix. Four focused
  fixture tests, focused Clippy/fmt/diff pass; independent exact-head review **0 open findings**. The original
  6,492,160-byte fixture and both red reproductions remain. No owning A4 stress rerun yet.
- 2026-12-09 — Ignored administrator helpers were independently reviewed for native ABI/handles and separately for
  PowerShell/provenance: both **0 open static findings** at cleanup SHA-256
  `22fe23834c3b13568b7e0ca8bbeb0e86c2183c9b08159612977bcc25a13bd6d3`, validation
  `d8a0e1411712c9c54adb71947e96f54cb78b2e340f9d6b0c0858defd8a6611dd`, fixture
  `52bef02019fb4f32be07135eaf4d812e3bd467e47d46ed36521526963309e750`. No execution preceded those reviews.
  The first ordinary-token fixture execution passes reserved/trailing/Unicode/read-only forms, outside-junction
  sentinel, live/unknown/replaced-root refusal, changed-content revision, process guards and late-entry failure.
  UNC symlink creation reports OS privilege precondition; it is still pending administrator execution, not a pass.
  The owner received a read-once hash-pinned **Inspect only** command; actual stage ACL/identity and removal are
  not yet observed. The old source snapshot, helper, result 1 and test logs stay unchanged. New validation records
  separate test exits, source verification and cleanup. No host settings or permissions were changed.
- 2026-12-09 — The [queue and O-8/O-10 proposal](queue-o8-o10-proposal.md) received independent proposal review.
  Four issues were corrected: sticky recovery-health/read visibility, persisted queued debt, supported ancestor
  polling fallback, and exact trusted A1 cohorts/kinds/provenance. Review has **0 open proposal findings**; this
  does not approve implementation. Final key/range/trust choices and an exact approved-record revision remain
  necessary. No queue capacity, settings, identity format, A1 thresholds or workflow was changed.
- 2026-12-09 — Committed the reviewed engine repairs and architecture clarification at
  `fae3334ec742b071f815fcc62b1723dded957094`; exact-head independent report ends **0 open findings**. Rebuilt the
  release evaluator with `cargo build --release -p provemap-eval --locked` under `jobrun --timeout 600` (exit 0),
  executable SHA-256 `b3743d11daf395868c6368bc9ee7c5d3c10f94426ab061f820c14cc7f6433af8`. On the same ordinary-token
  Windows 11 x64 host and Rust/cargo 1.100.1, these `jobrun --timeout 420` commands exit 0, using existing pinned,
  verified development corpora/default goldens/kinds and no held-out inputs:
  - `a1-rust` on all 12 development IDs: 22,214 resolved; displayed precision 1.0000, recall 0.8427, coverage 0.9890.
    `a1-typescript` on all 10 development IDs: 183,842 resolved; displayed precision 1.0000, recall 0.7907,
    coverage 0.8925. All applicable printed gates hold; uncovered resolved sites are 0. Reporter exit alone was not
    treated as a verdict. The exact corpus lists are the same as the recorded `98cf079` commands above.
  - `differential-rust rust-crawdad --seeds 50 --jobs 4`: seeds 0..50, 566 operations, every dump equal to full.
    `differential-rust rust-crawdad --mutation --seeds 100 --jobs 4`: all six disabled rules detected, at seeds
    0, 0, 28, 3, 4, 0. Logs retain commands/source/executable provenance under ignored repair-fae3334 files.
    These correctness runs allowed concurrent development and are not formal performance measurements.
- 2026-12-09 — Merged the reviewed engine repair into the isolated WAL branch and corrected one diagnostic word
  so Reader rollback errors are not described as writer-only. Integration head
  `d7c633b2b2e3329abc5a8dd08d504c5e70f0e542` has independent **0 open findings**. Frozen administrator archives
  bind O-5 `fae3334` (105 files) and WAL `d7c633b` (109 files) to their Git trees, ZIPs and per-file SHA-256
  manifests. Independent artifact audit: **0 open findings**; helper bytes equal the reviewed `d8a0e14...` file.
  Both are unexecuted. The earlier `8d426ad` archive is superseded, preserved and never run. Current full-suite and
  A4/Windows CI claims remain open; the first numeric WAL result remains bound to `00237aa`.
- 2026-12-09 — The owner's first new Inspect call failed before directory pins, record creation or stage access:
  an omitted optional `[Guid]` was null rather than Empty and incorrectly selected the earlier-record refusal.
  Preserved the exact failed helper (SHA-256 `22fe2383...`) and reproduced its default-mode failure using only the
  parsed real parameter declaration and two mode guards, without executing the helper body. Initializing the Guid
  to Empty fixes the defect; all 8 valid/invalid Inspect/Remove argument cases pass. Supplemental independent
  review: **0 open findings**. New cleanup helper SHA-256
  `24b1d70b4932beaa430e37bf8f74f4619a9057c4992b86532d8987b40564999c`; shared native code, validation helper and
  source archives are unchanged. The owner received the corrected hash-read-once Inspect command for a fresh
  NoProfile session. Actual administrator inspection, removal and new full validation are still pending.
- 2026-12-09 — Subsequent owner-run Inspect succeeded: the exact old staging identity/creation/protected ACL and
  **19,364 entries** passed preflight, with no error. Record SHA-256
  `e2b130ce835e20f85f1f603ab6b829c691426fb59b1e1d14e03054cab29c45a8` was reviewed before supplying the
  concrete Remove command. The owner ran that command in a fresh administrator session. Removal records the same
  inspected identity and tree, **removed**, no error; the target is now absent. Removal record SHA-256
  `82a9d1376136dec8c54c94015897c4ed43feac1d9dd3e939bcaf89e08383d801`. Original `922bb00` result/log hashes
  remain identical, including overall exit 1 and the 299-pass workspace result. This closes the retained original
  staging cleanup; it does not rewrite the failed helper outcome or establish the new source's test results.
  The owner received the reviewed hash-pinned `fae3334` full-validation command and source manifest; its execution
  result is still pending. The agent remains ordinary; no global configuration, privileges or host ACL were changed.
- 2026-12-09 — Owner-run fixed source `fae3334ec742b071f815fcc62b1723dded957094` administrator validation completed:
  confinement **6 passed**, workspace **309 passed, 0 failed, 3 existing ignored diagnostics**; both commands exit 0,
  source verification true, cleanup removed with no error, overall exit 0 at `05:30:57.0806929Z`. The run's own
  protected staging is absent. Helper SHA-256 `d8a0e141...` and manifest `c4afa3cf...` match the independently reviewed
  archive. Result SHA-256 `1a704cbe9d3188fea468d7a65ea5ea4b2851fbbecf9f151a961e2e04e441ab66`, confinement log
  `e0bbcc128f98c585f30d17e490cd5a2124e79cf02bd46f96bb0138ce2c571984`, workspace log
  `c249a2c8b3283b3b9c123922799877da18bd664ac22109ce56cda7cb912b1854`. No error file exists. Later commits change
  status/proposal documentation only; source/config/dependency/test inputs are unchanged from the verified commit.
  The owner received the separate reviewed `d7c633b` validation command. Its A4/full-suite result is not inferred
  from the O-5 pass. PR #29 publication/CI may proceed within repository scope; merge approval is still absent.
- 2026-12-09 — The owner's separate WAL source `d7c633b2b2e3329abc5a8dd08d504c5e70f0e542` administrator run passes:
  confinement 6, workspace **314 passed, 0 failed, 3 existing ignored diagnostics**, including all four fixture
  checks and `a4a_observes_the_physical_wal_peak`. Both exits 0, source verified, cleanup removed/no error, overall 0
  at `05:38:39.3707260Z`; its protected staging is absent. Result SHA-256
  `b93c70a630bd8a6eadbc1f1e0e59b9dabc033872609f5b5218a98ccfe5d2871b`, workspace log
  `bb4369069e11e8b950038dfae3670a82eaf28ee9cce7af825312130c87208c10`, confinement log
  `d5b921fbfa081fd6528fbc81b0b2b9143a06c4cbdd4d61e53c3157854e109812`. Captured test output proves the physical
  peak assertion, not a new numeric peak; the 4,218,912-byte value remains bound to `00237aa`. Formal Windows CI
  acceptance is still pending.
- 2026-12-09 — PR #29 was published at `be3b8fede76f7a94ad871826a4f6451e4a65e314`, with rewritten implementation
  description and an exact-head independent report posted verbatim by the owner's account (comment 7541530386).
  Windows CI run 48237107668, attempt 1 / run number 146, failed Test: three `o5_watch_*` cases expected the second
  ready graph but got None. Linux passed. The original job log is preserved; no job was rerun to change its verdict.
  The shared test fixture constructed a synthetic event from raw TEMP, while native notify events use the registered
  canonical root. An actual 8.3 TEMP alias locally reproduced the exact three failures. Moving that one event path
  to `watched_root.path()` passes all three under the same alias; product behavior, expectations, deadlines and
  gates are unchanged. Full affected library tests pass and workspace Clippy/fmt/diff pass. Independent fix review:
  **0 open code findings**; new whole-suite proof remains required by the existing pre-push procedure.
  A generated short-TEMP reproduction directory is retained outside the repository: automatic command approval
  rejected two recursive PowerShell deletion requests with `blocked by policy` and gave no more specific reason.
  No further removal was attempted. Its source/identity and 51 non-reparse descendants are recorded in ignored
  local evidence; original CI and reproduction failures stay available. No host setting was changed.
- 2026-12-09 — Exact corrected O-5 archive `740abf79c537fb8ec4e36667d664b76be6c2e88c` passes the required
  administrator whole-suite run: confinement 6, workspace **309 passed, 0 failed, 3 existing ignored diagnostics**,
  verified source, cleanup removed/no error, overall exit 0 at `06:01:58.8453318Z`. Its protected stage is absent.
  Result SHA-256 `5c235706ba862ea7e95e1e51f0a0218a545234cd5f656f61f0395a7f4b3dddc4`, workspace log
  `f5b71ba6332471310bb2bc00565e28c6c73ae0c7d3587e7f3d7daf14c5811346`, confinement log
  `1c348d1cdcfe7244c482365ea2b9f19249990a801a96747a8c7d24ddb295431e`. The independently audited archive
  includes the actual-short-prefix-tested canonical event fixture. Current-head publication does not waive the
  local full-suite procedure or rerun the old failing CI. The owner received the corrected WAL `ea02450` command.
- 2026-12-09 — Preserved all 51 entries (30 files, 568,539 bytes) from the policy-blocked short-TEMP reproduction
  in an ignored ZIP plus per-file manifest. Re-read ZIP entry bytes and source files against every SHA-256; all
  match, including hidden Git fixture files. ZIP SHA-256
  `423347cfea77d634e23e6928789e560155ff4cce215af572412f0f64bb230f61`. This was a read-only source copy; the
  outside-workspace original has not been removed and no blocked deletion was retried.
- 2026-12-09 — The [settings inventory](settings-limit-inventory.md) records source-backed defaults, proposed keys,
  units and current coupling. Independent proposal review corrected Rust path versus lexical limits, extends
  loader versus final edge errors, package JSON counts and nominal wait versus total latency; **0 open findings**.
  Allowed ranges and the exact approved settings revision remain undecided; no new settings or bounds are active.
- 2026-12-09 — Owner selected A1 verdict reliability followed by queue stability. The separate A1 source
  `4d8c5a62da7e6b6ff6a5332e2962133def9d3cea` passes 51 unit and 4 real-command tests after retained red
  reproductions. Exact-head source and 109-file administrator artifact reviews have 0 open findings. Fresh pinned
  development A1 on 12 Rust/10 TypeScript inputs exits 0 with all applicable gates holding and the prior metrics
  unchanged; changed-source administrator whole-suite result is still pending. No A1-only PR is published before
  its PR #29 dependency lands. PR #29 `edecc6c` CI run 147 and PR #30 `fdcb32b` run 148 passed Windows/Linux and
  their exact-head independent reviews; no merge approval is inferred from this work-order selection.
- 2026-12-09 — Drafted the [queue-only contract amendment](watch-queue-contract.md) on the unchanged `edecc6c`
  engine baseline, without waiting for every O-8/O-10 setting range. First adversarial review at `85bc838` found
  seven contract gaps. `5003ddd` closed quota/overflow/publication/HEAD/reader/replace-all gaps but left corruption
  compatibility, promoted-sweep origins and structural-response ambiguity. `83ea4cd` closed origins/response and
  added external format provenance; the interrupted legacy reset/no-main case remained open. Rather than continue
  piecemeal compatibility edits, returned to Design: an explicit label/artifact/metadata/corruption state matrix
  preserves O-5 startup recovery and current raw-directory behavior while refusing unlabeled legacy artifacts.
  This consolidated proposal requires independent re-review and exact owner approval. No queue code, compatibility
  constant, data file, approved intent/spec/plan record, setting, dependency or host configuration has changed.
- 2026-12-09 — Independent review of exact queue proposal `0de4c915ba1bae82e7f105ed8c507a23782e1c3e` ends
  **0 open findings**. The state matrix preserves interrupted current initialization and O-5 corruption rebuild,
  refuses any unlabeled legacy artifact even without a main DB, distinguishes I/O/BUSY from corruption, and keeps
  unrelated raw-directory files. Previous origin/proof/reader/budget/publication findings are resolved. The
  capacities, schema/format label and snapshot visibility policy remain owner decisions, not approved code.
  The owner also completed separate A1 source `4d8c5a6` administrator validation at `08:00:30.3600288Z`: workspace
  320/0/3, confinement 6, verified source, cleanup removed/no error and overall 0; protected stage absent. Result
  SHA-256 `968247e0d9fb60ca0709590f14569297ade6b723a41b037c6fe50425c85c2cdd`. No additional administrator
  execution is needed for unchanged A1 inputs. This update changes status only, not the reviewed queue clauses.
- 2026-12-09 — Owner in this session: "둘다 추천대로 진행한다" (proceed with both recommended selections).
  The two immediately preceding selections were: (1) merge PR #29 current head
  `edecc6c13181020c04cbbb3f9a00004c6df033fd` with a merge commit; (2) approve exact queue revision 13 proposal
  `53b76480acd72297fd12eb536143e101ddde95bb`, record/apply its intent/spec/plan/architecture amendments and obtain
  independent post-approval review before queue implementation. This is not approval to merge PR #30 or change
  host settings. The quote/date/head were recorded on PR #29 (comment 7545036542). Immediately rechecked CI run
  147 Windows/Linux success, current-head review 0 findings, no open threads, enforced required ci protection and
  merge-tree equality; merged only the approved head with `--merge --match-head-commit`. PR #29 is merged at
  `fa82c6ff53abfc028f692799c4b83a8a94508a19`. The local queue branch merged that main commit without file changes.
  This commit applies the approved record clauses and changes only approval/status metadata in the full contract;
  its budgets, origin policy, read visibility and store-admission state matrix are unchanged. Post-approval review
  remains pending and no queue implementation has run. Stage is not done; owner acceptance remains necessary.
- 2026-12-09 — Owner-run corrected WAL source `ea024505ed539cdea1155732d7903cd1e414365e` passes the full
  administrator validation: confinement **6 passed**, workspace **314 passed, 0 failed, 3 existing ignored
  diagnostics**, including the physical WAL assertion and all four fixture-lifecycle checks. Both commands exit 0,
  source verification true, cleanup removed/no error, overall 0 at `06:11:00.9385910Z`; its protected stage is absent.
  Result SHA-256 `b641eda9345a157574d1ca787ff72a6bd3c8be8f1b3242f833125349f41c664c`, workspace log
  `80c466b7ce7b792578ba18c52757412ddf11396a4fb5c52de54e92854a816b1f`, confinement log
  `a54de782b222b48201496e39c58e3e92eca022afb055155f158ff6b8fcad884f`. Rust/cargo 1.100.1, Windows
  10.0.26300.0, source manifest `3f37798b654e8be6b638d20e61347602b96ad571bfcd0d61d5526ce265299814`.
  Subsequent integration of `edecc6c` brings only reviewed status/proposal documentation; source, test,
  configuration and dependency inputs remain identical. Captured passing output does not expose a new numeric
  peak. The first 4,218,912-byte result stays bound to `00237aa`; formal A4 requires this change's Windows CI.
  PR #29 head `edecc6c13181020c04cbbb3f9a00004c6df033fd` is published with verbatim independent review
  (comment 7542232531); Windows CI run 48241520661 (number 147) is in progress, Linux passed when observed.
  Neither PR has owner merge approval. No host setting or agent privilege changed.
  At the documentation integration, workspace all-targets Clippy, fmt, licences/sources and product dependency
  bans passed under attached `jobrun` processes. Existing manifest-unused-dependency, unmatched-licence and
  duplicate-crate warnings remain; no dependency was added or changed. The exact administrator whole-suite
  proof above covers identical program/test inputs rather than repeating a successful run.
- 2026-12-09 — Subsequent verification, without changing either pending PR head: O-5 PR #29
  `edecc6c13181020c04cbbb3f9a00004c6df033fd` passed required Windows `ci` and Linux in run 48241520661 (147),
  attempt 1, pull_request. WAL PR #30 `fdcb32bbe74d2063159cf82ade93c70db7304168` passed both in run
  48242599906 (148), attempt 1. The latter Windows job passed the physical A4 assertion and four fixture checks;
  A4(a) proof is established for the pinned workload/build, not arbitrary inputs or formal latency. The owner's
  corrected WAL administrator run at `ea02450` passed 314/0/3, confinement 6, verified source, removed staging and
  overall 0. Both current-head independent reports end 0 open findings; neither PR has owner merge approval.
- 2026-12-09 — Owner chose "1. A1 판정 신뢰성 → 큐 안정성 순서로 진행하겠다." (A1 verdict reliability,
  then watcher queue stability). Work is isolated from PR #29/#30 on a local branch from `edecc6c`. The
  [A1 repair plan](a1-verdict-plan.md) at `85c04e7` received three adversarial findings: uncovered diagnostics
  polluted whole-language totals; a failing eligible kind could hide behind a passing whole; publishing before
  the dependency landed would include unrelated changes. All were resolved in plan `52c7157`; supplemental
  independent review ended **0 open findings** before implementation. The review confirms enforcement of existing
  A1 requirements needs no intent/spec/plan amendment. This does not approve the separate queue/settings contracts.
- 2026-12-09 — Retained A1 regressions at `b1c9ae15ed1c5448bdb02d92db38b7951ac11641`: both real language
  commands printed the expected precision failure, wrote 11 wrong-resolved plus 11 missed records, yet exited
  successfully; duplicate IDs were accepted. All three process tests failed for those assertions. A separate
  regression failed when 11 outside-A1 resolutions changed a perfect 1,000-edge whole to 1,011 / precision 0.9891.
  The initial generated-fixture preflight had missing Rust crate metadata and an incorrect diagnostic-record count;
  its source/output/roots remain. Only that new synthetic fixture was corrected, based on actual comparator output.
  No product rule, golden, corpus pin or gate was changed to obtain a passing result.
- 2026-12-09 — This commit's A1 implementation returns typed report text and an aggregate of every applicable
  existing check. Both CLI commands write report/mismatches before a gate error; duplicate IDs fail before work.
  Uncovered diagnostics remain separately visible and are excluded from whole metrics as the existing covered-site
  contract requires. Windows ordinary-token `cargo test -p provemap-eval --locked` passes **51 unit + 4 process
  tests**, including every gate, inclusive boundaries, both whole/kind failure directions, report-only small kinds,
  empty results/IDs, uncovered diagnostics and both language commands. Successful process fixtures are removed;
  red/preflight evidence stays under ignored target/tmp. Workspace all-targets Clippy, fmt, licences/sources and
  product dependency bans pass under attached jobrun commands. Existing dependency warnings remain. No dependency,
  engine source, CI configuration or approved contract record changed. Pinned corpus comparisons, changed-source
  administrator whole suite, exact-head implementation review and publication/CI are still pending.
- 2026-12-09 — Exact A1 source `4d8c5a62da7e6b6ff6a5332e2962133def9d3cea` received independent implementation
  review **0 open findings**. On Windows 11 `10.0.26300.0`, ordinary token, Rust/cargo 1.100.1, attached
  `jobrun --timeout 900 -- cargo build --release -p provemap-eval --locked -j 4` passed. Executable SHA-256
  `1401b8276c0dae2033005012b0dc1fb017d4e5bb3fa19f80a7de3d2eace82f1a`. Fresh release `a1-rust` on the same
  12 development IDs and `a1-typescript` on the same 10 IDs recorded above, with unchanged default goldens/kinds,
  manifest pins and verified existing trees, both exit 0 and all applicable printed gates hold. Rust: 22,214
  resolved, displayed precision 1.0000, recall 0.8427, coverage 0.9890. TypeScript: 183,842 resolved, displayed
  precision 1.0000, recall 0.7907, coverage 0.8925. Both report zero uncovered resolved sites. The new strict verdict
  agrees with the retained reports; these are correctness comparisons, not formal performance measurements.
  Rust log SHA-256 `183d46f74b021c6c568c1bd97f06ae6d5c5fb3f1819662a33161a35fcd446268`; TypeScript log
  `811c8d4673caed4ad267a731026b93d3ca778eb6802c996194531e1c974ed49c`.
  A fresh administrator snapshot of `4d8c5a6` has 109 source files, 25 directories and independent artifact audit
  **0 open findings** across Git, ZIP, manifest and disk, including only the expected Cargo.lock checkout
  normalization. ZIP SHA-256 `f5dbcefdd402114995d852265b650a497502b7ae503fceaf01540cd7c442006c`, manifest
  `d23f0e31b0b37b96b6c7addc3209979e03ca3d4c8763f181a92585c43e89763d`, unchanged reviewed helper
  `d8a0e1411712c9c54adb71947e96f54cb78b2e340f9d6b0c0858defd8a6611dd`. The owner received the hash-pinned
  fresh-session execution command; no result exists at this observation. Later changes are documentation only.
- 2026-12-09 — The owner completed the `4d8c5a62da7e6b6ff6a5332e2962133def9d3cea` administrator validation.
  Directly inspected its context/result/logs: 14 workspace summaries total **320 passed, 0 failed, 3 existing
  ignored diagnostics**; separate confinement **6 passed**. All four new real-CLI regressions and the uncovered
  aggregation regression passed. Both commands exit 0, source verification true, cleanup removed/no error,
  overall 0 at `08:00:30.3600288Z`; the protected stage is absent and no error file exists. The context identifies
  the exact source and reviewed manifest `d23f0e31...`, elevated token and Windows `10.0.26300.0`.
  Result SHA-256 `968247e0d9fb60ca0709590f14569297ade6b723a41b037c6fe50425c85c2cdd`, workspace log
  `7eb34d4b57ab83f442b1215a85bfbc3bc17ce3f0be549299cde73e6e60a9e0d8`, confinement log
  `ac58f499c5dab653efb8fe4d8cdf5d0dc6570fe93f1c19fa688fa006ba88b1c9`. Later commits change status only.
  No engine source, configuration, dependency, corpus/golden or test input drift. No further administrator run
  is requested for these unchanged inputs. Publication still waits for PR #29; no merge approval is inferred.
- 2026-12-09 — Owner: "둘다 추천대로 진행한다" (proceed with both recommended selections), answering the
  explicit PR #29 merge and queue revision 13 approval questions. PR #29 approval covers only
  `edecc6c13181020c04cbbb3f9a00004c6df033fd`; queue approval binds exact proposal
  `53b76480acd72297fd12eb536143e101ddde95bb` followed by applied-record independent review before code. Neither
  approves PR #30 or a future A1 PR merge. The quote/date/head are recorded on PR #29 (comment 7545036542).
  Rechecked protection, current-head CI 147, latest independent review 0 findings, threads and merge impact;
  PR #29 merged via `--merge --match-head-commit` as `fa82c6ff53abfc028f692799c4b83a8a94508a19`.
  This branch integrated that main commit; source/config/dependency/test/evaluation inputs remain byte-identical
  to tested `4d8c5a6`. The main diff now contains only this A1 repair and evidence. No repeated success run is needed.

- 2026-12-09 — Owner: "PR #31의 현재 head c0cf91b의 merge commit 병합을 승인한다 (추천)" (approve a
  merge-commit merge of PR #31 at current head c0cf91b), answering the question naming full head
  `c0cf91bfe48ce200d9737b0df526498c4cba0efa`. Protection, current-head Windows/Linux CI 150
  (run 48262077356, attempt 1, pull_request), independent 0-open-finding review and threads were rechecked.
  Quote/date/full head are in PR comment 7545742026; conditional merge completed as
  `e5f6b477633a1ca6cc22b5e7c6fa5135d6be519a`. Queue record history now includes that main merge without
  program/test drift. No PR #30 or queue-PR merge approval is inferred.
- 2026-12-09 — Approved queue records at `585e7ab` and combined baseline
  `fa752a39d428026e9cfb57a501f8b81adb7ee4c8` each passed independent review with 0 open findings before code.
  Initial source `f6990710153d5755dfe8870baf4453e68e0ef0a4` passed the retained Windows engine slice
  (124 passed, 3 existing ignored), evaluator 55, final stricter store slice 25, Clippy and deny. Its original
  startup fixture could recreate the directory; corrected archived-BASE fixture, not that original, is the valid
  stale-hash negative control. Resource samples belong to an earlier candidate and establish no memory/leak gate.
  A reported fmt result lacks retained invocation in the designated evidence and remains unproven pending capture.
  Three independent read-only reviews identified 7 source findings: postponed BUSY deadline, lost root-registration
  coverage, long-recovery FIFO starvation, doubled watch-only path copies in a promoted stat sweep, SQLite
  admission side effects, nonexact/ambiguous component matching, and metadata admission across two snapshots.
  Required proof also needs requested queued freshness, actual post-cut loss transfer and unlocked/continuous-input
  retry timing. Bounded regressions/corrections continue; no readiness or full administrator/corpus/CI pass is claimed.
- 2026-12-09 — Side-effect-free admission remains S1 / NEEDS_DECISION. Static pinned-source audit rejects a simple
  `readonly_shm=1`/no-checkpoint combination: Windows can create sidecars, same-process SHM mappings are shared,
  and a retained readonly mapping may block a later writer. Separate probes or immutable presence checks alone
  do not close the lifetime/concurrency gaps. The approved pre-meta Reader 'without writing' clause remains binding.
  The owner was asked to select a design direction: prepare an explicit minimal revision allowing normal SQLite
  sidecar housekeeping while preserving existing DB/WAL contents and prohibiting pre-admission init/reset, or
  retain strict no-write and design/audit a separate VFS boundary. No answer or exact revision approval is assumed.
  S1 regressions remain ordinary failing tests until resolved; other corrections continue independently.
- 2026-12-09 — The separate WAL PR #30 integrates merged main as
  `f40e9ecc5e49171281b377eba8b6b7f0152bde81`. Only status conflicted; observer/stress input bytes match prior
  `fdcb32b`, inherited A1 matches main. Independent integration review has 0 open findings (comment 7546485654),
  Windows all-target Clippy/fmt and scoped private-pattern scan pass. CI 152 (run 48270542679, attempt 1,
  pull_request) is in progress. Prior CI 148/admin proof remains attached to its original source; no new combined
  administrator suite is claimed. PR #30 remains unapproved for merge.
- 2026-12-09 — The next task-local administrator helper v3 retains staging whenever validation fails or does not
  complete, even when source verification ran before a later exception. AST-extracted cleanup predicate checks
  retained the v2/c733 negative controls and pass all 8 cases at helper SHA-256
  `2f846eabf6bf4324e9c74de19347205f0704908c3d199f168b468c0a52a54f7d`; native helper bytes are unchanged.
  Independent static review has 0 open findings. No full v3 helper body or native administrator run has executed.
  No old successful artifact was replaced, no blocked cleanup retried, and no host setting or privilege changed.
- 2026-12-09 — Owner selected "SQLite 표준 동작에 맞춘 최소 개정안 준비 (추천)" (prepare the minimal amendment
  aligned with SQLite's standard behavior), explicitly choosing design/review preparation that preserves existing
  DB/WAL contents and label, forbids pre-admission init/reset and permits SQLite SHM bookkeeping/needed sidecars.
  The question explicitly reserves exact-commit approval and applied-record independent review before implementation.
  Proposed [revision 14](watch-store-admission-revision14.md) supplies the intended intent/spec/plan/architecture/
  contract amendments, coherent read-only admission and old/new preservation assertions. Revision 13 remains unchanged.
  Partial correction `46461e5e8a118b1706f5436a197b339fd31fd4a0` resolves reviewed watcher source W1-W4 and snapshot
  S3. Follow-up review still finds the S2 RTRIM-key conflict and an E3 after-loss continuous-input timing proof gap;
  both are in a final bounded correction. S1's two ordinary failure tests remain tracked and RED, not ignored or removed.
- 2026-12-09 — Final bounded partial source `b888897c5f56351288a625c056c3d13cee70bd67` resolves the RTRIM
  component-key conflict and the after-loss continuous-input retry proof. Independent source follow-up confirms
  W1-W4, S2/S3 and E1-E4, with S1 still explicitly open. The full store target ran once: 27 passed and exactly
  the 2 unchanged ordinary S1 tests failed, 0 ignored. Focused engine 108 passed (3 existing ignored), final
  watch_queue 10 and evaluator 55 passed, as did exact-source fmt/Clippy; dependency checks reuse unchanged inputs.
  Source is not ready for administrator/full/corpus/PR gates until S1 is resolved under an approved contract.
  Revision-14 design audit found first-query WAL deletion for zero/absent main and rollback-journal-only pristine
  misclassification. The proposal now refuses those layouts before SQLite, preserves the explicitly admitted O-5
  reset continuation, adds the fifth artifact and tests, and checks probe close before RW/reset. Its final wording
  also reconciles the canonical admission table/proof updates and Reader/refused-Writer versus admitted-Writer cases.
- 2026-12-09 — Owner: "PR #31의 현재 head c0cf91b의 merge commit 병합을 승인한다 (추천)" (approve the
  merge-commit merge of PR #31 at current head c0cf91b), in response to the question naming full head
  `c0cf91bfe48ce200d9737b0df526498c4cba0efa`. Refreshed head/base/protection, Windows and Linux CI 150
  (run 48262077356, attempt 1, pull_request), exact-head independent review with 0 open findings and threads;
  quote/date/full head recorded in PR comment 7545742026. Conditional merge completed as
  `e5f6b477633a1ca6cc22b5e7c6fa5135d6be519a`. This does not approve PR #30 or the queue PR.
  This separate WAL branch merges that main history: only this status file conflicted, and both histories are
  retained. The WAL observer/support/stress files are unchanged from `fdcb32b`; A1 program/test/architecture inputs
  are inherited unchanged from reviewed `c0cf91b`. Existing source-bound administrator successes are retained,
  not presented as a newly executed combined whole suite. The new combined head requires independent integration
  review and named-head CI; CI 148 remains attached to the earlier WAL head. No success was rerun to change a verdict.

- 2026-12-09 — Owner: "둘다 추천대로 진행한다." (proceed with both recommended selections), answering the two
  current UI choices: approve exact admission revision-14 proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae`
  for record application/independent review then S1 implementation, and approve PR #30 merge commit at exact head
  `f40e9ecc5e49171281b377eba8b6b7f0152bde81`. This binds the separate independent design READY to that exact
  proposal, with two independent exact-head design reviews at 0 open findings. It is distinct from the earlier
  PR #29/revision-13 two-selection approval. Proposal SHA-256 before approval metadata changes:
  `4cfeaab0eae631d0d02ef02a65fd68b4cbc6e3aa732b8c0302b2f31170aef904`.
  Rechecked PR #30 head/main, required Windows ci and Linux CI 152 (run 48270542679, attempt 1, pull_request /
  .github/workflows/ci.yml), latest independent report 0 open findings, no threads, enforced administrator protection
  and merge tree equal to reviewed head. Quote/date/full head recorded in PR comment 7547775415, then conditional
  merge completed as `51e5c109c6d4d1a12970de01b98523560cb925fb`. Windows checkout
  `912151dce05d8649980ea7a8f6c51549a2fd6b5b` records 325 passed, 0 failed, 3 existing ignored, including physical A4
  and four fixture checks; the A2/mutation steps also passed. CI log SHA-256
  `02b9fb7c5a1bfefa7ad35dc89dca16e2daf7e583ec048eb69e695413d84360ba`. Numeric prior peaks retain old attribution.
  This records approval and merge, not a new combined local administrator run or universal WAL/performance claim.
- 2026-12-09 — This records branch integrated merged WAL main; only status conflicted, both parents' historical
  entries were retained, and observer/evaluator inputs match main. Applied approved revision 14 to intent/spec/plan,
  architecture section 14 and the queue contract, including the fifth journal artifact, orphan-layout refusals,
  admitted O-5 reset exception and guarded-RO sidecar boundary. Only title/approval metadata changed in the complete
  amendment; its approved normative body is unchanged. Independent applied-record review is pending; S1 code has
  not started. Existing ordinary S1 failures remain in partial source b888897. Queue-PR merge, host changes, held-out
  execution and formal timing receive no authorization from these selections. Stage remains in progress.

- 2026-12-09 — Applied-record revision-14 head `e4d876fec23c6fa78ae3cdbeb1bdfeea71c1abea` passed independent
  post-approval audit with 0 open findings. Integration `6a334398502add6ea4dc56b453fb9fff0cd6bb8a` preserves
  partial queue engine/eval source b888897, merged-main WAL assertions and all approved records, independently 0.
  S1 implementation then proceeded under that approved boundary. Source 064d94a passed store 33, physical WAL 5,
  engine focused 110 and eval 55, but independent review found Windows requested-RW fallback and a no-open proof
  gap. The native readonly-main RED was reproduced on 064d94a, with original bytes/attributes retained. Source
  e9aadb4 checks actual main mode before schema and returns PermissionDenied; it proves reader access, persistent
  bytes, no reset, lease release and same-epoch write after restoration. This does not certify future WAL/SHM
  permissions. It passed engine 150 (3 existing ignored), including store 34 and physical WAL 5, and eval 55.
  Final source `e068e54c4866602347f5116109c6abd9b0f6b66c` changes only the no-open fixture to include both empty
  and nonempty WAL at every applicable forbidden layout, in fresh directories. Both public roles attempt zero
  SQLite opens; the positive control opens once per role. Exact-head lib 53 (1 existing ignored), fmt and
  workspace all-target Clippy pass. Broader successes remain attributed to the unchanged-runtime e9aadb4 parent.
  Independent exact-head source and evidence reviews end with 0 open findings. Dependency/deny inputs are unchanged.
  The physical WAL workload, native-open counts and strict limit remain intact; its error formatter only gains
  the four missing sanitized queue-error category arms needed after integration.
- 2026-12-09 — Failure evidence distinguishes the original strict no-sidecar requirement from revision 14. Those
  old tests/source/logs remain archived; only the owner-approved existing-main coordination expectations change.
  The first hot-journal negative lost original journal bytes when the buggy RW open consumed them; later GREEN
  snapshots are not its input and its SQL recipe is not a byte-identical reconstruction. A new isolated archived
  6a334398 negative retains its own exact pre-action DB/journal and hashes, fails the original assertion with exit
  101, and retains post-attempt absence. No old failure is overwritten or reclassified. The foreign-WAL writer
  input was consumed, while the sibling Reader input preserves the same cloned original main/WAL byte payload.
- 2026-12-09 — Fresh release correctness evaluation at source e068e54, Rust/Cargo 1.100.1, Windows 10.0.26300.0,
  executable SHA-256 `2dd2ec88f6444c52209c538932c4fa843fedfc2e9c501117a7a31eea5460dd31`: fixed 12 Rust and
  10 TypeScript development cohorts pass all 45 applicable A1 checks (20 Rust, 25 TypeScript), uncovered resolved 0.
  Rust resolved 22,214, displayed precision 1.0000, recall 0.8427, coverage 0.9890; TypeScript resolved 183,842,
  precision 1.0000, recall 0.7907, coverage 0.8925. Counts/metrics match prior 4d8c5a6 with the same pins.
  A1 logs SHA-256 `1c8fb5de8e9d05b162f9db27d8b6fba864e30ef2bc75e452c81142ddc3354899` and
  `59a4e4fde3fc2aced0c794ed689fdc489435b076c62f952e4b618551759fe837`. Rust A2 seeds 0-49, jobs 4,
  566 operations all equal independent full builds; log `6a7b2a66e7121a2d0f5bc43dd847b20798a0bd0733e8f5d628573518ef72f1ae`.
  Mutation budget 100 seeds per rule, jobs 4: all six disabled rules detected at first failing seeds 0,0,28,3,4,0;
  log `81572a6fc18c818dcfc58b4d3cc432d8a42ece97436576b2741c2d2a64f49a1f`. This is not 600 executed seeds.
  All four CLI exits are zero. Pinned manifest, kinds and all 22 actual golden hashes were independently checked;
  the evaluation evidence audit has 0 open findings. Result JSON SHA-256
  `89bff63fb8b09a8b61acf780ff8170bb97bf32cb1df07545b431ca47b868fba0`. These concurrent-development runs prove
  correctness for the fixed inputs, not formal timing; no oracle or held-out evaluation ran.
- 2026-12-09 — Frozen v3 administrator source e068e54 has 120 regular source files and independent artifact audit
  0 open findings across Git, ZIP, manifest and disk, with only verified Cargo.lock CRLF normalization. ZIP SHA-256
  `e0a4f5889c3952821e23ad114eb45f5af2e192fab5e62637485759a990b482cd`, manifest
  `912aec9026089187a82f81526149ada253c470723f4e6677a2c4d5dd4f5a1482`, unchanged reviewed v3 helper
  `2f846eabf6bf4324e9c74de19347205f0704908c3d199f168b468c0a52a54f7d`, parser errors 0. The owner received
  its hash-pinned fresh administrator pwsh command under the previously chosen manual validation route. At this
  observation no validation-run directory/context/result exists. The agent did not elevate, alter host settings
  or execute the administrator helper. This handoff update is documentation only; the frozen program/test inputs
  remain e068e54. Required full Windows/confinement still precedes scoped PR publication; current-head CI must
  then pass before merge.

- 2026-12-09 — The owner reported completion of the frozen e068e54 administrator run. Direct context/result/log
  readback and independent completed-proof audit confirm Windows 10.0.26300.0, elevated token, exact source and
  reviewed manifest, rustc 1.100.1 (20ddd0171), Cargo 1.100.1 (3acc79c0c). The 16 workspace summaries total
  376 passed, 0 failed, 3 pre-existing ignored diagnostics, with zero measured/filtered cases; separate confinement
  6 passed. The store 34, watch_queue 10 and physical WAL target 5 all pass. Both command exits are 0,
  source_verified and validation_completed are true, cleanup removed/no error, overall exit 0 at
  2026-12-09T11:10:29.6578446Z. The exact staging path is absent (independent Windows FileNotFound code 2);
  source snapshot 120 files still match the manifest. No error file exists. Result SHA-256
  `2a48f788fba3d750c5b433a3182049b8c3c7b03e36c4f7eadfbc2a607bdb1147`, context
  `0ec097eae1d29757bd7437c3e0836297f630df4e0da7898e709463d3bd5f40e7`, workspace log
  `4e3667d1a6a65b9f373422ecdf54f200330251b2040da8117988f54e744d8491`, confinement log
  `da9a3f745d1f1b4e6be4aeff0f0ff65f70c3e9ffbacb025fc103044b41f23397`. The physical WAL assertion passed;
  successful captured logs expose no new numeric peak. Earlier numeric peaks retain their original source binding.
  This does not certify a universal WAL bound or formal performance. The audit did not re-execute the helper/tests.
  Handoff head 1e61fe1 and this update change status documentation only from validated e068e54; all program,
  tests, dependencies, configuration, corpora and approved normative inputs remain identical. Reuse the actual
  source-bound success rather than repeating a successful full run. Required current-head CI and a future queue
  PR's separate owner merge approval remain open. No unrelated failed/retained scratch input was removed.

- 2026-12-09 — Queue PR #32 was opened at `5292e8fee68677cc5580bbd18da6c966b54d26fc` with the exact-head
  independent report [0 open findings](https://github.com/wotjr1649/provemap/pull/32#issuecomment-7549311145).
  [CI 154, attempt 1](https://github.com/wotjr1649/provemap/actions/runs/48290363789), pull_request/ci.yml,
  passed required Windows ci and Linux. Windows checked out merge f763e56 of that head and main 51e5c10,
  passed 376/0/3 including physical WAL 5, and passed pinned A2/mutation and dependency/source checks. Windows
  log SHA-256 `fb6a788055e5f17927836415e433a221c80ec3d841b8deddb4ff39cca3ae7ee4`. Main protection required
  ci for administrators. Those successful checks preceded the new alias finding; they do not prove its absence.
  After marking ready, automatic review reported short-alias WATCH identity missing in a promoted stat sweep.
  The [inline finding](https://github.com/wotjr1649/provemap/pull/32#discussion_r4855932300) reopened Build;
  the PR body records the hold. No owner approval to merge PR #32 exists.
- 2026-12-09 — Correction 04729a8 preserves two native RED runs on unchanged 5292 and an unchanged refined GREEN
  regression. The initial fixture incorrectly required an unnamed same-stat descendant to be hashed from a
  directory-only event; the refined fixture explicitly names the child through its parent's actual alias, retains
  the original failure, and also fails before the fix. Both original native spellings and copied pre-action hashes
  are retained. Final lib 53/1 ignored, fmt/Clippy pass; same-runtime integration 98/2 ignored, eval 55 and
  native short-name confinement 1 pass. A new positive budget control first used an ingress-impossible single
  nearly 4 MiB path; that failure is retained, with its replacement using 3,952 bounded paths and unchanged limits.
  Ordinary-token full workspace at 04729a8 exits 101: 373 pass, 4 existing confinement symlink failures, 3 existing
  ignored. All four report OS 1314; log SHA-256
  `228ab6820b2766ff196e1765a37fae3016d9d1a0387b4567baeca5405fd2e9a5`.
- 2026-12-09 — Independent 04729a8 review found a no-tilde alias gap and unnecessary long literal-tilde deletion
  recovery. Correction `9e7bb23d6f4a9fb1640bcce31b2b234ddb6045e3` retains native REDs on 047 and the same
  new assertions GREEN: SetFileShortNameW assigns real SHORT.TOY under the ordinary token, and an unreported
  same-stat canary detects the prior unwanted full hash during a long-name rename. No privilege is enabled.
  Final lib 53/1 ignored, fmt/Clippy pass; same-runtime integration 100/2 ignored (including watch_queue 13,
  physical WAL 5 and synthetic differential/mutation), eval 55 and native short-name confinement 1 pass.
  An inherited invalid 9-character short-name fixture MISSING~1.TOY failed the unresolved-name control; the
  preserved failure and patch justify using valid MISSING.TOY with the same assertion and runtime. Independent
  evidence review has 0 open findings and distinguishes a current structural-gate read from full require_ready.
  Release eval build at 9e7 exits 0, but no new fixed corpus command or formal gate was run with that executable.
- 2026-12-09 — Independent source review of 9e7 leaves ordinary short-shaped deletion unresolved: src/foo.rs or
  a.toy can be missing for a normal removal but selects loss/full hashing. That remaining scenario is statically
  traced, not newly executed natively. After two failed production corrections, source edits stop and the task
  returns to Design. [Proposed revision 15](watch-path-identity-revision15.md) compares role-aware stat
  reconciliation, explicit full-recovery permission and a larger native-identity design. It is not approved and
  changes no existing approved record yet. New-source administrator, fixed development and current-head CI gates
  remain open; previous e068/5292 successes retain their original source binding. No new administrator snapshot
  or command is issued while this source finding remains open. Task-owned command sessions and process trees
  have ended; unrelated retained failure inputs are preserved. Other development continues.

- 2026-12-09 — The owner selected direction 1, event-time file-ID feasibility and design, with the exact words
  "추천대로 진행하겠다." ("Proceed as recommended."). The selected UI described analysis of existing dependencies
  and Windows APIs, identity transport/lifetime/support/recovery design and independent review before deciding
  implementation scope. This is not approval of held candidate d2126c0, a backend/schema/dependency change or
  PR #32's merge. Other development continues.
- 2026-12-09 — Static feasibility audits establish that pinned Notify 9.0.0 discards raw FileId/ParentFileId;
  tracker and user_data cannot reconstruct them. File IDs can be reused after deletion, and creation time is
  mutable. A same-handle match is current evidence, not global historical identity. A proposed committed-path
  inventory guard needs pre-classification checking, role-specific targets and explicit queue/read cut proofs.
  The new revision-15 draft records those conditions and a proposed separate stat reason plus format isolation;
  these production interfaces are unapproved and no production code was changed.
- 2026-12-09 — A development-only native probe was independently reviewed before execution. Its first frozen
  native run exits 1 at SetFileInformationByHandle rename with error 87; only same-stat modify completed.
  Context SHA-256 fe0dc9a8453d43c94281be9d7194e725608ab56a56ef965d11486cb5c5b8ec6b,
  result 4a930fafe24aa8c4f055efa4acc24362718e58e91fecc543d366eed6483281d6 and three raw inputs remain retained.
  Its cancellation 995 was failure cleanup, not the dedicated cancel case. A read-only API design audit then
  approved the documented NULL-root/absolute-owned-target call shape; source and raw assertions were retained.
- 2026-12-09 — Independently reviewed probe C# SHA-256
  1cddbb1d35121e4d3d80fe15bc11cf5b2a55cdbddf65abb1b31a445f65cb58a4, wrapper
  8eb365b59c319471ae8f53b79583ecb6723131db2d88485526bb8101655a384f and README
  ab4e2d2d50abd67e903194331021d994dac08709288e4ace14ea1235576cee34 ran once, attached through jobrun timeout
  120, with a fresh non-elevated pwsh. Windows 10.0.26300/PowerShell 7.6.10, local NTFS, 13:15:30.8164164Z to
  13:15:31.4601682Z, exits 0. Same-stat modify, rename, alias rebind with A/B pins, delete with A pin and dedicated
  pending cancellation all complete. Independent raw decoding verifies five native batches/six records and
  seven binary artifacts including valid/truncated parser controls; twenty observed handle identities agree.
  Dedicated cancel observes 996/pending, cancel success, 995/completed. Five capture resources release, zero
  pending captures remain retained; all task-owned process trees end. Fixture retention is deliberate.
  Result SHA-256 3304ec81c037a46d7f71099577e95e5d6d623c97d0dcdeeb35eef448334529f7,
  context 12f3db81756ed788d5699d40fd761522e352c20efc4212a5f0382d21ae19a550,
  execution log e08645c936eb75334fa353809d4465d5b11c220b6381d84cefe73db54937becd;
  independent completed-proof audit ccf63539e418ed4914f209aece78959bb888911ae52a140a78b7d9de5912b7fa has
  0 open evidence findings. Normal-token owned fixtures assume no concurrent adversarial filesystem mutation.
  This proves the local native capability and A/B separation while pinned, not ID reuse safety, production
  backend behavior, all-workload WAL, timing, whole-process leaks or final-source acceptance gates.
- 2026-12-10 — Claude's assessment of progress and direction was reported to the owner in Korean. Findings: the
  P4d and P5–P11 product steps have not started (the `provemap` binary is a 3-line stub; no MCP server); PR #32's open
  alias finding is a regression against main (its comment: "Previously, watcher paths passed through `disk_rel`");
  O-9's observations at `8235403` already exist (typescript-headlessui save-to-committed-reader median 4,618 ms,
  sample p95 12,743 ms, report only) with no follow-up; SetFileShortNameW has needed no privilege since Windows 10
  1903 (Microsoft Learn), so a reduced threat model is rejected. The owner answered the selection UI with
  "2트랙 분리 (추천)" (two tracks: first check with a reproduction on main whether 9e7's residual defects already
  exist there; if so, bring PR #32 to that level and request its gates and merge approval, while revision 15 is
  applied, reviewed and implemented in separate staged pull requests; otherwise fall back to revision 15 as a single
  track) and, for parallel work, "headlessui 지연 진단, O-8/O-10 갱신, 사전 측정 재개" (report-only diagnosis of the
  headlessui latency; refresh of the O-8/O-10 inventory as a proposal only; resume of the 121 unstarted concurrent
  preliminary units, report only, the interrupted unit not retried). With the assessment delivered, the analysis-first
  hold of the same day ends: Track 2 applies the five revision-15 records under the owner's revision-15 approval, with
  independent applied-record review before any revision-15 code. This approves no PR merge, host change or gate
  change. The owner also assigned roles on 2026-12-10: Claude implements; Codex (a separate pane) reviews and audits.
- 2026-12-10 — Track 2: the five revision-15 records were applied on branch `poc/watch-path-identity` (stacked on
  the queue branch) under the owner's revision-15 approval and two-track selection: intent/spec/plan amendment
  sections, architecture section 14 and watch-queue-contract.md (header, supersession paragraph, native metadata
  budget row, proof item 6). The approved proposal file stays byte-for-byte frozen. Independent applied-record review
  (Codex, per the owner's role split) must report 0 open findings before any revision-15 code. No source, dependency,
  host or gate change.
- 2026-12-10 — Independent applied-record review of revision 15 at `e34f7d802379a4ccbf0db1de28076d9333862300`
  (Codex, read-only, base `9c37b78`): PASS, **0 open findings**. The proposal blob and SHA-256 are unchanged; only the
  five owning records and one status Log entry changed. This is not source acceptance, a test result or a merge
  approval. Revision-15 code may now start under the applied records' failure-first and gate requirements.

- 2026-12-10 — Track 1 outcome: stop. Probes reviewed before running by Codex (alias-rebinding v4 SHA-256 `155d1f42…570c8c`,
  removal canary v2 `99fe2d8a…db54151`; 0 open findings each) ran once per source, sequentially, through public consumer
  shims with Coverage::INTACT on main `51e5c10`, PR #32 `5292e8f` and fix `9e7bb23` (Rust 1.100.1, debug, local
  Windows 11, drive C: with 8.3 names; logs and failing fixtures retained outside the repository). Native alias
  rebinding, final READY graph vs independent full build: control StableTildeAlias equal/STALE/equal; AliasMoved and
  LiteralTakesAlias equal on all three; ExistingTakesAlias and IgnoredTakesAlias equal/STALE/equal; ParentAliasMoves
  STALE/STALE/equal. Simulated ordinary removal with an unreported same-stat canary: main and PR #32 left the canary
  untouched for a.toy, src/foo.toy and a long-name control; 9e7 reread it for both 8.3-shaped names (whole-tree recovery
  hash) and not for the control. Independent evidence review (Codex): matrices and the removal-based stop supported, 1
  open interpretation finding — successful rebinding results hold only for the recorded sequences, possibly assisted by
  recovery or alternate names; they do not show the held alias race fixed, nor ParentAliasMoves fixed by identity.
  9e7's ordinary-removal recovery is a work regression against main, not a pre-existing defect, so under the owner's
  two-track rule PR #32 is not refreshed to 9e7; work continues as the revision-15 single track. ParentAliasMoves
  staleness is a pre-existing main defect, which revision-15 regression 1-3 work must cover.
- 2026-12-10 — Revision 15 stage 1 (plan amendment step 1), test-only commits on `poc/watch-path-identity` under
  the stage-1 plan v3 (SHA-256 `a59792f4d22e84eb9b454260b375b67bd02c918be47a72c174e7ec5ad67ed2bc`; Codex reviews 21,
  22 and 24, the last PASS with 0 open findings). Production source stays equal to `9e7bb23`. Each new test ran once
  after its commit (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300, jobrun, `--locked`); fixtures under %TEMP%
  on drive C:, where SetFileShortNameW through owned DELETE + FILE_FLAG_BACKUP_SEMANTICS handles succeeded without
  privilege changes (an empty name removes). Colours, all against unchanged production code:
  - 1.1 `1ed2f01` shared helpers; the moved short-name fixture `custom_short_name_without_tilde_...` GREEN (guard).
  - 1.2 `3395d41` regression 9: admission-only and full-pending rows GREEN (guards); stat-only and zero-named-count
    rows RED (raw minimum reached, snapshot ready).
  - 1.3 `20ae1d2` regression 5 persisted marker: RED (snapshot ready with the marker).
  - 1.4 `9407030` regression 8: schema-3 refusal, schema=4 label, schema-3 default path and pre-SQLite refusal all
    RED on schema 3 (the schema-2 half of the last passed first).
  - 1.5 `3d5ed25` regression 3: short-shaped removal canary RED (watch recovery observed), failed-HEAD deadline RED
    (HEAD "changed" recorded early), Create(File) c.toy RED (no recovery); Both a.toy to b.toy, long-name rename and
    olddir to newdir GREEN (guards, as allowed); long directory target GREEN although predicted RED: its child is a new
    path to the store, so 9e7 reads it whatever its stat. Kept unchanged as a guard.
  - 1.6 `c6ca74e` regression 6: HEAD alias, aliased-parent deletion, unresolvable parent, unrelated old path and
    the crate-private nested marker/.gitignore rows RED; lexical HEAD deletion GREEN (guard). Three fixtures failed
    in setup, not behaviour: `other` and `notgit` already had 8.3-valid long names, so SetFileShortNameW left no
    distinct alias. Fix `6606e66` renames those directories only; the INFO alias, other-entry and both-ways rows
    then ran once each, RED.
  - 1.7 `b81c3fc` regression 1, four isolated name-only rebinding rows RED (A's same-stat bytes not reread),
    regression 11 name-only fallback RED (no full recovery).
  - 1.8 `bcbcb2c` regression 5: BUSY transfer RED (watch recovery observed), no-version clear RED (a version was
    published); unrelated long-name edit GREEN although predicted RED: with the package scan failing, 9e7 keeps watch
    recovery pending, which already leaves raw read_min unreached and current readers pending, and it never clears
    the stat marker it does not read. Kept unchanged.
  - 1.9 `96bb9fa` regression 2 replace/remove native rows: structural RED only (no such table: native_ids).
  Whole-workspace `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` passed at `96bb9fa`.
  Logs, their SHA-256 and deviations (the 1.6 fixture fix; the resolution-hook method for observing recovery;
  narrowed BUSY-barrier and lexical-HEAD assertions; the TypeScript fixture for the package-scan row) are kept
  outside the repository with the stage-1 ledger. Static predictions remain predictions; nothing here is a stage-2
  result, review or merge approval.
- 2026-12-10 — Revision 15 stage 1, corrections after Codex review 27 (HOLD, findings F1–F6 on the stage-1 test
  oracles), test-only commits on `poc/watch-path-identity` under correction delta v4 r2 (SHA-256
  `81949cc6b2acd664091570e0dd70d1767316357778393bb2b4b6efadbc96cec3`; Codex reviews 29, 31 and 33, the last with 0
  open findings). Production source stays equal to `9e7bb23`: every source change is a `#[cfg(test)]` addition or a
  test module. Each new, moved or changed case ran once at its commit (Rust 1.100.1, debug, local Windows 11 Pro
  10.0.26300, jobrun, `--locked`). The earlier results keep their recorded meaning, with these qualifications from
  review 27:
  - The 1.7 name-only fallback failure (5.17 s) is observer-inconclusive, not RED: its fixture had no resolution site
    for the observer.
  - The 1.8 package-scan GREEN holds only for that add-under-failed-startup input, gated by the coexisting full-recovery
    marker.
  - Polled "no recovery" checks only detect presence.
  - Combined tests proved only their first failing branch.
  - Several failing native fixtures were deleted before their assertions and are lost.

  Corrections:
  - 1.11 `be4d25b` test-only watch trace (S-W: batch absorption, loss marks, attempts, post-COMMIT writes, both HEAD
    reads, waits); self-check GREEN. N2 `29e51df` bounds each trace observation by one deadline: its self-check failed
    once on a mislabelled timeout reason; fix `ae2affb`, then GREEN.
  - 1.12 `f3ff1ce` run-unique fixtures kept until assertions pass, with an evidence file; combined control-parent and
    nested-alias tests split per case. The four isolated rebinding rows, HEAD alias, INFO alias, nested marker and
    .gitignore halves each ran once to keep their inputs: all RED as before. The .gitignore branch is observed alone
    for the first time.
  - 1.13 `6763b03` recovery observer reports Recovering, OrdinaryFirst or Inconclusive and checks for a resolution
    site.
    - Control parts (aliased parent, different entry, git→other, other→git, unresolvable parent) are RED on their HEAD
      assertion, before the observer is reached.
    - Create(File) target RED (OrdinaryFirst). Rename and directory targets GREEN (Recovering).
    - The name-only fallback moved crate-private: RED (alias batch absorbed as signals, no recovery attempt).
    - New traced twins RED: short-shaped removals took the full-recovery route; an unrelated old path took it too.
  - 1.14 `0ba2d11` traced BUSY stat transfer: RED, because the removal was absorbed as a watch loss. The 1.8 BUSY
    integration test stays as weaker coverage.
  - 1.15 `7d74169` no-version stat clear moved crate-private, its integration copy removed: RED, because gone.toy was
    absorbed as a watch loss.
  - 1.16 `1a5ed4a` lexical HEAD retry across unrelated stat work: RED although predicted GUARD. The unrelated
    long-name removal attempt read the failing HEAD (Start, Io), because 9e7 clears its observed-HEAD flag after every
    committed attempt. Kept as observed.
  - 1.17 `0f174d6` edit of an indexed unrelated long-name file after a package-scan failure: RED, because the
    unaliased removal completed as ordinary named work with no stat transfer.

  Clippy `-D warnings` and `cargo fmt --check` passed before each commit. Failing fixtures, evidence files, logs and
  their SHA-256 stay outside the repository with the stage-1 ledger. Observer-inconclusive results, if any later
  occur, are kept apart from behavioural REDs. This records results only: no review of 1.13–1.18 yet, no stage-1
  acceptance and no stage-2 change.
- 2026-12-10 — Revision 15 stage 1, Codex review 35 of 1.13–1.18: F1–F4 and F6 of review 27 close for the corrected
  tests; F5 stayed open because the retryable-parse state was compared only after the loop stopped, not at the held
  edit commit. Test-only fix `05342cb`: the indexed long-name edit regression now reads failed inputs, retryable parses
  by path and the retryable flag in one snapshot while the edit commit is held and requires them to equal the pre-edit
  state; the later comparison stays. Its one run at `05342cb` (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300,
  jobrun, `--locked`) is RED at the same first mismatch as at `0f174d6` (the unaliased removal completed as ordinary
  named work with no stat transfer), so the held comparison is not yet reached on this baseline. Clippy `-D warnings`
  and `cargo fmt --check` passed at `05342cb`, logs kept with the stage-1 ledger. The 1.17 result at `0f174d6` stays as
  recorded. This records results only: the fix awaits review; no stage-1 completion or acceptance and no stage-2
  change.

- 2026-12-10 — Independent review of the F5 follow-up `05342cb` and its record `13a6e01` (Codex, read-only): F5 RESOLVED,
  **0 open findings** in the reviewed stage-1 sequence. Stage 1 (the failure-first regression package: original stage-1 test
  commits, S-W trace and fixture support, corrections 1.11–1.18 and the F5 follow-up) may be presented to the owner as
  complete pending acceptance. Production behaviour remains the 9e7bb23 baseline; corrected set 13 behavioural RED and 2
  GREEN, plus the F5 follow-up RED at the same first mismatch; later assertions in failing tests are not reported as executed;
  input-preservation limits stay disclosed. Not established: any stage 2–6 behaviour, a green suite, gates or merge readiness.
- 2026-12-10 — Revision 15 stage 1, corrections after adversarial review 37 (HOLD: Claude B1, B2 and Codex A1, A2
  blocking, N1–N12 non-blocking) under plans r3 and r4 (Codex plan reviews 38 HOLD, 39 PASS). Test-only commits on
  `poc/watch-path-identity`; production behaviour stays the 9e7bb23 baseline:
  - `4e9fcbd` trace oracles. The unrelated short-shaped removal twin drops its ordinary sentinel and ends at the
    removal's held covering commit, or at a forbidden full-route or HEAD event; missing coverage is observer-inconclusive
    and the failed-HEAD debt must be kept. One full-route predicate matches loss marks, committed queue overflow (not BUSY
    registration), recovery attempts and commits that set the full marker, with a predicate self-check. Held stat writes
    read the full marker in the twins, BUSY, no-version and indexed-edit tests. The indexed-edit test takes only the
    commit holding the edit and fails behaviourally at a quiet wait without it. The BUSY test ends its locked window at
    the next wait.
  - `eacd3c9` integration tests. The two failed-HEAD removal tests drop their ordinary sentinel and cut at the removal's
    own publication. An expired observer hold now sends a second arrival, read after the marker, so the observer reports
    Inconclusive, and `conclusive()` keeps observer misses out of product assertions; a focused test proves the notice.
    The HEAD-alias oracle accepts known absence or a permanent refusal, not a read value or I/O. Windows-only constants
    are gated.
  - `fb2d50c` the nested-marker and .gitignore parent-alias tests require a refusal (`Skipped`); unused `file_id`
    removed. `a8990f4` fixes the one clippy error in the new expiry test.

  One run per changed case at its last changing commit (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300, jobrun,
  `--locked`): predicate self-check GREEN; removal twin RED at the full route (Lost, then LossMarked); short-shaped
  removal twin, BUSY, no-version and indexed edit RED at their earlier first mismatches; both integration removal cuts
  RED, recording HEAD "changed" with no sentinel input; create target RED (OrdinaryFirst); rename and directory targets
  GREEN; the five control parts RED at their HEAD assertion; HEAD alias RED (`Ok(Some("aliased"))`); the two 9e7
  pausing-hook tests GREEN; the expiry test GREEN at `eacd3c9` and `a8990f4`; nested marker and .gitignore RED
  (`Ignored`). Clippy `-D warnings` failed once at `fb2d50c` (kept) and passed with `cargo fmt --check` at
  `a8990f4`. Logs, SHA-256 and retained failing fixtures stay with the stage-1 ledger.

  Corrections to earlier records: the integration REDs at 1.5 and 1.6 are unseparable between the removal's recovery
  and the sentinel's ordinary attempt; the nested-marker and .gitignore REDs are refusal-versus-ignore observations; the
  "13 behavioural RED and 2 GREEN" count covered 1.13–1.17 only, apart from the 8 preservation reruns at 1.12 and the
  trace self-checks.

  Obligations carried to later stages, each failure-first before the code it covers:
  - Stage 2–6 coverage not yet exercised: regressions 4, 7 and 10; regression 2 beyond its two structural REDs; the
    native and simulated rows of 1, 3 and 5 (final-cut loss, restart); schema-4 init, reset and corruption of 8; the
    live-producer half of 11.
  - Stage 4: the commit that first emits `StatTransfer`/`StatCleared` adds a trace self-check, and every new writer of
    either watch marker emits a traced event; a byte-read counter proves no bytes before the alias refusals (nested
    marker, .gitignore, control reads); name the HEAD-alias outcome chosen; a same-stat directory-target regression (an
    existing child rewritten with the same stat); `AttemptStarted` uses the same `retry_head`/`sweep` values passed to
    `run_attempt`.
  - Stage 3: ingress compaction keeps one `Absorbed` per send or updates `settled(n)` under review.
  - Stage 5: the first `ci` run on windows-2025 must show the 8.3 alias setup succeeding; a setup failure there goes to
    the owner and is never skipped.
  - Disclosed, unchanged: the polled `recovery_sampled` detectors and the 300 ms BUSY sleep in the integration tests
    are corroboration; the trace tests are primary.

  Review 37's HOLD stays until a follow-up review of this code and evidence. No stage-1 completion or acceptance, and no
  stage-2 change.
- 2026-12-10 — Revision 15 stage 1, second adversarial round (review 40: Codex C1 blocking; Claude M1, L1–L3, I1–I3
  non-blocking). Test-only commits on `poc/watch-path-identity`; production behaviour stays the 9e7bb23 baseline:
  - `d9b2240` the indexed-edit regression waits, after its committed stat transfer, for the loop's next quiet wait and
    requires stat health and the package failure to stay pending there before it writes the edit, so no in-flight stat
    attempt can read the edit's bytes before its event is absorbed (C1). The removal twin observes past its covering
    commit to the first idle wait, so a HEAD read right after the stat work is seen (M1).
  - `6a76255` the two failed-HEAD removal integration tests require `removeda` to be indexed before the removal (L1) and
    read HEAD 1 s after the removal is visible, past the debounce of a follow-up attempt (M1, corroboration only).

  One run per changed case at `d9b2240` or `6a76255` (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300, jobrun,
  `--locked`), all RED at their earlier first mismatch: the indexed edit at its removal step (no stat transfer, so the
  new boundary is not reached on this baseline); the removal twin at the full route (Lost, then LossMarked); both
  integration removal tests at HEAD "changed". Clippy `-D warnings` and `cargo fmt --check` passed at `6a76255`. The
  obligations carried to later stages now sit in Open items O-12, with three added: regression 3's Unicode/case-only
  rename, same-name replacement and atomic retirement; regression 6's excluded churn, ignore/package inputs and
  refused/IO/placeholder paths; a stage-4 `StatTransfer { busy: true }` emission for the BUSY regression (L2). Ledger
  wording on run binding corrected (L3). Review 37's HOLD stays until a follow-up review of this code and evidence; no
  stage-1 completion or acceptance and no stage-2 change.
- 2026-12-10 — Revision 15 stage 1, third adversarial round (review 41: Codex C1 and C2 blocking, M1 scope; Claude
  N1–N4 non-blocking). Test-only commit `2132217` on `poc/watch-path-identity`; production behaviour stays the 9e7bb23
  baseline:
  - C1: the indexed-edit regression now holds the loop's next wait after its committed stat transfer, through the
    existing test tracer, and writes and sends the edit while that wait is held. The worker is then about to receive
    with no attempt in flight, so it absorbs the edit before any attempt can read the edit's bytes. No quiet or empty
    queue is required at the boundary. The earlier Log claim that the quiet wait at `d9b2240` excluded an in-flight
    stat pass was too strong: that wait was not held.
  - C2: the removal twin checks the removal, the stat clear, HEAD "original", its failed-HEAD debt and the old canary at
    every held commit after the covering one, up to the first idle wait. Extra commits are allowed; a later commit that
    loses one of these fails.

  One run per changed case at `2132217` (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300, jobrun, `--locked`),
  both RED at their earlier first mismatch: the indexed edit at its removal step (no stat transfer, so the boundary and
  edit phases are not reached); the removal twin at the full route (Lost, then LossMarked). Clippy `-D warnings` and
  `cargo fmt --check` passed at `2132217`. O-12 now also records the never-executed branches, the finite observation
  windows, the missing wake time in `Waiting` and the stage-4 scheduling self-check (M1, N1, N2, N4). Review 37's HOLD
  stays until a follow-up review of this code and evidence; no stage-1 completion or acceptance and no stage-2 change.
- 2026-12-10 — Revision 15 stage 1 gate passed. The owner's condition, in the owner's words in this session: "문제가 없는지
  적대적 검토, 리뷰 하고 문제 없으면 다음단계 진행한다." ("Run an adversarial review and a review for problems; if there are
  none, proceed to the next stage."). The fourth adversarial round at head `305361f` found 0 blocking findings in both
  reviews: `.scratch/reviews/42-adversarial-stage1-r4-codex.md` and `.scratch/reviews/42-adversarial-stage1-r4-claude.md`
  (outside the repository). Their non-blocking items are added to O-12; the Codex review's declared observation limits
  were already there. Stage 2 (store/schema 4) starts with a plan for Codex review. This records the gate only: Stage is
  not done, no approval entry changes, and no stage-2 code exists yet.
- 2026-12-10 — Revision 15 delivery and native_ids cost decided by the owner in this session (selections in a
  question from the coordinating agent): delivery "6단계 후 PR 하나 (추천)" ("one PR after stage 6 (recommended)"),
  so the stages reach `main` as one pull request from `poc/watch-path-identity` after stage 6, with no stage-2 pull
  request; native_ids cost "큰 입력·새 한도 추가" ("large input and a new limit"), so stage 6 adds a separately defined
  representative path-count input and a new owner-set acceptance limit on native_ids overhead, measured through the
  real identity-producing path. Before that formal run a record fixes the input's path count and shape, the metric,
  the comparison basis, the numeric limit and the frozen inputs, commit, tool versions and Windows venue; the numbers
  are owner decisions still open. The 64 MiB checkpoint trigger, the 256 MiB WAL gate and the original and
  metadata-only workloads are unchanged. Stage-2 plan v3 (outside the repository) carries both; no stage-2 code
  exists yet, Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 2 (store, schema component 4) implemented per stage-2 plan v3 (outside the repository,
  SHA-256 `b2ecc32b…3456`; Codex review 45 PASS), local commits `704067d`..`04c9f76` on `poc/watch-path-identity`:
  schema component 4 with its own label and engine directory (explicit schema-2/3 directories refused before SQLite, as
  before, by the label check); `native_ids` with `path` as a foreign key to `files(path)` ON DELETE CASCADE, enforced on
  every writer connection; `native_debt` tuples merged or collapsed at registration and dropped with their watch origin;
  `watch_stat_pending` read as effective health by completion, `current_health`, `read_fresh` and the raw minimum read;
  metadata-only commits that report the current version for the existing checkpoint protocol; architecture.md §5 updated.
  No production path writes native rows, tuples or the stat marker yet. One run per changed case at its last-changing
  commit (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300, non-elevated, jobrun, `--locked`): each RED and GREEN
  came where the plan's §4 predicted, except that the four 64 MiB metadata-only checkpoint rows first failed in fixture
  setup and were fixed in `a4fa758` before their RED, and one new test turned GREEN at `7645f79` rather than `2326be9` because it also uses the metadata commit. Clippy
  `-D warnings` and `cargo fmt --check` passed at `04c9f76`. The diagnostic `cargo test --workspace --locked
  --no-fail-fast` at `04c9f76` (run twice: the first run's tool output was truncated, so it was captured to a file) exits
  101 with the stage-1 REDs unchanged plus the administrator-only `tests/confine.rs` hostile-path rows failing on OS error
  1314 in this non-elevated session; it is diagnostic coverage, not a gate. Existing schema-3 caches stay untouched: the
  first run after the upgrade builds in a new directory and the old directory keeps its disk space. O-12 carries the
  stage-2 interim conditions. No completion or acceptance is claimed; Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 2, review 46 corrections (adversarial reviews by Codex and Claude, outside the repository;
  one blocking finding), local commits `3358b9d`..`a2e3974`: a failing store or queue unit test now keeps its directory with
  an `evidence.txt`, and a failing padded-WAL test also copies its database and WAL before the connections close (B1); the
  failure fixtures of the earlier stage-2 runs were already removed on unwind and are not recoverable, which the stage-2 ledger
  lists with the run logs that remain. An unwitnessed replace now deletes `native_map_valid` every time, so marking the map
  valid earlier in the same transaction cannot survive it (the plan's once-per-transaction latch is removed), and
  `finish_metadata` refuses and rolls back a transaction that replaced or removed facts; each was written as a failing test
  first. The witnessed-replace and contradictory-tuple tests were strengthened, and architecture.md §5 and O-12 wording
  corrected. One file-captured run per changed case (Rust 1.100.1, debug, local Windows 11 Pro 10.0.26300, non-elevated,
  jobrun, `--locked`): the three new tests RED, then GREEN at their fixes; the two strengthened tests GREEN; clippy
  `-D warnings`, `cargo fmt --check` and the store unit tests (36) pass at `a2e3974`. No completion or acceptance is
  claimed; Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 2, review 47 corrections (second adversarial round, outside the repository; two
  blocking findings), local commits `23e434e`..`bd3ce19`: the padded-WAL test fixture now holds its copy-on-failure guard
  before the pin's read and the padding (opening the writer and the pin still precede it, and a failure there keeps only
  the directory and its evidence.txt), so a setup failure also copies the database and WAL before the connections close, with each file
  recorded as copied or missing; a self-check forces that setup failure and reads the copy. `finish_metadata` also refuses
  a transaction that set an edge; `set_head` and `set_meta` stay unchecked and O-12 leaves that choice to stage 4. Both
  were written as failing tests first. The witnessed-rollback test also reads the writer connection, and architecture.md
  §5 and O-12 wording were narrowed. One file-captured run per changed case (same platform and toolchain): the two new
  tests RED, then GREEN at their fixes; the changed tests GREEN; clippy `-D warnings`, `cargo fmt --check` and the store
  unit tests (38) pass at `bd3ce19`. No completion or acceptance is claimed; Stage is not done and no approval entry
  changes.
- 2026-12-10 — Revision 15 stage 2, review 48 corrections (third adversarial round, outside the repository; one blocking
  finding: the final-source workspace diagnostic was missing), local commit `b423d6e`: the padded-setup self-check opens its
  copied database read-only; O-12 states that the approved architecture already limits metadata-only commits to native
  identity, debt and the stat marker, so stage 4 refuses versioned keys in `finish_metadata` failure-first; the previous Log
  entry names what precedes the padded-WAL guard. At `b423d6e` (same platform and toolchain): the changed self-check GREEN;
  clippy `-D warnings` and `cargo fmt --check` pass; `cargo test --workspace --locked --no-fail-fast`, run once with its
  per-target prediction written to the ledger first, exits 101 with 413 passed, 30 failed and 3 ignored, every target as
  predicted: the 26 stage-1 REDs at their recorded first failures and the four administrator-only `tests/confine.rs`
  hostile-path rows failing on OS error 1314 in this non-elevated session. It is diagnostic coverage, not a gate. No completion
  or acceptance is claimed; Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 3 (Windows native producer), per stage-3 plan v4 and its delta (Codex review 54 PASS,
  outside the repository), local commits `5c92484`..`ccca79c` on `poc/watch-path-identity`: windows-sys features
  `Win32_System_LibraryLoader` and `Win32_System_WindowsProgramming` as the approved records allow (`Cargo.lock`
  byte-identical); inert seams (`StoreError::WatchBackend`, native ingress evidence, producer/backend traits, a simulated
  native provider and a same-binary child-process harness); the failure-first tests; then the decoder, the bounded transport,
  the local-NTFS capability probe, the completion-port adapter (owned reads, overflow loss and rearm, cancel, drain within
  2 s, join, deliberate leak on an unproven drain, Drop on unwinding), per-registration probes, the loop's fatal-status
  handoff to the name-only producer, the process-wide native-admission poison, and production installation after those
  cases passed; architecture.md §2, §4, §10 and §14. One file-captured run per changed case (Rust 1.100.1, debug, local
  Windows 11 Pro 10.0.26300, non-elevated, jobrun, `--locked`), each predicted in the ledger first. Three unexpected REDs
  in planned runs were test defects (validator counting libtest's summary line, a decoder test input, a queued record read
  by the next overflow step) and one a fixture-cleanup defect; each was fixed in its own commit with assertions unchanged
  and the case run once more. The four isolated poison children each exited 0 with a completion record bound to their
  nonce and the parent's source (ledger). ReFS, FAT, network and missing-API outcomes are covered by injection only, which
  is not evidence of a real venue. clippy `-D warnings` and `cargo fmt --check` pass at `ccca79c` (formatting applied in
  its own commit after a first check listed differences). `cargo test --workspace --locked --no-fail-fast`, run once at
  `ccca79c`, exits 101: the 26 stage-1 REDs and the four administrator-only `confine` rows as predicted, plus one
  unexpected RED, `revision15_unsupported_read_at_an_idle_cut_hands_off_promptly` (GREEN alone earlier): its handoff
  phase passed, but the first recovery after the handoff sampled an ingress loss at its final cut (`recovery: Some(true)`),
  so the next recovery waited for the 60 s periodic sweep, past the 20 s idle wait (cause corrected after review 55;
  see the next entry). It is kept with its fixture and not re-run. It is diagnostic
  coverage, not a gate. No completion or acceptance is claimed; Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 3, review 55 corrections (first adversarial round, outside the repository; blocking:
  an unproven retirement reported success, and the final-source RED of
  `revision15_unsupported_read_at_an_idle_cut_hands_off_promptly`), local commits `6713774`..`d3041f6`.
  - Failure-first cases, all RED first: two isolated children (a retirement whose read never completes; a panicking
    worker) and a deterministic loop case in which the adapter raises the loss after the pass took the latch and
    before it reads the fatal status.
  - That case reproduced the final-source RED's trace (`recovery: Some(true)` at the first post-handoff cut), so the
    race is real. Whether it caused the earlier RED cannot be told from that trace.
  - Fixes:
    - a retirement succeeds only when its own completion released the read; otherwise it stays failed, poisons native
      admission at once and raises the loss and the fatal status;
    - a worker panic raises the loss and a fatal status, and shutdown reports `DrainTimeout` and poisons admission;
    - after a successful handoff the loop clears the ingress latch, which can then hold only the joined adapter's own
      losses, already covered by the marker and the immediate covering recovery.
  - Native session fixtures moved to an owned venue under `target`, outside the shared temporary directory, and a
    dropped session stops its loop. No assertion, deadline or sweep period changed.
  - The cause of the earlier RED recorded in the previous entry was corrected.
  - Each fix GREEN in one predicted run: the retirement and worker-panic fixes together at `c9be378` (the retirement
    fix `c9680b5` had only a compile check at its own commit), the latch discard at `769b772`, and the native module
    once at the last commit changing its cases (same platform and toolchain).
  - clippy `-D warnings` and `cargo fmt --check` pass at `d3041f6` (formatting applied in its own commit). These and
    the workspace run below ran on `d3041f6` plus uncommitted edits to status.md only (as `git status` showed then),
    recorded by a `git diff HEAD` hash without the patch; from stage 4 on each run keeps its patch.
  - `cargo test --workspace --locked --no-fail-fast`, run once at `d3041f6`, exits 101 with every target as predicted:
    the 26 stage-1 REDs and the four administrator-only `confine` rows; the idle-cut case is GREEN. It is diagnostic
    coverage, not a gate.
  - Not changed and disclosed in the ledger: review 55 non-blocking items N2 and N3.
  - No completion or acceptance is claimed; Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 3 gate. Under the owner's rule for this work, given in this session on 2026-12-10 and
  relayed by the coordinator: `문제가 없는지 적대적 검토, 리뷰 하고 문제 없으면 다음단계 진행한다.` ("Run an
  adversarial review to check there are no problems; if there are none, proceed to the next stage."). Both
  round-2 adversarial reviews of stage 3 at head `48bb116` (outside the repository: 56-Codex PASS, 56-Claude) had 0
  blocking findings. The rule's condition is therefore met and stage 4 planning starts. Their non-blocking items are
  recorded in O-12 and architecture §10/§14 wording was corrected. This is not the owner's acceptance; Stage is not done
  and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4 started per stage-4 plan v3 (Codex review 59 PASS, outside the repository).
  - `b2fb9aa` adds the seams: the stat attempt flag, an inert verified-read stub, test counters and wait reasons. Its
    run showed exactly the 26 stage-1 REDs, as predicted.
  - `2e74f44` adds the plan's failure-first tests (§4) and their test-only seams. Its first run was stopped after
    about 23 min, because three R10 tests hung in a padding helper that never pinned a reader. That was a fixture
    defect, and the stopped run is kept in the ledger.
  - `a3e9aa4` corrects four tests. The pad helper now pins first and has a round cap. The Waiting-hold test's
    collector now releases what the loop holds. The post-handoff loss control asserts the established recovering
    state instead of an idle wait. The directory-modify row gains the unverified case that a name-only implementation
    fails. The ledger records each conclusion.
  - Each corrected case and the watch and watch_queue targets ran once. Every result matched its prediction. Two
    colour targets moved from 4.3b to 4.4 (`scheduled_follow_up_is_visible_in_waiting`,
    `transfer_write_enters_the_checkpoint_protocol`), because no in-session stat writer exists before 4.4.
  - No completion or acceptance is claimed. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4, commits 4.2 to 4.3b.
  - `a073838` (4.2) reads control files through per-component exact identity: `Refusal::ShortName`.
  - `d83e26d` (4.3a) makes `finish_metadata` refuse versioned keys.
  - `a1504e9` (4.3b) adds the stat-health protocol:
    - the stat reconciliation clears its marker in the covering COMMIT;
    - the no-version branch commits through `finish_metadata`;
    - one checkpoint/owed tail serves both attempts and loop metadata commits;
    - `Report.stat_pending` and `Report.committed` are new;
    - startup and recovery reconcile stat health, with retries on the periodic deadline.
  - Five fixture defects in tests written for stage 4 were fixed, each in its own commit with one run. Each fix leaves assertions and inputs unchanged:
    - `5005974`: a forward-slash junction path;
    - `d3ea848`: an integer meta value read as text;
    - `c223d13`: a long name past MAX_PATH;
    - `2e827d6`: an alias set while HEAD was locked;
    - `2ae6bb8`: a WAL reset by the attempt's own commits before maintenance.
    The ledger notes which earlier REDs were therefore not evidence. For the versioned-keys row, it also records a RED run on the pre-4.3a product, made from a local evidence branch.
  - Every other colour matched its prediction.
  - At 4.3b, `revision15_identity_only_commit_enters_the_checkpoint_protocol` passed before its 4.5 behaviour commit, because its only assertion (a checkpoint owed for the current version) now holds for any no-version commit. Work stopped there for a coordinator decision.
  - Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4, commit 4.4 (name-only classification and control priority).
  - Coordinator-approved assertions, each run once, RED as predicted:
    - the identity-only row checks the committed identity;
    - the registration/transfer row checks the native debt.
  - Run logs now bind the source commit and the test binary hashes.
  - At 4.4, the predicted rows turned GREEN: 7 CP rows, the S-H row and 9 IT rows. The V fixtures turned RED as planned.
  - Unexpected results:
    - Native-provenance batches also took the name-only policy. Two native/S-T guards and the live equality test turned RED.
    - Two trace tests edit short names, so they now take full recovery.
    - Five deferred-control IT rows are observer-inconclusive, because the stage-1 observer needs a site resolution that the failed-HEAD debt suppresses.
    - One IT row fails at cleanup only.
  - Work stopped for coordinator decisions. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: review-60 corrections and commit 4.5 (verified read and witness capture).
  - Each correction is its own commit, run once with the predicted result:
    - Native-metadata batches keep the pre-4.4 classification until the 4.6c consumer, consuming none of their evidence. The two native/S-T guards and the live equality test are GREEN.
    - The two ordinary-edit trace tests edit a non-alias-capable name. GREEN.
    - The five deferred-control observers hold the first extraction (test-only `ExtractionHold`) instead of a resolution that failed-HEAD debt suppresses. Recovering, GREEN.
    - The BUSY-transfer test closes its lock connection before cleanup. GREEN.
    - The live waiters wait for `index_state() == "ready"` in the snapshot they compare. GREEN.
  - Open question: the save-sample helper keeps its tested error on pending health, so the two ignored latency spikes could panic on stat-only health after 4.6c (ledger).
  - 4.5 adds the Native form of `read_verified`: the object is proven on its own handle before and after the read, and `Refusal::Unverified` is new. Every content read now records the identity of its handle:
    - committed with the facts;
    - or as an identity-only write when the bytes are equal;
    - or forgotten when the read or parse fails.
    `native_map_valid` is not set yet.
  - Colours matched the predictions (lib 34 RED, including two S-T identity rows that turn GREEN through the witnessed ordinary read), except one. The V fixture `o5_periodic_retry_runs_during_continuous_unrelated_events` passed; it is predicted RED until stage 5. Work stopped for a coordinator decision. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4, commits 4.6a and the first half of 4.6b.
  - Coordinator decisions:
    - the 4.5 V-fixture GREEN is not rerun; whether its outcome depends on timing is an open item to close before the stage-4 gate, and stage 5 must make it deterministic;
    - `reflected_hashes` stays unchanged;
    - the identity row deleted on a failed read is disclosed as an interpretation.
  - 4.6a: `queue::complete` clears only covered native-debt roles. A covering full recovery covers all; any other completion covers Old. A watch row keeps its tuple and stays queued while a role remains. GREEN as predicted.
  - 4.6b, first half: the reserving lookup charges each committed path to the consumer budget before copying it. GREEN as predicted.
  - Stopped before the session-start generation rewrite. Its row needs a persisted tuple at the first registration, but every session start marks loss, and the stage-2 `set_recovery` drops all watch tuples. Making the row GREEN needs a decision (ledger). Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: the owner's selection on the generation restart gate.
  - The owner chose "관문 수정 (추천)" ("revise the gate (recommended)") in an AskUserQuestion selection, relayed by the coordinator. It approves the narrow plan and gate revision recommended by Codex review 61:
    - the plan v3 generation-0 rewrite is replaced by the existing atomic startup debt collapse (`mark_watch_loss` deletes persisted native tuples in the transaction that persists full-recovery health, before any registration; BUSY holds registration);
    - the collapse gets a non-vacuous proof (a real persisted tuple, one database across two sessions, a BUSY case and the restart forced hash).
  - Stage-2 behaviour, O-12 and the startup forced hash are unchanged.
  - The revision is written as a delta to the stage-4 plan, kept outside the repository. Its independent review comes before any implementation, and no generation rewrite is implemented.
  - This records the plan-gate selection only, not an approval of this change's records. Stage is not done.
- 2026-12-10 — Revision 15 stage 4: delta r2 tests, 4.6c through 4.10 and the final diagnostic.
  - Delta r2 (Codex review 63 PASS): the startup collapse guard and the two-session repeated-generation test, each its own commit, ran once with the predicted result (GREEN; RED at the record phase until 4.6c).
  - 4.6c: the native consumer (plan v3 §2.2–2.5) classifies native batches only after the startup loss mark commits, registers duties as native debt with their WATCH paths in one metadata commit, reads content and target duties through the verified handle, covers their roles at completion and sets `native_map_valid` only from an attested native full read. A refused verified read is full recovery (`StoreError::WatchUnverified`). The startup-barrier ordering and the event-site inventory were checked and recorded (ledger). Colours matched the predictions; two stage-4 rows stay RED as fixture questions (the promoted-sweep hold sees no sweep promoted inside an update; the BUSY registration retries at the 60 s periodic deadline, past its observer's 20 s).
  - 4.7: a completion-port failure unproves every registration and poisons admission; after a fatal status or panic a further retirement fails at once. Both rows GREEN as predicted.
  - 4.8: the physical metadata-only WAL workload through the public watcher, separate from the original A4 workload. 4.9: cargo fmt. 4.10: architecture.md §§3, 4, 5, 8, 10, 14, disclosing the identity row deleted on a failed read.
  - The o5 periodic-retry V fixture was read statically: its terminal sample races the worker's handling of events sent before stop, so its colour depends on timing (ledger); stage 5 must make it deterministic.
  - Final source: workspace clippy `-D warnings` and fmt check clean, Cargo.lock unchanged. The final `cargo test --workspace --locked --no-fail-fast` matched the predictions except the new metadata-only WAL workload, whose first wave did not settle within 60 s. Its cause is not established, and per the plan this failure stops the work as a finding (ledger). Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: review-64 corrections (HOLD, three blocking findings).
  - B1, physical metadata-only WAL workload. The failed evidence and fixture are hashed and kept. The original outer A4 assertions now run before the additional workload, unchanged. A diagnostic revision reports each settle condition from one snapshot; read-only forensics of an immutable copy found every identity committed with the version unchanged. The index was held only by a marked loss whose recovery waited for the one-hour test sweep. With the normal 10 s sweep, paced groups and an in-place same-stat rewrite per group, the workload passes. It crosses 64 MiB under the held reader, the RESTART is deferred, the WAL is reset to the 64 MiB limit after release, the peak stays under 256 MiB and the graph version is unchanged.
  - B1 findings for review: a rename over a watched name gives it two tuples with different file IDs, which the stage-2 registration treats as a contradiction, so every same-name atomic save takes a covering full recovery in a native session. Polling from another connection cannot show the short-lived native-debt rows, so debt registration among the WAL-filling commits is not shown physically (ledger).
  - B2: a test-only `SweepPromoted` trace marks an actual rules promotion before the walk. The promoted-sweep guard holds there with A's native debt present. GREEN.
  - B3: the BUSY/restart test runs its session at a 2 s interval and keeps a read lock on A, so a real content tuple is asserted after the stop and before the restart. GREEN.
  - o5: review 64's analysis is adopted. No product starvation is established. The stage-5 determinism obligation stays.
  - Reconciled: workspace clippy and fmt are clean, Cargo.lock is unchanged, and lib plus wal_observation give the predicted colours (only the three V fixtures RED). Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: adversarial round 1 and the owner's decisions on same-directory atomic saves.
  - The adversarial reviews of stage 4 (Codex and Claude, review 65) held with blocking findings. The first correction plan held at review 66: among others, its cross-path discharge of a vanished staging duty grants trust the approved records do not grant.
  - Owner decisions, by selection in this session on 2026-12-10 (not approval entries): "검증된 부재 (추천)" ("verified absence", recommended) — a separate approved-record revision is to be drafted, outside the repository, under which verified absence of an unmapped obligation's name discharges that obligation; no approved record changes until the owner approves it. "병행 (추천)" ("in parallel", recommended) — meanwhile the stage-4 corrections proceed without the cross-path discharge; a coalesced same-directory atomic save keeps conservative full recovery and is recorded as a documented gap, not as a passing requirement.
  - Implementation follows the revised correction plan (outside the repository) after its independent review. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: correction r3 implementation started (review 70 accepted the non-WAL steps; the WAL-observation delta awaits review, so D6/W6 have not started).
  - R4/F4: the test-only byte-read counter now counts at the byte read itself (`confine::revision15_tests::revision15_byte_read_counter_records_reads_refused_after_the_read`, RED before, GREEN after).
  - The F4 lib run also failed `watch::native::tests::revision15_zero_byte_completion_and_enum_dir_are_loss` ("injection 1 reached a pending read"), a test F4 did not touch; it is kept, not rerun, and work stopped for a decision (likely a synchronisation race in the test). Stage is not done and no approval entry changes.
  - Since then, in r3 order: the stage-3 zero-byte injection fixture was fixed as a synchronisation defect of the fixture (its own commit, disclosed); R3/F3 (a failed read forgets every committed spelling), R1/F1 (the event object is proved at its name before classification; any refusal, including absence, is full recovery), R5/F5a (an old endpoint registers no tuple; cross-directory atomic saves keep the target branch; the same-directory atomic save is recorded as gap G-1, RED with its route witnessed), R2/F2 (a duty read is bound to the identity of the spelling that names it) and RH (old HEAD under an aliased parent) ran as predicted. FH's run left one case of the RH test failing on an expectation (two typed HEAD observations where the test requires one); work stopped for a decision. D6/W6 have not started. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: correction r3, after the RH decision.
  - RH: the expectation of exactly one more typed HEAD observation was over-tight (the HEAD-branch attempt reads HEAD at its start and end). By the coordinator's decision it is replaced, not loosened: the aliased case's delta must equal that of a literal `.git/HEAD` control in the same fixture, and both must be handled by the HEAD branch (the batch's first attempt is a non-sweep, non-recovery HEAD retry with no periodic wait or HEAD observation before it), else the test is observer-inconclusive. GREEN in its one run.
  - P7: the removal twin and 1.17 now retain their reached-phase lines in a file outside their fixtures; one run showed every phase reached, both GREEN.
  - N7: the ignored forensics test is removed; the forensics stay reproducible from `ccfea91` (ledger).
  - architecture.md §§4 and 5 describe the corrected classification (the event object proved at its name first, the aliased old HEAD, old records without a tuple), the debt bound to its obligation's path identity, the spellings forgotten with a failed read, and gap G-1. O-12 records G-1, L-N2 and the stage-5 move list.
  - Correction to the review-64 entry above: the read-only forensics of the copy taken after shutdown found 982 of 1024 identities committed; it was the diagnostic at the timeout that found 1024 of 1024. In the ledger, "only three REDs" there means the lib, not the composed workspace evidence, and final2 reused evidence rather than being a fresh workspace run.
  - D6/W6 have not started; they wait for the WAL-observation delta's review. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: WAL-observation delta passed review 72 (two non-blocking items, incorporated in the ledger); D6.
  - D6 (`wal_audit_decodes_known_commits`, a fenced WAL audit that never reads `graph.db-shm`) ran once and passed all nine calibration cases, but not fully as predicted: the header-only case took its pre-registered conservative branch (the header was re-initialized and the audit refused it as inconclusive) instead of the predicted positive decode, so the positive state-H decode is not exercised by that fixture. Work stopped before W6 for a decision. Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: D6 corrected and W6.
  - D6's header-only fixture was the defect, not the audit: the pinned SQLite writes a first-frame WAL header from the writing connection's own checkpoint sequence and draws new salts when it is 0, so the fixture now builds state H on the connection that truncates and later commits (ledger, with source lines). The fence-boundary outcome line was corrected (output only). D6 ran once more: all nine cases GREEN as predicted, header-only on its positive branch.
  - W6 ran once at `2cc109b`: GREEN as predicted, baseline C, no epoch change, 576 phases proven, 0 recovery commits, the original A4 and metadata-only assertions passing (ledger).
  - Stage is not done and no approval entry changes.
- 2026-12-10 — Revision 15 stage 4: correction r3 final source.
  - At `9592bec` workspace clippy (`-D warnings`) and fmt check are clean and Cargo.lock is unchanged. One `cargo test --workspace --locked --no-fail-fast` matched its expected failures only: the three V fixtures and the two G-1 tests in the lib, the four OS error 1314 confine rows, `o5_ordinary_busy` in failure (`o5_periodic` GREEN this run), and the four watch_queue rows; every other target passed, including wal_observation with D6 and W6 (ledger). This is not "all checks passing". Stage is not done and no approval entry changes.
- 2026-12-10 — Verified-absence records applied at `c88cfc1`: new record
  `watch-path-identity-revision15-a1.md` (SHA-256 `4937f89ea670bb19af5b1594e8616408422e9ad73edd2f943177f459efc809c9`;
  it equals Part I of the owner-approved draft `062e6fa6…ef0c` with only its date placeholder filled) and the Part II
  incorporations in intent, spec, plan, the watch-queue contract and architecture §§4, 5 and 14. Applied-record
  review is pending; no A1 code yet.
- 2026-12-10 — Citation baseline for `watch-path-identity-revision15-a1.md`: every line citation in that record
  (`R15 :N`, `ARCH :N`, `watch.rs:N`, `index.rs:N` and similar) refers to the files as of commit
  `e9f38e593b4291f45c3053631039d5c9d04b1b5b`, not to later heads. This note pins provenance only; it changes no approved text.
- 2026-12-11 — Revision 15 stage 4, amendment A1 (verified absence), through S8; stopped at S9.
  - The W1 delta and S7e/S7f rows are in (P7 real-adapter operations, the W1 lib test with its binary-read control and evaluator rows). So are the review-81 fixture corrections to the N and K rows. Every run was predicted in the stage-4 ledger (outside the repository) and run once.
  - S8 I1–I5 landed behind `VERIFIED_ABSENCE_ACTIVE = false` (`ab63324`, `76be26a`, `341b36e`, `8c06af5`, `db59aed`), plus one fixture fix to the S7a rows (`c70c699`, a non-8.3 parent component; no assertion changed).
    - I1: live registration context L_A per attempt.
    - I2: E1–E6, with map validity and the reserving lookup read in the debt-load transaction.
    - I3: grouped observation under B_SCAN.
    - I4: Effect of Absent, with loss discard.
    - I5: run sites 4.1, 4.2 and 4.3.
  - Final I5 lib run at `db59aed`: 253 passed, 38 failed, 6 ignored, as predicted. Every S7a row is GREEN; every S7b–S7f row keeps its pre-activation outcome; the V fixtures and G-1 tests are unchanged.
  - Two message-only deviations, RED in all runs and kept in the ledger:
    - a V fixture panicked at its own directory rename in one run; stage 5 must make that rename deterministic;
    - P1-eq reached its witness in one run.
  - Clippy and fmt are clean, and Cargo.lock is unchanged.
  - Open for the S9 pre-activation review:
    - N14 persisted-after-restart is not built;
    - N22 is not built;
    - P1-eq's reachability under load.
  - No workspace run on this source yet. The gate has not been flipped. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: corrections after the S9 pre-activation reviews (review 82, Codex and Claude, both HOLD). `VERIFIED_ABSENCE_ACTIVE` stays false.
  - 82-B2 (`40b92a6` failing, `52b330d` fix): the B_SCAN count is now kept per outer attempt across an update-to-sweep promotion.
  - 82-B3 (`d00306c` failing, `87f3cb3` fix): O1 and O4 check a root-level H's final path.
  - 82-B4 (`d13c1be`, fixture only): P1/P4 AR rows are absent at routing by construction, and the shared collector witnesses the segment's absorption.
  - 82-B5 (`ad71ef5`): the Effect rows assert the real `AbsenceCovered` emission and its absence on discard.
  - N14(c) (`c40ad6e`): the persisted tuple after restart is collapsed at the startup loss mark and never observed.
  - The S9 inventory and the 82-B1 file-binding diffs are recorded in the stage-4 ledger (outside the repository).
  - Every run was predicted and run once:
    - lib at `d13c1be`: 256 passed, 38 expected failures, 6 ignored;
    - K0, K1, K2, C1 and E0 rerun at `c40ad6e`: all pass.
  - The E0 record dump differs in record order and grouping for the ReplaceFileW variants. It goes back to P7 expectations review before S11.
  - Open:
    - N22 (source-excluded);
    - K7/N21 timing after activation;
    - re-review of the review-81 corrections.
  - A new independent pre-activation review is required before A-ACT. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: corrections after the round-2 pre-activation reviews (review 83: Claude no blocking; Codex HOLD with 83-B1–B3). `VERIFIED_ABSENCE_ACTIVE` stays false.
  - 83-B1: the round-2 run logs had empty test-binary bindings. The cause was the stage-4 run recorder (outside the repository): its binary pattern did not match cargo's "Running unittests src\lib.rs (…)" line, and it did not fail loudly. The recorder is fixed. The original logs are kept, and every later run binds its binaries.
  - 83-B2 (`c8d56b8` failing self-check, `da3eb06` fix): the A1 matrix's segment witness counts absorbed batches per provider registration and name-only sends separately, so one kind cannot stand in for another.
  - Claude N4 (`6225623`): the discard rows prove that their tracer captured.
  - 83-B3 and Claude N7: P7 expectations r4 (accepted in review 84).
    - `6889c71` adds the evidence, with r3's predicate and its failing self-check; `d46528d` applies the r4 predicate.
    - The no-backup discriminator is tied to the actual registration collapse. The single target read is replaced by a per-attempt bound.
    - Two fixture fixes came out of the final P7 run: `bc707a7` matches records against the root's own registration; `23e74c4` compares the own-duty generation with that registration instead of the constant 1.
  - Final pre-A-ACT runs, each run once:
    - At `d46528d`: K0, K1, K2, C1 and E0 pass; the 12 correction and control rows pass. The first P7 run hit the correspondence defect fixed above.
    - At `23e74c4`: P7 is inconclusive as predicted (no discriminator branch with the gate off); the lib run gives 259 passed, 38 expected failures, 6 ignored, with an unchanged failing set.
  - NB4–NB6 are listed against the A1 text in the ledger for the next review.
  - Open:
    - N22;
    - K7/N21 timing after activation;
    - whether E0 needs rebinding after the P7-only change in its file.
  - A round-3 pre-activation review is required before A-ACT. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: corrections after the round-3 pre-activation reviews (review 85: Claude one blocking item, E0 rebinding; Codex HOLD with 85-B1–B3). `VERIFIED_ABSENCE_ACTIVE` stays false.
  - 85-B1 (`4890c90` failing self-check, `ccd70fd` fix): every P7 case verdict checks the record correspondence before the control's or a positive's premises.
  - Claude N1 (`5f8cd2b` failing rows, `a43c95e` fix): the P7 discriminator's conflict set keys on the whole native tuple, kind included, over records of every kind.
  - 85-B2, conformed to the approved A1 text (no revision):
    - `6ddcd53` threads each attempt's probe-buffer reservation to the debt load and the observations, with two failing tests;
    - `6929c9f` and `24d7816` fix that test's fixture (an 8.3-shaped name, then a missing facts row);
    - `1c6bcb9`: lookup pressure in the debt load fails the whole attempt with the existing payload-pressure result (full recovery), and the scan is charged to the attempt's reservation.
  - Final pre-A-ACT runs at `1c6bcb9`, each run once:
    - K0, K1, K2, C1 and E0 pass; the 12 correction and control rows and this round's three new tests pass.
    - P7 is inconclusive as predicted (no discriminator branch with the gate off; correspondence intact).
    - The lib run gives 262 passed, 38 expected failures and 6 ignored, with an unchanged failing set.
  - Open:
    - N22;
    - K7/N21 timing after activation;
    - Claude N2 and N3 are S11 watch items;
    - the NB5, NB6 and E2 pressure behaviour go into architecture.md at S12.
  - A round-4 pre-activation review is required before A-ACT. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: A-ACT after the round-4 reviews (review 86: Codex PASS, Claude 0 blocking).
  - `307a64a` flips `VERIFIED_ABSENCE_ACTIVE` to true and changes nothing else.
  - The first post-activation lib run (P7 and W1 skipped, to run alone) did not match its predictions. The three V fixtures are RED as expected, and 30 of the other 36 gate-off failures turned GREEN. Six rows failed unexpectedly: P6 promoted, K8 i, ii and iii, N25 and N7. In N7, A1 covered a duty while the parent had a delete-on-close handle open; O4 requires NotAbsent for a delete-pending parent.
  - Work stopped under the plan's stop rule. P7, W1, the integration targets, S12 and the final workspace run are not done. The evidence and readings are in the stage-4 ledger.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: test-only diagnostics of the six post-activation rows (`937bfff`, `567d262`). Each row was run once, as predicted. Nothing else changed.
  - N7 is a fixture defect, not a wrong Absent. Its delete-on-close handle never makes the parent delete-pending: both the fixture and the observer read DeletePending false. A corrected construction is proposed, not applied.
  - K8 i/ii: the substitution is structurally excluded. Windows refuses to rename an ancestor while the observer's handle is open below it.
  - K8 iii: the observation stops by refusing the junction on its attributes (NotAbsent), not with the status the row asserts.
  - N25: R15's verified read refuses the duty before any observation.
  - P6 promoted: unreachable in its fixture, because stat-bearing records make every observing attempt a sweep.
  - Waiting for Codex to classify each as a product fix, a fixture construction or an expectation. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, review 87 repairs. Each changed case was run once after a registered prediction.
  - Passed:
    - N7 now makes the parent delete-pending at O4 through a disposition (`ee31de6`).
    - K8 iii witnesses the junction-object refusal (`3cdbec8`).
    - N25 reaches the observation through a Content-registered duty and is refused by the case-sensitive check (`42214c9`).
    - A new V1-EQ row binds the named 4.1 path (`e55bedc`).
  - K8 i/ii: NTFS refuses every rename of the ancestor while the observer's handle is open (`86fb1df`, `835e1d0`), so the row needs the owner's decision.
  - P6 promoted cannot carry P1's records, which attach Stat. A split construction is proposed for review and was not run.
  - The act-lib re-run, act-p7/w1/int, S12 and the final run wait for that review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, review 88: K8 i/ii now substitute the ancestor after O1 by parking Q outside it while H stays open.
  - The construction diagnostic constructed both cases (`344eb4e`). The conforming rows passed once each with their original assertions plus an O4 ParentChanged check (`3632756`), and K8 iii passed again.
  - P6 promoted waits for the owner's decision. The act-lib re-run and the later steps wait for review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: the owner-approved P6 promoted-variant revision (the approval row above, 29be813) is applied to the A1 record's P6 row (`acaac09`) and to the stage-4 plan's P6 row. Its Content-only promotion fixture is written (`cff85ef`) with its prediction registered, and was not run. The revised record, this fixture and the K8 parking rows (`3632756`, d89 runs) await independent review before any run. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 89.
  - The revised P6 promoted variant passed once (d90-p6).
  - The corrected-source act-lib passed as predicted: 296 passed, the 3 V fixtures failing, 10 ignored.
  - act-p7 stopped on one unexpected case. In replacefile-backup-not-admitted, the A1 and target assertions held, but the backup `a.toy.bak` received a files row (no facts) where the fixture requires none. This is an expectation or fixture admission assumption, and it is reported for adjudication.
  - act-w1, act-int, S12 and the final run are not done. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 90 (resolution A for 90-B1, no owner revision). The P7 backup case is now genuinely excluded: a root `.gitignore` rule for `a.toy.bak` is written before the session starts and its Ignored decision is asserted as a fixture precondition, with the no-row assertion and every other obligation unchanged. The case's earlier input had no ignore rule, so discovery admitted it; that admission assumption was mistaken. Every P7 verdict now also reports equality with the same-tree full build (`a5395c8`). The re-run's prediction is registered and it was not run; it waits for independent review. act-w1, act-int, S12 and the final run are not done. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 91. The repaired P7 passed once with all six cases GREEN, including the excluded backup with full-build equality (act-p7b, `a5395c8`). act-w1 then stopped on an unexpected RED at check 1: an audited commit of the phase holds `watch_recovery_pending` after a LossMarked and a full recovery in the 1024-file wave. Its fixtures and logs are kept and reported for adjudication, with no rerun. act-int, S12 and the final run are not done. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 92 (HOLD, 92-B1: W1's loss-free held-phase premise is unestablished). A test-only loss-provenance instrument and a diagnostic of W1's unchanged first absence phase are committed (`a4836b5`). The instrument tags each loss at the ingress, native and consumer calls that originate or take it, and captures native completions. The diagnostic's hypothesis (ingress retained-capacity exhaustion during the held 64-operation burst) and its classified alternatives are preregistered. It was not run and waits for independent review. The act-w1 RED and its artifacts are kept, and W1's workload is unchanged. act-int, S12 and the final run are not done. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 93 (HOLD, 3 blocking findings on the W1 provenance diagnostic). The diagnostic is repaired, test-only (`b2fe0ac`). Collection is enabled only by the diagnostic and its storage preallocated; producer hooks never lock, wait or allocate. Records carry one ordinal order and are read between explicit cutoffs after the join, with gaps and incomplete records making the result inconclusive. The classification rules are encoded and self-checked. On both result arms the session is stopped and joined and its connections dropped before the observer is restored, then the report is printed and the phase panic re-raised. Its five self-checks passed once as predicted (d93-self). The diagnostic's prediction is re-registered on the corrected source; the diagnostic was not run and waits for independent review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 94. The W1 loss-provenance diagnostic ran once (d94-diag, source `b2fe0ac`) and classified the loss as predicted: ingress retained-capacity exhaustion. In the held first group of 64 replacements the native producer offered about 450 records; the ingress retained 256, refused 192 at occupancy 256 before the release, and raised the sticky loss, which the consumer took after the release. There was no native overflow, decode failure, fatal status, coverage loss or attempt-time error, and the capture was complete with clean teardown. The result is diagnostic, not W1 evidence. Work stops for the owner's decision on the W1 workload revision; act-int, S12 and the final run are not done. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: the owner-approved W1 workload revision (the approval row above, `badaf9b`) is applied. The stage-4 plan's W1 delta now holds each outer group of 64 in fixed subphases of 8 targets, settled one at a time, with everything else unchanged. The W1 fixture is changed accordingly (`3a08a0f`). The forecast is about 56 offered records per held subphase against the 256-batch ingress, extrapolated from d94-diag's about 7 records per target; it is a forecast, not a guarantee. The outcome prediction is registered; any loss stops the work. Nothing was run; the revision waits for independent review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 95 (the subphase revision conforms; 95-B1 blocking). The full W1 route now keeps the workload result as data and stops, releases and joins its session, with its connections dropped, before the WAL observer is restored. It prints the original evidence with cleanup failures listed apart and re-raises the original failure (`d2eb2d0`). Diagnostic capture stays disabled and every success-path gate is kept. A forced-failure check of the full route passed once as predicted (d96-self). act-w1's prediction is re-registered on this source; act-w1 was not run and waits for independent review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: act-w1 was run once on the revised W1 (act-w1b at `90543fb`, source `d2eb2d0`) after review 96 passed. It is not as predicted. The child reached its 15-minute bound and was killed, without printing a diagnostic or a failure. On kill the WAL was at 69.6 MB, past the 64 MiB trigger, and no staging name was left. The cause (the bound or a stall) is unproven. The run is not repeated and nothing is tuned. act-int, the S12 documentation, clippy/fmt and the final workspace test are not started; this waits for the coordinator and owner. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 97 (HOLD; 97-B1: W1 did not complete within its 15-minute child bound). A test-only progress diagnostic is added (`1b54cd2`). The counters are off unless enabled; checkpoint and RESTART counters and durations are recorded with atomics only. A joined reporter thread flushes W1 stage and WAL samples about every 5 s. The diagnostic runs as an ignored child with the same caps and gates and the same 15-minute bound. The acceptance route is unchanged in effect. Its hypothesis (finite RESTART busy backoff while the pin is held, with forward progress and no separate failure) and the alternatives are preregistered in the ledger. Nothing was run; it waits for independent review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 98 (PASS): the progress self-check passed once as predicted (d98-self). The W1 progress diagnostic then ran once (d97-progress at `f81a78c`, source `1b54cd2`) and reached the same 15-minute child bound, as the hypothesis expected.
  - The WAL crossed 64 MiB at about 460 s in the eighth held wave.
  - From then on, with the pin held, every RESTART checkpoint returned busy after about 5.5 s; there were 76 and no errors.
  - Progress continued at about 13.6 s per 8-target part, with no loss and no failed check.
  - Last stage reached: the rewrite of group 384 of wave 8.
  - The finite-backoff hypothesis holds. An estimated full W1 takes about 33-35 minutes, which needs the owner's decision on the child bound.
  - No second run and no cap, busy, pin or SUBPHASE change. act-int, S12 and the final run are not started. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1: the owner-approved W1 child-deadline revision (the approval row above, `b3551cd`) is applied. The plan's W1 delta records it. Only the full W1 child (`a1_w1_metadata_only_absence`) is now bounded at 60 minutes (`53daa13`); every other child wait, including both W1 diagnostics' 15-minute bounds, and the workload, gates and product policies are unchanged. act-w1c's outcome and timing forecast (about 33-35 minutes, a forecast from d97-progress) are registered, under jobrun --timeout 3900. Nothing was run; it waits for independent review. Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1 S12. act-w1c passed as predicted at `53daa13`:
  - 896 absence phases over 7 held waves; every phase passed all five checks; no recovery.
  - WAL peak 72,693,312 bytes; 67,108,864 bytes after release.
  - Cleanup and restore failures: none.
  - Its forecasts differed: about 22.6 minutes against 33-35, and the trigger was crossed in wave 7 against wave 8. Both are disclosed in the ledger.
  act-int also matched its prediction: watch 14/0/2, and watch_queue 32/4 with the four expected names.
  The A1 records now carry three owner-approved revisions, all approved on 2026-12-11:
  - The P6 promoted-variant revision (approval row `29be813`, applied at `acaac09`).
  - The W1 workload revision (approval row `badaf9b`, fixture `3a08a0f`; plan-r2 W1 delta `d289eaae…6f83` → `063e2566…9eb3`).
  - The W1 child-deadline revision (approval row `b3551cd`, harness `53daa13`; plan-r2 W1 delta `063e2566…9eb3` → `5f761338…3c47`).
  architecture.md now records where the implementation fills in details the A1 text leaves open, together with two W1 findings:
  - NB5: the root handle is opened by pathname, with O1 checked on that handle.
  - NB6: L_A is selected by exact root path at its greatest generation.
  - E2 pressure follows the whole-batch rule. It triggers on more than 2,040 components; the byte bound is unreachable on Windows. The public `Indexer::sweep` and `Indexer::rehash` return `WatchPayload` in that condition.
  - The 256-batch ingress refusal raises the sticky loss.
  - Under a held reader, each RESTART checkpoint waits out the 5 s busy timeout, and the WAL is truncated to 64 MiB after a reset.
  O-12 records that G-1 is closed only for A1-eligible duties, and that N22 stays open.
  Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1 S12: the final-source `cargo test --workspace --locked --no-fail-fast` at `72d1f1c` (final-a1) is NOT as predicted, and work stops.
  - Every predicted failure appeared and nothing else, except one extra failure: W1 (`a1_w1_metadata_only_absence`) failed at check 1, held wave 5, subphase 784.
  - In that subphase an ordinary attempt failed with a non-BUSY error (`AttemptFailed { busy: false }`), the loss was marked, and full recovery followed.
  - W1 ran here beside the other lib tests. It had passed alone in act-w1c.
  - The cause is unproven. The evidence is kept; nothing is rerun or changed.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 100 (HOLD; 100-B1: the final workspace W1 made an interim recovery with an unreported refusal origin). A test-only failure-reporting commit is added (`7bbba95`).
  - The refusal sites now tag their variant (WatchPayload or WatchUnverified), originating site and bounded counts or reasons. A validity read error that is erased is logged, and so is which native proof refused.
  - After the session join, W1's report includes the first failed attempt's typed error with up to 60 diagnostic lines before it.
  - Result, rollback and recovery behaviour are unchanged.
  - Its forced-failure check passed once as predicted (d100-self).
  - The workspace-lib parallel probe and its conditional W1-only control are preregistered and not run; they wait for review.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 101 (HOLD; 2 blocking on the diagnostic): both repairs are in `7df3826`, test diagnostics only.
  - W1's failure report now picks the failing phase's first WatchPayload/WatchUnverified attempt failure, so an earlier BUSY retry or an earlier phase's refusal cannot take its place, and it keeps the counts.
  - The native identity diagnostic now reports the values that decided the refusal (link count only where it was evaluated), with no second query. The no-parent case is now tagged.
  - Both focused self-checks passed once as predicted (d101-self).
  - The probe and control registrations are updated with the new source and the effective test-thread inputs, and are not run; they wait for review.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 102 (PASS). The registered parallel probe (d102-probe) ran once: the bound workspace lib executable, unfiltered, at default parallelism.
  - W1 passed, with no attempt failure: 896 phases over 7 held waves; peak 75,750,352 bytes; 67,108,864 bytes after release.
  - Only the three V fixtures failed (309/3/12).
  - The final-a1 failure did not reproduce, so its refusal origin remains unknown. That failure stands as recorded and is not discharged.
  - No retry and no control run. This waits for the coordinator.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 103: 100-B1 stays blocking.
  - The bounded deterministic investigation of review 103 §3 is prepared, test-only: three legal W1-shape record partitions, four negative controls and the native-proof stable/mismatch pair, in commit 4fafcde.
  - It is registered in the stage-4 ledger and not run.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 104 (HOLD 104-B1, 104-B2; 100-B1 still blocking).
  - The rank-1 rows were repaired test-only in d4b2abd:
    - a witnessed stat premise (W1's changed stat and a same-stat mate);
    - per-segment witnesses and claims;
    - the legal mapped outcome registered as "Outside" with its causal witness;
    - a verdict that never treats a product refusal as a failed premise, with its oracle self-check.
  - Plan revision 2 and the run bindings are registered in the stage-4 ledger; nothing was run.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 105 (HOLD: 104-B1 and 104-B2 retained, 105-B1 new, 100-B1 carried).
  - The W1-shape oracle was repaired test-only in d095e28. Segment claims are checked before Outside. Outside now needs each failed attempt's deciding Err(Mapped) refusal, a committed loss mark and a recovery route.
  - Every positive row keeps its fixture with a verdict file; the run shows passing output.
  - Plan r3 and the bindings are registered in the stage-4 ledger; nothing was run.
  - Stage is not done and no approval entry changes.
- 2026-12-11 — Revision 15 stage 4, A1, after review 106 (PASS): the registered deterministic batch (d105-rows) ran once and gave 11 passed, 0 failed, every verdict as registered.
  - Under W1's changed-stat condition, split W1-shaped delivery leads the first attempt's stat sweep to map the replaced targets. The later staging duties then fail E2 (Mapped), the attempt fails with WatchUnverified before any observation, and full recovery follows.
  - This is conservative A1 behaviour. It conflicts with W1's no-recovery claim under such partitions, and it is not identified as final-a1's cause.
  - The same-stat mates stay Green. The evidence is retained and hashed in the stage-4 ledger.
  - 100-B1 stays blocking, and the acceptance-basis decision is the owner's. Stage is not done and no approval entry changes.
