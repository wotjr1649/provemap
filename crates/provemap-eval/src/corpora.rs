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

/// The held-out third of one language's corpora (rounded up): the ids with the smallest BLAKE3 hex digests (spec A1).
pub fn held_out<'a>(corpora: &'a [Corpus], language: &str) -> HashSet<&'a str> {
    let mut ids: Vec<_> = corpora
        .iter()
        .filter(|c| c.language == language)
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
        for c in corpora.iter().filter(|c| c.language == language) {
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

    fn entry(id: &str, held_out: bool) -> String {
        format!(
            "[[corpus]]\nid = \"{id}\"\nlanguage = \"rust\"\nrepository = \"https://github.com/o/{id}\"\ncommit = \"{}\"\n\
             tree_digest = \"{}\"\nlicence = \"MIT\"\nheld_out = {held_out}\nexecutes = []\nstripped = []\n\
             reviewer = \"r\"\nreviewed = 2026-12-04\n",
            "a".repeat(40),
            "b".repeat(64)
        )
    }

    #[test]
    fn the_held_out_flags_must_follow_the_hash_rule() {
        let ids = ["a", "b", "c", "d"];
        let probe: Vec<Corpus> = ids
            .iter()
            .map(|id| {
                toml::from_str::<List>(&entry(id, false))
                    .unwrap()
                    .corpus
                    .remove(0)
            })
            .collect();
        let held = held_out(&probe, "rust");
        assert_eq!(held.len(), 2);
        let good: String = ids.iter().map(|id| entry(id, held.contains(id))).collect();
        assert_eq!(parse(&good).unwrap().len(), 4);
        let bad: String = ids.iter().map(|id| entry(id, !held.contains(id))).collect();
        assert!(parse(&bad).is_err());
        assert!(parse(&format!("{}{}", entry("a", true), entry("a", true))).is_err());
    }

    #[test]
    fn the_committed_list_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/corpora.toml");
        if path.exists() {
            load(&path).unwrap();
        }
    }
}
