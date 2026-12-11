# 0002-multilang — S1 measurement plan

Status: registered plan, revision 4 for independent review (2026-12-11). Nothing in it has run.

S1 measures before any 0002 product change (plan.md, S1). It decides nothing by itself: its report goes to the owner,
who decides the test tiers (S2) and whether anything of the frozen branch returns (spec.md, Preservation). No
acceptance gate of 0001 or 0002 is evaluated or changed here, and no S1 number is a B7–B9 result.

## Common rules

- **Builds.** `MAIN`: a `git archive` of the commit that merges this plan (its engine is that of `51e5c10`; only
  `crates/provemap-eval/src/freshness.rs` changes, for S1(a)). `FROZEN`: a `git archive` of `25204a8` (branch
  `poc/watch-path-identity`, archived). Each is unpacked outside the repository under
  `%LOCALAPPDATA%\provemap-eval\s1\` and built in release with `--locked`, into a target directory of its own that
  does not exist before. Executable SHA-256 and `rustc -V` are recorded.
- **Drivers.** The S1(b) driver is one throwaway source added only to the unpacked copies as `examples/s1_driver.rs`
  (with a second variant for `FROZEN` where its API differs), never committed. Before any unit runs, its source and
  SHA-256 are written to the manifest and independently reviewed, and its self-check passes (S1(b), Self-check).
- **Host.** While a unit runs, agents start no builds, tests, measurements or other agents' work; the report records
  Windows build, CPU, logical cores, memory and the start and end host load. No host setting, priority, affinity or
  security control is changed.
- **Execution.** Units run in the order of the execution table below, each under `jobrun` with its timeout. A unit is
  marked started in the manifest before it starts and ends completed, failed, stopped or interrupted; every started
  unit and every observation is kept, and every planned observation is classed as successful, failed or unstarted. A
  started unit is never re-run, an observation is never repeated to improve a number, and no timeout is raised after
  a failure. A driver or harness failure, a timeout of a unit, or a process that cannot be stopped ends S1 for review.
- **Estimator.** Nearest-rank median and p95 over a cell's successful observations, with the failed and unstarted
  counts beside them; no quantile for an empty cell, and a cell with failed or unstarted observations is marked
  partial. With 20 observations, p95 is the 19th smallest.
- **Cache.** Every S1 timing is warm-cache: before each timed full index, the driver reads every file of the input
  copy once. No cold-cache claim is made.

## Execution table

| Order | Unit | Timeout |
|---|---|---|
| 1 | S1(c) CI read-out (read only) | 10 min |
| 2 | S1(c) local workspace run on `MAIN` | 90 min |
| 3 | S1(a) install and static review of CodeGraph, then graphify (nothing executed) | 120 min |
| 4–7 | S1(a) probe: CodeGraph default, CodeGraph smallest wait, graphify default, graphify smallest wait — one tool per harness invocation | 60 min each |
| 8–13 | S1(b): rust-oxidedb MAIN, rust-oxidedb FROZEN, headlessui FROZEN, headlessui MAIN, ts-5000 MAIN, ts-5000 FROZEN | 120 min each |

S1(a) stops before unit 4 if its install or static review stops (below); S1(b) and S1(c) do not depend on S1(a).

## S1(a) — Qualification of CodeGraph v1.6.7 and graphify 0.9.129

Under docs/development.md "Comparison and evaluation tools" (D-028) as amended for these two tools by D-035.

1. **Request.** Owner, 2026-12-11 (0002 status Log): the tool versions named in D-035.
2. **Fix T0** (UTC, recorded) before any resolution; cutoff = T0 − 7 × 24 h.
3. **CodeGraph.** npm package `@colbymchenry/codegraph` at `1.6.7` and the Windows platform package that version
   names (exact name and version read from its published metadata, recorded before install), installed with
   `npm install --ignore-scripts --before <cutoff>` into `%LOCALAPPDATA%\provemap-eval\tools\codegraph-1.6.7\`. Both
   were published on 2026-11-30, before the cutoff, so no date exception is used.
4. **CodeGraph bundle provenance**, before anything of it runs. The platform package is a self-contained bundle (a
   Node runtime, the compiled application, its production `node_modules` and possibly a native kernel; upstream
   `scripts/build-bundle.sh` and `scripts/pack-npm.sh` at the tag). The check inventories every embedded component
   with name, version and SHA-256: (a) each embedded npm package's version is looked up in the npm registry and must
   have been published before the cutoff; (b) the Node runtime's executable hash must equal the official Node.js
   release's published SHA-256 for that version; (c) the application code and any native kernel must be tied to the
   tag `1dd70eb2f9987e2110f8962557f467f6107a94ae` by the registry's provenance attestation for both packages (built
   from that repository and commit). Any component that fails (a)–(c), or cannot be checked, stops S1(a) before
   execution, and the owner is told; nothing is rebuilt or substituted.
5. **graphify.** PyPI distribution `graphifyy` at `0.9.129` with the `watch` extra, wheels only
   (`--only-binary :all:`), resolved by uv against the cutoff with a per-package exception for `graphifyy` alone, into
   `%LOCALAPPDATA%\provemap-eval\tools\graphify-0.9.129\`. The exact uv option is taken from the installed uv's own
   help and recorded; if uv cannot express the exception for that one package, or any other package would be newer
   than the cutoff, nothing is installed and the owner is told. The `graphifyy` wheel's Python files must equal the
   tag's source files byte for byte (any difference is listed and stops S1(a)).
6. **Record** every resolved and embedded component with version, source, publication time and SHA-256; Node, npm,
   Python and uv versions.
7. **Static review** (D-028 condition 3), before any run, against the tags `v1.6.7` and `v0.9.129`
   (`10e7522ede1b4ddd1421bdc6c710988dfe9bc35a`) and the installed files: condition 3's run-time behaviour list, and
   every upstream code location `provemap-eval`'s freshness harness relies on (cited in
   `crates/provemap-eval/src/freshness.rs`: MCP initialization and search, result formatting, auto-sync stop text,
   graph.json labels and source paths, ignored directories, watch debounce and rebuild triggers). A location whose
   behaviour changed stops S1(a) before any run, with the finding.
8. **Probe** (units 4–7): `provemap-eval freshness probe --reps 3 --tools <tool>` from `MAIN`'s release build, each
   tool alone with its default settings and then its smallest wait (report only), under conditions 5–7. This plan's
   harness change makes the probe (a) check, before the warm-up, that each tool's initial full index holds the probe
   trees' definitions (TypeScript `main`, `helper`, `add`; Rust `entry`, `add`, `helper`, with their files), recorded
   as `initial_definitions` — for CodeGraph a result counts only when its location line names exactly the expected root-relative file (an absolute
   path must lie under the tool's copy), for
   graphify only from a node of that source file —; and (b) stop at its first harness failure, a returned harness
   error, an unconfirmed process-tree cleanup or an unwritten run record: no further tool starts, the running tool is
   stopped, the summary is written, and the exit is non-zero. After any non-zero exit, condition 7's after-snapshot
   is compared before anything else; a process of the run that remains is stopped and recorded, and S1 ends for
   review.
   Restarts after a tool's failed change continue with the next, previously unstarted change, as 0001's freshness
   "Failures" rule defines; a failed change is never repeated.
9. **Markdown and T-SQL:** static review only — for each tool, whether a local mode extracts Markdown headings and
   T-SQL objects and whether its watcher reflects Markdown and `.sql` changes, with code locations. These rows are
   provisional until the probes of S6 and S9.

**Output:** a qualification table (tool × language × operation: qualifies, does not, blocked, or provisional, with
evidence). A cell whose probe failed to run is blocked, not "does not qualify".

## S1(b) — main versus the frozen branch: where save-to-reflect time goes

Question: how long does a save take to reach a committed, current graph on `MAIN` and on `FROZEN`, and how long do the
extractor's and resolver's calls take within it? This is provemap against itself; no third-party tool runs.

- **Inputs.** `rust-oxidedb` and `typescript-headlessui` at the commits and tree digests of `eval/corpora.toml`,
  fetched and digest-checked; and `ts-5000`: files `d000/f00.ts` … `d099/f49.ts` (directory `dNNN`, file `fNN`,
  zero-padded), file (i, j) holding exactly
  `export function pm5000_<i>_<j>(): number { return <50i+j>; }\nexport const pm5000_use_<i>_<j> = pm5000_<i>_<j>();\n`
  in UTF-8 without BOM, LF line endings, plus `tsconfig.json` holding `{}\n`. Its SHA-256 over the sorted
  `path\0bytes` sequence is computed by the self-check and recorded before unit 8. At each unit's first full index the
  driver records admitted file count, bytes, definitions, sites and edges; these do not select inputs.
- **Fixtures** (the only files edited), in the directory of the first indexed file of the input's language in path
  order, named `pms1_<unit>_<n>`. Setup (untimed, reflected) adds an anchor file defining `pms1_anchor`. Each fixture
  file defines one function `pms1_<unit>_<n>` whose body calls `pms1_anchor` once (TypeScript: `import { pms1_anchor }
  from "./pms1_anchor";`; Rust: the call by name, the files declared in no module, so the site stays unresolved in both
  builds). Exact templates are in the driver source. Edit kinds: **add** (a new fixture file); **body-only** (in-place
  save changing the returned literal, name unchanged); **rename-in-place** (in-place save renaming the function to
  the next fresh name); **rename-save** (that content written to `<file>.pmtmp` and renamed over the file);
  **delete**; **five-file** (five fixture files, added untimed before, saved together each renaming its function,
  removed untimed after). 20 timed edits per kind, in the order add, body-only, rename-in-place, rename-save, delete,
  five-file repeated 20 times; each edit starts 1 s after the previous one is reflected.
- **Unit sequence** (one input, one build): copy → pre-read → full index × 3, each into a fresh data directory
  (timed; `PeakWorkingSet64` after each) → **watcher pass** on a fresh data directory (untimed full index, startup
  ready, one untimed add-and-delete warm-up, the timed edits, stop) → **direct pass** on a fresh copy and data
  directory (pre-read, untimed full index, the same edits applied by the driver with one `update` call each) → stop.
- **Readiness** (both passes, both builds): an edit is reflected at the first read — one reader transaction — that
  shows the expected hashes with `parse_status = ok` (or the files absent), a `graph_version` above the edit's
  recorded baseline in the same `db_epoch`, and a current graph: on each build, its `store::completion` passes `require_ready()` with
  no queued path, read in that same transaction (on `FROZEN` inside `Reader::read_current`, which also refuses pending
  discovery). Pending, failed-input, recovery and queue states seen while
  waiting are recorded. A changed `db_epoch` is a failure.
- **Timing.** Watcher pass: t0 when the last write closes or the last rename or delete returns; t1 at the read above,
  polled every 10 ms; each build's own `Timing::default()`, values recorded. Direct pass: the wall time of the
  `update` call, with `Report.changed` and `Report.resolved`. In both passes the indexer runs with a forwarding
  adapter around the build's `Extractor` that changes no behaviour and sums the wall time of its `extract` and
  `resolve` calls per edit (aggregate call time across worker threads, not elapsed phase time); the rest of the edit
  is not measured, and no remainder is computed from these sums. Watcher and direct totals are two execution paths, reported side by side; their
  difference is not called the watcher's share.
- **Deadlines and stopping.** Initial full index 1,200 s; startup ready, warm-up and each untimed setup 60 s; each
  timed edit 60 s. A timed edit or an untimed setup that misses its deadline is a failure, kept; the next edit's file
  is set up untimed. Three consecutive failures in a pass stop that pass (the counter resets at each success and per
  pass); the direct pass still runs after a stopped watcher pass. A crash or exit of the measured process fails the
  pass; a driver failure ends S1.
- **Frozen-only counters:** full-recovery and refusal counts where `FROZEN`'s release build exposes them; otherwise not
  available. Test-only instrumentation is not used.
- **Self-check** (before unit 8): the generator builds `ts-5000` twice and gets the same digest; the readiness check
  accepts a correct snapshot and rejects a wrong hash, an older version, a failed parse, a pending queue and a changed
  `db_epoch`, on a small generated tree with each build.

**Output, per input, build, pass and kind:** median and p95 of the edit time and of the summed `extract` and `resolve`
call times (aggregate call time, not elapsed phases); median sites re-resolved; successful, failed and unstarted counts; full-index
times and peak working sets.

## S1(c) — Test-time accounting on main

- **CI, read only** (unit 1): job and step durations of the last 5 completed `ci` runs on `main` and of PR #33's
  final-head run (`gh run view --json jobs`), separating tool installation, build, tests and corpus fetch.
- **Local** (unit 2) on `MAIN`, in a clean worktree with a new target directory of its own: `cargo test --workspace
  --locked --no-run` timed (build), then `cargo test --workspace --locked --no-fail-fast`, default parallelism, each
  output line timestamped by the wrapper. Per test binary: the time from its `Running` line to its result line;
  tests libtest reports as running over 60 s are listed. Failures are kept as they are; nothing is re-run.
- The frozen branch's recorded test times (status Log at `25204a8`) are cited, not re-measured.

**Output:** test binaries with durations and slow tests, CI step durations, and a proposed tier table (pull-request,
nightly, acceptance) with each test's obligation, for S2 and the owner's decision. No test is moved by S1.

## Report and cleanup

The report `docs/changes/0002-multilang/s1-report.md` (its own pull request) gives every table above, the manifest,
command lines, driver sources and hashes, tool and component records and platform, bound to the measured commits,
the input digests and the tool versions; no host paths. Raw outputs stay under `%LOCALAPPDATA%\provemap-eval\s1\`.
Every process a unit started is stopped and checked gone; D-028's after-snapshot is compared for S1(a); throwaway
directories other than the kept evidence are deleted.
