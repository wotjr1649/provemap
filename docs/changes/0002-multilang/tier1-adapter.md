# 0002-multilang — Tier 1 shared adapter contract (Python first)

Status: **implemented design, revision 2 (after independent review of revision 1), not an approved record.** Part of
revision 5 (owner approval of 2026-12-17; proposal SHA-256 `84a45b0b…0326fbc`). Revised on 2026-12-18 with the owner's
approval (`status.md` Log): the wording of §1 (Spec rows, the `Rules` hooks) and the `java` row of §3; and on 2026-12-18, again with the
owner's approval (`status.md` Log), §3 "JavaScript ownership transition" steps 2 and 3 (the side inputs are emitted for the four extensions
only; `shares` covers every path the detector gives JavaScript). Written before the product code, which is in
`crates/provemap-engine/src/tier1/`; base: `main` at `7841bcd` (`Extractor::tier`, `meta.partitions`,
the S5-4 store guard, the conformance runner and the owner's F1 rule for TypeScript exist there).
Expected answers below are derived from the upstream query text and grammar documentation and had **not been run** when
written; the first fixture run that disagrees with a row is a defect in this contract, fixed by revising it, never by editing
the expected row to match the output. Rows that depend on how the grammar recovers from an error are written as
invariants plus a tree precondition the test checks first.

## 1. The shared static-query adapter

**Shape.** One extractor type, `tier1::StaticQuery`, built from a per-language `const Spec`: partition id, extension
list, grammar (`tree_sitter::Language`), the grammar crate's `TAGS_QUERY` (compiled into the binary by the crate; nothing
is read from the analysed tree or the network), an optional `EXTRA_QUERY` of our own with the same capture names (all four
languages of §2 and §3 use one since the owner's decision of 2026-12-29), the tables below, a `Rules` implementation and the `(extractor, resolver)` versions. Adding a language adds
one `Spec`, one `Rules` file and its fixture; the runner, store, dispatch and MCP code do not change (the JavaScript
transition in §3 is the one exception and is its own step). A hook a row needs that `Rules` lacks is added to `Rules` once,
with a default that changes nothing, so that the languages already there keep their output.

**What a language may supply (`Rules`).** `scope_name`, `symbol_kind` and `qualifier` are required; the other hooks have a default, and a language overrides only what its rows say.
`scope_name` (the name a node adds to the qualified names inside it, and marks it as a scope for rule 4 of Extraction);
`symbol_kind` (the kind of a definition from its `@definition` node and enclosing scope); `name` (the looked-up name of a
captured `@name` node, given whether it is a definition and its parent node, or none to drop the fact); `qualifier` (a site's
qualifier from the parent node); `prefix` (what every top-level qualified name of a file starts with, a Java package); `owner`
(the owner of a top-level definition that no scope encloses, a Go method's receiver type); `ref_edge` (which row of `refs` a
reference takes when several rows share its suffix, see below); `bound` (the names a definition's captured `@name` node
binds: the node itself, or the identifiers of a destructuring pattern or a tuple or list target, which a query cannot
follow down); `holds_locals` (whether what a value is bound to inside a node is a local or a member: a JavaScript
function or class static block and the initializer of a `for`, a Python function or class). None of them reads another file, the store or the network.

`Spec` tables, one row per upstream capture suffix the language uses: `defs: suffix → symbol kind` (for example
`definition.function → function`, `method` by `Rules` where the container says so) and `refs: suffix → (edge kind, target
symbol kinds)`. A `refs` suffix may have more than one row, each with its own edge kind, when `Rules::ref_edge` picks between
them from the captured node (the first row is the default; a pick that names no row of that suffix falls back to it); resolution
finds the row by edge kind and suffix. A suffix without a row is ignored; a language is not added until every suffix its pinned `tags.scm` uses has
a row or is listed as ignored (§3 names them).

**Partition id and ownership.** The id equals the detector's label byte for byte (`python`, `go`, `c#`, `java`,
`javascript`), so `status` rows do not rename a language when it is promoted. `language(path)` returns the dialect when
`detect(path, "") == id` (the way Markdown does it); extensions the detector cannot decide without content stay unowned:
such a file keeps the label, has no symbols and shows the language's tier in `status` by label only (tested, documented).

**Extraction** (a pure function of language, path and text; BOM-less UTF-8, byte spans):
1. `index::parse` with the 10 s limit: timeout and parse failure keep their existing `parse_timeout` / `parse_error` statuses.
2. Run the compiled query. A pattern yields a fact only when it captures `@name` and exactly one `@definition.<k>` or
   `@reference.<k>`. Every other capture (`@doc`, `@module`, an unprefixed `@name`) is ignored, and so are the general
   predicates `#strip!`, `#set-adjacent!` and `#select-adjacent!`; a test fails when a pin brings any other non-text predicate.
3. **Errors.** A fact is kept only when no ERROR or missing node is an ancestor of its `@name` node and the `@name` node
   itself has no error. An error in a definition's body or parameter list therefore does not drop the symbol (a class
   does not flicker while a method is being typed); a fact inside an ERROR is dropped, as the TypeScript extractor
   drops every site inside an ERROR (`docs/development.md`, TypeScript extractor notes). Scope names for qualified names
   come from the enclosing `class_definition`/`function_definition` nodes that are themselves outside every ERROR.
4. **Owner rule F1 (2026-12-17): a lexical lookup through a scope that contains an ERROR is never proven.** Tier 1 does no
   lexical lookup and proves nothing, so the rule holds by construction for what is proven; what it changes here is what a
   *negative* answer may claim. An ERROR or missing node marks the innermost class, function or file scope that contains it
   (blocks, `if`, `for`, `with` and the like are not Python scopes and are passed through). A site whose scope chain (its own
   innermost class, function or file scope and each enclosing one) contains a marked scope is stored with the suffix `.err` on its site kind (`calls.call.err`). Resolution
   treats it like any site except that zero targets is `unresolved parse_error`, never `no_such_target`, because the
   definition that would answer it may be what the ERROR swallowed. An ERROR in a sibling or nested scope does not mark
   sites that stay out of that scope (the TypeScript negative control, ported). The rule covers only the site's own chain; a
   name lookup is partition-wide, and §1's `no_such_target` already does not claim that no target exists.
5. `Rules` fills what a tags file cannot say: the symbol kind (`class`/`function`/`method`/…), the qualified name and parent
   from enclosing scopes, a site's qualifier (from the parent node, since the queries do not capture receivers), the name
   when `@name` is not a plain identifier (C# `base_list` entries, JavaScript `new a.B()`: the last identifier or type name is
   the name and the rest the qualifier; no identifier: no fact), and which captured names to drop (for example a definition's
   own name captured again as a reference). Scope names come from an explicit-stack traversal, never recursion, linear in nodes.
6. Output: `Symbol` (`item_span` = the `@definition` node, `name_span` = the identifier the symbol is named by, which is
   `@name` or one of the names `bound` finds in it, so that the names of one pattern share their item span; signature/visibility/attributes empty unless
   a language's rules say otherwise) and `Site` (`span` = the `@name` node, whatever node the pattern's `@reference` capture
   marks, so a call whose capture is its argument list in Java and JavaScript and a whole class in C# has one span meaning;
   `name`, `qualifier`). Duplicates differ by the store's ordinal. Output order is `(start byte, kind)`. One definition match
   can give several symbols (step 5's `bound`). A `constant` or `variable` match of an `EXTRA_QUERY` pattern (told by
   the index of its pattern) gives none inside a node that `holds_locals` names, and none for a name node that another
   definition match already names, so that one declaration gives one symbol. Both rules are for those matches alone: what a
   pinned pattern captures is stored wherever it matches, an `export` of an assignment inside a function among them.

**Site and edge kinds.** The site kind is `<edge kind>.<suffix>` (`calls.call`, `calls.send`, `type_ref.class`,
`implements.implementation`, `extends.class` where a language's rows say so), the existing `references.any` convention, so
the first dot-separated part parses as an `EdgeKind` also while an update waits (`input_pending`, `index.rs`). The `.err`
suffix of rule 4 follows it.

**Resolution** (`resolve`; same partition only, architecture §7): look up `symbols` with `language = '<id>'`, the site's name
and a kind in the row's target kinds. Then, with a qualifier / without:

| Targets | With a qualifier | Without |
|---|---|---|
| 0 | `unresolved` `no_such_target` (`parse_error` for a `.err` site) | same |
| 1–10 | `candidate`, `receiver_unknown` | one: `candidate` `short_name`; 2–10: `candidate` `ambiguous_name` |
| more than 10 | `unresolved` `ambiguous_name`, `count` = number | same |

Decider `<py|go|cs|java|js>.name`. The edge constructor of this module has no `Resolved` path. `no_such_target` means that
no indexed definition in the site's partition matched both its spelling and the target kinds of its row; a definition of
another kind can bear the name (a `constant` that is called), and finding it says nothing about what it holds at run time.
It does not claim that no target exists (aliases, imports and dynamic code are not followed). Invalidation needs no new rule: a symbol change reaches the sites of the same partition that
name it (rule 2); rules 3 to 5 return empty `Reach`. The conformance `mutation_rules` row marks rules 1 and 2 `MustFail` and
rules 3 to 6 `NoOp` (the numbering is read from design 2.4 at implementation). Rule 1 is `MustFail` because switching it off
leaves a site without its edge after any edit of a file that holds a call (the matrix run showed it at seed 0, `rename-helper`), as for
every other adapter.

**Tier 1 is set and refused in four places.**
1. `StaticQuery::tier()` returns the constant 1; it is not read from `Spec`, and the trait default of 2 is never the source
   (a conformance row asserts `tier() == 1` for every Tier 1 adapter). The tier is part of `meta.partitions`.
2. Existing S5-4 guard (`index.rs`, `owner_tier`): a `resolved` edge whose **site** is owned by a language below tier 2 fails
   the update.
3. **New target guard.** The write path also rejects a `resolved` edge with a **symbol** target owned by a member partition
   below tier 2 (`StoreError::Invalid` naming the path and tier; the transaction rolls back), and `partition_rows_agree`
   reports such a stored edge as `Corrupt`. A target is a symbol target when its kind is not one of the pseudo kinds
   `@file`, `@line`, `@anchor` (the set `store.rs` already uses when it checks targets); the owner of a target path is its
   `files.language` if that is a member, and a path no member owns (a `.txt`, a `.yml`, a tier-0 label) has no owner and is
   never refused. Hence `[x](app/shapes.py)`, `app/shapes.py:3` and a link to a later `.js` file stay `resolved` by the file
   rule, and so does a link to any ownerless file. Tests: `markdown_file_links_to_tier1_and_ownerless_files_stay_resolved`
   (a link and a line mention to `.py`, to `.txt` and to `.yml`; the update succeeds and the edges are `resolved`);
   `a_resolved_edge_to_a_tier1_symbol_is_refused` (a test-only Markdown resolver mutant targets a Python symbol; the update
   fails with path and tier, nothing is stored); `partition_rows_agree_flags_symbol_targets_only` (a hand-built row set: a
   `resolved` `@file` edge to a Python file passes, one to a Python symbol is `Corrupt`); the `partition_rows_sql` plan test is
   updated and must still use `edge_targets_target` (`files` drives the query).
4. Negative control: a test-only resolver mutant returns `Resolved` for a Tier 1 site; the update fails; a fresh graph stays
   unchanged. A source scan fails on `Status::Resolved` under `tier1/`.

**Where it plugs in.** `markdown::mixed()` (the only `Dispatch` constructor the product uses) gains the Tier 1 members;
the dispatch sort by name keeps one deterministic order. `COMPONENTS` gains `extractor.<id>` and `resolver.<id>`, so the
engine id and data directory change. Versions are bumped by hand, and a test pins `(grammar commit, BLAKE3 of the compiled
tags text, Spec digest)` next to them so a pin or query change without a bump fails. `status` lists the language with tier 1
and its file count; `explore` and `relations` read the `language` column and need no change; `drift` never lists a Tier 1 edge.
Architecture §3, §6 (decider ids, site kinds), §7 (tier, target guard, Markdown read access, F1 for Tier 1) and §8 (`status`
sentence) are updated in the same pull request.

## 2. Python on tree-sitter-python v0.25.0 (`293fdc02038ee2bf0e2e206711b69c90ac0d413f`)

Upstream `tags.scm` at that commit has exactly four patterns: module-level `identifier = …` and `identifier: T` with or
without a value (`definition.constant`, the grammar's `assignment` node), `class_definition`, `function_definition`, and
`call` whose function is an identifier or the last identifier of an attribute (`reference.call`). The adapter adds one pattern, every
`assignment` (`definition.constant`), for the module-level names the pinned one leaves out (owner decision 2026-12-29).
`Spec` rows: `definition.class → class`, `definition.function → function` (`method` when the parent scope is a class body),
`definition.constant → constant`; `reference.call → (calls, [function, method, class])`.

| Construct | Result |
|---|---|
| `class C` (also nested or decorated) | symbol `class`; qualified `Outer.C` for nesting |
| `def f` / `async def f` at module level or inside a function | `function`; nested qualified `outer.inner` |
| `def m` directly in a class body | `method`, qualified `C.m` |
| module-level `NAME = …`, `NAME: T = …`, `NAME: T`, `__all__ = […]` | `constant` (upstream captures them all; a constant is never a call target) |
| module-level `x, y = …`, `A = B = …`, and an assignment in a module-level `if`, `try`, `with`, `match` or loop block | one `constant` for each name bound (owner decision 2026-12-29) |
| `f(…)`, `obj.m(…)`, `a.b.m(…)` | call site; name = last identifier; qualifier = the receiver text when it is a dotted identifier chain, else none |
| inner `super()` of `super().m()` | site `super` (a plain identifier call), `no_such_target` like `print`; `m` has no qualifier |
| Item span of a decorated definition | the `class_definition`/`function_definition` node, excluding its decorators |
| Not extracted, no row, no edge | imports and aliases (`import`, `from … as`), base classes, bare decorators, calls of calls (`f()()`, outer part of `getattr(o, n)()`), subscript or lambda calls, class attributes, locals, augmented assignments, attribute or subscript targets, the names of a `for` or `with … as`, annotations in definitions, dynamic dispatch (`getattr`, `eval`, monkeypatching, `functools.partial`), docstrings |

Consequence: aliasing hides targets (`from m import f as g; g()` gives `no_such_target`), and a call through an object is only
ever a candidate set of every same-named method of the partition.

**Fixture** (`tests/fixtures/python`, five files, LF; a CRLF and a BOM copy are generated by the runner). Each block is
preceded by the file it is; the first line of a block is the file's first line.

File `app/shapes.py`:

```python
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
```

File `app/legacy.py`:

```python
def helper(x, y):
    return x + y
```

File `app/main.py`:

```python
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
```

File `app/그래프.py`:

```python
def 계산(값):
    return 계산(값 - 1)
```

File `app/broken.py` (error rows, below):

```python
def sibling():
    return nothing_defined(2)

def broken():
    y = )
    return nothing_defined(3)
```

Symbols (path, kind, qualified name): `shapes.py`: constant `MAX_SIDES`; class `Shape`; method `Shape.area`, `Shape.describe`;
class `Circle`; method `Circle.area`; function `helper`; function `helper.inner`. `legacy.py`: function `helper`. `main.py`:
function `run`, function `traced`. `그래프.py`: function `계산` (name span 4..10, bytes; the block above has no heading line
inside the file). `broken.py`: function `sibling` and function `broken` (both names are intact; see the error rows). The runner
also asserts every span against `cases.json` for the LF, CRLF and BOM variants (BOM spans equal the LF ones).

Sites and edges (`calls`, decider `py.name`, none `resolved`):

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

**Abnormal-input rows** (owner rule F1, §1 rule 4). `broken.py` is read with the grammar's recovery, so its rows are stated
as invariants after a precondition the test checks first by dumping the tree: `sibling` and `broken` are `function_definition`
nodes outside every ERROR, and the ERROR of `y = )` lies inside `broken`'s body with no class or function between, so `broken` is the marked scope (if the grammar recovers otherwise, the
contract is revised, not the assertion). Then: `nothing_defined(2)` in `sibling` is `unresolved no_such_target` (an ERROR in
a sibling scope does not mark it: the negative control); `nothing_defined(3)` in `broken` is `unresolved parse_error` (its
scope contains the ERROR, so the absence of a definition is not claimed); both symbols exist; no fact inside the ERROR is
stored. A second input, an unclosed parenthesis before a `def` (`cfg = (1 +` followed by `def swallowed(): return
nothing_defined(4)`), is checked by invariants only: no stored site has a `.err`-less kind while its scope chain contains an
ERROR; no site is `no_such_target` when its chain contains one; if `swallowed` is absent from `symbols` then `nothing_defined(4)`
is absent or `parse_error`. Closing the ERROR (editing the file to be valid) restores `no_such_target` and the symbol at the
next version, and equals a full rebuild.

Edits (each must keep incremental = full): delete `legacy.py` → site 1 becomes candidate `short_name` `helper`; rename `helper`
in shapes to `helper2` → site 1 targets legacy only, and site 4 keeps `candidate short_name` with the target
`helper2.inner` (the target key carries the container name); add a second `Circle` class elsewhere → site 5 becomes
`ambiguous_name`.

MCP checks on the mixed fixture, through the product binary: `explore` `area` with `languages: ["python"]` returns the two
methods, each with incoming candidate count 2 and no resolved; `relations` of class `Circle`, direction `in`, returns one edge
from `main.py` (site 5) with status `candidate`, reason `short_name`, decider `py.name`; `status` lists `python`, kind
`programming`, tier 1, 5 files and zero `resolved` edges from it; the deletion and rename above change the answers at the
next `graph_version`.

## 3. Go, C#, Java and JavaScript/JSX later: a grammar, a query and rules only

Each addition is a `Spec`, a `Rules` file, a fixture directory with `cases.json` and `mutations.json`, an adapter entry beside
the existing ones, two `COMPONENTS` lines and a row in `docs/language-support.md`. Upstream captures below are from each pin's
`queries/tags.scm` read at the pinned commit; a "gap" must be closed by a rule or listed as an out-of-scope construct (as in §2)
before the language counts.

| Id (label) | Pin and source | Suffixes used: definitions / references | Gaps and rules |
|---|---|---|---|
| `go` | tree-sitter-go v0.25.0 `1547678a…`, registry crate | function, method, type / call, type | method qualified as `Recv.M` from the receiver type; the `type_spec` name also matches the reference pattern (drop it); package `var`/`const`/`import`/`package` patterns have no prefix and are ignored; our own patterns give each name of a package-level `const` (`constant`) or `var` (`variable`), `_` apart (owner decision 2026-12-29); struct and interface kinds from the `type` field |
| `c#` | tree-sitter-c-sharp v0.25.0 `3db5b2b5…`, registry crate (usable from 2026-12-23, D-045; this row is written from the v0.24.0 `tags.scm` and is compared with v0.25.0's before adoption) | class, interface, method, module / class, interface, send | `reference.interface` and `reference.class` (from `base_list`, whose capture is the whole class) map to `extends`/`implements` rows and take the `@name` span; base-list names such as `List<T>` or `A.B` give the last type name and a qualifier; `namespace A.B` is not matched by the `identifier` pattern; struct, enum, record, constructor, property absent; file-scoped namespaces; unqualified method calls absent; duplicate `@module` pattern ignored |
| `java` | owner fork wotjr1649/tree-sitter-java v3.1.0 `e4705f14…`, git rev | class, method, interface / call (capture on the argument list), implementation, class | site span is the `@name` node, not the argument list; our own patterns give `enum` and `record`, those declared in a body too (owner decision 2026-12-29); constructor, field, enum constant and annotation type absent; qualified name from package and nesting; overloads are candidate sets; receiver from the parent `method_invocation`; `reference.class` has two rows, `type_ref` for `new X()` and `extends` when the name's parent is a `superclass` (`Rules::ref_edge`, giving the site kind `extends.class`), both targeting classes, a construction records too |
| `javascript` | owner fork wotjr1649/tree-sitter-javascript v6.1.0 `63a6eb56…`, git rev | method, class, function, constant / call, class | `require` excluded by the query; `constructor` excluded by the query; `new a.B()` names `B` with qualifier `a`; member-call receiver from the parent; our own patterns give each name of a file-level `const`/`using` (`constant`) or `let`/`var` (`variable`) that holds no function, destructured names too, where file level is what the TypeScript partition does not mark local, a `for`'s variables apart; one name whose value is a function in any form (a generator expression, in parentheses) is a `function` (owner decision 2026-12-29), and names what lies inside it only where the value is a bare arrow or function, so that no definition is renamed; `export default` and `module.exports` give no symbol by themselves; one grammar serves `.js`, `.jsx`, `.mjs`, `.cjs`; some invalid declarations produce no parser error: a file-level `const name;` without an initializer can be listed as a `constant` without a `not read (unparsed)` warning |

**One source per language.** The owner forks keep the registry crate names, and a registry crate and its fork export the same C
symbol; linking both is undefined. Two checks: a test over `Cargo.lock` requires exactly one package of each grammar name with the
pinned source (a registry checksum, or the git commit), and a post-link check lists the final binary's exported grammar symbols
(`dumpbin /symbols`, the tool `docs/development.md` lists) and fails on a duplicate `tree_sitter_<name>`, which the name check
misses when two differently named crates export one symbol. `cargo deny` gains the two fork URLs in `allow-git`.
`tree-sitter-typescript` v5.1.0 compiles only its own `typescript` and `tsx` parsers, so it clashes with neither.

**Build cost gate.** The C# `parser.c` is 38,255,133 bytes (a v0.24.0 measurement; the gate measures again at the adopted pin) (Java 3.2 MB, JavaScript 3.9 MB, Python 3.4 MB, Go 1.6 MB).
C# is the last language added in its batch and only after a single-language measurement on the target CI image: clean build
time, incremental build time, `provemap.exe` size, and the `ci` wall time against the 10-minute budget, recorded in that
pull request. A measurement over budget stops C# and returns the question to the owner.

**JavaScript ownership transition (today the TypeScript partition owns `.js .jsx .mjs .cjs`).** Its own step, after Python passes.
1. `TypeScript::language` stops claiming the four extensions; `javascript` claims them. A test over every path in the detection
   manifest requires at most one member to claim a path.
2. The JavaScript extractor also emits, in its own partition and with unchanged kinds and attributes, the two side inputs TypeScript
   reads today: `ambient_module` symbols and the `reference` symbols (`jspath`, `jstypes`, `jsspec`), by calling the existing
   `javascript_symbols` and `reference_symbols`, **for files with the four extensions `.js .jsx .mjs .cjs` only** (the extensions
   TypeScript read them from; a file the detector gives JavaScript with another extension, such as `.es6` or `.jsm`, has none, as before). The TypeScript resolver reads exactly those two kinds from `javascript` through a rule
   named in architecture §7 (`language IN ('typescript','javascript')` for those kinds only); the §7 scan test lists the exception.
3. **A new `Extractor::shares(path)` hook, default `false`**, is true for TypeScript on **every path the detector gives `javascript`** (the paths the `javascript` member owns: the four extensions
   in any case, and the others the detector decides without content, such as `.es6` and `.jsm`): "a path another partition
   owns that my proofs read as an ordinary file and whose changes reach me". Sharing only the four extensions would make the other
   paths foreign to TypeScript, so that an import of `./x.es6` would change from `missing_file` (today) to `cfg_unknown`. It is used in three places in `index.rs`, which
   revision 1 missed: (a) the `Foreign` closure of a member treats a path as foreign only when another member owns it and the
   member does not share it (so `./x.js` probes keep today's proofs); (b) `partition_scope` takes the member and keeps, for it,
   the changed symbols and files of paths it owns **or shares** (`Dispatch::importers`, `Dispatch::path_dependents` and the update
   loop all go through it), so a changed `ambient_module` or `reference` symbol of a `.js` file still reaches
   `TypeScript::importers` and `TypeScript::path_dependents` as it does today (today the filter keeps `.js` because TypeScript
   owns it; without the hook the filter would hide it and an ambient-module change in `types.js` would not re-resolve `import 'x'`
   incrementally); (c) the rule-2 name set of a member is built from the same scoped changes, so a renamed ambient module in a
   `.js` file reaches TypeScript sites by name. Sites of the `javascript` partition itself are reached by its own changes only.
   A test requires `shares(p)` to imply that another member owns `p`.
4. Status counts these files under `javascript` (tier 1) instead of `typescript`; architecture §8 is updated. The TypeScript
   extractor and resolver versions are bumped (new engine id, new data directory; no migration).
5. **Fixture and equality (a real mixed `Dispatch`).** Neither existing TypeScript fixture contains a JavaScript file, so a dump
   comparison on them would be empty. A new fixture `tests/fixtures/mixed-js` is indexed through `markdown::mixed()`-style dispatch
   (Rust, TypeScript, Markdown, JavaScript): a `tsconfig.json` with `allowJs`; `src/types.js` with an ambient module declaration;
   `.js` files with `/// <reference path>` and a specifier leaving the root (`jspath`, `jsspec`); imports in both directions across
   `.js .jsx .mjs .cjs` and `.ts .tsx`; and edits that add, rename and delete a `.js` file and change the ambient module. The
   **TypeScript-partition edges** of the pre-transition engine (this branch's base, indexing the same files with the JavaScript
   files owned by TypeScript) are committed first as `expected-typescript-edges.txt`; the transition commit must reproduce them
   byte for byte, and the same equality must hold after each edit, incrementally and in a full build. Added to it: the 50 seeds and
   the invalidator mutation test, in which switching off `shares` in the scope filter (or the name set) must `MustFail`.
6. Test `no_typescript_edge_targets_a_javascript_symbol`: over that fixture, no stored TypeScript edge, resolved or not, has a
   target owned by `javascript` (the resolver uses ambient modules only to withhold proofs), so the §1 target guard needs no
   exception for the two side-input kinds; if a run shows such an edge, the contract is revised before code.

**Markdown.** The symbol lookup (`markdown/resolve.rs`, `language IN ('typescript','rust')`) gains the Tier 1 ids from one shared
list (`tier1::IDS`), and its `path#Name` extension list (`.rs .ts .tsx .mts .cts .js .jsx`) gains each Tier 1 extension (`.py`
first), or `app/shapes.py#Circle` is not an active site. `decide` is called weak when any target's language is in `tier1::IDS`,
including the path-qualified single-target case, so such an edge is at most `candidate` (`short_name` for one,
`ambiguous_name` for several; test: a single-target `path#Name` into a `.py` file is `candidate`, into a `.ts` file stays
`resolved`). Adding a Tier 1 definition never demotes an existing `resolved` mention: a bare `name()` is already always weak, a
`path#Name` is bound to its file and Rust paths to the Rust resolver; the visible effect is a larger candidate set (more than 10
targets is `unresolved ambiguous_name` with the count). `path#Name` into a Tier 1 file whose extractor lacks `Name` is
`unresolved` with reason R and is not listed by `drift` (R is the new code `not_extracted`, D-043). A link
to a file stays `resolved` by the file rule (§1 rule 3). Tier 1 resolvers never read Markdown or another language's symbols.

## 4. Verification (every addition; Python is the first)

| Area | Test (all on Windows; failures kept with inputs) |
|---|---|
| Fixtures | §2 symbols, sites, edges, spans; negative rows for each out-of-scope construct (no row, no edge); the constants and `super()` rows |
| Malformed | §2 abnormal rows (F1, `.err` kind, sibling control, recovery equals full rebuild); unterminated `def`/string/bracket: no panic, facts under an ERROR dropped, others kept; over-limit file and parse timeout use the runner's `OverLimit` row |
| Encoding | non-ASCII path and identifiers (§2), CRLF, BOM, lone `\r`; spans equal across variants after offset |
| Limits | 500 nested `def`s are all kept with their qualified names, and 20,000 nested calls complete within the parse limit with no stack overflow (20,000 nested scopes cannot be built: each level adds a column of indentation, so n levels take n²/2 bytes, over the 4 MiB file limit, and tree-sitter-python's indentation stack fails at 513 levels, where every definition lies under an ERROR; 2,500 nested `def`s are asserted to keep none); a candidate set above 10 gives `unresolved ambiguous_name` with the count |
| Zero false resolutions | no `resolved` edge from or to a Tier 1 symbol in any fixture, seed or mixed run; the §1 controls pass; the §1 rule 3 tests pass; a source scan fails on `Status::Resolved` under `tier1/` |
| Collisions | one fixture spells `Circle`, `helper`, `area` in Rust, TypeScript, Python, Markdown and (when added) each later language, in different folders; every code site's candidates stay in its own partition; a Markdown mention of `Circle` has all visible targets and is a candidate |
| Markdown | `[x](app/shapes.py)`, `app/shapes.py:3`, a `.txt` and a `.yml` link are `resolved` and the update succeeds (§1 rule 3); `app/shapes.py#Circle` is `candidate`; `#Nope` is `unresolved` with reason R and absent from `drift`; a `.ts` `path#Name` is unchanged |
| Incremental = full | the conformance runner's rows for the adapter; Tier 1 edit generators: add or delete a same-named definition in another file, rename (including a container), delete the file, edit a body, introduce and repair an ERROR |
| Seeds | 50 seeds on the small fixture per language and 50 on the expanding mixed fixture, with the invalidator mutation test (rule 2 `MustFail`); the 1,000 full-corpus seeds wait for authorized pinned inputs |
| Mixed | a **new** expanding mixed fixture (Rust, TypeScript, Markdown, Python, then each language) beside the unchanged original; per-pair negative cases; editing one language re-resolves no site of another except through a listed rule (the JavaScript `shares` rule is listed); B5 rebuild identity with reversed order and 1/N workers |
| JS transition | §3 items 5 and 6 on `mixed-js`; ownership-uniqueness and `shares` implication tests; `status` moves the files to `javascript` |
| Tier and engine | `tier() == 1`; `meta.partitions` holds the id with 1; a graph from another set is refused; version-pin test (§1); `Cargo.lock` one-source test and the post-link symbol check |
| B1 | the detection manifest keeps its Python, Go and C# examples (expected tier follows the promotion); the tier-0 control tests (`tier0_files_have_no_facts`, `tier0_never_resolves_and_tier2_is_the_control`) move to **three genuine detection-only controls**, for example Fortran, Ada and Prolog, each chosen at implementation from an extension the frozen detector maps to one programming language, absent from every partition and from the planned lists in revision 5, and the controls **run through `markdown::mixed()`** (today those tests index with the Rust and TypeScript pair, where Python stays tier 0 and keeps passing whatever the product does); ambiguous-extension, unknown and ignored-file checks stay |
| Query | the §2 MCP checks through the product binary, with `db_epoch` and `graph_version` |
| Budgets | CI stays within B11's 10 minutes: record the `ci` wall time before and after the Python pull request, with build time and `provemap.exe` size; per-language seeds run as separate test filters in the existing parallel jobs; the C# gate of §3 applies. Any change to `.github/` is its own approved pull request. No timing or footprint claim is made by this document |

## 5. Files, dependencies and open decisions

New: `crates/provemap-engine/src/tier1/` (`mod.rs`, `python.rs`), `tests/fixtures/python/`, `tests/fixtures/mixed-tier1/`,
`tests/conformance/python_adapter.rs`, `tests/tier1.rs`. Changed: `Cargo.toml`, `crates/provemap-engine/Cargo.toml`, `Cargo.lock`,
`src/lib.rs`, `src/data_dir.rs` (`COMPONENTS`), `src/index.rs` and `src/store.rs` (target guard; later the `shares` hook in
`Foreign` and `partition_scope`), `src/markdown/mod.rs` (`mixed()`), `src/markdown/resolve.rs`, `src/model.rs` (the `not_extracted` reason code, D-043; the Python pull request tests it through `app/shapes.py#Nope`), `tests/detect.rs` (controls), `docs/architecture.md` (§3, §6, §7, §8), `docs/language-support.md`,
`docs/development.md` (test table). Later: `deny.toml`, `typescript/mod.rs`, `typescript/resolve.rs`, `tests/fixtures/mixed-js/`, and
`eval/` plus `crates/provemap-eval/` for corpora (separately authorized). The pull request touches `Cargo.toml`, `Cargo.lock` and
`docs/architecture.md`, so it needs the owner's merge approval.

Dependency for Python: `tree-sitter-python = "=0.25.0"` from the registry (published 2025-09-11, MIT, depends only on
`tree-sitter-language` 0.1, already locked, and the build dependency `cc`); the crate's `.cargo_vcs_info.json` commit must equal
`293fdc02…`; `cargo deny check licenses sources bans` passes; every cargo command uses `--locked` except the one that updates the
lock. Go v0.25.0 (2025-08-29) is a registry crate over seven days old, and C# v0.25.0 is one from 2026-12-23 (D-045; v0.24.0 is not adopted); Java and JavaScript are git
dependencies pinned by full commit (§3). Each needs the owner's decision naming source and pin before it is added, recorded in
the `status.md` of the change that adds it.

Decided by the owner on 2026-12-17, who accepted all five of the independent reviewer's recommendations (recorded as D-041 to D-045; D-041, done, is at the tag `archive/pre-0003`, the others in `docs/decisions.md`):
1. (D-041) Since D-040 upgrades may share a pull request, and an addition was never an upgrade; this plan adds Python with its adapter in one pull
   request. *Decision:* allow it. An addition is not an upgrade, a dependency without its adapter is dead code, and the pull
   request needs the owner's merge approval anyway; record the source and pin decision in `status.md` before the dependency commit
   and keep the dependency in a commit of its own.
2. (D-042) What a Tier 1 definition does to Markdown mentions. *Decision:* accept with the corrected premise of §3: nothing
   `resolved` is demoted; candidate sets grow; a Tier 1 `path#Name` is at most `candidate`.
3. (D-043) The reason for `path#Name` into a Tier 1 file that lacks `Name`. *Decision:* a new reason code (`not_extracted`, unresolved,
   not listed by `drift`), not `external`, which already means "outside the indexed root" (packages, `node_modules`, other
   databases); the pull request changes architecture §6 anyway. Fallback if a new code is refused: `external` with its meaning
   widened in §6.
4. (D-044) The proof-view hook that keeps JavaScript paths visible to TypeScript. *Decision:* take the hook (`shares`, §3 item 3,
   verified by `mixed-js`) rather than accept lost proofs, and add JavaScript last in the first batch.
5. (D-045) C# version. *Decision:* wait for v0.25.0 (7 days old on 2026-12-23). Python must pass first, so little schedule is lost, and
   starting on v0.24.0 would bring a separate upgrade pull request and a second engine-id change; the v0.25.0 `tags.scm` is not
   yet compared with §3's row and must be before adoption.
