//! The path proof: a case runs in a child of the test binary with index diagnostics, and the parent checks the counters of
//! its engine calls.

use super::case::Stop;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

const PHASE: &str = "PROVEMAP_TEST_INITIAL_PHASE";
const DIR: &str = "PROVEMAP_TEST_INITIAL_DIR";

/// The counters of each proven call, by step and graph.
pub type Counted = BTreeMap<(String, String), Map<String, Value>>;

/// The phase and case directory, in a child.
pub fn child() -> Option<(String, PathBuf)> {
    let phase = std::env::var(PHASE).ok()?;
    Some((phase, std::env::var_os(DIR)?.into()))
}

pub fn in_child(dir: &Path, body: impl FnOnce(&Path) -> Result<(), Stop>) {
    provemap_engine::diagnostics::enable_from_env();
    let verdict = match body(dir) {
        Ok(()) => "pass".to_owned(),
        Err(stop) => stop.to_string(),
    };
    std::fs::write(dir.join("verdict.txt"), verdict).unwrap();
    provemap_engine::diagnostics::shutdown();
}

/// Runs one phase of `test` in a child. Panics unless it passed and every call took its expected path; a failure stays a
/// failure when the proof is missing too.
pub fn spawn(test: &str, phase: &str, dir: &Path) -> Counted {
    // a phase is judged on its own files only
    for file in ["calls.tsv", "verdict.txt"] {
        match std::fs::remove_file(dir.join(file)) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                panic!("{test} {phase}: invalid: removing {file}: {error}")
            }
            _ => {}
        }
    }
    // `output` drains stderr while the child runs, so the records do not wait on a full pipe
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
        .env(PHASE, phase)
        .env(DIR, dir)
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
    let stderr = String::from_utf8_lossy(&output.stderr);
    // shown for every outcome but a pass: it holds the message and location of a panic
    let show = || {
        for line in stderr.lines() {
            if !line.starts_with("provemap-index-diagnostic ") {
                println!("{line}");
            }
        }
    };
    let read = |file: &str| match std::fs::read_to_string(dir.join(file)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => {
            show();
            panic!("{test} {phase}: invalid: reading {file}: {error}")
        }
    };
    let proof = prove(&stderr, &read("calls.tsv"));
    let verdict = read("verdict.txt");
    let status = output.status;
    let proof = match proof {
        Ok(counted) if verdict == "pass" && status.success() => return counted,
        proof => proof.err().unwrap_or_else(|| "ok".into()),
    };
    show();
    match verdict.as_str() {
        "" => {
            let progress = read("progress.txt");
            match progress
                .lines()
                .last()
                .and_then(|l| l.strip_prefix("begin "))
            {
                Some(call) => panic!("{test} {phase}: fail: the child died in {call}"),
                None => panic!("{test} {phase}: invalid: the child died outside an engine call"),
            }
        }
        "pass" if status.success() => panic!("{test} {phase}: invalid: {proof}"),
        "pass" => panic!(
            "{test} {phase}: invalid: the child wrote pass but ended with {status}\npath proof: {proof}"
        ),
        verdict => panic!("{test} {phase}: {verdict}\npath proof: {proof}"),
    }
}

/// Whether one attempt's counters match a row of the path table.
pub fn check(counts: &Map<String, Value>, expect: &str) -> Result<(), String> {
    let get = |name: &str| {
        let value = counts.get(name).and_then(Value::as_u64);
        value.ok_or_else(|| format!("no counter {name}"))
    };
    let initial = get("initial_site_selection")?;
    let files = get("invalidation_file_queries")?;
    let symbols = get("invalidation_symbol_queries")?;
    let sites = get("site_selection_queries")?;
    let ordinary = initial == 0 && files > 0 && symbols == 2 * files;
    let matches = match expect {
        "new" => (initial, files, symbols, sites) == (1, 0, 0, 1),
        "ordinary" => ordinary && sites > 1,
        "step" => ordinary && sites > 0,
        _ => false,
    };
    let counted = [initial, files, symbols, sites];
    matches
        .then_some(())
        .ok_or_else(|| format!("{counted:?} is not the {expect} path"))
}

fn prove(stderr: &str, calls: &str) -> Result<Counted, String> {
    let (mut attempts, mut commits) = (BTreeMap::new(), BTreeMap::new());
    let mut dropped = None;
    for line in stderr.lines() {
        let Some(body) = line.strip_prefix("provemap-index-diagnostic ") else {
            continue;
        };
        let record: Value = serde_json::from_str(body).map_err(|e| format!("a record: {e}"))?;
        let data = &record["data"];
        match record["event"].as_str() {
            Some("attempt") => {
                attempts.insert(data["id"].as_u64(), data["counts"].as_object().cloned());
            }
            Some("commit") => {
                if let Some(epoch) = data["db_epoch"].as_str() {
                    let key = (epoch.to_owned(), data["graph_version"].as_u64());
                    commits.insert(key, data["attempt_id"].as_u64());
                }
            }
            Some("trace_end") => dropped = data["dropped_records"].as_u64(),
            _ => {}
        }
    }
    if dropped != Some(0) {
        return Err(format!("dropped records: {dropped:?}"));
    }
    let mut counted = Counted::new();
    for line in calls.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let &[step, graph, epoch, version, expect] = fields.as_slice() else {
            return Err(format!("a call line: {line}"));
        };
        let key = (epoch.to_owned(), version.parse().ok());
        let counts = commits
            .get(&key)
            .and_then(|id| attempts.get(id))
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("{step} {graph}: no attempt record"))?;
        check(counts, expect).map_err(|e| format!("{step} {graph}: {e}"))?;
        let shown: Vec<&Value> = [
            "initial_site_selection",
            "invalidation_file_queries",
            "invalidation_symbol_queries",
            "site_selection_queries",
        ]
        .iter()
        .map(|name| &counts[*name])
        .collect();
        println!("path {step} {graph} {expect}: {shown:?}");
        counted.insert((step.to_owned(), graph.to_owned()), counts.clone());
    }
    if counted.is_empty() {
        return Err("no calls".into());
    }
    Ok(counted)
}
