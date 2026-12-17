//! GitHub-compatible heading slugs, pinned by the golden corpus `eval/fixtures/markdown/heading-reference.jsonl`
//! (headings rendered by GitHub, including Korean, emoji and repeated titles).
//!
//! The rule is github-slugger's: lowercase the text, keep letters, marks, numbers, connector punctuation, the two
//! join controls, `-` and the space, turn each space into `-`, then make the id unique with a `-N` suffix. Unlike
//! `comrak::Anchorizer`, the empty slug is not pre-claimed (a heading of only punctuation gets ``, then `-1`) and
//! U+200C / U+200D survive.

use std::collections::HashMap;
use std::sync::LazyLock;

pub(super) fn kept(c: char) -> bool {
    static LETTER_MARK_CONNECTOR: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[\p{L}\p{M}\p{Pc}]").expect("static Unicode classes"));
    matches!(c, ' ' | '-' | '\u{200C}' | '\u{200D}')
        || c.is_numeric()
        || LETTER_MARK_CONNECTOR.is_match(c.encode_utf8(&mut [0; 4]))
}

/// The slug before uniqueness is applied.
pub(super) fn base(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|&c| kept(c))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// One per document: remembers the slugs it has handed out.
#[derive(Default)]
pub(super) struct Slugger {
    seen: HashMap<String, u32>,
}

impl Slugger {
    pub(super) fn slug(&mut self, text: &str) -> String {
        let base = base(text);
        let mut slug = base.clone();
        while self.seen.contains_key(&slug) {
            let n = self.seen.get(&base).copied().unwrap_or(0) + 1;
            self.seen.insert(base.clone(), n);
            slug = format!("{base}-{n}");
        }
        self.seen.insert(slug.clone(), 0);
        slug
    }
}
