//! The Rust extractor and binder on files on disk: acceptance A5 (spec) — two functions `f` in modules `a` and `b`,
//! a use alias switched from one to the other, then the call removed; once with the import and the call in one file,
//! once with the import re-exported from another module. After each save the old edge is gone, the new edge points at
//! the right definition and name span, and the dump equals a full build.

mod common;

use common::{dump, put, rust_full_dump, rust_indexer, tmp};
use provemap_engine::store::{Reader, completion};
use std::path::{Path, PathBuf};

/// The edges at the site starting at `start` in `path`: status and each target's path and name span.
fn edges_at(data: &Path, path: &str, start: usize) -> Vec<(String, String, u32, u32)> {
    let sql = "SELECT e.status, s.path, s.name_start, s.name_end FROM edges e
         JOIN edge_targets t ON t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end
          AND t.site_kind = e.site_kind
         JOIN symbols s ON s.path = t.path AND s.kind = t.kind AND s.qualified_name = t.qualified_name
          AND s.ordinal = t.ordinal
         WHERE e.site_path = ?1 AND e.site_start = ?2";
    Reader::open(data)
        .unwrap()
        .read(|conn| {
            completion(conn)?.require_ready()?;
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(rusqlite::params![path, start as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap()
        .value
}

fn scenario(name: &str, reexport: bool) {
    let base = tmp(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"a5\"\nedition = \"2021\"\n",
    );
    put(
        &root,
        "src/lib.rs",
        "pub mod a;\npub mod b;\npub mod r;\npub mod c;\n",
    );
    put(&root, "src/a.rs", "pub fn f() {}\n");
    put(&root, "src/b.rs", "pub fn f() {}\n");
    // the file whose import switches, and the file with the call
    let (switching, import) = if reexport {
        ("src/r.rs", "pub use crate::{m}::f as g;\n")
    } else {
        ("src/c.rs", "use crate::{m}::f as g;\n")
    };
    let call = |m: &str, body: &str| {
        let head = if reexport {
            "use crate::r::g;\n".to_string()
        } else {
            import.replace("{m}", m)
        };
        format!("{head}\npub fn h() {{{body}}}\n")
    };
    if reexport {
        put(&root, switching, import.replace("{m}", "a"));
    } else {
        put(&root, "src/r.rs", "");
    }
    put(&root, "src/c.rs", call("a", "\n    g();\n"));
    let site = call("a", "\n    g();\n").find("g();").unwrap();
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    // `f` is at bytes 7..8 of a.rs and b.rs
    let resolved = |p: &str| vec![("resolved".to_string(), p.to_string(), 7, 8)];
    assert_eq!(edges_at(&data, "src/c.rs", site), resolved("src/a.rs"));
    assert_eq!(dump(&data), rust_full_dump(&root, &base.join("full0")));

    if reexport {
        put(&root, switching, import.replace("{m}", "b"));
    } else {
        put(&root, "src/c.rs", call("b", "\n    g();\n"));
    }
    ix.update(&[switching.to_string()]).unwrap();
    assert_eq!(edges_at(&data, "src/c.rs", site), resolved("src/b.rs"));
    assert_eq!(dump(&data), rust_full_dump(&root, &base.join("full1")));

    put(&root, "src/c.rs", call("b", ""));
    ix.update(&["src/c.rs".to_string()]).unwrap();
    assert_eq!(edges_at(&data, "src/c.rs", site), vec![]);
    assert_eq!(dump(&data), rust_full_dump(&root, &base.join("full2")));
}

#[test]
fn a5_switching_a_use_alias_in_the_calling_file() {
    scenario("a5_one_file", false);
}

#[test]
fn a5_switching_a_re_exported_use_alias() {
    scenario("a5_re_export", true);
}

/// An edge row: status, reason, decider, target path and target name start.
type EdgeRow = (String, Option<String>, String, Option<String>, Option<i64>);
/// An edge: status, reason, decider and targets (path, name start).
type Edge = (String, Option<String>, String, Vec<(String, usize)>);

/// A tree indexed once; sites and targets are named by a needle whose `^` marks the identifier's first byte.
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
        rust_indexer(&root, &data).sweep().unwrap();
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

    /// Status, reason, decider and targets (path, name start) of the edge at a site.
    fn edge(&self, path: &str, needle: &str) -> Edge {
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
        let Some(first) = rows.first() else {
            panic!("no edge at {needle} in {path}");
        };
        let targets = rows
            .iter()
            .filter_map(|r| Some((r.3.clone()?, r.4? as usize)))
            .collect();
        (first.0.clone(), first.1.clone(), first.2.clone(), targets)
    }

    /// Asserts that the site resolves to the target.
    fn resolves(&self, site: (&str, &str), target: (&str, &str)) {
        let (status, reason, _, targets) = self.edge(site.0, site.1);
        let want = (target.0.to_string(), self.pos(target.0, target.1));
        assert_eq!(
            (status.as_str(), reason, targets),
            ("resolved", None, vec![want]),
            "{site:?}"
        );
    }

    /// Asserts the status and reason at a site, and the targets when given.
    fn is(&self, site: (&str, &str), status: &str, reason: Option<&str>, targets: &[(&str, &str)]) {
        let (s, r, _, t) = self.edge(site.0, site.1);
        assert_eq!((s.as_str(), r.as_deref()), (status, reason), "{site:?}");
        let want: Vec<(String, usize)> = targets
            .iter()
            .map(|(p, n)| (p.to_string(), self.pos(p, n)))
            .collect();
        assert_eq!(t, want, "{site:?}");
    }

    /// Asserts that the site is not `resolved` to the given target (a wrong answer rustc does not give).
    fn not_resolved_to(&self, site: (&str, &str), wrong: (&str, &str)) {
        let (status, _, _, targets) = self.edge(site.0, site.1);
        let wrong = (wrong.0.to_string(), self.pos(wrong.0, wrong.1));
        assert!(
            !(status == "resolved" && targets == [wrong.clone()]),
            "{site:?} resolved to {wrong:?}"
        );
    }

    /// Asserts that the site is not `resolved` at all.
    fn not_resolved(&self, site: (&str, &str)) {
        let (status, reason, _, targets) = self.edge(site.0, site.1);
        assert_ne!(status, "resolved", "{site:?}: {reason:?} {targets:?}");
    }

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
}

const LIB: &str = "src/lib.rs";

#[test]
fn locals_follow_lexical_scopes_and_patterns() {
    let src = "pub enum E { A(u32), B(u32) }\n\
        const LIMIT: u32 = 3;\n\
        pub fn f(a: u32, (b, c): (u32, u32), e: E) -> u32 {\n\
        \x20   let x = a + b;\n\
        \x20   let x = x /*2*/ + c;\n\
        \x20   let add = |y: u32| y /*3*/ + x /*4*/;\n\
        \x20   let n = match e { E::A(v) | E::B(v /*5*/) => v /*6*/ };\n\
        \x20   let m = match a { LIMIT => 1, other => other /*7*/ };\n\
        \x20   if let Some(z) = Some(n) { return z /*8*/; }\n\
        \x20   for i in 0..m { add(i /*9*/); }\n\
        \x20   fn inner() -> u32 { LIMIT /*10*/ }\n\
        \x20   inner() + x /*11*/\n\
        }\n";
    let g = Graph::new("rust_locals", &[(LIB, src)]);
    g.resolves((LIB, "^x /*2*/"), (LIB, "let ^x = a + b"));
    g.resolves((LIB, "^y /*3*/"), (LIB, "|^y: u32|"));
    g.resolves((LIB, "^x /*4*/"), (LIB, "let ^x = x /*2*/"));
    g.resolves((LIB, "^v /*5*/"), (LIB, "E::A(^v)"));
    g.resolves((LIB, "^v /*6*/"), (LIB, "E::A(^v)"));
    g.resolves((LIB, "match a { ^LIMIT =>"), (LIB, "const ^LIMIT"));
    g.resolves((LIB, "^other /*7*/"), (LIB, "^other =>"));
    g.resolves((LIB, "^z /*8*/"), (LIB, "Some(^z)"));
    g.resolves((LIB, "^add(i"), (LIB, "let ^add"));
    g.resolves((LIB, "^i /*9*/"), (LIB, "for ^i in"));
    // a nested item does not see the function's locals, but sees the module's items
    g.resolves((LIB, "^LIMIT /*10*/"), (LIB, "const ^LIMIT"));
    g.resolves((LIB, "^inner() +"), (LIB, "fn ^inner"));
    g.resolves((LIB, "^x /*11*/"), (LIB, "let ^x = x /*2*/"));
}

#[test]
fn modules_use_trees_re_exports_and_the_crate_name_resolve() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"my-lib\"\nedition = \"2021\"\n",
        ),
        (
            LIB,
            "pub mod a;\n\
             mod inner { pub fn g() {} }\n\
             pub use a::f as reexported;\n\
             use self::inner::g;\n\
             pub fn call() {\n\
             \x20   a::f /*1*/();\n\
             \x20   g /*2*/();\n\
             \x20   crate::a::f /*3*/();\n\
             \x20   reexported /*4*/();\n\
             \x20   inner::g /*5*/();\n\
             \x20   std::mem::drop /*6*/(1);\n\
             \x20   let _v: Vec /*7*/<u8> = Vec::new();\n\
             }\n",
        ),
        (
            "src/a.rs",
            "pub fn f() { super::call /*8*/(); }\npub struct S;\npub mod b;\n",
        ),
        (
            "src/a/b.rs",
            "pub fn deep() { super::f /*9*/(); crate::a::S /*10*/; }\n",
        ),
        (
            "tests/t.rs",
            "use my_lib::a::S;\nuse my_lib::*;\n#[test]\nfn t() { let _s = S /*11*/; call /*12*/(); }\n",
        ),
    ];
    let g = Graph::new("rust_modules", &files);
    g.resolves((LIB, "^a::f /*1*/"), (LIB, "pub mod ^a;"));
    g.resolves((LIB, "a::^f /*1*/"), ("src/a.rs", "pub fn ^f"));
    g.resolves((LIB, "^g /*2*/"), (LIB, "pub fn ^g"));
    g.resolves((LIB, "use self::^inner"), (LIB, "mod ^inner"));
    g.resolves((LIB, "crate::a::^f /*3*/"), ("src/a.rs", "pub fn ^f"));
    g.resolves((LIB, "^reexported /*4*/"), ("src/a.rs", "pub fn ^f"));
    g.resolves((LIB, "inner::^g /*5*/"), (LIB, "pub fn ^g"));
    g.is(
        (LIB, "std::mem::^drop /*6*/"),
        "unresolved",
        Some("external"),
        &[],
    );
    g.is((LIB, "^Vec /*7*/"), "unresolved", Some("external"), &[]);
    g.resolves(("src/a.rs", "super::^call /*8*/"), (LIB, "pub fn ^call"));
    g.resolves(("src/a/b.rs", "super::^f /*9*/"), ("src/a.rs", "pub fn ^f"));
    g.resolves(
        ("src/a/b.rs", "crate::a::^S /*10*/"),
        ("src/a.rs", "pub struct ^S"),
    );
    // the package's library, by its crate name: a crate root's name span is the empty span at its start
    let (status, _, _, targets) = g.edge("tests/t.rs", "use ^my_lib::a::S");
    assert_eq!(
        (status.as_str(), targets),
        ("resolved", vec![(LIB.to_string(), 0)])
    );
    g.resolves(("tests/t.rs", "^S /*11*/"), ("src/a.rs", "pub struct ^S"));
    g.resolves(("tests/t.rs", "^call /*12*/"), (LIB, "pub fn ^call"));
}

#[test]
fn associated_items_and_fields_resolve_from_known_types() {
    let src = "pub trait Shape { type Unit; fn area(&self) -> u32; fn twice(&self) -> u32 { self.area /*1*/() * 2 } }\n\
        pub struct Square { pub side: u32 }\n\
        pub enum Kind { Small, Big { size: u32 } }\n\
        impl Square {\n\
        \x20   pub fn new(side: u32) -> Self { Self { side /*2*/ } }\n\
        \x20   pub fn grow(&mut self) { self.side /*3*/ += 1; let _k = Kind::Big /*4*/ { size /*5*/: self.side }; }\n\
        }\n\
        impl Shape for Square { type Unit = u32; fn area(&self) -> Self::Unit /*6*/ { self.side * self.side } }\n\
        pub fn use_it(s: &Square, b: Box<Square>) -> u32 {\n\
        \x20   let t = Square::new /*7*/(1);\n\
        \x20   s.grow /*8*/(); s.area /*9*/() + b.side /*10*/ + t.side /*11*/ + t.nothing /*12*/() + Kind::Small /*13*/ as u32\n\
        }\n";
    let g = Graph::new("rust_members", &[(LIB, src)]);
    // a method call is only a candidate (owner decision, 2026-12-04): the methods of that name
    let areas = [
        (LIB, "fn ^area(&self) -> u32;"),
        (LIB, "fn ^area(&self) -> Self::Unit"),
    ];
    g.is(
        (LIB, "self.^area /*1*/"),
        "candidate",
        Some("receiver_unknown"),
        &areas,
    );
    g.resolves((LIB, "^side /*2*/"), (LIB, "pub fn new(^side"));
    g.resolves((LIB, "self.^side /*3*/"), (LIB, "pub ^side: u32"));
    g.resolves((LIB, "Kind::^Big /*4*/"), (LIB, "^Big {"));
    g.resolves((LIB, "^size /*5*/"), (LIB, "^size: u32"));
    // an associated type named through a trait impl is the trait's declaration
    g.resolves((LIB, "Self::^Unit /*6*/"), (LIB, "type ^Unit;"));
    g.resolves((LIB, "Square::^new /*7*/"), (LIB, "pub fn ^new"));
    g.is(
        (LIB, "s.^grow /*8*/"),
        "candidate",
        Some("receiver_unknown"),
        &[(LIB, "pub fn ^grow")],
    );
    g.is(
        (LIB, "s.^area /*9*/"),
        "candidate",
        Some("receiver_unknown"),
        &areas,
    );
    g.resolves((LIB, "b.^side /*10*/"), (LIB, "pub ^side: u32"));
    // without a known receiver type, every member of the name is a candidate
    g.is(
        (LIB, "t.^side /*11*/"),
        "candidate",
        Some("receiver_unknown"),
        &[(LIB, "pub ^side: u32")],
    );
    g.is(
        (LIB, "t.^nothing /*12*/"),
        "unresolved",
        Some("receiver_unknown"),
        &[],
    );
    g.resolves((LIB, "Kind::^Small /*13*/"), (LIB, "^Small,"));
}

/// tree-sitter-rust 1.1.0 parses a macro named like a primitive type (`i32!(1)`) as a macro invocation; 1.0.0 did not.
#[test]
fn a_macro_named_like_a_primitive_type_resolves_to_its_definition() {
    let src = "macro_rules! i32 { ($e:expr) => { $e }; }\n\
        macro_rules! plain { ($e:expr) => { $e }; }\n\
        pub fn m() -> i32 { plain!(1) + i32!(1) }\n";
    let g = Graph::new("rust_prim_macro", &[(LIB, src)]);
    g.resolves((LIB, "^i32!(1)"), (LIB, "macro_rules! ^i32"));
    // the same edge kind as any other macro name
    assert_eq!(g.site_kind(LIB, "^i32!(1)"), g.site_kind(LIB, "^plain!(1)"));
}

#[test]
fn macros_cfg_and_orphan_files_are_not_proven() {
    let src = "macro_rules! double { ($e:expr) => { $e * 2 }; }\n\
        pub fn m(v: u32) -> u32 { println!(\"{}\", v /*1*/); double!(v) }\n\
        #[cfg(feature = \"extra\")]\n\
        pub fn extra() -> u32 { m /*2*/(1) }\n\
        pub fn caller() -> u32 { extra /*3*/() }\n\
        #[cfg(test)]\n\
        mod tests { use super::*; #[test] fn t() { m /*4*/(1); } }\n";
    let files = [
        (LIB, src),
        (
            "src/orphan.rs",
            "pub fn o() -> u32 { let q = 1; q /*5*/ }\n",
        ),
    ];
    let g = Graph::new("rust_macros", &files);
    g.resolves((LIB, "^double!(v)"), (LIB, "macro_rules! ^double"));
    g.is((LIB, "^println!"), "unresolved", Some("external"), &[]);
    g.is(
        (LIB, "^v /*1*/"),
        "candidate",
        Some("macro_unexpanded"),
        &[(LIB, "pub fn m(^v")],
    );
    g.is((LIB, "^m /*2*/"), "unresolved", Some("cfg_unknown"), &[]);
    g.is(
        (LIB, "^extra /*3*/"),
        "candidate",
        Some("cfg_unknown"),
        &[(LIB, "pub fn ^extra")],
    );
    g.resolves((LIB, "^m /*4*/"), (LIB, "pub fn ^m"));
    let (status, _, decider, _) = g.edge("src/orphan.rs", "^q /*5*/");
    assert_eq!(
        (status.as_str(), decider.as_str()),
        ("candidate", "rust.orphan")
    );
}

#[test]
fn generic_bounds_and_edge_kinds() {
    let src = "pub trait Make { fn make() -> Self; }\n\
        pub fn build<T: Make>() -> T { T::make /*1*/() }\n\
        pub fn build2<T>() -> T where T: Make { T::make /*2*/() }\n\
        pub struct W;\n\
        impl Make for W { fn make() -> Self { W /*3*/ } }\n";
    let g = Graph::new("rust_generics", &[(LIB, src)]);
    g.resolves((LIB, "T::^make /*1*/"), (LIB, "fn ^make() -> Self;"));
    g.resolves((LIB, "T::^make /*2*/"), (LIB, "fn ^make() -> Self;"));
    g.resolves((LIB, "-> ^T { T::make /*1*/"), (LIB, "build<^T"));
    assert_eq!(g.site_kind(LIB, "T::^make /*1*/"), "calls");
    assert_eq!(g.site_kind(LIB, "-> ^T { T::make /*1*/"), "type_ref");
    assert_eq!(g.site_kind(LIB, "impl ^Make for W"), "implements");
    assert_eq!(g.site_kind(LIB, "^W /*3*/"), "references");
}

#[test]
fn edition_2015_use_paths_start_at_the_crate_root_and_globs_respect_visibility() {
    let old = Graph::new(
        "rust_2015",
        &[
            ("Cargo.toml", "[package]\nname = \"old\"\n"),
            (LIB, "pub mod a;\npub mod b;\n"),
            ("src/a.rs", "pub fn f() {}\n"),
            (
                "src/b.rs",
                "use a::f;\nmod a { pub fn f() {} }\npub fn g() { f /*1*/(); }\n",
            ),
        ],
    );
    old.resolves(("src/b.rs", "^f /*1*/"), ("src/a.rs", "pub fn ^f"));
    // a pub(crate) item is not glob-imported into another crate
    let g = Graph::new(
        "rust_glob_visibility",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"vis\"\nedition = \"2021\"\n",
            ),
            (LIB, "pub fn shown() {}\npub(crate) fn hidden() {}\n"),
            (
                "tests/t.rs",
                "use vis::*;\nmod own { pub fn hidden() {} }\nuse own::*;\n#[test]\nfn t() { shown /*1*/(); hidden /*2*/(); }\n",
            ),
        ],
    );
    g.resolves(("tests/t.rs", "^shown /*1*/"), (LIB, "pub fn ^shown"));
    g.resolves(
        ("tests/t.rs", "^hidden /*2*/"),
        ("tests/t.rs", "pub fn ^hidden"),
    );
}

// ---- PR #10 review 1: wrong resolved edges, each a regression test

/// Finding 1: rustc's method probe tries the receiver by value, then by reference, then by mutable reference, and
/// at each step inherent methods before trait methods; it skips inherent methods the call site cannot see.
#[test]
fn methods_follow_receiver_adjustment_and_inherent_visibility() {
    let src = "pub struct T;\n\
        impl T { pub fn foo(&self) -> i32 { 1 } pub fn baz(&self) -> i32 { 1 } }\n\
        pub trait Tr { fn foo(self) -> String; fn baz(&self) -> String; }\n\
        impl Tr for T { fn foo(self) -> String { String::new() } fn baz(&self) -> String { String::new() } }\n\
        pub fn f(t: T) -> String { t.foo /*1*/() }\n\
        pub fn same(t: T) -> i32 { t.baz /*same*/() }\n\
        pub struct U;\n\
        impl U { pub fn bar(&mut self) -> i32 { 1 } }\n\
        pub trait Tb { fn bar(&self) -> String; }\n\
        impl Tb for U { fn bar(&self) -> String { String::new() } }\n\
        pub fn g(u: U) -> String { u.bar /*2*/() }\n\
        mod a { pub struct V; impl V { fn qux(&self) -> i32 { 1 } } }\n\
        pub trait Tq { fn qux(&self) -> String { String::new() } }\n\
        impl Tq for a::V {}\n\
        pub fn h(v: &a::V) -> String { v.qux /*3*/() }\n";
    let g = Graph::new("rust_review_f1", &[(LIB, src)]);
    g.not_resolved_to((LIB, "t.^foo /*1*/"), (LIB, "pub fn ^foo(&self)"));
    g.not_resolved_to((LIB, "u.^bar /*2*/"), (LIB, "pub fn ^bar(&mut self)"));
    g.not_resolved_to((LIB, "v.^qux /*3*/"), (LIB, "fn ^qux(&self) -> i32"));
    // a method call is a candidate even when the inherent method would win (owner decision, 2026-12-04)
    g.is(
        (LIB, "t.^baz /*same*/"),
        "candidate",
        Some("receiver_unknown"),
        &[
            (LIB, "pub fn ^baz(&self) -> i32"),
            (LIB, "fn ^baz(&self) -> String;"),
            (LIB, "fn ^baz(&self) -> String {"),
        ],
    );
}

/// Siblings of finding 1: a path skips an invisible inherent item too; blanket impls, derives of external traits,
/// attribute macros and macros in impls may bring a method that wins.
#[test]
fn methods_rivalled_by_blanket_impls_derives_and_macros_are_not_proven() {
    let src = "use serde::Serialize;
        mod a { pub struct V; impl V { fn qux(&self) -> i32 { 1 } } }
        pub trait Tq { fn qux(&self) -> String { String::new() } }
        impl Tq for a::V {}
        pub fn h(v: &a::V) -> String { a::V::qux /*1*/(v) }
        pub struct B;
        impl B { pub fn go(&self) -> i32 { 1 } }
        pub trait Go { fn go(self) -> String; }
        impl<X: Clone> Go for X { fn go(self) -> String { String::new() } }
        pub fn k(b: B) -> i32 { b.go /*2*/() }
        #[derive(Serialize)]
        pub struct D;
        impl D { pub fn serialize(&mut self) -> i32 { 1 } }
        pub fn s(d: D) -> i32 { d.serialize /*3*/() }
        macro_rules! methods { () => { pub fn run(&self) -> String { String::new() } } }
        pub struct M;
        impl M { methods!(); }
        pub trait Run { fn run(&self) -> i32; }
        impl Run for M { fn run(&self) -> i32 { 1 } }
        pub fn r(m: M) -> String { m.run /*4*/() }
";
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"s\"\nedition = \"2021\"\n[dependencies]\nserde = \"1\"\n",
        ),
        (LIB, src),
    ];
    let g = Graph::new("rust_review_f1_siblings", &files);
    g.not_resolved_to((LIB, "a::V::^qux /*1*/"), (LIB, "fn ^qux(&self) -> i32"));
    g.not_resolved_to((LIB, "b.^go /*2*/"), (LIB, "pub fn ^go(&self)"));
    g.not_resolved_to((LIB, "d.^serialize /*3*/"), (LIB, "pub fn ^serialize"));
    g.not_resolved_to((LIB, "m.^run /*4*/"), (LIB, "fn ^run(&self) -> i32 { 1 }"));
}

/// Finding 2: a smart pointer reached through a field's type (or an alias, or a trait implemented for the pointer)
/// comes before its pointee in the method probe, and an alias of a pointer names the pointer's associated items.
#[test]
fn smart_pointers_behind_fields_aliases_and_trait_impls_are_not_their_pointees() {
    let src = "use std::rc::Rc;\n\
        pub struct Foo;\n\
        impl Foo { pub fn clone(&self) -> i32 { 1 } pub fn new(x: i32) -> Foo { Foo } pub fn hi(&self) -> i32 { 1 } }\n\
        pub struct H { a: Rc<Foo> }\n\
        impl H { fn d(&self) -> Rc<Foo> { self.a.clone /*1*/() } }\n\
        pub type P = Box<Foo>;\n\
        pub fn e() -> P { P::new /*2*/(Foo) }\n\
        pub trait Loc { fn hi(&self) -> String; }\n\
        impl Loc for Box<Foo> { fn hi(&self) -> String { String::new() } }\n\
        pub fn k(b: Box<Foo>) -> String { b.hi /*3*/() }\n";
    let g = Graph::new("rust_review_f2", &[(LIB, src)]);
    g.not_resolved_to((LIB, "self.a.^clone /*1*/"), (LIB, "pub fn ^clone"));
    g.not_resolved_to((LIB, "P::^new /*2*/"), (LIB, "pub fn ^new"));
    g.not_resolved_to((LIB, "b.^hi /*3*/"), (LIB, "pub fn ^hi(&self) -> i32"));
}

/// Finding 3: a macro in statement position may expand to items that shadow outer ones in its whole block.
#[test]
fn statement_macros_in_blocks_may_define_items() {
    let src = "macro_rules! make { () => { fn helper() -> String { String::new() } struct S; impl S { fn m(&self) -> String { String::new() } } } }\n\
        fn helper() -> i32 { 1 }\n\
        pub struct S;\n\
        impl S { pub fn m(&self) -> i32 { 1 } }\n\
        pub fn f() -> String { make!(); helper /*1*/() }\n\
        pub fn g() -> String { make!(); { helper /*2*/() } }\n\
        pub fn k() -> String { make!(); let s: S = S; s.m /*4*/() }\n\
        pub fn h(x: i32) -> i32 { println!(\"{}\", x); helper /*3*/() }\n";
    let g = Graph::new("rust_review_f3", &[(LIB, src)]);
    g.not_resolved_to((LIB, "^helper /*1*/"), (LIB, "fn ^helper() -> i32"));
    g.not_resolved_to((LIB, "^helper /*2*/"), (LIB, "fn ^helper() -> i32"));
    g.not_resolved_to((LIB, "let s: ^S = S"), (LIB, "pub struct ^S"));
    g.not_resolved_to((LIB, "s.^m /*4*/"), (LIB, "pub fn ^m"));
    // a standard expression macro defines nothing
    g.resolves((LIB, "^helper /*3*/"), (LIB, "fn ^helper() -> i32"));
}

/// Sibling of finding 3: an attribute macro may expand to items of its module, which shadow glob imports.
#[test]
fn attribute_macros_may_define_module_items() {
    let src = "mod other { pub fn helper() -> i32 { 1 } }
        use other::*;
        #[gen::items]
        pub fn base() {}
        pub fn u() -> i32 { helper /*1*/() }
";
    let g = Graph::new("rust_review_f3_attr", &[(LIB, src)]);
    g.not_resolved_to((LIB, "^helper /*1*/"), (LIB, "pub fn ^helper"));
}

/// Finding 4: an edition inherited from the workspace, or single-quoted, is read; an unreadable one proves no path
/// whose start depends on it.
#[test]
fn cargo_editions_are_read_from_workspaces_and_single_quotes() {
    let member = |cargo: &'static str| {
        [
            ("m/Cargo.toml", cargo),
            (
                "m/src/lib.rs",
                "mod a;\nmod foo { pub fn f() -> i32 { 1 } }\n",
            ),
            (
                "m/src/a.rs",
                "mod foo { pub fn f() -> String { String::new() } }\nuse foo::f;\npub fn g() -> String { f /*1*/() }\n",
            ),
        ]
    };
    let ws = "[workspace]\nmembers = [\"m\"]\n\n[workspace.package]\nedition = \"2021\"\n";
    let mut files = vec![("Cargo.toml", ws)];
    files.extend(member(
        "[package]\nname = \"m\"\nedition.workspace = true\n",
    ));
    let g = Graph::new("rust_review_f4_ws", &files);
    g.resolves(("m/src/a.rs", "use foo::^f;"), ("m/src/a.rs", "pub fn ^f"));
    g.resolves(("m/src/a.rs", "^f /*1*/"), ("m/src/a.rs", "pub fn ^f"));
    let g = Graph::new(
        "rust_review_f4_quote",
        &member("[package]\nname = 'm'\nedition = '2021'\n"),
    );
    g.resolves(("m/src/a.rs", "^f /*1*/"), ("m/src/a.rs", "pub fn ^f"));
    // inherited, but no workspace says from what
    let g = Graph::new(
        "rust_review_f4_unknown",
        &member("[package]\nname = \"m\"\nedition = { workspace = true }\n"),
    );
    g.not_resolved_to(("m/src/a.rs", "^f /*1*/"), ("m/src/lib.rs", "pub fn ^f"));
    g.not_resolved_to(
        ("m/src/a.rs", "use foo::^f;"),
        ("m/src/lib.rs", "pub fn ^f"),
    );
    let (status, _, _, _) = g.edge("m/src/a.rs", "use foo::^f;");
    assert_ne!(status, "resolved");
}

#[test]
fn a_manifest_edit_that_changes_no_symbol_re_resolves_nothing() {
    let base = tmp("rust_unread_manifest");
    let (root, data) = (base.join("root"), base.join("data"));
    let manifest = |comment: &str, edition: &str| {
        format!("{comment}[package]\nname = \"m\"\nedition = \"{edition}\"\n")
    };
    put(&root, "Cargo.toml", manifest("", "2021"));
    put(&root, "src/lib.rs", "pub fn f() {}\npub fn g() { f() }\n");
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    for (step, text, reaches) in [
        ("comment", manifest("# why\n", "2021"), false),
        ("edition", manifest("# why\n", "2015"), true),
    ] {
        put(&root, "Cargo.toml", text);
        let report = ix.update(&["Cargo.toml".to_string()]).unwrap();
        assert_eq!(report.resolved > 0, reaches, "{step}");
        assert_eq!(
            dump(&data),
            rust_full_dump(&root, &base.join(step)),
            "{step}"
        );
    }
}

/// Finding 5: `use a::b::{self}` binds `b` in the type namespace only.
#[test]
fn a_self_import_binds_only_the_type_namespace() {
    let src = "mod a { pub mod b {} pub fn b() -> i32 { 1 } }\n\
        mod c { pub fn b() -> String { String::new() } }\n\
        use a::b::{self};\n\
        use c::*;\n\
        pub fn f() -> String { b /*1*/() }\n";
    let g = Graph::new("rust_review_f5", &[(LIB, src)]);
    g.resolves((LIB, "^b /*1*/"), (LIB, "pub fn ^b() -> String"));
}

/// Finding 6: a struct with named fields is not in the value namespace.
#[test]
fn structs_with_named_fields_are_not_values() {
    let src = "mod n { pub const S: i32 = 1; }\n\
        use n::*;\n\
        pub struct S { pub a: i32 }\n\
        pub fn f() -> i32 { S /*1*/ }\n\
        pub fn g() -> i32 { struct S { b: i32 } S /*2*/ }\n";
    let g = Graph::new("rust_review_f6", &[(LIB, src)]);
    g.resolves((LIB, "^S /*1*/"), (LIB, "const ^S"));
    g.resolves((LIB, "^S /*2*/"), (LIB, "const ^S"));
}

/// Finding 7: a bare macro name is the `macro_rules` textually in scope, if any, else a path-based one.
#[test]
fn bare_macros_follow_textual_scope_and_imports() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"p\"\nedition = \"2021\"\n[dependencies]\ndep = \"1\"\n",
        ),
        (
            LIB,
            "#[macro_export]\nmacro_rules! m { () => { 1 } }\nmacro_rules! twice { ($e:expr) => { $e * 2 } }\nmod k;\n",
        ),
        ("src/k.rs", "pub fn t() -> i32 { twice /*k*/!(1) }\n"),
        (
            "src/main.rs",
            "mod x { macro_rules! m { () => { \"s\" } } }\n\
             mod y { macro_rules! info { () => { 1 } } }\n\
             use p::m;\n\
             use dep::info;\n\
             fn main() { let _: i32 = m /*1*/!(); info /*2*/!(); }\n",
        ),
    ];
    let g = Graph::new("rust_review_f7", &files);
    g.not_resolved_to(
        ("src/main.rs", "^m /*1*/"),
        ("src/main.rs", "macro_rules! ^m"),
    );
    g.not_resolved_to(
        ("src/main.rs", "^info /*2*/"),
        ("src/main.rs", "macro_rules! ^info"),
    );
    // textual scope reaches a module file declared after the definition
    g.resolves(("src/k.rs", "^twice /*k*/"), (LIB, "macro_rules! ^twice"));
    // a path names exported macros, wherever they are defined; a crate-root `macro_rules` may not be one
    let src = "mod x { #[macro_export] macro_rules! m2 { () => { 1 } } }
        macro_rules! m2 { () => { \"s\" } }
        pub fn p() -> i32 { crate::m2 /*3*/!() }
";
    let g = Graph::new("rust_review_f7_path", &[(LIB, src)]);
    g.not_resolved_to(
        (LIB, "crate::^m2 /*3*/"),
        (LIB, "macro_rules! ^m2 { () => { \"s\""),
    );
}

/// Finding 8: a leading `::` names an extern crate (edition 2018 on), never a local module.
#[test]
fn a_leading_path_separator_names_an_extern_crate() {
    let src = "mod core { pub fn f() -> i32 { 1 } }\n\
        pub fn g() -> usize { ::core::mem::size_of::<u8>() }\n";
    let g = Graph::new(
        "rust_review_f8",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"q\"\nedition = \"2021\"\n",
            ),
            (LIB, src),
        ],
    );
    g.is((LIB, "::^core::mem"), "unresolved", Some("external"), &[]);
    // in edition 2015 the same path starts at the crate root
    let src = "mod core { pub fn f() -> i32 { 1 } }
pub fn g() -> i32 { ::core::f /*1*/() }
";
    let g = Graph::new(
        "rust_review_f8_2015",
        &[("Cargo.toml", "[package]\nname = \"q\"\n"), (LIB, src)],
    );
    g.resolves((LIB, "::core::^f /*1*/"), (LIB, "pub fn ^f"));
}

// ---- PR #10 review 2

/// Findings 9–13 and the owner's decision of 2026-12-04: a method call is never `resolved`, whatever its receiver
/// (standard traits' provided methods, trait receivers, macro-made impls and trait bodies, impls through aliases or
/// renamed imports, and traits in scope may all win rustc's probe).
#[test]
fn method_calls_are_never_resolved() {
    let src = "use ext::Ext;\n\
        pub struct T;\n\
        impl Iterator for T { type Item = i32; fn next(&mut self) -> Option<i32> { None } }\n\
        impl T { pub fn last(&self) -> String { String::new() } }\n\
        pub fn f9(t: T) -> Option<i32> { t.last /*9*/() }\n\
        pub trait Tr: Iterator { fn last(&self) -> String; fn x(self) -> Option<Self::Item> where Self: Sized { self.last /*10a*/() } }\n\
        pub trait Tq { fn foo(&self) -> i32; fn bar(self) -> String where Self: Sized { self.foo /*10b*/() } }\n\
        pub trait Ex2 { fn foo(self) -> String; }\n\
        impl<X: Tq> Ex2 for X { fn foo(self) -> String { String::new() } }\n\
        pub trait Tm { fn m(self) -> String; }\n\
        macro_rules! make_impl { ($t:ty) => { impl Tm for $t { fn m(self) -> String { String::new() } } } }\n\
        pub struct S;\n\
        impl S { pub fn m(&self) -> i32 { 1 } }\n\
        make_impl!(S);\n\
        pub fn h11(s: S) -> String { s.m /*11*/() }\n\
        pub struct Sa;\n\
        pub type Al = Sa;\n\
        impl Sa { pub fn n(&self) -> i32 { 1 } }\n\
        pub trait Ta { fn n(self) -> String; }\n\
        impl Ta for Al { fn n(self) -> String { String::new() } }\n\
        pub fn r12(s: Sa) -> String { s.n /*12*/() }\n\
        mod a { pub trait Tg { fn go(&self) -> i32; } impl Tg for super::G { fn go(&self) -> i32 { 1 } } }\n\
        pub struct G;\n\
        pub fn f13(g: G) -> String { g.go /*13*/() }\n";
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"r\"\nedition = \"2021\"\n[dependencies]\next = \"1\"\n",
        ),
        (LIB, src),
    ];
    let g = Graph::new("rust_review2_methods", &files);
    for site in [
        "t.^last /*9*/",
        "self.^last /*10a*/",
        "self.^foo /*10b*/",
        "s.^m /*11*/",
        "s.^n /*12*/",
        "g.^go /*13*/",
    ] {
        g.not_resolved((LIB, site));
    }
    let (status, reason, _, _) = g.edge(LIB, "s.^m /*11*/");
    assert_eq!(
        (status.as_str(), reason.as_deref()),
        ("candidate", Some("receiver_unknown"))
    );
}

/// Siblings of findings 11–13 in path lookup: inherent items win `T::f`, but a trait item reached through a type
/// path is not proven (the trait may be out of scope, and a macro-made or aliased inherent impl may win).
#[test]
fn trait_items_through_type_paths_are_not_proven() {
    let src = "use ext::Ext;\n\
        mod a { pub trait Tg { fn go(&self) -> i32; } impl Tg for super::G { fn go(&self) -> i32 { 1 } } }\n\
        pub struct G;\n\
        pub fn f13(g: G) -> String { G::go /*13*/(&g) }\n\
        pub trait Tm { fn m(&self) -> String; const C: i32; }\n\
        macro_rules! inherent { ($t:ty) => { impl $t { pub fn m(&self) -> i32 { 1 } pub const C: i32 = 1; } } }\n\
        pub struct S;\n\
        impl Tm for S { fn m(&self) -> String { String::new() } const C: i32 = 2; }\n\
        inherent!(S);\n\
        pub fn h11(s: S) -> i32 { S::m /*11*/(&s) + S::C /*11c*/ }\n\
        pub struct Sa;\n\
        pub type Al = Sa;\n\
        impl Al { pub fn n(&self) -> i32 { 1 } }\n\
        pub trait Ta { fn n(&self) -> String; }\n\
        impl Ta for Sa { fn n(&self) -> String { String::new() } }\n\
        pub fn r12(s: Sa) -> i32 { Sa::n /*12*/(&s) }\n\
        impl S { pub fn new() -> S { S } }\n\
        pub fn k() -> S { S::new /*inherent*/() }\n";
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"r\"\nedition = \"2021\"\n[dependencies]\next = \"1\"\n",
        ),
        (LIB, src),
    ];
    let g = Graph::new("rust_review2_paths", &files);
    // whatever trait item it would name, none is proven
    for site in [
        "G::^go /*13*/",
        "S::^m /*11*/",
        "S::^C /*11c*/",
        "Sa::^n /*12*/",
    ] {
        g.not_resolved((LIB, site));
    }
    g.resolves((LIB, "S::^new /*inherent*/"), (LIB, "pub fn ^new"));
}

/// Finding 14: a struct-like variant is a type only.
#[test]
fn struct_like_variants_are_not_values() {
    let src = "pub enum E { V { a: i32 }, W(i32) }\n\
        mod n { pub const V: i32 = 1; }\n\
        use E::V;\n\
        use n::*;\n\
        pub fn f() -> i32 { V /*1*/ }\n\
        pub fn g() -> i32 { use E::*; use n::*; V /*2*/ }\n\
        pub fn h() -> E { E::W /*3*/(1) }\n";
    let g = Graph::new("rust_review2_f14", &[(LIB, src)]);
    g.resolves((LIB, "^V /*1*/"), (LIB, "pub const ^V"));
    g.not_resolved_to((LIB, "^V /*2*/"), (LIB, "^V { a"));
    g.resolves((LIB, "E::^W /*3*/"), (LIB, "^W(i32)"));
}

/// Finding 15: in edition 2015, `use ::x` imports `crate::x` in every namespace.
#[test]
fn a_2015_leading_separator_import_binds_every_namespace() {
    let src = "pub fn helper() -> i32 { 1 }\n\
        mod other { pub fn helper() -> String { String::new() } }\n\
        mod m { use ::helper; use other::*; pub fn f() -> i32 { helper /*1*/() } }\n";
    let g = Graph::new(
        "rust_review2_f15",
        &[("Cargo.toml", "[package]\nname = \"o\"\n"), (LIB, src)],
    );
    g.resolves((LIB, "^helper /*1*/"), (LIB, "pub fn ^helper() -> i32"));
    // with no edition known, the 2015 and 2018 readings differ
    let g = Graph::new("rust_review2_f15_unknown", &[(LIB, src)]);
    g.not_resolved((LIB, "^helper /*1*/"));
}

/// Finding 16: a field the site cannot see is skipped by rustc's field lookup (which goes on through `Deref`).
#[test]
fn fields_the_site_cannot_see_are_not_resolved() {
    let src = "mod a {\n\
        pub struct Inner { pub x: String }\n\
        pub struct V { x: i32, pub inner: Inner }\n\
        impl std::ops::Deref for V { type Target = Inner; fn deref(&self) -> &Inner { &self.inner } }\n\
        pub fn own(v: &V) -> i32 { v.x /*own*/ }\n\
        }\n\
        pub fn h(v: &a::V) -> &String { &v.x /*1*/ }\n\
        pub fn k(v: &a::V) -> &String { &v.inner.x /*2*/ }\n";
    let g = Graph::new("rust_review2_f16", &[(LIB, src)]);
    g.not_resolved_to((LIB, "v.^x /*1*/"), (LIB, "^x: i32"));
    g.resolves((LIB, "v.^x /*own*/"), (LIB, "^x: i32"));
    g.resolves((LIB, "v.inner.^x /*2*/"), (LIB, "pub ^x: String"));
}

/// Finding 17: a statement macro given a name may bind it anew (`tokio::pin!(x)`).
#[test]
fn statement_macros_may_rebind_locals() {
    let src = "macro_rules! rebind { ($i:ident) => { let $i = String::new(); } }\n\
        pub struct P { pub a: i32 }\n\
        pub struct Q { pub a: String }\n\
        macro_rules! to_q { ($i:ident) => { let $i = Q { a: String::new() }; } }\n\
        pub fn f() -> String { let mut x = 1; x += 1; let _ = x /*before*/; rebind!(x); x /*1*/ }\n\
        pub fn g() -> String { let p: P = P { a: 1 }; to_q!(p); p.a /*2*/ }\n\
        pub fn h(y: i32) -> i32 { println!(\"{}\", y); y /*3*/ }\n";
    let g = Graph::new("rust_review2_f17", &[(LIB, src)]);
    g.not_resolved_to((LIB, "^x /*1*/"), (LIB, "let mut ^x = 1"));
    g.not_resolved_to((LIB, "p.^a /*2*/"), (LIB, "pub ^a: i32"));
    g.resolves((LIB, "^x /*before*/"), (LIB, "let mut ^x = 1"));
    g.resolves((LIB, "^y /*3*/"), (LIB, "pub fn h(^y"));
}

/// Finding 19: a use or glob import under a cfg condition provemap cannot evaluate is not followed as unconditional.
#[test]
fn imports_under_unknown_cfg_are_not_proven() {
    let src = "mod a { pub fn f() -> i32 { 1 } pub fn only() -> i32 { 1 } }\n\
        mod b { pub fn f() -> String { String::new() } }\n\
        use b::*;\n\
        #[cfg(feature = \"x\")] use a::f;\n\
        pub fn g() -> String { f /*1*/() }\n\
        mod my { pub struct String; }\n\
        #[cfg(feature = \"x\")] use my::String;\n\
        pub fn h(_s: String /*2*/) {}\n\
        pub fn k() -> String { #[cfg(feature = \"x\")] use a::f; f /*3*/() }\n\
        mod c { #[cfg(feature = \"x\")] use super::a::*; pub fn q() -> i32 { only /*4*/() } }\n\
        pub fn m() -> i32 { #[cfg(feature = \"x\")] use a::*; only /*5*/() }\n\
        pub fn n() -> i32 { use a::*; only /*6*/() }\n";
    let g = Graph::new("rust_review3_f19", &[(LIB, src)]);
    let af = (LIB, "pub fn ^f() -> i32");
    g.not_resolved_to((LIB, "^f /*1*/"), af);
    g.not_resolved_to((LIB, "_s: ^String /*2*/"), (LIB, "pub struct ^String;"));
    g.not_resolved_to((LIB, "^f /*3*/"), af);
    g.not_resolved((LIB, "^only /*4*/"));
    g.not_resolved((LIB, "^only /*5*/"));
    g.resolves((LIB, "^only /*6*/"), (LIB, "pub fn ^only"));
}

/// Finding 20: cfg conditions on statements, enum variants, fields and match arms are read: a conditional binding
/// or item proves nothing.
#[test]
fn statements_variants_and_fields_under_unknown_cfg_are_not_proven() {
    let src = "pub fn c() -> i32 { let v = 1; #[cfg(feature = \"x\")] let v = \"s\"; let w = v /*1*/; w }\n\
        pub struct P { pub a: i32 }\n\
        pub struct Q { pub a: String }\n\
        pub fn d() -> i32 { let p = P { a: 1 }; #[cfg(feature = \"x\")] let p = Q { a: String::new() }; p.a /*2*/ }\n\
        pub fn inner() {}\n\
        pub fn e() -> i32 { #[cfg(feature = \"x\")] { inner /*3*/(); } 1 }\n\
        pub enum E { #[cfg(feature = \"x\")] V, W }\n\
        pub fn f() -> E { E::V /*4*/ }\n\
        pub struct S { #[cfg(feature = \"x\")] pub x: i32, pub y: i32 }\n\
        pub fn s(v: S) -> i32 { v.x /*5*/ }\n\
        pub fn m(x: i32) -> i32 { match x { #[cfg(feature = \"x\")] 1 => { inner /*6*/(); 1 } _ => 0 } }\n\
        pub fn t(v: S) -> i32 { inner /*7*/(); v.y /*8*/ }\n";
    let g = Graph::new("rust_review3_f20", &[(LIB, src)]);
    g.not_resolved_to((LIB, "^v /*1*/"), (LIB, "let ^v = \"s\""));
    g.not_resolved_to((LIB, "p.^a /*2*/"), (LIB, "pub ^a: String"));
    for site in ["^inner /*3*/", "E::^V /*4*/", "v.^x /*5*/", "^inner /*6*/"] {
        g.not_resolved((LIB, site));
    }
    g.resolves((LIB, "^inner /*7*/"), (LIB, "pub fn ^inner"));
    g.resolves((LIB, "v.^y /*8*/"), (LIB, "pub ^y: i32"));
}

/// Finding 21: an inherent impl for some instantiations of a type (`impl Foo<i32>`, or `impl Bar` with a default
/// parameter) does not prove `T::f` for every instantiation.
#[test]
fn inherent_impls_for_one_instantiation_are_not_proofs() {
    let src = "pub struct Foo<T>(pub T);\n\
        impl Foo<i32> { pub fn f() -> i32 { 1 } }\n\
        pub trait Tf { fn f() -> String; }\n\
        impl Tf for Foo<u32> { fn f() -> String { String::new() } }\n\
        pub fn n3() -> String { Foo::<u32>::f /*1*/() }\n\
        pub type A = Foo<u32>;\n\
        pub fn n3b() -> String { A::f /*2*/() }\n\
        pub struct Bar<T = i32>(pub T);\n\
        impl Bar { pub fn g() -> i32 { 1 } }\n\
        pub trait Tg { fn g() -> String; }\n\
        impl Tg for Bar<u32> { fn g() -> String { String::new() } }\n\
        pub fn n3c() -> String { Bar::<u32>::g /*3*/() }\n\
        pub struct Gen<T, U>(pub T, pub U);\n\
        impl<X, Y> Gen<Y, X> { pub fn h() -> i32 { 1 } }\n\
        pub fn n3d() -> i32 { Gen::<u8, u16>::h /*4*/() }\n\
        impl<X> Gen<X, X> { pub fn same() -> i32 { 1 } }\n\
        pub fn n3e() -> i32 { Gen::<u8, u8>::same /*5*/() }\n";
    let g = Graph::new("rust_review3_f21", &[(LIB, src)]);
    let inherent = (LIB, "pub fn ^f() -> i32");
    g.not_resolved_to((LIB, "::^f /*1*/"), inherent);
    g.not_resolved_to((LIB, "A::^f /*2*/"), inherent);
    g.not_resolved_to((LIB, "::^g /*3*/"), (LIB, "pub fn ^g() -> i32"));
    g.resolves((LIB, "::^h /*4*/"), (LIB, "pub fn ^h"));
    g.not_resolved((LIB, "::^same /*5*/"));
}

/// Finding 22: `pub(in path)` is visible only inside that path.
#[test]
fn restricted_visibility_follows_its_path() {
    let src = "pub struct S;\n\
        pub mod a {\n\
        impl super::S { pub(in crate::a) fn qux() -> i32 { 1 } }\n\
        pub fn inside() -> i32 { super::S::qux /*in*/() }\n\
        }\n\
        pub trait Tq { fn qux() -> String; }\n\
        impl Tq for S { fn qux() -> String { String::new() } }\n\
        pub fn n4() -> String { S::qux /*1*/() }\n\
        pub mod m {\n\
        pub struct Inner { pub x: String }\n\
        pub struct V { pub(in crate::m) x: i32, pub inner: Inner }\n\
        impl std::ops::Deref for V { type Target = Inner; fn deref(&self) -> &Inner { &self.inner } }\n\
        pub fn own(v: &V) -> i32 { v.x /*own*/ }\n\
        }\n\
        pub fn h(v: &m::V) -> &String { &v.x /*2*/ }\n";
    let g = Graph::new("rust_review3_f22", &[(LIB, src)]);
    let qux = (LIB, "pub(in crate::a) fn ^qux");
    g.not_resolved_to((LIB, "S::^qux /*1*/"), qux);
    g.resolves((LIB, "S::^qux /*in*/"), qux);
    let x = (LIB, "pub(in crate::m) ^x");
    g.not_resolved_to((LIB, "v.^x /*2*/"), x);
    g.resolves((LIB, "v.^x /*own*/"), x);
}

/// Finding 23: block-level import paths, generic bounds and type paths start from the block's own items and globs.
#[test]
fn block_level_imports_and_bounds_see_block_items() {
    let src = "pub enum E { A, B }\n\
        pub fn n5() -> i32 { enum E { A, B, } use E::*; let _ = B /*1*/; 1 }\n\
        pub trait B6 { fn f() -> i32; }\n\
        pub fn n5c() -> String { trait B6 { fn f() -> String; } impl B6 for () { fn f() -> String { String::new() } } fn inner<T: B6>() -> String { T::f /*2*/() } inner::<()>() }\n\
        pub enum K { P, Q }\n\
        pub fn n5d() -> i32 { enum K { P, Q, } use K::P as Z; let _ = Z /*3*/; 1 }\n\
        pub struct Inner { pub x: i32 }\n\
        mod gm { pub struct Inner { pub x: String } }\n\
        pub fn n5e() -> String { use gm::*; let i: Inner = Inner { x: String::new() }; i.x /*4*/ }\n\
        pub fn n5g() -> i32 { use K::*; enum K { P, Q, R } let _ = R /*6*/; 1 }\n\
        pub mod km { pub enum K { Q, P } }\n\
        pub fn n5h() -> i32 { use K::Q as W; use km::K; let _ = W /*7*/; 1 }\n\
        pub fn n5f() -> String { trait B6 { fn f() -> String ; } fn inner<T>() -> String where T: B6 { T::f /*5*/() } String::new() }\n";
    let cargo = (
        "Cargo.toml",
        "[package]\nname = \"b\"\nedition = \"2021\"\n",
    );
    let g = Graph::new("rust_review3_f23", &[cargo, (LIB, src)]);
    g.not_resolved_to((LIB, "^B /*1*/"), (LIB, "pub enum E { A, ^B }"));
    g.not_resolved_to((LIB, "use ^E::*"), (LIB, "pub enum ^E"));
    g.not_resolved_to((LIB, "T::^f /*2*/"), (LIB, "fn ^f() -> i32;"));
    g.not_resolved_to((LIB, "^Z /*3*/"), (LIB, "pub enum K { ^P"));
    g.not_resolved_to((LIB, "i.^x /*4*/"), (LIB, "pub ^x: i32"));
    // with the block's items in view they resolve
    g.resolves((LIB, "^B /*1*/"), (LIB, "enum E { A, ^B, }"));
    g.resolves(
        (LIB, "T::^f /*2*/"),
        (LIB, "trait B6 { fn ^f() -> String; }"),
    );
    g.resolves((LIB, "^Z /*3*/"), (LIB, "enum K { ^P, Q, }"));
    g.resolves((LIB, "T::^f /*5*/"), (LIB, "fn ^f() -> String ; }"));
    // a block's items and imports are in view of all its use paths, whatever their order
    g.resolves((LIB, "^R /*6*/"), (LIB, "Q, ^R }"));
    g.resolves((LIB, "^W /*7*/"), (LIB, "km { pub enum K { ^Q"));
    // in edition 2015 a use path starts at the crate root: with the edition unknown, both readings stay
    let g = Graph::new("rust_review3_f23_unknown", &[(LIB, src)]);
    g.not_resolved((LIB, "^B /*1*/"));
}

/// Finding 24: an identifier pattern is a path when a constant, static, unit struct or unit variant of that name is in
/// scope, whatever its letter case.
#[test]
fn identifier_patterns_that_name_constants_are_paths() {
    let src = "#[allow(non_upper_case_globals)] pub const zero: i32 = 0;\n\
        pub fn n6(x: i32) -> &'static i32 { match x { zero => &zero /*1*/, _ => &1 } }\n\
        pub struct Unit;\n\
        pub fn n6b() -> &'static Unit { let Unit = Unit; &Unit /*2*/ }\n\
        pub fn n6c(y: i32) -> i32 { let w = y; w /*3*/ }\n\
        pub fn n6d(o: Option<i32>) -> i32 { match o { None => 0, Some(v) => v /*4*/ } }\n\
        #[allow(non_upper_case_globals)]\n\
        pub fn n6e(x: i32) -> i32 { const one: i32 = 1; match x { one => one /*5*/, _ => 0 } }\n\
        pub fn n6f(x: i32) -> i32 { use self::zero as z; match x { z => z /*6*/, _ => 1 } }\n\
        pub fn n6g(x: i32) -> i32 { let mut m = x; m += 1; m /*7*/ }\n\
        mod mm { macro_rules! mk { () => { pub const k: i32 = 1; } } mk!(); pub fn f(x: i32) -> i32 { match x { k => k /*8*/, _ => 0 } } }\n";
    let g = Graph::new("rust_review3_f24", &[(LIB, src)]);
    let zero = (LIB, "pub const ^zero");
    g.not_resolved_to((LIB, "&^zero /*1*/"), (LIB, "{ ^zero =>"));
    g.not_resolved_to((LIB, "&^Unit /*2*/"), (LIB, "let ^Unit"));
    g.not_resolved_to((LIB, "^one /*5*/"), (LIB, "{ ^one =>"));
    g.not_resolved_to((LIB, "^z /*6*/"), (LIB, "{ ^z =>"));
    g.resolves((LIB, "&^zero /*1*/"), zero);
    g.resolves((LIB, "&^Unit /*2*/"), (LIB, "pub struct ^Unit"));
    g.resolves((LIB, "^w /*3*/"), (LIB, "let ^w"));
    g.resolves((LIB, "^v /*4*/"), (LIB, "Some(^v)"));
    g.resolves((LIB, "^one /*5*/"), (LIB, "const ^one"));
    g.resolves((LIB, "^m /*7*/"), (LIB, "let mut ^m"));
    // an item-level macro may define a constant of that name
    g.not_resolved((LIB, "^k /*8*/"));
}

/// Finding 25: deep but valid files are indexed without overflowing the stack, in about linear time; sites nested too
/// deep for the walk are left out, and the rest still resolve.
#[test]
fn deep_files_are_indexed_without_overflow() {
    let mut src = String::from(
        "pub fn target() -> i32 { 1 }\npub fn chain(x: i32) -> i32 {\nif x == 0 { target() }",
    );
    for i in 1..2000 {
        src.push_str(&format!(" else if x == {i} {{ target() + {i} }}"));
    }
    src.push_str(" else { 0 }\n}\n");
    let n = 5000;
    src.push_str(&format!(
        "pub fn parens() -> i32 {{ {}target(){} }}\n",
        "(".repeat(n),
        ")".repeat(n)
    ));
    src.push_str(&format!(
        "pub fn blocks() -> i32 {{ {}target(){} }}\n",
        "{".repeat(n),
        "}".repeat(n)
    ));
    src.push_str(&format!(
        "pub fn sum() -> i32 {{ target(){} }}\n",
        " + 1".repeat(n)
    ));
    src.push_str(&format!(
        "pub fn macro_args() {{ m!({}x{}); }}\n",
        "(".repeat(n),
        ")".repeat(n)
    ));
    src.push_str(&format!(
        "pub fn path() {{ let _ = a{}; }}\n",
        "::a".repeat(n)
    ));
    src.push_str("pub struct Node { pub next: Option<Box<Node>>, pub v: i32 }\n");
    src.push_str(&format!(
        "pub fn fields(n: Node) -> i32 {{ n{}.v }}\n",
        ".next".repeat(n)
    ));
    src.push_str(&format!(
        "pub fn pattern() {{ let {}x{} = 1; }}\n",
        "(".repeat(n),
        ")".repeat(n)
    ));
    src.push_str(&format!("pub type Deep = {}i32;\n", "&".repeat(n)));
    src.push_str(&format!(
        "pub type Nest = {}i32{};\n",
        "Vec<".repeat(n),
        ">".repeat(n)
    ));
    src.push_str(&format!(
        "{}{}\n",
        "pub fn nest() { ".repeat(n),
        " }".repeat(n)
    ));
    src.push_str(&format!(
        "{}{}\n",
        "pub mod nest { ".repeat(n),
        " }".repeat(n)
    ));
    src.push_str(&format!("use {}x{};\n", "a::{".repeat(n), "}".repeat(n)));
    src.push_str("pub fn last() -> i32 { target /*last*/() }\n");
    let started = std::time::Instant::now();
    let g = Graph::new("rust_review3_f25", &[(LIB, &src)]);
    g.resolves((LIB, "^target /*last*/"), (LIB, "pub fn ^target"));
    g.resolves((LIB, "{ ^target() }"), (LIB, "pub fn ^target"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "took {:?}",
        started.elapsed()
    );
}

/// Finding 25: long chains of re-exports, globs and aliases are resolved without overflowing the stack; past the
/// nesting bound a site is not proven.
#[test]
fn long_import_chains_do_not_overflow() {
    let n = 3000;
    let mut src = String::from("pub mod m0 { pub fn f() -> i32 { 1 } }\npub use m0::f as f0;\n");
    for i in 1..n {
        src.push_str(&format!("pub use self::f{} as f{i};\n", i - 1));
    }
    src.push_str(&format!(
        "pub fn g() -> i32 {{ f{} /*far*/() + f3 /*near*/() }}\n",
        n - 1
    ));
    for i in 1..n {
        src.push_str(&format!(
            "pub mod g{i} {{ pub use super::{}::*; }}\n",
            if i == 1 {
                "m0".to_string()
            } else {
                format!("g{}", i - 1)
            }
        ));
    }
    src.push_str(&format!(
        "pub fn h() -> i32 {{ g{}::f /*glob far*/() + g3::f /*glob near*/() }}\n",
        n - 1
    ));
    src.push_str("pub struct S;\nimpl S { pub fn new() -> S { S } }\npub type A0 = S;\n");
    for i in 1..n {
        src.push_str(&format!("pub type A{i} = A{};\n", i - 1));
    }
    src.push_str(&format!(
        "pub fn k() -> S {{ A{}::new /*alias far*/(); A3::new /*alias near*/() }}\n",
        n - 1
    ));
    let g = Graph::new("rust_review3_f25_chain", &[(LIB, &src)]);
    let f = (LIB, "pub fn ^f()");
    g.not_resolved((LIB, &format!("^f{} /*far*/", n - 1)));
    g.resolves((LIB, "^f3 /*near*/"), f);
    g.not_resolved((LIB, "::^f /*glob far*/"));
    g.resolves((LIB, "::^f /*glob near*/"), f);
    g.not_resolved((LIB, "::^new /*alias far*/"));
    g.resolves((LIB, "::^new /*alias near*/"), (LIB, "pub fn ^new"));
}

/// Finding 27: an inherent impl whose parameters are bounded, or that has a where clause, does not cover every
/// instantiation.
#[test]
fn bounded_inherent_impls_are_not_proofs() {
    let src = "pub struct Foo<T>(pub T);\n\
        impl<T: Copy> Foo<T> { pub fn f() -> i32 { 1 } }\n\
        pub trait Tf { fn f() -> String; }\n\
        impl Tf for Foo<String> { fn f() -> String { String::new() } }\n\
        pub fn n() -> String { Foo::<String>::f /*1*/() }\n\
        pub struct Bar<T>(pub T);\n\
        impl<T> Bar<T> where T: Copy { pub fn g() -> i32 { 1 } }\n\
        pub trait Tg { fn g() -> String; }\n\
        impl Tg for Bar<String> { fn g() -> String { String::new() } }\n\
        pub type B = Bar<String>;\n\
        pub fn m() -> String { B::g /*2*/() }\n\
        pub struct Un<T: ?Sized>(pub Box<T>);\n\
        impl<'a, T: ?Sized + 'a> Un<T> { pub fn h() -> i32 { 1 } }\n\
        pub fn k() -> i32 { Un::<str>::h /*3*/() }\n";
    let g = Graph::new("rust_review4_f27", &[(LIB, src)]);
    g.not_resolved_to((LIB, "::^f /*1*/"), (LIB, "pub fn ^f() -> i32"));
    g.not_resolved_to((LIB, "B::^g /*2*/"), (LIB, "pub fn ^g() -> i32"));
    // `?Sized` and lifetime bounds restrict no instantiation
    g.resolves((LIB, "::^h /*3*/"), (LIB, "pub fn ^h"));
}

/// Finding 32: a type parameter declared `?Sized` on the type but not on the impl restricts the impl to sized
/// arguments: the impl does not cover every instantiation.
#[test]
fn implicitly_sized_impls_are_not_proofs() {
    let src = "pub struct Un<T: ?Sized>(pub Box<T>);\n\
        impl<T> Un<T> { pub fn h() -> i32 { 1 } }\n\
        pub trait Th { fn h() -> String; }\n\
        impl Th for Un<str> { fn h() -> String { String::new() } }\n\
        pub fn k() -> String { Un::<str>::h /*1*/() }\n\
        pub struct W<T>(pub Box<T>) where T: ?Sized;\n\
        impl<T> W<T> { pub fn w() -> i32 { 1 } }\n\
        pub trait Tw { fn w() -> String; }\n\
        impl Tw for W<str> { fn w() -> String { String::new() } }\n\
        pub fn m() -> String { W::<str>::w /*2*/() }\n\
        pub struct V<T: ?Sized>(pub Box<T>);\n\
        impl<T: ?Sized> V<T> { pub fn v() -> i32 { 1 } }\n\
        pub fn o() -> i32 { V::<str>::v /*3*/() }\n";
    let g = Graph::new("rust_review5_f32", &[(LIB, src)]);
    g.not_resolved_to((LIB, "::^h /*1*/"), (LIB, "pub fn ^h() -> i32"));
    g.not_resolved_to((LIB, "::^w /*2*/"), (LIB, "pub fn ^w() -> i32"));
    g.resolves((LIB, "::^v /*3*/"), (LIB, "pub fn ^v"));
    // the reviewer's input
    let src = "pub struct Foo<T: ?Sized>(pub Box<T>);\n\
        impl<T> Foo<T> { pub fn f() -> i32 { 1 } }\n\
        pub trait Tf { fn f() -> String; }\n\
        impl Tf for Foo<str> { fn f() -> String { String::new() } }\n\
        pub fn n() -> String { Foo::<str>::f() }\n";
    let g = Graph::new("rust_review5_f32_reviewer", &[(LIB, src)]);
    g.not_resolved_to((LIB, "::^f()"), (LIB, "pub fn ^f() -> i32"));
}

/// Finding 28: code past the depth bound may bind names that shadow shallower sites: those sites are not proven.
#[test]
fn code_past_the_depth_bound_proves_nothing_it_may_shadow() {
    let n = 200;
    let src = format!(
        "pub fn p() -> &'static str {{ let x = \"a\"; let {}x{} = \"s\"; x /*1*/ }}\n\
        mod a {{ pub fn f() -> i32 {{ 1 }} }}\n\
        mod b {{ pub fn f() -> String {{ String::new() }} }}\n\
        use a::*;\n\
        use b::{}f{};\n\
        pub fn g() -> String {{ f /*2*/() }}\n",
        "(".repeat(n),
        ")".repeat(n),
        "{".repeat(n),
        "}".repeat(n)
    );
    let g = Graph::new("rust_review4_f28", &[(LIB, &src)]);
    g.not_resolved_to((LIB, "^x /*1*/"), (LIB, "let ^x = \"a\""));
    g.not_resolved_to((LIB, "^f /*2*/"), (LIB, "pub fn ^f() -> i32"));
    // finding 31, the reviewer's inputs: a shorthand field pattern past the bound, in a let and in a match arm
    let src = format!(
        "pub struct S {{ pub x: i32 }}\n\
        pub fn p(s: S) -> i32 {{ let x = \"a\"; let _ = x; let {}S {{ x }}{} = s; x /*1*/ }}\n\
        pub fn q(s: S) -> i32 {{ let x = \"a\"; let _ = x; match s {{ {}S {{ x }}{} => x /*2*/ }} }}\n",
        "(".repeat(n),
        ")".repeat(n),
        "(".repeat(n),
        ")".repeat(n)
    );
    let g = Graph::new("rust_review5_f31_reviewer", &[(LIB, &src)]);
    g.not_resolved_to((LIB, "^x /*1*/"), (LIB, "{ let ^x = \"a\"; let _ = x; let"));
    g.not_resolved_to(
        (LIB, "^x /*2*/"),
        (LIB, "{ let ^x = \"a\"; let _ = x; match"),
    );
}

/// Finding 31: past the depth bound, every identifier-like node may bind or name: shorthand field patterns too.
#[test]
fn shorthand_fields_past_the_depth_bound_prove_nothing() {
    let n = 200;
    let src = format!(
        "pub struct Q {{ pub x: &'static str, pub y: &'static str }}\n\
        pub fn p() -> &'static str {{ let x = \"a\"; let {}Q {{ x, .. }}{} = Q {{ x: \"s\", y: \"t\" }}; x /*1*/ }}\n\
        pub fn r(q: Q) -> &'static str {{ let y = \"a\"; if let {}Q {{ y, .. }}{} = q {{ y /*2*/ }} else {{ y /*3*/ }} }}\n",
        "(".repeat(n),
        ")".repeat(n),
        "(".repeat(n),
        ")".repeat(n)
    );
    let g = Graph::new("rust_review5_f31", &[(LIB, &src)]);
    g.not_resolved_to((LIB, "^x /*1*/"), (LIB, "let ^x = \"a\""));
    g.not_resolved_to((LIB, "^y /*2*/"), (LIB, "let ^y = \"a\""));
}

/// Finding 29: an item or binding under an unknown cfg does not decide whether an identifier pattern binds.
#[test]
fn conditional_items_do_not_decide_identifier_patterns() {
    let src = "#[allow(non_upper_case_globals)] pub const zero: i32 = 0;\n\
        pub fn n(x: i32) -> &'static i32 { #[cfg(feature = \"x\")] #[allow(dead_code)] fn zero() {} match x { zero => &zero /*1*/, _ => &1 } }\n\
        pub fn n2(x: i32) -> &'static i32 { #[cfg(feature = \"x\")] let zero = 5; match x { zero => &zero /*3*/, _ => &1 } }\n";
    let g = Graph::new("rust_review4_f29a", &[(LIB, src)]);
    g.not_resolved_to((LIB, "&^zero /*1*/"), (LIB, "{ ^zero => &zero /*1*/"));
    g.not_resolved_to((LIB, "&^zero /*3*/"), (LIB, "{ ^zero => &zero /*3*/"));
    let src = "mod c { pub const zero: i32 = 0; }\n\
        use c::*;\n\
        #[cfg(feature = \"x\")] fn zero() {}\n\
        pub fn n(x: i32) -> &'static i32 { match x { zero => &zero /*2*/, _ => &1 } }\n";
    let g = Graph::new("rust_review4_f29b", &[(LIB, src)]);
    g.not_resolved_to((LIB, "&^zero /*2*/"), (LIB, "{ ^zero =>"));
}

/// Findings 30, 33 and 34 and the audit of review 5: every resolution input that lives in another file re-resolves the
/// sites that depend on it, also when they reach it under another name: an update equals a full rebuild after each
/// step.
#[test]
fn rust_updates_equal_full_builds() {
    let base = tmp("rust_review4_f30");
    let (root, data) = (base.join("root"), base.join("data"));
    let cargo = |edition: &str| format!("[package]\nname = \"g\"\nedition = \"{edition}\"\n");
    let lib = |macro_first: bool, cfg_d: bool| {
        let mac = "macro_rules! mm { () => { 1 } }\n";
        format!(
            "{}pub mod a;\npub mod b;\npub mod c;\n{}pub mod d;\npub mod e;\npub mod m;\npub mod n;\npub mod p;\npub mod t;\npub mod u;\npub mod v;\n{}pub mod r;\n",
            if macro_first { mac } else { "" },
            if cfg_d {
                "#[cfg(feature = \"x\")]\n"
            } else {
                ""
            },
            if macro_first { "" } else { mac },
        )
    };
    put(&root, "Cargo.toml", cargo("2021"));
    put(&root, "src/lib.rs", lib(true, false));
    put(&root, "src/a.rs", "pub struct Foo(pub i32);\n");
    put(
        &root,
        "src/b.rs",
        "impl crate::a::Foo { pub fn f() -> i32 { 1 } }\n",
    );
    put(
        &root,
        "src/d.rs",
        "pub fn h() -> i32 { 1 }\npub fn k() -> i32 { 1 }\n",
    );
    put(
        &root,
        "src/e.rs",
        "pub fn h() -> String { String::new() }\n",
    );
    put(&root, "src/m.rs", "pub use crate::d::*;\n");
    put(
        &root,
        "src/c.rs",
        "use crate::a::Foo;\nuse crate::m::*;\npub fn g() -> i32 { Foo::f() + k() }\npub fn j() -> i32 { h() }\n",
    );
    // n1–n3: a type reached through a renamed import and a type alias
    put(
        &root,
        "src/n.rs",
        "use crate::a::Foo as F;\nuse crate::m::k as kk;\npub type A = crate::a::Foo;\n\
         pub fn n1() -> i32 { F::f() }\npub fn n2() -> i32 { A::f() }\npub fn n3() -> i32 { F(1).0 }\npub fn n4() -> i32 { kk() }\n",
    );
    // a field's type through an alias, and a generic bound's trait through a re-export
    put(
        &root,
        "src/t.rs",
        "pub type Q = crate::u::R;\npub use crate::u::Tr;\n",
    );
    put(
        &root,
        "src/u.rs",
        "pub trait Tr { fn f() -> i32 { 1 } }\npub struct R { pub z: i32 }\n",
    );
    put(
        &root,
        "src/v.rs",
        "pub trait Tr { fn f() -> i32 { 2 } }\npub struct S { pub z: i32 }\n",
    );
    put(
        &root,
        "src/p.rs",
        "pub struct P { pub q: crate::t::Q }\npub fn w(p: P) -> i32 { p.q.z }\npub fn y<T: crate::t::Tr>() -> i32 { T::f() }\n",
    );
    // a macro in textual scope from the parent file, and a path whose start depends on the edition
    put(
        &root,
        "src/r.rs",
        "use d::k;\npub fn r1() -> i32 { mm!() + k() }\n",
    );
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(dump(&data), rust_full_dump(&root, &base.join("full0")));
    let deep = format!(
        "pub use crate::d::*;\npub use crate::e::{}h, k{};\n",
        "{".repeat(200),
        "}".repeat(200)
    );
    let steps: Vec<(&str, Option<String>)> = vec![
        // 0–1: the generic parameter count (finding 30; n1, n2)
        ("src/a.rs", Some("pub struct Foo<T = i32>(pub T);\n".into())),
        ("src/a.rs", Some("pub struct Foo(pub i32);\n".into())),
        // 2–3: code past the depth bound, also reached through a renamed import
        ("src/m.rs", Some(deep)),
        ("src/m.rs", Some("pub use crate::d::*;\n".into())),
        // 4–6: globs re-pointed and put under a cfg
        ("src/m.rs", Some("pub use crate::e::*;\n".into())),
        (
            "src/m.rs",
            Some("#[cfg(feature = \"x\")]\npub use crate::d::*;\n".into()),
        ),
        ("src/m.rs", Some("pub use crate::d::*;\n".into())),
        // 7–8: a module declaration under a cfg
        ("src/lib.rs", Some(lib(true, true))),
        ("src/lib.rs", Some(lib(true, false))),
        // 9–10: the struct form (n3)
        ("src/a.rs", Some("pub struct Foo { pub x: i32 }\n".into())),
        ("src/a.rs", Some("pub struct Foo(pub i32);\n".into())),
        // 11–12: the type removed, reached through a renamed import and an alias
        ("src/a.rs", Some("pub struct Bar(pub i32);\n".into())),
        ("src/a.rs", Some("pub struct Foo(pub i32);\n".into())),
        // 13–14: an item-level macro (finding 34)
        (
            "src/m.rs",
            Some("pub use crate::d::*;\nsome_items!();\n".into()),
        ),
        ("src/m.rs", Some("pub use crate::d::*;\n".into())),
        // 15: a field's type through an alias
        (
            "src/t.rs",
            Some("pub type Q = crate::v::S;\npub use crate::u::Tr;\n".into()),
        ),
        // 16: a generic bound's trait through a re-export
        (
            "src/t.rs",
            Some("pub type Q = crate::v::S;\npub use crate::v::Tr;\n".into()),
        ),
        // 17–18: a macro moved after, then before, the module declaration it is in textual scope for
        ("src/lib.rs", Some(lib(false, false))),
        ("src/lib.rs", Some(lib(true, false))),
        // 19–20: the edition
        ("Cargo.toml", Some(cargo("2015"))),
        ("Cargo.toml", Some(cargo("2021"))),
        // 21–22: a second file for a module, added and removed
        ("src/a/mod.rs", Some("pub struct Foo(pub i32);\n".into())),
        ("src/a/mod.rs", None),
    ];
    for (i, (path, text)) in steps.iter().enumerate() {
        match text {
            Some(text) => put(&root, path, text),
            None => std::fs::remove_file(root.join(path)).unwrap(),
        }
        ix.update(&[path.to_string()]).unwrap();
        assert_eq!(
            dump(&data),
            rust_full_dump(&root, &base.join(format!("full{}", i + 1))),
            "step {i}"
        );
    }
}

/// Siblings of finding 29: a block import, an item of a module, or a block const under an unknown cfg decides nothing.
#[test]
fn conditional_imports_and_modules_do_not_decide_identifier_patterns() {
    let src = "pub mod c { #[allow(non_upper_case_globals)] pub const zero: i32 = 0; }\n\
        pub fn n(x: i32) -> &'static i32 { #[cfg(feature = \"x\")] use c::zero; match x { zero => &zero /*1*/, _ => &1 } }\n\
        #[cfg(feature = \"x\")] pub mod d { #[allow(non_upper_case_globals)] pub const one: i32 = 1; }\n\
        use d::one;\n\
        pub fn m(x: i32) -> &'static i32 { match x { one => &one /*2*/, _ => &1 } }\n\
        pub fn o(x: i32) -> &'static i32 { #[cfg(feature = \"x\")] #[allow(non_upper_case_globals)] const two: i32 = 2; match x { two => &two /*3*/, _ => &1 } }\n";
    let g = Graph::new("rust_review4_f29c", &[(LIB, src)]);
    g.not_resolved_to((LIB, "&^zero /*1*/"), (LIB, "{ ^zero => &zero /*1*/"));
    g.not_resolved((LIB, "&^one /*2*/"));
    g.not_resolved((LIB, "&^two /*3*/"));
}

/// Index the files, then apply each step (a path and its new text, or none to delete it) and compare the update with
/// a full rebuild.
fn update_equals_full(name: &str, files: &[(&str, &str)], steps: &[(&str, Option<&str>)]) {
    let base = tmp(name);
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"g\"\nedition = \"2021\"\n",
    );
    for (path, text) in files {
        put(&root, path, text);
    }
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(dump(&data), rust_full_dump(&root, &base.join("full0")));
    for (i, (path, text)) in steps.iter().enumerate() {
        match text {
            Some(text) => put(&root, path, text),
            None => std::fs::remove_file(root.join(path)).unwrap(),
        }
        ix.update(&[path.to_string()]).unwrap();
        assert_eq!(
            dump(&data),
            rust_full_dump(&root, &base.join(format!("full{}", i + 1))),
            "{name} step {i}"
        );
    }
}

/// A2 (rust-crawdad seed 4): a module file removed or added changes what a glob of that module imports, so every site
/// of the modules that glob-import it, and of those that glob-import them, follows.
#[test]
fn globs_of_module_files_added_or_removed_update_like_full_builds() {
    let builder = "use crate::utils;\npub(crate) use utils::*;\nstruct Record;\nfn f() { let _ = Record; }\nfn b() { let _ = Record; use utils::*; }\nfn c() { let _ = Record; use crate::utils::*; }\npub mod inner { use super::*; fn g() { let _ = Record; } }\n";
    update_equals_full(
        "rust_a2_crawdad_4",
        &[
            (
                "src/lib.rs",
                "compile_error!(\"x\");\nmod utils;\nmod builder;\nmod other;\n",
            ),
            ("src/utils.rs", "pub fn u() {}\n"),
            ("src/builder.rs", builder),
            (
                "src/other.rs",
                "use crate::builder::*;\nstruct Record;\nfn h() { let _ = Record; }\n",
            ),
        ],
        &[
            ("src/utils.rs", None),
            ("src/utils.rs", Some("pub fn u() {}\n")),
            (".gitignore", Some("src/utils.rs\n")),
            (".gitignore", Some("")),
        ],
    );
}

/// A2 (rust-crawdad, seed 82 of the extended generator): a lookup through `Self` of a trait impl whose type is unknown
/// found nothing but was marked ambiguous; an unresolved `ambiguous_name` edge needs candidates, so the full build failed.
#[test]
fn ambiguity_without_candidates_does_not_fail_the_build() {
    let g = Graph::new(
        "rust_a2_crawdad_82",
        &[(
            LIB,
            "impl fmt::Display for E {\n    Self::Scale(e) => e.fmt(f),\n}\n",
        )],
    );
    g.not_resolved((LIB, "Self::^Scale"));
}

/// PR #11 review 1, finding 1: a glob through a `use … as` module alias sees a module whose item macros changed.
#[test]
fn globs_through_module_aliases_update_like_full_builds() {
    for (i, c) in [
        "use crate::m as q;\nuse q::*;\nuse crate::d::*;\npub fn h() { foo(); }\n",
        "use crate::m as q;\nuse q::*;\npub fn h() { foo(); }\n",
    ]
    .iter()
    .enumerate()
    {
        update_equals_full(
            &format!("rust_pr11_f1_{i}"),
            &[
                ("src/lib.rs", "pub mod m;\npub mod d;\npub mod c;\n"),
                ("src/m.rs", "pub fn a() {}\n"),
                ("src/d.rs", "pub fn foo() {}\n"),
                ("src/c.rs", c),
            ],
            &[("src/m.rs", Some("pub fn a() {}\nmake!{}\n"))],
        );
    }
}

/// Finding 2: other crates of the package reach the library root by the package name.
#[test]
fn the_library_reached_by_the_package_name_updates_like_full_builds() {
    let macro_step = ("src/lib.rs", Some("pub fn a() {}\nmake!{}\n"));
    let glob_step = (
        "src/lib.rs",
        Some("pub fn a() {}\npub use std::collections::*;\n"),
    );
    for (i, (main, step)) in [
        (
            "mod d;\nuse g::*;\nuse d::*;\nfn main() { foo(); }\n",
            macro_step,
        ),
        ("fn main() { g::foo(); }\n", macro_step),
        ("use g::*;\nfn main() { foo(); }\n", macro_step),
        ("use g::*;\nfn main() { foo(); }\n", glob_step),
    ]
    .into_iter()
    .enumerate()
    {
        update_equals_full(
            &format!("rust_pr11_f2_{i}"),
            &[
                ("src/lib.rs", "pub fn a() {}\n"),
                ("src/d.rs", "pub fn foo() {}\n"),
                ("src/main.rs", main),
            ],
            &[step],
        );
    }
}

/// Finding 3: a `super::super` glob removed, then added back.
#[test]
fn globs_of_grandparents_update_like_full_builds() {
    update_equals_full(
        "rust_pr11_f3",
        &[
            ("src/lib.rs", "pub mod a;\npub mod c;\npub fn foo() {}\n"),
            ("src/a.rs", "pub mod b;\n"),
            ("src/a/b.rs", "pub use super::super::*;\npub fn z() {}\n"),
            ("src/c.rs", "use crate::a::b::*;\npub fn h() { foo(); }\n"),
        ],
        &[
            ("src/a/b.rs", Some("pub fn z() {}\n")),
            (
                "src/a/b.rs",
                Some("pub use super::super::*;\npub fn z() {}\n"),
            ),
        ],
    );
}

/// Finding 4: a module re-export re-pointed, with a glob through it, in the crate root or in another module.
#[test]
fn re_pointed_module_re_exports_update_like_full_builds() {
    update_equals_full(
        "rust_pr11_f4_0",
        &[
            (
                "src/lib.rs",
                "pub mod m;\npub mod n;\npub mod c;\npub use crate::m as q;\n",
            ),
            ("src/m.rs", "pub fn foo() {}\n"),
            ("src/n.rs", "pub fn bar() {}\n"),
            ("src/c.rs", "use crate::q::*;\npub fn h() { foo(); }\n"),
        ],
        &[(
            "src/lib.rs",
            Some("pub mod m;\npub mod n;\npub mod c;\npub use crate::n as q;\n"),
        )],
    );
    update_equals_full(
        "rust_pr11_f4_1",
        &[
            (
                "src/lib.rs",
                "pub mod m;\npub mod n;\npub mod r;\npub mod c;\n",
            ),
            ("src/m.rs", "pub fn foo() {}\n"),
            ("src/n.rs", "pub fn bar() {}\n"),
            ("src/r.rs", "pub use crate::m as q;\n"),
            ("src/c.rs", "use crate::r::q::*;\npub fn h() { foo(); }\n"),
        ],
        &[("src/r.rs", Some("pub use crate::n as q;\n"))],
    );
}

/// Finding 33, the reviewer's inputs n1–n3: a type reached through a renamed import or a type alias.
#[test]
fn types_reached_under_other_names_update_like_full_builds() {
    let lib = "pub mod a;\npub mod b;\npub mod c;\n";
    let impl_f = "impl crate::a::Foo { pub fn f() -> i32 { 1 } }\n";
    let generic = [("src/a.rs", Some("pub struct Foo<T = i32>(pub T);\n"))];
    update_equals_full(
        "rust_review5_n1",
        &[
            ("src/lib.rs", lib),
            ("src/a.rs", "pub struct Foo(pub i32);\n"),
            ("src/b.rs", impl_f),
            (
                "src/c.rs",
                "use crate::a::Foo as Bar;\npub fn g() -> i32 { Bar::f() }\n",
            ),
        ],
        &generic,
    );
    update_equals_full(
        "rust_review5_n2",
        &[
            ("src/lib.rs", lib),
            ("src/a.rs", "pub struct Foo(pub i32);\n"),
            ("src/b.rs", impl_f),
            (
                "src/c.rs",
                "pub type B = crate::a::Foo;\npub fn g() -> i32 { B::f() }\n",
            ),
        ],
        &generic,
    );
    update_equals_full(
        "rust_review5_n3",
        &[
            ("src/lib.rs", "pub mod a;\npub mod c;\n"),
            ("src/a.rs", "pub struct S { pub x: i32 }\n"),
            (
                "src/c.rs",
                "use crate::a::S as T;\npub fn g() -> T { T(1) }\n",
            ),
        ],
        &[("src/a.rs", Some("pub struct S(pub i32);\n"))],
    );
}

/// Finding 34, the reviewer's inputs: an item-level macro or attribute macro added to a module that a glob reaches.
#[test]
fn item_macros_update_like_full_builds() {
    let files = [
        ("src/lib.rs", "pub mod c;\npub mod d;\npub mod m;\n"),
        ("src/d.rs", "pub fn bar() -> i32 { 1 }\n"),
        ("src/m.rs", "pub use crate::d::*;\n"),
        (
            "src/c.rs",
            "use crate::m::*;\npub fn h() -> i32 { bar() }\npub fn g() -> i32 { crate::m::bar() }\n",
        ),
    ];
    update_equals_full(
        "rust_review5_f34_macro",
        &files,
        &[
            ("src/m.rs", Some("make!();\npub use crate::d::*;\n")),
            ("src/m.rs", Some("pub use crate::d::*;\n")),
        ],
    );
    update_equals_full(
        "rust_review5_f34_attr",
        &files,
        &[
            (
                "src/m.rs",
                Some("#[my_attr]\npub fn zz() {}\npub use crate::d::*;\n"),
            ),
            ("src/m.rs", Some("pub use crate::d::*;\n")),
        ],
    );
}

/// Finding 36: a glob import past the depth bound may bind any name: the sites it may shadow are not proven.
#[test]
fn globs_past_the_depth_bound_prove_nothing() {
    let src = format!(
        "pub mod e {{ pub fn f() -> String {{ String::new() }} }} pub fn f() -> i32 {{ 1 }} pub fn g() -> String {{ use crate::{}e::*{}; f() }}\n",
        "{".repeat(200),
        "}".repeat(200)
    );
    let g = Graph::new("rust_review6_f36", &[(LIB, &src)]);
    g.not_resolved_to((LIB, "; ^f() }"), (LIB, "pub fn ^f() -> i32"));
    // siblings: a glob in a use list, and a module-level glob past the bound
    let src = format!(
        "pub mod e {{ pub fn f() -> String {{ String::new() }} }} pub fn f() -> i32 {{ 1 }} pub fn g() -> String {{ use crate::{}e::{{*}}{}; f() }}
",
        "{".repeat(200),
        "}".repeat(200)
    );
    let g = Graph::new("rust_review6_f36_list", &[(LIB, &src)]);
    g.not_resolved_to((LIB, "; ^f() }"), (LIB, "pub fn ^f() -> i32"));
    let src = format!(
        "pub mod e {{ pub fn f() -> String {{ String::new() }} }} pub mod n {{ pub fn f() -> i32 {{ 1 }} }} use n::*; use crate::{}e::*{}; pub fn g() -> i32 {{ f() }}
",
        "{".repeat(200),
        "}".repeat(200)
    );
    let g = Graph::new("rust_review6_f36_module", &[(LIB, &src)]);
    g.not_resolved((LIB, "{ ^f() }"));
}

/// Finding 37: textual macro scope follows the order of `macro_rules!` and `mod` items in a declaring file.
#[test]
fn macro_order_updates_like_full_builds() {
    update_equals_full(
        "rust_review6_f37",
        &[
            (
                "src/lib.rs",
                "macro_rules! mm { () => { 1 } }\npub mod a;\n",
            ),
            (
                "src/a.rs",
                "pub mod r;\nmacro_rules! mm { () => { \"s\" } }\n",
            ),
            ("src/a/r.rs", "pub fn r1() -> i32 { mm!() }\n"),
        ],
        &[
            (
                "src/a.rs",
                Some("macro_rules! mm { () => { \"s\" } }\npub mod r;\n"),
            ),
            (
                "src/a.rs",
                Some("pub mod r;\nmacro_rules! mm { () => { \"s\" } }\n"),
            ),
            // sibling: a macro in a function body, after and before the module declaration
            (
                "src/a.rs",
                Some("pub mod r;\nfn z() { macro_rules! mm { () => { \"s\" } } }\n"),
            ),
            (
                "src/a.rs",
                Some("fn z() { macro_rules! mm { () => { \"s\" } } }\npub mod r;\n"),
            ),
            (
                "src/a.rs",
                Some("pub mod r;\nfn z() { macro_rules! mm { () => { \"s\" } } }\n"),
            ),
        ],
    );
}

/// Finding 38: an item-level macro marker replaced by a depth-bound marker of the same name, or the reverse, changes
/// what every name of the module may mean.
#[test]
fn item_macro_markers_replaced_by_deep_ones_update_like_full_builds() {
    let deep = format!(
        "pub use crate::d::*;\npub fn zz() {{ let _ = {}make!(){}; }}\n",
        "(".repeat(200),
        ")".repeat(200)
    );
    let files = |m: &'static str| {
        [
            ("src/lib.rs", "pub mod c;\npub mod d;\npub mod m;\n"),
            ("src/d.rs", "pub fn bar() -> i32 { 1 }\n"),
            ("src/m.rs", m),
            (
                "src/c.rs",
                "use crate::m::*;\npub fn h() -> i32 { bar() }\npub fn g() -> i32 { crate::m::bar() }\n",
            ),
        ]
    };
    update_equals_full(
        "rust_review6_f38_replace",
        &files("pub use crate::d::*;\nmake!();\n"),
        &[("src/m.rs", Some(&deep))],
    );
    let both = format!("make!();\n{deep}");
    update_equals_full(
        "rust_review6_f38_remove",
        &files(Box::leak(both.into_boxed_str())),
        &[("src/m.rs", Some(&deep))],
    );
}

/// PR #11 review 2, finding 7: an impl item that moves between impl blocks of the same type keeps its key (the
/// qualified name is the self type's), so only its parent says which impl, inherent or of which trait, it is in.
#[test]
fn items_moved_into_trait_impls_update_like_full_builds() {
    update_equals_full(
        "rust_pr11_f7_0",
        &[
            ("src/lib.rs", "pub mod u;\npub mod v;\npub mod p;\n"),
            ("src/v.rs", "pub trait Tr { fn k() -> i32 { 1 } }\n"),
            (
                "src/u.rs",
                "pub struct R;\nimpl R { fn k() -> i32 { 2 } }\nimpl crate::v::Tr for R {}\n",
            ),
            ("src/p.rs", "pub fn w() -> i32 { crate::u::R::k() }\n"),
        ],
        &[(
            "src/u.rs",
            Some("pub struct R;\nimpl R {}\nimpl crate::v::Tr for R { fn k() -> i32 { 2 } }\n"),
        )],
    );
}

/// PR #11 review 2, finding 7, the wrong `resolved` edge: an item moved out of a trait impl into an inherent impl of
/// its type; the incremental graph kept u/c.rs `k` resolved to w.rs `w::R::k`.
#[test]
fn items_moved_out_of_trait_impls_update_like_full_builds() {
    update_equals_full(
        "rust_pr11_f7_1",
        &[
            ("src/lib.rs", "pub mod u;\npub mod v;\npub mod w;\n"),
            ("src/v.rs", "pub trait Tr { fn k() -> i32 { 1 } }\n"),
            ("src/w.rs", "impl crate::u::R { pub fn k() -> i32 { 3 } }\n"),
            (
                "src/u.rs",
                "pub mod c;\npub struct R;\nimpl R {}\nimpl crate::v::Tr for R { fn k() -> i32 { 2 } }\n",
            ),
            ("src/u/c.rs", "pub fn h() -> i32 { super::R::k() }\n"),
        ],
        &[(
            "src/u.rs",
            Some(
                "pub mod c;\npub struct R;\nimpl R { fn k() -> i32 { 2 } }\nimpl crate::v::Tr for R {}\n",
            ),
        )],
    );
}

/// PR #11 review 2, siblings of finding 7: what the resolver reads of a symbol beyond its key. Impl blocks of a type
/// swapped (the items' parent ordinals change; the second step failed before rule 2 compared parents), an inherent
/// impl turned into a trait impl (the impl's signature), an item moved between traits of one name in different modules
/// or into a function body or a `const _` block (the key changes).
#[test]
fn containing_items_changed_update_like_full_builds() {
    let lib = "pub mod u;\npub mod v;\npub mod p;\n";
    let p = "pub fn w() -> i32 { crate::u::R::k() }\n";
    update_equals_full(
        "rust_pr11_f7_swap",
        &[
            ("src/lib.rs", lib),
            ("src/v.rs", "pub trait Tr { fn k() -> i32 { 1 } }\n"),
            (
                "src/u.rs",
                "pub struct R;\nimpl R { fn k() -> i32 { 2 } }\nimpl crate::v::Tr for R {}\n",
            ),
            ("src/p.rs", p),
        ],
        &[
            (
                "src/u.rs",
                Some("pub struct R;\nimpl crate::v::Tr for R {}\nimpl R { fn k() -> i32 { 2 } }\n"),
            ),
            (
                "src/u.rs",
                Some("pub struct R;\nimpl crate::v::Tr for R { fn k() -> i32 { 2 } }\nimpl R {}\n"),
            ),
        ],
    );
    update_equals_full(
        "rust_pr11_f7_trait_impl",
        &[
            ("src/lib.rs", lib),
            ("src/v.rs", "pub trait Tr { fn k() -> i32; }\n"),
            (
                "src/u.rs",
                "pub struct R;\nimpl R { pub fn k() -> i32 { 2 } }\n",
            ),
            ("src/p.rs", p),
        ],
        &[
            (
                "src/u.rs",
                Some("pub struct R;\nimpl crate::v::Tr for R { fn k() -> i32 { 2 } }\n"),
            ),
            (
                "src/u.rs",
                Some("pub struct R;\nimpl R { pub fn k() -> i32 { 2 } }\n"),
            ),
        ],
    );
    update_equals_full(
        "rust_pr11_f7_traits",
        &[
            ("src/lib.rs", "pub mod u;\npub mod p;\n"),
            (
                "src/u.rs",
                "pub trait T { fn k(&self) {} }\npub mod i { pub trait T {} }\npub struct R;\nimpl T for R {}\nimpl i::T for R {}\n",
            ),
            (
                "src/p.rs",
                "use crate::u::*;\npub fn w() { R::k(&R); <R as T>::k(&R); }\n",
            ),
        ],
        &[(
            "src/u.rs",
            Some(
                "pub trait T {}\npub mod i { pub trait T { fn k(&self) {} } }\npub struct R;\nimpl T for R {}\nimpl i::T for R {}\n",
            ),
        )],
    );
    update_equals_full(
        "rust_pr11_f7_body",
        &[
            ("src/lib.rs", "pub mod u;\npub mod p;\n"),
            (
                "src/u.rs",
                "pub struct R;\npub fn f() {}\nimpl R { pub fn k() {} }\n",
            ),
            ("src/p.rs", "pub fn w() { crate::u::R::k(); }\n"),
        ],
        &[
            (
                "src/u.rs",
                Some("pub struct R;\npub fn f() { impl R { pub fn k() {} } }\n"),
            ),
            (
                "src/u.rs",
                Some("pub struct R;\npub fn f() {}\nconst _: () = { impl R { pub fn k() {} } };\n"),
            ),
        ],
    );
}

/// Siblings of finding 7: a `macro_rules` macro's position decides the files it is in textual scope in; its
/// signature lists the `mod x;` declarations before it, so moving one past it is a changed symbol.
#[test]
fn macros_moved_past_module_declarations_update_like_full_builds() {
    update_equals_full(
        "rust_pr11_f7_macro",
        &[
            ("src/lib.rs", "mod b;\nmacro_rules! mac { () => {} }\n"),
            ("src/b.rs", "pub fn f() { mac!(); }\n"),
        ],
        &[
            (
                "src/lib.rs",
                Some("macro_rules! mac { () => {} }\nmod b;\n"),
            ),
            (
                "src/lib.rs",
                Some("mod b;\nmacro_rules! mac { () => {} }\n"),
            ),
        ],
    );
    update_equals_full(
        "rust_pr11_f7_macro_inner",
        &[
            (
                "src/lib.rs",
                "macro_rules! mac { () => {} }\nmod a { macro_rules! mac { (x) => {} } }\nmod b;\n",
            ),
            ("src/b.rs", "pub fn f() { mac!(); }\n"),
        ],
        &[(
            "src/lib.rs",
            Some(
                "macro_rules! mac { () => {} }\nmod b;\nmod a { macro_rules! mac { (x) => {} } }\n",
            ),
        )],
    );
    // two definitions before `mod b;` swapped: whether the use sees one or two changes, though no symbol row does
    // (rule 6 re-resolves the use, whose edge targets lib.rs)
    let (def, scoped) = (
        "macro_rules! mac { () => {} }\n",
        "fn s() { macro_rules! mac { () => {} } }\n",
    );
    let (inline, b) = ("mod a { macro_rules! mac { () => {} } }\n", "mod b;\n");
    update_equals_full(
        "rust_pr11_f7_macro_order",
        &[
            ("src/lib.rs", &format!("{inline}{def}{b}")),
            ("src/b.rs", "pub fn f() { mac!(); }\n"),
        ],
        &[
            ("src/lib.rs", Some(&format!("{def}{inline}{b}"))),
            ("src/lib.rs", Some(&format!("{scoped}{def}{b}"))),
            ("src/lib.rs", Some(&format!("{def}{scoped}{b}"))),
        ],
    );
}

/// Ten definitions of `m` in function bodies: with the one in a module, a use that sees none of them in textual scope
/// has eleven candidates, stored with a count and no targets, which rule 6 cannot reach.
fn ten_macros() -> String {
    (0..10)
        .map(|i| format!("fn f{i}() {{ macro_rules! m {{ () => {{}} }} }}\n"))
        .collect()
}

/// PR #11 review 3, finding 9, scenario 1: `mod x;` declarations reordered around a `macro_rules!` change the files
/// it is in textual scope in; the macro's row must change (rule 2).
#[test]
fn module_declarations_reordered_around_macros_update_like_full_builds() {
    update_equals_full(
        "rust_pr11_f9_0",
        &[
            (
                "src/lib.rs",
                "mod a;\nmacro_rules! m { () => {} }\nmod b;\nmod c;\n",
            ),
            ("src/a.rs", "pub fn f() { m!(); }\n"),
            ("src/b.rs", "pub fn g() { m!(); }\n"),
            ("src/c.rs", &ten_macros()),
        ],
        &[(
            "src/lib.rs",
            Some("mod b;\nmacro_rules! m { () => {} }\nmod a;\nmod c;\n"),
        )],
    );
}

/// Finding 9, scenario 2: two `mod x;` declarations swapped around a macro (count-only use resolved by a full build).
#[test]
fn module_declarations_swapped_around_macros_update_like_full_builds() {
    let ten = ten_macros();
    update_equals_full(
        "rust_pr11_f9_1",
        &[
            (
                "src/lib.rs",
                &format!("mod a;\n{ten}macro_rules! m {{ () => {{}} }}\nmod b;\n"),
            ),
            ("src/a.rs", "pub fn f() { m!(); }\n"),
            ("src/b.rs", "pub fn g() { m!(); }\n"),
        ],
        &[(
            "src/lib.rs",
            Some(&format!(
                "mod b;\n{ten}macro_rules! m {{ () => {{}} }}\nmod a;\n"
            )),
        )],
    );
}

/// Sibling of finding 9: declarations of one name in two inline modules, swapped around a macro; the macro must tell
/// them apart by their qualified names.
#[test]
fn nested_module_declarations_swapped_around_macros_update_like_full_builds() {
    let ten = ten_macros();
    update_equals_full(
        "rust_pr11_f9_2",
        &[
            (
                "src/lib.rs",
                &format!(
                    "mod p {{ mod x; }}\n{ten}macro_rules! m {{ () => {{}} }}\nmod q {{ mod x; }}\n"
                ),
            ),
            ("src/p/x.rs", "pub fn f() { m!(); }\n"),
            ("src/q/x.rs", "pub fn g() { m!(); }\n"),
        ],
        &[(
            "src/lib.rs",
            Some(&format!(
                "mod q {{ mod x; }}\n{ten}macro_rules! m {{ () => {{}} }}\nmod p {{ mod x; }}\n"
            )),
        )],
    );
}

/// A `cfg` predicate nested past the extraction depth is not evaluated: its item may not exist.
#[test]
fn a_deeply_nested_cfg_predicate_is_not_evaluated() {
    let lib = format!(
        "#[cfg({}test{})]\npub fn f() {{}}\npub fn h() {{ f /*1*/(); }}\n",
        "all(".repeat(100_000),
        ")".repeat(100_000)
    );
    let g = Graph::new(
        "rs_deep_cfg",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"p\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", &lib),
        ],
    );
    let (status, reason, ..) = g.edge("src/lib.rs", "^f /*1*/");
    assert_eq!(
        (status.as_str(), reason.as_deref()),
        ("candidate", Some("cfg_unknown"))
    );
}

/// A cut operand does not take its neighbours with it: `not(test)` after it still disables the item, so the call
/// must not be proven to link to it (when the tests are built it reaches the root `f` through the glob).
#[test]
fn a_cut_cfg_predicate_does_not_link_to_a_disabled_item() {
    let lib = format!(
        "pub fn f() {{}}\npub mod m {{\n    use super::*;\n    #[cfg(all(any(test, {}test{}), not(test)))]\n    \
         pub fn f() {{}}\n    pub fn h() {{ f /*1*/(); }}\n}}\n",
        "all(".repeat(200),
        ")".repeat(200)
    );
    let g = Graph::new(
        "rs_cut_disabled",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"p\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", &lib),
        ],
    );
    let (status, reason, ..) = g.edge("src/lib.rs", "^f /*1*/");
    assert_eq!(
        (status.as_str(), reason.as_deref()),
        ("candidate", Some("cfg_unknown"))
    );
}

/// A root `f`, and per attribute a module that glob-imports it beside an `f` under that attribute. Gives the status of
/// each module's call, keeping those that differ from `resolved` to the module's own `f` when `present`, and from
/// `candidate` / `cfg_unknown` when not: rustc may then reach the root `f`, so the local one is not proven.
fn misread_items(name: &str, attributes: &[&str], present: bool) -> Vec<String> {
    let mut lib = "pub fn f() {}\n".to_string();
    for (n, a) in attributes.iter().enumerate() {
        lib += &format!(
            "pub mod m{n} {{\n    use super::*;\n    {a}\n    pub fn f() {{}}\n    pub fn h() {{ f /*{n}*/(); }}\n}}\n"
        );
    }
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let g = Graph::new(name, &[("Cargo.toml", manifest), ("src/lib.rs", &lib)]);
    let want = if present {
        ("resolved", None)
    } else {
        ("candidate", Some("cfg_unknown"))
    };
    attributes
        .iter()
        .enumerate()
        .filter(|(n, _)| {
            let (status, reason, ..) = g.edge("src/lib.rs", &format!("^f /*{n}*/"));
            (status.as_str(), reason.as_deref()) != want
        })
        .map(|(_, a)| a.chars().take(100).collect())
        .collect()
}

/// A `cfg` behind `cfg_attr` is a `cfg` of the item when the condition holds, nothing when it does not, and leaves the
/// item unknown when the condition is unknown and the `cfg` not known to hold.
#[test]
fn a_cfg_behind_cfg_attr_is_read() {
    let out = [
        "#[cfg_attr(test, cfg(not(test)))]",
        "#[cfg_attr(all(), cfg(not(test)))]",
        "#[cfg_attr(test, inline, cfg(not(test)))]",
        "#[cfg_attr(test, cfg(test), cfg(not(test)),)]",
        "#[cfg_attr(test, cfg_attr(debug_assertions, cfg(not(test))))]",
        r#"#[cfg_attr(feature = "x", cfg(not(test)))]"#,
        r#"#[cfg_attr(feature = "x", cfg_attr(test, cfg(windows)))]"#,
        r#"#[cfg_attr(version("1,)"), cfg(not(test)))]"#,
        r#"#[cfg_attr(test, doc = "a, (b", cfg(not(test)))]"#,
    ];
    assert_eq!(
        misread_items("rs_cfg_attr_out", &out, false),
        Vec::<String>::new()
    );
    let present = [
        "#[cfg_attr(not(test), cfg(not(test)))]",
        "#[cfg_attr(test, cfg(test))]",
        r#"#[cfg_attr(feature = "x", cfg(test))]"#,
        "#[cfg_attr(test, inline, must_use, unsafe(no_mangle))]",
        "#[cfg_attr(not(test), cfg_attr(test, cfg(not(test))))]",
        // nothing listed
        "#[cfg_attr]",
        "#[cfg_attr(test)]",
        r#"#[cfg_attr = "x"]"#,
    ];
    assert_eq!(
        misread_items("rs_cfg_attr_present", &present, true),
        Vec::<String>::new()
    );
}

/// A predicate the evaluator does not know is consumed whole, its parentheses, strings and comments included: it
/// stays unknown and its neighbours are read as usual.
#[test]
fn an_unknown_cfg_predicate_is_consumed_whole() {
    let out = [
        r#"#[cfg(any(all(version("9999"), test), feature = "x"))]"#,
        r#"#[cfg(any(foo(",)", test), windows))]"#,
        r#"#[cfg(any(feature = "a\", test, \"b", windows))]"#,
        r##"#[cfg(any(feature = r#"a", test, "b"#, windows))]"##,
        r#"#[cfg(any(feature = "x\", test, \""))]"#,
        r##"#[cfg(any(feature = r"a, test", windows))]"##,
        r##"#[cfg(any(feature = br#"a", test, "b"#, windows))]"##,
        r##"#[cfg(any(feature = cr#"a", test, "b"#, windows))]"##,
        r#"#[cfg(any(feature = b"a\", test, \"", windows))]"#,
        r#"#[cfg(any(feature = c"a\", test, \"", windows))]"#,
        "#[cfg(any(windows, /* test, */ unix))]",
        "#[cfg(any(windows, // ), test\n    unix))]",
        "#[cfg(not(test /* ) */))]",
        "#[cfg(any(test(unix), windows))]",
        r#"#[cfg(not(any(version("9999"), test)))]"#,
    ];
    assert_eq!(
        misread_items("rs_cfg_unread_out", &out, false),
        Vec::<String>::new()
    );
    let present = [
        r#"#[cfg(any(version("9999"), test))]"#,
        r#"#[cfg(any(foo(")"), test))]"#,
        r#"#[cfg(all(any(version("9999"), test), debug_assertions))]"#,
        "#[cfg(all(test, /* not(test), */ debug_assertions))]",
        "#[cfg(all(test, // )\n    debug_assertions))]",
        "#[cfg(any(windows, /* , */ test))]",
    ];
    assert_eq!(
        misread_items("rs_cfg_unread_present", &present, true),
        Vec::<String>::new()
    );
}

/// A predicate that does not parse, as with a string that never ends, is unknown and never true.
#[test]
fn an_unterminated_string_in_a_cfg_is_unknown() {
    let out = [
        r#"#[cfg(any(feature = "x, test))]"#,
        r#"#[cfg(any(feature = "x\", test))]"#,
        r##"#[cfg(any(feature = r#"x, test))]"##,
        r#"#[cfg(test, ")]"#,
        r#"#[cfg(any(test, "x))]"#,
        r#"#[cfg_attr(test, doc = "x, cfg(not(test)))]"#,
        r#"#[cfg_attr(not(test), doc = "x)]"#,
    ];
    // one file each: the quote of one would end the string of another
    let wrong: Vec<String> = out
        .iter()
        .enumerate()
        .flat_map(|(n, a)| misread_items(&format!("rs_cfg_unterminated_{n}"), &[*a], false))
        .collect();
    assert_eq!(wrong, Vec::<String>::new());
}

/// Inner attributes are the item's own: of a function body, an inline module, an impl and an extern block, as the outer
/// ones are.
#[test]
fn an_inner_cfg_is_the_items_own() {
    // each defines `f` beside a glob import of the root `f`, or names an item of its own
    let out = [
        "use super::*; pub fn f() { #![cfg(not(test))] } pub fn h() { ^f(); }",
        "use super::*; pub fn f() { #![cfg_attr(test, cfg(not(test)))] } pub fn h() { ^f(); }",
        r#"use super::*; pub fn f() { #![cfg(feature = "x")] } pub fn h() { ^f(); }"#,
        "use super::*; unsafe extern \"C\" { #![cfg(not(test))] pub fn f(); } pub fn h() { unsafe { ^f(); } }",
        "pub mod n { #![cfg(not(test))] pub fn f() {} } pub fn h() { n::^f(); }",
        "pub mod n { #![cfg_attr(test, cfg(not(test)))] pub fn f() {} } use n::^f;",
        "pub mod n { #![cfg(not(test))] } use self::^n as k;",
        "pub struct S; impl S { #![cfg(not(test))] pub fn f() {} } pub fn h() { S::^f(); }",
        "pub fn h() { mod n { #![cfg(not(test))] pub fn f() {} } n::^f(); }",
    ];
    let present = [
        "use super::*; pub fn f() { #![cfg(test)] } pub fn h() { ^f(); }",
        "use super::*; pub fn f() { #![allow(unused)] } pub fn h() { ^f(); }",
        "pub mod n { #![cfg_attr(not(test), cfg(not(test)))] pub fn f() {} } pub fn h() { n::^f(); }",
    ];
    let mut lib = "pub fn f() {}\n".to_string();
    let bodies: Vec<&str> = out.iter().chain(&present).copied().collect();
    for (n, body) in bodies.iter().enumerate() {
        let body = body.replace('^', &format!("/*{n}*/"));
        lib += &format!("pub mod m{n} {{ {body} }}\n");
    }
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let g = Graph::new(
        "rs_inner_cfg",
        &[("Cargo.toml", manifest), ("src/lib.rs", &lib)],
    );
    let wrong: Vec<&str> = bodies
        .iter()
        .enumerate()
        .filter(|(n, _)| {
            let (status, reason, ..) = g.edge("src/lib.rs", &format!("/*{n}*/^"));
            let want = if *n < out.len() {
                ("candidate", Some("cfg_unknown"))
            } else {
                ("resolved", None)
            };
            (status.as_str(), reason.as_deref()) != want
        })
        .map(|(_, body)| *body)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// An inner `cfg` of a statement's block, a `match` body's too, removes the whole statement, its scrutinee included.
#[test]
fn an_inner_cfg_removes_its_statement() {
    let out = [
        // the outer attribute, for comparison
        "#[cfg(not(test))] { ^g(); }",
        "{ #![cfg(not(test))] ^g(); }",
        "unsafe { #![cfg(not(test))] ^g(); }",
        "'a: { #![cfg(not(test))] ^g(); }",
        "loop { #![cfg(not(test))] ^g(); }",
        "for _ in 0..1 { #![cfg(not(test))] ^g(); }",
        "while true { #![cfg(not(test))] ^g(); }",
        "while let Some(_) = Some(1) { #![cfg(not(test))] ^g(); }",
        "const { #![cfg(not(test))] ^g() }",
        "async { #![cfg(not(test))] ^g(); };",
        "match 0 { #![cfg(not(test))] _ => ^g() }",
        "match 0 { #![cfg(not(test))] _ => ^g() };",
        "match 0 { #![cfg_attr(test, cfg(not(test)))] _ => ^g() } let _a = 1;",
        "match ^g() { #![cfg(not(test))] _ => {} }",
        "match ^g() { #![cfg(not(test))] }",
        "match 0 { /* c */ #![allow(unused)] #![cfg(not(test))] 0 => {} _ => ^g() }",
    ];
    let present = [
        "match 0 { #![cfg(test)] _ => ^g() }",
        "match 0 { #![allow(unused)] _ => ^g() }",
        "match 0 { #![cfg(not(test))] _ => {} } ^g();",
    ];
    let mut lib = "pub fn g() {}\n".to_string();
    let bodies: Vec<&str> = out.iter().chain(&present).copied().collect();
    for (n, body) in bodies.iter().enumerate() {
        let body = body.replace('^', &format!("/*{n}*/"));
        lib += &format!("pub fn h{n}() {{ {body} }}\n");
    }
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let g = Graph::new(
        "rs_inner_statement",
        &[("Cargo.toml", manifest), ("src/lib.rs", &lib)],
    );
    let wrong: Vec<&str> = bodies
        .iter()
        .enumerate()
        .filter(|(n, _)| {
            let (status, reason, ..) = g.edge("src/lib.rs", &format!("/*{n}*/^"));
            let want = if *n < out.len() {
                ("unresolved", Some("cfg_unknown"))
            } else {
                ("resolved", None)
            };
            (status.as_str(), reason.as_deref()) != want
        })
        .map(|(_, body)| *body)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}

/// A raw identifier is the name without `r#` in an attribute: `r#cfg`, `r#cfg_attr`, `r#path`, a predicate's name
/// and the name a `use` binds.
#[test]
fn a_raw_name_in_an_attribute_is_the_name() {
    let out = [
        "#[r#cfg(not(test))] pub fn f() {}",
        "#[cfg_attr(test, r#cfg(not(test)))] pub fn f() {}",
        "#[r#cfg_attr(test, cfg(not(test)))] pub fn f() {}",
        "#[cfg(r#not(test))] pub fn f() {}",
        "pub fn f() { #![r#cfg(not(test))] }",
    ];
    let present = [
        "#[cfg(r#test)] pub fn f() {}",
        "#[cfg(r#all(r#test))] pub fn f() {}",
        "#[r#cfg_attr(r#test, r#allow(unused))] pub fn f() {}",
    ];
    // under the root's `f`, which the glob brings in, the item's own `f` is the one unless a `cfg` removes it
    let mut lib = "pub fn f() {}\n".to_string();
    let bodies: Vec<&str> = out.iter().chain(&present).copied().collect();
    for (n, body) in bodies.iter().enumerate() {
        lib += &format!("pub mod m{n} {{ use super::*; {body} pub fn h() {{ f /*{n}*/(); }} }}\n");
    }
    // the file of a module, and a prelude macro's name taken over
    lib += "#[r#path = \"mock.rs\"]\npub mod net;\npub fn n() { net::connect(); }\n";
    lib += "pub mod p { use ext::r#test; pub mod other { pub fn helper() {} } use other::*;\n\
        #[test]\npub fn base() {} pub fn u() { helper(); } }\n";
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let connect = "pub fn connect() {}\n";
    let g = Graph::new(
        "rs_raw_attr",
        &[
            ("Cargo.toml", manifest),
            ("src/lib.rs", &lib),
            ("src/net.rs", connect),
            ("src/mock.rs", connect),
        ],
    );
    let wrong: Vec<&str> = bodies
        .iter()
        .enumerate()
        .filter(|(n, _)| {
            let (status, reason, ..) = g.edge("src/lib.rs", &format!("^f /*{n}*/"));
            let want = if *n < out.len() {
                ("candidate", Some("cfg_unknown"))
            } else {
                ("resolved", None)
            };
            (status.as_str(), reason.as_deref()) != want
        })
        .map(|(_, body)| *body)
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
    g.resolves(
        ("src/lib.rs", "^connect();"),
        ("src/mock.rs", "fn ^connect"),
    );
    assert_eq!(g.edge("src/lib.rs", "^helper();").0, "candidate");
}

/// `#![cfg]` at the top of a file disables the module its `mod` declaration names, in another file, items or not, and a
/// crate root's disables the crate.
#[test]
fn an_inner_cfg_of_a_file_disables_its_module() {
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let lib = "mod gone;\nmod void;\n#[path = \"moved/renamed.rs\"]\nmod renamed;\nmod kept;\n\
        pub fn h() { gone::g(); }\nuse crate::void as b;\nuse crate::renamed as c;\nuse crate::kept as d;\n";
    let g = Graph::new(
        "rs_inner_file",
        &[
            ("Cargo.toml", manifest),
            ("src/lib.rs", lib),
            ("src/gone.rs", "#![cfg(not(test))]\npub fn g() {}\n"),
            ("src/void.rs", "#![cfg(not(test))]\n"),
            (
                "src/moved/renamed.rs",
                "#![cfg_attr(test, cfg(not(test)))]\n",
            ),
            ("src/kept.rs", "#![cfg(test)]\n"),
        ],
    );
    for (site, decl) in [
        ("^gone::g", "mod ^gone;"),
        ("crate::^void as", "mod ^void;"),
        ("crate::^renamed as", "mod ^renamed;"),
    ] {
        g.is(
            ("src/lib.rs", site),
            "candidate",
            Some("cfg_unknown"),
            &[("src/lib.rs", decl)],
        );
    }
    g.resolves(
        ("src/lib.rs", "crate::^kept as"),
        ("src/lib.rs", "mod ^kept;"),
    );
    let g = Graph::new(
        "rs_inner_root",
        &[
            ("Cargo.toml", manifest),
            ("src/lib.rs", "#![cfg(not(test))]\n"),
            ("tests/it.rs", "use p as q;\n"),
        ],
    );
    let (status, reason, ..) = g.edge("tests/it.rs", "use ^p");
    assert_eq!(
        (status.as_str(), reason.as_deref()),
        ("candidate", Some("cfg_unknown"))
    );
}

/// An edit of a file's inner `cfg` reaches the sites of other files that name its module, and equals a full build.
#[test]
fn an_inner_cfg_edit_reaches_the_sites_of_its_module() {
    let base = tmp("rs_inner_edit");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"p\"\nedition = \"2021\"\n",
    );
    put(
        &root,
        "src/lib.rs",
        "pub mod void;\n#[path = \"moved/renamed.rs\"]\npub mod renamed;\npub mod user;\n",
    );
    put(&root, "src/void.rs", "");
    put(&root, "src/moved/renamed.rs", "");
    let user = "use crate::void as a;\nuse crate::renamed as b;\n";
    put(&root, "src/user.rs", user);
    let outside = "use p as q;\n";
    put(&root, "tests/it.rs", outside);
    let sites = [
        ("src/user.rs", user.find("void").unwrap()),
        ("src/user.rs", user.find("renamed").unwrap()),
        ("tests/it.rs", outside.find('p').unwrap()),
    ];
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    let lib = "pub mod void;\n#[path = \"moved/renamed.rs\"]\npub mod renamed;\npub mod user;\n";
    let gated = format!("#![cfg(not(test))]\n{lib}");
    // the file edited, its text, and the sites then unproven
    let steps = [
        ("src/void.rs", "#![cfg(not(test))]\n", [true, false, false]),
        ("src/void.rs", "#![cfg(windows)]\n", [true, false, false]),
        ("src/void.rs", "", [false, false, false]),
        (
            "src/moved/renamed.rs",
            "#![cfg(not(test))]\n",
            [false, true, false],
        ),
        ("src/moved/renamed.rs", "", [false, false, false]),
        ("src/lib.rs", gated.as_str(), [false, false, true]),
        ("src/lib.rs", lib, [false, false, false]),
    ];
    for (i, (path, text, unproven)) in steps.iter().enumerate() {
        put(&root, path, text);
        ix.update(&[path.to_string()]).unwrap();
        for ((file, at), unproven) in sites.iter().zip(unproven) {
            let status: Vec<String> = edges_at(&data, file, *at)
                .into_iter()
                .map(|e| e.0)
                .collect();
            // a site of the crate's own file is also under the root's condition
            if *file == "src/user.rs" && text.starts_with("#![cfg") && *path == "src/lib.rs" {
                continue;
            }
            let want = if *unproven { "candidate" } else { "resolved" };
            assert_eq!(status, [want], "step {i}: {file} {at}");
        }
        assert_eq!(
            dump(&data),
            rust_full_dump(&root, &base.join(format!("full{i}"))),
            "step {i}"
        );
    }
}

/// A crate root with no `mod` declaration to carry the change: its own inner `cfg` still reaches the other crates.
#[test]
fn an_inner_cfg_edit_of_a_crate_root_reaches_the_other_crates() {
    let base = tmp("rs_inner_root_edit");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"p\"\nedition = \"2021\"\n",
    );
    put(&root, "src/lib.rs", "");
    let outside = "use p as q;\n";
    put(&root, "tests/it.rs", outside);
    let at = outside.find('p').unwrap();
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    for (i, (text, want)) in [
        ("#![cfg(not(test))]\n", "candidate"),
        ("", "resolved"),
        ("#![cfg(not(test))]\npub fn f() {}\n", "candidate"),
        ("pub fn f() {}\n", "resolved"),
    ]
    .into_iter()
    .enumerate()
    {
        put(&root, "src/lib.rs", text);
        ix.update(&["src/lib.rs".to_string()]).unwrap();
        let status: Vec<String> = edges_at(&data, "tests/it.rs", at)
            .into_iter()
            .map(|e| e.0)
            .collect();
        assert_eq!(status, [want], "step {i}");
        assert_eq!(
            dump(&data),
            rust_full_dump(&root, &base.join(format!("full{i}"))),
            "step {i}"
        );
    }
}

/// An inner `cfg_attr` disables the file it is in.
#[test]
fn an_inner_cfg_attr_is_read() {
    let g = Graph::new(
        "rs_cfg_attr_inner",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"p\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", "mod gone;\npub fn h() { gone::g /*1*/(); }\n"),
            (
                "src/gone.rs",
                "#![cfg_attr(test, cfg(not(test)))]\npub fn g() {}\n",
            ),
        ],
    );
    g.is(
        ("src/lib.rs", "^g /*1*/"),
        "candidate",
        Some("cfg_unknown"),
        &[("src/gone.rs", "pub fn ^g")],
    );
}

/// `path` behind `cfg_attr` names the module's file when the condition holds; under an unknown one the file is not
/// proven.
#[test]
fn a_path_behind_cfg_attr_is_read() {
    let lib = "#[cfg_attr(test, path = \"mock.rs\")]\nmod net;\n\
        #[cfg_attr(not(test), path = \"mock.rs\")]\nmod db;\n\
        #[cfg_attr(feature = \"x\", path = \"mock.rs\")]\nmod io;\n\
        #[cfg_attr(test, path = \"one.rs\", path = \"two.rs\")]\nmod num;\n\
        pub fn h() { net::f /*1*/(); db::g /*2*/(); io::i /*3*/(); num::n /*4*/(); }\n";
    let g = Graph::new(
        "rs_cfg_attr_path",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"p\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", lib),
            ("src/net.rs", "pub fn f() {}\n"),
            ("src/mock.rs", "pub fn f() {}\n"),
            ("src/db.rs", "pub fn g() {}\n"),
            ("src/io.rs", "pub fn i() {}\n"),
            ("src/num.rs", "pub fn n() {}\n"),
            ("src/one.rs", "pub fn n() {}\n"),
            ("src/two.rs", "pub fn n() {}\n"),
        ],
    );
    g.resolves(("src/lib.rs", "^f /*1*/"), ("src/mock.rs", "pub fn ^f"));
    g.resolves(("src/lib.rs", "^g /*2*/"), ("src/db.rs", "pub fn ^g"));
    g.is(
        ("src/lib.rs", "^i /*3*/"),
        "candidate",
        Some("cfg_unknown"),
        &[("src/io.rs", "pub fn ^i")],
    );
    g.resolves(("src/lib.rs", "^n /*4*/"), ("src/one.rs", "pub fn ^n"));
}

/// Sibling of `attribute_macros_may_define_module_items`: an attribute macro behind `cfg_attr` may expand to items
/// unless its condition is known not to hold.
#[test]
fn an_attribute_macro_behind_cfg_attr_may_define_items() {
    let attributes = [
        "#[cfg_attr(test, gen::items)]",
        "#[cfg_attr(test, items)]",
        r#"#[cfg_attr(feature = "x", inline, ::gen::items(a, b))]"#,
        "#[cfg_attr(not(test), gen::items)]",
        "#[cfg_attr(test, rustfmt::skip, derive(Clone))]",
        "#[unsafe(no_mangle)]",
    ];
    let mut lib = "mod other { pub fn helper() {} }\n".to_string();
    for (n, a) in attributes.iter().enumerate() {
        lib += &format!(
            "pub mod m{n} {{\n    use crate::other::*;\n    {a}\n    pub fn base() {{}}\n    pub fn u() {{ helper /*{n}*/(); }}\n}}\n"
        );
    }
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let g = Graph::new(
        "rs_cfg_attr_macro",
        &[("Cargo.toml", manifest), ("src/lib.rs", &lib)],
    );
    let status: Vec<String> = (0..attributes.len())
        .map(|n| g.edge("src/lib.rs", &format!("^helper /*{n}*/")).0)
        .collect();
    assert_eq!(
        status,
        [
            "candidate",
            "candidate",
            "candidate",
            "resolved",
            "resolved",
            "resolved"
        ]
    );
}

/// Architecture §7: `cfg_attr` levels count toward the 128, and one past it is not read, however deep it goes.
#[test]
fn cfg_attr_is_read_down_to_128_levels() {
    let nest = |n: usize, inner: &str| {
        format!("#[{}{inner}{}]", "cfg_attr(test, ".repeat(n), ")".repeat(n))
    };
    let present = [nest(128, "cfg(test)")];
    assert_eq!(
        misread_items("rs_cfg_attr_128", &[&present[0]], true),
        Vec::<String>::new()
    );
    let out = [
        nest(128, "cfg(not(test))"),
        nest(129, "cfg(test)"),
        nest(10_000, "cfg(not(test))"),
    ];
    let out: Vec<&str> = out.iter().map(String::as_str).collect();
    assert_eq!(
        misread_items("rs_cfg_attr_129", &out, false),
        Vec::<String>::new()
    );
}

/// The bound of architecture §7: a predicate nested 128 levels is evaluated, one nested 129 is unknown.
#[test]
fn cfg_predicates_are_evaluated_down_to_128_levels() {
    let item = |n: usize| {
        format!(
            "#[cfg({}test{})]\npub fn f{n}() {{}}\npub fn h{n}() {{ f{n} /*{n}*/(); }}\n",
            "all(".repeat(n),
            ")".repeat(n)
        )
    };
    let lib = item(128) + &item(129);
    let g = Graph::new(
        "rs_cfg_bound",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"p\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", &lib),
        ],
    );
    let (status, ..) = g.edge("src/lib.rs", "^f128 /*128*/");
    assert_eq!(status, "resolved");
    let (status, reason, ..) = g.edge("src/lib.rs", "^f129 /*129*/");
    assert_eq!(
        (status.as_str(), reason.as_deref()),
        ("candidate", Some("cfg_unknown"))
    );
}

/// The same predicates with the deep part written shallow, where the answer is known: the cut may turn an answer into
/// unknown, never into the opposite, so no call gets `resolved` that the shallow form does not give.
#[test]
fn a_cut_cfg_predicate_leaves_its_neighbours() {
    let shapes = [
        "all(D, not(test))",
        "all(any(test, D), not(test))",
        "all(D, not(test), test)",
        "all(test, D, not(test))",
        "all(not(test), test, D)",
        "all(D, D, not(test))",
        "any(D, test)",
        "any(not(test), D, test)",
        "any(not(test), D)",
        "not(any(D, test))",
        "not(all(test, D))",
        "not(any(D, D, test))",
        "all(any(D, D), not(test))",
    ];
    let wrap = |p: &str| format!("{}{p}{}", "all(".repeat(130), ")".repeat(130));
    let mut lib = [String::new(), String::new()];
    let mut n = 0;
    for shape in shapes {
        for part in ["test", "not(test)", r#"feature = "x""#] {
            for (lib, part) in lib.iter_mut().zip([wrap(part), part.to_string()]) {
                let predicate = shape.replace('D', &part);
                *lib += &format!(
                    "#[cfg({predicate})]\npub fn f{n}() {{}}\npub fn h{n}() {{ f{n} /*{n}*/(); }}\n"
                );
            }
            n += 1;
        }
    }
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let [deep, shallow] = [("rs_cut_deep", &lib[0]), ("rs_cut_shallow", &lib[1])]
        .map(|(name, lib)| Graph::new(name, &[("Cargo.toml", manifest), ("src/lib.rs", lib)]));
    let wrong: Vec<String> = (0..n)
        .filter(|i| {
            let at = format!("^f{i} /*{i}*/");
            deep.edge("src/lib.rs", &at).0 == "resolved"
                && shallow.edge("src/lib.rs", &at).0 != "resolved"
        })
        .map(|i| {
            let item = format!("pub fn f{i}()");
            lib[1]
                .lines()
                .rev()
                .skip_while(|l| !l.starts_with(&item))
                .nth(1)
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "resolved only with the deep part cut: {wrong:#?}"
    );
}

/// A built-in attribute of the compiler, a gated or internal one too, is not a proc-macro attribute: a macro that takes
/// its name is an ambiguity error, and no macro path may start with `rustc`. Alone and behind `cfg_attr`.
#[test]
fn a_built_in_attribute_is_not_a_proc_macro() {
    let inert = [
        "#[coverage(off)]",
        r#"#[cfg_attr(feature = "x", coverage(off))]"#,
        r#"#[cfg_attr(feature = "x", rustc_const_stable_indirect)]"#,
        "#[thread_local]",
        "#[cfg_attr(test, no_core, optimize(none))]",
        r#"#[unstable(feature = "x", issue = "none")]"#,
        "#[rustc_a_name_no_macro_can_take]",
    ];
    // unknown to the compiler, and a macro of the prelude that is not in the list
    let other = [
        "#[not_a_built_in]",
        r#"#[cfg_attr(feature = "x", derive_const(Clone))]"#,
        "#[test_case]",
    ];
    let mut lib = "mod other { pub fn helper() {} }\n".to_string();
    for (n, a) in inert.iter().chain(&other).enumerate() {
        lib += &format!(
            "pub mod m{n} {{\n    use crate::other::*;\n    {a}\n    pub fn base() {{}}\n    pub fn u() {{ helper /*{n}*/(); }}\n}}\n"
        );
    }
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let g = Graph::new(
        "rs_builtin_attr",
        &[("Cargo.toml", manifest), ("src/lib.rs", &lib)],
    );
    let wrong: Vec<&&str> = inert
        .iter()
        .chain(&other)
        .enumerate()
        .filter(|(n, _)| {
            let want = if *n < inert.len() {
                "resolved"
            } else {
                "candidate"
            };
            g.edge("src/lib.rs", &format!("^helper /*{n}*/")).0 != want
        })
        .map(|(_, a)| a)
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `test`, `bench`, `derive` and `global_allocator` are macros of the standard prelude, not built-in attributes: an
/// import takes the name, and the macro may expand to anything.
#[test]
fn an_imported_macro_takes_the_name_of_a_prelude_macro() {
    let cases = [
        ("", "#[test]", "resolved"),
        ("use ext::test;", "#[test]", "candidate"),
        ("use ext::{a, bench};", "#[bench]", "candidate"),
        ("use ext::wrapper as test;", "#[test]", "candidate"),
        (
            "mod n { use ext::derive; }",
            "#[derive(Clone)]",
            "candidate",
        ),
        ("use ext::test as other;", "#[test]", "resolved"),
        ("use ext::test::inner;", "#[test]", "resolved"),
        ("use ext::test;", "#[inline]", "resolved"),
    ];
    let manifest = "[package]\nname = \"p\"\nedition = \"2021\"\n";
    let wrong: Vec<String> = cases
        .iter()
        .enumerate()
        .filter_map(|(n, (import, a, want))| {
            let lib = format!(
                "{import}\nmod other {{ pub fn helper() {{}} }}\nuse other::*;\n{a}\npub fn base() {{}}\npub fn u() {{ helper(); }}\n"
            );
            let g = Graph::new(
                &format!("rs_prelude_macro_{n}"),
                &[("Cargo.toml", manifest), ("src/lib.rs", &lib)],
            );
            let got = g.edge("src/lib.rs", "^helper();").0;
            (got != *want).then(|| format!("{import} {a}: {got}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A dependency written with a dotted key is external, not a name that is missing.
#[test]
fn a_dependency_inherited_by_a_dotted_key_is_external() {
    let base = tmp("dotted_dependency");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"a\"\nedition = \"2021\"\n\n[dependencies]\nother-crate.workspace = true\n",
    );
    let lib = "pub fn f() {\n    other_crate::g();\n}\n";
    put(&root, "src/lib.rs", lib);
    rust_indexer(&root, &data).sweep().unwrap();
    let at = lib.find("g();").unwrap() as i64;
    let reason: Option<String> = Reader::open(&data)
        .unwrap()
        .read(|c| {
            Ok(c.query_row(
                "SELECT reason FROM edges WHERE site_path = 'src/lib.rs' AND site_start = ?1",
                [at],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value;
    assert_eq!(reason.as_deref(), Some("external"));
}

/// A pass keeps the context of a file (crate root, edition, `cfg`), and the next pass of the same indexer must read it
/// again. Each step writes its files and updates; then the graph equals a full build, and the call at `probe` in
/// `path` has the targets given (path and name start).
fn contexts_follow(
    name: &str,
    files: &[(&str, &str)],
    (path, probe): (&str, &str),
    first: &[(&str, u32)],
    steps: &[(Writes, &[(&str, u32)])],
) {
    let base = tmp(name);
    let (root, data) = (base.join("root"), base.join("data"));
    for (p, text) in files {
        put(&root, p, text);
    }
    let text = files.iter().find(|(p, _)| *p == path).unwrap().1;
    let site = text.find(probe).unwrap();
    let targets = || -> Vec<(String, u32)> {
        edges_at(&data, path, site)
            .into_iter()
            .map(|(_, p, start, _)| (p, start))
            .collect()
    };
    let owned = |t: &[(&str, u32)]| -> Vec<(String, u32)> {
        t.iter().map(|(p, s)| (p.to_string(), *s)).collect()
    };
    let mut ix = rust_indexer(&root, &data);
    ix.sweep().unwrap();
    assert_eq!(targets(), owned(first));
    for (n, (writes, expected)) in steps.iter().enumerate() {
        for (p, text) in *writes {
            put(&root, p, text);
        }
        let paths: Vec<String> = writes.iter().map(|(p, _)| p.to_string()).collect();
        ix.update(&paths).unwrap();
        let full = rust_full_dump(&root, &base.join(format!("full{n}")));
        assert_eq!(dump(&data), full, "step {n}");
        assert_eq!(targets(), owned(expected), "step {n}");
    }
}

/// The files of one step, with their new text.
type Writes<'a> = &'a [(&'a str, &'a str)];

const CONTEXT_MANIFEST: &str = "[package]\nname = \"ctx\"\nedition = \"2021\"\n";

#[test]
fn a_file_moved_to_another_crate_root_is_read_from_that_root() {
    contexts_follow(
        "ctx_root",
        &[
            ("Cargo.toml", CONTEXT_MANIFEST),
            ("src/lib.rs", "pub fn f() {}\nmod util;\n"),
            ("src/main.rs", "fn f() {}\nfn main() {}\n"),
            ("src/util.rs", "pub fn g() {\n    crate::f();\n}\n"),
        ],
        ("src/util.rs", "f();"),
        &[("src/lib.rs", 7)],
        &[(
            &[
                ("src/lib.rs", "pub fn f() {}\n"),
                ("src/main.rs", "fn f() {}\nmod util;\nfn main() {}\n"),
            ],
            &[("src/main.rs", 3)],
        )],
    );
}

#[test]
fn a_changed_edition_changes_how_a_use_path_reads() {
    let old = CONTEXT_MANIFEST.replace("2021", "2015");
    contexts_follow(
        "ctx_edition",
        &[
            ("Cargo.toml", CONTEXT_MANIFEST),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            ("src/a.rs", "pub fn f() {}\n"),
            ("src/b.rs", "use a::f;\npub fn g() {\n    f();\n}\n"),
        ],
        ("src/b.rs", "f();"),
        &[],
        &[
            (&[("Cargo.toml", &old)], &[("src/a.rs", 7)]),
            (&[("Cargo.toml", CONTEXT_MANIFEST)], &[]),
        ],
    );
}

const PLAIN_MOD: &str = "mod a;\n";
const CFG_MOD: &str = "#[cfg(feature = \"x\")]\nmod a;\n";
const CALLS: &str = "pub fn f() {}\npub fn g() {\n    f();\n}\n";

#[test]
fn a_cfg_added_on_a_mod_line_reaches_the_file() {
    contexts_follow(
        "ctx_cfg_added",
        &[
            ("Cargo.toml", CONTEXT_MANIFEST),
            ("src/lib.rs", PLAIN_MOD),
            ("src/a.rs", CALLS),
        ],
        ("src/a.rs", "f();\n"),
        &[("src/a.rs", 7)],
        &[(&[("src/lib.rs", CFG_MOD)], &[])],
    );
}

#[test]
fn a_cfg_removed_from_a_mod_line_reaches_the_file() {
    contexts_follow(
        "ctx_cfg_removed",
        &[
            ("Cargo.toml", CONTEXT_MANIFEST),
            ("src/lib.rs", CFG_MOD),
            ("src/a.rs", CALLS),
        ],
        ("src/a.rs", "f();\n"),
        &[],
        &[(&[("src/lib.rs", PLAIN_MOD)], &[("src/a.rs", 7)])],
    );
}

/// A wrapper of the Rust extractor that overrides one public way of asking for an edge is asked by the indexer for every
/// site, alone and as a member of a `Dispatch`: what the indexer keeps for a resolve pass does not go round it.
mod wrappers {
    use super::common::{indexer_with, put, tmp};
    use provemap_engine::index::{
        Dispatch, Extracted, Extraction, ExtractionError, Extractor, Foreign, SiteRow,
    };
    use provemap_engine::model::Edge;
    use provemap_engine::rust::Rust;
    use provemap_engine::store;
    use rusqlite::Connection;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    macro_rules! as_rust {
        () => {
            fn name(&self) -> &'static str {
                Rust.name()
            }
            fn language(&self, path: &str) -> Option<&'static str> {
                Rust.language(path)
            }
            fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
                Rust.extract(language, path, text)
            }
            fn extract_all(
                &self,
                language: &str,
                path: &str,
                text: &str,
            ) -> Result<Extracted, ExtractionError> {
                Rust.extract_all(language, path, text)
            }
        };
    }

    struct AskedBySite(Arc<AtomicUsize>);

    impl Extractor for AskedBySite {
        as_rust!();
        fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
            Rust.resolve(conn, site)
        }
        fn resolve_site(
            &self,
            conn: &Connection,
            site: &SiteRow,
            foreign: Option<&Foreign>,
        ) -> store::Result<Option<Edge>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Rust.resolve_site(conn, site, foreign)
        }
    }

    struct AskedByResolve(Arc<AtomicUsize>);

    impl Extractor for AskedByResolve {
        as_rust!();
        fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Rust.resolve(conn, site)
        }
    }

    fn asked_for_every_site<E: Extractor>(name: &str, extractor: E, asked: &AtomicUsize) {
        let base = tmp(name);
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, "src/lib.rs", "mod a;\npub fn f() {}\n");
        put(
            &root,
            "src/a.rs",
            "use crate::f;\npub fn g() { f(); f(); }\n",
        );
        let sites = indexer_with(&root, &data, extractor)
            .sweep()
            .unwrap()
            .resolved;
        assert!(sites > 0);
        assert_eq!(asked.load(Ordering::Relaxed), sites, "{name}");
    }

    #[test]
    fn a_wrapper_that_overrides_resolve_site_is_asked_for_every_site() {
        let asked = Arc::new(AtomicUsize::new(0));
        asked_for_every_site("wrap_site", AskedBySite(asked.clone()), &asked);
        let asked = Arc::new(AtomicUsize::new(0));
        let member = Dispatch::new(vec![Box::new(AskedBySite(asked.clone()))]);
        asked_for_every_site("wrap_site_member", member, &asked);
    }

    #[test]
    fn a_wrapper_that_overrides_resolve_is_asked_for_every_site() {
        let asked = Arc::new(AtomicUsize::new(0));
        asked_for_every_site("wrap_resolve", AskedByResolve(asked.clone()), &asked);
        let asked = Arc::new(AtomicUsize::new(0));
        let member = Dispatch::new(vec![Box::new(AskedByResolve(asked.clone()))]);
        asked_for_every_site("wrap_resolve_member", member, &asked);
    }
}
