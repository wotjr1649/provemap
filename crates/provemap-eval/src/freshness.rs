//! The freshness comparison (archive/pre-0003:docs/changes/0001-poc/plan.md, "Freshness comparison (D-029)"; step P4r's preliminary,
//! report only): the time from a file save until each tool's answer reflects it. `session` runs on copies of
//! development corpora, `probe` on two small trees generated here, to settle which kinds each tool reflects.
//!
//! Every tool process starts from the cleared environment of D-028 condition 5 in a fresh home outside its copy. A
//! PowerShell 7 sampler started by this harness, outside the measured tree, records each tool's process tree, peak
//! working set and listening ports once a second, and stops the tree at the end.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// A change not reflected this long after its t0 is failed (plan: "Failures").
const LIMIT: Duration = Duration::from_secs(60);
/// The longest an initial index may take (plan: "Session").
const INIT_LIMIT: Duration = Duration::from_secs(1200);
/// Polls start this often, or as soon as the previous poll ends.
const POLL_EVERY: Duration = Duration::from_millis(10);
/// The pause before each timed change, after the previous one is reflected.
const GAP: Duration = Duration::from_secs(1);
/// The files the five-file change saves together.
const FIVE: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum Tool {
    Provemap,
    Codegraph,
    Graphify,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Tool::Provemap => "provemap",
            Tool::Codegraph => "codegraph",
            Tool::Graphify => "graphify",
        }
    }

    /// Output lines that say the tool stopped watching (the static review's "How each signals that watching
    /// stopped"): its changes not yet reflected then fail and it is restarted.
    fn stop_marks(self) -> &'static [&'static str] {
        match self {
            Tool::Provemap => &["watch stopped:"],
            // mcp/engine.js:278, mcp/project-lifecycle.js:191
            Tool::Codegraph => &["File watcher degraded", "File watcher disabled"],
            // watch.py:3709, 3856; a dead watchdog reader thread prints only a Python traceback
            Tool::Graphify => &["Rebuild failed", "rebuild exceeded", "Exception in thread"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Setting {
    /// Each tool's default settings: the verdict's run.
    Default,
    /// Each tool's smallest wait (report only): CodeGraph's CODEGRAPH_WATCH_DEBOUNCE_MS=100, graphify's watcher with
    /// --debounce 0.
    MinWait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Add,
    Modify,
    RenameSave,
    Delete,
    FiveFile,
}

const KINDS: [Kind; 5] = [
    Kind::Add,
    Kind::Modify,
    Kind::RenameSave,
    Kind::Delete,
    Kind::FiveFile,
];

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Add => "add",
            Kind::Modify => "modify",
            Kind::RenameSave => "rename-save",
            Kind::Delete => "delete",
            Kind::FiveFile => "five-file",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lang {
    Rust,
    TypeScript,
}

impl Lang {
    pub fn of(language: &str) -> Result<Lang> {
        match language {
            "rust" => Ok(Lang::Rust),
            "typescript" => Ok(Lang::TypeScript),
            _ => bail!("the freshness comparison covers Rust and TypeScript, not {language}"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Lang::Rust => "rust",
            Lang::TypeScript => "typescript",
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Lang::Rust => "rs",
            Lang::TypeScript => "ts",
        }
    }

    /// A source file defining one function (plan: "Changes").
    pub fn source(self, name: &str) -> String {
        match self {
            Lang::Rust => format!("pub fn {name}() {{}}\n"),
            Lang::TypeScript => format!("export function {name}(): void {{}}\n"),
        }
    }

    /// Whether a root-relative path is a file of this language as provemap's extractors see it.
    fn owns(self, rel: &str) -> bool {
        match self {
            Lang::Rust => rel.ends_with(".rs"),
            Lang::TypeScript => [".ts", ".tsx", ".mts", ".cts"]
                .iter()
                .any(|e| rel.ends_with(e)),
        }
    }
}

/// `tool:language:kind`, as --exclude takes it.
pub fn parse_exclusion(text: &str) -> Result<(Tool, Lang, Kind)> {
    let parts: Vec<&str> = text.split(':').collect();
    let [tool, lang, kind] = parts[..] else {
        bail!("--exclude {text}: expected tool:language:kind");
    };
    let tool = match tool {
        "provemap" => Tool::Provemap,
        "codegraph" => Tool::Codegraph,
        "graphify" => Tool::Graphify,
        _ => bail!("--exclude {text}: unknown tool {tool}"),
    };
    let kind = KINDS
        .into_iter()
        .find(|k| k.name() == kind)
        .with_context(|| format!("--exclude {text}: unknown kind {kind}"))?;
    Ok((tool, Lang::of(lang)?, kind))
}

#[derive(clap::Args)]
pub struct Args {
    /// A new or empty run directory outside the repository (and outside any git work tree).
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long, value_enum, default_value_t = Setting::Default)]
    pub setting: Setting,
    /// The tools to run, in the order of the first corpus (rotated from corpus to corpus).
    #[arg(long, value_enum, value_delimiter = ',', default_values_t = [Tool::Provemap, Tool::Codegraph, Tool::Graphify])]
    pub tools: Vec<Tool>,
    /// The directory of CodeGraph's codegraph-win32-x64 package (holding node.exe and lib/dist).
    #[arg(long)]
    pub codegraph_pkg: Option<PathBuf>,
    /// graphify's virtual environment (holding Scripts/graphify.exe and Scripts/python.exe).
    #[arg(long)]
    pub graphify_venv: Option<PathBuf>,
    /// The throwaway program that indexes a tree and then runs provemap's watcher on it (`<exe> <tree> <data dir>
    /// <rust|typescript>`; not committed: docs/development.md).
    #[arg(long)]
    pub provemap: Option<PathBuf>,
    /// Seconds to wait after the initial index and the watcher's start, before the warm-up change.
    #[arg(long, default_value_t = 5)]
    pub settle: u64,
}

/// One tree to run on: a fetched corpus, or a generated probe tree.
pub struct Input {
    pub id: String,
    pub lang: Lang,
    pub tree: PathBuf,
}

/// The session: each tool once on each corpus, `cycles` cycles of the five kinds.
pub fn session(
    args: &Args,
    inputs: &[Input],
    cycles: usize,
    exclude: &[(Tool, Lang, Kind)],
) -> Result<()> {
    Run::new(args, exclude.to_vec(), false)?.all(inputs, cycles)
}

/// The probe: the session's machinery on a small TypeScript tree and a small Rust tree generated here, each kind made
/// `reps` times per tool with no exclusions; provemap's records carry its raw OS events.
pub fn probe(args: &Args, reps: usize) -> Result<()> {
    let mut run = Run::new(args, vec![], true)?;
    let mut inputs = vec![];
    for lang in [Lang::TypeScript, Lang::Rust] {
        let tree = run.out.join("probe-src").join(lang.name());
        for (rel, text) in synthetic(lang) {
            let path = tree.join(rel);
            fs::create_dir_all(path.parent().context("a file has a directory")?)?;
            fs::write(&path, text)?;
        }
        inputs.push(Input {
            id: format!("probe-{}", lang.name()),
            lang,
            tree,
        });
    }
    run.all(&inputs, reps)
}

/// The definitions each probe tree holds before any change, with their files: the probe checks that each tool's initial
/// full index has them, apart from what its watcher later reflects.
pub fn initial_wants(lang: Lang) -> Vec<Want> {
    let defs: &[(&str, &str)] = match lang {
        Lang::TypeScript => &[
            ("main", "src/index.ts"),
            ("helper", "src/util.ts"),
            ("add", "src/lib/math.ts"),
        ],
        Lang::Rust => &[
            ("entry", "src/lib.rs"),
            ("add", "src/math.rs"),
            ("helper", "src/util.rs"),
        ],
    };
    defs.iter()
        .map(|(name, file)| Want {
            name: (*name).into(),
            file: (*file).into(),
        })
        .collect()
}

/// The probe trees: a few files with functions and imports.
pub fn synthetic(lang: Lang) -> Vec<(&'static str, &'static str)> {
    match lang {
        Lang::TypeScript => vec![
            (
                "src/index.ts",
                "import { helper } from './util';\nimport { add } from './lib/math';\n\nexport function main(): number {\n  return add(helper(), 1);\n}\n",
            ),
            (
                "src/util.ts",
                "export function helper(): number {\n  return 1;\n}\n",
            ),
            (
                "src/lib/math.ts",
                "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
            ),
            (
                "tsconfig.json",
                "{\n  \"compilerOptions\": { \"strict\": true }\n}\n",
            ),
        ],
        Lang::Rust => vec![
            (
                "Cargo.toml",
                "[package]\nname = \"pmprobe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "pub mod math;\npub mod util;\n\npub fn entry() -> u32 {\n    math::add(util::helper(), 1)\n}\n",
            ),
            (
                "src/math.rs",
                "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n",
            ),
            ("src/util.rs", "pub fn helper() -> u32 {\n    1\n}\n"),
        ],
    }
}

/// Directory names CodeGraph (extraction/index.js:114-153, DEFAULT_IGNORE_DIRS) or graphify (detect.py:988-1010,
/// _SKIP_DIRS) never index; names starting with "." are left out as well (graphify drops them, watch.py:3914-3987).
const SKIPPED_DIRS: &[&str] = &[
    "node_modules",
    "bower_components",
    "jspm_packages",
    "web_modules",
    "storybook-static",
    "out-tsc",
    "dist",
    "build",
    "out",
    "coverage",
    "__pycache__",
    "__pypackages__",
    "venv",
    "target",
    "obj",
    "vendor",
    "Pods",
    "Carthage",
    "DerivedData",
    "lua_modules",
    "__history",
    "__recovery",
    "site-packages",
    "lib64",
    "graphify-out",
    "lcov-report",
    "visual-tests",
    "visual-test",
    "__snapshots__",
    "dist-protected",
];

/// Where the changes go.
#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    /// The directory ("" for the root).
    pub dir: String,
    /// The file that chose it.
    pub file: String,
    /// The first file of the language in path order, when it was passed over, and why.
    pub skipped: Option<(String, String)>,
}

/// Why a file's directory is not one every compared tool indexes, if it is not.
fn ignored_dir(rel: &str) -> Option<String> {
    let dirs: Vec<&str> = rel.split('/').collect();
    dirs[..dirs.len() - 1].iter().find_map(|d| {
        if d.starts_with('.') {
            Some(format!(
                "its directory {d:?} starts with \".\", which graphify's watcher drops"
            ))
        } else if SKIPPED_DIRS.iter().any(|s| s.eq_ignore_ascii_case(d)) {
            Some(format!(
                "its directory {d:?} is one CodeGraph or graphify does not index"
            ))
        } else {
            None
        }
    })
}

/// The directory the changes go to: that of the first file of the language in path order, among the files provemap
/// indexes, whose directories every compared tool indexes (the first such file in path order may be passed over).
pub fn change_dir(indexed: &[String], lang: Lang) -> Option<Choice> {
    let mut files: Vec<&String> = indexed.iter().filter(|rel| lang.owns(rel)).collect();
    files.sort();
    let chosen = files.iter().find(|rel| ignored_dir(rel).is_none())?;
    let first = files[0];
    Some(Choice {
        dir: chosen.rfind('/').map_or("", |i| &chosen[..i]).to_owned(),
        file: chosen.to_string(),
        skipped: (first != *chosen)
            .then(|| (first.clone(), ignored_dir(first).unwrap_or_default())),
    })
}

/// A name the harness asks for, with the file that defines it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub name: String,
    pub file: String,
}

/// Whether a poll's answers hold every new name and none of the removed ones.
pub fn satisfied(found: &BTreeSet<String>, present: &[Want], absent: &[Want]) -> bool {
    present.iter().all(|w| found.contains(&w.name))
        && !absent.iter().any(|w| found.contains(&w.name))
}

// ---- CodeGraph over MCP (newline-delimited JSON-RPC 2.0 on stdio, mcp/transport.js:85-191) ----

/// One JSON-RPC message as one line; a notification when `id` is `None`.
pub fn mcp_line(id: Option<u64>, method: &str, params: Value) -> String {
    let mut m = json!({"jsonrpc": "2.0", "method": method, "params": params});
    if let Some(id) = id {
        m["id"] = id.into();
    }
    // serde_json escapes newlines inside strings, so the message is one line
    format!("{m}\n")
}

/// initialize's parameters: no rootUri or workspaceFolders, which would override --path, and no roots capability,
/// which would make the server ask roots/list (static review, CodeGraph (a); mcp/session.js:205-214, 284-315).
pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": "2024-11-05",
        "capabilities": {},
        "clientInfo": {"name": "provemap-eval", "version": env!("CARGO_PKG_VERSION")},
    })
}

/// A `codegraph_search` call for one name (mcp/tools.js:1704-1728; `limit` is clamped to 1-100).
pub fn search_params(name: &str) -> Value {
    json!({"name": "codegraph_search", "arguments": {"query": name, "limit": 100}})
}

/// The text of a tools/call response (`result.content[].text`, mcp/tools.js:5273-5277), or the error.
pub fn response_text(response: &Value) -> std::result::Result<String, String> {
    if let Some(e) = response.get("error") {
        return Err(e.to_string());
    }
    let content = response
        .pointer("/result/content")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("no result content: {response}"))?;
    Ok(content
        .iter()
        .filter_map(|c| c.get("text")?.as_str())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The names of a search answer: its `**<name>** (<kind>)` lines (formatSearchResults, mcp/tools.js:5170-5182).
/// Banners and the `**Search Results (n found)**` heading are not results.
pub fn codegraph_names(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| {
            let (name, kind) = line.strip_prefix("**")?.split_once("** (")?;
            (!name.is_empty() && kind.ends_with(')')).then(|| name.to_owned())
        })
        .collect()
}

/// The (name, file) pairs of a search answer: each result's `**<name>** (<kind>)` line and the `<filePath>[:<line>]`
/// line after it (formatSearchResults, src/mcp/tools.ts:9482-9496 at v1.6.7), the file with "/" separators.
pub fn codegraph_hits(text: &str) -> BTreeSet<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut hits = BTreeSet::new();
    for (i, line) in lines.iter().enumerate() {
        let Some((name, kind)) = line.strip_prefix("**").and_then(|l| l.split_once("** (")) else {
            continue;
        };
        if name.is_empty() || !kind.ends_with(')') {
            continue;
        }
        let Some(next) = lines.get(i + 1) else {
            continue;
        };
        let file = match next.rsplit_once(':') {
            Some((f, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => f,
            _ => next,
        };
        hits.insert((name.to_owned(), file.replace('\\', "/")));
    }
    hits
}

/// Whether a reported file is the wanted root-relative file, without letter case: a relative path must equal it; an
/// absolute one must lie under `root` (the instance's tree) and equal it below the root.
pub fn same_file(found: &str, want: &str, root: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").to_ascii_lowercase();
    let (f, w, r) = (norm(found), norm(want), norm(root));
    let rel = match f.strip_prefix(&format!("{}/", r.trim_end_matches('/'))) {
        Some(rel) => rel.to_owned(),
        None if Path::new(found).is_absolute() || f.starts_with('/') => return false,
        None => f.trim_start_matches("./").to_owned(),
    };
    rel == w
}

/// Answers that say auto-sync stopped (mcp/tools.js:644, 1606).
const CODEGRAPH_STOPPED: &[&str] = &[
    "CodeGraph auto-sync is DISABLED",
    "CodeGraph cannot answer from this index",
];

// ---- graphify's graph.json ----

/// A node label as a name: a trailing "()" and a leading "." removed (extractors/engine.py:6133-6136,
/// extractors/rust.py:603-610).
pub fn graphify_label(label: &str) -> &str {
    let l = label.strip_suffix("()").unwrap_or(label);
    l.strip_prefix('.').unwrap_or(l)
}

/// A node's source_file as a root-relative path with "/": graph.json holds POSIX paths relative to the watched root
/// (watch.py:643-659); an absolute one under the root loses the root.
pub fn graphify_source(source_file: &str, root: &str) -> String {
    let s = source_file.replace('\\', "/");
    let mut r = root.replace('\\', "/");
    if !r.ends_with('/') {
        r.push('/');
    }
    let s = match s.get(..r.len()) {
        Some(head) if head.eq_ignore_ascii_case(&r) => s[r.len()..].to_owned(),
        _ => s,
    };
    s.strip_prefix("./").map(str::to_owned).unwrap_or(s)
}

/// Names (labels normalised) to the source files of their nodes.
pub fn graphify_nodes(text: &str, root: &str) -> Result<HashMap<String, Vec<String>>> {
    let v: Value = serde_json::from_str(text)?;
    let nodes = v
        .get("nodes")
        .and_then(Value::as_array)
        .context("graph.json has no nodes array")?;
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for n in nodes {
        let (Some(label), Some(file)) = (
            n.get("label").and_then(Value::as_str),
            n.get("source_file").and_then(Value::as_str),
        ) else {
            continue;
        };
        map.entry(graphify_label(label).to_owned())
            .or_default()
            .push(graphify_source(file, root));
    }
    Ok(map)
}

/// Whether a node named `w.name` comes from `w.file`. A source_file with a leading directory the root does not
/// explain (as a graph built from a parent directory has) still matches on its whole tail: the file names are fresh.
pub fn graphify_has(nodes: &HashMap<String, Vec<String>>, w: &Want) -> bool {
    let tail = format!("/{}", w.file);
    nodes
        .get(&w.name)
        .is_some_and(|files| files.iter().any(|f| *f == w.file || f.ends_with(&tail)))
}

// ---- statistics ----

pub fn median(values: &[f64]) -> Option<f64> {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

/// The ratio cell (plan: "Goal"): the faster competitor's median over provemap's. `competitors` holds the medians of
/// the compared tools (selected and not excluded for the language and kind), `None` for one with no ok change, which
/// leaves the corpus and kind without a verdict; so does a provemap without one.
pub fn verdict(provemap: Option<f64>, competitors: &[Option<f64>]) -> String {
    if competitors.is_empty() {
        return "no compared tool".into();
    }
    let medians: Option<Vec<f64>> = competitors.iter().copied().collect();
    match (provemap, medians) {
        (Some(p), Some(m)) => format!("{:.4}", m.into_iter().fold(f64::INFINITY, f64::min) / p),
        _ => "no verdict".into(),
    }
}

/// Whether `path` lies under `base`, comparing components without letter case (Windows names).
pub fn under(path: &Path, base: &Path) -> bool {
    let fold = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let (p, b) = (fold(path), fold(base));
    p.len() > b.len() && p[..b.len()] == b[..]
}

// ---- processes ----

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Every tool's PATH, as in the recorded speed sessions; the tools themselves are started by full path.
const TOOL_PATH: &str = r"C:\Windows\System32;C:\Windows;C:\Program Files\nodejs";

/// The cleared environment of D-028 condition 5: [`TOOL_PATH`], Windows' own variables, the home and temporary
/// directories at `home`, DO_NOT_TRACK=1, then the tool's own switches.
pub fn environment(home: &Path, own: &[(&str, String)]) -> Vec<(String, String)> {
    let mut env = vec![("PATH".to_owned(), TOOL_PATH.to_owned())];
    for k in [
        "SystemRoot",
        "windir",
        "ComSpec",
        "PATHEXT",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Ok(v) = std::env::var(k) {
            env.push((k.to_owned(), v));
        }
    }
    for k in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
    ] {
        env.push((k.to_owned(), home.display().to_string()));
    }
    env.push(("DO_NOT_TRACK".to_owned(), "1".to_owned()));
    env.extend(own.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    env
}

/// Appends a stream's lines to a log file; a line holding a stop mark is kept in `stopped`, and every line goes to
/// `lines` when given.
fn drain(
    stream: impl Read + Send + 'static,
    log: PathBuf,
    marks: &'static [&'static str],
    stopped: Arc<Mutex<Option<String>>>,
    lines: Option<Sender<String>>,
) {
    std::thread::spawn(move || {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .ok();
        let mut reader = BufReader::new(stream);
        let mut buf = vec![];
        while reader.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
            let line = String::from_utf8_lossy(&buf).trim_end().to_owned();
            buf.clear();
            if let Some(f) = file.as_mut() {
                let _ = writeln!(f, "{line}");
            }
            if marks.iter().any(|m| line.contains(m)) {
                stopped
                    .lock()
                    .expect("not poisoned")
                    .get_or_insert(line.clone());
            }
            if let Some(tx) = &lines {
                let _ = tx.send(line);
            }
        }
    });
}

/// The sampler, run by PowerShell 7: reads the root process id, then samples the root's tree every second until a line
/// "kill" or the end of stdin, then stops the tree and reports what still runs.
const SAMPLER: &str = r#"# provemap-eval freshness sampler (written by the harness; not a measured process).
# Reads a root process id from stdin, then once a second writes one JSON line: the root's process tree (children by
# parent id, a child created before its parent being an earlier holder of that id), the tree's working set, and the
# listening TCP and UDP endpoints its processes own. A line "kill" or the end of stdin stops the tree (taskkill /T,
# then every process the samples saw, matched by its creation time) and writes which of them still run.
$ErrorActionPreference = 'Stop'
$null = Get-CimInstance Win32_Process -Filter 'ProcessId = 4' -Property ProcessId
$null = Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue
$null = Get-NetUDPEndpoint -ErrorAction SilentlyContinue
[Console]::Out.WriteLine('{"ready":true}'); [Console]::Out.Flush()
# Console.In's ReadLineAsync blocks; a reader on the raw stream reads in the background
$in = [IO.StreamReader]::new([Console]::OpenStandardInput())
$Root = [int]$in.ReadLine()
if ($Root -le 0) { exit }
$r = Get-CimInstance Win32_Process -Filter "ProcessId = $Root" -Property ProcessId, CreationDate
$seen = @{}
if ($r) { $seen[$Root] = $r.CreationDate }
$sw = [Diagnostics.Stopwatch]::StartNew()
$cmd = $in.ReadLineAsync()
while ($true) {
  $begun = $sw.ElapsedMilliseconds
  try {
    $byParent = @{}
    foreach ($x in Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, WorkingSetSize, CreationDate) {
      if ([int]$x.ProcessId -eq $Root -and $r -and $x.CreationDate -eq $r.CreationDate) { $rootNow = $x }
      $pp = [int]$x.ParentProcessId
      if (-not $byParent.ContainsKey($pp)) { $byParent[$pp] = [Collections.Generic.List[object]]::new() }
      $byParent[$pp].Add($x)
    }
    $tree = [Collections.Generic.List[object]]::new()
    if ($rootNow) { $tree.Add($rootNow) }
    $stack = [Collections.Generic.Stack[object]]::new()
    if ($r) { $stack.Push(@($Root, $r.CreationDate)) }
    $visited = @{}
    while ($stack.Count -gt 0) {
      $node = $stack.Pop(); $id = [int]$node[0]
      if ($visited.ContainsKey($id)) { continue }
      $visited[$id] = $true
      if (-not $byParent.ContainsKey($id)) { continue }
      foreach ($c in $byParent[$id]) {
        $cid = [int]$c.ProcessId
        if ($cid -eq $id -or $c.CreationDate -lt $node[1].AddMilliseconds(-1)) { continue }
        $tree.Add($c); $seen[$cid] = $c.CreationDate; $stack.Push(@($cid, $c.CreationDate))
      }
    }
    $rootNow = $null
    $ids = @($tree | ForEach-Object { [int]$_.ProcessId })
    $ports = [Collections.Generic.List[object]]::new()
    foreach ($p in @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue)) {
      if ($ids -contains [int]$p.OwningProcess) { $ports.Add([pscustomobject]@{ proto = 'tcp'; address = [string]$p.LocalAddress; port = [int]$p.LocalPort; pid = [int]$p.OwningProcess }) }
    }
    foreach ($p in @(Get-NetUDPEndpoint -ErrorAction SilentlyContinue)) {
      if ($ids -contains [int]$p.OwningProcess) { $ports.Add([pscustomobject]@{ proto = 'udp'; address = [string]$p.LocalAddress; port = [int]$p.LocalPort; pid = [int]$p.OwningProcess }) }
    }
    $ws = [int64]0
    foreach ($p in $tree) { $ws += [int64]$p.WorkingSetSize }
    $procs = @($tree | ForEach-Object { [pscustomobject]@{ pid = [int]$_.ProcessId; ppid = [int]$_.ParentProcessId; name = [string]$_.Name } })
    $line = [pscustomobject]@{ ms = [int64]$sw.ElapsedMilliseconds; ws = $ws; processes = $procs; ports = @($ports) } | ConvertTo-Json -Compress -Depth 4
  } catch { $line = [pscustomobject]@{ error = $_.ToString() } | ConvertTo-Json -Compress }
  [Console]::Out.WriteLine($line); [Console]::Out.Flush()
  if ($cmd.Wait([Math]::Max(0, 1000 - ($sw.ElapsedMilliseconds - $begun)))) { break }
}
$alive = { @(Get-CimInstance Win32_Process -Property ProcessId, CreationDate | Where-Object { $seen.ContainsKey([int]$_.ProcessId) -and $seen[[int]$_.ProcessId] -eq $_.CreationDate }) }
if (@(& $alive | Where-Object { [int]$_.ProcessId -eq $Root }).Count -gt 0) { & taskkill.exe /T /F /PID $Root 2>&1 | Out-Null }
foreach ($x in & $alive) { Stop-Process -Id ([int]$x.ProcessId) -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 500
$left = @(& $alive | ForEach-Object { [int]$_.ProcessId })
[Console]::Out.WriteLine(([pscustomobject]@{ stopped = $true; remaining = $left } | ConvertTo-Json -Compress)); [Console]::Out.Flush()
"#;

/// What the sampler saw of one process tree.
#[derive(Default)]
struct Observation {
    samples: u64,
    peak: u64,
    processes: BTreeMap<u64, String>,
    ports: BTreeSet<(String, String, u64, u64)>,
    remaining: Option<Vec<u64>>,
    errors: Vec<String>,
}

impl Observation {
    fn take(&mut self, v: &Value) {
        if let Some(e) = v.get("error") {
            self.errors.push(e.to_string());
        } else if v.get("stopped").is_some() {
            self.remaining = Some(
                v["remaining"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_u64).collect())
                    .unwrap_or_default(),
            );
        } else {
            self.samples += 1;
            self.peak = self.peak.max(v["ws"].as_u64().unwrap_or(0));
            for p in items(&v["processes"]) {
                if let Some(pid) = p["pid"].as_u64() {
                    let name = p["name"].as_str().unwrap_or("").to_owned();
                    self.processes.insert(pid, name);
                }
            }
            for p in items(&v["ports"]) {
                self.ports.insert((
                    p["proto"].as_str().unwrap_or("").to_owned(),
                    p["address"].as_str().unwrap_or("").to_owned(),
                    p["port"].as_u64().unwrap_or(0),
                    p["pid"].as_u64().unwrap_or(0),
                ));
            }
        }
    }

    fn json(&self, root: u32) -> Value {
        let ports: Vec<String> = self
            .ports
            .iter()
            .map(|(proto, a, p, pid)| format!("{proto} {a}:{p} pid {pid}"))
            .collect();
        let outside: Vec<&String> = self
            .ports
            .iter()
            .zip(&ports)
            .filter(|((_, a, _, _), _)| !loopback(a))
            .map(|(_, s)| s)
            .collect();
        json!({
            "samples": self.samples,
            "peak_working_set_mib": self.peak as f64 / 1048576.0,
            "processes": self.processes.iter().map(|(pid, n)| format!("{n} {pid}")).collect::<Vec<_>>(),
            "children": self.processes.keys().filter(|p| **p != u64::from(root)).count(),
            "ports": ports,
            "ports_not_on_loopback": outside,
            "remaining_after_stop": self.remaining,
            "sampler_errors": self.errors,
        })
    }
}

/// A JSON array's items; PowerShell may write a one-item array as the item itself.
fn items(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![v],
        _ => vec![],
    }
}

/// Moves the retries counted since a tool's start began into its run record (added to any already there) and the
/// run's total, once: the counter is emptied.
pub fn account(retries: &mut u64, total: &mut u64, record: &mut serde_json::Map<String, Value>) {
    let before = record
        .get("fs_retries")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    record.insert("fs_retries".into(), json!(before + *retries));
    *total += *retries;
    *retries = 0;
}

/// Whether every process tree a run record observed is confirmed gone: each sampler that watched one reported after
/// stopping it that none of its processes remained.
pub fn tree_gone(record: &serde_json::Map<String, Value>) -> bool {
    [
        record.get("observed"),
        record.get("init").and_then(|i| i.get("observed")),
    ]
    .into_iter()
    .flatten()
    .filter(|o| !o.is_null())
    .all(|o| {
        o["remaining_after_stop"]
            .as_array()
            .is_some_and(Vec::is_empty)
    })
}

/// The `*.log` files under `dir`, with their paths relative to it.
fn log_files(dir: &Path, rel: &str, out: &mut Vec<(PathBuf, String)>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        match entry.file_type() {
            Ok(t) if t.is_dir() => log_files(&entry.path(), &rel, out),
            Ok(t)
                if t.is_file()
                    && Path::new(&rel)
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("log")) =>
            {
                out.push((entry.path(), rel));
            }
            _ => {}
        }
    }
}

/// The largest log file copied out of a tool's home.
const LOG_LIMIT: u64 = 16 << 20;

pub fn loopback(address: &str) -> bool {
    address == "::1" || address.starts_with("127.")
}

/// One sampler process, ready before the process it watches starts.
struct Sampler {
    child: Child,
    stdin: Option<ChildStdin>,
    obs: Arc<Mutex<Observation>>,
    reader: Option<JoinHandle<()>>,
    root: u32,
}

impl Sampler {
    fn new(script: &Path) -> Result<Sampler> {
        let mut child = Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("starting the pwsh sampler")?;
        let mut lines = BufReader::new(child.stdout.take().context("piped")?).lines();
        let ready = lines.next().transpose()?.unwrap_or_default();
        if !ready.contains("ready") {
            let _ = child.kill();
            bail!("the sampler did not start: {ready}");
        }
        let obs = Arc::new(Mutex::new(Observation::default()));
        let o = obs.clone();
        let reader = std::thread::spawn(move || {
            for line in lines.map_while(std::result::Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    o.lock().expect("not poisoned").take(&v);
                }
            }
        });
        Ok(Sampler {
            stdin: child.stdin.take(),
            child,
            obs,
            reader: Some(reader),
            root: 0,
        })
    }

    fn attach(&mut self, pid: u32) -> Result<()> {
        self.root = pid;
        let stdin = self.stdin.as_mut().context("sampler stdin")?;
        writeln!(stdin, "{pid}")?;
        Ok(stdin.flush()?)
    }

    /// Stops the tree and the sampler; what it saw.
    fn stop(mut self) -> Value {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, "kill");
        }
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
        let _ = self.child.wait();
        self.obs.lock().expect("not poisoned").json(self.root)
    }
}

/// The answer side of a running tool.
enum Answerer {
    Provemap(provemap_engine::store::Reader),
    Codegraph(Mcp),
    Graphify {
        path: PathBuf,
        root: String,
        cache: Option<(SystemTime, HashMap<String, Vec<String>>)>,
    },
}

/// One poll's result: when its last response arrived, the names it found (`None` for a retry), where the answer
/// came from, and a stop the answer reported.
struct Answer {
    at: Instant,
    found: Option<BTreeSet<String>>,
    source: String,
    stopped: Option<String>,
}

impl Answerer {
    /// With `files`, CodeGraph's results count only from the wanted file (the probe's initial check); graphify's
    /// always do, and provemap's are matched by name.
    fn ask(&mut self, wants: &[Want], deadline: Instant, files: Option<&str>) -> Answer {
        match self {
            Answerer::Provemap(reader) => {
                let read = reader.read(|conn| {
                    let mut completion = provemap_engine::store::completion(conn)?;
                    let queued = std::mem::take(&mut completion.queued);
                    completion.require_ready()?;
                    if !queued.is_empty() {
                        return Ok(None);
                    }
                    let mut stmt = conn.prepare("SELECT 1 FROM symbols WHERE name = ?1 LIMIT 1")?;
                    let mut found = BTreeSet::new();
                    for w in wants {
                        if stmt.exists([w.name.as_str()])? {
                            found.insert(w.name.clone());
                        }
                    }
                    Ok(Some(found))
                });
                let at = Instant::now();
                match read {
                    Ok(a) => Answer {
                        at,
                        found: a.value,
                        source: format!("store symbols.name, graph_version {}", a.graph_version),
                        stopped: None,
                    },
                    Err(e) => Answer {
                        at,
                        found: None,
                        source: format!("store read failed: {e}"),
                        stopped: Some(e.to_string()),
                    },
                }
            }
            Answerer::Codegraph(mcp) => mcp.search(wants, deadline, files),
            Answerer::Graphify { path, root, cache } => {
                let source = path
                    .file_name()
                    .map_or(String::new(), |n| n.to_string_lossy().into_owned());
                let retry = |why: String| Answer {
                    at: Instant::now(),
                    found: None,
                    source: format!("{source}: {why}"),
                    stopped: None,
                };
                let mtime = match fs::metadata(&*path).and_then(|m| m.modified()) {
                    Ok(t) => t,
                    Err(e) => return retry(e.to_string()),
                };
                if cache.as_ref().is_none_or(|(t, _)| *t != mtime) {
                    // std opens with read, write and delete sharing, so graphify's os.replace is never refused
                    let parsed = fs::read_to_string(&*path)
                        .map_err(anyhow::Error::from)
                        .and_then(|text| graphify_nodes(&text, root));
                    match parsed {
                        Ok(nodes) => *cache = Some((mtime, nodes)),
                        Err(e) => return retry(e.to_string()),
                    }
                }
                let (mtime, nodes) = cache.as_ref().expect("just set");
                let stamp = mtime
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                Answer {
                    at: Instant::now(),
                    found: Some(
                        wants
                            .iter()
                            .filter(|w| graphify_has(nodes, w))
                            .map(|w| w.name.clone())
                            .collect(),
                    ),
                    source: format!("{source} modified at unix ms {stamp}"),
                    stopped: None,
                }
            }
        }
    }
}

/// An MCP client on CodeGraph's stdio.
struct Mcp {
    stdin: ChildStdin,
    rx: Receiver<(Instant, Value)>,
    next: u64,
}

impl Mcp {
    fn send(&mut self, id: Option<u64>, method: &str, params: Value) -> std::io::Result<()> {
        self.stdin
            .write_all(mcp_line(id, method, params).as_bytes())?;
        self.stdin.flush()
    }

    /// Waits for the responses to `ids`, dropping others (late answers of an earlier poll).
    fn collect(
        &mut self,
        mut ids: BTreeSet<u64>,
        deadline: Instant,
    ) -> Option<(Instant, BTreeMap<u64, Value>)> {
        let mut got = BTreeMap::new();
        let mut last = Instant::now();
        while !ids.is_empty() {
            match self
                .rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok((at, v)) => {
                    if let Some(id) = v
                        .get("id")
                        .and_then(Value::as_u64)
                        .filter(|id| ids.remove(id))
                    {
                        last = at;
                        got.insert(id, v);
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
        Some((last, got))
    }

    fn initialize(&mut self, deadline: Instant) -> Result<()> {
        let id = self.next;
        self.next += 1;
        self.send(Some(id), "initialize", initialize_params())?;
        self.collect(BTreeSet::from([id]), deadline)
            .context("CodeGraph did not answer initialize")?;
        Ok(self.send(None, "notifications/initialized", json!({}))?)
    }

    /// One poll: every name's search sent together (several in flight), then every answer.
    fn search(&mut self, wants: &[Want], deadline: Instant, files: Option<&str>) -> Answer {
        let mut ids = BTreeMap::new();
        for w in wants {
            let id = self.next;
            self.next += 1;
            if let Err(e) = self.send(Some(id), "tools/call", search_params(&w.name)) {
                return Answer {
                    at: Instant::now(),
                    found: None,
                    source: format!("codegraph_search not sent: {e}"),
                    stopped: None,
                };
            }
            ids.insert(id, w);
        }
        let Some((at, got)) = self.collect(ids.keys().copied().collect(), deadline) else {
            return Answer {
                at: Instant::now(),
                found: None,
                source: "codegraph_search: no answer before the limit".into(),
                stopped: None,
            };
        };
        let (mut found, mut stopped, mut errors) = (BTreeSet::new(), None, vec![]);
        for (id, v) in &got {
            match response_text(v) {
                Ok(text) => {
                    if let Some(m) = CODEGRAPH_STOPPED.iter().find(|m| text.contains(*m)) {
                        stopped = Some((*m).to_owned());
                    }
                    let w = ids[id];
                    let hit = if let Some(root) = files {
                        codegraph_hits(&text)
                            .iter()
                            .any(|(n, f)| *n == w.name && same_file(f, &w.file, root))
                    } else {
                        codegraph_names(&text).contains(&w.name)
                    };
                    if hit {
                        found.insert(w.name.clone());
                    }
                }
                Err(e) => errors.push(e),
            }
        }
        Answer {
            at,
            found: errors.is_empty().then_some(found),
            source: if errors.is_empty() {
                "codegraph_search {query: <name>, limit: 100}".into()
            } else {
                format!("codegraph_search errors: {}", errors.join("; "))
            },
            stopped,
        }
    }
}

/// A tool running on its own copy.
struct Instance {
    tool: Tool,
    lang: Lang,
    corpus: String,
    attempt: usize,
    dir: PathBuf,
    tree: PathBuf,
    /// Where the changes go, relative to the tree.
    change_dir: String,
    child: Child,
    _stdin: Option<ChildStdin>,
    sampler: Option<Sampler>,
    answer: Answerer,
    stopped: Arc<Mutex<Option<String>>>,
    /// When the watcher started: t0 and t1 are offsets from it.
    started: Instant,
    excluded: BTreeSet<Kind>,
    record: serde_json::Map<String, Value>,
}

impl Instance {
    fn exited(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        }
    }

    fn rel(&self, file: &str) -> String {
        if self.change_dir.is_empty() {
            file.to_owned()
        } else {
            format!("{}/{file}", self.change_dir)
        }
    }
}

/// How a wait for a change ended.
#[derive(Default)]
struct Outcome {
    t1: Option<Instant>,
    polls: u64,
    retries: u64,
    source: String,
    reason: Option<String>,
}

/// Polls until the answers hold every name of `present` and none of `absent`, for at most [`LIMIT`] after `t0`.
fn wait(inst: &mut Instance, present: &[Want], absent: &[Want], t0: Instant) -> Outcome {
    wait_on(inst, present, absent, t0, false)
}

/// [`wait`], with `files` passed to [`Answerer::ask`].
fn wait_on(
    inst: &mut Instance,
    present: &[Want],
    absent: &[Want],
    t0: Instant,
    files: bool,
) -> Outcome {
    let wants: Vec<Want> = present.iter().chain(absent).cloned().collect();
    let deadline = t0 + LIMIT;
    let mut o = Outcome::default();
    loop {
        let begun = Instant::now();
        if begun >= deadline {
            o.reason = Some("not reflected within 60 s".into());
            return o;
        }
        if let Some(status) = inst.exited() {
            o.reason = Some(format!("the tool exited ({status})"));
            return o;
        }
        if let Some(line) = inst.stopped.lock().expect("not poisoned").clone() {
            o.reason = Some(format!("watching stopped: {line}"));
            return o;
        }
        let root = files.then(|| inst.tree.to_string_lossy().into_owned());
        let a = inst.answer.ask(&wants, deadline, root.as_deref());
        o.polls += 1;
        o.source = a.source;
        if let Some(s) = a.stopped {
            o.reason = Some(format!("watching stopped: {s}"));
            return o;
        }
        match a.found {
            None => o.retries += 1,
            Some(found) if satisfied(&found, present, absent) => {
                if a.at > deadline {
                    o.reason = Some("not reflected within 60 s".into());
                } else {
                    o.t1 = Some(a.at);
                }
                return o;
            }
            Some(_) => {}
        }
        std::thread::sleep(POLL_EVERY.saturating_sub(begun.elapsed()));
    }
}

/// How long the harness retries a file operation that another process's open handle refuses.
const SHARING_WAIT: Duration = Duration::from_secs(2);

/// A file operation of the harness, retried every 10 ms for up to [`SHARING_WAIT`] while it fails with a sharing or
/// lock violation (Windows errors 32 and 33: a tool has the file open without sharing it); `retries` counts the
/// retries. A failure names the operation and the path.
fn io<T>(
    retries: &mut u64,
    what: &str,
    path: &Path,
    mut op: impl FnMut() -> std::io::Result<T>,
) -> Result<T> {
    let deadline = Instant::now() + SHARING_WAIT;
    loop {
        match op() {
            Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline => {
                *retries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            r => return r.with_context(|| format!("harness: {what} {}", path.display())),
        }
    }
}

/// Copies a tree of regular files.
fn copy_tree(from: &Path, to: &Path, retries: &mut u64) -> Result<()> {
    io(retries, "create directory", to, || fs::create_dir_all(to))?;
    for entry in fs::read_dir(from).with_context(|| format!("harness: list {}", from.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let (src, dest) = (entry.path(), to.join(entry.file_name()));
        if kind.is_dir() {
            copy_tree(&src, &dest, retries)?;
        } else if kind.is_file() {
            io(retries, "copy to", &dest, || fs::copy(&src, &dest))?;
        }
    }
    Ok(())
}

/// The first file under `tree` whose bytes contain `needle`.
fn mention(tree: &Path, needle: &[u8]) -> Result<Option<PathBuf>> {
    for entry in fs::read_dir(tree)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if let Some(p) = mention(&entry.path(), needle)? {
                return Ok(Some(p));
            }
        } else if kind.is_file()
            && fs::read(entry.path())?
                .windows(needle.len())
                .any(|w| w == needle)
        {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

/// The run: its directory, names and records.
struct Run<'a> {
    args: &'a Args,
    out: PathBuf,
    id: String,
    n: u64,
    exclude: Vec<(Tool, Lang, Kind)>,
    probe: bool,
    script: PathBuf,
    changes: fs::File,
    runs: fs::File,
    /// (corpus, kind) -> tool -> t1 - t0 of ok changes, in ms
    oks: BTreeMap<(String, Kind), BTreeMap<Tool, Vec<f64>>>,
    /// (corpus, kind, tool) -> ok, failed, excluded, harness-failed
    tally: BTreeMap<(String, Kind, Tool), [usize; 4]>,
    /// Sharing-violation retries of the harness's file operations since the current change or start began.
    fs_retries: u64,
    total_fs_retries: u64,
    /// Every harness failure (a change or a tool start), which voids a session.
    harness_failures: Vec<String>,
    /// Every tool run that ended before its last cycle, with why.
    early: Vec<String>,
    /// Every tool home that could not be deleted, with why.
    homes_kept: Vec<String>,
    /// (corpus, tool) -> five-file removals not reflected within 60 s
    cleanups: BTreeMap<(String, Tool), usize>,
    /// Each input's change directory, as runs.jsonl records it.
    choices: BTreeMap<String, Value>,
    /// Set when a probe stops at its first harness failure: nothing further starts.
    halted: bool,
}

impl<'a> Run<'a> {
    fn new(args: &'a Args, exclude: Vec<(Tool, Lang, Kind)>, probe: bool) -> Result<Run<'a>> {
        for tool in &args.tools {
            let given = match tool {
                Tool::Provemap => args.provemap.is_some(),
                Tool::Codegraph => args.codegraph_pkg.is_some(),
                Tool::Graphify => args.graphify_venv.is_some(),
            };
            if !given {
                bail!("{} is selected but its location is not given", tool.name());
            }
        }
        let out = std::path::absolute(&args.out)?;
        // D-028 condition 6: outputs go under %LOCALAPPDATA%\provemap-eval\
        let base = std::path::absolute(
            Path::new(&std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?)
                .join("provemap-eval"),
        )?;
        if !under(&out, &base) {
            bail!("--out {} must lie under {}", out.display(), base.display());
        }
        if out.exists() && fs::read_dir(&out)?.next().is_some() {
            bail!("{} is not empty: give a new run directory", out.display());
        }
        fs::create_dir_all(&out)?;
        // the tools run git with the copies as working directory (static review, "Git and safety")
        let git = Command::new("git")
            .arg("-C")
            .arg(&out)
            .args(["rev-parse", "--show-toplevel"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("starting git to check that the run directory is outside any git work tree")?;
        if git.success() {
            bail!(
                "{} is inside a git work tree: choose a run directory outside the repository and any other",
                out.display()
            );
        }
        let script = out.join("sampler.ps1");
        fs::write(&script, SAMPLER)?;
        let id = format!("{:x}", unix_ms() / 1000);
        let open = |name: &str| {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(out.join(name))
        };
        Ok(Run {
            changes: open("changes.jsonl")?,
            runs: open("runs.jsonl")?,
            args,
            out,
            id,
            n: 0,
            exclude,
            probe,
            script,
            oks: BTreeMap::new(),
            tally: BTreeMap::new(),
            fs_retries: 0,
            total_fs_retries: 0,
            harness_failures: vec![],
            halted: false,
            early: vec![],
            homes_kept: vec![],
            cleanups: BTreeMap::new(),
            choices: BTreeMap::new(),
        })
    }

    fn all(&mut self, inputs: &[Input], cycles: usize) -> Result<()> {
        let needle = format!("pmfresh_{}", self.id);
        let mut dirs = vec![];
        for input in inputs {
            if let Some(p) = mention(&input.tree, needle.as_bytes())? {
                bail!("{} already mentions {needle}", p.display());
            }
            let root = provemap_engine::confine::Root::new(&input.tree)?;
            let indexed: Vec<String> = provemap_engine::discover::discover(&root)?
                .0
                .into_iter()
                .map(|e| e.rel)
                .collect();
            let choice = change_dir(&indexed, input.lang).with_context(|| {
                format!(
                    "{}: no {} file every tool indexes",
                    input.id,
                    input.lang.name()
                )
            })?;
            self.choices.insert(
                input.id.clone(),
                json!({
                    "dir": choice.dir,
                    "file": choice.file,
                    "rule": "the directory of the first file of the language in path order, among the files provemap indexes, whose directories every compared tool indexes",
                    "first_file_skipped": choice.skipped.as_ref().map(|(f, why)| json!({"file": f, "because": why})),
                }),
            );
            dirs.push(choice.dir);
        }
        println!(
            "run {} ({:?} settings{}), names pmfresh_{}_<n>: {}",
            self.id,
            self.args.setting,
            if self.probe { ", probe" } else { "" },
            self.id,
            self.out.display()
        );
        for (i, (input, dir)) in inputs.iter().zip(&dirs).enumerate() {
            let mut order = self.args.tools.clone();
            let k = i % order.len().max(1);
            order.rotate_left(k);
            for tool in order {
                // a probe starts nothing after a harness failure, whichever path recorded it
                if self.probe && !self.harness_failures.is_empty() {
                    self.halted = true;
                }
                if self.halted {
                    break;
                }
                if let Err(e) = self.tool_run(input, dir, tool, cycles) {
                    if self.probe {
                        self.halted = true;
                        let summary = self.summary(inputs);
                        if let Err(w) = fs::write(self.out.join("summary.txt"), &summary) {
                            eprintln!("could not write summary.txt: {w}");
                        }
                        println!("\n{summary}");
                        return Err(e.context("probe stopped at a harness error"));
                    }
                    return Err(e);
                }
            }
        }
        let summary = self.summary(inputs);
        println!("\n{summary}");
        fs::write(self.out.join("summary.txt"), summary)?;
        if self.probe && !self.harness_failures.is_empty() {
            bail!("probe incomplete: it stopped at its first harness failure (summary.txt)");
        }
        Ok(())
    }

    fn excluded(&self, tool: Tool, lang: Lang) -> BTreeSet<Kind> {
        self.exclude
            .iter()
            .filter(|(t, l, _)| *t == tool && *l == lang)
            .map(|(_, _, k)| *k)
            .collect()
    }

    fn fresh(&mut self, inst: &Instance) -> Want {
        self.n += 1;
        Want {
            name: format!("pmfresh_{}_{}", self.id, self.n),
            file: inst.rel(&format!(
                "pmfresh_{}_f{}.{}",
                self.id,
                self.n,
                inst.lang.ext()
            )),
        }
    }

    /// Adds a new file defining a fresh name; returns once the file is closed.
    fn add_file(&mut self, inst: &Instance) -> Result<Want> {
        let w = self.fresh(inst);
        let (path, text) = (inst.tree.join(&w.file), inst.lang.source(&w.name));
        io(&mut self.fs_retries, "write", &path, || {
            fs::write(&path, &text)
        })?;
        Ok(w)
    }

    fn tool_run(&mut self, input: &Input, dir: &str, tool: Tool, cycles: usize) -> Result<()> {
        let mut attempt = 1;
        let failures = self.harness_failures.len();
        // a probe stops at its first harness failure, keeping what it recorded (plan: S1 measurement plan)
        let halt = |run: &mut Self| {
            run.halted = run.probe && run.harness_failures.len() > failures;
            run.halted
        };
        let Some(mut inst) = self.start(input, dir, tool, attempt)? else {
            halt(self);
            return Ok(());
        };
        let (mut slot, mut synced) = (None, false);
        for cycle in 1..=cycles {
            for kind in KINDS {
                let restart = match self.change(&mut inst, &mut slot, &mut synced, cycle, kind) {
                    Ok(restart) => restart,
                    Err(e) if self.probe => {
                        self.halted = true;
                        self.stop(inst, "stopped: the probe ends at a harness error");
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                };
                if halt(self) {
                    self.stop(inst, "stopped: the probe ends at a harness failure");
                    return Ok(());
                }
                if restart {
                    self.stop(inst, "restarted after a failure");
                    if halt(self) {
                        return Ok(());
                    }
                    attempt += 1;
                    let Some(next) = self.start(input, dir, tool, attempt)? else {
                        halt(self);
                        return Ok(());
                    };
                    (inst, slot, synced) = (next, None, false);
                }
            }
        }
        self.stop(inst, "done");
        Ok(())
    }

    fn spawn(
        &self,
        exe: &Path,
        args: &[OsString],
        env: &[(String, String)],
        cwd: &Path,
        stdin: bool,
    ) -> Result<Child> {
        Command::new(exe)
            .args(args)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir(cwd)
            .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))
    }

    /// A process that ends by itself (CodeGraph's init, graphify's extract), timed from its start to its exit.
    fn run_to_end(
        &self,
        exe: &Path,
        args: &[OsString],
        env: &[(String, String)],
        cwd: &Path,
        log: &Path,
    ) -> Result<(bool, Value)> {
        let mut sampler = Sampler::new(&self.script)?;
        let started = Instant::now();
        let mut child = self.spawn(exe, args, env, cwd, false)?;
        sampler.attach(child.id())?;
        let none = Arc::new(Mutex::new(None));
        drain(
            child.stdout.take().context("piped")?,
            log.with_extension("stdout.txt"),
            &[],
            none.clone(),
            None,
        );
        drain(
            child.stderr.take().context("piped")?,
            log.with_extension("stderr.txt"),
            &[],
            none,
            None,
        );
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break Some(s);
            }
            if started.elapsed() > INIT_LIMIT {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let seconds = started.elapsed().as_secs_f64();
        let observed = sampler.stop();
        let _ = child.kill();
        let _ = child.wait();
        let ok = status.is_some_and(|s| s.success());
        Ok((
            ok,
            json!({
                "command": args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>(),
                "seconds": seconds,
                "exit": status.map_or("killed after 1,200 s".to_owned(), |s| s.to_string()),
                "observed": observed,
            }),
        ))
    }

    /// Starts a tool on a fresh copy: initial index, watcher, settle time, warm-up. `None` when that failed (recorded).
    fn start(
        &mut self,
        input: &Input,
        dir: &str,
        tool: Tool,
        attempt: usize,
    ) -> Result<Option<Instance>> {
        let base = self
            .out
            .join(&input.id)
            .join(tool.name())
            .join(format!("a{attempt}"));
        let (tree, home, gout, pm) = (
            base.join("tree"),
            base.join("home"),
            base.join("gout"),
            base.join("pm"),
        );
        let tree_arg = OsString::from(&tree);
        let mut record = serde_json::Map::new();
        for (k, v) in [
            ("corpus", json!(input.id)),
            ("language", json!(input.lang.name())),
            ("tool", json!(tool.name())),
            ("setting", json!(format!("{:?}", self.args.setting))),
            ("attempt", json!(attempt)),
            ("dir", json!(base.strip_prefix(&self.out).unwrap_or(&base))),
            (
                "change_dir",
                self.choices.get(&input.id).cloned().unwrap_or(Value::Null),
            ),
        ] {
            record.insert(k.into(), v);
        }
        self.fs_retries = 0;
        let copied = copy_tree(&input.tree, &tree, &mut self.fs_retries).and_then(|()| {
            io(&mut self.fs_retries, "create directory", &home, || {
                fs::create_dir_all(&home)
            })
        });
        if let Err(e) = copied {
            let end = format!("harness-failed: {e:#}");
            return self.end_early(input, tool, attempt, &base, record, &end, true);
        }
        let stopped = Arc::new(Mutex::new(None));
        let (child, stdin, answer, started, sampler) = match tool {
            Tool::Provemap => {
                let exe = self.args.provemap.clone().context("--provemap")?;
                let data = pm.join("data");
                fs::create_dir_all(&pm)
                    .with_context(|| format!("harness: create directory {}", pm.display()))?;
                let env = environment(&home, &[]);
                let args = [tree_arg, data.clone().into(), input.lang.name().into()];
                let mut sampler = Sampler::new(&self.script)?;
                let begun = Instant::now();
                let mut child = self.spawn(&exe, &args, &env, &home, true)?;
                sampler.attach(child.id())?;
                let (tx, rx) = channel();
                drain(
                    child.stdout.take().context("piped")?,
                    base.join("watch.stdout.txt"),
                    tool.stop_marks(),
                    stopped.clone(),
                    Some(tx),
                );
                drain(
                    child.stderr.take().context("piped")?,
                    base.join("watch.stderr.txt"),
                    tool.stop_marks(),
                    stopped.clone(),
                    None,
                );
                let line = |prefix: &str, limit: Duration| loop {
                    match rx.recv_timeout(limit.saturating_sub(begun.elapsed())) {
                        Ok(l) if l.starts_with(prefix) => return Some(Instant::now()),
                        Ok(_) => {}
                        Err(_) => return None,
                    }
                };
                let indexed = line("indexed", INIT_LIMIT);
                record.insert("init".into(), json!({
                    "seconds": indexed.map(|t| (t - begun).as_secs_f64()),
                    "note": "the same process as the watcher: time from its start to its \"indexed\" line",
                }));
                let watching = indexed.and_then(|_| line("watching", INIT_LIMIT));
                let (Some(watching), Ok(reader)) =
                    (watching, provemap_engine::store::Reader::open(&data))
                else {
                    record.insert("observed".into(), sampler.stop());
                    let _ = child.kill();
                    let _ = child.wait();
                    return self.end_early(
                        input,
                        tool,
                        attempt,
                        &base,
                        record,
                        "failed to start: no index or no watcher",
                        false,
                    );
                };
                let stdin = child.stdin.take();
                (child, stdin, Answerer::Provemap(reader), watching, sampler)
            }
            Tool::Codegraph => {
                let pkg = self.args.codegraph_pkg.clone().context("--codegraph-pkg")?;
                let node = pkg.join("node.exe");
                // the command line of the package's bin/codegraph.cmd, without its cmd.exe parent
                let cli = |rest: &[OsString]| -> Vec<OsString> {
                    let mut a: Vec<OsString> = [
                        "--liftoff-only",
                        "--disable-warning=ExperimentalWarning",
                        "--max-semi-space-size=16",
                    ]
                    .map(OsString::from)
                    .into();
                    a.push(
                        pkg.join("lib")
                            .join("dist")
                            .join("bin")
                            .join("codegraph.js")
                            .into(),
                    );
                    a.extend_from_slice(rest);
                    a
                };
                let mut own = vec![
                    ("CODEGRAPH_TELEMETRY", "0".to_owned()),
                    ("CODEGRAPH_NO_UPDATE_CHECK", "1".to_owned()),
                    ("CODEGRAPH_NO_DAEMON", "1".to_owned()),
                    ("CODEGRAPH_NO_DOWNLOAD", "1".to_owned()),
                ];
                let env = environment(&home, &own);
                let (ok, init) = self.run_to_end(
                    &node,
                    &cli(&["init".into(), "-y".into(), tree_arg.clone()]),
                    &env,
                    &home,
                    &base.join("init"),
                )?;
                record.insert("init".into(), init);
                if !ok {
                    return self.end_early(
                        input,
                        tool,
                        attempt,
                        &base,
                        record,
                        "failed to start: init -y failed",
                        false,
                    );
                }
                if self.args.setting == Setting::MinWait {
                    own.push(("CODEGRAPH_WATCH_DEBOUNCE_MS", "100".to_owned()));
                }
                let env = environment(&home, &own);
                let args = cli(&[
                    "serve".into(),
                    "--mcp".into(),
                    "--path".into(),
                    tree_arg,
                    "--no-telemetry".into(),
                ]);
                let mut sampler = Sampler::new(&self.script)?;
                let mut child = self.spawn(&node, &args, &env, &home, true)?;
                let started = Instant::now();
                sampler.attach(child.id())?;
                drain(
                    child.stderr.take().context("piped")?,
                    base.join("watch.stderr.txt"),
                    tool.stop_marks(),
                    stopped.clone(),
                    None,
                );
                let (tx, rx) = channel();
                let stdout = child.stdout.take().context("piped")?;
                let log = base.join("watch.stdout.txt");
                std::thread::spawn(move || {
                    let mut file = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(log)
                        .ok();
                    for line in BufReader::new(stdout)
                        .lines()
                        .map_while(std::result::Result::ok)
                    {
                        match serde_json::from_str::<Value>(&line) {
                            Ok(v) if v.get("id").is_some() => {
                                let _ = tx.send((Instant::now(), v));
                            }
                            _ => {
                                if let Some(f) = file.as_mut() {
                                    let _ = writeln!(f, "{line}");
                                }
                            }
                        }
                    }
                });
                let mut mcp = Mcp {
                    stdin: child.stdin.take().context("piped")?,
                    rx,
                    next: 0,
                };
                if let Err(e) = mcp.initialize(Instant::now() + LIMIT) {
                    record.insert("observed".into(), sampler.stop());
                    let _ = child.kill();
                    let _ = child.wait();
                    return self.end_early(
                        input,
                        tool,
                        attempt,
                        &base,
                        record,
                        &format!("failed to start: {e}"),
                        false,
                    );
                }
                (child, None, Answerer::Codegraph(mcp), started, sampler)
            }
            Tool::Graphify => {
                let venv = self.args.graphify_venv.clone().context("--graphify-venv")?;
                let scripts = venv.join("Scripts");
                fs::create_dir_all(&gout)
                    .with_context(|| format!("harness: create directory {}", gout.display()))?;
                // absolute, so graphify writes outside the copy (static review, graphify (b))
                let own = [
                    ("GRAPHIFY_OUT", gout.display().to_string()),
                    ("GRAPHIFY_NO_AUTO_REFRESH", "1".to_owned()),
                ];
                let env = environment(&home, &own);
                let graphify = scripts.join("graphify.exe");
                let (ok, init) = self.run_to_end(
                    &graphify,
                    &["extract".into(), tree_arg.clone(), "--code-only".into()],
                    &env,
                    &home,
                    &base.join("init"),
                )?;
                record.insert("init".into(), init);
                if !ok {
                    return self.end_early(
                        input,
                        tool,
                        attempt,
                        &base,
                        record,
                        "failed to start: extract --code-only failed",
                        false,
                    );
                }
                let (exe, args): (PathBuf, Vec<OsString>) = match self.args.setting {
                    Setting::Default => (graphify, vec!["watch".into(), tree_arg]),
                    // -I keeps the working directory off the module path; graphify.watch's own __main__ takes --debounce
                    Setting::MinWait => (
                        scripts.join("python.exe"),
                        vec![
                            "-I".into(),
                            "-m".into(),
                            "graphify.watch".into(),
                            tree_arg,
                            "--debounce".into(),
                            "0".into(),
                        ],
                    ),
                };
                let mut sampler = Sampler::new(&self.script)?;
                let mut child = self.spawn(&exe, &args, &env, &home, false)?;
                let started = Instant::now();
                sampler.attach(child.id())?;
                drain(
                    child.stdout.take().context("piped")?,
                    base.join("watch.stdout.txt"),
                    tool.stop_marks(),
                    stopped.clone(),
                    None,
                );
                drain(
                    child.stderr.take().context("piped")?,
                    base.join("watch.stderr.txt"),
                    tool.stop_marks(),
                    stopped.clone(),
                    None,
                );
                let answer = Answerer::Graphify {
                    path: gout.join("graph.json"),
                    root: tree.display().to_string(),
                    cache: None,
                };
                (child, None, answer, started, sampler)
            }
        };
        let mut inst = Instance {
            tool,
            lang: input.lang,
            corpus: input.id.clone(),
            attempt,
            dir: base,
            tree,
            change_dir: dir.to_owned(),
            child,
            _stdin: stdin,
            sampler: Some(sampler),
            answer,
            stopped,
            started,
            excluded: self.excluded(tool, input.lang),
            record,
        };
        std::thread::sleep(Duration::from_secs(self.args.settle));
        if self.probe {
            // the initial full index must hold the tree's definitions; a miss is evidence, not a harness failure
            let wants = initial_wants(input.lang);
            let o = wait_on(&mut inst, &wants, &[], Instant::now(), true);
            let seen = o
                .reason
                .map_or_else(|| "found".to_owned(), |r| format!("missing: {r}"));
            println!(
                "  {} on {}: initial definitions {seen}",
                tool.name(),
                input.id
            );
            inst.record
                .insert("initial_definitions".into(), json!(seen));
        }
        // the warm-up: a file added, then deleted, each reflected (only kinds the tool reflects are waited for)
        if inst.excluded.contains(&Kind::Add) {
            let end = "failed to start: the warm-up needs an add, which this tool does not reflect";
            let (base, record) = self.halt(inst);
            return self.end_early(input, tool, attempt, &base, record, end, false);
        }
        let mut why;
        // set when a file operation of the harness failed, as opposed to the tool not reflecting the warm-up
        let mut harness = false;
        match self.add_file(&inst) {
            Err(e) => (why, harness) = (Some(format!("{e:#}")), true),
            Ok(w) => {
                let o = wait(&mut inst, std::slice::from_ref(&w), &[], Instant::now());
                why = o.reason.map(|r| format!("warm-up add: {r}"));
                if why.is_none() {
                    let path = inst.tree.join(&w.file);
                    if let Err(e) = io(&mut self.fs_retries, "delete", &path, || {
                        fs::remove_file(&path)
                    }) {
                        (why, harness) = (Some(format!("{e:#}")), true);
                    } else if !inst.excluded.contains(&Kind::Delete) {
                        why = wait(&mut inst, &[], std::slice::from_ref(&w), Instant::now())
                            .reason
                            .map(|r| format!("warm-up delete: {r}"));
                    }
                }
            }
        }
        if let Some(why) = why {
            let end = if harness {
                format!("harness-failed: {why}")
            } else {
                format!("failed to start: {why}")
            };
            let (base, record) = self.halt(inst);
            return self.end_early(input, tool, attempt, &base, record, &end, harness);
        }
        account(
            &mut self.fs_retries,
            &mut self.total_fs_retries,
            &mut inst.record,
        );
        println!(
            "  {} on {} (attempt {attempt}): ready",
            tool.name(),
            input.id
        );
        Ok(Some(inst))
    }

    /// Ends a tool's start before its first change: the one place that records an early end, with the start's
    /// retries, and (through [`Self::finish`]) deletes the home.
    #[allow(clippy::too_many_arguments, reason = "the parts of one record")]
    fn end_early(
        &mut self,
        input: &Input,
        tool: Tool,
        attempt: usize,
        base: &Path,
        mut record: serde_json::Map<String, Value>,
        end: &str,
        harness: bool,
    ) -> Result<Option<Instance>> {
        account(
            &mut self.fs_retries,
            &mut self.total_fs_retries,
            &mut record,
        );
        let line = format!("{} {} attempt {attempt}: {end}", input.id, tool.name());
        println!("  {line}");
        if harness {
            self.harness_failures.push(line.clone());
        }
        self.early.push(line);
        self.finish(base, record, end);
        Ok(None)
    }

    fn write_run(&mut self, v: &Value) -> Result<()> {
        writeln!(self.runs, "{v}")?;
        Ok(())
    }

    /// Stops a tool's tree; its attempt directory and run record, with what was observed and how it exited.
    fn halt(&mut self, mut inst: Instance) -> (PathBuf, serde_json::Map<String, Value>) {
        let exit = inst.exited();
        let observed = inst.sampler.take().map(Sampler::stop);
        let _ = inst.child.kill();
        let _ = inst.child.wait();
        inst.record
            .insert("observed".into(), observed.unwrap_or(Value::Null));
        inst.record.insert(
            "exit".into(),
            json!(exit.unwrap_or_else(|| "running until stopped by the harness".into())),
        );
        (inst.dir, inst.record)
    }

    /// Stops a tool's tree, deletes its home and records its run.
    fn stop(&mut self, inst: Instance, end: &str) {
        let (base, record) = self.halt(inst);
        self.finish(&base, record, end);
    }

    /// Deletes the attempt's home once its process trees are confirmed gone, after copying its log files out (D-028
    /// conditions 6 and 7), and writes the run record.
    fn finish(&mut self, base: &Path, mut record: serde_json::Map<String, Value>, end: &str) {
        let home = base.join("home");
        if home.exists() {
            let mut retries = 0;
            let (mut copied, mut not_copied) = (vec![], vec![]);
            let mut logs = vec![];
            log_files(&home, "", &mut logs);
            for (path, rel) in logs {
                let size = fs::metadata(&path).map_or(0, |m| m.len());
                let dest = base.join("home-logs").join(&rel);
                let result = if size > LOG_LIMIT {
                    Err(anyhow::anyhow!(
                        "{size} bytes, over the limit of {LOG_LIMIT}"
                    ))
                } else {
                    dest.parent()
                        .map_or(Ok(()), |d| {
                            io(&mut retries, "create directory", d, || {
                                fs::create_dir_all(d)
                            })
                        })
                        .and_then(|()| {
                            io(&mut retries, "copy to", &dest, || fs::copy(&path, &dest))
                        })
                        .map(|_| ())
                };
                match result {
                    Ok(()) => copied.push(json!(rel)),
                    Err(e) => not_copied.push(json!({"file": rel, "why": format!("{e:#}")})),
                }
            }
            let deleted = if !tree_gone(&record) {
                Err("not deleted: a process of the tool may still run".to_owned())
            } else {
                io(&mut retries, "delete the home", &home, || {
                    fs::remove_dir_all(&home)
                })
                .map_err(|e| format!("{e:#}"))
            };
            if let Err(why) = &deleted {
                let line = format!(
                    "{}: {why}",
                    base.strip_prefix(&self.out).unwrap_or(base).display()
                );
                if self.probe {
                    self.harness_failures
                        .push(format!("cleanup not confirmed: {line}"));
                }
                self.homes_kept.push(line);
            }
            self.total_fs_retries += retries;
            record.insert(
                "home".into(),
                json!({
                    "logs_copied_to_home-logs": copied,
                    "logs_not_copied": not_copied,
                    "deleted": deleted.err().map_or(json!(true), |why| json!(why)),
                    "fs_retries": retries,
                }),
            );
        }
        record.insert("end".into(), json!(end));
        if let Err(e) = self.write_run(&Value::Object(record)) {
            eprintln!("could not record a run: {e}");
            if self.probe {
                self.harness_failures
                    .push(format!("run record not written: {e}"));
            }
        }
    }

    /// One change of a cycle, with its untimed set-up, recorded; true when the tool must be restarted. A harness file
    /// operation that fails after its retries is recorded as a harness failure of the change (it voids a session), and
    /// the tool is restarted as after a failed change.
    fn change(
        &mut self,
        inst: &mut Instance,
        slot: &mut Option<Want>,
        synced: &mut bool,
        cycle: usize,
        kind: Kind,
    ) -> Result<bool> {
        let begin_unix = unix_ms();
        self.fs_retries = 0;
        let mut rec = json!({
            "corpus": inst.corpus, "language": inst.lang.name(), "tool": inst.tool.name(),
            "setting": format!("{:?}", self.args.setting), "attempt": inst.attempt, "cycle": cycle, "kind": kind.name(),
        });
        let restart = match self.change_body(inst, slot, synced, kind, &mut rec) {
            Ok(restart) => restart,
            Err(e) => {
                rec["status"] = json!("harness-failed");
                rec["reason"] = json!(format!("{e:#}"));
                true
            }
        };
        rec["fs_retries"] = json!(self.fs_retries);
        self.record(inst, rec, kind, begin_unix)?;
        Ok(restart)
    }

    fn change_body(
        &mut self,
        inst: &mut Instance,
        slot: &mut Option<Want>,
        synced: &mut bool,
        kind: Kind,
        rec: &mut Value,
    ) -> Result<bool> {
        let excluded_kinds = inst.excluded.clone();
        let reflects = |k: Kind| !excluded_kinds.contains(&k);
        let mut excluded = !reflects(kind);
        let mut five = vec![];
        let mut setup = None;
        let needs_add = "its starting state needs an add, which this tool does not reflect";
        // the starting state, untimed and reflected, using only kinds the tool reflects
        match kind {
            Kind::Modify | Kind::RenameSave | Kind::Delete
                if slot.is_none() || (!excluded && !*synced) =>
            {
                if !excluded && !reflects(Kind::Add) {
                    excluded = true;
                    rec["note"] = json!(needs_add);
                }
                *synced = false;
                let w = self.add_file(inst)?;
                if !excluded {
                    let o = wait(inst, std::slice::from_ref(&w), &[], Instant::now());
                    setup = o.reason.map(|r| format!("set-up add: {r}"));
                    *synced = setup.is_none();
                }
                *slot = Some(w);
            }
            Kind::FiveFile => {
                if !excluded && !reflects(Kind::Add) {
                    excluded = true;
                    rec["note"] = json!(needs_add);
                }
                for _ in 0..FIVE {
                    five.push(self.add_file(inst)?);
                }
                if !excluded {
                    setup = wait(inst, &five, &[], Instant::now())
                        .reason
                        .map(|r| format!("set-up add: {r}"));
                }
            }
            _ => {}
        }
        if let Some(why) = setup {
            rec["status"] = json!("failed");
            rec["reason"] = json!(why);
            for w in &five {
                let _ = fs::remove_file(inst.tree.join(&w.file));
            }
            return Ok(true);
        }
        std::thread::sleep(GAP);
        let tree = inst.tree.clone();
        // t0 is taken when the last operation finally succeeds, after any sharing-violation retries
        let (present, absent, t0) = match kind {
            Kind::Add => {
                let w = self.add_file(inst)?;
                let t0 = Instant::now();
                *slot = Some(w.clone());
                (vec![w], vec![], t0)
            }
            Kind::Modify | Kind::RenameSave => {
                let old = slot.clone().context("a file to change")?;
                self.n += 1;
                let new = Want {
                    name: format!("pmfresh_{}_{}", self.id, self.n),
                    file: old.file.clone(),
                };
                let (text, path) = (inst.lang.source(&new.name), tree.join(&new.file));
                // the file now holds the new name whatever follows, so a restart starts from a fresh copy
                *slot = Some(new.clone());
                if kind == Kind::Modify {
                    io(&mut self.fs_retries, "write", &path, || {
                        fs::write(&path, &text)
                    })?;
                } else {
                    let tmp = tree.join(format!("{}.pmtmp", new.file));
                    io(&mut self.fs_retries, "write", &tmp, || {
                        fs::write(&tmp, &text)
                    })?;
                    io(&mut self.fs_retries, "rename over", &path, || {
                        fs::rename(&tmp, &path)
                    })?;
                }
                (vec![new], vec![old], Instant::now())
            }
            Kind::Delete => {
                let old = slot.take().context("a file to delete")?;
                let path = tree.join(&old.file);
                io(&mut self.fs_retries, "delete", &path, || {
                    fs::remove_file(&path)
                })?;
                (vec![], vec![old], Instant::now())
            }
            Kind::FiveFile => {
                let mut new = vec![];
                for w in &five {
                    self.n += 1;
                    new.push(Want {
                        name: format!("pmfresh_{}_{}", self.id, self.n),
                        file: w.file.clone(),
                    });
                }
                for w in &new {
                    let (path, text) = (tree.join(&w.file), inst.lang.source(&w.name));
                    io(&mut self.fs_retries, "write", &path, || {
                        fs::write(&path, &text)
                    })?;
                }
                (new, five.clone(), Instant::now())
            }
        };
        rec["present"] = json!(present.iter().map(|w| &w.name).collect::<Vec<_>>());
        rec["absent"] = json!(absent.iter().map(|w| &w.name).collect::<Vec<_>>());
        rec["files"] = json!(
            present
                .iter()
                .chain(&absent)
                .map(|w| &w.file)
                .collect::<BTreeSet<_>>()
        );
        rec["t0_ms"] = json!(ms(t0 - inst.started));
        rec["t0_unix_ms"] = json!(unix_ms());
        let mut restart = false;
        if excluded {
            rec["status"] = json!("excluded");
            if kind != Kind::FiveFile {
                *synced = false;
            }
        } else {
            let o = wait(inst, &present, &absent, t0);
            rec["polls"] = json!(o.polls);
            rec["retries"] = json!(o.retries);
            rec["source"] = json!(o.source);
            match o.t1 {
                Some(t1) => {
                    rec["status"] = json!("ok");
                    rec["t1_ms"] = json!(ms(t1 - inst.started));
                    rec["ms"] = json!(ms(t1 - t0));
                    if kind != Kind::FiveFile {
                        *synced = true;
                    }
                }
                None => {
                    rec["status"] = json!("failed");
                    rec["reason"] = json!(o.reason);
                    restart = true;
                }
            }
        }
        if kind == Kind::FiveFile {
            for w in &present {
                let path = tree.join(&w.file);
                io(&mut self.fs_retries, "delete", &path, || {
                    fs::remove_file(&path)
                })?;
            }
            if !restart
                && !excluded
                && reflects(Kind::Delete)
                && let Some(r) = wait(inst, &[], &present, Instant::now()).reason
            {
                rec["cleanup"] = json!(format!("removal of the five files: {r}"));
                restart = true;
            }
        }
        Ok(restart)
    }

    /// Writes a change record (provemap's with the raw OS events of its window) and counts it.
    fn record(
        &mut self,
        inst: &Instance,
        mut rec: Value,
        kind: Kind,
        begin_unix: u64,
    ) -> Result<()> {
        if inst.tool == Tool::Provemap {
            let end = unix_ms();
            let events: Vec<Value> = fs::read_to_string(inst.dir.join("pm").join("events.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|e| {
                    e["unix_ms"]
                        .as_u64()
                        .is_some_and(|t| (begin_unix..=end).contains(&t))
                })
                .collect();
            rec["events"] = json!(events);
        }
        let status = rec["status"].as_str().unwrap_or("").to_owned();
        let i = match status.as_str() {
            "ok" => 0,
            "failed" => 1,
            "excluded" => 2,
            _ => 3,
        };
        let fs_retries = rec["fs_retries"].as_u64().unwrap_or(0);
        self.total_fs_retries += fs_retries;
        let at = format!(
            "{} {} attempt {} cycle {} {}",
            inst.corpus,
            inst.tool.name(),
            inst.attempt,
            rec["cycle"],
            kind.name()
        );
        if status == "harness-failed" {
            self.harness_failures
                .push(format!("{at}: {}", rec["reason"].as_str().unwrap_or("")));
        }
        if rec.get("cleanup").is_some() {
            *self
                .cleanups
                .entry((inst.corpus.clone(), inst.tool))
                .or_default() += 1;
        }
        self.tally
            .entry((inst.corpus.clone(), kind, inst.tool))
            .or_default()[i] += 1;
        if let Some(v) = rec["ms"].as_f64().filter(|_| status == "ok") {
            self.oks
                .entry((inst.corpus.clone(), kind))
                .or_default()
                .entry(inst.tool)
                .or_default()
                .push(v);
        }
        println!(
            "  {} {} cycle {} {}: {status}{}{}{}",
            inst.corpus,
            inst.tool.name(),
            rec["cycle"],
            kind.name(),
            rec["ms"]
                .as_f64()
                .map_or(String::new(), |v| format!(" {v:.1} ms")),
            if fs_retries > 0 {
                format!(" ({fs_retries} sharing-violation retries)")
            } else {
                String::new()
            },
            rec["reason"]
                .as_str()
                .map_or(String::new(), |r| format!(": {r}"))
        );
        writeln!(self.changes, "{rec}")?;
        Ok(())
    }

    /// Medians of ok changes per corpus and kind, in ms, and the faster competitor's over provemap's (report only).
    fn summary(&self, inputs: &[Input]) -> String {
        let tools = [Tool::Provemap, Tool::Codegraph, Tool::Graphify];
        let mut s = format!(
            "freshness run {} ({:?} settings{}): median t1 - t0 in ms over ok changes (ok/failed/excluded/harness-failed); ratio = the faster compared competitor's median / provemap's (report only; no verdict when a compared tool has no ok change); {} sharing-violation retries of the harness's file operations (changes in changes.jsonl, tool starts in runs.jsonl)\n\n| Corpus | Kind | provemap | CodeGraph | graphify | Ratio |\n|---|---|---|---|---|---|\n",
            self.id,
            self.args.setting,
            if self.probe { ", probe" } else { "" },
            self.total_fs_retries,
        );
        for input in inputs {
            for kind in KINDS {
                let key = (input.id.clone(), kind);
                let med = |t: Tool| {
                    median(
                        self.oks
                            .get(&key)
                            .and_then(|m| m.get(&t))
                            .map_or(&[][..], Vec::as_slice),
                    )
                };
                let cell = |t: Tool| {
                    let [ok, failed, excluded, harness] = self
                        .tally
                        .get(&(input.id.clone(), kind, t))
                        .copied()
                        .unwrap_or_default();
                    if ok + failed + excluded + harness == 0 {
                        return "-".to_owned();
                    }
                    let m = med(t).map_or("-".to_owned(), |m| format!("{m:.1}"));
                    format!("{m} ({ok}/{failed}/{excluded}/{harness})")
                };
                // a selected competitor not excluded here has no ok change: no verdict
                let competitors: Vec<Option<f64>> = [Tool::Codegraph, Tool::Graphify]
                    .into_iter()
                    .filter(|t| {
                        self.args.tools.contains(t)
                            && !self.excluded(*t, input.lang).contains(&kind)
                    })
                    .map(med)
                    .collect();
                let r = if self.args.tools.contains(&Tool::Provemap) {
                    verdict(med(Tool::Provemap), &competitors)
                } else {
                    "-".to_owned()
                };
                s += &format!(
                    "| {} | {} | {} | {} | {} | {} |\n",
                    input.id,
                    kind.name(),
                    cell(tools[0]),
                    cell(tools[1]),
                    cell(tools[2]),
                    r
                );
            }
        }
        if !self.harness_failures.is_empty() {
            s += &format!(
                "\nVOID: harness failure ({}): a failure caused by the harness voids a session\n",
                self.harness_failures.len()
            );
            for f in &self.harness_failures {
                s += &format!("- {f}\n");
            }
        }
        s += &format!(
            "\nRuns that ended before their last cycle: {}\n",
            self.early.len()
        );
        for e in &self.early {
            s += &format!("- {e}\n");
        }
        s += &format!("\nTool homes not deleted: {}\n", self.homes_kept.len());
        for h in &self.homes_kept {
            s += &format!("- {h}\n");
        }
        s += "\nFive-file removals not reflected within 60 s (each followed by a restart):";
        if self.cleanups.is_empty() {
            s += " none\n";
        } else {
            s += "\n";
            for ((corpus, tool), n) in &self.cleanups {
                s += &format!("- {corpus} {}: {n}\n", tool.name());
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codegraph_hits_pair_names_with_their_files() {
        let text = "**Search Results (2 found)**\n\n**helper** (function)\nsrc\\other.ts:3\n`helper(): number`\n\n**add** (function)\nsrc/lib/math.ts:1\n";
        let hits = codegraph_hits(text);
        assert!(hits.contains(&("helper".into(), "src/other.ts".into())));
        assert!(hits.contains(&("add".into(), "src/lib/math.ts".into())));
        // the right name at the wrong file is no initial definition
        let root = "C:/x/probe";
        assert!(
            !hits
                .iter()
                .any(|(n, f)| n == "helper" && same_file(f, "src/util.ts", root))
        );
        assert!(
            hits.iter()
                .any(|(n, f)| n == "add" && same_file(f, "src/lib/math.ts", root))
        );
        assert!(same_file(
            "C:\\x\\probe\\SRC\\lib\\math.ts",
            "src/lib/math.ts",
            root
        ));
        assert!(same_file("./src/util.ts", "src/util.ts", root));
        // another prefix or another root is another file
        assert!(!same_file("other/src/util.ts", "src/util.ts", root));
        assert!(!same_file("C:/y/probe/src/util.ts", "src/util.ts", root));
        assert!(!same_file("src/lib/xmath.ts", "math.ts", root));
    }

    #[test]
    fn initial_wants_name_definitions_of_the_probe_trees() {
        for lang in [Lang::TypeScript, Lang::Rust] {
            let tree = synthetic(lang);
            for w in initial_wants(lang) {
                let text = tree
                    .iter()
                    .find(|(rel, _)| *rel == w.file)
                    .map(|(_, text)| *text)
                    .unwrap_or_else(|| panic!("{} is not a probe file", w.file));
                let def = match lang {
                    Lang::TypeScript => format!("function {}(", w.name),
                    Lang::Rust => format!("fn {}(", w.name),
                };
                assert!(text.contains(&def), "{} does not define {}", w.file, w.name);
            }
        }
    }

    #[test]
    fn mcp_messages_are_single_lines() {
        let line = mcp_line(Some(7), "tools/call", search_params("pmfresh_a_1"));
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["jsonrpc"], "2.0");
        assert_eq!(v["id"], 7);
        assert_eq!(v["method"], "tools/call");
        assert_eq!(v["params"]["name"], "codegraph_search");
        assert_eq!(
            v["params"]["arguments"],
            json!({"query": "pmfresh_a_1", "limit": 100})
        );
        let note: Value =
            serde_json::from_str(&mcp_line(None, "notifications/initialized", json!({}))).unwrap();
        assert!(note.get("id").is_none());
        assert_eq!(
            mcp_line(Some(1), "x", json!({"q": "a\nb"}))
                .matches('\n')
                .count(),
            1
        );
    }

    #[test]
    fn initialize_names_no_root() {
        let p = initialize_params();
        for key in ["rootUri", "rootPath", "workspaceFolders"] {
            assert!(p.get(key).is_none(), "{key}");
        }
        assert!(p["capabilities"].get("roots").is_none());
    }

    /// A response as textResult and formatSearchResults build it (mcp/tools.js:5170-5182, 5273-5277), after a banner:
    /// the search is a prefix and fuzzy search, so only an exact, case-sensitive name counts.
    #[test]
    fn search_answers_count_exact_names_only() {
        let text = "> **Note:** CodeGraph is syncing\n\n**Search Results (3 found)**\n\n**pmfresh_a_30** (function)\nsrc/pmfresh_a_f30.ts:1\n`export function pmfresh_a_30(): void`\n\n**pmfresh_a_4** (function)\nsrc/pmfresh_a_f4.ts:1\n\n**PMFRESH_A_3** (function)\nsrc/y.ts:1\n";
        let response = json!({"jsonrpc": "2.0", "id": 4, "result": {"content": [{"type": "text", "text": text}]}});
        let names = codegraph_names(&response_text(&response).unwrap());
        assert_eq!(
            names,
            BTreeSet::from(["pmfresh_a_30", "pmfresh_a_4", "PMFRESH_A_3"].map(String::from))
        );
        assert!(!names.contains("pmfresh_a_3"));
        assert!(response_text(&json!({"id": 1, "error": {"code": -1, "message": "x"}})).is_err());
        assert!(codegraph_names("No results found for \"pmfresh_a_3\"").is_empty());
    }

    #[test]
    fn graphify_labels_and_files() {
        assert_eq!(graphify_label("pmfresh_a_1()"), "pmfresh_a_1");
        assert_eq!(graphify_label(".method()"), "method");
        assert_eq!(graphify_label("Point"), "Point");
        assert_eq!(
            graphify_source(r"C:\Runs\a1\tree\src\a.ts", "c:/runs/a1/tree"),
            "src/a.ts"
        );
        assert_eq!(graphify_source("./src/a.ts", r"C:\r"), "src/a.ts");
        let root = r"C:\runs\a1\tree";
        let text = json!({"directed": true, "nodes": [
            {"id": "a", "label": "pmfresh_a_1()", "source_file": "src/pmfresh_a_f1.rs"},
            {"id": "b", "label": "pmfresh_a_2()", "source_file": "C:/runs/a1/tree/src/pmfresh_a_f2.rs"},
            {"id": "c", "label": ".pmfresh_a_3()", "source_file": "deadbeef/src/pmfresh_a_f3.rs"},
            {"id": "d", "label": "pmfresh_a_4()", "source_file": "src/other.rs"},
            {"id": "e", "label": "pmfresh_a_5()"}
        ], "links": []})
        .to_string();
        let nodes = graphify_nodes(&text, root).unwrap();
        let want = |n: u32, file: &str| Want {
            name: format!("pmfresh_a_{n}"),
            file: file.into(),
        };
        assert!(graphify_has(&nodes, &want(1, "src/pmfresh_a_f1.rs")));
        assert!(graphify_has(&nodes, &want(2, "src/pmfresh_a_f2.rs")));
        assert!(graphify_has(&nodes, &want(3, "src/pmfresh_a_f3.rs")));
        assert!(!graphify_has(&nodes, &want(4, "src/pmfresh_a_f4.rs")));
        assert!(!graphify_has(&nodes, &want(1, "src/pmfresh_a_f9.rs")));
        assert!(!graphify_has(&nodes, &want(5, "src/pmfresh_a_f5.rs")));
        assert!(!graphify_has(&nodes, &want(1, "f1.rs")));
        assert!(graphify_nodes("{\"nodes\": [", root).is_err());
        assert!(graphify_nodes("{}", root).is_err());
    }

    #[test]
    fn changes_and_names() {
        assert_eq!(
            Lang::Rust.source("pmfresh_a_1"),
            "pub fn pmfresh_a_1() {}\n"
        );
        assert_eq!(
            Lang::TypeScript.source("pmfresh_a_1"),
            "export function pmfresh_a_1(): void {}\n"
        );
        let rust: Vec<String> = [
            "src/lib.rs",
            "Cargo.toml",
            "target/debug/x.rs",
            ".cargo/x.rs",
            "examples/a.rs",
        ]
        .map(String::from)
        .into();
        let dir = |files: &[String], lang| change_dir(files, lang).map(|c| c.dir);
        let choice = change_dir(&rust, Lang::Rust).unwrap();
        assert_eq!(choice.dir, "examples");
        assert_eq!(choice.file, "examples/a.rs");
        let (first, why) = choice.skipped.unwrap();
        assert_eq!(first, ".cargo/x.rs");
        assert!(why.contains(".cargo"), "{why}");
        let ts: Vec<String> = [
            "dist/a.ts",
            "src/b.tsx",
            "src/a.d.ts",
            "index.js",
            "Vendor/c.ts",
        ]
        .map(String::from)
        .into();
        assert_eq!(dir(&ts, Lang::TypeScript).as_deref(), Some("src"));
        assert!(
            change_dir(&ts, Lang::TypeScript)
                .unwrap()
                .skipped
                .unwrap()
                .1
                .contains("\"Vendor\"")
        );
        let root: Vec<String> = ["b/c.ts", "a.ts"].map(String::from).into();
        assert_eq!(dir(&root, Lang::TypeScript).as_deref(), Some(""));
        assert_eq!(change_dir(&root, Lang::TypeScript).unwrap().skipped, None);
        assert_eq!(change_dir(&rust, Lang::TypeScript), None);
        for lang in [Lang::Rust, Lang::TypeScript] {
            let files: Vec<String> = synthetic(lang).iter().map(|(r, _)| r.to_string()).collect();
            assert_eq!(dir(&files, lang).as_deref(), Some("src"));
        }
        assert_eq!(
            parse_exclusion("graphify:rust:rename-save").unwrap(),
            (Tool::Graphify, Lang::Rust, Kind::RenameSave)
        );
        assert!(parse_exclusion("graphify:rust").is_err());
        assert!(parse_exclusion("other:rust:add").is_err());
        assert!(parse_exclusion("graphify:markdown:add").is_err());
        assert!(parse_exclusion("graphify:rust:rename").is_err());
    }

    #[test]
    fn a_poll_needs_every_new_name_and_no_removed_one() {
        let w = |n: &str| Want {
            name: n.into(),
            file: "f".into(),
        };
        let found = BTreeSet::from(["a", "b"].map(String::from));
        assert!(satisfied(&found, &[w("a"), w("b")], &[w("c")]));
        assert!(!satisfied(&found, &[w("a")], &[w("b")]));
        assert!(!satisfied(&found, &[w("c")], &[]));
        assert!(satisfied(&BTreeSet::new(), &[], &[w("c")]));
    }

    #[test]
    fn medians_and_ratio() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(verdict(Some(100.0), &[Some(330.0), Some(220.0)]), "2.2000");
        assert_eq!(verdict(Some(100.0), &[Some(110.0)]), "1.1000");
        // a compared tool without an ok change leaves no verdict, never a ratio over the others
        assert_eq!(verdict(Some(100.0), &[None, Some(110.0)]), "no verdict");
        assert_eq!(verdict(None, &[Some(1.0)]), "no verdict");
        assert_eq!(verdict(Some(1.0), &[]), "no compared tool");
    }

    // Windows paths: the harness runs only on Windows.
    #[cfg(windows)]
    #[test]
    fn run_directories_lie_under_the_eval_directory() {
        let base = Path::new(r"C:\Data\Local\provemap-eval");
        assert!(under(
            Path::new(r"C:\Data\Local\provemap-eval\research\run"),
            base
        ));
        assert!(under(Path::new(r"c:\data\LOCAL\Provemap-Eval\run"), base));
        assert!(!under(base, base));
        assert!(!under(Path::new(r"C:\Data\Local\provemap-evalx\run"), base));
        assert!(!under(Path::new(r"D:\repo\run"), base));
    }

    #[test]
    fn environment_holds_only_condition_5() {
        let env = environment(Path::new(r"C:\run\home"), &[("TOOL_SWITCH", "1".into())]);
        let allowed = [
            "PATH",
            "SystemRoot",
            "windir",
            "ComSpec",
            "PATHEXT",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "DO_NOT_TRACK",
            "TOOL_SWITCH",
        ];
        for (k, _) in &env {
            assert!(allowed.contains(&k.as_str()), "{k}");
        }
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("TEMP"), Some(r"C:\run\home"));
        assert_eq!(get("DO_NOT_TRACK"), Some("1"));
        assert_eq!(get("PATH"), Some(TOOL_PATH));
    }

    #[test]
    fn observations_fold_samples() {
        assert!(loopback("127.0.0.1") && loopback("::1"));
        assert!(!loopback("0.0.0.0") && !loopback("::") && !loopback("192.168.0.2"));
        let mut o = Observation::default();
        o.take(&json!({"ms": 1, "ws": 1048576, "ports": [{"proto": "tcp", "address": "0.0.0.0", "port": 80, "pid": 11}],
            "processes": [{"pid": 10, "ppid": 1, "name": "node.exe"}, {"pid": 11, "ppid": 10, "name": "node.exe"}]}));
        o.take(&json!({"ms": 2, "ws": 524288, "processes": {"pid": 10, "ppid": 1, "name": "node.exe"}, "ports": []}));
        o.take(&json!({"stopped": true, "remaining": []}));
        let v = o.json(10);
        assert_eq!(v["samples"], 2);
        assert_eq!(v["peak_working_set_mib"], 1.0);
        assert_eq!(v["children"], 1);
        assert_eq!(v["ports_not_on_loopback"], json!(["tcp 0.0.0.0:80 pid 11"]));
        assert_eq!(v["remaining_after_stop"], json!([]));
    }

    /// A file another handle holds without sharing: the delete is retried until the handle closes, and fails, naming
    /// the operation and path, when it stays open past the retry limit.
    #[cfg(windows)]
    #[test]
    fn sharing_violations_are_retried() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir =
            std::env::temp_dir().join(format!("provemap-eval-fresh-io-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("held.ts");
        fs::write(&path, "x").unwrap();
        let hold = |p: &Path| {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(p)
                .unwrap()
        };
        let held = hold(&path);
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let mut retries = 0;
        io(&mut retries, "delete", &path, || fs::remove_file(&path)).unwrap();
        releaser.join().unwrap();
        assert!(retries > 0);
        assert!(!path.exists());
        fs::write(&path, "x").unwrap();
        let held = hold(&path);
        let e = io(&mut retries, "delete", &path, || fs::remove_file(&path)).unwrap_err();
        assert!(format!("{e:#}").starts_with("harness: delete "), "{e:#}");
        drop(held);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Every early end records the start's retries once: a second call adds nothing.
    #[test]
    fn start_retries_are_counted_once() {
        let (mut retries, mut total) = (3, 10);
        let mut record = serde_json::Map::new();
        account(&mut retries, &mut total, &mut record);
        account(&mut retries, &mut total, &mut record);
        assert_eq!((retries, total, &record["fs_retries"]), (0, 13, &json!(3)));
    }

    #[test]
    fn homes_are_deleted_only_when_every_observed_tree_is_gone() {
        let rec = |v: Value| v.as_object().unwrap().clone();
        assert!(tree_gone(&rec(json!({}))));
        assert!(tree_gone(&rec(
            json!({"observed": {"remaining_after_stop": []},
            "init": {"observed": {"remaining_after_stop": []}}})
        )));
        assert!(!tree_gone(&rec(
            json!({"observed": {"remaining_after_stop": [12]}})
        )));
        assert!(!tree_gone(&rec(
            json!({"observed": {"remaining_after_stop": null}})
        )));
        assert!(!tree_gone(&rec(
            json!({"observed": {}, "init": {"observed": {"remaining_after_stop": [4]}}})
        )));
        // a run whose sampler never started observed no tree
        assert!(tree_gone(&rec(json!({"observed": null}))));
    }

    #[test]
    fn log_files_are_found_at_any_depth() {
        let dir =
            std::env::temp_dir().join(format!("provemap-eval-fresh-logs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a").join("b")).unwrap();
        for f in ["x.log", "a/b/codegraph.LOG", "a/cache.bin"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        let mut found = vec![];
        log_files(&dir, "", &mut found);
        let mut rels: Vec<String> = found.into_iter().map(|(_, r)| r).collect();
        rels.sort();
        assert_eq!(rels, ["a/b/codegraph.LOG", "x.log"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
