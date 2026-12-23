//! TypeScript extraction: one tree-sitter parse and two walks. The first records every declaration as a symbol and
//! binds its name in its lexical scope (with `var` and function hoisting, block scopes and the value, type and
//! namespace meanings); the second records every reference identifier at a covered node type as a site, whose
//! qualifier carries the name starts of the declarations its first name binds ([Qual]). Nothing inside a parse error
//! is recorded, and code nested deeper than [MAX_DEPTH] has no symbols or sites.

use super::{Qual, kind, role, vis};
use crate::index::{Extraction, parse};
use crate::model::{EdgeKind, Site, Span, Symbol};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

pub(super) const VALUE: u8 = 1;
pub(super) const TYPE: u8 = 2;
pub(super) const NS: u8 = 4;
const ALL: u8 = VALUE | TYPE | NS;

/// How deep the walks go; deeper code has no sites and no symbols, and marks its function scope as one where any
/// name may be declared (a `var` hoists out of it).
pub(crate) const MAX_DEPTH: u32 = 128;
/// The most names a member chain may have to be followed (`a.b.c`).
pub(crate) const MAX_CHAIN: usize = 16;
/// The most declarations of one name a lookup reports. A lookup that finds more keeps one more start, which tells
/// resolution the site is not proven.
pub(crate) const MAX_DECLS: usize = 64;
/// The attribute of a file's module symbol when an `ERROR` or missing node marked its file scope: no export of the module
/// is proven (owner decision 2026-12-17, F1).
pub(super) const ERROR_SCOPE: &str = "error_scope";
/// A pseudo start ending the declaration starts of a binding a lookup found through a marked scope (a `local` export
/// signature, a chain's or a `super:` attribute's starts): the binding is not proven. No name starts there.
pub(super) const DEEP_AT: u32 = u32::MAX;
const MERGE_OPAQUE: u8 = 0;
const MERGE_NS: u8 = 1;
const MERGE_ENUM: u8 = 2;
/// The bodies of `declare global` in one file: one symbol table, every declaration of it visible in the others.
const MERGE_GLOBAL: u8 = 3;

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

/// A group of namespace, enum or `declare global` bodies: (`MERGE_NS`, `MERGE_ENUM` or `MERGE_GLOBAL`, the scope of the
/// declarations, their name).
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
    /// The body of a namespace or module: what it declares is no local.
    module: bool,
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
    /// The body of the function whose parameters this scope holds, when a target below ES2020 may keep the body's
    /// declarations in scope in the parameters' initializers: a lookup that passes here finding one there is not
    /// proven.
    shadow: Option<usize>,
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
    /// Inside a function that declares a `this` parameter, looked up like a name.
    Param,
}

/// A signature that names a binding of the file, filled in once every declaration is known.
enum Pending {
    /// `local\t<start>` for an export of a local name.
    Export {
        sym: usize,
        name: String,
        scope: usize,
    },
    /// `super:<meanings>/<starts>/<chain>`, an attribute of a class or interface for each type it extends or
    /// implements (`super:*` for one that is not a name).
    Super {
        sym: usize,
        head: String,
        chain: String,
        scope: usize,
        ns: u8,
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
    /// The bodies of each namespace or enum declared by name: (merge kind, scope, name) → body scopes.
    merged: HashMap<(u8, usize, String), Vec<usize>>,
    /// The groups in [Ex::merged] with a body marked `deep`, computed once after `mark_error_scopes`.
    merged_deep: HashSet<(u8, usize, String)>,
    /// What each group of bodies in [Ex::merged] makes visible in the others, by name: (body scope, declaration).
    merged_decls: HashMap<MergeKey, HashMap<String, Vec<(usize, Decl)>>>,
    /// A declaration file (`.d.ts`), whose code is all ambient.
    dts: bool,
    /// The names of the file's import bindings, and the marks of the references to them a narrowing may change
    /// ([Ex::narrowing]) by binding start.
    import_names: HashSet<String>,
    narrowable: HashMap<u32, BTreeSet<String>>,
    /// An `ERROR` or missing node marked the file scope ([Ex::mark_error_scopes]).
    error_file: bool,
}

pub(super) fn extract(path: &str, text: &str, tsx: bool) -> Extraction {
    let lang = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    };
    let tree = parse(lang.into(), text, crate::settings::parse_timeout())?;
    let root = tree.root_node();
    let file = path.rsplit('/').next().unwrap_or(path);
    // a file with a top-level import or export is a module (tsc's `isAnExternalModuleIndicatorNode`, which leaves out
    // `export as namespace` and an alias `import a = N.b`, tree-sitter's `import_alias`); otherwise its top level is
    // the global scope
    let module = named(root).iter().any(|c| match c.kind() {
        "import_statement" => true,
        "export_statement" => {
            // the tokens after `export`, comments left out
            let mut cursor = c.walk();
            let tokens: Vec<&str> = c
                .children(&mut cursor)
                .filter(|n| !n.is_extra())
                .take(3)
                .map(|n| n.kind())
                .collect();
            tokens.get(1..3) != Some(&["as", "namespace"][..])
        }
        _ => false,
    });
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
        merged: HashMap::new(),
        merged_deep: HashSet::new(),
        merged_decls: HashMap::new(),
        dts: declaration_file(path),
        import_names: HashSet::new(),
        narrowable: HashMap::new(),
        error_file: false,
    };
    ex.opens.insert(root.id(), 0);
    ex.children1(root, 0, 0);
    ex.mark_error_scopes(root);
    if ex.error_file {
        ex.symbols[0].attributes.push(ERROR_SCOPE.into());
    }
    ex.index_merged();
    ex.fill_pending();
    ex.import_names = ex
        .symbols
        .iter()
        .filter(|s| matches!(s.kind.as_str(), kind::IMPORT | kind::IMPORT_ALIAS))
        .map(|s| s.name.clone())
        .collect();
    ex.walk2(root, 0, 0, This::Unknown);
    let narrowable = std::mem::take(&mut ex.narrowable);
    for s in &mut ex.symbols {
        if matches!(s.kind.as_str(), kind::IMPORT | kind::IMPORT_ALIAS)
            && let Some(m) = narrowable.get(&s.name_span.start)
        {
            s.attributes.extend(m.iter().cloned());
        }
    }
    // a `declare module` tree-sitter may misread (an escaped keyword, tsc 7.0.2 binding it with TS1260; a declaration
    // its error recovery drops; a comment inside `export as namespace`) is read by the lexer of unread files too: when
    // both read a script, the names either finds count; when they disagree on script against module, or the lexer
    // cannot tell, an ambient module of any name (`""`) does
    if super::packages::may_declare(text) {
        use super::packages::{Lexed, Source, lex};
        let source = if declaration_file(path) {
            Source::Declaration
        } else if tsx {
            Source::Jsx
        } else {
            Source::Script
        };
        let ambient = |name: String| Symbol {
            kind: kind::AMBIENT_MODULE.into(),
            name: name.clone(),
            qualified_name: name,
            name_span: Span { start: 0, end: 0 },
            item_span: span(root),
            signature: None,
            visibility: Some(vis::GLOBAL.into()),
            attributes: vec![],
            parent: None,
        };
        match lex(text, source) {
            Some(Lexed::Module) if module => {}
            Some(Lexed::Script(names)) if !module => {
                let found: HashSet<String> = ex
                    .symbols
                    .iter()
                    .filter(|s| s.kind == kind::AMBIENT_MODULE && s.parent.is_none())
                    .map(|s| s.name.clone())
                    .collect();
                let missed: BTreeSet<String> =
                    names.into_iter().filter(|n| !found.contains(n)).collect();
                ex.symbols.extend(missed.into_iter().map(ambient));
            }
            _ => ex.symbols.push(ambient(String::new())),
        }
    }
    Ok((ex.symbols, ex.sites))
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

/// The declaration starts of a lookup as a signature or attribute field, ending in [DEEP_AT] when it passed a marked scope.
fn starts(at: &[u32], deep: bool) -> String {
    let mut v: Vec<String> = at.iter().map(u32::to_string).collect();
    if deep {
        v.push(DEEP_AT.to_string());
    }
    v.join(",")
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
/// A statement's module specifier, with a tab and `with` added when import attributes (`with { … }`, `assert { … }`)
/// follow it: a `resolution-mode` attribute changes the conditions, so module resolution leaves it not proven.
fn module_spec(src: &str, n: Node) -> Option<String> {
    let s = field(n, "source")?;
    let mut spec = string_text(src, s);
    let mut c = n.walk();
    if n.children(&mut c)
        .skip_while(|k| k.id() != s.id())
        .skip(1)
        .any(|k| !matches!(k.kind(), ";" | "comment"))
    {
        spec.push_str("\twith");
    }
    Some(spec)
}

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

    /// Whether a scope or one around it is neither the file nor a namespace or module body.
    fn in_body(&self, mut s: usize) -> bool {
        while let Some(parent) = self.scopes[s].parent {
            if !self.scopes[s].module {
                return true;
            }
            s = parent;
        }
        false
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
        let mut attributes = attributes;
        // a variable of a function or block, at any depth below the module or a namespace
        if kind == kind::VARIABLE && self.in_body(scope) {
            attributes.push("local".to_string());
        }
        let exported = exported || self.scopes[scope].implicit;
        let v = self.visibility(scope, exported);
        let i = self.add_symbol(kind, text, span(name), item, None, v, attributes);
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

    /// Owner decisions of 2026-12-17 (F1): error recovery may drop or reshape declarations (an `ERROR` that ends in a
    /// `let` hides it), so a lookup that passes a scope holding an `ERROR` or missing node is not proven. The scopes
    /// are the one the node is in (the innermost opened by an ancestor), the nearest statement-list scope above it (a
    /// block, function body or the file: the recovery may swallow the next statement of that list, as an arrow body's
    /// `ERROR` does), and the function or module scope a `var` of either would hoist to ([Ex::mark_deep]); a sibling
    /// scope's `ERROR` does not reach a lookup that stays out of those scopes.
    fn mark_error_scopes(&mut self, root: Node) {
        if !root.has_error() {
            return;
        }
        // an explicit stack: the tree may be as deep as the parse allows, and only nodes with an error below are entered
        let mut stack = vec![(root, 0usize, 0usize)];
        while let Some((n, sc, st)) = stack.pop() {
            let opened = self.opens.get(&n.id()).copied();
            let sc = opened.unwrap_or(sc);
            let st = match opened {
                Some(o) if matches!(n.kind(), "program" | "statement_block" | "switch_body") => o,
                _ => st,
            };
            let mut cursor = n.walk();
            for c in n.children(&mut cursor) {
                if c.is_error() || c.is_missing() {
                    for s in [sc, st] {
                        // a module whose file scope is marked proves no export (`error_scope` on its symbol)
                        self.error_file |= s == 0 || self.hoist_scope(s) == 0;
                        self.mark_deep(s);
                    }
                } else if c.has_error() {
                    stack.push((c, sc, st));
                }
            }
        }
    }

    // ---- pass 1: declarations

    fn children1(&mut self, n: Node, sc: usize, depth: u32) {
        for c in named(n) {
            self.walk1(c, sc, depth + 1);
        }
    }

    fn walk1(&mut self, n: Node, sc: usize, depth: u32) {
        if depth > crate::settings::get().graph.typescript.extract_depth {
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
                    self.declare(fs, p, kind::PARAMETER, p, false, vec![]);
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
                let sym =
                    field(n, "name").map(|nm| self.declare(sc, nm, kind::INTERFACE, n, ex, vec![]));
                let ts = self.open(n, sc, false);
                if let Some(i) = sym {
                    self.heritage(i, n, ts);
                }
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
                let sym =
                    field(n, "name").map(|nm| self.declare(sc, nm, kind::TYPE, n, ex, vec![]));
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
                    self.scopes[gs].module = true;
                    self.scopes[gs].global = true;
                    self.merge_global(gs);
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
                    attrs.extend(plain_fn(field(decl, "type"), field(decl, "value")));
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
                                prop = Some(self.add_symbol(
                                    kind::PROPERTY,
                                    t,
                                    span(k),
                                    c,
                                    None,
                                    None,
                                    vec![],
                                ));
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
            _ => self.children1(n, sc, d),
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

    /// Registers a `declare global` body with the other such bodies of the file.
    fn merge_global(&mut self, body: usize) {
        let key = (MERGE_GLOBAL, 0, String::new());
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
    /// its function declarations are. Parameters with `?.`, `??` or object rest keep the body's declarations in
    /// scope in the initializers when the compile target is below ES2020 (ES2017 for object rest), which is not read.
    fn body(&mut self, body: Node, fs: usize, d: u32) {
        let bs = self.open(body, fs, true);
        self.children1(body, bs, d + 1);
        if body
            .parent()
            .and_then(|f| field(f, "parameters"))
            .is_some_and(|ps| scope_change(ps, 0))
        {
            self.scopes[fs].shadow = Some(bs);
        }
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
                    if matches!(c.kind(), "identifier" | "this") {
                        let i = self.declare(fs, c, kind::PARAMETER, p, false, attrs.clone());
                        self.typed(i, field(p, "type"), None, fs);
                        if holds_object(self.src, field(p, "type"), None) {
                            typed_param = Some(i);
                        }
                    } else {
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
        if d > crate::settings::get().graph.typescript.extract_depth {
            self.mark_deep(sc);
            return;
        }
        if p.is_error() || p.is_missing() {
            return;
        }
        match p.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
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

    /// A class's or interface's heritage: every type it extends or implements, an attribute
    /// `super:<meanings>/<starts>/<chain>` (`super:*` for one that is not a name), and for a class the class it
    /// extends, followed by `this` lookups (signature `extends\t<starts>\t<chain>`).
    fn heritage(&mut self, sym: usize, n: Node, cs: usize) {
        let mut types = vec![];
        for h in named(n) {
            match h.kind() {
                "class_heritage" => {
                    for c in named(h) {
                        match c.kind() {
                            "extends_clause" => types.extend(field(c, "value").map(|v| (v, true))),
                            "implements_clause" => {
                                types.extend(named(c).into_iter().map(|t| (t, false)))
                            }
                            _ => {}
                        }
                    }
                }
                "extends_type_clause" => types.extend(named(h).into_iter().map(|t| (t, false))),
                _ => {}
            }
        }
        for (t, extends) in types {
            let t = if t.kind() == "generic_type" {
                field(t, "name").unwrap_or(t)
            } else {
                t
            };
            let chain: String = self
                .text(t)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let name = matches!(
                t.kind(),
                "identifier" | "member_expression" | "type_identifier" | "nested_type_identifier"
            ) && chain.split('.').all(|s| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c == '_' || c == '$' || c.is_alphanumeric())
            });
            if !name {
                self.symbols[sym].attributes.push("super:*".into());
                continue;
            }
            let head = chain.split('.').next().unwrap_or("").to_string();
            let ns = match (extends, chain.contains('.')) {
                (true, _) => VALUE | NS,
                (false, true) => NS,
                (false, false) => TYPE,
            };
            if extends {
                self.pending.push(Pending::Chain {
                    sym,
                    head: head.clone(),
                    chain: chain.clone(),
                    scope: cs,
                    prefix: "extends\t",
                    ns,
                });
            }
            self.pending.push(Pending::Super {
                sym,
                head,
                chain,
                scope: cs,
                ns,
            });
        }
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
        if d > crate::settings::get().graph.typescript.extract_depth {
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
            attrs.extend(plain_fn(field(m, "type"), field(m, "value")));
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
                self.scopes[ms].module = true;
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
                self.scopes[gs].module = true;
                self.scopes[gs].global = true;
                self.merge_global(gs);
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
                self.scopes[ns].module = true;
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
                self.scopes[ns].module = true;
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
        let spec = module_spec(self.src, n).unwrap_or_default();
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
        let source = module_spec(self.src, n);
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
            let own: Vec<&Decl> = scope
                .decls
                .get(name)
                .into_iter()
                .flatten()
                .filter(|d| d.ns & ns != 0)
                .take(crate::settings::get().graph.typescript.max_declarations + 1)
                .collect();
            if !own.is_empty() {
                let mut found: Vec<u32> = own.iter().map(|d| d.at).collect();
                if let Some(key) = &scope.merge {
                    // the TypeScript library may declare the name a `declare global` body declares too
                    deep |= key.0 == MERGE_GLOBAL;
                    // a namespace of this body is also declared in the other bodies of the group, and tsc answers all
                    if own.iter().any(|d| d.ns & NS != 0) {
                        found.extend(
                            self.merged_decls
                                .get(key)
                                .and_then(|m| m.get(name))
                                .into_iter()
                                .flatten()
                                .filter(|(j, d)| *j != i && d.ns & ns & NS != 0)
                                .map(|(_, d)| d.at)
                                .take(crate::settings::get().graph.typescript.max_declarations + 1),
                        );
                    }
                }
                return (found, false, deep);
            }
            if let Some(b) = scope.shadow
                && self.scopes[b]
                    .decls
                    .get(name)
                    .is_some_and(|ds| ds.iter().any(|d| d.ns & ns != 0))
            {
                deep = true;
            }
            if let Some(key) = &scope.merge {
                // an `ERROR` in any body of the group may have swallowed or reshaped a declaration this lookup reads
                deep |= self.merged_deep.contains(key);
                // the other declarations' exports (namespaces) or members (enums)
                let found: Vec<u32> = self
                    .merged_decls
                    .get(key)
                    .and_then(|m| m.get(name))
                    .into_iter()
                    .flatten()
                    .filter(|(j, d)| *j != i && d.ns & ns != 0)
                    .map(|(_, d)| d.at)
                    .take(crate::settings::get().graph.typescript.max_declarations + 1)
                    .collect();
                if !found.is_empty() {
                    // the TypeScript library may declare the name a `declare global` body declares too
                    return (found, false, deep || key.0 == MERGE_GLOBAL);
                }
                // other files may add to a body declared in the global scope or inside `declare module` or
                // `namespace A.B`
                deep |= key.0 == MERGE_OPAQUE || self.in_opaque(key.1);
            }
            s = scope.parent;
        }
        (vec![], true, deep)
    }

    /// Indexes once what each group of namespace, enum or `declare global` bodies makes visible in the others: the
    /// exports of a namespace body, every member of an enum body, every declaration of a `declare global` body.
    fn index_merged(&mut self) {
        for (key, bodies) in &self.merged {
            if bodies.iter().any(|&j| self.scopes[j].deep) {
                self.merged_deep.insert(key.clone());
            }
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
                    let (at, _, deep) = self.lookup(scope, &name, ALL);
                    self.symbols[sym].signature = Some(format!("local\t{}", starts(&at, deep)));
                }
                Pending::Super {
                    sym,
                    head,
                    chain,
                    scope,
                    ns,
                } => {
                    let (at, _, deep) = self.lookup(scope, &head, ns);
                    self.symbols[sym]
                        .attributes
                        .push(format!("super:{ns}/{}/{chain}", starts(&at, deep)));
                }
                Pending::Chain {
                    sym,
                    head,
                    chain,
                    scope,
                    prefix,
                    ns,
                } => {
                    let (at, _, deep) = self.lookup(scope, &head, ns);
                    self.symbols[sym].signature =
                        Some(format!("{prefix}{}\t{chain}", starts(&at, deep)));
                }
            }
        }
    }

    // ---- pass 2: sites

    fn walk2(&mut self, n: Node, sc: usize, depth: u32, this: This) {
        if depth > crate::settings::get().graph.typescript.extract_depth
            || n.is_error()
            || n.is_missing()
        {
            return;
        }
        let sc = self.opens.get(&n.id()).copied().unwrap_or(sc);
        let mut this = this;
        match n.kind() {
            "class_declaration" | "abstract_class_declaration" | "class" => {
                // only the members' bodies and initializers see the class as `this`; its heritage clauses, its
                // decorators, those of its members and their parameters, and computed member names see the enclosing
                // `this`
                let class = field(n, "name").map(|x| x.start_byte() as u32);
                for k in named(n) {
                    if k.kind() != "class_body" {
                        self.walk2(k, sc, depth + 1, this);
                        continue;
                    }
                    let bsc = self.opens.get(&k.id()).copied().unwrap_or(sc);
                    for m in named(k) {
                        if m.kind() == "decorator" {
                            self.walk2(m, bsc, depth + 2, this);
                            continue;
                        }
                        if !matches!(
                            m.kind(),
                            "method_definition" | "public_field_definition" | "class_static_block"
                        ) {
                            self.walk2(m, bsc, depth + 2, This::Class(class, false));
                            continue;
                        }
                        let stat = m.kind() == "class_static_block" || has_token(m, "static");
                        let inner = if this_parameter(m) {
                            This::Param
                        } else {
                            This::Class(class, stat)
                        };
                        let msc = self.opens.get(&m.id()).copied().unwrap_or(bsc);
                        for c in named(m) {
                            let outer = c.kind() == "decorator"
                                || (c.kind() == "computed_property_name"
                                    && field(m, "name").is_some_and(|x| x.id() == c.id()));
                            if outer {
                                self.walk2(c, bsc, depth + 3, this);
                            } else if c.kind() == "formal_parameters" {
                                // parameter decorators also see the enclosing `this`
                                for p in named(c) {
                                    for x in named(p) {
                                        if x.kind() == "decorator" {
                                            self.walk2(x, bsc, depth + 5, this);
                                        } else {
                                            self.walk2(x, msc, depth + 5, inner);
                                        }
                                    }
                                }
                            } else {
                                self.walk2(c, msc, depth + 3, inner);
                            }
                        }
                    }
                }
                return;
            }
            "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "function_signature"
            | "method_definition" => {
                // a method outside a class (an object literal's)
                this = if this_parameter(n) {
                    This::Param
                } else {
                    This::Unknown
                };
            }
            "public_field_definition" | "class_static_block" => this = This::Unknown,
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

    /// Marks a reference to an import binding that a narrowing may change (tsc narrows an alias like a variable, but
    /// not a class, namespace or enum declared in the file, nor a member chain such as `ns.N`): `narrowable` for any
    /// reference but the object of a member access, a callee and the value of `import X = …`, and `guard_call:<m>`
    /// for a call `x.m(…)`, which narrows `x` when `m` returns `this is` or `asserts this`.
    fn narrowing(&mut self, n: Node, sc: usize) {
        let name = self.text(n);
        if !self.import_names.contains(name) {
            return;
        }
        let Some(p) = n.parent() else { return };
        let mark = if p.kind() == "member_expression" && in_field(p, "object", n) {
            match (p.parent(), field(p, "property")) {
                (Some(c), Some(m))
                    if c.kind() == "call_expression" && in_field(c, "function", p) =>
                {
                    format!("guard_call:{}", self.text(m))
                }
                _ => return,
            }
        } else if matches!(
            p.kind(),
            "nested_identifier" | "nested_type_identifier" | "import_alias"
        ) || (matches!(p.kind(), "call_expression" | "new_expression")
            // calling or constructing a reference never narrows it
            && (in_field(p, "function", n) || in_field(p, "constructor", n)))
        {
            return;
        } else {
            "narrowable".to_string()
        };
        let name = name.to_string();
        for at in self.lookup(sc, &name, VALUE | NS).0 {
            self.narrowable.entry(at).or_default().insert(mark.clone());
        }
    }

    fn site(&mut self, n: Node, role: &str, q: Qual) {
        let q = Qual {
            args: call_args(n),
            call_like: call_like(n),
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
        if matches!(n.kind(), "identifier" | "shorthand_property_identifier") {
            self.narrowing(n, sc);
        }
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
                        (Some(p), Some(o))
                            if segs.len()
                                < crate::settings::get()
                                    .graph
                                    .typescript
                                    .receiver_chain_segments =>
                        {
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
                        This::Param => {
                            segs.push("this".into());
                            let (at, global, deep) = self.lookup(sc, "this", VALUE);
                            q.at = at;
                            q.global = global;
                            q.deep = deep;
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
                    // tsc does not count trailing parameters whose type may accept `void`
                    if field(p, "value").is_none() && !may_be_void(src, field(p, "type"), 0) {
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
    if field(n, "return_type").is_some_and(|rt| this_predicate(rt, 0)) {
        out.push("this_guard".into());
    }
    out
}

/// Whether a parameter's type may accept `void`: none, `void`, `undefined`, `unknown`, `any`, or a named type
/// (a type parameter or an alias may be `void`); not a union or intersection of types that cannot.
fn may_be_void(src: &str, t: Option<Node>, depth: u32) -> bool {
    let Some(t) = t else { return true };
    if depth > crate::settings::get().graph.typescript.extract_depth {
        return true;
    }
    match t.kind() {
        "type_annotation" | "parenthesized_type" | "union_type" | "intersection_type" => named(t)
            .into_iter()
            .any(|c| may_be_void(src, Some(c), depth + 1)),
        "predefined_type" | "literal_type" => matches!(
            src.get(t.byte_range()),
            None | Some("void" | "undefined" | "unknown" | "any")
        ),
        "object_type"
        | "array_type"
        | "tuple_type"
        | "function_type"
        | "constructor_type"
        | "template_literal_type"
        | "readonly_type" => false,
        _ => true,
    }
}

/// Whether a type has a `this is` or `asserts this` predicate (past the depth bound: may have).
fn this_predicate(n: Node, depth: u32) -> bool {
    depth > crate::settings::get().graph.typescript.extract_depth
        || (n.kind() == "this"
            && n.parent()
                .is_some_and(|p| matches!(p.kind(), "type_predicate" | "asserts")))
        || named(n).into_iter().any(|c| this_predicate(c, depth + 1))
}

/// `plain_fn` for a variable or property without a type whose value is a function without a `this` predicate: a
/// call of it narrows nothing.
fn plain_fn(ty: Option<Node>, value: Option<Node>) -> Option<String> {
    let v = value?;
    (ty.is_none()
        && matches!(
            v.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        )
        && !field(v, "return_type").is_some_and(|rt| this_predicate(rt, 0)))
    .then(|| "plain_fn".to_string())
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

/// Whether parameters use `?.`, `??` or object rest, which below ES2020 (ES2017) keep the function body's
/// declarations in scope in their initializers (TypeScript's `requiresScopeChange`).
fn scope_change(n: Node, depth: u32) -> bool {
    depth > crate::settings::get().graph.typescript.extract_depth
        || n.kind() == "optional_chain"
        || (matches!(
            n.kind(),
            "binary_expression" | "augmented_assignment_expression"
        ) && (has_token(n, "??") || has_token(n, "??=")))
        || (n.kind() == "object_pattern" && named(n).iter().any(|c| c.kind() == "rest_pattern"))
        || named(n).into_iter().any(|c| scope_change(c, depth + 1))
}

/// Whether a function or method declares a `this` parameter.
fn this_parameter(n: Node) -> bool {
    field(n, "parameters").is_some_and(|ps| {
        named(ps)
            .iter()
            .any(|p| field(*p, "pattern").is_some_and(|x| x.kind() == "this"))
    })
}

/// The number of arguments of the call or `new` whose callee ends in this name; none for a spread argument.
/// Whether a name is a decorator (`@d`, `@ns.d`) or a JSX tag name (`<C>`, `<ns.C />`, `</C>`).
fn call_like(n: Node) -> bool {
    let mut cur = n;
    if let Some(p) = cur.parent()
        && matches!(p.kind(), "member_expression" | "nested_identifier")
        && in_field(p, "property", cur)
    {
        cur = p;
    }
    cur.parent().is_some_and(|p| {
        p.kind() == "decorator"
            || (matches!(
                p.kind(),
                "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
            ) && in_field(p, "name", cur))
    })
}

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
