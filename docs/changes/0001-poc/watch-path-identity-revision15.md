# Windows watcher identity and reconciliation — proposed revision 15

Status: proposed replacement; not owner-approved; independent review pending. Production implementation remains
on hold. This replaces the held candidate d2126c0 and its recorded three findings; those inputs and both failed
production corrections remain in Git and retained evidence. The owner's "추천대로 진행하겠다." selects the
recommended file-ID feasibility/design direction only, as recorded in status.md. It approves no backend, schema,
dependency or PR merge. Revisions 13 and 14 remain binding until this exact amendment is approved and applied.

## Evidence and scope

The locked versions are notify 9.0.0, notify-types 2.3.1 and windows-sys 0.61.2. Static inspection shows that
Notify's extended-information option defaults off, its decoder discards FileId/ParentFileId, tracker is an
operation cookie and user_data is a registration tag. No public adapter can recover the lost per-event IDs.
Do not overload either attribute with a different meaning or silently edit the package cache.

A development-only ordinary-token native probe is separate from production source. Its first native run failed
with error 87 at the relative-root rename call; only the same-stat modify completed. Exact failed inputs and raw
bytes remain retained. The independently reviewed replacement call uses NULL RootDirectory and an absolute
owned destination, with all identity assertions and no-replacement semantics retained. The resulting capability
evidence is recorded in status.md. It establishes only the tested local NTFS record/handle correspondence and
A/B distinction while the reference handles remain alive, not historical ID reuse safety or a production gate.

Primary references:
- https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesexw
- https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-file_notify_extended_information
- https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info
- https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/d4bc551b-7aaf-4b4f-ba0e-3a75e7c528f0
- https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfiletime

## Exact amendments to apply together after approval

1. intent.md and spec.md: preserve native event provenance through path admission, actual byte reading and
   transactional completion. A present-day name or equal ID alone is not historical identity. Ordinary verified
   file removal/rename must retain its applicable stat/target path without silently forcing every file's bytes.
   Unknown content identity retains conservative recovery and all existing correctness and performance gates.
2. plan.md: implement the backend, provenance/debt, reader and compatibility interfaces and proof tasks below
   only after exact approval and independent applied-record review. Preserve all earlier failures and failed
   design assumptions. Run final-source administrator/confinement, fixed development A1, A2/mutation and required
   current-head Windows CI after independent final source review.
3. architecture.md section 14 and watch-queue-contract.md: adopt the role/provenance, publication, namespace,
   resource and format clauses below. No other owning-record clauses change. This is the complete proposed
   boundary; it is not permission to relax any acceptance threshold or to begin an unreviewed dependency fork.

## Transport and supported evidence

Use a private Windows native adapter over the already pinned windows-sys APIs. Reuse Watches' checked root and
ancestor registration, root-replacement detection and package polling policy. Preserve its watch/unwatch
integration; introduce no second competing producer for the same root. Keep Notify for its existing types and
other platforms. No new package, version, registry source, upstream publication or global configuration is part
of this proposal. If direct API modules need explicit workspace windows-sys feature flags, add only those
existing-package flags and record them; no version or lockfile resolution change is authorized.

The adapter must dynamically resolve the extended API, verify local NTFS and bind every record to the checked
registration's full volume serial, root identity and generation. Record file ID, parent ID and endpoint role
before path conversion or discarding. Preserve unsigned 64-bit bit patterns in fixed 8-byte encodings. NTFS's
documented zero-extended 128-bit representation may be checked on that verified filesystem; never generically
truncate FILE_ID_INFO or equate a 32-bit and 64-bit volume serial. Parent identity is evidence of the reported
parent, not a root-confinement proof. Never open a path by ID or follow a reparse point to find an old object.

Missing API, non-NTFS, invalid record, unsupported capability, zero-byte completion and ERROR_NOTIFY_ENUM_DIR
must be explicit outcomes. When the existing name-only watcher can still register, retain that live producer
and its event deadlines; lack of identity alone does not mean root-watch unavailability or permission to switch
to ten-second polling. Use the existing polling/coverage fallback only when ordinary registration is unavailable
under its existing rules. Never run both producers for the same registration. Unidentified name-only content that
could be an alias uses conservative full recovery; do not claim native guarantees or native timings there.
Public EventSender::send retains its signature but supplies no native attestation. A synthetic caller, cookie or
user_data cannot opt into trusted identity. Record the tested capability venue in development evidence.

Native IO completion, cancellation and buffer lifetime must be proved before replacing the Windows producer.
Keep each OVERLAPPED, event, buffer and directory handle alive until completion is established. Stop must cancel
and drain all owned reads, join owned threads and release registrations; never return successful teardown while
retaining pending native resources. A failed drain is a typed backend failure, preserves pending health and
prevents silent in-process restart that would accumulate handles. No detached worker or long-lived service is
introduced. Reprove root replacement, retiring watch failures, ancestor polling, loss and stop behavior.

## Roles and namespace order

A compact batch preserves each endpoint's role. Remove(File), Remove(Folder) and Remove(Any) are old endpoints.
One-path From is old; exact two-path Both marks only index 0 old and index 1 target. Native FileAttributes and
the checked current handle distinguish file and directory targets. Malformed pairs, Any and unspecified
content/name events supply no removal proof. Preserve all endpoints in an atomic bounded batch.

Only independently proven lexical irrelevant namespaces may be dropped before provenance handling. A current
canonical name, ignore rule or extension cannot hide a reported content event whose stored identity belongs to
another admitted path. Resolve and verify that evidence before ordinary ignore/package classification.
The raw name need not contain a tilde; an alias may later become a literal short-shaped filename.

Control paths have explicit priority:
- A genuinely absent root .git/HEAD produces the existing HEAD signal and retry obligation. Ordinary unrelated
  stat work cannot advance that retry. When present, its actual canonical leaf must be HEAD before reading it
  as control data. A manual HEAD alias for another entry is not HEAD.
- For an old HEAD endpoint using an alias for its parent, resolve and validate only the still-present parent
  prefix before querying the absent leaf: it must be the exact logical root .git directory and, for native
  input, its checked volume/directory ID must match the record's parent evidence. Check HEAD absence with the
  typed confined control observation; failure of full-path lookup is not proof. This confirmed control
  observation selects the distinct HEAD path before generic old-name stat handling. A parent proved to be a
  different directory is ordinary old work. An unavailable or ambiguous plausible control parent escalates to
  full recovery with a deferred control check, not to stat-only completion. Such uncertain traffic, including
  a newly entered full-recovery state, cannot advance an already failed HEAD retry deadline. Never probe HEAD
  merely because an unrelated old path is short-shaped. Test actual aliased-parent HEAD deletion, an alias for
  a different entry, an unresolvable parent and unrelated old traffic with a failed-HEAD counter.
- The parent proof above is not available from names alone. For a name-only old control candidate with an
  alias-capable parent spelling, a successful present-day parent lookup proves neither prior control identity
  nor prior irrelevance. Route it through ambiguous-control full recovery/deferred checking even when its
  current alias now points to an ordinary directory. Never use that lookup to emit an immediate HEAD retry or
  to dismiss a genuine old control event. This covers both .git-alias-to-other and other-alias-to-.git rebinding,
  with an already failed HEAD deadline kept intact. A literal, non-aliasable control-parent spelling may keep
  the existing lexical control path and strict typed observation; native evidence must independently validate
  scope and parent identity before taking its stronger branch. Apply the same rule to other control-parent
  chains, and test both rebindings with genuine and unrelated old endpoints.
- Apply exact canonical identity to every control-path component, not just the last leaf: .git/info/exclude
  cannot read .git/other/exclude through an info alias. Cover .gitignore and its parents, nested repository
  markers, and all discover.rs Rules/exclude/control-read callers, not just watch.rs. Windows case-only spelling
  remains equivalent under path_identity; an alias to a different logical component is refused before bytes.
  Add the
  existing short_name refusal spelling to the confined control-read outcome if a distinct refusal is needed.
- Reparse points, placeholders and inaccessible ancestors/leaves are not absence or safe readability. Verify
  attributes and confinement before byte reads. Existing O-5 refusal/admission semantics still apply.
- Cache/churn shortcuts require a proof independent of a potentially rebound current name. Preserve actual
  package/ambient and ignore-input refreshes after old names.

Preserve ordinary directory Modify separately from directory Create/To and file content. After control and
package priorities, a native record explicitly describing a directory modification may keep the existing
no-child-byte-read behavior only when a metadata-only, safely confined handle verifies the expected directory
ID, parent, volume and type. It needs no files-table row. Unknown role/type, rebound or refused directory
evidence cannot borrow this proof and uses conservative handling. Name-only input cannot manufacture native
directory evidence. An ordinary verified directory metadata test must leave a same-stat canary unchanged;
directory target/replacement and conflicting-type controls must still recover or hash the affected content.

## Committed identity map and the actual read

Introduce a private native_ids table in the new cache format: one row per files.path, with path as a foreign
key cascading on removal, full volume serial and NTFS file ID as fixed blobs, and an index on (volume, file_id).
It is provenance of the last committed logical path, not a historical global object identifier. Query at most
two matching paths to detect ambiguity without collecting a graph-sized list. Live link count greater than one
is conservatively ambiguous until the existing hard-link rules cover every affected name.

A mapped content fast path requires all of:
- trusted current registration scope/generation and a valid native content record;
- a safely confined current canonical candidate;
- metadata-first access to the actual handle: check root scope, final canonical path, attributes, type, volume,
  expected file ID, live link count and native parent evidence before admitting any content read; then apply
  the admission/ignore rules to that actual logical path. Only an admitted target's bytes may be read. After the
  read, recheck witness and canonical/root constraints on that same handle, never a reopened pathname;
- the committed identity index maps that ID to exactly the same canonical logical path, and that path has
  usable committed provenance. Missing, multiple, null, differently mapped or unverifiable identity is not proof.

Path comparisons and unique logical-path checks use existing path_identity and one-to-one Windows fold_case,
never SQL ASCII lower() or raw string equality. Preserve actual on-disk spelling in facts and inventory and
atomically retire the old spelling on a case-only rename. Query cardinality alone is not a memory bound: borrow
the SQL path value, inspect its actual encoded length and reserve the returned-name copy, folds, root/probe
buffers and concurrent copies before allocation. A committed long name can exceed the short event's length.
Keep at most two candidate identities, with the same read snapshot for uniqueness and path retrieval; budget
failure follows the existing whole-batch pressure/full-recovery rule without collecting an unbounded row.

Resolve a sole mapped canonical path before consulting a potentially rebound raw name. If that path's actual
handle validates against the event, it is the candidate; a current alias pointing to an ignored B cannot hide
mapped A. Any use of raw/canonical classification must follow this check, never precede it.

Maintain a private committed native_map_valid bit. It is true only after a covering native full read witnesses
every healthy admitted files row. Any fact replacement without a valid same-handle witness or any inconsistent
inventory invalidates it in the same transaction. A stat prefilter cannot restore it. In an attested native
session, invalid provenance requests full recovery before relying on an absent mapping or dropping a content
event. Name-only/unsupported modes never claim that the bit attests their inputs.

When that complete map has no row for the event ID, a current same-handle match with one live link can take
ordinary admission/package classification and named read plus stat membership as an unindexed current target.
It cannot hide a healthy admitted source, whose committed ID would have been present. An actual current ID
mismatch, unknown capability, incomplete map, hard link or unavailable parent cannot use this branch. Prove it
with unindexed/ignored artifact traffic and alias reassignment controls; preserve conservative recovery until
the conditions are established. An ignored-file optimization must never fabricate a successful graph read.

Mismatch or uncertainty requests full recovery before any new ready publication. Equal ID reused at the same
logical path does not claim it is the old object: verified current bytes replace the facts of that same path.
Reused ID at a different path conflicts with the committed path and fails the guard. Preserve this distinction
in the reuse and replacement tests; no guarantee may depend on mutable creation time or statistical rarity.

A verified native FILE Create/To endpoint has a separate branch: reread its current target through the verified
handle and cover membership in stat reconciliation, even if its ID maps to an old path. This permits an ordinary
file rename without full hashing of unrelated files. The target branch must also cover same-name replacement,
the old name's current occupant, hard links and role order; it cannot bypass an independently unknown content
event. Directory Create/To initially requires conservative full reconciliation because a same-stat child may
have been replaced without a child event. Do not pretend a files-only ID map proves directory descendants.

Old endpoints require stat/package membership reconciliation without claiming an old alias target. If a new
current occupant can safely be observed, include its canonical reread as current observation, not as the old
object. Remove stale membership using the covering walk. Do not register an unverified old alias as a confirmed
canonical WATCH path. Separate content/target uncertainty still dominates with full recovery.

Store only identities captured with bytes that support committed facts. replace_file without such a witness
invalidates any previous row and map validity; remove_file deletes it. Commit witnessed identity with facts, including an
identity-only metadata COMMIT when hash and graph version do not change. Never refresh provenance from a stat
prefilter alone, leave rollback-mutated cache state active, or restore an old identity after a failed parse/read.
Physical provenance is excluded from canonical semantic dumps because independent copies have different IDs;
add explicit inventory-consistency checks rather than weakening graph-equality assertions.

## Queue debt, publication and readers

Persist the expected native tuple/role with WATCH debt in the same registration transaction. A path-only row
cannot stand in for verified content coverage. Fixed metadata may be private queue columns or a keyed private
table; keep one current expected tuple per identity plus a covered-role bitset. The same registration/generation,
volume, file ID, parent ID and verified file type are compatible evidence: Content plus File Create/To merges
roles rather than causing full recovery. One verified byte read covers their content obligation; only that read
plus committed membership reconciliation covers the target obligation. Preserve uncovered roles through BUSY,
registration, independent quick commits and the final cut. Old-only stat work cannot cancel content/target debt.
Different ID/parent/scope/type, independently unknown content or unverifiable expectations collapse WATCH debt
into full recovery, preserving OTHER work and failures. No last-event-wins replacement of an unverified target.
Test compatible coalesced and separated Create/To+Modify, including BUSY and the unchanged canary, alongside
contradictory ID/parent controls. General queue replacement/removal must preserve or subsume these obligations.

Attempt completion carries explicit coverage: actual verified content reads, verified target reads plus
membership work, old-only stat work, or a successful full recovery. An undiscovered WATCH path does not count as
verified just because the attempt was a stat sweep. clear_work must not delete native content debt that never
reached the same-handle guard. A covering full hash can subsume historical expected tuples only under its
unchanged known-admission, failed-input, parse and HEAD completion rules. Sample producer loss at the final cut
as before; stat completion cannot clear full recovery. Accepted post-cut FIFO events retain the existing
snapshot/debounce visibility contract and must be handled by the next attempt.

Add an independent private unversioned watch_stat_pending marker in meta. It is not the admission discovery
reason or full-recovery reason. Transfer stat health and named WATCH/native debt before any new graph
publication, even for an empty named batch. BUSY preserves local obligation and holds publication until that
transfer commits; older reader snapshots remain possible under the existing pre-persistence visibility window.
After persistence, unrelated verified quick edits may commit while stat health stays pending.

A designated stat_reconcile attempt must complete known discovery and fresh hidden/ambient/package readings.
Any transient discovery/package ScanIoError retains stat health. Independent ordinary file parse/read failures
remain in the existing O-5 per-path state; they need not repeat already proved membership, but they must not be
represented as full require_ready. Clear only the covered stat reason in the same graph/metadata COMMIT,
including no-version completion. Pre-COMMIT BUSY/error keeps it; a post-COMMIT maintenance error does not
resurrect cleared work. Report a committed outcome/coverage explicitly, not by guessing from an empty error.
Native identity/debt/health writes can grow WAL without increasing graph_version. Carry a metadata-write outcome
to the existing checkpoint/deferred-checkpoint protocol and use the current committed version when no new
version exists. Cover identity-only and other native metadata-only commit sequences; do not silently exclude
them because Report.version is None. Preserve the 64 MiB checkpoint trigger and committed maintenance errors.

Retry unfinished stat work on the existing independent periodic deadline. It does not cause all-tree hashing
or an early failed-HEAD probe. Genuine new HEAD/control work remains distinct. Reuse ordinary sweep/package
debounce for ambiguous old work: this can use the existing 300 ms rather than a small direct batch's 50 ms.
The 1,000 ms maximum delay, eight-path threshold, 10 s sweep and 100 ms stop polling values do not change.
State this classification and metadata-traversal cost; no formal speed improvement is asserted.

Completion, Report, current_health/current structural reads and read_fresh must read effective admission OR
stat OR full health in the same SQLite snapshot as their facts/version. Effective health means building,
current input_pending and freshness reached=false. Raw read_min keeps its existing admission-only semantics;
its final snapshot gates reached on stat OR full, with epoch/version unchanged. read_current_min also applies
current_health, so structural admission still cannot bypass its guard. No hidden change to raw admission-only
minimum reads is permitted. Named queue count remains exact and zero does not erase unknown-scope stat work. Generic
historical snapshots keep their existing meaning. Evaluation require_ready and every status/graph consumer
must use the shared health assessment without loading the entire queue.

## Bounds and compatibility

Keep 256 retained batches, 16 paths/16 KiB of encoded path payload per batch, combined consumer 4,096 entries/
4 MiB and durable WATCH 4,096 path rows/4 MiB unchanged. Fixed native metadata is separately bounded to at most
64 bytes per endpoint and 64 bytes per retained batch: at the ingress limits this is at most 272 KiB, not an
unbounded side channel. Charge native tuples, normalization, folds and concurrent copies against consumer
ownership before allocation. Preserve the original path-only exact-bound controls and add identity-bearing
bounds; headers do not authorize larger path payloads or extra retained batches. Durable native metadata has
one fixed tuple per watch-tagged row and is removed with that origin. No whole-graph watcher-owned cache is added.
The native_ids SQL index is graph-proportional persisted provenance, with its real storage/WAL cost measured.

Select compatibility component schema=4 and a separate cache directory/format label. Preserve schema-2 and
schema-3 stores and reject explicit old directories before SQLite/init/reset. No migration, old-data deletion or
same-directory fallback. The five-artifact revision-14 admission/preservation and current-corruption recovery
rules now apply to matching schema-4 data; retain old failures and add pre-SQLite refusal for both old formats.
This isolation is mandatory because an older reader cannot interpret the new stat marker and identity debt.
No settings identity change or other O-8/O-10 work is included.

## Implementation and unchanged proof gates

Affected production paths: watch.rs, watch/ingress.rs, the existing budget helper and a private Windows adapter;
confine.rs for same-handle provenance/control-name reads; index.rs for identity deltas and covering outcomes;
store.rs and private store modules for schema/admission, bounded identity/debt and same-snapshot health;
fresh.rs and existing evaluation/status consumers. Existing package features may need direct declaration as
above; dependency versions and resolution remain fixed. Update architecture and the five owning records together.

Before code, independently review the exact approved applied records. Then retain failure-first regressions:
1. Live A's SHORT.TOY is reassigned to B, including ignored B and literal SHORT.TOY, before consumption. Reported
   same-stat A must be recovered; present-day ignore or current spelling cannot drop it.
2. Model ID reuse at a different path, at the same path, hard links, missing/null/rollback inventory, same hash
   with changed identity, and replaced source at the old name. Native tests cover observable A/B separation;
   do not present a simulated historical reuse as a native collision.
3. Verified file Remove/From/Both/To, Unicode/case-only rename and same-name replacement preserve the unrelated
   same-stat canary and HEAD deadline; retire old spelling and identity atomically. Native directory To covers
   same-stat descendants. Unknown roles/content use safe recovery.
4. Persisted native debt survives BUSY, path disappearance, promoted stat scans and partial reads; unverified
   content never clears by walk completion. Verify all origin transitions, set_queue and quota collapse.
5. Stat transfer BUSY, unrelated commit, partial package scan, no-version covering COMMIT, post-COMMIT error,
   new final-cut loss and restart are checked through structural, minimum and freshness readers in one snapshot.
6. Missing genuine HEAD, HEAD alias for another file, excluded churn, ignore/package inputs and refused/IO/
   placeholder paths preserve explicit precedence and never read a refused control target.
7. Native malformed buffers, overflow, capability failure, watch-root replacement, ancestor polling, cancellation
   and teardown retain the existing proof and bound checks. No success with unfinished owned IO/thread/handle.
8. Schema-2/3 byte-preserving refusal and schema-4 init/reset/corruption with held readers retain admission proof.
9. Admission-only pending keeps the old raw minimum-version result while current structural/freshness reads
   retain their admission guard; stat-only and full pending both make raw minimum reached=false.
10. The existing physical WAL observer must cover enough metadata-only identity/debt/health commits to exercise
    the unchanged checkpoint threshold, reader-deferred checkpoint and post-COMMIT maintenance path without
    graph-version increments. Keep this additional workload separate from the original 2,000-version/four-reader
    assertion; do not lower its trigger/ceiling or substitute it for the original workload.
11. Disable/unavailable extended capability while a plain watcher registration succeeds: the live event producer
    remains installed, ordinary events arrive without waiting for periodic polling, and the declared conservative
    identity policy applies. Separately test true watch-registration failure and the existing polling fallback.

Existing Windows timing, commit-cut, recovery, origin/quota and failed-HEAD fixtures, not only alias/canary cases,
need explicit producer provenance. Search every event_channel/EventSender/send site across all workspace source
and tests, not a closed filename list. This includes tests/failure.rs, tests/watch.rs, tests/watch_queue.rs,
src/watch.rs test modules and direct queue/attempt fixtures in src/index.rs. Explicitly preserve
o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline: the 1,500 ms injected BUSY, 1,200 ms sweep, deliberately
unreported waiting.toy creation and 550 ms catch-up assertion remain unchanged. The a.toy event must take the
verified ordinary producer route; do not replace the fixture with a live watcher that reports its deliberately
omitted event. Also cover failure.rs unrelated Any traffic during a periodic HEAD retry and its exact counters.
Where an assertion concerns ordinary verified native work (including a.toy, item.toy and healthy.toy), use a private
test-only provider with actual fixture-handle identities and explicitly modelled event-time roles. Keep complete
rename batches, every original timing/cut/canary/health assertion, mutation and independent-full comparison.
Put producer-sensitive fixtures in a crate-private test module if necessary: Rust integration targets do not
compile the library with cfg(test). Do not add a public provenance bypass, conditional-away Windows cases or
ignored tests. Preserve stable case IDs/coverage when a fixture moves test targets. Separate real native
integration and conservative name-only BUSY/deadline cases must retain the existing no-postponement contracts.
No production/public switch may bless name-only input as native. Test-only provider records must be labelled
simulated, and a separate real native integration must prove the production transport and guard path.
Preserve original RED source/inputs; a changed producer input is permitted by this exact amendment only when
its trace establishes the required provenance, not by changing expected results to tolerate full hashing.
Non-Windows existing producer semantics remain unchanged. Keep a separate name-only conservative-fallback
regression. Any changed fixture input must be named and reviewed under this exact amendment. Formal precision,
latency, A1/A2, seed budgets, corpus pins, physical-WAL workload/readers/versions, strict 256 MiB limit, Windows CI
venue and all original capacity assertions remain unchanged. A slower or larger implementation revises its
design, not those gates. Frozen final-source administrator and fixed development/current-head gates remain due.

No source implementation, backend installation, upstream action, host setting change or PR merge follows from
this draft alone. Owner approval must name the exact reviewed proposal, followed by independent applied-record
review. PR #32 still needs its separate then-current-head merge approval.
