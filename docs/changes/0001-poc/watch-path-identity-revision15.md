# Windows watcher path identity — proposed revision 15

Status: **proposed; not approved; implementation on hold**. This proposal follows the two failed correction
attempts at `04729a8191476928188078c13d2fd0d21e2d6e15` and
`9e7bb23d6f4a9fb1640bcce31b2b234ddb6045e3`. It does not authorize merging PR #32. Existing revisions 13 and 14
remain binding until the owner approves this exact proposal and the applied owning records pass independent review.

## Problem and scope

An event's short spelling can differ from the long spelling stored in the graph. A promoted stat sweep then fails
to find its WATCH obligation and can skip same-size/same-mtime content. Native regressions reproduced that problem
with generated tilde aliases and an NTFS `SHORT.TOY` alias without a tilde. The first correction missed the latter;
the second resolves it but treats ordinary missing `src/foo.rs` as unidentified alias loss and requests full hashing.
The remaining ordinary-deletion finding is established by static call tracing, not a new native execution.

The new boundary preserves event roles and separates removed membership from unidentified content. It reuses
confined path queries, bounded ingress, ordinary stat/package reconciliation and the existing loss protocol.
There is no new dependency, settings loader, schema, persistent file-ID map or host configuration change.

Neither a committed `files.path` nor the current result of `disk_rel` proves which long file emitted an old
notification: short names may be reused. Do not introduce a database-name lookup as an identity proof or copy the
whole graph into watcher-owned memory. A queue row is also not an identity witness.

Microsoft documents that 8.3 names need not contain a tilde, that short names can be assigned explicitly, and that
directory notifications do not guarantee which name form is returned:

- [File naming rules](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)
- [SetFileShortNameW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setfileshortnamew)
- [FILE_NOTIFY_INFORMATION](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-file_notify_information)

The pinned local sources are `notify` 9.0.0 and `notify-types` 2.3.1. Their Windows backend emits `Remove(Any)`
when the removed entry's type is unknown and emits rename `From`/`To` separately. `RenameMode::Both` documents
the order `(from, to)`. The existing ingress discards these distinctions, retaining only `modified`.

## Proposed clauses for the owning records

Apply the following amendments together only after exact-proposal owner approval. No other clauses change.

1. **intent.md and spec.md:** Windows event handling must preserve the distinction between an explicitly removed
   or renamed-away entry and content or target observations. Missing old names can require stat reconciliation
   without implying lost content events. Alias uncertainty must neither publish stale content as reconciled nor
   silently turn ordinary removal traffic into a forced all-tree hash.
2. **plan.md:** implement the role, resolution, scheduling and proof boundary below after independent review of the
   applied records. Keep the two correction attempts and all failures. No third patch against their assumptions
   proceeds before that review. Run the unchanged final-source administrator suite/confinement, fixed development
   A1, A2/mutation and current-head Windows CI after independent source review.
3. **architecture.md section 14 and watch-queue-contract.md:** adopt the following event-role and reconciliation
   rules. All existing origin, ownership, admission, health, loss-cut, retry and threshold rules remain in force.

## Event roles and resolution

Retain a constant-size role discriminator or endpoint mask in each compact batch. It owns no additional paths.
All entries of `Remove(File)`, `Remove(Folder)` and `Remove(Any)` are old endpoints. A single-path `Rename(From)`
is an old endpoint. In an exactly two-path `Rename(Both)`, index 0 is old and index 1 is a target. A malformed
pair or unspecified rename direction supplies no old-endpoint proof. `Any`, creation, content/metadata change,
rename `To` and unspecified events must not acquire removal semantics by inference. Preserve every path in the
original bounded batch; do not split a rename or discard a non-old member because another member is old.

For a current non-old path, resolve possible 8.3 components with the existing confined path primitives before
classification and WATCH registration. Candidate detection cannot depend on a tilde or ASCII-only casing. Reserve
the maximum expanded result, component probes, folds and simultaneously retained names before allocation. A long
suffix that cannot be an alias retains the existing ordinary handling when its parent is safely known. A live,
resolved content target is always reread, including in a stat sweep. An unidentified content/target path uses the
existing loss obligation; another removal signal must never cancel that obligation.

For an old endpoint whose spelling could refer to a short name, select ordinary stat reconciliation of membership
and refresh the existing hidden/ambient/package walk inputs. Do not claim its historical target from a stored name.
This applies without requiring a database witness. If a current target can safely be resolved, also retain its
canonical WATCH reread so name reuse cannot hide current bytes. A typed `Root::exists == Ok(false)` establishes
absence only; `disk_rel == None`, I/O, placeholders and reparse refusal do not establish absence. Preserve their
existing discovery/refusal treatment and never follow a refused target. A missing old name is not registered as a
confirmed canonical WATCH row. Missing non-aliasable names can use the existing unambiguous path handling.

The stat walk finds disappeared old entries and new renamed entries; unchanged-stat unrelated files retain their
prefilter. Removing only a short alias while its long file remains does not delete the long file's facts. Any
independent content event with unresolved identity still forces the normal loss recovery. No linearizability
with unreported content changes is added.

## Scheduling, failure and ownership

Reuse the existing ordinary sweep/package scheduling category for ambiguous old endpoints. Its existing quiet
debounce can therefore be 300 ms instead of the quick 50 ms applicable to a small direct-file batch; the 1,000 ms
maximum delay and eight-path threshold values are unchanged. A stat walk and package refresh can inspect the
whole graph's inputs. This is a deliberate classification and cost change, not a formal speed result. Preserve
the existing periodic/stop deadlines and do not probe failed HEAD early or force hashing merely because an old
endpoint was observed. Unrelated accepted content still follows its own normal debounce and retry rules.

The implementation must retain the stat/package obligation through BUSY, failed publication and any in-memory
handoff until a covering stat attempt commits. Do not clear it when taking a pending batch or when registration
fails. Coalesce it as fixed-size work, with no unbounded list or second copy of event names. If the existing sweep
retry mechanism cannot prove this, add the smallest private in-memory obligation and discharge it only after a
successful covering attempt; startup's existing persisted recovery barrier covers process loss. Do not introduce
a persistent marker that accidentally enables forced all-tree hashing. New content loss keeps its separate
persisted health and final-cut semantics. A failure must not publish a new ready result claiming this stat work
completed.

Keep producer/handoff reservations, 256 batches, 16 paths/16 KiB per batch, combined consumer 4,096 entries/4 MiB,
and durable WATCH 4,096 rows/4 MiB unchanged. Charge any normalization and optional current-target names before
owning them. Do not convert a WATCH-only reread into OTHER merely because it occurs in a stat sweep. Do not create
an alias cache, collected full queue, new settings option or registry dependency for this change.

## Implementation interfaces and proof

The affected production surface is `watch/ingress.rs` (compact roles), `watch.rs` (resolution/classification,
fixed-size stat debt and scheduling) and its existing budget helper. Reuse `Root` and the store's ordinary stat,
package, WATCH origin and transaction APIs. Any required indexer completion signal must report whether the owed
stat work actually committed; do not infer success from an empty error alone. Do not change storage admission,
compatibility versions, dependency/workflow configuration or resolver invalidation contracts.

Before fixing code, reproduce ordinary `a.toy` and `src/foo.rs` removal/rename on 9e7bb23 using real removal and
rename roles, with an unreported same-stat canary and a deferred HEAD control. Keep the failed inputs, source and
logs. Preserve all three prior native alias regressions unchanged, then add the following assertions:

- generated and explicitly assigned no-tilde aliases; live content and same-stat bytes equal an independent full
  build when the reported changes are reconciled;
- old file/directory endpoints, `Remove(Any)`, `From`, exact paired `Both`, `To`, unknown/malformed roles and short
  name reuse; removing an alias alone keeps a surviving long entry; actual rename/removal drops old membership;
- ordinary old-only work leaves an unrelated same-stat canary unread and does not advance a failed HEAD retry;
  independently unresolved content in the same batch still causes recovery and independent-full equality;
- hidden package/ambient/ignore inputs are refreshed after old names; irrelevant namespaces and refusal/absence
  distinctions remain covered;
- first/last/max debounce, periodic and stop deadlines, BUSY before registration and after stat work, failed commit
  and successful covering commit retain/discharge the fixed-size obligation correctly;
- roles do not weaken exact ingress bounds, complete-rename atomicity, consumer copies or durable origin quotas.

No existing assertion, formal latency threshold, A1/A2 criterion, seed budget, corpus pin, physical-WAL workload,
strict 256 MiB limit or required Windows CI venue is changed. Reuse only proofs with unchanged inputs. Run the
frozen final-source administrator suite/confinement and fixed development/full gates required by revision 14.

## Alternatives for the owner

1. **Recommended:** approve this role-aware stat boundary. It keeps forced content hashing and ordinary removal
   distinct, with additional metadata/package traversal and the existing sweep debounce cost for ambiguous old
   names. Implement only after the applied-record review.
2. **Broader contract change:** allow unidentified ordinary 8.3-shaped removals to trigger full recovery, explicitly
   accepting the marker, full-hash and scheduling costs. That needs a different exact amendment and review; 9e7bb23
   is not silently accepted under this proposal. Existing performance and correctness gates would still apply.
3. **Larger platform redesign:** preserve event-time file identity through a native Windows event interface and a
   reviewed identity-lifetime/store design. Persisting IDs alone does not solve an API that drops them. This adds
   scope, compatibility and lifecycle proof and is not authorized by this proposal.
