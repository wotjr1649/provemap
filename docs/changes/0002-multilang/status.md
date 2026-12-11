# 0002-multilang — Status

Working handoff. Update it whenever work stops.

| Field | Value |
|---|---|
| Stage | Build (S1 and S2 merged; S3 pull requests A (#37) and B (#38) merged; S3 pull request C (#39) under exact-head review) |
| Approval | Owner, 2026-12-11, in this session, selecting "revision 4 승인 (추천)" to the question naming PR #33 at head `67bae88` and the revision-4 text of intent, spec, plan, decisions D-032 to D-038 and docs/development.md condition 2. Only the status headers of those records and of the decisions changed after that head. |
| Approved records | The revision-4 record set, approved 2026-12-11: intent.md revision 2, spec.md revision 4, plan.md revision 3; D-032 to D-038 accepted. |
| Current step | S3 (data location, B10, D-034), pull request C of three: in-repository mode (`Placement::InRepository`, `<root>\.provemap\<engine-id>`) and the git index reader (`git_index`: hand-written SHA-1, grammar, limits, linear work), the `GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE` refusal, the gitdir-file read, the `.provemap` container and sibling admission, and exclusive creation with `.gitignore` as its first file. Pull request A merged into `main` as `ee57ff4762c210e08afa1726a14dd75107ef5528` (PR #37) and pull request B (the `.provemap` exclusion) as `6a738225fc40f6028dda2bfa6158e95f4731c8c2` (PR #38). S1 and S2 are recorded in the Log. Pull request C (branch `poc/0002-s3-inrepo`) is implemented and awaits its exact-head review. |
| Next action | Independent exact-head review of S3 pull request C; the owner's merge approval (it touches `docs/architecture.md` and `docs/development.md`). Then S4. |

## Open questions for the owner

None open. Answered 2026-12-11 (Log): 0001 is suspended and 0002 is the only active change; tier 1 waits until after
S9; the frozen branch is archived in this repository after a public-history scan; in-repository mode checks the git
index and refuses when unsure. Pending by design: the B8 cap table, after S8's baseline.

## Carry map from 0001

0001 is suspended, not accepted (D-038). Its status.md at `51e5c10` and, for revision 15/A1, at the frozen branch's
head `25204a8` keep the full records; this map only routes them.

| Item | State | Next step | Prerequisite |
|---|---|---|---|
| O-1 MXC | open, waiting for the owner | S10 (P11) | owner reports the Windows update |
| O-2, O-3, O-4, O-6, O-7, O-11 | done or closed as recorded | — | — |
| O-5 failure isolation (revision 12) | merged on main | its scope is kept engine-wide by B2(c) | — |
| Revisions 13 (watch queue) and 14 (watch-store admission) | approved; implemented only on the frozen branch; not on main | frozen; each returns only as its own slice re-reviewed against main when a 0002 step needs it (none does now) | that step's design review |
| O-8 engine identity, A1 development in CI, contract alignment | open | S4 first pull request; A1 in CI with S2 (touches `.github/`) | owner merge approval for `.github/` |
| O-9 storage measurements | open | S1 and S8 registrations | — |
| O-10 settings | open | S7, before S8 | design review; D-030 |
| Preliminary freshness comparison | 10 completed, 1 interrupted, 121 not started; states kept | superseded in method by B7/B9 at S8 and S10 | retry decisions stay the owner's |
| Revision 15/A1: O-12, stage 4 final-source failure (final-a1, cause unproven), stages 5 and 6, 100-B1 (open, blocking) | frozen on `poc/watch-path-identity` | none unless the owner decides a return after S1; every listed obligation must then close first | S1(b) evidence and owner decision |
| PR #32 (Windows alias) | on hold | owner decision | — |

## Log

- 2026-12-11 — Owner, in the session that started this change (verbatim request, then selections):
  "어떻게 하는게 좋을지 right pane의 codex와 함께 웹검색을 하고 심층 분석해서, 종합후 UI 선택형으로 전부 제안하라. 언어 지원이라는 것은 각 프로젝트별, 개발자 별로 사용 언어가 다를텐데 해당 프로젝트에서 확인되는 언어를 파악해서 코드 지도를 만들고, 문서 가 있다면 문서가 어떤 코드 개발 에 연결 되어있는지 매핑하는것 을 원한다. … 모든 언어를 파싱, 추출, 해석, 증분, 저장 후 반영 시간, 조회, 전체 인덱싱 속도 비교, 해당 저장소 그래프 내용 전부 제거하고 나서 재 파싱해도 동일한 구조로 구성이 되는지도 검증을 해야하고, 모든 범위에서 codegraph와 graphify 보다 월등하게 빨라야 한다. 또한 독창적인 개성도 있고, 성능, 메모리도 증명 되어야 한다. 그리고 현재 테스트와 구현 방식이 너무 느리다. 과설계, 과테스트 하는 부분은 없는지도 누락없이 전수 조사하라. 파싱 결과 db는 저장소 별로 만들것인지 아니면 중앙에서 하나로 관리 할 것인지도 판단 요청한다."
  Selections (option labels): 그래프 구조 "저장소 1개 그래프 + 언어별 분할"; DB 위치 "저장소별 DB, 중앙 폴더 보관";
  언어 지원 "자동 감지 + 단계별 지원"; 개발 순서 "혼합 지도·문서→코드·조회 먼저"; watcher "동결 후 main 기준 재출발";
  테스트 정책 "계층화 + 언어 공통 적합성"; 진행 절차 "작은 수직 단위 + 검토 2회"; 변경 관리 "새 change 0002로 시작";
  속도 목표 "셀별 중앙값 2배·p95 1.5배"; 메모리 "측정 후 상대+절대 상한"; 다음 단계 "제안서 작성 + 제한된 측정";
  차별점 "검증 가능한 답, 재구축 동일성 보장, 문서→코드 매핑과 drift, T-SQL·Windows·로컬 전용".
  Tool versions: graphify "7일 지난 릴리스. 결정은 폐기하고 최신 버전인 0.9.129로 한다."; CodeGraph "가장 최신 버전으로 진행한다. 가장 최신 버전은 tag를 뜻한다. 결정에서 수정해야하는 부분이 있으면 수정하라."
  Later: "그리고 로컬 db는 .gitignore처럼 추적안되게 관리 해야 한다. git 추적이 되면 안될것 같다 . 이것도 codex와 함께 판단 요청한다."; selections 의존성 기준 "도구 본체만 예외, 의존성은 7일 유지"; 내부 전용 "외부 기본 + 명시적 내부 모드"; 추적 확인 "새로 만들 때만 확인, 강제 추가는 한계 명시".
  Then: "0002 초안 작성 진행하고 codex로 적대적 검토, 검수, 리뷰 받아라". These are directions, not approval of any record.
- 2026-12-11 — Review 114 of revision 1 (`ed0a1b2`): HOLD, 16 open findings (3 blocking). Owner selections on its
  questions: 추적 증거 "자체 인덱스 경로 검사, 모르면 거부"; 0001 처리 "0001 보존·중단, 0002만 활성"; 1단계 언어
  "S9 이후로 보류, 0단계 감지만"; 동결 브랜치 "공개 이력 검사 후 원격에 보관 push". Revision 2 answers every finding.
- 2026-12-11 — Frozen branch `poc/watch-path-identity` archived unchanged at `25204a8` (owner: "공개 이력 검사 후 원격에 보관
  push"). Scan before the push, over every commit beyond `main`: absolute host paths, account e-mail and common
  credential-token patterns 0 hits (file and line only would have been printed); no binary file; no blob over 1 MB.
  No pull request was opened.
- 2026-12-11 — Review 115 of revision 2 (`be5ab53`): HOLD, 6 open findings (1 blocking: full-index p95 and cold cache
  had been dropped). Revision 3 restores them and answers the rest; it also corrects the base: main has revision 12,
  not 13 and 14.
- 2026-12-11 — Review 116 of revision 3 (`c589dc7`): HOLD, 1 open finding (the engine-directory allow-list omitted
  the reset marker `graph.db.reset`). Revision 4 admits it and tests the blocked-replacement case.
- 2026-12-11 — PR #33 opened at `67bae88`; Reviewer report (Codex) at that head: 0 open findings, posted to the pull request.
- 2026-12-11 — **Approval.** Owner, asked whether to approve the exact revision-4 text at PR #33 head `67bae88` (intent,
  spec, plan, decisions D-032 to D-038, docs/development.md condition 2), selected "revision 4 승인 (추천)". Applied: the three records'
  status lines read approved, D-032 to D-038 read accepted, Stage moves to Build. Merge of PR #33 is not approved by this
  and needs the owner's approval at its final head.
- 2026-12-11 — PR #33 merged as `6820796` after the owner's merge approval at head `fd55dcb` (quoted in the pull request).
- 2026-12-11 — S1 measurement plan drafted and reviewed: 121 HOLD (8), 122 HOLD (4), 123 HOLD (2), 124 PASS (0). The
  probe harness now checks each tool's initial definitions and stops at its first harness failure.
- 2026-12-11 — PR #34 (S1 plan revision 4 and probe harness) merged as `cdc9188` after the owner's merge approval at head
  `2fd6d25` (quoted in the pull request); Reviewer report (Codex) 0 open findings at that head.
- 2026-12-11 — S1 run (manifest under the S1 evaluation directory). CodeGraph provenance check (c) failed as written: the
  registry's SLSA provenance names `a9ca399`, the parent of tag commit `1dd70eb`, differing only in `CHANGELOG.md`.
  **Owner decision**, asked whether to accept it, selected "a9ca399 빌드를 태그와 동등으로 인정 (추천)" (accept the a9ca399
  build as equal to the tag). Static review 126: 0 blocking. Probes 4–7: 30/30 each; the before/after snapshot did not compare environment-variable values other than `PATH`, so the registered qualification is incomplete. S1(b) driver reviews 127 HOLD (7),
  128 HOLD (3), 129 PASS (0); self-check ALL PASS on both builds; units 8–13 exit 0, no failed observation. Local
  `cargo test --workspace` on `MAIN`: 5 host-dependent failures (4 confine OS error 1314, 1 `mklink /J`), kept.
- 2026-12-11 — Owner decisions after the S1 velocity analysis (review 132), by selection UI; labels as selected, all the recommended options:
  1. S2 CI: "병렬 job + 사전빌드 deny (추천)" — keep every PR check, seed count and mutation; pinned prebuilt cargo-deny with checksum; safe cache; split into parallel Windows jobs, `ci` passes only when all succeed. Estimate 430–550 s, unverified.
  2. Test budget: "시간 예산 규칙 (추천)" — PR tier total <= 600 s (B11); local full cargo test about 2 min; a stress/observation test over 60 s goes to the nightly tier from the start; a nightly failure blocks the next merge; existing PR tests and binary layout unchanged.
  3. Invalidation: "S4 언어 분할 후 별도 slice (추천)" — keep S3 then S4; S4 isolates language partitions first; same-language narrowing later as a small separate slice once differential and mutation proof exist (plan amendment if scope changes).
  4. Process: "승인된 plan대로 2회 검토 (추천)" — per slice one design review and one exact-head implementation review; re-review only open findings; registration only for measurements, no per-run predictions for ordinary tests; status as summary plus links.
- 2026-12-11 — Owner decision on the incomplete S1(a) qualification: asked "S1(a) 자격 판정이 미완료입니다. ... 어떻게 처리할까요? (결정은 다음 status 갱신에 기록합니다)", selected "B7 비교 실행 때 완전한 조건으로 재확인 (추천)" (re-check under complete conditions in the B7 comparison run, with the snapshot script fixed; until then S1(a) stays "observed, qualification incomplete").
- 2026-12-11 — Reading of B11 for S2, from decision 2 above ("PR tier total <= 600 s (B11)"), not new owner words: the 600 s limit measures the whole required workload of a `ci` run (all its jobs, setup included), not the aggregating job alone. docs/development.md ("CI") defines the clock.
- 2026-12-11 — S2 design review 134: HOLD, 5 open findings (nightly gate inside `ci` cannot hold a green pull request; the attempt rule blocks the fix path; the unblock rule does not prove a fix; the budget was sampled before the run ended; the 60 s rule could move existing PR tests). The implementation answers them: the nightly gate is a merge-time script (`scripts/nightly-gate.ps1`, docs/development.md "Review and merge", one clause in AGENTS.md "Authority"); `ci` has no attempt rule; the budget check is `ci`'s last step with a 15 s margin and the completed total is recorded; the 60 s rule places only new tests in nightly, and moving an existing PR test needs the owner's approval here.
- 2026-12-11 — S2 post-merge record. Pull request #36 merged as `761214b8d4cd66b310446af83d3fc4eb5c69757d` (owner approval at head `2b9a7cb`, given also as the first-installation decision of docs/development.md). B11 on the pull request: run 48767607116 at `6f8e3e6` took 477 s (queued 1 s), run 48769074324 at `2b9a7cb` took 496 s (queued 2 s), both cold and green. The push to `main` (run 48770761512 at `761214b`) took 486 s (queued 2 s), green. Caches saved: eval-release 543,970,947 B, test 882,433,048 B, clippy 525,921,354 B, fmt-policy 408,227,630 B (about 2.36 GB of the 10 GB limit). The nightly workflow was dispatched on `main`: run 48770776243 at `761214b`, green (11:11:40Z to 11:22:05Z); its gate prints CLEAR.
- 2026-12-11 — Owner decisions for S3 (selection UI; recorded here in the first S3 pull request, as the owner asked):
  1. SHA-1 for the in-repository mode's check of the git index checksum. Question: "S3의 저장소 내부 모드는 git index 파일의 끝 체크섬(SHA-1)을 검증해야 합니다. 현재 의존성에는 SHA-1이 없습니다. 어떻게 하시겠습니까?" Selected: "직접 구현, 의존성 없음 (추천)" (about 40 lines of safe Rust, verified with FIPS 180-4 vectors and real git indexes; no Cargo change). Applies from pull request C.
  2. Alternate data streams. Question: "git index 항목 이름이 `.provemap:stream`처럼 NTFS 대체 데이터 스트림 형태면, 체크아웃할 때 .provemap 안에 기록될 수 있습니다. spec의 Windows 이름 규칙(대소문자, 끝 점·공백, 8.3)에 이 경우도 포함해 거부하시겠습니까?" Selected: "포함해 거부 (추천)". Reading this implies, recorded here because spec B10 does not say it: the data-name test cuts a name at its first `:` before the other rules (trailing dots and spaces, case, 8.3 alias), so `.provemap:stream`, `.PROVEMAP.:x` and `PROVEM~1:x` are all data names. It refuses more only and changes no approved record. Applies from pull requests B and C.
- 2026-12-11 — S3 pull request A implemented on `poc/0002-s3-data-location` (design: reviews 142, 144 and 146 held it three times; review 146's findings F11 and F12 are resolved in this pull request, F13 and F14 in the design for pull request C). Contents: default-mode placement (refuses a location equal to, containing or inside the root, inside a git worktree or repository directory, or one it cannot decide); a directory pin (no delete sharing; verified on the handle and by its final path); creation relative to the pin with `NtCreateFile`; the initialization protocol (a creator holds its new directory exclusively until the first file is complete, then hands over; followers wait one bounded deadline, `INIT_WINDOW`, 2 s, at the initial pin, at every probe and at every creation, then refuse `init_incomplete`; no clock or age rule); the owner record `owner.record`; read-only admission of the engine directory; `Writer::open_placed` and `Reader::open_placed`; file identity compared as the full `FILE_ID_INFO` (volume serial and 128-bit id), refused when the file system gives none. The low-level `Writer::open`, `Reader::open` and `Lease::try_acquire` keep their explicit paths and say so in their documentation. The only Cargo change is the `windows-sys` feature list (`Win32_Security`, `Wdk_Foundation`, `Wdk_Storage_FileSystem`); no new crate and `Cargo.lock` is unchanged.
- 2026-12-11 — S3 pull request B implemented (design §2.6, tests B1–B9 in `tests/exclusion.rs`): one shared name predicate (`data_name::is_data_name`: cut at the first `:`, drop trailing dots and spaces, ASCII-case-insensitive `.provemap` or `PROVEM~<digits>`, which includes the owner's 2026-12-11 answer on alternate data streams) is applied first in the discovery walk, in `built_in`/`may_exist`, in the package scan and its link-target check, and at the start of the watcher's `classify`. B9 here uses a low-level writer inside `<root>/.provemap`; the in-repository placement itself is pull request C. A data-named placeholder cannot be injected into the walk, so B2 covers links (junctions) only.
- 2026-12-11 — S3 pull request A post-merge record. Pull request #37 merged as `ee57ff4762c210e08afa1726a14dd75107ef5528`. Heads: `af06289` (implementation), `59632c1` (tests A22, A33, A35), `ad1c778` (the CI `a12` fix and review 148's findings), `bc6b5c9` (review 152's finding). Reviews: 148 HOLD (3: drive-relative bases, the unchanged-files proof, a follower reaching the held directory), 152 HOLD (1: the release sender outside the thread scope hung a failed assertion), 154 PASS, 0 open findings at `bc6b5c9`. CI: run 48780336726 at `59632c1` failed (test `a12` injected its probe error only for a temp-directory spelling the hosted runner did not produce; fixed in `ad1c778`, the failure kept and not re-run); run 48782322154 at `ad1c778` and run 48783418692 at `bc6b5c9` succeeded; B11 totals 242 s, 279 s and 269 s. Nightly gate before the merge: clear (run 48770776243). **Owner approval**, asked "PR #37(0002 S3 1/3: 데이터 위치 기본 모드·소유 기록·admission, head bc6b5c9) 병합을 승인하시겠습니까? CI 통과, 리뷰 PASS(남은 지적 0건), nightly 게이트 CLEAR입니다.", selected "PR #37 병합 승인 (bc6b5c9)" (quoted in the pull request).
- 2026-12-11 — S3 pull request B post-merge record. Pull request #38 merged as `6a738225fc40f6028dda2bfa6158e95f4731c8c2`. Heads: `d7bb683` (implementation), `1c1bce2` (review 155's finding; the junction tests `b2` and `b4` are Windows-only), `345180d` (the `a26` lease race). Reviews: 155 HOLD (1: the watcher's root boundary was case-sensitive), 158 PASS at `1c1bce2`, 160 PASS, 0 open findings at `345180d`. CI: run 48785289428 at `d7bb683` (required `ci` succeeded; the informational `linux` job failed because `b4`'s junction fixture does not exist on Linux), run 48788011636 at `1c1bce2` and run 48789140598 at `345180d` succeeded; B11 totals 251 s, 282 s and 242 s. The `a26` test of pull request A (on `main` since `ee57ff4`) failed once in a local workspace run (log kept); the design does not give the creator the lease, so `a26` now asserts that exactly one of creator and follower holds the writer; under load 1 of 30 runs failed before the change and 0 of 30 after. Nightly gate before the merge: clear (run 48770776243). **Owner approval**, asked "PR #38(0002 S3 2/3: .provemap 하위 트리 제외, head 345180d) 병합을 승인하시겠습니까? CI 통과(linux 포함), 리뷰 PASS(남은 지적 0건), nightly 게이트 CLEAR입니다. main에 있던 a26 테스트의 경쟁 조건 수정도 함께 들어갑니다.", selected "PR #38 병합 승인 (345180d)" (quoted in the pull request).
