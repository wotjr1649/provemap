//! The corpus allow-list, `eval/corpora.toml` (docs/development.md, "Corpora and oracles").

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    corpus: Vec<Corpus>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Corpus {
    pub id: String,
    pub language: String,
    pub repository: String,
    pub commit: String,
    pub tree_digest: String,
    pub alt_commit: Option<String>,
    pub alt_tree_digest: Option<String>,
    pub licence: String,
    pub held_out: bool,
    /// 1 for the list as first merged, whose held-out flags follow the hash rule; a later batch holds corpora the
    /// owner adds (spec A1), with held-out flags the owner chose (archive/pre-0003:docs/changes/0001-poc/status.md Log).
    pub batch: u32,
    /// What the corpus would execute if built or installed: `build_scripts`, `proc_macros`, `install_scripts`,
    /// `clr`, `triggers`.
    pub executes: Vec<String>,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub stripped: Vec<String>,
    pub reviewer: String,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub reviewed: toml::value::Datetime,
    /// Real before/after commit pairs of this project and the commits they use (design 224): never an id, never a
    /// development input of its own.
    #[serde(default)]
    pub history: Option<History>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    #[serde(default)]
    pub endpoint: Vec<Endpoint>,
    #[serde(default)]
    pub pair: Vec<Pair>,
}

/// One further pinned commit of a project, with the review of its own tree.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub commit: String,
    pub tree_digest: String,
    pub licence: String,
    pub executes: Vec<String>,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub stripped: Vec<String>,
    pub reviewer: String,
    pub reviewed: toml::value::Datetime,
}

/// A real before/after pair, by full commit SHA; both sides are pins of the same corpus.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub before: String,
    pub after: String,
}

/// A commit a corpus pins, with its tree digest.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Pin<'a> {
    pub commit: &'a str,
    pub digest: &'a str,
}

impl Corpus {
    /// The pins of the corpus in file order: `commit`, `alt_commit`, then the history endpoints.
    pub fn pins(&self) -> Vec<Pin<'_>> {
        let alt = self.alt_commit.as_deref().map(|commit| Pin {
            commit,
            digest: self.alt_tree_digest.as_deref().unwrap_or_default(),
        });
        let endpoints = self.history.iter().flat_map(|h| &h.endpoint).map(|e| Pin {
            commit: &e.commit,
            digest: &e.tree_digest,
        });
        let own = Pin {
            commit: &self.commit,
            digest: &self.tree_digest,
        };
        std::iter::once(own).chain(alt).chain(endpoints).collect()
    }

    /// Each history pair with its two sides resolved to pins (`None` for a commit the corpus does not pin).
    pub fn pairs(&self) -> Vec<(Option<Pin<'_>>, Option<Pin<'_>>)> {
        let pins = self.pins();
        let pin = |commit: &str| pins.iter().find(|p| p.commit == commit).copied();
        let pairs = self.history.iter().flat_map(|h| &h.pair);
        pairs.map(|p| (pin(&p.before), pin(&p.after))).collect()
    }

    /// Markdown corpora and corpora with history are checked against every other entry; legacy ones only as before.
    fn scoped(&self) -> bool {
        self.language == "markdown" || self.history.is_some()
    }
}

/// Repository URLs compared as GitHub compares them: letter case and a trailing `.git`.
fn norm_repository(u: &str) -> String {
    let u = u.to_ascii_lowercase();
    u.strip_suffix(".git").map(str::to_owned).unwrap_or(u)
}

/// Reads and checks the list.
pub fn load(path: &Path) -> Result<Vec<Corpus>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text)
}

/// The list read once through `read`: the checked entries and the SHA-256 (hex) of the exact bytes they came from.
pub(crate) fn load_snapshot(
    path: &Path,
    read: &dyn Fn(&Path) -> std::io::Result<Vec<u8>>,
) -> Result<(Vec<Corpus>, String)> {
    use sha2::{Digest, Sha256};
    let bytes = read(path).with_context(|| format!("reading {}", path.display()))?;
    let sha = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let text =
        String::from_utf8(bytes).with_context(|| format!("{} is not UTF-8", path.display()))?;
    Ok((parse(&text)?, sha))
}

fn parse(text: &str) -> Result<Vec<Corpus>> {
    let list: List = toml::from_str(text)?;
    check(&list.corpus)?;
    Ok(list.corpus)
}

/// The listed corpus of a repository URL, compared as GitHub compares them (letter case, a trailing `.git`), or of a
/// commit, which a fork or mirror serves under another URL.
pub fn listed<'a>(corpora: &'a [Corpus], repository: &str, commit: &str) -> Option<&'a Corpus> {
    corpora.iter().find(|c| {
        norm_repository(&c.repository) == norm_repository(repository)
            || c.pins().iter().any(|p| p.commit == commit)
    })
}

/// The held-out third of one language's first batch (rounded up): the ids with the smallest BLAKE3 hex digests
/// (spec A1).
pub fn held_out<'a>(corpora: &'a [Corpus], language: &str) -> HashSet<&'a str> {
    let mut ids: Vec<_> = corpora
        .iter()
        .filter(|c| c.language == language && c.batch == 1)
        .map(|c| c.id.as_str())
        .collect();
    ids.sort_by_cached_key(|id| blake3::hash(id.as_bytes()).to_hex().to_string());
    let n = ids.len().div_ceil(3);
    ids.into_iter().take(n).collect()
}

const EXECUTES: [&str; 5] = [
    "build_scripts",
    "proc_macros",
    "install_scripts",
    "clr",
    "triggers",
];

pub(crate) fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check(corpora: &[Corpus]) -> Result<()> {
    let mut ids = HashSet::new();
    for c in corpora {
        let id = &c.id;
        if !ids.insert(id.as_str()) {
            bail!("{id} is listed twice");
        }
        if !["rust", "typescript", "tsql", "python", "markdown"].contains(&c.language.as_str()) {
            bail!("{id}: unknown language {}", c.language);
        }
        crate::fetch::owner_repo(&c.repository)?;
        if c.licence.is_empty() || c.reviewer.is_empty() {
            bail!("{id}: licence and reviewer are required");
        }
        if c.batch == 0 {
            bail!("{id}: batches start at 1");
        }
        if !hex(&c.commit, 40) || !hex(&c.tree_digest, 64) {
            bail!("{id}: commit or tree_digest is malformed");
        }
        match (&c.alt_commit, &c.alt_tree_digest) {
            (None, None) => {}
            (Some(a), Some(d)) if hex(a, 40) && hex(d, 64) => {}
            _ => bail!("{id}: alt_commit and alt_tree_digest go together"),
        }
        for e in &c.executes {
            if !EXECUTES.contains(&e.as_str()) {
                bail!("{id}: unknown executes flag {e}");
            }
        }
    }
    for language in corpora
        .iter()
        .map(|c| c.language.as_str())
        .collect::<HashSet<_>>()
    {
        let held = held_out(corpora, language);
        for c in corpora
            .iter()
            .filter(|c| c.language == language && c.batch == 1)
        {
            if c.held_out != held.contains(c.id.as_str()) {
                bail!(
                    "{}: held_out must be {} by the corpus-id hash rule",
                    c.id,
                    !c.held_out
                );
            }
        }
    }
    check_scoped(corpora)?;
    Ok(())
}

/// Provenance that must be filled in: non-blank licence and reviewer, and a reviewed value with a calendar date.
fn provenance(
    what: &str,
    licence: &str,
    reviewer: &str,
    reviewed: &toml::value::Datetime,
) -> Result<()> {
    if licence.trim().is_empty() || reviewer.trim().is_empty() {
        bail!("{what} licence and reviewer must not be blank");
    }
    if reviewed.date.is_none() {
        bail!("{what} reviewed needs a calendar date");
    }
    Ok(())
}

/// The rules of design 224 (history, Markdown); they apply only to entries with history or language `markdown`.
fn check_scoped(corpora: &[Corpus]) -> Result<()> {
    for c in corpora.iter().filter(|c| c.scoped()) {
        let id = &c.id;
        if c.language == "markdown" {
            provenance(&format!("{id}:"), &c.licence, &c.reviewer, &c.reviewed)?;
            // the name as G2 and `listed` read it (one `.git` removed, lower-cased), so the id never depends on URL spelling
            let repository = norm_repository(&c.repository);
            let name = repository.rsplit('/').next().unwrap_or_default();
            if *id != format!("markdown-{}", name.replace('_', "-")) {
                bail!("{id}: a markdown id must be markdown-<repository name>");
            }
        }
        let pins = c.pins();
        for (i, p) in pins.iter().enumerate() {
            if pins[..i].iter().any(|q| q.commit == p.commit) {
                bail!("{id}: commit {} is pinned twice", p.commit);
            }
        }
        let Some(history) = &c.history else { continue };
        if c.held_out {
            bail!("{id}: history is refused on a held-out corpus");
        }
        for e in &history.endpoint {
            if !hex(&e.commit, 40) || !hex(&e.tree_digest, 64) {
                bail!("{id}: history endpoint commit or tree_digest is malformed");
            }
            if let Some(flag) = e.executes.iter().find(|f| !EXECUTES.contains(&f.as_str())) {
                bail!("{id}: history endpoint: unknown executes flag {flag}");
            }
            provenance(
                &format!("{id}: history endpoint"),
                &e.licence,
                &e.reviewer,
                &e.reviewed,
            )?;
        }
        for (i, (p, sides)) in history.pair.iter().zip(c.pairs()).enumerate() {
            if !hex(&p.before, 40) || !hex(&p.after, 40) {
                bail!("{id}: history pair commit is malformed");
            }
            if sides.0.is_none() || sides.1.is_none() {
                bail!("{id}: history pair commit is not pinned by this corpus");
            }
            if p.before == p.after {
                bail!("{id}: history pair has the same commit on both sides");
            }
            for q in &history.pair[..i] {
                if (&q.before, &q.after) == (&p.before, &p.after) {
                    bail!(
                        "{id}: history pair {} -> {} duplicates another history pair",
                        p.before,
                        p.after
                    );
                }
                if (&q.before, &q.after) == (&p.after, &p.before) {
                    bail!(
                        "{id}: history pair {} -> {} is the reverse of another history pair",
                        p.before,
                        p.after
                    );
                }
            }
        }
    }
    // against every other entry, in both orders: one pass over the unordered pairs with either one in scope
    for (i, a) in corpora.iter().enumerate() {
        for b in &corpora[i + 1..] {
            if !(a.scoped() || b.scoped()) {
                continue;
            }
            let (x, y) = (&a.id, &b.id);
            if a.id.eq_ignore_ascii_case(&b.id)
                && (a.language == "markdown" || b.language == "markdown")
            {
                bail!("{x} and {y} differ only in letter case");
            }
            if norm_repository(&a.repository) == norm_repository(&b.repository) {
                let roles = if a.held_out == b.held_out {
                    ""
                } else {
                    ": one project cannot be both development and held out"
                };
                bail!(
                    "{x} and {y} both list the repository {}{roles}",
                    a.repository
                );
            }
            let (pa, pb) = (a.pins(), b.pins());
            if let Some(p) = pa.iter().find(|p| pb.iter().any(|q| q.commit == p.commit)) {
                bail!("{x} and {y} both pin commit {}", p.commit);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod history_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, held_out: bool, batch: u32) -> String {
        format!(
            "[[corpus]]\nid = \"{id}\"\nlanguage = \"rust\"\nrepository = \"https://github.com/o/{id}\"\ncommit = \"{}\"\n\
             tree_digest = \"{}\"\nlicence = \"MIT\"\nheld_out = {held_out}\nbatch = {batch}\nexecutes = []\n\
             stripped = []\nreviewer = \"r\"\nreviewed = 2026-12-04\n",
            "a".repeat(40),
            "b".repeat(64)
        )
    }

    #[test]
    fn the_held_out_flags_of_the_first_batch_follow_the_hash_rule() {
        let ids = ["a", "b", "c", "d"];
        let first: String = ids.iter().map(|id| entry(id, false, 1)).collect();
        let probe = toml::from_str::<List>(&first).unwrap().corpus;
        let held = held_out(&probe, "rust");
        assert_eq!(held.len(), 2);
        let good: String = ids
            .iter()
            .map(|id| entry(id, held.contains(id), 1))
            .collect();
        assert_eq!(parse(&good).unwrap().len(), 4);
        let bad: String = ids
            .iter()
            .map(|id| entry(id, !held.contains(id), 1))
            .collect();
        assert!(parse(&bad).is_err());
        assert!(parse(&format!("{}{}", entry("a", true, 1), entry("a", true, 1))).is_err());
        assert!(parse(&entry("a", true, 0)).is_err());
        // corpora the owner adds later leave the first batch's held-out set alone and keep the flags the owner chose
        let six_later: String = ["e", "f", "g", "h", "i", "j"]
            .iter()
            .map(|id| entry(id, true, 2))
            .collect();
        let list = parse(&format!("{good}{six_later}")).unwrap();
        assert_eq!(held_out(&list, "rust"), held);
        for later in [true, false] {
            let with_later = format!("{good}{}{}", entry("e", later, 2), entry("f", !later, 2));
            assert_eq!(parse(&with_later).unwrap().len(), 6);
        }
    }

    #[test]
    fn a_listed_repository_is_found_in_any_spelling() {
        let list = parse(&entry("a", true, 1)).unwrap();
        for url in [
            "https://github.com/o/a",
            "https://github.com/O/A",
            "https://github.com/o/a.git",
        ] {
            assert_eq!(
                listed(&list, url, &"c".repeat(40)).map(|c| c.id.as_str()),
                Some("a"),
                "{url}"
            );
        }
        assert!(listed(&list, "https://github.com/o/ab", &"c".repeat(40)).is_none());
        // a fork serves the listed commit under its own name
        assert_eq!(
            listed(&list, "https://github.com/fork/x", &"a".repeat(40)).map(|c| c.id.as_str()),
            Some("a")
        );
    }

    #[test]
    fn the_committed_list_is_valid() {
        load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/corpora.toml")).unwrap();
    }
}
