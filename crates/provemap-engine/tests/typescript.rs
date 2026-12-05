//! The TypeScript extractor and binder on files on disk (P4c): lexical scopes, the type and value namespaces,
//! imports and exports, `export *` barrels, `tsconfig` paths, members of `this`, of namespaces and of typed
//! receivers; one regression test per kind of wrong `resolved` edge spec A1 found on the development corpora; and
//! updates that equal a full build after an import, a barrel or a `tsconfig` changes.

mod common;

use common::{dump, put, tmp, ts_full_dump, ts_indexer};
use provemap_engine::store::Reader;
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
    g.resolves(("a.ts", "d.^own()"), ("a.ts", "^own() {}"));
    g.is(
        ("a.ts", "o.^greet()"),
        "candidate",
        Some("receiver_unknown"),
        &[("a.ts", "^greet() {}")],
    );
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
    g.resolves(("a.ts", "nested.^a;"), ("a.ts", "{ ^a: {"));
    g.resolves(("a.ts", "Combo.^Button"), ("a.ts", "{ ^Button: 1 }"));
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

// Incremental updates equal full builds (invalidation, architecture §3).

fn check(base: &Path, root: &Path, data: &Path, step: &str) {
    assert_eq!(dump(data), ts_full_dump(root, &base.join(step)), "{step}");
}

fn target_of(data: &Path, path: &str, start: usize) -> Vec<(String, String)> {
    let sql =
        "SELECT e.status, t.path FROM edges e LEFT JOIN edge_targets t ON t.site_path = e.site_path
         AND t.site_start = e.site_start AND t.site_end = e.site_end AND t.site_kind = e.site_kind
         WHERE e.site_path = ?1 AND e.site_start = ?2";
    Reader::open(data)
        .unwrap()
        .read(|conn| {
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
