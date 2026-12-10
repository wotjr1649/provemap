# Watcher identity amendment A1 — verified absence of a non-mapped native duty

Status: approved by the owner on 2026-12-10 (status.md), exact file SHA-256 recorded in status.md. This record amends the
approved revision-15 amendment [watch-path-identity-revision15.md](watch-path-identity-revision15.md) ("R15"). That
file stays byte-for-byte frozen. Where this record and R15 conflict, this record governs, and only for the clauses
listed in its section 9. Every other R15, revision-13 and revision-14 clause, gate, bound, seed, pin and venue is
unchanged.

## 1. Purpose

An atomic save writes a staging name T, then renames it over the saved name F. Under R15 the staging duty at T is
refused when T is gone, and that forces full recovery. A1 lets a narrowly eligible duty be covered by a proof that its
own name is absent now.
- A1 never covers a duty by another path's read.
- It uses no file-ID equality between two names, and copies no facts.
- It records absence as absence, never as a read.

## 2. Eligibility

A WATCH native-debt row loaded by attempt A is *eligible* only if all of E1–E6 hold. Otherwise it is *ineligible*, and
R15 applies to it unchanged.

- **E1, roles and type.** Its uncovered roles are a non-empty subset of {Content, FileTarget}, and its tuple's verified
  type is File.
- **E2, complete map and no row.** Both checks are read in the committed snapshot S_A from which A loads its debt, in
  that same read transaction:
  - `native_map_valid` is exactly `"true"`;
  - the reserving identity lookup (R15:153–154, at most two rows) for the tuple's (volume, file ID) returns zero rows.

  Invalid, missing or unreadable validity, any row, or lookup pressure makes the duty ineligible. Pressure follows the
  existing whole-batch rule.
- **E3, live registration.** The tuple's volume serial, root ID, registration and generation equal the live
  registration context L_A that the watch loop passes to A (section 6.1). A persisted tuple from an earlier session, a
  replaced root or an older generation is ineligible.
- **E4, non-alias spelling.** No component of the duty's logical path is 8.3-shaped under the existing
  `short_name_prefix` rule, and its first component is not a literal `.git`.
- **E5, writer invariant.** Invariant W (section 5) holds for this cache.
- **E6, name gone.** One of two triggers applies:
  - A's verified read of the duty returns exactly `Refused(Missing)`;
  - A's sweep did not discover the duty's identity, the guard of section 4.2.

  E6 only triggers the observation. It is never evidence of absence.

**Lemma M (eligibility cannot launder provenance).** Under W, `native_map_valid` can become true again only through an
attested native full read. That read covers every then-registered duty (R15:214–215; ARCH §5). So if S_A has a valid
map, the map was valid in every committed state since the duty's registration COMMIT. While validity holds, a row
carrying X can leave `native_ids` only in two ways:
- a removal of its path, committed by an attempt that loaded every WATCH duty. It covered, kept or recovered this one;
  under A1 a mapped duty is ineligible and recovers;
- a witnessed replacement at that path. It would have refused the expected-ID read of this duty (R15:173–176) and
  recovered.

An unwitnessed replacement or a failed read deletes validity (R15:161–162; ARCH §5), which defeats E2. A duty
registered through the mapped branch therefore cannot reach E2 by losing its row. A mapped duty stays mapped and
recovers.

## 3. Typed absence observation

For an eligible duty with logical identity I, the following are defined:
- leaf `L` and parent logical path `prel` (components c_1…c_k; k = 0 when the parent is the root);
- every committed spelling of I in S_A under `path_identity`, the set C_I. Each spelling s has its own parent spelling
  prel_s and leaf L_s. Folded equality of parent strings proves nothing about which physical parent a spelling names:
  a case-sensitive ancestor can hold distinct directories whose names differ only in case. O1b proves the parent of
  each s;
- the tuple: volume V, file ID X, parent ID Q.

The observation's result is *Absent* only if every step O1–O6 succeeds. **Every other result is NotAbsent, and NotAbsent
is full recovery** (`StoreError::WatchUnverified`). A traced `AbsenceObserving { identity }` event marks its start, and
`AbsenceObserved { identity, absent }` its result.

**Name rule.** Every component and leaf passed to O1 or O2 must be a single non-empty component: no `\`, `/` or `:`, and
not `.` or `..`. Anything else is NotAbsent.

**Handle-relative open (HRO).** Every open in O1 and O2 is one `NtOpenFile` with:
- `OBJECT_ATTRIBUTES.RootDirectory` = an already checked directory handle;
- `ObjectName` = one component;
- `Attributes` = `OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE`;
- all share modes;
- `FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT` plus the options listed per step.

The name is therefore resolved in the directory object the handle refers to, never through a pathname. With
`OBJ_DONT_REPARSE`, a reparse point fails the open (`STATUS_REPARSE_POINT_ENCOUNTERED`) instead of being followed
(OBJECT_ATTRIBUTES documentation; calibrated by K0).

- **O1, handle-bound descent to the checked parent H.**
  - *Root.* H_0 is opened through the existing checked root open of the registered root. It must be a directory, not a
    reparse point, with volume serial V and file ID equal to L_A's root ID. The root's own ancestors are outside A1;
    root replacement keeps its existing detection and recovery.
  - *Descent.* For each component c_i, open H_i by HRO relative to H_{i-1}, with access
    `FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE` and the added option `FILE_DIRECTORY_FILE`. Any status
    other than success is NotAbsent.
  - *Per-handle checks.* Before H_i is used for the next step, it must meet all of the following:
    - a directory, not a reparse point;
    - none of the placeholder, offline or recall attributes in the existing refusal set;
    - its case-sensitive flag clear (`FileCaseSensitiveInfo`).

    H_0 must also meet these. H_{i-1} may be closed once H_i is checked. H = H_k. The case-sensitive check applies to every
    directory of the prefix, not only to H.
  - *Checks on H.* H must not be delete-pending (`FileStandardInfo`). Its volume serial must be V, and its file ID must be
    Q, compared as R15:55–57 requires.
  - *Consistency, not confinement.* The final path (`GetFinalPathNameByHandleW`) equals root/`prel` under
    `path_identity`, inside the root. Confinement comes from the descent: every object was opened relative to a checked
    handle, starting at the checked root, and no reparse point was followed.
- **O1b, parent proof for every spelling to be retired.** For each s in C_I whose parent spelling prel_s is not
  byte-identical to `prel`, run a separate O1 descent from H_0 over prel_s's own components, as committed and not folded.
  It ends at a handle H_s.
  - H_s must pass the same per-handle checks.
  - It must have volume serial V and file ID Q: it must be the same directory object as H.
  - Any failure, or any other ID, makes the whole observation NotAbsent.
  - When prel_s is byte-identical to `prel`, H serves as its proof.
  - Only after every s in C_I has a proved parent equal to (V, Q) may the observation continue. A spelling whose
    parent is a different object is never retired by this observation; its presence makes the result NotAbsent.
- **O2, handle-relative leaf lookups.** For L, and for every L_s of C_I, open by HRO relative to H, which O1b proved to be
  each spelling's parent object, with
  access `FILE_READ_ATTRIBUTES | SYNCHRONIZE` and no file/directory option.
  - Only `STATUS_OBJECT_NAME_NOT_FOUND` counts as not found.
  - A successful open is closed at once, with no read, and is NotAbsent. So is every other status, including
    `STATUS_OBJECT_PATH_NOT_FOUND`, `STATUS_DELETE_PENDING`, `STATUS_ACCESS_DENIED`, `STATUS_SHARING_VIOLATION`,
    `STATUS_REPARSE_POINT_ENCOUNTERED` and `STATUS_OBJECT_NAME_INVALID`.
- **O3, complete fold scan of H.** Enumerate H with `GetFileInformationByHandleEx`: the first call uses
  `FileIdBothDirectoryRestartInfo`, the rest `FileIdBothDirectoryInfo`, into one 64 KiB buffer aligned to 8 bytes (a
  `u64` array).
  - The scan is complete only when a call returns FALSE and `GetLastError` is `ERROR_NO_MORE_FILES`. `GetLastError` is
    read only after a FALSE return. Any other FALSE status, including `ERROR_MORE_DATA`, is NotAbsent.
  - Parsing each returned buffer, from offset 0:
    - (i) The fixed header (all fields before `FileName`) must fit inside the buffer before any field is read.
    - (ii) `NextEntryOffset == 0` marks the final record of the buffer and is valid.
    - (iii) A nonterminal `NextEntryOffset` must be a multiple of 8. It must make progress (be greater than 0) and be at
      least the header size plus `FileNameLength`. A complete next header must fit inside the buffer.
    - (iv) `FileNameLength` must be even, and the name must lie inside the record: inside the buffer, and before the next
      record for a nonterminal entry.
    - (v) `ShortNameLength` is a signed `CCHAR`. A negative, odd or greater-than-24 value is rejected before it is
      converted to a length, and the short name must lie inside the fixed 12-unit `ShortName` array.
    - Any violation is NotAbsent.
  - Each long and short name is decoded from UTF-16. An ill-formed name is NotAbsent. A name equal under
    `path_identity` to L or to any C_I leaf is NotAbsent.
  - Entries are compared and discarded, and none is retained. Eligible duties in A whose proved parent is the same
    (V, Q) share one scan. Grouping is by that proved object identity, never by a folded parent string.
- **O4, re-check H.** Re-read volume, file ID, attributes, delete-pending state, the case-sensitive flag and the final
  path on H, and the file ID and case-sensitive flag on every retained H_s. Each must still equal what O1 and O1b
  accepted.
- **O5, no content, no ID opens, no reparse following.**
  - No file content is read. The opens in O1 and O2 are directory-list or attribute-only.
  - Nothing is opened by ID (R15:58 unchanged).
  - Every name resolution is a single component relative to a checked handle with `OBJ_DONT_REPARSE`, so no reparse
    point is followed and no substituted prefix is traversed. O3 reads only H's entries.
  - These opens and the scan are not content reads for the physical read counter.
- **O6, budget and stop.** One attempt's scans may examine at most **B_scan = 65,536** directory entries in total. This
  is a new work bound proposed for owner approval; it is not a latency bound, and no existing limit changes. Exceeding it
  makes every remaining observation in A NotAbsent. The stop flag is checked after every buffer with the existing stop
  semantics. Buffer, decode copies (at most 255 UTF-16 units each for the long and short name) and fold copies are
  charged to the existing probe-buffer reservation before allocation.

**Effect of Absent.** In A's single COMMIT:
- every spelling in C_I is retired as absent; facts are removed and `native_ids` cascades. Each of these spellings had
  its parent proved to be (V, Q) by O1b and its leaf proved absent there by O2 and O3;
- the duty's uncovered Content and FileTarget roles are covered;
- A's coverage record has the kind *verified absence* for I.

Absent is never recorded as a read or a target read, proves nothing about any other name, and copies nothing. Committed
coverage is shown only by the committed snapshot: the row covered and C_I retired. The `AbsenceObserved` trace alone is
not that evidence. A loss at the final cut, BUSY, or an error before COMMIT discards the result. The duty stays
uncovered, and a later attempt observes again.

## 4. Where it runs

- **4.1 Named attempts.** In the verified-read arm (index.rs:1393–1420), only `Err(ReadError::Refused(Refusal::Missing))`
  for an eligible duty runs the observation. Every other refusal, and Missing for an ineligible duty, stays
  `WatchUnverified`. `Io` stays the ordinary failed input.
- **4.2 Sweeps.** The missing-duty guard at index.rs:973–979 stays where it is, before the path loop and before any read.
  For each duty the walk did not discover, it runs the observation if the duty is eligible; otherwise it returns
  `WatchUnverified`. An Absent identity is retired before the case-only loop (index.rs:981–) runs.
- **4.3 Routing.** This supersedes, for eligible input, the review-68 B1 correction "Missing at routing is full
  recovery". It applies when a native Content record (unmapped, with the map valid at routing) or a FileTarget record
  for a File fails its positive metadata proof with exactly Missing. Its spelling meets E4, so the routing registers a
  WATCH duty at the record's resolved logical identity with the record's tuple and role. It does not first apply
  ignore, admission or package classification.
  - The raw name's separate package and ambient signals are unchanged.
  - Every other routing failure, and every input that does not meet E4, is full recovery.
  - A mapped Content record keeps its mapped duty. Its Missing outcome is full recovery.
  - At the attempt, such a duty either takes 4.1/4.2, or, if its name exists again, takes the ordinary verified read.
    An unadmitted or ignored present object refuses, which is full recovery.
- **4.4** The r1 F5b cross-identity helper is withdrawn. F5a (an Old record registers no tuple) is independent.

## 5. Premises and soundness

**Venue assumptions.** These hold on the supported local-NTFS venue. They are prerequisites calibrated by K0–K2 in
section 10 before A1 is enabled, not documented guarantees. If a calibration fails, A1 stays unavailable and the
failure goes to the owner.
- **V-H.** An HRO resolves its single component in the directory object its RootDirectory handle refers to at the time
  of the call, whatever that directory's current or former path names. With `OBJ_DONT_REPARSE` it fails rather than
  follow a reparse point. OBJECT_ATTRIBUTES documents relative names and `OBJ_DONT_REPARSE`, but not the OS version
  that provides the flag.
- **V-L.** An HRO for a name whose entry stays bound for the whole call does not return `STATUS_OBJECT_NAME_NOT_FOUND`.
  This covers long or 8.3 names, matched case-insensitively in a case-insensitive directory.
- **V-E.** A complete enumeration returns every entry whose name binding in that directory is unchanged for the whole
  enumeration. FILE_ID_BOTH_DIR_INFO documents continuation and the sort-order positions NTFS keeps; it documents no
  snapshot.

**Covering premise P'.** This is the premise the approved R15 target and unindexed branches already rely on; A1 neither
strengthens nor widens it. Every change that binds an object to a name inside the watched root while a registration is
live produces, no earlier than the change, at least one of the following, each routed by existing rules:
- **a native record for that name in its directory, possibly with an 8.3 spelling.** The native route does one of:
  - resolves the spelling to its on-disk name and makes that the duty: the target branch, "its resolved name is the
    duty" (ARCH :207; watch.rs:760–774, :1052–1057);
  - for mapped content, resolves the object's mapped path before the raw name (R15:156–158);
  - for an eligible gone name, registers the A1 candidate (4.3);
  - otherwise falls back to full recovery (watch.rs:1053; R15:173).

  Name-only content that could be an alias is full recovery (R15:64–65; ARCH :199–200).
- **a native record for an ancestor directory:** a directory target, which is full recovery and covers a moved
  directory's children without per-child records;
- **a root or ancestor replacement** found by the existing root checks and polling, which is recovery;
- **a loss:** the existing loss rule.

**Invariant W (single writer ordering).**
- No native record is registered, and no WATCH or native-debt row changes, between attempt A's debt load and A's COMMIT
  except by A itself. In current source the watch loop registers (watch.rs:1324–1338) and then calls `run_attempt`
  synchronously (watch.rs:1396) on the same thread, and receives events only at watch.rs:1467.
- Every COMMIT that changes `files` or `native_ids` either loads and resolves all WATCH native debt, or deletes
  `native_map_valid`. A non-watch attempt that cannot meet this is the open L-N2/O-12 item. Until it is settled, such an
  attempt must delete `native_map_valid` whenever native debt exists in its snapshot; otherwise A1 stays disabled.
- Completion removes only work covered by A (WQC:113–114).
- **W is an implementation obligation.** Accepting this record does not establish it. A1 is enabled only once W is
  enforced on every writer path and K0–K2 have passed.

**Setup.** Eligible duty I is observed in attempt A. A loads its debt at d. The observation runs from s (the
`AbsenceObserving` event) to e (the end of O4), and A commits Absent at c, with d < s ≤ e < c. A name n is *≡ I* when n is
an entry of the directory Q (H's object) that equals L, or a C_I leaf, under `path_identity` or under NTFS
case-insensitive matching, 8.3 names included.

**Theorem.**
- **(a) Scope of I's coverage.** The coverage contributed by I's Absent result clears only the duty roles of I that A
  loaded at d and retires only C_I's facts. It removes no row registered after d. A's other work in the same COMMIT, such
  as F's own verified read, follows its own unchanged R15 rules and is not claimed by this theorem.
- **(b) Surviving and new bindings.** Consider a binding of some n ≡ I in Q that exists at e or at any later instant.
  Either A's result was NotAbsent, or a record, ancestor record, root detection or loss for that binding is produced
  after s. By W, it is registered only after c, so it reaches a later attempt: its own duty or full recovery.
- **(c) Bindings that end.** A binding of n ≡ I that exists at some instant of [s, e], ends inside it, and is not
  re-established leaves Q without n from its end onward. Absent agrees with every state after that end. Its removal or
  rename-away record, if any, is ordinary Old/stat work and needs no A1 coverage.
- **(d) Convergence.** When the inputs are quiescent and the later work of (b) completes, I's state equals a full
  rebuild.

**Proof.**
- (a) This follows from W and the completion rule.
- (b) There are two cases.
  - *Case 1: n is bound continuously throughout [s, e].*
    - If n matches an O2 lookup under NTFS case-insensitive matching (8.3 included), V-H and V-L make that HRO return a
      status other than `STATUS_OBJECT_NAME_NOT_FOUND`, so the result is NotAbsent.
    - Otherwise n ≡ I only under `path_identity`. V-E returns n in O3, so the result is NotAbsent.
  - *Case 2: n's binding begins at some t' ≥ s* (a binding that is not continuous over [s, e] but holds at e or later
    must begin at or after s). By P', that change produces a record, ancestor record, root detection or loss after
    t' ≥ s > d. By W, it is registered only after c.

  If Q itself is moved during [s, e], O4's final-path re-check makes the result NotAbsent. An ABA move that O4 cannot
  see produced ancestor records after s, which is Case 2 and full recovery later. Delayed delivery only defers a record.
  A loss after c is recovery later. A's final-cut loss sample only makes a loss before the cut dominate A; it is not a
  fence.
- (c) and (d) follow from (a) and (b). X, the object that left I, is handled at its new name by P' and that name's own
  duty. No fact about any other name is derived from I.

**Lemma R (retirement is local to the proved parent).** A spelling s retired by Absent had its parent proved, by O1b,
to be the same object (V, Q) that O2 and O3 examined, unchanged through O4. Its leaf L_s matched no entry there. The
theorem's argument therefore applies to s itself, in its own parent. A committed spelling whose parent is another
directory object (for example under a case-sensitive ancestor) fails O1b. The whole result is then NotAbsent, and that
spelling's facts are never touched.

E2 with Lemma M ensures that no committed admitted path holds facts witnessed for X. So no committed name can keep stale
X facts that A1 would leave in place. Hard links: a live second admitted link U of X was bound by a record (P') and has
its own target duty. U's read requires live link count 1 (R15:135–136); a greater count recovers.

**Residual risks** (stated, not mitigated):
- V-H, V-L and V-E are calibrated venue assumptions, not documented guarantees. A failure of V-E affects only names
  that are equal under `path_identity` but distinct to NTFS.
- P' has the limits it already has in R15. A missed rebinding that keeps size and mtime unchanged can stay unnoticed by
  size/mtime-prefiltered periodic sweeps until a later event, a metadata change or a full hash; **no time bound is
  claimed**.
- Mapped shapes stay on full recovery and are not optimized. This includes an indexed T rewritten in place and then
  renamed over F.
- Published "I absent" can be stale only within the existing post-cut visibility window.
- An *uncommitted* name in another physical parent that `path_identity` folds onto I is the existing limit of
  `path_identity`, and A1 does not widen it. A1 never claims that name absent and never retires facts it does not
  have. The all-prefix case-sensitive check also keeps A1 out of case-sensitive namespaces.
- `NtOpenFile` is documented for user mode in winternl.h, with ntdll as its library, but it is a native API.

## 6. Implementation requirements

1. **Live context.** The watch loop passes A a private attested context L_A (volume serial, root ID, registration,
   generation) taken from the live registration, never from persisted rows. A boolean `native_session` alone does not
   satisfy E3. The durable schema does not change.
2. **Handle-bound primitives.** One new private helper performs the O1 descent and the O2 HROs. It never builds a
   pathname for a lookup. The existing metadata open, which requests attributes only and is pathname-based, is not
   reused for O1/O2.
3. **Feature flags.** HRO uses `NtOpenFile`, `OBJECT_ATTRIBUTES` and the `FILE_*` open options from windows-sys 0.61.2.
   - In that package, `OBJECT_ATTRIBUTES` is gated on `Win32_Security`. `NtOpenFile` requires `Wdk_Foundation`,
     `Win32_Security` and `Win32_System_IO` inside `Wdk_Storage_FileSystem`.
   - `Win32_Security` is currently supplied transitively, through notify 9.0.0's own windows-sys features, which Cargo
     unifies. A1 does not rely on that: it adds `Win32_Security` explicitly, together with `Wdk_Foundation` and
     `Wdk_Storage_FileSystem`.
   - `OBJ_*`, `UNICODE_STRING` and `IO_STATUS_BLOCK` are under the already enabled `Win32_Foundation` and `Win32_System_IO`.
   - All three are feature-to-feature edges of the pinned package. They enable no optional dependency (review 73's
     static reading). The implementation confirms this with `--locked` builds and an unchanged lockfile hash, and never
     updates the lockfile to get past an unexpected result.
   - R15:50 permits exactly this: "add only those existing-package flags and record them".
   - There is no version, package, registry or `Cargo.lock` resolution change; builds stay `--locked`.
   - The edit is in the workspace `Cargo.toml`, a path whose merge needs the owner's approval (Part II.6).
4. **Scan.** As O3, folding with the existing `path_identity`.
5. **Coverage kind.** A new in-memory coverage kind is reported in the Report and trace. Metadata-only Absent COMMITs
   report `Report.committed` and enter the existing checkpoint/deferred-checkpoint protocol. `watch_stat_pending` is
   never cleared by Absent.
6. **No format change.** There is no schema, cache-format, queue-format, dependency or version change.
7. **Independent items.** Review 66 B2 (logical identity bound before bytes), N1 (retained checked handle), the review-65
   items and the WAL evidence findings (66 B4, 68, 70) are independent and still required.

## 7. Interactions

- **Loss, BUSY and COMMIT:** as in section 3, Effect of Absent. Accepted post-cut events keep the existing FIFO and
  visibility contract.
- **Mapped exclusion:** E2. This covers mapped Content, a FileTarget whose object is committed elsewhere, and an indexed
  T rewritten in place.
- **Hard links:** section 5. Absence never vouches for another link.
- **Directory targets:** unchanged, full recovery. A parent moved or replaced fails O1/O4 or reaches a directory record.
- **Case-only renames:** a fold-equal entry is NotAbsent (O2/O3). Retirement covers all of C_I. A case-only rename of the
  parent passes O1 under `path_identity`.
- **Case-sensitive parent:** NotAbsent (O1).
- **Name-only producer:** it has no tuple and is never eligible. Its existing behaviour is unchanged: alias-capable
  content is full recovery, and an ordinary long name follows ordinary classification, read and absence.
- **Control paths:** `.git` never reaches A1 (E4). HEAD deadlines and counters are unchanged.

## 8. Bounds

- Observations per attempt are bounded by the existing 4,096 WATCH rows.
- Scans are bounded by distinct parents and by B_scan (O6), with constant retained memory.
- The new constant B_scan needs owner approval.
- Cost is measured in stage 6; no speed claim is made.

## 9. Clauses of R15 and ARCH that this record changes

R15 stays frozen. The rows below state how each clause reads with A1. "Unchanged" rows are listed for completeness.

| R15 clause | With A1 |
|---|---|
| :50 windows-sys feature flags | Applied: A1 records `Wdk_Foundation` and `Wdk_Storage_FileSystem` as the existing-package flags its HRO needs (section 6.3). No version or lockfile change. |
| :57–58 parent identity; no open by ID | Unchanged. A parent identity may also anchor O1. It still proves no confinement by itself; O1's handle-bound descent from the checked root does that. Nothing is opened by ID. |
| :138–146 mapped fast path; :156–158 mapped before raw | Unchanged. |
| :160–164 map validity | Unchanged. E2 and Invariant W depend on it. |
| :166–171 unindexed branch | Unchanged for present names. A gone name is not a use of this branch. It is an A1 candidate (4.3) or full recovery. |
| :173 "Mismatch or uncertainty requests full recovery" | Unchanged, except that an A1 Absent result is neither mismatch nor uncertainty. NotAbsent is uncertainty. |
| :178–183 target branch | A FileTarget duty whose name is gone may be covered by A1 Absent instead of a target read. Every other target rule is unchanged. |
| :185–188 old endpoints | Unchanged. |
| :203–204 "only that read plus committed membership reconciliation covers the target obligation" | ...or, for an eligible duty, an A1 Absent result in the same COMMIT. |
| :205 "Old-only stat work cannot cancel content/target debt" | Unchanged. Absent is not stat work. |
| :211–212 coverage kinds | The list adds "an A1 verified absence of an eligible duty's own name". |
| :212–213 "An undiscovered WATCH path does not count as verified just because the attempt was a stat sweep" | Unchanged. Non-discovery only triggers A1 (4.2). |
| :213–214 "clear_work must not delete native content debt that never reached the same-handle guard" | ...unless an A1 Absent result for that duty commits in the same COMMIT. The A1 observation is not the same-handle guard, and it covers only its own duty. |
| :215–217 final-cut loss and post-cut FIFO | Unchanged. |
| :272 affected paths | Adds the confine.rs typed absence observation and the watch-loop live context. |
| :277–300 regressions 1–11 | Regression 4 reads: "Persisted native debt survives BUSY, path disappearance without a committed A1 Absent result, promoted stat scans and partial reads; unverified content never clears by walk completion." Regressions 1–3 and 5–11 are unchanged. |
| new | Regression 12: the A1 acceptance matrix of section 10 on final source, with zero physical content reads at absent names. |

## 10. Acceptance matrix (regression 12)

**Rules.**
- Rows are written and run before the code they cover. Colours below are predictions for a bound run.
- If a guard does not behave as predicted today, its fixture or prediction is corrected first; production never
  changes to fit it.
- **Fixture classes.**
  - *EQ* fixtures use a physical canary that is never modified. They assert equality of the incremental graph with an
    independent full rebuild of the same files, plus zero content reads of the canary (calibrated counter C1).
  - *LH* fixtures are the existing `session`, with the hidden `quiet.toy` rewrite. They assert `canary_quiet` and never
    assert full-build equality.
  - Where both are needed, a row is two cases.
- **Shapes.**
  - *AR (absent at routing):* the name is gone before its record is routed. Section 4.3 registers the candidate after
    the disappearance.
  - *VR (vanished after registration):* the duty is registered while the name exists (the routing trace shows a
    successful positive proof), and the fixture removes or renames it afterwards.
- **Witness.** The *observing attempt* is the attempt that runs I's observation. At the `Registered` trace of the
  segment whose attempt is the observing attempt, a test-only hold before `run_attempt` takes a committed snapshot.
  That snapshot must show I's duty row with uncovered Content/FileTarget bits.
  - For VR, the fixture also performs the removal or rename only after that witness and before releasing the hold.
  - For AR, the disappearance precedes routing by construction, for example deletion before the record is sent.
  - The check that all batches were Absorbed before Registered applies within a segment only.
  - A missed precondition is observer-inconclusive, never a colour.
- **A1-positive assertions** apply only to rows marked A1+:
  - `recovery_route` empty;
  - no leftover `native_debt`;
  - `AbsenceObserved{absent:true}` for I;
  - committed coverage and retirement of C_I in a held post-COMMIT snapshot;
  - the content-read counter at I equal to 0 over the interval from the witness to the end of the observing attempt;
  - for EQ rows, equality and zero canary reads; for LH rows, `canary_quiet`.

  Rows that are not A1+ state their own assertions.
- **Branch assertions for K rows.** K rows with two possible branches assert per branch.
  - *NotAbsent branch:* the full-recovery route is taken. No committed A1 coverage exists: the trace shows
    `absent:false`, and the Report coverage for I is not *verified absence*.
  - *Absent branch with a delayed record:* the S-T provider holds the record until after A's COMMIT. At that record's
    own Registered hold, before its consuming attempt, its debt row or recovery request is present.
  - *Both branches:* after quiescence, equality with a full rebuild where the fixture is EQ.

**Prerequisite calibration (dev-only, pre-registered, no colour).** Any failure stops calibration, keeps A1
unavailable and is reported to the owner. Nothing is repeated for colour.

| ID | Requirement |
|---|---|
| K0 | V-H on the venue, three checks. (i) An HRO relative to H finds an existing long name, its 8.3 name and a case variant, and returns `STATUS_OBJECT_NAME_NOT_FOUND` for a missing name. (ii) After H's directory is renamed to another path on the same volume, an HRO relative to H still resolves in H's object: a distinguishing file is present only there. (iii) With `OBJ_DONT_REPARSE`, a component that is a junction fails with `STATUS_REPARSE_POINT_ENCOUNTERED`, or yields the junction object itself (its own file ID), never the target. Junctions need no privilege; symbolic links are not used. |
| K1 | V-L. A directory of 1,000 entries, with a stable long name that has an 8.3 alias. A churn thread performs 10,000 create, delete and rename operations on other names. During the churn, 1,000 HROs each are made for the long name, the 8.3 name and a case variant. All must succeed. |
| K2 | V-E. 1,200 entries of 40-character names; the actual number of buffers, at least 3, is recorded. A hook after each buffer creates 50, deletes 50 and renames 50 other names, with net zero growth. 200 repetitions. Each run must reach `ERROR_NO_MORE_FILES` within B_scan and return the stable leaf. |
| E0 | Real-adapter record dump for six owned operations: MoveFileExW(REPLACE_EXISTING); SetFileInformationByHandle(FileRenameInfoEx, REPLACE_IF_EXISTS\|POSIX); ReplaceFileW with no backup, with a non-admitted backup and with an admitted backup; create–write–delete.<br>Valid only with: each operation's success return; native capability present; completion, meaning the hook received the terminal record for F (or for T in the delete case); and the original IDs of T and F captured through handles closed before the operation.<br>Each record gives action, attributes, FileId, ParentFileId, name, completion sequence and index within the buffer. These settle OLD/NEW adjacency and whether Removed/RenamedOld carry attributes. The routing trace records which shape (AR or VR) each operation produced.<br>An empty or incomplete capture is inconclusive. P7's per-API expectations are registered from E0 and reviewed before P7 runs. |

**Positives (RED today unless stated).**

| ID | Shape, class | Case |
|---|---|---|
| P1 | AR; EQ and LH; A1+ | Same-directory save, never-committed admitted T: Added(T,X), Modified(T,X), Removed(F,old), RenamedOld(T,X), RenamedNew(F,X), with T renamed before the records are sent. F has the new symbol, verified(F)=1, no T line. |
| P2 | VR; EQ; A1+ | Segment 1 (Added(T,X), Modified(T,X)) is registered and witnessed. Under the hold, T is renamed over F. Segment 2 carries the Old/New records. |
| P3 | AR; EQ; A1+ | P1 with OLD and NEW in different segments, and with NEW delivered before OLD: same outcome. |
| P3b | VR control; EQ; **not A1+** | T's duty is covered by a verified read in segment 1, while T exists: exactly one content read at T in segment 1's interval. T is then renamed over F, and segment 2 carries the records. Segment 2 asserts: no `AbsenceObserving` or `AbsenceObserved` for T; zero content reads at T in its interval; F verified once; `recovery_route` empty. Its prediction is registered after F5a. |
| P4 | AR and VR; EQ; A1+ | Create–write–delete T: Added, Modified, Removed. |
| P5 | AR; EQ; A1+ | A committed T is deleted, re-created as a new unmapped object, then renamed over F. T's old spelling and identity are retired. |
| P6 | AR; EQ; A1+ | P1 through stat transfer, so sweep_with runs. The trace shows the observation at the index.rs:973–979 guard. **Promoted variant (revised by the owner on 2026-12-11, review 88 owner question 2):** an explicitly Content-only AR promotion case. The `.gitignore` event plus Modified(T,X) are sent, and the four Stat-bearing P1 records (Added(T,X), Removed(F,old), RenamedOld(T,X), RenamedNew(F,X)) are not delivered in this positive case. It requires a named start, a real SweepPromoted, T's NotDiscovered observation with its own-duty and S_A prerequisites, Absent, committed coverage and retirement, no recovery, zero canary and name reads, and final EQ. It requires F's new facts, one ordinary confined read of F and its committed X witness. It does not require a native-duty verified(F)=1 read, because it supplies no F duty. All original P1 and P6-stat assertions are unchanged, including their target verification. A separate delayed-four control, if added, requires the late Added(T,X) mapped-ID refusal and recovery under unchanged E2, with final EQ and no second A1 coverage for that duty. Limit: this positive does not prove the original complete five-record P1 save through promotion. No product change bypasses Stat or E2. |
| P7 | AR or VR as E0 records; EQ; A1+ | Real adapter: each E0 API whose dump shows the eligible shape. Witness per the recorded shape, otherwise observer-inconclusive. Shapes that are not eligible are registered as recovery controls. |
| P8 | VR; EQ; A1+ | BUSY before COMMIT: the duty stays uncovered, a later attempt observes again and covers. Checked through structural, minimum and freshness readers in one snapshot. |
| P9 | AR; EQ; A1+ | One surviving hard link: Added(U,X) makes U a second admitted link of X; T is removed before routing, so U's live link count is 1. U is verified-read, T is Absent, no recovery. |
| P10 | AR; EQ; A1+ | An ignored name I with a native Content record for an unmapped X (map valid), where I is gone at routing: the 4.3 candidate, then Absent. In the interim (no A1) the same input is recovery (review 68 B1). |
| V1 | AR; LH, exact original operations; A1+ | The `vanished` case of `revision15_unindexed_branch_negatives_recover` (index/identity_guard.rs:155–185): create D, capture its tuple, delete D, then send the record. The witness is taken after the candidate's registration. The expectation changes from recovery to Absent: no recovery, no D line, `canary_quiet`, zero reads at D. This is the named approved-expectation change. `hard-link` and `kind-mismatch` are unchanged, and the case IDs are kept. |
| V1-EQ | AR; EQ; A1+ | V1's operations with an unmodified canary. It supplies V1's full-build equality oracle. |

**Concurrency, covering and confinement (failure-first; branch assertions per the Rules).**

| ID | Case |
|---|---|
| K3 | A hook between scan buffers renames the leaf only in case, between L and an equivalent spelling. NotAbsent branch, or Absent branch with the RenamedNew record held. |
| K4 | A hook between O2 and O3, or between buffers, re-creates T as a new object Z. NotAbsent branch, or Absent branch with Added(T,Z) held. |
| K5 | Expected Absent. The S-T provider holds RenamedNew(F,X), or a directory record, until after A's COMMIT. It is witnessed at its own Registered hold and handled in the next attempt. |
| K6 | A hook between O3 and O4 moves Q.<br>*Away:* expected NotAbsent and recovery. Zero content reads within this observation's interval (AbsenceObserving to AbsenceObserved). Reads by the later full recovery are outside that interval and are not counted.<br>*ABA (away and back):* if Absent, the held directory records are delivered after c, and their Registered hold shows a full-recovery request; equality after quiescence. If NotAbsent, as Away. |
| K7 | Static: a multi-buffer parent (at least 3 buffers) with no mutation. Absent; the trace shows terminal `ERROR_NO_MORE_FILES` and the entry count. Its twin above B_scan gives NotAbsent and recovery, with no committed A1 coverage. No later-record witness. |
| K8 | Prefix substitution in the gap between O1 and O2, on owned fixture paths. A test-only hook records every HRO's RootDirectory file ID, its component and its NTSTATUS.<br>(i) An ancestor of Q is renamed away and a new directory with the same name is created at its place. That substitute holds a file named L, so the pathname root/prel/L exists. The O2 HRO relative to H must return `STATUS_OBJECT_NAME_NOT_FOUND`: this is the evidence that the lookup did not traverse the substituted prefix. The final result is NotAbsent through O4.<br>(ii) Same, but the ancestor is replaced by a junction to an owned directory outside the watched root that holds L: same evidence.<br>(iii) The junction is in place before O1: the descent fails at that component (`STATUS_REPARSE_POINT_ENCOUNTERED`, or the junction's own ID), and the hook shows that the outside directory's ID is never opened.<br>Zero content reads in all three. |

**Negatives (recovery predicted today and after, unless stated).**

| ID | Case |
|---|---|
| N1 | Raw 8.3 spelling, and literal 8.3-shaped long name (E4). |
| N2 | Parent renamed away and re-created under the same name before the attempt: parent ID ≠ Q. |
| N3 | Parent denies FILE_LIST_DIRECTORY. |
| N5 | Parser and status injection: ERROR_MORE_DATA; a FALSE return other than ERROR_NO_MORE_FILES; nonterminal `NextEntryOffset` that is unaligned, zero-progress, shorter than its record, or out of bounds; a header that does not fit; an odd or out-of-record name length; `ShortNameLength` of −2, 25 or 3; ill-formed UTF-16. Plus a positive control: a valid `NextEntryOffset == 0` terminal is accepted. |
| N6 | Placeholder or reparse entry named L; case-sensitive parent. |
| N7 | Parent delete-pending. |
| N8 | Mapped Content vanished: R4 `revision15_path_disappearance_keeps_content_debt`, unchanged. Indexed T rewritten in place, then renamed over F. |
| N9 | FileTarget whose object is committed elsewhere: A→B then B→C, with B's duty vanished. |
| N10 | **FileTarget role.** A vanished FileTarget at name I whose simulated tuple ID is carried by an unrelated committed row: the target's own name I stays its duty. E2 fails on the row, so the duty is ineligible and full recovery follows. No facts are copied from or to the row's path. Discriminator: the role is FileTarget. A Content record with the same tuple would take the unchanged mapped branch, as in N23a, and is not this row. |
| N11 | X has links T, U and W, with U and W admitted and recorded. T is removed before routing. U's read sees live link count 2 and recovers. |
| N12 | A directory-typed duty, or a DirTarget, whose name vanished. |
| N13 | Loss sampled at the final cut after `AbsenceObserved{absent:true}`: full recovery. The held snapshot shows no committed A1 coverage. |
| N14 | Tuple from a replaced root or older generation; persisted tuple after restart (startup collapse). |
| N15 | T present with another object Z: the existing ID mismatch. |
| N16 | `.git` input never reaches A1; failed-HEAD deadline and counters unchanged. |
| N17 | Name-only producer, alias-capable (8.3-shaped) vanished Content: recovery. N17b, name-only ordinary long name vanished: existing ordinary absence, no recovery. N17b is an unchanged-behaviour control, not A1. |
| N18 | `native_map_valid` absent or not `"true"`, with zero rows for X: recovery (E2). |
| N19 | FileTarget duty under an invalid map: recovery. |
| N20 | Mapping invalidated between registration and attempt, for example by a failed read that deletes the identity row and validity: recovery. |
| N21 | B_scan exceeded: recovery (also in K7). |
| N22 | A non-watch commit between registration and attempt (Invariant W): validity deleted, hence ineligible and recovery. |
| N23a | **Unchanged-behaviour control, not A1. Predicted: no recovery.** A native Content record at a missing ignored name I, for X mapped at a sole healthy admitted U under the same parent, with one live link. The mapped branch makes U the duty (R15:156–158, watch.rs:1060–1069). U is verified-read; there is no `AbsenceObserving` for I and no recovery. The expected behaviour is registered against current source before any A1 code. |
| N23b | **Recovery control.** A vanished FileTarget at ignored or admitted name I (Added or RenamedNew) for X committed elsewhere (a row exists at U). The target's own name I is its duty, and E2 fails on the row: full recovery. A mapped-Content recovery case needs a missing, mismatched or refused mapped candidate; that is N8 and is not repeated here. |
| N24 | A component or leaf that breaks the name rule (for example, contains `:`): NotAbsent. |
| N25 | **Distinct fold-equivalent parents.** Owned fixture: a case-sensitive ancestor A holds two distinct directories, Q1 and Q2, whose names differ only in case. Both are case-insensitive. Q2 holds a stable admitted file at `leaf-longname.toy` with committed facts and a valid row for Y. Q1 has no such leaf. A duty for an unmapped X uses Q1's parent ID and the fold-equivalent identity I.<br>Expected: NotAbsent and full recovery, because of the all-prefix case-sensitive check and, independently, O1b for Q2's spelling. Q2's facts stay unchanged. N25b runs the same without A's flag set, where the namespace prevents the collision, plus a direct O1b unit guard whose committed parent spelling resolves to another directory ID: NotAbsent.<br>Prerequisite: setting a per-directory case-sensitive flag on an owned fixture directory, never a host setting. If the test's ordinary token cannot set it, the row is recorded as "prerequisite unavailable" and reported to the owner. It stays open and is never marked passed. |

**Evidence and bounds.**

| ID | Requirement |
|---|---|
| C1 | The physical read counter counts attempted content reads before their outcome. Directory opens, HROs and enumeration are not content reads. It is calibrated before any zero claim, and each zero claim names its interval. |
| W1 | Metadata-only Absent COMMITs are included in the item-10 physical WAL workload, separately from the original 2,000-version/four-reader assertion, with unchanged trigger and ceiling. W1 does not close reviews 66 B4, 68 or 70. |

All original timing, cut, canary, health, capacity, A1/A2 and WAL gates are unchanged. The final-source workspace run is
fresh.
