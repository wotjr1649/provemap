//! What a language provides to the runner: its extractor, its fixture and expectations, its edit generators and its row of the
//! mutation matrix. The runner has no branch on a language.

use provemap_engine::index::Extractor;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One row's result: `Pending(step)` is a row whose subject is built in a later step.
#[derive(Debug)]
pub enum Outcome {
    Pass,
    Fail(String),
    Pending(&'static str),
}

/// What a rule switch must do in a lane (design 2.4): fail some seed, be asserted silent because another rule covers it, or be
/// a no-op because no member implements the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    MustFail,
    Redundant,
    NoOp,
    /// No witness in this fixture and none asserted either way: another lane owns the obligation (owner item 10: Rust rule 6 is
    /// covered by the corpus mutation lane). The lane is not run for this rule.
    NoWitness,
}

/// A generated file past the size limit, and the parse-timeout trigger where a language has one.
pub struct OverLimit {
    pub path: &'static str,
    pub filler: &'static str,
    /// `None`: the parse limit is a fixed 10 s (`graph.parse_timeout_ms`) and no short input of this language reaches it.
    pub parse_timeout: Option<&'static str>,
}

#[derive(Deserialize)]
pub struct ParseCase {
    pub name: String,
    pub path: String,
    pub symbols: Vec<String>,
    pub sites: Vec<String>,
    /// The expected position of every symbol and site, in the file's plain UTF-8 text, as byte ranges written in the data:
    /// `symbol|kind|name|name_start..name_end|item_start..item_end|item text` and `site|kind|name|start..end`.
    pub spans: Vec<String>,
}

#[derive(Deserialize)]
pub struct Expected {
    pub symbols: Vec<String>,
    pub sites: Vec<String>,
}

#[derive(Deserialize)]
pub struct ResolveCase {
    pub rule: String,
    pub polarity: String,
    pub path: String,
    pub needle: String,
    pub status: String,
    pub reason: Option<String>,
    pub decider: String,
    pub targets: Vec<String>,
}

/// `tests/fixtures/<name>/cases.json`.
#[derive(Deserialize)]
pub struct Cases {
    pub parse: Vec<ParseCase>,
    pub extract: BTreeMap<String, Expected>,
    /// Row 2's expected positions per file, in the notation of `ParseCase::spans`; a file with symbols or sites has an entry.
    #[serde(default)]
    pub extract_spans: BTreeMap<String, Vec<String>>,
    pub resolve: Vec<ResolveCase>,
}

/// An edit the adapter owns, from `mutations.json`: swap `a` and `b` in a file (whichever is present becomes the other), or
/// create the file with `text` / delete it.
#[derive(Clone, Deserialize)]
pub struct Mutation {
    #[serde(default)]
    pub partition: Option<String>,
    pub name: String,
    pub path: String,
    pub a: Option<String>,
    pub b: Option<String>,
    pub text: Option<String>,
}

pub trait Adapter: Sync {
    /// The partition id: the extractor's name.
    fn name(&self) -> &'static str;
    /// A fresh member.
    fn extractor(&self) -> Box<dyn Extractor + Send>;
    /// Its directory under tests/fixtures.
    fn fixture(&self) -> &'static str;
    /// Where its package lives in the mixed fixture (`` or `web/`).
    fn mixed_prefix(&self) -> &'static str;
    fn over_limit(&self) -> OverLimit;
    /// Files of this language an ignore edit may name, relative to its package.
    fn ignore_candidates(&self) -> &'static [&'static str];
    /// Resolution inputs relative to its package: the generic operation rewrites one without changing its meaning.
    fn inputs(&self) -> &'static [&'static str];
    /// The rule switches in order 1 to 6 for this language alone, per design 2.4.
    fn mutation_rules(&self) -> Vec<(u8, Rule)>;
    /// Edges of this language's files that differ between the mixed graph and the language alone by design (owner item 6: a
    /// lookup that probes a path another partition owns is unproven beside that partition): pairs of (the edge line in the mixed
    /// graph, the edge line alone). Each pair must be present on both sides and nothing else may differ.
    fn foreign_probes(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn cases(fixture: &str) -> Cases {
    let text = std::fs::read_to_string(fixtures().join(fixture).join("cases.json")).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{fixture}/cases.json: {e}"))
}

/// The mutations of `fixture` that belong to `adapter`.
pub fn mutations(fixture: &str, adapter: &str) -> Vec<Mutation> {
    let text = std::fs::read_to_string(fixtures().join(fixture).join("mutations.json")).unwrap();
    let all: Vec<Mutation> =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{fixture}/mutations.json: {e}"));
    all.into_iter()
        .filter(|m| m.partition.as_deref().is_none_or(|p| p == adapter))
        .collect()
}
