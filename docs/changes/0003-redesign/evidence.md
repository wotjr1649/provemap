# Evidence: how the profile numbers were made

This answers which code, inputs, tools and machine stand behind plan.md, "What the profile showed", and the build and edit times in spec.md, G5. It adds no result.

| Item | Value |
|---|---|
| Baseline | provemap `0c13d84`, unchanged sources; its `Cargo.lock` (rusqlite 0.43.0, libsqlite3-sys 0.40.0, tree-sitter 0.27.2) |
| Prototype | One release binary for every row of the table in plan.md: the baseline plus a patch of 923 lines in `crates/provemap-engine` that adds timers and switches, SHA-256 `30f42ec17b7950961b0888ab00bc8dd2f880e596853511e2c1c6fb7100b3dffe`. With no switch set it is the "base" row of each comparison |
| Switches | `BULK`: no separate invalidation on a first build. `DEFER`: with `BULK`, two indexes made after the first build. `RUSTIDX`: index on name, language and kind. `LOCALS`: no stored references to locals. `NOBYNAME`: no stored name-only candidates. `IMPORTERS`, `OFFSETS`, `PKG`: the three narrower reach rules; `IMPORTERS` followed relative imports only, not `tsconfig` paths, packages or `import()`. "All of them": all eight |
| Input | CodeGraph `1dd70eb`, its tracked files, indexed as text; nothing of it was run |
| Tools | rustc and cargo 1.100.1, release profile, Python scripts (3.14.8, read off the machine on 2026-12-23) that start the binary and read its timers |
| Platform | Windows 11 build 26300, 16 cores, 32 GB, local disk |
| Load | Not idle: other work kept 4 to 12 cores busy during the full builds, up to 13 in all runs; recorded for each run |
| Full builds | 2026-12-22, three rounds over seven variants in a fixed order. Base 109.8 to 164.6 s, all switches 47.6 to 91.4 s. Database sizes were the same in every round. Two runs of an earlier, interrupted start (base 69.2 s, `BULK` 78.3 s) are not counted |
| Earlier full builds | Same day and input, before the three rounds: three pairs of the baseline built unchanged, as a second binary, and the prototype with no switch, 144.7 to 191.2 s and 74.1 to 160.4 s, with 3 to 12 other cores busy; and one single build with no switch, 69.8 s. The range "69–191 s" in spec.md, G5, spans all builds without a switch, these included |
| Equality | The digests of symbols, sites, edges and targets matched the base for `BULK`, `DEFER` and `RUSTIDX`. `LOCALS` and `NOBYNAME` store less on purpose, so theirs differ |

**Measured:** the phase times, the database sizes and the edit times of the table in plan.md. **Estimated:** the row "Integer path keys", which was never built, and the 45 s build on an idle machine.

**What a reader cannot do from here:** the patch, the scripts and the logs are on the development machine only. The digest identifies the code but does not reproduce it, and no one has checked the numbers independently. They set the order of work, not a claim about the product: step 4
builds each change in its own pull request and measures it again, with its commit, before G5 is judged.
