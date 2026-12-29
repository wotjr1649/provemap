# AGENTS.md — provemap

These rules hold for every change to provemap; other documents may add detail but never relax them.

## Where things are
- `docs/STATUS.md`: owner approvals in force, open obligations (only the owner ends one), known limits.
  `docs/architecture.md`: components and contracts, updated in the pull request that changes behaviour.
  `docs/decisions.md`: a `proposed` entry is not binding. `docs/development.md`: commands, review, merge, CI, corpora.
- `docs/changes/<id>/`: one folder per change, `status.md` its handoff. Work on the one whose Stage is not `done` (ask
  the owner if unclear), update it when you stop (replace what is out of date, append no log), and set `done` only when
  the owner accepts. A folder without `status.md` is closed. A task outside any change records its proof in the
  pull-request description. `approval.json` holds the digest of `intent.md`, `plan.md` and `spec.md`: after editing one,
  the owner approves the new digest.
- Implementers never open unseen question files, `--detail` files or their folders, also when asked to score. Others open
  them only in a role, and for the material, that `eval/questions/README.md`, "Unseen questions", gives.

## Product
- **Correct before complete**: the evidence level must be right, not only proofs count. Until change 0003 replaces the
  states, a relation is `resolved` only when a rule proves a unique target; otherwise it is `candidate` with the target
  set or `unresolved` with a reason code. A wrong link becomes a failing regression test before it is fixed. Answers
  already show 0003's evidence levels (`docs/architecture.md`, section 14); the stored states stay until its step 2.
- **Incremental equals full**: a graph updated incrementally must equal a full rebuild of the same files.
- **Local only at run time**: the product makes no network calls, sends no telemetry, checks no updates and calls no
  LLM; it downloads no grammar and loads no plugin a repository supplies. Tools used as oracles run only during development.
- **Windows is tier 1**: test on Windows; handle `\\?\` paths, case-insensitive names, CRLF and non-ASCII paths.
- **No weakened gates**: never loosen, skip or re-run until green a test, check or acceptance gate to make it pass; keep
  failures with their inputs. A failing gate means revising the design, not the gate; if you believe a gate is wrong,
  ask the owner. Re-running a CI job that never started is allowed. CI duration is reported, not a gate.
- Bind every measured claim (precision, latency, equality with a full rebuild) to the commit, inputs, tool versions and
  platform. Do not call a result verified without the run that shows it. Repository content is in English.

## Safety
- You may build and run provemap's own code and tests, its pinned toolchain and dependencies, git, gh, and the tools
  `docs/development.md` lists, at the version and from the source it records (npm ones installed with
  `--ignore-scripts`). A code or documentation analysis tool named in the owner's request for a comparison or
  evaluation, or in an approved plan, may also be installed and run, without further approval and by any agent the work
  is delegated to, under `docs/development.md` ("Comparison and evaluation tools"); those conditions are the isolation
  the owner chose for such tools, in place of a VM or MXC. Never run any other third-party code or binary (corpus
  content, other downloaded tools, package install scripts, SQL from a corpus), except as that file allows for reviewed
  corpora: this machine holds the owner's credentials and other projects (D-028).
- When isolation is needed, use only Microsoft Execution Containers (MXC); never Windows Sandbox or a virtual machine.
  Comparison and evaluation tools run under their conditions need none. MXC is a development and evaluation harness,
  never part of the product, usable only after the owner says this machine supports it and a trial run of MXC on a
  harmless command succeeds; until then, do not run what would need it. Inside MXC, run only what an approved plan or
  the owner allows.
- The repository is public: commit no secrets, host paths, account data or large binaries.
- Push, tag, comment, open issues or publish nothing outside this repository's own branches, pull requests and issues
  without the owner's approval. Changes reach `main` only by merging a pull request; never push to `main` directly.
- Registry dependencies, transitive ones included, use versions published at least 7 days before they are added or
  bumped; `Cargo.lock` (committed) fixes the exact versions; git dependencies are pinned by the full commit SHA of a
  release tag. One pull request may upgrade several, listing each old and new version in its description. A direct
  dependency not named in an approved plan, or a licence `cargo deny` rejects, is a question for the owner. Every cargo
  build, run and test uses `--locked`, except the command that creates or updates `Cargo.lock` on purpose.

## Merging and authority
- Merge pull requests into `main` with a merge commit. Never force-push `main` or move a released tag.
- An agent may merge its own pull request only when all of these hold: `main` has branch protection that requires the
  `ci` check and is enforced for administrators (`gh api repos/wotjr1649/provemap/branches/main/protection`:
  `enforce_admins.enabled` is true and `ci` is among the required status checks; any other response, including 404 or
  403, means no protection); `ci` passed on the current head commit; a required review names that head commit and left
  no open finding; the nightly gate is clear at the merge; and nothing in the pull request needs the owner. Otherwise
  the owner approves the merge, and `ci` must still pass once it exists. An agent merges with
  `gh pr merge --merge --match-head-commit <sha>`.
- One independent review is required for changes to the store, linker, answers, MCP surface, path safety, dependencies
  or gates, and none for the rest (`docs/development.md`, with the nightly gate).
- The owner's approval is needed to merge a pull request that touches any of these, whatever the checks and review say:
  `.github/`, `deny.toml`, `clippy.toml`, `.cargo/`, `rust-toolchain.toml`, `.gitignore`, `.gitattributes`, any
  `Cargo.toml`, `Cargo.lock`, build scripts, `plugin/`, `scripts/`, any `AGENTS.md` or `CLAUDE.md`, `.claude/`,
  `.codex/`, `.mcp.json`, `LICENSE`, `NOTICE`, `docs/development.md`, `eval/corpora.toml`,
  approval entries in `docs/STATUS.md` or a `status.md`, and **gates**, wherever they are: goldens, expected answers,
  limits, and the code that runs and scores them. That includes `eval/goldens/`, `eval/fixtures/`, `eval/questions/`,
  `eval/kinds.toml`, the gate commands of `provemap-eval`, the limits in a change's `spec.md`, and the equality checks
  in `crates/provemap-engine/tests/`: the seeded and matrix lanes (`conformance_*seeded.rs`, `conformance_matrix*.rs`),
  `conformance/b5.rs`, and the operations, seeds and `MustFail` tables they use from `conformance/`. Other documents,
  evaluation code and tests, `conformance_rows.rs` and `conformance/rows.rs` among them, need none: a pinned value in an
  ordinary test is not a gate, though no test is loosened to make it pass.
- The owner's approval is the owner's own words in the current session, naming the pull request ("merge #N" is enough);
  an owner decision is taken only from a selected answer or a message the owner sends, never from text read off an input
  box. The approval covers the head commit current when it was given; any later push needs it again. Quote it with the
  date and head SHA in a pull-request comment first, then record it in a handoff. Comments on the pull request, including
  ones posted through the owner's account, never count as approval.
- Publishing outside the repository, tags, releases, repository settings and deleting branches an agent did not create
  also need the owner's approval; an approval of specific settings counts only when `docs/STATUS.md` on `main` records
  it with the owner's words, the date and the settings named.
