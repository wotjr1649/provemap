# O-9 — Development resource observations

Execution proposal, 2026-12-09, under the existing O-9 authorization. No storage redesign or acceptance-gate change.
The owner selected O-5 design/review first with O-9 observations alongside it. Other development continues.
The existing prohibition on overlap with a formal speed session remains: check the repository's jobrun listing and
the owning session's known measurement state before launch; do not stop another session's job.

- Freeze a fresh `git archive` of P4s's final commit `8235403`, its lockfile and release executable. Add only a
  throwaway example outside the repository; do not change the engine. No third-party comparison tool runs.
- Inputs: fetched, stripped development `typescript-headlessui` and `rust-oxidedb`, copied into the task's directory
  under `%LOCALAPPDATA%\provemap-eval\research\`. These have the largest provemap databases in the recorded
  TypeScript session at `8235403` (85,553,152 bytes) and Rust session at `607ee58` (12,156,928 bytes). The engine's
  indexing/storage source is unchanged between those commits; only watcher code/tests changed. Pin corpus commits
  and tree digests from `8235403`'s corpus list. Reject links in source/task paths and copies; verify copied bytes
  through the pinned evaluation fetcher's digest check before indexing. Data directories must not already exist.
  Never edit a corpus's existing files or execute corpus code.
- Also use a deterministic synthetic TypeScript tree of exactly 5,000 files, 100 directories of 50 files. Each file
  exports a uniquely named function and calls it once. Exercise the real TypeScript extractor, not Toy. Generated
  fixtures only; no package installs. Record the generator source and generated tree digest.
- For each input, use a fresh data directory. Time one full sweep. A 2 ms thread samples the physical WAL file length;
  include explicit file-length reads at phase boundaries, before dropping the indexer. Count valid boundary samples
  and distinguish absent-file readings from errors. Report the largest observed length and these counts, not a
  proven upper bound between samples or proof of A4's 256 MiB gate.
- Read the OS-maintained peak working set from the still-running process through PowerShell `PeakWorkingSet64`,
  after the full build and at the end. It is working set, not private bytes, allocation peak or the entire machine's
  memory. Hold the process for that reading and close its stdin to finish; no detached process.
- After indexing, start the real watcher with `Timing::default()` from `8235403`. On the corpus copy add only a
  generated source fixture. On the synthetic tree modify one of its generated 5,000 files, without adding a 5,001st.
  Warm up by writing a fresh function and waiting for its hash and a new graph version through `Reader`. Use names
  5000 through 5010 outside the generated range; assert warm-up differs from indexed bytes and the full synthetic
  sweep indexed all 5,000 files.
- Then make 10 in-place saves, one second apart after each previous reflection. `t0` follows write close; `t1` is
  the first reader snapshot with the expected hash, `parse_status = ok`, and a newer version. Poll every 10 ms, bound
  each wait to 60 s; a response observed after the deadline is not successful. On failed reflection leave later
  saves unstarted, record a partial input and continue independent inputs. Keep all individual times and failures;
  no automatic retry or superiority verdict. This measures
  save-to-committed-reader-state, not MCP-answer latency. Report median/p95 with the percentile method stated.
- One input process at a time, under an attached `jobrun` with a bounded duration. If the run interferes with
  development or times out, stop only its tree, preserve partial outputs and confirm it is gone before any follow-up.
  On driver exceptions close stdin and kill/wait only the child it started. Return a nonzero overall status for any
  incomplete input, preserving diagnostics. No CPU cap, affinity, priority, live hooks or host-security changes.
  Record overlapping activity and platform.
- Inspect the example and driver independently before measurement. Validate synthetic file count/unique names and
  exercise the reflection predicate against correct/wrong hashes, old versions and failed parse statuses. Build with
  `--locked`. Bind outputs to the commit, example/driver/executable hashes and input identities in `status.md`.

These are observations for storage decisions. Concurrent-load timings and sampled WAL values cannot certify a
controlled latency gate or a hard WAL limit. Complete or partial results do not block O-5 contract design; they must
be understood before a storage redesign is approved.
