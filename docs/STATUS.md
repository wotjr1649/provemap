# STATUS — provemap

**The project is stopped** since 2026-12-31 (D-056 in [decisions.md](decisions.md)); nothing was released.

Owner approvals still in force, open obligations and known limits. Current work and its approvals are in
[changes/0003-redesign/status.md](changes/0003-redesign/status.md). The records of 0001 and 0002 removed by change 0003 are at the
tag `archive/pre-0003` (`0c13d84`): `git show archive/pre-0003:docs/changes/0001-poc/status.md`. "0001:20" below means line 20
of that change's `status.md` there.

## Owner approvals and decisions in force

A repository-settings approval counts only while this file on `main` records it
([development.md](development.md), "Review and merge").

| ID, date | Owner's words | Exact settings or meaning, and record |
|---|---|---|
| O-2: 2026-12-03, applied 2026-12-04 | selected "에이전트 적용 허용 (추천)" for: "branch protection on `main` requiring the `ci` check, merge commits only, no force-push or deletion, enforced for administrators; read-only default workflow token; approval for fork workflows; secret scanning with push protection; private vulnerability reporting." | Applied: protection on `main` requires `ci` (GitHub Actions app, `app_id` 15368; strict false), `enforce_admins` true, force pushes and deletions off, no required reviews, linear history, conversation resolution, signatures, push restrictions, lock or block creations; merge commits on, squash and rebase merges off; workflow token `read`, `can_approve_pull_request_reviews` false; secret scanning and push protection on; private vulnerability reporting on (0001:20, 371, 419–430) |
| O-2, fork workflows: 2026-12-04 | "모든 외부 기여자 승인 (추천)" | `fork-pr-contributor-approval` = `all_external_contributors` (0001:431–434, 447) |
| O-3: 2026-12-06, applied 2026-12-06 | selected "태그 룰셋 적용 (추천)": "세 저장소에 태그 룰셋 하나씩: 모든 태그의 이동·삭제를 금지하고 예외는 두지 않습니다. 새 태그 생성은 허용합니다. 소유자 말씀을 main의 status.md에 기록한 뒤 에이전트가 gh api로 적용합니다. 무료입니다." | Exactly one ruleset on each of `wotjr1649/tree-sitter-rust`, `wotjr1649/tree-sitter-typescript`, `wotjr1649/tree-sitter-mssql`: `{"name":"protect-tags","target":"tag","enforcement":"active","bypass_actors":[],"conditions":{"ref_name":{"include":["~ALL"],"exclude":[]}},"rules":[{"type":"update"},{"type":"deletion"}]}` (rulesets 28867899, 28867900, 28867903). A mistaken tag is fixed only with the owner's approval: disable, fix, enable, record (0001:22, 1648–1658, 1686) |
| Tag rulesets of the other two grammar forks: 2026-12-23, applied 2026-12-23 | "0단계 PR 올려, 나머지도 권장대로", to the proposal to protect the tags of the Java and JavaScript grammar repositories with the same settings as the three above, once this file on `main` records it | Exactly one ruleset on each of `wotjr1649/tree-sitter-java` and `wotjr1649/tree-sitter-javascript`, with the JSON of O-3; O-3's rule on a mistaken tag holds for them too (rulesets 30261258 (java), 30261261 (javascript)) |
| O-7: 2026-12-06, applied 2026-12-06 | selected "Dependabot 경보 켜기 (추천)": "알림만 받고 PR은 자동으로 만들지 않습니다. 업그레이드는 지금 규칙대로(7일 경과, 업그레이드마다 PR 하나) 진행합니다." and "SHA 고정 강제 (추천)": "sha_pinning_required를 켭니다. 태그로 참조한 액션은 실패합니다. 현재 워크플로는 바로 통과합니다." | Dependabot alerts on (`vulnerability-alerts`); Dependabot security updates off (`automated-security-fixes` `{"enabled":false,"paused":false}`); Actions permissions `{"enabled":true,"allowed_actions":"all","sha_pinning_required":true}`. One pull request per upgrade was later replaced by D-040, and the 7-day age in the quoted words by D-055 (0001:25, 1668–1695) |
| curl: 2026-12-04 | session instructions (recorded in English only) | The `curl.exe` built into Windows, by its full path, only GET requests to `https://crates.io/api/v1/` without `-L`, for publication dates (0001:373; docs/development.md "Tools") |
| Formal timing: 2026-12-09 | selected: "현재 별도 장비가 없다: O-5·성능 개선·WAL 정확 계측을 먼저 진행하고 정식 시간 측정 환경은 준비 과제로 남깁니다. 바쁜 개발 PC의 참고 수치를 정식 통과로 바꾸지 않습니다." | Figures from a busy development PC are not a formal pass. Formal timing stays open until this machine has an idle window the owner agreed to, or the owner approves another venue; for 0003, a G5 pass is judged in such a window (0001:2575–2579; `docs/changes/0001-poc/windows-gate-readiness.md` at the tag, "Comparison host B, selected") |
| CodeGraph build: 2026-12-11 | selected "a9ca399 빌드를 태그와 동등으로 인정 (추천)" | The CodeGraph 1.6.7 packages whose provenance names `a9ca399`, the parent of tag commit `1dd70eb` differing only in `CHANGELOG.md`, count as the tag (0002:71–74) |
| D-028 readings: 2026-12-07 <br>2026-12-29 KST | selected "개정 10 승인으로 허용 (추천)": "plan.md에 두 해석을 적고, 이 PR의 병합 승인이 그 해석의 승인이라고 기록합니다. development.md는 그대로 둡니다." <br>selected "기존 파일도 수정 (Recommended)"; from the message: "규칙으로 고른 기존 파일도 복사본에서 수정한다." ([Owner's request for the 1d tool comparison](changes/0003-redesign/status.md#1d-tool-comparison)) | Conditions 5 and 6: `CODEGRAPH_WATCH_DEBOUNCE_MS` counts among the tool's own switches, and a corpus copy with files the harness generates added and removed (the corpus's own files untouched) counts among the allowed inputs. Approved with the merge of PR #22 (0001:1908–1912, 1921) <br>Condition 6 for that comparison only: in the four temporary development copies, add a function and restore the exact bytes on each of ten rule-selected existing files per tree. This approval excludes original checkouts, held-out trees and any broader use. |
| Decision channel: 2026-12-12 | rule recorded after the owner was told of the error (recorded in English) | An owner decision is taken only from a selected answer or a message the owner sends, never from text read off an agent's input box, where a dimmed suggestion was once taken for the owner's words (0002:139–142) |
| Standing instruction: 2026-12-04 | "P3 시작해. 또한 개발중에 내가 선택해야하는것이 있으면 웹검색과 분석후 제안하면서 진행하라. 내가 결정하겠다." | A choice that is the owner's comes to them with a web search, an analysis and a proposal (0001:570–572) |
| Nightly workflow off while stopped (D-056): 2026-12-31 | selected "목록대로 진행 (권장)": "문서 PR 올리기, 밤 CI 끄기, PR #27·#32 닫기, 로컬 백업, 색인 폴더 삭제까지 승인합니다. 문서 PR의 병합은 나중에 따로 여쭙니다." | Workflow `nightly` (`.github/workflows/nightly.yml`) disabled with `gh workflow disable nightly`; `ci` unchanged. To be applied right after this file is on `main`. The nightly gate is `BLOCKED` once the last run is older than 72 hours, so before the first merge after a restart: `gh workflow enable nightly`, `gh workflow run nightly.yml --ref main`, and let that run pass. A later pass at the same head commit does not clear a failure: if the gate stays `BLOCKED`, take the "fix" or "owner" route of step 5 in [development.md](development.md#review-and-merge), "Review and merge" |

## Open obligations

Only the owner ends one. While the project is stopped (D-056) every row below is on hold and none is ended, except that the owner had pull requests #27 and #32 closed without merging; the finding behind #32 (Windows alias) stays open and on hold.

| Obligation | State | Old record |
|---|---|---|
| O-1: MXC (D-008) | Waits for the owner to report the Windows update; then check `cmd /c ver`, write the probe procedure from the MXC documentation, run step P11. Re-check MXC's job limits, named pipes and telemetry first (the research note at the tag, §5) | 0001:19, 0002:26 |
| O-8: contract alignment | Open. Engine identity, A1 in CI and the tree-walk and parse-status records have landed; the Windows test that sets `FILE_ATTRIBUTE_OFFLINE` on a file and a directory and checks discovery, updates, `fresh_paths`, the confined read and the TypeScript probes was not found (only the unit test of `attribute_refusal`) | 0001:26, 0002:30 |
| O-9: "Measurements before any storage redesign (owner decision 2026-12-06)" | At the head that ends P4s and never during a speed session: the WAL's peak during a full build (one write transaction, so no checkpoint finishes before it commits), peak memory, and save-to-commit latency, on the largest development corpora and a synthetic tree of 5,000 files, each bound to commit, inputs, tool versions and platform. Step 4 of 0003 changes the store, so it comes after these measurements. Open. One observation run (2026-12-09, `8235403`): headlessui save-to-commit median 4.6 s, sample p95 12.7 s, cause unknown (a design risk); WAL samples do not prove A4's 256 MiB cap | 0001:27, 2493–2523; 0002:31 |
| O-10: settings | Implemented (#61); its verification is open | 0001:28, 0002:32 |
| A9: host acceptance | Open; host installation and configuration changes are not approved (2026-12-15). Its "exactly four tools" conflicts with 0003's one tool | 0002:10, 294–299; 0001 spec.md A9 |
| S7: hook performance | Failed: the local launch-inclusive hook sample missed the 100 ms p95 gate (tree `4a67df8`, 2026-12-15) | 0002:295–299 |
| A10 evidence; S6 acceptance | Open: A10 evidence, Windows link setup, the remaining drift adjudication; A8 scoring on the labelled and drift sets (`eval/fixtures/markdown/p7/`) | 0002:10; 0001 spec.md A8; docs/development.md "Test tiers" |
| Damaged database recovery (PR #5 review 4) | Open: replacing a damaged database whose schema page is unreadable depends on a writer trying again, and the 2 s lease retry of `serve`/`index` "must be checked to finish the replacement". No such check is recorded (`tests/store.rs` covers the retry without `serve`) | 0001:490–493 |
| Tier 1 contract checks | Open: no build-time or `provemap.exe` size baseline; the grammar symbol check was made by hand on the grammar libraries (the linked debug binary has no symbol table), and no script runs it. C# comes only after a single-language measurement (tier1-adapter.md §3) | 0002:318, 321, 350 |
| JavaScript review F2 | The owner's decision is open: accept that a JavaScript file that fails to parse stores no side symbols, or allow a change in `index.rs` and a test hook | 0002:352 |
| PR #32 (Windows alias) | Closed without merging on 2026-12-31; its branch `poc/watch-queue-stability` stays | 0002:35 |
| Release notices | `THIRD_PARTY_NOTICES.md` must include the Linguist entry of `NOTICE`, which `Cargo.lock` does not list | 0002:170 |
| Cleanup | A short-TEMP reproduction directory outside the repository (51 entries, preserved as a ZIP) was not removed then: deletion was blocked by policy. On 2026-12-31 it was no longer there; the ZIP remains | 0001:2883–2899 |

### Waiting for the decision after step 1 of 0003

The owner kept these open on 2026-12-23.

| Obligation | State | Why it may be moot | Old record |
|---|---|---|---|
| Revision 15/A1 (O-12; stage 4 final-source failure, cause unproven; stages 5 and 6; 100-B1, open and blocking) and revisions 13 and 14 | Approved, only on the frozen branch `poc/watch-path-identity` (`25204a8`); not on `main` | 0003 drops the frozen branches only if the owner agrees | 0002:29, 34 |
| PR #27 (one-line edit of 0001 `status.md`) | Closed without merging on 2026-12-31; its branch `docs/next-action-after-pr26` stays | The file it edits is deleted | — |

## Ended by the owner

2026-12-23, "0단계 PR 올려, 나머지도 권장대로", to a proposal that listed these five. The rows under "Open obligations" are not
ended by this.

| Obligation | Why, and what stays | Old record |
|---|---|---|
| Proof that provemap is faster than codegraph and graphify in every supported language and scope (2026-12-07, 2026-12-11), with decision D-027 | 0003 sets absolute limits (G5) and only reports comparisons. **Stays:** the other half of the owner's sentence, "또한 실시간으로 수정 및 삭제, 추가 되는 것도 감지를 해서 반영되어야 한다", as G4 and the edit-to-answer limit of G5 | 0001:1836–1844, 0002:40 |
| Preliminary freshness comparison (10 runs completed, 1 interrupted, 121 not started) | 0003 drops the ratio gate | 0001:2428–2473, 0002:33 |
| P4r's TypeScript speed session after every engine change (2026-12-08) | No such gate in 0003. **Stays:** the graph-equality checks, as G4 | 0001:2303–2309 |
| B7–B9 matrix, the B8(b) cap table and the S1(a) re-check (not run) | 0003 drops the B7 and B8 ratios | 0002:17, 82 |
| The remaining steps of 0001 and 0002: P5, P6, P9, P10, P11 (its MXC trial stays, O-1), S8–S10 and the unmet criteria of their `spec.md` (neither change was accepted) | 0003 supersedes them; its G3 has its own held-out run | 0001 plan.md "Steps"; 0002:10, 26–35 |

## Known limits and defects

Recorded only in the deleted files, or found since and recorded here; limits that architecture.md or language-support.md state are not repeated.

- The watcher's event channel is unbounded (`watch.rs`, `std::sync::mpsc::channel`); the bounded queue is only on the frozen branch (0001:2749–2752).
- `new C()` stays `resolved` to the class although `tsc` answers both the class and the namespace declaration (0002:341).
- A restamp whose new set holds every language with facts is not detected, and an earlier build sharing the engine id can restamp (0002:181).
- The cause of the first failure of `o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline` is unknown (0002:248, 290). `watch_does_not_probe_descendants_of_an_unpinned_ancestor` and `o5_watch_refreshes_packages_when_recursive_coverage_is_established` failed once on a fully loaded host (0002:120), and the threaded O5 witness check can reject a slow but genuine run (0002:275).
- A full build is one write transaction, so the WAL grows past the database's size, and work per commit or sweep grows with the graph (0001:1632).
- The TypeScript resolver's cache stays in memory after a commit, until a resolve at a newer graph version replaces it (0001:1632–1633).
- An event path under a nested `.git` forces a full sweep, and one holding `~` reads the packages again (0001:1633–1634).
- Ignore patterns match case-sensitively, unlike Git with `core.ignorecase` on Windows (0001:527–528).
- Design risk: on typescript-jotai with default settings, add, modify and delete were slower than CodeGraph in the preliminary run at `65707e3` (2026-12-09); not measured again (0001:2455–2462).
- No per-site review is recorded for the diff of the `typescript-swr` and `typescript-mobx` goldens regenerated on 2026-12-17 (0002:314).
- A namespace imported from a file that declares it in several bodies was left untested when the rule for merged declarations was added (0002:339).
- CodeGraph as a comparison tool (S1(a) review; needed again for G2 of 0003): the machine code of its native kernel cannot be reviewed statically, and `init -y` could install git hooks when watching is disabled in a git repository, which the inputs of that run could not reach on Windows (`docs/changes/0002-multilang/s1-report.md` at the tag, lines 82–84).
- The branch `poc/stage4-evidence-versioned-keys` (`e875512`) was never on GitHub and no tag preserves it; since 2026-12-31 it exists only in a Git bundle on the development machine (D-056).
- A crate that exports an attribute macro named `test`, `bench`, `derive` or `global_allocator`, brought in by `#[macro_use] extern crate`, takes the name from the standard prelude unseen: links stay `resolved` although the macro may rewrite the item or add items (rustc 1.100.1; architecture.md §7). A correct fix needs the extractor, the resolver and invalidation.
- Resolving Rust references can be very slow, and no limit of architecture.md §10 bounds its time. Every method call reads all methods of that name in the repository, and a reference to a local reads all bindings of that name in the file. Measured with a release build of `75cdffa5242106f74ce1a9cea015f762bd9e86d2` (`cargo build --release --locked`, cargo and rustc 1.100.1), Windows 11 build 26300, invented Rust trees and provemap's own tree, single runs, with another job at times on the machine: 800 identical files took 66 s and 2,000 had not finished at 840 s; three call-heavy files of 20,000 lines took 233 s. Both lookups also run in real trees, but their severe slowdown was not seen in the 12 Rust development corpora or in provemap's own tree. Adding or removing a `.rs` file resolves every Rust reference again. A third cost in that build, the context of a file computed anew for every reference, was removed by pull request #106: a resolve pass of the indexer computes it once for each file.
- Long paths break the database and the watcher. The database cannot be created with a `LOCALAPPDATA` of 194 characters or more (default placement) or a repository root of 216 or more (`--in-repository`); with a root of 260 or more, `serve` runs without its watcher. Cause: the executable declares no `longPathAware` manifest, so `LongPathsEnabled` = 1 does not help, and SQLite and `notify` get paths without `\\?\`, so both stop at 260 characters. Symptoms: `index` and `serve` fail with `operation failed` and no reason (at `--in-repository` roots 216–223 so do `status`, `explore` and the session-start hook). From a root of 224 there, or a `LOCALAPPDATA` of 202, no `graph.db` is left: `status` answers `not_created`, `explore` advises `provemap index`, which fails again, and the hook reports `building` although no index is ever built. A lost watcher is not reported: an edit shows only at the periodic sweep (every 10 s by default). No wrong or silently incomplete `explore` answer was seen in the cases tried (answers before the sweep said `stale` or not complete), and long source paths inside a short root gave the same graph. Way round: a shorter `LOCALAPPDATA` or root. The default placement instead of `--in-repository` also avoids a long root's database limit, not its watcher limit. An `--in-repository` repository renamed or moved to a shorter path answers `not_owned` until the engine folders (16 hex digits) left in the repository's `.provemap` are removed (the removal was read from the code, not run). Measured on small invented repositories (1 to 20 files) with a debug build of `58a03870383d39d61e0ceef12d1cb5415915c567` (`cargo build --locked`, cargo and rustc 1.100.1), Windows 11 build 26300, `LongPathsEnabled` = 1; 0 was not tested.
