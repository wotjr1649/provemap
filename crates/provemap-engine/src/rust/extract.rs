//! Rust extraction: one tree-sitter parse and one walk that records definitions as symbols and every reference
//! identifier at a covered node type as a site. Lexical scopes (locals, generic parameters, items and use bindings of
//! blocks) are resolved here and travel in the qualifier as the bound symbol's name start.

use super::{Qual, is_crate_root, kind, module_prefix};
use crate::model::{EdgeKind, Site, Span, Symbol};
use tree_sitter::{Node, Parser};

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
    /// A local variable: invisible inside nested items.
    local: bool,
    /// A local's declared (or struct-literal) type path, for fields and methods on it.
    ty: Option<Vec<String>>,
}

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
    /// Names of macros invoked in statement position in this block: they may expand to items of the block.
    macros: Vec<String>,
}

#[derive(Clone)]
struct Seg<'t> {
    text: String,
    node: Option<Node<'t>>,
}

pub(super) fn extract(path: &str, text: &str) -> (Vec<Symbol>, Vec<Site>) {
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .is_err()
    {
        return (vec![], vec![]);
    }
    let Some(tree) = parser.parse(text, None) else {
        return (vec![], vec![]);
    };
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
    };
    let root = tree.root_node();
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
    ex.cfg = a.cfg;
    ex.mac = a.proc_macro;
    ex.children(root);
    (ex.symbols, ex.sites)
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

fn holds<'t>(p: Option<Node<'t>>, kind: &str, field: &str, child: Node) -> Option<Node<'t>> {
    p.filter(|p| {
        p.kind() == kind
            && p.child_by_field_name(field)
                .is_some_and(|c| c.id() == child.id())
    })
}

/// The edge kind of a site node, as eval/kinds.toml classifies it.
fn edge_kind(n: Node) -> EdgeKind {
    let mut a = n.parent();
    while let Some(p) = a {
        if matches!(p.kind(), "use_declaration" | "extern_crate_declaration") {
            return EdgeKind::Imports;
        }
        a = p.parent();
    }
    let (mut c, mut p) = (n, n.parent());
    match n.kind() {
        "type_identifier" => {
            if let Some(s) = holds(p, "scoped_type_identifier", "name", c) {
                (c, p) = (s, s.parent());
            }
            if let Some(g) = holds(p, "generic_type", "type", c) {
                (c, p) = (g, g.parent());
            }
            if holds(p, "impl_item", "trait", c).is_some() {
                EdgeKind::Implements
            } else {
                EdgeKind::TypeRef
            }
        }
        "identifier" | "field_identifier" => {
            let field = n.kind() == "field_identifier";
            if field {
                let Some(f) = holds(p, "field_expression", "field", c) else {
                    return EdgeKind::References;
                };
                (c, p) = (f, f.parent());
            } else if let Some(s) = holds(p, "scoped_identifier", "name", c) {
                (c, p) = (s, s.parent());
            }
            if let Some(g) = holds(p, "generic_function", "function", c) {
                (c, p) = (g, g.parent());
            }
            if holds(p, "call_expression", "function", c).is_some() {
                EdgeKind::Calls
            } else {
                EdgeKind::References
            }
        }
        _ => EdgeKind::References,
    }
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
    /// The first proc-macro attribute's path: it may expand to any items.
    proc_attr: Option<Node<'t>>,
    /// The paths a `derive` names (text, last segment): each implements a trait for the item.
    derives: Vec<(String, Node<'t>)>,
    path: Option<String>,
}

/// Built-in and tool attributes; any other attribute is a proc-macro attribute.
const BUILTIN_ATTRS: &[&str] = &[
    "allow",
    "automatically_derived",
    "bench",
    "cfg",
    "cfg_attr",
    "cold",
    "collapse_debuginfo",
    "crate_name",
    "crate_type",
    "debugger_visualizer",
    "deny",
    "deprecated",
    "derive",
    "doc",
    "expect",
    "export_name",
    "feature",
    "forbid",
    "global_allocator",
    "ignore",
    "inline",
    "instruction_set",
    "link",
    "link_name",
    "link_ordinal",
    "link_section",
    "macro_export",
    "macro_use",
    "must_use",
    "naked",
    "no_builtins",
    "no_implicit_prelude",
    "no_main",
    "no_mangle",
    "no_std",
    "non_exhaustive",
    "panic_handler",
    "path",
    "proc_macro",
    "proc_macro_attribute",
    "proc_macro_derive",
    "recursion_limit",
    "repr",
    "should_panic",
    "target_feature",
    "test",
    "track_caller",
    "type_length_limit",
    "unsafe",
    "used",
    "warn",
    "windows_subsystem",
];
const TOOL_ATTRS: &[&str] = &["rustfmt", "clippy", "diagnostic", "rustdoc"];

/// Evaluates a cfg predicate: `test` and `debug_assertions` hold (provemap indexes the test configuration, as
/// rust-analyzer does); anything else is unknown.
fn eval_cfg(tokens: &[&str]) -> (Option<bool>, usize) {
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
            let (v, used) = eval_cfg(&tokens[i..]);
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
        _ if tokens.get(1) == Some(&"=") => (None, 3),
        "test" | "debug_assertions" => (Some(true), 1),
        _ => (None, 1),
    }
}

fn cfg_tokens(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let len = if c == '"' {
            rest[1..].find('"').map_or(rest.len(), |e| e + 2)
        } else if c.is_alphanumeric() || c == '_' {
            rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let tok = &rest[..len];
        if !tok.trim().is_empty() {
            out.push(tok);
        }
        rest = &rest[len..];
    }
    out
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
}

impl<'a> Ex<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    fn ident(&self, n: Node) -> String {
        let t = self.text(n);
        t.strip_prefix("r#").unwrap_or(t).to_string()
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

    fn site(&mut self, n: Node, role: &str, name: &str, mut q: Qual) {
        q.scope = self.modules.clone();
        q.mac |= self.mac;
        q.cfg = !self.cfg.is_empty();
        self.sites.push(Site {
            span: span(n),
            kind: format!("{}.{role}", edge_kind(n).as_str()),
            name: name.into(),
            qualifier: q.encode(),
        });
    }

    /// The innermost binding of a name, and the block-level globs searched before it.
    fn lookup(&self, name: &str, ns: Ns) -> (Option<&Bind>, Vec<u32>) {
        let mut globs = vec![];
        let mut items_only = false;
        for s in self.scopes.iter().rev() {
            if let Some(b) = s
                .binds
                .iter()
                .rev()
                .find(|b| b.name == name && ns_match(b.ns, ns) && !(items_only && b.local))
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

    /// The statement macros of the blocks a lookup of the name passes before it finds a binding: each may define an
    /// item of that name.
    fn block_macros(&self, name: &str, ns: Ns) -> Vec<String> {
        let mut out = vec![];
        let mut items_only = false;
        for s in self.scopes.iter().rev() {
            if s.binds
                .iter()
                .any(|b| b.name == name && ns_match(b.ns, ns) && !(items_only && b.local))
            {
                break;
            }
            out.extend(s.macros.iter().cloned());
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

    fn children(&mut self, n: Node) {
        for c in named(n) {
            self.node(c);
        }
    }

    fn node(&mut self, n: Node) {
        if ITEM_KINDS.contains(&n.kind()) || (n.kind() == "macro_invocation" && self.item_level(n))
        {
            let mut a = Attrs::default();
            let holder = if n.kind() == "macro_invocation" {
                n.parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(n)
            } else {
                n
            };
            let mut prev = holder.prev_named_sibling();
            while let Some(p) = prev {
                match p.kind() {
                    "attribute_item" => {
                        if let Some(at) = p.named_child(0) {
                            self.attribute(at, &mut a);
                        }
                    }
                    "line_comment" | "block_comment" => {}
                    _ => break,
                }
                prev = p.prev_named_sibling();
            }
            let (cfg_len, mac) = (self.cfg.len(), self.mac);
            self.cfg.extend(a.cfg);
            self.mac |= a.proc_macro;
            self.item(n, a.path);
            // a proc-macro attribute may expand to any items of the module
            if let Some(p) = a.proc_attr {
                let name = self.text(p).rsplit("::").next().unwrap_or("").to_string();
                self.add_symbol(kind::MACRO_ITEMS, &name, span(p), p, None, None);
            }
            self.derives(n, &a.derives);
            self.cfg.truncate(cfg_len);
            self.mac = mac;
            return;
        }
        match n.kind() {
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
            "for_expression" => self.for_loop(n),
            "match_expression" => self.match_expr(n),
            "identifier" | "scoped_identifier" => self.path(n, Ns::Value),
            // a bare type argument may name a constant (`Modulo<PRIME>`)
            "type_identifier" if n.parent().is_some_and(|p| p.kind() == "type_arguments") => {
                self.path(n, Ns::Any)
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

    /// A `derive` implements its trait for the type: an impl symbol per derive (`Trait for Type`), so that resolution
    /// sees the trait's methods may apply.
    fn derives(&mut self, n: Node, derives: &[(String, Node)]) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let ty = if self.in_body {
            "_".to_string()
        } else {
            id.clone()
        };
        for (path, last) in derives {
            let sig = format!("{path} for {ty}");
            self.add_symbol(kind::IMPL, &id, span(*last), *last, Some(sig), None);
        }
    }

    /// A macro invocation in item position (at the top of a file or module, possibly as an expression statement).
    fn item_level(&self, n: Node) -> bool {
        let p = n
            .parent()
            .filter(|p| p.kind() != "expression_statement")
            .or_else(|| n.parent()?.parent());
        p.is_some_and(|p| matches!(p.kind(), "source_file" | "declaration_list"))
    }

    fn attribute<'t>(&self, at: Node<'t>, a: &mut Attrs<'t>) {
        let Some(path) = at.named_child(0) else {
            return;
        };
        let name = self.text(path);
        let args = at.child_by_field_name("arguments");
        match name {
            "cfg" => {
                let text = args.map_or("", |t| self.text(t));
                let tokens = cfg_tokens(text);
                // the arguments are a parenthesized predicate
                let inner = tokens.get(1..tokens.len().saturating_sub(1)).unwrap_or(&[]);
                if eval_cfg(inner).0 != Some(true) {
                    a.cfg.push(format!("cfg{}", tokens.concat()));
                }
            }
            "derive" => {
                let mut toks = vec![];
                if let Some(t) = args {
                    flatten(t, &mut toks);
                }
                let mut path: Vec<Node> = vec![];
                for t in toks.into_iter().chain([at]) {
                    match t.kind() {
                        "identifier" => path.push(t),
                        "::" => {}
                        _ => {
                            if let Some(&last) = path.last() {
                                let text: Vec<&str> = path.iter().map(|p| self.text(*p)).collect();
                                a.derives.push((text.join("::"), last));
                            }
                            path.clear();
                        }
                    }
                }
            }
            "path" => {
                a.path = at
                    .child_by_field_name("value")
                    .map(|v| self.text(v).trim_matches('"').to_string());
            }
            _ => {
                let first = name.split("::").next().unwrap_or(name);
                let builtin = if name.contains("::") {
                    TOOL_ATTRS.contains(&first)
                } else {
                    BUILTIN_ATTRS.contains(&name)
                };
                a.proc_macro |= !builtin;
                if !builtin {
                    a.proc_attr = a.proc_attr.or(Some(path));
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
                    self.add_symbol(kind::MACRO, &id, span(name), n, None, None);
                }
            }
            "use_declaration" => {
                let vis = self.visibility(n);
                if let Some(arg) = n.child_by_field_name("argument") {
                    self.use_tree(arg, &[], &vis);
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

    /// Path segments of a path node; generic arguments and qualified types met on the way go to `extra`.
    fn segments<'t>(&self, n: Node<'t>, extra: &mut Vec<Node<'t>>) -> Vec<Seg<'t>> {
        let seg = |text: String, node| vec![Seg { text, node }];
        match n.kind() {
            "identifier" | "type_identifier" => seg(self.ident(n), Some(n)),
            "self" | "super" | "crate" => seg(n.kind().into(), None),
            "metavariable" => seg(self.text(n).into(), None),
            "scoped_identifier" | "scoped_type_identifier" => {
                let mut out = match n.child_by_field_name("path") {
                    None => seg(String::new(), None),
                    Some(p) => self.segments(p, extra),
                };
                if let Some(name) = n.child_by_field_name("name") {
                    out.extend(self.segments(name, extra));
                }
                out
            }
            "generic_type" | "generic_type_with_turbofish" => {
                if let Some(a) = n.child_by_field_name("type_arguments") {
                    extra.push(a);
                }
                match n.child_by_field_name("type") {
                    Some(t) => self.segments(t, extra),
                    None => seg("?".into(), None),
                }
            }
            "bracketed_type" => match n.named_child(0) {
                Some(q) if q.kind() == "qualified_type" => {
                    extra.extend(q.child_by_field_name("type"));
                    match q.child_by_field_name("alias") {
                        Some(a) => self.segments(a, extra),
                        None => seg("?".into(), None),
                    }
                }
                inner => {
                    extra.extend(inner);
                    seg("?".into(), None)
                }
            },
            _ => {
                extra.push(n);
                seg("?".into(), None)
            }
        }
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
            q.block_macros = self.block_macros(&first.text, first_ns);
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
        match t.kind() {
            "reference_type" => self.type_path(t.child_by_field_name("type")?),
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
                p.extend(self.type_path(*arg)?);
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
        } else if first.node.is_some() && self.lookup(&first.text, Ns::Type).0.is_some() {
            return None;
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
        match v.kind() {
            "self" => (self.self_ty.is_some() || self.trait_.is_some())
                .then(|| (vec!["Self".into()], vec![])),
            "identifier" => {
                let (b, globs) = self.lookup(&self.ident(v), Ns::Value);
                if !globs.is_empty() {
                    return None;
                }
                b?.ty.clone().map(|t| (t, vec![]))
            }
            "field_expression" => {
                let f = v
                    .child_by_field_name("field")
                    .filter(|f| f.kind() == "field_identifier")?;
                let (r, mut via) = self.receiver(v.child_by_field_name("value")?)?;
                via.push(self.ident(f));
                Some((r, via))
            }
            "parenthesized_expression" | "reference_expression" => self.receiver(
                v.child_by_field_name("value")
                    .or_else(|| v.named_child(0))?,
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
                q.block_macros = self.block_macros(first, Ns::Type);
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
        let method = edge_kind(f) == EdgeKind::Calls;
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
            if name != "Self" {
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
            let name = m.and_then(|m| m.child_by_field_name("macro"));
            if let (Some(name), Some(s)) = (name, self.scopes.last_mut()) {
                let text = self.src[name.byte_range()]
                    .rsplit("::")
                    .next()
                    .unwrap_or("");
                s.macros.push(text.trim_start_matches("r#").to_string());
            }
        }
        // a block's items and use bindings are visible in all of it
        for k in &kids {
            if k.kind() == "use_declaration" {
                self.node(*k);
                continue;
            }
            if !ITEM_KINDS.contains(&k.kind()) {
                continue;
            }
            let Some(name) = k.child_by_field_name("name") else {
                continue;
            };
            let ns = match k.kind() {
                "function_item" | "const_item" | "static_item" => Ns::Value,
                "macro_definition" => Ns::Macro,
                "struct_item" if struct_form(*k) != "named" => Ns::Any,
                "struct_item" | "union_item" => Ns::Type,
                _ => Ns::Type,
            };
            self.bind(Bind {
                name: self.ident(name),
                ns,
                at: name.start_byte() as u32,
                local: false,
                ty: None,
            });
        }
        for k in kids {
            if k.kind() != "use_declaration" {
                self.node(k);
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
            self.pattern(p, alt.is_some(), known, &mut binds);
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
                self.param(p, &mut binds);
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

    fn param(&mut self, p: Node, binds: &mut Vec<Bind>) {
        match p.kind() {
            "parameter" => {
                let ty = p.child_by_field_name("type");
                if let Some(t) = ty {
                    self.node(t);
                }
                let known = ty.and_then(|t| self.type_path(t));
                if let Some(pat) = p.child_by_field_name("pattern") {
                    self.pattern(pat, false, known, binds);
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
            _ if p.parent().is_some_and(|x| x.kind() == "closure_parameters") => {
                self.pattern(p, false, None, binds)
            }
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

    fn conditional(&mut self, n: Node) {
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
        if let Some(a) = n.child_by_field_name("alternative") {
            self.node(a);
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
        }
    }

    /// Bindings of a pattern go to `out`; paths in it become sites. In a refutable pattern an identifier that starts
    /// with an uppercase letter is read as a constant or unit variant, not a binding.
    fn pattern(&mut self, n: Node, refutable: bool, ty: Option<Vec<String>>, out: &mut Vec<Bind>) {
        match n.kind() {
            "identifier" => {
                let name = self.ident(n);
                if refutable && starts_upper(&name) {
                    return self.path(n, Ns::Value);
                }
                self.binding(n, &name, ty, out);
            }
            "mut_pattern" | "ref_pattern" => {
                for c in named(n) {
                    if c.kind() != "mutable_specifier" {
                        self.pattern(c, refutable, ty.clone(), out);
                    }
                }
            }
            "captured_pattern" => {
                let kids = named(n);
                for (i, c) in kids.into_iter().enumerate() {
                    if i == 0 && c.kind() == "identifier" {
                        let name = self.ident(c);
                        self.binding(c, &name, None, out);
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
                        None => self.binding(name, &id, None, out),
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

    fn binding(&mut self, n: Node, name: &str, ty: Option<Vec<String>>, out: &mut Vec<Bind>) {
        if self.no_bind {
            // a later alternative of an or-pattern names the first alternative's binding
            if let Some(b) = out.iter().rev().find(|b| b.name == name) {
                let q = Qual {
                    at: Some(b.at),
                    ..Qual::default()
                };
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
        out.push(Bind {
            name: name.into(),
            ns: Ns::Value,
            at: n.start_byte() as u32,
            local: true,
            ty,
        });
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
            self.bind(Bind {
                name: id,
                ns,
                at: name.start_byte() as u32,
                local: false,
                ty: None,
            });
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
            .map(|t| {
                self.segments(t, &mut vec![])
                    .iter()
                    .map(|s| s.text.clone())
                    .collect::<Vec<_>>()
                    .join("::")
            })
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
                self.param(p, &mut binds);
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
        for c in named(body) {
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
        let idx = self.add_symbol(k, &id, span(name), n, Some(struct_form(n).into()), vis);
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
        let idx = self.add_symbol(kind::ENUM, &id, span(name), n, None, vis.clone());
        let parent = self.enter(idx, &id, Barrier::Item);
        self.generics(n);
        self.rest(n, &["where_clause"]);
        for v in n.child_by_field_name("body").map(named).unwrap_or_default() {
            if v.kind() != "enum_variant" {
                continue;
            }
            let Some(vn) = v.child_by_field_name("name") else {
                continue;
            };
            let vid = self.ident(vn);
            let vidx = self.add_symbol(kind::VARIANT, &vid, span(vn), v, None, vis.clone());
            let p = self.enter(vidx, &vid, Barrier::None);
            if let Some(b) = v.child_by_field_name("body") {
                self.fields(b);
            }
            self.rest(v, &["value"]);
            self.leave(p);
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
        // under a proc-macro attribute, the impl's items are not all written
        if self.mac {
            self.add_symbol(kind::MACRO_ITEMS, &id, name_span, n, None, None);
        }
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
            None => self_text,
        };
        self.symbols[idx].signature = Some(sig);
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

    fn module(&mut self, n: Node, path_attr: Option<String>) {
        let Some(name) = n.child_by_field_name("name") else {
            return;
        };
        let id = self.ident(name);
        let vis = self.visibility(n);
        let Some(body) = n.child_by_field_name("body") else {
            let files = self.module_files(&id, path_attr.as_deref());
            self.add_symbol(kind::MOD, &id, span(name), n, Some(files), vis);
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
                self.use_sites(&segs, prefix.len(), false);
                let star = Span {
                    start: t.end_byte() as u32 - 1,
                    end: t.end_byte() as u32,
                };
                let path = segs
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                self.add_symbol(kind::USE_GLOB, "*", star, t, Some(path), vis.clone());
                if self.in_body
                    && let Some(s) = self.scopes.last_mut()
                {
                    s.globs.push(star.start);
                }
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

    fn use_sites(&mut self, segs: &[Seg], from: usize, terminal: bool) {
        for (i, s) in segs.iter().enumerate().skip(from) {
            let Some(node) = s.node else { continue };
            if s.text == "Self" {
                continue;
            }
            let last = terminal && i + 1 == segs.len();
            let q = Qual {
                path: segs[..i].iter().map(|s| s.text.clone()).collect(),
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
        let path = segs
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        let ns = if segs.last().is_some_and(|s| s.text == "self") {
            Ns::Type
        } else {
            Ns::Any
        };
        self.add_symbol(kind::USE, name, at, item, Some(path), vis.clone());
        if self.in_body {
            self.bind(Bind {
                name: name.into(),
                ns,
                at: at.start,
                local: false,
                ty: None,
            });
        }
    }
}

/// How a struct is written: `named` (braced fields), `tuple` or `unit`. Only the last two define a value (a
/// constructor) besides the type.
fn struct_form(n: Node) -> &'static str {
    match n.child_by_field_name("body").map(|b| b.kind()) {
        Some("field_declaration_list") => "named",
        Some(_) => "tuple",
        None => "unit",
    }
}

fn strip_refs(t: Node) -> Node {
    match t.kind() {
        "reference_type" => t.child_by_field_name("type").map_or(t, strip_refs),
        "generic_type" => t.child_by_field_name("type").unwrap_or(t),
        _ => t,
    }
}

/// The tokens of a token tree, nested trees flattened.
fn flatten<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        if ch.kind() == "token_tree" {
            flatten(ch, out);
        } else if ch.child_count() == 0
            || matches!(ch.kind(), "identifier" | "self" | "super" | "crate")
        {
            out.push(ch);
        }
    }
}
