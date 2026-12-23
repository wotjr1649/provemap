//! Development-only evaluation tool: oracle comparisons, the differential test and latency measurements
//! (docs/architecture.md §2). Not shipped.

mod a1;
mod corpora;
mod cost;
mod differential;
mod differential_ts;
mod editcost;
mod fetch;
mod freshness;
mod golden;
#[cfg(test)]
mod heading_reference;
mod history;
mod index;
mod kinds;
mod markdown_replay;
mod questions;
mod scip;
mod serve;
mod tsgolden;

use std::io::Write;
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
    /// Verify S6 labels and paired controls using prepared PROVEMAP_P7_INPUT and PROVEMAP_P7_OUTPUT directories.
    MarkdownReplay,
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
        /// Retrieve one commit the corpus pins (primary, alternate or history endpoint) into the cache, verified
        /// against its listed tree digest; development corpora only, one id (docs/development.md).
        #[arg(long, conflicts_with = "alt")]
        pin: Option<String>,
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
    /// Replay every history pair of a development corpus on private copies of its retrieved trees and verify each
    /// result against the pair's after tree. Reads the cache only; no network (docs/development.md).
    HistoryReplay {
        id: String,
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
    /// Write the TypeScript goldens of fetched development corpora with `tsc --lsp --stdio` (spec, "Oracle contract")
    /// and refresh eval/goldens/SHA256SUMS.
    GoldenTypescript {
        #[arg(required = true)]
        ids: Vec<String>,
        /// The native `tsc` executable of the TypeScript version docs/development.md records.
        #[arg(long)]
        tsc: PathBuf,
        /// The generation date written to the header (YYYY-MM-DD).
        #[arg(long)]
        generated: String,
        /// Seconds to wait for any answer before failing.
        #[arg(long, default_value_t = 300)]
        timeout: u64,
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
    /// Index fetched development corpora with provemap's TypeScript extractor and compare its edges with their goldens
    /// (spec A1); held-out corpora are refused (P9). Oracle edges without targets count against precision only.
    A1Typescript {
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
    /// Edit fan-out and commit time for the definitions named --name in a fetched development corpus (plan step P3):
    /// a signature change and a rename, each committed --reps times.
    EditCostRust {
        id: String,
        #[arg(long, default_value = "new")]
        name: String,
        #[arg(long, default_value_t = 5)]
        reps: usize,
        #[command(flatten)]
        paths: Paths,
    },
    /// The Rust differential test (spec A2): seeded edit scripts on a scratch copy of a fetched development corpus and
    /// its alt_commit; after every operation the incremental graph must equal a full build. With --mutation, the
    /// invalidator mutation test: each invalidation rule disabled in turn must fail a seed.
    DifferentialRust {
        id: String,
        #[arg(long, default_value_t = 50)]
        seeds: u64,
        #[arg(long, default_value_t = 0)]
        first: u64,
        /// Disable each rule of docs/architecture.md §3 in turn and require a failing seed among --seeds.
        #[arg(long)]
        mutation: bool,
        /// With --mutation, disable only this rule.
        #[arg(long)]
        rule: Option<u8>,
        /// Seeds run at once; defaults to the available parallelism.
        #[arg(long)]
        jobs: Option<usize>,
        /// With --mutation, print each failure's operations and first difference.
        #[arg(long)]
        verbose: bool,
        #[command(flatten)]
        paths: Paths,
    },
    /// The TypeScript differential test (spec B4): seeded edit scripts on a scratch copy of a fetched TypeScript development
    /// corpus; after every operation the incremental graph must equal a full build. With --mutation, each invalidation rule
    /// disabled in turn is checked against the TypeScript column of the matrix in architecture §11 (owner decision Q6): an
    /// independent rule must fail a seed, a redundant rule must not.
    DifferentialTypescript {
        id: String,
        #[arg(long, default_value_t = 50)]
        seeds: u64,
        #[arg(long, default_value_t = 0)]
        first: u64,
        /// Check the matrix: every rule disabled in turn.
        #[arg(long)]
        mutation: bool,
        /// With --mutation, disable only this rule.
        #[arg(long)]
        rule: Option<u8>,
        /// Seeds run at once; defaults to the available parallelism.
        #[arg(long)]
        jobs: Option<usize>,
        /// With --mutation, print each failure's operations and first difference.
        #[arg(long)]
        verbose: bool,
        #[command(flatten)]
        paths: Paths,
    },
    /// The freshness comparison (archive/pre-0003:docs/changes/0001-poc/plan.md, "Freshness comparison (D-029)"; P4r's preliminary,
    /// report only): how long after a file save each tool's answer reflects it.
    Freshness {
        #[command(subcommand)]
        mode: FreshnessMode,
    },
    /// Ask a provemap binary the question suite of change 0003 and score the answers (spec G1;
    /// eval/questions/README.md). Trees are cloned and read; nothing of them is built or run.
    Questions(questions::Options),
    /// Measure build, edit-to-answer and answer time, database size and peak memory on pinned trees (spec G5).
    Cost(cost::Options),
}

#[derive(Subcommand)]
enum FreshnessMode {
    /// Each tool once on fresh copies of fetched development corpora (held-out corpora are refused), the tool order
    /// rotated from corpus to corpus.
    Session {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Cycles of the five kinds of change per corpus.
        #[arg(long, default_value_t = 10)]
        cycles: usize,
        /// Changes a tool is excluded from, as tool:language:kind (repeated or comma-separated), each settled by the
        /// static review and a probe.
        #[arg(long, value_delimiter = ',')]
        exclude: Vec<String>,
        #[command(flatten)]
        run: freshness::Args,
        #[command(flatten)]
        paths: Paths,
    },
    /// Each tool on a small TypeScript tree and a small Rust tree generated here, each kind made --reps times with no
    /// exclusions, to settle which kinds each tool reflects.
    Probe {
        #[arg(long, default_value_t = 3)]
        reps: usize,
        #[command(flatten)]
        run: freshness::Args,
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

/// What `fetch` was asked: the ids, the flags and the paths.
#[derive(Clone, Copy)]
struct FetchArgs<'a> {
    ids: &'a [String],
    alt: bool,
    held_out_approved: bool,
    pin: Option<&'a str>,
    paths: &'a Paths,
}

/// `fetch`: the legacy fetch of listed corpora, or with `--pin` the history retrieval of `history.rs`. `download` is
/// `fetch::fetch` in the binary and a counting fake in tests, so ordering claims are proved on this code.
/// `<prefix>-<pid>-<nanos>-<n>` with a process-local counter; no random source. The history commands take their temporary
/// names from here (`history::Hooks::next_name`), so `history.rs` owns no process interaction.
fn unique_name(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{prefix}-{}-{nanos}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn fetch_cmd(
    a: &FetchArgs,
    download: &dyn Fn(&str, &str, &Path) -> Result<fetch::Tree>,
    h: &history::Hooks,
    out: &mut dyn Write,
) -> Result<()> {
    let FetchArgs {
        ids,
        alt,
        held_out_approved,
        pin,
        paths,
    } = *a;
    if let Some(commit) = pin {
        // one id, so that no prefix of several is fetched before a later id is refused
        let [id] = ids else {
            bail!("--pin takes exactly one corpus id");
        };
        let (list, sha) = corpora::load_snapshot(&paths.corpora, &*h.read)?;
        let plan = history::plan_pin(&list, id, commit, &paths.dest()?, h)?;
        let done = history::retrieve_pin(&plan, download, h)?;
        writeln!(
            out,
            "list-sha256 {sha}\n{id}@{commit} digest {} files {} verified",
            done.digest, done.files
        )?;
        out.flush()?;
        return Ok(());
    }
    let list = corpora::load(&paths.corpora)?;
    let dest = paths.dest()?;
    for id in ids {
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
        let tree = download(&c.repository, commit, &dir)?;
        if &tree.digest != digest {
            bail!(
                "{id}@{commit}: tree digest {} differs from the listed {digest}",
                tree.digest
            );
        }
        writeln!(
            out,
            "{id}@{commit}: {} files, digest ok: {}",
            tree.files,
            dir.display()
        )?;
    }
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Questions(o) => questions::run(&o)?,
        Command::Cost(o) => cost::run(&o)?,
        Command::MarkdownReplay => markdown_replay::run(),
        Command::Fetch {
            ids,
            alt,
            held_out_approved,
            pin,
            paths,
        } => fetch_cmd(
            &FetchArgs {
                ids: &ids,
                alt,
                held_out_approved,
                pin: pin.as_deref(),
                paths: &paths,
            },
            &fetch::fetch,
            &history::Hooks::real(),
            &mut std::io::stdout(),
        )?,
        Command::HistoryReplay { id, paths } => history::history_replay_cmd(
            &id,
            &paths.corpora,
            &paths.dest()?,
            &std::env::temp_dir(),
            &mut std::io::stdout(),
            &mut std::io::stderr(),
            &history::Hooks::real(),
        )?,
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
                let path = golden::write(&goldens, c, &golden::render(&header, &edges)?)?;
                println!("{id}: {} edges: {}", edges.len(), path.display());
            }
        }
        Command::GoldenTypescript {
            ids,
            tsc,
            generated,
            timeout,
            goldens,
            kinds,
            paths,
        } => {
            let list = corpora::load(&paths.corpora)?;
            let table = kinds::load(&kinds)?;
            let dest = paths.dest()?;
            // every requested id is checked before tsc is started
            let corpora = ids
                .iter()
                .map(|id| {
                    let c = list
                        .iter()
                        .find(|c| &c.id == id)
                        .with_context(|| format!("{id} is not listed"))?;
                    if c.held_out {
                        bail!("{id} is held out: its golden is generated only at P9 (spec A1)");
                    }
                    if c.language != "typescript" {
                        bail!("{id} is not a TypeScript corpus");
                    }
                    Ok((id, c))
                })
                .collect::<Result<Vec<_>>>()?;
            let version = tsgolden::version(&tsc)?;
            for (id, c) in corpora {
                let tree_dir = dest.join(id).join(&c.commit);
                // re-hashes a fetched tree, or fetches it
                let tree = fetch::fetch(&c.repository, &c.commit, &tree_dir)?;
                if tree.digest != c.tree_digest {
                    bail!(
                        "{id}: tree digest {} differs from the listed one",
                        tree.digest
                    );
                }
                let started = std::time::Instant::now();
                let (edges, stats) = tsgolden::golden(
                    &tsc,
                    &tree_dir,
                    &table.typescript,
                    std::time::Duration::from_secs(timeout),
                )?;
                // tsc reads the fetched tree in place: it must not have written anything there
                let tree = fetch::fetch(&c.repository, &c.commit, &tree_dir)?;
                if tree.digest != c.tree_digest {
                    bail!(
                        "{id}: tree digest {} differs from the listed one after the run",
                        tree.digest
                    );
                }
                let header = golden::Header {
                    corpus: id,
                    repository: &c.repository,
                    commit: &c.commit,
                    tree_digest: &c.tree_digest,
                    oracle: format!(
                        "tsc {version} (--lsp --stdio; textDocument/definition with linkSupport; no packages installed)"
                    ),
                    platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
                    generated: &generated,
                };
                let path = golden::write(&goldens, c, &golden::render_compact(&header, &edges)?)?;
                let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
                for e in &edges {
                    *kinds.entry(&e.kind).or_default() += 1;
                }
                println!(
                    "{id}: {} files, {} sites, {} edges ({} without targets) in {:.1} s: {}\n  by kind: {kinds:?}\n  dropped: {:?}\n  files with parse errors: {:?}\n  targets without a name token: {:?}\n  follow-up requests: {}",
                    stats.files,
                    stats.sites,
                    edges.len(),
                    edges.iter().filter(|e| e.targets.is_empty()).count(),
                    started.elapsed().as_secs_f64(),
                    path.display(),
                    stats.dropped,
                    stats.files_with_errors,
                    stats.nameless,
                    stats.follow_ups
                );
            }
        }
        Command::A1Rust {
            ids,
            goldens,
            kinds,
            misses,
            paths,
        } => a1_command("rust", &ids, &goldens, &kinds, misses.as_deref(), &paths)?,
        Command::A1Typescript {
            ids,
            goldens,
            kinds,
            misses,
            paths,
        } => a1_command(
            "typescript",
            &ids,
            &goldens,
            &kinds,
            misses.as_deref(),
            &paths,
        )?,
        Command::EditCostRust {
            id,
            name,
            reps,
            paths,
        } => {
            let list = corpora::load(&paths.corpora)?;
            let c = list
                .iter()
                .find(|c| c.id == id)
                .with_context(|| format!("{id} is not listed"))?;
            if c.held_out || c.language != "rust" {
                bail!("{id} is held out or not a Rust corpus");
            }
            let dir = paths.dest()?.join(&id).join(&c.commit);
            let tree = fetch::fetch(&c.repository, &c.commit, &dir)?;
            if tree.digest != c.tree_digest {
                bail!(
                    "{id}: tree digest {} differs from the listed one",
                    tree.digest
                );
            }
            println!("{id}@{}", c.commit);
            editcost::run(
                &differential::load(&dir)?,
                &name,
                reps.max(1),
                &std::env::temp_dir().join(format!("provemap-editcost-{}", std::process::id())),
            )?;
        }
        Command::DifferentialRust {
            id,
            seeds,
            first,
            mutation,
            rule,
            jobs,
            verbose,
            paths,
        } => {
            let list = corpora::load(&paths.corpora)?;
            let dest = paths.dest()?;
            let c = list
                .iter()
                .find(|c| c.id == id)
                .with_context(|| format!("{id} is not listed"))?;
            if c.held_out {
                bail!("{id} is held out: it is run only at P9 with the owner's approval (spec A2)");
            }
            if c.language != "rust" {
                bail!("{id} is not a Rust corpus");
            }
            let (Some(alt_commit), Some(alt_digest)) = (&c.alt_commit, &c.alt_tree_digest) else {
                bail!("{id} has no alt_commit");
            };
            // re-hashes the fetched trees, or fetches them
            let mut trees = vec![];
            for (commit, digest) in [(&c.commit, &c.tree_digest), (alt_commit, alt_digest)] {
                let dir = dest.join(&id).join(commit);
                let tree = fetch::fetch(&c.repository, commit, &dir)?;
                if &tree.digest != digest {
                    bail!(
                        "{id}@{commit}: tree digest {} differs from the listed one",
                        tree.digest
                    );
                }
                trees.push(differential::load(&dir)?);
            }
            let (base, alt) = (&trees[0], &trees[1]);
            let jobs = jobs.unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
            });
            let started = std::time::Instant::now();
            if mutation {
                let mut survived = vec![];
                for rule in rule.map_or(1..=6u8, |r| r..=r) {
                    let found = differential::search(
                        first..first + seeds,
                        base,
                        alt,
                        differential::without(rule),
                        &format!("rule{rule}"),
                        jobs,
                    )?;
                    match found.failure {
                        Some(f) => {
                            let _ = std::fs::remove_dir_all(&f.scratch);
                            println!(
                                "rule {rule} off: seed {} fails after operation {} ({})",
                                f.seed,
                                f.operations.len() - 1,
                                f.operations.last().map_or("", String::as_str)
                            );
                            if verbose {
                                println!("{f}");
                            }
                        }
                        None => {
                            println!(
                                "rule {rule} off: no seed in {first}..{} fails",
                                first + seeds
                            );
                            survived.push(rule);
                        }
                    }
                }
                println!("{:.1} s on {jobs} threads", started.elapsed().as_secs_f64());
                if !survived.is_empty() {
                    bail!(
                        "the mutation test missed rules {survived:?}: each disabled rule must fail a seed"
                    );
                }
            } else {
                let found = differential::search(
                    first..first + seeds,
                    base,
                    alt,
                    provemap_engine::index::Invalidation::default(),
                    "a2",
                    jobs,
                )?;
                if let Some(f) = found.failure {
                    bail!("{f}");
                }
                println!(
                    "A2 ({id}): seeds {first}..{}, {} operations, every dump equal to a full build, {:.1} s on {jobs} threads\noperations: {:?}",
                    first + seeds,
                    found.operations,
                    started.elapsed().as_secs_f64(),
                    found.kinds
                );
            }
        }
        Command::DifferentialTypescript {
            id,
            seeds,
            first,
            mutation,
            rule,
            jobs,
            verbose,
            paths,
        } => {
            use differential_ts::Expect;
            let list = corpora::load(&paths.corpora)?;
            let c = list
                .iter()
                .find(|c| c.id == id)
                .with_context(|| format!("{id} is not listed"))?;
            if c.held_out {
                bail!("{id} is held out: it is run only at P9 with the owner's approval (spec A2)");
            }
            if c.language != "typescript" {
                bail!("{id} is not a TypeScript corpus");
            }
            // re-hashes the fetched tree, or fetches it
            let dir = paths.dest()?.join(&id).join(&c.commit);
            let tree = fetch::fetch(&c.repository, &c.commit, &dir)?;
            if tree.digest != c.tree_digest {
                bail!(
                    "{id}@{}: tree digest {} differs from the listed one",
                    c.commit,
                    tree.digest
                );
            }
            let base = differential::load(&dir)?;
            let jobs = jobs.unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
            });
            let started = std::time::Instant::now();
            let run = |invalidation: provemap_engine::index::Invalidation, tag: &str| {
                differential::search_with(
                    first..first + seeds,
                    tag,
                    jobs,
                    &|seed, scratch, kinds| {
                        differential_ts::run_seed(seed, &base, invalidation, scratch, kinds)
                    },
                )
            };
            if mutation {
                let mut bad = vec![];
                for (n, expect) in differential_ts::MATRIX {
                    if rule.is_some_and(|r| r != n) {
                        continue;
                    }
                    let found = run(differential::without(n), &format!("rule{n}"))?;
                    match (&found.failure, expect) {
                        (Some(f), Expect::MustFail) => {
                            println!(
                                "rule {n} off, must fail: seed {} fails after operation {} ({})",
                                f.seed,
                                f.operations.len() - 1,
                                f.operations.last().map_or("", String::as_str)
                            );
                            if verbose {
                                println!("{f}");
                            }
                        }
                        (None, Expect::MustFail) => {
                            println!(
                                "rule {n} off, must fail: no seed in {first}..{} fails",
                                first + seeds
                            );
                            bad.push(format!("rule {n} must fail a seed and none did"));
                        }
                        (None, e) => {
                            println!("rule {n} off, {e:?}: silent over {seeds} seeds, as asserted")
                        }
                        (Some(f), e) => {
                            println!("rule {n} off, {e:?}: seed {} fails\n{f}", f.seed);
                            bad.push(format!("rule {n} is {e:?} but seed {} fails", f.seed));
                        }
                    }
                    if let Some(f) = found.failure {
                        differential_ts::discard_witness(expect, &f);
                    }
                }
                println!("{:.1} s on {jobs} threads", started.elapsed().as_secs_f64());
                if !bad.is_empty() {
                    bail!("the TypeScript matrix (architecture §11) does not hold: {bad:?}");
                }
            } else {
                let found = run(provemap_engine::index::Invalidation::default(), "ts")?;
                if let Some(f) = found.failure {
                    bail!("{f}");
                }
                println!(
                    "B4 ({id}): seeds {first}..{}, {} operations, every dump equal to a full build, {:.1} s on {jobs} threads\noperations: {:?}",
                    first + seeds,
                    found.operations,
                    started.elapsed().as_secs_f64(),
                    found.kinds
                );
            }
        }
        Command::Freshness { mode } => match mode {
            FreshnessMode::Session {
                ids,
                cycles,
                exclude,
                run,
                paths,
            } => {
                let list = corpora::load(&paths.corpora)?;
                let dest = paths.dest()?;
                let exclude = exclude
                    .iter()
                    .map(|e| freshness::parse_exclusion(e))
                    .collect::<Result<Vec<_>>>()?;
                let mut inputs = vec![];
                for id in &ids {
                    let c = list
                        .iter()
                        .find(|c| &c.id == id)
                        .with_context(|| format!("{id} is not listed"))?;
                    if c.held_out {
                        bail!(
                            "{id} is held out: the freshness comparison uses development corpora only"
                        );
                    }
                    let lang = freshness::Lang::of(&c.language)?;
                    // re-hashes a fetched tree, or fetches it
                    let tree = dest.join(id).join(&c.commit);
                    let fetched = fetch::fetch(&c.repository, &c.commit, &tree)?;
                    if fetched.digest != c.tree_digest {
                        bail!(
                            "{id}: tree digest {} differs from the listed one",
                            fetched.digest
                        );
                    }
                    inputs.push(freshness::Input {
                        id: id.clone(),
                        lang,
                        tree,
                    });
                }
                freshness::session(&run, &inputs, cycles, &exclude)?;
            }
            FreshnessMode::Probe { reps, run } => freshness::probe(&run, reps)?,
        },
    }
    Ok(())
}

/// Spec A1 on fetched development corpora of one language: index each with provemap, compare with its golden, print
/// the table and gates (held-out corpora are refused).
fn a1_command(
    language: &str,
    ids: &[String],
    goldens: &Path,
    kinds: &Path,
    misses: Option<&Path>,
    paths: &Paths,
) -> Result<()> {
    if ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len() {
        bail!("duplicate corpus IDs are not allowed");
    }
    let list = corpora::load(&paths.corpora)?;
    let table = kinds::load(kinds)?;
    let lang = match language {
        "rust" => &table.rust,
        _ => &table.typescript,
    };
    let dest = paths.dest()?;
    let mut total = std::collections::BTreeMap::<String, a1::Counts>::new();
    let mut miss_lines = String::new();
    for id in ids {
        let c = list
            .iter()
            .find(|c| &c.id == id)
            .with_context(|| format!("{id} is not listed"))?;
        if c.held_out {
            bail!(
                "{id} is held out: it is evaluated only at P9 with the owner's approval (spec A1)"
            );
        }
        if c.language != language {
            bail!("{id} is not a {language} corpus");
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
        let (edges, took) = match language {
            "rust" => index::edges(&tree_dir, provemap_engine::rust::Rust)?,
            _ => index::edges(
                &tree_dir,
                provemap_engine::typescript::TypeScript::default(),
            )?,
        };
        let mut parsed = std::collections::BTreeMap::new();
        let mut classify = |path: &str, start: usize, end: usize| {
            let (text, tree) = parsed
                .entry(path.to_owned())
                .or_insert_with(|| index::parse(&tree_dir, path));
            let tree = tree.as_ref()?;
            let _ = text;
            lang.classify(tree, start, end)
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
            "{id}: {} provemap edges, {} oracle edges, full build {:.2} s",
            edges.len(),
            oracle.len(),
            took.as_secs_f64()
        );
        for (g, n) in groups {
            total.entry(g).or_default().add(&n);
        }
    }
    let report = match language {
        "rust" => a1::report(&total, 0.50, "rust (whole)", Some(a1::RUST_GATED)),
        _ => a1::report(&total, 0.60, "typescript (whole)", None),
    };
    println!("\n{}", report.text);
    if let Some(path) = misses {
        std::fs::write(path, miss_lines)?;
    }
    if !report.passed {
        bail!("A1 quality gates failed; see the report and mismatch output");
    }
    Ok(())
}
