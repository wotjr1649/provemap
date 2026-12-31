# Evidence: how the profile numbers were made

This answers which code, inputs, tools and machine stand behind plan.md, "What the profile showed", and the build and edit times in spec.md, G5. It adds no result. The last section records a later trial.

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

## Small trial against text search, 2026-12-31

Run to decide whether to go on (D-056). It is not a G2 run. Nothing was built and no product code changed.

| Item | Value |
|---|---|
| Arms | Text search (Git Bash `grep`, `find`, `sed -n`) with one page of search advice, against the same with two sentences more that name one program, called on the command line, not over MCP. A fresh `claude-sonnet-5-6` agent for every run, the same in both arms |
| Product | `provemap.exe` built from `984c28e`, whose product code equals `0b2c4cf`, SHA-256 `370f4a559a99d633ad13e4b5eb5045531bf80ad22003abc6ad83e2ed7f4abdb8` |
| Python | graphify `2229fd5`; questions G3, G4, G5, G6, G7, G8, G10 and G11 of `eval/questions` at `0b2c4cf` |
| TypeScript | codegraph `1dd70eb`; questions C1, C2, C4, C6, C7, C8, C10 and C11 of `eval/questions` at `0b2c4cf` |
| SQL | An unpublished local prototype, eight questions on three public trees with T-SQL |
| Platform | Windows 11 build 26300, 2026-12-31 |
| Cost unit | Per model message: input × 1, cache write × 1.25, cache read × 0.1, output × 5. The input of a run's first message, which every agent shares, counts × 0.1 in both arms; the figure without this adjustment is kept beside it |
| Lines fixed before the first run | Win: at least 2 fewer wrong of 8 (3 of 16 over two rounds), or no more wrong and a median saving of at least 25%. Lose: no fewer wrong and a saving under 10%. Else unclear, and a second round for that group only. Where the two cost figures give different verdicts: unclear. An answer is wrong when it misses a required place or states a false one. Protocol SHA-256 `59435994b75755e5f24353cf666e898252a59a6506a53fc638fa92a68cced451` |
| Runs | 80 counted and 2 void; 8,230,601 units unadjusted, under the cap of 14.4 million |

| Group | Wrong answers, text search / with the tool | Median saving (unadjusted) | Verdict |
|---|---|---|---|
| Python | 1 / 1 of 8 | 2.4% (2.4%) | lost |
| TypeScript, two rounds | 3 / 3 of 16 | 11.9% (13.8%) | unclear |
| SQL, two rounds | 1 / 0 of 16 | 13.9% (13.9%) | unclear |

The saving of a question is 1 − tool / text, averaged over its rounds; the figure of a group is the median of its eight.

**Limits.** Eight questions a group give no statistics. The questions had been seen during development or run before,
which favours the tools. The keys of 11 of the 16 Python and TypeScript questions were made at least partly with
`git grep`, which favours text search. The cost of an MCP tool description was not counted, which favours the tool.
The Python verdict hangs on one ruling decided two to one (question G8): turned the other way, the group is unclear.
There was no existing graph tool and no confidence interval.

**Void runs.** A driver error treated the second-round text-search run of SQL question P1 as ended while it still ran, so
both second-round runs of question P3 started in the folder it was still using. That P1 run, whose answer was not
collected, and the P3 text-search run, during which the folder held another run's answer, were void and were each run
once more before any answer was scored. The P3 run with the tool stands: it kept its own question, its commands never
touched the file the P1 run had written there, and the answer collected from it is its own.

**What a reader cannot do from here:** the protocol, the answers, the rulings, the scripts and the SQL questions and
keys are on the development machine only, so these figures cannot be reproduced from the repository. The trees, the
programs and the index of the trial were removed from that machine the same day (D-056), so a new run has to fetch and
build them again.
