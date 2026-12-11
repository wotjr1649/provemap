# Development

How changes are built, reviewed and merged, and how evaluation corpora and oracles are run.
[AGENTS.md](../AGENTS.md) takes precedence.

## Commands

Once the Cargo workspace exists (crates `provemap-engine`, `provemap` and the development tool `provemap-eval`), run
from the repository root on Windows before pushing:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check licenses sources
cargo deny --workspace --exclude provemap-eval check bans
```

The last command applies the network-crate bans to the product crates only.

## Changes

- A change's folder `docs/changes/<id>/` holds `intent.md`, `spec.md`, `plan.md` and `status.md`; AGENTS.md says when
  they are approved and how they are used.
- One branch per task and a pull request into `main`. For a task that belongs to a change, its `status.md` is updated in
  the same pull request with the step, proof and next action.
- A pull request that changes `Cargo.lock` lists every new or changed package with its publication date.

## Review and merge

1. A read-only reviewer agent that did not write the change checks the pull request against AGENTS.md and, when it
   belongs to a change, that change's records.
2. The reviewer's report is posted verbatim, unedited by the author, as a pull-request comment headed
   `Reviewer report`, naming the head commit SHA it
   reviewed and listing each finding with its resolution. Comments from accounts other than the repository owner's
   do not count.
3. The pull request is ready when the latest `Reviewer report` names the current head SHA and ends with
   `0 open findings`. Whether an agent may merge it is decided by AGENTS.md.
4. Before each push, run `git fetch`, check that `git diff --stat origin/main...HEAD` shows only intended files, and scan
   the diff for secrets and host paths with a search that prints only file and line, never the matched text.

## Tools

Tools agents may run besides provemap's own code, with where their version is recorded (in the golden file headers or
the change's `status.md`):

| Tool | Source | Use |
|---|---|---|
| Rust toolchain from `rust-toolchain.toml`, MSVC build tools, git, gh | official installers | build, test, repository work |
| `cargo-deny`, `cargo-about` | `cargo install --locked --version <pinned>` | licence and notices checks |
| rust-analyzer | official GitHub release, pinned tag | Rust oracle |
| TypeScript 7 `tsc` | npm `typescript` at a pinned version, `--ignore-scripts` | TypeScript oracle |
| .NET SDK, SQL Server Express LocalDB, the runner in `eval/oracles/` | official installers; NuGet lock file | T-SQL oracle |
| `dumpbin` | MSVC developer environment | binary dependency check |
| `curl.exe` built into Windows (`%SystemRoot%\System32\curl.exe`) | ships with Windows | GET requests to `https://crates.io/api/v1/` only, for publication dates; version recorded in the change's `status.md` |

Tools not in this table are not run (AGENTS.md), except comparison and evaluation tools under the next section.
Tools installed with `cargo install` or npm follow the same 7-day version rule as dependencies.

## Comparison and evaluation tools

A code or documentation analysis tool named in the owner's request for a comparison or evaluation, or in an approved
plan, may be installed and run by any agent the work is delegated to, without further approval (D-028), when all of
these conditions hold. They are the isolation the owner chose for such tools, in place of a VM or MXC. They limit
accidental exposure and side effects; against a malicious tool the barrier is the age rule and the static review,
since the tool still runs as the owner's Windows user. For the tools D-035 names, only the dependency age rule and
the static review remain of that barrier. A tool that cannot meet one is not run; ask the owner.

1. **Request:** the delegating brief and the record (8) quote what names each tool: the owner's words in the current
   session or in a `status.md` Log entry, with the date, or the approved plan's text with its file, step and revision.
   A request that names no tool is answered by proposing candidates; the owner naming them is the request. An agent
   never adds a tool.
2. **Version:** the newest release published at least 7 days before the run, or the version the owner or the plan
   names if it is that old, from the tool's own registry or release page (npm, PyPI, crates.io, GitHub releases). Its
   whole dependency tree is resolved against the same cutoff (npm `--before <date>`, uv `--exclude-newer <date>`);
   record the resolved packages with their publication dates. For CodeGraph and graphify, D-035 replaces the tool's
   age rule: the tool is the release tag D-035 names, with no age wait, while its dependency tree keeps the 7-day
   cutoff, enforced and recorded as D-035 states, or the tool is not run.
3. **Static review first:** read how it installs and what it does at run time: telemetry, update checks, downloads,
   LLM or other network calls, files read or written outside the directories it is given, background processes,
   commands that change host, editor or agent configuration, and whether it executes, loads or installs anything
   from the analysed tree (build scripts, procedural macros, package managers, plugins, analyzers, commands set in
   configuration). Record the switches that turn the first ones off. A tool that executes code from the analysed tree
   is not one of these; it needs MXC.
4. **Install:** only npm with `--ignore-scripts`, PyPI wheels (`--only-binary :all:`), or a release archive or
   prebuilt binary checked against its published SHA-256 (where none is published, prefer the npm or PyPI route, else
   record the computed SHA-256 and the download URL). Never a source build (`cargo install`, a
   pip sdist, an npm build step), an installer (`.exe`, `.msi`) or a package whose install needs a lifecycle
   script. Install into the tool's own directory under `%LOCALAPPDATA%\provemap-eval\`, never globally or inside the
   repository, with a runtime already installed from its official installer (Node, Python), and run it from there
   by path, never through `npx`, `uvx`, `pipx run` or `cargo run`.
5. **Environment, for install and run:** start each process from an explicit environment (`env -i` in Git Bash, or
   a process environment block in PowerShell) holding only `PATH` (the runtime's and the system directories),
   `SystemRoot`, `windir`, `ComSpec`, `PATHEXT`, `NUMBER_OF_PROCESSORS`, `PROCESSOR_ARCHITECTURE`, `HOME`,
   `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `TEMP` and `TMP` (the last six pointing at a throwaway directory),
   `DO_NOT_TRACK=1` and the tool's own switches from (3). No tokens, keys or credentials. Install and input paths are
   passed as arguments. Record the variable names, never their values.
6. **Commands and inputs:** only commands that index, sync and query, and a watcher or daemon the agent starts for the
   run, listening on loopback or a named pipe only. Never ones that install hooks, write host, editor or agent
   configuration, upgrade the tool, or send code to an LLM or another service; a tool whose useful mode needs one is
   compared in its local mode only, and the report says so. Inputs are copies under `%LOCALAPPDATA%\provemap-eval\` of
   development corpora as `fetch` leaves them, of this repository made by `git archive` and stripped as the fetcher
   strips corpora ("Corpora and oracles"), or of synthetic trees and scenario fixtures provemap's own code generates
   (its tests or `provemap-eval`). Never held-out corpora or original checkouts, and never a corpus's dependencies or
   scripts. Outputs and logs go under `%LOCALAPPDATA%\provemap-eval\`, never into the repository; what a tool can
   only write into the throwaway directory is copied out if kept as evidence.
7. **Before and after:** before the install, snapshot running processes, listening ports, scheduled tasks, services,
   `Run` keys, the Startup folder, the user's environment and `PATH`, the repository's `git status` and the user's
   agent, editor, git and shell configuration. While a watcher or daemon runs, list the listening ports and record
   that each new one is on loopback. Afterwards stop every process the run started, compare the snapshot (nothing new
   may remain), keep the outputs as evidence and delete the throwaway directory.
8. **Record:** the request (1), tool, version, source, resolved dependencies, conditions and results, bound to the
   commit, inputs, versions and platform, in the change's `status.md` or the pull-request description, without host
   paths.

## CI

- The required job `ci` runs on `windows-2025` with the commands above and the golden comparisons.
- Workflows pin actions by commit SHA, use `permissions: contents: read`, check out with `persist-credentials: false`,
  never use `pull_request_target` or `workflow_run` with a pull-request checkout, and never open pull requests.
- CI never runs oracles; it compares against committed golden files.
- `ci` also builds `provemap-eval` in release, fetches rust-crawdad and its `alt_commit` into the runner's temporary
  directory, and runs `differential-rust rust-crawdad --seeds 50` (spec A2) and `--mutation --seeds 100` (with each
  invalidation rule disabled in turn, some seed must fail).

## Corpora and oracles

- `eval/corpora.toml` lists every corpus: repository URL, commit, tree digest (BLAKE3 over the sorted relative paths
  and file hashes after stripping), optional second commit and digest, licence, held-out flag, what it would execute
  (build scripts, proc macros, install scripts, CLR, triggers), files stripped, reviewer and review date. Only corpora
  listed in `eval/corpora.toml` on `main`, with an entry merged under the owner's approval, are used.
- A candidate not yet listed may be fetched, stripped and read statically — never executed — only to write its entry
  (`cargo run -p provemap-eval --locked -- fetch-candidate <repository> <commit>` prints its tree digest and what was
  stripped).
- Corpora are fetched by commit as GitHub archives (`cargo run -p provemap-eval --locked -- fetch <id>`, which downloads
  with `gh api`) — on the development machine into
  `%LOCALAPPDATA%\provemap-eval\corpora\`, in CI into the runner's temporary directory, never inside the repository —
  stripped, and checked against their tree digest (defined in `eval/corpora.toml`). The fetcher removes, at any depth and
  in any letter case, `.cargo/`, `rust-toolchain*`,
  `.npmrc`, `.yarnrc*`, `NuGet.config`, `Directory.Build.*`, `AGENTS.md`, `CLAUDE.md`, `.claude/`, `.codex/` and
  `.mcp.json`. It writes only regular files: links are skipped and reported, and a path the confined module refuses or
  two paths that differ only in case fail the fetch. It fetches a held-out corpus only with `--held-out-approved`, and
  `fetch-candidate` refuses a listed repository (by any of its GitHub names), a GitHub fork of one, and any listed
  commit; a copy outside GitHub's fork network at another commit cannot be recognised, so candidates are checked
  against the list by hand too.
- Held-out corpora are never fetched, run or compared without the owner's approval. Each is evaluated once; a failed
  run uses it up, and a retry needs new held-out corpora chosen by the owner.
- Labelled sets are written before the code they judge and checked by a separate read-only reviewer.
- rust-analyzer runs only on corpora with no non-standard-library dependencies, build scripts or proc macros, offline
  with an empty `CARGO_HOME`. Rust goldens: `cargo run -p provemap-eval --locked -- golden-rust <id>...
  --rust-analyzer <path> --toolchain <rustup toolchain> --generated <date>` re-checks each fetched tree's digest, runs
  `rust-analyzer scip` on a temporary copy (cargo may write `Cargo.lock` there) with build scripts and proc macros off,
  writes `eval/goldens/rust/<id>.jsonl` and rewrites `eval/goldens/SHA256SUMS`, which `cargo test` checks.
  `cargo run -p provemap-eval --locked -- a1-rust <id>... [--misses <file>]` indexes fetched development corpora with
  the Rust extractor and prints spec A1's table and gates (held-out corpora are refused); oracle `external` answers are
  left out of the recall and coverage denominators and count against precision (status.md Log, 2026-12-04). It refuses
  held-out corpora; their goldens are generated at P9. A golden's first line is its header (corpus, repository, commit,
  tree digest, oracle version and settings, platform, date); each further line is one oracle edge at a site the kind
  table covers: the site's path and UTF-8 byte span in the BOM-less text, its kind and whether it is a method call, the
  name spans of the definitions of the symbols there (docs/architecture.md §3: a file module's is the name in its
  `mod x;`, which is then not a site; a crate root's is the empty span at the start of its root file; a site with
  several symbols, such as a shorthand field, has all their targets), and `external` when a symbol there has no
  definition in the corpus.
- TypeScript goldens: `cargo run -p provemap-eval --locked --release -- golden-typescript <id>... --tsc <path>
  --generated <date> [--timeout <seconds>]` re-checks each fetched tree's digest, starts `<tsc> --lsp --stdio` on it in
  place with no `PATH` (so automatic type acquisition could install nothing), opens each `.ts`, `.mts`, `.cts` and `.tsx`
  file (declaration files included) in path order, asks `textDocument/definition` at every site the kind table covers
  (tree-sitter-typescript, its TSX grammar for `.tsx`), re-checks the digest afterwards (tsc must have written nothing)
  and writes `eval/goldens/typescript/<id>.jsonl` and `eval/goldens/SHA256SUMS`. It refuses held-out corpora, and fails
  when an answer takes longer than the timeout (300 s by default). `<tsc>` is the native `tsc.exe` of npm `typescript`
  7.0.2 (package `@typescript/typescript-win32-x64`), installed with `npm install --ignore-scripts` outside the repository
  (on the development machine under `%LOCALAPPDATA%\provemap-eval\tools\typescript-7.0.2`). TypeScript goldens use
  the compact format `compact-1` (owner decision 2026-12-05; Rust goldens keep JSON lines): the header line is the JSON
  header with `"format": "compact-1"`, `"kinds"` and `"paths"` (sorted; every kind and every site or target path
  used), then one edge per line in site order as a JSON array of integers `[path, start, end, kind, (path, start,
  end)*]` (indices into `paths` and `kinds`, UTF-8 byte offsets, then the in-corpus targets). TypeScript goldens
  record no "external"/"none" split (owner decision 2026-12-05): an edge has its in-corpus targets, or none, and
  `golden::read` gives an edge without targets `external`, as A1 counts it (A1 treats an empty answer as it treats an
  external one). There is no `method_call`, which is false for TypeScript (no `[typescript]` rule sets it).
  `golden::read` reads both formats. The oracle rules (also in `crates/provemap-eval/src/tsgolden.rs`): positions are
  UTF-16 columns in lines split at `\n`, `\r\n` and `\r` of the BOM-less text, and a position past its line or inside a
  character fails the run; a site whose targets include its own span is a declaration and is dropped (counted); a
  target under the corpus root gives a `LocationLink`'s `targetSelectionRange` or a `Location`'s `range`, and any
  other target (TypeScript's `lib.*.d.ts`; nothing else is installed) is left out; a module answer (a namespace
  import, `import x = require(…)`, `export * as ns`: the file from its first statement to its end, or a whole JSON
  file) becomes the empty span at the start of that file; a target that is a name in an import (`import`, `import x =
  require(…)`, `import X = a.b`, `export import X = …`; tsc answers a shorthand property `{ x }` with the import
  binding of `x`, and an import it cannot follow with the binding itself) is asked again at that binding and replaced
  by that answer, at most 4 bindings in a row (a fifth fails the run; a binding answering one already asked adds
  nothing); a target that is a name of an export clause (`export { x }`, either name of `export { x as y }` with or
  without a module, `export * as x from`, the `x` of `export default x` or `export = x`) adds nothing, since tsc
  answers with one only when it cannot follow it. So a name of an import or export clause that tsc cannot follow is a
  site without targets, never a dropped declaration. A constructor's whole declaration (an overload's with its `;`)
  becomes its `constructor` name, and a function or class expression the name it is assigned to (a variable,
  property, field or member); other targets without a name token (call and construct signatures, unassigned
  functions, `export default` expressions, string and computed names, JSON values) keep tsc's span. A site with
  several definitions (merged declarations, a call through a value alias, a constructor and its class) keeps them all.
  Every site inside a tree-sitter `ERROR` node is left out and dropped as "inside a parse error" (owner decision
  2026-12-05): node types there are unreliable (an interface with consecutive generic call signatures makes
  tree-sitter wrap the rest of its file in an `ERROR` node, where keywords become names that tsc answers as the
  construct they start), so would sites and kinds be. Each run prints per corpus the files, sites, edges by kind, edges
  without targets, dropped sites by reason, the files tree-sitter parses with errors, and the targets without a name
  token by node type.
- `cargo run -p provemap-eval --locked --release -- differential-rust <id> [--seeds N] [--first S] [--jobs N]
  [--mutation [--rule R] [--verbose]]` runs spec A2 on a scratch copy in the system temporary directory (held-out
  corpora are refused); a failure prints the seed, its operations, the first dump difference and the kept scratch path.
  `edit-cost-rust <id> [--name new] [--reps N]` prints the edit fan-out and commit times of definitions with that name.
- `cargo run -p provemap-eval --locked --release -- freshness session <id>... --out <dir> --provemap <exe>
  --codegraph-pkg <dir> --graphify-venv <dir> [--setting default|min-wait] [--cycles 10] [--exclude tool:language:kind]
  [--tools ...] [--settle 5]` runs the freshness comparison (0001-poc `plan.md`, "Freshness comparison (D-029)") on
  fresh copies of fetched development corpora (held-out corpora are refused) under `--out`, a new directory outside any
  git work tree; `freshness probe [--reps 3]` runs the same changes on a small TypeScript tree and a small Rust tree it
  generates, with no exclusions, to settle them. It is built in release because provemap's answers are read in its own
  process. Every tool process starts from condition 5's environment, with the speed sessions' `PATH`
  (`C:\Windows\System32;C:\Windows;C:\Program Files\nodejs`; the tools are started by full path) and a fresh home
  outside its copy as its working directory, and a `pwsh` sampler outside the measured tree records each tree's
  processes, peak working set and listening ports about once a second, then stops the tree. `--provemap` is a
  throwaway program, not committed, built in release as an example of `provemap-engine` from a `git archive` of the
  measured commit: `<exe> <tree> <data dir> <rust|typescript>` indexes the tree, runs the engine's watcher until stdin
  closes, and appends every raw `notify` event to `<data dir>/../events.jsonl`; the harness reads its store through
  `store::Reader`. It writes `changes.jsonl` (one line per change), `runs.jsonl` (one per tool start) and
  `summary.txt` (medians per corpus and kind, and the faster competitor's median over provemap's, report only).
  Its readings of the plan:
  - P4r's preliminary comparison may run alongside development under plan.md revision 11. Freeze its measured
    executables and inputs outside work trees; record each batch and its overlapping load, failures, interruptions
    and remaining coverage. Its timings and ratios are report only and do not block subsequent development. P9's
    formal measurement rules and all D-028 safety conditions still apply at their respective stages.
  - Changes go to the directory of the first file of the language in path order, among the files provemap indexes,
    whose directories every compared tool indexes: a file under a directory starting with `.` or named in CodeGraph's
    or graphify's ignore lists is passed over. Each run's line in `runs.jsonl` gives the directory, the file that chose
    it and, if the first file was passed over, that file and why.
  - The five files of five-file are added together, untimed, and all of them must be reflected before the timed save.
  - The one-second pause also comes before an excluded change.
  - A set-up that is not reflected within 60 s is recorded as that kind failing, and the tool is restarted.
  - Output from graphify that says "Rebuild failed" (or that a rebuild exceeded its limit, or a Python thread died)
    counts as its watching stopped: the change fails and graphify is restarted.
  - provemap's initial-index time runs from its process start to its "indexed" line, since one process indexes and
    then watches.
  - The harness's own file operations (writing, renaming and deleting the files it generates, copying the corpus) are
    retried every 10 ms for up to 2 s while they fail with a sharing or lock violation (Windows errors 32 and 33, a tool
    holding the file open without sharing it), and t0 is taken when the operation finally succeeds; each change's
    `fs_retries` counts the retries. An operation still failing then is recorded as a `harness-failed` change, which
    voids a session, and the tool is restarted as after a failed change. During a tool's start (the copy, or the
    warm-up's write or delete) it ends that tool's run on that corpus with the end `harness-failed`, and it voids a
    session too. When any harness failure occurred, `summary.txt` says `VOID: harness failure` and lists them; it
    also lists every run that ended before its last cycle, with why.
  - A five-file change whose timed save was reflected stays ok when the removal of its five files is not reflected
    within 60 s; the removal is recorded in the change's `cleanup` field, the tool is restarted, and `summary.txt`
    counts such removals per corpus and tool.
  - A corpus and kind has no verdict (`no verdict` in `summary.txt`, never a ratio over the other tools) when
    provemap or a compared tool (selected, and not excluded for that language and kind) has no ok change there.
  - `--out` must lie under `%LOCALAPPDATA%\provemap-eval\` (condition 6) and outside any git work tree; the command
    stops when git cannot be started for that check.
  - Once a tool attempt has stopped and its samplers report none of its processes left, the harness copies the `*.log`
    files of its home (up to 16 MiB each) into the attempt's `home-logs` directory and deletes the home (its `HOME`,
    `TEMP`, `APPDATA` and `LOCALAPPDATA`), with the same sharing-violation retries. Its line in `runs.jsonl` records
    the logs copied and whether the home was deleted; a home that was not deleted is listed in `summary.txt`.
  The operator takes condition 7's snapshots before and after every probe and session run.
- Nothing is installed in TypeScript corpora (owner decision, 0001-poc status.md Log 2026-12-05): the oracle and
  provemap read the fetched tree only, and imports of packages get no answer in the corpus.
- T-SQL corpora are deployed only to a fresh SQL Server LocalDB instance that is deleted afterwards. A batch is
  deployed only if every statement in it is `CREATE` or `ALTER` of a schema, type, table, view, function, procedure,
  index, sequence or synonym, a DML trigger on a table, or a `SET` option; this is decided by the oracle runner, never
  by whether provemap parses the batch. A corpus with more than 10% skipped batches is not used.
- Oracle outputs are committed as golden files with tool versions and SHA-256 sums.
