# Development

How changes are built, reviewed and merged, and how evaluation corpora and oracles are run.
The sections that [AGENTS.md](../AGENTS.md) names bind like it. Where it states in short a rule that is given in full
here, the stricter reading holds; otherwise AGENTS.md takes precedence.

## Commands

The workspace has the crates `provemap-engine`, `provemap` and the development tool `provemap-eval`. Run from the
repository root on Windows before pushing:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check licenses sources
cargo deny --workspace --exclude provemap-eval check bans
pwsh -NoProfile -File scripts/check-git-revs.ps1
pwsh -NoProfile -File scripts/check-test-tiers.ps1
```

`ci` holds the marks of the question suite of change 0003 (`eval/questions/README.md`) to their record (job `questions`,
"CI"); the cost figures are not a CI gate. A local run of either needs local clones of the three other trees and a release
build of `provemap`. Each tree is a full clone of its pinned commit, never stripped as a fetched corpus is, so files such
as `AGENTS.md` are part of what is asked; a tree that `eval/corpora.toml` holds out is refused. Nothing of a tree is built
or run.

```sh
cargo run -p provemap-eval --locked -- questions --bin target/release/provemap.exe --repo provemap=. --repo codegraph=<clone> --repo graphify=<clone> --repo spannercg=<clone>
cargo run -p provemap-eval --locked -- cost --bin target/release/provemap.exe --repo provemap=. --repo codegraph=<clone>
```

The `cargo deny ... bans` command applies the network-crate bans to the product crates only. `cargo test --workspace --locked` is
kept to about 2 minutes on the development machine (the time-budget rule in "Test tiers"). Pushes are checked against the whole
pull-request tier; what runs where is in "Test tiers" and "CI".

## Changes

- A change's folder `docs/changes/<id>/` holds `intent.md`, `spec.md`, `plan.md` and `status.md`; AGENTS.md says how
  `status.md` is used.
- One branch per task and a pull request into `main`. The proof goes in the pull-request description; no status log is
  written per pull request.
- Registry dependencies, transitive ones included, use versions published at least 7 days before they are added or
  bumped; `Cargo.lock` (committed) fixes the exact versions; git dependencies are pinned by the full commit SHA of a
  release tag.
- One pull request may upgrade several, listing each old and new version in its description. A pull request that changes
  `Cargo.lock` lists every new or changed package with its publication date.

## Review and merge

1. One independent review is required when the pull request changes the store, the linker, answers, the MCP surface,
   path safety, dependencies or a gate; other pull requests need none. A read-only reviewer agent that did not write the
   change checks it against AGENTS.md and, when it belongs to a change, that change's records.
2. The reviewer's report is posted verbatim, unedited by the author, as a pull-request comment headed
   `Reviewer report`, naming the head commit SHA it
   reviewed and listing each finding with its resolution. Comments from accounts other than the repository owner's
   do not count.
3. The pull request is ready when the nightly gate (step 5) allows the merge and, where a review is required, the latest
   `Reviewer report` names the current head SHA and ends with `0 open findings`. Who may merge it is under "Who merges"
   below. A merge uses `gh pr merge --merge --match-head-commit <sha>`, so that a later push is not merged unseen.
4. Before each push, run the pre-push commands of "Commands" and `git fetch`, check that
   `git diff --stat origin/main...HEAD` shows only intended files, and scan the diff for secrets and host paths with a
   search that prints only file and line, never the matched text.
5. **Nightly gate.** A nightly failure blocks the next merge (0002 spec B11) until it is fixed or the owner decides. A green `ci`
   does not carry this, because a nightly can fail after `ci` finished: immediately before the merge command, run
   `pwsh -NoProfile -File scripts/nightly-gate.ps1` (it reads the runs of `nightly.yml` on `main` with `gh`). The merge
   may go ahead only when
   - it prints `CLEAR`; or
   - (fix) the gate is `BLOCKED` by an outstanding failure, and a nightly run dispatched on the pull request's branch
     (`gh workflow run nightly.yml --ref <branch>`) after that failure succeeded at the pull request's current head, and
     that head contains the current `origin/main` (`git fetch`, then `git merge-base --is-ancestor origin/main HEAD`;
     read the run with `gh run list --workflow nightly.yml --branch <branch> --json databaseId,conclusion,headSha,createdAt,url`); or
   - (owner) the owner decided: the owner's own words in the current session name the failed run and the pull request, and
     are quoted with the date in a pull-request comment, as a merge approval is. A file in the pull request is not that
     decision.

   The gate's rule: an outstanding failure is the most recent completed nightly run on `main` whose conclusion is not
   `success`, when no successful nightly run on `main` created after it ran at a different head commit (a pass on unchanged
   inputs does not clear it). It reads the whole completed history of `nightly.yml` on `main`, page by page without a server-side filter (GitHub
   caps filtered lists at 1,000 results), so an old failure stays visible however many runs followed it; when that history cannot be read the gate is `BLOCKED`. It is also `BLOCKED` when
   no completed run exists on `main` or the latest is older than 72 hours. Nothing else is read. After a fix merges, dispatch
   nightly on `main` once (`gh workflow run nightly.yml --ref main`).

   **First installation.** The pull request that adds `nightly.yml` meets the gate with no nightly workflow on `main` and an
   empty history, which the gate reports as `BLOCKED`, and there is no failed run to name. That one pull request merges only
   under the owner's approval naming it and its head commit, given as the owner's decision for the empty-history state and quoted
   in a pull-request comment like a merge approval. Right after it merges, dispatch nightly on `main`
   (`gh workflow run nightly.yml --ref main`); once that run has completed successfully the gate applies as above. An empty
   history never clears the gate for any other pull request.

**Who merges.** An agent may merge its own pull request only when all of these hold: `main` has branch protection that
requires the `ci` check and is enforced for administrators (`gh api repos/wotjr1649/provemap/branches/main/protection`:
`enforce_admins.enabled` is true and `ci` is among the required status checks; any other response, including 404 or
403, means no protection); `ci` passed on the current head commit; a required review names that head commit and left no
open finding; `scripts/nightly-gate.ps1` (step 5) prints `CLEAR` at the merge; and nothing in the pull request needs the
owner. Otherwise the owner approves the merge, and `ci` must still pass once it exists.

**What needs the owner.** The owner's approval is needed to merge a pull request that touches any of these, whatever the
checks and review say: `.github/`, `deny.toml`, `clippy.toml`, `.cargo/`, `rust-toolchain.toml`, `.gitignore`,
`.gitattributes`, any `Cargo.toml`, `Cargo.lock`, build scripts, `plugin/`, `scripts/`, any `AGENTS.md` or `CLAUDE.md`,
`.claude/`, `.codex/`, `.mcp.json`, `LICENSE`, `NOTICE`, `docs/development.md`, `eval/corpora.toml`, approval entries
in `docs/STATUS.md` or a `status.md`, and **gates**, wherever they are: goldens, expected answers, limits, and the code
that runs and scores them. That includes `eval/goldens/`, `eval/fixtures/`, `eval/questions/`, `eval/kinds.toml`, the
gate commands of `provemap-eval`, the limits in a change's `spec.md`, and the equality checks in
`crates/provemap-engine/tests/`: the seeded and matrix lanes (`conformance_*seeded.rs`, `conformance_matrix*.rs`),
`conformance/b5.rs`, and the operations, seeds and `MustFail` tables they use from `conformance/`. Other documents,
evaluation code and tests, `conformance_rows.rs` and `conformance/rows.rs` among them, need none: a pinned value in an
ordinary test is not a gate, though no test is loosened to make it pass.

**Recording an approval.** What counts as one is in AGENTS.md. Quote it with the date and head SHA in a pull-request
comment before any handoff entry about it. An approval of specific settings counts only when `docs/STATUS.md` on
`main` records it with the owner's words, the date and the settings named.

## Tools

Tools agents may run besides provemap's own code, with where their version is recorded (in the golden file headers or
the change's `status.md`). Agents may build and run provemap's own code and tests, its pinned toolchain and
dependencies, git, gh, and the tools this file lists, at the version and from the source it records (npm ones installed
with `--ignore-scripts`).

| Tool | Source | Use |
|---|---|---|
| Rust toolchain from `rust-toolchain.toml`, MSVC build tools, git, gh | official installers | build, test, repository work |
| PowerShell 7 (`pwsh`) | official installer | the scripts in `scripts/` |
| `cargo-deny` in CI | official release asset `cargo-deny-0.22.1-x86_64-pc-windows-msvc.tar.gz` (release `0.22.1`, published 2026-11-24), SHA-256 `b8d7e473f54c328cc528ef8aea221c40b5ccac3d63844aa056f86ed0886800a2` taken from the release's API metadata and pinned in `ci.yml` (upstream publishes no attestation) | licence, source and ban checks |
| `cargo-deny` locally, `cargo-about` | `cargo install --locked --version <pinned>` (`cargo-deny` 0.22.1) | licence and notices checks |
| rust-analyzer | official GitHub release, pinned tag | Rust oracle |
| TypeScript 7 `tsc` | npm `typescript` at a pinned version, `--ignore-scripts` | TypeScript oracle |
| .NET SDK, SQL Server Express LocalDB, the runner in `eval/oracles/` | official installers; NuGet lock file | T-SQL oracle |
| `dumpbin` | MSVC developer environment | binary dependency check |
| GitHub Linguist data (`languages.yml`, `heuristics.yml`, `generic.yml`, `LICENSE`) | `gh api` at the pinned commit of `crates/provemap-engine/data/linguist/PIN.toml` (v9.8.1, commit `c09135bc6c34671e03daa576b228b2f8863ab44d`, MIT), read as data by the converter in `crates/provemap-engine/tests/detect/convert.rs`, never executed | language detection table; development and the bump procedure only ("Linguist data") |
| `curl.exe` built into Windows (`%SystemRoot%\System32\curl.exe`) | ships with Windows | GET requests to `https://crates.io/api/v1/` only, for publication dates; version recorded in the change's `status.md` |

Tools not in this table are not run, and no other third-party code or binary either (corpus content, other downloaded
tools, package install scripts, SQL from a corpus), except comparison and evaluation tools under "Comparison and
evaluation tools" and what this file allows for reviewed corpora: this machine holds the owner's credentials and other
projects (D-028). Tools installed with `cargo install` or npm follow the same 7-day version rule as dependencies.

When isolation is needed, use only Microsoft Execution Containers (MXC); never Windows Sandbox or a virtual machine.
Comparison and evaluation tools run under their conditions need none. MXC is a development and evaluation harness, never
part of the product, usable only after the owner says this machine supports it and a trial run of MXC on a harmless
command succeeds; until then, do not run what would need it. Inside MXC, run only what an approved plan or the owner
allows.

## Linguist data

The language detector's facts are GitHub Linguist's data files, vendored unchanged in `crates/provemap-engine/data/linguist/`
and pinned by `PIN.toml` (tag, commit, and per file the blob, bytes and SHA-256); `src/detect/table.rs`, `ambiguity.md` and the
id registry `ids.json` are generated from them by the converter in `tests/detect/convert.rs` and committed. Nothing from the
Linguist repository is executed, and the product reads no YAML. The test `table_equals_conversion` is the CI check that the
committed files equal the conversion.

A **data bump** is one pull request:

1. Pick a release at least 7 days old (`gh release list --repo github-linguist/linguist`) and resolve its tag to a commit
   (`gh api repos/github-linguist/linguist/git/ref/tags/<tag>`).
2. Fetch the four files by commit (`gh api -H "Accept: application/vnd.github.raw" "repos/github-linguist/linguist/contents/<path>?ref=<commit>"`),
   update `PIN.toml` and the constants copied by hand at the top of `tests/detect.rs`.
3. Run `PROVEMAP_BLESS_DETECT=1 cargo test --locked -p provemap-engine --test detect table_equals_conversion` (refused when `CI`
   is set). It regenerates `table.rs`, `ambiguity.md` and appends new language ids to `ids.json`; an id that collides with an
   existing one fails the conversion until a distinct id is written into `ids.json` by hand.
4. Bump `DETECTOR_VERSION` and append one line to `tests/fixtures/detect/versions.txt` (the version and the SHA-256 of
   `languages.yml`, `heuristics.yml`, `generic.yml` and `ids.json`); the test `data_bump_requires_a_version` fails otherwise.
5. Review the diff of the generated files and of the manifest's hand-written expectations, update the version line in `NOTICE`
   and the Tools row above.

A bump changes the engine identity: the next start reindexes each repository into a new directory. It is not scheduled: take
one only when a language a user needs is missing, a manifest case is wrong, or the evidence matrix shows a mislabel. **Stop and
escalate:** if two consecutive bumps change the label of more than 2 % of the files of the development corpora without an error
being fixed, or the heuristics cannot be kept compilable, merge no further bump, keep the last accepted pinned data and return a
new design to the owner. `THIRD_PARTY_NOTICES.md`,
generated from `Cargo.lock` when the first release is built, does not list data: the release step must add the Linguist entry
of `NOTICE`.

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
   `DO_NOT_TRACK=1` and the tool's own switches from (3), among which `CODEGRAPH_WATCH_DEBOUNCE_MS` counts (the
   owner's reading of 2026-12-07, `docs/STATUS.md`). No tokens, keys or credentials. Install and input paths are
   passed as arguments. Record the variable names, never their values.
6. **Commands and inputs:** only commands that index, sync and query, and a watcher or daemon the agent starts for the
   run, listening on loopback or a named pipe only. Never ones that install hooks, write host, editor or agent
   configuration, upgrade the tool, or send code to an LLM or another service; a tool whose useful mode needs one is
   compared in its local mode only, and the report says so. Inputs are copies under `%LOCALAPPDATA%\provemap-eval\` of
   development corpora as `fetch` leaves them, of this repository made by `git archive` and stripped as the fetcher
   strips corpora ("Corpora and oracles"), or of synthetic trees and scenario fixtures provemap's own code generates
   (its tests or `provemap-eval`). A corpus copy with files the harness generates added and removed, the corpus's own
   files untouched, is also an input (the owner's reading of 2026-12-07, `docs/STATUS.md`). Never held-out corpora or
   original checkouts, and never a corpus's dependencies or scripts. Outputs and logs go under
   `%LOCALAPPDATA%\provemap-eval\`, never into the repository; what a tool can only write into the throwaway directory
   is copied out if kept as evidence.
7. **Before and after:** before the install, snapshot running processes, listening ports, scheduled tasks, services,
   `Run` keys, the Startup folder, the user's environment and `PATH`, the repository's `git status` and the user's
   agent, editor, git and shell configuration. While a watcher or daemon runs, list the listening ports and record
   that each new one is on loopback. Afterwards stop every process the run started, compare the snapshot (nothing new
   may remain), keep the outputs as evidence and delete the throwaway directory.
8. **Record:** the request (1), tool, version, source, resolved dependencies, conditions and results, bound to the
   commit, inputs, versions and platform, in the change's `status.md` or the pull-request description, without host
   paths.

## CI

- The required check `ci` is the job `ci` of `.github/workflows/ci.yml`: it aggregates the Windows jobs `fmt-policy`
  (format, the prebuilt `cargo-deny` and its checks, the grammar revision check), `clippy`, `test-heavy` and `test-rest`
  (the whole workspace test run in two halves that run side by side, the tier-table check, the split check and the
  60-second report), `questions` (below) and `eval` (one leg each for `differential`, `mutation`,
  `differential-ts-a`, `differential-ts-b`, `mutation-ts-must-fail`, `mutation-ts-2`, `mutation-ts-6-a`, `mutation-ts-6-b`, `a1-rust` and `a1-typescript`), all on
  `windows-2025`. It passes only when every one of them succeeded (failure, cancelled and skipped all fail; a dropped
  job fails it). It also reports the time budget (below), which fails nothing. It keeps the job id `ci` with no `name:`
  and no matrix, so the check is named exactly `ci`. The job `linux` (ubuntu-24.04: build and tests) is informational
  and not part of `ci`.
- **Test split.** `scripts/run-tests.ps1` runs the pull-request test run in two halves, the parallel jobs `test-heavy`
  and `test-rest` (spec B11 measures wall time, so jobs that run side by side count once). `test-heavy` runs the
  integration-test targets named in the script's `$heavy` list (`conformance_mixed_seeded`,
  `conformance_mixed_tier1_seeded`, `conformance_matrix`, `conformance_matrix_tier1`, `conformance_matrix_mixed`,
  `differential`, `conformance_seeded`: the engine's seeded, matrix and differential tests, which are not the slowest
  targets, so the halves need not finish together; the matrix and mixed seeded tests are split into binaries of at most
  four CPU-bound tests, which cargo runs one after another); `test-rest` runs
  every other test target, the unit tests of the library and the binaries, and the doc tests, computed from `cargo
  metadata`, so a new test target runs in `test-rest` and cannot be left out. Both halves use `--workspace --locked` and
  then apply the 60-second report to their own log. `test-rest` also runs `scripts/run-tests.ps1 -Verify`, which lists
  every test of each half and of `cargo test --workspace --locked` and fails when a test is in neither half, in both, or
  only in a half; and the tier-table check. Moving a target between the halves changes `$heavy` and is a change to
  `scripts/` and `.github/` (owner approval); it moves no test out of the pull-request tier. `test-heavy` only restores
  the cargo cache; `test-rest` saves it on a push to `main`.
- Workflows pin actions by commit SHA (official actions only: checkout and cache, each from a release at least 7 days old), use `permissions: contents: read` (the
  job `ci` adds `actions: read` to read its own run's job times), check out with `persist-credentials: false`, never use
  `pull_request_target` or `workflow_run` with a pull-request checkout, and never open pull requests.
- CI never runs oracles; it compares against committed golden files.
- The job `questions` (owner, 2026-12-26) builds `provemap` and `provemap-eval` in release, fetches the four trees of
  `eval/questions` without history (URL and commit from each question file) into the runner's temporary directory and runs
  `provemap-eval questions --not-worse-than eval/questions/floor.toml`. Nothing of a tree is built or run. It fails when a
  recorded or added question scores below the record (correct, partial, none, wrong, from best to worst) or is in only one
  of the record and the run, and when the questions are not the 31 recorded and at least 12 added of spec G1; unseen
  questions are not in it. A rise passes and says to renew the record
  (`eval/questions/README.md`). The record is a gate: a pull request that changes it needs the owner's approval, and no
  mark is lowered in it without that.
- The `eval` legs build `provemap-eval` in release and fetch what they need into the runner's temporary directory:
  `differential` runs `differential-rust rust-crawdad --seeds 50` (spec A2) and `mutation` runs `--mutation --seeds 100`
  (with each invalidation rule disabled in turn, some seed must fail), both on rust-crawdad and its `alt_commit`;
  `differential-ts-a` and `differential-ts-b` run `differential-typescript typescript-tsyringe --first F --seeds 50` with F = 0 and
  50 (spec B4: 87 files, 63 of them sources; the corpus is a development corpus and has no `alt_commit`); the four
  `mutation-ts-*` legs run the TypeScript column of the matrix of architecture §11 on it (a rule that must fail some seed
  does, a redundant rule stays silent over all 100 seeds): `mutation-ts-must-fail` runs `--mutation --rule R --seeds 100`
  for rules 1, 3, 4 and 5, one after the other, and `mutation-ts-2` runs it for rule 2, which first fails at seed 41 (each
  must-fail rule stops at the first seed that fails); the asserted-silent rule 6 runs its 100 seeds as two legs of 50 (`mutation-ts-6-a` and `mutation-ts-6-b`: `--rule 6 --first 0
  --seeds 50` and `--first 50 --seeds 50`; split by seed range, owner item 13 of the S4 decisions). By the owner's
  decision of 2026-12-23 rule 2 must fail, and the comparison with every rule on runs 100 seeds, so that every seed rule 2
  ran as a redundant rule is still checked for equality;
  `a1-rust` and `a1-typescript` fetch the development corpora of their language (every non-held-out corpus of
  `eval/corpora.toml` for it except the trees of the question suite, which have no goldens; the lists are in `ci.yml`
  and a pull request that lists a new development corpus adds it there) and run spec A1 on them against the committed goldens; the command exits non-zero when a gate fails.
- **Time budget (spec B11).** A `ci` run's whole required workload, setup included, has a budget of 600 s. By the
  owner's decision of 2026-12-22, which replaces the time limit of 0002 B11, the time is reported and going over it
  fails nothing. The clock runs from the earliest `started_at` of the run's required jobs (every job except `linux` and
  `ci`; the jobs of all attempts are listed, so a re-run of failed jobs keeps the first attempt's start) to the last
  step of `ci`, which writes a warning when that elapsed time plus 15 s (the job's completion) exceeds 600 s, or when
  the time cannot be measured; late-starting jobs count, queue time before a job starts is only reported. Its step
  summary lists each job's queue and run seconds. The person merging reads the completed run's total from the API (`gh
  api repos/wotjr1649/provemap/actions/runs/<id>/jobs?filter=all`: earliest required `started_at` to the `ci` job's
  `completed_at`) and records it in the pull request, also when it is over 600 s. A run is never re-run for time.
- **Cache.** Cargo's registry index and cache, the git database and `target` are restored by `actions/cache/restore` on
  every run and saved by `actions/cache/save` only on a push to `main` (never by a pull request) and only when the key
  was not found (`questions` saves none: it restores what the `differential` leg of `eval` saves); keys name the job
  group, the runner image and the hash of `rust-toolchain.toml`, `Cargo.lock` and `.cargo/config.toml`. The test cache
  holds the build results of external dependencies only: before its save `test-rest` runs `cargo clean -p` for the three
  workspace packages, and when that fails it saves nothing and the job's result is unchanged. Cargo checks its own
  fingerprints, and every command still runs on a hit. The first run of a new workflow is cold; the budget is judged on
  cold runs.
- **cargo-deny** is installed from the official release asset recorded in "Tools", verified against the pinned SHA-256
  before it is extracted; there is no fallback to another version or source. A new version follows the 7-day rule and
  records its digest.
- **Nightly.** `.github/workflows/nightly.yml` (daily and on `workflow_dispatch`, on `windows-2025`, 60-minute limit) runs
  `cargo test --release --locked --workspace -- --ignored`; it restores and saves no cache. Its failures block the next
  merge through the gate in "Review and merge".

## Test tiers

Every test and obligation is in exactly one tier. **PR** is the required `ci`, on every pull request and push to `main`;
**NIGHTLY** is `nightly.yml`, scheduled and by dispatch; **ACC** is the acceptance tier, run by hand at an exact head (below);
**INFO** is a check that is not required.

Rules (owner decisions of 2026-12-11 and spec B11):

1. No obligation leaves the PR tier without the owner's approval recorded in the change's `status.md` (B11). The PR tier keeps
   every check, seed count and mutation test; nightly only adds.
2. The PR tier's budget is 600 s (see "CI"; reported, not enforced); `cargo test --workspace --locked` stays at about 2
   minutes locally. A **new** stress or observation test that runs over 60 s is written `#[ignore = "nightly:
   <reason>"]` and gets a NIGHTLY row from the start. An **existing** PR test that crosses 60 s (libtest's "has been
   running for over 60 seconds") is named in a warning of its test job (`test-heavy` or `test-rest`), which does not
   fail for it, and stays in the PR tier: moving a test to another tier needs the owner's approval recorded in
   `status.md`. Both time limits are reported only, by the owner's decision of 2026-12-22, which replaces the time
   limits of 0002 B11 and of the test tiers.
3. `scripts/check-test-tiers.ps1` (run by the `test-rest` job) fails when a Cargo test target or an `#[ignore]` test has no row in
   the table below, when a row names neither, when an ignored test's row is not NIGHTLY, or when a row lacks a tier, a
   command or a criterion. It proves that the inventory is covered. It never authorises moving a test or gate to another
   tier: that is rule 1.
4. A row's key is `<package>:lib`, `<package>:bin/<name>`, `<package>:test/<name>` or `<package>:doc` for a Cargo target, that key
   plus `::<test name>` for an ignored test, and a plain word for a command or check. A target without tests says
   `none (no tests)` as its criterion.

| Key | Tier | Trigger | Command | Carries | Note |
|---|---|---|---|---|---|
| `fmt` | PR | every pull request and push | `cargo fmt --all --check` | hygiene | job `fmt-policy` |
| `clippy` | PR | same | `cargo clippy --workspace --all-targets --locked -- -D warnings` | hygiene | job `clippy` |
| `deny-licences-sources` | PR | same | `cargo deny check licenses sources` | 0001 A11 | job `fmt-policy` |
| `deny-bans` | PR | same | `cargo deny --workspace --exclude provemap-eval check bans` | 0001 A11; no network crates in the product | job `fmt-policy` |
| `git-revs` | PR | same | `pwsh -NoProfile -File scripts/check-git-revs.ps1` | 0001 A11 (grammar git revisions) | job `fmt-policy` |
| `questions` | PR | same | `provemap-eval questions --not-worse-than eval/questions/floor.toml` with `--bin` and a `--repo` for each tree | 0003 G1 (no recorded or added question scores below the record; owner, 2026-12-26) | job `questions` |
| `tier-table` | PR | same | `pwsh -NoProfile -File scripts/check-test-tiers.ps1` | 0002 B11 (inventory covered) | job `test-rest` |
| `test-split` | PR | same | `pwsh -NoProfile -File scripts/run-tests.ps1 -Verify` | 0002 B11 (the two test jobs together run every test once) | job `test-rest` |
| `provemap-engine:lib` | PR | same | `cargo test --workspace --locked` | engine unit tests, and the query-plan guard of the partition-row check (I7: primary-key seeks, no fact-table scan). It also has seven real-transition checks of the watch loop's periodic deadline and deferred BUSY paths, driven by explicit instants and no sleeps (0002 O5 retry coverage) | the ignored test has a NIGHTLY row below |
| `provemap-engine:test/confine` | PR | same | same | 0001 A10 (confined module, each caller) | |
| `provemap-engine:test/data_location` | PR | same | same | 0002 B10 (data location: default-mode placement, pin, initialization protocol, owner record, placed writer and reader; Windows) | |
| `provemap-engine:test/detect` | PR | same | same | 0002 B1, S5: the pinned Linguist data, its exact-shape reader and converter, the committed table and its independent check (D1–D9); the detector against the hand-written manifest (T1–T7b); the assigned language in the graph, the tier guard and the O-5 locked-file contract (T8–T16, T20a, T22); the language status (`store::language_status`, `detect::LANGUAGES`): counts, kinds and tiers against the manifest, versions, partition sets, tier-0 and tier-2 resolution, both data placements, `\\?\` roots, the four settings, corrupt metadata, identity unchanged (T17–T26); 0002 S5 follow-up (partition record and row integrity, design revision 3): a lost partition record on a published graph in the status and for every writer, a loss during an attempt refused at commit, the explicit rebuild equal to a fresh build, rows that contradict the stored set refused by the reader and by the writer (V1, V2), repeated partition names (I1–I6, with I2b) | |
| `provemap-engine:test/differential` | PR | same | same | 0001 A2 on the toy extractor and its invalidator mutation test; the same on the toy pair under dispatch (0002 S4: `mixed_toy_incremental_equals_full`, 50 seeds, and `mixed_toy_mutation`: rules 1 and 2 fail a seed, rule 6 is silent) | run in parallel |
| `provemap-engine:test/exclusion` | PR | same | same | 0002 B10(b) (the data directory `.provemap` is never indexed, scanned, classified or read by path) | b2 and b4 Windows only |
| `provemap-engine:test/failure` | PR | same | same | 0001 O-5 failure isolation (architecture §13). It also has one BUSY-rollback recovery check with a reader holding the old snapshot across the recovery commit, then equality with a full rebuild (0002 O5 retry coverage). The threaded periodic-deadline check keeps its 550 ms observation and old assertions and also fails a run those accept unless its fresh-start, ordinary-selection, injected-pause, reset, recovery, poll and final-snapshot evidence holds; four tests judge fabricated records through the same report path (0002 O5 verification, design 263) | |
| `provemap-engine:test/git_index` | PR | same | same | 0002 B10(b) (git index reader: SHA-1, grammar, limits, real indexes of versions 2–4 and git's extensions, linear work on adversarial names) | the largest builds a 64 MB index (about 6 s) |
| `provemap-engine:test/in_repository` | PR | same | same | 0002 B10(b) (in-repository data location: index-gated creation, `GIT_*` refusal, gitdir files and worktrees, container and sibling admission, hand-over; Windows; uses the git command line) | |
| `provemap-engine:test/index` | PR | same | same | full and incremental indexing, `fresh_paths` (0001 P2); language of indexed rows (0002 S4; a path no extractor owns carries the detector's label, S5) | |
| `provemap-engine:test/conformance_rows` | PR | same | same | 0002 S4 PR 4a: the runner rows 1 to 5 (parse, extract, resolve, composition, partitions alone) and the S7 query row, for Rust, TypeScript, Markdown, Python, Go, Java and JavaScript adapters on hand-written fixtures and the mixed fixtures; B5 `b5_rebuild_identity` (Windows; fixture part, on `mixed` and on `mixed-tier1` with Go, Java, JavaScript and Python) | |
| `provemap-engine:test/conformance_seeded` | PR | same | same | 0002 S4 PR 4a: B4 on the Rust, TypeScript, Markdown, Python, Go, Java and JavaScript fixtures (`*_incremental_equals_full`, 50 seeds each, every operation checked against a fresh full build made through the shared empty-store helper) | |
| `provemap-engine:test/conformance_mixed_seeded` | PR | same | same | 0002 S4 PR 4a: B2(d), B4 on the mixed fixture (`mixed_incremental_equals_full`, 50 seeds, three languages in one script; `mixed_js_incremental_equals_full`, 50 seeds on the JavaScript transition fixture); one of two binaries of the mixed seeded lane (owner item 11 of the S4 decisions: the 60 s rule) | |
| `provemap-engine:test/conformance_mixed_tier1_seeded` | PR | same | same | B4 on the expanding mixed fixture (`mixed_tier1_incremental_equals_full`, 50 seeds, Go, Java, JavaScript and Python as the fourth to seventh); alone in its binary because it is the longest conformance test (split from `conformance_mixed_seeded`, 60 s rule, B11) | |
| `provemap-engine:test/conformance_matrix` | PR | same | same | 0002 S4 PR 4a: the mutation matrix as data (`*_mutation_matrix`, owner Q6) on the Rust, TypeScript and Markdown fixtures and the mixed fixture | |
| `provemap-engine:test/conformance_matrix_tier1` | PR | same | same | the mutation matrix on the Python, Go, Java and JavaScript fixtures (split from `conformance_matrix`, 60 s rule, B11) | |
| `provemap-engine:test/conformance_matrix_mixed` | PR | same | same | the mutation matrix on the mixed-tier1 fixture, and on `mixed-js` with rule 7 (the `shares` scope filter and name set of the JavaScript transition) switched off, which must fail a seed (split from `conformance_matrix`, 60 s rule, B11) | |
| `provemap-engine:test/markdown` | PR | same | same | S6 P7 synthetic labels and drift, incremental/full equality, reclassification, silent sites and O5 | Windows locked input included |
| `markdown-replay` | ACC | S6, after local input approval | `provemap-eval markdown-replay` | Real P7 labels and directed healthy controls, full and incremental comparison | offline, see below |
| `provemap-engine:test/mixed` | PR | same | same | 0002 B2 (cross-language negatives N1–N11 on a test-local composite extractor; source scan of resolver queries); 0002 S4 PR 3 (dispatch, per-partition reach with the `resolved_by_partition` counter and N12, `walk_inputs` per partition and its TypeScript projection, `meta.partitions`, ancestor `node_modules` through `Dispatch` and the composite, engine-wide O-5 scope on mixed locked inputs) | Windows-only cases included |
| `provemap-engine:test/rust` | PR | same | same | 0001 A5; Rust binder and A1 regressions | |
| `provemap-engine:test/smoke` | PR | same | same | pinned parsers (0001 P0, A11) | |
| `provemap-engine:test/store` | PR | same | same | 0001 A4(a) and (c) in process; storage contracts (architecture §2, §5, §11); language columns, engine identity and its version guard (0002 S4); a file no language owns has a label and no facts (0002 S5), document target integrity (S6); the Python, Go and Java extractors and resolvers in the identity (Tier 1) | |
| `provemap-engine:test/tier1` | PR | same | same | 0002 Tier 1 contract (`docs/changes/0002-multilang/tier1-adapter.md`): the shared static-query adapter, Python, Go and Java: tier and partitions, pins and the spec digest, `Cargo.lock` one source, the target guard and its mutant, no `Status::Resolved` under `tier1/`, Markdown links and `path#Name` (`not_extracted`), collisions across Rust, TypeScript, Python, Go, Java and Markdown, out-of-contract constructs, qualifiers, the more-than-10 rule, deep nesting, the F1 broken fixture, edits and repair equal to a full rebuild, `status` and the relation queries; for Go and Java the type kinds, receiver and package names, `extends` and `implements` by kind, the doc-comment duplicate check, the Java `permits` list | |
| `provemap-engine:test/tier1_javascript` | PR | same | same | 0002 Tier 1 contract, `javascript` row: tier and partitions, ownership by the detector (content-decided extensions stay unowned), the pin, tags BLAKE3, spec digest and versions, `Cargo.lock` one source, the query predicates, the site and target guards and their mutants, Markdown links and `path#Name`, kinds and qualified names, `new a.B()` and receiver chains, constructs outside the contract, the more-than-10 rule, deep nesting, the F1 broken fixture and the swallowing error, edits equal to a full rebuild, `explore`, `relations` and `status` | |
| `provemap-engine:test/javascript_transition` | PR | same | same | 0002 Tier 1 contract, "JavaScript ownership transition": at most one member claims a manifest path, `shares(p)` implies another member owns `p`, `status` counts `.js .jsx .mjs .cjs` under `javascript`, the side inputs the JavaScript extractor emits, the TypeScript-partition edges of `mixed-js` equal `expected-typescript-edges.txt` after the build and after each edit (incremental and full; one line re-recorded by the owner's decision of 2026-12-18), no TypeScript edge targets a JavaScript symbol, and a specifier or import involving a `.es6` or `.jsm` file changes no TypeScript answer (review F1) | |
| `provemap-engine:test/typescript` | PR | same | same | TypeScript binder; one regression per wrong `resolved` kind A1 found | |
| `provemap-engine:test/wal_observation` | PR | same | same | 0001 A4(a), WAL below 256 MiB | |
| `provemap-engine:test/watch` | PR | same | same | change detection (architecture §4); 0001 A3 contracts | the ignored tests have NIGHTLY rows below |
| `provemap-engine:doc` | PR | same | same | none (no tests) | key kept so a first doc test needs no new row |
| `provemap:bin/provemap` | PR | same | same | CLI and protocol entry points | |
| `provemap:test/windows` | PR | same | same | S7 synthetic product runs with private temporary settings and local data, B6, A4(b) and A9 protocol coverage | Windows only |
| `provemap-eval:bin/provemap-eval` | PR | same | same | evaluation tooling; the committed goldens match `eval/goldens/SHA256SUMS`; the allow-list validator (Markdown language, history pairs, cross-entry rules, `corpora/history_tests.rs`); `fetch --pin` and `history-replay` in process (`history/tests.rs`: planning refusals before any network call, staged retrieval with an exclusive target claim, the private replay root, limits, failure injection through seams, exact output grammar; 0002 S6A.2, synthetic inputs only); the test-only integrity checks of the P7 heading reference (`heading_reference.rs`, 0002 S6, P7) | tests that need a real directory link make a junction, which needs no privilege |
| `provemap-eval:test/a1_exit` | PR | same | same | 0001 A1 command exit code and kept mismatches; a fixture root is a new directory even when an earlier process left one of a reused name | |
| `provemap-eval:test/corpus_roles` | PR | same | same | held-out fetch refusals (legacy and Markdown) and the load refusal of history on a held-out corpus (through `fetch` only); language and role guards of the evaluation commands (golden, a1, edit-cost, differential, freshness session), legacy and Markdown, `fetch` of a development Markdown corpus is not refused and not tested here; the `golden-typescript` check of every id before tsc starts; the inventory of CLI commands (it proves command names only, not behaviour); `fetch --pin` and `history-replay` refuse before any fetch (every pin of the list has a local tree, so a regressed guard stops at the offline digest check); `--pin` and `--alt` exclude each other; the TypeScript mutation run exits non-zero when a must-fail rule switch fails no seed; offline, on synthetic lists (0002 S6A.1, S6A.2) | launches only the built `provemap-eval`, with absent absolute tool paths |
| `provemap-eval:test/history_replay` | PR | same | same | `fetch --pin` and `history-replay` as users run them: a cache holding a tree for every pin, so no row can reach the network; exact stdout, exit codes and file-system effects of refusals, replays, kept roots and failures; the fixture-name look-up (0002 S6A.2) | Windows-only cases included; launches only the built `provemap-eval`, with a cleared environment |
| `a2-rust` | PR | same | job `eval`, leg `differential`: `provemap-eval differential-rust rust-crawdad --seeds 50` | 0001 A2 on the Rust extractor; 0002 B4 (Rust, 50 seeds) | release build and fetched corpus |
| `a2-rust-mutation` | PR | same | job `eval`, leg `mutation`: `provemap-eval differential-rust rust-crawdad --mutation --seeds 100` | 0001 A2 invalidator mutation test; 0002 B4 | |
| `a2-typescript` | PR | same | job `eval`, legs `differential-ts-a` and `differential-ts-b`: `provemap-eval differential-typescript typescript-tsyringe --first F --seeds 50`, F = 0 and 50 | 0002 B4 (TypeScript, 100 seeds on a development corpus of 87 files) | release build and fetched corpus |
| `a2-typescript-mutation` | PR | same | job `eval`, legs `mutation-ts-must-fail` (`--mutation --rule R --seeds 100` for R in 1, 3, 4, 5), `mutation-ts-2` (`--mutation --rule 2 --seeds 100`), `mutation-ts-6-a` and `mutation-ts-6-b` (`provemap-eval differential-typescript typescript-tsyringe --mutation --rule 6 --first F --seeds 50`, F = 0 and 50) | 0002 B4, the TypeScript column of the matrix in architecture §11 (owner decision Q6) | |
| `a1-rust-dev` | PR | same | job `eval`, leg `a1-rust`: `provemap-eval a1-rust <the 12 Rust development corpora>` | 0001 A1, development part, Rust | exit code is the gate |
| `a1-typescript-dev` | PR | same | job `eval`, leg `a1-typescript`: `provemap-eval a1-typescript <the 10 TypeScript development corpora>` | 0001 A1, development part, TypeScript | exit code is the gate |
| `linux` | INFO | same | job `linux`: `cargo build --workspace --all-targets --locked`, `cargo test --workspace --locked` | portability only | not part of `ci` |
| `provemap-engine:lib::index::tests::parse_callback_cost` | NIGHTLY | schedule and dispatch | `cargo test --release --locked --workspace -- --ignored` | diagnostic: parse callback cost (0001 O-5) | about 5 s |
| `provemap-engine:test/watch::latency_spike_5000_files` | NIGHTLY | same | same | 0001 A3 development diagnostic (5,000 files, 200 saves) | about 80 s locally |
| `provemap-engine:test/watch::save_patterns` | NIGHTLY | same | same | save-pattern and event-shape observation (architecture §4) | about 410 s locally |
| `acc-pr-tier` | ACC | exact head, before an acceptance claim | every PR-tier command above | all PR-tier rows at that head | |
| `acc-a2-1000` | ACC | same | `provemap-eval differential-rust <corpus> --seeds 1000`, `provemap-eval differential-typescript <corpus> --seeds 1000`, and each with `--mutation` | 0001 A2 and 0002 B4: 1,000 seeds per language on the full corpora | no corpora are chosen; S8 and S10, which were to register them, ended (`docs/STATUS.md`) |
| `acc-a1-dev` | ACC | same | the two A1 commands above | 0001 A1, development part, at that head | |
| `acc-ignored` | ACC | same | `cargo test --release --locked --workspace -- --ignored` | the NIGHTLY rows at that head (a nightly pass at another commit is not acceptance) | |
| `acc-a1-heldout` | ACC | the owner's approval in the session, once per language | not built: the `a1-*` commands refuse held-out corpora | 0001 A1 held-out | never in a schedule or a script; 0001 P9 and S10 ended, and 0003 G3 has its own held-out run |
| `acc-registered` | ACC | no step is left that registers a plan | per plan | 0002 B4 (1,000 seeds per language), B5 (the corpora part; its fixture part is `provemap-engine:test/conformance_rows`), B7 to B9, B13; comparison tools ("Comparison and evaluation tools") | S4 to S10 ended (`docs/STATUS.md`) and 0003 registers no measurement plans (D-051) |

Obligations still open, those without a test among them, are in `docs/STATUS.md`, "Open obligations" (remaining A8
scoring, A9 host acceptance and the release notices of A11 among them). The owner ended the remaining steps of 0001 and
0002 and the unmet criteria of their specs there on 2026-12-23, so no row is added for them. 0002 B11 is this section,
and 0002 B1 is covered by the `provemap-engine:test/detect` row.

**Acceptance commands** (exact head, on the development machine; `--locked` on every cargo command).
First `git fetch`, then require `git rev-parse HEAD` to print the head under acceptance and `git status --porcelain` to print
nothing. Then, outputs and logs kept under `%LOCALAPPDATA%\provemap-eval\acceptance\<head>\`:

1. the Commands above (fmt, clippy, tests, deny, `check-git-revs.ps1`, `check-test-tiers.ps1`);
2. `cargo build --release -p provemap-eval --locked`; `provemap-eval fetch <the development corpora>`;
3. `provemap-eval differential-rust <corpus> --seeds 1000` and `provemap-eval differential-typescript <corpus> --seeds 1000`,
   each also with `--mutation`, for the corresponding registered corpora. Run `provemap-eval markdown-replay` with
   the registered local development inputs. The paired replay is separate from the full-seed B4 requirement.
4. `provemap-eval a1-rust <ids>` and `provemap-eval a1-typescript <ids>` on the development corpora;
5. `cargo test --release --locked --workspace -- --ignored`.

Each command's line, exit code, seconds, the head, tool versions and platform go into the acceptance record (the change's
`status.md` or the pull request). A failing command ends acceptance at that head; its output is kept with its inputs and no
command is re-run until green. Held-out corpora are never fetched or run by these commands.

## Corpora and oracles

- `eval/corpora.toml` lists every corpus: repository URL, commit, tree digest (BLAKE3 over the sorted relative paths
  and file hashes after stripping), optional second commit and digest, licence, held-out flag, what it would execute
  (build scripts, proc macros, install scripts, CLR, triggers), files stripped, reviewer and review date. Only corpora
  listed in `eval/corpora.toml` on `main`, with an entry merged under the owner's approval, are used.
- The validator (`crates/provemap-eval/src/corpora.rs`) also admits language `markdown` and, under an entry of any
  language, real before/after commit pairs for the document-history evaluation (A8): `[[corpus.history.endpoint]]` (a
  further pinned commit with its own tree digest, licence, `executes`, `stripped`, reviewer and review date) and
  `[[corpus.history.pair]]` (`before` and `after`, full lowercase SHAs, each a pin of the same entry). Pairs have no
  id and are never an input of their own: the entry's id and held-out flag govern every pair under it, so history on a
  held-out entry is refused. A Markdown id is `markdown-` followed by the repository name (a trailing `.git` removed,
  lower-cased, `_` as `-`). An entry with language `markdown` or with history may not share a normalised repository
  or any pinned commit with another entry, and a case-only id clash with a Markdown id is refused; two legacy entries are
  compared as before. Only statically provable facts are checked (that a pair is a real, document-touching change is the
  reviewer's record); the validator never fetches or executes anything. Test: `corpora/history_tests.rs` and
  `tests/corpus_roles.rs`.
- `cargo run -p provemap-eval --locked -- fetch <id> --pin <commit>` retrieves one pinned commit of one listed development
  corpus (the entry's `commit`, its `alt_commit` or a `[[corpus.history.endpoint]]` commit). `--alt` with `--pin` is a usage
  error. Before any network call it refuses, with status 1 and no file written, more than one id, an unlisted id, a
  held-out id (`--held-out-approved` does not apply here), a commit that is not a full lowercase SHA pinned by the entry,
  an id that is not one safe directory name, and a `dest` or `dest/<id>` that exists and is not a plain directory (a link
  or reparse point). Those are the only path components it checks; it says nothing about what lies above `dest`. An absent
  target is downloaded into a private stage `.stage-<pid>-<nanos>-<n>` under `<dest>/<id>`, read back and verified against
  the listed tree digest from disk, claimed with one exclusive `create_dir`, filled with exclusive file creation and
  verified again; a present target is verified, never repaired or overwritten. Its two output lines are
  `list-sha256 <SHA-256 of the list file bytes>` and `<id>@<commit> digest <digest> files <n> verified`. A failure once the
  stage exists keeps the stage and names it in the error, and the tool never deletes what it did not create; a success
  removes only its own stage, so a failure to write the two lines after a successful retrieval is a non-zero exit with
  no stage left. There is no crash guarantee: an interrupted run can leave an empty directory or a stage, and every reader
  refuses an empty directory.
- `cargo run -p provemap-eval --locked -- history-replay <id>` takes the options `--corpora` and `--dest` after the
  subcommand and no other; the scratch directory is `std::env::temp_dir()` (TEMP, TMP or TMPDIR). It has no network code
  and starts no program. Before it creates anything it refuses, with status 1 and no `result` line, an unlisted or held-out
  id, an id without history pairs, an unsafe id, a pin whose tree is absent (`<id>@<commit> is not retrieved: run fetch <id>
  --pin <commit>`), a `dest`, `dest/<id>` or pinned tree that is not a plain directory, a scratch directory that is not a
  plain directory (a link or reparse point is refused, not followed), a scratch directory that equals or lies below the
  cache, the working directory or a pinned tree (it may be an ancestor of them, so the private child stays disjoint), and a
  pinned tree whose digest differs from the list. Only then it creates the private root
  `provemap-replay-<pid>-<nanos>-<n>` with an `.owner` marker directly below the canonical scratch directory. Each pair is
  copied from the retrieved `before` tree, diffed against `after` by exact path and BLAKE3, changed (deletions, then
  creations) and required to equal `after` in digest and listing. The first stdout lines are `history-replay <id>`,
  `list-sha256 <SHA-256>` and `platform <os>-<arch>`. Once the root exists, the last line is `result ok pairs <P> no-change
  <Z>` (the root is removed, only if its marker is still ours) or `result FAILED pairs <P> failed <F> codes <c1,c2>` with a
  non-zero exit, and every failure keeps the root and names it on stderr. A failed write of any line is the code `write`,
  which keeps the root; a failed write or flush of the final `result ok` line comes after the root was removed, so it is
  a non-zero exit with no root to keep. The fetch limits (per-file and total bytes, entries, directories, path length) bound the reads and copies of corpus files;
  the list file, the `.owner` marker and a downloaded archive are outside those bounds. Nothing from a corpus is
  executed. This is evaluation tooling, neither the Markdown extractor nor the A8 measurement.
- Test fixtures of the `provemap-eval` tests keep an exclusive `create_dir` and never reuse or remove a root an earlier
  process left behind. The integration tests (`tests/support/mod.rs`) keep their process-and-counter candidate name and first
  look it up read-only, trying `-1` to `-63` after it and failing the setup when the look-up errors or the 64 names are
  taken; the unit fixtures (`claim_root` in `history/tests.rs`) instead generate a new exclusive name after a collision.
- For S6 document replay, use only approved development inputs. Prepare a new local copy of the 54 stripped
  snapshots listed in `eval/fixtures/markdown/p7/real/pins.jsonl`, in folders named by numeric pin ID immediately
  below `PROVEMAP_P7_INPUT`. Use regular files on a fixed local volume without links or reparse points. Set
  `PROVEMAP_P7_OUTPUT` to a separate new empty directory outside any repository. Both variables are required.
  Run `cargo run --offline --locked -p provemap-eval -- markdown-replay`. The command verifies all registered
  tree hashes before indexing. It compares the labelled sites against resolved files, checks controls on each
  side of the 37 changes, and compares the edited graph with a fresh full build. Preserve numeric diagnostics,
  the revision, input digests and toolchain. Keep working copies and databases private and remove only this run's
  disposable directories after all processes exit. The controls cover the named uses. Other alerts require
  separate judgement. The synthetic P7 suite and GitHub heading golden run through the normal engine tests.
- The heading reference of 0002 S6, P7 is `eval/fixtures/markdown/heading-reference.jsonl`, an input fixture of the
  plan's P7 Inputs and not an A1 oracle edge golden: it is outside `eval/goldens/`, absent from
  `eval/goldens/SHA256SUMS`, written by no `golden-*` command and has no refresh path. It records what one dated
  GitHub REST Contents request returned for the synthetic `eval/fixtures/markdown/headings.md` (media type
  `application/vnd.github.html+json`, API version 2026-03-10, observed 2026-12-13 with `gh` 2.96.0 on Windows x64).
  The API version names the protocol; the renderer build behind it was not reported and is not known. The first line
  is a header: format, repository, commit, source and inventory with blob and SHA-256, request identity, response
  date, client, platform, and the SHA-256 and byte count of the private response body. That body is not in the
  repository, and neither CI nor any test recomputes its hash; the header only names the observation. Every further
  line is one row, 128 in source order, 120 headings and 8 explicit-anchor controls. A row has kind, ordinal, first
  and last line (1-based, inclusive), start and end (zero-based half-open UTF-8 byte offsets, excluding the LF after
  the block) and the line of the observation. A heading adds its level, decoded text, anchor and the hrefs of links
  inside it. A control adds the attribute (`name` or `id`), the authored value and the returned value, and has no
  anchor and no href. An anchor is `absent` (the 12 empty headings have no sibling anchor and no field) or `present`
  with href, fragment and id, which may be empty strings (heading 34: href `#`). Absent is not present-empty. The
  returned id, the public href and the fragment (the part of the href after its first `#`) are independent
  observations: none is derived from another, no slug is computed and no prefix rule is assumed. Comparison is exact,
  case-sensitive and bytewise: no Unicode normalization (it would merge six pairs of the 108 hrefs), case folding,
  percent decoding or whitespace collapse. Returned spellings that several occurrences share are recorded as they
  were, and say nothing about which target a browser would pick. The values entered the repository after an operator
  and an independent reviewer read the saved response separately and agreed on every position. `cargo test --offline
  --locked -p provemap-eval --bin provemap-eval --no-fail-fast heading_reference::` runs the 14 tests of the test-only
  module `crates/provemap-eval/src/heading_reference.rs`; it reads three checked-out files and starts nothing. Byte
  pins fix the SHA-256 of the source, the inventory and the reference, so a silent change of a valid observation
  fails. The content checks are exercised independently of those pins (the test calls them without the pins) and need
  an exact join with the inventory: strict typed decoding of the reference (unknown and duplicate fields refused; the
  inventory is read only for the fields the join needs), header identity, kind, ordinal, order and level of every row,
  coordinates on character boundaries that cover the source completely and in order, control attributes, anchor states
  and fragments, the separate inline link, the exact membership of the shared returned spellings and twelve critical
  witnesses. Of the altered inputs, 139 reference strings (38 malformed, 101 well-formed) must each differ from the
  committed one, fail the pin and, with the pins bypassed, fail the one property they name; one more case with invalid
  UTF-8 bytes is checked directly as malformed, and 9 whole-file byte alterations (three changes to each of the three
  files) are refused by the pins. This checks input integrity only: no Markdown is parsed or rendered, the product
  extractor has not been compared with these values, and the response hash is a record, not a check. The reference
  describes this one observation. A change to it or its pins needs new evidence and a new independent review. The
  repository holds no response markup or embedded icon data.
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
  left out of the recall and coverage denominators and count against precision (`archive/pre-0003:docs/changes/0001-poc/status.md` Log, 2026-12-04). It refuses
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
- `cargo run -p provemap-eval --locked --release -- differential-typescript <id> [--seeds N] [--first S] [--jobs N]
  [--mutation [--rule R] [--verbose]]` is the same for a fetched TypeScript development corpus (spec B4; held-out and
  non-TypeScript corpora are refused): its operations are text edits of source, resolution-input and ignore files and
  need no parser; with `--mutation` the run checks the TypeScript column of the matrix of architecture §11.
- `cargo run -p provemap-eval --locked --release -- freshness session <id>... --out <dir> --provemap <exe>
  --codegraph-pkg <dir> --graphify-venv <dir> [--setting default|min-wait] [--cycles 10] [--exclude tool:language:kind]
  [--tools ...] [--settle 5]` runs the freshness comparison (`archive/pre-0003:docs/changes/0001-poc/plan.md`, "Freshness comparison (D-029)") on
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
- Nothing is installed in TypeScript corpora (owner decision, `archive/pre-0003:docs/changes/0001-poc/status.md` Log 2026-12-05): the oracle and
  provemap read the fetched tree only, and imports of packages get no answer in the corpus.
- T-SQL corpora are deployed only to a fresh SQL Server LocalDB instance that is deleted afterwards. A batch is
  deployed only if every statement in it is `CREATE` or `ALTER` of a schema, type, table, view, function, procedure,
  index, sequence or synonym, a DML trigger on a table, or a `SET` option; this is decided by the oracle runner, never
  by whether provemap parses the batch. A corpus with more than 10% skipped batches is not used.
- Oracle outputs are committed as golden files with tool versions and SHA-256 sums.
