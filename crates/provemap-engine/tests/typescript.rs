//! The TypeScript extractor and binder on files on disk (P4c): lexical scopes, the type and value namespaces,
//! imports and exports, `export *` barrels, `tsconfig` paths, members of `this`, of namespaces and of typed
//! receivers; one regression test per kind of wrong `resolved` edge spec A1 found on the development corpora; and
//! updates that equal a full build after an import, a barrel or a `tsconfig` changes.

mod common;
mod git_support;

use common::{dump, indexer_with, put, tmp, ts_full_dump, ts_indexer};
use git_support::git;
use provemap_engine::index::{Dispatch, Indexer};
use provemap_engine::store::{Reader, completion};
use provemap_engine::tier1::javascript;
use provemap_engine::typescript::TypeScript;
use std::path::{Path, PathBuf};

/// An edge row: status, reason, decider, target path and target name start.
type EdgeRow = (String, Option<String>, String, Option<String>, Option<i64>);
/// An edge: status, reason, decider and targets (path, name start).
type Edge = (String, Option<String>, String, Vec<(String, usize)>);

/// A tree indexed once; sites and targets are named by a needle whose `^` marks the name's first byte.
struct Graph {
    root: PathBuf,
    data: PathBuf,
}

impl Graph {
    fn new(name: &str, files: &[(&str, &str)]) -> Graph {
        let base = tmp(name);
        let (root, data) = (base.join("root"), base.join("data"));
        for (p, text) in files {
            put(&root, p, text);
        }
        ts_indexer(&root, &data).sweep().unwrap();
        Graph { root, data }
    }

    fn pos(&self, path: &str, needle: &str) -> usize {
        let text = std::fs::read_to_string(self.root.join(path)).unwrap();
        let plain = needle.replace('^', "");
        let at = text
            .find(&plain)
            .unwrap_or_else(|| panic!("{needle} not in {path}"));
        assert_eq!(
            text.matches(&plain).count(),
            1,
            "{needle} is ambiguous in {path}"
        );
        at + needle.find('^').expect("needle without ^")
    }

    /// Status, reason, decider and targets (path, name start) of the edge at a site, if there is one.
    fn try_edge(&self, path: &str, needle: &str) -> Option<Edge> {
        let start = self.pos(path, needle);
        let sql = "SELECT e.status, e.reason, e.decider, t.path, s.name_start FROM edges e
             LEFT JOIN edge_targets t ON t.site_path = e.site_path AND t.site_start = e.site_start
              AND t.site_end = e.site_end AND t.site_kind = e.site_kind
             LEFT JOIN symbols s ON s.path = t.path AND s.kind = t.kind AND s.qualified_name = t.qualified_name
              AND s.ordinal = t.ordinal
             WHERE e.site_path = ?1 AND e.site_start = ?2 ORDER BY t.path, s.name_start";
        let rows: Vec<EdgeRow> = Reader::open(&self.data)
            .unwrap()
            .read(|conn| {
                completion(conn)?.require_ready()?;
                let mut stmt = conn.prepare(sql)?;
                let rows = stmt.query_map(rusqlite::params![path, start as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap()
            .value;
        let first = rows.first()?;
        let targets = rows
            .iter()
            .filter_map(|r| Some((r.3.clone()?, r.4? as usize)))
            .collect();
        Some((first.0.clone(), first.1.clone(), first.2.clone(), targets))
    }

    fn edge(&self, path: &str, needle: &str) -> Edge {
        self.try_edge(path, needle)
            .unwrap_or_else(|| panic!("no edge at {needle} in {path}"))
    }

    /// Asserts that the site resolves to the target (a needle, or `""` for the module itself).
    fn resolves(&self, site: (&str, &str), target: (&str, &str)) {
        let (status, reason, _, targets) = self.edge(site.0, site.1);
        let at = if target.1.is_empty() {
            0
        } else {
            self.pos(target.0, target.1)
        };
        assert_eq!(
            (status.as_str(), reason, targets),
            ("resolved", None, vec![(target.0.to_string(), at)]),
            "{site:?}"
        );
    }

    /// Asserts the status and reason at a site, and its targets.
    fn is(&self, site: (&str, &str), status: &str, reason: Option<&str>, targets: &[(&str, &str)]) {
        let (s, r, _, t) = self.edge(site.0, site.1);
        assert_eq!((s.as_str(), r.as_deref()), (status, reason), "{site:?}");
        let want: Vec<(String, usize)> = targets
            .iter()
            .map(|(p, n)| (p.to_string(), self.pos(p, n)))
            .collect();
        assert_eq!(t, want, "{site:?}");
    }

    /// The kind of the edge at a site (`implements`, `calls`, `references`, …).
    fn site_kind(&self, path: &str, needle: &str) -> String {
        let start = self.pos(path, needle);
        Reader::open(&self.data)
            .unwrap()
            .read(|conn| {
                completion(conn)?.require_ready()?;
                Ok(conn.query_row(
                    "SELECT kind FROM edges WHERE site_path = ?1 AND site_start = ?2",
                    rusqlite::params![path, start as i64],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
            .value
    }

    /// Asserts that no edge at the site is `resolved` (there may be no edge at all).
    fn not_resolved(&self, site: (&str, &str)) {
        if let Some((status, reason, _, targets)) = self.try_edge(site.0, site.1) {
            assert_ne!(status, "resolved", "{site:?}: {reason:?} {targets:?}");
        }
    }
}

#[test]
fn lexical_scopes_shadowing_and_hoisting() {
    let src = "export {};
const top = 1;
function outer() {
  const r1 = top + later();
  {
    const top = 2;
    const r2 = top;
  }
  return r1;
}
function later() {
  return hoisted;
  var hoisted = 1;
}
";
    let g = Graph::new("ts_lexical", &[("a.ts", src)]);
    g.resolves(("a.ts", "r1 = ^top"), ("a.ts", "const ^top = 1"));
    g.resolves(("a.ts", "+ ^later()"), ("a.ts", "function ^later"));
    g.resolves(("a.ts", "r2 = ^top"), ("a.ts", "const ^top = 2"));
    g.resolves(("a.ts", "return ^hoisted"), ("a.ts", "var ^hoisted"));
}

/// An ignored directory that git tracks a file in is walked for that file only: what else is in it may still exist for
/// tsc, so an import that another file there could answer first is not proven.
#[test]
fn an_untracked_file_beside_a_tracked_one_in_an_ignored_directory_may_exist() {
    let base = tmp("ts_tracked_shadow");
    let (root, data) = (base.join("root"), base.join("data"));
    for (rel, text) in [
        (".gitignore", "gen/\n"),
        (
            "src/a.ts",
            "import { f } from \"../gen/mod\";\nexport const x = f();\n",
        ),
        ("gen/mod.tsx", "export function f() {}\n"),
        ("gen/mod.ts", "export function f() {}\n"),
    ] {
        put(&root, rel, text);
    }
    git(&root, &["init", "-q"]);
    git(&root, &["add", ".gitignore", "src/a.ts"]);
    git(&root, &["add", "-f", "gen/mod.tsx"]);
    ts_indexer(&root, &data).sweep().unwrap();
    let g = Graph { root, data };
    g.not_resolved(("src/a.ts", "const x = ^f()"));
}

#[test]
fn the_type_and_value_namespaces_are_apart() {
    let src = "export {};
interface Shape { a: number }
const Shape = 1;
let s: Shape = { a: Shape };
";
    let g = Graph::new("ts_namespaces", &[("a.ts", src)]);
    g.resolves(("a.ts", "s: ^Shape"), ("a.ts", "interface ^Shape"));
    g.resolves(("a.ts", "{ a: ^Shape }"), ("a.ts", "const ^Shape"));
}

#[test]
fn named_default_and_namespace_imports() {
    let lib = "export function named() {}
export default function def() {}
export const value = 1;
";
    let main = "import def, { named as alias } from './lib';
import * as ns from './lib';
alias();
def();
ns.value;
";
    let g = Graph::new("ts_imports", &[("lib.ts", lib), ("main.ts", main)]);
    g.resolves(("main.ts", "{ ^named as"), ("lib.ts", "function ^named"));
    g.resolves(("main.ts", "^alias();"), ("lib.ts", "function ^named"));
    g.resolves(("main.ts", "^def();"), ("lib.ts", "function ^def"));
    g.resolves(("main.ts", "ns.^value"), ("lib.ts", "const ^value"));
    g.resolves(("main.ts", "* as ^ns"), ("lib.ts", ""));
}

/// `export default function f` exports f as `default` only: an import of f by name finds nothing.
#[test]
fn a_default_exported_declaration_is_not_exported_by_its_name() {
    let g = Graph::new(
        "ts_default_name",
        &[
            ("lib.ts", "export default function def() {}\n"),
            ("main.ts", "import { def } from './lib';\ndef();\n"),
        ],
    );
    g.is(
        ("main.ts", "^def();"),
        "unresolved",
        Some("no_such_target"),
        &[],
    );
}

#[test]
fn barrels_re_export_and_conflicting_names_are_not_proven() {
    let g = Graph::new(
        "ts_barrels",
        &[
            ("b/one.ts", "export const one = 1;\nexport const dup = 1;\n"),
            ("b/two.ts", "export const two = 2;\nexport const dup = 2;\n"),
            (
                "b/index.ts",
                "export * from './one';\nexport * from './two';\n",
            ),
            (
                "use.ts",
                "import { one, dup } from './b';\nconsole.log(one, dup);\n",
            ),
        ],
    );
    g.resolves(("use.ts", "log(^one"), ("b/one.ts", "const ^one"));
    g.is(
        ("use.ts", "one, ^dup)"),
        "candidate",
        Some("ambiguous_name"),
        &[("b/one.ts", "const ^dup"), ("b/two.ts", "const ^dup")],
    );
}

#[test]
fn tsconfig_paths_resolve_inside_the_root() {
    let g = Graph::new(
        "ts_paths",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"@lib/*": ["./src/lib/*"]}}}"#,
            ),
            ("src/lib/x.ts", "export function fromPaths() {}\n"),
            (
                "src/app.ts",
                "import { fromPaths } from '@lib/x';\nfromPaths();\n",
            ),
        ],
    );
    g.resolves(
        ("src/app.ts", "^fromPaths();"),
        ("src/lib/x.ts", "function ^fromPaths"),
    );
}

#[test]
fn packages_are_external_and_absolute_specifiers_outside_the_root() {
    let main = "import { useState } from 'react';
import { a } from '/abs/a';
import { b } from 'C:/abs/b';
useState();
a();
b();
";
    let g = Graph::new("ts_outside", &[("main.ts", main)]);
    g.is(
        ("main.ts", "^useState();"),
        "unresolved",
        Some("external"),
        &[],
    );
    g.is(
        ("main.ts", "^a();"),
        "unresolved",
        Some("outside_root"),
        &[],
    );
    g.is(
        ("main.ts", "^b();"),
        "unresolved",
        Some("outside_root"),
        &[],
    );
}

#[test]
fn members_of_this_typed_receivers_and_unknown_receivers() {
    let src = "export class Base { greet() {} }
export class Derived extends Base {
  run() { this.greet(); this.own(); }
  own() {}
}
function typed(d: Derived) { d.own(); }
function unknown(o: any) { o.greet(); }
";
    let g = Graph::new("ts_members", &[("a.ts", src)]);
    g.resolves(("a.ts", "this.^greet()"), ("a.ts", "^greet() {}"));
    g.resolves(("a.ts", "this.^own()"), ("a.ts", "^own() {}"));
    g.is(
        ("a.ts", "d.^own()"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "^own() {}")],
    );
    g.is(
        ("a.ts", "o.^greet()"),
        "candidate",
        Some("receiver_unknown"),
        &[("a.ts", "^greet() {}")],
    );
}

// Grammar upgrade (tree-sitter-typescript 3.1.0 to 5.0.0, rule D-040): one test per changed tree shape the extractor
// reaches. Each source is valid input whose tree changed; the expected result is what the source means to `tsc`.

/// 5.0.0 lists `generic_type` among the children of `implements_clause`; type arguments after a line break are still
/// read there, as `tsc` does.
#[test]
fn implements_with_type_arguments_is_an_implements_edge() {
    let src = "export interface B<T> { m(): T }
export class A implements B<number> { m() { return 1; } }
export class A2 implements B
<number> { m() { return 2; } }
export class A3 implements B { m(): never { throw 0; } }
";
    let g = Graph::new("ts_g5_implements", &[("a.ts", src)]);
    for site in [
        "implements ^B<number> {",
        "implements ^B\n<number>",
        "implements ^B {",
    ] {
        g.resolves(("a.ts", site), ("a.ts", "interface ^B<T>"));
        assert_eq!(g.site_kind("a.ts", site), "implements", "{site}");
    }
}

/// 4.0.0: a member name before a line-broken `(` is one method signature, not a property and a call signature.
#[test]
fn a_type_member_name_before_a_line_broken_parameter_list_is_a_method() {
    let src = "export interface I {
  a
  (): void
  readonly b
  (): void
}
export interface J { a(): void }
export class C implements I {
  a() {}
  b() {}
  run() { this.a(); this.b(); }
}
";
    let g = Graph::new("ts_g5_member_name_call", &[("a.ts", src)]);
    g.resolves(("a.ts", "this.^a()"), ("a.ts", "^a() {}"));
    g.resolves(("a.ts", "this.^b()"), ("a.ts", "^b() {}"));
    assert_eq!(g.site_kind("a.ts", "this.^a()"), "calls");
}

/// 4.0.0 and 5.0.0: a block-bodied arrow ends before a line-broken `(`, `+` or `-`; the next line is a statement of its
/// own, not a call of the arrow or an operand.
#[test]
fn a_block_arrow_ends_before_a_line_broken_call_or_sign() {
    let src = "export function f1() {}
export const n = 1;
export const x = () => {}
(f1);
export const y = () => {}
+ n;
export const z = () => {}
- n;
";
    let g = Graph::new("ts_g5_block_arrow", &[("a.ts", src)]);
    g.resolves(("a.ts", "(^f1)"), ("a.ts", "function ^f1"));
    assert_eq!(g.site_kind("a.ts", "(^f1)"), "references");
    g.resolves(("a.ts", "+ ^n;"), ("a.ts", "const ^n = 1"));
    g.resolves(("a.ts", "- ^n;"), ("a.ts", "const ^n = 1"));
}

/// 4.0.0: `async` and a line break in a class body is a field, so `in` on the next line is a method of its own.
#[test]
fn async_and_a_line_break_in_a_class_body_is_a_field() {
    let src = "export class C {
  async
  in() {}
  static async
  instanceof() {}
  run() { this.in(); this.instanceof(); return [this.async, C.async]; }
}
";
    let g = Graph::new("ts_g5_async_field", &[("a.ts", src)]);
    g.resolves(("a.ts", "this.^in()"), ("a.ts", "^in() {}"));
    g.resolves(("a.ts", "this.^instanceof()"), ("a.ts", "^instanceof() {}"));
    g.resolves(("a.ts", "this.^async,"), ("a.ts", "  ^async\n  in()"));
    g.resolves(("a.ts", "C.^async]"), ("a.ts", "static ^async"));
}

/// 4.0.0: a line-broken `[` or `(` after the type of `as` or `satisfies` starts a new statement, so its names are
/// values, not parts of a type.
#[test]
fn a_line_broken_bracket_after_an_assertion_type_starts_a_statement() {
    let src = "export const b = 1;
export function g() {}
export const v = 1 as number
[b];
export const w = 2 satisfies number
(g);
";
    let g = Graph::new("ts_g5_as_newline", &[("a.ts", src)]);
    g.resolves(("a.ts", "[^b]"), ("a.ts", "const ^b = 1"));
    g.resolves(("a.ts", "(^g)"), ("a.ts", "function ^g"));
}

/// 5.0.0: a block-bodied arrow that `tsc` rejects as an operand (`x = () => {}();`) is an `ERROR` node. Names in it are
/// not proven; the code after it is parsed, but a lookup that passes the file scope holding the `ERROR` is not proven
/// either (owner decision 2026-12-17, F1), so `f1()` in `f2` is not `resolved`.
#[test]
fn a_block_arrow_as_an_operand_is_an_error_and_proves_nothing() {
    let src = "export function f1() {}
export const e = () => { f1(); }();
export function f2() { f1(); }
";
    let g = Graph::new("ts_g5_arrow_operand", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "=> { ^f1(); }"));
    g.not_resolved(("a.ts", "f2() { ^f1(); }"));
}

/// F1 (review of 588df02, 2026-12-17): with no newline-terminated statement after it, a block-bodied arrow operand
/// (`() => {}()`, which `tsc` rejects) makes typescript v5.0.0 recover with an ERROR that also covers the next line's
/// `let f1 = 2;`. The shadowing declaration is then missing and `return f1` was proven to be the outer
/// `const f1`. Under v3.1.0 (44b6efb) it resolves to the local `let f1`.
const F1_SOURCE: &str = "const f1 = 1;
export function g2() {
  const e = () => {}()
  let f1 = 2;
  return f1;
}
";

#[test]
fn f1_a_block_arrow_operand_without_a_newline_keeps_the_next_declaration_ts() {
    let g = Graph::new("ts_f1_arrow_swallow", &[("a.ts", F1_SOURCE)]);
    g.not_resolved(("a.ts", "return ^f1"));
}

#[test]
fn f1_a_block_arrow_operand_without_a_newline_keeps_the_next_declaration_tsx() {
    let g = Graph::new("tsx_f1_arrow_swallow", &[("a.tsx", F1_SOURCE)]);
    g.not_resolved(("a.tsx", "return ^f1"));
}

/// Owner decision 2026-12-17 on F1: a lexical lookup that passes a scope with an `ERROR` in it is not proven. The
/// ERROR still demotes the lookup, so the edge is a candidate, not resolved. Since grammar v5.1.0 parses the next line, the
/// candidate is the inner `let f1`, the answer of tsc 7.0.2 (owner decision 2026-12-17, "후보를 tsc 정답으로").
#[test]
fn a_lookup_through_a_scope_with_an_error_is_a_candidate() {
    for (name, path) in [("ts_f1_candidate", "a.ts"), ("tsx_f1_candidate", "a.tsx")] {
        let g = Graph::new(name, &[(path, F1_SOURCE)]);
        g.is(
            (path, "return ^f1"),
            "candidate",
            Some("ambiguous_name"),
            &[(path, "let ^f1 = 2")],
        );
    }
}

/// Negative control: an `ERROR` in a sibling function does not demote a proof in this one, not even of a name it takes
/// from the file scope, and the file's own proofs outside the erroring function stay. Inside the erroring function a
/// lookup of a name found before the `ERROR` is demoted, so the control tells the rule from no rule.
#[test]
fn an_error_in_a_sibling_scope_does_not_demote_a_proof() {
    let src = "const top = 1;
export function ok() {
  const a = 1;
  return a + top;
}
export function bad() {
  const k = 3;
  const e = () => {}()
  let z = 2;
  return k;
}
";
    let g = Graph::new("ts_f1_sibling", &[("a.ts", src)]);
    g.resolves(("a.ts", "return ^a"), ("a.ts", "const ^a = 1"));
    g.resolves(("a.ts", "+ ^top"), ("a.ts", "const ^top = 1"));
    g.is(
        ("a.ts", "return ^k"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "const ^k = 3")],
    );
}

/// R1 (review of 2464882): an `ERROR` inside an arrow function's expression body swallows the next statement of the
/// enclosing function, so the enclosing function's statement list is marked, not only the arrow's scope. `tsc` binds
/// `return x` to the local `let x`.
#[test]
fn an_error_in_an_arrow_body_demotes_the_enclosing_statement_list() {
    let src = "const x = 1;
export function o() {
  const g = () => () => {}()
  let x = 2;
  return x;
}
";
    for (name, path) in [("ts_r1_e1", "a.ts"), ("tsx_r1_e1", "a.tsx")] {
        let g = Graph::new(name, &[(path, src)]);
        g.not_resolved((path, "return ^x"));
    }
}

/// R1, the ternary variant: the `ERROR` is a child of a `ternary_expression` inside the arrow.
#[test]
fn an_error_in_a_ternary_arm_demotes_the_enclosing_statement_list() {
    let src = "const x = 1;
export function o() {
  const g = (d: boolean) => d ? 1 : () => {}()
  let x = 2;
  return x;
}
";
    for (name, path) in [("ts_r1_e3", "a.ts"), ("tsx_r1_e3", "a.tsx")] {
        let g = Graph::new(name, &[(path, src)]);
        g.not_resolved((path, "return ^x"));
    }
}

/// R2 (review of 2464882): a module whose file scope holds an `ERROR` proves no export through `export *` or its own
/// export list: the swallowed `export let x` made `export * from './d'` win, where `tsc` binds `c.ts`'s own `x`.
fn star_files(c_tail: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "d.ts",
            "export const x = 1;\nexport function f() {}\n".into(),
        ),
        (
            "b.ts",
            "import { x, f } from './c';\nexport const y = x;\nf();\n".into(),
        ),
        (
            "c.ts",
            format!("export * from './d';\nconst e = () => {{}}()\n{c_tail}"),
        ),
    ]
}

fn star_graph(name: &str, c_tail: &str) -> Graph {
    let files = star_files(c_tail);
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    Graph::new(name, &files)
}

#[test]
fn a_star_export_through_a_module_with_an_error_is_not_proven_let() {
    let g = star_graph(
        "ts_r2_star_let",
        "export let x = 2;\nexport function f() {}\n",
    );
    g.not_resolved(("b.ts", "{ ^x, f }"));
    g.not_resolved(("b.ts", "= ^x;"));
}

#[test]
fn a_star_export_through_a_module_with_an_error_is_not_proven_const() {
    let g = star_graph(
        "ts_r2_star_const",
        "export const x = 2;\nexport function f() {}\n",
    );
    g.not_resolved(("b.ts", "{ ^x, f }"));
    g.not_resolved(("b.ts", "= ^x;"));
}

#[test]
fn a_star_export_through_a_module_with_an_error_is_not_proven_fn() {
    let g = star_graph("ts_r2_star_fn", "export function f() {}\n");
    g.not_resolved(("b.ts", "{ x, ^f }"));
    g.not_resolved(("b.ts", "^f();"));
}

/// R2, b2: an export list names a declaration the `ERROR` swallowed; the type `x` alone is not every declaration.
#[test]
fn an_export_list_in_a_module_with_an_error_is_not_proven() {
    let c = "type x = string;
const e = () => {}()
let x = 2;
export { x };
";
    let b = "import { x } from './c';
export const y = x;
export type T = x;
";
    let g = Graph::new("ts_r2_export_list", &[("c.ts", c), ("b.ts", b)]);
    g.not_resolved(("c.ts", "export { ^x }"));
    g.not_resolved(("b.ts", "{ ^x }"));
}

/// R2, heritage: the class a `class D extends Unrelated` names was looked up through a scope with an `ERROR`, so the
/// graph does not know what D extends and D.m is one of the targets of `v.m()` for a `v: Base`.
#[test]
fn a_heritage_looked_up_through_a_scope_with_an_error_is_not_proven() {
    let src = "export class Base { m() {} }
class Unrelated {}
export namespace N {
  const e = () => {}()
  let Unrelated = Base;
  export class D extends Unrelated { m() {} }
}
export function use(v: Base) {
  v.m();
}
";
    let g = Graph::new("ts_r2_heritage", &[("a.ts", src)]);
    g.is(
        ("a.ts", "v.^m();"),
        "candidate",
        Some("ambiguous_name"),
        &[
            ("a.ts", "class Base { ^m() {} }"),
            ("a.ts", "class D extends Unrelated { ^m() {} }"),
        ],
    );
}

/// R2, `import X = A.B`: the chain's first name was looked up through a scope with an `ERROR`.
#[test]
fn an_import_alias_chain_looked_up_through_a_scope_with_an_error_is_not_proven() {
    let src = "export {};
namespace A { export const B = 1; }
export namespace N {
  const e = () => {}()
  let A = 2;
  export import X = A.B;
}
export const u = N.X;
";
    let g = Graph::new("ts_r2_alias_chain", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "N.^X;"));
}

/// H1 (review of af23be4): a lookup from one body of a merged namespace reads the other bodies' exports, so an `ERROR`
/// in a sibling body (it may swallow or reshape an export) leaves the lookup unproven, as one through its own scope
/// would. `tsc` binds `x` to `N.x`, the outer `const x` is not the answer.
#[test]
fn a_lexical_lookup_through_a_merged_body_with_an_error_is_not_proven() {
    let src = "export {};
const x = 0;
namespace N {
  const e = () => {}()
  export let x = 2;
}
namespace N {
  export function f() { return x; }
}
";
    for (name, path) in [("ts_h1_n4b", "a.ts"), ("tsx_h1_n4b", "a.tsx")] {
        let g = Graph::new(name, &[(path, src)]);
        g.not_resolved((path, "return ^x"));
    }
}

/// H1, a call: `tsc` calls `N.x`.
#[test]
fn a_call_through_a_merged_body_with_an_error_is_not_proven() {
    let src = "export {};
function x() {}
namespace N {
  const e = () => {}()
  export function x() {}
}
namespace N {
  export function f() { x(); }
}
";
    for (name, path) in [("ts_h1_n4d", "a.ts"), ("tsx_h1_n4d", "a.tsx")] {
        let g = Graph::new(name, &[(path, src)]);
        g.not_resolved((path, "{ ^x(); }"));
    }
}

/// H1, heritage: `tsc` extends `N.Base`.
#[test]
fn a_heritage_through_a_merged_body_with_an_error_is_not_proven() {
    let src = "export {};
class Base { m() {} }
namespace N {
  const e = () => {}()
  export class Base { m() {} }
}
namespace N {
  export class D extends Base {}
}
export function u(d: N.D) { d.m(); }
";
    let g = Graph::new("ts_h1_n20", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "extends ^Base"));
}

/// H1: the same rule for the other merges of one name in a scope: an enum, a function or class with a namespace, and
/// a namespace inside another one.
#[test]
fn a_lookup_through_other_merged_bodies_with_an_error_is_not_proven() {
    let ns = |head: &str| {
        format!(
            "export {{}};\nconst x = 0;\n{head}namespace N {{\n  const e = () => {{}}()\n  export let x = 2;\n}}\nnamespace N {{\n  export function f() {{ return x; }}\n}}\n"
        )
    };
    let enum_src = "export {};
const A = 0;
enum E {
  A = 1,
  X = () => {}()
}
enum E { B = A }
";
    let nested = "export {};
const x = 0;
namespace M { namespace N {
  const e = () => {}()
  export let x = 2;
}
namespace N {
  export function f() { return x; }
} }
";
    for (name, src, needle) in [
        ("ts_h1_enum", enum_src.to_string(), "B = ^A"),
        ("ts_h1_fn_ns", ns("function N() {}\n"), "return ^x"),
        ("ts_h1_class_ns", ns("class N {}\n"), "return ^x"),
        ("ts_h1_nested_ns", nested.to_string(), "return ^x"),
    ] {
        let g = Graph::new(name, &[("a.ts", &src)]);
        g.not_resolved(("a.ts", needle));
    }
}

/// H1, control: a merged body without an `ERROR` in the group still proves the lookup.
#[test]
fn a_merged_body_lookup_without_an_error_stays_proven() {
    let src = "export {};
const x = 0;
namespace N {
  export let x = 2;
}
namespace N {
  export function f() { return x; }
}
";
    let g = Graph::new("ts_h1_control", &[("a.ts", src)]);
    g.resolves(("a.ts", "return ^x"), ("a.ts", "let ^x = 2"));
}

/// Review of 71b63ff, P2 (before it, pre-existing): the bodies of `declare global` in one file are one symbol table, so a
/// lookup in one body reads the declarations of the others before the module's own, as `tsc` does (the `var x` of the
/// first body, not the module's `const x`). A declaration of a global body is never a proof (F1 of the review of
/// d26e75c: the TypeScript library may declare the name too), so the answer is a `candidate` among those found.
#[test]
fn a_lookup_in_one_declare_global_body_reads_the_other_bodies() {
    let value = "export {};
const x = 0;
declare global {
  var x: number;
}
declare global {
  function f(): typeof x;
}
";
    let ty = "export {};
interface T { a: string }
declare global {
  interface T { b: number }
}
declare global {
  var v: T;
}
";
    for (name, path) in [("ts_gb_value", "a.ts"), ("tsx_gb_value", "a.tsx")] {
        let g = Graph::new(name, &[(path, value)]);
        g.is(
            (path, "typeof ^x"),
            "candidate",
            Some("ambiguous_name"),
            &[(path, "var ^x")],
        );
    }
    for (name, path) in [("ts_gb_type", "a.ts"), ("tsx_gb_type", "a.tsx")] {
        let g = Graph::new(name, &[(path, ty)]);
        g.is(
            (path, "v: ^T"),
            "candidate",
            Some("ambiguous_name"),
            &[(path, "interface ^T { b")],
        );
    }
}

/// The same with an `ERROR` in the first body: it may have swallowed or reshaped a declaration the lookup reads, so the
/// module's `const x` is not proven.
#[test]
fn a_lookup_through_declare_global_bodies_with_an_error_is_not_proven() {
    let src = "export {};
const x = 0;
declare global {
  const e = () => {}()
  var x: number;
}
declare global {
  function f(): typeof x;
}
";
    for (name, path) in [("ts_gb_error", "a.ts"), ("tsx_gb_error", "a.tsx")] {
        let g = Graph::new(name, &[(path, src)]);
        g.not_resolved((path, "typeof ^x"));
    }
}

/// Review of 71b63ff, P2 (before it, pre-existing): `tsc` answers every body of a merged namespace for a reference to
/// it, so a reference is not `resolved` to just the first body (with or without an `ERROR` in a body).
#[test]
fn a_reference_to_a_namespace_declared_in_several_bodies_is_not_resolved_to_one() {
    let plain = "export {};
namespace N {
  export let x = 2;
}
namespace N { export const y = 1; }
export const u = N.x;
";
    let error = "export {};
namespace N {
  const e = () => {}()
  export let x = 2;
}
namespace N { export const y = 1; }
export const u = N.x;
export const w = N.y;
";
    let heritage = "export {};
class Base { m() {} }
namespace N {
  const e = () => {}()
  export class Base { m() {} }
}
namespace N {
  export class D extends Base {}
}
export function u(d: N.D) { d.m(); }
";
    for (name, path) in [("ts_nsb_plain", "a.ts"), ("tsx_nsb_plain", "a.tsx")] {
        let g = Graph::new(name, &[(path, plain)]);
        g.is(
            (path, "u = ^N.x"),
            "candidate",
            Some("ambiguous_name"),
            &[
                (path, "namespace ^N {\n  export let"),
                (path, "namespace ^N { export"),
            ],
        );
        // the member is still proven
        g.resolves((path, "N.^x"), (path, "let ^x = 2"));
    }
    for (name, path) in [("ts_nsb_error", "a.ts"), ("tsx_nsb_error", "a.tsx")] {
        let g = Graph::new(name, &[(path, error)]);
        for site in ["u = ^N.x", "w = ^N.y"] {
            g.is(
                (path, site),
                "candidate",
                Some("ambiguous_name"),
                &[
                    (path, "namespace ^N {\n  const"),
                    (path, "namespace ^N { export"),
                ],
            );
        }
    }
    let g = Graph::new("ts_nsb_heritage", &[("a.ts", heritage)]);
    g.is(
        ("a.ts", "d: ^N.D"),
        "candidate",
        Some("ambiguous_name"),
        &[
            ("a.ts", "namespace ^N {\n  const"),
            ("a.ts", "namespace ^N {\n  export class D"),
        ],
    );
}

/// F1 (review of d26e75c): a name found in a `declare global` body, the same body or another, is not proven: the
/// TypeScript library may also declare it (`Array`, `Window`), as for any other global.
#[test]
fn a_name_found_in_a_declare_global_body_is_not_proven() {
    let cross = "export {};
declare global {
  interface Array<T> { zz(): void }
}
declare global {
  var a: Array<number>;
}
";
    let same = "export {};
declare global {
  interface Array<T> { zz(): void }
  var a: Array<number>;
}
";
    let window = "export {};
declare global {
  interface Window { zz: number }
}
declare global {
  var w: Window;
}
";
    for (name, src, site, target) in [
        ("x1", cross, "a: ^Array", "interface ^Array"),
        ("x2", same, "a: ^Array", "interface ^Array"),
        ("x8", window, "w: ^Window", "interface ^Window"),
    ] {
        for (kind, path) in [("ts", "a.ts"), ("tsx", "a.tsx")] {
            let g = Graph::new(&format!("{kind}_gl_{name}"), &[(path, src)]);
            g.is(
                (path, site),
                "candidate",
                Some("ambiguous_name"),
                &[(path, target)],
            );
        }
    }
}

/// F2 (review of d26e75c): a name that finds a namespace declared in several bodies of one merge group is not
/// resolved to the body the lookup meets first, even when that is its own body (`tsc` answers every body).
#[test]
fn a_namespace_found_in_its_own_body_of_a_merged_group_is_not_resolved_to_one() {
    let global = "export {};
declare global {
  namespace G { export const a = 1; }
}
declare global {
  namespace G { export const b = 1; }
  var q: typeof G.a;
}
";
    let nested = "export {};
namespace O { export namespace N { export const a = 1; } }
namespace O {
  export namespace N { export const b = 1; }
  export const u = N.a;
}
export const v = O.N.b;
";
    for (kind, path) in [("ts", "a.ts"), ("tsx", "a.tsx")] {
        let g = Graph::new(&format!("{kind}_gl_x7"), &[(path, global)]);
        g.is(
            (path, "typeof ^G.a"),
            "candidate",
            Some("ambiguous_name"),
            &[
                (path, "namespace ^G { export const a"),
                (path, "namespace ^G { export const b"),
            ],
        );
        let g = Graph::new(&format!("{kind}_ns_x10"), &[(path, nested)]);
        g.is(
            (path, "u = ^N.a"),
            "candidate",
            Some("ambiguous_name"),
            &[
                (path, "namespace ^N { export const a"),
                (path, "namespace ^N { export const b"),
            ],
        );
    }
}

/// F3 (review of f7d0eca, before it pre-existing): a name whose declarations are merged across several bodies, an enum
/// declared twice or a class with a namespace, is not resolved to one of them (`tsc` answers every declaration).
#[test]
fn a_name_merged_across_several_declarations_is_not_resolved_to_one() {
    let enums = "export {};
enum E { A }
enum E { B = 1 }
export const u = E.A;
export const v = E.B;
";
    let class = "export {};
class C {}
namespace C { export const a = 1; }
export const u = C.a;
export const v = new C();
";
    for (kind, path) in [("ts", "a.ts"), ("tsx", "a.tsx")] {
        let g = Graph::new(&format!("{kind}_merge_x5"), &[(path, enums)]);
        for site in ["u = ^E.A", "v = ^E.B"] {
            g.is(
                (path, site),
                "candidate",
                Some("ambiguous_name"),
                &[(path, "enum ^E { A }"), (path, "enum ^E { B")],
            );
        }
        let g = Graph::new(&format!("{kind}_merge_x6"), &[(path, class)]);
        g.is(
            (path, "u = ^C.a"),
            "candidate",
            Some("ambiguous_name"),
            &[(path, "class ^C {}"), (path, "namespace ^C {")],
        );
        // a call names what can be called: `new C()` stays the class
        g.resolves((path, "new ^C()"), (path, "class ^C {}"));
    }
}

/// M1 (review of af23be4): `import x = require()` follows the `export =` of a module whose file scope holds an
/// `ERROR`; the swallowed declaration could be what `export =` names, so the edge is not proven.
#[test]
fn an_export_assignment_in_a_module_with_an_error_is_not_proven() {
    let c = "const x = 1;
const e = () => {}()
let q = 2;
export = x;
";
    let b = "import x = require('./c');
export const y = x;
";
    let g = Graph::new("ts_m1_export_eq", &[("c.ts", c), ("b.ts", b)]);
    g.not_resolved(("b.ts", "import ^x ="));
    g.not_resolved(("b.ts", "= ^x;"));
}

// Regression tests: each wrong `resolved` edge A1 found on the development corpora, reduced.

/// jotai `(atom: AnyAtom) => void`, swr `[key: string, delay: number]`: parameter names of function types and tuple
/// labels were resolved to an outer declaration of the same name.
#[test]
fn function_type_parameters_and_tuple_labels_are_declarations() {
    let src = "export {};
const atom = 1;
const key = 2;
type F = (atom: number) => void;
type T = [key: string];
";
    let g = Graph::new("ts_reg_function_types", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "(^atom: number)"));
    g.not_resolved(("a.ts", "[^key: string]"));
}

/// jotai `Object.assign(new Error(), { errors })`: a shorthand property is also a property declaration, which tsc
/// may report instead of the variable.
#[test]
fn shorthand_properties_are_candidates() {
    let src = "export {};
const errors = [1];
const o = { errors };
";
    let g = Graph::new("ts_reg_shorthand", &[("a.ts", src)]);
    g.is(
        ("a.ts", "{ ^errors }"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "const ^errors")],
    );
}

/// vscode-languageserver-node `item: code.Diagnostic` beside a later `const code`, mobx `t.Node` with
/// `const { t } = ctx`: the first name of a qualified type name is a namespace, never a plain value.
#[test]
fn qualifier_heads_in_types_are_namespaces() {
    let main = "import * as code from './code';
function f(item: code.Diagnostic) {
  const code = 1;
  return code;
}
";
    let g = Graph::new(
        "ts_reg_qualifier",
        &[
            ("code.ts", "export interface Diagnostic {}\n"),
            ("main.ts", main),
        ],
    );
    g.resolves(("main.ts", "item: ^code.Diagnostic"), ("code.ts", ""));
    g.resolves(
        ("main.ts", "code.^Diagnostic"),
        ("code.ts", "interface ^Diagnostic"),
    );
}

/// mobx `import mobxReactPlugin = require("../src/vite")`: `import = require` names what the module's `export =`
/// names, not the module.
#[test]
fn import_require_follows_export_assignment() {
    let lib = "function plugin() {}
namespace plugin { export interface Options {} }
export = plugin;
";
    let g = Graph::new(
        "ts_reg_export_assign",
        &[
            ("lib.ts", lib),
            ("use.ts", "import plugin = require('./lib');\nplugin();\n"),
        ],
    );
    g.resolves(("use.ts", "^plugin();"), ("lib.ts", "function ^plugin"));
}

/// yaml `let readArtifact` assigned later, vscode-languageserver-node `const X: new () => R`, mobx
/// `afterEachExtra = () => {}` as a parameter default: tsc names the signature a call reaches, declared elsewhere.
#[test]
fn calls_through_indirect_variables_are_not_proven() {
    let src = "export {};
let late: (s: string) => void;
late = (s: string) => {};
late('x');
function withDefault(cb = () => {}) { cb(); }
interface R {}
const Ctor: new () => R = class {};
new Ctor();
const direct = () => {};
direct();
";
    let g = Graph::new("ts_reg_indirect", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "^late('x')"));
    g.not_resolved(("a.ts", "^cb();"));
    g.not_resolved(("a.ts", "new ^Ctor()"));
    g.resolves(("a.ts", "^direct();"), ("a.ts", "const ^direct"));
}

/// vscode-languageserver-node tsconfig-gen: a local namespace beside an import of the same name; tsc took the import.
#[test]
fn a_local_declaration_beside_an_import_of_its_name_is_not_proven() {
    let main = "import { Opts } from './types';
namespace Opts { export function flatten() {} }
Opts.flatten();
";
    let g = Graph::new(
        "ts_reg_import_conflict",
        &[
            ("types.ts", "export type Opts = { a: number };\n"),
            ("main.ts", main),
        ],
    );
    g.not_resolved(("main.ts", "^Opts.flatten()"));
}

/// yaml `this.constructor`: the object's constructor function, not the class's constructor declaration.
#[test]
fn this_constructor_is_not_the_constructor_declaration() {
    let src = "export class C {
  constructor() {}
  clone() { return this.constructor; }
}
";
    let g = Graph::new("ts_reg_constructor", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "this.^constructor;"));
}

/// swr examples `import { GlobalSWRConfig } from 'global-swr-config'` with `baseUrl: "."`: TypeScript 7 no
/// longer reads `baseUrl`, so the bare specifier names a package.
#[test]
fn base_url_does_not_resolve_bare_specifiers() {
    let g = Graph::new(
        "ts_reg_base_url",
        &[
            ("tsconfig.json", r#"{"compilerOptions": {"baseUrl": "."}}"#),
            ("lib.ts", "export function viaBase() {}\n"),
            ("app.ts", "import { viaBase } from 'lib';\nviaBase();\n"),
        ],
    );
    g.is(
        ("app.ts", "^viaBase();"),
        "unresolved",
        Some("external"),
        &[],
    );
}

/// jotai `action.atom`, vscode-languageserver-node `info.items`: a member of a union type alias depends on the
/// narrowing at the site.
#[test]
fn members_of_union_branches_are_not_proven() {
    let src = "export {};
type Action = { type: 'a'; atom: number } | { type: 'b'; atom: string };
function r(action: Action) { return action.atom; }
";
    let g = Graph::new("ts_reg_union", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "action.^atom"));
}

/// headlessui vue `FocusTrap.features` with `Object.assign(defineComponent({ props: { features } }), …)`: only the
/// last literal of `Object.assign(f, {…})` with a named `f` declares members, and a nested literal's members are its
/// property's.
#[test]
fn object_members_come_from_the_literal_itself() {
    let src = "export {};
declare function make(o: object): any;
function Root() {}
const Trap = Object.assign(make({ props: { features: 1 } }), { All: 1 });
Trap.features;
const nested = { a: { inner: 1 } };
nested.inner;
nested.a;
const Combo = Object.assign(Root, { Button: 1 });
Combo.Button;
";
    let g = Graph::new("ts_reg_object", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "Trap.^features"));
    g.not_resolved(("a.ts", "nested.^inner"));
    g.is(
        ("a.ts", "nested.^a;"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "{ ^a: {")],
    );
    g.is(
        ("a.ts", "Combo.^Button"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "{ ^Button: 1 }")],
    );
}

/// headlessui vue `event instanceof Event && event.defaultPrevented`: `instanceof` narrows the declared type.
#[test]
fn members_through_a_narrowed_receiver_are_not_proven() {
    let src = "export {};
function h(event: { prevented: boolean }) {
  if (event instanceof Event && event.prevented) {}
}
";
    let g = Graph::new("ts_reg_narrowed", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "event.^prevented"));
}

// Review 1 of PR #14: each wrong `resolved` edge the review found, reduced.

/// Finding 1: an export binding names every declaration of its name, and a site takes the ones with its meaning.
#[test]
fn export_bindings_keep_every_declaration_of_the_name() {
    let lib = "const Status = { On: 'on' } as const;
type Status = (typeof Status)[keyof typeof Status];
export { Status };
";
    let lib2 = "const Mode = 1;
interface Mode { a: number }
export default Mode;
";
    let main = "import { Status } from './lib';
import Mode from './lib2';
const s: Status = Status.On;
let m: Mode;
";
    let g = Graph::new(
        "ts_rev_export_meanings",
        &[("lib.ts", lib), ("lib2.ts", lib2), ("main.ts", main)],
    );
    g.resolves(("main.ts", "s: ^Status"), ("lib.ts", "type ^Status"));
    g.resolves(("main.ts", "= ^Status.On"), ("lib.ts", "const ^Status"));
    g.resolves(("main.ts", "m: ^Mode"), ("lib2.ts", "interface ^Mode"));
}

/// Finding 2: the last name of a qualified type name has the type meaning.
#[test]
fn qualified_type_names_have_the_type_meaning() {
    let lib = "export const Status = 1;
export type Status = 'on';
";
    let main = "import * as lib from './lib';
const s: lib.Status = 'on';
const v = lib.Status;
namespace NS { export interface Foo { a: 1 } export const Foo = 1; }
let f: NS.Foo;
let g = NS.Foo;
";
    let g = Graph::new(
        "ts_rev_qualified_type",
        &[("lib.ts", lib), ("main.ts", main)],
    );
    g.resolves(("main.ts", "s: lib.^Status"), ("lib.ts", "type ^Status"));
    g.resolves(("main.ts", "v = lib.^Status"), ("lib.ts", "const ^Status"));
    g.resolves(("main.ts", "f: NS.^Foo"), ("main.ts", "interface ^Foo"));
    g.resolves(("main.ts", "g = NS.^Foo"), ("main.ts", "const ^Foo"));
}

/// Finding 3: an import whose target lacks the meaning a site looks for does not bind the site; tsc looks further
/// out (here the global `Event`).
#[test]
fn an_import_without_the_wanted_meaning_does_not_bind() {
    let main = "import { Event } from './types';
import { Thing } from './values';
const e: Event = { kind: 'x' };
new Event('click');
let t: Thing;
";
    let g = Graph::new(
        "ts_rev_import_meaning",
        &[
            ("types.ts", "export interface Event { kind: string }\n"),
            ("values.ts", "export const Thing = 1;\n"),
            ("main.ts", main),
        ],
    );
    g.resolves(("main.ts", "e: ^Event"), ("types.ts", "interface ^Event"));
    g.not_resolved(("main.ts", "new ^Event("));
    g.not_resolved(("main.ts", "t: ^Thing"));
}

/// Finding 4: an interface merged with a class declares members of its instances.
#[test]
fn an_interface_merged_with_a_class_declares_its_members() {
    let src = "export {};
class Base { on(): number { return 1; } }
interface Store { on(): 1 }
class Store extends Base { m() { this.on(); } }
const st = new Store();
st.on();
function t(x: Store) { x.on(); }
";
    let g = Graph::new("ts_rev_merged_class", &[("a.ts", src)]);
    g.resolves(("a.ts", "this.^on()"), ("a.ts", "Store { ^on(): 1 }"));
    for site in ["st.^on()", "x.^on()"] {
        g.is(
            ("a.ts", site),
            "candidate",
            Some("ambiguous_name"),
            &[("a.ts", "Store { ^on(): 1 }")],
        );
    }
}

/// Finding 4: a module augmentation or a global interface may merge with a class declared elsewhere.
#[test]
fn augmented_classes_are_not_proven() {
    let a = "export class Base { on() { return 1; } }
export class Store extends Base {}
const s = new Store();
s.on();
";
    let aug = "import './a';
declare module './a' { interface Store { on(): 2 } }
";
    let script = "class GB { on() {} }
class G extends GB {}
const gg = new G();
gg.on();
";
    let glob = "export {};
declare global { interface G { on(): 2 } }
";
    let g = Graph::new(
        "ts_rev_augmented",
        &[
            ("a.ts", a),
            ("aug.ts", aug),
            ("script.ts", script),
            ("glob.ts", glob),
        ],
    );
    g.not_resolved(("a.ts", "s.^on()"));
    g.not_resolved(("script.ts", "gg.^on()"));
}

/// Finding 5: type predicates (written or inferred), assertion functions, `this is` methods and
/// `instanceof` on a property narrow a receiver: no member through a declared type is resolved, guard or not.
#[test]
fn members_through_any_narrowing_are_not_proven() {
    let src = "export {};
class Base { m() {} }
class Derived extends Base { m() {} }
function isD(x: Base): x is Derived { return x instanceof Derived; }
function assertD(x: Base): asserts x is Derived {}
const inferred = (x: Base) => x instanceof Derived;
function plain(x: Base) { return 1; }
function a(y: Base) { if (isD(y)) y.m(); }
function b(z: Base) { assertD(z); z.m(); }
function c(w: Base) { if (inferred(w)) w.m(); }
function e(u: Base) { plain(u); u.m(); }
const wrapped = (x: Base) => isD(x);
function f2(r: Base) { if (wrapped(r)) r.m(); }
class Base2 { isD(): this is Derived2 { return true; } m() {} }
class Derived2 extends Base2 { m() {} }
function d(v: Base2) { if (v.isD()) v.m(); }
class Base3 {
  isD(): this is Derived3 { return true; }
  m() {}
  run() { if (this.isD()) this.m(); }
}
class Derived3 extends Base3 { m() {} }
class Holder {
  b: Base = new Base();
  run() { if (this.b instanceof Derived) this.b.m(); }
  run2() { if (isD(this.b)) this.b.m(); }
}
";
    let g = Graph::new("ts_rev_narrowing", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "y.^m()"));
    g.not_resolved(("a.ts", "z.^m()"));
    g.not_resolved(("a.ts", "w.^m()"));
    g.not_resolved(("a.ts", "v.^m()"));
    g.not_resolved(("a.ts", "r.^m()"));
    g.not_resolved(("a.ts", "this.^m()"));
    g.not_resolved(("a.ts", "Derived) this.b.^m()"));
    g.not_resolved(("a.ts", "(this.b)) this.b.^m()"));
    g.is(
        ("a.ts", "u.^m()"),
        "candidate",
        Some("ambiguous_name"),
        &[
            ("a.ts", "class Base { ^m()"),
            ("a.ts", "class Derived extends Base { ^m()"),
        ],
    );
}

/// Finding 6: the exports of merged namespaces, and the members of merged enums, are in scope in each declaration.
#[test]
fn merged_namespaces_and_enums_share_members() {
    let src = "export {};
const a = 'x';
namespace N { export const a = 1; }
namespace N { export const b: 1 = a; }
const A = {};
enum E { A = 1 }
enum E { B = A }
namespace M { const p = 1; }
const p = 2;
namespace M { export const q = p; }
const X = 0;
enum F { X = 1 }
namespace F { export const y = X; }
";
    let g = Graph::new(
        "ts_rev_merged_scopes",
        &[
            ("a.ts", src),
            ("s1.ts", "namespace G { export const k = 1; }\n"),
            (
                "s2.ts",
                "const k = 2;\nnamespace G { export const r = k; }\n",
            ),
        ],
    );
    g.resolves(("a.ts", "b: 1 = ^a;"), ("a.ts", "export const ^a = 1"));
    g.resolves(("a.ts", "B = ^A }"), ("a.ts", "enum E { ^A = 1 }"));
    g.resolves(("a.ts", "q = ^p;"), ("a.ts", "const ^p = 2"));
    // enum members are not in scope in a namespace merged with the enum
    g.resolves(("a.ts", "y = ^X;"), ("a.ts", "const ^X = 0"));
    g.not_resolved(("s2.ts", "r = ^k;"));
}

/// Finding 7: parameter initializers do not see the declarations of the body.
#[test]
fn parameter_initializers_do_not_see_the_body() {
    let src = "const b = 'x';
const bb = 'y';
const cc = 'z';
export function f(a = b) { const b = 1; return a + b; }
export const g = (c = bb) => { const bb = 2; return c; };
export class K { m(d = cc) { var cc = 3; return d; } }
";
    let g = Graph::new("ts_rev_parameters", &[("a.ts", src)]);
    g.resolves(("a.ts", "(a = ^b)"), ("a.ts", "const ^b = 'x'"));
    g.resolves(("a.ts", "(c = ^bb)"), ("a.ts", "const ^bb = 'y'"));
    g.resolves(("a.ts", "(d = ^cc)"), ("a.ts", "const ^cc = 'z'"));
    g.resolves(("a.ts", "a + ^b;"), ("a.ts", "const ^b = 1"));
}

/// Finding 8: an explicit re-export that finds nothing is not replaced by an `export *` of the same module.
#[test]
fn explicit_re_exports_shadow_export_star() {
    let g = Graph::new(
        "ts_rev_explicit_reexport",
        &[
            ("x.ts", "export const other = 1;\n"),
            ("star.ts", "export function foo() {}\n"),
            (
                "barrel.ts",
                "export { foo } from './x';\nexport * from './star';\n",
            ),
            (
                "barrel2.ts",
                "export { foo } from 'pkg';\nexport * from './star';\n",
            ),
            (
                "barrel3.ts",
                "export { foo } from './missing';\nexport * from './star';\n",
            ),
            (
                "use.ts",
                "import { foo } from './barrel';\nimport { foo as f2 } from './barrel2';\nimport { foo as f3 } from './barrel3';\nfoo();\nf2();\nf3();\n",
            ),
        ],
    );
    g.is(
        ("use.ts", "^foo();"),
        "unresolved",
        Some("no_such_target"),
        &[],
    );
    g.is(("use.ts", "^f2();"), "unresolved", Some("external"), &[]);
    g.is(
        ("use.ts", "^f3();"),
        "unresolved",
        Some("missing_file"),
        &[],
    );
}

/// Finding 10: a name declared many times is not proven, and a site's qualifier stays bounded.
#[test]
fn names_declared_many_times_are_bounded() {
    let mut src = String::from("export {};\n");
    for _ in 0..3000 {
        src.push_str("var many = 1;\n");
    }
    src.push_str("console.log(many);\n");
    let g = Graph::new("ts_rev_many", &[("a.ts", &src)]);
    g.is(
        ("a.ts", "log(^many)"),
        "unresolved",
        Some("ambiguous_name"),
        &[],
    );
    let start = g.pos("a.ts", "log(^many)") as i64;
    let q: String = Reader::open(&g.data)
        .unwrap()
        .read(|conn| {
            completion(conn)?.require_ready()?;
            Ok(conn.query_row(
                "SELECT qualifier FROM sites WHERE path = 'a.ts' AND start = ?1",
                [start],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value;
    assert!(q.len() < 2000, "{}", q.len());
}

/// Finding 11: on Windows a specifier names a file whatever the case of its spelling.
#[cfg(windows)]
#[test]
fn specifiers_match_paths_case_insensitively_on_windows() {
    let g = Graph::new(
        "ts_rev_case",
        &[
            ("lib/Util.ts", "export function u() {}\n"),
            ("main.ts", "import { u } from './LIB/util';\nu();\n"),
        ],
    );
    g.resolves(("main.ts", "^u();"), ("lib/Util.ts", "function ^u"));
}

// Review 2 (PR #14).

/// Finding 4: interfaces in another body of the class's namespace merge with the class.
#[test]
fn an_interface_in_another_namespace_body_merges_with_the_class() {
    let src = "export {};
namespace N {
  export class Base { on(): number { return 1; } }
  export class Store extends Base { m() { const v: 1 = this.on(); } }
}
namespace N { export interface Store { on(): 1; } }
";
    let g = Graph::new("ts_rev2_ns_merge", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "this.^on()"));
}

/// Finding 5: a typed receiver passed to a call that may be a guard (a callee outside the graph, a destructured
/// binding, a call's result, a type from a package) or called with a method of a base outside the graph is not
/// proven, and neither is one passed to no guard.
#[test]
fn receivers_passed_to_possible_guards_are_not_proven() {
    let src = "import * as g from 'pkg';
import type { Guard } from 'pkg';
import { Model } from 'pkg';
class Base { m(): number { return 1; } }
class Derived extends Base { override m(): 2 { return 2; } }
function fa(ya: Base) { if (g.isInst(ya, Derived)) ya.m(); }
declare const isDb: Guard<Base, Derived>;
function fb(yb: Base) { if (isDb(yb)) yb.m(); }
function makeGuards() { return { isD: (x: Base): x is Derived => x instanceof Derived }; }
const { isD: check } = makeGuards();
function fc(yc: Base) { if (check(yc)) yc.m(); }
function makeGuard<T>(c: new (...a: any[]) => T) { return (x: unknown): x is T => x instanceof c; }
const isDd = makeGuard(Derived);
function fd(yd: Base) { if (isDd(yd)) yd.m(); }
class MBase extends Model { m(): number { return 1; } }
class MDerived extends MBase { override m(): 2 { return 2; } }
function fe(ye: MBase) { if (ye.isA(MDerived)) ye.m(); }
function plain(x: Base) { return 1; }
function fp(yp: Base) { plain(yp); const s = [String(yp)]; yp.m(); }
";
    // unrelated declarations of the same names, which a lookup by name would find
    let other = "export function isInst(x: unknown, c: unknown) { return true; }
export type Guard<A, B> = (x: A) => boolean;
export function isA(c: unknown) { return true; }
";
    let g = Graph::new("ts_rev2_guards", &[("a.ts", src), ("other.ts", other)]);
    g.not_resolved(("a.ts", "ya.^m()"));
    g.not_resolved(("a.ts", "yb.^m()"));
    g.not_resolved(("a.ts", "yc.^m()"));
    g.not_resolved(("a.ts", "yd.^m()"));
    g.not_resolved(("a.ts", "ye.^m()"));
    g.is(
        ("a.ts", "yp.^m()"),
        "candidate",
        Some("ambiguous_name"),
        &[
            ("a.ts", "class Base { ^m()"),
            ("a.ts", "Derived extends Base { override ^m()"),
        ],
    );
}

/// Finding 6: a module augmentation may add exports to a namespace of the module, which a lookup leaving one of the
/// namespace's bodies would find first.
#[test]
fn a_lookup_out_of_an_augmentable_namespace_is_not_proven() {
    let m = "const a = 'x';
export namespace N { export const b: number = a; }
";
    let aug = "import './m';
declare module './m' { namespace N { const a: number; } }
";
    let x = "const c = 'x';
export namespace P { export const d: string = c; }
";
    let g = Graph::new(
        "ts_rev2_ns_augmented",
        &[("m.ts", m), ("aug.ts", aug), ("x.ts", x)],
    );
    g.not_resolved(("m.ts", "number = ^a;"));
    g.resolves(("x.ts", "string = ^c;"), ("x.ts", "const ^c"));
}

/// Finding 7: the body's function declarations, unlike its variables, are in scope in parameter initializers.
#[test]
fn parameter_initializers_see_the_body_functions() {
    let src = "const g = (): string => 'x';
const h = (): string => 'x';
const q = (): string => 'x';
export function f(a: () => number = () => g()) { function g(): number { return 1; } return a(); }
export class K { m(b = () => h()) { function h() { return 1; } return b; } }
export const k = (c = () => q()) => { function q() { return 1; } return c; };
";
    let g = Graph::new("ts_rev2_parameter_functions", &[("a.ts", src)]);
    g.resolves(("a.ts", "=> ^g()) {"), ("a.ts", "function ^g(): number"));
    g.resolves(("a.ts", "=> ^h()) {"), ("a.ts", "function ^h()"));
    g.resolves(("a.ts", "=> ^q()) =>"), ("a.ts", "function ^q()"));
}

/// Finding 12: only ASCII letters match in another case: the KELVIN SIGN is not `k`.
#[test]
fn specifiers_fold_ascii_case_only() {
    let g = Graph::new(
        "ts_rev2_kelvin",
        &[
            ("k.ts", "export const x = 1;\n"),
            (
                "main.ts",
                "import { x } from './\u{212A}';\nexport const y = x;\n",
            ),
        ],
    );
    g.not_resolved(("main.ts", "{ ^x }"));
    g.not_resolved(("main.ts", "y = ^x;"));
}

/// Finding 10: many bodies of one namespace are indexed once, not compared with each other.
#[test]
fn many_namespace_bodies_take_linear_time() {
    let mut src = String::from("export {};\n");
    for _ in 0..32_000 {
        src.push_str("namespace N { a }\n");
    }
    let started = std::time::Instant::now();
    let _g = Graph::new("ts_rev2_many_bodies", &[("a.ts", &src)]);
    let took = started.elapsed();
    assert!(took.as_secs() < 30, "{took:?}");
}

// Review 3 (PR #14): members through a declared type are candidates.

/// Finding 6: a module augmentation of a barrel also adds to the modules it re-exports.
#[test]
fn an_augmentation_through_a_barrel_is_not_proven() {
    let g = Graph::new(
        "ts_rev3_barrel_augmentation",
        &[
            (
                "m.ts",
                "const a = 'x';\nexport namespace N { export const b: number = a; }\n",
            ),
            ("barrel.ts", "export * from './m';\n"),
            (
                "aug.ts",
                "import './barrel';\ndeclare module './barrel' { namespace N { const a: number; } }\n",
            ),
        ],
    );
    g.not_resolved(("m.ts", "number = ^a;"));
}

/// Finding 14: an interface a module augmentation merges with is not followed; a declared-type receiver's members
/// are candidates whatever its type may be narrowed by.
#[test]
fn interfaces_merged_by_an_augmentation_are_not_proven() {
    let cls = "export class Base { m(): number { return 1; } }
export class Derived extends Base { override m(): 2 { return 2; } }
";
    let aug = "import './guards';
import { Base, Derived } from './cls';
declare module './guards' { interface Guard { (x: Base): x is Derived } }
";
    let main = "import { Base } from './cls';
import { Guard } from './guards';
export function u(isD: Guard, y: Base) { if (isD(y)) { const v: 2 = y.m(); return v; } return 2; }
";
    let main2 = "import { I } from './i';
export function w(o: I) { const v: 2 = o.m(1); return v; }
";
    let g = Graph::new(
        "ts_rev3_interface_augmentation",
        &[
            ("cls.ts", cls),
            ("guards.ts", "export interface Guard { name: string }\n"),
            ("aug.ts", aug),
            ("main.ts", main),
            ("i.ts", "export interface I { m(x: string): number; }\n"),
            (
                "aug2.ts",
                "import './i';\ndeclare module './i' { interface I { m(x: number): 2; } }\n",
            ),
            ("main2.ts", main2),
        ],
    );
    g.is(
        ("main.ts", "y.^m()"),
        "candidate",
        Some("ambiguous_name"),
        &[("cls.ts", "Base { ^m()"), ("cls.ts", "override ^m()")],
    );
    g.not_resolved(("main2.ts", "o.^m(1)"));
}

/// The premise of the rule (tsc 7.0.2): narrowing to a type structurally assignable to the declared one replaces
/// the declared member, so a member through a declared type is a candidate: the declared member and its
/// redeclarations in the types of the graph that extend it. Also findings 15 and 16's forms.
#[test]
fn members_through_a_declared_type_are_candidates() {
    let src = "export {};
class B { m(): number { return 1; } k = 1; }
class D extends B { override m(): 2 { return 2; } }
class U2 { m(): 2 { return 2; } k = 1; }
interface K { m(): 2; k: number }
interface I { m(): number; }
interface I2 { m(): 2; }
declare function isU2(x: unknown): x is U2;
declare function isK(x: unknown): x is K;
declare function isI2(x: unknown): x is I2;
declare function isD(x: unknown): x is D;
declare function check(c: unknown): asserts c;
declare function assertD(x: unknown): asserts x is D;
function f1(y1: B) { if (y1 instanceof U2) y1.m(); }
function f2(y2: B) { if (isU2(y2)) y2.m(); }
function f3(y3: B) { if (isK(y3)) y3.m(); }
function f4(y4: I) { if (isI2(y4)) y4.m(); }
function f5(y5: B) { check(isD(y5)); y5.m(); }
function f6(y6: B): 2 { return (assertD(y6), y6.m()); }
function f7(o: { y: B }) { if (isD(o['y'])) o.y.m(); }
";
    let g = Graph::new("ts_rev3_declared_types", &[("a.ts", src)]);
    let b = [("a.ts", "class B { ^m()"), ("a.ts", "override ^m()")];
    for site in [
        "y1.^m()", "y2.^m()", "y3.^m()", "y5.^m()", "y6.^m()", "o.y.^m()",
    ] {
        g.is(("a.ts", site), "candidate", Some("ambiguous_name"), &b);
    }
    g.is(
        ("a.ts", "y4.^m()"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "interface I { ^m()")],
    );
}

/// `this` is narrowed only to the classes that extend its class (tsc keeps the class's own member for a structural
/// narrowing): a member they redeclare is a candidate.
#[test]
fn this_members_redeclared_by_subclasses_are_candidates() {
    let src = "export {};
class P { m() {} r() { this.m(); } }
class Q extends P { override m() {} s() { this.m(); } }
class Lone { n() {} r() { this.n(); } }
";
    let g = Graph::new("ts_rev3_this", &[("a.ts", src)]);
    g.is(
        ("a.ts", "r() { this.^m()"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "class P { ^m()"), ("a.ts", "override ^m()")],
    );
    g.resolves(("a.ts", "s() { this.^m()"), ("a.ts", "override ^m()"));
    g.resolves(("a.ts", "this.^n()"), ("a.ts", "class Lone { ^n()"));
}

/// Finding 17: below ES2020 (ES2017 for object rest), `?.`, `??` or object rest in the parameters keep the body's
/// declarations in scope in their initializers, and provemap does not read `target`.
#[test]
fn initializers_beside_down_levelled_parameters_are_not_proven() {
    let g = Graph::new(
        "ts_rev3_scope_change",
        &[
            (
                "tsconfig.json",
                "{\"compilerOptions\":{\"target\":\"es2019\"}}\n",
            ),
            (
                "g.ts",
                "const g = (): string => 'x';\nexport function f(o?: { p: number }, a = o?.p, b: () => number = () => g()) { const g = (): number => 1; return b() + (a ?? 0); }\n",
            ),
        ],
    );
    g.not_resolved(("g.ts", "=> ^g()) {"));
}

// Review 4 (PR #14).

/// Finding 20: tsc narrows a reference to an import binding (an alias) like one to a variable, but not one to a
/// class, namespace or enum declared in the file: a member through an import binding the file uses other than as the
/// head of a member access is not proven.
#[test]
fn members_through_narrowed_import_bindings_are_not_proven() {
    let main = "import * as ns from './m';
import * as nt from './m';
import * as nu from './e';
import { A } from './a';
import { N } from './e';
import Q = N;
interface F { f(): 2; k: 1 }
interface S { new(): A; prototype: A; s(): 2 }
interface G { g(): 2; c: 1 }
declare function isF(x: unknown): x is F;
declare function assertF(x: unknown): asserts x is { f(): 2 };
declare function isS(x: unknown): x is S;
declare function isG(x: unknown): x is G;
export function u1() { if (isF(ns)) { return ns.f(); } return 0; }
export function u2() { assertF(ns); return ns.f(); }
export function u3() { if (isS(A)) { return A.s(); } return 0; }
export function u4() { if (isG(N)) { return N.g(); } return 0; }
export function u5() { if (isG(Q)) { return Q.g(); } return 0; }
export function u6() { if (isG(nu.N)) { return nu.N.g(); } return 0; }
export function u7() { return nt.f(); }
";
    let local = "export {};
class LA { static s(): number { return 1; } }
namespace LN { export function g(): number { return 1; } export const c = 1; }
enum LE { g = 1, c = 2 }
import LQ = LN;
interface S2 { new(): LA; prototype: LA; s(): 2 }
interface G2 { g(): 2; c: 1 }
interface E2 { g: 5; c: 2 }
declare function isS2(x: unknown): x is S2;
declare function isG2(x: unknown): x is G2;
declare function isE2(x: unknown): x is E2;
export function v1() { if (isS2(LA)) { return LA.s(); } return 0; }
export function v2() { if (isG2(LN)) { return LN.g(); } return 0; }
export function v3() { if (isE2(LE)) { return LE.g; } return 0; }
export function v4() { if (isG2(LQ)) { return LQ.g(); } return 0; }
";
    let g = Graph::new(
        "ts_rev4_import_narrowing",
        &[
            (
                "m.ts",
                "export function f(): number { return 1; }\nexport const k = 1;\n",
            ),
            (
                "e.ts",
                "export namespace N { export function g(): number { return 1; } export const c = 1; }\n",
            ),
            (
                "a.ts",
                "export class A { static s(): number { return 1; } }\n",
            ),
            ("main.ts", main),
            ("local.ts", local),
        ],
    );
    for site in [
        "ns.^f(); } return",
        "ns.^f(); }\n",
        "A.^s()",
        "(N)) { return N.^g()",
        "Q.^g()",
    ] {
        g.not_resolved(("main.ts", site));
    }
    g.resolves(("main.ts", "nt.^f()"), ("m.ts", "function ^f()"));
    // tsc does not narrow a member chain such as `nu.N`
    g.resolves(("main.ts", "nu.N.^g()"), ("e.ts", "function ^g()"));
    g.resolves(("local.ts", "LA.^s()"), ("local.ts", "static ^s()"));
    g.resolves(("local.ts", "LN.^g()"), ("local.ts", "function ^g()"));
    g.resolves(("local.ts", "LE.^g;"), ("local.ts", "{ ^g = 1"));
    g.not_resolved(("local.ts", "LQ.^g()"));
}

/// Finding 20, continued: a `this is` or `asserts this` method called on an import binding narrows it (a static
/// method narrows an imported class, a module's function narrows a namespace import); a member chain such as
/// `ns.N` is not narrowed (tsc 7.0.2).
#[test]
fn import_bindings_called_with_this_guards_are_not_proven() {
    let a = "export interface T { new(): A; prototype: A; isT(): this is T; s(): 2 }
export class A {
  static isT(): this is T { return true; }
  static plain(): boolean { return true; }
  static s(): number { return 1; }
}
";
    let m2 = "export interface F { isF(this: unknown): this is F; f2(): 2 }
export function isF(this: unknown): this is F { return true; }
export function f2(): number { return 1; }
export function plain(): boolean { return true; }
export const arrow = () => true;
export const made = Boolean;
";
    let e = "export namespace M {
  export interface H { isH(this: unknown): this is H; h(): 2 }
  export function isH(this: unknown): this is H { return true; }
  export function h(): number { return 1; }
}
export namespace N { export function g(): number { return 1; } export const c = 1; }
";
    let main = "import { A } from './a';
import { A as A2 } from './a';
import * as ns2 from './m2';
import * as np from './m2';
import * as nq from './m2';
import * as nr from './m2';
import * as nm from './m2';
import { M } from './e';
import * as nu from './e';
interface G { g(): 2; c: 1 }
declare function isG(x: unknown): x is G;
export function d1() { if (A.isT()) { return A.s(); } return 0; }
export function d2() { if (ns2.isF()) { return ns2.f2(); } return 0; }
export function d3() { if (M.isH()) { return M.h(); } return 0; }
export function d4() { if (A2.plain()) { return A2.s(); } return 0; }
export function d5() { if (np.plain() && np.arrow()) { return np.f2(); } return 0; }
export function d6() { if (nq.missing()) { return nq.f2(); } return 0; }
export function d7() { if (nr.made()) { return nr.f2(); } return 0; }
export function d8() { if (isG(nu.N)) { return nu.N.g(); } return 0; }
export function d9() { if (nu.M.isH()) { return nu.M.h(); } return nm.f2(); }
";
    let g = Graph::new(
        "ts_rev4_this_guard_calls",
        &[("a.ts", a), ("m2.ts", m2), ("e.ts", e), ("main.ts", main)],
    );
    g.not_resolved(("main.ts", "{ return A.^s()"));
    g.not_resolved(("main.ts", "ns2.^f2()"));
    g.not_resolved(("main.ts", "{ return M.^h()"));
    g.resolves(("main.ts", "A2.^s()"), ("a.ts", "static ^s()"));
    g.resolves(("main.ts", "np.^f2()"), ("m2.ts", "function ^f2()"));
    g.not_resolved(("main.ts", "nq.^f2()"));
    g.not_resolved(("main.ts", "nr.^f2()"));
    g.resolves(("main.ts", "nu.N.^g()"), ("e.ts", "function ^g()"));
    g.resolves(("main.ts", "nu.M.^h()"), ("e.ts", "function ^h()"));
    g.resolves(("main.ts", "nm.^f2()"), ("m2.ts", "function ^f2()"));
}

/// Finding 21: a `this` parameter types `this` in its function, and a class's heritage clauses and decorators see
/// the enclosing `this`, not the class's.
#[test]
fn this_is_the_class_only_in_member_bodies() {
    let src = "declare function dec(x: unknown): any;
class Base0 { k(): 1 { return 1; } }
export class B { x(): 2 { return 2; } }
export class A {
  x(): number { return 1; }
  m(this: B) { return this.x(); }
  n(this: B) { return () => this.x(); }
}
export class Outer {
  Base = Base0;
  make() { return class Inner extends this.Base { Base = 0; }; }
}
export class Outer2 {
  tag(): string { return ''; }
  make() {
    class Inner2 { tag(): number { return 1; } @dec(this.tag()) m() {} }
    return Inner2;
  }
}
";
    let g = Graph::new("ts_rev4_this", &[("a.ts", src)]);
    for site in ["{ return this.^x(); }", "=> this.^x(); }"] {
        g.is(
            ("a.ts", site),
            "candidate",
            Some("ambiguous_name"),
            &[("a.ts", "class B { ^x()")],
        );
    }
    g.resolves(("a.ts", "extends this.^Base"), ("a.ts", "  ^Base = Base0"));
    g.resolves(("a.ts", "@dec(this.^tag())"), ("a.ts", "  ^tag(): string"));
}

/// Finding 22: the members of the classes that extend what is not followed are found by name, not walked per site.
#[test]
fn members_of_wild_subtypes_take_bounded_time() {
    let mut a = String::from("export {};\ndeclare function f(): new () => object;\n");
    for i in 0..4000 {
        a.push_str(&format!(
            "class C{i} extends f() {{ m{i}() {{ this.m{i}(); }} }}\n"
        ));
    }
    let mut b =
        String::from("export {};\ndeclare function f(): new () => object;\nclass A { m() {} }\n");
    for i in 0..4100 {
        b.push_str(&format!("class W{i} extends f() {{ w{i}() {{}} }}\n"));
    }
    b.push_str("function u(o: A) {\n");
    for _ in 0..10_000 {
        b.push_str("o.m();\n");
    }
    b.push_str("}\n");
    // every wild class declares the member: the name-only fallback, past the bound, is shared by the sites
    let mut c =
        String::from("export {};\ndeclare function f(): new () => object;\nclass A { m() {} }\n");
    for i in 0..4100 {
        c.push_str(&format!("class W{i} extends f() {{ m() {{}} }}\n"));
    }
    c.push_str("function u(o: A) {\n");
    for _ in 0..10_000 {
        c.push_str("o.m();\n");
    }
    c.push_str("}\n");
    for (name, src) in [
        ("ts_rev4_wild_this", a),
        ("ts_rev4_wild_sites", b),
        ("ts_rev4_wild_names", c),
    ] {
        let started = std::time::Instant::now();
        let _g = Graph::new(name, &[("a.ts", &src)]);
        let took = started.elapsed();
        assert!(took.as_secs() < 30, "{name}: {took:?}");
    }
}

// Review 5 (PR #14).

/// Finding 23: parameter decorators, like member decorators, and the decorators of a class expression in a heritage
/// clause see the enclosing `this` (tsc 7.0.2).
#[test]
fn parameter_decorators_see_the_enclosing_this() {
    let src = "declare function dec(...x: unknown[]): any;
export class Outer2 {
  tag(): string { return ''; }
  make() {
    class Inner2 {
      tag(): number { return 1; }
      m(@dec(this.tag()) p: number) {}
      constructor(@dec(this.tag()) q: number) {}
    }
    return Inner2;
  }
}
";
    let heritage = "declare function dec(...x: unknown[]): any;
export class Outer3 {
  tag(): string { return ''; }
  make() {
    return class Inner3 extends (@dec(this.tag()) class { tag(): number { return 1; } }) {};
  }
}
";
    let g = Graph::new("ts_rev5_parameter_decorators", &[("a.ts", src)]);
    g.resolves(
        ("a.ts", "@dec(this.^tag()) p"),
        (
            "a.ts",
            "  ^tag(): string { return ''; }\n  make() {\n    class",
        ),
    );
    g.resolves(
        ("a.ts", "@dec(this.^tag()) q"),
        (
            "a.ts",
            "  ^tag(): string { return ''; }\n  make() {\n    class",
        ),
    );
    // the class expression's members are Inner3's, which extends what is not followed: a candidate
    let g = Graph::new("ts_rev5_heritage_decorators", &[("h.ts", heritage)]);
    g.is(
        ("h.ts", "(@dec(this.^tag()) class"),
        "candidate",
        Some("ambiguous_name"),
        &[("h.ts", "  ^tag(): string"), ("h.ts", "class { ^tag()")],
    );
}

/// Finding 24: tsc does not count trailing parameters whose type may accept `void` (a type parameter or an alias may
/// be `void`), so the argument count does not single out an overload (tsc 7.0.2 picks the second in each).
#[test]
fn overloads_with_parameters_that_may_be_void_are_not_proven() {
    let src = "export {};
declare function h(a: string): 1;
declare function h(a: number, b: void): 2;
const r1 = h(1);
class F {
  m(a: string): 1;
  m(a: number, p: void | undefined): 2;
  m(a: any, p?: any): any { return 1; }
  n() { return this.m(1); }
}
class E<T> {
  e(a: string): 1;
  e(a: number, p: T): 2;
  e(a: any, p?: any): any { return 1; }
}
class G extends E<void> { n() { return this.e(1); } }
type V = void;
declare function k(a: string): 1;
declare function k(a: number, b: V): 2;
const r2 = k(1);
declare function y(a: string): 1;
declare function y(a: string, b: string, c: number[]): 2;
const r3 = y('a');
";
    let g = Graph::new("ts_rev5_void_parameters", &[("a.ts", src)]);
    g.not_resolved(("a.ts", "r1 = ^h(1)"));
    g.not_resolved(("a.ts", "this.^m(1)"));
    g.not_resolved(("a.ts", "this.^e(1)"));
    g.not_resolved(("a.ts", "r2 = ^k(1)"));
    g.resolves(
        ("a.ts", "r3 = ^y('a')"),
        ("a.ts", "function ^y(a: string): 1"),
    );
}

/// Finding 25: a `tsconfig` may extend a `.json` file of any name; an entry not indexed (perhaps ignored, not missing)
/// leaves bare specifiers not proven.
#[test]
fn tsconfig_extends_any_json_file() {
    let main = "import { f } from '@x';\nf();\n";
    let g = Graph::new(
        "ts_rev5_extends_outside",
        &[
            ("tsconfig.json", r#"{"extends": "./base.json"}"#),
            (
                "base.json",
                r#"{"compilerOptions": {"paths": {"@x": ["../outside/x.ts"]}}}"#,
            ),
            ("main.ts", main),
        ],
    );
    g.is(
        ("main.ts", "^f();"),
        "unresolved",
        Some("outside_root"),
        &[],
    );
    let g = Graph::new(
        "ts_rev5_extends_inside",
        &[
            ("tsconfig.json", r#"{"extends": "./base.json"}"#),
            (
                "base.json",
                r#"{"compilerOptions": {"paths": {"@x": ["./a.ts"]}}}"#,
            ),
            ("a.ts", "export function f() {}\n"),
            ("main.ts", main),
        ],
    );
    g.resolves(("main.ts", "^f();"), ("a.ts", "function ^f"));
    let g = Graph::new(
        "ts_rev5_extends_missing",
        &[
            ("tsconfig.json", r#"{"extends": "./missing.json"}"#),
            ("main.ts", main),
        ],
    );
    g.is(("main.ts", "^f();"), "unresolved", Some("parse_error"), &[]);
}

// Incremental updates equal full builds (invalidation, architecture §3).

fn check(base: &Path, root: &Path, data: &Path, step: &str) {
    assert_eq!(dump(data), ts_full_dump(root, &base.join(step)), "{step}");
}

/// An indexed tree whose every update is checked against a full build.
struct Updated {
    base: PathBuf,
    root: PathBuf,
    data: PathBuf,
    ix: Indexer<TypeScript>,
}

impl Updated {
    fn new(name: &str, files: &[(&str, &str)]) -> Updated {
        let base = tmp(name);
        let (root, data) = (base.join("root"), base.join("data"));
        for (p, text) in files {
            put(&root, p, text);
        }
        let mut ix = ts_indexer(&root, &data);
        ix.sweep().unwrap();
        Updated {
            base,
            root,
            data,
            ix,
        }
    }

    /// Writes (`Some`) or deletes (`None`) files, updates them by path, asserts that the graph equals a full build, and
    /// returns the number of sites re-resolved.
    fn step(&mut self, what: &str, edits: &[(&str, Option<&str>)]) -> usize {
        for (path, text) in edits {
            match text {
                Some(text) => put(&self.root, path, text),
                None => std::fs::remove_file(self.root.join(path)).unwrap(),
            }
        }
        let paths: Vec<String> = edits.iter().map(|e| e.0.to_string()).collect();
        let report = self.ix.update(&paths).unwrap();
        check(&self.base, &self.root, &self.data, what);
        report.resolved
    }

    fn sites(&self, path: &str) -> usize {
        self.count("SELECT count(*) FROM sites WHERE path = ?1", path)
    }

    /// The sites of some files, and those elsewhere that target `target`: what rules 1, 3 and 6 load.
    fn loaded(&self, files: &[&str], target: &str) -> usize {
        let files = files.join("','");
        self.count(
            &format!(
                "SELECT count(*) FROM sites s WHERE s.path IN ('{files}') OR EXISTS (SELECT 1 FROM edge_targets t WHERE
                 t.site_path = s.path AND t.site_start = s.start AND t.site_end = s.end AND t.site_kind = s.kind
                 AND t.path = ?1)"
            ),
            target,
        )
    }

    fn count(&self, sql: &str, path: &str) -> usize {
        Reader::open(&self.data)
            .unwrap()
            .read(|conn| Ok(conn.query_row(sql, [path], |r| r.get::<_, i64>(0))?))
            .unwrap()
            .value as usize
    }
}

#[test]
fn an_edit_that_only_moves_definitions_re_resolves_only_its_own_file() {
    let a = "import { Base } from './lib';\nexport class K extends Base {\n  m() { this.hi(); }\n}\n\
             const v: Base = new Base();\nexport { v };\nexport namespace N { export class B {} export import A = N.B; }\n";
    let mut u = Updated::new(
        "ts_moved_offsets",
        &[
            ("lib.ts", "export class Base { hi() {} }\n"),
            ("a.ts", a),
            (
                "other.ts",
                "export function f() { g(); }\nfunction g() {}\n",
            ),
        ],
    );
    let moved = format!("// a comment above every definition\n{a}");
    let resolved = u.step("moved", &[("a.ts", Some(&moved))]);
    assert_eq!(resolved, u.sites("a.ts"));
}

#[test]
fn an_input_edit_that_resolution_does_not_read_re_resolves_nothing_else() {
    let package = |description: &str| {
        format!(r#"{{"name": "app", "type": "module", "description": "{description}"}}"#)
    };
    let tsconfig = |comment: &str| format!("{comment}{{\"extends\": \"./base.json\"}}");
    let base = |to: &str, comment: &str| {
        format!("{comment}{{\"compilerOptions\": {{\"paths\": {{\"@x\": [\"./{to}\"]}}}}}}")
    };
    let mut u = Updated::new(
        "ts_unread_inputs",
        &[
            ("package.json", &package("one")),
            ("tsconfig.json", &tsconfig("// a\n")),
            ("base.json", &base("a.ts", "// a\n")),
            ("data.json", "{\"n\": 1}"),
            ("a.ts", "export function f() {}\n"),
            ("b.ts", "export function f() {}\n"),
            ("c.ts", "import { f } from '@x';\nf();\n"),
        ],
    );
    // nothing that resolution reads changes
    for (what, path, text) in [
        ("description", "package.json", package("two")),
        ("tsconfig-comment", "tsconfig.json", tsconfig("// why\n")),
        ("base-comment", "base.json", base("a.ts", "// why not\n")),
        ("data-file", "data.json", "{\"n\": 2}".into()),
    ] {
        assert_eq!(u.step(what, &[(path, Some(&text))]), 0, "{what}");
    }
    let c = u.sites("c.ts");
    // what it reads, the size class of a file a config may extend, and whether an input exists or can be read
    for (what, path, text) in [
        ("paths", "base.json", Some(base("b.ts", ""))),
        (
            "past-64k",
            "base.json",
            Some(base("b.ts", &format!("//{}\n", "x".repeat(70_000)))),
        ),
        ("under-64k", "base.json", Some(base("b.ts", ""))),
        ("type", "package.json", Some(r#"{"name": "app"}"#.into())),
        ("removed", "tsconfig.json", None),
        ("added", "tsconfig.json", Some(tsconfig(""))),
    ] {
        assert!(u.step(what, &[(path, text.as_deref())]) >= c, "{what}");
    }
    // neither UTF-8 nor marked as UTF-16: not read
    put(&u.root, "package.json", b"{\"name\": \"\xe9\"}");
    let report = u.ix.update(&["package.json".to_string()]).unwrap();
    assert!(report.resolved >= c, "unreadable");
    check(&u.base, &u.root, &u.data, "unreadable");
}

#[test]
fn a_name_rebound_by_an_inner_declaration_equals_a_full_build() {
    // the text of `extends Base` stays; what it names changes with a declaration added or removed beside it
    let a = |inner: &str| {
        format!(
            "import {{ Base }} from './lib';\nexport namespace N {{\n{inner}  export class K extends Base {{}}\n  \
             export const k: K = null!;\n}}\n"
        )
    };
    let inner = "  const Base = null! as any;\n";
    let mut u = Updated::new(
        "ts_rebound",
        &[
            ("lib.ts", "export class Base { hi() {} }\n"),
            ("a.ts", &a("")),
            ("user.ts", "import { N } from './a';\nN.k.hi();\n"),
        ],
    );
    u.step("inner-added", &[("a.ts", Some(&a(inner)))]);
    u.step("inner-removed", &[("a.ts", Some(&a("")))]);
}

/// The dispatch of the tests that index JavaScript files: since the transition TypeScript no longer owns `.js .jsx .mjs .cjs`, the
/// `javascript` partition does, and it stores the ambient modules and references the TypeScript resolver reads.
fn ts_js_dispatch() -> Dispatch {
    Dispatch::new(vec![
        Box::new(TypeScript::default()),
        Box::new(javascript::extractor()),
    ])
}

fn check_js(base: &Path, root: &Path, data: &Path, step: &str) {
    let mut full = indexer_with(root, &base.join(step), ts_js_dispatch());
    full.sweep().unwrap();
    drop(full);
    assert_eq!(dump(data), dump(&base.join(step)), "{step}");
}

fn target_of(data: &Path, path: &str, start: usize) -> Vec<(String, String)> {
    let sql =
        "SELECT e.status, t.path FROM edges e LEFT JOIN edge_targets t ON t.site_path = e.site_path
         AND t.site_start = e.site_start AND t.site_end = e.site_end AND t.site_kind = e.site_kind
         WHERE e.site_path = ?1 AND e.site_start = ?2";
    Reader::open(data)
        .unwrap()
        .read(|conn| {
            completion(conn)?.require_ready()?;
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(rusqlite::params![path, start as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap()
        .value
}

#[test]
fn an_import_switched_between_modules_equals_a_full_build() {
    let base = tmp("ts_update_import");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "b.ts", "export function f() {}\n");
    put(&root, "c.ts", "import { f } from './a';\nf();\n");
    let site = "import { f } from './a';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "a.ts".into())]
    );
    check(&base, &root, &data, "full0");

    put(&root, "c.ts", "import { f } from './b';\nf();\n");
    ix.update(&["c.ts".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "b.ts".into())]
    );
    check(&base, &root, &data, "full1");

    // the imported module disappears
    std::fs::remove_file(root.join("b.ts")).unwrap();
    ix.update(&["b.ts".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("unresolved".into(), String::new())]
    );
    check(&base, &root, &data, "full2");
}

#[test]
fn a_barrel_switched_between_modules_equals_a_full_build() {
    let base = tmp("ts_update_barrel");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "lib/a.ts", "export function f() {}\n");
    put(&root, "lib/b.ts", "export function f() {}\n");
    put(&root, "lib/index.ts", "export * from './a';\n");
    put(&root, "c.ts", "import { f } from './lib';\nf();\n");
    let site = "import { f } from './lib';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "lib/a.ts".into())]
    );
    check(&base, &root, &data, "full0");

    // only the barrel changes; the importing file does not
    put(&root, "lib/index.ts", "export * from './b';\n");
    ix.update(&["lib/index.ts".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "lib/b.ts".into())]
    );
    check(&base, &root, &data, "full1");

    // a declaration added to the barrel itself takes precedence over `export *`
    put(
        &root,
        "lib/index.ts",
        "export * from './b';\nexport function f() {}\n",
    );
    ix.update(&["lib/index.ts".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "lib/index.ts".into())]
    );
    check(&base, &root, &data, "full2");
}

#[test]
fn a_tsconfig_change_equals_a_full_build() {
    let base = tmp("ts_update_tsconfig");
    let (root, data) = (base.join("root"), base.join("data"));
    let config = |to: &str| format!(r#"{{"compilerOptions": {{"paths": {{"@x": ["./{to}"]}}}}}}"#);
    put(&root, "tsconfig.json", config("a.ts"));
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "b.ts", "export function f() {}\n");
    put(&root, "c.ts", "import { f } from '@x';\nf();\n");
    let site = "import { f } from '@x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "a.ts".into())]
    );
    check(&base, &root, &data, "full0");

    put(&root, "tsconfig.json", config("b.ts"));
    ix.update(&["tsconfig.json".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("resolved".into(), "b.ts".into())]
    );
    check(&base, &root, &data, "full1");

    // a path that leaves the root
    put(&root, "tsconfig.json", config("../outside.ts"));
    ix.update(&["tsconfig.json".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("unresolved".into(), String::new())]
    );
    check(&base, &root, &data, "full2");

    // the tsconfig removed: `@x` names a package
    std::fs::remove_file(root.join("tsconfig.json")).unwrap();
    ix.update(&["tsconfig.json".to_string()]).unwrap();
    assert_eq!(
        target_of(&data, "c.ts", site),
        vec![("unresolved".into(), String::new())]
    );
    check(&base, &root, &data, "full3");
}

/// Finding 9: the work bound does not depend on what other sites left in the cache: a site whose lookup the bound
/// cuts is `ambiguous_name` whichever sites were resolved before it.
#[test]
fn a_lookup_cut_by_the_work_bound_equals_a_full_build() {
    let base = tmp("ts_update_work_bound");
    let (root, data) = (base.join("root"), base.join("data"));
    let mut barrel = String::new();
    for i in 0..4200 {
        barrel.push_str(&format!("export * from './m/l{i}';\n"));
        let text = if i == 4199 {
            "export function f() {}\n".to_string()
        } else {
            format!("export const v{i} = {i};\n")
        };
        put(&root, &format!("m/l{i}.ts"), text);
    }
    put(&root, "barrel.ts", barrel);
    put(&root, "a.ts", "import { f } from './barrel';\nf();\n");
    put(&root, "b.ts", "import { f } from './barrel';\nf();\n");
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    check(&base, &root, &data, "full0");
    let g = Graph {
        root: root.clone(),
        data: data.clone(),
    };
    for p in ["a.ts", "b.ts"] {
        g.is((p, "^f();"), "unresolved", Some("ambiguous_name"), &[]);
    }
    // b alone is resolved again, with nothing in the cache
    put(
        &root,
        "b.ts",
        "import { f } from './barrel';\nf();\n// edited\n",
    );
    ix.update(&["b.ts".to_string()]).unwrap();
    check(&base, &root, &data, "full1");
}

/// The config that governs a file's bare specifiers, as tsc 7.0.2's language service answers: the nearest config governs only the files its `files`, `include` and `exclude` hold (a
/// `jsconfig.json` too, a `tsconfig.json` beside it first), a project reference that includes the file governs it,
/// and any other `.json` object can be extended. What tsc reads that provemap cannot (a package's config, a config
/// with a syntax error or a cycle, an `extends` entry not indexed, which tsc skips when it is missing but reads when
/// the walk only ignores it, a file the nearest config may hold only through an import) is not proven.
#[test]
fn the_governing_config_is_the_one_tsc_picks() {
    let g = Graph::new(
        "ts_governing",
        &[
            (
                "c26a/tsconfig.json",
                r##"{"extends": "@tsconfig/none/tsconfig.json", "compilerOptions": {"paths": {"selfpkg": ["./a.ts"], "#x": ["./a.ts"]}}}"##,
            ),
            (
                "c26a/package.json",
                r##"{"name": "selfpkg", "exports": {".": "./b.ts"}, "imports": {"#x": "./b.ts"}}"##,
            ),
            (
                "c26a/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c26a/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "c26a/main.ts",
                r#"import { f } from 'selfpkg';
import { f as g } from '#x';
export const r = f();
export const q = g();
"#,
            ),
            (
                "c26b/tsconfig.json",
                r#"{"extends": ["./missing.json", "./base.json"], "compilerOptions": {}}"#,
            ),
            (
                "c26b/base.json",
                r#"{"compilerOptions": {"paths": {"y": ["./a.ts"]}}}"#,
            ),
            (
                "c26b/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c26b/main.ts",
                r#"import { f } from 'y';
export const r = f();
"#,
            ),
            (
                "c26c1/tsconfig.json",
                r#"{"extends": "./b.json", "compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c26c1/b.json",
                r#"{"extends": "./tsconfig.json", "compilerOptions": {"strict": true}}"#,
            ),
            (
                "c26c1/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c26c1/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c26d/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}} "include": ["*.ts"]}"#,
            ),
            (
                "c26d/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c26d/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c26e/tsconfig.json",
                r#"{"extends": "./missing.json", "compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c26e/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c26e/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27a/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c27a/src/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["../b.ts"]}}, "files": ["other.ts"]}"#,
            ),
            (
                "c27a/src/other.ts",
                r#"export {};
"#,
            ),
            (
                "c27a/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27a/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "c27a/src/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27b/src/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["../a.ts"]}}, "files": ["other.ts"]}"#,
            ),
            (
                "c27b/src/other.ts",
                r#"export {};
"#,
            ),
            (
                "c27b/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27b/src/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27c/tsconfig.json",
                r#"{"files": [], "references": [{"path": "./lib/tsconfig.app.json"}]}"#,
            ),
            (
                "c27c/lib/tsconfig.app.json",
                r#"{"compilerOptions": {"composite": true, "paths": {"x": ["./a.ts"]}}, "include": ["*.ts"]}"#,
            ),
            (
                "c27c/lib/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27c/lib/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27d/jsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c27d/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27d/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27e/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c27e/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27e/.hidden/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27f/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "include": ["src/*.ts"]}"#,
            ),
            (
                "c27f/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27f/src/entry.ts",
                r#"import '../gen/main';
"#,
            ),
            (
                "c27f/gen/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27g/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "exclude": ["gen"]}"#,
            ),
            (
                "c27g/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27g/gen/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c29/tsconfig.json",
                r#"{"extends": "./base.json", "compilerOptions": {"paths": {"@x": ["./a.ts"]}}}"#,
            ),
            ("c29/base.json", r#"{"include": ["*.ts"]}"#),
            (
                "c29/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c29/main.ts",
                r#"import { f } from '@x';
export const r = f();
"#,
            ),
            (
                "c27h/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c27h/jsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./b.ts"]}}}"#,
            ),
            (
                "c27h/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27h/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "c27h/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27i/tsconfig.json",
                r#"{"files": [], "references": [{"path": "./lib"}]}"#,
            ),
            (
                "c27i/lib/tsconfig.json",
                r#"{"compilerOptions": {"composite": true, "paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "c27i/lib/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27i/lib/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27j/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "references": [{"path": "./lib/tsconfig.app.json"}]}"#,
            ),
            (
                "c27j/lib/tsconfig.app.json",
                r#"{"compilerOptions": {"composite": true, "paths": {"x": ["../b.ts"]}}, "include": ["*.ts"]}"#,
            ),
            (
                "c27j/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27j/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "c27j/lib/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "c27k/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"], "y": ["./a.ts"]}}, "include": ["src/*.tsx"]}"#,
            ),
            (
                "c27k/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "c27k/src/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
        ],
    );
    let a = |dir: &str| (format!("{dir}/a.ts"), "function ^f");
    for (main, want) in [
        ("c27c/lib/main.ts", "c27c/lib"),
        ("c27d/main.ts", "c27d"),
        ("c27h/main.ts", "c27h"),
        ("c27i/lib/main.ts", "c27i/lib"),
        ("c29/main.ts", "c29"),
    ] {
        let (p, n) = a(want);
        g.resolves((main, "r = ^f()"), (&p, n));
    }
    // a project reference that includes the file holds it, though the nearest config includes it too
    g.resolves(
        ("c27j/lib/main.ts", "r = ^f()"),
        ("c27j/b.ts", "function ^f"),
    );
    for (main, needle, why) in [
        ("c26a/main.ts", "r = ^f()", "outside_root"),
        ("c26a/main.ts", "q = ^g()", "outside_root"),
        ("c26b/main.ts", "r = ^f()", "parse_error"),
        ("c26c1/main.ts", "r = ^f()", "parse_error"),
        ("c26d/main.ts", "r = ^f()", "parse_error"),
        ("c26e/main.ts", "r = ^f()", "parse_error"),
        ("c27a/src/main.ts", "r = ^f()", "cfg_unknown"),
        ("c27b/src/main.ts", "r = ^f()", "cfg_unknown"),
        ("c27e/.hidden/main.ts", "r = ^f()", "cfg_unknown"),
        ("c27f/gen/main.ts", "r = ^f()", "cfg_unknown"),
        ("c27g/gen/main.ts", "r = ^f()", "cfg_unknown"),
        ("c27k/src/main.ts", "r = ^f()", "cfg_unknown"),
    ] {
        g.is((main, needle), "unresolved", Some(why), &[]);
    }
}

/// A decorator and a JSX tag name call what they name: with several overloads tsc picks one by arguments provemap
/// does not weigh (tsc 7.0.2 picks the second here each time), so the overloads are candidates.
#[test]
fn decorators_and_jsx_tags_choose_among_overloads() {
    let g = Graph::new(
        "ts_call_like",
        &[
            (
                "c28a/main.ts",
                r#"export {};
declare function d(a: string): 1;
declare function d(t: any, k: string, desc: PropertyDescriptor): any;
declare function e(a: string): (t: any) => void;
declare function e(t: Function): void;
@e class K { @d m() {} }
"#,
            ),
            (
                "c28b/main.ts",
                r#"export {};
declare function d(a: string): 1;
declare function d(v: (this: K) => void, ctx: ClassMethodDecoratorContext): void;
class K { @d m() {} }
"#,
            ),
            (
                "c28c/main.tsx",
                r#"export {};
declare global { namespace JSX { interface Element {} interface IntrinsicElements {} } }
declare function Comp(p: { a: string }): JSX.Element;
declare function Comp(p: { b: number }): JSX.Element;
const x = <Comp b={1} />;
const y = <Comp b={1}></Comp>;
"#,
            ),
        ],
    );
    let cand = |p: &str, site: &str, a: &str, b: &str| {
        g.is(
            (p, site),
            "candidate",
            Some("ambiguous_name"),
            &[(p, a), (p, b)],
        );
    };
    cand(
        "c28a/main.ts",
        "@^e class",
        "function ^e(a",
        "function ^e(t",
    );
    cand("c28a/main.ts", "@^d m", "function ^d(a", "function ^d(t");
    cand("c28b/main.ts", "@^d m", "function ^d(a", "function ^d(v");
    cand(
        "c28c/main.tsx",
        "x = <^Comp",
        "function ^Comp(p: { a",
        "function ^Comp(p: { b",
    );
    cand(
        "c28c/main.tsx",
        "y = <^Comp",
        "function ^Comp(p: { a",
        "function ^Comp(p: { b",
    );
    cand(
        "c28c/main.tsx",
        "</^Comp>",
        "function ^Comp(p: { a",
        "function ^Comp(p: { b",
    );
}

/// Review 7, checked against tsc 7.0.2's answers: a config the walk ignores may still govern (30), names tsc folds
/// its own way are not compared (32), and the governing config's module options choose conditions and whether an
/// ESM import's extension is required (33); what provemap does not model is not proven.
#[test]
fn module_options_and_ignored_configs_follow_tsc() {
    let g = Graph::new(
        "ts_review7",
        &[
            (
                "r30a/.gitignore",
                r#"src/tsconfig.json
"#,
            ),
            (
                "r30a/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "r30a/src/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["../b.ts"]}}}"#,
            ),
            (
                "r30a/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r30a/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r30a/src/main.ts",
                r#"import { f } from 'x';
import { f as g } from '../b';
export const r = f(), q = g();
"#,
            ),
            (
                "r30b/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "references": [{"path": "./target"}]}"#,
            ),
            // the evidence that makes target/ a directory the walk skips
            ("r30b/Cargo.toml", ""),
            (
                "r30b/target/tsconfig.json",
                r#"{"compilerOptions": {"composite": true, "paths": {"x": ["../b.ts"]}}, "include": ["../src"]}"#,
            ),
            (
                "r30b/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r30b/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r30b/src/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "r30c/.gitignore",
                r#"gen/
"#,
            ),
            (
                "r30c/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "references": [{"path": "./gen"}]}"#,
            ),
            (
                "r30c/gen/tsconfig.json",
                r#"{"compilerOptions": {"composite": true, "paths": {"x": ["../b.ts"]}}, "include": ["../src"]}"#,
            ),
            (
                "r30c/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r30c/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r30c/src/main.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "r32a/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "exclude": ["src/ς.ts"]}"#,
            ),
            (
                "r32a/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r32a/src/Σ.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "r32b/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "exclude": ["src/σ.ts"]}"#,
            ),
            (
                "r32b/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r32b/src/ς.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "r32c/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "include": ["src/İ.ts"]}"#,
            ),
            (
                "r32c/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r32c/src/i̇.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "r32d/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "files": ["src/İ.ts"]}"#,
            ),
            (
                "r32d/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r32d/src/i̇.ts",
                r#"import { f } from 'x';
export const r = f();
"#,
            ),
            (
                "r33a/tsconfig.json",
                r#"{"compilerOptions": {"moduleSuffixes": [".ios", ""]}}"#,
            ),
            (
                "r33a/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r33a/a.ios.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r33a/main.ts",
                r#"import { f } from './a';
export const r = f();
"#,
            ),
            (
                "r33b/tsconfig.json",
                r#"{"compilerOptions": {"customConditions": ["dev"]}}"#,
            ),
            (
                "r33b/package.json",
                r#"{"name": "selfpkg", "exports": {".": {"dev": "./b.ts", "default": "./a.ts"}}}"#,
            ),
            (
                "r33b/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r33b/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r33b/main.ts",
                r#"import { f } from 'selfpkg';
export const r = f();
"#,
            ),
            ("r33c/tsconfig.json", r#"{}"#),
            (
                "r33c/package.json",
                r#"{"name": "selfpkg", "exports": {".": {"require": "./b.ts", "import": "./a.ts"}}}"#,
            ),
            (
                "r33c/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r33c/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r33c/main.ts",
                r#"import x = require('selfpkg');
export const r = x.f();
"#,
            ),
            (
                "r33c/main.cts",
                r#"import { f } from 'selfpkg';
export const r = f();
"#,
            ),
            (
                "r33d/tsconfig.json",
                r#"{"compilerOptions": {"module": "nodenext"}}"#,
            ),
            ("r33d/package.json", r#"{"name": "esm", "type": "module"}"#),
            (
                "r33d/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r33d/lib/index.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r33d/main.ts",
                r#"import { f } from './a';
import { f as g } from './lib';
import { f as h } from './a.js';
export const r = f(), q = g(), s = h();
"#,
            ),
            (
                "r33e/tsconfig.json",
                r#"{"compilerOptions": {"resolvePackageJsonImports": false}}"#,
            ),
            (
                "r33e/package.json",
                r##"{"name": "p", "imports": {"#x": "./a.ts"}}"##,
            ),
            (
                "r33e/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r33e/main.ts",
                r#"import { f } from '#x';
export const r = f();
"#,
            ),
            (
                "r33f/tsconfig.json",
                r#"{"compilerOptions": {"module": "commonjs"}}"#,
            ),
            (
                "r33f/package.json",
                r#"{"name": "selfpkg", "exports": {".": {"require": "./b.ts", "import": "./a.ts"}}}"#,
            ),
            (
                "r33f/a.ts",
                r#"export function f(): 1 { return 1; }
"#,
            ),
            (
                "r33f/b.ts",
                r#"export function f(): 2 { return 2; }
"#,
            ),
            (
                "r33f/main.ts",
                r#"import { f } from 'selfpkg';
export const r = f();
"#,
            ),
        ],
    );
    let b = |dir: &str| (format!("{dir}/b.ts"), "function ^f");
    for (main, needle, dir) in [
        ("r33b/main.ts", "r = ^f()", "r33b"),
        ("r33c/main.ts", "r = x.^f()", "r33c"),
        ("r33c/main.cts", "r = ^f()", "r33c"),
        ("r33f/main.ts", "r = ^f()", "r33f"),
    ] {
        let (p, n) = b(dir);
        g.resolves((main, needle), (&p, n));
    }
    g.resolves(("r33d/main.ts", "s = ^h()"), ("r33d/a.ts", "function ^f"));
    for (main, needle, why) in [
        ("r30a/src/main.ts", "r = ^f()", "cfg_unknown"),
        // the ignored config may set options that change relative specifiers too
        ("r30a/src/main.ts", "q = ^g()", "cfg_unknown"),
        ("r30b/src/main.ts", "r = ^f()", "cfg_unknown"),
        ("r30c/src/main.ts", "r = ^f()", "cfg_unknown"),
        ("r32a/src/Σ.ts", "r = ^f()", "cfg_unknown"),
        ("r32b/src/ς.ts", "r = ^f()", "cfg_unknown"),
        ("r32c/src/i̇.ts", "r = ^f()", "cfg_unknown"),
        ("r32d/src/i̇.ts", "r = ^f()", "cfg_unknown"),
        ("r33a/main.ts", "r = ^f()", "cfg_unknown"),
        ("r33d/main.ts", "r = ^f()", "missing_file"),
        ("r33d/main.ts", "q = ^g()", "missing_file"),
        ("r33e/main.ts", "r = ^f()", "cfg_unknown"),
    ] {
        g.is((main, needle), "unresolved", Some(why), &[]);
    }
}

/// Finding 31: tsc gives a file no config is above to a project an earlier opened file loaded when that project holds
/// it (tsc 7.0.2 answers app/a.ts after opening app/a.ts, b.ts alone), so with any config indexed its bare specifiers
/// are not proven; its relative ones keep their answer, which no indexed config's options change.
#[test]
fn a_file_no_config_is_above_is_not_proven_while_configs_exist() {
    let g = Graph::new(
        "ts_review7_inferred",
        &[
            (
                "package.json",
                r#"{"name": "x", "exports": {".": "./b.ts"}}"#,
            ),
            (
                "app/tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}, "include": ["**/*", "../shared"]}"#,
            ),
            ("app/a.ts", "export function f(): 1 { return 1; }\n"),
            ("b.ts", "export function f(): 2 { return 2; }\n"),
            (
                "shared/x.ts",
                "import { f } from 'x';\nimport { f as g } from '../b';\nexport const r = f(), q = g();\n",
            ),
        ],
    );
    g.is(
        ("shared/x.ts", "r = ^f()"),
        "unresolved",
        Some("cfg_unknown"),
        &[],
    );
    g.resolves(("shared/x.ts", "q = ^g()"), ("b.ts", "function ^f"));
}

/// A config the walk hides through `.git/info/exclude`, or skips (here a NUL byte makes it binary), may still be read
/// by tsc, so the specifiers of the files under it are not proven; a config the exclude file does not match is not.
#[test]
fn configs_excluded_or_skipped_by_the_walk_may_exist() {
    let a = "export function f(): 1 { return 1; }\n";
    let b = "export function f(): 2 { return 2; }\n";
    let main =
        "import { f } from 'x';\nimport { f as g } from '../b';\nexport const r = f(), q = g();\n";
    let root = r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#;
    let nested = r#"{"compilerOptions": {"paths": {"x": ["../b.ts"]}}}"#;
    let g = Graph::new(
        "ts_walk_exclude",
        &[
            (".git/info/exclude", "src/tsconfig.json\n"),
            ("tsconfig.json", root),
            ("src/tsconfig.json", nested),
            ("lib/main.ts", main),
            ("a.ts", a),
            ("b.ts", b),
            ("src/main.ts", main),
        ],
    );
    for needle in ["r = ^f()", "q = ^g()"] {
        g.is(
            ("src/main.ts", needle),
            "unresolved",
            Some("cfg_unknown"),
            &[],
        );
    }
    g.resolves(("lib/main.ts", "r = ^f()"), ("a.ts", "function ^f"));
    let g = Graph::new(
        "ts_walk_skipped",
        &[
            ("tsconfig.json", root),
            ("src/tsconfig.json", &format!("{nested}\0")),
            ("a.ts", a),
            ("b.ts", b),
            ("src/main.ts", main),
        ],
    );
    for needle in ["r = ^f()", "q = ^g()"] {
        g.is(
            ("src/main.ts", needle),
            "unresolved",
            Some("cfg_unknown"),
            &[],
        );
    }
}

/// Configs the walk skips or excludes change what updates resolve as a full build does.
#[test]
fn a_skipped_or_excluded_config_equals_a_full_build() {
    let base = tmp("ts_update_walk_inputs");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "src/main.ts", "import { f } from 'x';\nf();\n");
    put(&root, ".git/info/exclude", "");
    let site = "import { f } from 'x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "src/main.ts", site), resolved);
    check(&base, &root, &data, "full0");

    // a binary config appears beside the file
    put(&root, "src/tsconfig.json", "{}\0");
    ix.update(&["src/tsconfig.json".to_string()]).unwrap();
    assert_eq!(target_of(&data, "src/main.ts", site), unknown);
    check(&base, &root, &data, "full1");

    // it goes away
    std::fs::remove_file(root.join("src/tsconfig.json")).unwrap();
    ix.update(&["src/tsconfig.json".to_string()]).unwrap();
    assert_eq!(target_of(&data, "src/main.ts", site), resolved);
    check(&base, &root, &data, "full2");

    // an excluded config appears, then the exclude file stops matching it
    put(&root, "src/tsconfig.json", "{}");
    put(&root, ".git/info/exclude", "src/tsconfig.json\n");
    ix.update(&[
        ".git/info/exclude".to_string(),
        "src/tsconfig.json".to_string(),
    ])
    .unwrap();
    assert_eq!(target_of(&data, "src/main.ts", site), unknown);
    check(&base, &root, &data, "full3");
    std::fs::remove_file(root.join("src/tsconfig.json")).unwrap();
    put(&root, ".git/info/exclude", "other/\n");
    ix.update(&[".git/info/exclude".to_string()]).unwrap();
    assert_eq!(target_of(&data, "src/main.ts", site), resolved);
    check(&base, &root, &data, "full4");
}

const ONE: &str = "export function f(): 1 { return 1; }\n";
const TWO: &str = "export function f(): 2 { return 2; }\n";
const MAIN_X: &str = "import { f } from 'x';\nexport const r = f();\n";

/// Asserts that the import binding and the call of `f` in a file are both not proven.
fn unknown_f(g: &Graph, file: &str) {
    for needle in ["{ ^f }", "r = ^f()"] {
        g.is((file, needle), "unresolved", Some("cfg_unknown"), &[]);
    }
}

/// Review 8, finding 30: the walk matches ignore rules against the names on disk, which on Windows a probe may spell
/// in another case.
#[test]
fn ignore_rules_match_any_case_on_windows() {
    let g = Graph::new(
        "ts_r8_ignore_case",
        &[
            (".gitignore", "src/TSConfig.json\nsrc/Package.json\n"),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            (
                "src/TSConfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["../b.ts"]}}}"#,
            ),
            ("a.ts", ONE),
            ("b.ts", TWO),
            ("src/main.ts", MAIN_X),
        ],
    );
    if cfg!(windows) {
        unknown_f(&g, "src/main.ts");
    } else {
        g.resolves(("src/main.ts", "r = ^f()"), ("a.ts", "function ^f"));
    }
    // a package scope the walk ignores decides the format of a file under node16/nodenext
    let g = Graph::new(
        "ts_r8_ignore_case_pkg",
        &[
            (".gitignore", "src/Package.json\n"),
            (
                "package.json",
                r#"{"name": "selfpkg", "type": "module", "exports": {".": {"require": "./b.ts", "import": "./a.ts"}}}"#,
            ),
            ("src/Package.json", r#"{"type": "commonjs"}"#),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "nodenext"}}"#,
            ),
            ("a.ts", ONE),
            ("b.ts", TWO),
            (
                "src/main.ts",
                "import { f } from 'selfpkg';\nexport const r = f();\n",
            ),
        ],
    );
    if cfg!(windows) {
        g.is(
            ("src/main.ts", "r = ^f()"),
            "unresolved",
            Some("cfg_unknown"),
            &[],
        );
    } else {
        g.resolves(("src/main.ts", "r = ^f()"), ("a.ts", "function ^f"));
    }
}

/// Review 8, finding 33: a `resolution-mode` import attribute changes the conditions; any attribute leaves the
/// specifier not proven.
#[test]
fn imports_with_attributes_are_not_proven() {
    let pkg = r#"{"name": "selfpkg", "exports": {".": {"require": "./b.ts", "import": "./a.ts"}}}"#;
    let module = r#"{"name": "selfpkg", "type": "module", "exports": {".": {"require": "./b.ts", "import": "./a.ts"}}}"#;
    let main = |mode: &str| {
        format!(
            "import type {{ T as f }} from 'selfpkg' with {{ 'resolution-mode': '{mode}' }};\nexport let r: f;\n"
        )
    };
    for (name, options, package, mode) in [
        (
            "ts_r8_attr_esnext",
            r#"{"compilerOptions": {"module": "esnext"}}"#,
            pkg,
            "require",
        ),
        (
            "ts_r8_attr_nodenext",
            r#"{"compilerOptions": {"module": "nodenext"}}"#,
            module,
            "require",
        ),
        (
            "ts_r8_attr_commonjs",
            r#"{"compilerOptions": {"module": "commonjs"}}"#,
            pkg,
            "import",
        ),
    ] {
        let g = Graph::new(
            name,
            &[
                ("tsconfig.json", options),
                ("package.json", package),
                ("a.ts", "export type T = 1;\n"),
                ("b.ts", "export type T = 2;\n"),
                ("main.ts", &main(mode)),
            ],
        );
        g.is(("main.ts", "r: ^f"), "unresolved", Some("cfg_unknown"), &[]);
    }
}

/// Review 8, finding 35: tsc matches compiler option names exactly and ignores the others.
#[test]
fn compiler_option_names_match_exactly() {
    let selfpkg = "import { f } from 'selfpkg';\nexport const r = f();\n";
    let g = Graph::new(
        "ts_r8_names_module",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"Module": "commonjs"}}"#,
            ),
            (
                "package.json",
                r#"{"name": "selfpkg", "exports": {".": {"require": "./b.ts", "import": "./a.ts"}}}"#,
            ),
            ("a.ts", ONE),
            ("b.ts", TWO),
            ("main.ts", selfpkg),
        ],
    );
    g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
    let g = Graph::new(
        "ts_r8_names_paths",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "nodenext", "paths": {"x": ["./a.ts"]}, "Paths": {"x": ["./b.ts"]}}}"#,
            ),
            ("package.json", r#"{"type": "module"}"#),
            ("a.ts", ONE),
            ("b.ts", TWO),
            ("main.ts", MAIN_X),
        ],
    );
    g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
    let g = Graph::new(
        "ts_r8_names_conditions",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"CustomConditions": ["dev"]}}"#,
            ),
            (
                "package.json",
                r#"{"name": "selfpkg", "exports": {".": {"dev": "./b.ts", "default": "./a.ts"}}}"#,
            ),
            ("a.ts", ONE),
            ("b.ts", TWO),
            ("main.ts", selfpkg),
        ],
    );
    g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
}

/// Review 8, finding 36: of the `paths` patterns with the longest prefix, tsc takes the first.
#[test]
fn paths_take_the_first_pattern_with_the_longest_prefix() {
    for (name, paths, want) in [
        (
            "ts_r8_paths_first",
            r#"{"x/*": ["./a/*"], "x/*.js": ["./b/*.js"]}"#,
            "a/f.ts",
        ),
        (
            "ts_r8_paths_second",
            r#"{"x/*.js": ["./b/*.js"], "x/*": ["./a/*"]}"#,
            "b/f.ts",
        ),
    ] {
        let g = Graph::new(
            name,
            &[
                (
                    "tsconfig.json",
                    &format!(
                        r#"{{"compilerOptions": {{"module": "nodenext", "paths": {paths}}}}}"#
                    ),
                ),
                ("package.json", r#"{"type": "module"}"#),
                ("a/f.ts", ONE),
                ("b/f.ts", TWO),
                (
                    "main.ts",
                    "import { f } from 'x/f.js';\nexport const r = f();\n",
                ),
            ],
        );
        g.resolves(("main.ts", "r = ^f()"), (want, "function ^f"));
    }
}

/// Review 8, finding 37: a module the walk hides (a built-in name, a `.gitignore` rule, a skipped file) may be tsc's
/// answer before the indexed one, in `oxc_resolver`'s probes and in provemap's own ESM scan.
#[test]
fn modules_the_walk_hides_may_be_the_answer() {
    let g = Graph::new(
        "ts_r8_hidden_built_in",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./target/x.ts", "./src/x.ts"]}}}"#,
            ),
            // the evidence that makes target/ a directory the walk skips
            ("Cargo.toml", ""),
            ("target/x.ts", ONE),
            ("src/x.ts", TWO),
            ("main.ts", MAIN_X),
        ],
    );
    unknown_f(&g, "main.ts");
    let g = Graph::new(
        "ts_r8_hidden_gen",
        &[
            (".gitignore", "gen/\n"),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x/*": ["./gen/*", "./src/*"]}}}"#,
            ),
            ("gen/a.ts", ONE),
            ("src/a.ts", TWO),
            (
                "main.ts",
                "import { f } from 'x/a';\nexport const r = f();\n",
            ),
        ],
    );
    unknown_f(&g, "main.ts");
    let rel = "import { f } from './a';\nexport const r = f();\n";
    for (name, ignore, a) in [
        ("ts_r8_hidden_ignored", "a.ts\n", ONE.to_string()),
        ("ts_r8_hidden_skipped", "", format!("{ONE}\0")),
    ] {
        let g = Graph::new(
            name,
            &[
                (".gitignore", ignore),
                ("a.ts", &a),
                ("a.d.ts", "export declare function f(): 2;\n"),
                ("main.ts", rel),
            ],
        );
        unknown_f(&g, "main.ts");
    }
    let g = Graph::new(
        "ts_r8_hidden_file_before_dir",
        &[
            (".gitignore", "/lib.ts\n"),
            ("lib.ts", ONE),
            ("lib/index.ts", TWO),
            (
                "main.ts",
                "import { f } from './lib';\nexport const r = f();\n",
            ),
        ],
    );
    unknown_f(&g, "main.ts");
    // the ESM scan of node16/nodenext
    let g = Graph::new(
        "ts_r8_hidden_esm",
        &[
            (".gitignore", "a.ts\n"),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "nodenext"}}"#,
            ),
            ("package.json", r#"{"type": "module"}"#),
            ("a.ts", ONE),
            ("a.d.ts", "export declare function f(): 2;\n"),
            (
                "main.ts",
                "import { f } from './a.js';\nexport const r = f();\n",
            ),
        ],
    );
    unknown_f(&g, "main.ts");
}

/// Review 8, finding 38: tsc matches a `types@<range>` condition against its own version.
#[test]
fn versioned_types_conditions_are_not_proven() {
    let g = Graph::new(
        "ts_r8_types_at",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "esnext", "moduleResolution": "bundler"}}"#,
            ),
            (
                "package.json",
                r#"{"name": "selfpkg", "exports": {".": {"types@>=5": "./b.d.ts", "default": "./a.ts"}}}"#,
            ),
            ("a.ts", ONE),
            ("b.d.ts", "export declare function f(): 2;\n"),
            (
                "main.ts",
                "import { f } from 'selfpkg';\nexport const r = f();\n",
            ),
        ],
    );
    g.is(
        ("main.ts", "r = ^f()"),
        "unresolved",
        Some("cfg_unknown"),
        &[],
    );
}

/// Review 8, finding 39: tsc maps a package's target under `outDir` back to its source under `rootDir`.
#[test]
fn self_references_into_the_out_dir_are_not_proven() {
    let g = Graph::new(
        "ts_r8_out_dir",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"outDir": "lib", "rootDir": "src", "declaration": true}}"#,
            ),
            (
                "package.json",
                r#"{"name": "selfpkg", "exports": {".": {"types": "./lib/index.d.ts", "default": "./lib/index.js"}}}"#,
            ),
            ("src/index.ts", ONE),
            ("lib/index.d.ts", "export declare function f(): 2;\n"),
            (
                "src/main.ts",
                "import { f } from 'selfpkg';\nexport const r = f();\n",
            ),
        ],
    );
    g.is(
        ("src/main.ts", "r = ^f()"),
        "unresolved",
        Some("cfg_unknown"),
        &[],
    );
}

/// The allowlist: a module resolution option provemap does not model, or a value of one it does not model, leaves the
/// files the config governs not proven; a directory's `package.json` entry resolves only when it names the answer.
#[test]
fn unmodelled_resolution_options_are_not_proven() {
    for (name, options) in [
        ("ts_r8_suffixes", r#"{"moduleSuffixes": [".ios", ""]}"#),
        ("ts_r8_root_dirs", r#"{"rootDirs": ["src", "gen"]}"#),
        ("ts_r8_no_resolve", r#"{"noResolve": true}"#),
        (
            "ts_r8_exports_off",
            r#"{"resolvePackageJsonExports": false}"#,
        ),
        ("ts_r8_module_value", r#"{"module": "system"}"#),
        ("ts_r8_es5", r#"{"target": "es5"}"#),
    ] {
        let g = Graph::new(
            name,
            &[
                (
                    "tsconfig.json",
                    &format!(r#"{{"compilerOptions": {options}}}"#),
                ),
                ("a.ts", ONE),
                (
                    "main.ts",
                    "import { f } from './a';\nexport const r = f();\n",
                ),
            ],
        );
        unknown_f(&g, "main.ts");
    }
    // `.json` modules resolve only where tsc resolves them
    let g = Graph::new(
        "ts_r8_json",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "nodenext", "resolveJsonModule": false}}"#,
            ),
            ("data.json", "{}"),
            (
                "main.ts",
                "import data from './data.json';\nexport const r = data;\n",
            ),
        ],
    );
    g.not_resolved(("main.ts", "import ^data"));
    // node16 lacks `#/` imports
    let g = Graph::new(
        "ts_r8_node16_hash",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "node16"}}"#,
            ),
            (
                "package.json",
                r##"{"type": "module", "imports": {"#/*": "./src/*"}}"##,
            ),
            ("src/a.ts", ONE),
            (
                "main.ts",
                "import { f } from '#/a.ts';\nexport const r = f();\n",
            ),
        ],
    );
    unknown_f(&g, "main.ts");
    // a directory's package.json entry
    let dir = |main: &str| {
        Graph::new(
            &format!("ts_r8_dir_{}", main.len()),
            &[
                ("lib/package.json", &format!(r#"{{"main": "{main}"}}"#)),
                ("lib/index.ts", ONE),
                ("lib/x.ts", TWO),
                (
                    "main.ts",
                    "import { f } from './lib';\nexport const r = f();\n",
                ),
            ],
        )
    };
    dir("./x.ts").resolves(("main.ts", "r = ^f()"), ("lib/x.ts", "function ^f"));
    unknown_f(&dir("./missing.js"), "main.ts");
}

/// Review 9, finding 40: tsc tries a `paths` substitution with an extension as written before it replaces the
/// extension, in every mode.
#[test]
fn paths_substitutions_with_an_extension_are_tried_as_written() {
    let main = |spec: &str| format!("import {{ f }} from '{spec}';\nexport const r = f();\n");
    let g = Graph::new(
        "ts_r9_paths_js",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./x.js"]}}}"#,
            ),
            ("x.ts", ONE),
            ("x.js", "export function f() { return 1; }\n"),
            ("main.ts", &main("x")),
        ],
    );
    for needle in ["{ ^f }", "r = ^f()"] {
        g.not_resolved(("main.ts", needle));
    }
    for (name, options) in [
        ("ts_r9_paths_dts", r#"{"paths": {"y": ["./y.d.ts"]}}"#),
        (
            "ts_r9_paths_dts_cjs",
            r#"{"module": "nodenext", "paths": {"y": ["./y.d.ts"]}}"#,
        ),
    ] {
        let g = Graph::new(
            name,
            &[
                (
                    "tsconfig.json",
                    &format!(r#"{{"compilerOptions": {options}}}"#),
                ),
                ("package.json", "{}"),
                ("y.ts", ONE),
                ("y.d.ts", "export declare function f(): 2;\n"),
                ("main.ts", &main("y")),
            ],
        );
        g.resolves(("main.ts", "r = ^f()"), ("y.d.ts", "function ^f"));
    }
}

/// Review 9, finding 41: a nested repository is a directory tsc may find although the walk does not enter it.
#[test]
fn nested_repositories_may_hold_the_answer() {
    let g = Graph::new(
        "ts_r9_nested_repo",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"lib": ["./lib", "./src/lib.ts"]}}}"#,
            ),
            ("lib/.git", "gitdir: ../.git/modules/lib\n"),
            ("lib/index.ts", "export function h(): 1 { return 1; }\n"),
            ("src/lib.ts", "export function h(): 2 { return 2; }\n"),
            (
                "main.ts",
                "import { h } from 'lib';\nexport const r = h();\n",
            ),
        ],
    );
    for needle in ["{ ^h }", "r = ^h()"] {
        g.is(("main.ts", needle), "unresolved", Some("cfg_unknown"), &[]);
    }
}

/// Review 9, finding 42: tsc binds nothing to a declaration file with an arbitrary extension unless the importer is a
/// declaration file or `allowArbitraryExtensions` is true.
#[test]
fn arbitrary_extensions_need_their_option() {
    for (name, options, styles, spec) in [
        (
            "ts_r9_arbitrary_css",
            "{}",
            "styles.d.css.ts",
            "./styles.css",
        ),
        (
            "ts_r9_arbitrary_json",
            "{}",
            "styles.d.json.ts",
            "./styles.json",
        ),
        (
            "ts_r9_arbitrary_on",
            r#"{"compilerOptions": {"allowArbitraryExtensions": true}}"#,
            "styles.d.css.ts",
            "./styles.css",
        ),
    ] {
        let g = Graph::new(
            name,
            &[
                ("tsconfig.json", options),
                (styles, "export declare const root: number;\n"),
                (
                    "main.ts",
                    &format!("import {{ root }} from '{spec}';\nexport const s = root;\n"),
                ),
            ],
        );
        let site = ("main.ts", "s = ^root");
        if name.ends_with("_on") {
            g.resolves(site, (styles, "const ^root"));
        } else {
            g.is(site, "unresolved", Some("cfg_unknown"), &[]);
        }
    }
}

/// Review 9, finding 43: an ambient module a script file declares wins over the file the specifier resolves to.
#[test]
fn ambient_modules_win_over_resolved_files() {
    for (name, setup, spec) in [
        (
            "ts_r9_ambient_paths",
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            "x",
        ),
        (
            "ts_r9_ambient_self",
            (
                "package.json",
                r#"{"name": "selfpkg", "exports": {".": "./a.ts"}}"#,
            ),
            "selfpkg",
        ),
    ] {
        let g = Graph::new(
            name,
            &[
                setup,
                ("a.ts", ONE),
                (
                    "types.d.ts",
                    &format!("declare module '{spec}' {{ export function f(): 2; }}\n"),
                ),
                (
                    "main.ts",
                    &format!("import {{ f }} from '{spec}';\nexport const r = f();\n"),
                ),
            ],
        );
        g.is(
            ("main.ts", "r = ^f()"),
            "unresolved",
            Some("cfg_unknown"),
            &[],
        );
    }
    // an augmentation in a module file merges with the resolved module instead
    let g = Graph::new(
        "ts_r9_ambient_augmentation",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
            ),
            ("a.ts", ONE),
            (
                "aug.ts",
                "export {};\ndeclare module 'x' { export function g(): 2; }\n",
            ),
            ("main.ts", MAIN_X),
        ],
    );
    g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
}

/// Review 9, finding 44: a specifier is relative only as tsc's `PathIsRelative` reads it; `.lib/a` names a package or
/// a `paths` entry.
#[test]
fn dot_names_are_not_relative() {
    let g = Graph::new(
        "ts_r9_dot_name",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"module": "nodenext"}}"#,
            ),
            ("package.json", r#"{"type": "module"}"#),
            (".lib/a.ts", ONE),
            (
                "main.ts",
                "import { f } from '.lib/a.js';\nexport const r = f();\n",
            ),
        ],
    );
    for needle in ["{ ^f }", "r = ^f()"] {
        g.not_resolved(("main.ts", needle));
    }
    let g = Graph::new(
        "ts_r9_dot_name_paths",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {".lib/*": ["./src/*"]}}}"#,
            ),
            ("src/a.ts", ONE),
            (".lib/a.ts", TWO),
            (
                "main.ts",
                "import { f } from '.lib/a';\nexport const r = f();\n",
            ),
        ],
    );
    g.resolves(("main.ts", "r = ^f()"), ("src/a.ts", "function ^f"));
}

/// Review 9, finding 45: an `extends` chain past 64 configs is `parse_error` (without overflowing the stack); a shorter one
/// is followed.
#[test]
fn long_extends_chains_are_bounded() {
    for (name, n) in [("ts_r9_chain_long", 200), ("ts_r9_chain_short", 60)] {
        let mut files: Vec<(String, String)> = vec![
            (
                "tsconfig.json".into(),
                r#"{"extends": "./c/c1.json", "compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#
                    .into(),
            ),
            ("a.ts".into(), ONE.into()),
            ("main.ts".into(), MAIN_X.into()),
        ];
        for i in 1..n {
            files.push((
                format!("c/c{i}.json"),
                format!(r#"{{"extends": "./c{}.json"}}"#, i + 1),
            ));
        }
        files.push((format!("c/c{n}.json"), "{}".into()));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let g = Graph::new(name, &refs);
        if n > 64 {
            g.is(
                ("main.ts", "r = ^f()"),
                "unresolved",
                Some("parse_error"),
                &[],
            );
        } else {
            g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
        }
    }
}

/// Owner decision on finding 43: an ambient module that a script declaration file in an installed package declares
/// wins over the file a bare specifier resolves to, so such a name is not proven; a module file (which augments) or a
/// pattern name does not win, and without `node_modules` the answer stays.
#[test]
fn ambient_modules_of_installed_packages_win() {
    let paths = (
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    let main = ("main.ts", MAIN_X);
    let g = Graph::new("ts_pk_none", &[paths, ("a.ts", ONE), main]);
    g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
    for (name, decl, proven) in [
        (
            "ts_pk_script",
            "declare module 'x' { export function f(): 2; }\n",
            false,
        ),
        ("ts_pk_shorthand", "declare module \"x\";\n", false),
        (
            "ts_pk_module_file",
            "export {};\ndeclare module 'x' { export function g(): 2; }\n",
            true,
        ),
        (
            "ts_pk_pattern",
            "declare module 'x*' { export function f(): 2; }\n",
            true,
        ),
        (
            "ts_pk_other",
            "declare module 'y' { export function f(): 2; }\n",
            true,
        ),
    ] {
        let g = Graph::new(
            name,
            &[
                paths,
                ("a.ts", ONE),
                ("node_modules/lib/index.d.ts", decl),
                main,
            ],
        );
        if proven {
            g.resolves(("main.ts", "r = ^f()"), ("a.ts", "function ^f"));
        } else {
            g.is(
                ("main.ts", "r = ^f()"),
                "unresolved",
                Some("cfg_unknown"),
                &[],
            );
        }
    }
    // a self-reference, with the declaration in a nested package's own node_modules
    let g = Graph::new(
        "ts_pk_self",
        &[
            (
                "package.json",
                r#"{"name": "selfpkg", "exports": {".": "./a.ts"}}"#,
            ),
            ("a.ts", ONE),
            (
                "node_modules/lib/node_modules/dep/types.d.ts",
                "declare module 'selfpkg';\n",
            ),
            (
                "main.ts",
                "import { f } from 'selfpkg';\nexport const r = f();\n",
            ),
        ],
    );
    g.is(
        ("main.ts", "r = ^f()"),
        "unresolved",
        Some("cfg_unknown"),
        &[],
    );
}

/// A package scan past a bound (here a declaration file over 32 MiB) or that cannot read a file leaves every name
/// unknown.
#[test]
fn package_scans_past_their_bounds_are_unknown() {
    let paths = (
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    let big = format!("declare const a: 1;\n{}", " ".repeat(33 << 20));
    for (name, decl) in [
        ("ts_pk_too_large", big.as_str()),
        ("ts_pk_unlexed", "declare module 'y' { /* open\n"),
    ] {
        let g = Graph::new(
            name,
            &[
                paths,
                ("a.ts", ONE),
                ("node_modules/lib/index.d.ts", decl),
                ("main.ts", MAIN_X),
            ],
        );
        g.is(
            ("main.ts", "r = ^f()"),
            "unresolved",
            Some("cfg_unknown"),
            &[],
        );
    }
}

/// Installing and removing a package with a colliding declaration updates the graph as a full build does.
#[test]
fn installed_packages_equal_a_full_build() {
    let base = tmp("ts_update_packages");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    let site = "import { f } from 'x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check(&base, &root, &data, "full0");

    // a package with a colliding script declaration is installed
    put(
        &root,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.update(&["node_modules/lib/index.d.ts".to_string()])
        .unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check(&base, &root, &data, "full1");

    // the package becomes a module file
    put(
        &root,
        "node_modules/lib/index.d.ts",
        "export {};\ndeclare module 'x' {}\n",
    );
    ix.update(&["node_modules/lib/index.d.ts".to_string()])
        .unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check(&base, &root, &data, "full2");

    // it declares the name again, then node_modules is deleted
    put(
        &root,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.update(&["node_modules/lib/index.d.ts".to_string()])
        .unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    std::fs::remove_dir_all(root.join("node_modules")).unwrap();
    ix.update(&["node_modules".to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check(&base, &root, &data, "full3");
}

/// The `node_modules` of the root's ancestors count as in-root ones do (architecture §3's read-only exception):
/// creating, changing and deleting one with a colliding declaration reaches the graph through a sweep.
#[test]
fn ancestor_packages_count_and_equal_a_full_build() {
    let base = tmp("ts_ancestor_packages");
    let (parent, data) = (base.join("parent"), base.join("data"));
    let root = parent.join("root");
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    let site = "import { f } from 'x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "main.ts", site), resolved);

    // created two levels up, then one level up
    put(
        &base,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check(&base, &root, &data, "full1");
    std::fs::remove_dir_all(base.join("node_modules")).unwrap();
    put(
        &parent,
        "node_modules/@s/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check(&base, &root, &data, "full2");

    // its package becomes a module file (a change the watcher reports)
    put(
        &parent,
        "node_modules/@s/lib/index.d.ts",
        "export {};\ndeclare module 'x' {}\n",
    );
    ix.packages_changed();
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check(&base, &root, &data, "full3");

    // declared again in a skipped cache directory: nothing; then node_modules is deleted
    put(
        &parent,
        "node_modules/.cache/x.d.ts",
        "declare module 'x';\n",
    );
    ix.packages_changed();
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    put(
        &parent,
        "node_modules/lib/index.d.ts",
        "declare module 'x';\n",
    );
    ix.packages_changed();
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    std::fs::remove_dir_all(parent.join("node_modules")).unwrap();
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check(&base, &root, &data, "full4");
}

/// tsc's default `include` takes files the walk ignores: a TypeScript file in a gitignored or built-in ignored
/// directory, or a package of a `node_modules` inside one, may declare the ambient module (tsc 7.0.2 binds `x` to
/// each). An update reaches them as a sweep would.
#[test]
fn ignored_files_may_declare_ambient_modules() {
    let base = tmp("ts_ignored_ambient");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, ".gitignore", "gen/\nexamples/\n*.gen.ts\n");
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    let site = "import { f } from 'x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    let decl = "declare module 'x' { export function f(): 2; }\n";
    for (i, rel) in [
        "gen/types.d.ts",
        "gen/deep/types.ts",
        "types.gen.ts",
        "dist/types.d.ts",
        "examples/node_modules/lib/index.d.ts",
    ]
    .into_iter()
    .enumerate()
    {
        put(&root, rel, decl);
        ix.update(&[rel.to_string()]).unwrap();
        assert_eq!(target_of(&data, "main.ts", site), unknown, "{rel}");
        check(&base, &root, &data, &format!("full{i}a"));
        std::fs::remove_file(root.join(rel)).unwrap();
        ix.update(&[rel.to_string()]).unwrap();
        assert_eq!(target_of(&data, "main.ts", site), resolved, "{rel}");
        check(&base, &root, &data, &format!("full{i}b"));
    }
    // inside a package a script counts too (review 11: resolution may load it); an ignored script that cannot be
    // lexed is unknown
    let script = "examples/node_modules/lib/index.ts";
    put(&root, script, decl);
    ix.update(&[script.to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    std::fs::remove_file(root.join(script)).unwrap();
    put(&root, "gen/plain.ts", "export const half = 1 / 2;\n");
    ix.update(&["gen/plain.ts".to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    put(
        &root,
        "gen/odd.ts",
        "const r = /'/;\ndeclare module 'y' {}\n",
    );
    ix.update(&["gen/odd.ts".to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check(&base, &root, &data, "full_odd");
}

/// A link inside the root is read where it points when that lies inside the root and is read there by the same rules
/// (pnpm's links into `.pnpm`, a workspace link); a link out of the root hides what it holds (tsc 7.0.2 follows a
/// junction in its default `include`).
#[cfg(windows)]
#[test]
fn links_into_the_root_are_read_where_they_point() {
    fn junction(link: &Path, target: &Path) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        // mklink reads a `/` as the start of an option
        let back = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let out = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(back(link))
            .arg(back(target))
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {out:?}");
    }
    let base = tmp("ts_links_ambient");
    let (root, outside, data) = (base.join("root"), base.join("outside"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    let store = "node_modules/.pnpm/lib@1.0.0/node_modules/lib";
    put(
        &root,
        &format!("{store}/index.d.ts"),
        "declare module 'other';\n",
    );
    junction(&root.join("node_modules/lib"), &root.join(store));
    put(&root, "packages/w/index.ts", "export const w = 1;\n");
    junction(&root.join("node_modules/w"), &root.join("packages/w"));
    junction(&root.join("src/shared"), &root.join("packages"));
    let site = "import { f } from 'x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check(&base, &root, &data, "full0");

    // what the pnpm link points at declares the name
    put(
        &root,
        &format!("{store}/index.d.ts"),
        "declare module 'x';\n",
    );
    ix.update(&[format!("{store}/index.d.ts")]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check(&base, &root, &data, "full1");
    put(
        &root,
        &format!("{store}/index.d.ts"),
        "declare module 'other';\n",
    );
    ix.update(&[format!("{store}/index.d.ts")]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), resolved);

    // a link out of the root, in a package or in the root's own tree
    put(&outside, "types.d.ts", "declare module 'y';\n");
    for (i, link) in ["node_modules/out", "src/out"].into_iter().enumerate() {
        junction(&root.join(link), &outside);
        ix.update(&[link.to_string()]).unwrap();
        assert_eq!(target_of(&data, "main.ts", site), unknown, "{link}");
        check(&base, &root, &data, &format!("full{}", i + 2));
        std::fs::remove_dir(root.join(link)).unwrap();
        ix.update(&[link.to_string()]).unwrap();
        assert_eq!(target_of(&data, "main.ts", site), resolved, "{link}");
    }
}

/// A TypeScript file the walk skips may declare an ambient module (tsc 7.0.2 binds `x` to one in a 5 MiB
/// `types.d.ts`): one over 4 MiB is scanned within the scan's bounds, and one indexed without its text (not UTF-8)
/// leaves every bare specifier answered in the root unknown.
#[test]
fn skipped_typescript_files_may_declare_ambient_modules() {
    let base = tmp("ts_skipped_ambient");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
    );
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    let site = "import { f } from 'x';\n".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    let pad = format!("// {}\n", "x".repeat(5 << 20));
    for (i, decl) in ["declare module 'x';\n", "declare module 'y';\n"]
        .into_iter()
        .enumerate()
    {
        put(&root, "big.d.ts", format!("{decl}{pad}"));
        ix.update(&["big.d.ts".to_string()]).unwrap();
        let want = if i == 0 { &unknown } else { &resolved };
        assert_eq!(&target_of(&data, "main.ts", site), want, "{decl}");
        check(&base, &root, &data, &format!("full_big{i}"));
    }
    std::fs::remove_file(root.join("big.d.ts")).unwrap();
    put(&root, "latin1.d.ts", b"declare module 'z';\n// caf\xe9\n");
    ix.update(&["big.d.ts".to_string(), "latin1.d.ts".to_string()])
        .unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check(&base, &root, &data, "full_latin1");
}

/// A JavaScript file's `declare module` binds only when a config may set `allowJs` (tsc 7.0.2: without it the
/// file is not in the program; with it tsc binds `x` and reports TS8017): indexed and ignored files alike, and one
/// that cannot be lexed is unknown only then.
#[test]
fn javascript_declarations_count_only_under_allow_js() {
    let base = tmp("ts_js_ambient");
    let (root, data) = (base.join("root"), base.join("data"));
    let config = |allow: bool| {
        format!(r#"{{"compilerOptions": {{"allowJs": {allow}, "paths": {{"x": ["./a.ts"]}}}}}}"#)
    };
    put(
        &root,
        "tsconfig.json",
        config(false).replace("\"allowJs\": false, ", ""),
    );
    put(&root, ".gitignore", "gen/\n");
    put(&root, "a.ts", "export function f() {}\n");
    put(&root, "main.ts", "import { f } from 'x';\nf();\n");
    put(&root, "types.js", "declare module 'x' {}\n");
    put(&root, "gen/types.mjs", "declare module 'x' {}\n");
    put(&root, "odd.js", "const r = /'/;\ndeclare module 'y' {}\n");
    let site = "import { f } from 'x';\n".len();
    let mut ix = indexer_with(&root, &data, ts_js_dispatch());
    ix.sweep().unwrap();
    let resolved = vec![("resolved".to_string(), "a.ts".to_string())];
    let unknown = vec![("unresolved".to_string(), String::new())];
    assert_eq!(target_of(&data, "main.ts", site), resolved);
    check_js(&base, &root, &data, "full0");
    put(&root, "tsconfig.json", config(true));
    ix.update(&["tsconfig.json".to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), unknown);
    check_js(&base, &root, &data, "full1");
    // each source on its own
    let sources = [
        ("types.js", "declare module 'x' {}\n"),
        ("gen/types.mjs", "declare module 'x' {}\n"),
        ("odd.js", "const r = /'/;\ndeclare module 'y' {}\n"),
    ];
    for (i, (rel, _)) in sources.into_iter().enumerate() {
        for (o, text) in sources {
            put(
                &root,
                o,
                if o == rel {
                    text
                } else {
                    "export {};\ndeclare module 'x' {}\n"
                },
            );
        }
        ix.update(&sources.map(|(o, _)| o.to_string())).unwrap();
        assert_eq!(target_of(&data, "main.ts", site), unknown, "{rel}");
        check_js(&base, &root, &data, &format!("full{i}_js"));
        put(&root, "tsconfig.json", config(false));
        ix.update(&["tsconfig.json".to_string()]).unwrap();
        assert_eq!(
            target_of(&data, "main.ts", site),
            unknown,
            "{rel}: the text names allowJs"
        );
        put(
            &root,
            "tsconfig.json",
            r#"{"compilerOptions": {"paths": {"x": ["./a.ts"]}}}"#,
        );
        ix.update(&["tsconfig.json".to_string()]).unwrap();
        assert_eq!(target_of(&data, "main.ts", site), resolved, "{rel}");
        check_js(&base, &root, &data, &format!("full{i}_ts"));
        put(&root, "jsconfig.json", "{}");
        ix.update(&["jsconfig.json".to_string()]).unwrap();
        assert_eq!(
            target_of(&data, "main.ts", site),
            unknown,
            "{rel}: jsconfig"
        );
        std::fs::remove_file(root.join("jsconfig.json")).unwrap();
        ix.update(&["jsconfig.json".to_string()]).unwrap();
        put(&root, "tsconfig.json", config(true));
        ix.update(&["tsconfig.json".to_string()]).unwrap();
    }
}

/// The import of `x` in `main.ts` after a full build of review 10's setup (`paths` `x` → `./x.ts`, `gen/` ignored)
/// with `extra` files written over it.
fn x_after(name: &str, extra: &[(&str, &[u8])]) -> Vec<(String, String)> {
    x_after_in(name, extra, false)
}

/// `x_after` with the `javascript` partition beside TypeScript (see [ts_js_dispatch]).
fn x_after_js(name: &str, extra: &[(&str, &[u8])]) -> Vec<(String, String)> {
    x_after_in(name, extra, true)
}

fn x_after_in(name: &str, extra: &[(&str, &[u8])], js: bool) -> Vec<(String, String)> {
    let base = tmp(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}}}"#,
    );
    put(&root, ".gitignore", "gen/\n");
    put(
        &root,
        "x.ts",
        "export function f(): boolean { return true; }\n",
    );
    put(
        &root,
        "main.ts",
        "import { f } from 'x';\nexport const s = f();\n",
    );
    for (p, t) in extra {
        put(&root, p, t);
    }
    if js {
        let mut ix = indexer_with(&root, &data, ts_js_dispatch());
        ix.sweep().unwrap();
    } else {
        let mut ix = ts_indexer(&root, &data);
        ix.sweep().unwrap();
    }
    target_of(&data, "main.ts", "import { ".len())
}

fn x_resolved() -> Vec<(String, String)> {
    vec![("resolved".to_string(), "x.ts".to_string())]
}

fn x_unknown() -> Vec<(String, String)> {
    vec![("unresolved".to_string(), String::new())]
}

/// Review 10, 46: tsc reads other whitespace and escaped keywords (`s: number` for each); the lexer leaves such a
/// file unknown.
#[test]
fn whitespace_and_escapes_the_lexer_does_not_model_are_unknown() {
    for (i, decl) in [
        "declare module\u{A0}'x' { export function f(): number; }\n",
        "declare module\u{C}'x' { export function f(): number; }\n",
        "declare mod\\u0075le 'x' { export function f(): number; }\n",
    ]
    .into_iter()
    .enumerate()
    {
        let got = x_after(
            &format!("ts_r10_46_{i}"),
            &[("gen/types.d.ts", decl.as_bytes())],
        );
        assert_eq!(got, x_unknown(), "{decl:?}");
    }
    let other = "declare module 'y' { export function f(): number; }\n";
    assert_eq!(
        x_after("ts_r10_46_y", &[("gen/types.d.ts", other.as_bytes())]),
        x_resolved()
    );
}

/// Review 10, 47: `export as namespace` and an alias `import a = N.b` leave a file a script, whose `declare module`
/// is ambient (tsc: `s: number`), indexed or scanned.
#[test]
fn export_as_namespace_and_alias_imports_leave_a_script() {
    let decl = "declare module 'x' { export function f(): number; }\n";
    let umd = format!("export as namespace Foo;\n{decl}");
    let alias = format!("declare namespace N {{ const b: number; }}\nimport a = N.b;\n{decl}");
    for (i, (path, text)) in [
        ("types.d.ts", &umd),
        ("gen/types.d.ts", &umd),
        ("types.d.ts", &alias),
        ("gen/types.d.ts", &alias),
    ]
    .into_iter()
    .enumerate()
    {
        let got = x_after(&format!("ts_r10_47_{i}"), &[(path, text.as_bytes())]);
        assert_eq!(got, x_unknown(), "{path}: {text}");
    }
    // a real import makes a module, whose `declare module` augments
    let module = format!("import a = require('./x');\n{decl}");
    assert_eq!(
        x_after("ts_r10_47_m", &[("gen/types.d.ts", module.as_bytes())]),
        x_resolved()
    );
}

/// Review 10, 48: `checkJs` implies `allowJs` (tsc: `s: number`, TS8017).
#[test]
fn check_js_implies_allow_js() {
    let got = x_after_js(
        "ts_r10_48",
        &[
            (
                "tsconfig.json",
                br#"{"compilerOptions": {"checkJs": true, "paths": {"x": ["./x.ts"]}}}"#,
            ),
            (
                "amb.js",
                b"declare module 'x' { export function f(): number; }\n",
            ),
        ],
    );
    assert_eq!(got, x_unknown());
}

/// Review 10, 49: files tsc takes into a program from outside the root, or by a reference into a package past its
/// declaration files, may declare the module (tsc: `s: number` for each).
#[test]
fn program_files_no_scan_reads_are_unknown() {
    let decl: &[u8] = b"declare module 'x' { export function f(): number; }\n";
    let cases: [&[(&str, &[u8])]; 4] = [
        &[(
            "tsconfig.json",
            br#"{"files": ["main.ts", "x.ts", "../shared/amb.d.ts"], "compilerOptions": {"paths": {"x": ["./x.ts"]}}}"#,
        )],
        &[("ref.ts", b"/// <reference path=\"../shared/amb.d.ts\" />\n")],
        &[
            ("ref.ts", b"/// <reference path=\"./node_modules/lib/types.ts\" />\n"),
            ("node_modules/lib/types.ts", decl),
        ],
        &[(
            "tsconfig.json",
            br#"{"compilerOptions": {"typeRoots": ["../typings"], "types": ["amb"], "paths": {"x": ["./x.ts"]}}}"#,
        )],
    ];
    for (i, extra) in cases.into_iter().enumerate() {
        assert_eq!(
            x_after(&format!("ts_r10_49_{i}"), extra),
            x_unknown(),
            "case {i}"
        );
    }
    // an in-root reference read by the walk
    let got = x_after(
        "ts_r10_49_in",
        &[
            ("ref.ts", b"/// <reference path=\"./types/amb.d.ts\" />\n"),
            ("types/amb.d.ts", b"declare module 'y';\n"),
        ],
    );
    assert_eq!(got, x_resolved());

    // a reference added and removed by updates equals a full build
    let base = tmp("ts_r10_49_update");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}}}"#,
    );
    put(
        &root,
        "x.ts",
        "export function f(): boolean { return true; }\n",
    );
    put(
        &root,
        "main.ts",
        "import { f } from 'x';\nexport const s = f();\n",
    );
    let site = "import { ".len();
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    put(
        &root,
        "ref.ts",
        "/// <reference path=\"../shared/amb.d.ts\" />\n",
    );
    ix.update(&["ref.ts".to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), x_unknown());
    check(&base, &root, &data, "full1");
    std::fs::remove_file(root.join("ref.ts")).unwrap();
    ix.update(&["ref.ts".to_string()]).unwrap();
    assert_eq!(target_of(&data, "main.ts", site), x_resolved());
    check(&base, &root, &data, "full2");
}

/// Review 10, 50: a directory skipped for its name, and a file skipped as binary when read, may declare the module
/// (tsc: `s: number` for each).
#[test]
fn skipped_directories_and_binary_files_may_declare_ambient_modules() {
    let decl = "declare module 'x' { export function f(): number; }\n";
    let binary = format!("{decl}// \0\n");
    assert_eq!(
        x_after("ts_r10_50_bin", &[("types.d.ts", binary.as_bytes())]),
        x_unknown()
    );
    let other = "declare module 'y';\n// \0\n";
    assert_eq!(
        x_after("ts_r10_50_biny", &[("types.d.ts", other.as_bytes())]),
        x_resolved()
    );
    if cfg!(windows) {
        let base = tmp("ts_r10_50_dir");
        let (root, data) = (base.join("root"), base.join("data"));
        put(
            &root,
            "tsconfig.json",
            r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}}}"#,
        );
        put(
            &root,
            "x.ts",
            "export function f(): boolean { return true; }\n",
        );
        put(
            &root,
            "main.ts",
            "import { f } from 'x';\nexport const s = f();\n",
        );
        // a reserved stem: only a verbatim path can make it
        let dir = format!(r"\\?\{}", root.join("aux.gen").display()).replace('/', "\\");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!(r"{dir}\types.d.ts"), decl).unwrap();
        let mut ix = ts_indexer(&root, &data);
        ix.sweep().unwrap();
        assert_eq!(target_of(&data, "main.ts", "import { ".len()), x_unknown());
    }
}

/// Review 10, 51: an 8.3 alias in a link's target may hide a `node_modules` (tsc follows the junction and takes the
/// script `types.ts` there): such a target is unknown.
#[cfg(windows)]
#[test]
fn link_targets_with_short_names_are_unknown() {
    fn junction(link: &Path, target: &str) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let out = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(target.replace('/', "\\"))
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {out:?}");
    }
    let base = tmp("ts_r10_51");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}}}"#,
    );
    put(
        &root,
        "x.ts",
        "export function f(): boolean { return true; }\n",
    );
    put(
        &root,
        "main.ts",
        "import { f } from 'x';\nexport const s = f();\n",
    );
    put(
        &root,
        "node_modules/lib/types.ts",
        "declare module 'x' { export function f(): number; }\n",
    );
    junction(
        &root.join("src/shared"),
        &format!("{}/NODE_M~1/lib", root.display()),
    );
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(target_of(&data, "main.ts", "import { ".len()), x_unknown());
}

/// Review 10, 52: thousands of recorded paths (one-line binary `.js` files, each skipped and recorded) keep a sweep
/// linear: an unchanged sweep over 8,000 takes less than 16 times as long as over 1,000 (linear is about 8 times; the
/// quadratic code review 10 measured, 48 s for 6,000 in a debug build, gave about 30 by its timings). A ratio of sweeps in
/// one run, each the fastest of two, so machine load weighs on both and a passing spike does not count (owner decision
/// 2026-12-06).
#[test]
fn many_recorded_paths_keep_a_sweep_linear() {
    let second_sweep = |n: usize, name: &str| {
        let base = tmp(name);
        let (root, data) = (base.join("root"), base.join("data"));
        for i in 0..n {
            put(&root, &format!("d{}/f{i}.js", i % 60), b"x\0\n");
        }
        let mut ix = ts_indexer(&root, &data);
        ix.sweep().unwrap();
        (0..2)
            .map(|_| {
                let t0 = std::time::Instant::now();
                ix.sweep().unwrap();
                t0.elapsed()
            })
            .min()
            .unwrap()
    };
    let small = second_sweep(1000, "ts_r10_52_small");
    let large = second_sweep(8000, "ts_r10_52");
    eprintln!("unchanged sweep over 1,000 recorded paths: {small:?}; over 8,000: {large:?}");
    assert!(large < small * 16, "{small:?} then {large:?}");
}

/// An indexed file's `declare module` written with whitespace or an escaped keyword tree-sitter does not read (tsc
/// 7.0.2 binds `x` for each; the escapes also report TS1260): the lexer's unknown makes the file's names unknown.
#[test]
fn indexed_declarations_tree_sitter_misreads_are_unknown() {
    let body = " 'x' { export function f(): number; }\n";
    for (i, (path, decl)) in [
        ("types.d.ts", "declare module\u{A0}"),
        ("types.ts", "declare\u{C}module"),
        ("types.d.ts", "declare mod\\u0075le"),
        ("types.ts", "d\\u0065clare module"),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("{decl}{body}");
        let got = x_after(&format!("ts_r10_idx_{i}"), &[(path, text.as_bytes())]);
        assert_eq!(got, x_unknown(), "{path}: {text:?}");
    }
    // a module file's `declare module` augments, whatever else it holds
    let module = format!("export {{}};\nconst r = /'/;\ndeclare module\u{A0}{body}");
    assert_eq!(
        x_after("ts_r10_idx_m", &[("types.ts", module.as_bytes())]),
        x_resolved()
    );
}

/// Review 11, 53 and 54: a comment inside `export as namespace` leaves a script (tsc: `s: number`), and `import` or
/// `export` after `.` is a property name, in an indexed or a scanned file.
#[test]
fn comments_and_property_names_leave_a_script() {
    let decl = "declare module 'x' { export function f(): number; }\n";
    for (i, head) in [
        "export /* c */ as namespace Foo;\n",
        "export // c\nas namespace Foo;\n",
        "declare const o: { import: number };\ndeclare let v: typeof o.import;\n",
        "declare const o: { export: number };\ndeclare let v: typeof o.export;\n",
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("{head}{decl}");
        for path in ["types.d.ts", "gen/types.d.ts"] {
            let name = format!("ts_r11_53_{i}_{}", path.len());
            let got = x_after(&name, &[(path, text.as_bytes())]);
            assert_eq!(got, x_unknown(), "{path}: {text:?}");
        }
    }
    let text = format!("declare const o: {{ import: number }};\nconst w = o?.import;\n{decl}");
    for path in ["types.ts", "gen/types.ts"] {
        let got = x_after(
            &format!("ts_r11_54_{}", path.len()),
            &[(path, text.as_bytes())],
        );
        assert_eq!(got, x_unknown(), "{path}");
    }
}

/// Review 11, 55: tsc loads what module resolution reaches, a `.ts` file in a package or a path outside the root
/// included; a script there may declare `x` (tsc: `s: number`).
#[test]
fn files_resolution_loads_may_declare_ambient_modules() {
    let decl: &[u8] = b"declare module 'x' { export function f(): number; }\n";
    let cases: [&[(&str, &[u8])]; 4] = [
        &[("side.ts", b"import '../shared/amb';\n")],
        &[
            ("side.ts", b"import 'lib';\n"),
            ("node_modules/lib/index.ts", decl),
        ],
        &[
            (
                "node_modules/lib/index.d.ts",
                b"/// <reference path=\"./amb.ts\" />\nexport declare const v: number;\n",
            ),
            ("node_modules/lib/amb.ts", decl),
        ],
        &[("gen/side.ts", b"import '../../shared/amb';\n")],
    ];
    for (i, extra) in cases.into_iter().enumerate() {
        assert_eq!(
            x_after(&format!("ts_r11_55_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
    let inside: &[(&str, &[u8])] = &[("side.ts", b"import './x';\n")];
    assert_eq!(x_after("ts_r11_55_in", inside), x_resolved());
}

/// Review 11, 56: a relative `types` entry, a reference written in another form tsc 7.0.2 reads, or a reference in a
/// scanned file may load a file outside the root (tsc: `s: number`).
#[test]
fn types_and_references_leaving_the_root_are_unknown() {
    let types = r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}, "types": ["../shared/amb"]}}"#;
    let cases: [(&str, &str); 4] = [
        ("tsconfig.json", types),
        (
            "side.ts",
            "///<REFERENCE PATH = \"../shared/amb.d.ts\" />\n",
        ),
        ("side.ts", "/// <reference\tTypes =\t'../shared/amb' />\n"),
        (
            "gen/types.d.ts",
            "/// <reference path=\"../../shared/amb.d.ts\" />\n",
        ),
    ];
    for (i, (path, text)) in cases.into_iter().enumerate() {
        let got = x_after(&format!("ts_r11_56_{i}"), &[(path, text.as_bytes())]);
        assert_eq!(got, x_unknown(), "{path}: {text}");
    }
    let lib: &[(&str, &[u8])] = &[(
        "side.ts",
        b"/// <reference lib=\"es2020\" path=\"../x.d.ts\" />\n",
    )];
    assert_eq!(x_after("ts_r11_56_lib", lib), x_resolved());
}

/// Review 11, 57: tree-sitter's error recovery drops a declaration the lexer reads (tsc: `s: number`).
#[test]
fn ambient_modules_tree_sitter_drops_still_count() {
    let text = "declare let z: number\n@\ndeclare module 'x' { export function f(): number; }\n";
    for path in ["types.ts", "types.d.ts"] {
        let got = x_after(
            &format!("ts_r11_57_{}", path.len()),
            &[(path, text.as_bytes())],
        );
        assert_eq!(got, x_unknown(), "{path}");
    }
}

/// A package's `package.json` (in the root's or an ancestor's `node_modules`) or a config a root config may extend
/// can point resolution out of the root, where a script may declare `x` (tsc 7.0.2: `s: number` for `types`
/// leaving the package, in-root and ancestor); one that does not parse is unknown.
#[test]
fn package_manifests_and_configs_leaving_the_root_are_unknown() {
    let side: (&str, &[u8]) = ("side.ts", b"import 'lib';\n");
    let cases: [&[(&str, &[u8])]; 5] = [
        &[
            side,
            (
                "node_modules/lib/package.json",
                br#"{"name": "lib", "types": "../../../shared/amb.d.ts"}"#,
            ),
        ],
        &[
            side,
            (
                "../node_modules/lib/package.json",
                br#"{"name": "lib", "types": "../../shared/amb.d.ts"}"#,
            ),
        ],
        &[
            side,
            (
                "node_modules/lib/package.json",
                br#"{"name": "lib", "exports": {".": {"types": ["../../../a.d.ts"]}}}"#,
            ),
        ],
        &[side, ("node_modules/lib/package.json", b"{\"name\": ")],
        &[
            (
                "other/tsconfig.json",
                br#"{"extends": "base-cfg/tsconfig.json"}"#,
            ),
            (
                "node_modules/base-cfg/tsconfig.json",
                br#"{"files": ["../../../shared/amb.d.ts"]}"#,
            ),
        ],
    ];
    for (i, extra) in cases.into_iter().enumerate() {
        assert_eq!(
            x_after(&format!("ts_r11_pj_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
    let inside: &[(&str, &[u8])] = &[
        side,
        (
            "node_modules/lib/package.json",
            br#"{"name": "lib", "types": "./index.d.ts", "files": ["../x"]}"#,
        ),
        (
            "node_modules/lib/index.d.ts",
            b"export declare const v: number;\n",
        ),
        (
            "node_modules/lib/data.json",
            br#"{"files": 1, "list": ["../../.."]}"#,
        ),
    ];
    assert_eq!(x_after("ts_r11_pj_in", inside), x_resolved());
}

/// Review 12, 58: tsc binds `module 'x' {…}` without `declare` (`s: number`, with TS1206 for the decorator) where
/// tree-sitter's error recovery drops it.
#[test]
fn ambient_modules_without_declare_count() {
    let decl = "module 'x' { export function f(): number; }\n";
    for (i, (path, head)) in [
        ("types.ts", "@foo\n"),
        ("types.d.ts", "@foo\n"),
        ("types.ts", "let z: number\n@\nfoo\n"),
        ("types.ts", "let z: number\n@foo.bar\n"),
        ("gen/types.ts", "@foo\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("{head}{decl}");
        let got = x_after(&format!("ts_r12_58_{i}"), &[(path, text.as_bytes())]);
        assert_eq!(got, x_unknown(), "{path}: {text:?}");
    }
}

const ALLOW_JS: &str = r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}, "allowJs": true}}"#;

/// Review 12, 59 and 60: under `allowJs` a JavaScript file's `module 'x' {…}` and its references count (tsc 7.0.2:
/// `s: number`); without it they do not.
#[test]
fn javascript_modules_and_references_count_under_allow_js() {
    let module: &[u8] = b"module 'x' { export function f() { return 1; } }\n";
    let path: &[u8] = b"/// <reference path=\"../shared/amb.d.ts\" />\n";
    let types: &[u8] = b"/// <reference types=\"../shared/amb\" />\n";
    for (i, (file, text)) in [
        ("side.js", module),
        ("gen/side.js", module),
        ("side.js", path),
        ("side.js", types),
    ]
    .into_iter()
    .enumerate()
    {
        let with = [("tsconfig.json", ALLOW_JS.as_bytes()), (file, text)];
        assert_eq!(
            x_after_js(&format!("ts_r12_59_{i}"), &with),
            x_unknown(),
            "{file} {i}"
        );
        let without = x_after_js(&format!("ts_r12_59_{i}_off"), &[(file, text)]);
        assert_eq!(without, x_resolved(), "{file} {i} without allowJs");
    }
}

/// Review 12, 61: tsc joins a bare specifier to a `node_modules` and normalises it, so `..` leaves the root when the
/// package has no `exports` (tsc 7.0.2 lists `shared/amb.ts`: `s: number`, with TS5011).
#[test]
fn bare_specifiers_with_parent_segments_leave_the_root() {
    let lib: (&str, &[u8]) = ("node_modules/lib/index.d.ts", b"export {};\n");
    let up: &[u8] = b"import 'lib/../../../shared/amb';\n";
    let cases: [&[(&str, &[u8])]; 3] = [
        &[lib, ("side.ts", up)],
        &[
            lib,
            ("side.ts", b"import 'lib\\..\\..\\..\\shared\\amb';\n"),
        ],
        &[
            ("node_modules/lib/index.d.ts", up),
            ("side.ts", b"import 'lib';\n"),
        ],
    ];
    for (i, extra) in cases.into_iter().enumerate() {
        assert_eq!(
            x_after(&format!("ts_r12_61_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
}

/// Review 12, 62: the reference and specifier searches are linear: a 1 MiB line of `/` (indexed or in a package)
/// and of `import/*` (in a package) each sweep in seconds (91 s, 95 s and about 15 s before, in a release build).
#[test]
fn long_lines_sweep_in_linear_time() {
    let slashes = "/".repeat(1 << 20);
    let imports = "import/*".repeat(1 << 17);
    for (i, (path, text)) in [
        ("big.ts", &slashes),
        ("node_modules/lib/a.d.ts", &slashes),
        ("node_modules/lib/a.d.ts", &imports),
    ]
    .into_iter()
    .enumerate()
    {
        let start = std::time::Instant::now();
        x_after(&format!("ts_r12_62_{i}"), &[(path, text.as_bytes())]);
        let took = start.elapsed();
        assert!(
            took < std::time::Duration::from_secs(20),
            "{path} {i}: {took:?}"
        );
    }
}

/// Review 13, 63: a search that began inside a character skipped what followed a comment (tsc 7.0.2: `s: number`
/// for each; `/*e*/` in place of `/*é*/` was already unknown).
#[test]
fn searches_past_non_ascii_comments_still_see_what_follows() {
    let js =
        "const t = \"module //\"; module /* */ 'x' { export function f() { return 1; } }\n/*é*/\n";
    let dts = "declare const t: \"module //\"; declare module /* */ 'x' { export function f(): number; }\n/*é*/\n";
    let ts = "const t = \"import //\"; import /* */ '../shared/amb';\n/*é*/\n";
    let pkg = "declare const t: \"import //\"; import /* */ '../../../shared/amb';\n/*é*/\n";
    let allow: (&str, &[u8]) = ("tsconfig.json", ALLOW_JS.as_bytes());
    let cases: [&[(&str, &[u8])]; 5] = [
        &[allow, ("side.js", js.as_bytes())],
        &[allow, ("gen/side.js", js.as_bytes())],
        &[("gen/types.d.ts", dts.as_bytes())],
        &[("side.ts", ts.as_bytes())],
        &[
            ("node_modules/lib/index.d.ts", pkg.as_bytes()),
            ("side.ts", b"import 'lib';\n"),
        ],
    ];
    for (i, extra) in cases.into_iter().enumerate() {
        assert_eq!(
            x_after_js(&format!("ts_r13_63_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
}

/// Review 13, 64: tsc ends a line comment at CR, U+2028 and U+2029 too, and reads other whitespace (VT, NBSP)
/// between a keyword and its specifier (tsc 7.0.2 lists `shared/amb.ts`: `s: number`).
#[test]
fn specifiers_past_other_whitespace_and_line_ends_are_seen() {
    let heads = [
        "import // c\r",
        "import // c\u{2028}",
        "import\u{A0}",
        "import\u{B}",
        "export * from\u{A0}",
        "import\u{85}",
        "import\u{200B}",
        "import\u{3000}",
    ];
    for (i, head) in heads.into_iter().enumerate() {
        for (path, up) in [("side.ts", "../"), ("gen/side.ts", "../../")] {
            let text = format!("{head}'{up}shared/amb';\n");
            let got = x_after_js(
                &format!("ts_r13_64_{i}_{}", path.len()),
                &[(path, text.as_bytes())],
            );
            assert_eq!(got, x_unknown(), "{path}: {text:?}");
        }
        let pkg = format!("{head}'../../../shared/amb';\n");
        let extra: [(&str, &[u8]); 2] = [
            ("node_modules/lib/index.d.ts", pkg.as_bytes()),
            ("side.ts", b"import 'lib';\n"),
        ];
        assert_eq!(
            x_after_js(&format!("ts_r13_64_{i}_pkg"), &extra),
            x_unknown(),
            "{pkg:?}"
        );
    }
    let js: [(&str, &[u8]); 2] = [
        ("tsconfig.json", ALLOW_JS.as_bytes()),
        ("side.js", b"require( // c\r'../shared/amb');\n"),
    ];
    assert_eq!(x_after_js("ts_r13_64_js", &js), x_unknown());
    // after a character tsc rejects (TS1127) it reads no specifier
    for (i, head) in ["import\u{2019}", "import\u{BD}", "import\u{1}"]
        .into_iter()
        .enumerate()
    {
        let text = format!("{head}'../shared/amb';\n");
        let got = x_after_js(
            &format!("ts_r13_64_no_{i}"),
            &[("side.ts", text.as_bytes())],
        );
        assert_eq!(got, x_resolved(), "{text:?}");
    }
}

/// Review 13, 66: tsc joins a `types` name and a `jsxImportSource` to `node_modules` (or `node_modules/@types`) and
/// normalises it, so `..` leaves the root there too (tsc 7.0.2 lists the outside file: `s: number`).
#[test]
fn bare_names_tsc_joins_with_parent_segments_leave_the_root() {
    let lib: (&str, &[u8]) = ("node_modules/lib/index.d.ts", b"export {};\n");
    let config = |extra: &str| {
        format!(r#"{{"compilerOptions": {{"paths": {{"x": ["./x.ts"]}}, {extra}}}}}"#)
    };
    let types = config(r#""types": ["lib/../../../shared/amb"]"#);
    let jsx = config(r#""jsx": "react-jsx", "jsxImportSource": "lib/../../../shared""#);
    let cases: [Vec<(&str, &[u8])>; 6] = [
        vec![
            lib,
            (
                "side.ts",
                b"/// <reference types=\"lib/../../../shared/amb\" />\n",
            ),
        ],
        vec![
            ("node_modules/@types/other/index.d.ts", b"export {};\n"),
            (
                "side.ts",
                b"/// <reference types=\"lib/../../../../shared/amb\" />\n",
            ),
        ],
        vec![lib, ("tsconfig.json", types.as_bytes())],
        vec![lib, ("tsconfig.json", jsx.as_bytes())],
        vec![
            lib,
            (
                "v.tsx",
                b"/** @jsxImportSource lib/../../../shared */\nexport const v = <div />;\n",
            ),
        ],
        vec![
            lib,
            (
                "gen/types.d.ts",
                b"/// <reference types=\"lib/../../../shared/amb\" />\n",
            ),
        ],
    ];
    for (i, extra) in cases.iter().enumerate() {
        assert_eq!(
            x_after(&format!("ts_r13_66_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
}

/// Review 13, 65: queries that return into what a skip passed over stay linear: 1 MiB of `module/* ` or
/// `import/* `, indexed or in a package, sweeps in seconds (18.2 s and more before, in a release build).
#[test]
fn comment_skips_that_return_stay_linear() {
    for (i, (path, word)) in [
        ("big.ts", "module"),
        ("big.ts", "import"),
        ("node_modules/lib/a.d.ts", "module"),
        ("node_modules/lib/a.d.ts", "import"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut text = format!("{word}/* ").repeat((1 << 20) / 9);
        text.push_str("*/ /* */\n");
        let start = std::time::Instant::now();
        x_after(&format!("ts_r13_65_{i}"), &[(path, text.as_bytes())]);
        let took = start.elapsed();
        assert!(
            took < std::time::Duration::from_secs(5),
            "{path} {word}: {took:?}"
        );
    }
}

/// Review 14, 67 and 68: tsc resolves a relative `types` name from the config a program opens with (or each
/// `typeRoots` entry), and a `jsxImportSource` from each JSX file, not from where it is written (tsc 7.0.2 lists
/// the outside file: `s: number`).
#[test]
fn names_tsc_resolves_from_other_bases_are_checked_from_the_root() {
    let ext =
        r#"{"extends": "./cfg/sub/base.json", "compilerOptions": {"paths": {"x": ["./x.ts"]}}}"#;
    let roots = r#"{"compilerOptions": {"paths": {"x": ["./x.ts"]}, "typeRoots": ["./t"]}}"#;
    let refs: &[u8] = b"/// <reference types=\"../../shared/amb\" />\n";
    let cases: [Vec<(&str, &[u8])>; 4] = [
        vec![
            ("tsconfig.json", ext.as_bytes()),
            (
                "cfg/sub/base.json",
                br#"{"compilerOptions": {"types": ["../shared/amb"]}}"#,
            ),
        ],
        vec![
            ("tsconfig.json", ext.as_bytes()),
            (
                "cfg/sub/base.json",
                br#"{"compilerOptions": {"jsx": "react-jsx", "jsxImportSource": "../shared"}}"#,
            ),
            ("v.tsx", b"export const v = <div />;\n"),
        ],
        vec![
            ("tsconfig.json", roots.as_bytes()),
            ("t/keep.d.ts", b"export {};\n"),
            ("a/b/side.ts", refs),
        ],
        vec![
            ("tsconfig.json", roots.as_bytes()),
            ("t/keep.d.ts", b"export {};\n"),
            ("gen/b/side.ts", refs),
        ],
    ];
    for (i, extra) in cases.iter().enumerate() {
        assert_eq!(
            x_after(&format!("ts_r14_67_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
}

/// Review 14, 69: tsc 7.0.2 reads a specifier in `import.defer(…)`, `import<…>(…)` and `require?.(…)`, comments
/// around the tokens included (`s: number`); after `import.meta` or `require.resolve` it reads none.
#[test]
fn other_import_and_require_forms_are_unknown() {
    let allow: (&str, &[u8]) = ("tsconfig.json", ALLOW_JS.as_bytes());
    let cases: [Vec<(&str, &[u8])>; 7] = [
        vec![("side.ts", b"import.defer('../shared/amb');\n")],
        vec![(
            "side.ts",
            b"import /*c*/ . /*c*/ defer /*c*/ ('../shared/amb');\n",
        )],
        vec![("side.ts", b"import<any>('../shared/amb');\n")],
        vec![("gen/side.ts", b"import.defer('../../shared/amb');\n")],
        vec![
            (
                "node_modules/lib/index.d.ts",
                b"import.defer('../../../shared/amb');\n",
            ),
            ("side.ts", b"import 'lib';\n"),
        ],
        vec![allow, ("side.js", b"require?.('../shared/amb');\n")],
        vec![
            allow,
            ("side.js", b"require /*c*/ ?. /*c*/ ('../shared/amb');\n"),
        ],
    ];
    for (i, extra) in cases.iter().enumerate() {
        assert_eq!(
            x_after_js(&format!("ts_r14_69_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
    let none: &[(&str, &[u8])] = &[(
        "a/side.ts",
        b"import '../x';\nexport const u = import.meta.url;\nexport const r = require.resolve('../x');\n",
    )];
    assert_eq!(x_after_js("ts_r14_69_none", none), x_resolved());
}

/// Review 16, 72: in a JSDoc type tsc 7.0.2 skips the `*` that starts a line, so an `import(…)` type continued on the
/// next line names its module (`s: number`, and no syntax error, even under `checkJs`).
#[test]
fn a_jsdoc_type_continued_on_the_next_line_is_read() {
    let allow: (&str, &[u8]) = ("tsconfig.json", ALLOW_JS.as_bytes());
    let cases: [Vec<(&str, &[u8])>; 4] = [
        vec![
            allow,
            (
                "side.js",
                b"/**\n * @type {import(\n *   '../shared/amb').T}\n */\nexport let t;\n",
            ),
        ],
        vec![
            allow,
            (
                "side.js",
                b"/**\r\n * @type {import(\r\n *   '../shared/amb').T}\r\n */\r\nexport let t;\r\n",
            ),
        ],
        vec![
            allow,
            (
                "side.js",
                b"/**\n * @param {import\n * ('../shared/amb').T} t\n */\nexport function f(t) {}\n",
            ),
        ],
        vec![
            allow,
            (
                "gen/side.js",
                b"/**\n * @type {import(\n *   '../../shared/amb').T}\n */\nexport let t;\n",
            ),
        ],
    ];
    for (i, extra) in cases.iter().enumerate() {
        assert_eq!(
            x_after_js(&format!("ts_r16_72_{i}"), extra),
            x_unknown(),
            "{i}"
        );
    }
}

/// After `import` or `require`, a token tsc 7.0.2 was not shown to read no specifier after is unknown in a text that
/// may name a path out of the root, and nothing elsewhere.
#[test]
fn unlisted_tokens_after_import_and_require_are_unknown_when_gated() {
    for (i, token) in ["import@", "require[", "import#"].into_iter().enumerate() {
        let gated = format!("import '../x';\n// {token} c\n");
        let got = x_after(
            &format!("ts_r14_tok_{i}"),
            &[("a/side.ts", gated.as_bytes())],
        );
        assert_eq!(got, x_unknown(), "{gated:?}");
        let plain = format!("export const a = 1;\n// {token} c\n");
        let got = x_after(
            &format!("ts_r14_tok_{i}_plain"),
            &[("a/side.ts", plain.as_bytes())],
        );
        assert_eq!(got, x_resolved(), "{plain:?}");
    }
}

/// Import aliases that name themselves, alone or in pairs, end as cut lookups (tsc 7.0.2: TS2303).
#[test]
fn an_import_alias_that_names_itself_is_not_proven() {
    let g = Graph::new(
        "ts_alias_cycle",
        &[
            ("a.ts", "export {};\nimport z = z.hi;\nz();\n"),
            (
                "b.ts",
                "export {};\nimport A = B.x;\nimport B = A.y;\nA();\n",
            ),
        ],
    );
    let cut = Some("ambiguous_name");
    g.is(("a.ts", "^z();"), "unresolved", cut, &[]);
    g.is(("b.ts", "^A();"), "unresolved", cut, &[]);
}

/// `export =` of a `require` alias that leads back to itself (tsc 7.0.2: TS2303).
#[test]
fn a_cycle_of_export_assignments_is_not_proven() {
    let g = Graph::new(
        "ts_export_assignment_cycle",
        &[
            ("a.ts", "import b = require(\"./b\");\nexport = b;\n"),
            ("b.ts", "import a = require(\"./a\");\nexport = a;\n"),
            ("c.ts", "import c = require(\"./a\");\nc();\n"),
        ],
    );
    g.is(("c.ts", "^c();"), "unresolved", Some("ambiguous_name"), &[]);
}

/// Resolving a class's base can ask for the classes that extend a type, which is what resolving that base is part of
/// building: the base is then not followed (tsc 7.0.2 rejects `v.run` as a base: TS2503).
#[test]
fn a_base_named_through_a_typed_member_does_not_rebuild_the_subtypes() {
    let a = "export interface I { run(): void }\nexport declare const v: I;\n";
    let b = "import { v, I } from \"./a\";\nimport X = v.run;\nclass D extends X { run() {} }\n\
             declare const i: I;\ni.run();\n";
    let g = Graph::new("ts_subtypes_cycle", &[("a.ts", a), ("b.ts", b)]);
    // `D` may extend anything, so its `run` is a candidate beside the interface's own
    g.is(
        ("b.ts", "i.^run();"),
        "candidate",
        Some("ambiguous_name"),
        &[("a.ts", "^run(): void"), ("b.ts", "^run() {}")],
    );
    let base = tmp("ts_subtypes_cycle_update");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "a.ts", a);
    put(&root, "b.ts", "export {};\n");
    let mut ix = ts_indexer(&root, &data);
    ix.sweep().unwrap();
    put(&root, "b.ts", b);
    ix.sweep().unwrap();
    drop(ix);
    assert_eq!(dump(&data), ts_full_dump(&root, &base.join("full")));
}

/// Chains of aliases longer than the nesting bound are cut, not followed until the stack ends.
#[test]
fn long_alias_chains_are_cut() {
    let mut aliases =
        "namespace N { export namespace M { export function f() {} } }\nimport a0 = N.M;\n"
            .to_string();
    for i in 1..=5000 {
        aliases += &format!("import a{i} = a{};\n", i - 1);
    }
    aliases += "a3.f();\na5000.f();\n";
    let mut files = vec![("chain.ts".to_string(), aliases)];
    for i in 0..600 {
        files.push((
            format!("e{i}.ts"),
            format!("import x = require(\"./e{}\");\nexport = x;\n", i + 1),
        ));
    }
    files.push(("e600.ts".into(), "function g() {}\nexport = g;\n".into()));
    files.push((
        "use.ts".into(),
        "import near = require(\"./e597\");\nimport far = require(\"./e0\");\nnear();\nfar();\n"
            .into(),
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let g = Graph::new("ts_long_alias_chains", &files);
    let cut = Some("ambiguous_name");
    g.resolves(("chain.ts", "a3.^f();"), ("chain.ts", "^f() {}"));
    g.is(("chain.ts", "a5000.^f();"), "unresolved", cut, &[]);
    g.resolves(("use.ts", "^near();"), ("e600.ts", "^g() {}"));
    g.is(("use.ts", "^far();"), "unresolved", cut, &[]);
}

/// A JSON file's text is its owner's: scripts, server definitions and the credentials in them. Neither an answer nor the
/// store holds more of it than the fields resolution reads.
#[test]
fn configuration_text_is_neither_answered_nor_stored() {
    let g = Graph::new(
        "ts_config_text",
        &[
            (
                "package.json",
                r##"{"name": "app", "scripts": {"deploy": "PLACEHOLDER_SCRIPT"}, "imports": {"#a": "./a.ts"}}"##,
            ),
            (
                ".mcp.json",
                r#"{"mcpServers": {"s": {"command": "x", "env": {"TOKEN": "PLACEHOLDER_TOKEN"}}}}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"zzz": ["./a.ts"]}}, "note": "PLACEHOLDER_NOTE"}"#,
            ),
            ("tsconfig.broken.json", r#"{"note": "PLACEHOLDER_BROKEN""#),
            (".gitignore", "PLACEHOLDER_IGNORED/\n"),
            ("a.ts", "export function f(): 2 {\n    return 2;\n}\n"),
            (
                "main.ts",
                "import { f } from 'zzz';\nexport const r = f();\n",
            ),
        ],
    );
    let mut reader = Reader::open(&g.data).unwrap();
    for query in [
        "package.json",
        ".mcp.json",
        "tsconfig.json",
        "tsconfig.broken.json",
        ".gitignore",
    ] {
        let answer = reader
            .read(|c| {
                provemap_engine::query::page(
                    c,
                    "explore",
                    &serde_json::json!({ "query": query }),
                    0,
                    20,
                )
            })
            .unwrap()
            .value;
        let items = answer["items"].as_array().unwrap();
        assert!(items.iter().any(|i| i["kind"] == "config"), "{answer}");
        for i in items.iter().filter(|i| i["kind"] == "config") {
            assert!(i["signature"].is_null(), "{i}");
        }
        assert!(!answer.to_string().contains("PLACEHOLDER"), "{answer}");
    }
    let stored: Vec<String> = reader
        .read(|c| {
            Ok(
                c.prepare("SELECT path FROM symbols WHERE signature LIKE '%PLACEHOLDER%'")?
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<_, _>>()?,
            )
        })
        .unwrap()
        .value;
    // the walk's rules are data resolution reads; they are stored, never answered
    assert_eq!(stored, [".gitignore"]);
    // what resolution reads is still there
    let edge = g.try_edge("main.ts", "r = ^f()").unwrap();
    assert_eq!(edge.0, "resolved", "{edge:?}");
}

#[test]
fn a_change_reaches_the_importers_of_what_it_changes_and_no_other_site() {
    let lib = |body: &str, tail: &str| {
        format!("export function a() {{}}\nexport function b() {{\n{body}  return 1;\n}}\n{tail}")
    };
    // each importer also has a site of its own, `h()`, that only a reach of the whole file loads
    let importer =
        |import: &str| format!("{import}\nexport function q() {{ h(); }}\nfunction h() {{}}\n");
    let mut u = Updated::new(
        "ts_narrow_reach",
        &[
            ("lib.ts", &lib("", "")),
            ("barrel.ts", "export * from './lib';\n"),
            (
                "named.ts",
                &importer("import { a as x } from './barrel';\nx();"),
            ),
            (
                "wants.ts",
                &importer("import { c as y } from './barrel';\ny();"),
            ),
            (
                "space.ts",
                &importer("import * as ns from './lib';\nns.c();"),
            ),
            ("far.ts", "export function f() { g(); }\nfunction g() {}\n"),
        ],
    );
    // a local, a parameter and a moved definition are seen by their own file only
    let before = u.loaded(&["lib.ts"], "lib.ts");
    let local = lib("  const zz = 1;\n", "");
    assert_eq!(u.step("local", &[("lib.ts", Some(&local))]), before);
    // a new export reaches the importers of its name and of every name, not the other importers
    let expected = u.loaded(&["lib.ts", "wants.ts", "space.ts"], "lib.ts");
    let export = lib("", "export function c() {}\n");
    assert_eq!(u.step("export", &[("lib.ts", Some(&export))]), expected);
}

/// Each way a file reaches another, each changed and changed back; the sites write other names than the change does,
/// so that rule 2 does not reach them.
#[test]
fn every_way_a_file_reaches_another_equals_a_full_build() {
    let x = "export function x() {}\n";
    let z = "export function z() {}\n";
    let both = "export function x() {}\nexport function z() {}\n";
    let call = |spec: &str| format!("import {{ x as y }} from '{spec}';\ny();\n");
    let mut u = Updated::new(
        "ts_every_way",
        &[
            (
                "package.json",
                r##"{"name": "app", "type": "module", "exports": {"./own": "./own.ts"}, "imports": {"#in": "./hash.ts"}}"##,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"paths": {"@p/*": ["./paths/*"]}}}"#,
            ),
            ("plain.ts", x),
            ("plain-user.ts", &call("./plain")),
            ("chain-end.ts", x),
            ("chain-mid.ts", "export { x as mid } from './chain-end';\n"),
            (
                "chain-user.ts",
                "import { mid as y } from './chain-mid';\ny();\n",
            ),
            ("star-end.ts", x),
            ("star-mid.ts", "export * from './star-end';\n"),
            ("star-user.ts", &call("./star-mid")),
            ("local-end.ts", x),
            (
                "local-mid.ts",
                "import { x } from './local-end';\nexport { x as mid };\n",
            ),
            (
                "local-user.ts",
                "import { mid as y } from './local-mid';\ny();\n",
            ),
            ("ns-mid.ts", "export * as ns from './plain';\n"),
            (
                "ns-user.ts",
                "import { ns as n } from './ns-mid';\nn.x();\n",
            ),
            ("paths/p.ts", x),
            ("paths-user.ts", &call("@p/p")),
            ("own.ts", x),
            ("own-user.ts", &call("app/own")),
            ("hash.ts", x),
            ("hash-user.ts", &call("#in")),
            ("assigned.ts", "function x() {}\nexport = x;\n"),
            (
                "require-user.ts",
                "import y = require('./assigned');\ny();\n",
            ),
            ("default.ts", "export default function x() {}\n"),
            ("default-user.ts", "import y from './default';\ny();\n"),
            ("dir/index.ts", x),
            ("shadow-user.ts", &call("./dir")),
        ],
    );
    u.step("removed", &[("plain.ts", None)]);
    for (what, path, text) in [
        ("added", "plain.ts", x),
        ("renamed", "plain.ts", z),
        ("renamed-back", "plain.ts", x),
        ("chain-end", "chain-end.ts", z),
        ("chain-back", "chain-end.ts", x),
        (
            "chain-mid",
            "chain-mid.ts",
            "export { x as other } from './chain-end';\n",
        ),
        (
            "chain-mid-back",
            "chain-mid.ts",
            "export { x as mid } from './chain-end';\n",
        ),
        ("star-removed", "star-end.ts", z),
        ("star-added", "star-end.ts", both),
        ("star-gone", "star-mid.ts", "export * from './nowhere';\n"),
        ("star-back", "star-mid.ts", "export * from './star-end';\n"),
        ("local-removed", "local-end.ts", z),
        ("local-added", "local-end.ts", x),
        ("paths", "paths/p.ts", z),
        ("self-name", "own.ts", z),
        ("imports-map", "hash.ts", z),
        (
            "require",
            "assigned.ts",
            "function w() {}\nfunction x() {}\nexport = w;\n",
        ),
        ("default", "default.ts", "export function x() {}\n"),
    ] {
        u.step(what, &[(path, Some(text))]);
    }
    // a file added beside a directory takes the specifier
    u.step("shadowed", &[("dir.ts", Some(x))]);
    u.step("unshadowed", &[("dir.ts", None)]);
}

#[test]
fn types_and_heritage_carry_a_change_past_the_names_and_the_imports() {
    // a type reaches `w.hi` through a module that does not re-export it
    let types = |heritage: &str| {
        format!("export class Base {{ hi() {{}} }}\nexport class T{heritage} {{}}\n")
    };
    // `this.hook()` sees the redeclarations of subclasses it does not import
    let sub = |heritage: &str, member: &str| {
        format!("import {{ Base }} from './barrel';\nexport class Sub{heritage} {{ {member} }}\n")
    };
    let barrel = "export { Base } from './base';\n";
    let imp = |heritage: &str| {
        format!("import {{ I }} from './iface';\nexport class C{heritage} {{ hook() {{}} }}\n")
    };
    let guard = |member: &str| {
        format!(
            "import {{ Probe }} from './narrow';\nexport class Guard extends Probe {{ {member} }}\n"
        )
    };
    // a local's type that an export clause gives away
    let given = |t: &str| {
        format!("import {{ A, B }} from './two';\nconst v: {t} = null!;\nexport {{ v as w }};\n")
    };
    let mut u = Updated::new(
        "ts_types_and_heritage",
        &[
            ("types.ts", &types(" extends Base")),
            (
                "mid.ts",
                "import { T as U } from './types';\nexport const v: U = null!;\n",
            ),
            ("far.ts", "import { v as w } from './mid';\nw.hi();\n"),
            (
                "base.ts",
                "export class Base {\n  run() { this.hook(); }\n  hook() {}\n}\n",
            ),
            ("other.ts", "export class Other {}\n"),
            ("barrel.ts", barrel),
            ("sub.ts", &sub(" extends Base", "hook() {}")),
            ("iface.ts", "export interface I { hook(): void }\n"),
            // an imported value a member call may narrow, whose class a subclass elsewhere redeclares the call of
            (
                "narrow.ts",
                "export class Probe { is(): boolean { return true; } hi() {} }\nexport const probe: Probe = null!;\n",
            ),
            (
                "narrow-user.ts",
                "import { probe } from './narrow';\nif (probe.is()) probe.hi();\n",
            ),
            ("guard.ts", &guard("")),
            (
                "iface-user.ts",
                "import { I } from './iface';\nexport function f(i: I) { i.hook(); }\n",
            ),
            ("impl.ts", &imp("")),
            (
                "two.ts",
                "export class A { hi() {} }\nexport class B { hi() {} }\n",
            ),
            ("given.ts", &given("A")),
            (
                "given-user.ts",
                "import { w as q } from './given';\nq.hi();\n",
            ),
            // a chain into a typed member, which only an import alias can write under another name
            (
                "alias.ts",
                "import { holder } from './held';\nimport X = holder.run;\nX();\n",
            ),
            (
                "held.ts",
                "export class Held { run() {} }\nexport const holder: Held = null!;\n",
            ),
            (
                "heir.ts",
                "import { Held } from './held';\nexport class Heir extends Held {}\n",
            ),
        ],
    );
    for (what, path, text) in [
        ("type-base-gone", "types.ts", types("")),
        ("type-base-back", "types.ts", types(" extends Base")),
        ("subclass-gone", "sub.ts", sub("", "hook() {}")),
        ("subclass-back", "sub.ts", sub(" extends Base", "hook() {}")),
        ("member-gone", "sub.ts", sub(" extends Base", "")),
        ("member-back", "sub.ts", sub(" extends Base", "hook() {}")),
        (
            "barrel-other",
            "barrel.ts",
            "export { Other as Base } from './other';\n".into(),
        ),
        ("barrel-back", "barrel.ts", barrel.into()),
        ("implements", "impl.ts", imp(" implements I")),
        ("implements-gone", "impl.ts", imp("")),
        ("given-other", "given.ts", given("B")),
        (
            "guard",
            "guard.ts",
            guard("is(): this is Guard { return true; }"),
        ),
        ("guard-gone", "guard.ts", guard("")),
        (
            "alias-redeclared",
            "heir.ts",
            "import { Held } from './held';\nexport class Heir extends Held { run() {} }\n".into(),
        ),
    ] {
        u.step(what, &[(path, Some(&text))]);
    }
}

#[test]
fn global_ambient_and_merged_declarations_equal_a_full_build() {
    // a script's class that an interface anywhere else may merge with
    let script = "class C {\n  run() { this.m(); }\n  m() {}\n}\n";
    let global = |t: &str| {
        format!(
            "import {{ {t} as U }} from './two';\nimport {{ P }} from './pick';\n\
             declare global {{ var g: U; var p: P }}\nexport {{}};\n"
        )
    };
    let ambient =
        |name: &str| format!("declare module 'lib' {{ export function {name}(): void; }}\n");
    let pick = |base: &str| {
        format!("import {{ A, B }} from './two';\nexport class P extends {base} {{}}\n")
    };
    // a namespace an augmentation of a barrel may add to
    let inside = "export namespace N { export function f() {} f(); }\n";
    let mut u = Updated::new(
        "ts_global_ambient",
        &[
            ("script.ts", script),
            ("iface.ts", "export interface Other {}\n"),
            (
                "two.ts",
                "export class A { hi() {} }\nexport class B { hi() {} }\n",
            ),
            ("global.ts", &global("A")),
            ("global-user.ts", "export {};\ng.hi();\np.hi();\n"),
            // a global declaration of another file's type: that file's change reaches every site
            ("pick.ts", &pick("A")),
            ("decl.d.ts", &ambient("x")),
            ("lib-user.ts", "import { x as y } from 'lib';\ny();\n"),
            ("inside.ts", inside),
            ("aug-barrel.ts", "export * from './inside';\n"),
            (
                "aug.ts",
                "declare module './aug-barrel' { interface Z {} }\nexport {};\n",
            ),
        ],
    );
    for (what, path, text) in [
        ("merged", "iface.ts", "export interface C {}\n".to_string()),
        ("unmerged", "iface.ts", "export interface Other {}\n".into()),
        ("global-type", "global.ts", global("B")),
        ("global-type-elsewhere", "pick.ts", pick("B")),
        ("ambient-renamed", "decl.d.ts", ambient("z")),
        ("ambient-back", "decl.d.ts", ambient("x")),
        (
            "augmentation-away",
            "aug-barrel.ts",
            "export * from './two';\n".into(),
        ),
        (
            "augmentation-back",
            "aug-barrel.ts",
            "export * from './inside';\n".into(),
        ),
        (
            "script-global",
            "script.ts",
            format!("{script}function g2() {{}}\n"),
        ),
        (
            "broken-export",
            "two.ts",
            "export class A { hi() {} }\nexport class B { hi() {} }\nconst = ;\n".into(),
        ),
    ] {
        u.step(what, &[(path, Some(&text))]);
    }
}

#[test]
fn a_javascript_file_reaches_typescript_only_through_what_it_reads_of_it() {
    let base = tmp("ts_narrow_javascript");
    let (root, data) = (base.join("root"), base.join("data"));
    let js = |local: &str, declares: &str| format!("function f() {{ {local} }}\n{declares}");
    put(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions": {"allowJs": true}}"#,
    );
    put(&root, "lib.ts", "export function x() {}\n");
    put(
        &root,
        "user.ts",
        "import { x } from 'name';\nimport { x as y } from './lib';\ny();\n",
    );
    put(&root, "a.js", js("", ""));
    let mut ix = indexer_with(&root, &data, ts_js_dispatch());
    ix.sweep().unwrap();
    let ts = |report: &provemap_engine::index::Report| {
        report.resolved_by_partition.get("typescript").copied()
    };
    put(&root, "a.js", js("const zz = 1;", ""));
    let report = ix.update(&["a.js".to_string()]).unwrap();
    assert_eq!(ts(&report), None, "local");
    check_js(&base, &root, &data, "local");
    for (step, text) in [
        (
            "declares",
            js("", "declare module 'name' {}\n").into_bytes(),
        ),
        ("declares-nothing", js("", "").into_bytes()),
        // neither UTF-8 nor marked as UTF-16: not read, so it may declare any module
        ("unread", b"// \xe9\n".to_vec()),
        ("read", js("", "").into_bytes()),
    ] {
        put(&root, "a.js", text);
        let report = ix.update(&["a.js".to_string()]).unwrap();
        assert!(ts(&report).is_some(), "{step}");
        check_js(&base, &root, &data, step);
    }
}

fn imports_f(spec: &str) -> String {
    format!("import {{ f }} from '{spec}';\nexport const r = f();\n")
}

/// Review 5, B1: the stored configuration is the one tsc reads: a later duplicate key wins, and an integer too large
/// for `simd-json` does not make the file unreadable (targets from tsc 7.0.2 `--traceResolution`).
#[test]
fn a_duplicate_key_or_a_huge_integer_resolves_as_tsc_does() {
    let big = "123456789012345678901234567890";
    let cases = [
        (
            "#a",
            "package.json",
            r##"{"name":"app","imports":{"#a":"./a.ts"},"imports":{"#a":"./b.ts"}}"##.to_string(),
            "b.ts",
        ),
        (
            "./lib",
            "lib/package.json",
            r#"{"types":"./a.ts","types":"./b.ts"}"#.to_string(),
            "lib/b.ts",
        ),
        (
            "#a",
            "package.json",
            format!(r##"{{"name":"app","n":{big},"imports":{{"#a":"./a.ts"}}}}"##),
            "a.ts",
        ),
        (
            "./lib",
            "lib/package.json",
            format!(r#"{{"n":{big},"types":"./a.ts"}}"#),
            "lib/a.ts",
        ),
    ];
    for (i, (spec, manifest, text, target)) in cases.into_iter().enumerate() {
        let dir = manifest.strip_suffix("package.json").unwrap();
        let (a, b) = (format!("{dir}a.ts"), format!("{dir}b.ts"));
        let g = Graph::new(
            &format!("ts_review5_b1_{i}"),
            &[
                ("tsconfig.json", "{}"),
                (manifest, &text),
                (&a, ONE),
                (&b, TWO),
                ("main.ts", &imports_f(spec)),
            ],
        );
        g.resolves(("main.ts", "r = ^f()"), (target, "function ^f"));
    }
}

/// Review 5, S1: a `package.json` provemap cannot read (nesting past `serde_json`'s limit, a lone surrogate) leaves
/// what its specifiers name unknown: not a missing or an external module.
#[test]
fn a_manifest_that_cannot_be_read_is_unknown_not_missing() {
    let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
    for (i, extra) in [deep.as_str(), r#""\ud800""#].into_iter().enumerate() {
        for (j, (spec, manifest, field)) in [
            ("./lib", "lib/package.json", r#""types":"./a.ts""#),
            ("#a", "package.json", r##""imports":{"#a":"./lib/a.ts"}"##),
        ]
        .into_iter()
        .enumerate()
        {
            let text = format!(r#"{{{field},"x":{extra}}}"#);
            for (k, config) in [None, Some(("tsconfig.json", "{}"))]
                .into_iter()
                .enumerate()
            {
                let main = imports_f(spec);
                let mut files = vec![
                    (manifest, text.as_str()),
                    ("lib/a.ts", ONE),
                    (
                        "lib/use.ts",
                        "import { f } from './a';\nexport const q = f();\n",
                    ),
                    ("main.ts", &main),
                ];
                files.extend(config);
                let g = Graph::new(&format!("ts_review5_s1_{i}{j}{k}"), &files);
                g.is(
                    ("main.ts", "r = ^f()"),
                    "unresolved",
                    Some("cfg_unknown"),
                    &[],
                );
                // an import that reads no field of the manifest is resolved
                g.resolves(("lib/use.ts", "q = ^f()"), ("lib/a.ts", "function ^f"));
            }
        }
    }
}

/// Review 5, S2: each field of a configuration that resolution reads is stored; without it one of these imports, or
/// another test of this file, answers differently.
#[test]
fn a_stored_configuration_keeps_what_resolution_reads() {
    // the entry a `package.json` names for its directory, over its `index`
    for field in ["types", "typings"] {
        let g = Graph::new(
            &format!("ts_review5_s2_{field}"),
            &[
                ("tsconfig.json", "{}"),
                ("lib/package.json", &format!(r#"{{"{field}":"./a.ts"}}"#)),
                ("lib/a.ts", ONE),
                ("lib/index.ts", TWO),
                ("main.ts", &imports_f("./lib")),
            ],
        );
        g.resolves(("main.ts", "r = ^f()"), ("lib/a.ts", "function ^f"));
    }
    // `typesVersions` redirects in a way provemap does not follow
    let g = Graph::new(
        "ts_review5_s2_types_versions",
        &[
            ("tsconfig.json", "{}"),
            (
                "lib/package.json",
                r#"{"types":"./a.ts","typesVersions":{"*":{"*":["ts/*"]}}}"#,
            ),
            ("lib/a.ts", ONE),
            ("lib/ts/a.ts", TWO),
            ("main.ts", &imports_f("./lib")),
        ],
    );
    g.is(
        ("main.ts", "r = ^f()"),
        "unresolved",
        Some("cfg_unknown"),
        &[],
    );
    // tsc refuses a trailing comma in a `package.json` (7.0.2: `./lib` is not resolved), and so must what is stored
    let g = Graph::new(
        "ts_review5_s2_trailing_comma",
        &[
            ("tsconfig.json", "{}"),
            ("lib/package.json", r#"{"types":"./a.ts",}"#),
            ("lib/a.ts", ONE),
            ("main.ts", &imports_f("./lib")),
        ],
    );
    g.not_resolved(("main.ts", "r = ^f()"));
    // a config that only names `allowJs`, as in a script, may take JavaScript files into the program
    let script: &[u8] = br#"{"scripts": {"check": "tsc --allowJs"}}"#;
    let module: &[u8] = b"module 'x' { export function f() { return 1; } }\n";
    let with = [("package.json", script), ("side.js", module)];
    assert_eq!(x_after_js("ts_review5_s2_allow_js", &with), x_unknown());
}
