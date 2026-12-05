//! TypeScript goldens (spec, "Oracle contract"): `tsc --lsp --stdio` (TypeScript 7) answers
//! `textDocument/definition` at every identifier of a fetched corpus at a covered node type; the answers become the
//! compact golden lines of [`crate::golden::render_compact`], with UTF-8 byte offsets in the BOM-less file text.
//!
//! Rules (also in docs/development.md, "Corpora and oracles"):
//! - Files: every `.ts`, `.mts`, `.cts` and `.tsx` file of the tree, declaration files included, parsed with
//!   tree-sitter-typescript (TSX grammar for `.tsx`). Sites: every node of a `[typescript]` site type of
//!   eval/kinds.toml that the table classifies, asked at its first character after the file is opened.
//! - A site whose answer includes its own span is a declaration (a name being declared, one of several merged
//!   declarations or overloads): it is dropped and counted.
//! - A target under the corpus root gives its path and name span: a `LocationLink`'s `targetSelectionRange`, or a
//!   `Location`'s `range`. Any other target (TypeScript's `lib.*.d.ts`) makes the edge `external`. An empty answer
//!   is a "none" edge: no targets, not external. A site with several definitions (a shorthand property, merged
//!   declarations, a call through a value alias, a class and its constructor) keeps them all. Module answers, imports
//!   tsc cannot follow and targets without a name token are handled as [`targets`] and [`edge`] say.
//! - tsc runs on the fetched tree in place without `PATH`; the caller re-checks the tree digest afterwards.
//! - `method_call` is false: no `[typescript]` rule sets it (A1 excludes only Rust method calls).
//! - Positions are UTF-16 code units in lines split at `\n`, `\r\n` and `\r`; a position past its line or inside a
//!   character fails the run.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::golden::{Edge, Span};
use crate::kinds::Lang;

/// A file's BOM-less text and the byte offset of each line start.
pub struct Text {
    pub text: String,
    lines: Vec<usize>,
}

impl Text {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let text = String::from_utf8(
            bytes
                .strip_prefix(b"\xEF\xBB\xBF")
                .unwrap_or(bytes)
                .to_vec(),
        )?;
        let b = text.as_bytes();
        let lines = std::iter::once(0)
            .chain((0..b.len()).filter_map(|i| {
                let end = b[i] == b'\n' || (b[i] == b'\r' && b.get(i + 1) != Some(&b'\n'));
                end.then_some(i + 1)
            }))
            .collect();
        Ok(Self { text, lines })
    }

    /// The LSP position (line, UTF-16 column) of a byte offset at a character boundary.
    pub fn position(&self, at: usize) -> (usize, usize) {
        let line = self.lines.partition_point(|&s| s <= at) - 1;
        let col = self.text[self.lines[line]..at].encode_utf16().count();
        (line, col)
    }

    /// The byte offset of an LSP position; fails past the line or inside a character.
    pub fn offset(&self, pos: &Value) -> Result<usize> {
        let (line, col) = (
            pos["line"].as_u64().context("a position without a line")? as usize,
            pos["character"]
                .as_u64()
                .context("a position without a character")? as usize,
        );
        let start = *self
            .lines
            .get(line)
            .with_context(|| format!("line {line} is past the end"))?;
        let end = self.lines.get(line + 1).copied().unwrap_or(self.text.len());
        let mut units = 0;
        for (i, c) in self.text[start..end].char_indices() {
            if units == col {
                return Ok(start + i);
            }
            units += c.len_utf16();
            if units > col {
                bail!("{line}:{col} is inside a character");
            }
        }
        if units == col {
            return Ok(end);
        }
        bail!("{line}:{col} is past the end of its line")
    }
}

/// The files of a tree, relative with `/`, sorted.
pub fn files(root: &Path) -> Result<Vec<String>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("a name in {} is not UTF-8", dir.display()))?;
            let rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if e.file_type()?.is_dir() {
                walk(&e.path(), &rel, out)?;
            } else {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = vec![];
    walk(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

pub fn is_typescript(path: &str) -> bool {
    [".ts", ".mts", ".cts", ".tsx"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// A corpus file: its text, and its tree when it is a TypeScript file.
pub struct File {
    pub text: Text,
    pub tree: Option<tree_sitter::Tree>,
}

/// The files of a corpus, read and parsed on first use; paths are matched without regard to case, as Windows does.
pub struct Corpus<'a> {
    kinds: &'a Lang,
    /// Targets without a name token, by the node type tsc's span covers (kept as tsc gives them).
    pub nameless: BTreeMap<String, usize>,
    root: PathBuf,
    /// The root as a lower-case path with `/`, ending in `/`.
    key: String,
    names: BTreeMap<String, String>,
    files: BTreeMap<String, File>,
    ts: tree_sitter::Parser,
    tsx: tree_sitter::Parser,
}

impl<'a> Corpus<'a> {
    pub fn new(root: &Path, files: &[String], kinds: &'a Lang) -> Result<Self> {
        let mut key = root.to_string_lossy().replace('\\', "/").to_lowercase();
        if let Some(k) = key.strip_prefix("//?/") {
            key = k.to_owned();
        }
        if !key.ends_with('/') {
            key.push('/');
        }
        let (mut ts, mut tsx) = (tree_sitter::Parser::new(), tree_sitter::Parser::new());
        ts.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())?;
        tsx.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())?;
        Ok(Self {
            kinds,
            nameless: BTreeMap::new(),
            root: root.to_owned(),
            key,
            names: files
                .iter()
                .map(|f| (f.to_lowercase(), f.clone()))
                .collect(),
            files: BTreeMap::new(),
            ts,
            tsx,
        })
    }

    pub fn get(&mut self, rel: &str) -> Result<&File> {
        if !self.files.contains_key(rel) {
            let bytes =
                std::fs::read(self.root.join(rel)).with_context(|| format!("reading {rel}"))?;
            let text = Text::new(&bytes).with_context(|| format!("decoding {rel}"))?;
            let tree = if is_typescript(rel) {
                let parser = if rel.ends_with(".tsx") {
                    &mut self.tsx
                } else {
                    &mut self.ts
                };
                Some(
                    parser
                        .parse(&text.text, None)
                        .with_context(|| format!("parsing {rel}"))?,
                )
            } else {
                None
            };
            self.files.insert(rel.to_owned(), File { text, tree });
        }
        Ok(&self.files[rel])
    }

    /// The corpus path of a `file:` URI, or `None` for a URI outside the corpus.
    fn corpus_path(&self, uri: &str) -> Result<Option<String>> {
        let Some(rel) = self.relative(uri)? else {
            return Ok(None);
        };
        self.names
            .get(&rel)
            .cloned()
            .map(Some)
            .with_context(|| format!("{uri} is under the corpus root but not one of its files"))
    }

    /// The lower-case path under the corpus root of a `file:` URI, whether or not a file has it.
    fn relative(&self, uri: &str) -> Result<Option<String>> {
        let Some(path) = uri.strip_prefix("file://") else {
            return Ok(None);
        };
        let lower = String::from_utf8(percent_decode(path)?)?.to_lowercase();
        // `/c:/x` on Windows
        let lower = lower
            .strip_prefix('/')
            .filter(|p| p.get(1..2) == Some(":"))
            .unwrap_or(&lower);
        Ok(lower.strip_prefix(&self.key).map(str::to_owned))
    }

    pub fn uri(&self, rel: &str) -> String {
        let path = self.root.join(rel).to_string_lossy().replace('\\', "/");
        let path = path.strip_prefix("//?/").unwrap_or(&path);
        let mut out = String::from("file://");
        if !path.starts_with('/') {
            out.push('/');
        }
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
                out.push(b as char);
            } else {
                out += &format!("%{b:02X}");
            }
        }
        out
    }
}

fn percent_decode(s: &str) -> Result<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3).context("a truncated percent escape")?;
            out.push(u8::from_str_radix(hex, 16)?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Ok(out)
}

/// The targets of a definition answer: the name spans of its definitions in the corpus, and whether any definition
/// is outside it. tsc answers a module (a namespace import, `import x = require(…)`, `export * as ns`) with its file
/// from the first statement to the end; that becomes the empty span at the start of the file, the name span of a
/// nameless module (docs/architecture.md §3); so does a whole JSON file. A target that is not a name becomes a name as
/// [`name_span`] says, or is kept and counted by node type in [`Corpus::nameless`].
///
/// A target that is a name bound by an import (tsc answers a shorthand property `{ x }` with the import binding of `x`,
/// and an import it cannot follow with the binding itself), or a name exported without a module whose local is an import
/// binding ([`exported_binding`], which tsc answers with itself), is asked again with `ask`, the definition request at
/// that binding, and replaced by that answer; a binding answering one already asked is not followed again, and following
/// more than [`FOLLOW`] bindings in a row fails. A binding answering only outside the corpus is an outside definition.
/// One that tsc cannot follow (it answers itself or nothing) is outside when its module does not resolve in the corpus
/// or re-exports the name from one that does not, and adds nothing ("none") when the module resolves but has no such
/// export ([`unfollowed_outside`]).
pub fn targets(answer: &Value, corpus: &mut Corpus, ask: &mut Ask) -> Result<(Vec<Span>, bool)> {
    follow(answer, corpus, ask, &[])
}

/// A definition request: its parameters, and tsc's answer.
pub type Ask<'a> = dyn FnMut(Value) -> Result<Value> + 'a;

/// How many import bindings [`targets`] follows in a row before it fails.
pub const FOLLOW: usize = 4;

/// What a target location is: a span (with the node type of a target without a name token), or an import binding.
enum Located {
    Span(usize, usize, Option<String>),
    Binding(Span, (usize, usize)),
}

fn follow(
    answer: &Value,
    corpus: &mut Corpus,
    ask: &mut Ask,
    seen: &[Span],
) -> Result<(Vec<Span>, bool)> {
    let kinds = corpus.kinds;
    let items: Vec<&Value> = match answer {
        Value::Null => vec![],
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![answer],
        _ => bail!("an unexpected definition answer: {answer}"),
    };
    let mut spans = vec![];
    let mut external = false;
    for it in items {
        let (uri, range) = match it.get("targetUri") {
            Some(uri) => (uri, &it["targetSelectionRange"]),
            None => (&it["uri"], &it["range"]),
        };
        let uri = uri
            .as_str()
            .with_context(|| format!("a location without a URI: {it}"))?;
        let Some(path) = corpus.corpus_path(uri)? else {
            external = true;
            continue;
        };
        let located = {
            let f = corpus.get(&path)?;
            let at = |p: &Value| {
                f.text
                    .offset(p)
                    .with_context(|| format!("a target in {path}"))
            };
            let (start, end) = (at(&range["start"])?, at(&range["end"])?);
            let text = &f.text.text;
            let first = match &f.tree {
                Some(tree) => first_statement(tree),
                None => text.len() - text.trim_start().len(),
            };
            // a name in an import, or in an `export { x }` of an import binding (tsc answers it with itself): the
            // import binding to ask at
            let binding = match &f.tree {
                Some(tree) if in_import(tree, start, end) => Some(start..end),
                Some(tree) => exported_binding(tree, text, start, end),
                None => None,
            };
            match &f.tree {
                _ if end == text.len() && start == first => Located::Span(0, 0, None),
                _ if let Some(b) = binding => Located::Binding(
                    Span {
                        path: path.clone(),
                        start: b.start,
                        end: b.end,
                    },
                    f.text.position(b.start),
                ),
                Some(tree) => {
                    let (start, end, nameless) = name_span(tree, text, start, end, kinds);
                    Located::Span(start, end, nameless)
                }
                None => Located::Span(
                    start,
                    end,
                    Some(format!("a .{} file", path.rsplit('.').next().unwrap_or(""))),
                ),
            }
        };
        let (start, end, nameless) = match located {
            Located::Span(start, end, nameless) => (start, end, nameless),
            Located::Binding(binding, (line, character)) => {
                // a binding that answers itself (or one before it): nothing to follow
                if seen.contains(&binding) {
                    continue;
                }
                if seen.len() >= FOLLOW {
                    bail!(
                        "import bindings answer each other past {FOLLOW} steps at {}:{}",
                        binding.path,
                        binding.start
                    );
                }
                let next = ask(json!({
                    "textDocument": {"uri": corpus.uri(&binding.path)},
                    "position": {"line": line, "character": character},
                }))?;
                let mut seen = seen.to_vec();
                seen.push(binding);
                let (found, outside) = follow(&next, corpus, ask, &seen)?;
                if found.is_empty() && !outside {
                    // tsc cannot follow the binding: outside the corpus unless its module resolves there, when the
                    // export is missing ("none")
                    let binding = seen.last().context("no binding")?;
                    external |= unfollowed_outside(binding, corpus, ask)? != Some(false);
                }
                external |= outside;
                spans.extend(found);
                continue;
            }
        };
        if let Some(n) = nameless {
            *corpus.nameless.entry(n).or_default() += 1;
        }
        spans.push(Span { path, start, end });
    }
    spans.sort();
    spans.dedup();
    Ok((spans, external))
}

/// Where a file's first statement starts (its length when it has none): where tsc's span of the file starts.
fn first_statement(tree: &tree_sitter::Tree) -> usize {
    let root = tree.root_node();
    let mut c = root.walk();
    root.children(&mut c)
        .find(|n| !matches!(n.kind(), "comment" | "hash_bang_line"))
        .map_or(root.end_byte(), |n| n.start_byte())
}

/// The name span of the definition tsc answers with `start..end`: the span itself when it is a name, the `name` of the
/// declaration it covers (a constructor; tsc's span may include a final `;`), or the name a function or class
/// expression is assigned to (a variable, property or field). Otherwise the span is kept, with the node type it covers.
fn name_span(
    tree: &tree_sitter::Tree,
    text: &str,
    start: usize,
    end: usize,
    kinds: &Lang,
) -> (usize, usize, Option<String>) {
    let fits = |n: &tree_sitter::Node| {
        n.is_named()
            && (n.end_byte() == end
                || (n.end_byte() + 1 == end && text.as_bytes()[n.end_byte()] == b';'))
    };
    // the named nodes that start at `start` and fit, innermost first
    let mut node = tree
        .root_node()
        .descendant_for_byte_range(start, end.min(start + 1));
    let mut fitting = vec![];
    while let Some(n) = node {
        if n.start_byte() != start || n.end_byte() > end {
            break;
        }
        if fits(&n) {
            fitting.push(n);
        }
        node = n.parent();
    }
    let (Some(inner), Some(&n)) = (fitting.first(), fitting.last()) else {
        return (start, end, Some("no node".to_owned()));
    };
    // a name token: an identifier of any kind (a parameter, a destructuring pattern)
    if inner.end_byte() == end
        && inner.named_child_count() == 0
        && inner.kind().contains("identifier")
    {
        return (start, end, None);
    }
    let assigned = || {
        let p = n.parent()?;
        let (field, name) = match p.kind() {
            "variable_declarator" => ("value", p.child_by_field_name("name")?),
            "pair" => ("value", p.child_by_field_name("key")?),
            "public_field_definition" => ("value", p.child_by_field_name("name")?),
            "assignment_expression" => {
                let left = p.child_by_field_name("left")?;
                let name = left.child_by_field_name("property").unwrap_or(left);
                ("right", name)
            }
            _ => return None,
        };
        let is_value = p
            .child_by_field_name(field)
            .is_some_and(|v| v.id() == n.id());
        (is_value && kinds.is_site(name.kind())).then_some(name)
    };
    let name = match n.kind() {
        "arrow_function" | "function_expression" | "class" => assigned(),
        _ => n.child_by_field_name("name"),
    };
    match name {
        Some(m) => (m.start_byte(), m.end_byte(), None),
        None => (start, end, Some(n.kind().to_owned())),
    }
}

/// The in-corpus targets of an answer.
fn targets_of(answer: &Value, corpus: &mut Corpus, ask: &mut Ask) -> Result<Vec<Span>> {
    Ok(targets(answer, corpus, ask)?.0)
}

/// Where to ask tsc whether the module of the import or re-export around the node at `start..end` resolves: inside
/// its module string (`true`), or at the first name of the value of an `import X = a.b` alias (`false`).
fn module_probe(tree: &tree_sitter::Tree, start: usize, end: usize) -> Option<(usize, bool)> {
    let mut node = tree
        .root_node()
        .named_descendant_for_byte_range(start, end)
        .filter(|n| n.start_byte() == start && n.end_byte() == end);
    while let Some(n) = node {
        match n.kind() {
            "import_statement" => {
                let mut c = n.walk();
                let source = n.child_by_field_name("source").or_else(|| {
                    n.named_children(&mut c)
                        .find(|ch| ch.kind() == "import_require_clause")
                        .and_then(|r| r.child_by_field_name("source"))
                })?;
                return Some((source.start_byte() + 1, true));
            }
            "export_statement" => {
                return n
                    .child_by_field_name("source")
                    .map(|s| (s.start_byte() + 1, true));
            }
            "import_alias" => {
                let mut v = n.named_child(1)?;
                while v.kind() != "identifier" {
                    v = v.named_child(0)?;
                }
                return Some((v.start_byte(), false));
            }
            _ => {}
        }
        node = n.parent();
    }
    None
}

/// Whether the node at exactly `start..end` is inside an import declaration.
fn in_import(tree: &tree_sitter::Tree, start: usize, end: usize) -> bool {
    let mut node = tree
        .root_node()
        .named_descendant_for_byte_range(start, end)
        .filter(|n| n.start_byte() == start && n.end_byte() == end);
    while let Some(n) = node {
        if matches!(n.kind(), "import_statement" | "import_alias") {
            return true;
        }
        node = n.parent();
    }
    false
}

/// What the module of an import or `export … from` resolves to in the corpus.
enum Module {
    /// Nothing in the corpus: a package, since nothing is installed, a missing file, a file that is no TypeScript, or
    /// a module only declared (`declare module "x"`) in the corpus, which may augment one outside it.
    Outside,
    /// The corpus files it is (none for `import X = a.b`, whose value resolves to corpus definitions).
    Corpus(Vec<String>),
}

/// The module of the import or `export … from` around `span`, asked inside its module string (for `import X = a.b`,
/// at `a`, following import bindings); `None` outside imports and re-exports.
fn module(span: &Span, corpus: &mut Corpus, ask: &mut Ask) -> Result<Option<Module>> {
    let f = corpus.get(&span.path)?;
    let Some(((line, character), is_string)) = f
        .tree
        .as_ref()
        .and_then(|t| module_probe(t, span.start, span.end))
        .map(|(at, is_string)| (f.text.position(at), is_string))
    else {
        return Ok(None);
    };
    let answer = ask(json!({
        "textDocument": {"uri": corpus.uri(&span.path)},
        "position": {"line": line, "character": character},
    }))?;
    if !is_string {
        let resolves = !targets_of(&answer, corpus, ask)?.is_empty();
        return Ok(Some(if resolves {
            Module::Corpus(vec![])
        } else {
            Module::Outside
        }));
    }
    let items = match &answer {
        Value::Array(a) => a.clone(),
        Value::Null => vec![],
        other => vec![other.clone()],
    };
    let mut files = vec![];
    for it in &items {
        let (uri, range) = match it.get("targetUri") {
            Some(uri) => (uri, &it["targetSelectionRange"]),
            None => (&it["uri"], &it["range"]),
        };
        // tsc answers a module file with its start (an import) or the whole file (an `export … from`); a
        // `declare module` with its name
        let start = json!({"line": 0, "character": 0});
        if range["start"] != start {
            continue;
        }
        // a path under the root that is no file (`./icon.svg?react`) is a missing file; a file that is no TypeScript
        // (an image, a `.vue` file) gets its exports from a wildcard `declare module`
        if let Some(rel) = uri
            .as_str()
            .map(|u| corpus.relative(u))
            .transpose()?
            .flatten()
            && let Some(path) = corpus.names.get(&rel).cloned()
            && is_typescript(&path)
        {
            let text = &corpus.get(&path)?.text;
            if range["end"] == start || text.offset(&range["end"])? == text.text.len() {
                files.push(path);
            }
        }
    }
    Ok(Some(if files.is_empty() {
        Module::Outside
    } else {
        Module::Corpus(files)
    }))
}

/// Whether a name tsc cannot follow at `span`, in an import or an `export … from`, is defined outside the corpus: its
/// module does not resolve there, or the module re-exports the name from one that does not; `None` outside imports
/// and re-exports. Otherwise the module resolves but has no such export.
fn unfollowed_outside(span: &Span, corpus: &mut Corpus, ask: &mut Ask) -> Result<Option<bool>> {
    outside_from(span, corpus, ask, &mut BTreeSet::new())
}

/// [`unfollowed_outside`], with the (file, name) pairs already looked into.
fn outside_from(
    span: &Span,
    corpus: &mut Corpus,
    ask: &mut Ask,
    seen: &mut BTreeSet<(String, String)>,
) -> Result<Option<bool>> {
    let files = match module(span, corpus, ask)? {
        None => return Ok(None),
        Some(Module::Outside) => return Ok(Some(true)),
        Some(Module::Corpus(files)) => files,
    };
    let f = corpus.get(&span.path)?;
    let Some(name) = f
        .tree
        .as_ref()
        .and_then(|t| imported_name(t, &f.text.text, span.start, span.end))
    else {
        return Ok(Some(false));
    };
    for file in files {
        if reexported_from_outside(&file, &name, corpus, ask, seen)? {
            return Ok(Some(true));
        }
    }
    Ok(Some(false))
}

/// The name an import or re-export at exactly `start..end` takes from its module: `x` for both names of
/// `{ x as y }`, `default` for a default import, `export=` for `import x = require(…)`; `None` for a namespace.
fn imported_name(tree: &tree_sitter::Tree, text: &str, start: usize, end: usize) -> Option<String> {
    let node = tree
        .root_node()
        .named_descendant_for_byte_range(start, end)
        .filter(|n| n.start_byte() == start && n.end_byte() == end)?;
    let parent = node.parent()?;
    match parent.kind() {
        "import_specifier" | "export_specifier" => {
            let name = parent.child_by_field_name("name")?;
            Some(text[name.byte_range()].trim_matches(['"', '\'']).to_owned())
        }
        "import_clause" => Some("default".to_owned()),
        "import_require_clause" => Some("export=".to_owned()),
        _ => None,
    }
}

/// Whether the corpus file `path` re-exports `name` from a module that does not resolve in the corpus, directly or
/// through other corpus files: with `export … from`, or `export { x }`, `export default x` or `export = x` of an
/// import binding; `export * from` such a module counts, as it may hold the name.
fn reexported_from_outside(
    path: &str,
    name: &str,
    corpus: &mut Corpus,
    ask: &mut Ask,
    seen: &mut BTreeSet<(String, String)>,
) -> Result<bool> {
    if !seen.insert((path.to_owned(), name.to_owned())) {
        return Ok(false);
    }
    // names in imports and `export … from` to ask about, and the module strings of `export *` with the name to look
    // for in their modules (`None` for `export * as name`)
    let mut names = vec![];
    let mut stars: Vec<(Span, Option<String>)> = vec![];
    {
        let f = corpus.get(path)?;
        let Some(tree) = &f.tree else {
            return Ok(false);
        };
        let text = &f.text.text;
        let unquote =
            |n: tree_sitter::Node| text[n.byte_range()].trim_matches(['"', '\'']).to_owned();
        let span = |n: tree_sitter::Node| Span {
            path: path.to_owned(),
            start: n.start_byte(),
            end: n.end_byte(),
        };
        let root = tree.root_node();
        let mut c = root.walk();
        for statement in root.named_children(&mut c) {
            if statement.kind() != "export_statement" {
                continue;
            }
            let source = statement.child_by_field_name("source");
            let mut c = statement.walk();
            let clause = statement
                .named_children(&mut c)
                .find(|n| matches!(n.kind(), "export_clause" | "namespace_export"));
            match (clause, source) {
                (Some(clause), _) if clause.kind() == "export_clause" => {
                    let mut c = clause.walk();
                    for spec in clause.named_children(&mut c) {
                        let Some(inner) = spec.child_by_field_name("name") else {
                            continue;
                        };
                        let outer = spec.child_by_field_name("alias").unwrap_or(inner);
                        if unquote(outer) != name {
                            continue;
                        }
                        if source.is_some() {
                            names.push(span(inner));
                        } else if let Some(binding) = import_binding(root, text, &unquote(inner)) {
                            names.push(span(binding));
                        }
                    }
                }
                (Some(ns), Some(source)) => {
                    if ns.named_child(0).is_some_and(|n| unquote(n) == name) {
                        stars.push((span(source), None));
                    }
                }
                (None, Some(source)) => stars.push((span(source), Some(name.to_owned()))),
                (None, None) => {
                    // `export default x` and `export = x` of an import binding
                    let value = match name {
                        "default" => statement.child_by_field_name("value"),
                        "export=" if statement.child(1).is_some_and(|n| n.kind() == "=") => {
                            statement.named_child(0)
                        }
                        _ => None,
                    };
                    if let Some(binding) = value
                        .filter(|v| v.kind() == "identifier")
                        .and_then(|v| import_binding(root, text, &text[v.byte_range()]))
                    {
                        names.push(span(binding));
                    }
                }
                _ => {}
            }
        }
    }
    for span in names {
        if outside_from(&span, corpus, ask, seen)? == Some(true) {
            return Ok(true);
        }
    }
    for (span, inner) in stars {
        match module(&span, corpus, ask)? {
            Some(Module::Outside) => return Ok(true),
            Some(Module::Corpus(files)) => {
                if let Some(inner) = inner {
                    for file in files {
                        if reexported_from_outside(&file, &inner, corpus, ask, seen)? {
                            return Ok(true);
                        }
                    }
                }
            }
            None => {}
        }
    }
    Ok(false)
}

/// The import binding of the local exported at exactly `start..end` without a module: the name of `export { x }` or
/// either name of `export { x as y }`, or the `x` of `export default x` or `export = x`.
fn exported_binding(
    tree: &tree_sitter::Tree,
    text: &str,
    start: usize,
    end: usize,
) -> Option<std::ops::Range<usize>> {
    let node = tree
        .root_node()
        .named_descendant_for_byte_range(start, end)
        .filter(|n| n.start_byte() == start && n.end_byte() == end)?;
    let parent = node.parent()?;
    let (statement, local) = match parent.kind() {
        "export_specifier" => (
            parent.parent()?.parent()?,
            parent.child_by_field_name("name")?,
        ),
        "export_statement" if node.kind() == "identifier" => (parent, node),
        _ => return None,
    };
    if statement.kind() != "export_statement" || statement.child_by_field_name("source").is_some() {
        return None;
    }
    import_binding(tree.root_node(), text, &text[local.byte_range()]).map(|b| b.byte_range())
}

/// Whether `span` is exactly a name an `export … from` re-exports (`export { x } from`, `export * as x from`).
fn in_reexport(span: &Span, corpus: &mut Corpus) -> Result<bool> {
    let f = corpus.get(&span.path)?;
    let Some(tree) = &f.tree else {
        return Ok(false);
    };
    let statement = tree
        .root_node()
        .named_descendant_for_byte_range(span.start, span.end)
        .filter(|n| n.start_byte() == span.start && n.end_byte() == span.end)
        .and_then(|n| n.parent())
        .and_then(|p| match p.kind() {
            "export_specifier" => p.parent()?.parent(),
            "namespace_export" => p.parent(),
            _ => None,
        });
    Ok(statement.is_some_and(|s| {
        s.kind() == "export_statement" && s.child_by_field_name("source").is_some()
    }))
}

/// The name an import of the file binds as `local` (`import`, `import x = require(…)`, `import X = a.b`).
fn import_binding<'t>(
    root: tree_sitter::Node<'t>,
    text: &str,
    local: &str,
) -> Option<tree_sitter::Node<'t>> {
    let mut c = root.walk();
    let imports: Vec<_> = root
        .named_children(&mut c)
        .filter(|n| matches!(n.kind(), "import_statement" | "import_alias"))
        .collect();
    let mut stack = imports;
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
        let Some(p) = n.parent() else { continue };
        let binds = match p.kind() {
            "import_specifier" => {
                p.child_by_field_name("alias")
                    .or(p.child_by_field_name("name"))
                    == Some(n)
            }
            "import_clause" | "namespace_import" | "import_require_clause" => {
                n.kind() == "identifier"
            }
            "import_alias" => p.named_child(0) == Some(n),
            _ => false,
        };
        if binds && &text[n.byte_range()] == local {
            return Some(n);
        }
    }
    None
}

/// The edge of one site from its answer, or why the site is dropped: an answer that includes the site's own span
/// marks a declaration.
///
/// In an import or an `export … from`, an empty answer, and a re-exported name answering itself, are outside
/// definitions when the module does not resolve in the corpus or re-exports the name from one that does not
/// ([`unfollowed_outside`]), as the names such an import binds are; otherwise an empty answer is a missing export
/// ("none"). A name of an `export … from` ([`in_reexport`]) as the target of another site is one tsc could not
/// follow: it gives no target, and the edge is outside under the same rule.
pub fn edge(
    site: Span,
    kind: (String, bool),
    answer: &Value,
    corpus: &mut Corpus,
    ask: &mut Ask,
) -> Result<std::result::Result<Edge, &'static str>> {
    let context = || format!("the answer at {}:{}", site.path, site.start);
    let (found, mut external) = targets(answer, corpus, ask).with_context(context)?;
    // a re-exported name as the target of another site: tsc could not follow it
    let mut targets = vec![];
    for t in found {
        if t != site && in_reexport(&t, corpus)? {
            external |= unfollowed_outside(&t, corpus, ask).with_context(context)? == Some(true);
        } else {
            targets.push(t);
        }
    }
    if ((targets.is_empty() && !external) || targets.contains(&site))
        && unfollowed_outside(&site, corpus, ask).with_context(context)? == Some(true)
    {
        targets.retain(|t| t != &site);
        external = true;
    }
    if targets.contains(&site) {
        return Ok(Err(if targets.len() == 1 && !external {
            "declaration"
        } else {
            "declaration with other definitions"
        }));
    }
    Ok(Ok(Edge {
        site,
        kind: kind.0,
        method_call: kind.1,
        targets,
        external,
    }))
}

/// The covered sites of a parsed file: `(start, end, kind, method_call)`, sorted.
pub fn sites(tree: &tree_sitter::Tree, kinds: &Lang) -> Vec<(usize, usize, String, bool)> {
    let mut out = vec![];
    let mut cursor = tree.walk();
    'walk: loop {
        let n = cursor.node();
        if n.is_named()
            && kinds.is_site(n.kind())
            && let Some(k) = kinds.classify(tree, n.start_byte(), n.end_byte())
        {
            out.push((
                n.start_byte(),
                n.end_byte(),
                k.kind.to_owned(),
                k.method_call,
            ));
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A `tsc --lsp --stdio` session.
pub struct Server {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Result<Option<Value>>>,
    next: u64,
    timeout: Duration,
}

impl Server {
    pub fn start(tsc: &Path, root_uri: &str, timeout: Duration) -> Result<Self> {
        let mut child = Command::new(tsc)
            .args(["--lsp", "--stdio"])
            .current_dir(std::env::temp_dir())
            // no npm on the PATH: automatic type acquisition, if it were on, could install nothing
            .env_remove("PATH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("starting tsc --lsp --stdio")?;
        let stdin = child.stdin.take().context("no stdin")?;
        let mut out = BufReader::new(child.stdout.take().context("no stdout")?);
        let (tx, rx) = mpsc::channel();
        // drains the server's output so that it never blocks on a full pipe
        std::thread::spawn(move || {
            loop {
                let m = read_message(&mut out);
                let stop = !matches!(m, Ok(Some(_)));
                if tx.send(m).is_err() || stop {
                    break;
                }
            }
        });
        let mut s = Self {
            child,
            stdin,
            rx,
            next: 1,
            timeout,
        };
        let init = s.call(
            "initialize",
            json!({
                "processId": null,
                "rootUri": root_uri,
                "workspaceFolders": [{"uri": root_uri, "name": "corpus"}],
                "capabilities": {
                    "general": {"positionEncodings": ["utf-16"]},
                    "textDocument": {"definition": {"linkSupport": true}}
                }
            }),
        )?;
        if let Some(enc) = init["capabilities"].get("positionEncoding")
            && enc != "utf-16"
        {
            bail!("the server chose position encoding {enc}");
        }
        s.notify("initialized", json!({}))?;
        Ok(s)
    }

    fn send(&mut self, msg: &Value) -> Result<()> {
        let body = serde_json::to_vec(msg)?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len())?;
        self.stdin.write_all(&body)?;
        self.stdin.flush()?;
        Ok(())
    }

    pub fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        let mut msg = json!({"jsonrpc": "2.0", "method": method});
        if !params.is_null() {
            msg["params"] = params;
        }
        self.send(&msg)
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        Ok(self.calls(method, vec![params])?.remove(0))
    }

    /// Sends one request per parameter object at once and returns the results in their order, matched by id.
    pub fn calls(&mut self, method: &str, params: Vec<Value>) -> Result<Vec<Value>> {
        let first = self.next;
        for p in params {
            let id = self.next;
            self.next += 1;
            let mut msg = json!({"jsonrpc": "2.0", "id": id, "method": method});
            if !p.is_null() {
                msg["params"] = p;
            }
            self.send(&msg)?;
        }
        let mut results: Vec<Option<Value>> = vec![None; (self.next - first) as usize];
        let mut left = results.len();
        while left > 0 {
            let msg = match self.rx.recv_timeout(self.timeout) {
                Ok(m) => m?.context("the server closed its output")?,
                Err(RecvTimeoutError::Timeout) => {
                    bail!("tsc gave no answer to {method} within {:?}", self.timeout)
                }
                Err(RecvTimeoutError::Disconnected) => bail!("the server's output ended"),
            };
            if let Some(m) = msg.get("method").and_then(Value::as_str) {
                // a request from the server gets default answers: no settings, nothing registered
                if let Some(id) = msg.get("id") {
                    let result = match m {
                        "workspace/configuration" => {
                            json!(vec![
                                Value::Null;
                                msg["params"]["items"].as_array().map_or(0, Vec::len)
                            ])
                        }
                        _ => Value::Null,
                    };
                    self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}))?;
                }
                continue;
            }
            let slot = msg["id"]
                .as_u64()
                .and_then(|id| id.checked_sub(first))
                .and_then(|i| results.get_mut(i as usize))
                .with_context(|| format!("an answer to no request: {msg}"))?;
            if let Some(e) = msg.get("error") {
                bail!("{method} failed: {e}");
            }
            if slot
                .replace(msg.get("result").cloned().unwrap_or(Value::Null))
                .is_some()
            {
                bail!("two answers to one request: {msg}");
            }
            left -= 1;
        }
        Ok(results.into_iter().map(Option::unwrap_or_default).collect())
    }
}

// tsc reads the corpus and writes nothing, so the session ends by killing it (it does not answer `shutdown`)
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_message(r: &mut impl BufRead) -> Result<Option<Value>> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = Some(v.trim().parse::<usize>()?);
        }
    }
    let mut buf = vec![0; len.context("a message without Content-Length")?];
    r.read_exact(&mut buf)?;
    Ok(Some(serde_json::from_slice(&buf)?))
}

/// What a run saw besides its edges.
#[derive(Default)]
pub struct Stats {
    pub files: usize,
    pub sites: usize,
    /// Sites dropped, by reason.
    pub dropped: BTreeMap<&'static str, usize>,
    /// Files tree-sitter parses with errors, and the sites (kept) inside an `ERROR` node.
    pub files_with_errors: usize,
    pub sites_in_errors: usize,
    /// Targets without a name token, by the node type tsc's span covers.
    pub nameless: BTreeMap<String, usize>,
    /// Definition requests at import bindings and module strings, besides one per site.
    pub follow_ups: usize,
}

/// Whether the node at `start..end` is inside an `ERROR` node.
fn in_error(tree: &tree_sitter::Tree, start: usize, end: usize) -> bool {
    let mut node = tree.root_node().named_descendant_for_byte_range(start, end);
    while let Some(n) = node {
        if n.is_error() {
            return true;
        }
        node = n.parent();
    }
    false
}

/// Asks `tsc` at every covered site of the TypeScript files under `root`, one file at a time in path order, and
/// returns the edges, sorted by site.
pub fn golden(
    tsc: &Path,
    root: &Path,
    kinds: &Lang,
    timeout: Duration,
) -> Result<(Vec<Edge>, Stats)> {
    let files = files(root)?;
    let mut corpus = Corpus::new(root, &files, kinds)?;
    let mut server = Server::start(tsc, &corpus.uri(""), timeout)?;
    let mut edges = vec![];
    let mut stats = Stats::default();
    let mut asked: BTreeMap<String, Value> = BTreeMap::new();
    for path in files.iter().filter(|f| is_typescript(f)) {
        let uri = corpus.uri(path);
        let f = corpus.get(path)?;
        let tree = f
            .tree
            .as_ref()
            .context("a TypeScript file without a tree")?;
        let found = sites(tree, kinds);
        if tree.root_node().has_error() {
            stats.files_with_errors += 1;
            stats.sites_in_errors += found.iter().filter(|s| in_error(tree, s.0, s.1)).count();
        }
        let params = found
            .iter()
            .map(|&(start, ..)| {
                let (line, character) = f.text.position(start);
                json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}})
            })
            .collect();
        server.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": uri,
                "languageId": if path.ends_with(".tsx") { "typescriptreact" } else { "typescript" },
                "version": 1,
                "text": f.text.text,
            }}),
        )?;
        let answers = server.calls("textDocument/definition", params)?;
        server.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )?;
        stats.files += 1;
        stats.sites += found.len();
        for ((start, end, kind, method_call), answer) in found.into_iter().zip(answers) {
            let site = Span {
                path: path.clone(),
                start,
                end,
            };
            // follow-up requests (import bindings, module strings), each asked once
            let mut ask = |params: Value| -> Result<Value> {
                let key = params.to_string();
                if let Some(a) = asked.get(&key) {
                    return Ok(a.clone());
                }
                let a = server.call("textDocument/definition", params)?;
                stats.follow_ups += 1;
                asked.insert(key, a.clone());
                Ok(a)
            };
            match edge(site, (kind, method_call), &answer, &mut corpus, &mut ask)? {
                Ok(e) => edges.push(e),
                Err(reason) => *stats.dropped.entry(reason).or_default() += 1,
            }
        }
    }
    stats.nameless = corpus.nameless;
    Ok((edges, stats))
}

/// `tsc --version`, e.g. "Version 7.0.2".
pub fn version(tsc: &Path) -> Result<String> {
    let out = Command::new(tsc)
        .arg("--version")
        .output()
        .context("running tsc --version")?;
    if !out.status.success() {
        bail!("tsc --version failed");
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> &'static crate::kinds::Table {
        static TABLE: std::sync::OnceLock<crate::kinds::Table> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            crate::kinds::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/kinds.toml"))
                .unwrap()
        })
    }

    fn pos(line: usize, character: usize) -> Value {
        json!({"line": line, "character": character})
    }

    #[test]
    fn positions_are_utf16_columns_of_bom_less_lines() {
        // BOM; CRLF, a lone CR and a non-BMP character (4 UTF-8 bytes, 2 UTF-16 units) before a name on its line
        let t = Text::new("\u{feff}a\r\nb\rc😀 x\n".as_bytes()).unwrap();
        assert_eq!(t.text, "a\r\nb\rc😀 x\n");
        let x = t.text.find('x').unwrap();
        assert_eq!(x, 11);
        assert_eq!(t.position(x), (2, 4));
        assert_eq!(t.offset(&pos(2, 4)).unwrap(), x);
        assert_eq!(t.offset(&pos(1, 0)).unwrap(), 3);
        assert_eq!(t.offset(&pos(3, 0)).unwrap(), t.text.len());
        // inside the surrogate pair, past the line, past the end
        assert!(t.offset(&pos(2, 2)).is_err());
        assert!(t.offset(&pos(0, 9)).is_err());
        assert!(t.offset(&pos(4, 0)).is_err());
    }

    #[test]
    fn messages_are_framed_by_content_length() {
        let body = r#"{"id":1}"#;
        let raw = format!(
            "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc\r\n\r\n{body}content-length: 2\r\n\r\n{{}}",
            body.len()
        );
        let mut r = raw.as_bytes();
        assert_eq!(read_message(&mut r).unwrap(), Some(json!({"id": 1})));
        assert_eq!(read_message(&mut r).unwrap(), Some(json!({})));
        assert_eq!(read_message(&mut r).unwrap(), None);
    }

    /// A corpus in a temporary directory, and the URI tsc would give for one of its files (`file:///c%3A/...`).
    fn corpus(
        name: &str,
        files: &[(&str, &str)],
    ) -> (
        Corpus<'static>,
        crate::fetch::tests::Tmp,
        impl Fn(&str) -> String + use<>,
    ) {
        let root =
            std::env::temp_dir().join(format!("provemap-eval-ts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let names: Vec<String> = files.iter().map(|f| f.0.to_owned()).collect();
        let c = Corpus::new(&root, &names, &table().typescript).unwrap();
        let base = c.uri("");
        let uri = move |rel: &str| {
            let u = format!("{base}{rel}");
            // a lower-case drive with an escaped colon, as tsc writes it
            match u.strip_prefix("file:///").and_then(|r| r.split_once(':')) {
                Some((drive, rest)) if drive.len() == 1 => {
                    format!("file:///{}%3A{rest}", drive.to_lowercase())
                }
                _ => u,
            }
        };
        (c, crate::fetch::tests::Tmp(root), uri)
    }

    fn link(uri: &str, range: [usize; 4], selection: [usize; 4]) -> Value {
        let r = |a: [usize; 4]| json!({"start": pos(a[0], a[1]), "end": pos(a[2], a[3])});
        json!({"targetUri": uri, "targetRange": r(range), "targetSelectionRange": r(selection)})
    }

    fn sp(path: &str, start: usize, end: usize) -> Span {
        Span {
            path: path.into(),
            start,
            end,
        }
    }

    #[test]
    fn answers_become_name_spans_external_or_none() {
        let a = "\u{feff}// é\r\nexport function foo() {}\r\nexport class C { constructor(x: number) {} }\r\n";
        let b = "import { bar } from \"pkg\";\nimport * as ns from \"./a\";\nbar(ns);\n";
        let (mut c, _tmp, uri) = corpus(
            "answers",
            &[
                ("src/a.ts", a),
                ("src/b.ts", b),
                ("data.json", "{\"k\": 1}\n"),
                ("Lib/Mixed.ts", "let m;\n"),
            ],
        );
        let a = a.trim_start_matches('\u{feff}');
        // tsc answers at the binding of an import of a package with the binding itself
        let mut ask = asker(vec![
            (("src/b.ts", 0, 21), json!([])), // the module string "pkg": no definition
            (
                ("src/b.ts", 0, 9),
                json!([link(&uri("src/b.ts"), [0, 9, 0, 12], [0, 9, 0, 12])]),
            ),
        ]);
        let mut t = |answer: Value| targets(&answer, &mut c, &mut ask).unwrap();
        // a LocationLink: its selection range, not the declaration's range, in the BOM-less text after a CRLF
        let foo = a.find("foo").unwrap();
        assert_eq!(foo, 23);
        assert_eq!(
            t(json!([link(
                &uri("src/a.ts"),
                [1, 0, 1, 24],
                [1, 16, 1, 19]
            )])),
            (vec![sp("src/a.ts", foo, foo + 3)], false)
        );
        // a plain Location, alone or in a list, with the path in another case
        let location =
            json!({"uri": uri("SRC/A.TS"), "range": {"start": pos(1, 16), "end": pos(1, 19)}});
        assert_eq!(
            t(location.clone()),
            (vec![sp("src/a.ts", foo, foo + 3)], false)
        );
        assert_eq!(
            t(json!([location])),
            (vec![sp("src/a.ts", foo, foo + 3)], false)
        );
        // the corpus spelling of a path tsc spells in another case
        assert_eq!(
            t(json!([link(
                &uri("lib/mixed.ts"),
                [0, 4, 0, 5],
                [0, 4, 0, 5]
            )])),
            (vec![sp("Lib/Mixed.ts", 4, 5)], false)
        );
        // outside the corpus: TypeScript's lib files, or another scheme
        let lib = "file:///c%3A/tools/typescript/lib/lib.dom.d.ts";
        assert_eq!(
            t(json!([link(lib, [0, 0, 0, 9], [0, 0, 0, 9])])),
            (vec![], true)
        );
        assert_eq!(
            t(json!([link(
                "bundled:///libs/lib.d.ts",
                [0, 0, 0, 1],
                [0, 0, 0, 1]
            )])),
            (vec![], true)
        );
        // in and out
        assert_eq!(
            t(json!([
                link(lib, [0, 0, 0, 9], [0, 0, 0, 9]),
                link(&uri("src/a.ts"), [1, 16, 1, 19], [1, 16, 1, 19])
            ])),
            (vec![sp("src/a.ts", foo, foo + 3)], true)
        );
        // none
        assert_eq!(t(Value::Null), (vec![], false));
        assert_eq!(t(json!([])), (vec![], false));
        // a module: the file from its first statement to its end becomes the empty span at its start
        assert_eq!(
            t(json!([link(&uri("src/a.ts"), [1, 0, 3, 0], [1, 0, 3, 0])])),
            (vec![sp("src/a.ts", 0, 0)], false)
        );
        assert_eq!(
            t(json!([link(&uri("data.json"), [0, 0, 1, 0], [0, 0, 1, 0])])),
            (vec![sp("data.json", 0, 0)], false)
        );
        // a constructor's whole declaration becomes its name
        let ctor = a.find("constructor").unwrap();
        assert_eq!(
            t(json!([link(
                &uri("src/a.ts"),
                [2, 17, 2, 42],
                [2, 17, 2, 42]
            )])),
            (vec![sp("src/a.ts", ctor, ctor + 11)], false)
        );
        // the binding of an import tsc cannot follow (a package) is outside the corpus
        assert_eq!(
            t(json!([link(
                &uri("src/b.ts"),
                [0, 9, 0, 12],
                [0, 9, 0, 12]
            )])),
            (vec![], true)
        );
        // a name that is not an identifier is kept and counted
        assert_eq!(
            t(json!([link(&uri("data.json"), [0, 1, 0, 4], [0, 1, 0, 4])])),
            (vec![sp("data.json", 1, 4)], false)
        );
        assert_eq!(c.nameless, BTreeMap::from([("a .json file".to_owned(), 1)]));
        // a path under the root that is no corpus file, or a position past its line, fails
        let bad = json!([link(&uri("src/z.ts"), [0, 0, 0, 1], [0, 0, 0, 1])]);
        assert!(targets(&bad, &mut c, &mut asker(vec![])).is_err());
        let past = json!([link(&uri("src/a.ts"), [0, 9, 0, 9], [0, 9, 0, 9])]);
        assert!(targets(&past, &mut c, &mut asker(vec![])).is_err());
    }

    #[test]
    fn nameless_definitions_take_the_name_they_are_assigned_to() {
        let src = "const f = () => 1;\nclass K { g = function () {}; constructor(a: string);\n  constructor(a: any) {} }\ninterface S { (x: number): void }\no.h = class {};\n";
        let (mut c, _tmp, uri) = corpus("nameless", &[("a.ts", src)]);
        let at = |needle: &str| src.find(needle).unwrap();
        let mut name = |start: usize, end: usize| {
            let t = Text::new(src.as_bytes()).unwrap();
            let (s, e) = (t.position(start), t.position(end));
            let answer = json!([link(
                &uri("a.ts"),
                [s.0, s.1, e.0, e.1],
                [s.0, s.1, e.0, e.1]
            )]);
            targets(&answer, &mut c, &mut asker(vec![])).unwrap().0
        };
        // an arrow function, a function in a field and a class assigned to a member: the assigned name
        assert_eq!(name(at("() => 1"), at(";\nclass")), [sp("a.ts", 6, 7)]);
        let g = at("g =");
        assert_eq!(
            name(at("function ()"), at("; constructor")),
            [sp("a.ts", g, g + 1)]
        );
        let h = at("h =");
        assert_eq!(
            name(at("class {}"), at("class {}") + 8),
            [sp("a.ts", h, h + 1)]
        );
        // a constructor overload, with the `;` tsc's span includes
        let ctor = at("constructor(a: string)");
        assert_eq!(name(ctor, ctor + 23), [sp("a.ts", ctor, ctor + 11)]);
        // a call signature has no name: kept and counted
        let sig = at("(x: number): void");
        assert_eq!(name(sig, sig + 17), [sp("a.ts", sig, sig + 17)]);
        assert_eq!(
            c.nameless,
            BTreeMap::from([("call_signature".to_owned(), 1)])
        );
    }

    /// Definition answers for follow-up requests, by file and position; any other request fails the test.
    fn asker(
        answers: Vec<((&'static str, usize, usize), Value)>,
    ) -> impl FnMut(Value) -> Result<Value> {
        move |params: Value| {
            let uri = params["textDocument"]["uri"].as_str().unwrap().to_owned();
            let at = (
                params["position"]["line"].as_u64().unwrap() as usize,
                params["position"]["character"].as_u64().unwrap() as usize,
            );
            let found = answers.iter().find(|((path, line, character), _)| {
                uri.ends_with(path) && (*line, *character) == at
            });
            Ok(found
                .unwrap_or_else(|| panic!("an unexpected request: {params}"))
                .1
                .clone())
        }
    }

    #[test]
    fn import_bindings_are_followed_to_their_definitions() {
        let a = "export const s = 1;\nexport const x = 2;\n";
        let f = "import { s } from \"./a\";\nimport { x as y } from \"./a\";\nimport { p } from \"pkg\";\n\
            import { b1, b2, b3, b4, b5, b6, b7, b8 } from \"./a\";\nconst z = { s, y, p };\n";
        let (mut c, _tmp, uri) = corpus("bindings", &[("src/a.ts", a), ("src/f.ts", f)]);
        let at = |path: &str, l, s, e| link(&uri(path), [l, s, l, e], [l, s, l, e]);
        let s_def = sp("src/a.ts", 13, 14);
        let x_def = sp("src/a.ts", 33, 34);
        let mut ask = asker(vec![
            (("src/f.ts", 0, 9), json!([at("src/a.ts", 0, 13, 14)])),
            (("src/f.ts", 1, 14), json!([at("src/a.ts", 1, 13, 14)])),
            (("src/f.ts", 2, 9), json!([at("src/f.ts", 2, 9, 10)])),
            (("src/f.ts", 2, 19), json!([])), // "pkg"
            (("src/f.ts", 3, 48), json!([at("src/a.ts", 0, 0, 0)])), // "./a"
            (("src/f.ts", 3, 9), json!([at("src/f.ts", 3, 13, 15)])),
            (("src/f.ts", 3, 13), json!([at("src/f.ts", 3, 9, 11)])),
            (("src/f.ts", 3, 17), json!([at("src/f.ts", 3, 21, 23)])),
            (("src/f.ts", 3, 21), json!([at("src/f.ts", 3, 25, 27)])),
            (("src/f.ts", 3, 25), json!([at("src/f.ts", 3, 29, 31)])),
            (("src/f.ts", 3, 29), json!([at("src/f.ts", 3, 33, 35)])),
            (("src/f.ts", 3, 33), json!([at("src/f.ts", 3, 37, 39)])),
        ]);
        let mut t = |answer: Value| targets(&answer, &mut c, &mut ask);
        // tsc answers a shorthand property with the import binding: `{ s }` and `{ y }` of `import { x as y }`
        assert_eq!(
            t(json!([at("src/f.ts", 0, 9, 10)])).unwrap(),
            (vec![s_def], false)
        );
        assert_eq!(
            t(json!([at("src/f.ts", 1, 14, 15)])).unwrap(),
            (vec![x_def], false)
        );
        // a binding that answers itself (a package) is outside the corpus
        assert_eq!(
            t(json!([at("src/f.ts", 2, 9, 10)])).unwrap(),
            (vec![], true)
        );
        // two bindings that answer each other in an import of a corpus module: a missing export, "none"; a chain longer
        // than FOLLOW fails
        assert_eq!(
            t(json!([at("src/f.ts", 3, 9, 11)])).unwrap(),
            (vec![], false)
        );
        assert!(t(json!([at("src/f.ts", 3, 17, 19)])).is_err());
    }

    #[test]
    fn empty_answers_in_imports_of_unresolved_modules_are_external() {
        let a = "export const x = 2;\n";
        let f = "import { q as r } from \"pkg\";\nimport { m as n } from \"./a\";\nexport { e as g } from \"pkg\";\n\
            import * as cp from \"pkg\";\nimport X = cp.Member;\nq;\n";
        let (mut c, _tmp, uri) = corpus("modules", &[("src/a.ts", a), ("src/f.ts", f)]);
        let mut ask = asker(vec![
            (("src/f.ts", 0, 24), json!([])),
            (
                ("src/f.ts", 1, 24),
                json!([link(&uri("src/a.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (("src/f.ts", 2, 24), json!([])),
            (
                ("src/f.ts", 4, 11),
                json!([link(&uri("src/f.ts"), [3, 12, 3, 14], [3, 12, 3, 14])]),
            ),
            (
                ("src/f.ts", 3, 12),
                json!([link(&uri("src/f.ts"), [3, 12, 3, 14], [3, 12, 3, 14])]),
            ),
            (("src/f.ts", 3, 21), json!([])),
        ]);
        // the first word of `ctx` in its line
        let at = |line: usize, ctx: &str| {
            let start = f.lines().take(line).map(|l| l.len() + 1).sum::<usize>()
                + f.lines().nth(line).unwrap().find(ctx).unwrap();
            sp(
                "src/f.ts",
                start,
                start + ctx.split(' ').next().unwrap().len(),
            )
        };
        let mut none_at = |site: Span| {
            let e = edge(
                site,
                ("imports".to_owned(), false),
                &json!([]),
                &mut c,
                &mut ask,
            )
            .unwrap()
            .unwrap();
            (e.targets.len(), e.external)
        };
        assert_eq!(none_at(at(0, "q as")), (0, true)); // `import { q as r } from "pkg"`
        assert_eq!(none_at(at(1, "m as")), (0, false)); // the left name of a missing export of a corpus module: "none"
        assert_eq!(none_at(at(2, "e as")), (0, true)); // `export { e as g } from "pkg"`
        assert_eq!(none_at(at(4, "Member")), (0, true)); // `import X = cp.Member` with `cp` from a package
        assert_eq!(none_at(at(5, "q")), (0, false)); // outside imports, nothing is asked
    }

    #[test]
    fn unfollowed_names_get_one_answer_in_every_import_and_export_form() {
        // tsc 7.0.2's answers (originSelectionRange left out) in a synthetic project with a tsconfig.json: imports
        // and `export … from` of corpus files (tsc answers a module string of an import with the file's start, of an
        // `export … from` with the whole file), `export { x }`, `export default x` and `export = x` of import bindings
        // of packages (`import`, `import * as`, `import x = require`, `import X = a.b`), names of a namespace import
        // that tsc answers with the re-export, and a barrel
        let files = [
            (
                "src/a4.ts",
                "export const t = 1;\nexport const p = 2;\nexport default function f() {}\nexport type T2 = number;\n",
            ),
            ("src/b2.ts", "export const q = 3;\n"),
            (
                "src/a2.ts",
                "export const p = 1;\nexport * from \"./b2\";\n",
            ),
            (
                "src/re.ts",
                "export { m6 } from \"./a4\";\nexport * as NSP from \"pkg\";\nexport { default as z } from \"pkg\";\n",
            ),
            (
                "src/d.ts",
                "import { useState } from \"react\";\nimport * as NS from \"react\";\nimport x = require(\"lodash\");\nimport { bad } from \"./a4\";\nexport { useState, NS as N3, x, bad };\n",
            ),
            (
                "src/e.ts",
                "import { useState } from \"react\";\nexport default useState;\n",
            ),
            (
                "src/e2.ts",
                "import x = require(\"lodash\");\nexport = x;\n",
            ),
            (
                "src/f.ts",
                "import { m2 } from \"./a2\";\nimport { useState as us } from \"./d\";\nimport { x as lx } from \"./d\";\nimport { bad as b2, N3 } from \"./d\";\nimport dflt from \"./e\";\nimport e2 = require(\"./e2\");\nimport { m6 } from \"./re\";\nus; lx; b2; N3;\n",
            ),
            (
                "src/d2.ts",
                "import * as NS from \"react\";\nimport Y = NS.useState;\nexport { Y };\n",
            ),
            ("src/f2.ts", "import { Y } from \"./d2\";\nY;\n"),
            (
                "src/h.ts",
                "import { default as dd } from \"./e\";\nimport * as star from \"./re\";\ndd; star.NSP; star.z; star.m6;\n",
            ),
        ];
        let (mut c, _tmp, uri) = corpus("forms", &files);
        let mut ask = asker(vec![
            (
                ("src/d.ts", 0, 9),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
            ),
            (("src/d.ts", 0, 26), json!([])),
            (
                ("src/d.ts", 1, 12),
                json!([link(&uri("src/d.ts"), [1, 0, 1, 28], [1, 12, 1, 14])]),
            ),
            (("src/d.ts", 1, 21), json!([])),
            (
                ("src/d.ts", 2, 7),
                json!([link(&uri("src/d.ts"), [2, 0, 2, 29], [2, 7, 2, 8])]),
            ),
            (("src/d.ts", 2, 20), json!([])),
            (
                ("src/d.ts", 3, 9),
                json!([link(&uri("src/d.ts"), [3, 0, 3, 27], [3, 9, 3, 12])]),
            ),
            (
                ("src/d.ts", 3, 21),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/d2.ts", 0, 12),
                json!([link(&uri("src/d2.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
            ),
            (("src/d2.ts", 0, 21), json!([])),
            (
                ("src/d2.ts", 1, 7),
                json!([link(&uri("src/d2.ts"), [1, 0, 1, 23], [1, 7, 1, 8])]),
            ),
            (
                ("src/d2.ts", 1, 11),
                json!([link(&uri("src/d2.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
            ),
            (
                ("src/e.ts", 0, 9),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
            ),
            (("src/e.ts", 0, 26), json!([])),
            (
                ("src/e2.ts", 0, 7),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 29], [0, 7, 0, 8])]),
            ),
            (("src/e2.ts", 0, 20), json!([])),
            (
                ("src/f.ts", 0, 9),
                json!([link(&uri("src/f.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
            ),
            (
                ("src/f.ts", 0, 20),
                json!([link(&uri("src/a2.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/a2.ts", 1, 15),
                json!([link(&uri("src/b2.ts"), [0, 0, 1, 0], [0, 0, 1, 0])]),
            ),
            (
                ("src/f.ts", 1, 21),
                json!([link(&uri("src/f.ts"), [1, 0, 1, 37], [1, 21, 1, 23])]),
            ),
            (
                ("src/f.ts", 1, 32),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 2, 14),
                json!([link(&uri("src/f.ts"), [2, 0, 2, 30], [2, 14, 2, 16])]),
            ),
            (
                ("src/f.ts", 2, 25),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 3, 31),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 3, 16),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 36], [3, 16, 3, 18])]),
            ),
            (
                ("src/f.ts", 3, 20),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 36], [3, 20, 3, 22])]),
            ),
            (
                ("src/f.ts", 4, 7),
                json!([link(&uri("src/f.ts"), [4, 0, 4, 23], [4, 7, 4, 11])]),
            ),
            (
                ("src/f.ts", 4, 18),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 5, 7),
                json!([link(&uri("src/f.ts"), [5, 0, 5, 28], [5, 7, 5, 9])]),
            ),
            (
                ("src/f.ts", 5, 21),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 6, 9),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 26], [6, 9, 6, 11])]),
            ),
            (
                ("src/f.ts", 6, 20),
                json!([link(&uri("src/re.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/re.ts", 0, 20),
                json!([link(&uri("src/a4.ts"), [0, 0, 4, 0], [0, 0, 4, 0])]),
            ),
            (
                ("src/f2.ts", 0, 9),
                json!([link(&uri("src/f2.ts"), [0, 0, 0, 25], [0, 9, 0, 10])]),
            ),
            (
                ("src/f2.ts", 0, 19),
                json!([link(&uri("src/d2.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/h.ts", 0, 20),
                json!([link(&uri("src/h.ts"), [0, 0, 0, 36], [0, 20, 0, 22])]),
            ),
            (
                ("src/h.ts", 0, 31),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (("src/re.ts", 1, 22), json!([])),
            (("src/re.ts", 2, 30), json!([])),
        ]);
        // a name tsc cannot follow is external when it comes from a package however it is imported or re-exported,
        // and "none" when a module that resolves in the corpus lacks it (`m2` through a barrel, `bad`, `m6`); a name
        // re-exported from such a module answers itself and stays a declaration
        let cases = [
            (
                ("src/d.ts", 0, 9, "useState"),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 1, 12, "NS"),
                json!([link(&uri("src/d.ts"), [1, 0, 1, 28], [1, 12, 1, 14])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 2, 7, "x"),
                json!([link(&uri("src/d.ts"), [2, 0, 2, 29], [2, 7, 2, 8])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 3, 9, "bad"),
                json!([link(&uri("src/d.ts"), [3, 0, 3, 27], [3, 9, 3, 12])]),
                Ok((0, false)),
            ),
            (
                ("src/d.ts", 4, 9, "useState"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 9, 4, 17])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 4, 19, "NS"),
                json!([link(&uri("src/d.ts"), [1, 0, 1, 28], [1, 12, 1, 14])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 4, 25, "N3"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 25, 4, 27])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 4, 29, "x"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 29, 4, 30])]),
                Ok((0, true)),
            ),
            (
                ("src/d.ts", 4, 32, "bad"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 32, 4, 35])]),
                Ok((0, false)),
            ),
            (
                ("src/d2.ts", 0, 12, "NS"),
                json!([link(&uri("src/d2.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
                Ok((0, true)),
            ),
            (
                ("src/d2.ts", 1, 7, "Y"),
                json!([link(&uri("src/d2.ts"), [1, 0, 1, 23], [1, 7, 1, 8])]),
                Ok((0, true)),
            ),
            (
                ("src/d2.ts", 1, 11, "NS"),
                json!([link(&uri("src/d2.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
                Ok((0, true)),
            ),
            (("src/d2.ts", 1, 14, "useState"), json!([]), Ok((0, true))),
            (
                ("src/d2.ts", 2, 9, "Y"),
                json!([link(&uri("src/d2.ts"), [2, 0, 2, 13], [2, 9, 2, 10])]),
                Ok((0, true)),
            ),
            (
                ("src/e.ts", 0, 9, "useState"),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
                Ok((0, true)),
            ),
            (
                ("src/e.ts", 1, 15, "useState"),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
                Ok((0, true)),
            ),
            (
                ("src/e2.ts", 0, 7, "x"),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 29], [0, 7, 0, 8])]),
                Ok((0, true)),
            ),
            (
                ("src/e2.ts", 1, 9, "x"),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 29], [0, 7, 0, 8])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 0, 9, "m2"),
                json!([link(&uri("src/f.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
                Ok((0, false)),
            ),
            (
                ("src/f.ts", 1, 9, "useState"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 9, 4, 17])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 1, 21, "us"),
                json!([link(&uri("src/f.ts"), [1, 0, 1, 37], [1, 21, 1, 23])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 2, 9, "x"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 29, 4, 30])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 2, 14, "lx"),
                json!([link(&uri("src/f.ts"), [2, 0, 2, 30], [2, 14, 2, 16])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 3, 9, "bad"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 38], [4, 32, 4, 35])]),
                Ok((0, false)),
            ),
            (
                ("src/f.ts", 3, 16, "b2"),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 36], [3, 16, 3, 18])]),
                Ok((0, false)),
            ),
            (
                ("src/f.ts", 3, 20, "N3"),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 36], [3, 20, 3, 22])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 4, 7, "dflt"),
                json!([link(&uri("src/f.ts"), [4, 0, 4, 23], [4, 7, 4, 11])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 5, 7, "e2"),
                json!([link(&uri("src/f.ts"), [5, 0, 5, 28], [5, 7, 5, 9])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 6, 9, "m6"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 26], [6, 9, 6, 11])]),
                Ok((0, false)),
            ),
            (
                ("src/f.ts", 7, 0, "us"),
                json!([link(&uri("src/f.ts"), [1, 0, 1, 37], [1, 21, 1, 23])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 7, 4, "lx"),
                json!([link(&uri("src/f.ts"), [2, 0, 2, 30], [2, 14, 2, 16])]),
                Ok((0, true)),
            ),
            (
                ("src/f.ts", 7, 8, "b2"),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 36], [3, 16, 3, 18])]),
                Ok((0, false)),
            ),
            (
                ("src/f.ts", 7, 12, "N3"),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 36], [3, 20, 3, 22])]),
                Ok((0, true)),
            ),
            (
                ("src/f2.ts", 0, 9, "Y"),
                json!([link(&uri("src/f2.ts"), [0, 0, 0, 25], [0, 9, 0, 10])]),
                Ok((0, true)),
            ),
            (
                ("src/f2.ts", 1, 0, "Y"),
                json!([link(&uri("src/f2.ts"), [0, 0, 0, 25], [0, 9, 0, 10])]),
                Ok((0, true)),
            ),
            (
                ("src/h.ts", 0, 9, "default"),
                json!([link(&uri("src/e.ts"), [1, 0, 1, 24], [1, 15, 1, 23])]),
                Ok((0, true)),
            ),
            (
                ("src/h.ts", 0, 20, "dd"),
                json!([link(&uri("src/h.ts"), [0, 0, 0, 36], [0, 20, 0, 22])]),
                Ok((0, true)),
            ),
            (
                ("src/h.ts", 1, 12, "star"),
                json!([link(&uri("src/re.ts"), [0, 0, 3, 0], [0, 0, 3, 0])]),
                Ok((1, false)),
            ),
            (
                ("src/h.ts", 2, 0, "dd"),
                json!([link(&uri("src/h.ts"), [0, 0, 0, 36], [0, 20, 0, 22])]),
                Ok((0, true)),
            ),
            (
                ("src/h.ts", 2, 4, "star"),
                json!([link(&uri("src/re.ts"), [0, 0, 3, 0], [0, 0, 3, 0])]),
                Ok((1, false)),
            ),
            (
                ("src/h.ts", 2, 9, "NSP"),
                json!([link(&uri("src/re.ts"), [1, 0, 1, 27], [1, 12, 1, 15])]),
                Ok((0, true)),
            ),
            (
                ("src/h.ts", 2, 14, "star"),
                json!([link(&uri("src/re.ts"), [0, 0, 3, 0], [0, 0, 3, 0])]),
                Ok((1, false)),
            ),
            (
                ("src/h.ts", 2, 19, "z"),
                json!([link(&uri("src/re.ts"), [2, 0, 2, 35], [2, 20, 2, 21])]),
                Ok((0, true)),
            ),
            (
                ("src/h.ts", 2, 22, "star"),
                json!([link(&uri("src/re.ts"), [0, 0, 3, 0], [0, 0, 3, 0])]),
                Ok((1, false)),
            ),
            (
                ("src/h.ts", 2, 27, "m6"),
                json!([link(&uri("src/re.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
                Ok((0, false)),
            ),
            (
                ("src/re.ts", 0, 9, "m6"),
                json!([link(&uri("src/re.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
                Err("declaration"),
            ),
            (
                ("src/re.ts", 1, 12, "NSP"),
                json!([link(&uri("src/re.ts"), [1, 0, 1, 27], [1, 12, 1, 15])]),
                Ok((0, true)),
            ),
            (("src/re.ts", 2, 9, "default"), json!([]), Ok((0, true))),
            (
                ("src/re.ts", 2, 20, "z"),
                json!([link(&uri("src/re.ts"), [2, 0, 2, 35], [2, 20, 2, 21])]),
                Ok((0, true)),
            ),
        ];
        for ((path, line, character, word), answer, want) in cases {
            let text = files.iter().find(|f| f.0 == path).unwrap().1;
            let start = text.lines().take(line).map(|l| l.len() + 1).sum::<usize>() + character;
            assert_eq!(&text[start..start + word.len()], word);
            let site = sp(path, start, start + word.len());
            let got = edge(
                site,
                ("references".to_owned(), false),
                &answer,
                &mut c,
                &mut ask,
            )
            .unwrap()
            .map(|e| (e.targets.len(), e.external));
            assert_eq!(got, want, "{path}:{line}:{character} {word}");
        }
    }

    #[test]
    fn missing_exports_are_none_and_reexports_of_packages_external() {
        let a = "export const x = 2;\n";
        let f = "import { missing as mm } from \"./a\";\nimport { gone } from \"./a\";\nexport { rx } from \"pkg\";\n\
            export { fn as fn2 } from \"pkg\";\nexport { x as x2 } from \"./a\";\nmm; gone;\nimport { w } from \"./a?raw\";\n\
            import { useId, nope, fireEvent } from \"./r\";\nimport { Languages } from \"vscode\";\nimport logo from \"./logo.png\";\nimport { star } from \"./s\";\n";
        let re = "export { useId } from \"react\";\nimport { fe } from \"dom\";\nexport { fe as fireEvent };\n";
        let star = "export * from \"pkg2\";\n";
        let (mut c, _tmp, uri) = corpus(
            "missing",
            &[
                ("src/a.ts", a),
                ("src/f.ts", f),
                ("src/r.ts", re),
                ("src/logo.png", "PNG"),
                ("src/s.ts", star),
                (
                    "src/amb.d.ts",
                    "declare module \"vscode\" {\n    export const k: number;\n}\n",
                ),
            ],
        );
        let line = |n: usize| f.lines().nth(n).unwrap();
        let col = |n: usize, needle: &str| line(n).find(needle).unwrap();
        let site = |n: usize, word: &str| {
            let start = f.lines().take(n).map(|l| l.len() + 1).sum::<usize>() + col(n, word);
            sp("src/f.ts", start, start + word.len())
        };
        let own = |n: usize, word: &str| {
            let s = col(n, word);
            json!([link(
                &uri("src/f.ts"),
                [n, s, n, s + word.len()],
                [n, s, n, s + word.len()]
            )])
        };
        let a_file = json!([link(&uri("src/a.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]);
        let mut ask = asker(vec![
            (("src/f.ts", 0, col(0, "mm")), own(0, "mm")), // a binding tsc cannot follow answers itself
            (("src/f.ts", 1, col(1, "gone")), own(1, "gone")),
            (("src/f.ts", 0, col(0, "\"./a") + 1), a_file.clone()),
            (("src/f.ts", 1, col(1, "\"./a") + 1), a_file),
            // an `export … from` module string: the whole file
            (
                ("src/f.ts", 4, col(4, "\"./a") + 1),
                json!([link(&uri("src/a.ts"), [0, 0, 1, 0], [0, 0, 1, 0])]),
            ),
            (("src/f.ts", 2, col(2, "\"pkg") + 1), json!([])),
            (("src/f.ts", 3, col(3, "\"pkg") + 1), json!([])),
            // a module path under the root that is no file
            (
                ("src/f.ts", 6, col(6, "\"./a") + 1),
                json!([link(&uri("src/a.ts%3Fraw"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 7, col(7, "\"./r") + 1),
                json!([link(&uri("src/r.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (("src/r.ts", 0, 23), json!([])), // "react"
            (("src/r.ts", 1, 20), json!([])), // "dom"
            (("src/s.ts", 0, 15), json!([])), // "pkg2"
            (
                ("src/f.ts", 10, col(10, "\"./s") + 1),
                json!([link(&uri("src/s.ts"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            (
                ("src/f.ts", 9, col(9, "\"./logo") + 1),
                json!([link(&uri("src/logo.png"), [0, 0, 0, 0], [0, 0, 0, 0])]),
            ),
            // a module only declared in the corpus answers with its `declare module` name
            (
                ("src/f.ts", 8, col(8, "\"vscode") + 1),
                json!([link(&uri("src/amb.d.ts"), [0, 0, 2, 1], [0, 15, 0, 23])]),
            ),
        ]);
        let mut answer_at = |site: Span, answer: Value| {
            edge(
                site,
                ("imports".to_owned(), false),
                &answer,
                &mut c,
                &mut ask,
            )
            .unwrap()
            .map(|e| (e.targets.len(), e.external))
        };
        // a missing export of a module that resolves in the corpus is "none" however the import names it: the left
        // name of `missing as mm` (an empty answer), the bound name, its use, and `gone` (bindings that answer themselves)
        assert_eq!(answer_at(site(0, "missing"), json!([])), Ok((0, false)));
        assert_eq!(answer_at(site(0, "mm"), own(0, "mm")), Ok((0, false)));
        assert_eq!(answer_at(site(5, "mm"), own(0, "mm")), Ok((0, false)));
        assert_eq!(answer_at(site(1, "gone"), own(1, "gone")), Ok((0, false)));
        assert_eq!(answer_at(site(5, "gone"), own(1, "gone")), Ok((0, false)));
        // a name re-exported from a package answers itself: external, not a declaration; so does its alias
        assert_eq!(answer_at(site(2, "rx"), own(2, "rx")), Ok((0, true)));
        assert_eq!(answer_at(site(3, "fn2"), own(3, "fn2")), Ok((0, true)));
        // from a module that resolves, a name answering itself is still a declaration
        assert_eq!(answer_at(site(4, "x2"), own(4, "x2")), Err("declaration"));
        // a module that resolves to no corpus file is a missing file: external
        assert_eq!(answer_at(site(6, "w"), json!([])), Ok((0, true)));
        // a name the corpus module re-exports from a package is external; one it lacks is "none"
        assert_eq!(answer_at(site(7, "useId"), json!([])), Ok((0, true)));
        assert_eq!(answer_at(site(7, "nope"), json!([])), Ok((0, false)));
        // so is one it exports from an import of a package, or may get from `export * from` a package
        assert_eq!(answer_at(site(7, "fireEvent"), json!([])), Ok((0, true)));
        assert_eq!(answer_at(site(10, "star"), json!([])), Ok((0, true)));
        // a module only declared in the corpus may augment one outside it: external
        assert_eq!(answer_at(site(8, "Languages"), json!([])), Ok((0, true)));
        // so may a file that is no TypeScript, through a wildcard `declare module "*.png"`
        assert_eq!(answer_at(site(9, "logo"), json!([])), Ok((0, true)));
    }

    #[test]
    fn declarations_are_dropped_and_other_sites_kept() {
        let a = "export function f() {}\nf();\n";
        let (mut c, _tmp, uri) = corpus("declarations", &[("a.ts", a)]);
        let site = |start, end| sp("a.ts", start, end);
        let kind = || ("calls".to_owned(), false);
        let at = |l, s, e| link(&uri("a.ts"), [l, s, l, e], [l, s, l, e]);
        // the name of `function f` answers itself
        let own = edge(
            site(16, 17),
            kind(),
            &json!([at(0, 16, 17)]),
            &mut c,
            &mut asker(vec![]),
        )
        .unwrap();
        assert_eq!(own, Err("declaration"));
        let merged = edge(
            site(16, 17),
            kind(),
            &json!([at(0, 16, 17), at(1, 0, 1)]),
            &mut c,
            &mut asker(vec![]),
        );
        assert_eq!(merged.unwrap(), Err("declaration with other definitions"));
        let call = edge(
            site(23, 24),
            kind(),
            &json!([at(0, 16, 17)]),
            &mut c,
            &mut asker(vec![]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            call,
            Edge {
                site: site(23, 24),
                kind: "calls".into(),
                method_call: false,
                targets: vec![site(16, 17)],
                external: false,
            }
        );
        let none = edge(
            site(23, 24),
            kind(),
            &Value::Null,
            &mut c,
            &mut asker(vec![]),
        )
        .unwrap()
        .unwrap();
        assert_eq!((none.targets.len(), none.external), (0, false));
    }

    #[test]
    fn sites_are_the_covered_names_of_both_grammars() {
        let (mut c, _tmp, _) = corpus(
            "sites",
            &[
                ("a.ts", "f(\"s\", 1, this);\n"),
                ("b.tsx", "const e = <C a={x} />;\n"),
            ],
        );
        let kinds = &table().typescript;
        let ts = sites(c.get("a.ts").unwrap().tree.as_ref().unwrap(), kinds);
        assert_eq!(ts, [(0, 1, "calls".to_owned(), false)]);
        let tsx = sites(c.get("b.tsx").unwrap().tree.as_ref().unwrap(), kinds);
        let names: Vec<_> = tsx.iter().map(|s| (s.0, s.1, s.2.as_str())).collect();
        assert_eq!(
            names,
            [
                (6, 7, "references"),
                (11, 12, "references"),
                (13, 14, "references"),
                (16, 17, "references")
            ]
        );
    }
}
