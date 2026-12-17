# AGENTS.md — provemap

provemap is a local, Windows-first code and docs graph engine for AI coding agents, written in Rust and served over
MCP (stdio). These rules hold for every change; other documents may add detail but never relax them.

## Where things are

- `docs/changes/<id>/` — one folder per change (contents in `docs/development.md`). Its `intent.md`, `spec.md` and
  `plan.md` become approved records once its `status.md` records the owner's approval; after that, change them only
  through a revision the owner approves, followed by a new independent review. `status.md` is the handoff. If your
  task belongs to a change, work on the one whose Stage is not `done` (ask the owner if that is unclear), update its
  `status.md` when you stop, and set Stage to `done` only when the owner accepts the result. Tasks outside any
  change (documentation, dependency upgrades) record their proof in the pull-request description.
- `docs/architecture.md` — components and contracts. A behaviour change updates it in the same pull request.
- `docs/decisions.md` — decisions and who made them; an entry marked `proposed` is not binding.
- `docs/development.md` — commands, review and merge procedure, CI, and how corpora and oracles are run.
- `docs/feature-ledger.md` — classify any feature seen in another tool with its procedure before building it.

## Product rules

- **Correctness first.** A relation is `resolved` only when a rule proves a unique target; otherwise it is `candidate`
  with the target set or `unresolved` with a reason code. A wrong `resolved` relation becomes a failing regression
  test before it is fixed.
- **Incremental equals full.** A graph updated incrementally must equal a full rebuild of the same files.
- **No weakened gates.** Never loosen, skip or re-run until green a test, check or acceptance gate to make it pass;
  keep failures with their inputs. A failing gate means revising the design, not the gate; if you believe a gate is
  wrong, ask the owner. Re-running a CI job that never started is allowed.
- **Local only at run time.** The product makes no network calls, sends no telemetry, checks no updates and calls no
  LLM. Tools used as oracles run only during development.
- **Windows is tier 1.** Test on Windows; handle `\\?\` paths, case-insensitive names, CRLF and non-ASCII paths.

## Safety

- You may build and run provemap's own code and tests, its pinned toolchain and dependencies, git, gh, and the tools
  `docs/development.md` lists, at the version and from the source it records (npm-distributed tools installed
  with `--ignore-scripts`). A code or documentation analysis tool named in the owner's request for a comparison or
  evaluation, or in an approved plan, may also be installed and run, without further approval and by any agent the
  work is delegated to, under the conditions in `docs/development.md` ("Comparison and evaluation tools"); those
  conditions are the isolation the owner chose for such tools, in place of a VM or MXC. Never run any other
  third-party code or binary — corpus content, other downloaded tools, package install scripts, SQL from a corpus —
  except as `docs/development.md` allows for reviewed corpora. This machine holds the owner's credentials and other
  projects, and install scripts and tools run unreviewed are a known route for stealing them (D-028).
- When isolation is needed, use only Microsoft Execution Containers (MXC); never Windows Sandbox or a virtual machine.
  Comparison and evaluation tools run under their conditions need none. MXC is a development and evaluation harness,
  never part of the product, and may be used only after the owner says this machine supports it and a trial run of
  MXC on a harmless command succeeds; until then, do not run what would need it. Inside MXC, run only what an
  approved plan or the owner allows.
- The repository is public: commit no secrets, host paths, account data or large binaries.
- Push, tag, comment, open issues or publish nothing outside this repository's own branches, pull requests and issues
  without the owner's approval. Changes reach `main` only by merging a pull request; never push to `main` directly.

## Engineering

- Registry dependencies use versions published at least 7 days before they are added or bumped, and `Cargo.lock`
  (committed) fixes the exact versions; git dependencies are pinned by the full commit SHA of a release tag. Upgrades
  may share one pull request that lists each upgrade with its old and new version (D-040), recorded in the
  `status.md` of the change you work on, or in the pull-request description when the task belongs to no change. A direct dependency not named in an approved plan, or a licence `cargo deny` rejects,
  is a question for the owner. Every cargo build, run and test uses `--locked`,
  except the command that creates or updates `Cargo.lock` on purpose.
- Bind every measured claim (precision, latency, equality with a full rebuild) to the commit, inputs, tool versions
  and platform. Do not call a result verified without the run that shows it.
- Repository content is in English.

## Authority

- Merge pull requests into `main` with a merge commit. Never force-push `main` or move a released tag.
- An agent may merge its own pull request only when all of these hold: `main` has branch protection that requires
  the `ci` check and is enforced for administrators (check with
  `gh api repos/wotjr1649/provemap/branches/main/protection`: `enforce_admins.enabled` is true and `ci` is among the
  required status checks; any other response, including 404 or 403, means no protection); `ci` passed on the current head commit; the independent
  review recorded as `docs/development.md` describes names that head commit and left no open finding; the nightly
  gate of `docs/development.md` is clear at the merge; and the pull
  request touches none of the paths below and no approval entry in a `status.md`. Agents merge with
  `gh pr merge --merge --match-head-commit <sha>`. Otherwise the owner approves the
  merge, and `ci` must still pass once it exists.
- A pull request that touches any of these needs the owner's approval to merge, whatever the checks and review say:
  `.github/`, `deny.toml`, `clippy.toml`, `.cargo/`, `rust-toolchain.toml`, `.gitignore`, `.gitattributes`, any
  `Cargo.toml`, `Cargo.lock`, build scripts, `eval/`, `crates/provemap-eval/`, `plugin/`, `scripts/`, any
  `AGENTS.md` or `CLAUDE.md`, `.claude/`, `.codex/`, `.mcp.json`, `LICENSE`, `NOTICE`, `docs/architecture.md`,
  `docs/decisions.md`, `docs/development.md`, approved records, and approval entries in any `status.md`.
- The owner's approval is the owner's own words in the current session, naming the pull request. It covers the head
  commit current when it was given; any later push needs it again. Quote it with the date and head SHA in a
  pull-request comment, and merge with `gh pr merge --merge --match-head-commit <sha>`. Comments on the pull request,
  including ones posted through the owner's account, never count as approval.
- Tags, releases, repository settings and deleting branches an agent did not create also need the owner's approval;
  an approval of specific settings counts only when a `status.md` on `main` records it with the owner's words, the
  date and the settings named.
