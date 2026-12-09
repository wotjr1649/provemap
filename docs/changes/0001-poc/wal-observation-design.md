# WAL observation implementation investigation

Status: **owner-approved design**, 2026-12-09, exact proposal `d5e85eeb26a0cffcfff4398c9a5db810a17eb032`
(approval quoted in status.md). Implementation follows O-5 completion/review and the post-approval record audit.
Follows the owner's selected readiness route: continue O-5 and exact WAL
observation preparation on the current machine; leave formal timing open. This is a separate evaluation change
after O-5's store interface settles. It does not change A4's workload, `< 256 MiB` limit or Windows-CI acceptance
venue, and implements no product backpressure, transaction splitting or checkpoint tuning.

## Evidence and existing facilities

The existing test `a4a_readers_never_see_mixed_versions_while_the_writer_commits_2000_versions` reads WAL length after
COMMIT. O-9's 2 ms sampling similarly cannot rule out a peak that is truncated between observations. The readiness
investigation and original evidence are linked in [windows-gate-readiness.md](windows-gate-readiness.md).

The current lockfile pins `libsqlite3-sys 0.40.0` through existing `rusqlite 0.43.0`. Inspection of its bundled
`sqlite3/sqlite3.c` found SQLite `3.54.1`, source id
`2026-10-16 14:45:20 555e07ef33f69a0957d24d8e555b702464a131d6f1607f4c3c1e4551e8e6ca76`,
SHA-256 `0c657666d819f261cc4007526ad57e1669de9949df7a8ea847aa284a2bf0ee52`. This is static dependency-source
evidence, not a measured or executed observer. The Windows VFS provides optional version-3 system-call overrides:
`winWrite` forwards to its `WriteFile` entry and `winTruncate`/`winHandleTruncate` use `SetEndOfFile`. The
`SIZE_HINT` file-control operation can call `winTruncate` internally; chunk sizing can round its requested length
up. Counting requested writes alone would therefore be insufficient.

SQLite documents its [VFS interface](https://www.sqlite.org/c3ref/vfs.html) and
[file-method interface](https://www.sqlite.org/c3ref/io_methods.html). The optional system-call methods are intended
for VFS testing and can be absent or change between releases. Any implementation must bind its coverage argument
to the pinned source, compiled options and runtime VFS, rather than silently assume an arbitrary SQLite build.

## Alternatives

| Approach | Benefit | Cost or limit |
|---|---|---|
| Faster timer or commit callback | Very little code. | Still misses intermediate physical EOF or preallocation; use only as a cross-check. |
| Forwarding VFS with wrapped file objects | Explicit WAL-open flags and file lifetimes; portable structure. | Many forwarding methods, alignment/lifetime obligations, and proof that parent callbacks cannot hide an internal grow/shrink. |
| Pinned Windows VFS system-call observation | Observe the actual EOF-changing Win32 calls, including internal size hints, without replacing product storage. | Windows-specific unsafe callbacks and process-wide SQLite call-table changes; needs a dedicated test process and exact restoration. It does not instrument another process. |

Prefer a small Windows-only, dedicated integration-test process with syscall observation and a thin `xOpen` role
marker, if its source audit proves complete call coverage. Keep the parent's file object and methods unchanged;
the marker calls the original `xOpen`, reads `SQLITE_OPEN_WAL` and obtains the native handle through the parent's
`SQLITE_FCNTL_WIN32_GET_HANDLE` after successful open. The pinned WAL-open path creates/opens without intermediate
WAL writes or truncation; verify that assumption in the source audit and record initial EOF before returning to
SQLite. Preserve parent VFS arguments/context, and restore any private default-VFS registration at teardown.
Use a full forwarding-file wrapper only if the coverage proof needs it. Reuse installed `rusqlite::ffi` and `windows-sys`; add no
dependency or product configuration. A failure to establish coverage leaves the gate open, rather than falling
back to sampled certification.

## Interfaces and invariants to settle in review

1. **Same assertions.** Extract or reuse the existing 2,000-version/four-reader stress body without changing any
   assertion, checksum, wait or count. The existing test remains. Run the observed form in a separate test binary
   with one owning test, so installation/restoration never races another test's SQLite use. The four readers remain
   concurrent. No performance claim derives from this instrumented run.
2. **Bound the coverage claim.** Before opening the writer, verify SQLite source id, runtime VFS and required
   callbacks. Record relevant compiled options and the audited source checksum. Enumerate all physical EOF-changing
   paths for WALs in that build: `WriteFile` including retries/partial writes; `SetEndOfFile` including rounded
   `SIZE_HINT` growth; and `CreateFileW`, `CloseHandle`, `DeleteFileW` for lifecycle. Audit WAL mapping separately from
   SHM mapping, and detect/reject WAL `CreateFileMappingW` unless its size behavior is explicitly covered. The normal
   WAL handle is synchronous even though writes pass a non-null `OVERLAPPED` for offsets: unsupported asynchronous
   behavior means `FILE_FLAG_OVERLAPPED` or `FALSE` with `ERROR_IO_PENDING`, not pointer presence. The observer must
   reject unsupported paths/builds. Do not infer completeness solely from a nonzero callback count.
3. **Measure EOF, not frames or allocation.** Match the role-marked actual WAL by canonical path and stable volume/file
   identity, and distinguish handle reuse. Capture initial EOF and retain the high-water mark across handles and
   resets. Observe before and after every audited size-changing operation, before a following shrink/deletion can
   mask a peak. Read final EOF before closing a tracked handle, conditionally retire its exact generation only after
   successful `CloseHandle`, and retain its identity/path/peak for subsequent path-only deletion. Concurrent close
   and reopen must not retire a newer reused handle. Keep no duplicate WAL handle open, which could prevent deletion
   under the pinned sharing flags. Unknown handles/writers, incomplete lifecycle, unexpected size-query errors or pending asynchronous
   completion make the result unverified. The test owns one fresh data directory and one writer; this proof does
   not cover unrelated processes or arbitrary future VFS versions.
4. **Preserve operation behavior.** Forward each original call exactly once with unchanged arguments and return its
   exact result. Use exact typed `extern "system"` WINAPI signatures for each original and shim; SQLite's generic C
   function pointer is registration erasure only. Save each named original with `xGetSystemCall`, install while no
   SQLite connection/thread is active, undo a partial installation, and restore named saved pointers after join and
   close. Re-read pointers with `xGetSystemCall` to confirm restoration; never reset all calls to defaults. Preserve
   incoming last-error before any observation, restore it just before forwarding, capture last-error immediately
   after the call, then restore it after observation and before returning. Never impose a
   cap, truncate, delay with sleeps or change checkpoint policy. Observer memory/time overhead is disclosed. Callback
   code has no ordinary Rust unwind across the FFI boundary; pointer ABI, lifetime and concurrent counter updates
   require independent review. Restore exact original callbacks after all connections and worker threads close,
   including failure paths. An unconfirmed restore or unfinished worker fails the test and prevents reuse.
5. **Fail closed.** Emit only test-relative identities, physical peak bytes and observation/lifecycle/error counts.
   Require complete coverage, no unexpected observation error, the original consistency assertions, and a physical
   peak strictly below `256 << 20`. A missing WAL before creation is distinct from an I/O error. Partial failure must
   never become a zero-length success. Retain the input and failure output; never rerun to change the verdict.

## Verification before using the result

- A generated grow-then-shrink sequence must retain the transient peak after shrink/delete and reopen.
- Separate handles of the same WAL must share one high-water record; handle reuse for a different file must not.
- A size hint/chunk-growth case must exercise the active WAL, using checked `SQLITE_FCNTL_JOURNAL_POINTER` and its
  file object's `xFileControl`; `sqlite3_file_control` on `main` alone targets the main DB. Assert a rounded physical
  EOF event from the WAL, not a logical-frame estimate or final sample only.
- A simulated observer-query error, unsupported call/build and incomplete lifecycle must reject certification while
  leaving original I/O return/error behavior intact. Include original success/failure and observer-query failure
  last-error cases, partial install/restore verification, and concurrent close/reopen reuse.
- Run the unchanged consistency stress and the observed form; a separate long-reader/large-transaction diagnostic
  exposes checkpoint starvation or intra-transaction growth without changing the approved stress workload.
- Review unsafe boundaries and the source-to-callback coverage argument before running. Then validate locally and in
  the existing required Windows CI job. A local result is diagnostic, and no finite test claims an all-input product
  WAL bound. The A4 result is specific to the approved stress scenario and tested build.

## Scope and handoff

No observer has been implemented or run. First complete and review O-5's checkpoint/rollback changes; then settle
the concrete observer under independent review and keep it separate from formal latency sessions. A real cap
failure requires an implementation/design decision with retained evidence, not a larger limit or an artificial
observer-imposed cap. A3/P9, two-process failover and held-out evaluation retain their own prerequisites.
