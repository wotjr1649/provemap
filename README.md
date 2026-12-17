# provemap

Local, Windows-first code and docs graph for AI coding agents. Every answer names the graph version it read;
relations are resolved, candidate or unresolved, never guessed.

> **Windows development build** — [S7](docs/changes/0002-multilang/) includes the CLI and four MCP tools.
> Host acceptance is still open.

## Try it on Windows

Build with `cargo build --locked --release -p provemap`. From the checkout in PowerShell, use a project you intend to index.

```powershell
$exe = Resolve-Path .\target\release\provemap.exe
& $exe index --root 'D:\work\example'
& $exe status --root 'D:\work\example'
& $exe serve --root 'D:\work\example'
```

`serve` waits for an MCP client on stdin. Use `explore` for a symbol or a Markdown path with an anchor,
`relations` for its incoming and outgoing edges, `drift` for broken document references and `status` for health.
Without `--root` the commands find the nearest enclosing Git worktree. Index data stays under local application data.
Use `index --full` to rebuild the selected graph with a new epoch. Existing cursors will expire.

`host-config codex` prints two separate snippets for manual configuration. For a local Claude Code plugin,
`pwsh -File scripts/stage-plugin.ps1` copies a release binary into the ignored plugin directory and refuses
to overwrite a previous copy. Load that directory with `--plugin-dir` only when you intend to start the host.
The build does not install the plugin or change host settings. See [settings and response limits](docs/architecture.md#8-mcp-surface).

## Why

Coding agents such as Claude Code and Codex keep asking the same questions: who calls this, what does this document
point to, what breaks if I change this table. provemap answers from a graph of source code and Markdown documents that
it keeps current as files are saved, and serves it over MCP (stdio).

## Principles

- **Correct before complete.** A relation is `resolved` only when a rule proves its target. Otherwise it is
  `candidate` (with the candidate set) or `unresolved` (with a reason). A missing edge is better than a wrong one.
- **Verifiable.** Every answer carries the `graph_version` it was read from. Relations and the version are committed
  in one transaction, and readers see a consistent snapshot.
- **Incremental equals full.** A graph updated file by file must equal a full rebuild of the same files. CI checks it.
- **Local only.** No network at run time, no telemetry, no LLM calls. Code never leaves the machine.
- **Windows first.** Windows is the tier-1 platform, and provemap ships as one native binary.

## Proof-of-concept scope

- Rust, TypeScript/TSX, T-SQL (SQL Server) and Markdown, plus relations from TypeScript code to T-SQL procedures
  and tables, and from Markdown documents to code.
- Claude Code plugin and Codex configuration, both with hooks.
- Rust, tree-sitter 0.27, comrak, SQLite (WAL) and the official Rust MCP SDK.

## Documents

| Document | Contents |
|---|---|
| [docs/language-support.md](docs/language-support.md) | Graph support, detection tiers and parser versions by language |
| [docs/architecture.md](docs/architecture.md) | Components and contracts |
| [docs/decisions.md](docs/decisions.md) | Decision log with authority and revisit conditions |
| [docs/feature-ledger.md](docs/feature-ledger.md) | What is taken from prior art, built new, deferred or skipped, and how that is decided |
| [docs/research/2026-12-03-landscape.md](docs/research/2026-12-03-landscape.md) | Research behind the design |
| [docs/changes/0001-poc](docs/changes/0001-poc/) | Intent, spec, plan and status of the proof of concept |

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
