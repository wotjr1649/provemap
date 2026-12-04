//! The Rust extractor and binder on files on disk: acceptance A5 (spec) — two functions `f` in modules `a` and `b`,
//! a use alias switched from one to the other, then the call removed; once with the import and the call in one file,
//! once with the import re-exported from another module. After each save the old edge is gone, the new edge points at
//! the right definition and name span, and the dump equals a full build.

mod common;

use common::{dump, put, rust_full_dump, rust_indexer, tmp};
use provemap_engine::store::Reader;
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

    fn site_kind(&self, path: &str, needle: &str) -> String {
        let start = self.pos(path, needle);
        Reader::open(&self.data)
            .unwrap()
            .read(|conn| {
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
fn associated_items_fields_and_methods_resolve_from_known_types() {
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
    g.resolves((LIB, "self.^area /*1*/"), (LIB, "fn ^area(&self) -> u32;"));
    g.resolves((LIB, "^side /*2*/"), (LIB, "pub fn new(^side"));
    g.resolves((LIB, "self.^side /*3*/"), (LIB, "pub ^side: u32"));
    g.resolves((LIB, "Kind::^Big /*4*/"), (LIB, "^Big {"));
    g.resolves((LIB, "^size /*5*/"), (LIB, "^size: u32"));
    // an associated type named through a trait impl is the trait's declaration
    g.resolves((LIB, "Self::^Unit /*6*/"), (LIB, "type ^Unit;"));
    g.resolves((LIB, "Square::^new /*7*/"), (LIB, "pub fn ^new"));
    g.resolves((LIB, "s.^grow /*8*/"), (LIB, "pub fn ^grow"));
    g.resolves(
        (LIB, "s.^area /*9*/"),
        (LIB, "fn ^area(&self) -> Self::Unit"),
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
