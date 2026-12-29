//! Windows CLI and the stdio service. Only the lease holder ever indexes.
mod answer;
mod mcp;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use provemap_engine::{
    confine::{Root, fold_case, local_path, user_file},
    data_dir::{self, Placement},
    fresh::MAX_WAIT_MS,
    index::Indexer,
    markdown, settings,
    store::{self, Reader, Writer},
    watch,
};
use serde_json::{Value, json};
use std::{
    env,
    io::Read,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// The longest line a host's hook may print.
const HOOK_CHARS: usize = 1000;

#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Keep owned graph data in the selected worktree (explicit opt-in).
    #[arg(long, global = true)]
    in_repository: bool,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    Index {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        full: bool,
    },
    Status {
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Answer from the graph in plain text. Exits with 3 when a name matches several definitions, 4 when none.
    Explore {
        query: String,
        /// Without it the query says what is meant: a definition, a file, `A -> B`, a name or words.
        #[arg(long, value_enum)]
        view: Option<mcp::View>,
        /// Files just changed: the answer waits briefly for them to be indexed.
        #[arg(long, num_args = 1..)]
        changed: Vec<String>,
        #[arg(long)]
        root: Option<PathBuf>,
    },
    Serve {
        #[arg(long)]
        root: Option<PathBuf>,
    },
    Hook {
        #[arg(value_enum)]
        event: Event,
        #[arg(long)]
        root: Option<PathBuf>,
    },
    HostConfig {
        #[arg(value_parser=["codex"])]
        host: String,
    },
    /// Print the editor schema without opening a repository.
    SettingsSchema,
}
#[derive(Clone, ValueEnum)]
#[value(rename_all = "PascalCase")]
enum Event {
    SessionStart,
    UserPromptSubmit,
}

#[derive(Debug)]
enum SafeCliError {
    Settings(String),
    MissingUserProfile,
    NoRepository,
    RefusedRoot,
    RefusedSettings,
    WatcherStopped,
    IndexingFailed,
}

impl SafeCliError {
    fn message(&self) -> &str {
        match self {
            Self::Settings(message) => message,
            Self::MissingUserProfile => "missing USERPROFILE",
            Self::NoRepository => "no repository, specify --root",
            Self::RefusedRoot => "refused root",
            Self::RefusedSettings => "refused settings location or file",
            Self::WatcherStopped => "watcher stopped",
            Self::IndexingFailed => "indexing failed",
        }
    }
}

impl std::fmt::Display for SafeCliError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for SafeCliError {}

/// Decode strictly first. Only known schema names and fixed constraints may reach diagnostics.
fn parse_settings(input: &[u8]) -> Result<settings::Settings, SafeCliError> {
    serde_json::from_slice(input).map_err(|error| {
        let location = format!(
            "settings.json line {}, column {}",
            error.line(),
            error.column()
        );
        let message = error.to_string();
        if message.starts_with("unknown field") {
            return SafeCliError::Settings(format!("{location}: unknown key, see settings-schema"));
        }
        if let Some(rest) = message.strip_prefix("duplicate field `") {
            let field = rest.split('`').next().unwrap_or("");
            if field.len() <= 64
                && settings::schema()
                    .to_string()
                    .contains(&format!("\"{field}\":"))
            {
                return SafeCliError::Settings(format!("{location}: duplicate key {field}"));
            }
            return SafeCliError::Settings(format!("{location}: duplicate key"));
        }
        // A diagnostic-only parse cannot recover an invalid file or erase a duplicate.
        fn mismatch(schema: &Value, v: &Value, path: &str) -> Option<String> {
            if let Some(fields) = schema["properties"].as_object() {
                if !v.is_object() {
                    return Some(format!("{path} requires an object"));
                }
                for (k, rule) in fields {
                    if let Some(x) = v.get(k)
                        && let Some(reason) = mismatch(rule, x, &format!("{path}.{k}"))
                    {
                        return Some(reason);
                    }
                }
            } else if schema["type"] == "integer"
                && !v
                    .as_u64()
                    .is_some_and(|n| n <= schema["maximum"].as_u64().unwrap())
            {
                return Some(format!(
                    "{path} requires an integer in {}..={}",
                    schema["minimum"], schema["maximum"]
                ));
            } else if schema["type"] == "string" && !v.is_string() {
                return Some(format!("{path} requires a string"));
            }
            None
        }
        let detail = serde_json::from_slice::<Value>(input)
            .ok()
            .and_then(|v| mismatch(&settings::schema(), &v, "settings"))
            .unwrap_or_else(|| "expected strict JSON with bounded integer settings".into());
        SafeCliError::Settings(format!("{location}: {detail}"))
    })
}

#[derive(Clone)]
struct Project {
    root: Root,
    placement: Placement,
    id: String,
    writer: Arc<AtomicBool>,
    /// Text the answers of this process have read.
    cache: Arc<provemap_engine::query::answer::Cache>,
}
impl Project {
    fn open(dir: Option<PathBuf>, hook: bool, in_repository: bool) -> Result<Self> {
        let profile =
            PathBuf::from(env::var_os("USERPROFILE").ok_or(SafeCliError::MissingUserProfile)?);
        let path = if let Some(p) = dir {
            std::path::absolute(p)?
        } else {
            let cwd = if hook {
                let v: Value = serde_json::from_reader(std::io::stdin().take(1 << 20))
                    .context("hook input")?;
                PathBuf::from(v["cwd"].as_str().context("missing cwd")?)
            } else {
                env::current_dir()?
            };
            local_path(&cwd)?;
            let mut found = None;
            for p in cwd.ancestors() {
                if p.join(".git").try_exists()? {
                    found = Some(p.to_owned());
                    break;
                }
            }
            found.ok_or(SafeCliError::NoRepository)?
        };
        local_path(&path)?;
        let root = Root::new(&path)?;
        let canonical = Root::new(&profile)?;
        if root.path().parent().is_none()
            || fold_case(&root.path().to_string_lossy())
                == fold_case(&canonical.path().to_string_lossy())
        {
            return Err(SafeCliError::RefusedRoot.into());
        }
        let home = env::var_os("PROVEMAP_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| profile.join(".provemap"));
        let input = user_file(&home, &root, "settings.json", 65536)
            .context(SafeCliError::RefusedSettings)?;
        let config = parse_settings(input.as_deref().unwrap_or(b"{}"))?;
        settings::install(config).map_err(SafeCliError::Settings)?;
        let id = data_dir::engine_id(settings::components());
        let placement = if in_repository {
            Placement::InRepository
        } else {
            let base = data_dir::default_base()?;
            local_path(&base)?;
            Placement::External { base }
        };
        Ok(Self {
            root,
            placement,
            id,
            writer: Arc::default(),
            cache: Arc::default(),
        })
    }
    fn reader(&self) -> store::Result<Reader> {
        Reader::open_placed(&self.root, &self.placement, &self.id)
    }
    fn acquire(&self) -> store::Result<Option<Writer>> {
        let w = Writer::open_placed(&self.root, &self.placement, &self.id)?;
        if let Some(w) = &w {
            w.begin_startup()?;
            self.writer.store(true, Ordering::Release);
        }
        Ok(w)
    }
    fn status(&self) -> Result<Value> {
        answer::status(self)
    }
    fn index(&self, full: bool) -> Result<u8> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(mut w) = self.acquire()? {
                if full && w.graph_version()? > 0 {
                    w.rebuild()?;
                    w.begin_startup()?;
                }
                let mut ix = Indexer::new(self.root.clone(), w, markdown::mixed());
                ix.rehash()?;
                let status = self.status()?;
                println!("{status}");
                return Ok(if status["index_state"] == "ready" {
                    0
                } else {
                    1
                });
            }
            if Instant::now() >= deadline {
                println!("{}", self.status()?);
                return Ok(3);
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    fn serve(self) -> Result<()> {
        let mut first = self.acquire()?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let worker = self.clone();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()?;
        let (done, mut ended) = tokio::sync::oneshot::channel();
        let handle = thread::spawn(move || {
            let result = (|| -> Result<()> {
                loop {
                    if let Some(w) = first.take() {
                        let mut ix = Indexer::new(worker.root.clone(), w, markdown::mixed());
                        ix.rehash()?;
                        watch::watch(&mut ix, &watch::Timing::default(), &signal)?;
                        return Ok(());
                    }
                    for _ in 0..40 {
                        if signal.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                    first = worker.acquire()?;
                }
            })();
            let _ = done.send(());
            result
        });
        let result = runtime.block_on(async {
            tokio::select! {
            v=mcp::serve(self)=>v,
            _=&mut ended=>Err(SafeCliError::WatcherStopped.into())
            }
        });
        stop.store(true, Ordering::Release);
        handle.join().map_err(|_| SafeCliError::IndexingFailed)??;
        result
    }
    fn hook(&self) -> Result<()> {
        let mut reader = match self.reader() {
            Ok(r) => r,
            Err(store::StoreError::Placement(e))
                if matches!(e.reason(), Some(data_dir::Reason::NotCreated)) =>
            {
                println!("provemap version 0 building pending 0 tool explore");
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let answer = reader.read(|c| {
            // the entries, and those among them that are files
            let sql = "SELECT count(*), count(*) FILTER (WHERE path <> ?1) FROM queue";
            let (queued, files): (i64, i64) =
                c.query_row(sql, [store::HEAD_PATH], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let ready = store::meta(c, "full_sweep_seen")?.as_deref() == Some("true")
                && queued == 0
                && store::meta(c, "startup")?.as_deref() != Some("1")
                && store::meta(c, "discovery_pending")?.as_deref() != Some("true")
                && store::meta(c, "failed_inputs")?.is_none_or(|s| s == "[]")
                && store::meta(c, "rehash_owed")?.is_none_or(|s| s == "null");
            Ok((files, ready))
        })?;
        let line = format!(
            "provemap version {} {} pending {} tool explore",
            answer.graph_version,
            if answer.value.1 { "ready" } else { "building" },
            answer.value.0
        );
        ensure!(line.len() < HOOK_CHARS, "hook limit");
        println!("{line}");
        Ok(())
    }
}
fn run() -> Result<u8> {
    let cli = Cli::parse();
    #[cfg(feature = "index-diagnostics")]
    if matches!(cli.action, Action::Index { .. } | Action::Serve { .. }) {
        provemap_engine::diagnostics::enable_from_env();
    }
    match cli.action {
        Action::Index { root, full } => {
            return Project::open(root, false, cli.in_repository)?.index(full);
        }
        Action::Serve { root } => Project::open(root, false, cli.in_repository)?.serve()?,
        Action::Explore {
            query,
            view,
            changed,
            root,
        } => {
            use provemap_engine::query::answer::{Outcome, View};
            let project = Project::open(root, false, cli.in_repository)?;
            let wait = if changed.is_empty() { 0 } else { MAX_WAIT_MS };
            let view = view.map(View::from);
            let reply = answer::explore(&project, &query, view, &changed, wait)?;
            print!("{}", reply.text);
            return Ok(match reply.outcome {
                Outcome::Answered => 0,
                Outcome::Several => 3,
                Outcome::Nothing => 4,
            });
        }
        Action::Status { root } => println!(
            "{}",
            Project::open(root, false, cli.in_repository)?.status()?
        ),
        Action::Hook { root, .. } => Project::open(root, true, cli.in_repository)?.hook()?,
        Action::SettingsSchema => println!("{}", settings::schema()),
        Action::HostConfig { .. } => {
            let exe = env::current_exe()?
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_owned();
            ensure!(
                !exe.contains(['"', '%', '!', '`', '$', '\n', '\r']),
                "unsupported executable path"
            );
            let hook = |event: &str| json!([{"hooks":[{"type":"command","command":format!("\"{}\" hook {}",exe,event)}]}]);
            println!(
                "# config.toml\n[mcp_servers.provemap]\ncommand = {}\nargs = [\"serve\"]\n\n# hooks.json\n{}",
                json!(exe),
                json!({"hooks":{"SessionStart":hook("SessionStart"),"UserPromptSubmit":hook("UserPromptSubmit")}})
            );
        }
    }
    Ok(0)
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => {
            #[cfg(feature = "index-diagnostics")]
            provemap_engine::diagnostics::shutdown();
            ExitCode::from(code)
        }
        Err(e) => {
            let placement = match e.downcast_ref::<store::StoreError>() {
                Some(store::StoreError::Placement(error)) => error.reason(),
                _ => None,
            };
            #[cfg(feature = "index-diagnostics")]
            {
                let safe = placement
                    .map(|reason| reason.as_str())
                    .or_else(|| e.downcast_ref::<SafeCliError>().map(SafeCliError::message))
                    .unwrap_or("operation failed");
                if provemap_engine::diagnostics::shutdown_after_failure(safe) {
                    return ExitCode::FAILURE;
                }
            }
            if let Some(reason) = placement {
                eprintln!("provemap: {}", reason.as_str())
            } else if e.is::<store::StoreError>() || e.is::<std::io::Error>() {
                eprintln!("provemap: operation failed")
            } else {
                eprintln!("provemap: {e}")
            }
            ExitCode::FAILURE
        }
    }
}
