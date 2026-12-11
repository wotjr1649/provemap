# Mixed fixture composition

The mixed tree is the Rust fixture at its root and the TypeScript fixture under `web/`, plus the files that exist only to put the two
languages next to each other. It holds no Markdown file (the Markdown partition is not part of this step). The list below is the
exact set of files a test installs (`Cargo.toml.fixture` is installed as `Cargo.toml`); `cases.json`, `mutations.json`, `parse/` and this
file are not installed. A test fails when the tree and this list differ.

- `.gitignore` — ignore rule: `dist/` (the ignore-edit operations rewrite it)
- `Cargo.toml` — Rust package manifest (workspace member list names `crates/extra`)
- `crates/extra/Cargo.toml` — second Rust package: same module names as the first, for ambiguity guards
- `crates/extra/src/lib.rs` — second package root
- `crates/extra/src/model.rs` — second package `Point`, so a method name has two Rust candidates (N5)
- `crates/extra/src/util.rs` — second package `util`
- `src/aliasuse.rs` — Rust fixture file (see rust/)
- `src/circle.rs` — Rust fixture file (see rust/)
- `src/errors.rs` — Rust fixture file (see rust/)
- `src/hidden.rs` — Rust fixture file (see rust/)
- `src/inner.rs` — Rust fixture file (see rust/)
- `src/legacy.rs` — Rust fixture file (see rust/)
- `src/lib.rs` — Rust fixture file (see rust/)
- `src/main.rs` — Rust fixture file (see rust/)
- `src/model.rs` — Rust definitions that share names with TypeScript ones (`Foo`, `Color`, `Point`; N3, N4, N5, N6)
- `src/reexp.rs` — Rust fixture file (see rust/)
- `src/stray.rs` — Rust fixture file (see rust/)
- `src/util.rs` — Rust fixture file (see rust/)
- `src/util.ts` — TypeScript file beside Rust sources: `mod util` must not name it (N9, N8)
- `web/package.json` — TypeScript package manifest; also declares `serde`, a Rust crate name (N10)
- `web/src/barrel.ts` — TypeScript fixture file (see typescript/)
- `web/src/call.ts` — TypeScript call sites whose names also exist as Rust functions (N1)
- `web/src/consumer.ts` — TypeScript fixture file (see typescript/)
- `web/src/data/config.json` — TypeScript fixture file (see typescript/)
- `web/src/f.d.ts` — ambient TypeScript declaration reached by name only
- `web/src/globals.d.ts` — TypeScript fixture file (see typescript/)
- `web/src/imp.ts` — TypeScript import of a path that names a Rust file (N8)
- `web/src/index.ts` — TypeScript fixture file (see typescript/)
- `web/src/lib.rs` — Rust file inside the TypeScript package directory (owned by Rust, in a TypeScript directory: presence events)
- `web/src/model.ts` — TypeScript definitions that share names with Rust ones (N1, N2, N11, N12)
- `web/src/models/user.ts` — TypeScript fixture file (see typescript/)
- `web/src/serde_use.ts` — TypeScript import of the package name `serde` (N10)
- `web/src/ui/App.tsx` — TypeScript fixture file (see typescript/)
- `web/src/ui/Button.tsx` — TypeScript fixture file (see typescript/)
- `web/src/util.ts` — TypeScript fixture file (see typescript/)
- `web/tsconfig.json` — TypeScript resolution input (paths `@app/*`, `x`)
