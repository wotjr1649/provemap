# Windows local validation and formal gate readiness

Status: **investigation and proposal**, 2026-12-09. The owner selected local privileges A and comparison host B
in this session: separate manual administrator test execution, no separate hardware, and continued development
with formal timing still open. Remaining instrumentation/venue proposals are not approved record amendments.
This investigation accompanies approved O-5 revision 12; it changes no approved
record, host setting, test expectation, measurement venue or acceptance threshold. The owner requested web research
and proposals to resolve the four local privilege failures and prepare formal performance and WAL evidence together.

## Evidence and implications

The failed local run was at `b0160b6014c68cf8af0dee88389072a2c0d8ed51`, on the Windows 11 x64 development machine
with Rust 1.100.1, as recorded in the [status Log](status.md). Product sources are identical at the new validation
snapshot `ea17e1ef0d2e3945f58c77ddc51cc3dc1f84bd7a`. The four confinement tests share `tests/confine.rs`'s hostile-path
fixture. Creation of its first file symlink failed with OS 1314 before its safety assertions ran. The inspected process token is not elevated, lacks
`SeCreateSymbolicLinkPrivilege`, and Developer Mode's `AllowDevelopmentWithoutDevLicense` flag is absent/off.
Installed Rust 1.100.1 already passes `SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE`; changing the fixture to skip
links would remove coverage rather than fix this environmental precondition.

[Rust's symlink documentation](https://doc.rust-lang.org/std/os/windows/fs/fn.symlink_file.html) lists administrator
execution, Developer Mode or the symlink privilege as possible remedies.
[CreateSymbolicLinkW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createsymboliclinkw)
requires Developer Mode for its unprivileged-create flag. Neither route has been exercised in this task.

O-9 measured engine `8235403637cfcc2c1922707a5029a71137b7b965` on Windows 11 Pro `10.0.26300`, Core Ultra 9 285H,
16 logical processors, Rust 1.100.1, with the pinned oxidedb/headlessui corpora and a deterministic 5,000-file tree.
Its [status Log](status.md) retains input pins/digests, observer hashes, exact commands and platform evidence.
The largest observed WAL was 82.13 MiB, with 2 ms requested-interval sampling; that is a lower bound on the actual
maximum. The existing A4(a) test samples the file after each of 2,000 commits, also leaving an intra-transaction gap.
It additionally treats a metadata error as zero. The current store sets a 64 MiB journal-size limit and checks the
WAL after COMMIT. SQLite's [journal-size-limit contract](https://www.sqlite.org/pragma.html#pragma_journal_size_limit)
limits retained files after transactions or resets, rather than every intermediate write. Its
[WAL explanation](https://www.sqlite.org/wal.html) also identifies long reader transactions and large write
transactions as causes of growth. These observations do not establish a product cap violation; they establish a
proof gap. Preserve both the previous results and the 256 MiB criterion.

O-9 recorded slow committed-reader reflection on headlessui (median 4,618.32 ms, sample p95 12,742.56 ms, ten saves).
Concurrent preliminary jotai results at `65707e3ca131351e5a4020e23ca9c51dd8575b9f` also include losses; the status Log
records their pinned inputs, CodeGraph/graphify versions, Windows platform and observation limits. Neither is a P9/MCP verdict. TypeScript's current
`importers` and `path_dependents` deliberately request broad re-resolution; their comments assign narrowing to P4d.
That is a candidate to measure, not a proven explanation of these times. O-5 keeps this invalidation scope.

## Decisions for the owner

| Choice | Proposed action | Trade-off and verification |
|---|---|---|
| Local privileges A, selected | Use a separate administrator PowerShell for the fixed-source test run; keep the coding agent unelevated. | No persistent policy change. The owner starts the elevated terminal. A passing elevated run proves that source under that token; it does not make later unelevated symlink creation work. Repeat the full suite at the implementation head after review. |
| Local privileges B | The owner enables Developer Mode, then the agent verifies the unchanged tests under its ordinary token. | Convenient for repeated Windows development, but a persistent machine-wide developer feature requiring administrator access. Review the setting's deployment/security effects; do not turn on Device Portal or Device Discovery as part of this task. |
| Comparison host A | An existing physical Windows 11 x64 NTFS machine is available while development continues on the current machine. | Prepare it as a dedicated full-index/freshness-comparison host, with frozen sources/binaries/inputs and recorded machine class/scanning state. A3 remains on the current development machine unless the owner explicitly approves a revision of its venue records, followed by independent review. A4 remains a CI gate. No purchase, runner installation or remote transfer is implied. |
| Comparison host B, selected | No separate machine is available: continue implementation, diagnostic timings and WAL proof preparation on this machine. | Formal timing remains open until the existing venue has an owner-agreed idle window, or an explicit venue revision is approved and reviewed. A busy-machine ratio cannot become a formal verdict through affinity, priority changes or arithmetic corrections. Development continues. |

Microsoft documents [Developer Mode](https://learn.microsoft.com/en-us/windows/advanced-settings/developer-mode)
under System > Advanced > For developers on Windows 11 25H2 and later, and requires administrator access. Its
deployment features are broader than symlink creation; enabling it is a separate owner decision. Permanently
granting an account the symlink privilege is not the preferred remedy.

## Smallest complete work package proposed

1. **Close the capability failure.** After the owner's environment choice, make a fixed-source archive outside the
   active editing tree. Record its commit and source integrity. Run the existing confinement suite unchanged,
   followed by `jobrun --timeout 3600 -- cargo test --workspace --locked`; retain all outputs and failures. A failed
   focused check stops dependent execution for diagnosis. The successful run must cover the previously unexecuted
   suites too. No skipped fixtures or substituted junction-only assertions. Test the final O-5 head as well; a
   baseline pass alone is not implementation proof.
2. **Finish the already-approved O-5 contract.** Its failure/recovery matrix, completion assertions and snapshot
   handling precede interpretation of performance results. Keep its Windows tests, A1/A2 thresholds, seeds and
   independent review. The local environment decision does not block ordinary implementation or focused tests that
   need no symlink privilege.
3. **Close the WAL observation gap in a separate evaluation change.** First design and independently review a
   test-only observer over the pinned SQLite VFS using the existing `rusqlite::ffi`, without a dependency change.
   Define physical WAL length as filesystem EOF, distinct from allocated blocks and logical frames. Identify WALs
   by `SQLITE_OPEN_WAL` and file identity, including distinct handles/reopens. Prove every relevant pinned Windows
   VFS size transition is observed before an internal shrink or deletion can hide it; forwarding callbacks alone
   is insufficient. Observe the actual physical WAL length at every size-changing path (`xWrite`, `xTruncate`, and size-affecting
   `xFileControl`, including allocation hints), creation/reopen/deletion and error exits. Forward the original VFS
   operations and their return values; never reject/truncate writes to manufacture a pass. Keep monotonic peak and
   coverage/error counters, and fail the proof on incomplete coverage, unexpected metadata errors or an untracked
   writer. Independently check pointer lifetime, alignment, callback versions, concurrency and no Rust unwind across
   FFI. Small generated cases must prove that a transient peak followed by truncation is retained and that an
   observation failure cannot report zero/pass, including distinct handles and reopen/error cases. Preserve the existing 2,000-version/four-reader assertions and
   `< 256 MiB` check, adding full-lifecycle observation. Exercise long readers and a large single transaction as
   separate diagnostic cases. Their failure is evidence, not permission to alter the approved workload or numeric
   gate. Sampled lengths remain a cross-check. If a transparent observer cannot establish coverage, report the gap
   instead of certifying the cap. SQLite documents the relevant
   [I/O interfaces](https://www.sqlite.org/c3ref/io_methods.html).
4. **Attribute latency before changing it.** Use existing Rust timing facilities in an evaluation-only diagnostic
   run, recording the fixed commit, input digests, defaults and platform. Separate event/debounce, reading/parsing,
   affected-site resolution, COMMIT and checkpoint costs. Record actual changed/affected counts so a whole-world
   rebind is visible. Diagnostics stay outside formal timing runs. Then design O-8/O-10 and P4d in their approved
   order; narrow invalidation only with equality and failure/recovery evidence. Do not tune the debounce or increase
   limits to hide costly work.
5. **Run formal sessions only when their prerequisites and venue are satisfied.** Keep full-index and P9 freshness
   sessions distinct; use all existing corpora/kinds/defaults, rotation, one-session/retry rules and ratio `>= 1.10`.
   A3 remains MCP-based at P9 after P8 (at least 200 edits per variant, existing 1,000/1,500 ms p95 and 11 s sweep
   limits), on the current development machine under the existing venue. Moving A3 requires an explicit
   owner-approved revision of spec/plan venue records and a new independent review; a hardware availability answer
   alone does not authorize that revision. Keep held-out restrictions. A4(a)'s acceptance venue remains Windows CI;
   local instrumented WAL runs are diagnostics and cannot substitute for that CI proof. Their timings do not prove
   A3 or comparison speed. A4(b)'s two-process lease test
   still belongs with P8. All earlier failed, interrupted and incomplete evidence stays in the report.

## Approval and next step

Recommend local choice A plus the capability/O-5/WAL-observation/latency-attribution package, using a separate formal
comparison host if one exists, and retain A3/A4's venues until any explicit venue revision. The investigation does not guarantee a passing gate. The approved O-5 implementation
continues while the owner selects the environment route. New evaluation instrumentation and any proposed venue
revision receive their concrete design, required owner approval and independent review before execution; they are not silently added
to revision 12. Host settings, dependencies, protected-path merges and publication retain their approval rules.
