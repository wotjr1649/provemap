# 0001-poc — Plan

Status: **approved** (revision 6, 2026-12-03; revision 7, 2026-12-04, changes only the toolchain pin; revision 8,
2026-12-06, the CodeGraph comparison under D-028; revision 9, 2026-12-06, adds step P4s and the speed comparison for
D-027; revision 10, 2026-12-07, extends the speed comparison to every supported language and adds step P4r and the
freshness comparison for D-029; revision 11, 2026-12-09, lets the report-only preliminary freshness measurement run
alongside development without blocking subsequent work; see status.md for the approval records). Implements
[spec.md](spec.md).

## Execution

- The lead agent builds and runs the checks; a separate read-only reviewer agent checks each pull request against the
  spec and these records. The reviewer's report is posted verbatim as a pull-request comment headed "Reviewer report", naming the
  head commit SHA it reviewed and listing each finding and its resolution; a pull request is mergeable only when the
  latest such comment, posted from the owner's account that agents use, ends with "0 open findings" and names the
  current head SHA.
- Git: one branch per step, named `poc/pNN-<topic>`, pull request into `main`, merge commit.
- **Merge path.** Until branch protection is enabled (status O-2), every merge needs the owner's approval, recorded as a
  pull-request comment quoting the owner's words and date (status.md picks it up in the next pull request). After O-2, D-010 applies, except for pull requests that touch the
  protected paths of D-023, which always need the owner's approval.
- **Plan notes.** Choices this plan delegates to the builder (exact versions within the pin policy, the documented
  fallbacks) are recorded as dated entries in the status Log. Anything else that changes this plan is an
  owner-approved revision.
- Every step ends with its checks green and `status.md` updated (step, commit, proof, next action). A failing gate
  stops the step; the design is revised, not the gate.

## Steps

| Step | Delivers | Proof |
|---|---|---|
| P0 | Cargo workspace: `crates/provemap-engine` (library) and `crates/provemap` (binary) — the product crates — and `crates/provemap-eval` (development binary). Pins below; `Cargo.lock`; `.cargo/config.toml` (`+crt-static` for MSVC); `clippy.toml` with `disallowed-types`/`disallowed-methods` for `std::net` and `tokio::net`; `deny.toml` (below); CI workflow (below). The kind table for oracle edges (spec) as a reviewed data file. Smoke tests with fixtures under each crate's `tests/fixtures/`: one file per language through the pinned grammars; comrak byte positions on multibyte text, CRLF, lists and block quotes; `tree_check::dynamic_sql` on a literal `EXEC`. | `ci` green; git revisions equal the recorded SHAs. |
| P1 | Storage: schema, `db_epoch`, engine-id directory, identity, write and read protocols, `min_version`/`wait_ms`, writer lease, canonical dump. | A4 (a) and (c) with in-process readers. |
| P2 | Confined filesystem module, discovery, hashing, watcher, debounce and periodic sweep; full and incremental indexing with a toy extractor (one definition per line `def NAME`, one reference per `use NAME`); differential harness and invalidator mutation test. **Latency spike:** save-to-commit p95 with the toy extractor on the development machine, on a 5,000-file synthetic tree; above 500 ms stops the plan for a design revision. | A10 confinement tests; `fresh_paths`; A2 harness green on the toy extractor; spike result in status. |
| P3 | `eval/corpora.toml` and fetcher; Rust extractor and binder; SCIP-to-golden converter; Rust goldens. Edit-fan-out and commit time for a definition named `new` recorded in status. | A1 on the development part and A2 for Rust; A5. |
| P4 | TypeScript/TSX extractor, `oxc_resolver` over the index, binder; LSP-to-golden converter; TypeScript goldens. | A1 on the development part and A2 for TypeScript. |
| P4s | *(D-027, after P4c, before P4d)* TypeScript full-index speed: changes to indexing and storage that leave the graph unchanged. Storage size may grow (D-027). Within the existing design (architecture §10: parsing on worker threads) and dependencies; a new direct dependency is an owner question. | The speed comparison below passes at the head that ends the step; the graph equality below holds at every pull request of the step. |
| P4r | *(D-029, after P4s; its Rust speed comparison precedes O-9's measurements and P4d)* Rust full-index speed: the speed comparison below on the Rust development corpora at the head of `main` when the step starts. If it fails, changes to indexing and storage that leave the graph unchanged, as in P4s (within the existing design and dependencies; a new direct dependency is an owner question), and a session at the step's final head. The preliminary freshness comparison below runs alongside development (report only; its harness is a `provemap-eval` command). Its completion is not a prerequisite for O-9, O-5, O-8/O-10 or P4d; their other prerequisites and checks, including O-8 before P4d, still apply. | The speed comparison passes on the Rust corpora at the head that ends the step, and, if the step changed code, on the TypeScript corpora at that head too; P4s's graph equality, against the commit P4r started from, holds at every pull request of the step that changes code. Preliminary freshness coverage and every completed, failed or incomplete batch are recorded separately; pending coverage does not block subsequent development or count as completed evidence. |
| P5 | T-SQL extractor and binder, `tree-check` dynamic SQL; the .NET catalog runner; T-SQL goldens. | A1 on the development part and A6; A2 for T-SQL; the speed comparison on the T-SQL development corpora (D-029). |
| P6 | TypeScript → T-SQL edges; labelled set committed and reviewed before the extractor code. | A7. |
| P7 | Markdown extractor, slugger, document rules 1–3, `drift`; labelled sets, drift sets and the GitHub-rendered heading golden committed and reviewed before the extractor code. | A8; A2 for Markdown; the speed comparison on the Markdown development corpora (D-029). |
| P8 | MCP server (rmcp): four tools, envelope, escaping, limits; Claude Code plugin (`plugin/` with `.claude-plugin/plugin.json`, `.mcp.json`, `hooks/hooks.json`; `scripts/stage-plugin.ps1` copies the release `provemap.exe` to the ignored `plugin/bin/`); `host-config codex`. | A9; A4 (b) with two `serve` processes; A10 escaping, limits and reader writes. |
| P9 | Held-out goldens and evaluation; latency harness with its variants and the freshness comparison (D-029); the full 1,000-seed differential run (one corpus per language, at most 2,000 files each; expect an overnight run); held-out evaluation; storage stress on a synthetic 1M-edge graph (report only, for D-011); evaluation report. | A3; A2 full; A1 on the held-out part; the freshness comparison; report. |
| P10 | Third-party notices (`cargo-about`, pinned), single-binary and `dumpbin` check, runtime no-socket test. | A11; A10 network. |
| P11 | *(after the owner reports the Windows update, D-008)* MXC harness: rust-analyzer SCIP on corpora that have dependencies, build scripts or proc macros. Not waiting for that update (D-028, without MXC): CodeGraph v1.6.x on the A5 scenario and the latency corpus (the synthetic tree of P2 and P9), once those inputs exist. | Comparison report; MXC probe output. |

## Speed comparison (P4s, D-027; every supported language, D-029)

- **Goal.** On each development corpus of `eval/corpora.toml` in a language provemap supports, provemap's full index is
  at least 10% faster than the faster of the tools compared for that language: the faster tool's median divided by
  provemap's median, both unrounded, is at least 1.10 (owner, 2026-12-06 and 2026-12-07, status Log; D-027, D-029).
  TypeScript, 10 corpora, at P4s; Rust, 12 corpora, at P4r; T-SQL at P5 and Markdown at P7, on the corpora those steps
  add. A tool is compared for a language when one of its local modes (no LLM, no network), with the optional packages it
  names for that language, extracts that language's named entities: definitions for TypeScript and Rust, objects for
  T-SQL, headings for Markdown. For TypeScript and Rust these are CodeGraph and graphify. P5 and P7 examine every local
  mode of each tool, graphify's rebuild outside `--code-only` among them (its `update` and its watcher scan Markdown
  headings without an LLM), and time, for each compared tool, the local command that builds its full index of that
  language; the step's record gives the evidence. When one tool is compared, the ratio uses it alone; when none is, the
  record says so with the evidence (the tool's language list and what it does with such files) and the language has no
  speed gate. Held-out corpora are never used.
- **Tools.** For TypeScript and Rust (P4s, P4r and P4r's preliminary freshness comparison): CodeGraph 1.6.5 (npm
  `@colbymchenry/codegraph` with its `codegraph-win32-x64` package, dependency tree resolved with
  `--before 2026-11-29`), timed as one `init -y` process, which builds the full index; graphify 0.9.123 (PyPI
  `graphifyy`, wheels resolved with `--exclude-newer 2026-11-29`), timed as one `extract --code-only` process. That
  installation is made once, its resolved packages recorded (condition 8), and reused by every such session. At P5, P7
  and P9 the tools are installed for that step under condition 2 (the newest release at least 7 days old, with the
  optional packages the language needs, such as graphify's `sql` extra), as the owner chose ("그때 설치본으로", with the
  installations of that time); each session's record gives the versions it used. Every tool runs under the conditions of
  `docs/development.md`, "Comparison and evaluation tools" (D-028). provemap: one full sweep of the engine's indexer,
  with the extractor of the corpus's language, into a fresh data directory, then the store closed, by a throwaway
  program that is not committed, built in release with `--locked` from a `git archive` of the measured commit outside
  the repository.
- **Wrapper.** One wrapper runs every process: the cleared environment of D-028 condition 5, with the home and temporary
  directories fresh for every run; stdin closed; wall time from process start to the exit of the whole process tree; the
  tree's peak working set, sampled with a pause of 150 ms between samples; a limit of 1,200 s, after which the tree is
  killed.
- **Session.** One session per measured commit and language: three rounds, each running every tool once on every corpus,
  each run on a fresh copy of its inputs and a fresh output directory, the tool order rotated from round to round. While
  a session runs, the machine runs nothing else that the agents start (no builds, tests, timings or other agents' work).
  A later session needs a commit that changes indexing or storage code since the last one. Every session is recorded,
  whatever its verdict, and a measurement is never repeated to change its verdict.
- **Verdict.** Per tool and corpus, the median of the three runs. A failed or killed run is kept and reported with its
  output. A failed or killed provemap run fails the session. A failed or killed run of another tool is left out of that
  tool's median, which is then taken over its successful runs (the faster of two, or the one). A corpus where a compared
  tool has no successful run has no verdict, so the session does not pass; the owner decides what follows. A failure
  caused by the wrapper or the copies voids the session, which is recorded as void; after a void session, one more
  session may run at the same commit.
- **Graph equality.** At each pull request of P4s, on every TypeScript and Rust development corpus, after a full index
  closes the store: the canonical store dump (architecture §11) is byte-identical to the dump at the commit the step
  started from (`61394b0`); `meta` without `db_epoch`, `commit_time_ms` and `components` (whose schema number a storage
  change raises, architecture §2), and the `names` rows (path and text, sorted), equal those at `61394b0`; and every
  table, index and trigger of `61394b0`'s schema still exists. A pull request that cannot keep these stops for an owner
  decision. The dumps and rows come from throwaway programs like the timing one, the `61394b0` ones once from a
  `61394b0` build. The same pull request passes `cargo test --workspace --locked` (the TypeScript tests whose names end
  in `_a_full_build` among them), `differential-rust rust-crawdad --seeds 50` and `--mutation --seeds 100` in release,
  and `a1-typescript` and `a1-rust` in release with the same counts and metrics. P4s changes none of architecture §5's
  contracts (WAL mode, one write transaction per version, the read protocol) without an architecture.md change in the
  same pull request. At each pull request of P4r that changes code, the same checks hold against the commit P4r started
  from in place of `61394b0`.
- **Record.** Each P4s or P4r pull request's status Log entry gives, per corpus, the BLAKE3 digest of the dump at the
  step's base (`61394b0`, or the commit P4r started from) and at its head, the result of the `meta`, `names` and schema
  checks, the A1 lines and the test results. Each session's entry gives the commit, tool versions and resolved packages,
  platform (Windows build, CPU, logical cores, Node, Python), the source text of the wrapper and of the throwaway
  programs, every command line, every run's time and exit, the medians and ratios, and peak memory (MiB) and storage
  (decimal MB) as report only. No host paths.

## Freshness comparison (D-029)

- **Goal.** For each supported language, on each of its development corpora, the time from a file save until a query
  answer reflects it is at least 10% shorter for provemap than for the faster of the tools compared for that language
  (as in the speed comparison): per corpus and kind of change, the faster tool's median divided by provemap's median,
  both unrounded, is at least 1.10 (owner, 2026-12-07, status Log; D-029). The verdict uses each tool's default
  settings; a second run with its smallest wait (CodeGraph with `CODEGRAPH_WATCH_DEBOUNCE_MS=100`, the smallest value it
  accepts; graphify's watcher with `--debounce 0`) is report only, and a loss there is recorded as a reason to review
  the design. A tool is compared for freshness in a language and kind of change only when its local watcher reflects
  that kind there; this is settled before each session, for the installation and language it uses, by the extended
  static review (below) and a probe run on a synthetic tree provemap's own code generates, and every exclusion is
  recorded with both, the code locations and the probe's result (owner, 2026-12-07). A tool so excluded is left out of
  that ratio; when no compared tool remains, the corpus and kind have no freshness gate. graphify's watcher, for one,
  rebuilds only for code changes and deletions; a Markdown add or change only sets its flag for an LLM update
  (`watch.py`). A3's limits still apply to provemap. Held-out corpora are never used.
- **When.** Preliminary, report only, started in P4r and continued alongside subsequent development: on the TypeScript
  and Rust corpora, with provemap's engine run directly, since its MCP server comes at P8. A preliminary result where
  provemap is not faster goes to the owner as a design risk; it does not itself stop subsequent development. An actual
  correctness or safety failure still follows the existing rules for the affected work. The verdict at P9, through
  provemap's MCP server, on every language the steps
  have added; a failing verdict means revising the design (for example architecture §4's debounce), not the gate. The
  preliminary TypeScript figures use a frozen commit from before P4d's invalidation rules, even when measured later;
  those rules may change the watcher's work, and the record says so.
- **Modes.** Each tool first indexes a fresh copy of the corpus, then keeps it current while the harness changes it.
  CodeGraph: `init -y`, then `serve --mcp --path <copy>` over stdio, its watcher on (the default), its daemon off
  (`CODEGRAPH_NO_DAEMON=1`), telemetry and its update check off (`DO_NOT_TRACK=1`, `--no-telemetry`); the answer is its
  `codegraph_search` tool's. graphify: `extract --code-only` (for Markdown, the local mode P7 chooses), then
  `graphify watch <copy>` (the report-only run: `python -I -m graphify.watch <copy> --debounce 0`, with the
  installation's Python by path; `-I` keeps the working directory off its module path), both started in the same
  `GRAPHIFY_OUT` output directory outside the copy, with the `watch` extra (watchdog) added to the installation as a
  wheel resolved against the same cutoff; its watcher rebuilds its code graph after each batch of changes, and the
  answer is the `graph.json` in that directory, read and parsed each time its modification time changes, the parse
  counted as part of the answer. provemap: its engine's full index, then its watcher and writer on the copy, in a
  process of its own (preliminary: a throwaway program like the timing one; P9: its MCP server). The harness is a
  `provemap-eval` command (its pull request needs the owner's merge approval). It starts every tool and provemap process
  with the wrapper's cleared environment and memory sampling, its own process outside each measured tree, holds
  CodeGraph's stdin and stdout, and reads CodeGraph's answer over MCP, graphify's file, and provemap's store opened
  read-only through the engine's read path (preliminary) or its MCP server's `relations` as A3 defines (P9). The
  preliminary read of provemap's store skips the MCP serialisation that CodeGraph's answer includes, a bias in
  provemap's favour that the record states. Before the first session with each installation, the static review of
  D-028's condition 3 is extended to these modes and recorded.
- **Inputs.** A copy of the development corpus as `fetch` leaves it, under `%LOCALAPPDATA%\provemap-eval\`, which the
  harness changes only by writing, renaming and deleting the files it generates (D-028 condition 6: scenario fixtures
  provemap's own code generates). Condition 7's listing of ports applies while a watcher runs. The owner's approval of
  this revision covers two readings of D-028 (owner, 2026-12-07, status Log): `CODEGRAPH_WATCH_DEBOUNCE_MS` counts among
  the tool's own switches of condition 5, and a corpus copy to which the harness adds files it generates, the corpus's
  own files untouched, counts among condition 6's inputs.
- **Changes.** Names are fresh (`pmfresh_<run>_<n>`), absent from the corpus before the run (checked) and unique in it.
  After its initial index, each tool gets one untimed warm-up change, a file added and then deleted, which must be
  reflected before the first timed change; a tool that does not reflect it within 60 s fails its run on that corpus.
  Each cycle then makes these timed changes, each after the previous change is reflected and one second has passed: add
  (a new source file of the corpus's language defining one function, in the directory of the first indexed file of that
  language in path order; for Markdown a heading, the details fixed at P7), modify (an in-place save renaming it),
  rename-save (new content renaming it again, written to a temporary file with the extension `.pmtmp` in the same
  directory and renamed over the file), delete (the file removed), and five-file (an in-place save of five such files
  together, each renaming its function; the five are added before and removed after, untimed, each reflected before the
  next change). A run makes exactly 10 cycles per corpus (preliminary) or 20 (P9). t0 is when the last file the change
  writes is closed, or its last rename or delete returns (as in A3). Each poll asks for every name the change adds or
  removes (ten for five-file), with the requests sent together where the tool allows several in flight. A name counts
  only on an exact match, defined per tool and recorded with the harness source: provemap's definition name; among
  CodeGraph's `codegraph_search` results with `limit` 100, a result's name; graphify's node label with a trailing `()`
  and a leading `.` removed, on a node whose `source_file` is the changed file. t1 is when the last response of the
  first poll arrives whose answers hold every new name and none of the removed ones; polls start every 10 ms, or as soon
  as the previous poll ends.
- **Exclusions.** For a tool excluded from a kind, the harness still makes that change in the cycle but neither times it
  nor waits for it, and records it as excluded, not failed. After an excluded change, the file the next kind changes is
  set up untimed and reflected, as after a failed change. A later kind is excluded too only when no kind the tool
  reflects can produce its starting state (for example, when it reflects no add), and the record gives that reason. The
  warm-up and the untimed set-ups use only kinds the tool reflects; a tool that reflects no change in a language is not
  compared for that language's freshness.
- **Failures.** A change not reflected within 60 s is failed, kept and reported. After a failed change, or when a tool
  exits or reports that its watching stopped (its changes not yet reflected then count as failed, kept with the tool's
  output), the tool is stopped and started again on a fresh copy with its warm-up change; the file the next kind changes
  is set up untimed and reflected, and the cycle goes on with that kind. A failed provemap change is reported in the
  preliminary and fails the session at P9. Another tool's failed changes are left out of its median; a corpus and kind
  where a compared tool reflected none has no verdict, so the session does not pass and the owner decides what follows.
  A failure caused by the harness, the wrapper or the copies voids the session, which is recorded as void; after a void
  session at P9, one more may run at the same commit. Preliminary retries instead follow "Preliminary execution"
  below, including after an infrastructure failure.
- **Preliminary execution.** The owner chose concurrent development on 2026-12-09, replacing the earlier overnight,
  otherwise-idle condition for the preliminary comparison only. Freeze the measured commit, release executables,
  tool installations and corpus inputs, outside development work trees. Reuse the existing harness, 10 cycles per
  corpus, all development corpora and change kinds, both default and minimum-wait settings, and one measured tool at
  a time. A coverage unit is one corpus, setting and tool, with 10 cycles of all five changes. Freeze the full corpus
  order and each corpus's rotated tool order before launch. Mark a unit started in the manifest before starting it;
  keep every per-change row and the unit's completed, failed, void or interrupted state. Batches may split across
  working periods, continuing only unstarted units in that order. Since the harness resets rotation per invocation,
  invoke one corpus/setting/tool unit at a time with `--tools` containing that one tool, following the frozen order.
  A single-tool invocation cannot print cross-tool ratios; derive report-only ratios afterwards from matching
  corpus/setting/change-kind rows, with every tool's successful/failed counts and missing evidence. Record the batch
  manifest, command lines, hashes, platform, start/end host load and known overlapping
  work. Workload records explain uncertainty; they do not correct timings or make the comparison controlled. Prioritize
  development: stop the measurement if it interferes, preserve its partial evidence and cleanup record, and continue
  unstarted units in a new directory. Do not repeat completed or failed units to obtain a better ratio, merge unlike
  conditions into a formal verdict, or call pending coverage complete. An interrupted unit remains incomplete; retrying
  any started unit, including a failed or void one, needs an explicit owner decision. Report failures and timeouts as
  observed, without attributing them to load without
  evidence. No idle-host requirement, performance-ratio gate or completion dependency applies to this preliminary
  measurement. D-028's environment, static review, snapshots, process/port observation and cleanup still apply.
- **Session (P9).** One session per measured commit: the wrapper's cleared environment and memory sampling, without its
  1,200 s limit (each change is bounded by 60 s, each initial index by 1,200 s); nothing else running; one tool at a
  time on its own fresh copy and output directory, the tool order rotated from corpus to corpus. A later session needs a
  commit that changes indexing, storage or watcher code since the last one. Every session is recorded whatever its
  verdict, and a measurement is never repeated to change its verdict.
- **Record.** The status Log entry gives what the speed comparison's record gives, plus each change's t1 − t0 per tool
  and run, the settings of each run, and the query or file each answer came from.

## Dependency pins

**Pin policy:** at P0, take the newest version published at least 7 days earlier, record it in the status Log, and
commit `Cargo.lock`. Upgrades come in their own pull requests under the same policy. Checked on 2026-12-03:

| Crate | Pin (expected at P0) | Features | License |
|---|---|---|---|
| tree-sitter | `=0.27.2` | default | MIT |
| tree-sitter-rust | git `https://github.com/wotjr1649/tree-sitter-rust`, `rev = "49ba3e8e70765bf6cc5e12db5bd4cbd5708bd1e6"` (tag `v1.0.0`) | — | MIT |
| tree-sitter-typescript | git `https://github.com/wotjr1649/tree-sitter-typescript`, `rev = "c37edc69610d304fb2a11005ca9c4e52ad1f4863"` (tag `v3.1.0`) | — | MIT |
| tree-sitter-mssql, tree-check | git `https://github.com/wotjr1649/tree-sitter-mssql`, `rev = "7e3202b53790e41c3d46a8a7643cd1f809f3afb8"` (tag `v2.9.0`) | — | MIT |
| comrak | `=1.2.0` | `default-features = false` | BSD-2-Clause |
| rusqlite | `=0.43.0` | `bundled` | MIT |
| rmcp | `=3.12.0` | `server`, `macros`, `transport-io` | Apache-2.0 |
| tokio | `^1.54.1` | `rt-multi-thread`, `macros`, `io-std`, `io-util`, `sync`, `time` | MIT |
| schemars | `^1.2` | `derive` | MIT |
| notify | `=9.0.0` | default | CC0-1.0 |
| blake3 | `^1.8` | default | CC0-1.0 OR Apache-2.0 (OR Apache-2.0 WITH LLVM-exception) |
| oxc_resolver | `=11.24.3` | default | MIT |
| ignore | `=0.4.35` | default | MIT OR Unlicense |
| fs4 | newest ≥ 7 days old at P0 (one sharing the chosen windows-sys line if possible) | `sync` | MIT OR Apache-2.0 |
| windows-sys | newest ≥ 7 days old at P0 (0.61.x expected until 2026-12-07) | `Win32_Foundation`, `Win32_Storage_FileSystem`, `Win32_System_IO` | MIT OR Apache-2.0 |
| serde, serde_json, clap, anyhow, thiserror, rayon | exact versions under the policy, recorded at P0 | `derive` where needed | MIT OR Apache-2.0 |

All MSRVs are at most 1.95; the toolchain is pinned to 1.100.1. The three grammar crates and SQLite build C code with
MSVC. Fallbacks the builder may take, with a status note: if `tree-check` does not resolve as a git dependency, vendor
its module with attribution; if a feature name differs from this table, use the crate's equivalent.

## deny.toml

- `[licenses]`: the A11 allow-list; any other licence fails and becomes an owner question, never a silent addition.
- `[sources]`: `unknown-registry = "deny"`, `unknown-git = "deny"`, `allow-git` = the three grammar URLs above.
- `[bans]`: the network client crates of architecture §10, applied to the product crates by running
  `cargo deny --workspace --exclude provemap-eval check bans`; `multiple-versions = "warn"` (two `windows-sys` lines
  are expected).

## CI

- One required job, `ci`, on `windows-2025`: checkout with `persist-credentials: false`; the pinned toolchain; fmt;
  clippy (`-D warnings`); tests; `cargo deny` (installed with `cargo install --locked --version …`); a check that
  `cargo metadata` git revisions equal the recorded SHAs; golden comparisons and the 50-seed differential test once
  those steps exist; the `dumpbin` check inside an MSVC developer environment once P10 exists. Every build uses
  `--locked`.
- Workflows use actions pinned by commit SHA, `permissions: contents: read`, and never `pull_request_target` or
  `workflow_run` with a pull-request checkout.
- Corpora in CI: fetched by the same fetcher as on the development machine — GitHub archive of the pinned commit,
  stripped recursively, then checked against the tree digest recorded in `eval/corpora.toml` (BLAKE3 over the sorted
  list of relative paths and file hashes, so archive byte changes do not matter) — into the runner's
  temporary directory; a hash mismatch fails the job.
- Informational job: `ubuntu-24.04` build and unit tests, to keep the code portable.
- Golden regeneration runs on the development machine (LocalDB is not on hosted runners). Committing goldens is a
  normal pull request, so CI runs on it. No workflow opens pull requests.

## Inputs

- `eval/corpora.toml` is the allow-list. Each entry: repository URL, commit, tree digest, optional `alt_commit` with its
  tree digest (for the differential branch switch), licence, held-out flag, executes-code flags (build
  scripts, proc macros, install scripts, CLR, triggers), files stripped, reviewer and review date. A corpus is
  *trusted* only when listed with a review that checked those flags. Changes to this file always need the owner's
  approval (D-023).
- Corpora are fetched by commit as archives into `%LOCALAPPDATA%\provemap-eval\corpora\`, outside the repository, so
  their instruction files never load into agent sessions. The fetcher removes, at any depth, `.cargo/`, `rust-toolchain*`, `.npmrc`,
  `.yarnrc*`, `NuGet.config`, `Directory.Build.*`, `AGENTS.md`, `CLAUDE.md`, `.claude/`, `.codex/` and `.mcp.json`.
  Synthetic fixtures, labelled sets, drift sets and the heading golden are committed under `eval/fixtures/`, whose
  bytes `.gitattributes` keeps unchanged.
- TypeScript corpora install with `npm ci --ignore-scripts` only from a reviewed lockfile whose entries are registry
  tarballs with integrity hashes; git and URL specifiers are rejected.
- Rust oracle corpora have no non-standard-library dependencies, build scripts or proc macros; T-SQL corpora pass the
  deployment rules of the spec.
- Candidate corpora (licences checked when listed): small dependency-free Rust crates; the TypeScript compiler's test
  baselines; Microsoft SQL Server sample creation scripts; the node-mssql test suite; synthetic Markdown sets and this
  repository's documents.
- Oracle tools on the development machine: rust-analyzer (release tag recorded), TypeScript 7 `tsc --lsp --stdio`,
  SQL Server Express LocalDB with the .NET runner.

## Risks

| Risk | Response |
|---|---|
| rmcp, comrak, oxc_resolver and rusqlite release often and break APIs | 7-day pin policy, exact pins, committed lockfile, upgrades in their own pull requests. |
| A grammar tag is moved | Dependencies use `rev` SHAs; CI checks them; the owner may add tag protection to the grammar repositories (status O-3). |
| `tree-check` may not resolve as a git dependency | Checked in P0; fallback recorded above. |
| Windows file events drop or arrive late | Events are hints; the periodic sweep and hashes decide (A2, A3). |
| A common name (`new`, `get`) invalidates many sites | P3 measurement and A3 fan-out variant; narrow by name plus kind if needed, proven by A2. |
| Recursive SQLite queries are slow on large graphs | Depth limit 3; P9 stress test; D-011 revisit condition. |
| Rust results only cover macro-free code | Stated in A1; `macro_unexpanded` share reported on real repositories. |
| Shared-runner timing noise | A3 runs on the development machine only. |
| Unexpected transitive licence | `cargo deny` fails; owner question. |

## Proof kept

Evaluation reports, goldens with SHA-256, and CI run links per step in `status.md`. Local scratch goes to the ignored
`.scratch/`.

## O-5 amendment — approved revision 12

The owner approved this section, the intent/spec additions, architecture section 13 and [o5-design.md](o5-design.md)
at proposal commit `3d197c1`, recorded in status.md on 2026-12-09. Implementation requires the post-approval
independent review. Revision 11's concurrent preliminary-measurement policy remains in force.

- After the already-passed Rust speed component of P4r, implement O-5 only under the approved failure contract.
  Preliminary freshness completion is not a dependency. O-9 evidence remains required before storage redesign;
  O-8/O-10 and P4d keep their other prerequisites. O-5 does not narrow TypeScript invalidation for speed.
- API work: fallible extraction results; typed admission/existence/HEAD/scan outcomes; Report/Freshness discovery
  health; scheduled queue vs versioned failed_inputs, full_sweep_seen and rehash_owed; transaction-safe completion clearing;
  explicit extractor resolution-cache reset after rollback; post-publication maintenance outcomes carrying version;
  shared persisted-completion assessment for all normal evaluation index/edges/differential and other provemap-graph consumers.
  Independent oracle generation keeps its existing input/output validation and gains no engine-completion dependency.
- Update every caller/test extractor and architecture sections 2/3/4/5/6/7/8/10/11 through the precise section-13
  amendment before implementation. Bump compatibility for stored semantics, with no new DDL or direct dependency.
- Follow o5-design.md's ordered fault matrix. Check unexpected incomplete state before A1 metrics and before each
  full/incremental canonical dump. Keep normal thresholds/seeds/mutations and reject every unexpected retryable
  parse failure; legitimate permanent-unknown resolver reasons stay in their existing categories.
- Run focused Windows fault regressions and the applicable existing gates; do not call the full local suite passing
  while the recorded OS 1314 fixtures remain failed. Record callback cost once as a declared diagnostic observation.
  Independent review names the exact implementation head, and protected-path merge still needs owner approval.

## Watcher queue amendment — approved revision 13

The owner approved exact proposal `53b76480acd72297fd12eb536143e101ddde95bb` on 2026-12-09 (status.md), together
with the intent/spec/architecture clauses and [watch-queue-contract.md](watch-queue-contract.md). Apply and
independently re-review the approved records before implementation. Keep the A1 repair separately validated;
other development and preliminary report-only measurement continue. Full O-8/O-10 settings ranges remain separate.

1. Reproduce budget/loss/origin/reader/compatibility defects with the contract's exact-bound, first-over, fault and
   restart assertions. Introduce the schema-3 format label and store-admission state matrix without breaking
   current-format corruption recovery or touching incompatible stores.
2. Add origin-aware registration/collapse, bounded watcher loading, normal summary/membership and explicit full
   diagnostics. Preserve other-origin/failed work and prevent promoted stat sweeps from reclassifying watch-only
   retries. Test BUSY before/after registration and every origin transition.
3. Integrate bounded nonblocking ingress, charged reservations/copies, consumer saturation, sticky loss and a
   distinct persisted recovery reason. Force file hashing independently of HEAD; retain supported polling and
   settled refusal policy. Test every ordinary/recovery publication cut and the defined snapshot visibility window.
4. Update min-version/freshness/structural/evaluation consumers and the watcher startup readiness barrier. Verify
   same-snapshot pending/health, no early HEAD retry, stop deadlines, new loss and accepted FIFO during recovery,
   startup takeover and full-rebuild equality after recovery. Keep every existing acceptance assertion intact.
5. Run focused Windows tests, workspace checks and applicable pinned A1/A2/mutation/A4 proof. Record resource
   diagnostics without a formal timing verdict. Obtain independent exact-head review and the required Windows
   whole suite before a scoped main-targeted PR. Required current-head CI and owner merge approval still apply.

## Store admission amendment — approved revision 14

The owner approved exact proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae` on 2026-12-09 (status.md). Apply its
intent/spec/architecture and queue-contract clauses together; independently review those applied records before
S1 code. Follow [watch-store-admission-revision14.md](watch-store-admission-revision14.md) without changing other
revision-13 work, gates, pins, seeds or venues.

1. Retain the original strict S1 failures, input/source artifacts and outcomes as superseded-requirement evidence.
   Add failing regressions for pre-SQLite five-artifact/orphan refusals, actual committed-WAL metadata, cleanup
   precedence and no-CREATE reopen. Change only the explicitly approved existing-main sidecar expectations.
2. Reuse guarded ordinary RO connections, checked no-checkpoint-on-close configuration, coherent exact metadata
   transactions and the writer lease. Preserve the explicitly admitted O-5 reset/init path and normal successful
   Reader/Writer locking/close policy. Add no VFS, dependency, global SQLite override or host setting.
3. Verify every preservation/coordination/error/opening-order assertion in the amendment, including held-reader
   corruption and unchanged native-open/workload/WAL assertions. Independently review exact final source, then run
   the frozen administrator Windows suite/confinement, fixed development A1, A2/mutation and required current-head
   Windows CI. Filtered focused checks do not replace a whole gate. Keep failed inputs and do not rerun for green.

## Watcher path identity amendment — approved revision 15

The owner approved exact proposal `3b06cc3d34d9d444ba102e5b02307a097422cc19` on 2026-12-10 (status.md). Apply its intent/spec/architecture §14 and
queue-contract clauses together and independently review those applied records before any revision-15 code.
Follow [watch-path-identity-revision15.md](watch-path-identity-revision15.md) without changing other revision-13/14 work, gates, pins, seeds or venues.
Stages may land as separate pull requests; the owner selected two tracks on 2026-12-10, so PR #32's own merge
remains a separate exact-head decision.

Apply amendment A1 ([watch-path-identity-revision15-a1.md](watch-path-identity-revision15-a1.md)) with these records and
independently review the applied result before its code. A1 regression 12 is written failure-first and run on final
source.

1. Retain both failed production corrections (`04729a8`, `9e7bb23`), the held design `d2126c0`/`15f54b6`, every
   probe failure and its raw inputs. Add the amendment's failure-first regressions 1–11 before the code they cover;
   change a fixture input only where the amendment allows it and name it for review.
2. Store: schema component 4 with a separate cache directory and format label; pre-SQLite refusal of explicit
   schema-2/3 directories; private `native_ids`, `native_map_valid`, `watch_stat_pending` and native debt tuples;
   same-snapshot effective health; metadata-only commits through the existing checkpoint/deferred protocol with the
   unchanged 64 MiB trigger. No migration or old-cache deletion.
3. Producer: a private Windows adapter over the pinned windows-sys APIs with explicit capability outcomes; the
   name-only live producer stays installed when the extended API is unsupported; cancellation, drain, join, root
   replacement and bounded resource lifetimes are proved before the Windows producer is replaced. Non-Windows
   producer semantics are unchanged. Existing-package feature flags only; no version or lockfile resolution change.
4. Indexer and confinement: role-preserving batches, control-path priority, mapped-path verification before raw
   name classification, same-handle metadata-first reads, explicit attempt coverage and stat-health transfer.
5. Fixtures: search every `event_channel`/`EventSender`/`send` site in the workspace; give producer-sensitive
   fixtures explicit provenance with a crate-private, labelled simulated provider; keep separate real-native and
   name-only tests; keep `o5_ordinary_busy_does_not_move_an_elapsed_periodic_deadline` and the failure.rs HEAD-retry
   counters unchanged. No public provenance bypass, conditional-away Windows case or ignored test.
6. Independently review exact final source; then run the frozen administrator Windows suite/confinement, fixed
   development A1, A2/mutation, the original and the metadata-only physical-WAL workloads and required current-head
   Windows CI. Filtered focused checks do not replace a whole gate. Keep failed inputs and do not rerun for green.
