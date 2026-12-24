//! Rust extraction: one tree-sitter parse and one walk that records definitions as symbols and every reference
//! identifier at a covered node type as a site. Lexical scopes (locals, generic parameters, items and use bindings of
//! blocks) are resolved here and travel in the qualifier as the bound symbol's name start.

use super::{Qual, is_crate_root, kind, module_prefix};
use crate::index::{Extracted, ExtractionError, parse};
use crate::model::{EdgeKind, Site, Span, Symbol};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ns {
    Type,
    Value,
    Macro,
    Any,
}

/// The second half of a site kind (`<edge kind>.<role>`): how resolution looks the name up.
pub(super) mod role {
    /// The type namespace: types, and modules or types before `::`.
    pub const TYPE: &str = "type";
    pub const VALUE: &str = "value";
    pub const MACRO: &str = "macro";
    /// Every namespace: the last segment of a use path and bare names in macro arguments.
    pub const ANY: &str = "any";
    pub const FIELD: &str = "field";
    pub const METHOD: &str = "method";
}

#[derive(Clone, Debug)]
struct Bind {
    name: String,
    ns: Ns,
    at: u32,
    /// The kind of symbol bound (`local`, `fn`, `const`, `use`, ...); a local is invisible inside nested items.
    kind: &'static str,
    /// A local's declared (or struct-literal) type path, for fields and methods on it.
    ty: Option<Vec<String>>,
    /// Declared under a cfg condition provemap cannot evaluate.
    cfg: bool,
    /// A single-identifier pattern that may be a path to a constant instead of a binding.
    pat: Option<Pat>,
}

impl Bind {
    fn new(name: String, ns: Ns, at: u32, kind: &'static str) -> Bind {
        Bind {
            name,
            ns,
            at,
            kind,
            ty: None,
            cfg: false,
            pat: None,
        }
    }

    fn local(&self) -> bool {
        self.kind == kind::LOCAL
    }
}

/// How resolution reads a single-identifier pattern that may be a path (`Qual::pat`).
#[derive(Clone, Debug)]
struct Pat {
    /// The name looked up in the module decides; otherwise a block binding or glob of unknown kind leaves it open.
    check: bool,
    /// No local symbol was recorded: uses of the name resolve as paths.
    ghost: bool,
    /// Statement macros of the enclosing blocks, which may define a constant of that name.
    macros: Vec<String>,
}

/// How deep the walk goes (nested nodes, patterns and use trees): deeper code has no sites and defines nothing, so
/// that no file can exhaust the stack.
pub(crate) const MAX_DEPTH: u32 = 128;
/// The id of code past the depth bound that may bind any name (it holds a glob import).
pub(super) const ANY: &str = "*";
/// The pseudo statement macro, and the `macro_items` signature, that mark code past the depth bound.
pub(super) const DEEP: &str = "#deep";
pub(super) const DEEP_SIG: &str = "deep";
/// How many links of a type or receiver expression are followed (`&&T`, `Box<Box<T>>`, `a.b.c`), and how many
/// segments a path may have to get sites.
pub(crate) const MAX_LINKS: u32 = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Barrier {
    #[default]
    None,
    /// An item boundary: outer locals are not visible.
    Item,
    /// A module boundary: nothing outer is visible.
    Module,
}

#[derive(Default)]
struct Scope {
    barrier: Barrier,
    binds: Vec<Bind>,
    globs: Vec<u32>,
    /// Macros invoked in statement position in this block (name, start byte, identifiers of the token tree): they may
    /// expand to items of the block, or to a `let` of an identifier passed to them.
    macros: Vec<(String, u32, Vec<String>)>,
}

#[derive(Clone)]
struct Seg<'t> {
    text: String,
    node: Option<Node<'t>>,
}

pub(super) fn extract(path: &str, text: &str) -> Result<Extracted, ExtractionError> {
    let tree = parse(
        tree_sitter_rust::LANGUAGE.into(),
        text,
        crate::settings::parse_timeout(),
    )?;
    let mut ex = Ex {
        src: text,
        path,
        prefix: module_prefix(path),
        symbols: vec![],
        sites: vec![],
        modules: vec![],
        names: vec![],
        parent: None,
        scopes: vec![Scope {
            barrier: Barrier::Module,
            ..Scope::default()
        }],
        self_ty: None,
        trait_: None,
        in_body: false,
        mac: false,
        cfg: vec![],
        no_bind: false,
        depth: 0,
        in_use: false,
        callee: None,
        implements: None,
        prebind: false,
        deep: HashSet::new(),
        file_mods: vec![],
        taken: HashSet::new(),
        test_spans: vec![],
    };
    let root = tree.root_node();
    ex.taken = ex.taken_names(root);
    if is_crate_root(path) {
        ex.symbols.push(Symbol {
            kind: kind::CRATE.into(),
            name: "crate".into(),
            qualified_name: "crate".into(),
            name_span: Span { start: 0, end: 0 },
            item_span: span(root),
            signature: None,
            visibility: Some("pub".into()),
            attributes: vec![],
            parent: None,
        });
    }
    // inner attributes of the file: #![cfg(...)]
    let mut a = Attrs::default();
    for c in named(root)
        .into_iter()
        .filter(|c| c.kind() == "inner_attribute_item")
    {
        if let Some(at) = c.named_child(0) {
            ex.attribute(at, &mut a);
        }
    }
    ex.cfg = std::mem::take(&mut a.cfg);
    ex.mac = a.proc_macro;
    if !ex.cfg.is_empty() {
        // the module itself is under the condition, which a `mod` declaration, in another file, does not carry
        match ex.symbols.first_mut() {
            Some(krate) => krate.attributes = ex.cfg.clone(),
            None => {
                let none = Span { start: 0, end: 0 };
                ex.add_symbol(kind::INNER_CFG, "#![cfg]", none, root, None, None);
            }
        }
    }
    if a.test {
        ex.test_spans.push(span(root));
    }
    ex.children(root);
    Ok(Extracted {
        symbols: ex.symbols,
        sites: ex.sites,
        test_spans: ex.test_spans,
        ..Extracted::default()
    })
}

fn named(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

fn span(n: Node) -> Span {
    Span {
        start: n.start_byte() as u32,
        end: n.end_byte() as u32,
    }
}

/// The name node a path or field expression ends in: the identifier a call or an impl's trait names.
fn last_name(mut n: Node) -> Node {
    for (kind, field) in [
        ("generic_function", "function"),
        ("generic_type", "type"),
        ("scoped_identifier", "name"),
        ("scoped_type_identifier", "name"),
        ("field_expression", "field"),
    ] {
        if n.kind() == kind
            && let Some(c) = n.child_by_field_name(field)
        {
            n = c;
        }
    }
    n
}

fn ns_match(have: Ns, want: Ns) -> bool {
    have == want || have == Ns::Any || want == Ns::Any
}

fn starts_upper(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}

/// Attributes of an item that change how it is read.
#[derive(Default)]
struct Attrs<'t> {
    /// cfg conditions that are not known to hold.
    cfg: Vec<String>,
    proc_macro: bool,
    /// The first and last node of the first proc-macro attribute's path: it may expand to any items.
    proc_attr: Option<(Node<'t>, Node<'t>)>,
    path: Option<String>,
    /// Only a build with tests has it: `#[cfg(test)]`, or an `all(...)` that lists `test`, written outside `cfg_attr`.
    test: bool,
}

/// Attributes that are no proc macros; any other attribute may be one. The names of the compiler's table (rust-lang/rust
/// 1.100.1, `compiler/rustc_feature/src/builtin_attrs.rs`), which no macro can take (the use is ambiguous), but for
/// those starting with `rustc`, which no attribute macro's path may; and [PRELUDE_MACROS], unless imported over.
const BUILTIN_ATTRS: &[&str] = &[
    "allow",
    "allow_internal_unsafe",
    "allow_internal_unstable",
    "automatically_derived",
    "bench",
    "cfg",
    "cfg_attr",
    "cfi_encoding",
    "cold",
    "collapse_debuginfo",
    "compiler_builtins",
    "const_continue",
    "coroutine",
    "coverage",
    "crate_name",
    "crate_type",
    "custom_mir",
    "debugger_visualizer",
    "default_lib_allocator",
    "deny",
    "deprecated",
    "derive",
    "doc",
    "expect",
    "export_name",
    "export_stable",
    "feature",
    "ffi_const",
    "ffi_pure",
    "forbid",
    "force_target_feature",
    "fundamental",
    "global_allocator",
    "ignore",
    "inline",
    "instruction_set",
    "instrument_fn",
    "lang",
    "link",
    "link_name",
    "link_ordinal",
    "link_section",
    "linkage",
    "loop_match",
    "macro_escape",
    "macro_export",
    "macro_use",
    "marker",
    "may_dangle",
    "move_size_limit",
    "must_not_suspend",
    "must_use",
    "naked",
    "needs_allocator",
    "needs_panic_runtime",
    "no_builtins",
    "no_core",
    "no_implicit_prelude",
    "no_link",
    "no_main",
    "no_mangle",
    "no_std",
    "non_exhaustive",
    "optimize",
    "panic_handler",
    "panic_runtime",
    "patchable_function_entry",
    "path",
    "pattern_complexity_limit",
    "pin_v2",
    "prelude_import",
    "proc_macro",
    "proc_macro_attribute",
    "proc_macro_derive",
    "profiler_runtime",
    "recursion_limit",
    "reexport_test_harness_main",
    "register_attribute_tool",
    "register_lint_tool",
    "register_tool",
    "repr",
    "sanitize",
    "should_panic",
    "stable",
    "target_feature",
    "test",
    "test_runner",
    "thread_local",
    "track_caller",
    "type_length_limit",
    "unsafe",
    "unstable",
    "unstable_feature_bound",
    "unstable_removed",
    "used",
    "warn",
    "windows_subsystem",
];
/// Macros of the standard prelude, which an import of the same name shadows.
const PRELUDE_MACROS: &[&str] = &["bench", "derive", "global_allocator", "test"];
const TOOL_ATTRS: &[&str] = &["rustfmt", "clippy", "diagnostic", "rustdoc"];

/// Evaluates a cfg predicate: `test` and `debug_assertions` hold (provemap indexes the test configuration, as
/// rust-analyzer does); anything else is unknown, and is consumed whole.
fn eval_cfg(tokens: &[&str], depth: u32) -> (Option<bool>, usize) {
    // unknown past the walk's depth bound; only this predicate is consumed, so its neighbours are still read
    if depth > crate::settings::get().graph.rust.extract_depth {
        return (None, predicate_len(tokens));
    }
    let Some(&first) = tokens.first() else {
        return (None, 0);
    };
    let list = |tokens: &[&str]| -> (Vec<Option<bool>>, usize) {
        // ( p , p , ... )
        let mut out = vec![];
        let mut i = 1;
        while i < tokens.len() && tokens[i] != ")" {
            if tokens[i] == "," {
                i += 1;
                continue;
            }
            let (v, used) = eval_cfg(&tokens[i..], depth + 1);
            out.push(v);
            i += used.max(1);
        }
        (out, i + 1)
    };
    match first {
        "all" | "any" | "not" if tokens.get(1) == Some(&"(") => {
            let (vals, used) = list(&tokens[1..]);
            let v = match first {
                "not" => vals.first().copied().flatten().map(|v| !v),
                "all" if vals.contains(&Some(false)) => Some(false),
                "all" if vals.iter().all(|v| *v == Some(true)) => Some(true),
                "any" if vals.contains(&Some(true)) => Some(true),
                "any" if vals.iter().all(|v| *v == Some(false)) => Some(false),
                _ => None,
            };
            (v, used + 1)
        }
        "test" | "debug_assertions" if matches!(tokens.get(1), None | Some(&(")" | ","))) => {
            (Some(true), 1)
        }
        // `name = value`, `name(...)`, or a name alone
        _ => (None, predicate_len(tokens)),
    }
}

/// Whether a cfg predicate holds only in a test build: `test`, or an `all(...)` that lists it.
fn only_in_tests(tokens: &[&str]) -> bool {
    match tokens {
        ["test"] => true,
        ["all", "(", args @ ..] => {
            let mut i = 0;
            while i < args.len() {
                let len = predicate_len(&args[i..]);
                if args[i..i + len] == ["test"] {
                    return true;
                }
                i += len.max(1);
            }
            false
        }
        _ => false,
    }
}

/// The number of tokens of the first predicate or listed attribute: up to the `,` or `)` that ends it, or all of them
/// when the delimiters do not balance. A loop, as it reads what is too deep to walk.
fn predicate_len(tokens: &[&str]) -> usize {
    let mut open = 0usize;
    for (i, &t) in tokens.iter().enumerate() {
        match t {
            "(" | "[" | "{" => open += 1,
            ")" | "," if open == 0 => return i,
            ")" | "]" | "}" => open = open.saturating_sub(1),
            _ => {}
        }
    }
    tokens.len()
}

/// The tokens of a node, as the leaves of its tree: comments left out, a string or character literal as one. A loop,
/// as token trees nest without bound.
fn leaves(n: Node) -> Vec<Node> {
    let mut out = vec![];
    let mut c = n.walk();
    loop {
        let at = c.node();
        let comment = matches!(at.kind(), "line_comment" | "block_comment");
        let literal = matches!(
            at.kind(),
            "string_literal" | "raw_string_literal" | "char_literal"
        );
        if !comment && !literal && c.goto_first_child() {
            continue;
        }
        if !comment && !at.byte_range().is_empty() {
            out.push(at);
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return out;
            }
        }
    }
}

/// Standard types that dereference to their one type argument and add no fields (and few methods) of their own.
const SMART_POINTERS: &[&str] = &[
    "Box",
    "Rc",
    "Arc",
    "Ref",
    "RefMut",
    "MutexGuard",
    "RwLockReadGuard",
    "RwLockWriteGuard",
];

const ITEM_KINDS: &[&str] = &[
    "function_item",
    "function_signature_item",
    "struct_item",
    "union_item",
    "enum_item",
    "trait_item",
    "impl_item",
    "mod_item",
    "type_item",
    "associated_type",
    "const_item",
    "static_item",
    "macro_definition",
    "use_declaration",
    "extern_crate_declaration",
    "foreign_mod_item",
];

struct Ex<'a> {
    src: &'a str,
    path: &'a str,
    prefix: Vec<String>,
    symbols: Vec<Symbol>,
    sites: Vec<Site>,
    /// Inline modules around the current node.
    modules: Vec<String>,
    /// The qualified-name chain inside the file (modules, items, impl type names).
    names: Vec<String>,
    parent: Option<usize>,
    scopes: Vec<Scope>,
    self_ty: Option<Vec<String>>,
    trait_: Option<Vec<String>>,
    /// Inside a function body or initializer: items here are block-scoped.
    in_body: bool,
    mac: bool,
    cfg: Vec<String>,
    /// In a later alternative of an or-pattern: its bindings repeat the first alternative's.
    no_bind: bool,
    /// Nesting of the walk (`MAX_DEPTH`).
    depth: u32,
    /// Inside a `use` declaration: its sites are imports.
    in_use: bool,
    /// The name node the innermost call being walked calls, and the trait name of the impl being walked (edge kinds
    /// `calls` and `implements`).
    callee: Option<usize>,
    implements: Option<usize>,
    /// Binding a block's use declarations before any is walked: bindings and globs only, no sites or symbols.
    prebind: bool,
    /// Qualified names of the `macro_items` symbols code past the depth bound added.
    deep: HashSet<String>,
    /// Qualified names of the `mod x;` declarations walked so far.
    file_mods: Vec<String>,
    taken: HashSet<&'static str>,
    /// The `#[cfg(test)]` modules.
    test_spans: Vec<Span>,
}

impl<'a> Ex<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    fn ident(&self, n: Node) -> String {
        self.word(n).to_string()
    }

    /// The text of a token, a raw identifier without its `r#`; a raw string keeps its own.
    fn word(&self, n: Node) -> &'a str {
        let t = self.text(n);
        t.strip_prefix("r#")
            .filter(|s| !s.starts_with(['"', '#']))
            .unwrap_or(t)
    }

    fn add_symbol(
        &mut self,
        kind: &str,
        name: &str,
        name_span: Span,
        item: Node,
        signature: Option<String>,
        visibility: Option<String>,
    ) -> usize {
        let mut q = self.prefix.clone();
        q.extend(self.names.iter().cloned());
        q.push(name.to_string());
        self.symbols.push(Symbol {
            kind: kind.into(),
            name: name.into(),
            qualified_name: q.join("::"),
            name_span,
            item_span: span(item),
            signature,
            visibility,
            attributes: self.cfg.clone(),
            parent: self.parent,
        });
        self.symbols.len() - 1
    }

    /// The edge kind of a site node, as eval/kinds.toml classifies it.
    fn edge_kind(&self, n: Node) -> EdgeKind {
        if self.in_use {
            EdgeKind::Imports
        } else if self.callee == Some(n.id()) {
            EdgeKind::Calls
        } else if self.implements == Some(n.id()) {
            EdgeKind::Implements
        } else if n.kind() == "type_identifier" {
            EdgeKind::TypeRef
        } else {
            EdgeKind::References
        }
    }

    fn site(&mut self, n: Node, role: &str, name: &str, mut q: Qual) {
        q.scope = self.modules.clone();
        q.mac |= self.mac;
        q.cfg |= !self.cfg.is_empty();
        self.sites.push(Site {
            span: span(n),
            kind: format!("{}.{role}", self.edge_kind(n).as_str()),
            name: name.into(),
            qualifier: q.encode(),
        });
    }

    /// The innermost binding of a name, and the block-level globs searched before it.
    fn lookup(&self, name: &str, ns: Ns) -> (Option<&Bind>, Vec<u32>) {
        self.find(name, ns, false)
    }

    /// `lookup`, skipping locals when `items` (a use path or a bound names items only).
    fn find(&self, name: &str, ns: Ns, items: bool) -> (Option<&Bind>, Vec<u32>) {
        let mut globs = vec![];
        let mut items_only = items;
        for s in self.scopes.iter().rev() {
            if let Some(b) = s
                .binds
                .iter()
                .rev()
                .find(|b| b.name == name && ns_match(b.ns, ns) && !(items_only && b.local()))
            {
                return (Some(b), globs);
            }
            globs.extend(&s.globs);
            match s.barrier {
                Barrier::Module => break,
                Barrier::Item => items_only = true,
                Barrier::None => {}
            }
        }
        (None, globs)
    }

    /// The statement macros that may change what a name at byte `site` means: those of the blocks its lookup passes
    /// before it finds a binding (each may define an item of that name), and those between the binding and the site in
    /// the binding's block that are given the name (each may `let` it anew, as `tokio::pin!(x)` does).
    fn block_macros(&self, name: &str, ns: Ns, site: u32) -> Vec<String> {
        let mut out = vec![];
        let mut items_only = false;
        for s in self.scopes.iter().rev() {
            let found = s
                .binds
                .iter()
                .rev()
                .find(|b| b.name == name && ns_match(b.ns, ns) && !(items_only && b.local()));
            if let Some(b) = found {
                let after = |at: u32| !b.local() || at > b.at;
                out.extend(
                    s.macros
                        .iter()
                        .filter(|(m, at, ids)| {
                            // code past the depth bound may bind anywhere in the scope
                            (m == DEEP || (after(*at) && *at < site)) && names(ids, name)
                        })
                        .map(|m| m.0.clone()),
                );
                break;
            }
            out.extend(
                s.macros
                    .iter()
                    .filter(|(m, _, ids)| m != DEEP || names(ids, name))
                    .map(|m| m.0.clone()),
            );
            match s.barrier {
                Barrier::Module => break,
                Barrier::Item => items_only = true,
                Barrier::None => {}
            }
        }
        out.sort();
        out.dedup();
        out
    }

    fn bind(&mut self, b: Bind) {
        if let Some(s) = self.scopes.last_mut() {
            s.binds.push(b);
        }
    }

    fn push_scope(&mut self, barrier: Barrier) {
        self.scopes.push(Scope {
            barrier,
            ..Scope::default()
        });
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    /// Enters a definition: its name joins the qualified-name chain and it becomes the parent.
    fn enter(&mut self, idx: usize, name: &str, barrier: Barrier) -> Option<usize> {
        self.names.push(name.to_string());
        self.push_scope(barrier);
        self.parent.replace(idx)
    }

    fn leave(&mut self, parent: Option<usize>) {
        self.pop_scope();
        self.names.pop();
        self.parent = parent;
    }

    /// Counts one level of nesting; false (and nothing is walked) beyond `MAX_DEPTH`.
    fn descend(&mut self, n: Node) -> bool {
        if self.depth >= crate::settings::get().graph.rust.extract_depth {
            self.cut(n);
            return false;
        }
        self.depth += 1;
        true
    }

    /// Code past the depth bound may bind any name written in it: the current scope gets a pseudo statement macro and
    /// the module a `macro_items` symbol per such name (signature `deep`), so lookups of those names through them are
    /// not proven, and rule 2 re-resolves sites of those names elsewhere.
    fn cut(&mut self, n: Node) {
        let mut ids = vec![];
        let mut c = n.walk();
        loop {
            let x = c.node();
            // every node that may bind or name: identifiers of each kind (shorthand fields, raw identifiers),
            // and metavariables
            if x.kind().ends_with("identifier") {
                ids.push(self.ident(x));
            } else if x.kind() == "metavariable" {
                ids.push(self.text(x).trim_start_matches('$').to_string());
            } else if x.kind() == "use_wildcard" {
                // a glob binds names it does not write: any name
                ids.push(ANY.into());
            }
            if c.goto_first_child() {
                continue;
            }
            while !c.goto_next_sibling() {
                if !c.goto_parent() {
                    ids.sort();
                    ids.dedup();
                    return self.mark_deep(n, ids);
                }
            }
        }
    }

    fn mark_deep(&mut self, n: Node, ids: Vec<String>) {
        if let Some(s) = self.scopes.last_mut() {
            s.macros
                .push((DEEP.into(), n.start_byte() as u32, ids.clone()));
        }
        for id in ids {
            let mut q = self.prefix.clone();
            q.extend(self.modules.iter().cloned());
            q.push(id.clone());
            let qualified_name = q.join("::");
            if !self.deep.insert(qualified_name.clone()) {
                continue;
            }
            self.symbols.push(Symbol {
                kind: kind::MACRO_ITEMS.into(),
                name: id,
                qualified_name,
                name_span: span(n),
                item_span: span(n),
                signature: Some(DEEP_SIG.into()),
                visibility: None,
                attributes: vec![],
                parent: None,
            });
        }
    }

    fn children(&mut self, n: Node) {
        let kids = named(n);
        // items of a module, impl or trait, where a macro call may expand to items
        let top = matches!(n.kind(), "source_file" | "declaration_list");
        for i in 0..kids.len() {
            self.visit(&kids, i, top);
        }
    }

    /// The attributes of `kids[i]`: the outer ones written before it (items, statements, variants, fields: siblings of
    /// the node) and the inner ones of its body.
    fn item_attrs<'t>(&self, kids: &[Node<'t>], i: usize) -> Attrs<'t> {
        let mut a = Attrs::default();
        // inner ones first, each list last first: the first `path` written wins
        let n = kids[i];
        let body = match n.kind() {
            "block" => Some(n),
            _ => n.child_by_field_name("body"),
        };
        // those of a `match` body are parsed into its first arm, or an error node when it has none
        let arm = body.filter(|b| b.kind() == "match_block").and_then(|b| {
            named(b)
                .into_iter()
                .find(|c| c.is_error() || c.kind() == "match_arm")
        });
        for c in [body, arm].into_iter().flatten().flat_map(named).rev() {
            if c.kind() == "inner_attribute_item"
                && let Some(at) = c.named_child(0)
            {
                self.attribute(at, &mut a);
            }
        }
        for p in kids[..i].iter().rev() {
            match p.kind() {
                "attribute_item" => {
                    if let Some(at) = p.named_child(0) {
                        self.attribute(at, &mut a);
                    }
                }
                "line_comment" | "block_comment" => {}
                _ => break,
            }
        }
        a
    }

    /// Visits `kids[i]` under its outer attributes; `top` when the kids are items of a module, impl or trait.
    fn visit(&mut self, kids: &[Node], i: usize, top: bool) {
        let n = kids[i];
        if matches!(
            n.kind(),
            "attribute_item" | "line_comment" | "block_comment"
        ) || !self.descend(n)
        {
            return;
        }
        let a = self.item_attrs(kids, i);
        // `m!(...);` at item level is an expression statement around the call
        let item_macro = match n.kind() {
            "macro_invocation" if top => Some(n),
            "expression_statement" if top => {
                n.named_child(0).filter(|m| m.kind() == "macro_invocation")
            }
            _ => None,
        };
        let (cfg_len, mac) = (self.cfg.len(), self.mac);
        if a.test && n.kind() == "mod_item" {
            self.test_spans.push(span(n));
        }
        self.cfg.extend(a.cfg);
        self.mac |= a.proc_macro;
        if ITEM_KINDS.contains(&n.kind()) || item_macro.is_some() {
            self.item(item_macro.unwrap_or(n), a.path);
            // a proc-macro attribute may expand to any items of the module
            if let Some((first, last)) = a.proc_attr {
                let name = self.text(last).to_string();
                let path = Span {
                    start: span(first).start,
                    end: span(last).end,
                };
                let i = self.add_symbol(kind::MACRO_ITEMS, &name, path, first, None, None);
                self.symbols[i].item_span = path;
            }
        } else {
            self.dispatch(n);
        }
        self.cfg.truncate(cfg_len);
        self.mac = mac;
        self.depth -= 1;
    }

    fn node(&mut self, n: Node) {
        if !self.descend(n) {
            return;
        }
        self.dispatch(n);
        self.depth -= 1;
    }

    fn dispatch(&mut self, n: Node) {
        match n.kind() {
            k if ITEM_KINDS.contains(&k) => self.item(n, None),
            "attribute_item"
            | "inner_attribute_item"
            | "line_comment"
            | "block_comment"
            | "lifetime"
            | "label"
            | "visibility_modifier"
            | "token_tree"
            | "field_identifier"
            | "self"
            | "super"
            | "crate" => {}
            "macro_invocation" => self.macro_call(n),
            "block" => self.block(n),
            "let_declaration" => self.let_decl(n),
            "closure_expression" => self.closure(n),
            "if_expression" | "while_expression" => self.conditional(n),
            "call_expression" => {
                let callee = n.child_by_field_name("function").map(|f| last_name(f).id());
                let outer = std::mem::replace(&mut self.callee, callee);
                self.children(n);
                self.callee = outer;
            }
            "binary_expression" => self.binary(n),
            "for_expression" => self.for_loop(n),
            "match_expression" => self.match_expr(n),
            "identifier" | "scoped_identifier" => self.path(n, Ns::Value),
            "type_arguments" => {
                for a in named(n) {
                    self.type_arg(a);
                }
            }
            "type_identifier" | "scoped_type_identifier" => self.path(n, Ns::Type),
            "generic_type" | "generic_type_with_turbofish" => self.generic_type(n),
            "type_binding" => {
                for f in ["type_arguments", "type"] {
                    if let Some(c) = n.child_by_field_name(f) {
                        self.node(c);
                    }
                }
            }
            "field_expression" => self.field(n),
            "struct_expression" => self.struct_expr(n),
            "parameter" => {
                if let Some(t) = n.child_by_field_name("type") {
                    self.node(t);
                }
            }
            _ => self.children(n),
        }
    }

    /// A type argument; a bare name may be a constant (`Modulo<PRIME>`).
    fn type_arg(&mut self, a: Node) {
        if a.kind() == "type_identifier" {
            self.path(a, Ns::Any);
        } else {
            self.node(a);
        }
    }

    /// `a + b + c` nests to the left: walked as a list, not by recursion.
    fn binary(&mut self, n: Node) {
        let mut rights = vec![];
        let mut cur = n;
        while cur.kind() == "binary_expression"
            && let Some(l) = cur.child_by_field_name("left")
        {
            rights.extend(cur.child_by_field_name("right"));
            cur = l;
        }
        self.node(cur);
        for r in rights.into_iter().rev() {
            self.node(r);
        }
    }

    /// The prelude macros of [BUILTIN_ATTRS] that a `use` of the file brings in, so another macro may have the name.
    // shortcut: for the whole file; a `#[macro_use] extern crate` that brings one in is not seen (a glob that does is an
    // ambiguity error)
    fn taken_names(&self, root: Node) -> HashSet<&'static str> {
        let mut taken = HashSet::new();
        let mut todo = vec![root];
        while let Some(n) = todo.pop() {
            if n.kind() != "use_declaration" {
                todo.extend(named(n));
                continue;
            }
            let tokens: Vec<&str> = leaves(n).into_iter().map(|l| self.word(l)).collect();
            // the name a `use` binds ends its path or follows `as`
            for w in tokens
                .windows(2)
                .filter(|w| matches!(w[1], "," | "}" | ";"))
            {
                taken.extend(PRELUDE_MACROS.iter().find(|m| **m == w[0]));
            }
        }
        taken
    }

    fn attribute<'t>(&self, at: Node<'t>, a: &mut Attrs<'t>) {
        let nodes = leaves(at);
        let tokens: Vec<&str> = nodes.iter().map(|&n| self.word(n)).collect();
        // a condition that does not parse, as with a string that never ends, is unknown: never true
        if at.has_error() && matches!(tokens.first(), Some(&("cfg" | "cfg_attr"))) {
            a.cfg.push(tokens.concat());
            return;
        }
        self.read_attribute(&nodes, &tokens, 0, false, a);
    }

    /// One attribute (`path`, `path = value` or `path(...)`), written alone or listed in `depth` levels of `cfg_attr`;
    /// `unknown` when one of their conditions is not known to hold.
    fn read_attribute<'t>(
        &self,
        nodes: &[Node<'t>],
        tokens: &[&str],
        depth: u32,
        unknown: bool,
        a: &mut Attrs<'t>,
    ) {
        // the index of the path's last segment
        let mut last = usize::from(tokens.first() == Some(&"::"));
        while tokens.get(last + 1) == Some(&"::") {
            last += 2;
        }
        let Some(path) = tokens.get(..=last) else {
            return;
        };
        let rest = &tokens[last + 1..];
        // what a parenthesized argument holds
        let inner = rest.get(1..rest.len().saturating_sub(1)).unwrap_or(&[]);
        match path {
            ["cfg"] => {
                // in a `cfg_attr` it applies only where that condition holds, and a condition read as holding here is
                // one of the test configuration, not of every build
                a.test |= depth == 0 && only_in_tests(inner);
                if eval_cfg(inner, depth).0 != Some(true) {
                    a.cfg.push(format!("cfg{}", rest.concat()));
                }
            }
            ["cfg_attr"] => {
                let (holds, mut i) = eval_cfg(inner, depth);
                if holds == Some(false) {
                    return;
                }
                if depth >= crate::settings::get().graph.rust.extract_depth {
                    // unread: it may disable the item, or expand to anything
                    a.cfg.push(format!("cfg_attr{}", rest.concat()));
                    a.proc_macro = true;
                    a.proc_attr = a.proc_attr.or(Some((nodes[0], nodes[last])));
                    return;
                }
                let mut listed = vec![];
                while i < inner.len() {
                    if inner[i] == "," {
                        i += 1;
                        continue;
                    }
                    let len = predicate_len(&inner[i..]).max(1);
                    listed.push(i..i + len);
                    i += len;
                }
                // `inner` starts after the path and `(`; last first, as `outer_attrs` reads, so the first `path` wins
                let nodes = nodes.get(last + 2..).unwrap_or(&[]);
                for r in listed.into_iter().rev() {
                    let unknown = unknown || holds.is_none();
                    self.read_attribute(&nodes[r.clone()], &inner[r], depth + 1, unknown, a);
                }
            }
            // which file the module is in is not known
            ["path"] if unknown => a.cfg.push(format!("cfg_attr(path{})", rest.concat())),
            ["path"] => a.path = rest.get(1).map(|v| v.trim_matches('"').to_string()),
            _ => {
                let builtin = match path {
                    [name] => {
                        (BUILTIN_ATTRS.contains(name) && !self.taken.contains(name))
                            || name.starts_with("rustc")
                    }
                    [tool, ..] => TOOL_ATTRS.contains(tool),
                    [] => false,
                };
                a.proc_macro |= !builtin;
                if !builtin {
                    a.proc_attr = a.proc_attr.or(Some((nodes[0], nodes[last])));
                }
            }
        }
    }

    fn visibility(&self, n: Node) -> Option<String> {
        named(n)
            .into_iter()
            .find(|c| c.kind() == "visibility_modifier")
            .map(|v| self.text(v).split_whitespace().collect())
    }

    fn item(&mut self, n: Node, path_attr: Option<String>) {
        match n.kind() {
            "function_item" | "function_signature_item" => self.function(n),
            "struct_item" | "union_item" => self.structure(n),
            "enum_item" => self.enumeration(n),
            "trait_item" => self.trait_item(n),
            "impl_item" => self.impl_item(n),
            "mod_item" => self.module(n, path_attr),
            "type_item" | "associated_type" => self.type_item(n),
            "const_item" | "static_item" => self.constant(n),
            "macro_definition" => {
                if let Some(name) = n.child_by_field_name("name") {
                    let id = self.ident(name);
                    // which `mod x;` declarations it comes after decides the files it is in textual scope in; their
                    // qualified names, so that reordering them changes this row (rule 2), as a count would not
                    let after = Some(self.file_mods.join(" "));
                    self.add_symbol(kind::MACRO, &id, span(name), n, after, None);
                }
            }
            "use_declaration" => {
                let vis = self.visibility(n);
                if let Some(arg) = n.child_by_field_name("argument") {
                    let outer = std::mem::replace(&mut self.in_use, true);
                    self.use_tree(arg, &[], &vis);
                    self.in_use = outer;
                }
            }
            "extern_crate_declaration" => self.extern_crate(n),
            "macro_invocation" => {
                if let Some(m) = n.child_by_field_name("macro") {
                    let name = self.ident(m);
                    self.add_symbol(kind::MACRO_ITEMS, &name, span(m), n, None, None);
                }
                self.macro_call(n);
            }
            _ => self.children(n),
        }
    }

    /// Path segments of a path node; generic arguments and qualified types met on the way go to `extra`. Paths nest
    /// to the left (`a::b` holds `a`), so the walk goes down a loop and the names come out reversed.
    fn segments<'t>(&self, n: Node<'t>, extra: &mut Vec<Node<'t>>) -> Vec<Seg<'t>> {
        let mut rev: Vec<Seg<'t>> = vec![];
        let mut cur = n;
        loop {
            match cur.kind() {
                "scoped_identifier" | "scoped_type_identifier" => {
                    if let Some(name) = cur.child_by_field_name("name") {
                        rev.push(self.segment(name, extra));
                    }
                    match cur.child_by_field_name("path") {
                        Some(p) => cur = p,
                        None => {
                            rev.push(Seg {
                                text: String::new(),
                                node: None,
                            });
                            break;
                        }
                    }
                }
                "generic_type" | "generic_type_with_turbofish" => {
                    if let Some(a) = cur.child_by_field_name("type_arguments") {
                        extra.push(a);
                    }
                    match cur.child_by_field_name("type") {
                        Some(t) => cur = t,
                        None => {
                            rev.push(self.segment(cur, &mut vec![]));
                            break;
                        }
                    }
                }
                "bracketed_type" => match cur.named_child(0) {
                    Some(q) if q.kind() == "qualified_type" => {
                        extra.extend(q.child_by_field_name("type"));
                        match q.child_by_field_name("alias") {
                            Some(a) => cur = a,
                            None => {
                                rev.push(self.segment(q, &mut vec![]));
                                break;
                            }
                        }
                    }
                    inner => {
                        extra.extend(inner);
                        rev.push(self.segment(cur, &mut vec![]));
                        break;
                    }
                },
                _ => {
                    rev.push(self.segment(cur, extra));
                    break;
                }
            }
        }
        rev.reverse();
        rev
    }

    /// One segment of a path: a name, a keyword, or `?` for anything else (which goes to `extra`).
    fn segment<'t>(&self, n: Node<'t>, extra: &mut Vec<Node<'t>>) -> Seg<'t> {
        let (text, node) = match n.kind() {
            "identifier" | "type_identifier" => (self.ident(n), Some(n)),
            "self" | "super" | "crate" => (n.kind().into(), None),
            "metavariable" => (self.text(n).into(), None),
            "generic_type"
            | "generic_type_with_turbofish"
            | "bracketed_type"
            | "qualified_type" => ("?".into(), None),
            _ => {
                extra.push(n);
                ("?".into(), None)
            }
        };
        Seg { text, node }
    }

    fn path(&mut self, n: Node, ns: Ns) {
        let mut extra = vec![];
        let segs = self.segments(n, &mut extra);
        self.emit_path(&segs, ns, None, 0);
        for e in extra {
            self.node(e);
        }
    }

    /// The qualifier shared by the sites of one path: the lexical binding of its first segment, and the self type
    /// when it starts with `Self`.
    fn path_qual(&self, segs: &[Seg], ns: Ns) -> Qual {
        let mut q = Qual::default();
        let Some(first) = segs.first() else { return q };
        if first.text == "Self" {
            q.self_ty = self.self_ty.clone();
            q.trait_ = self.trait_.clone();
        } else if first.node.is_some() {
            let first_ns = if segs.len() > 1 { Ns::Type } else { ns };
            let (b, globs) = self.lookup(&first.text, first_ns);
            q.at = b.map(|b| b.at);
            q.globs = globs;
            let at = first.node.map_or(0, |n| n.start_byte() as u32);
            q.block_macros = self.block_macros(&first.text, first_ns, at);
            // a pattern's name that may be a constant: resolution reads it (a ghost has no symbol: a path)
            if let Some(p) = b.and_then(|b| b.pat.as_ref()).filter(|_| segs.len() == 1) {
                q.pat = Some(p.check);
                q.block_macros.extend(p.macros.iter().cloned());
                if p.ghost {
                    q.at = None;
                }
            }
            if first_ns == Ns::Macro {
                // a macro call is a statement macro of its own block
                q.block_macros.retain(|m| m != &first.text);
            }
        }
        q
    }

    /// Sites for the segments of a path from index `from`: the last in `ns` (or `role`), the others as modules or
    /// types.
    fn emit_path(&mut self, segs: &[Seg], ns: Ns, role: Option<&str>, from: usize) {
        // each site carries the segments before it: a path longer than any real one would cost quadratic space
        if segs.len() > crate::settings::get().graph.rust.extract_max_links as usize {
            return;
        }
        let q = self.path_qual(segs, ns);
        for (i, s) in segs.iter().enumerate().skip(from) {
            let Some(node) = s.node else { continue };
            // rust-analyzer gives `Self` no definition: it is a keyword, not a name to resolve
            if s.text == "Self" {
                continue;
            }
            let r = if i + 1 < segs.len() {
                role::TYPE
            } else {
                role.unwrap_or(match ns {
                    Ns::Type => role::TYPE,
                    Ns::Value => role::VALUE,
                    Ns::Macro => role::MACRO,
                    Ns::Any => role::ANY,
                })
            };
            let mut qi = q.clone();
            qi.path = segs[..i].iter().map(|s| s.text.clone()).collect();
            self.site(node, r, &s.text, qi);
        }
    }

    /// A type path a receiver or struct literal names, when resolution can follow it from the module: plain paths
    /// whose first segment is not bound in a block or to a generic parameter.
    fn type_path(&self, t: Node) -> Option<Vec<String>> {
        self.type_path_in(t, 0)
    }

    fn type_path_in(&self, t: Node, links: u32) -> Option<Vec<String>> {
        if links > crate::settings::get().graph.rust.extract_max_links {
            return None;
        }
        let t = strip_refs_only(t);
        match t.kind() {
            // Box<T>, Rc<T>, Arc<T>: the pointer's path, `*`, then T's (fields and most methods are T's)
            "generic_type"
                if self
                    .text(t.child_by_field_name("type")?)
                    .rsplit("::")
                    .next()
                    .is_some_and(|n| SMART_POINTERS.contains(&n)) =>
            {
                let args = named(t.child_by_field_name("type_arguments")?);
                let [arg] = args.as_slice() else { return None };
                let mut p =
                    self.free_path(&self.segments(t.child_by_field_name("type")?, &mut vec![]))?;
                p.push("*".into());
                p.extend(self.type_path_in(*arg, links + 1)?);
                Some(p)
            }
            "type_identifier"
            | "scoped_type_identifier"
            | "generic_type"
            | "generic_type_with_turbofish" => {
                let segs = self.segments(t, &mut vec![]);
                self.free_path(&segs)
            }
            _ => None,
        }
    }

    fn free_path(&self, segs: &[Seg]) -> Option<Vec<String>> {
        let first = segs.first()?;
        if segs.iter().any(|s| s.text == "?") {
            return None;
        }
        if first.text == "Self" {
            self.self_ty.as_ref().or(self.trait_.as_ref())?;
        } else if first.node.is_some() {
            // bound in a block, or maybe brought in by a block's glob: the module does not see it
            let (b, globs) = self.lookup(&first.text, Ns::Type);
            if b.is_some() || !globs.is_empty() {
                return None;
            }
        }
        Some(segs.iter().map(|s| s.text.clone()).collect())
    }

    fn generic_type(&mut self, n: Node) {
        let Some(t) = n.child_by_field_name("type") else {
            return self.children(n);
        };
        let mut extra = vec![];
        let segs = self.segments(t, &mut extra);
        self.emit_path(&segs, Ns::Type, None, 0);
        for e in extra {
            self.node(e);
        }
        let Some(args) = n.child_by_field_name("type_arguments") else {
            return;
        };
        for a in named(args) {
            if a.kind() != "type_binding" {
                self.node(a);
                continue;
            }
            // Iterator<Item = T>: the associated type of the trait
            if let Some(name) = a.child_by_field_name("name") {
                let mut s = segs.clone();
                s.push(Seg {
                    text: self.ident(name),
                    node: Some(name),
                });
                self.emit_path(&s, Ns::Type, None, s.len() - 1);
            }
            self.node(a);
        }
    }

    /// The type of a receiver expression as a path and the fields followed from it.
    fn receiver(&self, v: Node) -> Option<(Vec<String>, Vec<String>)> {
        self.receiver_in(v, 0)
    }

    fn receiver_in(&self, v: Node, links: u32) -> Option<(Vec<String>, Vec<String>)> {
        if links > crate::settings::get().graph.rust.extract_max_links {
            return None;
        }
        match v.kind() {
            "self" => (self.self_ty.is_some() || self.trait_.is_some())
                .then(|| (vec!["Self".into()], vec![])),
            "identifier" => {
                let (b, globs) = self.lookup(&self.ident(v), Ns::Value);
                if !globs.is_empty() {
                    return None;
                }
                // a binding under an unknown cfg may not exist
                b.filter(|b| !b.cfg)?.ty.clone().map(|t| (t, vec![]))
            }
            "field_expression" => {
                let f = v
                    .child_by_field_name("field")
                    .filter(|f| f.kind() == "field_identifier")?;
                let (r, mut via) = self.receiver_in(v.child_by_field_name("value")?, links + 1)?;
                via.push(self.ident(f));
                Some((r, via))
            }
            "parenthesized_expression" | "reference_expression" => self.receiver_in(
                v.child_by_field_name("value")
                    .or_else(|| v.named_child(0))?,
                links + 1,
            ),
            _ => None,
        }
    }

    fn recv_qual(&self, recv: Option<(Vec<String>, Vec<String>)>) -> Qual {
        let mut q = Qual::default();
        if let Some((r, via)) = recv {
            if r.first().is_some_and(|s| s == "Self") {
                q.self_ty = self.self_ty.clone();
                q.trait_ = self.trait_.clone();
            } else if let Some(first) = r.first() {
                q.block_macros = self.block_macros(first, Ns::Type, u32::MAX);
            }
            q.recv = Some(r);
            q.via = via;
        }
        q
    }

    fn field(&mut self, n: Node) {
        let value = n.child_by_field_name("value");
        if let Some(v) = value {
            self.node(v);
        }
        let Some(f) = n
            .child_by_field_name("field")
            .filter(|f| f.kind() == "field_identifier")
        else {
            return;
        };
        let method = self.callee == Some(f.id());
        // a statement macro that may bind the receiver's variable anew is among those the type path's lookup passes
        let q = self.recv_qual(value.and_then(|v| self.receiver(v)));
        let name = self.ident(f);
        self.site(f, if method { role::METHOD } else { role::FIELD }, &name, q);
    }

    fn struct_expr(&mut self, n: Node) {
        let mut recv = None;
        if let Some(t) = n.child_by_field_name("name") {
            let mut extra = vec![];
            let segs = self.segments(t, &mut extra);
            self.emit_path(&segs, Ns::Type, None, 0);
            for e in extra {
                self.node(e);
            }
            recv = self.free_path(&segs);
        }
        let Some(body) = n.child_by_field_name("body") else {
            return;
        };
        for c in named(body) {
            match c.kind() {
                "field_initializer" => {
                    if let Some(f) = c
                        .child_by_field_name("field")
                        .filter(|f| f.kind() == "field_identifier")
                    {
                        let q = self.recv_qual(recv.clone().map(|r| (r, vec![])));
                        let name = self.ident(f);
                        self.site(f, role::FIELD, &name, q);
                    }
                    if let Some(v) = c.child_by_field_name("value") {
                        self.node(v);
                    }
                }
                _ => self.node(c),
            }
        }
    }

    fn macro_call(&mut self, n: Node) {
        if let Some(m) = n.child_by_field_name("macro") {
            let mut extra = vec![];
            let segs = self.segments(m, &mut extra);
            self.emit_path(&segs, Ns::Macro, Some(role::MACRO), 0);
        }
        let Some(tt) = named(n).into_iter().find(|c| c.kind() == "token_tree") else {
            return;
        };
        let mut toks = vec![];
        flatten(tt, &mut toks);
        let mac = std::mem::replace(&mut self.mac, true);
        let src = self.src;
        let text = |i: usize| toks.get(i).map_or("", |t: &Node| &src[t.byte_range()]);
        for i in 0..toks.len() {
            let t = toks[i];
            if t.kind() != "identifier" || (i > 0 && text(i - 1) == "$") {
                continue;
            }
            let name = self.ident(t);
            let next = text(i + 1);
            if i > 0 && text(i - 1) == "." {
                let self_recv =
                    i >= 2 && toks[i - 2].kind() == "self" && (i < 3 || text(i - 3) != ".");
                let q = self.recv_qual(
                    self_recv
                        .then(|| (vec!["Self".to_string()], vec![]))
                        .filter(|_| self.self_ty.is_some() || self.trait_.is_some()),
                );
                self.site(
                    t,
                    if next == "(" {
                        role::METHOD
                    } else {
                        role::FIELD
                    },
                    &name,
                    q,
                );
                continue;
            }
            let mut segs = vec![Seg {
                text: name.clone(),
                node: Some(t),
            }];
            let mut j = i;
            while j >= 2
                && segs.len() <= crate::settings::get().graph.rust.extract_max_links as usize
                && text(j - 1) == "::"
                && matches!(
                    toks[j - 2].kind(),
                    "identifier" | "self" | "super" | "crate"
                )
            {
                let k = toks[j - 2];
                let node = (k.kind() == "identifier").then_some(k);
                segs.insert(
                    0,
                    Seg {
                        text: node.map_or(k.kind().to_string(), |k| self.ident(k)),
                        node,
                    },
                );
                j -= 2;
            }
            if j >= 1 && text(j - 1) == "::" {
                segs.insert(
                    0,
                    Seg {
                        text: String::new(),
                        node: None,
                    },
                );
            }
            let (ns, role) = match next {
                "!" => (Ns::Macro, role::MACRO),
                "::" => (Ns::Type, role::TYPE),
                _ => (Ns::Any, role::ANY),
            };
            if name != "Self"
                && segs.len() <= crate::settings::get().graph.rust.extract_max_links as usize
            {
                let mut q = self.path_qual(&segs, ns);
                q.path = segs[..segs.len() - 1]
                    .iter()
                    .map(|s| s.text.clone())
                    .collect();
                self.site(t, role, &name, q);
            }
        }
        self.mac = mac;
    }

    fn block(&mut self, n: Node) {
        self.push_scope(Barrier::None);
        let in_body = std::mem::replace(&mut self.in_body, true);
        let kids = named(n);
        // a macro in statement position may expand to items, visible in all of the block
        for k in &kids {
            let m = match k.kind() {
                "expression_statement" => {
                    k.named_child(0).filter(|m| m.kind() == "macro_invocation")
                }
                "macro_invocation" => Some(*k),
                _ => None,
            };
            let Some((m, name)) = m.and_then(|m| Some((m, m.child_by_field_name("macro")?))) else {
                continue;
            };
            let text = self.src[name.byte_range()]
                .rsplit("::")
                .next()
                .unwrap_or("");
            let mut toks = vec![];
            for tt in named(m).into_iter().filter(|c| c.kind() == "token_tree") {
                flatten(tt, &mut toks);
            }
            let mut ids: Vec<String> = toks
                .iter()
                .filter(|t| t.kind() == "identifier")
                .map(|t| self.ident(*t))
                .collect();
            // sorted: `block_macros` searches them
            ids.sort();
            ids.dedup();
            if let Some(s) = self.scopes.last_mut() {
                s.macros.push((
                    text.trim_start_matches("r#").to_string(),
                    m.start_byte() as u32,
                    ids,
                ));
            }
        }
        // a block's items, use bindings and globs are visible in all of it, its use paths included
        for (i, k) in kids.iter().enumerate() {
            if k.kind() == "use_declaration" || !ITEM_KINDS.contains(&k.kind()) {
                continue;
            }
            let cfg = !self.item_attrs(&kids, i).cfg.is_empty();
            let Some(name) = k.child_by_field_name("name") else {
                continue;
            };
            let (ns, kind) = match k.kind() {
                "function_item" => (Ns::Value, kind::FN),
                "const_item" => (Ns::Value, kind::CONST),
                "static_item" => (Ns::Value, kind::STATIC),
                "macro_definition" => (Ns::Macro, kind::MACRO),
                "struct_item" if struct_form(*k) != "named" => (Ns::Any, kind::STRUCT),
                "struct_item" => (Ns::Type, kind::STRUCT),
                "mod_item" => (Ns::Type, kind::MOD),
                _ => (Ns::Type, kind::TYPE),
            };
            let mut b = Bind::new(self.ident(name), ns, name.start_byte() as u32, kind);
            b.cfg = cfg;
            self.bind(b);
        }
        self.prebind = true;
        for (i, k) in kids.iter().enumerate() {
            if k.kind() != "use_declaration" {
                continue;
            }
            let cfg_len = self.cfg.len();
            let a = self.item_attrs(&kids, i);
            self.cfg.extend(a.cfg);
            if let Some(arg) = k.child_by_field_name("argument") {
                self.use_tree(arg, &[], &None);
            }
            self.cfg.truncate(cfg_len);
        }
        self.prebind = false;
        for (i, k) in kids.iter().enumerate() {
            if k.kind() == "use_declaration" {
                self.visit(&kids, i, false);
            }
        }
        for i in 0..kids.len() {
            if kids[i].kind() != "use_declaration" {
                self.visit(&kids, i, false);
            }
        }
        self.in_body = in_body;
        self.pop_scope();
    }

    fn let_decl(&mut self, n: Node) {
        let ty = n.child_by_field_name("type");
        let value = n.child_by_field_name("value");
        let alt = n.child_by_field_name("alternative");
        for c in [ty, value, alt].into_iter().flatten() {
            self.node(c);
        }
        let known = ty.and_then(|t| self.type_path(t)).or_else(|| {
            let v = value.filter(|v| v.kind() == "struct_expression")?;
            let segs = self.segments(v.child_by_field_name("name")?, &mut vec![]);
            self.free_path(&segs)
        });
        if let Some(p) = n.child_by_field_name("pattern") {
            let mut binds = vec![];
            // `let mut x`: the `mut` makes `x` a binding
            let mutable = named(n).iter().any(|c| c.kind() == "mutable_specifier");
            if mutable && p.kind() == "identifier" {
                let name = self.ident(p);
                self.binding(p, &name, known, None, &mut binds);
            } else {
                self.pattern(p, alt.is_some(), known, &mut binds);
            }
            for b in binds {
                self.bind(b);
            }
        }
    }

    fn closure(&mut self, n: Node) {
        self.push_scope(Barrier::None);
        let mut binds = vec![];
        if let Some(ps) = n.child_by_field_name("parameters") {
            for p in named(ps) {
                self.param(p, true, &mut binds);
            }
        }
        for b in binds {
            self.bind(b);
        }
        for f in ["return_type", "body"] {
            if let Some(c) = n.child_by_field_name(f) {
                self.node(c);
            }
        }
        self.pop_scope();
    }

    fn param(&mut self, p: Node, closure: bool, binds: &mut Vec<Bind>) {
        match p.kind() {
            "parameter" => {
                let ty = p.child_by_field_name("type");
                if let Some(t) = ty {
                    self.node(t);
                }
                let known = ty.and_then(|t| self.type_path(t));
                if let Some(pat) = p.child_by_field_name("pattern") {
                    let mutable = named(p).iter().any(|c| c.kind() == "mutable_specifier");
                    if mutable && pat.kind() == "identifier" {
                        let name = self.ident(pat);
                        self.binding(pat, &name, known, None, binds);
                    } else {
                        self.pattern(pat, false, known, binds);
                    }
                }
            }
            "self_parameter" | "attribute_item" | "line_comment" | "block_comment" => {
                for c in named(p) {
                    if !matches!(c.kind(), "self" | "lifetime" | "mutable_specifier") {
                        self.node(c);
                    }
                }
            }
            "variadic_parameter" => {}
            _ if closure => self.pattern(p, false, None, binds),
            _ => self.node(p),
        }
    }

    /// Bindings of a let-condition or let-chain go into the current scope.
    fn condition(&mut self, c: Node) {
        match c.kind() {
            "let_condition" => {
                if let Some(v) = c.child_by_field_name("value") {
                    self.node(v);
                }
                let mut binds = vec![];
                if let Some(p) = c.child_by_field_name("pattern") {
                    self.pattern(p, true, None, &mut binds);
                }
                for b in binds {
                    self.bind(b);
                }
            }
            "let_chain" => {
                for x in named(c) {
                    self.condition(x);
                }
            }
            _ => self.node(c),
        }
    }

    /// An `if` or `while`; an `else if` chain is walked as a loop, not by recursion.
    fn conditional(&mut self, n: Node) {
        let mut n = n;
        loop {
            let Some(cond) = n.child_by_field_name("condition") else {
                return self.children(n);
            };
            self.push_scope(Barrier::None);
            self.condition(cond);
            for f in ["consequence", "body"] {
                if let Some(c) = n.child_by_field_name(f) {
                    self.node(c);
                }
            }
            self.pop_scope();
            let Some(alt) = n.child_by_field_name("alternative") else {
                return;
            };
            match named(alt)
                .into_iter()
                .find(|c| !matches!(c.kind(), "line_comment" | "block_comment"))
            {
                Some(next) if next.kind() == "if_expression" => n = next,
                _ => return self.node(alt),
            }
        }
    }

    fn for_loop(&mut self, n: Node) {
        if let Some(v) = n.child_by_field_name("value") {
            self.node(v);
        }
        self.push_scope(Barrier::None);
        let mut binds = vec![];
        if let Some(p) = n.child_by_field_name("pattern") {
            self.pattern(p, false, None, &mut binds);
        }
        for b in binds {
            self.bind(b);
        }
        if let Some(b) = n.child_by_field_name("body") {
            self.node(b);
        }
        self.pop_scope();
    }

    fn match_expr(&mut self, n: Node) {
        if let Some(v) = n.child_by_field_name("value") {
            self.node(v);
        }
        let Some(body) = n.child_by_field_name("body") else {
            return;
        };
        for arm in named(body).into_iter().filter(|a| a.kind() == "match_arm") {
            let mut a = Attrs::default();
            for at in named(arm)
                .into_iter()
                .filter(|c| c.kind() == "attribute_item")
            {
                if let Some(at) = at.named_child(0) {
                    self.attribute(at, &mut a);
                }
            }
            let cfg_len = self.cfg.len();
            self.cfg.extend(a.cfg);
            self.push_scope(Barrier::None);
            if let Some(mp) = arm.child_by_field_name("pattern") {
                let guard = mp.child_by_field_name("condition");
                let mut binds = vec![];
                for p in named(mp)
                    .into_iter()
                    .filter(|p| guard.is_none_or(|g| g.id() != p.id()))
                {
                    self.pattern(p, true, None, &mut binds);
                }
                for b in binds {
                    self.bind(b);
                }
                if let Some(g) = guard {
                    self.condition(g);
                }
            }
            if let Some(v) = arm.child_by_field_name("value") {
                self.node(v);
            }
            self.pop_scope();
            self.cfg.truncate(cfg_len);
        }
    }

    /// Bindings of a pattern go to `out`; paths in it become sites.
    fn pattern(&mut self, n: Node, refutable: bool, ty: Option<Vec<String>>, out: &mut Vec<Bind>) {
        if !self.descend(n) {
            return;
        }
        self.pattern_at(n, refutable, ty, out);
        self.depth -= 1;
    }

    fn pattern_at(
        &mut self,
        n: Node,
        refutable: bool,
        ty: Option<Vec<String>>,
        out: &mut Vec<Bind>,
    ) {
        match n.kind() {
            "identifier" => {
                let name = self.ident(n);
                self.ident_pattern(n, &name, ty, false, out);
            }
            // `mut x`, `ref x`: always a binding
            "mut_pattern" | "ref_pattern" => {
                for c in named(n) {
                    if c.kind() == "identifier" {
                        let name = self.ident(c);
                        self.binding(c, &name, ty.clone(), None, out);
                    } else if c.kind() != "mutable_specifier" {
                        self.pattern(c, refutable, ty.clone(), out);
                    }
                }
            }
            "captured_pattern" => {
                let kids = named(n);
                for (i, c) in kids.into_iter().enumerate() {
                    if i == 0 && c.kind() == "identifier" {
                        let name = self.ident(c);
                        self.binding(c, &name, None, None, out);
                    } else {
                        self.pattern(c, refutable, None, out);
                    }
                }
            }
            "or_pattern" => {
                let no_bind = self.no_bind;
                for (i, c) in named(n).into_iter().enumerate() {
                    self.no_bind = no_bind || i > 0;
                    self.pattern(c, refutable, None, out);
                }
                self.no_bind = no_bind;
            }
            "tuple_struct_pattern" => {
                let t = n.child_by_field_name("type");
                if let Some(t) = t {
                    self.path(t, Ns::Value);
                }
                for c in named(n)
                    .into_iter()
                    .filter(|c| t.is_none_or(|t| t.id() != c.id()))
                {
                    self.pattern(c, refutable, None, out);
                }
            }
            "struct_pattern" => {
                let t = n.child_by_field_name("type");
                let mut recv = None;
                if let Some(t) = t {
                    let mut extra = vec![];
                    let segs = self.segments(t, &mut extra);
                    self.emit_path(&segs, Ns::Type, None, 0);
                    for e in extra {
                        self.node(e);
                    }
                    recv = self.free_path(&segs);
                }
                for fp in named(n).into_iter().filter(|c| c.kind() == "field_pattern") {
                    let Some(name) = fp.child_by_field_name("name") else {
                        continue;
                    };
                    let id = self.ident(name);
                    let q = self.recv_qual(recv.clone().map(|r| (r, vec![])));
                    self.site(name, role::FIELD, &id, q);
                    match fp.child_by_field_name("pattern") {
                        Some(p) => self.pattern(p, refutable, None, out),
                        // `S { x }` is `S { x: x }`
                        None => self.ident_pattern(name, &id, None, true, out),
                    }
                }
            }
            "scoped_identifier" => self.path(n, Ns::Value),
            "macro_invocation" => self.macro_call(n),
            "range_pattern" => self.children(n),
            "line_comment" | "block_comment" | "attribute_item" | "mutable_specifier" => {}
            _ => {
                for c in named(n) {
                    self.pattern(c, refutable, None, out);
                }
            }
        }
    }

    /// A single-identifier pattern. rustc reads it as a path when the name, looked up where the pattern is, is a
    /// constant, static, unit struct or unit variant, else as a binding. A local or function found first in the blocks
    /// around decides for a binding, and a block constant or struct for a path; else resolution decides from the
    /// module (`Pat`). A capitalised name (`None`, `MAX`) is then recorded as a path site and no local symbol;
    /// any other as a local symbol; either way its uses are proven only by resolution's reading. `shorthand`: the
    /// field name of `S { x }`, which is not a path site.
    fn ident_pattern(
        &mut self,
        n: Node,
        name: &str,
        ty: Option<Vec<String>>,
        shorthand: bool,
        out: &mut Vec<Bind>,
    ) {
        let (b, globs) = self.lookup(name, Ns::Value);
        // a binding or item under an unknown cfg decides nothing: the pattern stays open
        let conditional = b.is_some_and(|b| b.cfg);
        let b = b.filter(|_| !conditional);
        let check = b.is_none() && globs.is_empty() && !conditional;
        let found = b.map(|b| b.kind);
        // an outer pattern binding of the name: this one reads the same way
        let outer = b.filter(|b| b.local()).map(|b| b.pat.clone());
        match (found, &outer) {
            (_, Some(None)) | (Some(kind::FN), _) => {
                return self.binding(n, name, ty, None, out);
            }
            (Some(kind::CONST | kind::STATIC | kind::STRUCT | kind::GENERIC), _) if !shorthand => {
                return self.path(n, Ns::Value);
            }
            _ => {}
        }
        let ghost = !shorthand && starts_upper(name);
        let pat = match outer.flatten() {
            Some(p) => Pat { ghost, ..p },
            None => Pat {
                check,
                ghost,
                macros: self.block_macros(name, Ns::Value, n.start_byte() as u32),
            },
        };
        if !pat.ghost {
            return self.binding(n, name, ty, Some(pat), out);
        }
        let mut q = self.path_qual(
            &[Seg {
                text: name.into(),
                node: Some(n),
            }],
            Ns::Value,
        );
        q.pat = Some(pat.check);
        q.block_macros.extend(pat.macros.iter().cloned());
        self.site(n, role::VALUE, name, q);
        if !self.no_bind {
            let mut g = Bind::new(name.into(), Ns::Value, n.start_byte() as u32, kind::LOCAL);
            g.pat = Some(pat);
            out.push(g);
        }
    }

    fn binding(
        &mut self,
        n: Node,
        name: &str,
        ty: Option<Vec<String>>,
        pat: Option<Pat>,
        out: &mut Vec<Bind>,
    ) {
        if self.no_bind {
            // a later alternative of an or-pattern names the first alternative's binding
            if let Some(b) = out.iter().rev().find(|b| b.name == name) {
                let mut q = Qual {
                    at: Some(b.at),
                    ..Qual::default()
                };
                if let Some(p) = &b.pat {
                    q.pat = Some(p.check);
                    q.block_macros = p.macros.clone();
                }
                self.site(n, role::VALUE, name, q);
            }
            return;
        }
        self.add_symbol(
            kind::LOCAL,
            name,
            span(n),
            n,
            ty.as_ref().map(|t| t.join("::")),
            None,
        );
        let mut b = Bind::new(name.into(), Ns::Value, n.start_byte() as u32, kind::LOCAL);
        b.ty = ty;
        b.cfg = !self.cfg.is_empty();
        b.pat = pat;
        out.push(b);
    }

    fn generics(&mut self, n: Node) {
        let Some(tp) = n.child_by_field_name("type_parameters") else {
            return;
        };
        let params = named(tp);
        for p in &params {
            // a const parameter is also written where types go (`Foo<N>`)
            let ns = match p.kind() {
                "type_parameter" => Ns::Type,
                "const_parameter" => Ns::Any,
                _ => continue,
            };
            let Some(name) = p.child_by_field_name("name") else {
                continue;
            };
            let id = self.ident(name);
            // a const parameter, or the bounds of a type parameter
            let sig = if ns == Ns::Any {
                Some("const".to_string())
            } else {
                let b = p
                    .child_by_field_name("bounds")
                    .map(|b| self.bound_paths(b))
                    .unwrap_or_default();
                (!b.is_empty()).then(|| b.join(" + "))
            };
            self.add_symbol(kind::GENERIC, &id, span(name), *p, sig, None);
            self.bind(Bind::new(id, ns, name.start_byte() as u32, kind::GENERIC));
        }
        for p in params {
            for f in ["bounds", "default_type", "type", "value"] {
                if let Some(c) = p.child_by_field_name(f) {
                    self.node(c);
                }
            }
        }
    }

    fn rest(&mut self, n: Node, fields: &[&str]) {
        for f in fields {
            if let Some(c) = n.child_by_field_name(f) {
                self.node(c);
            }
        }
        // where clauses are children, not fields
        for w in named(n).into_iter().filter(|c| c.kind() == "where_clause") {
            self.where_clause(w);
        }
    }

    /// Visits a where clause; bounds on a generic parameter join its signature (for @@T::item@@).
    fn where_clause(&mut self, w: Node) {
        for p in named(w) {
            let left = p.child_by_field_name("left");
            let bounds = p.child_by_field_name("bounds");
            if let (Some(l), Some(b)) = (left, bounds)
                && l.kind() == "type_identifier"
            {
                let at = self.lookup(&self.ident(l), Ns::Type).0.map(|b| b.at);
                let paths = self.bound_paths(b);
                if let Some(s) = self
                    .symbols
                    .iter_mut()
                    .find(|s| Some(s.name_span.start) == at && s.kind == kind::GENERIC)
                {
                    let mut all: Vec<String> = s.signature.iter().cloned().collect();
                    all.extend(paths);
                    s.signature = Some(all.join(" + "));
                }
            }
            self.children(p);
        }
    }

    /// The trait paths of a bound list.
    fn bound_paths(&self, b: Node) -> Vec<String> {
        named(b)
            .into_iter()
            .filter(|t| {
                matches!(
                    t.kind(),
                    "type_identifier" | "scoped_type_identifier" | "generic_type"
                )
            })
            .map(|t| self.lexical_path(&self.segments(t, &mut vec![])))
            .collect()
    }

    fn function(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let body = n.child_by_field_name("body");
        let end = body.map_or(n.end_byte(), |b| b.start_byte());
        let sig: String = self.src[n.start_byte()..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let vis = self.visibility(n);
        let idx = self.add_symbol(kind::FN, &id, span(name), n, Some(sig), vis);
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        let mut binds = vec![];
        if let Some(ps) = n.child_by_field_name("parameters") {
            for p in named(ps) {
                self.param(p, false, &mut binds);
            }
        }
        for b in binds {
            self.bind(b);
        }
        self.rest(n, &["return_type", "where_clause"]);
        if let Some(b) = body {
            self.block(b);
        }
        self.leave(parent);
    }

    fn fields(&mut self, body: Node) {
        let kids = named(body);
        for (i, &c) in kids.iter().enumerate() {
            let cfg_len = self.cfg.len();
            let a = self.item_attrs(&kids, i);
            self.cfg.extend(a.cfg);
            match c.kind() {
                "field_declaration" => {
                    let ty = c.child_by_field_name("type");
                    if let Some(name) = c.child_by_field_name("name") {
                        let id = self.ident(name);
                        let sig = ty.and_then(|t| self.type_path(t)).map(|t| t.join("::"));
                        let vis = self.visibility(c);
                        self.add_symbol(kind::FIELD, &id, span(name), c, sig, vis);
                    }
                    if let Some(t) = ty {
                        self.node(t);
                    }
                }
                _ => self.node(c),
            }
            self.cfg.truncate(cfg_len);
        }
    }

    fn structure(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let k = if n.kind() == "union_item" {
            kind::UNION
        } else {
            kind::STRUCT
        };
        let vis = self.visibility(n);
        let sig = format!("{}{}", struct_form(n), generic_count(n));
        let idx = self.add_symbol(k, &id, span(name), n, Some(sig), vis);
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        if let Some(b) = n.child_by_field_name("body") {
            self.fields(b);
        }
        self.rest(n, &["where_clause"]);
        self.leave(parent);
    }

    fn enumeration(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let vis = self.visibility(n);
        let sig = Some(generic_count(n)).filter(|c| !c.is_empty());
        let idx = self.add_symbol(kind::ENUM, &id, span(name), n, sig, vis.clone());
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        self.rest(n, &["where_clause"]);
        let variants = n.child_by_field_name("body").map(named).unwrap_or_default();
        for (i, &v) in variants.iter().enumerate() {
            if v.kind() != "enum_variant" {
                continue;
            }
            let Some(vn) = v.child_by_field_name("name") else {
                continue;
            };
            let cfg_len = self.cfg.len();
            let a = self.item_attrs(&variants, i);
            self.cfg.extend(a.cfg);
            let vid = self.ident(vn);
            // the signature is its form: a struct-like (`named`) variant is a type only
            let form = Some(struct_form(v).to_string());
            let vidx = self.add_symbol(kind::VARIANT, &vid, span(vn), v, form, vis.clone());
            let p = self.enter(vidx, &vid, Barrier::None);
            if let Some(b) = v.child_by_field_name("body") {
                self.fields(b);
            }
            self.rest(v, &["value"]);
            self.leave(p);
            self.cfg.truncate(cfg_len);
        }
        self.leave(parent);
    }

    fn trait_item(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let vis = self.visibility(n);
        let idx = self.add_symbol(kind::TRAIT, &id, span(name), n, None, vis);
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        self.rest(n, &["bounds", "where_clause"]);
        let ctx = (self.self_ty.take(), self.trait_.take());
        self.trait_ = (!self.in_body).then(|| vec![id.clone()]);
        if let Some(b) = n.child_by_field_name("body") {
            self.children(b);
        }
        (self.self_ty, self.trait_) = ctx;
        self.leave(parent);
    }

    fn impl_item(&mut self, n: Node) {
        let ty = n.child_by_field_name("type");
        let tr = n.child_by_field_name("trait");
        let raw = ty
            .map(|t| self.segments(strip_refs(t), &mut vec![]))
            .unwrap_or_default();
        let last = raw.last().filter(|s| s.node.is_some());
        let id = last.map_or_else(|| "_".to_string(), |s| s.text.clone());
        let name_span = last.and_then(|s| s.node).or(ty).map_or(span(n), span);
        let idx = self.add_symbol(kind::IMPL, &id, name_span, n, None, None);
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        // after the impl's generics are bound, so that a blanket impl's self type is not taken for a named type
        let self_path = ty.and_then(|t| self.type_path(t));
        let trait_path = tr.map(|t| {
            self.segments(t, &mut vec![])
                .iter()
                .map(|s| s.text.clone())
                .collect::<Vec<_>>()
        });
        // an impl inside a body may be for a block-level type, which module lookups do not see
        // an impl for `&T` is not one of `T`'s: its methods take `self` one reference deeper
        let by_ref = ty.is_some_and(|t| t.kind() == "reference_type");
        let self_text = match self_path.as_ref().filter(|_| !self.in_body) {
            _ if by_ref => "&".into(),
            Some(p) => p.join("::"),
            None => "_".into(),
        };
        let sig = match &trait_path {
            Some(t) => format!("{} for {self_text}", t.join("::")),
            None if self_text != "_" && self_text != "&" => {
                format!("{self_text}{}", self.instantiation(n))
            }
            None => self_text,
        };
        self.symbols[idx].signature = Some(sig);
        self.implements = tr.map(|t| last_name(t).id());
        self.rest(n, &["trait", "type", "where_clause"]);
        let ctx = (self.self_ty.take(), self.trait_.take());
        if !self.in_body {
            self.self_ty = self_path;
            self.trait_ = trait_path.filter(|t| !t.iter().any(|s| s == "?"));
        }
        if let Some(b) = n.child_by_field_name("body") {
            self.children(b);
        }
        (self.self_ty, self.trait_) = ctx;
        self.leave(parent);
    }

    /// Which instantiations of its self type an inherent impl covers, as `<k>` when its `k` type arguments are the
    /// impl's own distinct parameters (all of them, if `k` is the type's parameter count), or `<..>` when they are
    /// not (`impl Foo<i32>`): its items then do not prove `Foo::item`.
    fn instantiation(&self, n: Node) -> String {
        let own: Vec<&str> = n
            .child_by_field_name("type_parameters")
            .map(named)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| matches!(p.kind(), "type_parameter" | "const_parameter"))
            .filter_map(|p| p.child_by_field_name("name"))
            .map(|p| self.text(p))
            .collect();
        // bounds (other than `?Sized` and lifetimes) or a where clause: some instantiations only
        let bounded = n
            .child_by_field_name("type_parameters")
            .map(named)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| p.child_by_field_name("bounds"))
            .any(|b| {
                named(b).into_iter().any(|x| {
                    !matches!(
                        x.kind(),
                        "removed_trait_bound" | "lifetime" | "line_comment" | "block_comment"
                    )
                })
            });
        if bounded || named(n).iter().any(|c| c.kind() == "where_clause") {
            return "<..>".into();
        }
        // `?`: every type parameter is relaxed by `?Sized`, so the impl also covers unsized arguments
        let unsized_ok = n
            .child_by_field_name("type_parameters")
            .map(named)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.kind() == "type_parameter")
            .all(|p| p.child_by_field_name("bounds").is_some_and(relaxes_sized));
        let q = if unsized_ok { "?" } else { "" };
        let Some(args) = n
            .child_by_field_name("type")
            .filter(|t| t.kind() == "generic_type")
            .and_then(|t| t.child_by_field_name("type_arguments"))
        else {
            return format!("<0{q}>");
        };
        let mut seen = vec![];
        for a in named(args) {
            match a.kind() {
                "lifetime" | "line_comment" | "block_comment" => {}
                "type_identifier"
                    if own.contains(&self.text(a)) && !seen.contains(&self.text(a)) =>
                {
                    seen.push(self.text(a));
                }
                _ => return "<..>".into(),
            }
        }
        format!("<{}{q}>", seen.len())
    }

    fn module(&mut self, n: Node, path_attr: Option<String>) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let vis = self.visibility(n);
        let Some(body) = n.child_by_field_name("body") else {
            let files = self.module_files(&id, path_attr.as_deref());
            self.add_symbol(kind::MOD, &id, span(name), n, Some(files), vis);
            self.file_mods.push(
                self.modules
                    .iter()
                    .chain([&id])
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("::"),
            );
            return;
        };
        let idx = self.add_symbol(kind::MOD, &id, span(name), n, None, vis);
        let parent = self.enter(idx, &id, Barrier::Module);
        self.modules.push(id);
        let ctx = (self.self_ty.take(), self.trait_.take(), self.in_body);
        self.in_body = false;
        self.children(body);
        (self.self_ty, self.trait_, self.in_body) = ctx;
        self.modules.pop();
        self.leave(parent);
    }

    /// The files a `mod x;` declaration may load, separated by `|`: `x.rs` and `x/mod.rs` in the directory of the
    /// declaring module, or the `#[path]` given.
    fn module_files(&self, name: &str, path_attr: Option<&str>) -> String {
        let (dir, file) = self.path.rsplit_once('/').unwrap_or(("", self.path));
        let mod_rs = file == "mod.rs" || is_crate_root(self.path);
        let mut base: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
        let stem = file.strip_suffix(".rs").unwrap_or(file);
        if !mod_rs {
            base.push(stem);
        }
        base.extend(self.modules.iter().map(String::as_str));
        if let Some(p) = path_attr {
            let mut at: Vec<&str> = if self.modules.is_empty() {
                dir.split('/').filter(|s| !s.is_empty()).collect()
            } else {
                base.clone()
            };
            for seg in p.split(['/', '\\']) {
                match seg {
                    "" | "." => {}
                    ".." => {
                        at.pop();
                    }
                    s => at.push(s),
                }
            }
            return at.join("/");
        }
        let base = base.join("/");
        let sep = if base.is_empty() { "" } else { "/" };
        format!("{base}{sep}{name}.rs|{base}{sep}{name}/mod.rs")
    }

    fn type_item(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let sig = n
            .child_by_field_name("type")
            .and_then(|t| self.type_path(t))
            .map(|t| t.join("::"));
        let vis = self.visibility(n);
        let idx = self.add_symbol(kind::TYPE, &id, span(name), n, sig, vis);
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        self.rest(n, &["bounds", "type", "where_clause"]);
        self.leave(parent);
    }

    fn constant(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let k = if n.kind() == "static_item" {
            kind::STATIC
        } else {
            kind::CONST
        };
        let sig = n
            .child_by_field_name("type")
            .and_then(|t| self.type_path(t))
            .map(|t| t.join("::"));
        let vis = self.visibility(n);
        let idx = self.add_symbol(k, &id, span(name), n, sig, vis);
        let parent = self.enter(idx, &id, Barrier::Item);
        let in_body = std::mem::replace(&mut self.in_body, true);
        self.rest(n, &["type", "value"]);
        self.in_body = in_body;
        self.leave(parent);
    }

    fn extern_crate(&mut self, n: Node) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        // the crate name declares a binding, like the name in `mod x;`: not a site
        let id = self.ident(name);
        let alias = n.child_by_field_name("alias");
        let bound = alias.unwrap_or(name);
        let bid = self.ident(bound);
        let vis = self.visibility(n);
        if bid != "_" && id != "self" {
            self.add_symbol(
                kind::USE,
                &bid,
                span(bound),
                n,
                Some(format!("::{id}")),
                vis,
            );
        }
    }

    /// A use tree under the segments in `prefix`: a site per path segment, a use binding per name it binds and a glob
    /// symbol per `*`.
    fn use_tree<'t>(&mut self, t: Node<'t>, prefix: &[Seg<'t>], vis: &Option<String>) {
        if !self.descend(t) {
            return;
        }
        self.use_tree_at(t, prefix, vis);
        self.depth -= 1;
    }

    fn use_tree_at<'t>(&mut self, t: Node<'t>, prefix: &[Seg<'t>], vis: &Option<String>) {
        let full = |ex: &Self, p: Node<'t>| {
            let mut s = prefix.to_vec();
            s.extend(ex.segments(p, &mut vec![]));
            s
        };
        match t.kind() {
            "use_as_clause" => {
                let Some(p) = t.child_by_field_name("path") else {
                    return;
                };
                let segs = full(self, p);
                self.use_sites(&segs, prefix.len(), true);
                if let Some(alias) = t.child_by_field_name("alias") {
                    let a = self.ident(alias);
                    if a != "_" {
                        self.use_binding(&a, span(alias), t, &segs, vis);
                    }
                }
            }
            "use_wildcard" => {
                let p = named(t).into_iter().next();
                let segs = p.map_or_else(|| prefix.to_vec(), |p| full(self, p));
                let star = Span {
                    start: t.end_byte() as u32 - 1,
                    end: t.end_byte() as u32,
                };
                if self.prebind {
                    if let Some(s) = self.scopes.last_mut() {
                        s.globs.push(star.start);
                    }
                    return;
                }
                self.use_sites(&segs, prefix.len(), false);
                let path = self.lexical_path(&segs);
                self.add_symbol(kind::USE_GLOB, "*", star, t, Some(path), vis.clone());
            }
            "scoped_use_list" => {
                let segs = t
                    .child_by_field_name("path")
                    .map_or_else(|| prefix.to_vec(), |p| full(self, p));
                self.use_sites(&segs, prefix.len(), false);
                if let Some(list) = t.child_by_field_name("list") {
                    self.use_tree(list, &segs, vis);
                }
            }
            "use_list" => {
                for c in named(t) {
                    self.use_tree(c, prefix, vis);
                }
            }
            "identifier" | "scoped_identifier" | "self" | "crate" | "super" => {
                let segs = full(self, t);
                self.use_sites(&segs, prefix.len(), true);
                let Some(last) = segs.last().cloned() else {
                    return;
                };
                if last.text == "self" {
                    // use a::b::{self}: binds b in the type namespace only; the signature keeps `self` to say so
                    let Some(m) = segs.len().checked_sub(2).map(|i| segs[i].clone()) else {
                        return;
                    };
                    let at = m.node.map_or(span(t), span);
                    self.use_binding(&m.text, at, t, &segs, vis);
                } else {
                    let at = last.node.map_or(span(t), span);
                    self.use_binding(&last.text, at, t, &segs, vis);
                }
            }
            _ => {}
        }
    }

    /// The block binding (and the block globs searched before it) that the first segment of an item path written in
    /// a block names: block items shadow the module's.
    fn lexical(&self, segs: &[Seg]) -> Option<(Option<u32>, Vec<u32>)> {
        let first = segs.first().filter(|f| f.node.is_some() && self.in_body)?;
        let ns = if segs.len() > 1 { Ns::Type } else { Ns::Any };
        let (b, globs) = self.find(&first.text, ns, true);
        (b.is_some() || !globs.is_empty()).then(|| (b.map(|b| b.at), globs))
    }

    /// A path as a signature: segments joined by `::`, after a first segment `@<name start>+<glob>...` when it starts
    /// from a block (`lexical`).
    fn lexical_path(&self, segs: &[Seg]) -> String {
        let mut out: Vec<String> = segs.iter().map(|s| s.text.clone()).collect();
        if let Some((at, globs)) = self.lexical(segs) {
            let mut lex = format!("@{}", at.map_or(String::new(), |a| a.to_string()));
            for g in globs {
                lex.push_str(&format!("+{g}"));
            }
            out.insert(0, lex);
        }
        out.join("::")
    }

    fn use_sites(&mut self, segs: &[Seg], from: usize, terminal: bool) {
        if self.prebind || segs.len() > crate::settings::get().graph.rust.extract_max_links as usize
        {
            return;
        }
        let lex = self.lexical(segs);
        for (i, s) in segs.iter().enumerate().skip(from) {
            let Some(node) = s.node else { continue };
            if s.text == "Self" {
                continue;
            }
            let last = terminal && i + 1 == segs.len();
            let (at, globs) = lex.clone().unwrap_or_default();
            let q = Qual {
                path: segs[..i].iter().map(|s| s.text.clone()).collect(),
                at,
                globs,
                ..Qual::default()
            };
            self.site(node, if last { role::ANY } else { role::TYPE }, &s.text, q);
        }
    }

    fn use_binding(
        &mut self,
        name: &str,
        at: Span,
        item: Node,
        segs: &[Seg],
        vis: &Option<String>,
    ) {
        let ns = if segs.last().is_some_and(|s| s.text == "self") {
            Ns::Type
        } else {
            Ns::Any
        };
        // a block's use bindings are bound before its use paths are read (`prebind`)
        if self.prebind {
            let mut b = Bind::new(name.into(), ns, at.start, kind::USE);
            b.cfg = !self.cfg.is_empty();
            self.bind(b);
            return;
        }
        let path = self.lexical_path(segs);
        self.add_symbol(kind::USE, name, at, item, Some(path), vis.clone());
    }
}

/// How a struct or variant is written: `named` (braced fields), `tuple` or `unit`. Only the last two define a value
/// (a constructor) besides the type.
fn struct_form(n: Node) -> &'static str {
    match n.child_by_field_name("body").map(|b| b.kind()) {
        Some("field_declaration_list") => "named",
        Some(_) => "tuple",
        None => "unit",
    }
}

/// `<n>` for a type that declares n type or const parameters (none for zero): which instantiations an inherent impl
/// covers depends on it, so it is part of the type's signature.
fn generic_count(n: Node) -> String {
    let params = n.child_by_field_name("type_parameters");
    let count = params
        .map(named)
        .unwrap_or_default()
        .iter()
        .filter(|p| matches!(p.kind(), "type_parameter" | "const_parameter"))
        .count();
    // `?`: a parameter may be unsized, which an impl that does not relax it too leaves out
    let unsized_ok = params.is_some_and(relaxes_sized)
        || named(n)
            .into_iter()
            .any(|c| c.kind() == "where_clause" && relaxes_sized(c));
    match (count, unsized_ok) {
        (0, _) => String::new(),
        (c, false) => format!("<{c}>"),
        (c, true) => format!("<{c}?>"),
    }
}

/// Whether a node has a `?Sized` bound in it.
fn relaxes_sized(n: Node) -> bool {
    let mut c = n.walk();
    loop {
        if c.node().kind() == "removed_trait_bound" {
            return true;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() || c.node() == n {
                return false;
            }
        }
    }
}

/// Whether sorted macro or depth-bound ids may bind `name`.
fn names(ids: &[String], name: &str) -> bool {
    [name, ANY]
        .iter()
        .any(|n| ids.binary_search_by(|i| i.as_str().cmp(n)).is_ok())
}

fn strip_refs_only(mut t: Node) -> Node {
    while t.kind() == "reference_type"
        && let Some(inner) = t.child_by_field_name("type")
    {
        t = inner;
    }
    t
}

fn strip_refs(mut t: Node) -> Node {
    while t.kind() == "reference_type"
        && let Some(inner) = t.child_by_field_name("type")
    {
        t = inner;
    }
    match t.kind() {
        "generic_type" => t.child_by_field_name("type").unwrap_or(t),
        _ => t,
    }
}

/// The tokens of a token tree, nested trees flattened (without recursion: trees may nest deeply).
fn flatten<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    let mut c = n.walk();
    if !c.goto_first_child() {
        return;
    }
    loop {
        let ch = c.node();
        if ch.kind() == "token_tree" {
            if c.goto_first_child() {
                continue;
            }
        } else if ch.child_count() == 0
            || matches!(ch.kind(), "identifier" | "self" | "super" | "crate")
        {
            out.push(ch);
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() || c.node().id() == n.id() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For predicates of names, parentheses and commas only.
    fn eval(text: &str) -> Option<bool> {
        let spaced = text
            .replace('(', " ( ")
            .replace(')', " ) ")
            .replace(',', " , ");
        eval_cfg(&spaced.split_whitespace().collect::<Vec<_>>(), 0).0
    }

    /// Cut, truncated and unbalanced predicates end, and many cut operands side by side are read once each.
    #[test]
    fn a_cut_predicate_is_consumed_alone() {
        let deep = format!("{}test{}", "all(".repeat(130), ")".repeat(130));
        assert_eq!(eval(&format!("any({deep}, test)")), Some(true));
        assert_eq!(eval(&format!("all({deep}, not(test))")), Some(false));
        assert_eq!(eval(&format!("all({deep}, test)")), None);
        // truncated where the bound has been passed: the 130th list, its operand, the last delimiter
        for cut in [4 * 130, 4 * 130 + 4, deep.len() - 1] {
            assert_eq!(eval(&deep[..cut]), None, "{cut}");
        }
        eval(&"all(".repeat(100_000));
        eval(&")".repeat(100_000));
        for n in [1_000, 10_000] {
            let wide = format!("all({}not(test))", format!("{deep}, ").repeat(n));
            let nested = format!(
                "any({}test{}, test)",
                "all(".repeat(100 * n),
                ")".repeat(100 * n)
            );
            let at = std::time::Instant::now();
            assert_eq!(eval(&wide), Some(false));
            let side = at.elapsed();
            assert_eq!(eval(&nested), Some(true));
            println!(
                "{n} deep operands: {side:?}; {} levels: {:?}",
                100 * n,
                at.elapsed() - side
            );
        }
    }
}
