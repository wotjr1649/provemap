//! Markdown extraction (docs/architecture.md §7, "Markdown"): one comrak parse and one walk that records
//!
//! - a `link` site for every document link whose destination is not external (the name is the decoded destination,
//!   with its `#anchor`; the span covers `[text](dest)` or `[text][ref]` whole),
//! - a `code` site for every inline-code span that has one of the shapes resolution can use (the name is the literal;
//!   the span covers both backtick runs), and
//! - an anchor for every non-empty heading (GitHub slug, see `slug.rs`) and for every explicit `<a name|id>` tag.
//!
//! Plain prose, code blocks, HTML, images and external destinations (a scheme other than a one-letter drive, or
//! `//host`) are never sites. Which code spans count is decided here and not at resolution, so the shapes live in
//! one place (`code_site`); whether a span's condition holds is the resolver's.
//!
//! Spans are byte ranges of the text. comrak reports 1-based lines and byte columns, so the walk converts them with a
//! line table that splits at CR, LF and CRLF as comrak does, and checks that the bytes it lands on carry the expected
//! delimiters. A mismatch fails the file (`ExtractionError::Failed`) instead of storing a span that points elsewhere.

mod slug;
#[cfg(test)]
mod tests;

use crate::index::ExtractionError;
use crate::model::{Anchor, Site, Span};
use comrak::nodes::{Node, NodeValue, Sourcepos};
use comrak::{Arena, Options, try_parse_document};
use slug::Slugger;
use std::time::Instant;

type Facts = (Vec<Site>, Vec<Anchor>);

pub(super) fn extract(text: &str) -> Result<Facts, ExtractionError> {
    if u32::try_from(text.len()).is_err() {
        return Err(ExtractionError::Failed);
    }
    let arena = Arena::new();
    let deadline = Instant::now() + crate::settings::parse_timeout();
    let root = try_parse_document(&arena, text, &options(), &|| Instant::now() >= deadline)
        .map_err(|_| ExtractionError::Timeout)?;
    let mut walk = Walk {
        text,
        lines: line_starts(text),
        sites: Vec::new(),
        anchors: Vec::new(),
        slugger: Slugger::default(),
    };
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let descend = walk.visit(node)?;
        if descend {
            stack.extend(node.reverse_children());
        }
    }
    let Walk {
        mut sites,
        mut anchors,
        ..
    } = walk;
    sites.sort_by_key(|s| s.span);
    anchors.sort_by_key(|a| a.span);
    Ok((sites, anchors))
}

/// GitHub's reading of the same text: tables, strikethrough, task lists, footnotes and bare URLs are parsed, and a
/// leading `---` block is front matter (GitHub renders it as a table, so its lines are no heading).
fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o.extension.front_matter_delimiter = Some("---".to_owned());
    o
}

/// Byte offsets at which each line starts; a line ends at LF, CRLF or a lone CR.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => starts.push(i + 1),
            b'\r' => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                starts.push(i + 1);
            }
            _ => {}
        }
        i += 1;
    }
    starts
}

struct Walk<'t> {
    text: &'t str,
    lines: Vec<usize>,
    sites: Vec<Site>,
    anchors: Vec<Anchor>,
    slugger: Slugger,
}

impl Walk<'_> {
    /// Handles one node; false when its children are not to be walked.
    fn visit(&mut self, node: Node<'_>) -> Result<bool, ExtractionError> {
        let ast = node.data();
        let at = ast.sourcepos;
        match &ast.value {
            NodeValue::Heading(_) => self.heading(node, at)?,
            NodeValue::Link(link) => self.link(&link.url, at)?,
            NodeValue::Code(code) => self.code(&code.literal, at)?,
            NodeValue::HtmlInline(html) => self.html_inline(node, html, at)?,
            NodeValue::HtmlBlock(block) => {
                if matches!(block.block_type, 6 | 7) {
                    self.html_block(at)?;
                }
            }
            // an image is no document reference and its description is no text of the page
            NodeValue::Image(_) => return Ok(false),
            _ => {}
        }
        Ok(true)
    }

    /// The byte range of a node: start of its first character to the end of its last.
    fn range(&self, at: Sourcepos) -> Result<(usize, usize), ExtractionError> {
        let offset = |line: usize, column: usize| -> Option<usize> {
            let start = *self.lines.get(line.checked_sub(1)?)?;
            start.checked_add(column.checked_sub(1)?)
        };
        let start = offset(at.start.line, at.start.column);
        let end = offset(at.end.line, at.end.column).and_then(|e| e.checked_add(1));
        match (start, end) {
            (Some(s), Some(e))
                if s < e
                    && e <= self.text.len()
                    && self.text.is_char_boundary(s)
                    && self.text.is_char_boundary(e) =>
            {
                Ok((s, e))
            }
            _ => Err(ExtractionError::Failed),
        }
    }

    fn span(start: usize, end: usize) -> Span {
        // text.len() fits u32 (checked in extract)
        Span {
            start: start as u32,
            end: end as u32,
        }
    }

    fn link(&mut self, url: &str, at: Sourcepos) -> Result<(), ExtractionError> {
        if url.is_empty() || is_external(url) {
            return Ok(());
        }
        let (s, e) = self.range(at)?;
        let raw = &self.text[s..e];
        if !(raw.starts_with('[') && (raw.ends_with(')') || raw.ends_with(']'))) {
            return Err(ExtractionError::Failed);
        }
        self.sites.push(Site {
            span: Self::span(s, e),
            kind: "link".to_owned(),
            name: url.to_owned(),
            qualifier: None,
        });
        Ok(())
    }

    fn code(&mut self, literal: &str, at: Sourcepos) -> Result<(), ExtractionError> {
        if !code_site(literal) {
            return Ok(());
        }
        let (s, e) = self.range(at)?;
        let raw = &self.text[s..e];
        if !(raw.len() >= 2 && raw.starts_with('`') && raw.ends_with('`')) {
            return Err(ExtractionError::Failed);
        }
        self.sites.push(Site {
            span: Self::span(s, e),
            kind: "code".to_owned(),
            name: literal.to_owned(),
            qualifier: None,
        });
        Ok(())
    }

    fn heading(&mut self, node: Node<'_>, at: Sourcepos) -> Result<(), ExtractionError> {
        let text = heading_text(node);
        // GitHub gives a heading with no text no id, and it takes no part in the numbering
        if text.is_empty() {
            return Ok(());
        }
        let (s, e) = self.range(at)?;
        self.anchors.push(Anchor {
            anchor: self.slugger.slug(&text),
            span: Self::span(s, e),
            explicit: false,
            text: Some(text.replace('\n', " ")),
        });
        Ok(())
    }

    /// `<a name="x"></a>` or `<a id="x">` inside a paragraph or heading: the span is the open tag through the
    /// closing `</a>` that follows among its siblings, or the open tag alone.
    fn html_inline(
        &mut self,
        node: Node<'_>,
        literal: &str,
        at: Sourcepos,
    ) -> Result<(), ExtractionError> {
        let ids = match parse_tag(literal) {
            Some(tag) if tag.name == "a" && tag.len == literal.len() && !tag.ids.is_empty() => {
                tag.ids
            }
            _ => return Ok(()),
        };
        let (s, mut e) = self.range(at)?;
        let mut next = node.next_sibling();
        while let Some(sibling) = next {
            let data = sibling.data();
            if let NodeValue::HtmlInline(html) = &data.value {
                if is_close_anchor(html) {
                    e = self.range(data.sourcepos)?.1;
                    break;
                }
                if parse_tag(html).is_some_and(|tag| tag.name == "a") {
                    break;
                }
            }
            next = sibling.next_sibling();
        }
        self.explicit(s, e, ids);
        Ok(())
    }

    /// Anchor tags inside an HTML block of kind 6 or 7 (kinds 1–5 are script, comment, … and name nothing); see
    /// [anchor_tags] for what counts as a tag there.
    fn html_block(&mut self, at: Sourcepos) -> Result<(), ExtractionError> {
        let (s, e) = self.range(at)?;
        let text = self.text;
        for (start, end, ids) in anchor_tags(&text[s..e]) {
            self.explicit(s + start, s + end, ids);
        }
        Ok(())
    }

    fn explicit(&mut self, start: usize, end: usize, ids: Vec<String>) {
        for id in ids {
            self.anchors.push(Anchor {
                anchor: id,
                span: Self::span(start, end),
                explicit: true,
                text: None,
            });
        }
    }
}

/// Text of a heading as GitHub's slugger sees it: text and code, no tags and no image descriptions; a break is a
/// newline (which the slug drops).
fn heading_text(heading: Node<'_>) -> String {
    let mut out = String::new();
    let mut stack: Vec<Node<'_>> = heading.reverse_children().collect();
    while let Some(node) = stack.pop() {
        match &node.data().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push('\n'),
            NodeValue::Image(_) => continue,
            _ => {}
        }
        stack.extend(node.reverse_children());
    }
    out
}

/// Schemes whose bodies may be only digits (or that are never a file name): "tel:5551234" and "http:80" are no local
/// file with a line suffix.
const DIGIT_SCHEMES: [&str; 17] = [
    "tel",
    "sms",
    "fax",
    "callto",
    "modem",
    "geo",
    "javascript",
    "vbscript",
    "data",
    "about",
    "blob",
    "http",
    "https",
    "ftp",
    "ws",
    "wss",
    "file",
];

/// A destination that leaves the repository: a URL scheme of two or more characters, or `//host`. A one-letter
/// scheme is a drive letter and stays a path (resolution reports it as outside the root), and so does a file name
/// with a line suffix, `raw.txt:2` or `Makefile:12`: all digits after the colon, unless the scheme is one of
/// [DIGIT_SCHEMES]. shortcut: that list is the known digit-bodied schemes, not every registered one.
fn is_external(url: &str) -> bool {
    if url.starts_with("//") {
        return true;
    }
    let Some(i) = url.find(':') else {
        return false;
    };
    let scheme = &url[..i];
    let is_scheme = i > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    let line_suffix = !url[i + 1..].is_empty() && url[i + 1..].bytes().all(|b| b.is_ascii_digit());
    is_scheme && !(line_suffix && !DIGIT_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()))
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// `stem.ext` with a short alphanumeric extension, optionally followed by `:line`.
fn has_extension(s: &str) -> bool {
    let s = match s.rsplit_once(':') {
        Some((head, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => s,
    };
    s.rsplit_once('.').is_some_and(|(_, ext)| {
        (1..=16).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Whether an inline-code literal has a shape resolution can use (architecture §7): a Rust path with `::` (not
/// into `std`, `core` or `alloc`), `<path.ext>#<Name>`, `schema.object`, `name()`, or anything containing `/` or
/// ending in a file extension. Commands, bare words and URLs are not.
fn code_site(literal: &str) -> bool {
    if literal.is_empty() || literal.contains(char::is_whitespace) || literal.contains("://") {
        return false;
    }
    if literal.contains("::") {
        let first = literal.split("::").next().unwrap_or("");
        return !first.is_empty()
            && !literal.ends_with("::")
            && !matches!(first, "std" | "core" | "alloc");
    }
    if literal.contains('/') {
        return true;
    }
    if let Some((path, name)) = literal.split_once('#') {
        return has_extension(path) && is_ident(name);
    }
    if let Some(name) = literal.strip_suffix("()") {
        return is_ident(name);
    }
    if let Some((schema, object)) = literal.split_once('.')
        && is_ident(schema)
        && is_ident(object)
    {
        return true;
    }
    has_extension(literal)
}

fn is_close_anchor(html: &str) -> bool {
    let h = html.trim();
    h.len() >= 4 && h.as_bytes()[..3].eq_ignore_ascii_case(b"</a") && h[3..].trim() == ">"
}

/// An open tag as an HTML tokenizer reads it: its length, its lowercased name and the ids it carries.
struct Tag {
    len: usize,
    name: String,
    ids: Vec<String>,
}

/// Parses an open tag at the start of `s`. Attribute values may be quoted (a `>` inside quotes does not end the
/// tag); the first of a repeated attribute wins, as in HTML. `ids` holds the value of `name` (lowercased: GitHub
/// renders an authored `name="Echo"` as `echo`, see the golden corpus) and of `id` (as written: no GitHub rendering of
/// an authored id with capitals is on record, so it is not folded and a link must match it exactly), without empty
/// values, values with whitespace and repeats. Values are not entity-decoded. None when `s` starts no open tag or the
/// tag has no end.
fn parse_tag(s: &str) -> Option<Tag> {
    s.strip_prefix('<')?;
    tag_at(s, 1)
}

// End tags use the same quote-aware scan, with the name starting after `</`.
fn tag_at(s: &str, start: usize) -> Option<Tag> {
    let bytes = s.as_bytes();
    if !bytes.get(start)?.is_ascii_alphabetic() {
        return None;
    }
    let mut i = start;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'/' | b'>') {
        i += 1;
    }
    let name = s[start..i].to_ascii_lowercase();
    let mut ids: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    loop {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if *bytes.get(i)? == b'>' {
            return Some(Tag {
                len: i + 1,
                name,
                ids,
            });
        }
        // a name takes its first byte whatever it is (a leading '=' belongs to the name), which also ensures progress
        let start = i;
        i += 1;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        let attr = s[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            seen.push(attr);
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = match *bytes.get(i)? {
            q @ (b'"' | b'\'') => {
                let v = i + 1;
                let close = v + bytes[v..].iter().position(|&b| b == q)?;
                i = close + 1;
                &s[v..close]
            }
            _ => {
                let v = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                &s[v..i]
            }
        };
        if seen.contains(&attr) {
            continue;
        }
        seen.push(attr.clone());
        let id = match attr.as_str() {
            "name" => value.to_lowercase(),
            "id" => value.to_owned(),
            _ => continue,
        };
        if !id.is_empty() && !id.contains(|c: char| c.is_ascii_whitespace()) && !ids.contains(&id) {
            ids.push(id);
        }
    }
}

/// Elements whose content is text, not markup: an anchor-looking string inside is no anchor.
const RAW_TEXT: [&str; 9] = [
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "plaintext",
];

/// The length of the content of a raw-text element together with its end tag, or None when the end tag is missing.
/// An end tag is `</name` followed by whitespace, `/` or `>`: `</textareax` ends nothing.
fn raw_text_len(text: &str, name: &str) -> Option<usize> {
    if name == "plaintext" {
        return None;
    }
    for (pos, _) in text.match_indices("</") {
        let end = pos + 2 + name.len();
        if text
            .get(pos + 2..end)
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            && text
                .as_bytes()
                .get(end)
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
        {
            return Some(pos + tag_at(&text[pos..], 2)?.len);
        }
    }
    None
}

/// The anchors in the raw text of an HTML block as (start, end, ids), by a small tokenizer that skips what browsers
/// do not read as markup: comments (an unterminated one, a bogus comment `<!…>` or `<?…>`), the content of raw-text
/// elements, and the quoted values inside other tags. An unterminated tag or comment ends the scan, because its text
/// swallows the rest of the block. The span runs from the open tag to the next `</a>` unless another `<a` opens first,
/// in which case it is the open tag alone. Only tags with ids are returned.
fn anchor_tags(raw: &str) -> Vec<(usize, usize, Vec<String>)> {
    let mut found: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut open: Option<(usize, usize, Vec<String>)> = None;
    let mut i = 0;
    'scan: while let Some(k) = raw[i..].find('<') {
        i += k;
        let rest = &raw[i..];
        if let Some(body) = rest.strip_prefix("<!--") {
            let skip = if body.starts_with('>') {
                1
            } else if body.starts_with("->") {
                2
            } else {
                match body.find("-->") {
                    Some(p) => p + 3,
                    None => break 'scan,
                }
            };
            i += 4 + skip;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            match rest.find('>') {
                Some(p) => i += p + 1,
                None => break 'scan,
            }
            continue;
        }
        if let Some(after) = rest.strip_prefix("</") {
            if after.starts_with(|c: char| c.is_ascii_alphabetic()) {
                let Some(tag) = tag_at(rest, 2) else {
                    break 'scan;
                };
                if tag.name == "a"
                    && let Some((s, _, ids)) = open.take()
                {
                    found.push((s, i + tag.len, ids));
                }
                i += tag.len;
            } else {
                i += 1;
            }
            continue;
        }
        match parse_tag(rest) {
            None if rest.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic) => break 'scan,
            None => i += 1,
            Some(tag) => {
                let end = i + tag.len;
                if tag.name == "a" {
                    found.extend(open.take());
                    open = Some((i, end, tag.ids));
                    i = end;
                } else if RAW_TEXT.contains(&tag.name.as_str()) {
                    let Some(len) = raw_text_len(&raw[end..], &tag.name) else {
                        break 'scan;
                    };
                    i = end + len;
                } else {
                    i = end;
                }
            }
        }
    }
    found.extend(open);
    found.retain(|(_, _, ids)| !ids.is_empty());
    found.sort_by_key(|f| f.0);
    found
}
