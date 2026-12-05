//! TypeScript extraction: one tree-sitter parse and two walks. The first records every declaration as a symbol and
//! binds its name in its lexical scope (with `var` and function hoisting, block scopes and the value, type and
//! namespace meanings); the second records every reference identifier at a covered node type as a site, whose
//! qualifier carries the name starts of the declarations its first name binds ([Qual]). Nothing inside a parse error
//! is recorded, and code nested deeper than [MAX_DEPTH] has no symbols or sites.

use super::{Qual, kind, role, vis};
use crate::model::{EdgeKind, Site, Span, Symbol};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Parser};

pub(super) const VALUE: u8 = 1;
pub(super) const TYPE: u8 = 2;
pub(super) const NS: u8 = 4;
const ALL: u8 = VALUE | TYPE | NS;

/// How deep the walks go; deeper code has no sites and no symbols, and marks its function scope as one where any
/// name may be declared (a `var` hoists out of it).
const MAX_DEPTH: u32 = 128;
/// The most names a member chain may have to be followed (`a.b.c`).
const MAX_CHAIN: usize = 16;
/// The most declarations of one name a lookup reports. A lookup that finds more keeps one more start, which tells
/// resolution the site is not proven.
pub(super) const MAX_DECLS: usize = 64;
/// The most guard names kept for one variable or parameter (`guard:<callee>`), and the most member marks kept for a
/// file; past them the holder is `narrowed` (any member of every holder of the file, for member marks).
const MAX_GUARDS: usize = 8;
const MAX_MARKS: usize = 1024;
/// How a body merges with the other declarations of its name in the same scope (`Scope::merge`).
const MERGE_OPAQUE: u8 = 0;
const MERGE_NS: u8 = 1;
const MERGE_ENUM: u8 = 2;

/// The meanings a declaration of a symbol kind gives its name.
pub(super) fn meanings(kind: &str) -> u8 {
    match kind {
        kind::CLASS => VALUE | TYPE,
        kind::ENUM => ALL,
        kind::NAMESPACE => VALUE | NS,
        kind::INTERFACE | kind::TYPE | kind::TYPE_PARAMETER => TYPE,
        // `E.A` is also the type of that member
        kind::ENUM_MEMBER => VALUE | TYPE,
        kind::IMPORT | kind::IMPORT_ALIAS => ALL,
        _ => VALUE,
    }
}

/// A group of namespace or enum bodies: (`MERGE_NS` or `MERGE_ENUM`, the scope of the declarations, their name).
type MergeKey = (u8, usize, String);

#[derive(Clone)]
struct Decl {
    ns: u8,
    at: u32,
    exported: bool,
}

#[derive(Default)]
struct Scope {
    parent: Option<usize>,
    /// Where `var` declarations go: functions, modules, namespaces and static blocks.
    hoist: bool,
    /// The top level of a script file, or `declare global`: its declarations are global.
    global: bool,
    /// Code past the depth bound below may declare any name here.
    deep: bool,
    decls: HashMap<String, Vec<Decl>>,
    /// A namespace or enum body: (`MERGE_NS` or `MERGE_ENUM`, the scope of the declaration, its name). The exports
    /// of the other namespace bodies, or the members of the other enum bodies, of that name in that scope are in scope
    /// here. `MERGE_OPAQUE` marks a body whose merged declarations are not followed (`namespace A.B`, `declare
    /// module "m"`): a lookup that leaves it is not proven, as is one that leaves a body declared in the global scope,
    /// which other files may merge with.
    merge: Option<(u8, usize, String)>,
    /// Declarations here are exported without `export`: an ambient namespace or module body, or the top level of a
    /// declaration file that is a module, without `export { … }`, `export =` or `export default`.
    implicit: bool,
}

/// What `this` means at a site.
#[derive(Clone, Copy)]
enum This {
    Unknown,
    /// Inside a class: the name start of the class (none for an anonymous class) and whether static.
    Class(Option<u32>, bool),
}

/// A signature that names a binding of the file, filled in once every declaration is known.
enum Pending {
    /// `local\t<start>` for an export of a local name.
    Export {
        sym: usize,
        name: String,
        scope: usize,
    },
    /// `<start>\t<chain>` for `import X = A.B` and for a class's `extends`.
    Chain {
        sym: usize,
        head: String,
        chain: String,
        scope: usize,
        prefix: &'static str,
        /// The meanings the chain's first name is looked up with.
        ns: u8,
    },
}

struct Ex<'t> {
    src: &'t str,
    symbols: Vec<Symbol>,
    sites: Vec<Site>,
    scopes: Vec<Scope>,
    /// The scope a node opens (node id → scope).
    opens: HashMap<usize, usize>,
    /// Name starts of declaration names: no site is made there.
    decl_names: HashSet<u32>,
    /// Sites of import and export clauses: name start → (binding symbol name start, role).
    clauses: HashMap<u32, (u32, &'static str)>,
    pending: Vec<Pending>,
    /// Qualified-name chain and parent symbol of the declarations being walked.
    names: Vec<String>,
    parent: Option<usize>,
    /// The next declaration's names are exported (`export <declaration>`).
    exported: bool,
    /// Names `x instanceof C` narrows, with the scope of the test.
    narrowed: Vec<(usize, String)>,
    /// Names passed to a call, which narrows them when the callee is a type guard or an assertion function: scope,
    /// name, callee (a name, `*` for any other callee, `.<name>` for a method called on the name).
    guards: Vec<(usize, String, String)>,
    /// What else is narrowed in this file, kept as attributes of the module symbol: `<what>` for an `instanceof`
    /// test and `<what>:<callee>` for an argument or the receiver of a call (callees as in [Ex::guards]), where
    /// `<what>` is `member:<name>` for `….name`,
    /// `this`, or `import:<name>` for what an import binding names (by the names it may have where declared).
    marks: BTreeSet<String>,
    /// The bodies of each namespace or enum declared by name: (merge kind, scope, name) → body scopes.
    merged: HashMap<(u8, usize, String), Vec<usize>>,
    /// What each group of bodies in [Ex::merged] makes visible in the others, by name: (body scope, declaration).
    merged_decls: HashMap<MergeKey, HashMap<String, Vec<(usize, Decl)>>>,
    /// Marks of what a call narrows (`member:<name>` or `this`), with the scope of the call and its callee.
    mark_calls: Vec<(usize, String, String)>,
    /// Symbols with `wraps:<name>` attributes and the scope they are declared in, where those names are looked up.
    wrapping: Vec<(usize, usize)>,
    /// A declaration file (`.d.ts`), whose code is all ambient.
    dts: bool,
}

pub(super) fn extract(path: &str, text: &str, tsx: bool) -> (Vec<Symbol>, Vec<Site>) {
    let mut parser = Parser::new();
    let lang = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    };
    if parser.set_language(&lang.into()).is_err() {
        return (vec![], vec![]);
    }
    let Some(tree) = parser.parse(text, None) else {
        return (vec![], vec![]);
    };
    let root = tree.root_node();
    let file = path.rsplit('/').next().unwrap_or(path);
    // a file with a top-level import or export is a module; otherwise its top level is the global scope
    let module = named(root)
        .iter()
        .any(|c| matches!(c.kind(), "import_statement" | "export_statement"));
    let mut ex = Ex {
        src: text,
        symbols: vec![Symbol {
            kind: kind::MODULE.into(),
            name: file.into(),
            qualified_name: file.into(),
            name_span: Span { start: 0, end: 0 },
            item_span: span(root),
            signature: None,
            visibility: None,
            attributes: vec![],
            parent: None,
        }],
        sites: vec![],
        scopes: vec![Scope {
            hoist: true,
            global: !module,
            implicit: module && declaration_file(path) && !export_declarations(root),
            ..Scope::default()
        }],
        opens: HashMap::new(),
        decl_names: HashSet::new(),
        clauses: HashMap::new(),
        pending: vec![],
        names: vec![],
        parent: None,
        exported: false,
        narrowed: vec![],
        guards: vec![],
        marks: BTreeSet::new(),
        merged: HashMap::new(),
        merged_decls: HashMap::new(),
        mark_calls: vec![],
        wrapping: vec![],
        dts: declaration_file(path),
    };
    ex.opens.insert(root.id(), 0);
    ex.children1(root, 0, 0);
    ex.index_merged();
    ex.fill_pending();
    ex.mark_narrowed();
    ex.walk2(root, 0, 0, This::Unknown);
    (ex.symbols, ex.sites)
}

fn declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// Whether a module or namespace body has `export { … }`, `export * from`, `export =` or `export default` of an
/// expression, which end implicit exports in an ambient context.
fn export_declarations(body: Node) -> bool {
    named(body)
        .iter()
        .any(|c| c.kind() == "export_statement" && field(*c, "declaration").is_none())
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

fn field<'t>(n: Node<'t>, f: &str) -> Option<Node<'t>> {
    n.child_by_field_name(f)
}

/// Whether `n` is the child of `parent` in field `f`.
fn in_field(parent: Node, f: &str, n: Node) -> bool {
    let mut c = parent.walk();
    parent
        .children_by_field_name(f, &mut c)
        .any(|x| x.id() == n.id())
}

/// Whether `n` has an anonymous child token `tok` (`static`, `readonly`, `*`, `=`, `get`).
fn has_token(n: Node, tok: &str) -> bool {
    let mut c = n.walk();
    n.children(&mut c).any(|x| !x.is_named() && x.kind() == tok)
}

/// The edge kind of a site node, as eval/kinds.toml classifies it.
fn edge_kind(n: Node) -> EdgeKind {
    let mut a = n.parent();
    while let Some(p) = a {
        if matches!(p.kind(), "import_statement" | "import_alias") {
            return EdgeKind::Imports;
        }
        a = p.parent();
    }
    let Some(p) = n.parent() else {
        return EdgeKind::References;
    };
    let gp = p.parent();
    let gp_is = |k: &str, f: &str| gp.is_some_and(|g| g.kind() == k && in_field(g, f, p));
    let k = n.kind();
    if k == "identifier"
        && p.kind() == "export_specifier"
        && in_field(p, "name", n)
        && gp.is_some_and(|g| g.kind() == "export_clause")
        && gp
            .and_then(|g| g.parent())
            .is_some_and(|s| s.kind() == "export_statement" && field(s, "source").is_some())
    {
        return EdgeKind::Imports;
    }
    if k == "type_identifier" {
        // implements and interface extends: the type, a qualified name's last part, a generic's name, or both
        let mut cur = n;
        let mut up = p;
        if up.kind() == "nested_type_identifier" && in_field(up, "name", cur) {
            cur = up;
            match up.parent() {
                Some(x) => up = x,
                None => return EdgeKind::TypeRef,
            }
        }
        if up.kind() == "generic_type" && in_field(up, "name", cur) {
            cur = up;
            match up.parent() {
                Some(x) => up = x,
                None => return EdgeKind::TypeRef,
            }
        }
        if up.kind() == "implements_clause" {
            return EdgeKind::Implements;
        }
        if up.kind() == "extends_type_clause" && in_field(up, "type", cur) {
            return EdgeKind::Extends;
        }
        return EdgeKind::TypeRef;
    }
    if k == "identifier" && p.kind() == "extends_clause" && in_field(p, "value", n) {
        return EdgeKind::Extends;
    }
    if k == "identifier"
        && ((p.kind() == "call_expression" && in_field(p, "function", n))
            || (p.kind() == "new_expression" && in_field(p, "constructor", n)))
    {
        return EdgeKind::Calls;
    }
    if matches!(k, "property_identifier" | "private_property_identifier")
        && p.kind() == "member_expression"
        && in_field(p, "property", n)
    {
        if gp_is("call_expression", "function") || gp_is("new_expression", "constructor") {
            return EdgeKind::Calls;
        }
        if k == "property_identifier" && gp_is("extends_clause", "value") {
            return EdgeKind::Extends;
        }
    }
    EdgeKind::References
}

/// The text of a string literal without its quotes.
fn string_text(src: &str, n: Node) -> String {
    let t = &src[n.byte_range()];
    t.get(1..t.len().saturating_sub(1))
        .unwrap_or("")
        .to_string()
}

impl<'t> Ex<'t> {
    fn text(&self, n: Node) -> &'t str {
        &self.src[n.byte_range()]
    }

    fn open(&mut self, n: Node, parent: usize, hoist: bool) -> usize {
        self.scopes.push(Scope {
            parent: Some(parent),
            hoist,
            ..Scope::default()
        });
        let s = self.scopes.len() - 1;
        self.opens.insert(n.id(), s);
        s
    }

    fn hoist_scope(&self, mut s: usize) -> usize {
        while !self.scopes[s].hoist {
            match self.scopes[s].parent {
                Some(p) => s = p,
                None => break,
            }
        }
        s
    }

    fn visibility(&self, scope: usize, exported: bool) -> Option<String> {
        if exported {
            Some(vis::EXPORT.into())
        } else if self.scopes[scope].global {
            Some(vis::GLOBAL.into())
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_symbol(
        &mut self,
        kind: &str,
        name: &str,
        name_span: Span,
        item: Node,
        signature: Option<String>,
        visibility: Option<String>,
        attributes: Vec<String>,
    ) -> usize {
        let mut q = self.names.clone();
        q.push(name.to_string());
        self.symbols.push(Symbol {
            kind: kind.into(),
            name: name.into(),
            qualified_name: q.join("."),
            name_span,
            item_span: span(item),
            signature,
            visibility,
            attributes,
            parent: self.parent,
        });
        self.symbols.len() - 1
    }

    /// A declaration of the name at `name` in `scope`, with the meanings of its kind.
    fn declare(
        &mut self,
        scope: usize,
        name: Node,
        kind: &str,
        item: Node,
        exported: bool,
        attributes: Vec<String>,
    ) -> usize {
        let text = self.text(name);
        let exported = exported || self.scopes[scope].implicit;
        let v = self.visibility(scope, exported);
        let wraps = attributes.iter().any(|a| a.starts_with("wraps:"));
        let i = self.add_symbol(kind, text, span(name), item, None, v, attributes);
        if wraps {
            self.wrapping.push((i, scope));
        }
        let (ns, at) = (meanings(kind), name.start_byte() as u32);
        self.decl_names.insert(at);
        self.scopes[scope]
            .decls
            .entry(text.to_string())
            .or_default()
            .push(Decl { ns, at, exported });
        i
    }

    /// Walks a declaration's body with its name pushed onto the qualified-name chain and as the parent.
    fn inside(&mut self, sym: Option<usize>, f: impl FnOnce(&mut Self)) {
        let (saved_parent, pushed) = match sym {
            Some(i) => {
                let name = self.symbols[i].name.clone();
                self.names.push(name);
                (self.parent.replace(i), true)
            }
            None => (self.parent, false),
        };
        f(self);
        if pushed {
            self.names.pop();
        }
        self.parent = saved_parent;
    }

    fn mark_deep(&mut self, scope: usize) {
        let h = self.hoist_scope(scope);
        self.scopes[scope].deep = true;
        self.scopes[h].deep = true;
    }

    // ---- pass 1: declarations

    fn children1(&mut self, n: Node, sc: usize, depth: u32) {
        for c in named(n) {
            self.walk1(c, sc, depth + 1);
        }
    }

    fn walk1(&mut self, n: Node, sc: usize, depth: u32) {
        if depth > MAX_DEPTH {
            self.mark_deep(sc);
            return;
        }
        if n.is_error() || n.is_missing() {
            return;
        }
        let d = depth;
        match n.kind() {
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                let ex = std::mem::take(&mut self.exported);
                let attrs = shape(self.src, n, n.kind() == "function_signature");
                let sym =
                    field(n, "name").map(|nm| self.declare(sc, nm, kind::FUNCTION, n, ex, attrs));
                let fs = self.open(n, sc, true);
                self.inside(sym, |s| s.function_parts(n, fs, d));
            }
            "function_expression" | "generator_function" => {
                let fs = self.open(n, sc, true);
                let sym = field(n, "name")
                    .map(|nm| self.declare(fs, nm, kind::FUNCTION, n, false, vec![]));
                self.inside(sym, |s| s.function_parts(n, fs, d));
            }
            "arrow_function" => {
                let fs = self.open(n, sc, true);
                if let Some(p) = field(n, "parameter") {
                    // its type comes from the context, and may be a guard's
                    self.declare(fs, p, kind::PARAMETER, p, false, vec!["predicate".into()]);
                }
                self.function_parts(n, fs, d);
            }
            "class_declaration" | "abstract_class_declaration" | "class" => {
                let ex = std::mem::take(&mut self.exported);
                let expression = n.kind() == "class";
                let cs = if expression {
                    self.open(n, sc, false)
                } else {
                    sc
                };
                let sym =
                    field(n, "name").map(|nm| self.declare(cs, nm, kind::CLASS, n, ex, vec![]));
                let cs = if expression {
                    cs
                } else {
                    self.open(n, sc, false)
                };
                if let Some(i) = sym {
                    self.heritage(i, n, cs);
                }
                self.inside(sym, |s| {
                    for c in named(n) {
                        if c.kind() == "class_body" {
                            s.class_body(c, cs, d + 1);
                        } else if Some(c.id()) != field(n, "name").map(|x| x.id()) {
                            s.walk1(c, cs, d + 1);
                        }
                    }
                });
            }
            "interface_declaration" => {
                let ex = std::mem::take(&mut self.exported);
                // a type with a type predicate makes what it types a possible guard
                let attrs = guard_type(n);
                let sym =
                    field(n, "name").map(|nm| self.declare(sc, nm, kind::INTERFACE, n, ex, attrs));
                let ts = self.open(n, sc, false);
                self.inside(sym, |s| {
                    for c in named(n) {
                        if Some(c.id()) != field(n, "name").map(|x| x.id()) {
                            s.walk1(c, ts, d + 1);
                        }
                    }
                });
            }
            "type_alias_declaration" => {
                let ex = std::mem::take(&mut self.exported);
                let attrs = guard_type(n);
                let sym = field(n, "name").map(|nm| self.declare(sc, nm, kind::TYPE, n, ex, attrs));
                let ts = self.open(n, sc, false);
                self.inside(sym, |s| {
                    for c in named(n) {
                        if Some(c.id()) != field(n, "name").map(|x| x.id()) {
                            s.walk1(c, ts, d + 1);
                        }
                    }
                });
            }
            "enum_declaration" => {
                let ex = std::mem::take(&mut self.exported);
                let sym =
                    field(n, "name").map(|nm| self.declare(sc, nm, kind::ENUM, n, ex, vec![]));
                let es = self.open(n, sc, false);
                if let Some(nm) = field(n, "name") {
                    self.merge_body(es, MERGE_ENUM, sc, nm);
                }
                self.inside(sym, |s| {
                    if let Some(body) = field(n, "body") {
                        for c in named(body) {
                            let (name, value) = match c.kind() {
                                "enum_assignment" => (field(c, "name"), field(c, "value")),
                                _ => (Some(c), None),
                            };
                            if let Some(nm) = name.filter(|x| x.kind() == "property_identifier") {
                                s.declare(es, nm, kind::ENUM_MEMBER, c, true, vec![]);
                            }
                            if let Some(v) = value {
                                s.walk1(v, es, d + 2);
                            }
                        }
                    }
                });
            }
            "internal_module" | "module" => self.namespace(n, sc, d),
            "ambient_declaration" => {
                // `declare global { … }`: a block of global declarations
                if let Some(block) = named(n).into_iter().find(|c| c.kind() == "statement_block") {
                    let gs = self.open(block, sc, true);
                    self.scopes[gs].global = true;
                    let saved = (std::mem::take(&mut self.names), self.parent.take());
                    self.children1(block, gs, d);
                    (self.names, self.parent) = saved;
                } else {
                    // `export declare …` keeps its export for the declaration
                    self.children1(n, sc, d);
                }
            }
            "lexical_declaration" | "variable_declaration" | "using_declaration" => {
                let ex = std::mem::take(&mut self.exported);
                let target = if n.kind() == "variable_declaration" {
                    self.hoist_scope(sc)
                } else {
                    sc
                };
                for decl in named(n)
                    .into_iter()
                    .filter(|c| c.kind() == "variable_declarator")
                {
                    // tsc names the signature a call reaches: a later assignment's function when the variable has no
                    // initializer, and a `new () => T` annotation
                    let indirect = field(decl, "value").is_none()
                        || field(decl, "type")
                            .and_then(|t| t.named_child(0))
                            .is_some_and(|t| t.kind() == "constructor_type");
                    let mut attrs = if indirect {
                        vec!["indirect".to_string()]
                    } else {
                        vec![]
                    };
                    attrs.extend(guard_attrs(
                        self.src,
                        field(decl, "type"),
                        field(decl, "value"),
                    ));
                    match field(decl, "name") {
                        Some(p) if p.kind() == "identifier" => {
                            let i = self.declare(target, p, kind::VARIABLE, decl, ex, attrs);
                            self.typed(i, field(decl, "type"), field(decl, "value"), sc);
                            if holds_object(self.src, field(decl, "type"), field(decl, "value")) {
                                let value = field(decl, "value");
                                // `Object.assign(f, { … })`: only the literal declares the variable's members
                                let literal = value.map(|v| {
                                    if v.kind() == "call_expression" {
                                        field(v, "arguments")
                                            .and_then(|a| named(a).into_iter().last())
                                            .unwrap_or(v)
                                    } else {
                                        v
                                    }
                                });
                                if let (Some(v), Some(l)) = (value, literal)
                                    && v.id() != l.id()
                                {
                                    for c in named(v) {
                                        if c.kind() != "arguments" {
                                            self.walk1(c, sc, d + 2);
                                        }
                                    }
                                    if let Some(a) = field(v, "arguments") {
                                        for c in named(a).into_iter().filter(|c| c.id() != l.id()) {
                                            self.walk1(c, sc, d + 3);
                                        }
                                    }
                                }
                                self.inside(Some(i), |s| {
                                    if let Some(t) = field(decl, "type") {
                                        s.walk1(t, sc, d + 2);
                                    }
                                    if let Some(l) = literal {
                                        s.walk1(l, sc, d + 2);
                                    }
                                });
                                continue;
                            }
                        }
                        Some(p) => self.pattern(p, target, kind::VARIABLE, decl, ex, attrs, d + 1),
                        None => {}
                    }
                    for f in ["type", "value"] {
                        if let Some(c) = field(decl, f) {
                            self.walk1(c, sc, d + 2);
                        }
                    }
                }
            }
            "import_statement" => self.import(n, sc),
            "import_alias" => {
                let ex = std::mem::take(&mut self.exported);
                let parts = named(n);
                if let (Some(name), Some(value)) = (parts.first(), parts.get(1)) {
                    let i = self.declare(sc, *name, kind::IMPORT_ALIAS, n, ex, vec![]);
                    self.clauses.insert(
                        name.start_byte() as u32,
                        (name.start_byte() as u32, role::IMPORT),
                    );
                    let chain = self
                        .text(*value)
                        .split('.')
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join(".");
                    let head = chain.split('.').next().unwrap_or("").to_string();
                    self.pending.push(Pending::Chain {
                        sym: i,
                        head,
                        chain,
                        scope: sc,
                        prefix: "",
                        ns: VALUE | NS,
                    });
                }
            }
            "export_statement" => self.export(n, sc, d),
            "statement_block" => {
                let bs = self.open(n, sc, false);
                self.children1(n, bs, d);
            }
            "switch_body" => {
                let bs = self.open(n, sc, false);
                self.children1(n, bs, d);
            }
            "class_static_block" => {
                let bs = self.open(n, sc, true);
                if let Some(b) = field(n, "body") {
                    self.opens.insert(b.id(), bs);
                    self.children1(b, bs, d + 1);
                }
            }
            "for_statement" => {
                let fs = self.open(n, sc, false);
                self.children1(n, fs, d);
            }
            "for_in_statement" => {
                let fs = self.open(n, sc, false);
                let declared =
                    has_token(n, "const") || has_token(n, "let") || has_token(n, "using");
                let var = has_token(n, "var");
                for c in named(n) {
                    if field(n, "left").is_some_and(|l| l.id() == c.id()) && (declared || var) {
                        let target = if var { self.hoist_scope(sc) } else { fs };
                        self.pattern(c, target, kind::VARIABLE, n, false, vec![], d + 1);
                    } else {
                        self.walk1(c, fs, d + 1);
                    }
                }
            }
            "catch_clause" => {
                let cs = self.open(n, sc, false);
                if let Some(p) = field(n, "parameter") {
                    self.pattern(p, cs, kind::VARIABLE, n, false, vec![], d + 1);
                }
                for f in ["type", "body"] {
                    if let Some(c) = field(n, f) {
                        if c.kind() == "statement_block" {
                            self.opens.insert(c.id(), cs);
                            self.children1(c, cs, d + 1);
                        } else {
                            self.walk1(c, cs, d + 1);
                        }
                    }
                }
            }
            "call_signature" | "construct_signature" | "function_type" | "constructor_type" => {
                let fs = self.open(n, sc, false);
                self.function_parts(n, fs, d);
            }
            "tuple_type" => {
                for c in named(n) {
                    // `[key: string]`: a label, which nothing refers to
                    if matches!(c.kind(), "required_parameter" | "optional_parameter") {
                        for x in named(c) {
                            if field(c, "name").is_some_and(|nm| nm.id() == x.id()) {
                                self.decl_names.insert(x.start_byte() as u32);
                            } else {
                                self.walk1(x, sc, d + 2);
                            }
                        }
                    } else {
                        self.walk1(c, sc, d + 1);
                    }
                }
            }
            "type_parameter" => {
                if let Some(nm) = field(n, "name") {
                    self.declare(sc, nm, kind::TYPE_PARAMETER, n, false, vec![]);
                }
                for f in ["constraint", "value"] {
                    if let Some(c) = field(n, f) {
                        self.walk1(c, sc, d + 1);
                    }
                }
            }
            "conditional_type" => {
                let cs = self.open(n, sc, false);
                self.children1(n, cs, d);
            }
            "infer_type" => {
                for c in named(n) {
                    if c.kind() == "type_identifier" {
                        self.declare(sc, c, kind::TYPE_PARAMETER, n, false, vec![]);
                    } else {
                        self.walk1(c, sc, d + 1);
                    }
                }
            }
            "index_signature" => {
                let ms = self.open(n, sc, false);
                for c in named(n) {
                    if c.kind() == "mapped_type_clause" {
                        if let Some(nm) = field(c, "name") {
                            self.declare(ms, nm, kind::TYPE_PARAMETER, c, false, vec![]);
                        }
                        for f in ["type", "alias"] {
                            if let Some(t) = field(c, f) {
                                self.walk1(t, ms, d + 2);
                            }
                        }
                    } else if field(n, "name").is_some_and(|x| x.id() == c.id()) {
                        // `[key: string]`: a parameter name nothing refers to
                        self.decl_names.insert(c.start_byte() as u32);
                    } else {
                        self.walk1(c, ms, d + 1);
                    }
                }
            }
            "property_signature" | "method_signature" | "abstract_method_signature" => {
                self.member(n, sc, d, false);
            }
            "object" => {
                for c in named(n) {
                    match c.kind() {
                        "pair" => {
                            let mut prop = None;
                            if let Some(k) =
                                field(c, "key").filter(|k| k.kind() == "property_identifier")
                            {
                                let t = self.text(k);
                                let attrs = guard_attrs(self.src, None, field(c, "value"));
                                let wraps = attrs.iter().any(|a| a.starts_with("wraps:"));
                                prop = Some(self.add_symbol(
                                    kind::PROPERTY,
                                    t,
                                    span(k),
                                    c,
                                    None,
                                    None,
                                    attrs,
                                ));
                                if let (true, Some(i)) = (wraps, prop) {
                                    self.wrapping.push((i, sc));
                                }
                                self.decl_names.insert(k.start_byte() as u32);
                            }
                            if let Some(v) = field(c, "value") {
                                // a nested literal's members belong to this property, not to the outer object
                                self.inside(prop, |s| s.walk1(v, sc, d + 2));
                            }
                            if let Some(k) =
                                field(c, "key").filter(|k| k.kind() == "computed_property_name")
                            {
                                self.walk1(k, sc, d + 2);
                            }
                        }
                        "method_definition" => self.member(c, sc, d + 1, false),
                        _ => self.walk1(c, sc, d + 1),
                    }
                }
            }
            "binary_expression" => {
                if has_token(n, "instanceof")
                    && let Some(l) = field(n, "left")
                {
                    self.narrowing(l, sc, None);
                }
                self.children1(n, sc, d);
            }
            "call_expression" => {
                if narrows(n) {
                    let f = field(n, "function");
                    let callee = callee_name(self.src, f);
                    if let Some(args) = field(n, "arguments") {
                        for a in named(args) {
                            self.narrowing(a, sc, Some(&callee));
                        }
                    }
                    // `x.isD()`: a method returning `this is D` narrows its receiver
                    if let Some(f) = f.filter(|f| f.kind() == "member_expression")
                        && let (Some(o), Some(p)) = (field(f, "object"), field(f, "property"))
                    {
                        let method = format!(".{}", self.text(p));
                        self.narrowing(o, sc, Some(&method));
                    }
                }
                self.children1(n, sc, d);
            }
            _ => self.children1(n, sc, d),
        }
    }

    /// An expression an `instanceof` test (`callee` none) or a call narrows.
    fn narrowing(&mut self, a: Node, sc: usize, callee: Option<&str>) {
        let mut a = a;
        while matches!(a.kind(), "parenthesized_expression" | "non_null_expression") {
            match a.named_child(0) {
                Some(c) => a = c,
                None => return,
            }
        }
        let member = match a.kind() {
            "identifier" => {
                let name = self.text(a).to_string();
                match callee {
                    None => self.narrowed.push((sc, name)),
                    Some(c) => self.guards.push((sc, name, c.to_string())),
                }
                return;
            }
            "this" => "this".to_string(),
            "member_expression" => match field(a, "property") {
                Some(p) => self.text(p).to_string(),
                None => return,
            },
            _ => return,
        };
        let mark = if member == "this" {
            member
        } else {
            format!("member:{member}")
        };
        match callee {
            None => {
                self.marks.insert(mark);
            }
            Some(c) => self.mark_calls.push((sc, mark, c.to_string())),
        }
    }

    /// A callee as resolution checks it: a name bound nowhere in the file is a global, which may be declared outside
    /// the graph (`*`).
    fn callee_seen_from(&self, sc: usize, callee: String) -> String {
        if callee == "*" || callee.starts_with('.') || !self.lookup(sc, &callee, VALUE).1 {
            callee
        } else {
            "*".into()
        }
    }

    /// Marks what may be narrowed: a variable or parameter an `instanceof` test narrows is `narrowed`; one passed to
    /// a call keeps the callee's name (`guard:<callee>`), which resolution checks for a type guard; members of other
    /// receivers are marked on the module symbol. A member through them may be the narrowed type's.
    fn mark_narrowed(&mut self) {
        let mut starts = HashSet::new();
        for (sc, name) in std::mem::take(&mut self.narrowed) {
            starts.extend(self.lookup(sc, &name, VALUE).0);
        }
        let mut guards: HashMap<u32, BTreeSet<String>> = HashMap::new();
        for (sc, name, callee) in std::mem::take(&mut self.guards) {
            let callee = self.callee_seen_from(sc, callee);
            for at in self.lookup(sc, &name, VALUE).0 {
                guards.entry(at).or_default().insert(callee.clone());
            }
        }
        for (sc, mark, callee) in std::mem::take(&mut self.mark_calls) {
            let callee = self.callee_seen_from(sc, callee);
            self.marks.insert(format!("{mark}:{callee}"));
        }
        for (i, sc) in std::mem::take(&mut self.wrapping) {
            let attrs = std::mem::take(&mut self.symbols[i].attributes);
            self.symbols[i].attributes = attrs
                .into_iter()
                .map(|a| match a.strip_prefix("wraps:") {
                    Some(w) => format!("wraps:{}", self.callee_seen_from(sc, w.to_string())),
                    None => a,
                })
                .collect();
        }
        for s in &mut self.symbols {
            if matches!(s.kind.as_str(), kind::IMPORT | kind::IMPORT_ALIAS) {
                // what an import names is narrowed here: marked by the names it may have where declared
                let sig = s.signature.as_deref().unwrap_or("");
                let imported = match s.kind.as_str() {
                    kind::IMPORT => sig.split('\t').next(),
                    _ => sig.rsplit('.').next(),
                };
                let at = s.name_span.start;
                for n in [Some(s.name.as_str()), imported].into_iter().flatten() {
                    if starts.contains(&at) {
                        self.marks.insert(format!("import:{n}"));
                    }
                    for c in guards.get(&at).into_iter().flatten() {
                        self.marks.insert(format!("import:{n}:{c}"));
                    }
                }
                continue;
            }
            if !matches!(s.kind.as_str(), kind::VARIABLE | kind::PARAMETER) {
                continue;
            }
            if starts.contains(&s.name_span.start) {
                s.attributes.push("narrowed".into());
                continue;
            }
            // only a holder whose members are followed needs them
            let typed = s.signature.as_deref().is_some_and(|g| {
                g.starts_with("type\t") || g.starts_with("new\t") || g == "object"
            });
            match guards.get(&s.name_span.start) {
                Some(g) if typed && g.len() > MAX_GUARDS => s.attributes.push("narrowed".into()),
                Some(g) if typed => s.attributes.extend(g.iter().map(|c| format!("guard:{c}"))),
                _ => {}
            }
        }
        let marks = std::mem::take(&mut self.marks);
        if marks.len() > MAX_MARKS {
            self.symbols[0].attributes.push("narrowed:*".into());
        } else {
            self.symbols[0].attributes.extend(marks);
        }
    }

    /// Whether a node is in an ambient context: a declaration file, or inside `declare`.
    fn ambient(&self, n: Node) -> bool {
        if self.dts {
            return true;
        }
        let mut a = n.parent();
        while let Some(p) = a {
            if p.kind() == "ambient_declaration" {
                return true;
            }
            a = p.parent();
        }
        false
    }

    /// Registers a namespace or enum body with the other bodies of its name in scope `sc`.
    fn merge_body(&mut self, body: usize, how: u8, sc: usize, name: Node) {
        let key = (how, sc, self.text(name).to_string());
        self.scopes[body].merge = Some(key.clone());
        self.merged.entry(key).or_default().push(body);
    }

    /// Type parameters, parameters, return type and body of a function-like node, in its scope `fs`.
    fn function_parts(&mut self, n: Node, fs: usize, d: u32) {
        for c in named(n) {
            if field(n, "name").is_some_and(|x| x.id() == c.id())
                || field(n, "parameter").is_some_and(|x| x.id() == c.id())
            {
                continue;
            }
            match c.kind() {
                "formal_parameters" => self.parameters(c, fs, d + 1, false),
                "statement_block" if field(n, "body").is_some_and(|b| b.id() == c.id()) => {
                    self.body(c, fs, d)
                }
                _ => self.walk1(c, fs, d + 1),
            }
        }
    }

    /// A function body, in a scope of its own: its variables are not in scope in the parameters' initializers, but
    /// its function declarations are.
    fn body(&mut self, body: Node, fs: usize, d: u32) {
        let bs = self.open(body, fs, true);
        self.children1(body, bs, d + 1);
        for f in named(body) {
            if !matches!(
                f.kind(),
                "function_declaration" | "generator_function_declaration" | "function_signature"
            ) {
                continue;
            }
            let Some(nm) = field(f, "name") else { continue };
            let (name, at) = (self.text(nm), nm.start_byte() as u32);
            let found: Vec<Decl> = self.scopes[bs]
                .decls
                .get(name)
                .into_iter()
                .flatten()
                .filter(|d| d.at == at)
                .cloned()
                .collect();
            self.scopes[fs]
                .decls
                .entry(name.to_string())
                .or_default()
                .extend(found);
        }
    }

    fn parameters(&mut self, n: Node, fs: usize, d: u32, constructor: bool) {
        let contextual = n.parent().is_some_and(|f| {
            matches!(
                f.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            ) || (f.kind() == "method_definition"
                && f.parent().is_some_and(|o| o.kind() == "object"))
        });
        for p in named(n) {
            if !matches!(p.kind(), "required_parameter" | "optional_parameter") {
                self.walk1(p, fs, d + 1);
                continue;
            }
            // a constructor parameter with an accessibility modifier or readonly is also a property of the class
            let property = constructor
                && (named(p)
                    .iter()
                    .any(|c| c.kind() == "accessibility_modifier")
                    || has_token(p, "readonly"));
            let mut attrs = if property {
                vec!["property".to_string()]
            } else {
                vec![]
            };
            attrs.extend(guard_attrs(self.src, field(p, "type"), field(p, "value")));
            // a parameter of a function expression without a type may take a guard's type from the context
            if contextual && field(p, "type").is_none() {
                attrs.push("predicate".to_string());
            }
            // `f = () => {}` without a type: a call of f reaches the default's function, which tsc names instead
            if field(p, "type").is_none()
                && field(p, "value")
                    .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression"))
            {
                attrs.push("indirect".to_string());
            }
            let mut typed_param = None;
            for c in named(p) {
                let is_pattern = field(p, "pattern").is_some_and(|x| x.id() == c.id())
                    || field(p, "name").is_some_and(|x| x.id() == c.id());
                if is_pattern {
                    if c.kind() == "identifier" {
                        let i = self.declare(fs, c, kind::PARAMETER, p, false, attrs.clone());
                        self.typed(i, field(p, "type"), None, fs);
                        if holds_object(self.src, field(p, "type"), None) {
                            typed_param = Some(i);
                        }
                    } else if c.kind() != "this" {
                        self.pattern(c, fs, kind::PARAMETER, p, false, attrs.clone(), d + 2);
                    }
                } else if typed_param.is_some()
                    && field(p, "type").is_some_and(|t| t.id() == c.id())
                {
                    // `p: { a: T }`: the literal's members are the parameter's
                    self.inside(typed_param, |s| s.walk1(c, fs, d + 2));
                } else {
                    self.walk1(c, fs, d + 2);
                }
            }
        }
    }

    /// Declares the names a binding pattern binds; initializers inside it are walked.
    #[allow(clippy::too_many_arguments)]
    fn pattern(
        &mut self,
        p: Node,
        sc: usize,
        kind: &str,
        item: Node,
        exported: bool,
        attrs: Vec<String>,
        d: u32,
    ) {
        if d > MAX_DEPTH {
            self.mark_deep(sc);
            return;
        }
        if p.is_error() || p.is_missing() {
            return;
        }
        match p.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                // what a destructured name holds is not followed: it may be a type guard
                let mut attrs = attrs;
                attrs.push("predicate".into());
                self.declare(sc, p, kind, item, exported, attrs);
            }
            "object_pattern" | "array_pattern" => {
                for c in named(p) {
                    self.pattern(c, sc, kind, item, exported, attrs.clone(), d + 1);
                }
            }
            "pair_pattern" => {
                if let Some(v) = field(p, "value") {
                    self.pattern(v, sc, kind, item, exported, attrs, d + 1);
                }
                if let Some(k) = field(p, "key").filter(|k| k.kind() == "computed_property_name") {
                    self.walk1(k, sc, d + 1);
                }
            }
            "object_assignment_pattern" | "assignment_pattern" => {
                if let Some(l) = field(p, "left") {
                    self.pattern(l, sc, kind, item, exported, attrs, d + 1);
                }
                if let Some(r) = field(p, "right") {
                    self.walk1(r, sc, d + 1);
                }
            }
            "rest_pattern" => {
                for c in named(p) {
                    self.pattern(c, sc, kind, item, exported, attrs.clone(), d + 1);
                }
            }
            _ => self.walk1(p, sc, d),
        }
    }

    /// What a variable, parameter or property holds, for member lookups through it: signature
    /// `type\t<starts>\t<chain>` for a declared type name (`x: a.B<T>`), `new\t<starts>\t<chain>` for `new C(…)` without one.
    fn typed(&mut self, sym: usize, ty: Option<Node>, value: Option<Node>, sc: usize) {
        if holds_object(self.src, ty, value) {
            // its members are the symbol's children
            self.symbols[sym].signature = Some("object".into());
            return;
        }
        let (prefix, node, ns) = match (ty.and_then(|t| t.named_child(0)), value) {
            (Some(t), _) => {
                let t = if t.kind() == "generic_type" {
                    match field(t, "name") {
                        Some(n) => n,
                        None => return,
                    }
                } else {
                    t
                };
                match t.kind() {
                    "type_identifier" => ("type\t", t, TYPE),
                    "nested_type_identifier" => ("type\t", t, NS),
                    _ => return,
                }
            }
            (None, Some(v)) if v.kind() == "new_expression" => match field(v, "constructor") {
                Some(c) if c.kind() == "identifier" => ("new\t", c, VALUE),
                Some(c) if c.kind() == "member_expression" => ("new\t", c, VALUE | NS),
                _ => return,
            },
            _ => return,
        };
        let chain: String = self
            .text(node)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if !chain.split('.').all(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c == '_' || c == '$' || c.is_alphanumeric())
        }) {
            return;
        }
        let head = chain.split('.').next().unwrap_or("").to_string();
        self.pending.push(Pending::Chain {
            sym,
            head,
            chain,
            scope: sc,
            prefix,
            ns,
        });
    }

    /// A class's `extends` clause, followed by `this` lookups: signature `extends\t<start>\t<chain>`.
    fn heritage(&mut self, class: usize, n: Node, cs: usize) {
        let Some(h) = named(n).into_iter().find(|c| c.kind() == "class_heritage") else {
            return;
        };
        let Some(ext) = named(h).into_iter().find(|c| c.kind() == "extends_clause") else {
            return;
        };
        let Some(v) = field(ext, "value") else { return };
        if !matches!(v.kind(), "identifier" | "member_expression") {
            return;
        }
        let chain: String = self
            .text(v)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if !chain.split('.').all(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c == '_' || c == '$' || c.is_alphanumeric())
        }) {
            return;
        }
        let head = chain.split('.').next().unwrap_or("").to_string();
        self.pending.push(Pending::Chain {
            sym: class,
            head,
            chain,
            scope: cs,
            prefix: "extends\t",
            ns: VALUE | NS,
        });
    }

    fn class_body(&mut self, body: Node, cs: usize, d: u32) {
        for m in named(body) {
            match m.kind() {
                "method_definition"
                | "method_signature"
                | "abstract_method_signature"
                | "public_field_definition" => self.member(m, cs, d + 1, true),
                _ => self.walk1(m, cs, d + 1),
            }
        }
    }

    /// A class, interface, type literal or object literal member: a symbol (when its name is an identifier), then its
    /// parameters, type and body in a scope of its own.
    fn member(&mut self, m: Node, sc: usize, d: u32, in_class: bool) {
        if d > MAX_DEPTH {
            self.mark_deep(sc);
            return;
        }
        let name = field(m, "name");
        let function = matches!(
            m.kind(),
            "method_definition" | "method_signature" | "abstract_method_signature"
        );
        let accessor = has_token(m, "get") || has_token(m, "set");
        let kind = if function && !accessor {
            kind::METHOD
        } else {
            kind::PROPERTY
        };
        let mut attrs = vec![];
        if in_class && has_token(m, "static") {
            attrs.push("static".to_string());
        }
        if function {
            attrs.extend(shape(
                self.src,
                m,
                in_class && m.kind() == "method_signature",
            ));
        } else {
            attrs.extend(guard_attrs(self.src, field(m, "type"), field(m, "value")));
        }
        let sym = name
            .filter(|n| {
                matches!(
                    n.kind(),
                    "property_identifier" | "private_property_identifier"
                )
            })
            .map(|n| {
                self.decl_names.insert(n.start_byte() as u32);
                let t = self.text(n);
                self.add_symbol(kind, t, span(n), m, None, None, attrs.clone())
            });
        if let Some(i) = sym
            && attrs.iter().any(|a| a.starts_with("wraps:"))
        {
            self.wrapping.push((i, sc));
        }
        if let (Some(i), false) = (sym, function) {
            self.typed(i, field(m, "type"), field(m, "value"), sc);
        }
        let constructor = in_class && name.is_some_and(|n| self.text(n) == "constructor");
        let fs = self.open(m, sc, function);
        self.inside(sym, |s| {
            for c in named(m) {
                if name.is_some_and(|x| x.id() == c.id()) {
                    if c.kind() == "computed_property_name" {
                        s.walk1(c, sc, d + 1);
                    }
                    continue;
                }
                match c.kind() {
                    "formal_parameters" => s.parameters(c, fs, d + 1, constructor),
                    "statement_block" => s.body(c, fs, d),
                    _ => s.walk1(c, fs, d + 1),
                }
            }
        });
    }

    fn namespace(&mut self, n: Node, sc: usize, d: u32) {
        let ex = std::mem::take(&mut self.exported);
        let Some(name) = field(n, "name") else { return };
        let body = field(n, "body");
        match name.kind() {
            "string" => {
                let t = string_text(self.src, name);
                let v = self.visibility(sc, ex);
                let i = self.add_symbol(kind::AMBIENT_MODULE, &t, span(name), n, None, v, vec![]);
                let ms = self.open(n, sc, true);
                self.scopes[ms].merge = Some((MERGE_OPAQUE, sc, String::new()));
                self.scopes[ms].implicit = body.is_some_and(|b| !export_declarations(b));
                if let Some(b) = body {
                    self.opens.insert(b.id(), ms);
                    self.inside(Some(i), |s| s.children1(b, ms, d + 1));
                }
            }
            "identifier"
                if self.text(name) == "global"
                    && n.parent()
                        .is_some_and(|p| p.kind() == "ambient_declaration") =>
            {
                let gs = self.open(n, sc, true);
                self.scopes[gs].global = true;
                if let Some(b) = body {
                    self.opens.insert(b.id(), gs);
                    let saved = (std::mem::take(&mut self.names), self.parent.take());
                    self.children1(b, gs, d + 1);
                    (self.names, self.parent) = saved;
                }
            }
            "identifier" => {
                let i = self.declare(sc, name, kind::NAMESPACE, n, ex, vec![]);
                let ns = self.open(n, sc, true);
                self.merge_body(ns, MERGE_NS, sc, name);
                self.scopes[ns].implicit =
                    self.ambient(n) && body.is_some_and(|b| !export_declarations(b));
                if let Some(b) = body {
                    self.opens.insert(b.id(), ns);
                    self.inside(Some(i), |s| s.children1(b, ns, d + 1));
                }
            }
            _ => {
                // `namespace A.B.C`: A in this scope, B and C exported inside it
                let mut parts = vec![];
                let mut cur = name;
                while cur.kind() == "nested_identifier" {
                    if let Some(p) = field(cur, "property") {
                        parts.push(p);
                    }
                    match field(cur, "object") {
                        Some(o) => cur = o,
                        None => break,
                    }
                }
                if cur.kind() != "identifier" {
                    return;
                }
                parts.push(cur);
                parts.reverse();
                let first = self.declare(sc, parts[0], kind::NAMESPACE, n, ex, vec![]);
                let ns = self.open(n, sc, true);
                self.scopes[ns].merge = Some((MERGE_OPAQUE, sc, String::new()));
                self.scopes[ns].implicit =
                    self.ambient(n) && body.is_some_and(|b| !export_declarations(b));
                let mut syms = vec![first];
                let saved = (self.names.clone(), self.parent);
                self.names.push(self.symbols[first].name.clone());
                self.parent = Some(first);
                for p in &parts[1..] {
                    let t = self.text(*p);
                    let i = self.add_symbol(
                        kind::NAMESPACE,
                        t,
                        span(*p),
                        n,
                        None,
                        Some(vis::EXPORT.into()),
                        vec![],
                    );
                    self.decl_names.insert(p.start_byte() as u32);
                    self.names.push(t.to_string());
                    self.parent = Some(i);
                    syms.push(i);
                }
                if let Some(b) = body {
                    self.opens.insert(b.id(), ns);
                    self.children1(b, ns, d + 1);
                }
                (self.names, self.parent) = saved;
            }
        }
    }

    fn import(&mut self, n: Node, sc: usize) {
        let spec = field(n, "source")
            .map(|s| string_text(self.src, s))
            .unwrap_or_default();
        for c in named(n) {
            match c.kind() {
                "import_clause" => {
                    for b in named(c) {
                        match b.kind() {
                            "identifier" => self.import_binding(sc, b, None, "default", &spec, n),
                            "namespace_import" => {
                                if let Some(id) =
                                    named(b).into_iter().find(|x| x.kind() == "identifier")
                                {
                                    self.import_binding(sc, id, None, "*", &spec, n);
                                }
                            }
                            "named_imports" => {
                                for s in named(b)
                                    .into_iter()
                                    .filter(|x| x.kind() == "import_specifier")
                                {
                                    let Some(name) = field(s, "name") else {
                                        continue;
                                    };
                                    let alias = field(s, "alias");
                                    let imported = if name.kind() == "string" {
                                        string_text(self.src, name)
                                    } else {
                                        self.text(name).to_string()
                                    };
                                    match alias {
                                        Some(a) => self.import_binding(
                                            sc,
                                            a,
                                            Some(name),
                                            &imported,
                                            &spec,
                                            s,
                                        ),
                                        None if name.kind() == "identifier" => {
                                            self.import_binding(sc, name, None, &imported, &spec, s)
                                        }
                                        None => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "import_require_clause" => {
                    let spec = field(c, "source")
                        .map(|s| string_text(self.src, s))
                        .unwrap_or_default();
                    if let Some(id) = named(c).into_iter().find(|x| x.kind() == "identifier") {
                        self.import_binding(sc, id, None, "=", &spec, n);
                    }
                }
                _ => {}
            }
        }
    }

    /// An import binding named by `local`; `other` is the imported name written before `as`.
    fn import_binding(
        &mut self,
        sc: usize,
        local: Node,
        other: Option<Node>,
        imported: &str,
        spec: &str,
        item: Node,
    ) {
        let i = self.declare(sc, local, kind::IMPORT, item, false, vec![]);
        self.symbols[i].visibility = None;
        self.symbols[i].signature = Some(format!("{imported}\t{spec}"));
        let at = local.start_byte() as u32;
        self.clauses.insert(at, (at, role::IMPORT));
        if let Some(o) = other {
            self.clauses
                .insert(o.start_byte() as u32, (at, role::IMPORT));
        }
    }

    fn export(&mut self, n: Node, sc: usize, d: u32) {
        let source = field(n, "source").map(|s| string_text(self.src, s));
        if let Some(decl) = field(n, "declaration") {
            for c in named(n) {
                if c.id() != decl.id() && c.kind() == "decorator" {
                    self.walk1(c, sc, d + 1);
                }
            }
            if has_token(n, "default") {
                // `export default function f() {}` exports f as `default` only, and declares f in the module
                if let Some(nm) = field(decl, "name") {
                    let at = nm.start_byte();
                    self.add_symbol(
                        kind::EXPORT,
                        "default",
                        Span {
                            start: n.start_byte() as u32,
                            end: n.start_byte() as u32,
                        },
                        n,
                        Some(format!("local\t{at}")),
                        Some(vis::EXPORT.into()),
                        vec![],
                    );
                }
                self.walk1(decl, sc, d + 1);
                return;
            }
            self.exported = true;
            self.walk1(decl, sc, d + 1);
            self.exported = false;
            return;
        }
        let default = has_token(n, "default");
        if let Some(value) = field(n, "value") {
            // `export default <expression>`
            let kw = {
                let mut c = n.walk();
                n.children(&mut c).find(|x| x.kind() == "default")
            };
            let name_span = kw.map_or(
                Span {
                    start: n.start_byte() as u32,
                    end: n.start_byte() as u32,
                },
                span,
            );
            let named_decl = matches!(
                value.kind(),
                "function_expression" | "generator_function" | "class"
            )
            .then(|| field(value, "name"))
            .flatten();
            if let Some(nm) = named_decl {
                // `export default function f() {}` declares f in the module
                let k = if value.kind() == "class" {
                    kind::CLASS
                } else {
                    kind::FUNCTION
                };
                let sym = self.declare(sc, nm, k, value, false, vec![]);
                let e = self.add_symbol(
                    kind::EXPORT,
                    "default",
                    name_span,
                    n,
                    Some(format!("local\t{}", nm.start_byte())),
                    Some(vis::EXPORT.into()),
                    vec![],
                );
                let _ = e;
                if value.kind() == "class" {
                    let cs = self.open(value, sc, false);
                    self.heritage(sym, value, cs);
                    self.inside(Some(sym), |s| {
                        for c in named(value) {
                            if c.kind() == "class_body" {
                                s.class_body(c, cs, d + 2);
                            } else if c.id() != nm.id() {
                                s.walk1(c, cs, d + 2);
                            }
                        }
                    });
                } else {
                    let fs = self.open(value, sc, true);
                    self.inside(Some(sym), |s| s.function_parts(value, fs, d + 1));
                }
                return;
            }
            if value.kind() == "identifier" {
                let name = self.text(value).to_string();
                let e = self.add_symbol(
                    kind::EXPORT,
                    "default",
                    name_span,
                    n,
                    None,
                    Some(vis::EXPORT.into()),
                    vec![],
                );
                self.pending.push(Pending::Export {
                    sym: e,
                    name,
                    scope: sc,
                });
            } else if default {
                self.add_symbol(
                    kind::EXPORT,
                    "default",
                    name_span,
                    n,
                    Some("none".into()),
                    Some(vis::EXPORT.into()),
                    vec![],
                );
            }
            self.walk1(value, sc, d + 1);
            return;
        }
        if has_token(n, "=") {
            // `export = x`: what `import y = require(…)` names
            let span = Span {
                start: n.start_byte() as u32,
                end: n.start_byte() as u32,
            };
            let value = named(n).into_iter().find(|c| c.kind() != "decorator");
            match value.filter(|v| v.kind() == "identifier") {
                Some(v) => {
                    let name = self.text(v).to_string();
                    let e = self.add_symbol(
                        kind::EXPORT,
                        "=",
                        span,
                        n,
                        None,
                        Some(vis::EXPORT.into()),
                        vec![],
                    );
                    self.pending.push(Pending::Export {
                        sym: e,
                        name,
                        scope: sc,
                    });
                }
                None => {
                    self.add_symbol(
                        kind::EXPORT,
                        "=",
                        span,
                        n,
                        Some("none".into()),
                        Some(vis::EXPORT.into()),
                        vec![],
                    );
                }
            }
            self.children1(n, sc, d);
            return;
        }
        let mut clause = false;
        for c in named(n) {
            match c.kind() {
                "export_clause" => {
                    clause = true;
                    for s in named(c)
                        .into_iter()
                        .filter(|x| x.kind() == "export_specifier")
                    {
                        let Some(name) = field(s, "name") else {
                            continue;
                        };
                        let alias = field(s, "alias");
                        let local = if name.kind() == "string" {
                            string_text(self.src, name)
                        } else {
                            self.text(name).to_string()
                        };
                        let shown = alias.unwrap_or(name);
                        let exported = if shown.kind() == "string" {
                            string_text(self.src, shown)
                        } else {
                            self.text(shown).to_string()
                        };
                        let sig = source.as_ref().map(|src| format!("from\t{local}\t{src}"));
                        let e = self.add_symbol(
                            kind::EXPORT,
                            &exported,
                            span(shown),
                            s,
                            sig,
                            Some(vis::EXPORT.into()),
                            vec![],
                        );
                        if source.is_none() {
                            self.pending.push(Pending::Export {
                                sym: e,
                                name: local,
                                scope: sc,
                            });
                        }
                        let at = shown.start_byte() as u32;
                        for x in [Some(name), alias].into_iter().flatten() {
                            if x.kind() == "identifier" {
                                self.clauses
                                    .insert(x.start_byte() as u32, (at, role::EXPORT));
                            }
                        }
                    }
                }
                "namespace_export" => {
                    clause = true;
                    if let (Some(id), Some(src)) = (
                        named(c).into_iter().find(|x| x.kind() == "identifier"),
                        &source,
                    ) {
                        let t = self.text(id);
                        self.add_symbol(
                            kind::EXPORT,
                            t,
                            span(id),
                            c,
                            Some(format!("from\t*\t{src}")),
                            Some(vis::EXPORT.into()),
                            vec![],
                        );
                        self.decl_names.insert(id.start_byte() as u32);
                    }
                }
                "decorator" => self.walk1(c, sc, d + 1),
                _ => {}
            }
        }
        if !clause
            && let Some(src) = &source
            && has_token(n, "*")
        {
            let star = {
                let mut c = n.walk();
                n.children(&mut c).find(|x| x.kind() == "*")
            };
            let sp = star.map_or(
                Span {
                    start: n.start_byte() as u32,
                    end: n.start_byte() as u32,
                },
                span,
            );
            self.add_symbol(
                kind::EXPORT_STAR,
                "*",
                sp,
                n,
                Some(src.clone()),
                Some(vis::EXPORT.into()),
                vec![],
            );
        }
        if !clause && source.is_none() && has_token(n, "=") {
            // `export = x`
            for c in named(n) {
                self.walk1(c, sc, d + 1);
            }
        }
    }

    /// The innermost declarations of `name` with one of the meanings `ns` seen from `sc`: their name starts, whether
    /// none was found (a global), and whether the lookup passed code past the depth bound.
    /// At most [MAX_DECLS] + 1 starts are reported.
    fn lookup(&self, sc: usize, name: &str, ns: u8) -> (Vec<u32>, bool, bool) {
        let mut s = Some(sc);
        let mut deep = false;
        while let Some(i) = s {
            let scope = &self.scopes[i];
            deep |= scope.deep;
            let found: Vec<u32> = scope
                .decls
                .get(name)
                .into_iter()
                .flatten()
                .filter(|d| d.ns & ns != 0)
                .map(|d| d.at)
                .take(MAX_DECLS + 1)
                .collect();
            if !found.is_empty() {
                return (found, false, deep);
            }
            if let Some(key) = &scope.merge {
                // the other declarations' exports (namespaces) or members (enums)
                let found: Vec<u32> = self
                    .merged_decls
                    .get(key)
                    .and_then(|m| m.get(name))
                    .into_iter()
                    .flatten()
                    .filter(|(j, d)| *j != i && d.ns & ns != 0)
                    .map(|(_, d)| d.at)
                    .take(MAX_DECLS + 1)
                    .collect();
                if !found.is_empty() {
                    return (found, false, deep);
                }
                // other files may add to a body declared in the global scope or inside `declare module` or
                // `namespace A.B`
                deep |= key.0 == MERGE_OPAQUE || self.in_opaque(key.1);
            }
            s = scope.parent;
        }
        (vec![], true, deep)
    }

    /// Indexes once what each group of namespace or enum bodies makes visible in the others: the exports of a
    /// namespace body, every member of an enum body.
    fn index_merged(&mut self) {
        for (key, bodies) in &self.merged {
            let mut by_name: HashMap<String, Vec<(usize, Decl)>> = HashMap::new();
            for &j in bodies {
                for (name, ds) in &self.scopes[j].decls {
                    for d in ds.iter().filter(|d| key.0 != MERGE_NS || d.exported) {
                        by_name
                            .entry(name.clone())
                            .or_default()
                            .push((j, d.clone()));
                    }
                }
            }
            self.merged_decls.insert(key.clone(), by_name);
        }
    }

    /// Whether a scope is global or inside a body whose merged declarations are not followed.
    fn in_opaque(&self, sc: usize) -> bool {
        let mut s = Some(sc);
        while let Some(i) = s {
            if self.scopes[i].global
                || self.scopes[i]
                    .merge
                    .as_ref()
                    .is_some_and(|m| m.0 == MERGE_OPAQUE)
            {
                return true;
            }
            s = self.scopes[i].parent;
        }
        false
    }

    fn fill_pending(&mut self) {
        for p in std::mem::take(&mut self.pending) {
            match p {
                Pending::Export { sym, name, scope } => {
                    // every declaration of the name: a site takes those with its meaning
                    let (at, ..) = self.lookup(scope, &name, ALL);
                    let at: Vec<String> = at.iter().map(u32::to_string).collect();
                    self.symbols[sym].signature = Some(format!("local\t{}", at.join(",")));
                }
                Pending::Chain {
                    sym,
                    head,
                    chain,
                    scope,
                    prefix,
                    ns,
                } => {
                    let (at, ..) = self.lookup(scope, &head, ns);
                    let at: Vec<String> = at.iter().map(u32::to_string).collect();
                    self.symbols[sym].signature =
                        Some(format!("{prefix}{}\t{chain}", at.join(",")));
                }
            }
        }
    }

    // ---- pass 2: sites

    fn walk2(&mut self, n: Node, sc: usize, depth: u32, this: This) {
        if depth > MAX_DEPTH || n.is_error() || n.is_missing() {
            return;
        }
        let sc = self.opens.get(&n.id()).copied().unwrap_or(sc);
        let mut this = this;
        match n.kind() {
            "class_declaration" | "abstract_class_declaration" | "class" => {
                this = This::Class(field(n, "name").map(|x| x.start_byte() as u32), false);
            }
            "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "function_signature" => this = This::Unknown,
            "method_definition" | "public_field_definition" | "class_static_block" => {
                let in_class = n.parent().is_some_and(|p| p.kind() == "class_body");
                this = match (in_class, this) {
                    (true, This::Class(c, _)) => This::Class(
                        c,
                        n.kind() == "class_static_block" || has_token(n, "static"),
                    ),
                    _ => This::Unknown,
                };
            }
            "identifier"
            | "type_identifier"
            | "property_identifier"
            | "private_property_identifier"
            | "shorthand_property_identifier" => {
                self.leaf(n, sc, this);
            }
            _ => {}
        }
        let mut c = n.walk();
        let kids: Vec<Node> = n.named_children(&mut c).collect();
        for k in kids {
            self.walk2(k, sc, depth + 1, this);
        }
    }

    fn site(&mut self, n: Node, role: &str, q: Qual) {
        let q = Qual {
            args: call_args(n),
            ..q
        };
        self.sites.push(Site {
            span: span(n),
            kind: format!("{}.{role}", edge_kind(n).as_str()),
            name: self.text(n).to_string(),
            qualifier: q.encode(),
        });
    }

    /// A site whose name is looked up lexically with meanings `ns`.
    fn lexical(&mut self, n: Node, sc: usize, ns: u8, role: &str) {
        let (at, global, deep) = self.lookup(sc, self.text(n), ns);
        self.site(
            n,
            role,
            Qual {
                at,
                global,
                deep,
                ..Qual::default()
            },
        );
    }

    fn leaf(&mut self, n: Node, sc: usize, this: This) {
        let start = n.start_byte() as u32;
        if let Some(&(at, role)) = self.clauses.get(&start) {
            self.site(
                n,
                role,
                Qual {
                    at: vec![at],
                    ..Qual::default()
                },
            );
            return;
        }
        if self.decl_names.contains(&start) {
            return;
        }
        let Some(p) = n.parent() else { return };
        match n.kind() {
            "identifier" => match p.kind() {
                // the first name of a qualified type or namespace name
                "nested_type_identifier" | "nested_identifier" => {
                    self.lexical(n, sc, qualifier_meaning(n), role::VALUE)
                }
                "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
                    if self.text(n).starts_with(|c: char| c.is_ascii_lowercase()) =>
                {
                    // an intrinsic element such as `div`
                    self.site(
                        n,
                        role::VALUE,
                        Qual {
                            ext: true,
                            ..Qual::default()
                        },
                    );
                }
                "export_statement" => self.lexical(n, sc, ALL, role::VALUE),
                _ => self.lexical(n, sc, VALUE | NS, role::VALUE),
            },
            "shorthand_property_identifier" => self.lexical(n, sc, VALUE, role::SHORTHAND),
            "type_identifier" => {
                if p.kind() == "nested_type_identifier" && in_field(p, "name", n) {
                    if let Some(m) = field(p, "module") {
                        self.member_ref(n, m, sc, this, true);
                    }
                } else {
                    self.lexical(n, sc, TYPE, role::TYPE);
                }
            }
            "property_identifier" | "private_property_identifier" => match p.kind() {
                "member_expression" if in_field(p, "property", n) => {
                    if let Some(o) = field(p, "object") {
                        self.member_ref(n, o, sc, this, false);
                    }
                }
                "nested_identifier" if in_field(p, "property", n) => {
                    if let Some(o) = field(p, "object") {
                        self.member_ref(n, o, sc, this, false);
                    }
                }
                "jsx_attribute" | "pair_pattern" => {
                    // an attribute of an intrinsic element such as `div` is declared by the JSX library
                    let intrinsic = p.kind() == "jsx_attribute"
                        && p.parent().and_then(|e| field(e, "name")).is_some_and(|t| {
                            t.kind() == "identifier"
                                && self.text(t).starts_with(|c: char| c.is_ascii_lowercase())
                        });
                    self.site(
                        n,
                        role::PROPERTY,
                        Qual {
                            unknown: !intrinsic,
                            ext: intrinsic,
                            ..Qual::default()
                        },
                    );
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// A member site `n` of the receiver expression `obj`: a chain of names from an identifier or `this` is
    /// followed; any other receiver is unknown. `ty`: the last name of a qualified type name, which names a type.
    fn member_ref(&mut self, n: Node, obj: Node, sc: usize, this: This, ty: bool) {
        let mut segs: Vec<String> = vec![];
        let mut cur = obj;
        let mut q = Qual {
            ty,
            ..Qual::default()
        };
        loop {
            match cur.kind() {
                "member_expression" | "nested_identifier" => {
                    match (field(cur, "property"), field(cur, "object")) {
                        (Some(p), Some(o)) if segs.len() < MAX_CHAIN => {
                            segs.push(self.text(p).to_string());
                            cur = o;
                        }
                        _ => {
                            q.unknown = true;
                            break;
                        }
                    }
                }
                "non_null_expression" => match cur.named_child(0) {
                    Some(c) => cur = c,
                    None => {
                        q.unknown = true;
                        break;
                    }
                },
                "identifier" => {
                    let head = self.text(cur);
                    segs.push(head.to_string());
                    let (at, global, deep) = self.lookup(sc, head, qualifier_meaning(cur));
                    q.at = at;
                    q.global = global;
                    q.deep = deep;
                    break;
                }
                "this" => {
                    match this {
                        This::Class(c, stat) => {
                            segs.push("this".into());
                            q.class = c;
                            q.stat = stat;
                            q.unknown = c.is_none();
                        }
                        This::Unknown => q.unknown = true,
                    }
                    break;
                }
                _ => {
                    q.unknown = true;
                    break;
                }
            }
        }
        if q.unknown {
            segs.clear();
            q.at.clear();
            q.global = false;
            q.class = None;
            q.stat = false;
        }
        segs.reverse();
        q.path = segs;
        self.site(n, role::MEMBER, q);
    }
}

/// The meanings the first name of a qualified name has: a namespace in a type (`a.B` in `x: a.B`), else a value or a
/// namespace.
fn qualifier_meaning(head: Node) -> u8 {
    let mut cur = head;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "nested_identifier" | "member_expression" => cur = p,
            "nested_type_identifier" => return NS,
            _ => break,
        }
    }
    VALUE | NS
}

/// `arity:<min>:<max or *>` for a function-like declaration, and `overload` for a signature without a body that an
/// implementation follows.
fn shape(src: &str, n: Node, overload: bool) -> Vec<String> {
    let (mut min, mut max, mut rest) = (0u32, 0u32, false);
    if let Some(ps) = field(n, "parameters") {
        for p in named(ps) {
            match p.kind() {
                "required_parameter" => {
                    let pat = field(p, "pattern").or_else(|| field(p, "name"));
                    if pat.is_some_and(|x| x.kind() == "this") {
                        continue;
                    }
                    if pat.is_some_and(|x| x.kind() == "rest_pattern") {
                        rest = true;
                        continue;
                    }
                    max += 1;
                    if field(p, "value").is_none() {
                        min = max;
                    }
                }
                "optional_parameter" => max += 1,
                _ => {}
            }
        }
    }
    let max = if rest {
        "*".to_string()
    } else {
        max.to_string()
    };
    let mut out = vec![format!("arity:{min}:{max}")];
    if overload {
        out.push("overload".into());
    }
    out.extend(guard_shape(src, n));
    if field(n, "return_type").is_some_and(|rt| this_predicate(rt, 0)) {
        out.push("this_guard".into());
    }
    out
}

/// Whether a return type narrows `this`: `this is T` or `asserts this`.
fn this_predicate(n: Node, depth: u32) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    match n.kind() {
        "type_predicate" => field(n, "name").is_some_and(|x| x.kind() == "this"),
        "asserts" if named(n).iter().any(|x| x.kind() == "this") => true,
        _ => named(n).into_iter().any(|c| this_predicate(c, depth + 1)),
    }
}

/// Whether a function-like node may be a type guard or an assertion function: `predicate` when its return type is a
/// type predicate or an `asserts` clause, or it has none and its only return value has an `instanceof` test, from
/// which tsc may infer a type predicate; otherwise `wraps:<name>` for each function that value calls with a name
/// argument or receiver, which makes this one a guard when one of them is.
fn guard_shape(src: &str, n: Node) -> Vec<String> {
    if let Some(rt) = field(n, "return_type") {
        return guard_type(rt);
    }
    // an async function or a generator returns no type predicate
    if has_token(n, "async") || has_token(n, "*") {
        return vec![];
    }
    let Some(body) = field(n, "body") else {
        return vec![];
    };
    let value = if body.kind() == "statement_block" {
        let mut returns = vec![];
        return_values(body, &mut returns, 0);
        match returns.as_slice() {
            [Some(v)] => *v,
            _ => return vec![],
        }
    } else {
        body
    };
    let mut calls = BTreeSet::new();
    if inferred(src, value, &mut calls, 0) {
        return vec!["predicate".to_string()];
    }
    calls.into_iter().map(|c| format!("wraps:{c}")).collect()
}

/// Whether a variable, property or parameter may hold a type guard or an assertion function: `predicate` when it
/// may (its type has a type predicate or names types that are not followed, or its value is a guard, a call, or any
/// other expression that is not a name, a function or a literal); `wraps:<name>` when its value is a function that
/// calls one or another name; `typed:<name>` when its type is a named type, which resolution follows.
fn guard_attrs(src: &str, ty: Option<Node>, value: Option<Node>) -> Vec<String> {
    let predicate = || vec!["predicate".to_string()];
    if let Some(t) = ty {
        if has_kind(t, &["type_predicate", "asserts"], 0) {
            return predicate();
        }
        let named = t.named_child(0).and_then(|t| match t.kind() {
            "generic_type" => field(t, "name"),
            "type_identifier" | "nested_type_identifier" => Some(t),
            _ => None,
        });
        return match named.and_then(|n| n.utf8_text(src.as_bytes()).ok()) {
            Some(n) => vec![format!(
                "typed:{}",
                n.rsplit('.').next().unwrap_or(n).trim()
            )],
            None if refers(t, 0) => predicate(),
            None => vec![],
        };
    }
    let Some(v) = value else {
        return vec![];
    };
    match v.kind() {
        "arrow_function" | "function_expression" => guard_shape(src, v),
        "identifier" => vec![format!("wraps:{}", callee_name(src, Some(v)))],
        "number" | "string" | "template_string" | "true" | "false" | "null" | "undefined"
        | "object" | "array" | "regex" | "new_expression" | "class" => vec![],
        _ => predicate(),
    }
}

/// Whether a type names other types outside function and object types, which may be or hold a type guard's type.
fn refers(n: Node, depth: u32) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    match n.kind() {
        "function_type" | "object_type" | "constructor_type" => false,
        "type_identifier"
        | "nested_type_identifier"
        | "generic_type"
        | "type_query"
        | "lookup_type"
        | "index_type_query"
        | "conditional_type"
        | "infer_type" => true,
        _ => named(n).into_iter().any(|c| refers(c, depth + 1)),
    }
}

/// The name a call's callee is (`f` for `f(…)` and `f.bind(x)(…)`), `*` for any other callee: a member's
/// declaration depends on its receiver, which may be declared outside the graph.
fn callee_name(src: &str, callee: Option<Node>) -> String {
    let mut callee = callee;
    if let Some(c) = callee.filter(|c| c.kind() == "call_expression")
        && let Some(b) = field(c, "function").filter(|b| {
            b.kind() == "member_expression"
                && field(*b, "property").is_some_and(|p| p.utf8_text(src.as_bytes()) == Ok("bind"))
        })
    {
        callee = field(b, "object");
    }
    callee
        .filter(|f| f.kind() == "identifier")
        .and_then(|n| n.utf8_text(src.as_bytes()).ok())
        .unwrap_or("*")
        .to_string()
}

/// `predicate` for a return type, type alias or interface with a type predicate or `asserts` clause, and for an
/// interface that extends other types or an alias of types that are not followed, which may have one.
fn guard_type(n: Node) -> Vec<String> {
    let opaque = match n.kind() {
        "interface_declaration" => named(n).iter().any(|c| c.kind() == "extends_type_clause"),
        "type_alias_declaration" => field(n, "value").is_some_and(|v| refers(v, 0)),
        _ => false,
    };
    if opaque || has_kind(n, &["type_predicate", "asserts"], 0) {
        vec!["predicate".to_string()]
    } else {
        vec![]
    }
}

const FUNCTION_NODES: [&str; 8] = [
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "generator_function",
    "arrow_function",
    "method_definition",
    "class_declaration",
    "class",
];

fn has_kind(n: Node, kinds: &[&str], depth: u32) -> bool {
    depth > MAX_DEPTH
        || kinds.contains(&n.kind())
        || named(n).into_iter().any(|c| has_kind(c, kinds, depth + 1))
}

/// Whether an expression has an `instanceof` test outside nested functions; collects the names of the functions it
/// calls with a name argument or receiver.
fn inferred(src: &str, n: Node, calls: &mut BTreeSet<String>, depth: u32) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    match n.kind() {
        "binary_expression" if has_token(n, "instanceof") => return true,
        "call_expression" => {
            let f = field(n, "function");
            // `x.isD()` may narrow x: a member callee is `*`
            let receiver = f
                .filter(|f| f.kind() == "member_expression")
                .and_then(|f| field(f, "object"))
                .is_some_and(|o| matches!(o.kind(), "identifier" | "this"));
            let argument = field(n, "arguments").is_some_and(|a| {
                named(a)
                    .iter()
                    .any(|x| matches!(x.kind(), "identifier" | "this" | "member_expression"))
            });
            if receiver || argument {
                calls.insert(callee_name(src, f));
            }
        }
        k if FUNCTION_NODES.contains(&k) => return false,
        _ => {}
    }
    named(n)
        .into_iter()
        .any(|c| inferred(src, c, calls, depth + 1))
}

/// Whether a call's value may narrow what it is passed: it is a condition (of `if`, a loop, `?:`, `switch`, an
/// operand of `&&`, `||` or `??`, possibly negated or compared), a statement (an assertion function), or a
/// variable's initializer (an aliased condition).
fn narrows(call: Node) -> bool {
    let mut cur = call;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "parenthesized_expression"
            | "non_null_expression"
            | "await_expression"
            | "as_expression"
            | "satisfies_expression"
            | "unary_expression"
            | "sequence_expression" => cur = p,
            "binary_expression" if ["&&", "||", "??"].iter().any(|t| has_token(p, t)) => {
                return true;
            }
            "binary_expression" => cur = p,
            "ternary_expression" => return in_field(p, "condition", cur),
            "if_statement"
            | "while_statement"
            | "do_statement"
            | "for_statement"
            | "switch_statement"
            | "switch_case"
            | "expression_statement"
            | "variable_declarator" => return true,
            _ => return false,
        }
    }
    false
}

/// The values of the return statements of a function body, outside nested functions.
fn return_values<'t>(n: Node<'t>, out: &mut Vec<Option<Node<'t>>>, depth: u32) {
    if depth > MAX_DEPTH {
        out.push(None);
        out.push(None);
        return;
    }
    match n.kind() {
        "return_statement" => out.push(n.named_child(0)),
        k if FUNCTION_NODES.contains(&k) => {}
        _ => {
            for c in named(n) {
                return_values(c, out, depth + 1);
            }
        }
    }
}

/// Whether a variable, parameter or property holds an object whose members its own children declare: an object
/// literal, `Object.assign(…, {…})`, or an object type literal.
fn holds_object(src: &str, ty: Option<Node>, value: Option<Node>) -> bool {
    if let Some(t) = ty {
        return t.named_child(0).is_some_and(|t| t.kind() == "object_type");
    }
    value.is_some_and(|v| match v.kind() {
        "object" => true,
        // `Object.assign(f, { … })`: the literal's members, and f's, which are not followed
        "call_expression" => {
            let args = field(v, "arguments").map(named).unwrap_or_default();
            field(v, "function").is_some_and(|f| {
                f.utf8_text(src.as_bytes())
                    .is_ok_and(|t| t == "Object.assign")
            }) && args.len() == 2
                && args[0].kind() == "identifier"
                && args[1].kind() == "object"
        }
        _ => false,
    })
}

/// The number of arguments of the call or `new` whose callee ends in this name; none for a spread argument.
fn call_args(n: Node) -> Option<u32> {
    let mut cur = n;
    if let Some(p) = cur.parent()
        && p.kind() == "member_expression"
        && in_field(p, "property", cur)
    {
        cur = p;
    }
    let p = cur.parent()?;
    let callee = match p.kind() {
        "call_expression" => field(p, "function"),
        "new_expression" => field(p, "constructor"),
        _ => None,
    };
    if callee.is_none_or(|c| c.id() != cur.id()) {
        return None;
    }
    let args = field(p, "arguments").filter(|a| a.kind() == "arguments")?;
    let list: Vec<Node> = named(args)
        .into_iter()
        .filter(|a| a.kind() != "comment")
        .collect();
    if list.iter().any(|a| a.kind() == "spread_element") {
        return None;
    }
    Some(list.len() as u32)
}
