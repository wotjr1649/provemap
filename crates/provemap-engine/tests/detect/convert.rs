//! Development-time converter of 0002 S5-10: an exact-shape reader of the three vendored Linguist files and the renderer of the
//! committed table (src/detect/table.rs), the ambiguity report and the id registry. Test support only; nothing here is part of
//! the product. Anything the reader does not know is rejected with the file, the line and its text.
//!
//! The shapes it accepts beyond the strictest reading of S5-10, because the pinned data uses them or they are harmless: block list
//! items and `pattern` list items that are plain scalars (heuristics.yml lines 194-197), list items and map keys indented by two
//! or by four columns, and a quoted language name when it is a single scalar (a flow list of languages must be plain names).
//! Everything else is a read error. This is a development-time reader of one pinned file set, not a YAML parser.

use provemap_engine::detect::{Kind, UNKNOWN, build_regex};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    pub file: String,
    pub line: usize,
    pub text: String,
    pub why: String,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}: {} ({:?})",
            self.file, self.line, self.why, self.text
        )
    }
}

impl std::error::Error for ReadError {}

pub type R<T> = Result<T, ReadError>;

// ---------------------------------------------------------------- the block reader

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Q {
    Plain,
    Single,
    Double,
}

#[derive(Debug, Clone)]
pub enum Val {
    Null,
    Scalar(String, Q),
    Flow(Vec<(String, Q)>),
    List(Vec<Node>),
    Map(Vec<(String, Node)>),
}

#[derive(Debug, Clone)]
pub struct Node {
    pub v: Val,
    pub no: usize,
}

pub struct Doc {
    file: String,
    src: Vec<String>,
    pub root: Node,
}

impl Doc {
    fn err(&self, no: usize, why: &str) -> ReadError {
        ReadError {
            file: self.file.clone(),
            line: no,
            text: self
                .src
                .get(no.wrapping_sub(1))
                .cloned()
                .unwrap_or_default(),
            why: why.to_string(),
        }
    }
}

struct Ln {
    no: usize,
    indent: usize,
    text: String,
}

fn is_item(t: &str) -> bool {
    t == "-" || t.starts_with("- ")
}

/// Byte index of the ':' that ends a key (followed by a space or the end of the line).
fn key_sep(t: &str) -> Option<usize> {
    let b = t.as_bytes();
    (0..b.len()).find(|&i| b[i] == b':' && (i + 1 == b.len() || b[i + 1] == b' '))
}

/// A single-quoted scalar at the start of s: its value and the byte length including both quotes.
fn single(s: &str) -> Option<(String, usize)> {
    let b = s.as_bytes();
    let (mut out, mut i) = (String::new(), 1);
    while i < b.len() {
        if b[i] == b'\'' {
            if b.get(i + 1) == Some(&b'\'') {
                out.push('\'');
                i += 2;
                continue;
            }
            return Some((out, i + 1));
        }
        out.push(b[i] as char);
        i += 1;
    }
    None
}

struct P<'d> {
    doc: &'d Doc,
    ls: Vec<Ln>,
    pos: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<(usize, usize)> {
        self.ls.get(self.pos).map(|l| (l.indent, l.no))
    }

    fn block(&mut self, indent: usize) -> R<Node> {
        if is_item(&self.ls[self.pos].text) {
            self.list(indent)
        } else {
            self.map(indent)
        }
    }

    fn after_key(&mut self, key_indent: usize, rest: &str, no: usize) -> R<Node> {
        if !rest.is_empty() {
            return self.inline(rest, no);
        }
        match self.ls.get(self.pos) {
            Some(n) if n.indent > key_indent => {
                let i = n.indent;
                self.block(i)
            }
            Some(n) if n.indent == key_indent && is_item(&n.text) => self.list(key_indent),
            _ => Ok(Node { v: Val::Null, no }),
        }
    }

    fn list(&mut self, i: usize) -> R<Node> {
        let no0 = self.ls[self.pos].no;
        let mut items = Vec::new();
        while let Some(ln) = self.ls.get(self.pos) {
            if ln.indent != i || !is_item(&ln.text) {
                break;
            }
            let (no, text) = (ln.no, ln.text.clone());
            let after = &text[1..];
            let rest = after.trim_start_matches(' ');
            let col = i + 1 + (after.len() - rest.len());
            if rest.is_empty() {
                self.pos += 1;
                items.push(match self.peek() {
                    Some((n, _)) if n > i => self.block(n)?,
                    _ => Node { v: Val::Null, no },
                });
            } else if is_item(rest) {
                return Err(self.doc.err(no, "nested list item"));
            } else if !rest.starts_with(['\'', '"']) && key_sep(rest).is_some() {
                // a mapping item: its keys sit at the column of the text after "- "
                self.ls[self.pos] = Ln {
                    no,
                    indent: col,
                    text: rest.to_string(),
                };
                items.push(self.map(col)?);
            } else {
                self.pos += 1;
                items.push(self.inline(rest, no)?);
            }
        }
        Ok(Node {
            v: Val::List(items),
            no: no0,
        })
    }

    fn map(&mut self, i: usize) -> R<Node> {
        let no0 = self.ls[self.pos].no;
        let mut ents: Vec<(String, Node)> = Vec::new();
        while let Some(ln) = self.ls.get(self.pos) {
            if ln.indent != i || is_item(&ln.text) {
                break;
            }
            let (no, text) = (ln.no, ln.text.clone());
            let Some(k) = key_sep(&text) else {
                return Err(self.doc.err(no, "expected 'key: value'"));
            };
            let key = text[..k].to_string();
            if key.is_empty()
                || key.starts_with(['\'', '"', '#', '-', '[', '{'])
                || key.ends_with(' ')
            {
                return Err(self.doc.err(no, "unsupported key"));
            }
            if ents.iter().any(|(k2, _)| *k2 == key) {
                return Err(self.doc.err(no, "duplicate key"));
            }
            let rest = text[k + 1..].trim_start_matches(' ');
            self.pos += 1;
            // a block value is reported at its key
            let mut v = self.after_key(i, rest, no)?;
            v.no = no;
            ents.push((key, v));
        }
        if ents.is_empty() {
            return Err(self.doc.err(no0, "expected a mapping"));
        }
        Ok(Node {
            v: Val::Map(ents),
            no: no0,
        })
    }

    fn inline(&self, s: &str, no: usize) -> R<Node> {
        let e = |why: &str| self.doc.err(no, why);
        let v = match s.as_bytes()[0] {
            b'\'' => {
                let (v, end) = single(s).ok_or_else(|| e("unclosed single quote"))?;
                if !s[end..].trim().is_empty() {
                    return Err(e("text after the closing quote"));
                }
                Val::Scalar(v, Q::Single)
            }
            b'"' => {
                let end = s[1..].find('"').ok_or_else(|| e("unclosed double quote"))?;
                let body = &s[1..1 + end];
                if body.contains('\\') {
                    return Err(e("backslash in a double-quoted scalar"));
                }
                if !s[end + 2..].trim().is_empty() {
                    return Err(e("text after the closing quote"));
                }
                Val::Scalar(body.to_string(), Q::Double)
            }
            b'[' => self.flow(s, no)?,
            b'#' | b'&' | b'*' | b'!' | b'|' | b'>' | b'%' | b'@' | b'`' | b'{' | b'}' | b',' => {
                return Err(e("unsupported scalar start"));
            }
            _ => {
                if s.contains(" #") {
                    return Err(e("comment after a plain scalar"));
                }
                if s.contains(": ") || s.ends_with(':') {
                    return Err(e("': ' inside a plain scalar"));
                }
                Val::Scalar(s.to_string(), Q::Plain)
            }
        };
        Ok(Node { v, no })
    }

    fn flow(&self, s: &str, no: usize) -> R<Val> {
        let e = |why: &str| self.doc.err(no, why);
        let mut i = 1;
        let mut items = Vec::new();
        loop {
            i += s[i..].len() - s[i..].trim_start_matches(' ').len();
            if s[i..].starts_with(']') {
                i += 1;
                break;
            }
            if s[i..].starts_with('\'') {
                let (v, n) = single(&s[i..]).ok_or_else(|| e("unclosed single quote"))?;
                items.push((v, Q::Single));
                i += n;
            } else {
                let n = s[i..].find([',', ']']).ok_or_else(|| e("unclosed '['"))?;
                let p = s[i..i + n].trim();
                if p.is_empty() || p.contains(['\'', '"', '[']) {
                    return Err(e("unsupported flow item"));
                }
                items.push((p.to_string(), Q::Plain));
                i += n;
            }
            i += s[i..].len() - s[i..].trim_start_matches(' ').len();
            if s[i..].starts_with(',') {
                i += 1;
            } else if s[i..].starts_with(']') {
                i += 1;
                break;
            } else {
                return Err(e("expected ',' or ']'"));
            }
        }
        if !s[i..].trim().is_empty() {
            return Err(e("text after ']'"));
        }
        Ok(Val::Flow(items))
    }
}

pub fn parse_doc(file: &str, text: &str) -> R<Doc> {
    let mut src: Vec<String> = text.split('\n').map(str::to_string).collect();
    if src.last().is_some_and(String::is_empty) {
        src.pop();
    }
    let mut doc = Doc {
        file: file.to_string(),
        src,
        root: Node {
            v: Val::Null,
            no: 0,
        },
    };
    let mut ls = Vec::new();
    for (i, raw) in doc.src.iter().enumerate() {
        let no = i + 1;
        if !raw.is_ascii() {
            return Err(doc.err(no, "non-ASCII byte"));
        }
        if raw.contains('\r') {
            return Err(doc.err(no, "carriage return"));
        }
        if raw.contains('\t') {
            return Err(doc.err(no, "tab"));
        }
        let t = raw.trim_end_matches(' ');
        let body = t.trim_start_matches(' ');
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        ls.push(Ln {
            no,
            indent: t.len() - body.len(),
            text: body.to_string(),
        });
    }
    if ls.first().is_some_and(|l| l.text == "---" && l.indent == 0) {
        ls.remove(0);
    }
    if ls.is_empty() {
        return Err(doc.err(1, "no content"));
    }
    let mut p = P {
        doc: &doc,
        ls,
        pos: 0,
    };
    let first = p.ls[0].indent;
    let root = p.block(first)?;
    if let Some((_, no)) = p.peek() {
        return Err(doc.err(no, "unexpected indentation or shape"));
    }
    doc.root = root;
    Ok(doc)
}

// ---------------------------------------------------------------- languages.yml, generic.yml

#[derive(Debug, Clone)]
pub struct LangRow {
    pub name: String,
    pub language_id: u32,
    pub kind: Kind,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub interpreters: Vec<String>,
}

fn entries<'a>(doc: &Doc, n: &'a Node) -> R<&'a [(String, Node)]> {
    match &n.v {
        Val::Map(e) => Ok(e),
        _ => Err(doc.err(n.no, "expected a mapping")),
    }
}

/// A plain or double-quoted scalar (languages.yml, generic.yml).
fn plain_or_double<'a>(doc: &Doc, n: &'a Node) -> R<&'a str> {
    match &n.v {
        Val::Scalar(s, Q::Plain | Q::Double) => Ok(s),
        _ => Err(doc.err(n.no, "expected a plain or double-quoted scalar")),
    }
}

fn scalar_list(doc: &Doc, n: &Node) -> R<Vec<String>> {
    match &n.v {
        Val::List(items) => items
            .iter()
            .map(|i| plain_or_double(doc, i).map(str::to_string))
            .collect(),
        _ => Err(doc.err(n.no, "expected a block list")),
    }
}

fn ext_list(doc: &Doc, n: &Node) -> R<Vec<String>> {
    let l = scalar_list(doc, n)?;
    for (s, item) in l.iter().zip(list_nodes(n)) {
        if s.len() < 2 || !s.starts_with('.') {
            return Err(doc.err(
                item.no,
                "an extension must start with '.' and name something",
            ));
        }
    }
    Ok(l)
}

fn list_nodes(n: &Node) -> &[Node] {
    match &n.v {
        Val::List(l) => l,
        _ => &[],
    }
}

pub fn read_languages(file: &str, text: &str) -> R<Vec<LangRow>> {
    let doc = parse_doc(file, text)?;
    let mut rows: Vec<LangRow> = Vec::new();
    for (name, node) in entries(&doc, &doc.root)? {
        let mut row = LangRow {
            name: name.clone(),
            language_id: 0,
            kind: Kind::Data,
            extensions: vec![],
            filenames: vec![],
            interpreters: vec![],
        };
        let (mut kind, mut id, mut id_no) = (None, None, 0);
        for (k, v) in entries(&doc, node)? {
            match k.as_str() {
                "type" => {
                    kind = Some(match plain_or_double(&doc, v)? {
                        "programming" => Kind::Programming,
                        "data" => Kind::Data,
                        "markup" => Kind::Markup,
                        "prose" => Kind::Prose,
                        _ => return Err(doc.err(v.no, "unknown type")),
                    })
                }
                "language_id" => {
                    id_no = v.no;
                    id = Some(
                        plain_or_double(&doc, v)?
                            .parse::<u32>()
                            .map_err(|_| doc.err(v.no, "language_id is not an unsigned integer"))?,
                    )
                }
                "extensions" => row.extensions = ext_list(&doc, v)?,
                "filenames" => row.filenames = scalar_list(&doc, v)?,
                "interpreters" => row.interpreters = scalar_list(&doc, v)?,
                "aliases" => {
                    scalar_list(&doc, v)?;
                }
                "color"
                | "tm_scope"
                | "ace_mode"
                | "codemirror_mode"
                | "codemirror_mime_type"
                | "group"
                | "fs_name" => {
                    plain_or_double(&doc, v)?;
                }
                "wrap" | "searchable" => {
                    if !matches!(plain_or_double(&doc, v)?, "true" | "false") {
                        return Err(doc.err(v.no, "expected true or false"));
                    }
                }
                _ => return Err(doc.err(v.no, "unknown key")),
            }
        }
        row.kind = kind.ok_or_else(|| doc.err(node.no, "language without type"))?;
        row.language_id = id.ok_or_else(|| doc.err(node.no, "language without language_id"))?;
        if rows.iter().any(|r| r.language_id == row.language_id) {
            return Err(doc.err(id_no, "duplicate language_id"));
        }
        rows.push(row);
    }
    Ok(rows)
}

pub fn read_generic(file: &str, text: &str) -> R<Vec<String>> {
    let doc = parse_doc(file, text)?;
    let e = entries(&doc, &doc.root)?;
    match e {
        [(k, v)] if k == "extensions" => ext_list(&doc, v),
        _ => Err(doc.err(doc.root.no, "expected exactly the key 'extensions'")),
    }
}

// ---------------------------------------------------------------- heuristics.yml

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HTest {
    Always,
    Pat(Vec<String>),
    Neg(Vec<String>),
    And(Vec<HTest>),
}

#[derive(Debug, Clone)]
pub struct HRule {
    pub langs: Vec<usize>,
    pub test: HTest,
}

#[derive(Debug, Clone)]
pub struct HGroup {
    pub exts: Vec<String>,
    pub rules: Vec<HRule>,
}

/// A condition key of a rule map that Linguist's precedence ignores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignored {
    pub group: usize,
    pub rule: usize,
    pub key: String,
    pub decided_by: String,
}

#[derive(Debug, Clone)]
pub struct Heuristics {
    pub groups: Vec<HGroup>,
    pub named: BTreeMap<String, Vec<String>>,
    pub ignored: Vec<Ignored>,
    /// Every raw pattern string of the file (S5-10: all of them must compile, whether or not a rule's precedence uses them).
    pub raw: Vec<String>,
    pub pattern_strings: usize,
    pub named_strings: usize,
}

struct HReader<'a> {
    doc: &'a Doc,
    names: BTreeMap<&'a str, usize>,
    named: BTreeMap<String, Vec<String>>,
    pattern_strings: usize,
    /// Every raw pattern string read, in file order: named definitions, deciding conditions and ignored siblings alike.
    raw: Vec<String>,
}

const CONDITIONS: [&str; 4] = ["and", "pattern", "negative_pattern", "named_pattern"];

impl HReader<'_> {
    fn strings(&mut self, n: &Node) -> R<Vec<String>> {
        let one = |n: &Node| match &n.v {
            Val::Scalar(s, Q::Single | Q::Plain) => Ok(s.clone()),
            _ => Err(self
                .doc
                .err(n.no, "expected a single-quoted or plain pattern")),
        };
        let strings = match &n.v {
            Val::List(items) if !items.is_empty() => {
                items.iter().map(one).collect::<R<Vec<_>>>()?
            }
            _ => vec![one(n)?],
        };
        self.raw.extend(strings.iter().cloned());
        Ok(strings)
    }

    /// Linguist's parse_rule: the first present of and, pattern, negative_pattern, named_pattern decides; the others of the map are
    /// ignored (reported through 'ignored'). An 'and' item is lowered by the same precedence (its keys are checked by the caller).
    fn lower(&mut self, ents: &[(String, Node)], ignored: &mut Vec<(String, String)>) -> R<HTest> {
        let mut pieces: Vec<(&str, HTest)> = Vec::new();
        for key in CONDITIONS {
            let Some((_, n)) = ents.iter().find(|(k, _)| k == key) else {
                continue;
            };
            let t = match key {
                "and" => {
                    let Val::List(items) = &n.v else {
                        return Err(self.doc.err(n.no, "'and' needs a block list"));
                    };
                    if items.is_empty() {
                        return Err(self.doc.err(n.no, "empty 'and'"));
                    }
                    let mut parts = Vec::new();
                    for it in items {
                        let e = entries(self.doc, it)?;
                        self.check_keys(e, &["pattern", "negative_pattern", "named_pattern"])?;
                        let mut inner = Vec::new();
                        let t = self.lower(e, &mut inner)?;
                        ignored.extend(
                            inner
                                .into_iter()
                                .map(|(k, d)| (format!("and[{}].{k}", parts.len()), d)),
                        );
                        parts.push(t);
                    }
                    HTest::And(parts)
                }
                "pattern" | "negative_pattern" => {
                    let s = self.strings(n)?;
                    self.pattern_strings += s.len();
                    if key == "pattern" {
                        HTest::Pat(s)
                    } else {
                        HTest::Neg(s)
                    }
                }
                _ => {
                    let Val::Scalar(name, Q::Plain) = &n.v else {
                        return Err(self.doc.err(n.no, "named_pattern must be a plain scalar"));
                    };
                    let s = self
                        .named
                        .get(name)
                        .ok_or_else(|| self.doc.err(n.no, "named_pattern is not defined"))?;
                    HTest::Pat(s.clone())
                }
            };
            pieces.push((key, t));
        }
        let mut it = pieces.into_iter();
        let Some((decider, t)) = it.next() else {
            return Ok(HTest::Always);
        };
        ignored.extend(it.map(|(k, _)| (k.to_string(), decider.to_string())));
        Ok(t)
    }

    fn check_keys(&self, ents: &[(String, Node)], allowed: &[&str]) -> R<()> {
        for (k, n) in ents {
            if !allowed.contains(&k.as_str()) {
                return Err(self.doc.err(n.no, "unknown key"));
            }
        }
        Ok(())
    }

    fn languages(&self, n: &Node) -> R<Vec<usize>> {
        let names: Vec<&str> = match &n.v {
            Val::Scalar(s, _) => vec![s],
            Val::Flow(items) if !items.is_empty() => {
                if items.iter().any(|(_, q)| *q != Q::Plain) {
                    return Err(self
                        .doc
                        .err(n.no, "a language in a flow list must be a plain name"));
                }
                items.iter().map(|(s, _)| s.as_str()).collect()
            }
            _ => {
                return Err(self
                    .doc
                    .err(n.no, "expected a language name or a flow list of names"));
            }
        };
        names
            .into_iter()
            .map(|s| {
                self.names
                    .get(s)
                    .copied()
                    .ok_or_else(|| self.doc.err(n.no, "language is not in languages.yml"))
            })
            .collect()
    }
}

pub fn read_heuristics(file: &str, text: &str, langs: &[LangRow]) -> R<Heuristics> {
    let doc = parse_doc(file, text)?;
    let root = entries(&doc, &doc.root)?;
    let mut r = HReader {
        doc: &doc,
        names: langs
            .iter()
            .enumerate()
            .map(|(i, l)| (l.name.as_str(), i))
            .collect(),
        named: BTreeMap::new(),
        pattern_strings: 0,
        raw: Vec::new(),
    };
    r.check_keys(root, &["disambiguations", "named_patterns"])?;
    let get = |k: &str| root.iter().find(|(n, _)| n == k).map(|(_, n)| n);
    let mut named_strings = 0;
    if let Some(np) = get("named_patterns") {
        for (name, n) in entries(&doc, np)? {
            let s = r.strings(n)?;
            named_strings += s.len();
            r.named.insert(name.clone(), s);
        }
    }
    let groups_node =
        get("disambiguations").ok_or_else(|| doc.err(doc.root.no, "no 'disambiguations'"))?;
    let Val::List(group_nodes) = &groups_node.v else {
        return Err(doc.err(groups_node.no, "expected a block list"));
    };
    let (mut groups, mut ignored_all) = (Vec::new(), Vec::new());
    for (gi, g) in group_nodes.iter().enumerate() {
        let ge = entries(&doc, g)?;
        r.check_keys(ge, &["extensions", "rules"])?;
        let find = |k: &str| ge.iter().find(|(n, _)| n == k).map(|(_, n)| n);
        let en = find("extensions").ok_or_else(|| doc.err(g.no, "group without extensions"))?;
        let Val::Flow(items) = &en.v else {
            return Err(doc.err(en.no, "extensions must be a flow list"));
        };
        let mut exts = Vec::new();
        for (e, q) in items {
            if *q != Q::Single || e.len() < 2 || !e.starts_with('.') {
                return Err(doc.err(
                    en.no,
                    "an extension must be single-quoted and start with '.'",
                ));
            }
            exts.push(e.to_ascii_lowercase());
        }
        let rn = find("rules").ok_or_else(|| doc.err(g.no, "group without rules"))?;
        let Val::List(rule_nodes) = &rn.v else {
            return Err(doc.err(rn.no, "rules must be a block list"));
        };
        let mut rules = Vec::new();
        for (ri, rule) in rule_nodes.iter().enumerate() {
            let re = entries(&doc, rule)?;
            r.check_keys(
                re,
                &[
                    "language",
                    "and",
                    "pattern",
                    "negative_pattern",
                    "named_pattern",
                ],
            )?;
            let ln = re
                .iter()
                .find(|(k, _)| k == "language")
                .ok_or_else(|| doc.err(rule.no, "rule without language"))?;
            let langs = r.languages(&ln.1)?;
            let mut ign = Vec::new();
            let test = r.lower(re, &mut ign)?;
            ignored_all.extend(ign.into_iter().map(|(key, decided_by)| Ignored {
                group: gi,
                rule: ri,
                key,
                decided_by,
            }));
            rules.push(HRule { langs, test });
        }
        groups.push(HGroup { exts, rules });
    }
    Ok(Heuristics {
        groups,
        named: r.named,
        ignored: ignored_all,
        raw: r.raw,
        pattern_strings: r.pattern_strings + named_strings,
        named_strings,
    })
}

// ---------------------------------------------------------------- pattern translation

/// Ruby pattern -> Rust 'regex' pattern (S5-10): prefix '(?m)' (Ruby's ^ and $ are line anchors), and the Ruby flag 'm' (dot matches
/// a newline) is Rust's 's' inside every inline flag group. Nothing else is rewritten.
pub fn translate(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = String::from("(?m)");
    let (mut i, mut class) = (0, false);
    while i < b.len() {
        match b[i] {
            b'\\' => {
                out.push('\\');
                if let Some(&c) = b.get(i + 1) {
                    out.push(c as char);
                }
                i += 2;
                continue;
            }
            b'[' if !class => class = true,
            b']' if class => class = false,
            b'(' if !class && b.get(i + 1) == Some(&b'?') => {
                let n = b[i + 2..]
                    .iter()
                    .take_while(|c| matches!(c, b'i' | b'm' | b'x' | b'-'))
                    .count();
                if n > 0 && matches!(b.get(i + 2 + n), Some(b')' | b':')) {
                    out.push_str("(?");
                    out.extend(
                        b[i + 2..i + 2 + n]
                            .iter()
                            .map(|&c| if c == b'm' { 's' } else { c as char }),
                    );
                    i += 2 + n;
                    continue;
                }
            }
            _ => {}
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// A list of patterns is their union, as Ruby's Regexp.union: each element keeps its own flags.
pub fn union(raws: &[String]) -> String {
    match raws {
        [one] => translate(one),
        _ => raws
            .iter()
            .map(|r| format!("(?:{})", translate(r)))
            .collect::<Vec<_>>()
            .join("|"),
    }
}

// ---------------------------------------------------------------- the conversion

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CTest {
    Never,
    Always,
    Pattern(usize),
    NotPattern(usize),
    And(Vec<CTest>),
}

#[derive(Debug, Clone)]
pub struct CRule {
    pub langs: Vec<usize>,
    pub test: CTest,
}

#[derive(Debug, Clone)]
pub struct CGroup {
    pub exts: Vec<String>,
    pub rules: Vec<CRule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unc {
    pub exts: Vec<String>,
    pub rule: usize,
    pub pattern: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub languages: usize,
    pub extension_entries: usize,
    pub extensions: usize,
    pub filename_entries: usize,
    pub filenames: usize,
    pub interpreter_entries: usize,
    pub interpreters: usize,
    pub generic: usize,
    pub groups: usize,
    pub group_extensions: usize,
    pub rules: usize,
    pub always_rules: usize,
    pub pattern_strings: usize,
    pub named_strings: usize,
    pub named_patterns: usize,
    pub multi_extensions: usize,
    pub multi_interpreters: usize,
    pub multi_filenames: usize,
}

pub struct Sources {
    pub tag: String,
    pub commit: String,
    pub languages: String,
    pub heuristics: String,
    pub generic: String,
    /// The current registry (data/linguist/ids.json); empty for none.
    pub ids: String,
}

pub struct Converted {
    pub langs: Vec<LangRow>,
    pub ids: Vec<String>,
    pub extensions: BTreeMap<String, Vec<usize>>,
    pub filenames: BTreeMap<String, Vec<usize>>,
    pub interpreters: BTreeMap<String, Vec<usize>>,
    pub generic: Vec<String>,
    pub groups: Vec<CGroup>,
    pub patterns: Vec<String>,
    pub uncompiled: Vec<Unc>,
    /// Every raw pattern string of heuristics.yml (ignored siblings and named definitions included) that was compiled, and the
    /// ones that did not: (translated pattern, error).
    pub raw_checked: usize,
    pub raw_uncompiled: Vec<(String, String)>,
    pub stats: Stats,
    pub table_rs: String,
    pub ambiguity_md: String,
    pub ids_json: String,
}

fn fail(file: &str, why: &str) -> ReadError {
    ReadError {
        file: file.to_string(),
        line: 0,
        text: String::new(),
        why: why.to_string(),
    }
}

/// The registry: language_id -> id. Appended to, never rewritten (S5-11).
pub fn resolve_ids(langs: &[LangRow], registry: &str) -> R<(Vec<String>, String)> {
    let mut reg: BTreeMap<u32, String> = BTreeMap::new();
    if !registry.trim().is_empty() {
        let m: BTreeMap<String, String> = serde_json::from_str(registry)
            .map_err(|e| fail("ids.json", &format!("not a JSON object of strings: {e}")))?;
        for (k, v) in m {
            let k: u32 = k
                .parse()
                .map_err(|_| fail("ids.json", "key is not a language_id"))?;
            reg.insert(k, v);
        }
    }
    let mut taken: BTreeSet<String> = reg.values().cloned().collect();
    if taken.len() != reg.len() {
        return Err(fail("ids.json", "two language_ids share one id"));
    }
    let mut ids = Vec::new();
    for l in langs {
        let id = match reg.get(&l.language_id) {
            Some(id) => id.clone(),
            None => {
                let id = l.name.to_ascii_lowercase();
                if !taken.insert(id.clone()) {
                    return Err(fail(
                        "ids.json",
                        &format!(
                            "id {id:?} of a new language collides: write a distinct id by hand"
                        ),
                    ));
                }
                reg.insert(l.language_id, id.clone());
                id
            }
        };
        if id == UNKNOWN
            || id.is_empty()
            || id
                .chars()
                .any(|c| !c.is_ascii() || c.is_control() || c == '"' || c == '\\')
        {
            return Err(fail("ids.json", &format!("unusable id {id:?}")));
        }
        ids.push(id);
    }
    let mut json = String::from("{\n");
    let n = reg.len();
    for (i, (k, v)) in reg.iter().enumerate() {
        let _ = writeln!(
            json,
            "  \"{k}\": \"{v}\"{}",
            if i + 1 < n { "," } else { "" }
        );
    }
    json.push_str("}\n");
    Ok((ids, json))
}

struct Pool {
    patterns: Vec<String>,
    index: BTreeMap<String, usize>,
    broken: BTreeMap<String, String>,
}

impl Pool {
    fn add(&mut self, raws: &[String]) -> Result<usize, (String, String)> {
        let s = union(raws);
        if let Some(e) = self.broken.get(&s) {
            return Err((s, e.clone()));
        }
        if let Some(&i) = self.index.get(&s) {
            return Ok(i);
        }
        match build_regex(&s) {
            Ok(_) => {
                self.patterns.push(s.clone());
                self.index.insert(s, self.patterns.len() - 1);
                Ok(self.patterns.len() - 1)
            }
            Err(e) => {
                self.broken.insert(s.clone(), e.to_string());
                Err((s, e.to_string()))
            }
        }
    }

    fn lower(&mut self, t: &HTest, errs: &mut Vec<(String, String)>) -> CTest {
        match t {
            HTest::Always => CTest::Always,
            HTest::Pat(r) | HTest::Neg(r) => match self.add(r) {
                Ok(i) if matches!(t, HTest::Pat(_)) => CTest::Pattern(i),
                Ok(i) => CTest::NotPattern(i),
                Err(e) => {
                    errs.push(e);
                    CTest::Never
                }
            },
            HTest::And(parts) => CTest::And(parts.iter().map(|p| self.lower(p, errs)).collect()),
        }
    }
}

fn index_map(
    langs: &[LangRow],
    pick: impl Fn(&LangRow) -> (&[String], bool),
) -> (BTreeMap<String, Vec<usize>>, usize) {
    let mut m: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut entries = 0;
    for (i, l) in langs.iter().enumerate() {
        let (keys, lower) = pick(l);
        for k in keys {
            entries += 1;
            let k = if lower {
                k.to_ascii_lowercase()
            } else {
                k.clone()
            };
            let v = m.entry(k).or_default();
            if !v.contains(&i) {
                v.push(i);
            }
        }
    }
    (m, entries)
}

pub fn convert(src: &Sources) -> R<Converted> {
    let langs = read_languages("languages.yml", &src.languages)?;
    let generic = read_generic("generic.yml", &src.generic)?;
    let heur = read_heuristics("heuristics.yml", &src.heuristics, &langs)?;
    let (ids, ids_json) = resolve_ids(&langs, &src.ids)?;
    let (extensions, extension_entries) = index_map(&langs, |l| (&l.extensions, true));
    let (filenames, filename_entries) = index_map(&langs, |l| (&l.filenames, false));
    let (interpreters, interpreter_entries) = index_map(&langs, |l| (&l.interpreters, false));
    let mut generic = generic;
    generic.sort();
    generic.dedup();

    let mut pool = Pool {
        patterns: vec![],
        index: BTreeMap::new(),
        broken: BTreeMap::new(),
    };
    let (mut groups, mut uncompiled) = (Vec::new(), Vec::new());
    for g in &heur.groups {
        let mut rules = Vec::new();
        for (ri, r) in g.rules.iter().enumerate() {
            let mut errs = Vec::new();
            let test = pool.lower(&r.test, &mut errs);
            // a rule with a pattern that does not compile never matches
            let test = if errs.is_empty() { test } else { CTest::Never };
            uncompiled.extend(errs.into_iter().map(|(pattern, error)| Unc {
                exts: g.exts.clone(),
                rule: ri,
                pattern,
                error,
            }));
            rules.push(CRule {
                langs: r.langs.clone(),
                test,
            });
        }
        groups.push(CGroup {
            exts: g.exts.clone(),
            rules,
        });
    }

    let multi = |m: &BTreeMap<String, Vec<usize>>| m.values().filter(|v| v.len() > 1).count();
    let stats = Stats {
        languages: langs.len(),
        extension_entries,
        extensions: extensions.len(),
        filename_entries,
        filenames: filenames.len(),
        interpreter_entries,
        interpreters: interpreters.len(),
        generic: generic.len(),
        groups: groups.len(),
        group_extensions: groups.iter().map(|g| g.exts.len()).sum(),
        rules: groups.iter().map(|g| g.rules.len()).sum(),
        always_rules: heur
            .groups
            .iter()
            .flat_map(|g| &g.rules)
            .filter(|r| r.test == HTest::Always)
            .count(),
        pattern_strings: heur.pattern_strings,
        named_strings: heur.named_strings,
        named_patterns: heur.named.len(),
        multi_extensions: multi(&extensions),
        multi_interpreters: multi(&interpreters),
        multi_filenames: multi(&filenames),
    };
    let mut c = Converted {
        langs,
        ids,
        extensions,
        filenames,
        interpreters,
        generic,
        groups,
        patterns: pool.patterns,
        uncompiled,
        raw_checked: heur.raw.len(),
        raw_uncompiled: heur
            .raw
            .iter()
            .map(|r| translate(r))
            .filter_map(|t| build_regex(&t).err().map(|e| (t, e.to_string())))
            .collect(),
        stats,
        table_rs: String::new(),
        ambiguity_md: String::new(),
        ids_json,
    };
    c.table_rs = render_table(&c, src);
    c.ambiguity_md = render_ambiguity(&c, &heur, src);
    Ok(c)
}

// ---------------------------------------------------------------- rendering

fn rs(s: &str) -> String {
    format!("{s:?}")
}

fn idx_list(v: &[usize]) -> String {
    format!(
        "&[{}]",
        v.iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn str_list(v: &[String]) -> String {
    format!(
        "&[{}]",
        v.iter().map(|s| rs(s)).collect::<Vec<_>>().join(", ")
    )
}

fn rs_test(t: &CTest) -> String {
    match t {
        CTest::Never => "Test::Never".into(),
        CTest::Always => "Test::Always".into(),
        CTest::Pattern(i) => format!("Test::Pattern({i})"),
        CTest::NotPattern(i) => format!("Test::NotPattern({i})"),
        CTest::And(p) => format!(
            "Test::And(&[{}])",
            p.iter().map(rs_test).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn render_table(c: &Converted, src: &Sources) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "// @generated by crates/provemap-engine/tests/detect/convert.rs (test table_equals_conversion); do not edit."
    );
    let _ = writeln!(
        o,
        "// Source: GitHub Linguist {} (commit {}), https://github.com/github-linguist/linguist, MIT licence,",
        src.tag, src.commit
    );
    let _ = writeln!(
        o,
        "// Copyright (c) 2017 GitHub, Inc. (data/linguist/LICENSE). Derived from lib/linguist/languages.yml, heuristics.yml and generic.yml."
    );
    let _ = writeln!(
        o,
        "use super::{{Group, Kind, Lang, Rule, Test, Uncompiled}};\n"
    );
    let _ = writeln!(o, "pub static LANGS: &[Lang] = &[");
    for (l, id) in c.langs.iter().zip(&c.ids) {
        let _ = writeln!(
            o,
            "    Lang {{ id: {}, name: {}, language_id: {}, kind: Kind::{:?} }},",
            rs(id),
            rs(&l.name),
            l.language_id,
            l.kind
        );
    }
    let _ = writeln!(o, "];\n");
    for (name, m) in [
        ("EXTENSIONS", &c.extensions),
        ("FILENAMES", &c.filenames),
        ("INTERPRETERS", &c.interpreters),
    ] {
        let _ = writeln!(o, "pub static {name}: &[(&str, &[u16])] = &[");
        for (k, v) in m {
            let _ = writeln!(o, "    ({}, {}),", rs(k), idx_list(v));
        }
        let _ = writeln!(o, "];\n");
    }
    let _ = writeln!(
        o,
        "pub static GENERIC: &[&str] = {};\n",
        str_list(&c.generic)
    );
    let _ = writeln!(o, "pub static GROUPS: &[Group] = &[");
    for g in &c.groups {
        let _ = writeln!(o, "    Group {{ exts: {}, rules: &[", str_list(&g.exts));
        for r in &g.rules {
            let _ = writeln!(
                o,
                "        Rule {{ langs: {}, test: {} }},",
                idx_list(&r.langs),
                rs_test(&r.test)
            );
        }
        let _ = writeln!(o, "    ] }},");
    }
    let _ = writeln!(o, "];\n");
    let _ = writeln!(o, "pub static PATTERNS: &[&str] = &[");
    for p in &c.patterns {
        let _ = writeln!(o, "    {},", rs(p));
    }
    let _ = writeln!(o, "];\n");
    let _ = writeln!(o, "pub static UNCOMPILED: &[Uncompiled] = &[");
    for u in &c.uncompiled {
        let _ = writeln!(
            o,
            "    Uncompiled {{ exts: {}, rule: {}, pattern: {}, error: {} }},",
            str_list(&u.exts),
            u.rule,
            rs(&u.pattern),
            rs(&u.error)
        );
    }
    let _ = writeln!(o, "];");
    o
}

fn render_ambiguity(c: &Converted, h: &Heuristics, src: &Sources) -> String {
    let s = &c.stats;
    let mut o = String::new();
    let name = |i: usize| c.langs[i].name.as_str();
    let _ = writeln!(o, "# Linguist data: what is ambiguous\n");
    let _ = writeln!(
        o,
        "Generated by tests/detect/convert.rs (test table_equals_conversion) from GitHub Linguist {} (commit {}); do not edit.",
        src.tag, src.commit
    );
    let _ = writeln!(
        o,
        "It lists where the data names more than one language and what the rule \"undecided gives unknown\" does with it.\n"
    );
    let _ = writeln!(o, "## Counts\n\n| what | count |\n|---|---|");
    for (k, v) in [
        ("languages", s.languages),
        ("extension entries", s.extension_entries),
        ("distinct extensions (lowercased)", s.extensions),
        ("file name entries", s.filename_entries),
        ("distinct file names", s.filenames),
        ("interpreter entries", s.interpreter_entries),
        ("distinct interpreters", s.interpreters),
        ("generic extensions", s.generic),
        ("heuristics groups", s.groups),
        ("extensions named by groups", s.group_extensions),
        ("heuristics rules", s.rules),
        ("always-matching rules", s.always_rules),
        ("pattern strings", s.pattern_strings),
        ("pattern strings in named patterns", s.named_strings),
        ("named patterns", s.named_patterns),
        (
            "pooled patterns (after inlining and sharing)",
            c.patterns.len(),
        ),
        (
            "extensions naming more than one language",
            s.multi_extensions,
        ),
        (
            "interpreters naming more than one language",
            s.multi_interpreters,
        ),
        (
            "file names naming more than one language",
            s.multi_filenames,
        ),
    ] {
        let _ = writeln!(o, "| {k} | {v} |");
    }
    // which group covers an extension (the first in file order), and whether that group ends in an always-matching rule
    let mut cover: BTreeMap<&str, (usize, bool)> = BTreeMap::new();
    for (gi, g) in c.groups.iter().enumerate() {
        let default = g.rules.last().is_some_and(|r| r.test == CTest::Always);
        for e in &g.exts {
            cover.entry(e).or_insert((gi, default));
        }
    }
    let no_default = c
        .groups
        .iter()
        .filter(|g| !g.rules.last().is_some_and(|r| r.test == CTest::Always))
        .flat_map(|g| &g.exts)
        .count();
    let multi: Vec<_> = c.extensions.iter().filter(|(_, v)| v.len() > 1).collect();
    let covered = multi
        .iter()
        .filter(|(e, _)| cover.contains_key(e.as_str()))
        .count();
    let _ = writeln!(o, "\n## Extensions naming more than one language\n");
    let _ = writeln!(
        o,
        "{} of {} such extensions are covered by a heuristics group and {} are not (those are unknown). Of the {} extensions the groups name, {} belong to a group that ends without an always-matching rule: a file with none of the group's markers in its first 4 KiB is unknown.\n",
        covered,
        multi.len(),
        multi.len() - covered,
        s.group_extensions,
        no_default
    );
    let _ = writeln!(
        o,
        "| extension | languages, in the data's order | group | group ends in an always-matching rule |\n|---|---|---|---|"
    );
    for (e, v) in &multi {
        let langs = v.iter().map(|&i| name(i)).collect::<Vec<_>>().join(", ");
        let (g, d) = match cover.get(e.as_str()) {
            Some((g, d)) => (format!("{g}"), if *d { "yes" } else { "no" }),
            None => ("none".to_string(), "-"),
        };
        let _ = writeln!(o, "| {e} | {langs} | {g} | {d} |");
    }
    for (title, m) in [
        ("Interpreters", &c.interpreters),
        ("File names", &c.filenames),
    ] {
        let _ = writeln!(
            o,
            "\n## {title} naming more than one language\n\n| key | languages, in the data's order |\n|---|---|"
        );
        for (k, v) in m.iter().filter(|(_, v)| v.len() > 1) {
            let _ = writeln!(
                o,
                "| {k} | {} |",
                v.iter().map(|&i| name(i)).collect::<Vec<_>>().join(", ")
            );
        }
    }
    let _ = writeln!(
        o,
        "\n## Condition keys ignored by Linguist's rule precedence\n"
    );
    let _ = writeln!(
        o,
        "Group numbers count from 0 in the file's order, rules from 0 in the group.\n"
    );
    let _ = writeln!(
        o,
        "| group | extensions | rule | ignored key | decided by |\n|---|---|---|---|---|"
    );
    for i in &h.ignored {
        let _ = writeln!(
            o,
            "| {} | {} | {} | {} | {} |",
            i.group,
            c.groups[i.group].exts.join(" "),
            i.rule,
            i.key,
            i.decided_by
        );
    }
    let _ = writeln!(o, "\n## Patterns that do not compile\n");
    if c.uncompiled.is_empty() {
        let _ = writeln!(o, "None.");
    } else {
        let _ = writeln!(
            o,
            "| group extensions | rule | pattern | error |\n|---|---|---|---|"
        );
        for u in &c.uncompiled {
            let _ = writeln!(
                o,
                "| {} | {} | {:?} | {:?} |",
                u.exts.join(" "),
                u.rule,
                u.pattern,
                u.error
            );
        }
    }
    o
}
