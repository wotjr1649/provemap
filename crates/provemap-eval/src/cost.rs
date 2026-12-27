//! `cost`: build, edit-to-answer and answer time, database size and peak memory of a provemap binary on pinned trees
//! (change 0003, spec G5). Reference figures of one machine under its load at the time, not a pass.

use provemap_engine::discover::BUILT_IN;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::Args;
use serde_json::{Value, json};

use crate::questions::{provenance, recorded_calls, repositories};
use crate::serve::{READY, Scratch, Session, checkout, provemap, wait_within};

/// An edit that is still not answered after this is recorded as this long.
const EDIT_LIMIT: Duration = Duration::from_secs(600);

#[derive(Args)]
pub struct Options {
    /// The provemap binary to measure (a release build).
    #[arg(long)]
    bin: PathBuf,
    /// A local git repository that holds a tree's pinned commit, as `<tree>=<path>`; each given tree is measured.
    #[arg(long = "repo", value_name = "TREE=PATH", required = true)]
    repos: Vec<String>,
    /// The question files: their commits and recorded calls are used.
    #[arg(long, default_value = "eval/questions")]
    suite: PathBuf,
    #[arg(long, default_value = "eval/questions/cost.toml")]
    out: PathBuf,
    #[arg(long, default_value_t = 5)]
    builds: usize,
    #[arg(long, default_value_t = 5)]
    batches: usize,
    #[arg(long, default_value_t = 20)]
    edits: usize,
    #[arg(long, default_value_t = 50)]
    queries: usize,
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    /// `PROCESS_MEMORY_COUNTERS`.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut Counters, cb: u32) -> i32;
        fn GetSystemTimes(idle: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    }

    /// Peak working set and peak private bytes of a process, running or ended, as the system counted them.
    pub fn peaks(child: &std::process::Child) -> Option<(u64, u64)> {
        let mut c = Counters {
            cb: size_of::<Counters>() as u32,
            ..Counters::default()
        };
        // SAFETY: the handle is owned by `child` and `c` has the size given.
        let ok = unsafe { K32GetProcessMemoryInfo(child.as_raw_handle(), &mut c, c.cb) };
        (ok != 0).then_some((c.peak_working_set as u64, c.peak_pagefile as u64))
    }

    /// Idle and total processor time since the system started, in 100 ns, over all processors.
    pub fn times() -> Option<(u64, u64)> {
        let (mut idle, mut kernel, mut user) = (0, 0, 0);
        // SAFETY: three writable 64-bit values, the size of `FILETIME`.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        (ok != 0).then_some((idle, kernel + user))
    }
}

#[cfg(not(windows))]
mod os {
    pub fn peaks(_: &std::process::Child) -> Option<(u64, u64)> {
        None
    }

    pub fn times() -> Option<(u64, u64)> {
        None
    }
}

/// The share of processor time that was busy while `work` ran, in percent: its own and everything else's.
fn loaded<T>(work: impl FnOnce() -> Result<T>) -> Result<(T, u64)> {
    let before = os::times();
    let value = work()?;
    let busy = match (before, os::times()) {
        (Some((i0, t0)), Some((i1, t1))) if t1 > t0 => 100 - (i1 - i0) * 100 / (t1 - t0),
        _ => 0,
    };
    Ok((value, busy))
}

fn percentile(values: &[f64], p: usize) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    v[(v.len() * p).div_ceil(100).saturating_sub(1)]
}

/// The median of the batches' values and their spread, largest minus smallest.
fn across(values: &[f64]) -> String {
    format!(
        "{{ median = {:.3}, spread = {:.3} }}",
        percentile(values, 50),
        percentile(values, 100) - percentile(values, 1)
    )
}

fn list(values: &[f64]) -> String {
    let v: Vec<String> = values.iter().map(|x| format!("{x:.3}")).collect();
    format!("[{}]", v.join(", "))
}

fn size(dir: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        total += if meta.is_dir() {
            size(&entry.path())?
        } else {
            meta.len()
        };
    }
    Ok(total)
}

struct Build {
    seconds: f64,
    busy: u64,
    peaks: (u64, u64),
    database: u64,
}

fn build(bin: &Path, root: &Path, state: &Path) -> Result<Build> {
    std::fs::create_dir_all(state.join("local"))?;
    let ((seconds, child), busy) = loaded(|| {
        let start = Instant::now();
        let mut child: Child = provemap(bin, state)
            .args(["index", "--root"])
            .arg(root)
            .stdout(Stdio::null())
            .spawn()?;
        let status = wait_within(&mut child, READY)?;
        ensure!(status.success(), "provemap index: {status}");
        Ok((start.elapsed().as_secs_f64(), child))
    })?;
    Ok(Build {
        seconds,
        busy,
        peaks: os::peaks(&child).unwrap_or_default(),
        database: size(&state.join("local"))?,
    })
}

/// Tracked source files of the tree's language, in path order.
fn sources(root: &Path, tree: &str) -> Result<Vec<String>> {
    let (dir, ext) = match tree {
        "provemap" => ("crates", ".rs"),
        _ => ("src", ".ts"),
    };
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--", dir])
        .output()?;
    ensure!(out.status.success(), "git ls-files: {}", out.status);
    let mut files: Vec<String> = String::from_utf8(out.stdout)?
        .lines()
        .filter(|f| f.ends_with(ext) && !f.ends_with(".d.ts") && !f.contains("/fixtures/"))
        .filter(|f| indexed(f))
        .map(str::to_owned)
        .collect();
    files.sort();
    ensure!(!files.is_empty(), "no {ext} file below {dir}");
    Ok(files)
}

/// Whether the product's built-in ignore list leaves the path in the index; an edit to an ignored file is never answered.
fn indexed(path: &str) -> bool {
    !path
        .split('/')
        .any(|part| BUILT_IN.iter().any(|name| part.eq_ignore_ascii_case(name)))
}

/// The languages whose links are proven today, without JSON: the source that G5 sets the database against.
const LINKED: [(&str, &[&str]); 3] = [
    ("rust", &["rs"]),
    ("typescript", &["ts", "mts", "cts", "tsx"]),
    ("markdown", &["md"]),
];

/// Bytes of the tracked, indexed files of each linked language, as a TOML table and their sum.
fn source_bytes(root: &Path) -> Result<(String, u64)> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .output()?;
    ensure!(out.status.success(), "git ls-files: {}", out.status);
    let mut bytes = [0; LINKED.len()];
    for file in String::from_utf8(out.stdout)?.split('\0') {
        let ext = Path::new(file).extension().and_then(|e| e.to_str());
        let language = LINKED
            .iter()
            .position(|(_, all)| ext.is_some_and(|e| all.contains(&e)));
        if let Some(i) = language.filter(|_| indexed(file)) {
            bytes[i] += std::fs::metadata(root.join(file))?.len();
        }
    }
    let each: Vec<String> = LINKED
        .iter()
        .zip(bytes)
        .map(|((name, _), n)| format!("{name} = {n}"))
        .collect();
    Ok((format!("{{ {} }}", each.join(", ")), bytes.iter().sum()))
}

/// Whether an answer has the line of a definition of `name` in `file`: `name  kind  path:line`, the path in quotes where
/// the answer quotes it.
fn defines(text: &str, name: &str, file: &str) -> bool {
    let named = format!("{name}  ");
    let at = [format!("  {file}:"), format!("  {}:", json!(file))];
    text.lines()
        .any(|l| l.starts_with(&named) && at.iter().any(|at| l.contains(at.as_str())))
}

/// Appends a new function to a file and waits, through the watcher only, until a name search finds it. Seconds.
fn edit(session: &mut Session, root: &Path, file: &str, n: usize) -> Result<f64> {
    let name = format!("provemap_cost_probe_{n}");
    let code = if file.ends_with(".rs") {
        format!("\nfn {name}() {{}}\n")
    } else {
        format!("\nexport function {name}() {{}}\n")
    };
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(root.join(file))
        .with_context(|| format!("opening {file}"))?;
    let start = Instant::now();
    f.write_all(code.as_bytes())?;
    drop(f);
    loop {
        let (text, _) = session.call("explore", &json!({"query": name}))?;
        if defines(&text, &name, file) || start.elapsed() > EDIT_LIMIT {
            return Ok(start.elapsed().as_secs_f64());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn measure(o: &Options, bin: &Path, tree: &str, repo: &Path) -> Result<String> {
    let (commit, calls) = recorded_calls(&o.suite, tree)?;
    ensure!(!calls.is_empty(), "{tree} has no recorded call");
    let scratch = Scratch::new(&format!("cost-{tree}"))?;
    let root = scratch.0.join("tree");
    checkout(repo, &commit, &root, false)?;
    let files = sources(&root, tree)?;
    // Before the edits grow it.
    let (by_language, source) = source_bytes(&root)?;

    let mut builds = Vec::new();
    for i in 0..o.builds {
        let state = scratch.0.join(format!("build-{i}"));
        let b = build(bin, &root, &state)?;
        eprintln!("{tree}: build {i} {:.1} s", b.seconds);
        builds.push(b);
        std::fs::remove_dir_all(&state)?;
    }

    let state = scratch.0.join("serve");
    std::fs::create_dir_all(state.join("local"))?;
    build(bin, &root, &state)?;
    let mut session = Session::start(bin, &root, &state, None)?;
    session.ready()?;

    let (mut p50, mut p95, mut answer_busy) = (vec![], vec![], vec![]);
    let mut n = 0;
    for _ in 0..o.batches {
        let (ms, busy) = loaded(|| {
            let mut ms = Vec::new();
            for _ in 0..o.queries {
                let c = &calls[n % calls.len()];
                n += 1;
                let start = Instant::now();
                session.call(&c.tool, &c.args)?;
                ms.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            Ok(ms)
        })?;
        p50.push(percentile(&ms, 50));
        p95.push(percentile(&ms, 95));
        answer_busy.push(busy as f64);
    }

    let (mut e50, mut e95, mut emax, mut edit_busy) = (vec![], vec![], vec![], vec![]);
    let mut late = 0;
    let mut n = 0;
    for batch in 0..o.batches {
        let (s, busy) = loaded(|| {
            let mut s = Vec::new();
            for _ in 0..o.edits {
                s.push(edit(&mut session, &root, &files[n % files.len()], n)?);
                n += 1;
            }
            Ok(s)
        })?;
        late += s.iter().filter(|x| **x >= EDIT_LIMIT.as_secs_f64()).count();
        eprintln!("{tree}: edit batch {batch} p95 {:.2} s", percentile(&s, 95));
        e50.push(percentile(&s, 50));
        e95.push(percentile(&s, 95));
        emax.push(percentile(&s, 100));
        edit_busy.push(busy as f64);
    }
    let serve = os::peaks(&session.child).unwrap_or_default();

    let of = |f: fn(&Build) -> f64| builds.iter().map(f).collect::<Vec<_>>();
    let q = |s: &str| Value::from(s).to_string();
    let mut out = String::new();
    write!(
        out,
        "\n[[tree]]\nname = {}\ncommit = {}\nsource_bytes = {source}\nsource_bytes_by_language = {by_language}\nedited_files = {}\n",
        q(tree),
        q(&commit),
        q(&format!(
            "{} edits, one file each in path order, over {} indexed sources",
            o.batches * o.edits,
            files.len()
        ))
    )?;
    write!(
        out,
        "build_seconds = {}\nbuild_seconds_median = {}\nbuild_busy_percent = {}\nbuild_peak_working_set_bytes = {}\nbuild_peak_private_bytes = {}\ndatabase_bytes = {}\n",
        list(&of(|b| b.seconds)),
        across(&of(|b| b.seconds)),
        list(&of(|b| b.busy as f64)),
        across(&of(|b| b.peaks.0 as f64)),
        across(&of(|b| b.peaks.1 as f64)),
        across(&of(|b| b.database as f64)),
    )?;
    write!(
        out,
        "answer_batches = {}\nanswer_queries_per_batch = {}\nanswer_p50_ms = {}\nanswer_p95_ms = {}\nanswer_busy_percent = {}\n",
        o.batches,
        o.queries,
        across(&p50),
        across(&p95),
        list(&answer_busy),
    )?;
    write!(
        out,
        "edit_batches = {}\nedits_per_batch = {}\nedit_p50_seconds = {}\nedit_p95_seconds = {}\nedit_max_seconds = {}\nedits_not_answered_in_{}_s = {late}\nedit_busy_percent = {}\nserve_peak_working_set_bytes = {}\nserve_peak_private_bytes = {}\n",
        o.batches,
        o.edits,
        across(&e50),
        across(&e95),
        across(&emax),
        EDIT_LIMIT.as_secs(),
        list(&edit_busy),
        serve.0,
        serve.1,
    )?;
    Ok(out)
}

pub fn run(o: &Options) -> Result<()> {
    ensure!(
        [o.builds, o.batches, o.edits, o.queries]
            .iter()
            .all(|n| *n > 0),
        "every count is at least 1"
    );
    let bin = std::path::absolute(&o.bin)?;
    let repos = repositories(&o.repos)?;
    let mut trees: Vec<_> = repos.iter().collect();
    trees.sort();
    let mut out = String::from(
        "# Reference figures of change 0003, step 1a (spec G5). Written by `provemap-eval cost`; one machine under the\n# load shown, not a formal measurement and not a pass.\nstatus = \"REFERENCE (not a pass)\"\n",
    );
    out += &provenance(&bin)?;
    writeln!(
        out,
        "processors = {}",
        std::thread::available_parallelism()?.get()
    )?;
    for (tree, repo) in trees {
        out += &measure(o, &bin, tree, repo)?;
        std::fs::write(&o.out, &out)?;
    }
    print!("{out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_edit_goes_only_to_an_indexed_file() {
        assert!(super::indexed("src/db/binary.ts"));
        assert!(super::indexed("src/bin/codegraph.ts"));
        assert!(!super::indexed("src/Node_Modules/a.ts"));
    }

    #[test]
    fn a_definition_is_found_where_the_answer_quotes_its_path() {
        let quoted = "probe  function  \"my dir/a.ts\":3\n";
        assert!(super::defines(quoted, "probe", "my dir/a.ts"));
        assert!(super::defines(
            "probe  fn  src/a.rs:3\n",
            "probe",
            "src/a.rs"
        ));
        assert!(!super::defines(quoted, "probe", "dir/a.ts"));
    }

    #[test]
    fn source_bytes_are_the_tracked_indexed_files_of_linked_languages() {
        let dir = crate::serve::Scratch::new("test-source-bytes").unwrap();
        let root = dir.0.as_path();
        let files = [
            ("a.rs", "12345"),
            ("b.json", "{}"),
            ("c.md", "123"),
            ("node_modules/d.rs", "1"),
            ("e.ts", "1"),
        ];
        std::fs::create_dir(root.join("node_modules")).unwrap();
        for (path, text) in files {
            std::fs::write(root.join(path), text).unwrap();
        }
        for args in [
            &["init", "-q"][..],
            &["add", "-f", "a.rs", "b.json", "c.md", "node_modules"],
        ] {
            let git = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(args)
                .status()
                .unwrap();
            assert!(git.success());
        }
        let (each, sum) = super::source_bytes(root).unwrap();
        assert_eq!(each, "{ rust = 5, typescript = 0, markdown = 3 }");
        assert_eq!(sum, 8);
    }
}
