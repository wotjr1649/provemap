# 0002-multilang — Status

Working handoff. Update it whenever work stops.

| Field | Value |
|---|---|
| Stage | Build (S1 measured; S2 implemented on branch `poc/0002-s2-test-tiers`, in review) |
| Approval | Owner, 2026-12-11, in this session, selecting "revision 4 승인 (추천)" to the question naming PR #33 at head `67bae88` and the revision-4 text of intent, spec, plan, decisions D-032 to D-038 and docs/development.md condition 2. Only the status headers of those records and of the decisions changed after that head. |
| Approved records | The revision-4 record set, approved 2026-12-11: intent.md revision 2, spec.md revision 4, plan.md revision 3; D-032 to D-038 accepted. |
| Current step | S1 measured and reported ([s1-report.md](s1-report.md)): S1(a) both tools reflected every probed kind for TypeScript and Rust, but the registered qualification is incomplete (condition 7's environment-value comparison is missing; Markdown and T-SQL provisional); S1(b) all 72 cells 20/20; S1(c) `ci` median 1,020 s against B11's 600 s, with a proposed tier table. S2 (test tiers and CI, B11): the pull request on branch `poc/0002-s2-test-tiers` adds the parallel `ci` (jobs `fmt-policy`, `clippy`, `test`, `eval` with development A1 for Rust and TypeScript; prebuilt `cargo-deny` 0.22.1; cache; time budget), the nightly workflow and its merge-time gate, the tier table and the acceptance commands in docs/development.md. B11's budget is not yet observed: its first cold run is on that pull request. |
| Next action | Independent review of the S2 head, then the owner's merge approval, given also as the first-installation decision of docs/development.md ("Review and merge", step 5) because no nightly history exists yet (the pull request touches `.github/`, `scripts/`, `AGENTS.md` and `docs/development.md`). After the merge: dispatch the nightly workflow once on `main` (`gh workflow run nightly.yml --ref main`) and record the first cold `ci` total and the cache sizes. Then S3. |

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
