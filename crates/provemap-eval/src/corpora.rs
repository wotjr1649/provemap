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
    /// owner adds (spec A1), with held-out flags the owner chose (status.md Log).
    pub batch: u32,
    /// What the corpus would execute if built or installed: `build_scripts`, `proc_macros`, `install_scripts`,
    /// `clr`, `triggers`.
    pub executes: Vec<String>,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub stripped: Vec<String>,
    pub reviewer: String,
    #[allow(dead_code, reason = "recorded for reviewers")]
    pub reviewed: toml::value::Datetime,
}

/// Reads and checks the list.
pub fn load(path: &Path) -> Result<Vec<Corpus>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text)
}

fn parse(text: &str) -> Result<Vec<Corpus>> {
    let list: List = toml::from_str(text)?;
    check(&list.corpus)?;
    Ok(list.corpus)
}

/// The listed corpus of a repository URL, compared as GitHub compares them (letter case, a trailing `.git`), or of a
/// commit, which a fork or mirror serves under another URL.
pub fn listed<'a>(corpora: &'a [Corpus], repository: &str, commit: &str) -> Option<&'a Corpus> {
    let norm = |u: &str| {
        let u = u.to_ascii_lowercase();
        u.strip_suffix(".git").map(str::to_owned).unwrap_or(u)
    };
    corpora.iter().find(|c| {
        norm(&c.repository) == norm(repository)
            || c.commit == commit
            || c.alt_commit.as_deref() == Some(commit)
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

fn check(corpora: &[Corpus]) -> Result<()> {
    let mut ids = HashSet::new();
    let hex = |s: &str, n: usize| {
        s.len() == n
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    for c in corpora {
        let id = &c.id;
        if !ids.insert(id.as_str()) {
            bail!("{id} is listed twice");
        }
        if !["rust", "typescript", "tsql"].contains(&c.language.as_str()) {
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
            if ![
                "build_scripts",
                "proc_macros",
                "install_scripts",
                "clr",
                "triggers",
            ]
            .contains(&e.as_str())
            {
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
    Ok(())
}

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
