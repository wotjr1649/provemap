# 0002-multilang — Status

Working handoff. Update it whenever work stops.

| Field | Value |
|---|---|
| Stage | Design (S0) |
| Approval | none yet |
| Approved records | none; intent.md, spec.md and plan.md are revision 1 drafts |
| Current step | S0: drafts written 2026-12-11 on branch `poc/c0002-design` from `main` `51e5c10`; adversarial review pending. |
| Next action | Independent adversarial review of the drafts; resolve findings; owner approval of the exact text. |

## Open questions for the owner

| ID | Question |
|---|---|
| Q1 | 0001 has open obligations and its Stage is not `done`. Proposed: set 0001's Stage to `suspended` (carried to 0002) once these records are approved, so that one change is active. |
| Q2 | Tier-1 symbols need a grammar per language; each grammar crate is a new direct dependency (AGENTS.md). Which languages, if any, before S9? |
| Q3 | Preservation of the frozen branch `poc/watch-path-identity` (326 commits beyond `main`, local only): push it unchanged to this repository as an archive branch, or keep it local. |

## Carried from 0001

Unchanged, with their 0001 records: O-1 (MXC), O-2/O-3/O-7 (repository settings), O-5 and O-6, O-8 and O-10 (settings
and contract alignment), O-9 and the preliminary freshness comparison (10 completed, 1 interrupted, 121 not started;
superseded in method by B7/B9 only if the owner approves that), O-11, and on the frozen branch O-12, stage 5 and 6
obligations and finding 100-B1, which stays **open and blocking** for any return of revision 15/A1 code. PR #32 stays
on hold.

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
