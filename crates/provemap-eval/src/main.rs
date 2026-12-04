//! Development-only evaluation tool: oracle comparisons, the differential test and latency measurements
//! (docs/architecture.md §2). Not shipped.

mod corpora;
mod fetch;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "provemap development tool (not shipped)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Fetch listed corpora by commit, strip them and check their tree digests.
    Fetch {
        /// Corpus ids from the corpus list.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Fetch the second pinned commit (`alt_commit`) instead of `commit`.
        #[arg(long)]
        alt: bool,
        /// Allow held-out corpora: only with the owner's approval (docs/development.md).
        #[arg(long)]
        held_out_approved: bool,
        #[command(flatten)]
        paths: Paths,
    },
    /// Fetch a candidate that is not listed yet, only to write its entry: prints its tree digest and what was
    /// stripped. Its files are read, never executed (docs/development.md).
    FetchCandidate {
        /// `https://github.com/<owner>/<repository>`
        repository: String,
        /// Full commit SHA.
        commit: String,
        #[command(flatten)]
        paths: Paths,
    },
}

#[derive(clap::Args)]
struct Paths {
    /// The corpus list.
    #[arg(long, default_value = "eval/corpora.toml")]
    corpora: PathBuf,
    /// Where corpora go; defaults to %LOCALAPPDATA%\provemap-eval\corpora.
    #[arg(long)]
    dest: Option<PathBuf>,
}

impl Paths {
    fn dest(&self) -> Result<PathBuf> {
        if let Some(d) = &self.dest {
            return Ok(d.clone());
        }
        let base =
            std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set: pass --dest")?;
        Ok(Path::new(&base).join("provemap-eval").join("corpora"))
    }
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Fetch {
            ids,
            alt,
            held_out_approved,
            paths,
        } => {
            let list = corpora::load(&paths.corpora)?;
            let dest = paths.dest()?;
            for id in &ids {
                let c = list
                    .iter()
                    .find(|c| &c.id == id)
                    .with_context(|| format!("{id} is not listed"))?;
                if c.held_out && !held_out_approved {
                    bail!(
                        "{id} is held out: it is fetched only with the owner's approval (--held-out-approved)"
                    );
                }
                let (commit, digest) = match (alt, &c.alt_commit, &c.alt_tree_digest) {
                    (false, ..) => (&c.commit, &c.tree_digest),
                    (true, Some(commit), Some(digest)) => (commit, digest),
                    (true, ..) => bail!("{id} has no alt_commit"),
                };
                let dir = dest.join(id).join(commit);
                let tree = fetch::fetch(&c.repository, commit, &dir)?;
                if &tree.digest != digest {
                    bail!(
                        "{id}@{commit}: tree digest {} differs from the listed {digest}",
                        tree.digest
                    );
                }
                println!(
                    "{id}@{commit}: {} files, digest ok: {}",
                    tree.files,
                    dir.display()
                );
            }
        }
        Command::FetchCandidate {
            repository,
            commit,
            paths,
        } => {
            // a listed corpus, a GitHub fork of one, or any copy at a listed commit is fetched by id, so the held-out
            // guard applies
            let list = corpora::load(&paths.corpora)?;
            let mut urls = vec![repository.clone()];
            urls.extend(fetch::github_names(&repository)?);
            for url in urls {
                if let Some(c) = corpora::listed(&list, &url, &commit) {
                    bail!("{url} is listed as {}: fetch it by id", c.id);
                }
            }
            let (_, name) = fetch::owner_repo(&repository)?;
            let dir = paths.dest()?.join("candidates").join(name).join(&commit);
            if dir.exists() {
                bail!(
                    "{} exists: delete it or pass another --dest, so that the digest and the stripped files come from a fresh fetch",
                    dir.display()
                );
            }
            let tree = fetch::fetch(&repository, &commit, &dir)?;
            println!("dir = {}", dir.display());
            println!("files = {}", tree.files);
            println!("tree_digest = {:?}", tree.digest);
            println!("stripped = {:?}", tree.stripped);
            println!("links skipped = {:?}", tree.links);
        }
    }
    Ok(())
}
