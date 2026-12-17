# Language support in the S7 Windows build

The [mixed dispatcher](../crates/provemap-engine/src/markdown/mod.rs) registers three graph partitions.
The [dependency pins](changes/0001-poc/plan.md#dependency-pins) name three grammar repositories.
Only Rust and TypeScript/TSX are in both lists.

| Language family | Current behaviour | Parser pinned by this build | Version evidence and limits |
|---|---|---|---|
| Rust | Tier 2. Definitions, references and proof-based resolution for `.rs`. Cargo metadata supplies crate and edition context. | [tree-sitter-rust v1.1.0](https://github.com/wotjr1649/tree-sitter-rust/tree/ae52483e9462d2f1f8e689650cf6191f3ce5df85) | The resolver distinguishes 2015 and 2018+ path rules, checking both when the edition is unknown. Its prelude covers 2015–2024. No exhaustive compiler-version or edition compatibility claim. |
| TypeScript / TSX | Tier 2. One partition with distinct TS and TSX grammars. `.ts`, `.mts`, `.cts`, `.d.ts` and `.tsx`. JavaScript and config files contribute auxiliary facts. | [tree-sitter-typescript v5.0.0](https://github.com/wotjr1649/tree-sitter-typescript/tree/4ba61360f145c016381d31d869a762e1df71d473) | TypeScript 7 is a [development oracle](development.md#tools). The product has no declared minimum or maximum TypeScript compiler version. JavaScript has no separate tier-2 resolver. |
| Markdown | Tier 2. Heading and explicit anchors, document links and mentions, drift. | comrak 1.2.0, default features off | [GitHub heading reference](../eval/fixtures/markdown/heading-reference.jsonl) and [P7 fixtures](../eval/fixtures/markdown/p7/README.md) define the tested behaviour. No general renderer compatibility guarantee. |
| SQL Server T-SQL | Graph extractor, binder and TypeScript-to-SQL proof rules scheduled for [S9](changes/0002-multilang/plan.md). | [tree-sitter-mssql v2.11.0 and tree-check](https://github.com/wotjr1649/tree-sitter-mssql/tree/2b9b2c787df238d47512e99ceda101e310968fc0) | The pinned grammar's [scope](https://github.com/wotjr1649/tree-sitter-mssql/blob/2b9b2c787df238d47512e99ceda101e310968fc0/docs/scope.md) and parser oracle concern SQL Server 2017, 2019, 2022 and 2025 at applicable compatibility levels. No current provemap SQL graph coverage. |

## How to read status

`provemap status --root <dir>` lists the languages present in that indexed snapshot, with tier and file count.
Tier 0 is a detected label only. Tier 1 would supply symbols without proof-based resolution.
Tier 2 provides language-specific extraction and resolution. A tier describes capabilities and does not
certify that all acceptance checks are complete. The [Linguist v9.8.1 data](development.md#linguist-data)
contains 869 live language IDs. Detection can still yield `unknown`. See [B1–B3](changes/0002-multilang/spec.md)
and [language rules](architecture.md#7-language-rules).

## Version boundaries

- [Cargo.toml](../Cargo.toml) and [Cargo.lock](../Cargo.lock) select the Rust library `tree-sitter` 0.27.2.
  The three pinned grammar revisions each declare `tree-sitter-cli` 0.27.2 for their own development.
  The product uses compiled grammars and does not invoke that CLI.
- [rust-toolchain.toml](../rust-toolchain.toml) pins the compiler for building provemap. Extractor and
  resolver numbers in `components` version the stored graph semantics. Neither identifies the source language release.
- When updating a parser, check its pinned revision, verify the impacted language fixtures and compare
  incremental and full graphs. Preserve the engine identity guard and the dependency upgrade process.
