# STATUS — provemap

Owner approvals still in force, open obligations and known limits. Current work and its approvals are in
[changes/0003-redesign/status.md](changes/0003-redesign/status.md). The records of 0001 and 0002 removed by change 0003 are at the
tag `archive/pre-0003` (`0c13d84`): `git show archive/pre-0003:docs/changes/0001-poc/status.md`. "0001:20" below means line 20
of that change's `status.md` there.

## Owner approvals in force

A repository-settings approval counts only while this file on `main` records it ([AGENTS.md](../AGENTS.md)).

| ID, date | Owner's words | Exact settings and record |
|---|---|---|
| O-2: 2026-12-03, applied 2026-12-04 | selected "에이전트 적용 허용 (추천)" for: "branch protection on `main` requiring the `ci` check, merge commits only, no force-push or deletion, enforced for administrators; read-only default workflow token; approval for fork workflows; secret scanning with push protection; private vulnerability reporting." | Applied: protection on `main` requires `ci` (GitHub Actions app, `app_id` 15368; strict false), `enforce_admins` true, force pushes and deletions off, no required reviews, linear history, conversation resolution, signatures, push restrictions, lock or block creations; merge commits on, squash and rebase merges off; workflow token `read`, `can_approve_pull_request_reviews` false; secret scanning and push protection on; private vulnerability reporting on (0001:20, 371, 419–430) |
| O-2, fork workflows: 2026-12-04 | "모든 외부 기여자 승인 (추천)" | `fork-pr-contributor-approval` = `all_external_contributors` (0001:431–434, 447) |
| O-3: 2026-12-06, applied 2026-12-06 | selected "태그 룰셋 적용 (추천)": "세 저장소에 태그 룰셋 하나씩: 모든 태그의 이동·삭제를 금지하고 예외는 두지 않습니다. 새 태그 생성은 허용합니다. 소유자 말씀을 main의 status.md에 기록한 뒤 에이전트가 gh api로 적용합니다. 무료입니다." | Exactly one ruleset on each of `wotjr1649/tree-sitter-rust`, `wotjr1649/tree-sitter-typescript`, `wotjr1649/tree-sitter-mssql`: `{"name":"protect-tags","target":"tag","enforcement":"active","bypass_actors":[],"conditions":{"ref_name":{"include":["~ALL"],"exclude":[]}},"rules":[{"type":"update"},{"type":"deletion"}]}` (rulesets 28867899, 28867900, 28867903). A mistaken tag is fixed only with the owner's approval: disable, fix, enable, record (0001:22, 1648–1658, 1686) |
| O-7: 2026-12-06, applied 2026-12-06 | selected "Dependabot 경보 켜기 (추천)": "알림만 받고 PR은 자동으로 만들지 않습니다. 업그레이드는 지금 규칙대로(7일 경과, 업그레이드마다 PR 하나) 진행합니다." and "SHA 고정 강제 (추천)": "sha_pinning_required를 켭니다. 태그로 참조한 액션은 실패합니다. 현재 워크플로는 바로 통과합니다." | Dependabot alerts on (`vulnerability-alerts`); Dependabot security updates off (`automated-security-fixes` `{"enabled":false,"paused":false}`); Actions permissions `{"enabled":true,"allowed_actions":"all","sha_pinning_required":true}`. One pull request per upgrade was later replaced by D-040 (0001:25, 1668–1695) |
| curl: 2026-12-04 | session instructions (recorded in English only) | The `curl.exe` built into Windows, by its full path, only GET requests to `https://crates.io/api/v1/` without `-L`, for publication dates (0001:373; docs/development.md "Tools") |

## Open obligations

Only the owner ends one.

| Obligation | State | Old record |
|---|---|---|
| O-1: MXC (D-008) | Waits for the owner to report the Windows update; then check `cmd /c ver`, write the probe procedure from the MXC documentation, run step P11 | 0001:19, 0002:26 |
| O-8: contract alignment | Open. Engine identity, A1 in CI and the tree-walk and parse-status records have landed; the Windows test that sets `FILE_ATTRIBUTE_OFFLINE` on a file and a directory and checks discovery, updates, `fresh_paths`, the confined read and the TypeScript probes was not found (only the unit test of `attribute_refusal`) | 0001:26, 0002:30 |
| O-9: storage measurements | Open. One observation run (2026-12-09, `8235403`): headlessui save-to-commit median 4.6 s, sample p95 12.7 s, cause unknown (a design risk); WAL samples do not prove A4's 256 MiB cap | 0001:27, 2493–2523; 0002:31 |
| O-10: settings | Implemented (#61); its verification is open | 0001:28, 0002:32 |
| A9: host acceptance | Open; host installation and configuration changes are not approved (2026-12-15). Its "exactly four tools" conflicts with 0003's one tool | 0002:10, 294–299; 0001 spec.md A9 |
| S7: hook performance | Failed: the local launch-inclusive hook sample missed the 100 ms p95 gate (tree `4a67df8`, 2026-12-15) | 0002:295–299 |
| A10 evidence; S6 acceptance | Open: A10 evidence, A8 labelled and drift sets, Windows link setup, the remaining drift adjudication | 0002:10 |
| JavaScript review F2 | The owner's decision is open: accept that a JavaScript file that fails to parse stores no side symbols, or allow a change in `index.rs` and a test hook | 0002:352 |
| PR #32 (Windows alias) | On hold; owner decision | 0002:35 |
| Release notices | `THIRD_PARTY_NOTICES.md` must include the Linguist entry of `NOTICE`, which `Cargo.lock` does not list | 0002:170 |
| Cleanup | A short-TEMP reproduction directory outside the repository (51 entries, preserved as a ZIP) was not removed: deletion was blocked by policy | 0001:2883–2899 |

### For the owner to end

The approved change 0003 replaces or overtakes these; they stay open until the owner ends them.

| Obligation | State | Why it may be moot | Old record |
|---|---|---|---|
| "결국은 provemap의 모든 지원 언어를 비교 검증을 할것이고,codegraph, graphify 보다 빠르다는것이 증명되어야 한다. 또한 실시간으로 수정 및 삭제, 추가 되는 것도 감지를 해서 반영되어야 한다." (2026-12-07); 2026-12-11 asked to be far faster in every scope | Not proven | 0003 sets absolute limits (G5) and only reports comparisons | 0001:1836–1844, 0002:40 |
| Preliminary freshness comparison | 10 runs completed, 1 interrupted, 121 not started; retry decisions stay the owner's | 0003 drops the ratio gate | 0001:2428–2473, 0002:33 |
| Engine changes owe P4r's TypeScript speed session and graph-equality checks (2026-12-08) | No speed gate remains in 0003; equality is G4 | Same | 0001:2303–2309 |
| B7–B9 matrix, the B8(b) cap table, and the S1(a) re-check "B7 비교 실행 때 완전한 조건으로 재확인 (추천)" | Not run; S1(a) is "observed, qualification incomplete" | 0003 drops the B7 and B8 ratios | 0002:17, 82 |
| Unfinished 0001 and 0002: P5, P6, P9 (held-out A1 once), P10, P11; S6 acceptance, S8–S10; unmet criteria in their `spec.md` | Neither change is accepted | 0003 supersedes their open work | 0001 plan.md "Steps"; 0002:10, 26–35 |
| Revision 15/A1 (O-12; stage 4 final-source failure, cause unproven; stages 5 and 6; 100-B1, open and blocking) and revisions 13 and 14 | Approved, only on the frozen branch `poc/watch-path-identity` (`25204a8`); not on `main` | 0003 drops the frozen branches only if the owner agrees | 0002:29, 34 |
| PR #27 (one-line edit of 0001 `status.md`) | Open, conflicting | The file it edits is deleted | — |

## Known limits and defects

Recorded only in the deleted files; limits that architecture.md or language-support.md state are not repeated.

- The watcher's event channel is unbounded (`watch.rs`, `std::sync::mpsc::channel`); the bounded queue is only on the frozen branch (0001:2749–2752).
- Replacing a damaged database with an unreadable schema page depends on a writer retrying; not checked with `serve` (0001:490–493).
- `new C()` stays `resolved` to the class although `tsc` answers both the class and the namespace declaration (0002:341).
- A restamp whose new set holds every language with facts is not detected, and an earlier build sharing the engine id can restamp (0002:181).
- The cause of the first failure of `o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline` is unknown (0002:248, 290).
- The Java and JavaScript grammar forks have no recorded tag ruleset (O-3 names three repositories).
- The branch `poc/stage4-evidence-versioned-keys` (`e875512`) is local only; no tag preserves it.
