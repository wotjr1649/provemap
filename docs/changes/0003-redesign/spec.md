# Spec: provemap answers

Goal: see [intent.md](intent.md). Status: **draft**. Every number marked *initial* is a proposal without evidence
behind the exact value; it is fixed after the first measurement and not lowered to pass.

## Questions

Scope is a list of questions, not a list of languages. A feature that serves none of these is not built.

| Q | Question | Today |
|---|---|---|
| Q1 | What is X, and where? | Partial; imports and locals crowd it out |
| Q2 | Who uses X? | Incomplete without notice |
| Q3 | What does X use? | Wrong for TypeScript methods |
| Q4 | What breaks if X changes, and which tests cover it? | Raw edges only |
| Q5 | How does A reach B? | No |
| Q6 | What is in this file or area? | No |
| Q7 | Which procedures and tables does this code touch, and the reverse? | No |
| Q8 | Which documents describe X, and which references broke? | Drift works; the reverse is hard to ask |

Strings, configuration values and plain text belong to `rg`; provemap says so instead of returning nothing.

## Rules

### Evidence

| Level | A link has it when | Precision floor |
|---|---|---|
| `exact` | Lexical scope, or an import, path or anchor followed to one target | 0.99 |
| `scoped` | The receiver or owner is known: `self`, a declared or constructed type, the same class or package | 0.95 *initial* |
| `unique` | One definition of that name and a compatible kind exists in the languages the reference may name | 0.85 *initial* |
| `ambiguous` | Several exist. The total is stored; the targets are looked up and ranked when answering, so a link is never shown as absent | none |

- A path is as certain as its weakest link.
- Precision is reported per language and level against goldens. A level below its floor is not shown as that level.
- A guard is added only for a wrong link seen in real code. Other known limits are documented.

Today's states map as follows. Document reasons stay as they are, because `drift` reports them.

| Today | Becomes |
|---|---|
| `resolved` | `exact` |
| `candidate` with one target, whatever its reason | `scoped` when the receiver or owner is found, else `unique` if no other definition has the name, else `ambiguous` |
| `candidate` with several targets; count only (`ambiguous_name`, `ambiguous_schema`) | `ambiguous` |
| `receiver_unknown` without a target | Unlinked: `unknown receiver` |
| `cfg_unknown` on an import without a target | Unlinked: `import not proven`; most are packages or built-ins |
| `cfg_unknown`, `macro_unexpanded` with a target | That target's level, with a note |
| `external`, `outside_root` | Unlinked: `external` |
| `no_such_target`, `not_extracted` in code | Unlinked: `missing` |
| Dynamic arguments and SQL, `macro_unexpanded` and other `cfg_unknown` without a target | Unlinked: `dynamic` |
| `parse_error`, `unsupported_encoding` | Unlinked: `unparsed` |
| `input_pending` | Only the unreadable file: `stale` |
| `missing_file`, `missing_anchor`, `case_mismatch`, `line_out_of_range`, `no_such_target` in documents | Unchanged |

### Facts and linking

1. **Extraction is a pure function of one file.** It binds what is visible inside the file and emits definitions,
   exports, imports and *open references*: name, qualifier, receiver expression, enclosing definition.
2. **One linker** resolves open references for new languages, in order: import, scope, receiver, unique, ambiguous.
3. **A language supplies** a grammar, a query file, small rules and a function from import text to files. Beyond 400
   lines (*initial*) it needs a decision.
4. **Incremental equals full.** The present invalidation rules stay (names, targets, importers, configuration, path
   existence, anchors), with one test per rule that fails without it. Rules that reach every site of a language are
   narrowed one at a time, after a profile.
5. **A failure stays local.** A file with syntax errors keeps the partial facts of its error tree, as today, in both
   paths; a parse that times out stores none. An unreadable file keeps its last facts marked `stale`; equality is
   required again once it can be read. While a file of a language was never read, `unique` in it carries a note.
6. **Locals are not search results** and are left out of answers unless asked for by position. Whether to stop storing
   them is a separate, measured step: the TypeScript and Rust resolvers read stored locals for receiver types, and
   constructor parameter properties are members.

TypeScript and Rust keep their present resolvers, mapped to levels.

Evidence, 2026-12-22, coverage only, no precision measured: a 130-line throwaway resolver over Graphify's 899 Python
files classed 35,041 of 108,679 calls as `exact` (23,188 inside the same file, 11,853 across files) and 435 as
`scoped`; 53,296 were external or had no target in the repository. provemap resolves none of them.

### Discovery

Inside a git work tree, ignore what git ignores, plus `.git` and `node_modules`. Elsewhere, skip a build directory only
with evidence, such as `target` beside `Cargo.toml` or `obj` beside a project file. `status` counts everything skipped
or unparsed; an answer mentions it only when it could change that answer.

### Answers

- Two read-only MCP tools, with the same commands on the CLI:
  - `explore(query)`: words, a symbol, a path, or `A -> B`. Returns the best definitions with source, the links among
    them, users, documents and impact.
  - `trace(target, op)`: `users`, `uses`, `impact`, `path`, `outline` or `drift`, across code, SQL and documents.
    Returns `file:line` lines.
- Plain text, grouped by symbol, without byte offsets or internal keys. Source lines carry their line number, so
  repository text cannot pass for an answer line; names and paths stay escaped.
- **Any reasonable target works:** bare method name, `Type::method`, `Type.method`, `file:name`, `name()`. An import
  alias stands for its definition. Several matches are listed, definitions first.
- **Text cross-check:** `users` and `impact` also search the indexed files for lines that use the name like the
  link kind (a call, an import), without its definitions and comments. The answer gives the count of unlinked lines and
  the first few. "No users" is said only when that count is zero.
- **Budget** (*initial*): `trace` 600 tokens, `explore` 3,000. A cut answer says what was cut, how to get the next
  part, and never drops a named definition.
- **Own edits:** a call may name files just changed and wait briefly for them, as today.
- **Recoverable problems are normal answers** with the nearest valid input. Tool errors are for refusals and faults.
- Each answer states the graph version and whether the files it shows match the disk.

Example (illustrative):

```text
trace fold_case users                                    graph 42, current
fold_case  fn  confine.rs:120
  exact   Root::resolve        confine.rs:210,233
  scoped  Watcher::classify    watch.rs:88
14 functions, 36 lines; tests: watch.rs, confine.rs
not linked: 2 call lines, main.rs:166,167 (inside a macro)
```

### SQL and documents

- **T-SQL:** procedures, functions, views, tables, triggers and types; `EXEC` calls, reads and writes; two-part names
  with a default schema. Literal dynamic SQL is at most `scoped`.
- **Code to SQL:** a string passed to a known database call is parsed as SQL and linked. The driver list is data.
- **Documents:** links, anchors and drift stay. A backtick mention links when unique, or when the same section cites its
  file or type. Code answers list their documents.

## Languages

| Stage | Languages | Condition |
|---|---|---|
| Now | TypeScript/TSX, Rust, Markdown | Mapped to levels |
| Step 3 | Python | Its grammar is pinned; proves the linker |
| Step 4 | T-SQL and code-to-SQL | The owner's grammar is pinned |
| Step 5 | The others in the owner's order: JavaScript, Go, Java, then C# | One pull request each, with a golden set; C# needs a new grammar crate |

JavaScript, Python, Go and Java keep their present by-name facts until their turn.

## Acceptance criteria and assertions

| Gate | Test | Pass | Today |
|---|---|---|---|
| G1 Questions | The 31 valid recorded questions plus at least 12 for Q4, Q5 and Q8 (Q7 in step 4), with expected facts checked by hand, first natural call, scored inside the answer budget | 85% correct *initial*, no wrong answer without a warning; the same on at least 10 questions the owner writes and the implementer does not see | 3 correct, 6 wrong |
| G2 Agent comparison | At least 12 tasks, half of them flow or impact, 3 runs each: `rg` only, provemap, and one existing graph tool. Correctness scored without knowing the arm | Below | Never measured |
| G3 Precision | Goldens per language and level, references that leave their definition scope reported apart | The floors above, `exact` with a Wilson lower bound of 0.98; TypeScript and Rust recall not below today's; one held-out run at the end | `resolved` 1.000 on development corpora |
| G4 Equality | One seeded lane over all languages, one test per invalidation rule, the corpus differentials | Incremental equals full | Holds |
| G5 Cost | CodeGraph tree and this repository, development machine | *Initial:* full build 45 s and 20 s; edit to answer p95 2 s; answer p95 500 ms; database at most 8 times the source in linked languages (JSON excluded); peak memory measured in step 1, then limited. Tightened as below | 85–98 s and 25–52 s; 17–65 s and about 1 s; not measured; 15 and about 20 times; not measured |

The safety tests (path confinement, read-only surface, no network) stay as they are.

**G5 tightens.** Step 1 fixes the procedure: a warm file cache, five full builds, and at least 50 edits and 50 queries for
each p95. After each step the next limit becomes the lower of the present limit and the measured value plus the spread
of its runs. Three builds of this repository took 52, 29 and 25 s, so a fixed small margin would fail on noise. A step
that adds a language or data may ask the owner for a higher limit, with the profile that explains it. Speed work never
lowers G1, G3 or G4.

**Dropped from 0001's A1:** the candidate coverage floor of 0.85 and the limit of 3 on the mean candidate set; the levels
replace them. **Dropped from 0002:** the competitor ratios of B7 and B8 and the time limit of B11.

**G2 and the stop rule.** Before the first run the task list, model, scorer and cost unit are written down. provemap
*gains* when, on flow and impact tasks, median cost is at least 15% lower (*initial*) than `rg` only and the difference
is larger than the spread between repeated `rg` runs, with no more failed tasks.

| After | No gain means |
|---|---|
| Step 1 | The owner decides, with the failures listed, whether the linker is worth building |
| Step 3 | The general graph stops. The owner chooses between a T-SQL and document-link tool and ending the project |

If the existing tool does as well as provemap, that is reported as plainly as a loss to `rg`.

## Later, only on evidence

Optional SCIP input (never deleting provemap's own references, ignored when it does not match the source), an overview
command, prompt hooks, rationale comments, XML and YAML. Each needs a question from Q1 to Q8 that fails without it.

## Contracts changed

architecture.md is rewritten to at most 400 lines. When the owner approves, new entries supersede, in whole or part:
D-015 and the 2026-12-04 decision that Rust method calls are never resolved; D-017 (feature ledger); D-019 (tool
surface); D-022 (documents); D-023 and D-025 (approval paths); D-024; D-029; D-033; D-034; D-036; D-037; D-038 (the frozen
branches, only if the owner agrees to drop them); D-039 (Linguist table); D-042; D-043. D-032 stays: one store and one
version, with the language on every row; only the checks for graphs of earlier builds go.

## Preservation

One version per transaction, snapshot reads, single writer, incremental equality, Markdown drift reasons, path
confinement and local-only operation. Each has a kept test in [plan.md](plan.md).
