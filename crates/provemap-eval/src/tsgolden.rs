//! TypeScript goldens (spec, "Oracle contract"): `tsc --lsp --stdio` (TypeScript 7) answers
//! `textDocument/definition` at every identifier of a fetched corpus at a covered node type; the answers become the
//! compact golden lines of [`crate::golden::render_compact`], with UTF-8 byte offsets in the BOM-less file text.
//!
//! Rules (also in docs/development.md, "Corpora and oracles"):
//! - Files: every `.ts`, `.mts`, `.cts` and `.tsx` file of the tree, declaration files included, parsed with
//!   tree-sitter-typescript (TSX grammar for `.tsx`). Sites: every node of a `[typescript]` site type of
//!   eval/kinds.toml that the table classifies, asked at its first character after the file is opened, except one
//!   inside a tree-sitter `ERROR` node, dropped and counted (see [`sites`]).
//! - A site whose targets include its own span is a declaration (a name being declared, one of several merged
//!   declarations or overloads): it is dropped and counted.
//! - A target under the corpus root gives its path and name span: a `LocationLink`'s `targetSelectionRange`, or a
//!   `Location`'s `range`. Any other target (TypeScript's `lib.*.d.ts`) is left out: an edge has its in-corpus
//!   targets or none, with no "external"/"none" split (owner decision 2026-12-05). A site with several definitions (a
//!   shorthand property, merged declarations, a call through a value alias, a class and its constructor) keeps them
//!   all. Module answers, names of import and export clauses and targets without a name token are handled as
//!   [`targets`] says.
//! - tsc runs on the fetched tree in place without `PATH`; the caller re-checks the tree digest afterwards.
//! - `method_call` is false: no `[typescript]` rule sets it (A1 excludes only Rust method calls).
//! - Positions are UTF-16 code units in lines split at `\n`, `\r\n` and `\r`; a position past its line or inside a
//!   character fails the run.

use std::collections::BTreeMap;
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
        let Some(path) = uri.strip_prefix("file://") else {
            return Ok(None);
        };
        let lower = String::from_utf8(percent_decode(path)?)?.to_lowercase();
        // `/c:/x` on Windows
        let lower = lower
            .strip_prefix('/')
            .filter(|p| p.get(1..2) == Some(":"))
            .unwrap_or(&lower);
        let Some(rel) = lower.strip_prefix(&self.key) else {
            return Ok(None);
        };
        self.names
            .get(rel)
            .cloned()
            .map(Some)
            .with_context(|| format!("{uri} is under the corpus root but not one of its files"))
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

/// The in-corpus targets of a definition answer: the name spans of its definitions in the corpus. A definition outside
/// the corpus (TypeScript's `lib.*.d.ts`; nothing else is installed) is left out: TypeScript goldens record no
/// "external" (owner decision 2026-12-05). tsc answers a module (a namespace import, `import x = require(…)`,
/// `export * as ns`) with its file from the first statement to the end; that becomes the empty span at the start of
/// the file, the name span of a nameless module (docs/architecture.md §3); so does a whole JSON file. A target that is
/// not a name becomes a name as [`name_span`] says, or is kept and counted by node type in [`Corpus::nameless`].
///
/// A target that is a name in an import (`import`, `import x = require(…)`, `import X = a.b`, `export import X = …`;
/// tsc answers a shorthand property `{ x }` with the import binding of `x`, and an import it cannot follow with the
/// binding itself) is asked again with `ask`, the definition request at that binding, and replaced by that answer; a
/// binding answering one already asked adds nothing, and following more than [`FOLLOW`] bindings in a row fails. A
/// target that is a name of an export clause ([`in_export_clause`]) adds nothing: tsc answers with one only when it
/// cannot follow it. So a name of an import or export clause that tsc cannot follow has no target, never its own span.
pub fn targets(answer: &Value, corpus: &mut Corpus, ask: &mut Ask) -> Result<Vec<Span>> {
    follow(answer, corpus, ask, &[])
}

/// A definition request: its parameters, and tsc's answer.
pub type Ask<'a> = dyn FnMut(Value) -> Result<Value> + 'a;

/// How many import bindings [`targets`] follows in a row before it fails.
pub const FOLLOW: usize = 4;

/// What a target location is: a span (with the node type of a target without a name token), an import binding, or
/// nothing to keep.
enum Located {
    Span(usize, usize, Option<String>),
    Binding(Span, (usize, usize)),
    Nothing,
}

fn follow(answer: &Value, corpus: &mut Corpus, ask: &mut Ask, seen: &[Span]) -> Result<Vec<Span>> {
    let kinds = corpus.kinds;
    let items: Vec<&Value> = match answer {
        Value::Null => vec![],
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![answer],
        _ => bail!("an unexpected definition answer: {answer}"),
    };
    let mut spans = vec![];
    for it in items {
        let (uri, range) = match it.get("targetUri") {
            Some(uri) => (uri, &it["targetSelectionRange"]),
            None => (&it["uri"], &it["range"]),
        };
        let uri = uri
            .as_str()
            .with_context(|| format!("a location without a URI: {it}"))?;
        let Some(path) = corpus.corpus_path(uri)? else {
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
            match &f.tree {
                _ if end == text.len() && start == first => Located::Span(0, 0, None),
                Some(tree) if in_import(tree, start, end) => Located::Binding(
                    Span {
                        path: path.clone(),
                        start,
                        end,
                    },
                    f.text.position(start),
                ),
                // tsc answers a name of an export clause only when it cannot follow it
                Some(tree) if in_export_clause(tree, start, end) => Located::Nothing,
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
            Located::Nothing => continue,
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
                spans.extend(follow(&next, corpus, ask, &seen)?);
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
    Ok(spans)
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

/// The named node at exactly `start..end`.
fn node_at(tree: &tree_sitter::Tree, start: usize, end: usize) -> Option<tree_sitter::Node<'_>> {
    tree.root_node()
        .named_descendant_for_byte_range(start, end)
        .filter(|n| n.start_byte() == start && n.end_byte() == end)
}

/// Whether the node at exactly `start..end` is inside an import declaration.
fn in_import(tree: &tree_sitter::Tree, start: usize, end: usize) -> bool {
    let mut node = node_at(tree, start, end);
    while let Some(n) = node {
        if matches!(n.kind(), "import_statement" | "import_alias") {
            return true;
        }
        node = n.parent();
    }
    false
}

/// Whether the node at exactly `start..end` is a name of an export clause: of an export specifier (`export { x }`,
/// `export { x as y } from`), of `export * as x from`, or the `x` of `export default x` or `export = x`.
fn in_export_clause(tree: &tree_sitter::Tree, start: usize, end: usize) -> bool {
    node_at(tree, start, end)
        .and_then(|n| n.parent())
        .is_some_and(|p| {
            matches!(
                p.kind(),
                "export_specifier" | "namespace_export" | "export_statement"
            )
        })
}

/// The edge of one site from its answer, or why the site is dropped: targets that include the site's own span mark a
/// declaration. A site without targets has one state, `external` in [`Edge`]: its definition, if any, is not in the
/// corpus.
pub fn edge(
    site: Span,
    kind: (String, bool),
    answer: &Value,
    corpus: &mut Corpus,
    ask: &mut Ask,
) -> Result<std::result::Result<Edge, &'static str>> {
    let context = || format!("the answer at {}:{}", site.path, site.start);
    let targets = targets(answer, corpus, ask).with_context(context)?;
    if targets.contains(&site) {
        return Ok(Err(if targets.len() == 1 {
            "declaration"
        } else {
            "declaration with other definitions"
        }));
    }
    Ok(Ok(Edge {
        site,
        kind: kind.0,
        method_call: kind.1,
        external: targets.is_empty(),
        targets,
    }))
}

/// The covered sites of a parsed file: `(start, end, kind, method_call)`, sorted, and how many sites inside an `ERROR`
/// node were left out (owner decision 2026-12-05): there tree-sitter's node types are unreliable (under tree-sitter-typescript 3.1.0 an
/// interface with consecutive generic call signatures wrapped the rest of its file in one, where keywords become
/// names that tsc answers as the construct they start; 5.0.0 puts a block-bodied arrow that `tsc` rejects, as in
/// `x = () => {}();`, in one), so are the sites and their kinds.
pub fn sites(tree: &tree_sitter::Tree, kinds: &Lang) -> (Vec<(usize, usize, String, bool)>, usize) {
    let mut out = vec![];
    let mut in_errors = vec![];
    let mut cursor = tree.walk();
    'walk: loop {
        let n = cursor.node();
        if n.is_named()
            && kinds.is_site(n.kind())
            && let Some(k) = kinds.classify(tree, n.start_byte(), n.end_byte())
        {
            if in_error(tree, n.start_byte(), n.end_byte()) {
                in_errors.push((n.start_byte(), n.end_byte()));
            } else {
                out.push((
                    n.start_byte(),
                    n.end_byte(),
                    k.kind.to_owned(),
                    k.method_call,
                ));
            }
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
    in_errors.sort();
    in_errors.dedup();
    (out, in_errors.len())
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
    /// Files tree-sitter parses with errors.
    pub files_with_errors: Vec<String>,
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
        let (found, in_errors) = sites(tree, kinds);
        if in_errors > 0 {
            *stats.dropped.entry("inside a parse error").or_default() += in_errors;
        }
        if tree.root_node().has_error() {
            stats.files_with_errors.push(path.clone());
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
        stats.sites += found.len() + in_errors;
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
    fn answers_become_name_spans_in_the_corpus() {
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
        let mut ask = asker(vec![(
            ("src/b.ts", 0, 9),
            json!([link(&uri("src/b.ts"), [0, 9, 0, 12], [0, 9, 0, 12])]),
        )]);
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
            vec![sp("src/a.ts", foo, foo + 3)]
        );
        // a plain Location, alone or in a list, with the path in another case
        let location =
            json!({"uri": uri("SRC/A.TS"), "range": {"start": pos(1, 16), "end": pos(1, 19)}});
        assert_eq!(t(location.clone()), vec![sp("src/a.ts", foo, foo + 3)]);
        assert_eq!(t(json!([location])), vec![sp("src/a.ts", foo, foo + 3)]);
        // the corpus spelling of a path tsc spells in another case
        assert_eq!(
            t(json!([link(
                &uri("lib/mixed.ts"),
                [0, 4, 0, 5],
                [0, 4, 0, 5]
            )])),
            vec![sp("Lib/Mixed.ts", 4, 5)]
        );
        // outside the corpus (TypeScript's lib files, or another scheme): left out
        let lib = "file:///c%3A/tools/typescript/lib/lib.dom.d.ts";
        assert_eq!(t(json!([link(lib, [0, 0, 0, 9], [0, 0, 0, 9])])), vec![]);
        assert_eq!(
            t(json!([link(
                "bundled:///libs/lib.d.ts",
                [0, 0, 0, 1],
                [0, 0, 0, 1]
            )])),
            vec![]
        );
        // in and out: the target in the corpus
        assert_eq!(
            t(json!([
                link(lib, [0, 0, 0, 9], [0, 0, 0, 9]),
                link(&uri("src/a.ts"), [1, 16, 1, 19], [1, 16, 1, 19])
            ])),
            vec![sp("src/a.ts", foo, foo + 3)]
        );
        // no definition
        assert_eq!(t(Value::Null), vec![]);
        assert_eq!(t(json!([])), vec![]);
        // a module: the file from its first statement to its end becomes the empty span at its start
        assert_eq!(
            t(json!([link(&uri("src/a.ts"), [1, 0, 3, 0], [1, 0, 3, 0])])),
            vec![sp("src/a.ts", 0, 0)]
        );
        assert_eq!(
            t(json!([link(&uri("data.json"), [0, 0, 1, 0], [0, 0, 1, 0])])),
            vec![sp("data.json", 0, 0)]
        );
        // a constructor's whole declaration becomes its name
        let ctor = a.find("constructor").unwrap();
        assert_eq!(
            t(json!([link(
                &uri("src/a.ts"),
                [2, 17, 2, 42],
                [2, 17, 2, 42]
            )])),
            vec![sp("src/a.ts", ctor, ctor + 11)]
        );
        // the binding of an import tsc cannot follow (a package) adds nothing
        assert_eq!(
            t(json!([link(
                &uri("src/b.ts"),
                [0, 9, 0, 12],
                [0, 9, 0, 12]
            )])),
            vec![]
        );
        // a name that is not an identifier is kept and counted
        assert_eq!(
            t(json!([link(&uri("data.json"), [0, 1, 0, 4], [0, 1, 0, 4])])),
            vec![sp("data.json", 1, 4)]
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
            targets(&answer, &mut c, &mut asker(vec![])).unwrap()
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
        assert_eq!(t(json!([at("src/f.ts", 0, 9, 10)])).unwrap(), vec![s_def]);
        assert_eq!(t(json!([at("src/f.ts", 1, 14, 15)])).unwrap(), vec![x_def]);
        // a binding that answers itself (a package) adds nothing
        assert_eq!(t(json!([at("src/f.ts", 2, 9, 10)])).unwrap(), vec![]);
        // two bindings that answer each other add nothing; a chain longer than FOLLOW fails
        assert_eq!(t(json!([at("src/f.ts", 3, 9, 11)])).unwrap(), vec![]);
        assert!(t(json!([at("src/f.ts", 3, 17, 19)])).is_err());
    }

    #[test]
    fn names_of_import_and_export_clauses_are_sites_with_their_corpus_targets() {
        // tsc 7.0.2's answers (originSelectionRange left out) in a synthetic project with a tsconfig.json: every import
        // and export clause form (`import`, `import * as`, `import x = require`, `import X = a.b`, `export import`,
        // `export { x }` and `export { x } from`, `export * as x from`, `export default x`, `export = x`), bindings
        // inside a `declare module` block, names reached through a namespace import, and a barrel. A name tsc cannot
        // follow (it answers itself or nothing, after import bindings are followed) is a site without targets, never a
        // declaration; a name declared with `export const` or in `export default { a: 1 }` stays one
        let files = [
            (
                "src/a4.ts",
                "export const t = 1;\nexport default function f() {}\n",
            ),
            ("src/b2.ts", "export const q = 3;\n"),
            ("src/a2.ts", "export * from \"./b2\";\n"),
            (
                "src/re.ts",
                "export { m6 } from \"./a4\";\nexport * as NSP from \"pkg\";\nexport { default as z } from \"pkg\";\nexport { rx } from \"pkg\";\nexport { t as t2 } from \"./a4\";\nexport * as NSX from \"./a4\";\n",
            ),
            (
                "src/d.ts",
                "import { useState } from \"react\";\nimport * as NS from \"react\";\nimport x = require(\"lodash\");\nimport { t } from \"./a4\";\nexport { useState, NS as N3, x, t };\n",
            ),
            (
                "src/d3.ts",
                "import * as NS from \"react\";\nexport import Y3 = NS.useState;\nimport Y = NS.useState;\nexport { Y };\n",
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
                "src/amb.d.ts",
                "declare module \"m\" {\n    import { y } from \"pkg\";\n    import { gone } from \"./a4\";\n    export { y, gone };\n}\n",
            ),
            ("src/obj.ts", "export default { a: 1 };\n"),
            (
                "src/f.ts",
                "import { m2 } from \"./a2\";\nimport { useState as us, t as tt } from \"./d\";\nimport dflt from \"./e\";\nimport d2 from \"./e2\";\nimport * as n2 from \"./e2\";\nimport e3 = require(\"./e2\");\nimport { m6, NSP, z, rx, t2, NSX } from \"./re\";\nimport { Y3, Y } from \"./d3\";\nimport { y, gone } from \"m\";\nimport * as R from \"react\";\nimport { default as dd } from \"./e\";\nimport { default as dd2 } from \"./e2\";\nus; tt; dflt; d2; n2.map; e3; NSP; z; t2; NSX; Y3; Y; y; gone; R.useState; dd; dd2;\n",
            ),
        ];
        let (mut c, _tmp, uri) = corpus("forms", &files);
        let mut ask = asker(vec![
            (
                ("src/amb.d.ts", 1, 13),
                json!([link(&uri("src/amb.d.ts"), [1, 4, 1, 28], [1, 13, 1, 14])]),
            ),
            (
                ("src/amb.d.ts", 2, 13),
                json!([link(&uri("src/amb.d.ts"), [2, 4, 2, 32], [2, 13, 2, 17])]),
            ),
            (
                ("src/d.ts", 0, 9),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
            ),
            (
                ("src/d.ts", 1, 12),
                json!([link(&uri("src/d.ts"), [1, 0, 1, 28], [1, 12, 1, 14])]),
            ),
            (
                ("src/d.ts", 2, 7),
                json!([link(&uri("src/d.ts"), [2, 0, 2, 29], [2, 7, 2, 8])]),
            ),
            (
                ("src/d3.ts", 0, 12),
                json!([link(&uri("src/d3.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
            ),
            (
                ("src/d3.ts", 1, 14),
                json!([link(&uri("src/d3.ts"), [1, 0, 1, 31], [1, 14, 1, 16])]),
            ),
            (
                ("src/d3.ts", 2, 7),
                json!([link(&uri("src/d3.ts"), [2, 0, 2, 23], [2, 7, 2, 8])]),
            ),
            (
                ("src/e.ts", 0, 9),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
            ),
            (
                ("src/e2.ts", 0, 7),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 29], [0, 7, 0, 8])]),
            ),
            (
                ("src/f.ts", 0, 9),
                json!([link(&uri("src/f.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
            ),
            (
                ("src/f.ts", 1, 21),
                json!([link(&uri("src/f.ts"), [1, 0, 1, 46], [1, 21, 1, 23])]),
            ),
            (
                ("src/f.ts", 2, 7),
                json!([link(&uri("src/f.ts"), [2, 0, 2, 23], [2, 7, 2, 11])]),
            ),
            (
                ("src/f.ts", 3, 7),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 22], [3, 7, 3, 9])]),
            ),
            (
                ("src/f.ts", 4, 12),
                json!([link(&uri("src/f.ts"), [4, 0, 4, 27], [4, 12, 4, 14])]),
            ),
            (
                ("src/f.ts", 5, 7),
                json!([link(&uri("src/f.ts"), [5, 0, 5, 28], [5, 7, 5, 9])]),
            ),
            (
                ("src/f.ts", 6, 9),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 9, 6, 11])]),
            ),
            (
                ("src/f.ts", 6, 13),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 13, 6, 16])]),
            ),
            (
                ("src/f.ts", 6, 18),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 18, 6, 19])]),
            ),
            (
                ("src/f.ts", 6, 21),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 21, 6, 23])]),
            ),
            (
                ("src/f.ts", 7, 9),
                json!([link(&uri("src/f.ts"), [7, 0, 7, 29], [7, 9, 7, 11])]),
            ),
            (
                ("src/f.ts", 7, 13),
                json!([link(&uri("src/f.ts"), [7, 0, 7, 29], [7, 13, 7, 14])]),
            ),
            (
                ("src/f.ts", 8, 9),
                json!([link(&uri("src/f.ts"), [8, 0, 8, 28], [8, 9, 8, 10])]),
            ),
            (
                ("src/f.ts", 8, 12),
                json!([link(&uri("src/f.ts"), [8, 0, 8, 28], [8, 12, 8, 16])]),
            ),
            (
                ("src/f.ts", 9, 12),
                json!([link(&uri("src/f.ts"), [9, 0, 9, 27], [9, 12, 9, 13])]),
            ),
            (
                ("src/f.ts", 10, 20),
                json!([link(&uri("src/f.ts"), [10, 0, 10, 36], [10, 20, 10, 22])]),
            ),
            (
                ("src/f.ts", 11, 20),
                json!([link(&uri("src/f.ts"), [11, 0, 11, 38], [11, 20, 11, 23])]),
            ),
        ]);
        let cases = [
            (
                ("src/a4.ts", 0, 13, "t"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Err("declaration"),
            ),
            (
                ("src/a4.ts", 1, 24, "f"),
                json!([link(&uri("src/a4.ts"), [1, 0, 1, 30], [1, 24, 1, 25])]),
                Err("declaration"),
            ),
            (
                ("src/amb.d.ts", 1, 13, "y"),
                json!([link(&uri("src/amb.d.ts"), [1, 4, 1, 28], [1, 13, 1, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/amb.d.ts", 2, 13, "gone"),
                json!([link(&uri("src/amb.d.ts"), [2, 4, 2, 32], [2, 13, 2, 17])]),
                Ok(vec![]),
            ),
            (
                ("src/amb.d.ts", 3, 13, "y"),
                json!([link(&uri("src/amb.d.ts"), [3, 4, 3, 23], [3, 13, 3, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/amb.d.ts", 3, 16, "gone"),
                json!([link(&uri("src/amb.d.ts"), [3, 4, 3, 23], [3, 16, 3, 20])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 0, 9, "useState"),
                json!([link(&uri("src/d.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 1, 12, "NS"),
                json!([link(&uri("src/d.ts"), [1, 0, 1, 28], [1, 12, 1, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 2, 7, "x"),
                json!([link(&uri("src/d.ts"), [2, 0, 2, 29], [2, 7, 2, 8])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 3, 9, "t"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/d.ts", 4, 9, "useState"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 36], [4, 9, 4, 17])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 4, 19, "NS"),
                json!([link(&uri("src/d.ts"), [1, 0, 1, 28], [1, 12, 1, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 4, 25, "N3"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 36], [4, 25, 4, 27])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 4, 29, "x"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 36], [4, 29, 4, 30])]),
                Ok(vec![]),
            ),
            (
                ("src/d.ts", 4, 32, "t"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/d3.ts", 0, 12, "NS"),
                json!([link(&uri("src/d3.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/d3.ts", 1, 14, "Y3"),
                json!([link(&uri("src/d3.ts"), [1, 0, 1, 31], [1, 14, 1, 16])]),
                Ok(vec![]),
            ),
            (
                ("src/d3.ts", 1, 19, "NS"),
                json!([link(&uri("src/d3.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
                Ok(vec![]),
            ),
            (("src/d3.ts", 1, 22, "useState"), json!([]), Ok(vec![])),
            (
                ("src/d3.ts", 2, 7, "Y"),
                json!([link(&uri("src/d3.ts"), [2, 0, 2, 23], [2, 7, 2, 8])]),
                Ok(vec![]),
            ),
            (
                ("src/d3.ts", 2, 11, "NS"),
                json!([link(&uri("src/d3.ts"), [0, 0, 0, 28], [0, 12, 0, 14])]),
                Ok(vec![]),
            ),
            (("src/d3.ts", 2, 14, "useState"), json!([]), Ok(vec![])),
            (
                ("src/d3.ts", 3, 9, "Y"),
                json!([link(&uri("src/d3.ts"), [3, 0, 3, 13], [3, 9, 3, 10])]),
                Ok(vec![]),
            ),
            (
                ("src/e.ts", 0, 9, "useState"),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
                Ok(vec![]),
            ),
            (
                ("src/e.ts", 1, 15, "useState"),
                json!([link(&uri("src/e.ts"), [0, 0, 0, 33], [0, 9, 0, 17])]),
                Ok(vec![]),
            ),
            (
                ("src/e2.ts", 0, 7, "x"),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 29], [0, 7, 0, 8])]),
                Ok(vec![]),
            ),
            (
                ("src/e2.ts", 1, 9, "x"),
                json!([link(&uri("src/e2.ts"), [0, 0, 0, 29], [0, 7, 0, 8])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 0, 9, "m2"),
                json!([link(&uri("src/f.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 1, 9, "useState"),
                json!([link(&uri("src/d.ts"), [4, 0, 4, 36], [4, 9, 4, 17])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 1, 21, "us"),
                json!([link(&uri("src/f.ts"), [1, 0, 1, 46], [1, 21, 1, 23])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 1, 25, "t"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/f.ts", 1, 30, "tt"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/f.ts", 2, 7, "dflt"),
                json!([link(&uri("src/f.ts"), [2, 0, 2, 23], [2, 7, 2, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 3, 7, "d2"),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 22], [3, 7, 3, 9])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 4, 12, "n2"),
                json!([link(&uri("src/f.ts"), [4, 0, 4, 27], [4, 12, 4, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 5, 7, "e3"),
                json!([link(&uri("src/f.ts"), [5, 0, 5, 28], [5, 7, 5, 9])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 6, 9, "m6"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 9, 6, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 6, 13, "NSP"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 13, 6, 16])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 6, 18, "z"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 18, 6, 19])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 6, 21, "rx"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 21, 6, 23])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 6, 25, "t2"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/f.ts", 6, 29, "NSX"),
                json!([link(&uri("src/a4.ts"), [0, 0, 2, 0], [0, 0, 2, 0])]),
                Ok(vec![sp("src/a4.ts", 0, 0)]),
            ),
            (
                ("src/f.ts", 7, 9, "Y3"),
                json!([link(&uri("src/f.ts"), [7, 0, 7, 29], [7, 9, 7, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 7, 13, "Y"),
                json!([link(&uri("src/f.ts"), [7, 0, 7, 29], [7, 13, 7, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 8, 9, "y"),
                json!([link(&uri("src/f.ts"), [8, 0, 8, 28], [8, 9, 8, 10])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 8, 12, "gone"),
                json!([link(&uri("src/f.ts"), [8, 0, 8, 28], [8, 12, 8, 16])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 9, 12, "R"),
                json!([link(&uri("src/f.ts"), [9, 0, 9, 27], [9, 12, 9, 13])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 10, 9, "default"),
                json!([link(&uri("src/e.ts"), [1, 0, 1, 24], [1, 15, 1, 23])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 10, 20, "dd"),
                json!([link(&uri("src/f.ts"), [10, 0, 10, 36], [10, 20, 10, 22])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 11, 9, "default"),
                json!([link(&uri("src/e2.ts"), [1, 0, 1, 11], [1, 9, 1, 10])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 11, 20, "dd2"),
                json!([link(&uri("src/f.ts"), [11, 0, 11, 38], [11, 20, 11, 23])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 0, "us"),
                json!([link(&uri("src/f.ts"), [1, 0, 1, 46], [1, 21, 1, 23])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 4, "tt"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/f.ts", 12, 8, "dflt"),
                json!([link(&uri("src/f.ts"), [2, 0, 2, 23], [2, 7, 2, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 14, "d2"),
                json!([link(&uri("src/f.ts"), [3, 0, 3, 22], [3, 7, 3, 9])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 18, "n2"),
                json!([link(&uri("src/f.ts"), [4, 0, 4, 27], [4, 12, 4, 14])]),
                Ok(vec![]),
            ),
            (("src/f.ts", 12, 21, "map"), json!([]), Ok(vec![])),
            (
                ("src/f.ts", 12, 26, "e3"),
                json!([link(&uri("src/f.ts"), [5, 0, 5, 28], [5, 7, 5, 9])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 30, "NSP"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 13, 6, 16])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 35, "z"),
                json!([link(&uri("src/f.ts"), [6, 0, 6, 47], [6, 18, 6, 19])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 38, "t2"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/f.ts", 12, 42, "NSX"),
                json!([link(&uri("src/a4.ts"), [0, 0, 2, 0], [0, 0, 2, 0])]),
                Ok(vec![sp("src/a4.ts", 0, 0)]),
            ),
            (
                ("src/f.ts", 12, 47, "Y3"),
                json!([link(&uri("src/f.ts"), [7, 0, 7, 29], [7, 9, 7, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 51, "Y"),
                json!([link(&uri("src/f.ts"), [7, 0, 7, 29], [7, 13, 7, 14])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 54, "y"),
                json!([link(&uri("src/f.ts"), [8, 0, 8, 28], [8, 9, 8, 10])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 57, "gone"),
                json!([link(&uri("src/f.ts"), [8, 0, 8, 28], [8, 12, 8, 16])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 63, "R"),
                json!([link(&uri("src/f.ts"), [9, 0, 9, 27], [9, 12, 9, 13])]),
                Ok(vec![]),
            ),
            (("src/f.ts", 12, 65, "useState"), json!([]), Ok(vec![])),
            (
                ("src/f.ts", 12, 75, "dd"),
                json!([link(&uri("src/f.ts"), [10, 0, 10, 36], [10, 20, 10, 22])]),
                Ok(vec![]),
            ),
            (
                ("src/f.ts", 12, 79, "dd2"),
                json!([link(&uri("src/f.ts"), [11, 0, 11, 38], [11, 20, 11, 23])]),
                Ok(vec![]),
            ),
            (
                ("src/obj.ts", 0, 17, "a"),
                json!([link(&uri("src/obj.ts"), [0, 17, 0, 21], [0, 17, 0, 18])]),
                Err("declaration"),
            ),
            (
                ("src/re.ts", 0, 9, "m6"),
                json!([link(&uri("src/re.ts"), [0, 0, 0, 26], [0, 9, 0, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/re.ts", 1, 12, "NSP"),
                json!([link(&uri("src/re.ts"), [1, 0, 1, 27], [1, 12, 1, 15])]),
                Ok(vec![]),
            ),
            (("src/re.ts", 2, 9, "default"), json!([]), Ok(vec![])),
            (
                ("src/re.ts", 2, 20, "z"),
                json!([link(&uri("src/re.ts"), [2, 0, 2, 35], [2, 20, 2, 21])]),
                Ok(vec![]),
            ),
            (
                ("src/re.ts", 3, 9, "rx"),
                json!([link(&uri("src/re.ts"), [3, 0, 3, 25], [3, 9, 3, 11])]),
                Ok(vec![]),
            ),
            (
                ("src/re.ts", 4, 9, "t"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/re.ts", 4, 14, "t2"),
                json!([link(&uri("src/a4.ts"), [0, 0, 0, 19], [0, 13, 0, 14])]),
                Ok(vec![sp("src/a4.ts", 13, 14)]),
            ),
            (
                ("src/re.ts", 5, 12, "NSX"),
                json!([link(&uri("src/a4.ts"), [0, 0, 2, 0], [0, 0, 2, 0])]),
                Ok(vec![sp("src/a4.ts", 0, 0)]),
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
            .map(|e| e.targets);
            assert_eq!(got, want, "{path}:{line}:{character} {word}");
        }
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
        // a site without targets has one state, `external`: no definition in the corpus
        let without = edge(
            site(23, 24),
            kind(),
            &Value::Null,
            &mut c,
            &mut asker(vec![]),
        )
        .unwrap()
        .unwrap();
        assert_eq!((without.targets.len(), without.external), (0, true));
    }

    #[test]
    fn sites_inside_parse_errors_are_dropped() {
        // node types inside an `ERROR` node are unreliable, so its sites are left out (PR #13 reviews 5 and 6, findings
        // 11 and 14). The same code outside an `ERROR` node keeps its sites. tree-sitter-typescript 5.0.0 ends an error
        // at the arrow that `tsc` rejects (TS1005), where 3.1.0 wrapped the rest of the file after consecutive generic
        // call signatures in one, so the code after it is parsed and kept
        let interface = "const e = (p: P) => { q(p); }();\n";
        let body = "abstract class C {\n    abstract m(): void;\n    override toString() {\n        return \"\";\n    }\n}\nmodule MM {\n    export const v = 1;\n}\nasync function af() {\n    await af();\n}\ndeclare global {\n    interface W {}\n}\ndeclare const dc: number;\ntype Alias = { k: number };\nconst u = { k: 1 } satisfies Alias;\nfunction isA(x: unknown): x is Alias {\n    return true;\n}\nconst oo = { new: 1, default: 2, delete: 3 };\noo.new;\noo.default;\noo.delete;\nexport { af as default };\n";
        let a = format!("{interface}{body}");
        let (mut c, _tmp, _) = corpus("errors", &[("a.ts", a.as_str()), ("b.ts", body)]);
        let kinds = &table().typescript;
        let f = c.get("b.ts").unwrap();
        let (outside, none) = sites(f.tree.as_ref().unwrap(), kinds);
        let words: Vec<_> = outside.iter().map(|s| &body[s.0..s.1]).collect();
        assert_eq!(none, 0);
        for name in [
            "C", "m", "toString", "MM", "af", "Alias", "isA", "x", "oo", "new", "default", "delete",
        ] {
            assert!(words.contains(&name), "{name} in {words:?}");
        }
        for keyword in [
            "abstract",
            "override",
            "module",
            "async",
            "await",
            "declare",
            "satisfies",
            "is",
        ] {
            assert!(!words.contains(&keyword), "{keyword} in {words:?}");
        }
        let f = c.get("a.ts").unwrap();
        let tree = f.tree.as_ref().unwrap();
        let error = interface.find('(').unwrap();
        assert!(in_error(tree, error + 1, error + 2));
        let (inside, dropped) = sites(tree, kinds);
        let words: Vec<_> = inside.iter().map(|s| &a[s.0..s.1]).collect();
        // the four sites in the error (p, P, q, p) are left out, and those after it equal the file without it
        assert_eq!(dropped, 4, "{words:?}");
        // `e`, before the error, is kept
        assert!(
            inside.contains(&(6, 7, "references".to_owned(), false)),
            "{words:?}"
        );
        assert!(
            inside
                .iter()
                .all(|s| s.1 <= error || s.0 >= interface.len()),
            "{words:?}"
        );
        let after: Vec<_> = inside
            .iter()
            .filter(|s| s.0 >= interface.len())
            .map(|s| {
                (
                    s.0 - interface.len(),
                    s.1 - interface.len(),
                    s.2.clone(),
                    s.3,
                )
            })
            .collect();
        assert_eq!(after, outside, "{words:?}");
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
        let f = c.get("a.ts").unwrap();
        let ts = sites(f.tree.as_ref().unwrap(), kinds).0;
        assert_eq!(ts, [(0, 1, "calls".to_owned(), false)]);
        let f = c.get("b.tsx").unwrap();
        let tsx = sites(f.tree.as_ref().unwrap(), kinds).0;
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
