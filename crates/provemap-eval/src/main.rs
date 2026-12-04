//! Development-only evaluation tool: oracle comparisons, the differential test and latency measurements
//! (docs/architecture.md §2). Not shipped.

mod a1;
mod corpora;
mod fetch;
mod golden;
mod index;
mod kinds;
mod scip;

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
    /// Write the Rust goldens of fetched development corpora with `rust-analyzer scip` (spec, "Oracle contract") and
    /// refresh eval/goldens/SHA256SUMS.
    GoldenRust {
        #[arg(required = true)]
        ids: Vec<String>,
        /// The rust-analyzer binary of the version docs/development.md records.
        #[arg(long)]
        rust_analyzer: PathBuf,
        /// The rustup toolchain whose standard library sources the oracle reads, e.g. 1.100.1-x86_64-pc-windows-msvc.
        #[arg(long)]
        toolchain: String,
        /// The generation date written to the header (YYYY-MM-DD).
        #[arg(long)]
        generated: String,
        #[arg(long, default_value = "eval/goldens")]
        goldens: PathBuf,
        #[arg(long, default_value = "eval/kinds.toml")]
        kinds: PathBuf,
        #[command(flatten)]
        paths: Paths,
    },
    /// Index fetched development corpora with provemap's Rust extractor and compare its edges with their goldens
    /// (spec A1); held-out corpora are refused (P9).
    A1Rust {
        #[arg(required = true)]
        ids: Vec<String>,
        #[arg(long, default_value = "eval/goldens")]
        goldens: PathBuf,
        #[arg(long, default_value = "eval/kinds.toml")]
        kinds: PathBuf,
        /// Write each mismatch as a JSON line here, for diagnosis.
        #[arg(long)]
        misses: Option<PathBuf>,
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
        Command::GoldenRust {
            ids,
            rust_analyzer,
            toolchain,
            generated,
            goldens,
            kinds,
            paths,
        } => {
            let list = corpora::load(&paths.corpora)?;
            let table = kinds::load(&kinds)?;
            let dest = paths.dest()?;
            for id in &ids {
                let c = list
                    .iter()
                    .find(|c| &c.id == id)
                    .with_context(|| format!("{id} is not listed"))?;
                if c.held_out {
                    bail!("{id} is held out: its golden is generated only at P9 (spec A1)");
                }
                if c.language != "rust" {
                    bail!("{id} is not a Rust corpus");
                }
                // re-hashes a fetched tree, or fetches it
                let tree_dir = dest.join(id).join(&c.commit);
                let tree = fetch::fetch(&c.repository, &c.commit, &tree_dir)?;
                if tree.digest != c.tree_digest {
                    bail!(
                        "{id}: tree digest {} differs from the listed one",
                        tree.digest
                    );
                }
                let scratch = std::env::temp_dir()
                    .join(format!("provemap-eval-scip-{}-{id}", std::process::id()));
                let indexed = golden::index(&rust_analyzer, &tree_dir, &scratch, &toolchain);
                let _ = std::fs::remove_dir_all(&scratch);
                let (index, version) = indexed?;
                let edges = golden::convert(&index, &tree_dir, &table.rust)?;
                let header = golden::Header {
                    corpus: id,
                    repository: &c.repository,
                    commit: &c.commit,
                    tree_digest: &c.tree_digest,
                    oracle: format!(
                        "{version} (scip; toolchain {toolchain}; build scripts and proc macros off)"
                    ),
                    platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
                    generated: &generated,
                };
                let path = golden::write(&goldens, c, &header, &edges)?;
                println!("{id}: {} edges: {}", edges.len(), path.display());
            }
        }
        Command::A1Rust {
            ids,
            goldens,
            kinds,
            misses,
            paths,
        } => {
            let list = corpora::load(&paths.corpora)?;
            let table = kinds::load(&kinds)?;
            let dest = paths.dest()?;
            let mut total = std::collections::BTreeMap::<String, a1::Counts>::new();
            let mut miss_lines = String::new();
            for id in &ids {
                let c = list
                    .iter()
                    .find(|c| &c.id == id)
                    .with_context(|| format!("{id} is not listed"))?;
                if c.held_out {
                    bail!(
                        "{id} is held out: it is evaluated only at P9 with the owner's approval (spec A1)"
                    );
                }
                let tree_dir = dest.join(id).join(&c.commit);
                let tree = fetch::fetch(&c.repository, &c.commit, &tree_dir)?;
                if tree.digest != c.tree_digest {
                    bail!(
                        "{id}: tree digest {} differs from the listed one",
                        tree.digest
                    );
                }
                let oracle = a1::golden(
                    &std::fs::read_to_string(goldens.join(&c.language).join(format!("{id}.jsonl")))
                        .with_context(|| format!("reading the golden of {id}"))?,
                )?;
                let edges = index::rust_edges(&tree_dir)?;
                let mut parsed = std::collections::BTreeMap::new();
                let mut classify = |path: &str, start: usize, end: usize| {
                    let (text, tree) = parsed
                        .entry(path.to_owned())
                        .or_insert_with(|| index::parse(&tree_dir, path));
                    let tree = tree.as_ref()?;
                    let _ = text;
                    table
                        .rust
                        .classify(tree, start, end)
                        .map(|k| (k.kind.to_owned(), k.method_call))
                };
                let (groups, found) = a1::compare(&oracle, &edges, &mut classify);
                for m in &found {
                    miss_lines += &serde_json::to_string(&serde_json::json!({
                        "corpus": id, "group": m.group, "what": m.what,
                        "site": m.provemap.map(|e| (&e.path, e.start, e.end)).or(m.oracle.map(|o| (&o.path, o.start, o.end))),
                        "provemap": m.provemap.map(|e| serde_json::json!({"status": e.status, "reason": e.reason, "targets": e.targets.iter().map(|t| (&t.path, t.start, t.end)).collect::<Vec<_>>()})),
                        "oracle": m.oracle.map(|o| o.targets.iter().map(|t| (&t.path, t.start, t.end)).collect::<Vec<_>>()),
                    }))?;
                    miss_lines.push('\n');
                }
                println!(
                    "{id}: {} provemap edges, {} oracle edges",
                    edges.len(),
                    oracle.len()
                );
                for (g, n) in groups {
                    total.entry(g).or_default().add(&n);
                }
            }
            println!("\n{}", a1::report(&total, 0.50));
            if let Some(path) = misses {
                std::fs::write(&path, miss_lines)?;
            }
        }
    }
    Ok(())
}
