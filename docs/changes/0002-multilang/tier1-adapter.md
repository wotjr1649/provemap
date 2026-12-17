# 0002-multilang — Tier 1 shared adapter contract (Python first)

Status: **proposed design, not an approved record.** Part of revision 5 (owner approval of 2026-12-17; proposal SHA-256
`84a45b0b…0326fbc`). Design only: no product code, no dependency added. Base: `poc/grammar-bump` at `588df02`
(`Extractor::tier`, `meta.partitions`, the S5-4 store guard and the conformance runner exist there).
Expected answers below are derived from the upstream query text and grammar documentation and have **not been run**;
the first fixture run that disagrees with a row is a defect in this contract, fixed by revising it, never by editing
the expected row to match the output.

## 1. The shared static-query adapter

**Shape.** One extractor type, `tier1::StaticQuery`, built from a per-language `const Spec`:
partition id, extension list, grammar (`tree_sitter::Language`), the grammar crate's `TAGS_QUERY` (compiled into the
binary by the crate; nothing is read from the analysed tree or the network), an optional `EXTRA_QUERY` of our own with
the same capture names (unused for Python), a `Rules` implementation, and the `(extractor, resolver)` versions.
Adding a language adds one `Spec`, one `Rules` file and its fixture; the runner, store, dispatch and MCP code do not change.

**Partition id and ownership.** The id equals the detector's label byte for byte (`python`, `go`, `c#`, `java`,
`javascript`), so `status` rows do not rename a language when it is promoted. `language(path)` returns the dialect
(`python`) when `detect(path, "") == id` (the way Markdown does it); extensions the detector cannot decide without
content stay unowned: such a file keeps the label, has no symbols and is tier-1 only by label (tested, documented).

**Extraction** (a pure function of language, path and text; BOM-less UTF-8, byte spans):
1. `index::parse` with the 10 s limit: timeout and parse failure keep their existing `parse_timeout` / `parse_error` statuses.
2. Run the compiled query. A pattern yields a fact only when it captures `@name` and exactly one `@definition.<k>` or
   `@reference.<k>`. Every other capture (`@doc`, `@module`, an unprefixed `@name`) is ignored, and so are the general
   predicates `#strip!`, `#set-adjacent!` and `#select-adjacent!`; a test fails when a pin brings any other
   non-text predicate.
3. A match whose captured node `has_error()` is dropped, not guessed (as the TypeScript extractor skips error nodes).
4. `Rules` fills what a tags file cannot say: the symbol kind (`class`/`function`/`method`/…), the qualified name and
   parent from enclosing scopes, a site's qualifier, and which captured names to drop (for example a definition's own
   name captured again as a reference). Scope names come from an explicit-stack traversal, never recursion, linear in nodes.
5. Output `Symbol` (`item_span` = the `@definition` node, `name_span` = `@name`, signature/visibility/attributes empty
   unless a language's rules say otherwise) and `Site` (`kind` = the reference suffix, `name`, `qualifier`).
   Duplicates differ by the store's ordinal. Output order is `(start byte, kind)`, so the result is deterministic.

**Resolution** (`resolve`; same partition only, architecture §7): look up `symbols` with `language = '<id>'`, the site's
name, and a kind allowed for the site kind (calls: function, method, class; type/class/implementation references: class,
interface, type; set per language in `Spec`). Then, for a site with qualifier / without:

| Targets | With a qualifier | Without |
|---|---|---|
| 0 | `unresolved` `no_such_target` | same |
| 1–10 | `candidate`, `receiver_unknown` | one: `candidate` `short_name`; 2–10: `candidate` `ambiguous_name` |
| more than 10 | `unresolved` `ambiguous_name`, `count` = number | same |

Edge kind from the reference suffix (`call`/`send` → `calls`, `class`/`type` → `type_ref`, `implementation` → `implements`);
decider `<py|go|cs|java|js>.name`. The edge constructor of this module has no `Resolved` path. `no_such_target` here means
"no definition with this exact spelling in this partition"; it is not a claim that no target exists (aliases, imports
and dynamic code are not followed). No new reason code is added.
Invalidation needs no new rule: a symbol change reaches the sites of the same partition that name it (rule 2); rules 3 to 5
return empty `Reach`. The conformance `mutation_rules` row marks the name rule `MustFail` and the others `NoOp`.

**Tier 1 is set and refused in four places.**
1. `StaticQuery::tier()` returns the constant 1; it is not read from `Spec`, and the trait default of 2 is never the
   source (a conformance row asserts `tier() == 1` for every Tier 1 adapter). The tier is part of `meta.partitions`
   (existing), so a graph is read only by an indexer with the same members and tiers.
2. Existing S5-4 guard (`index.rs`, `owner_tier`): a `resolved` edge whose **site** is owned by a language below tier 2
   fails the update.
3. **New target guard (a gap today).** The guard looks at the site's owner only, so a tier-2 site (a Markdown mention) could
   store `resolved` towards a tier-1 symbol. The write path also rejects a `resolved` edge with any target whose owner
   partition is below tier 2 (`StoreError::Invalid`, transaction rolls back), and `partition_rows_agree` reports such a stored
   edge as `Corrupt`.
4. Negative control: a test-only resolver mutant returns `Resolved` for a Tier 1 site and for a Markdown site that targets
   a Tier 1 symbol; both updates fail with the path and tier named, and a fresh graph stays unchanged.

**Where it plugs in.** `markdown::mixed()` (the only `Dispatch` constructor the product uses) gains the Tier 1 members; the
dispatch sort by name keeps one deterministic order. `COMPONENTS` gains `extractor.<id>` and `resolver.<id>`, so the engine
id and data directory change. The versions are bumped by hand, and a test pins `(grammar commit, BLAKE3 of the compiled
tags text, Spec digest)` next to them so a pin or query change without a bump fails. `status` lists the language with tier 1
and its file count; `explore` and `relations` read the `language` column and need no change; `drift` never lists a Tier 1
edge (a missing proof alone is never a broken link). The `status` sentence in architecture §8 and the §7 tier and Markdown
read-access sentences are updated in the same pull request.

## 2. Python on tree-sitter-python v0.25.0 (`293fdc02038ee2bf0e2e206711b69c90ac0d413f`)

Upstream `tags.scm` at that commit has exactly four patterns: module-level `identifier = …` (`definition.constant`),
`class_definition`, `function_definition`, and `call` whose function is an identifier or the last identifier of an
attribute (`reference.call`). The adapter adds no pattern.

| Construct | Result |
|---|---|
| `class C` (also nested or decorated) | symbol `class`; qualified `Outer.C` for nesting |
| `def f` / `async def f` at module level or inside a function | `function`; nested qualified `outer.inner` |
| `def m` directly in a class body | `method`, qualified `C.m` (kind by `Rules`) |
| `NAME = …` or `NAME: T = …` directly under the module | `constant` |
| `f(…)`, `obj.m(…)`, `a.b.m(…)` | call site; name = last identifier; qualifier = the receiver text when it is a dotted identifier chain, else none |
| Item span of a decorated definition | the `class_definition`/`function_definition` node, excluding its decorators |
| Not extracted, no row, no edge | imports and aliases (`import`, `from … as`), base classes, bare decorators, calls of calls (`f()()`, `getattr(o, n)()` outer part), subscript or lambda calls, `super()` receiver, class attributes, tuple/augmented/nested-block assignments, annotations, `__all__`, dynamic dispatch (`getattr`, `eval`, monkeypatching, `functools.partial`), docstrings |

Consequence: aliasing hides targets (`from m import f as g; g()` gives `no_such_target`), and a call through an object is
only ever a candidate set of every same-named method of the partition.

**Fixture** (`tests/fixtures/python`, four files, LF; a CRLF and a BOM copy are generated by the runner).

```python
# app/shapes.py
MAX_SIDES = 12

class Shape:
    def area(self):
        return 0

    def describe(self):
        return helper(self.area())

class Circle(Shape):
    def area(self):
        return area_of(self)

def helper(x):
    def inner(y):
        return y
    return inner(x)

# app/legacy.py
def helper(x, y):
    return x + y

# app/main.py
from app.shapes import Circle, helper as h

def run():
    c = Circle()
    c.area()
    h(1)
    getattr(c, "area")()
    print("ok")

@trace
def traced():
    run()

run()

# app/그래프.py
def 계산(값):
    return 계산(값 - 1)
```

Symbols (path, kind, qualified name): `shapes.py`: constant `MAX_SIDES`; class `Shape`; method `Shape.area`,
`Shape.describe`; class `Circle`; method `Circle.area`; function `helper`; function `helper.inner`. `legacy.py`: function
`helper`. `main.py`: function `run`, function `traced`. `그래프.py`: function `계산` (name span 4..10, bytes). The runner
also asserts every span against `cases.json` for the LF, CRLF and BOM variants (BOM variant spans equal the LF ones).

Sites and edges (all `calls`, decider `py.name`, none `resolved`):

| # | Site (file) | Edge |
|---|---|---|
| 1 | `helper(…)` in `describe` (shapes) | candidate `ambiguous_name`: shapes `helper`, legacy `helper` |
| 2 | `self.area()` (shapes), qualifier `self` | candidate `receiver_unknown`: `Shape.area`, `Circle.area` |
| 3 | `area_of(self)` | unresolved `no_such_target` |
| 4 | `inner(x)` | candidate `short_name`: `helper.inner` |
| 5 | `Circle()` (main) | candidate `short_name`: class `Circle` |
| 6 | `c.area()`, qualifier `c` | candidate `receiver_unknown`: `Shape.area`, `Circle.area` |
| 7 | `h(1)` | unresolved `no_such_target` (alias not followed) |
| 8 | `getattr(c, "area")` (inner call only) | unresolved `no_such_target` |
| 9 | `print("ok")` | unresolved `no_such_target` |
| 10, 11 | `run()` in `traced`; `run()` at module level | candidate `short_name`: `run` |
| 12 | `계산(값 - 1)` | candidate `short_name`: `계산` |

No site exists for `from … import`, `class Circle(Shape)`'s base, `@trace`, or the outer call of `getattr(c, "area")()`.

Edits (each must keep incremental = full): delete `legacy.py` → site 1 becomes candidate `short_name` `helper`; rename
`helper` in shapes → site 1 targets legacy only and site 4 is unaffected; add a second `Circle` class elsewhere → site 5
becomes `ambiguous_name`.

MCP checks on the mixed fixture, through the product binary: `explore` `area` with `languages: ["python"]` returns the two
methods, each with incoming candidate count 2 and no resolved; `relations` of class `Circle`, direction `in`, returns one
edge from `main.py` (site 5) with status `candidate`, reason `short_name`, decider `py.name`; `status` lists `python`,
kind `programming`, tier 1, 4 files and zero `resolved` edges from it; the deletion and rename above change the answers at
the next `graph_version`.

## 3. Go, C#, Java and JavaScript/JSX later: a grammar, a query and rules only

Each addition is a `Spec`, a `Rules` file, a fixture directory with `cases.json` and `mutations.json`, an adapter entry
beside the existing ones, two `COMPONENTS` lines and a row in `docs/language-support.md`. Upstream captures below are from
each pin's `queries/tags.scm`; "gaps" must be closed by a rule or listed as an out-of-scope construct (as in §2) before the
language counts.

| Id (label) | Pin and source | Upstream definitions / references | Gaps to settle in `Rules` |
|---|---|---|---|
| `go` | tree-sitter-go v0.25.0 `1547678a…`, registry crate | function, method, type / call, type | method qualified as `Recv.M` from the receiver type; the `type_spec` name also matches the reference pattern (drop it); package `var`/`const`/`import`/`package` patterns have no prefix and are ignored; struct and interface kinds from the `type` field |
| `c#` | tree-sitter-c-sharp v0.24.0 `d4bbe181…`, registry crate (v0.25.0 `3db5b2b5…` only after 2026-12-23) | class, interface, method, namespace / class, interface, send | struct, enum, record, constructor, property absent; file-scoped namespaces; unqualified method calls (`Foo()`) absent; duplicate `@module` pattern ignored; qualified name from namespace and nesting |
| `java` | owner fork wotjr1649/tree-sitter-java v3.1.0 `e4705f14…`, git rev | class, method, interface / call (with argument list), implementation, class | enum, record, constructor, field absent; qualified name from package and nesting; overloads are candidate sets |
| `javascript` | owner fork wotjr1649/tree-sitter-javascript v6.0.0 `e1604aa7…`, git rev | method, class, function (declared, expression, arrow, assigned, pair), constant / call, class | `require` calls are excluded by the query; `export default`, destructuring, `module.exports` absent; one grammar serves `.js`, `.jsx`, `.mjs`, `.cjs` |

**One source per language.** The owner forks keep the registry crate names, and a registry crate and its fork export the same C
symbol (`tree_sitter_java`, `tree_sitter_javascript`); linking both is undefined. `Cargo.lock` must hold exactly one package of each
grammar name with the pinned source (a registry checksum, or the git commit), checked by a test that reads `Cargo.lock`;
`cargo deny` gains the two fork URLs in `allow-git`. `tree-sitter-typescript` v5.0.0 compiles only its own
`typescript` and `tsx` parsers, so no symbol clashes with the JavaScript fork.

**JavaScript ownership transition (today the TypeScript partition owns `.js .jsx .mjs .cjs`).**
1. `TypeScript::language` stops claiming those four extensions; `javascript` claims them. A test over every path in the
   detection manifest requires at most one member to claim a path (`Dispatch` otherwise picks by name, which would hand
   everything to `javascript`).
2. The JavaScript extractor also emits, in its own partition and with unchanged kinds and attributes, the two side inputs
   TypeScript reads today: `ambient_module` symbols and the `reference` symbols (`jspath`, `jstypes`, `jsspec`), by
   calling the existing `javascript_symbols` and `reference_symbols`. The TypeScript resolver reads exactly those two kinds from
   `javascript` through a rule named in architecture §7 (it reads `language IN ('typescript','javascript')` for those kinds
   only); the §7 scan test is extended to list the exception.
3. A new `Extractor` hook, default `false`, lets TypeScript's proof view keep seeing the four extensions as ordinary paths
   although another partition owns them (otherwise every `./x.js` probe becomes "unknown" and loses today's proofs).
   TypeScript's `importers`, `walk_input` and rule 5 test the extensions explicitly, so adding, removing or changing a
   JavaScript file still re-resolves TypeScript sites as now.
4. Status counts these files under `javascript` (tier 1) instead of `typescript`; architecture §8 is updated. The TypeScript
   extractor and resolver versions are bumped (new engine id, new data directory; no migration).
5. Tests (below) assert that the canonical dump of **TypeScript-partition edges** on the existing TypeScript differential and
   mixed fixtures, which contain JavaScript side inputs, is byte-identical before and after the transition.

**Markdown.** The symbol lookup (`markdown/resolve.rs`, `language IN ('typescript','rust')`) gains the Tier 1 ids by an
explicit list. When any target of a mention is a Tier 1 symbol the edge is at most `candidate` (`short_name` for one,
`ambiguous_name` for several), so adding a Tier 1 definition of an already documented name can turn a `resolved` mention
into a `candidate` with both targets (uniqueness is across every visible language). `path#Name` into a Tier 1 file whose
extractor lacks `Name` is `unresolved` `external`, which `drift` does not list. A link to a file stays `resolved` by the
file rule. Tier 1 resolvers never read Markdown or another language's symbols.

## 4. Verification (every addition; Python is the first)

| Area | Test (all on Windows; failures kept with inputs) |
|---|---|
| Fixtures | §2 symbols, sites, edges, spans; negative rows for each out-of-scope construct (no row, no edge) |
| Malformed | unterminated `def`/string/bracket: no panic, matches with error nodes dropped, others kept, `parse_status` as for other languages; over-limit file and parse timeout use the runner's `OverLimit` row |
| Encoding | non-ASCII path and identifiers (§2), CRLF, BOM, lone `\r`; spans equal across variants after offset |
| Limits | 20,000 nested scopes complete within the parse limit with no stack overflow; a candidate set above 10 gives `unresolved` `ambiguous_name` with the count |
| Zero false resolutions | no `resolved` edge from or towards a Tier 1 symbol in any fixture, seed or mixed run; the §1 negative control passes; a source scan fails on `Status::Resolved` under `tier1/` |
| Collisions | one fixture spells `Circle`, `helper`, `area` in Rust, TypeScript, Python, Markdown and (when added) each later language, in different folders; every code site's candidates stay in its own partition; a Markdown mention of `Circle` has all visible targets and is a candidate |
| Markdown | link to `app/shapes.py` is `resolved` (file rule); mention or `app/shapes.py#Circle` is `candidate`; `#Nope` is `unresolved external` and absent from `drift` |
| Incremental = full | the conformance runner's rows (parse, extract, resolve, incremental, rebuild identity, query) for the adapter; Tier 1 edit generators: add or delete a same-named definition in another file, rename, delete the file, edit a body |
| Seeds | 50 seeds on the small fixture per language and 50 on the expanding mixed fixture, with the invalidator mutation test (rule 2 `MustFail`); the 1,000 full-corpus seeds wait for authorized pinned inputs |
| Mixed | a **new** expanding mixed fixture (Rust, TypeScript, Markdown, Python, then each language) beside the unchanged original; per-pair negative cases; editing one language re-resolves no site of another except through a listed rule; B5 rebuild identity with reversed order and 1/N workers |
| JS transition | §3 item 5 dump equality; all four extensions imported from TypeScript and the reverse; add, rename, remove of a `.js` file changes TypeScript answers as before; `status` moves the files to `javascript`; ownership uniqueness test |
| Tier and engine | `tier() == 1`; `meta.partitions` holds the id with 1; a graph from another set is refused; version-pin test (§1); `Cargo.lock` one-source test |
| B1 | the detection manifest keeps its Python, Go and C# examples (expected tier follows the promotion); `tier0_files_have_no_facts` and the tier-0 control tests move to **three genuine detection-only controls**, for example Fortran, Ada and Prolog, each chosen at implementation from an extension the frozen detector maps to one programming language, absent from every partition and from the planned lists in revision 5; ambiguous-extension, unknown and ignored-file checks stay |
| Query | the §2 MCP checks through the product binary, with `db_epoch` and `graph_version` |
| Budgets | CI stays within B11's 10 minutes: record the `ci` wall time before and after the Python pull request, with build time and `provemap.exe` size; per-language seeds run as separate test filters in the existing parallel jobs. Any change to `.github/` is its own approved pull request. No timing or footprint claim is made by this document |

## 5. Files, dependencies and open decisions

New: `crates/provemap-engine/src/tier1/` (`mod.rs`, `python.rs`), `tests/fixtures/python/`, `tests/fixtures/mixed-tier1/`,
`tests/conformance/python_adapter.rs`, `tests/tier1.rs`. Changed: `Cargo.toml`, `crates/provemap-engine/Cargo.toml`, `Cargo.lock`,
`src/lib.rs`, `src/data_dir.rs` (`COMPONENTS`), `src/index.rs` and `src/store.rs` (target guard), `src/markdown/mod.rs`
(`mixed()`), `src/markdown/resolve.rs`, `tests/detect.rs` (controls), `docs/architecture.md` (§3, §7, §8),
`docs/language-support.md`, `docs/development.md` (test table). Later: `deny.toml`, `typescript/mod.rs`, `typescript/resolve.rs`, and
`eval/` plus `crates/provemap-eval/` for corpora (separately authorized). The pull request touches `Cargo.toml`,
`Cargo.lock` and `docs/architecture.md`, so it needs the owner's merge approval.

Dependency for Python: `tree-sitter-python = "=0.25.0"` from the registry (published 2025-09-11, MIT, depends only on
`tree-sitter-language` 0.1, already locked, and the build dependency `cc`); the crate's `.cargo_vcs_info.json` commit must equal
`293fdc02…`; `cargo deny check licenses sources bans` passes; every cargo command uses `--locked` except the one that updates the
lock. Go v0.25.0 (2025-08-29) and C# v0.24.0 (2026-11-18) are registry crates over seven days old; Java and JavaScript are git
dependencies pinned by full commit (§3). Each needs the owner's decision naming source and pin before it is added, recorded in
`status.md`.

Open for the reviewer and owner:
1. The repo rule says each dependency *upgrade* is its own pull request; this plan adds Python with its adapter in one pull request.
2. Demotion of an existing `resolved` Markdown mention when a Tier 1 definition of the same name appears (§3 Markdown).
3. `unresolved external` for a missing name in a Tier 1 file (§3 Markdown) instead of a new reason code.
4. The proof-view hook that keeps JavaScript paths visible to TypeScript (§3 item 3); the alternative is accepting lost proofs.
5. Whether C# waits for v0.25.0 (2026-12-23) or starts on v0.24.0.
