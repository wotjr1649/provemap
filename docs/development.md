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

Tools not in this table are not run (AGENTS.md). Tools installed with `cargo install` or npm follow the same 7-day
version rule as dependencies.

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
  used), then one edge per line in site order as a JSON array of integers `[path, start, end, kind, external, (path,
  start, end)*]` (indices into `paths` and `kinds`, UTF-8 byte offsets, `external` 0 or 1, then the targets). No target
  and `external` 0 is a "none" answer; there is no `method_call`, which is false for TypeScript (no `[typescript]` rule
  sets it). `golden::read` reads both formats. The oracle rules (also in
  `crates/provemap-eval/src/tsgolden.rs`): positions are UTF-16 columns in lines split at `\n`, `\r\n` and `\r` of the
  BOM-less text, and a position past its line or inside a character fails the run; a site whose answer includes its own
  span is a declaration and is dropped (counted); a target under the corpus root gives a `LocationLink`'s
  `targetSelectionRange` or a `Location`'s `range`, any other target (TypeScript's `lib.*.d.ts`) makes the edge
  `external`, and an empty answer is a line with no targets and `external: false`; a module answer (a namespace import,
  `import x = require(…)`, `export * as ns`: the file from its first statement to its end, or a whole JSON file) becomes
  the empty span at the start of that file; a target that is a name bound by an import (tsc answers a shorthand property `{ x }`
  with the import binding of `x`, and an import it cannot follow with the binding itself), or a name exported without a
  module whose local is an import binding (`export { x }`, either name of `export { x as y }`, `export default x`,
  `export = x`; tsc answers such a name, as a site or as a target, with itself), is asked again at that binding
  and replaced by that answer, at most 4 bindings in a row (a fifth fails the run; a binding answering one already
  asked is not followed again); a binding that answers only outside the corpus makes the edge `external`. A name tsc
  cannot follow (a binding that answers itself or nothing, an empty answer at a site inside an import or an `export …
  from`, a re-exported name or alias that answers itself, and a name of an `export … from` or `export * as x from`
  that tsc gives as the target of another site) is `external` when its module does not resolve to a
  TypeScript file of the corpus (a package, since nothing is installed, a missing file, a file such as an image whose
  exports come from a wildcard `declare module`, or a module only declared with `declare module "x"` in the corpus,
  which may augment one outside it) or when that file re-exports the name from such a module (`export { x } from`,
  `export { x }`, `export default x` or `export = x` of an import binding, including `import x = require(…)` and
  `import X = a.b`, or `export * from`, which may hold it, followed through corpus files); it is a
  "none" answer when the module resolves but has no such export, however the import names it (`x` and `y` of
  `import { x as y }`, the uses of `y`, `import { x }`). Whether the module resolves is asked inside the module
  string (tsc answers a file with its start in an import and with its whole text in an `export … from`, a `declare
  module` with its name), or for `import X = a.b` at `a`,
  following bindings. A re-exported name answering itself from a module that resolves and has no such export stays a
  dropped declaration; a constructor's whole
  declaration (an overload's with its `;`) becomes its `constructor` name, and a function or class expression the name
  it is assigned to (a variable, property, field or member); other targets without a name token (call and construct
  signatures, unassigned functions, `export default` expressions, string and computed names, JSON values) keep tsc's
  span. A site with several definitions (merged declarations, a call through a value alias, a constructor and its class)
  keeps them all. Each run prints per corpus the files, sites, edges by kind, `external` and empty answers, dropped
  sites by reason, files tree-sitter parses with errors and the sites kept inside them, and the targets without a name
  token by node type.
- `cargo run -p provemap-eval --locked --release -- differential-rust <id> [--seeds N] [--first S] [--jobs N]
  [--mutation [--rule R] [--verbose]]` runs spec A2 on a scratch copy in the system temporary directory (held-out
  corpora are refused); a failure prints the seed, its operations, the first dump difference and the kept scratch path.
  `edit-cost-rust <id> [--name new] [--reps N]` prints the edit fan-out and commit times of definitions with that name.
- Nothing is installed in TypeScript corpora (owner decision, 0001-poc status.md Log 2026-12-05): the oracle and
  provemap read the fetched tree only, and imports of packages get no answer in the corpus.
- T-SQL corpora are deployed only to a fresh SQL Server LocalDB instance that is deleted afterwards. A batch is
  deployed only if every statement in it is `CREATE` or `ALTER` of a schema, type, table, view, function, procedure,
  index, sequence or synonym, a DML trigger on a table, or a `SET` option; this is decided by the oracle runner, never
  by whether provemap parses the batch. A corpus with more than 10% skipped batches is not used.
- Oracle outputs are committed as golden files with tool versions and SHA-256 sums.
