# Spec: provemap answers

Goal: see [intent.md](intent.md). Status: **draft**. Every number marked *initial* is a proposal without evidence
behind the exact value; it is fixed after the first measurement and not lowered to pass.

**The product in one sentence:** one answer an agent can act on, over code, SQL and documents, with the proof behind
each link named and the gaps stated, from one local index that serves every session. Which tool each part comes from,
and which idea yields where they conflict, is in [reference-tools.md](reference-tools.md), section 6.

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

| Level | Meaning | Precision floor | Stored |
|---|---|---|---|
| `exact` | A link: lexical scope, or an import, path or anchor followed to one target | 0.99 | Yes |
| `scoped` | A link: the receiver or owner is known (`self`, a declared or constructed type, the same class or package) and the member is found on it | 0.95 *initial* | Yes |
| `possible` | **Not a link:** definitions that share the name and a compatible kind, when neither rule applies | none | No; looked up when answering |

- Only links count in paths, impact and totals. `possible` targets are listed apart, with their number and the reason.
- A path is as certain as its weakest link.
- Being the only definition of a name proves nothing, because the real target may lie outside the repository. Of 3,007
  such Python calls in Graphify's tree, 2,600 have the name of a standard-library method; the only definitions of
  `read_text` (1,405 calls) and `endswith` (686) are test doubles. Of 12,470 TypeScript member calls with one by-name
  candidate in CodeGraph's tree, 6,570 have the name of a built-in method.
- A definition in a test or fixture is a `possible` target only for references that are themselves in one.
- Precision is reported per language and level against goldens. A level below its floor in a language is shown as
  `possible` there until it is fixed.
- A guard is added only for a wrong link seen in real code. Other known limits are documented.

Today's states map as follows. Document reasons stay as they are, because `drift` reports them.

| Today | Becomes |
|---|---|
| `resolved` by `*.local`, `*.path`, `rust.macro`, `ts.import`, `md.*` | `exact` |
| `resolved` by `rust.field`, `ts.this`, `ts.member` | `scoped` |
| One target by `rust.local`, `rust.path` or `rust.field`, with `macro_unexpanded` | `possible` until step 2 records the state reached without the macro reason. Today that reason overwrites the state, and the later checks for work limits and unsure visibility (`rust/resolve.rs:421-428`) are skipped; they must run first. Then: what is still `resolved` gets its level, with a note, and G3 reports these apart |
| One target by `rust.path` with `cfg_unknown` | `possible` |
| Any other `candidate`, including every `rust.method` and `rust.orphan`; count only (`ambiguous_name`, `ambiguous_schema`) | `possible` |
| `receiver_unknown` without a target | Unlinked: `unknown receiver` |
| `cfg_unknown` on an import without a target | Unlinked: `import not proven`; most are packages or built-ins |
| `external`, `outside_root` | Unlinked: `external`, unless the import names a package of this repository ("Facts and linking") |
| `no_such_target`, `not_extracted` in code | Unlinked: `missing` |
| Dynamic arguments and SQL, `macro_unexpanded` and other `cfg_unknown` without a target | Unlinked: `dynamic` |
| `parse_error`, `unsupported_encoding` | Unlinked: `unparsed` |
| `input_pending` | Only the unreadable file: `stale` (step 4; until then the answer names the file that blocks it) |
| `missing_file`, `missing_anchor`, `case_mismatch`, `line_out_of_range`, `no_such_target` in documents | Unchanged |

### Facts and linking

1. **Extraction is a pure function of one file.** It binds what is visible inside the file and emits definitions,
   exports, imports and *open references*: name, qualifier, receiver expression, enclosing definition.
2. **One linker** resolves open references for new languages, in order: scope, import, receiver. Nothing else makes a
   link.
3. **A language supplies** a grammar, a query file, small rules and a function from import text to files. Beyond 400
   lines (*initial*) it needs a decision.
4. **Incremental equals full.** The present invalidation rules stay (names, targets, importers, configuration, path
   existence, anchors), with one test per rule that fails without it. `possible` targets are not stored, so they cannot
   go stale (from step 4; until then today's stored candidates are only shown as `possible`). Rules that reach every
   site of a language are narrowed one at a time, after a profile.
5. **A failure stays local.** A file with syntax errors keeps the partial facts of its error tree, as today, in both
   paths; a parse that times out stores none. An unreadable file keeps its last facts marked `stale`; equality is
   required again once it can be read. A file that was never read is named in every answer about its language.
6. **Locals are not search results** and are left out of answers unless asked for by position. Whether to stop storing
   them is a separate, measured step: the TypeScript and Rust resolvers read stored locals for receiver types, and
   constructor parameter properties are members.

TypeScript and Rust keep their present resolvers, mapped to levels, with one new rule each:

- **Rust:** a method call whose receiver type the rules know looks up that type's methods, as field access does. Today
  every method call is matched by name only (`rust/resolve.rs`, `member`).
- **TypeScript:** an import by package name is followed when exactly one indexed `package.json` has that `name`: to the
  file its `exports`, `types` or `main` gives. When that file is not indexed, as with build output, the package's
  definitions of the imported name are `possible`. Today such an import is called `external`.

Evidence, 2026-12-22: a 130-line throwaway resolver over Graphify's 899 Python files (`2229fd5`). Its counter finds
108,679 calls (provemap's own finds 108,651 call sites).

| Class | Calls |
|---|---|
| `exact` | 35,041: 23,188 in the same file, 11,853 across files |
| `scoped` | 435 |
| `possible`: one definition of the name, several | 3,007; 15,245 |
| External, or no target in the repository | 53,296 |
| Local values and computed callees | 1,655 |

provemap resolves none of them today. **Precision:** of 225 links drawn at random, all 225 were right: `exact` across
files 120, in the same file 45, `scoped` 60 (95% Wilson lower bounds 0.969, 0.921, 0.940). Judges who did not see the
resolver's answer found each target by reading. Limits: one repository, judges are language models, and missed links
were not measured.

### Discovery

Inside a git work tree, ignore what git ignores, plus `.git` and `node_modules`. Elsewhere, skip a build directory only
with evidence, such as `target` beside `Cargo.toml` or `obj` beside a project file.

**File-system links are not supported.** A symbolic link, junction or other reparse point is skipped and counted in
`status`: never followed, and its target never read or interpreted, in `node_modules` or elsewhere. That one check is a
safety rule, not a feature: without it Windows follows the link, possibly out of the repository or in a circle.
CodeGraph follows links and pays with exceptions to its own root check (`allowSymlinkEscape`, `src/utils.ts:193`).

**Every file has a role:** `code`, `test`, `fixture`, `generated`, `document` or `data`, from one small table of
directory names, file-name patterns and generated-file headers. A configuration, key or unrecognised file is `data`.
Definitions inside a Rust `#[cfg(test)]` module have the role `test` whatever their file. Fixtures are indexed and
marked, not hidden. Roles decide which files answer Q4's "which tests", order results (code, documents, tests, then
fixtures and generated files), limit `possible` targets, and decide what may be quoted.

`status` counts files by language and role and everything skipped or unparsed; an answer mentions a gap only when it
could change that answer.

### Answers

- **One read-only MCP tool,** `explore(query, view?)`, with the same commands on the CLI. `status` is CLI only.
  - Without `view`: words, symbols, a path, or `A -> B`. Returns the best definitions with source, the links among
    them, users, documents and impact.
  - `view` is `users`, `uses`, `impact`, `path`, `outline` or `drift`, across code, SQL and documents. Returns
    `file:line` lines, each with its source line.
  - CodeGraph removed its separate trace tool because agents rarely picked it. G2 records which views agents use; an
    unused one is removed.
- **Every place is shown with its source line.** A bare position makes the agent open the file again.
- **An answer says whether it is complete, and on what ground.** `complete` appears only when every text line that uses
  the name is accounted for (linked, a use of another definition, a comment or a string), no file that could hold a use
  is unread or unparsed, and nothing was cut. It means complete *by name*: a name computed at run time is not covered.
  Otherwise the answer lists what is open, with its lines. A wrong `complete` is a wrong answer in G1.
- **What an answer leaves open, the agent goes after.** So a path answer gives every route, or their number and how the
  others differ, and an impact answer says which functions on the way have no user.
- **The tool description states two facts,** not an order: the answer already includes the text search, and says when it
  is complete. Telling agents to prefer a graph tool raised cost by 48% in one test.
- Plain text, grouped by symbol, without byte offsets or internal keys. Source lines carry their line number, so
  repository text cannot pass for an answer line; names and paths stay escaped.
- **Any reasonable target works:** bare method name, `Type::method`, `Type.method`, `file:name`, `name()`. An import
  alias stands for its definition. Several matches are listed, definitions first.
- **Words:** a query that names no symbol or path is matched word by word against names split at case changes, digits
  and underscores, headings, and, at half weight, file names. Question words are dropped and endings ignored (`merged`
  finds `merge`). Order: by role; within each, the sum of matched words with rare words worth
  more, then links from other files. If nothing matches, the answer names the words and suggests `rg`. Tried on the
  four recorded word questions over the four databases of 2026-12-22 (`words3.py`, kept with them), this order put a
  fitting definition first in three. It missed "how are duplicate nodes merged", because that code says `dedupe`;
  synonyms are not attempted.
- **Paths that stop:** when no chain of links reaches B, the answer gives the number of open ends (calls from A onwards
  that could not be linked) and the first five, nearest to B by file, each with its call site, reason (callback, macro,
  unknown receiver) and `possible` targets. "No path" is said only when no end was left open.
- **Text cross-check:** `users` and `impact` also search the indexed code and document files, linked language or not,
  for lines that use the name like the link kind (a call, an import), without its definitions. The answer gives the
  number of unlinked lines and the first few; above 50 (*initial*), the number per directory. Lines that name it only in
  a comment, string or document are listed after them: a rename must change those too, and in one study every graph arm
  failed on such a comment. "No users" is said only when links, `possible` users and unlinked lines are all zero.
  Matching lines in `data` files are only counted.
- **Budget** (*initial*): 1,000 tokens with a `view` (the trial's answers took 175 to 910), 3,000 without, a token counted as four characters. It does not grow
  with the repository, because answer size is a main cost. Named definitions come first; one that is too long is cut to
  its signature and first lines, with the lines to read next. A cut answer says what was cut and how to get it.
- **No answer quotes a `data` file:** it, or a definition in it, is shown by name and path only. The rule names what may
  be quoted, not what may not, so an unknown kind of file is safe. A client's own ignore rules do not bind an MCP
  server, and CodeGraph once printed a password this way. provemap did too, by two routes: the first 1,024 characters of
  any file (`answer.rs`, `snippets`), and whole configuration files stored as a `signature` (`typescript/mod.rs`,
  `config_symbol`). Both are closed on the branch `fix/config-text-in-answers`, ahead of step 1. A credential written in
  source code is still quoted.
- **Own edits:** a call may name files just changed and wait briefly for them, as today.
- **Recoverable problems are normal answers** with the nearest valid input. Tool errors are for refusals and faults.
  The CLI exits with 0 for an answer, 3 when one name matches several definitions and 4 when nothing matches, as
  Graphify does.
- Each answer states the graph version and whether the files it shows match the disk.

Example (illustrative):

```text
explore fold_case view=users                       graph 42, current
fold_case  fn  confine.rs:120
  exact   Root::resolve        confine.rs:210,233
  scoped  Watcher::classify    watch.rs:88
14 functions, 36 lines; tests: watch.rs, confine.rs
possible: 3 calls, unknown receiver: cli.rs:41,77,90
text only: 2 call lines, main.rs:166,167 (inside a macro)
```

### SQL and documents

- **T-SQL:** procedures, functions, views, tables, triggers and types; `EXEC` calls, reads and writes; two-part names
  with a default schema. Literal dynamic SQL is at most `scoped`.
- **Code to SQL:** a string passed to a known database call is linked, whether it is a statement or a procedure name
  (`request.execute('dbo.usp_x')`). The driver list is data. The closest precedent is CodeGraph's link from Java
  methods to MyBatis XML statements.
- **Documents:** links, anchors and drift stay. A backtick mention links when it names a path, or when the same section
  cites its file or type; otherwise it is `possible`. Code answers list their documents.

## Languages

| Step | Languages | Condition |
|---|---|---|
| Now | TypeScript/TSX, Rust, Markdown | Mapped to levels in step 2 |
| 2 | Python | Its grammar is pinned; proves the linker |
| 5 | T-SQL and code-to-SQL | The owner's grammar is pinned. Proposed corpus, both MIT and read as text: `microsoft/durabletask-mssql` at `b883c1e` (procedures and schema scripts) and `Azure-Samples/azure-sql-db-python-rest-api` at `d662cb9` (Python calling procedures by name). A TypeScript case is written as a fixture, because no licensed one was found |
| 6 | The others in the owner's order: JavaScript, Go, Java, then C# | One pull request each, with a golden set; C# needs a new grammar crate |

JavaScript, Python, Go and Java keep their present by-name facts until their turn; answers show them as `possible`.

## Acceptance criteria and assertions

| Gate | Test | Pass | Today |
|---|---|---|---|
| G1 Questions | The 31 valid recorded questions plus at least 12 for Q4, Q5 and Q8 (Q7 in step 5), expected facts checked by hand, scored inside the answer budget | Each question is assigned to the step whose rules must answer it, and passes from then on: 25 of the 31 from step 1, 30 from step 2. No unexcused wrong answer and no wrong `complete`. At least 8 of 10 (*initial*) questions the owner writes and the implementer does not see | 3 correct, 6 wrong |
| G2 Agent comparison | At least 12 tasks, half of them flow or impact, 3 runs each: `rg` only, provemap, and one existing graph tool. Correctness scored without knowing the arm | Below | Never measured |
| G3 Precision | Goldens per language and level, references that leave their definition scope reported apart. Also reported: the share of code files with a link from another file | The floors above, `exact` with a Wilson lower bound of 0.98; TypeScript and Rust recall not below today's; one held-out run at the end | `resolved` 1.000 on development corpora; the Python trial above |
| G4 Equality | One seeded lane over all languages, one test per invalidation rule, the corpus differentials | Incremental equals full | Holds |
| G5 Cost | CodeGraph tree and this repository, development machine | Edit to answer p95 2 s from step 1 (*initial*). The rest until step 4: not worse than today. From step 4, *initial:* full build 60 s and 20 s; answer p95 500 ms; database at most 10 times the source in linked languages (JSON excluded); peak memory measured in step 1, then limited | 85–98 s and 25–52 s; 17–65 s and about 1 s; not measured; 15 and about 20 times; not measured |

The safety tests (path confinement, read-only surface, no network) stay as they are.

**G1's assignment** was made from the rules, not from a run. Step 2: four on Graphify that need Python links (users,
uses and impact) and one on this repository that needs a Rust method's receiver. Not expected: "how are duplicate nodes
merged", whose code says `dedupe`. A question moves to a later step only with the owner's approval.

**G3's judge for Python** is a blind sample: links and call sites drawn at random, each target found by a judge who does
not see provemap's answer; disagreements are settled by hand against the source. 189 links without an error give the
0.98 bound. Call sites that got no link are sampled too, because that is where missed links are. No new tool is needed;
pyright would be a second judge if the owner allows it. Its call hierarchy is not evaluated.

**G1 is run by rule.** The question text is fixed. `query` is the names in the question, or its words when it names
none; `view` is fixed by the question's type. A wrong answer is excused only by a warning that names the gap that
caused it.

**Where G5's limits come from.** A profile with switchable prototypes on the CodeGraph tree, 2026-12-22, at `0c13d84`,
while other work kept up to 13 cores busy, so times are rough and only large differences count:

| Change | Effect | Graph |
|---|---|---|
| Re-resolve only files that can see a changed export; ignore byte offsets and unread `package.json` fields | An edit that took 37–91 s takes 0.3–3 s | Equal to a full rebuild in the edits tried. The prototype follows relative imports only |
| Do not store references to local variables (the locals themselves stay) | Database 454 to 303 MB | Other links not compared yet |
| Create two indexes after the first build | Full build median 132 to 106 s | Same |
| Do not store name-only candidates | Full build 132 to 112 s, database 428 MB | As intended by "Evidence" |
| All together | Full build 48–91 s, database 273 MB, edits 0.3–5.4 s | Edits equal to a full rebuild |
| One pass on first build; a wider name index for Rust | No gain seen | Not adopted |

**G5 tightens.** Warm file cache. The value is the median of five full builds, and the median p95 of five batches of 20
edits and 50 queries; the spread is the largest minus the smallest of the five. After each step from 4 on, the next
limit is the lower of the present limit and the value plus its spread. A step that adds a language or data may ask the
owner for a higher limit, with the profile that explains it. Speed work never lowers G1, G3 or G4.

**Dropped from 0001's A1:** the candidate coverage floor of 0.85 and the limit of 3 on the mean candidate set; the
levels replace them. **Dropped from 0002:** the competitor ratios of B7 and B8 and the time limit of B11.

### G2 and the stop rule

Before each run the task list, model, scorer and cost unit are written down. Every arm runs with the other tools' MCP
servers and commands blocked, and blocked attempts are counted: CodeGraph's authors saw 26 of 28 control runs reach the
graph through the shell. Tasks come from trees where provemap has links: TypeScript and Rust in the first run, Python
too in the second.

provemap *gains* over another arm on flow and impact tasks when one of these holds:

- fewer tasks fail, and median cost is not higher; or
- no more tasks fail, and median cost is at least 15% lower (*initial*).

A task fails when most of its runs give a wrong or incomplete answer. The difference is taken per task between medians
of its runs, and counts only when its 95% bootstrap interval, resampled over tasks, excludes zero.

For every task the run also records what the agent searched after a provemap answer. That is the list of what the
answer lacked, and the first thing to fix.

The first run gives a direction and the spread, not a verdict: a published comparison of 17 tasks with 3 runs each had
an interval 18 points wide. That spread sets the size of the second run, so that it can show the 15%. If the owner buys
a smaller one and it shows no gain, the result is *unclear*.

| After | Result | Means |
|---|---|---|
| Step 1 | Any | The owner decides, with the failures and the searches after an answer listed. Without a sign of gain, a small T-SQL probe (procedures, `EXEC`, strings to procedures) may go before Python |
| Step 2 | Gain over `rg` | Continue |
| Step 2 | Unclear | The owner decides: a larger run, or stop |
| Step 2 | No gain | The answers are changed once, by what the agents still searched for, and measured again. Without a gain then, the owner chooses between a T-SQL and document-link tool and ending the project |
| Either | The existing tool does as well as provemap, or better | The owner decides whether to adopt it and keep only what it lacks: T-SQL, code-to-SQL, drift |

## Later, only on evidence

Optional SCIP input, with a guard against replacing it by weaker links; links through callbacks and events; an overview
command; rationale comments; MyBatis XML and YAML; prompt hooks. Each needs a question from Q1 to Q8 that fails without
it. Until then compilers judge the goldens (`tsc` and rust-analyzer today; blind samples for Python) and are
not input.

## Contracts changed

architecture.md is rewritten to at most 400 lines. When the owner approves, new entries supersede, in whole or part:
D-015 and the 2026-12-04 decision that Rust method calls are never resolved; D-017 (feature ledger); D-019 (tool
surface); D-022 (documents); D-023 and D-025 (approval paths); D-024; D-029; D-033; D-034; D-036; D-037; D-038 (the
frozen branches, only if the owner agrees to drop them); D-039 (Linguist table); D-042; D-043. D-032 stays: one store
and one version, with the language on every row; only the checks for graphs of earlier builds go.

## Preservation

One version per transaction, snapshot reads, single writer, incremental equality, Markdown drift reasons, path
confinement and local-only operation. Each has a kept test in [plan.md](plan.md).
