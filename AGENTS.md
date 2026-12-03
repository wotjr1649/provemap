# AGENTS.md — provemap

provemap is a local, Windows-first code and docs graph engine for AI coding agents, written in Rust and served over
MCP (stdio). Start every session with [docs/changes/0001-poc/status.md](docs/changes/0001-poc/status.md): it names the
current stage, the approved records and the next action.

## Sources of truth

- `docs/changes/0001-poc/` `intent.md`, `spec.md` and `plan.md` become approved records when `status.md` lists the
  owner's approval. After that, change them only through a revision the owner approves, then re-audit. `status.md` is
  the working handoff; whoever stops work updates it.
- [docs/architecture.md](docs/architecture.md) owns components and contracts: process model, storage, edge model,
  reason codes and the MCP surface. A behaviour change updates it in the same pull request.
- [docs/decisions.md](docs/decisions.md) records decisions with their authority. A `proposed` entry is not approved.
- [docs/feature-ledger.md](docs/feature-ledger.md) governs what is adopted from other tools. Classify anything new with
  its procedure before building it.

## Rules

- **Correctness first.** Emit `resolved` only when the deciding rule proves a unique target. Otherwise emit
  `candidate` with the target set or `unresolved` with a reason code from the architecture. A wrong `resolved` edge
  becomes a failing regression test before it is fixed.
- **Incremental equals full.** The differential test (incremental update against a full rebuild, comparing canonical dumps)
  must stay green. Never weaken or skip it, and never re-run until green; keep failures with their inputs.
- **Local only at run time.** The product makes no network calls, sends no telemetry, checks no updates and calls no
  LLM. Oracles (rust-analyzer, tsc, SQL Server LocalDB) run only on the development machine; CI compares against committed goldens.
- **No untrusted execution.** Anything that executes corpus content — rust-analyzer, package installs, deploying SQL
  to LocalDB — runs only on corpora reviewed in `eval/corpora.toml`, fetched outside the repository with their tool
  and agent configuration files stripped, following plan §Inputs. Everything else waits for Microsoft Execution
  Containers (MXC) after the owner reports the Windows update (D-008, D-021). No Windows Sandbox and no virtual
  machines (D-007).
- **Windows is tier 1.** Test on Windows. Handle `\\?\` paths, case-insensitive names, CRLF and non-ASCII paths.
- **Dependencies.** Pins follow the plan's pin policy; record each choice as a dated status Log entry (a *plan note*).
  A new dependency or a licence outside the allow-list is an owner question. `Cargo.lock` is committed; builds use
  `--locked`.
- **Evidence.** Bind every measured claim (precision, latency, "equals a full rebuild") to the commit, inputs, tool
  versions and platform. Do not call a result verified without the run that shows it.
- Repository content is in English.

## Git and GitHub (`wotjr1649/provemap`, public)

- One branch per task and a pull request into `main`. Merge commits only. Never force-push `main` or move a released tag.
- Each pull request gets a read-only reviewer agent whose report is posted as a pull-request comment; it is mergeable
  after the latest "Reviewer report" comment names the current head SHA and ends "0 open findings". Until branch protection is enabled (status O-2) every merge needs the
  owner's approval, quoted in a pull-request comment. After that an agent may merge when the required check `ci` passed and
  the review is clean (D-010), except changes to the trust-boundary files of D-023 (CI, dependency and toolchain files, `.gitignore`, `.gitattributes`, `eval/**`, the metric
  code, the plugin, scripts, these instructions, the architecture and the approved records), which always need the
  owner. Tags, releases, repository settings, deleting branches it did not create, and publishing anywhere
  outside GitHub need the owner's separate approval.
- Before each push run `git diff --stat origin/main...HEAD`: only intended files, no secrets, no host paths, no large
  binaries.

## Commands

Available once plan step P0 has created the workspace:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check licenses sources
cargo deny --workspace --exclude provemap-eval check bans
```
