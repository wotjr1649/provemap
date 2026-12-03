# 0001-poc — Status

Working handoff. Update it whenever work stops.

| Field | Value |
|---|---|
| Stage | Design approved (revision 6); build not started |
| Approval | Owner, 2026-12-03, in chat: "웹검색과 서브에이전트로 적대적 검토, 검수, 리뷰, 평가후 문제 없으면 승인한다." (approve if an adversarial review with web search and subagents finds no problems). Condition met: the final check of revision 6 was CLEAN (no material findings); its six minor wording fixes were applied afterwards and not re-reviewed. |
| Approved records | intent.md, spec.md, plan.md revision 6 (2026-12-03); decisions D-011 to D-024 accepted |
| Current step | — |
| Last commit | see `git log` |
| Next action | Start plan step P0 on branch `poc/p00-workspace` from `main`; its merge needs the owner's approval (O-2 not yet done) |

## Open items

| ID | Item | Owner | Unblocks |
|---|---|---|---|
| O-1 | Windows update for MXC (D-008). When the owner says it is done: check `cmd /c ver` against the MXC requirement, then P11 starts by writing the probe procedure from the MXC documentation. Record the owner's message in the Log. | owner | P11 |
| O-2 | Repository security settings, after P0's first CI run: branch protection on `main` requiring the `ci` check, merge commits only, no force-push or deletion, enforced for administrators; read-only default workflow token; approval for fork workflows; secret scanning with push protection; private vulnerability reporting. **Authorized** by the owner on 2026-12-03: the agent applies exactly these settings once the `ci` check has run on the P0 pull request, then records them in the Log. | agent (authorized) | D-010 merges |
| O-3 | Optional: tag protection rulesets on the three grammar repositories, so their release tags cannot move. | owner | supply-chain hardening |

## Audit history

| Date | Records | Result |
|---|---|---|
| 2026-12-03 | revision 1 | HOLD (pre-build audit) |
| 2026-12-03 | revision 2 | HOLD (re-audit) |
| 2026-12-03 | revision 3 | Focused audits and confirmations; then an adversarial review (design, facts, security and licences, handoff) found problems |
| 2026-12-03 | revision 4 | Verification review found problems (Wilson-feasible gates, held-out secrecy, T-SQL oracle bias, worktree gitdir, review bound to head SHA, crate-relative mentions, trust-boundary paths, CI corpus fetch) |
| 2026-12-03 | revision 5 | Verification found two material gaps (held-out failure policy, judge files missing from D-023) and minor items |
| 2026-12-03 | revision 6 | Final check CLEAN; six minor wording fixes applied |

## Log

- 2026-12-03 — Repository workspace created locally; design records drafted from the research in
  [docs/research/2026-12-03-landscape.md](../../research/2026-12-03-landscape.md).
- 2026-12-03 — Design approved (revision 6). These records were pushed as the first commit on `main` of the new public
  repository `wotjr1649/provemap` (Apache-2.0); no CI, branch protection or other settings exist yet.
- 2026-12-03 — Owner, in chat, chose "에이전트 적용 허용 (추천)" (allow the agent to apply the O-2 settings after
  P0's first CI run) and agreed that this record is merged right away.
