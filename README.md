# provemap

Local, Windows-first code and docs graph for AI coding agents. Every answer names the graph version it read and says
how each place is known: `exact`, `scoped` and `import` are proven links, everything else is marked as `possible` or
as text.

> **Development stopped on 2026-12-31** ([D-056](docs/decisions.md)). Nothing was released: this is a Windows
> development build, a CLI and an MCP server with one read-only tool. Host acceptance is still open
> ([STATUS](docs/STATUS.md)). The redesign in [change 0003](docs/changes/0003-redesign/spec.md) stopped part-way:
> the plain-text answers of step 1 are in, the later steps are not.

## Try it on Windows

Build with `cargo build --locked --release -p provemap`. From the checkout in PowerShell, use a project you intend to index.

```powershell
$exe = Resolve-Path .\target\release\provemap.exe
& $exe index --root 'D:\work\example'
& $exe status --root 'D:\work\example'
& $exe serve --root 'D:\work\example'
```

`serve` waits for an MCP client on stdin and offers one tool, `explore`, which answers in plain text. The same
questions from the command line:

```powershell
& $exe explore 'parse_config' --view users --root 'D:\work\example'   # who uses it: links and the lines that name it
& $exe explore 'parse_config' --root 'D:\work\example'                # the definition, its documents and users
& $exe explore 'docs/design.md' --view drift --root 'D:\work\example' # references of a document that no longer hold
```

The other views are `impact`, `uses`, `path` (`A -> B`) and `outline`. `status` prints health as JSON. Without `--root` the commands find the nearest enclosing Git worktree. Index data stays under local application data.
Use `index --full` to rebuild the selected graph with a new epoch.

`host-config codex` prints two separate snippets for manual configuration. For a local Claude Code plugin,
`pwsh -File scripts/stage-plugin.ps1` copies a release binary into the ignored plugin directory and refuses
to overwrite a previous copy. Load that directory with `--plugin-dir` only when you intend to start the host.
The build does not install the plugin or change host settings. See [settings and response limits](docs/architecture.md#8-mcp-surface).

## Why

Coding agents such as Claude Code and Codex keep asking the same questions: who calls this, what does this document
point to. provemap answers from a graph of source code and Markdown documents that it keeps current as files are saved,
and serves it over MCP (stdio).

## Principles

- **Correct before complete.** A relation is `resolved` only when a rule proves its target. Otherwise it is
  `candidate` (with the candidate set) or `unresolved` (with a reason). A missing edge is better than a wrong one.
- **Verifiable.** Every answer carries the `graph_version` it was read from. Relations and the version are committed
  in one transaction, and readers see a consistent snapshot.
- **Incremental equals full.** A graph updated file by file must equal a full rebuild of the same files. CI checks it.
- **Local only.** No network at run time, no telemetry, no LLM calls. Code never leaves the machine.
- **Windows first.** Windows is the tier-1 platform, and provemap ships as one native binary.

## What it covers today

- Rust and TypeScript/TSX: definitions, references and rule-based resolution.
- JavaScript, Python, Go and Java: symbols and relations by name, never `resolved`.
- Markdown: headings and anchors, document links and mentions of code, broken references (`drift`).
- Not built: SQL Server T-SQL, and relations from TypeScript code to SQL.
- A Claude Code plugin and a Codex configuration, both with hooks; neither is accepted on a host yet.

Details and limits: [docs/language-support.md](docs/language-support.md). Built with Rust, tree-sitter 0.27, comrak,
SQLite (WAL) and the official Rust MCP SDK.

## Documents

| Document | Contents |
|---|---|
| [docs/STATUS.md](docs/STATUS.md) | Owner approvals in force, open obligations, known limits |
| [docs/language-support.md](docs/language-support.md) | Graph support, detection tiers and parser versions by language |
| [docs/architecture.md](docs/architecture.md) | Components and contracts |
| [docs/decisions.md](docs/decisions.md) | Decision log with authority and revisit conditions |
| [docs/development.md](docs/development.md) | Commands, review and merge, CI, corpora and oracles |
| [docs/changes/0003-redesign](docs/changes/0003-redesign/spec.md) | The redesign, stopped part-way: intent, spec, plan and status |

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
