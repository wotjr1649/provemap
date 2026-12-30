#![cfg(windows)]
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "provemap s7 {} {} {}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed), // parallel tests in one process can read the same clock value
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        // The runner's TEMP is an 8.3 alias (RUNNER~1) and the settings opener refuses aliases (architecture §8): use the long spelling.
        let dir = PathBuf::from(
            fs::canonicalize(&dir)
                .unwrap()
                .to_str()
                .unwrap()
                .trim_start_matches(r"\\?\"),
        );
        for sub in ["한글", ".provemap", "local", "한글/.git"] {
            fs::create_dir(dir.join(sub)).unwrap();
        }
        let f = Self(dir);
        f.put(
            "guide.md",
            "# Guide\r\n[ok](target.md#start)\r\n[missing](absent.md)\r\n",
        );
        f.put("target.md", "# Start\r\n");
        f.put("main.rs", "pub fn hello() {}\r\n");
        f.put("src.ts", "export function helloDoc() {}\r\n");
        f
    }
    fn put(&self, path: &str, text: &str) {
        fs::write(self.0.join("한글").join(path), text).unwrap();
    }
    /// Waits for the first build, as `status` tells it.
    fn ready(&self) -> Value {
        for _ in 0..120 {
            // until a server has made the database the command fails and prints nothing
            let out = self.cmd("status").output().unwrap().stdout;
            if let Ok(a) = serde_json::from_slice::<Value>(&out)
                && a["index_state"] == "ready"
            {
                return a;
            }
            thread::sleep(Duration::from_millis(100));
        }
        panic!("not ready")
    }
    fn settings(&self, raw: &str) {
        fs::write(self.0.join(".provemap/settings.json"), raw).unwrap();
    }
    fn cmd(&self, action: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_provemap"));
        c.current_dir(self.0.join("한글"))
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("PROVEMAP_HOME", self.0.join(".provemap"))
            .arg(action);
        c
    }
    fn run(&self, action: &str) -> Value {
        let output = self.cmd(action).output().unwrap();
        assert!(
            output.status.success(),
            "{action} {:?} {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if !thread::panicking() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[test]
fn index_diagnostics_preserve_cli_status() {
    let fixture = Fixture::new();
    let off = fixture
        .cmd("index")
        .env_remove("PROVEMAP_INDEX_DIAGNOSTICS")
        .output()
        .unwrap();
    let requested = fixture
        .cmd("index")
        .arg("--full")
        .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
        .output()
        .unwrap();
    assert!(off.status.success(), "{off:?}");
    assert!(off.stderr.is_empty(), "{off:?}");
    assert!(requested.status.success(), "{requested:?}");
    let off: Value = serde_json::from_slice(&off.stdout).unwrap();
    let on: Value = serde_json::from_slice(&requested.stdout).unwrap();
    assert_eq!(off["index_state"], "ready");
    assert_eq!(off["graph_version"], on["graph_version"]);
    for field in [
        "index_state",
        "files",
        "languages",
        "edge_counts",
        "pending",
    ] {
        assert!(off.get(field).is_some(), "{field}");
        assert_eq!(off[field], on[field], "{field}");
    }

    let stderr = std::str::from_utf8(&requested.stderr).unwrap();
    if !cfg!(feature = "index-diagnostics") {
        assert!(stderr.is_empty(), "{stderr}");
        return;
    }
    let traces: Vec<Value> = stderr
        .lines()
        .map(|line| {
            let body = line.strip_prefix("provemap-index-diagnostic ").unwrap();
            serde_json::from_str(body).unwrap()
        })
        .collect();
    assert!(traces.iter().all(|record| record["schema"] == 1));
    assert_eq!(traces.last().unwrap()["event"], "trace_end");
    assert_eq!(traces.last().unwrap()["data"]["dropped_records"], 0);
    let publication = traces
        .iter()
        .find(|record| {
            record["event"] == "commit" && record["data"]["graph_version"] == on["graph_version"]
        })
        .unwrap();
    assert_eq!(publication["data"]["db_epoch"], on["db_epoch"]);
    let attempt = traces
        .iter()
        .find(|trace| trace["event"] == "attempt")
        .unwrap();
    assert_eq!(attempt["data"]["id"], publication["data"]["attempt_id"]);
    assert!(attempt["data"]["phases_ns"]["discovery_walk"].is_u64());
    assert!(attempt["data"]["phases_ns"]["sql_write_facts"].is_u64());
    assert!(!stderr.contains("한글"));
    assert!(!stderr.contains("main.rs"));
    assert!(!stderr.contains("hello"));
}

#[cfg(feature = "index-diagnostics")]
#[test]
fn index_diagnostics_count_initial_and_rebuild_site_selection() {
    let fixture = Fixture::new();
    let run = |rebuild| {
        let mut command = fixture.cmd("index");
        if rebuild {
            command.arg("--full");
        }
        let output = command
            .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["index_state"], "ready");
        let stderr = std::str::from_utf8(&output.stderr).unwrap();
        let records: Vec<Value> = stderr
            .lines()
            .map(|line| {
                serde_json::from_str(line.strip_prefix("provemap-index-diagnostic ").unwrap())
                    .unwrap()
            })
            .collect();
        let terminal = records.last().unwrap();
        assert_eq!(terminal["event"], "trace_end");
        assert_eq!(terminal["data"]["dropped_records"], 0);
        let attempt = records
            .iter()
            .find(|record| record["event"] == "attempt")
            .unwrap();
        (status, attempt["data"]["counts"].clone())
    };
    let (first, initial) = run(false);
    let (rebuilt, ordinary) = run(true);
    assert_ne!(first["db_epoch"], rebuilt["db_epoch"]);
    assert_eq!(first["edge_counts"], rebuilt["edge_counts"]);
    assert_eq!(initial["initial_site_selection"], 1);
    assert_eq!(initial["invalidation_file_queries"], 0);
    assert_eq!(initial["invalidation_symbol_queries"], 0);
    assert_eq!(initial["site_selection_queries"], 1);
    assert_eq!(ordinary["initial_site_selection"], 0);
    let file_queries = ordinary["invalidation_file_queries"].as_u64().unwrap();
    assert!(file_queries > 0);
    assert_eq!(ordinary["invalidation_symbol_queries"], 2 * file_queries);
    assert!(ordinary["site_selection_queries"].as_u64().unwrap() > 1);
    assert!(initial["selected_sites"].as_u64().unwrap() > 0);
    assert_eq!(initial["selected_sites"], ordinary["selected_sites"]);
    assert_eq!(initial["resolver_calls"], ordinary["resolver_calls"]);
}

#[cfg(feature = "index-diagnostics")]
#[test]
fn index_diagnostics_preserve_cli_failure_status() {
    let fixture = Fixture::new();
    let before_activation = fixture
        .cmd("index")
        .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
        .arg("--fixture-invalid-option")
        .output()
        .unwrap();
    assert_eq!(before_activation.status.code(), Some(2));
    let stderr = std::str::from_utf8(&before_activation.stderr).unwrap();
    assert!(stderr.contains("error:"));
    assert!(!stderr.contains("provemap-index-diagnostic"));

    let failed = fixture
        .cmd("index")
        .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
        .arg("--root")
        .arg(fixture.0.join("missing-root-fixture"))
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let stderr = std::str::from_utf8(&failed.stderr).unwrap();
    let mut lines = stderr.lines();
    assert_eq!(lines.next(), Some("provemap: operation failed"));
    let mut records = lines.map(|line| -> Value {
        serde_json::from_str(line.strip_prefix("provemap-index-diagnostic ").unwrap()).unwrap()
    });
    assert_eq!(records.next().unwrap()["event"], "cli_error");
    let terminal = records.next().unwrap();
    assert_eq!(terminal["event"], "trace_end");
    assert_eq!(terminal["data"]["dropped_records"], 0);
    assert!(records.next().is_none());
    assert!(!stderr.contains("missing-root-fixture"));
}

#[cfg(feature = "index-diagnostics")]
#[test]
fn index_diagnostics_preserve_safe_project_errors() {
    let fixture = Fixture::new();
    for expected in [
        "missing USERPROFILE",
        "no repository, specify --root",
        "refused root",
        "refused settings location or file",
    ] {
        for tracing in [false, true] {
            let mut command = fixture.cmd("index");
            if tracing {
                command.env("PROVEMAP_INDEX_DIAGNOSTICS", "1");
            } else {
                command.env_remove("PROVEMAP_INDEX_DIAGNOSTICS");
            }
            match expected {
                "missing USERPROFILE" => {
                    command.env_remove("USERPROFILE");
                }
                "no repository, specify --root" => {
                    command.current_dir(fixture.0.join("local"));
                }
                "refused root" => {
                    command
                        .env("USERPROFILE", &fixture.0)
                        .arg("--root")
                        .arg(&fixture.0);
                }
                "refused settings location or file" => {
                    command.env("PROVEMAP_HOME", fixture.0.join("한글"));
                }
                _ => unreachable!(),
            }
            let result = command.output().unwrap();
            assert_eq!(result.status.code(), Some(1));
            let stderr = std::str::from_utf8(&result.stderr).unwrap();
            assert_eq!(
                stderr.lines().next(),
                Some(format!("provemap: {expected}").as_str())
            );
            assert!(!stderr.contains("한글"));
        }
    }
}

struct Server {
    child: Child,
    rx: Receiver<String>,
    modern: bool,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    fn launch(f: &Fixture, modern: bool) -> Self {
        Self::launch_command(f.cmd("serve"), modern)
    }

    fn launch_command(mut command: Command, modern: bool) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut s = Self { child, rx, modern };
        if !modern {
            let r=s.rpc("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}));
            assert_eq!(r["protocolVersion"], "2025-11-25");
            writeln!(
                s.child.stdin.as_mut().unwrap(),
                "{}",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .unwrap();
        }
        s
    }
    fn rpc(&mut self, method: &str, mut params: Value) -> Value {
        if self.modern {
            params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"fixture","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}});
        }
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        loop {
            let line = self
                .rx
                .recv_timeout(Duration::from_secs(15))
                .expect("MCP reply");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v.get("id").is_some() {
                assert!(v.get("error").is_none(), "{v}");
                return v["result"].clone();
            }
        }
    }
    /// The text of an `explore` answer.
    fn explore(&mut self, args: Value) -> String {
        let r = self.rpc("tools/call", json!({"name":"explore","arguments":args}));
        assert_ne!(r["isError"], true, "{r}");
        r["content"][0]["text"].as_str().unwrap().to_owned()
    }
    fn refuses(&mut self, name: &str, args: Value) {
        let r = self.rpc("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(r["isError"], true, "{r}");
    }
}

#[cfg(feature = "index-diagnostics")]
#[test]
fn index_diagnostics_bind_mcp_reply_to_snapshot() {
    let fixture = Fixture::new();
    fixture.run("index");
    let arguments = json!({"query": "hello"});
    let mut off_command = fixture.cmd("serve");
    off_command.env_remove("PROVEMAP_INDEX_DIAGNOSTICS");
    let mut off = Server::launch_command(off_command, false);
    fixture.ready();
    let off_answer = off.explore(arguments.clone());
    drop(off);

    let mut on_command = fixture.cmd("serve");
    on_command
        .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
        .env(
            "PROVEMAP_INDEX_DIAGNOSTICS_PATHS",
            r#"["main.rs","src.ts"]"#,
        )
        .stderr(Stdio::piped());
    let mut on = Server::launch_command(on_command, false);
    let stderr = on.child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let next_record = |event: &str| -> Value {
        let until = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let line = rx
                .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
                .unwrap_or_else(|error| panic!("missing {event} trace: {error}"));
            let body = line
                .strip_prefix("provemap-index-diagnostic ")
                .expect("trace record");
            let record: Value = serde_json::from_str(body).expect("trace JSON");
            if record["event"] == event {
                return record;
            }
        }
    };
    let ready = next_record("watch_ready");
    assert_eq!(ready["data"]["selector_status"], "configured");
    assert_eq!(ready["data"]["target_count"], 2);
    let batch = next_record("watch_batch");
    assert_eq!(batch["data"]["id"], ready["data"]["batch_id"]);
    let target = &batch["data"]["result"]["targets"][0];
    assert_eq!(target["matched_notifications"], 0);
    assert!(target["first_notification_unix_ns"].is_null());
    let status = fixture.run("status");
    let on_answer = on.explore(arguments);
    assert_eq!(off_answer, on_answer);
    let query = next_record("mcp_query");
    let call = next_record("mcp_call");
    assert_eq!(query["data"]["parent_id"], call["data"]["id"]);
    assert_eq!(call["data"]["result"]["request_id"], 1);
    assert_eq!(query["data"]["result"]["db_epoch"], status["db_epoch"]);
    assert_eq!(
        query["data"]["result"]["graph_version"],
        status["graph_version"]
    );
    assert!(query["data"]["phases_ns"]["mcp_answer_snapshot"].is_u64());
    assert!(call["data"]["phases_ns"]["blocking_worker_wait"].is_u64());
    drop(on.child.stdin.take());
    let terminal = next_record("trace_end");
    assert_eq!(terminal["data"]["dropped_records"], 0);
    assert!(on.child.wait().unwrap().success());
    reader.join().unwrap();
}
#[test]
fn settings_and_placement() {
    let f = Fixture::new();
    assert!(!f.cmd("status").output().unwrap().status.success());
    for bad in [
        r#"{"graph":{"other":1}}"#,
        r#"{"watch":{"quick_ms":0}}"#,
        r#"{"$schema":"","$schema":""}"#,
        r#"{"answers":{"max_wait_ms":3,"max_wait_ms":5}}"#,
        r#"{"graph":{"inputs":{"max_file_bytes":4194305}}}"#,
        r#"{"answers":{"max_limit":3}}"#,
    ] {
        f.settings(bad);
        assert!(!f.cmd("index").output().unwrap().status.success(), "{bad}");
    }
    assert!(!f.0.join("local/provemap").exists());
    f.settings("{}");
    let a = f.run("index");
    assert_eq!(a["index_state"], "ready");
    f.settings(r#"{"watch":{"quick_ms":30}}"#);
    assert_eq!(a["db_epoch"], f.run("status")["db_epoch"]);
    f.settings(r#"{"graph":{"inputs":{"max_file_bytes":12}}}"#);
    let b = f.run("index");
    assert_ne!(a["db_epoch"], b["db_epoch"]);
    assert!(b["skipped"]["count"].as_u64().unwrap() > 0);
    f.put("another.md", "# Changed");
    f.settings("{}");
    let a2 = f.run("index");
    assert_eq!(a["db_epoch"], a2["db_epoch"]);
    assert_eq!(a2["files"], a["files"].as_u64().unwrap() + 1);
    let h = f
        .cmd("hook")
        .arg("SessionStart")
        .arg("--root")
        .arg(f.0.join("한글"))
        .output()
        .unwrap();
    assert!(h.status.success(), "{h:?}");
    let line = String::from_utf8(h.stdout).unwrap();
    assert!(line.is_ascii() && line.starts_with("provemap version ") && line.len() < 1000);
}
#[test]
fn both_protocols() {
    let f = Fixture::new();
    for modern in [false, true] {
        let mut s = Server::launch(&f, modern);
        let list = s.rpc("tools/list", json!({}));
        let tools = list["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1, "{list}");
        assert_eq!(tools[0]["name"], "explore");
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        // the limits a call is held to, and what the two fields for one's own edits are for
        let fields = &tools[0]["inputSchema"]["properties"];
        assert_eq!(fields["query"]["maxLength"], 256, "{list}");
        assert_eq!(fields["fresh_paths"]["maxItems"], 16, "{list}");
        assert_eq!(fields["wait_ms"]["maximum"], 2000, "{list}");
        for field in ["fresh_paths", "wait_ms"] {
            assert!(fields[field]["description"].is_string(), "{list}");
        }
        // the two facts of the spec, and no order
        assert_eq!(
            tools[0]["description"],
            "`users` and `impact` already include the text search for the name. An answer says when it is complete.",
            "{list}"
        );
        // without wait_ms the tool does not wait
        let said = fields["fresh_paths"]["description"].as_str().unwrap();
        assert!(said.contains("up to wait_ms"), "{said}");
        assert_eq!(f.ready()["languages"].as_array().unwrap().len(), 3);
        let a = s.explore(json!({"query":"target.md#start","view":"users"}));
        assert!(
            a.contains("\nguide.md\n  -  2  exact  [ok](target.md#start)\n"),
            "{a}"
        );
        let d = s.explore(json!({"query":"guide.md","view":"drift"}));
        assert!(
            d.contains("  file not found  [missing](absent.md)\n"),
            "{d}"
        );
        let h = s.explore(json!({"query":"hello","fresh_paths":["main.rs"],"wait_ms":500}));
        assert!(
            h.starts_with("explore hello  graph ") && h.contains("    1  pub fn hello() {}\n"),
            "{h}"
        );
        s.refuses("explore", json!({"query":"hello","view":"all"}));
        s.refuses("explore", json!({}));
        s.refuses("relations", json!({"target":"main.rs"}));
    }
}

/// A data, configuration or key file is answered by name and path: a client's own read rules do not bind this server.
#[test]
fn only_code_and_documents_are_quoted() {
    let f = Fixture::new();
    let files = [
        (".env", "TOKEN=PLACEHOLDER\n"),
        (".env.local", "TOKEN=PLACEHOLDER\n"),
        ("server.pem", "PLACEHOLDER\n"),
        ("credentials", "PLACEHOLDER\n"),
        ("settings.yaml", "token: PLACEHOLDER\n"),
        (
            "Cargo.toml",
            "# PLACEHOLDER\n[workspace] # PLACEHOLDER\n[package]\nname = \"x\"\n",
        ),
        ("terraform.tfvars", "token = \"PLACEHOLDER\"\n"),
        (
            ".mcp.json",
            r#"{"mcpServers": {"s": {"env": {"TOKEN": "PLACEHOLDER"}}}}"#,
        ),
        (
            "package.json",
            r#"{"name": "x", "scripts": {"a": "PLACEHOLDER"}}"#,
        ),
    ];
    for (path, text) in files {
        f.put(path, text);
    }
    assert_eq!(f.run("index")["index_state"], "ready");
    // the first line repeats the query; nothing below it may repeat what a file holds
    let below = |query: &str, view: &str| {
        let (_, a) = f.explore(query, view);
        a.split_once('\n').unwrap().1.to_owned()
    };
    for (path, _) in files {
        let a = below(path, "");
        assert!(a.contains(path), "{path}: {a}");
        for view in ["", "users", "outline"] {
            let a = below(path, view);
            assert!(!a.contains("PLACEHOLDER"), "{path} {view}: {a}");
        }
    }
    // names that the data files hold, as a key, a value or a definition
    for query in ["TOKEN", "PLACEHOLDER", "token", "x"] {
        for view in ["", "users", "impact"] {
            let a = below(query, view);
            assert!(!a.contains("PLACEHOLDER"), "{query} {view}: {a}");
        }
    }
    assert_eq!(
        below("TOKEN", ""),
        "data files: 3 lines in 3 files, not quoted\n"
    );
    for (path, view, quoted) in [
        ("main.rs", "outline", "pub fn hello() {}"),
        ("src.ts", "", "export function helloDoc() {}"),
        ("guide.md", "drift", "[missing](absent.md)"),
    ] {
        let a = below(path, view);
        assert!(a.contains(quoted), "{path}: {a}");
    }
}

#[test]
fn a_body_keeps_its_lines_and_shows_what_cannot_be_seen() {
    let f = Fixture::new();
    f.put(
        "main.rs",
        "pub fn hello() {\r\n\tlet _ = \"\u{202e}\";\r}\r\n",
    );
    f.run("index");
    let (_, a) = f.explore("hello", "");
    assert!(
        a.contains("    1  pub fn hello() {\n    2      let _ = \"\\u{202E}\";\n    3  }\n"),
        "{a}"
    );
}

#[test]
fn writer_handover() {
    let f = Fixture::new();
    let w = Server::launch(&f, false);
    let a = f.ready();
    let mut follower = Server::launch(&f, false);
    follower.explore(json!({"query":"hello"}));
    drop(w);
    let start = std::time::Instant::now();
    // The lease is taken over within 3 seconds: the writer is gone, so a sweep that ended since is the follower's. The
    // command line holds no lease, and this is what its status shows of one.
    loop {
        let status = f.run("status");
        let age = status["last_sweep_age_ms"].as_u64().unwrap();
        if u128::from(age) < start.elapsed().as_millis() {
            break;
        }
        assert!(
            start.elapsed() <= Duration::from_secs(3),
            "lease takeover exceeded 3 seconds: {status}"
        );
        thread::sleep(Duration::from_millis(25));
    }
    // and a file saved since is answered within 5 seconds of the writer going
    f.put("saved.ts", "export function newlySaved() {}");
    loop {
        let answer = follower
            .explore(json!({"query":"newlySaved","fresh_paths":["saved.ts"],"wait_ms":2000}));
        if answer.contains("\nnewlySaved  function  saved.ts:1\n") {
            break;
        }
        assert!(start.elapsed() <= Duration::from_secs(5), "{answer}");
        thread::sleep(Duration::from_millis(25));
    }
    assert!(start.elapsed() <= Duration::from_secs(5), "too late");
    assert_eq!(f.run("status")["db_epoch"], a["db_epoch"]);
}

/// Every pass queues `.git/HEAD`, so that one that never finishes hashes every file at the next: the answer is not
/// current while it is there, but no file of that name changed.
#[test]
fn a_running_check_is_not_a_changed_file() {
    use provemap_engine::store::Writer;
    let f = Fixture::new();
    assert_eq!(f.run("index")["index_state"], "ready");
    let data = holds(&f.0.join("local"), "graph.db").expect("a graph");
    for (queued, named) in [
        (vec![".git/HEAD"], vec![]),
        (vec![".git/HEAD", "main.rs"], vec!["main.rs"]),
    ] {
        let queued: Vec<String> = queued.into_iter().map(String::from).collect();
        let mut writer = Writer::open(&data).unwrap().unwrap();
        writer.set_queue(&queued).unwrap();
        drop(writer);
        let status = f.run("status");
        assert_eq!(status["index_state"], "building", "{status}");
        let pending = json!({"count": named.len(), "files": named});
        assert_eq!(status["pending"], pending, "{status}");
        let hook = f
            .cmd("hook")
            .arg("SessionStart")
            .arg("--root")
            .arg(f.0.join("한글"))
            .output()
            .unwrap();
        let line = String::from_utf8(hook.stdout).unwrap();
        let said = format!(" building pending {} tool explore", named.len());
        assert!(line.trim_end().ends_with(&said), "{line}");
    }
}

/// The directory below `dir` that holds a file of this name.
fn holds(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
    if dir.join(name).is_file() {
        return Some(dir.to_path_buf());
    }
    fs::read_dir(dir)
        .ok()?
        .filter_map(|e| holds(&e.ok()?.path(), name))
        .next()
}

#[test]
fn freshness_and_limits() {
    let f = Fixture::new();
    let mut s = Server::launch(&f, false);
    f.ready();
    for args in [
        json!({"query":"abc","fresh_paths":vec!["x";17]}),
        json!({"query":"q".repeat(257)}),
        json!({"query":" "}),
        json!({"query":"q","budget_tokens":100}),
        json!({"query":"q","cursor":"1.0"}),
    ] {
        s.refuses("explore", args);
    }
    // a longer wait than there is, is the longest one
    s.explore(json!({"query":"hello","wait_ms":999_999}));
    f.put("main.rs", "pub fn hello() { /* \u{202e} */ }");
    let after = s.explore(json!({"query":"hello","fresh_paths":["main.rs"],"wait_ms":2000}));
    assert!(after.contains(", current\n"), "{after}");
    assert!(
        after.contains("\\u{202E}") && !after.contains('\u{202e}'),
        "{after}"
    );
}

#[test]
fn invisible_characters_of_a_path_are_shown_escaped() {
    let f = Fixture::new();
    f.put("a\u{200b}b.md", "# Name\n[missing](missing.md)\n");
    f.put("ref.md", "[other](a\u{200b}b.md#name)\n");
    f.run("index");
    for (query, view) in [("a\u{200b}b.md", "drift"), ("a\u{200b}b.md#name", "users")] {
        let (_, a) = f.explore(query, view);
        assert!(
            a.contains("\\u{200B}b.md") && !a.contains('\u{200b}'),
            "{a}"
        );
    }
}

#[test]
fn settings_origin_and_root_refusals() {
    let f = Fixture::new();
    let project = f.0.join("한글");
    let sentinel = "PRIVATE-INVALID-INPUT";
    f.settings(sentinel);
    let o = f.cmd("index").output().unwrap();
    assert!(!o.status.success());
    assert!(!String::from_utf8_lossy(&o.stderr).contains(sentinel));
    f.settings(&" ".repeat(65537));
    assert!(!f.cmd("index").output().unwrap().status.success());
    f.settings("{}");
    for dir in [project.clone(), project.join("outside")] {
        assert!(
            !f.cmd("index")
                .env("PROVEMAP_HOME", dir)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(
        !f.cmd("index")
            .env("USERPROFILE", &project)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !f.cmd("index")
            .current_dir(&f.0)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !f.cmd("index")
            .args(["--root", "C:\\"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!f.0.join("local/provemap").exists());
    let out = f.cmd("host-config").arg("codex").output().unwrap();
    assert!(out.status.success());
    let result = String::from_utf8(out.stdout).unwrap();
    let (config, hooks) = result.split_once("# hooks.json").unwrap();
    assert!(config.contains("[mcp_servers.provemap]"));
    let v: Value = serde_json::from_str(hooks).unwrap();
    assert!(
        v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("hook UserPromptSubmit")
    );
}

#[test]
fn full_rebuild_and_contention() {
    let f = Fixture::new();
    let first = f.run("index");
    let out = f.cmd("index").arg("--full").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let rebuilt: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_ne!(first["db_epoch"], rebuilt["db_epoch"]);
    let _writer = Server::launch(&f, false);
    let active = f.ready();
    let busy = f.cmd("index").output().unwrap();
    assert_eq!(busy.status.code(), Some(3));
    let status: Value = serde_json::from_slice(&busy.stdout).unwrap();
    assert_eq!(status["db_epoch"], active["db_epoch"]);
}

#[test]
fn settings_diagnostics_and_line_numbers() {
    let f = Fixture::new();
    for (setting, expected) in [
        (r#"{"answers":{"max_depth":-1}}"#, "max_depth"),
        (r#"{"answers":{"max_depth":1.5}}"#, "max_depth"),
        (
            r#"{"answers":{"max_depth":9999999999999999999999}}"#,
            "max_depth",
        ),
        (r#"{"answers":{"max_depth":4}}"#, "max_depth"),
        (
            r#"{"answers":{"max_depth":1,"max_depth":2}}"#,
            "duplicate key max_depth",
        ),
        (r#"{"PRIVATE-FIELD":4}"#, "unknown key"),
    ] {
        f.settings(setting);
        let err = f
            .cmd("index")
            .env_remove("PROVEMAP_INDEX_DIAGNOSTICS")
            .output()
            .unwrap();
        assert!(!err.status.success());
        let text = String::from_utf8(err.stderr).unwrap();
        assert!(
            text.contains(expected) && !text.contains("PRIVATE-FIELD"),
            "{text}"
        );
        #[cfg(feature = "index-diagnostics")]
        {
            let traced = f
                .cmd("index")
                .env("PROVEMAP_INDEX_DIAGNOSTICS", "1")
                .output()
                .unwrap();
            assert_eq!(traced.status.code(), err.status.code());
            let traced = String::from_utf8(traced.stderr).unwrap();
            assert_eq!(traced.lines().next(), text.lines().next());
            assert!(!traced.contains("PRIVATE-FIELD"));
        }
    }
    f.settings("{}");
    assert_eq!(f.run("index")["ignored_settings"], json!([]));
    // the `answers` group loads, changes nothing, and `status` says so
    f.settings(r#"{"answers":{"default_tokens":1,"max_wait_ms":1}}"#);
    f.put("main.rs", "\r\n\rpub fn sample() {}\n");
    assert_eq!(f.run("index")["ignored_settings"], json!(["answers"]));
    let (_, a) = f.explore("sample", "");
    assert!(
        a.contains("\nsample  fn  main.rs:3\n    3  pub fn sample() {}\n"),
        "{a}"
    );
}

/// Tier 1 (docs/changes/0002-multilang/tier1-adapter.md §2): Python through the product binary.
#[test]
fn python_tier1_through_the_product_binary() {
    let f = Fixture::new();
    let python = [
        (
            "app/shapes.py",
            include_str!("../../provemap-engine/tests/fixtures/python/app/shapes.py"),
        ),
        (
            "app/legacy.py",
            include_str!("../../provemap-engine/tests/fixtures/python/app/legacy.py"),
        ),
        (
            "app/main.py",
            include_str!("../../provemap-engine/tests/fixtures/python/app/main.py"),
        ),
        (
            "app/그래프.py",
            include_str!("../../provemap-engine/tests/fixtures/python/app/그래프.py"),
        ),
        (
            "app/broken.py",
            include_str!("../../provemap-engine/tests/fixtures/python/app/broken.py"),
        ),
    ];
    fs::create_dir(f.0.join("한글/app")).unwrap();
    for (p, t) in python {
        f.put(p, t);
    }
    let mut s = Server::launch(&f, false);
    let status = f.ready();
    let py = language(&status, "python");
    assert_eq!(
        (&py["kind"], &py["tier"], &py["files"]),
        (&json!("programming"), &json!(1), &json!(5)),
        "{status}"
    );
    let area = s.explore(json!({"query":"area"}));
    for line in [
        "\nShape.area  method  app/shapes.py:4\n",
        "\nCircle.area  method  app/shapes.py:11\n",
    ] {
        assert!(area.contains(line), "{area}");
    }
    let users = s.explore(json!({"query":"area","view":"users"}));
    assert!(
        users.contains("\n0 definitions, 0 lines")
            && users.contains("  possible, unknown receiver  app/main.py:5  c.area()\n"),
        "{users}"
    );
    let class = s.explore(json!({"query":"Circle","view":"users"}));
    assert!(
        class.contains("  possible, not proven  app/main.py:4  c = Circle()\n"),
        "{class}"
    );
    let describe = json!({"query":"Shape.describe","view":"uses"});
    let before = s.explore(describe.clone());
    assert_eq!(
        row_of(&before, "helper"),
        "  helper  8  possible  ->?2  return helper(self.area())"
    );
    // the deletion of the twin changes the answer
    let mut fresh = describe.clone();
    fresh["wait_ms"] = json!(2000);
    fresh["fresh_paths"] = json!(["app/legacy.py"]);
    fs::remove_file(f.0.join("한글/app/legacy.py")).unwrap();
    let after = s.explore(fresh.clone());
    assert_eq!(
        row_of(&after, "helper"),
        "  helper  8  possible  ->app/shapes.py:14  return helper(self.area())",
        "{after}"
    );
    assert_eq!(language(&f.run("status"), "python")["files"], 4);
    // the rename of §2, from the base tree (legacy.py restored): the helper site targets legacy only, the inner site keeps its short name
    f.put("app/legacy.py", python[1].1);
    f.put(
        "app/shapes.py",
        &python[0].1.replacen("def helper(x):", "def helper2(x):", 1),
    );
    fresh["fresh_paths"] = json!(["app/legacy.py", "app/shapes.py"]);
    let renamed = s.explore(fresh);
    assert_eq!(
        row_of(&renamed, "helper"),
        "  helper  8  possible  ->app/legacy.py:1  return helper(self.area())",
        "{renamed}"
    );
    let inner = s.explore(json!({"query":"helper2","view":"uses"}));
    assert!(row_of(&inner, "inner").contains("  possible  "), "{inner}");
    nothing_is_proven(&f, &["area", "helper", "helper2", "Circle", "run", "inner"]);
}

/// The status of one language.
fn language(status: &Value, name: &str) -> Value {
    let mut all = status["languages"].as_array().unwrap().iter();
    all.find(|l| l["language"] == name).unwrap().clone()
}

/// The row of a name in an answer.
fn row_of<'a>(answer: &'a str, name: &str) -> &'a str {
    let start = format!("  {name}  ");
    answer
        .lines()
        .find(|l| l.starts_with(&start))
        .expect(answer)
}

/// A Tier 1 language proves no link: no edge of the repository is resolved but the one of `guide.md`, and no answer
/// about these names shows one.
fn nothing_is_proven(f: &Fixture, names: &[&str]) {
    let status = f.run("status");
    assert_eq!(status["edge_counts"]["resolved"], 1, "{status}");
    for query in names {
        for view in ["", "users", "impact", "uses"] {
            let (_, a) = f.explore(query, view);
            assert!(
                !a.contains("  exact") && !a.contains("  scoped"),
                "{query} {view}: {a}"
            );
        }
    }
}

/// Tier 1 (docs/changes/0002-multilang/tier1-adapter.md §3): Go and Java through the product binary. Each fixture is
/// installed whole, then queried and edited.
fn tier1_files_through_the_product_binary(
    name: &str,
    files: &[(&str, &str)],
    method: &str,
    methods: [&str; 2],
    class: (&str, [&str; 2]),
    twin: (&str, &str),
) {
    let f = Fixture::new();
    for (p, _) in files {
        if let Some((dir, _)) = p.rsplit_once('/') {
            fs::create_dir_all(f.0.join("한글").join(dir)).unwrap();
        }
    }
    for (p, t) in files {
        f.put(p, t);
    }
    let mut s = Server::launch(&f, false);
    let status = f.ready();
    let row = language(&status, name);
    assert_eq!(
        (&row["kind"], &row["tier"], &row["files"]),
        (&json!("programming"), &json!(1), &json!(files.len())),
        "{status}"
    );
    let found = s.explore(json!({"query":method}));
    for line in methods {
        assert!(found.contains(&format!("\n{line}\n")), "{found}");
    }
    let users = s.explore(json!({"query":method,"view":"users"}));
    assert!(users.contains("\n0 definitions, 0 lines"), "{users}");
    let (class, places) = class;
    let answer = s.explore(json!({"query":class,"view":"users"}));
    for place in places {
        assert!(
            answer.contains(&format!("  possible, not proven  {place}  ")),
            "{answer}"
        );
    }
    // the number of targets of the `helper` row in what the caller uses
    let targets = |answer: &str| {
        let row = row_of(answer, "helper");
        assert!(row.contains("  possible  "), "{row}");
        let target = row.split("  ").find_map(|c| c.strip_prefix("->"));
        target
            .expect(row)
            .strip_prefix('?')
            .map_or(1, |n| n.parse::<usize>().unwrap())
    };
    let (twin_path, caller) = twin;
    let mut uses = json!({"query":caller,"view":"uses"});
    let before = targets(&s.explore(uses.clone()));
    assert!(before >= 2, "{before}");
    // the deletion of the twin changes the answer
    fs::remove_file(f.0.join("한글").join(twin_path)).unwrap();
    uses["fresh_paths"] = json!([twin_path]);
    uses["wait_ms"] = json!(2000);
    let after = s.explore(uses);
    assert!(targets(&after) < before, "{after}");
    assert_eq!(language(&f.run("status"), name)["files"], files.len() - 1);
    nothing_is_proven(&f, &[method, "helper", class, "run"]);
}

#[test]
fn go_tier1_through_the_product_binary() {
    tier1_files_through_the_product_binary(
        "go",
        &[
            (
                "app/shapes.go",
                include_str!("../../provemap-engine/tests/fixtures/go/app/shapes.go"),
            ),
            (
                "app/legacy.go",
                include_str!("../../provemap-engine/tests/fixtures/go/app/legacy.go"),
            ),
            (
                "app/main.go",
                include_str!("../../provemap-engine/tests/fixtures/go/app/main.go"),
            ),
            (
                "app/그래프.go",
                include_str!("../../provemap-engine/tests/fixtures/go/app/그래프.go"),
            ),
            (
                "app/broken.go",
                include_str!("../../provemap-engine/tests/fixtures/go/app/broken.go"),
            ),
        ],
        "Area",
        [
            "Circle.Area  method  app/shapes.go:17",
            "Square.Area  method  app/shapes.go:21",
        ],
        ("Circle", ["app/shapes.go:17", "app/shapes.go:23"]),
        ("app/legacy.go", "Circle.Describe"),
    );
}

#[test]
fn java_tier1_through_the_product_binary() {
    tier1_files_through_the_product_binary(
        "java",
        &[
            (
                "app/Shape.java",
                include_str!("../../provemap-engine/tests/fixtures/java/app/Shape.java"),
            ),
            (
                "app/Circle.java",
                include_str!("../../provemap-engine/tests/fixtures/java/app/Circle.java"),
            ),
            (
                "app/Util.java",
                include_str!("../../provemap-engine/tests/fixtures/java/app/Util.java"),
            ),
            (
                "other/Legacy.java",
                include_str!("../../provemap-engine/tests/fixtures/java/other/Legacy.java"),
            ),
            (
                "app/Main.java",
                include_str!("../../provemap-engine/tests/fixtures/java/app/Main.java"),
            ),
            (
                "app/그래프.java",
                include_str!("../../provemap-engine/tests/fixtures/java/app/그래프.java"),
            ),
            (
                "app/Broken.java",
                include_str!("../../provemap-engine/tests/fixtures/java/app/Broken.java"),
            ),
        ],
        "area",
        [
            "Circle.area  method  app/Circle.java:4",
            "Shape.area  method  app/Shape.java:4",
        ],
        ("Circle", ["app/Main.java:5", "app/Main.java:8"]),
        ("other/Legacy.java", "app.Circle.describe"),
    );
}

#[test]
fn explore_path_keeps_open_what_runs_outside_the_text_it_walks() {
    let f = Fixture::new();
    f.files(&[
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"a\", \"b\"]\n",
        ),
        (
            "a/Cargo.toml",
            "[package]\nname = \"a-lib\"\nedition = \"2021\"\n",
        ),
        (
            "a/src/lib.rs",
            "pub fn goal() {}\npub fn validate(x: i32) -> bool { x > 0 }\n\
             macro_rules! check { ($e:expr) => { validate($e) }; }\n\
             #[macro_export]\nmacro_rules! shared { () => { $crate::goal() }; }\n\
             pub trait T { fn f(&self) {} }\npub struct S;\nimpl T for S { fn f(&self) { goal() } }\n\
             pub trait U { fn u(&self); }\nimpl U for S { fn u(&self) { goal() } }\n\
             pub fn by_macro(x: i32) -> bool { check!(x) }\n\
             pub fn by_default<X: T>(x: X) { T::f(&x) }\n\
             pub fn by_declared(s: S) { U::u(&s) }\n\
             pub fn quiet(v: [u8; 1]) { /* )( */ println!(\"{} )( ](\", v[0]); Vec::<u8>::new(); }\n",
        ),
        (
            "b/Cargo.toml",
            "[package]\nname = \"b\"\nedition = \"2021\"\n[dependencies]\na-lib = { path = \"../a\" }\n\
             ff.package = \"a-lib\"\nff.path = \"../a\"\n",
        ),
        (
            "b/src/lib.rs",
            "use a_lib::{goal, shared};\nmacro_rules! cross { () => { a_lib::goal() }; }\n\
             pub fn by_cross() { cross!(); }\npub fn by_export() { a_lib::shared!(); }\n\
             pub fn by_import() { shared!(); }\npub fn by_value() -> fn() { goal }\n\
             pub fn by_dotted() { ff::goal(); }\n",
        ),
        (
            "web/a.ts",
            "import { make } from \"lib\";\nexport function goal() {}\n\
             export interface I { m(): void }\nexport const impl = { m() { goal(); } };\n\
             export function byInterface(x: I) { x.m(); }\n\
             declare function helper(): void;\nexport function byDeclared() { helper(); }\n\
             export function o(a: string): void;\nexport function o(a: any) { goal(); }\n\
             export function byOverload() { o(\"\"); }\n\
             let held: () => void;\nexport function set() { held = goal; }\nexport function byVariable() { held(); }\n\
             const made = make();\nexport function byMade() { made(); }\n\
             export class Built { constructor() { goal(); } }\nexport function byNew() { new Built(); }\n\
             export class Base { constructor() { goal(); } }\nexport class Child extends Base {}\n\
             export function bySuper() { new Child(); }\n\
             export class Fields { x = goal(); }\nexport function byInitializer() { new Fields(); }\n\
             export class Statics { static x = goal(); }\nexport function byStatic() { new Statics(); }\n\
             const arrow = () => {};\nexport function byArrow() { arrow(); const s = \")(\"; /* ]( */ }\n",
        ),
        (
            "web/b.tsx",
            "export function byMarkup(p: { n: number }) { return <>{p.n > 0 ? <b {...p}>x</b> : null}</>; }\n",
        ),
        (
            "gen/a.go",
            "package gen\nfunc last() {}\nfunc generic[T any](s []T) {}\n",
        ),
        (
            "java/A.java",
            "class A {\n  static void done() {}\n  static class B { B() { done(); } }\n  static class C extends B {}\n\
             \x20 static void byNew() { new B(); }\n  static void bySuper() { new C(); }\n\
             \x20 static int cast(long x) { return (int)(x); }\n}\n",
        ),
    ]);
    f.run("index");
    for (query, reason) in [
        ("by_macro -> validate", "macro"),
        ("by_default -> a/src/lib.rs:goal", "dispatch"),
        ("by_declared -> a/src/lib.rs:goal", "dispatch"),
        ("check -> validate", "macro"),
        ("by_cross -> a/src/lib.rs:goal", "macro"),
        ("by_export -> a/src/lib.rs:goal", "macro"),
        ("by_import -> a/src/lib.rs:goal", "macro"),
        ("by_value -> a/src/lib.rs:goal", "external"),
        ("by_dotted -> a/src/lib.rs:goal", "external"),
        ("byInterface -> web/a.ts:goal", ""),
        ("byDeclared -> web/a.ts:goal", "no body"),
        ("byOverload -> web/a.ts:goal", "no body"),
        ("byVariable -> web/a.ts:goal", "callback"),
        ("byMade -> web/a.ts:goal", "callback"),
    ] {
        let (_, path) = f.explore(query, "path");
        let open = format!("\n  text, {reason}");
        assert!(path.contains(&open), "{query}: {path}");
    }
    for query in [
        "byNew -> web/a.ts:goal",
        "bySuper -> web/a.ts:goal",
        "byInitializer -> web/a.ts:goal",
        "Built -> web/a.ts:goal",
        "byNew -> done",
        "bySuper -> done",
    ] {
        let query = query.replace("byNew -> done", "java/A.java:byNew -> done");
        let query = query.replace("bySuper -> done", "java/A.java:bySuper -> done");
        let (_, path) = f.explore(&query, "path");
        assert!(path.contains("\nroute 1 of "), "{query}: {path}");
    }
    for query in [
        "quiet -> a/src/lib.rs:goal",
        "byMarkup -> web/a.ts:goal",
        "generic -> last",
        "byStatic -> web/a.ts:goal",
        "byArrow -> web/a.ts:goal",
        "cast -> done",
    ] {
        let (_, path) = f.explore(query, "path");
        assert!(path.contains("\nno linked path from "), "{query}: {path}");
        assert!(!path.contains("open end"), "{query}: {path}");
    }
}

#[test]
fn explore_impact_looks_through_no_more_of_the_programs_past_the_cap_than_its_bound() {
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        (
            "src/mid.ts",
            "import { target } from \"./t\";\nexport function mid() {\n  target();\n}\n",
        ),
    ]);
    // 65 MiB each, past the size cap, and 130 MiB together
    let big = "// filler\n".repeat((65 << 20) / 10);
    f.files(&[("gen/a.c", &big), ("gen/b.c", &big)]);
    f.run("index");
    let (_, impact) = f.explore("target", "impact");
    assert!(
        impact.contains("\nno linked user, and not every file was read: 1: mid\n"),
        "{impact}"
    );
}

/// What is past the cap is read under one bound for an answer, a file the index has not taken in like one it recorded.
#[test]
fn explore_users_reads_no_more_of_the_files_past_the_cap_than_its_bound() {
    let f = Fixture::new();
    f.files(&[("a.ts", "export function goal() {}\n")]);
    f.run("index");
    // 27 MiB each: four fit the bound of 128 MiB together and the fifth does not
    let big = ("x".repeat(1022) + "\n\n").repeat(27 << 10) + "`goal`\n";
    for name in ["a.md", "b.md", "c.md", "d.md", "e.md"] {
        f.files(&[(name, &big)]);
    }
    for indexed in [false, true] {
        if indexed {
            f.run("index");
        }
        let (_, users) = f.explore("goal", "users");
        for name in ["a.md", "b.md", "c.md", "d.md"] {
            assert!(users.contains(&format!("{name}:")), "{indexed}: {users}");
        }
        assert!(!users.contains("e.md:"), "{indexed}: {users}");
        assert!(users.contains("not read (too_large)"), "{indexed}: {users}");
        assert!(users.contains("\nNOT complete"), "{indexed}: {users}");
    }
}

/// Without a view, the definitions listed say which of them uses which, and what reaches them through their users.
#[test]
fn explore_without_a_view_links_its_definitions_and_counts_what_reaches_them() {
    let f = Fixture::new();
    f.files(&[
        ("a.ts", "export function save() {}\n"),
        (
            "b.ts",
            "import { save as write } from \"./a\";\nexport function save() { write(); }\n",
        ),
        (
            "c.ts",
            "import { save } from \"./b\";\nexport function job() { save(); }\n",
        ),
        (
            "d.ts",
            "import { job } from \"./c\";\nexport function boot() { job(); }\n",
        ),
        (
            "tests/a.test.ts",
            "import { job } from \"../c\";\nfunction checks() { job(); }\n",
        ),
        (
            "e.ts",
            "export function lone() {}\nexport function calls_lone() { lone(); }\n",
        ),
        ("f.ts", "export function twin() {}\n"),
        ("g.ts", "export function twin() {}\n"),
    ]);
    f.run("index");
    let (code, save) = f.explore("save", "");
    assert_eq!(code, 3, "{save}");
    // of two definitions of one name the row says which it leads to
    let blocks = "\nlinks among them:\n  save -> save  b.ts:2  exact  ->a.ts:1\n\
                  reached through them: 2 definitions, 1 of them in tests\n  \
                  tests/a.test.ts  1 definition\n  d.ts  1 definition\nusers: ";
    assert!(save.contains(blocks), "{save}");
    // one definition has no links among it; a user that nothing uses reaches nothing further
    let (_, lone) = f.explore("lone", "");
    assert!(
        !lone.contains("links among") && !lone.contains("no link among"),
        "{lone}"
    );
    assert!(
        lone.contains("\nreached through them: 0 definitions by proven links\n"),
        "{lone}"
    );
    // two definitions that do not use one another, and no user
    let (_, twin) = f.explore("twin", "");
    assert!(twin.contains("\nno link among them\n"), "{twin}");
    assert!(!twin.contains("reached through"), "{twin}");
    // of a words answer: the links, and under each list of users what reaches it
    let (_, words) = f.explore("which job does the save", "");
    assert!(words.contains("\nlinks among them:\n"), "{words}");
    assert!(words.contains("  job -> save  c.ts:2  exact"), "{words}");
    assert!(
        words.contains("\nreached through them: 2 definitions, 1 of them in tests\n"),
        "{words}"
    );
    // where the index is behind the files, what says there is nothing does not stand bare
    f.files(&[("added.ts", "export function added() {}\n")]);
    let (_, behind) = f.explore("lone", "");
    let qualified = "\nreached through them: 0 definitions by proven links\n\
                     NOT complete, the index is behind the files\n";
    assert!(behind.contains(qualified), "{behind}");
}

impl Fixture {
    /// Writes files of the repository, with the directories they are in.
    fn files(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.0.join("한글").join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }
    /// `explore` on the built index: its exit code and the lines of the answer.
    fn explore(&self, query: &str, view: &str) -> (i32, String) {
        let mut command = self.cmd("explore");
        command.arg(query);
        // an empty view asks without one
        if !view.is_empty() {
            command.args(["--view", view]);
        }
        let output = command.output().unwrap();
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }
}

/// A crate in which `outer` uses `middle`, which uses `target`, as a test does.
const CHAIN: [(&str, &str); 4] = [
    (
        "Cargo.toml",
        "[package]\nname = \"chain\"\nedition = \"2024\"\n",
    ),
    (
        "src/lib.rs",
        "pub mod a;\npub mod b;\npub struct Twice;\npub fn target_of_two() {}\n",
    ),
    (
        "src/a.rs",
        "pub fn target() {}\npub struct Twice;\npub fn outer() {\n    crate::b::middle();\n}\n",
    ),
    (
        "src/b.rs",
        "use crate::a::target;\npub fn middle() {\n    target();\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn checks() {\n        crate::a::target();\n    }\n}\n",
    ),
];

#[test]
fn explore_lists_the_linked_uses_and_their_users() {
    let f = Fixture::new();
    f.files(&CHAIN);
    f.run("index");
    let (code, users) = f.explore("target", "users");
    assert_eq!(code, 0, "{users}");
    let lines: Vec<_> = users.lines().collect();
    assert!(
        lines[0].starts_with("explore target view=users  graph ")
            && lines[0].ends_with(", current"),
        "{users}"
    );
    for line in [
        "target  fn  src/a.rs:1",
        "src/b.rs",
        "  middle  3  exact  target();",
        "  checks  9  exact  crate::a::target();",
        "  -  1  import",
        "2 definitions, 2 lines, 1 of them in tests",
        // the links alone never say that nothing is left out
        "complete by name",
    ] {
        assert!(lines.contains(&line), "{line}: {users}");
    }
    assert_eq!(f.explore(" target\n", "users"), (0, users.clone()));
    let (code, impact) = f.explore("target", "impact");
    assert_eq!(code, 0, "{impact}");
    assert!(
        impact.contains("indirect users:\nsrc/a.rs\n  outer  3  exact  via middle\n"),
        "{impact}"
    );
    let (code, several) = f.explore("Twice", "users");
    assert_eq!(code, 3, "{several}");
    assert!(
        several.contains("Twice  struct  src/a.rs:2\n")
            && several.contains("Twice  struct  src/lib.rs:3\n"),
        "{several}"
    );
    // a document names the word in a link, so it is not nothing
    let (code, named) = f.explore("absent", "users");
    assert_eq!(code, 0, "{named}");
    assert!(
        named.contains("\nno definition of absent; lines that contain it:\nguide.md\n"),
        "{named}"
    );
    let (code, nothing) = f.explore("nowhere_at_all", "users");
    assert_eq!(code, 4, "{nothing}");
    assert!(
        nothing.ends_with("nothing matches nowhere_at_all; try rg\n"),
        "{nothing}"
    );
    let (_, quoted) = f.explore("a\"b", "users");
    assert!(
        quoted.starts_with("explore \"a\\\"b\" view=users  graph "),
        "{quoted}"
    );
}

#[test]
fn explore_gives_no_stored_link_of_a_file_that_changed() {
    let f = Fixture::new();
    f.files(&CHAIN);
    f.run("index");
    f.files(&[("src/b.rs", &format!("// moved down\n{}", CHAIN[3].1))]);
    let (_, users) = f.explore("target", "users");
    let lines: Vec<_> = users.lines().collect();
    assert!(lines[0].ends_with(", stale"), "{users}");
    assert!(
        lines.contains(&"changed since indexed: src/b.rs"),
        "{users}"
    );
    assert!(!users.contains("exact"), "{users}");
}

/// Each way a name is used that the links alone would miss, one name per way.
const WAYS: [(&str, &str); 9] = [
    (
        "ts/m.ts",
        "export function aliased() {}\nexport function lazy() {}\nexport function twice() {}\nexport function outside() {}\nexport function clean() {}\nexport function chained() {}\nexport function broken_use() {}\nexport function many() {}\nexport function by_c() {}\n",
    ),
    (
        "ts/barrel.ts",
        "export { chained as again } from \"./m\";\n",
    ),
    (
        "ts/alias.ts",
        "import { aliased as other } from \"./m\";\nimport { again } from \"./barrel\";\nexport function renamed() {\n    other();\n    again();\n}\n",
    ),
    (
        "ts/dyn.ts",
        "export async function load() {\n    const { lazy } = await import(\"./m\");\n    lazy();\n}\n",
    ),
    (
        "ts/two.ts",
        "import { twice, clean } from \"./m\";\nexport function both() {\n    twice(); twice();\n}\nexport function mixed(x: any) {\n    twice(); x.twice();\n}\n// clean() is only named here\nexport const text = \"clean\";\nexport function use() {\n    clean();\n}\n",
    ),
    (
        "ts/ext.ts",
        "import { outside } from \"a-package\";\noutside();\n",
    ),
    ("ts/bad.ts", "export function half( {\n    broken_use();\n"),
    ("tool.c", "int main(void) { by_c(); }\n"),
    ("data.json", "{\"clean\": 1}\n"),
];

#[test]
fn explore_says_complete_only_when_every_line_is_accounted_for() {
    let f = Fixture::new();
    f.files(&WAYS);
    f.run("index");
    let users = |name: &str| f.explore(name, "users").1;
    let open = |answer: &str| answer.contains("\nNOT complete, ");

    // a comment, a string and a data file only name it
    let clean = users("clean");
    assert!(clean.contains("\ncomplete by name\n"), "{clean}");
    assert!(clean.contains("\n  use  11  exact  clean();\n"), "{clean}");
    assert!(
        clean.contains("\n  comment  ts/two.ts:8\n  string  ts/two.ts:9\n"),
        "{clean}"
    );
    assert!(
        clean.ends_with("\ndata files: 1 line in 1 file, not quoted\n"),
        "{clean}"
    );

    // proven renamings are uses, and a note says what they stand for
    let aliased = users("aliased");
    assert!(
        aliased.contains("\nother is an alias of aliased (ts/alias.ts:1)\n"),
        "{aliased}"
    );
    assert!(
        aliased.contains("\n  renamed  4  exact  other();\n"),
        "{aliased}"
    );
    let chained = users("chained");
    assert!(
        chained.contains("\n  renamed  5  exact  again();\n"),
        "{chained}"
    );

    // a name taken out of a dynamic import is a local, and may be what is asked about
    let lazy = users("lazy");
    assert!(
        open(&lazy) && lazy.contains("text, bound by import()  ts/dyn.ts:3  lazy();"),
        "{lazy}"
    );

    // a line with two uses is one line; an unproven one of them is open
    let twice = users("twice");
    let lines: Vec<_> = twice.lines().collect();
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("  both  3  "))
            .count(),
        1,
        "{twice}"
    );
    assert!(
        twice
            .contains("\n2 definitions, 2 lines, 0 of them in tests\nNOT complete, 1 line open:\n"),
        "{twice}"
    );
    assert!(
        twice.contains("ts/two.ts:6  twice(); x.twice();"),
        "{twice}"
    );

    // an external import proves no other definition; unparsed and unindexed text stays open
    for (name, open_line) in [
        ("outside", "ts/ext.ts:2  outside();"),
        ("broken_use", "ts/bad.ts:2  broken_use();"),
    ] {
        let answer = users(name);
        assert!(open(&answer) && answer.contains(open_line), "{answer}");
    }
    let by_c = users("by_c");
    assert!(
        open(&by_c) && by_c.contains("\nnot read (language not indexed): tool.c\n"),
        "{by_c}"
    );
    assert!(!by_c.contains("int main"), "{by_c}");

    // without source lines every place is still shown; once one is left out the answer is not complete
    for (count, complete) in [(300, true), (1500, false)] {
        let calls = "    many();\n".repeat(count);
        let text =
            format!("import {{ many }} from \"./m\";\nexport function often() {{\n{calls}}}\n");
        f.files(&[("ts/many.ts", &text)]);
        f.run("index");
        let many = users("many");
        assert!(many.chars().count() <= 4000, "{}", many.chars().count());
        assert!(
            many.contains(&format!(
                "\n1 definition, {count} lines, 0 of them in tests\n"
            )),
            "{many}"
        );
        assert!(many.contains("\ncut: dropped source lines"), "{many}");
        assert_eq!(many.contains("complete by name"), complete, "{many}");
        assert_eq!(
            many.contains(&format!(",{}  exact\n", count + 2)),
            complete,
            "{many}"
        );
    }

    // test lines given as a count are among the omitted
    let calls = "    many();\n".repeat(1500);
    let text = format!("import {{ many }} from \"../m\";\nexport function often() {{\n{calls}}}\n");
    f.files(&[
        ("ts/many.ts", "export const none = 1;\n"),
        ("ts/tests/many.test.ts", &text),
    ]);
    f.run("index");
    let many = users("many");
    assert!(
        many.contains("\ntest lines, exact:\n  ts/tests/many.test.ts  1500 lines\n"),
        "{many}"
    );
    assert!(
        many.contains("\nomitted 1500 uses, ") && !many.contains("complete by name"),
        "{many}"
    );

    // what is new since the index is searched, and the answer says it is not current
    f.files(&[("ts/new.ts", "import { clean } from \"./m\";\nclean();\n")]);
    let clean = users("clean");
    assert!(
        clean.lines().next().unwrap().ends_with(", stale"),
        "{clean}"
    );
    assert!(
        open(&clean) && clean.contains("text, changed since indexed  ts/new.ts:2  clean();"),
        "{clean}"
    );
    assert!(
        clean.contains("\nchanged since indexed: ts/new.ts\n"),
        "{clean}"
    );
    // a file that cannot be read may hold a use
    fs::write(f.0.join("한글").join("ts/latin.ts"), b"// caf\xe9\n").unwrap();
    let aliased = users("aliased");
    assert!(
        open(&aliased) && aliased.contains("\nnot read (unsupported_encoding): ts/latin.ts\n"),
        "{aliased}"
    );
}

/// Counting the lines of tests can lengthen an answer, since a file that is only counted brings its note back. The step
/// that lists them by number is then the one that fits, and nothing after it is cut.
#[test]
fn explore_keeps_the_numbers_of_test_lines_where_counting_them_is_longer() {
    let f = Fixture::new();
    let callers: String = (0..710)
        .map(|i| format!("export function c{i}() {{\n  target();\n}}\n"))
        .collect();
    let code = format!("export function target() {{}}\n{callers}");
    let tests: Vec<String> = (0..5)
        .map(|i| {
            format!("__tests__/the-lines-of-this-file-are-listed-by-number-while-that-is-the-shorter-form-{i}.test.ts")
        })
        .collect();
    let test = "import { target } from \"../gone\";\ntarget();\n";
    let mut files = vec![("src/lib.ts", code.as_str())];
    files.extend(tests.iter().map(|path| (path.as_str(), test)));
    f.files(&files);
    f.run("index");
    let answer = f.explore("target", "users").1;
    assert!(answer.contains("\ntest lines, text:\n"), "{answer}");
    assert!(
        answer.contains("\ncut: dropped source lines, definition names, other lines; "),
        "{answer}"
    );
}

#[test]
fn explore_names_the_stages_of_a_cut_shortly() {
    let f = Fixture::new();
    // more places than fit by number, so that the later stages are reached
    let callers: String = (0..1200)
        .map(|i| format!("pub fn caller_{i:03}() {{\n    target();\n}}\n"))
        .collect();
    let code = format!("pub fn target() {{}}\n{callers}");
    f.files(&[("src/lib.rs", &code)]);
    f.run("index");
    let answer = f.explore("target", "impact").1;
    assert!(
        answer.contains(", definition names, functions without users, other lines, "),
        "{answer}"
    );
}

#[test]
fn explore_follows_the_name_an_unproven_import_gives() {
    let f = Fixture::new();
    f.files(&[
        ("pkg/lib.py", "def dedupe(x):\n    return x\n"),
        (
            "pkg/app.py",
            "def run():\n    from pkg.lib import dedupe as _dedupe\n    return _dedupe(1)\n",
        ),
        // the other name counts in its own file only
        ("pkg/other.py", "def go():\n    return _dedupe(2)\n"),
        ("rs/lib.rs", "use elsewhere::dedupe as trim;\nfn f() {\n    trim();\n}\n"),
        ("ts/m.ts", "export function many() {}\n"),
        (
            "ts/use.ts",
            "export async function late() {\n    const { many: lots } = await import(\"./m\");\n    lots();\n}\n",
        ),
    ]);
    f.run("index");
    let py = f.explore("dedupe", "users").1;
    for expected in [
        "\n_dedupe is an alias of dedupe (pkg/app.py:2)\n",
        "  pkg/app.py:3  return _dedupe(1)\n",
        "\ntrim is an alias of dedupe (rs/lib.rs:1)\n",
        "  rs/lib.rs:3  trim();\n",
    ] {
        assert!(py.contains(expected), "{expected:?} in {py}");
    }
    assert!(!py.contains("pkg/other.py"), "{py}");
    let ts = f.explore("many", "users").1;
    for expected in [
        "\nlots is an alias of many (ts/use.ts:2)\n",
        "  ts/use.ts:3  lots();\n",
    ] {
        assert!(ts.contains(expected), "{expected:?} in {ts}");
    }
}

#[test]
fn explore_of_a_member_keeps_the_files_of_its_type_and_leaves_out_other_modules() {
    let f = Fixture::new();
    f.files(&[
        ("timer.py", "class StageTimer:\n    def mark(self, stage):\n        pass\n"),
        (
            "use.py",
            "from timer import StageTimer\n\ndef run():\n    stages = StageTimer()\n    stages.mark(\"load\")\n",
        ),
        // pytest is no part of the repository, so its member is another item
        ("test_a.py", "import pytest\n\n@pytest.mark.slow\ndef test_a():\n    pass\n"),
        // here the name is also used bare, so it is not taken for the module
        ("shadow.py", "import pytest\n\ndef check(x):\n    pytest = x\n    return pytest.mark\n"),
        // a module of the repository may hold anything, so its member stays
        ("local.py", "import timer\n\nkept = timer.mark\n"),
    ]);
    f.run("index");
    let small = f.explore("StageTimer.mark", "users").1;
    for expected in [
        "stages.mark(\"load\")",
        "shadow.py:5",
        "\nomitted 0 uses, 1 other line\n",
        // the reader of the answer sees what was taken for another item, and can check it
        "\nanother item: 1 line of pytest.mark\n",
        "local.py:3",
    ] {
        assert!(small.contains(expected), "{expected:?} in {small}");
    }
    assert!(!small.contains("test_a.py"), "{small}");
    assert!(!small.contains("complete by name"), "{small}");

    // too many lines in a file that sorts first and does not name the type: they go before those of the type's files
    let other = format!("def f(thing):\n{}", "    thing.mark()\n".repeat(1500));
    f.files(&[("aside.py", &other)]);
    f.run("index");
    let large = f.explore("StageTimer.mark", "users").1;
    assert!(large.chars().count() <= 4000, "{}", large.chars().count());
    assert!(large.contains("use.py:5"), "{large}");
    assert!(large.contains("\nomitted "), "{large}");
}

#[test]
fn explore_lists_unproven_test_lines_by_number_before_it_counts_them() {
    let f = Fixture::new();
    // the import leads nowhere, so it is a binding of the name that is not proven
    let lazy = "import { many } from \"../gone\";\nexport function late() {\n    many();\n    many();\n}\n";
    // it binds the name and uses nothing, so its line is only counted once the import lines are left out
    let idle = "// it uses nothing\nimport { many } from \"../gone\";\n";
    let mut files: Vec<(String, &str)> = (0..90)
        .map(|i| (format!("ts/tests/t{i:02}.test.ts"), lazy))
        .collect();
    files.push(("ts/tests/idle.test.ts".to_owned(), idle));
    files.push(("ts/m.ts".to_owned(), "export function many() {}\n"));
    // ten files in a language the graph does not index: eight are named
    files.extend((0..10).map(|i| (format!("c{i}.c"), "int x = many();\n")));
    f.files(
        &files
            .iter()
            .map(|(path, text)| (path.as_str(), *text))
            .collect::<Vec<_>>(),
    );
    f.run("index");
    let answer = f.explore("many", "users").1;
    assert!(answer.chars().count() <= 4000, "{}", answer.chars().count());
    for expected in [
        "\nNOT complete, 271 lines open:\n",
        "\ntest lines, text:\n  ts/tests/t00.test.ts  3,4\n",
        "\n  ts/tests/t89.test.ts  3,4\n",
        "\nnot read (language not indexed): c0.c, c1.c, c2.c, c3.c, c4.c, c5.c, c6.c, c7.c, 2 more\n",
        "\nomitted 0 uses, 91 other lines\n",
    ] {
        assert!(answer.contains(expected), "{expected:?} in {answer}");
    }
    for gone in [
        "also bound by",
        "bound by import()",
        "import, not proven",
        "counted per file",
    ] {
        assert!(!answer.contains(gone), "{gone:?} in {answer}");
    }
}

#[test]
fn explore_turns_test_lines_into_counts_one_level_at_a_time_and_only_as_far_as_needed() {
    let f = Fixture::new();
    let calls = |name: &str| format!("    {name}();\n").repeat(1500);
    let proven = format!(
        "import {{ many }} from \"../m\";\nexport function often() {{\n{}}}\n",
        calls("many")
    );
    // line 2 only binds, so it is an import line; line 7 binds and uses, so it is not lost as one
    let lazy = "export async function late() {\n    const { many } = await import(\"../m\");\n    many();\n    many();\n}\nexport async function inline() {\n    const { many } = await import(\"../m\"); many();\n}\n";
    let once = "import { rare } from \"../m\";\nexport function once() {\n    rare();\n}\n";
    let unproven = format!(
        "export async function wide() {{\n    const {{ rare }} = await import(\"../m\");\n{}}}\n",
        calls("rare")
    );
    f.files(&[
        (
            "ts/m.ts",
            "export function many() {}\nexport function rare() {}\n",
        ),
        ("ts/tests/proven.test.ts", &proven),
        ("ts/tests/lazy.test.ts", lazy),
        ("ts/tests/once.test.ts", once),
        ("ts/tests/unproven.test.ts", &unproven),
    ]);
    f.run("index");

    // counting the proven lines is enough, so every unproven one keeps its number
    let many = f.explore("many", "users").1;
    assert!(many.chars().count() <= 4000, "{}", many.chars().count());
    assert!(
        many.contains("\ntest lines, exact:\n  ts/tests/proven.test.ts  1500 lines\n"),
        "{many}"
    );
    assert!(
        many.contains("\n  text, bound by import()  ts/tests/lazy.test.ts:3,4,7\n"),
        "{many}"
    );
    assert!(!many.contains("test lines, text"), "{many}");
    // the import lines of test files are one number, not a row per file
    assert!(!many.contains("import, not proven"), "{many}");
    assert!(!many.contains("test lines, import"), "{many}");
    assert!(
        many.contains("\nomitted 1500 uses, 2 other lines\n"),
        "{many}"
    );
    assert!(!many.contains("complete by name"), "{many}");

    // it is not enough: the unproven lines become a count too, after the proven ones
    let rare = f.explore("rare", "users").1;
    assert!(rare.chars().count() <= 4000, "{}", rare.chars().count());
    assert!(
        rare.contains("\ntest lines, exact:\n  ts/tests/once.test.ts  1 line\n"),
        "{rare}"
    );
    assert!(
        rare.contains("\ntest lines, text:\n  ts/tests/unproven.test.ts  1500 lines\n"),
        "{rare}"
    );
    assert!(!rare.contains("test lines, import"), "{rare}");
    assert!(
        rare.contains("\nomitted 1501 uses, 2 other lines\n"),
        "{rare}"
    );
}

#[test]
fn explore_with_a_view_answers_the_server_in_text() {
    let f = Fixture::new();
    f.files(&CHAIN);
    let mut server = Server::launch(&f, false);
    f.ready();
    let reply = server.rpc(
        "tools/call",
        json!({"name":"explore","arguments":{"query":"target","view":"impact"}}),
    );
    let text = reply["content"][0]["text"].as_str().unwrap();
    assert!(
        reply["isError"] != true && text.starts_with("explore target view=impact  graph "),
        "{reply}"
    );
    assert!(text.contains("\n  outer  3  exact  via middle\n"), "{text}");
    assert!(reply["structuredContent"].is_null(), "{reply}");
}

/// A crate with two ways from `entry` to `shared`, a call that cannot be linked and a definition that calls nothing.
const ROUTES: [(&str, &str); 3] = [
    (
        "Cargo.toml",
        "[package]\nname = \"routes\"\nedition = \"2024\"\n",
    ),
    ("src/lib.rs", "pub mod a;\n"),
    (
        "src/a.rs",
        "pub struct Setting;\npub fn shared() {}\npub fn left() {\n    shared();\n}\npub fn right() {\n    shared();\n}\n\
         pub fn entry(hidden: fn()) -> Option<Setting> {\n    left();\n    right();\n    hidden();\n    None\n}\n\
         pub fn alone() {}\npub fn stops(hook: fn()) {\n    hook();\n}\n",
    ),
];

#[test]
fn explore_lists_what_a_definition_uses() {
    let f = Fixture::new();
    f.files(&ROUTES);
    f.run("index");
    let (code, uses) = f.explore("entry", "uses");
    assert_eq!(code, 0, "{uses}");
    for line in [
        "entry  fn  src/a.rs:9",
        "src/a.rs",
        "  left  10  exact  ->src/a.rs:3  left();",
        "  right  11  exact  ->src/a.rs:6  right();",
        "  Setting  9  exact  ->src/a.rs:1  pub fn entry(hidden: fn()) -> Option<Setting> {",
    ] {
        assert!(uses.lines().any(|l| l == line), "{line}: {uses}");
    }
    // what nothing in the repository defines is a row too, with no target
    assert!(
        uses.lines()
            .any(|l| l.starts_with("  Option  9  text, external  ->-  ")),
        "{uses}"
    );
    assert!(uses.contains(" names used\n"), "{uses}");
}

#[test]
fn explore_gives_every_route_or_the_open_ends() {
    let f = Fixture::new();
    f.files(&ROUTES);
    f.run("index");
    let (code, path) = f.explore("entry -> shared", "path");
    assert_eq!(code, 0, "{path}");
    assert!(
        path.contains(
            "route 1 of 2, 2 hops:\nsrc/a.rs\n  left  10  exact  ->src/a.rs:3  left();\n  shared  4  exact  ->src/a.rs:2  shared();\n\
             route 2 of 2, 2 hops:\nsrc/a.rs\n  right  11  exact  ->src/a.rs:6  right();\n  shared  7  exact  ->src/a.rs:2  shared();\n"
        ),
        "{path}"
    );
    let (_, open) = f.explore("stops -> shared", "path");
    assert!(
        open.contains("1 open end, nearest first:\n  text, "),
        "{open}"
    );
    assert!(
        open.contains("  text, callback  src/a.rs:17  hook();\n"),
        "{open}"
    );
    assert!(
        open.contains("\nno linked path from stops to shared\n1 open end, "),
        "{open}"
    );
    let (_, none) = f.explore("alone -> shared", "path");
    assert!(
        none.contains("\nno linked path from alone to shared\n"),
        "{none}"
    );
    assert!(!none.contains("open end"), "{none}");
    let (code, nothing) = f.explore("entry -> absent", "path");
    assert_eq!(code, 4, "{nothing}");
}

#[test]
fn explore_outlines_a_file() {
    let f = Fixture::new();
    f.files(&ROUTES);
    f.run("index");
    let (code, outline) = f.explore("src/a.rs", "outline");
    assert_eq!(code, 0, "{outline}");
    for line in [
        "src/a.rs",
        "  Setting  1  struct  pub struct Setting;",
        "  shared  2  fn  pub fn shared() {}",
        "  entry  9  fn  pub fn entry(hidden: fn()) -> Option<Setting> {",
        "7 definitions",
    ] {
        assert!(outline.lines().any(|l| l == line), "{line}: {outline}");
    }
    assert_eq!(f.explore("src/absent.rs", "outline").0, 4);
}

#[test]
fn explore_names_the_references_that_no_longer_hold() {
    let f = Fixture::new();
    f.run("index");
    let (code, drift) = f.explore("guide.md", "drift");
    assert_eq!(code, 0, "{drift}");
    assert!(
        drift
            .lines()
            .any(|l| l == "  absent.md  3  file not found  [missing](absent.md)"),
        "{drift}"
    );
    let (_, sound) = f.explore("target.md", "drift");
    assert!(sound.contains("\nno drift in target.md\n"), "{sound}");
}

/// A candidate set gathered by name says nothing about what it does not hold, and a name taken apart at module level
/// is a member of what it was taken from: neither line is accounted for.
#[test]
fn explore_leaves_a_line_open_that_only_a_name_search_gave_to_another() {
    let f = Fixture::new();
    f.files(&[
        ("package.json", "{\"name\": \"pe\", \"version\": \"1.0.0\"}\n"),
        ("src/m.ts", "export function parse(s: string): number {\n  return s.length;\n}\n"),
        ("src/p.ts", "export class P {\n  parse(s: string) { return s; }\n}\n"),
        (
            "src/use.ts",
            "export async function d() {\n  const m = await import(\"./m\");\n  return m.parse(\"z\");\n}\n",
        ),
        (
            "src/taken.ts",
            "export async function e() {\n  const { parse: q } = await import(\"./m\");\n  return q(\"z\");\n}\n",
        ),
        (
            "src/top.ts",
            "const { parse } = await import(\"./m\");\nexport const n = parse(\"top\");\n",
        ),
        ("lib/req.js", "const { parse } = require(\"../src/m\");\nexports.n = parse(\"js\");\n"),
        ("lib/own.js", "function parse(s) { return s; }\nmodule.exports = parse;\n"),
        ("lib/a.js", "export const wrapped = make();\nexport class W {\n  wrapped() {}\n}\n"),
        ("lib/b.js", "export function h() {\n  return wrapped();\n}\n"),
        ("py/a.py", "factory = make()\n\nclass C:\n    def factory(self):\n        pass\n"),
        ("py/b.py", "def run():\n    return factory()\n"),
    ]);
    f.run("index");
    let parse = f.explore("src/m.ts:parse", "users").1;
    for line in [
        "src/use.ts:3  return m.parse(\"z\");",
        "q is an alias of parse (src/taken.ts:2)",
        "src/taken.ts:3  return q(\"z\");",
        "src/top.ts:1  const { parse } = await import(\"./m\");",
        "src/top.ts:2  export const n = parse(\"top\");",
        "lib/req.js:2  exports.n = parse(\"js\");",
    ] {
        assert!(parse.contains(line), "{line}: {parse}");
    }
    assert!(
        !parse.contains("no users") && !parse.contains("complete by name"),
        "{parse}"
    );
    let wrapped = f.explore("lib/a.js:wrapped", "users").1;
    assert!(
        wrapped.contains("lib/b.js:2  return wrapped();"),
        "{wrapped}"
    );
    let factory = f.explore("py/a.py:factory", "users").1;
    assert!(factory.contains("py/b.py:2  return factory()"), "{factory}");
}

/// Rust's own syntax is a rule: `x.name()` never calls a free function.
#[test]
fn explore_takes_rust_method_syntax_as_another_item() {
    let f = Fixture::new();
    f.files(&[
        ("Cargo.toml", "[package]\nname = \"m\"\nedition = \"2024\"\n"),
        (
            "src/lib.rs",
            "pub mod other;\npub fn parse() {}\npub struct S;\nimpl S {\n    pub fn parse(&self) {}\n}\n\
             pub fn on_a_value<T>(x: T) {\n    x.parse();\n}\n",
        ),
        ("src/other.rs", "pub fn parse() {}\n"),
    ]);
    f.run("index");
    let answer = f.explore("src/lib.rs:parse", "users").1;
    assert!(
        !answer.contains("x.parse();") && answer.contains("no users"),
        "{answer}"
    );
}

/// The other name a file's import gives is that file's alone; the other name an export gives can be used anywhere.
#[test]
fn explore_keeps_the_name_an_import_gives_in_its_own_file() {
    let f = Fixture::new();
    f.files(&[
        ("package.json", "{\"name\": \"pd\", \"version\": \"1.0.0\"}\n"),
        ("src/m.ts", "export function parse(s: string): number {\n  return s.length;\n}\n"),
        ("src/a.ts", "import { parse as t } from \"./m\";\nexport const a = t(\"x\");\n"),
        (
            "src/ui.ts",
            "import { t } from \"i18next\";\nexport function f(x: any) {\n  return t(\"key\") + x.t;\n}\n",
        ),
    ]);
    f.run("index");
    let answer = f.explore("parse", "users").1;
    assert!(
        answer.contains("t is an alias of parse (src/a.ts:1)"),
        "{answer}"
    );
    assert!(
        answer.contains("complete by name") && !answer.contains("src/ui.ts"),
        "{answer}"
    );
    f.files(&[
        ("src/barrel.ts", "export { parse as parseIt } from \"./m\";\n"),
        (
            "src/late.ts",
            "export async function g() {\n  const b = await import(\"./barrel\");\n  return b.parseIt(\"x\");\n}\n",
        ),
    ]);
    f.run("index");
    let answer = f.explore("parse", "users").1;
    assert!(
        answer.contains("src/late.ts:3  return b.parseIt(\"x\");"),
        "{answer}"
    );
    assert!(!answer.contains("src/ui.ts"), "{answer}");
}

/// A file past the size cap was never indexed: it did not change, and its comments are no uses.
#[test]
fn explore_reads_a_file_past_the_size_cap_as_text() {
    let f = Fixture::new();
    let padding = format!("// {}\n", "x".repeat(1000)).repeat(4300);
    let big = format!("target();\n// target is named here\n{padding}");
    f.files(&[
        (
            "src/m.ts",
            "export function target(): number {\n  return 1;\n}\n",
        ),
        ("src/big.ts", &big),
    ]);
    f.run("index");
    let (code, answer) = f.explore("target", "users");
    assert_eq!(code, 0, "{answer}");
    assert!(
        answer.starts_with("explore target view=users  graph 1, current\n"),
        "{answer}"
    );
    assert!(!answer.contains("changed since indexed"), "{answer}");
    assert!(
        answer.contains("  text, not indexed (too_large)  src/big.ts:1  target();\n"),
        "{answer}"
    );
    assert!(answer.contains("NOT complete, 1 line open:"), "{answer}");
    assert!(answer.contains("comment  src/big.ts:2"), "{answer}");
}

/// A file past the size cap that was added after the index is read as one the index recorded as too large: the answer
/// is the same before the next index as after it.
#[test]
fn explore_searches_a_new_file_past_the_size_cap() {
    let f = Fixture::new();
    f.files(&[(
        "src/m.ts",
        "export function target(): number {\n  return 1;\n}\n",
    )]);
    f.run("index");
    let padding = format!("// {}\n", "x".repeat(1000)).repeat(4300);
    let big = format!("target();\n// target is named here\n{padding}");
    let notes = format!("`target` is named here\n\n{padding}");
    let data = format!("target: 1\n{}", padding.replace("//", "#"));
    f.files(&[
        ("src/big.ts", &big),
        ("docs/big.md", &notes),
        ("data/big.yaml", &data),
    ]);
    // all but the line that says which graph answered
    let asked = |f: &Fixture| {
        [("target", "users"), ("target", "impact"), ("target", "")].map(|(query, view)| {
            let (code, answer) = f.explore(query, view);
            let body = answer.split_once('\n').unwrap().1.to_owned();
            (code, body)
        })
    };
    let before = asked(&f);
    let users = &before[0].1;
    for line in [
        "  text, not indexed (too_large)  src/big.ts:1  target();\n",
        "comment  src/big.ts:2",
        "docs/big.md:1",
    ] {
        assert!(users.contains(line), "{line}: {users}");
    }
    assert!(!users.contains("not read (too_large)"), "{users}");
    f.run("index");
    assert_eq!(before, asked(&f));
}

/// Files changed since the index do not crowd out what the graph still knows: one line names a few and counts the rest.
#[test]
fn explore_lists_a_linked_use_beside_many_changed_files() {
    let f = Fixture::new();
    let lib = (0..120).fold("pub mod a;\npub fn target() {}\n".to_owned(), |text, i| {
        text + &format!("pub mod m{i:03};\n")
    });
    let call = "pub fn run() {\n    crate::target();\n}\n";
    let changed: Vec<String> = (0..120).map(|i| format!("src/m{i:03}.rs")).collect();
    let mut files = vec![
        (
            "Cargo.toml",
            "[package]\nname = \"m\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", lib.as_str()),
        ("src/a.rs", call),
    ];
    files.extend(changed.iter().map(|path| (path.as_str(), call)));
    f.files(&files);
    f.run("index");
    let later = format!("// later\n{call}");
    f.files(
        &changed
            .iter()
            .map(|path| (path.as_str(), later.as_str()))
            .collect::<Vec<_>>(),
    );
    let answer = f.explore("target", "users").1;
    assert!(answer.chars().count() <= 4000, "{answer}");
    assert!(
        answer.contains("src/a.rs\n  ") && answer.contains("  2  exact"),
        "{answer}"
    );
    assert!(
        !answer.contains("everything below") && answer.contains("\nomitted "),
        "{answer}"
    );
    let lines: Vec<&str> = answer
        .lines()
        .filter(|l| l.starts_with("changed since indexed: "))
        .collect();
    assert_eq!(lines.len(), 1, "{answer}");
    assert!(lines[0].ends_with(" more"), "{answer}");
    // lines counted per directory are named by their stage: `other lines` are the ones that are no uses
    assert!(
        answer.contains("\nunlinked lines, text:\n  src  "),
        "{answer}"
    );
}

/// A stage is named only when it dropped something.
#[test]
fn explore_names_no_stage_that_dropped_nothing() {
    let f = Fixture::new();
    // eighty definitions of one name, each called in a file of its own, and no line that only mentions it
    let lib: String = (0..80)
        .map(|i| format!("pub mod u{i:02};\npub struct S{i:02};\nimpl S{i:02} {{\n    pub fn new() {{}}\n}}\n"))
        .collect();
    let callers: Vec<(String, String)> = (0..80)
        .map(|i| {
            (
                format!("src/u{i:02}.rs"),
                format!("pub fn make() {{\n    crate::S{i:02}::new();\n}}\n"),
            )
        })
        .collect();
    let mut files = vec![
        (
            "Cargo.toml",
            "[package]\nname = \"m\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", lib.as_str()),
    ];
    files.extend(
        callers
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str())),
    );
    f.files(&files);
    f.run("index");
    let answer = f.explore("new", "users").1;
    let cut = answer
        .lines()
        .find(|l| l.starts_with("cut: "))
        .unwrap_or_default();
    assert!(
        cut.contains("direct uses") && !cut.contains("other lines"),
        "{answer}"
    );
}

/// An export of a name binds it and uses nothing: its line is an import.
#[test]
fn explore_lists_a_re_export_as_an_import() {
    let f = Fixture::new();
    f.files(&[
        (
            "package.json",
            "{\"name\": \"re\", \"version\": \"1.0.0\"}\n",
        ),
        (
            "src/m.ts",
            "export function parse(s: string): number {\n  return s.length;\n}\n",
        ),
        (
            "src/from.ts",
            "export { parse as parseIt } from \"./m\";\nexport { parse } from \"./m\";\n",
        ),
        (
            "src/local.ts",
            "import { parse } from \"./m\";\nexport { parse };\n",
        ),
        (
            "src/user.ts",
            "import { parseIt } from \"./from\";\nexport const n = parseIt(\"x\");\n",
        ),
    ]);
    f.run("index");
    let answer = f.explore("src/m.ts:parse", "users").1;
    for expected in [
        "src/from.ts\n  -  1,2  import\n",
        "src/local.ts\n  -  1,2  import\n",
        "  n  2  exact  export const n = parseIt(\"x\");\n",
        "\n1 definition, 1 line, 0 of them in tests\ncomplete by name\n",
    ] {
        assert!(answer.contains(expected), "{expected:?} in {answer}");
    }
}

/// Without a view a defined name gets the definition with its body, then its places; a file its outline; a chain its
/// routes.
#[test]
fn explore_without_a_view_shows_a_definition_with_its_body() {
    let f = Fixture::new();
    f.files(&[
        (
            "package.json",
            "{\"name\": \"free\", \"version\": \"1.0.0\"}\n",
        ),
        (
            "src/m.ts",
            "export function parse(s: string): number {\n  return s.length;\n}\nexport function parseAll(): void {}\n",
        ),
        (
            "src/user.ts",
            "import { parse } from \"./m\";\nexport function run(): number {\n  return parse(\"x\");\n}\n",
        ),
        ("docs/guide.md", "# Guide\n\nCall parse first.\n"),
        (
            "src/alias.ts",
            "import { parseAll as everything } from \"./m\";\neverything();\n",
        ),
    ]);
    f.run("index");
    let (code, answer) = f.explore("parse", "");
    assert_eq!(code, 0, "{answer}");
    for expected in [
        "explore parse  graph 1, current\n",
        "parse  function  src/m.ts:1\n    1  export function parse(s: string): number {\n    2    return s.length;\n    3  }\n",
        "also starting with it:\nparseAll  function  src/m.ts:4\n",
        "documents:\n  document  docs/guide.md:3\n",
        "users: 1 definition\nrun  function  src/user.ts:2  exact\n",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    let (_, aliased) = f.explore("everything", "");
    assert!(
        aliased.contains("parseAll  function  src/m.ts:4\n"),
        "{aliased}"
    );
    let (code, outline) = f.explore("src/user.ts", "");
    assert_eq!(code, 0, "{outline}");
    assert!(
        outline.starts_with("explore src/user.ts view=outline  graph 1, current\n"),
        "{outline}"
    );
    let (code, path) = f.explore("run -> parse", "");
    assert_eq!(code, 0, "{path}");
    assert!(
        path.starts_with("explore \"run -> parse\" view=path  ")
            || path.starts_with("explore run -> parse view=path  "),
        "{path}"
    );
    assert!(path.contains("route 1 of 1, 1 hop:\n"), "{path}");
}

/// A name no definition has is answered from the lines that contain it, the same under `users`; definitions that only
/// start with it are listed first, and a data file is counted and not quoted.
#[test]
fn explore_answers_a_name_without_a_definition_from_the_text() {
    let f = Fixture::new();
    f.files(&[
        (
            "package.json",
            "{\"name\": \"env\", \"version\": \"1.0.0\"}\n",
        ),
        (
            "src/home.ts",
            "export function home(): string {\n  return process.env.APP_HOME ?? \"\";\n}\nexport const APP_HOMES = 2;\n",
        ),
        ("docs/guide.md", "# Guide\n\n`APP_HOME` names the folder.\n"),
        ("settings.json", "{ \"APP_HOME\": \"secret-folder\" }\n"),
    ]);
    f.run("index");
    for view in ["", "users", "impact"] {
        let (code, answer) = f.explore("APP_HOME", view);
        assert_eq!(code, 0, "{answer}");
        for expected in [
            "no definition of APP_HOME; definitions that start with it:\nAPP_HOMES  variable  src/home.ts:4\n",
            "lines that contain it:\n",
            "src/home.ts\n  home  2  text  return process.env.APP_HOME ?? \"\";\n",
            "docs/guide.md\n  -  3  text  `APP_HOME` names the folder.\n",
            "data files: 1 line in 1 file, not quoted\n",
        ] {
            assert!(answer.contains(expected), "{expected:?}\n{answer}");
        }
        assert!(!answer.contains("secret-folder"), "{answer}");
    }
}

/// Words that name nothing find the definitions whose names hold them, and who uses the first ones.
#[test]
fn explore_finds_definitions_by_the_words_of_their_names() {
    let f = Fixture::new();
    f.files(&[
        (
            "package.json",
            "{\"name\": \"words\", \"version\": \"1.0.0\"}\n",
        ),
        (
            "src/schema.ts",
            "export function generateSchema(): string {\n  return \"\";\n}\nexport function other(): void {}\n",
        ),
        (
            "src/main.ts",
            "import { generateSchema } from \"./schema\";\nexport function start(): string {\n  return generateSchema();\n}\n",
        ),
    ]);
    f.run("index");
    let (code, answer) = f.explore("who, why and when are schemas generated", "");
    assert_eq!(code, 0, "{answer}");
    for expected in [
        // `other` is found by the name of its file alone, and comes after what a name finds
        "2 definitions match schemas generated; the first 2:\ngenerateSchema  function  src/schema.ts:1\n    1  export",
        "users of generateSchema:\nstart  function  src/main.ts:2  exact\n",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    let (code, answer) = f.explore("zebra crossing", "");
    assert_eq!(code, 4, "{answer}");
    assert!(
        answer.ends_with("nothing matches \"zebra crossing\"; try rg\n")
            || answer.ends_with("nothing matches zebra crossing; try rg\n"),
        "{answer}"
    );
}

/// A word without a capital, a digit or a mark that nothing defines and the text holds is answered from the text.
#[test]
fn explore_answers_a_plain_word_without_a_definition_from_the_text() {
    let f = Fixture::new();
    f.files(&[("docs/guide.md", "Run the `widget` member first.\n")]);
    f.run("index");
    for view in ["", "users", "impact"] {
        let (code, answer) = f.explore("widget", view);
        assert_eq!(code, 0, "{view}: {answer}");
        assert!(
            answer.contains("\nno definition of widget; lines that contain it:\ndocs/guide.md\n"),
            "{view}: {answer}"
        );
    }
    let (code, none) = f.explore("gadget", "");
    assert_eq!(code, 4, "{none}");
    assert!(none.ends_with("nothing matches gadget; try rg\n"), "{none}");
    // the other views take a definition, and say that there is none
    let (code, uses) = f.explore("widget", "uses");
    assert_eq!(code, 4, "{uses}");
    assert!(
        uses.ends_with("no definition of widget; try rg\n"),
        "{uses}"
    );

    f.files(&[
        ("docs/more.md", "A widget, and another widget.\n"),
        (
            "src/a.ts",
            "// the widget note\nexport const label = \"widget\";\nexport function go(box: any) {\n  box.widget();\n}\n",
        ),
    ]);
    f.run("index");
    for view in ["", "users", "impact"] {
        let (code, answer) = f.explore("widget", view);
        assert_eq!(code, 0, "{view}: {answer}");
        for expected in [
            "docs/guide.md\n",
            "docs/more.md\n",
            "src/a.ts\n",
            "// the widget note",
            "export const label = \"widget\";",
            "box.widget();",
        ] {
            assert!(answer.contains(expected), "{view}: {expected:?}\n{answer}");
        }
    }

    // a file that changed since it was indexed, and one that is new
    f.files(&[
        ("docs/guide.md", "\nRun the `widget` member last.\n"),
        ("docs/new.md", "The widget is new.\n"),
    ]);
    for view in ["", "users", "impact"] {
        let (code, answer) = f.explore("widget", view);
        assert_eq!(code, 0, "{view}: {answer}");
        for expected in [
            "no indexed definition of widget; lines that contain it:\n",
            "member last.",
            "The widget is new.",
            "docs/guide.md",
        ] {
            assert!(answer.contains(expected), "{view}: {expected:?}\n{answer}");
        }
    }
}

/// An answer by words to one word also lists the documents that hold the word itself.
#[test]
fn explore_by_one_word_lists_the_documents_that_hold_it() {
    let f = Fixture::new();
    f.files(&[
        (
            "docs/guide.md",
            "Run the `widget` member first.\nThen the widget again.\n",
        ),
        ("src/a.ts", "export function widget_size() {}\n"),
    ]);
    f.run("index");
    let (code, answer) = f.explore("widget", "");
    assert_eq!(code, 0, "{answer}");
    let by_words = answer.find("\n1 definition matches widget; the first 1:\nwidget_size  ");
    let documents = answer.find("\ndocuments:\n  document  docs/guide.md:1,2\n");
    assert!(by_words.is_some() && by_words < documents, "{answer}");
    // `users` of the word has no definition to answer about
    let (code, users) = f.explore("widget", "users");
    assert_eq!(code, 0, "{users}");
    assert!(
        users.contains("\nno definition of widget; definitions that start with it:\nwidget_size  "),
        "{users}"
    );
    // a query of several words is answered as before
    let (_, words) = f.explore("the widget size", "");
    assert!(!words.contains("\ndocuments:\n"), "{words}");

    // a document that changed, and more documents than the budget holds
    f.files(&[("docs/guide.md", "\nThe widget moved.\n")]);
    let (_, changed) = f.explore("widget", "");
    assert!(changed.contains("graph 1, stale\n"), "{changed}");
    assert!(
        changed.contains("\n  document  docs/guide.md:2\n"),
        "{changed}"
    );
    assert!(
        changed.contains("\nchanged since indexed: docs/guide.md\n"),
        "{changed}"
    );
    let long = "d".repeat(100);
    for i in 0..150 {
        f.files(&[(&format!("docs/{long}{i:03}.md"), "widget\n")]);
    }
    f.run("index");
    let (_, cut) = f.explore("widget", "");
    assert!(cut.chars().count() <= 12_000, "{}", cut.chars().count());
    assert!(
        cut.contains("\nwidget_size  function  src/a.ts:1\n"),
        "{cut}"
    );
    assert!(cut.contains("\ncut: dropped further documents; "), "{cut}");
    assert!(cut.contains("\nomitted 0 uses, "), "{cut}");
    assert!(!cut.contains("everything below"), "{cut}");
}

/// A name that only starts with a folder's name does not take its answer; the word itself in the text does.
#[test]
fn explore_keeps_a_folder_where_only_a_longer_name_starts_with_it() {
    let f = Fixture::new();
    f.files(&[("port/helpers.ts", "export function portable() {}\n")]);
    f.run("index");
    for view in ["", "users", "impact"] {
        let (code, answer) = f.explore("port", view);
        assert_eq!(code, 4, "{view}: {answer}");
        assert!(answer.contains("\nport/ is a folder; "), "{view}: {answer}");
    }
    f.files(&[("docs/guide.md", "Open the port first.\n")]);
    f.run("index");
    for view in ["", "users", "impact"] {
        let (code, answer) = f.explore("port", view);
        assert_eq!(code, 0, "{view}: {answer}");
        for expected in [
            "\nno definition of port; definitions that start with it:\nportable  ",
            "\ndocs/guide.md\n",
        ] {
            assert!(answer.contains(expected), "{view}: {expected:?}\n{answer}");
        }
    }
}

/// The documents of an answer by words take what it leaves: it loses nothing to them.
#[test]
fn explore_by_one_word_takes_nothing_from_the_answer_by_words_for_its_documents() {
    let f = Fixture::new();
    let line = format!("  // {}\n", "x".repeat(190));
    let code = format!("export function widget_size() {{\n{}}}\n", line.repeat(32));
    let headings: String = (0..29)
        // long enough that the answer by words, its bodies included, is just short of the budget
        .map(|i| format!("# Widget {i} {}\n", "x".repeat(228)))
        .collect();
    f.files(&[("src/a.ts", &code), ("docs/many.md", &headings)]);
    f.run("index");
    let (_, before) = f.explore("widget", "");
    assert!(before.contains("\n    20    // "), "{before}");
    assert!(!before.contains("\ndocuments:\n"), "{before}");
    f.files(&[("docs/guide.md", "Use widget here.\n")]);
    f.run("index");
    let (_, after) = f.explore("widget", "");
    let below = |answer: &str| answer.split_once('\n').unwrap().1.to_owned();
    let section = "documents:\n  document  docs/guide.md:1\n";
    assert!(after.contains(section), "{after}");
    assert_eq!(
        below(&after).replace(section, ""),
        below(&before),
        "{after}"
    );
}

/// A document row too long for what is left is counted, and those after it that fit are listed.
#[test]
fn explore_by_one_word_lists_the_documents_that_fit_past_one_that_does_not() {
    let f = Fixture::new();
    let line = format!("  // {}\n", "x".repeat(130));
    let code = ["widget_size", "widget_color"]
        .map(|name| format!("export function {name}() {{\n{}}}\n", line.repeat(20)))
        .concat();
    f.files(&[
        ("src/a.ts", &code),
        ("docs/aaaaaaaa.md", &"widget\n".repeat(3500)),
        ("docs/guide.md", "Intro.\nThe widget.\n"),
        ("docs/new.md", "widget\n"),
    ]);
    f.run("index");
    let (_, answer) = f.explore("widget", "");
    for expected in [
        "\ndocuments:\n  document  docs/guide.md:2\n  document  docs/new.md:1\n",
        "\ncut: dropped further documents; ",
        "\nomitted 0 uses, 3500 other lines\n",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    assert!(answer.chars().count() <= 12_000, "{answer}");
}

/// However full the answer by words is, a document is listed or counted.
#[test]
fn explore_by_one_word_drops_no_document_without_saying_so() {
    let f = Fixture::new();
    f.files(&[("docs/guide.md", "widget\n")]);
    let (mut listed, mut counted) = (0, 0);
    for long in 330..=375 {
        let headings: String = (0..30)
            .map(|i| format!("# Widget {i} {}\n", "x".repeat(long)))
            .collect();
        f.files(&[("docs/h.md", &headings)]);
        f.run("index");
        let (_, answer) = f.explore("widget", "");
        assert!(answer.chars().count() <= 12_000, "{long}: {answer}");
        if answer.contains("\n  document  docs/guide.md:1\n") {
            listed += 1;
        } else {
            assert!(
                answer.contains("\nomitted 0 uses, 1 other line\n"),
                "{long}: {answer}"
            );
            counted += 1;
        }
    }
    assert!(listed > 0 && counted > 0, "{listed} {counted}");
}

/// An answer by words reads the documents for its word, and warns of those, not of code it does not search.
#[test]
fn explore_by_one_word_warns_of_the_documents_it_could_not_read_only() {
    let f = Fixture::new();
    f.files(&[
        ("src/a.ts", "export function widget_size() {}\n"),
        ("src/bad.ts", ""),
        ("docs/bad.md", ""),
    ]);
    fs::write(f.0.join("한글/src/bad.ts"), b"// \xc3\x28 widget\n").unwrap();
    fs::write(f.0.join("한글/docs/bad.md"), b"\xc3\x28 widget\n").unwrap();
    f.run("index");
    let (_, answer) = f.explore("widget", "");
    assert!(
        answer.contains("\nnot read (unsupported_encoding): docs/bad.md\n"),
        "{answer}"
    );
    assert!(!answer.contains("src/bad.ts"), "{answer}");
}

/// What reading the documents warns of takes what is left too: it names fewer files before the answer by words loses a
/// line.
#[test]
fn explore_by_one_word_loses_nothing_to_the_warnings_of_its_documents() {
    let f = Fixture::new();
    let line = format!("  // {}\n", "x".repeat(190));
    let code = format!("export function harbor_size() {{\n{}}}\n", line.repeat(32));
    let headings: String = (0..29)
        .map(|i| format!("# Harbor {i} {}\n", "x".repeat(220)))
        .collect();
    f.files(&[("src/a.ts", &code), ("docs/headings.md", &headings)]);
    f.run("index");
    let (_, before) = f.explore("harbor", "");
    // documents no encoding reads, under names too long for three of them to fit
    let bad: Vec<String> = (0..3)
        .map(|i| format!("docs/{}{i}.md", "q".repeat(150)))
        .collect();
    for path in &bad {
        f.files(&[(path, "")]);
        fs::write(f.0.join("한글").join(path), b"\xc3\x28\n").unwrap();
    }
    f.run("index");
    let (_, after) = f.explore("harbor", "");
    let warned = format!("not read (unsupported_encoding): {}, 2 more\n", bad[0]);
    assert!(after.contains(&warned), "{after}");
    let below = |answer: &str| answer.split_once('\n').unwrap().1.to_owned();
    assert_eq!(
        below(&after).replace(&warned, ""),
        below(&before),
        "{after}"
    );
    assert!(after.chars().count() <= 12_000, "{after}");
}

/// The lines that count what is left out are measured as they are written: nine omitted lines take a digit less than
/// ten.
#[test]
fn explore_by_one_word_lists_a_document_that_fits_beside_the_count_then_written() {
    let f = Fixture::new();
    let headings: String = (0..30)
        .map(|i| {
            format!(
                "# Harbor {i} {}\n",
                "x".repeat(if i < 14 { 351 } else { 350 })
            )
        })
        .collect();
    f.files(&[
        ("docs/headings.md", &headings),
        (
            &format!("docs/00-{}.md", "w".repeat(180)),
            &"harbor\n".repeat(9),
        ),
        ("docs/short.md", "harbor\n"),
    ]);
    f.run("index");
    let (_, answer) = f.explore("harbor", "");
    for expected in [
        "\ndocuments:\n  document  docs/short.md:1\n",
        "\nomitted 0 uses, 9 other lines\n",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    assert!(!answer.contains("everything below"), "{answer}");
    assert_eq!(answer.chars().count(), 12_000, "{answer}");
}

/// A warning only the documents gave, with room for one path, names the shortest.
#[test]
fn explore_by_one_word_names_the_shortest_path_where_it_can_name_one() {
    let f = Fixture::new();
    let line = format!("  // {}\n", "x".repeat(190));
    let code = format!("export function beacon_size() {{\n{}}}\n", line.repeat(32));
    let headings: String = (0..29)
        .map(|i| format!("# Beacon {i} {}\n", "x".repeat(223)))
        .collect();
    f.files(&[("src/a.ts", &code), ("docs/headings.md", &headings)]);
    f.run("index");
    let (_, before) = f.explore("beacon", "");
    // the first of them in order is too long to be named where one path fits
    let long = format!("docs/{}0.md", "b".repeat(150));
    for path in [&long, "docs/z.md", "docs/zz.md"] {
        f.files(&[(path, "")]);
        fs::write(f.0.join("한글").join(path), b"\xc3\x28\n").unwrap();
    }
    f.run("index");
    let (_, after) = f.explore("beacon", "");
    let warned = "not read (unsupported_encoding): docs/z.md, 2 more\n";
    assert!(after.contains(warned), "{after}");
    let below = |answer: &str| answer.split_once('\n').unwrap().1.to_owned();
    assert_eq!(below(&after).replace(warned, ""), below(&before), "{after}");
    assert!(after.chars().count() <= 12_000, "{after}");
}

/// Behind the files, the documents have the whole budget less the qualifying lines that are written, here none.
#[test]
fn explore_by_one_word_lists_a_document_in_the_room_no_qualifier_takes() {
    let f = Fixture::new();
    let headings: String = (1..=30)
        .map(|i| {
            format!(
                "# Beacon {i} {}\n",
                "x".repeat(if i < 20 { 352 } else { 351 })
            )
        })
        .collect();
    f.files(&[
        ("docs/headings.md", &headings),
        ("docs/guide.md", "Nothing to see.\n"),
    ]);
    f.run("index");
    f.files(&[("docs/guide.md", "beacon\n")]);
    let (_, answer) = f.explore("beacon", "");
    for expected in [
        "\ndocuments:\n  document  docs/guide.md:1\n",
        "\nchanged since indexed: docs/guide.md\n",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    assert_eq!(answer.matches("  heading  ").count(), 30, "{answer}");
    assert!(!answer.contains("everything below"), "{answer}");
    assert_eq!(answer.chars().count(), 11_971, "{answer}");
}

/// The links of documents are the uses of a heading and of a file, which no name search finds where the link names
/// neither: `(#start)` in the same file.
#[test]
fn explore_gives_the_links_to_a_heading_and_to_a_file() {
    let f = Fixture::new();
    f.files(&[
        ("docs/target.md", "# Start\n[here](#start)\n"),
        (
            "index.md",
            "[ok](docs/target.md#start)\n[file](docs/target.md)\n",
        ),
        ("src/a.ts", "export function alone() {}\n"),
    ]);
    f.run("index");
    for view in ["users", ""] {
        let (exit, a) = f.explore("docs/target.md#start", view);
        assert_eq!(exit, 0, "{a}");
        assert!(
            a.contains(
                "links to docs/target.md#start:\ndocs/target.md\n  -  2  exact  [here](#start)\nindex.md\n  -  1  exact  [ok](docs/target.md#start)\n"
            ),
            "{view}: {a}"
        );
        assert!(!a.contains("[file]"), "{a}");
    }
    let (_, a) = f.explore("docs/target.md", "users");
    for row in [
        "  -  2  exact  [here](#start)\n",
        "  -  1  exact  [ok](docs/target.md#start)\n",
        "  -  2  exact  [file](docs/target.md)\n",
    ] {
        assert!(a.contains(row), "{a}");
    }
    // the path of a file is asked about as a file, although a module of its name is defined by it
    let (_, a) = f.explore("src/a.ts", "");
    assert!(a.starts_with("explore src/a.ts view=outline  "), "{a}");
}

/// A file the caller says it changed, which nothing has indexed yet, is behind the graph although no queue names it:
/// the answer says so and claims nothing complete.
#[test]
fn explore_says_a_changed_file_it_waited_for_in_vain_is_behind() {
    let f = Fixture::new();
    let caller = "import { target } from './a';\nexport const x = target();\n";
    f.files(&[
        ("src/a.ts", "export function target() {}\n"),
        ("src/b.ts", caller),
    ]);
    f.run("index");
    // no server runs, so nothing indexes the new file while the command waits for it
    f.files(&[("src/c.ts", caller)]);
    for view in [&["--view", "users"][..], &[]] {
        let out = f
            .cmd("explore")
            .args(["target", "--changed", "src/c.ts"])
            .args(view)
            .output()
            .unwrap();
        let a = String::from_utf8(out.stdout).unwrap();
        assert!(a.lines().next().unwrap().ends_with("graph 1, stale"), "{a}");
        assert!(a.contains("changed since indexed: src/c.ts\n"), "{a}");
        assert!(!a.contains("complete by name"), "{a}");
    }
}

/// A language, its files, a path query and the line that is open on the way.
type PathCase<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, &'a str);

/// A call whose candidates were gathered by the name alone does not rule out the goal, in any language: it is an open
/// end.
#[test]
fn explore_says_no_path_only_where_no_call_on_the_way_is_open() {
    let cases: [PathCase; 5] = [
        (
            "typescript",
            &[
                (
                    "src/m.ts",
                    "export function parse(s: string) {\n  return s;\n}\n",
                ),
                (
                    "src/p.ts",
                    "export class P {\n  parse(s: string) { return s; }\n}\n",
                ),
                (
                    "src/use.ts",
                    "export async function d() {\n  const m = await import(\"./m\");\n  return m.parse(\"z\");\n}\n",
                ),
            ],
            "d -> src/m.ts:parse",
            "src/use.ts:3",
        ),
        (
            "javascript",
            &[
                (
                    "src/m.js",
                    "function parse(s) {\n  return s;\n}\nfunction other() {}\nmodule.exports = { parse, other };\n",
                ),
                (
                    "src/p.js",
                    "class P {\n  parse(s) { return s; }\n}\nmodule.exports = { P };\n",
                ),
                (
                    "src/use.js",
                    "function d(m) {\n  return m.parse(\"z\");\n}\nmodule.exports = { d };\n",
                ),
            ],
            "d -> src/m.js:other",
            "src/use.js:2",
        ),
        (
            "python",
            &[
                (
                    "m.py",
                    "def parse(s):\n    return s\ndef other():\n    return 1\n",
                ),
                (
                    "p.py",
                    "class P:\n    def parse(self, s):\n        return s\n",
                ),
                ("use.py", "def d(m):\n    return m.parse(\"z\")\n"),
            ],
            "d -> m.py:other",
            "use.py:2",
        ),
        (
            "go",
            &[
                ("go.mod", "module example.com/x\n\ngo 1.22\n"),
                (
                    "m/m.go",
                    "package m\n\nfunc Parse(s string) string {\n\treturn s\n}\n\nfunc Other() {}\n",
                ),
                (
                    "p.go",
                    "package main\n\ntype P struct{}\n\nfunc (P) Parse(s string) string {\n\treturn s\n}\n",
                ),
                (
                    "use.go",
                    "package main\n\nfunc d() {\n\tx := factory()\n\tx.Parse(\"z\")\n}\n",
                ),
            ],
            "d -> m/m.go:Other",
            "use.go:5",
        ),
        (
            "java",
            &[
                (
                    "m/M.java",
                    "package m;\n\npublic class M {\n    public static String parse(String s) {\n        return s;\n    }\n\n    public static void other() {}\n}\n",
                ),
                (
                    "p/P.java",
                    "package p;\n\npublic class P {\n    public String parse(String s) {\n        return s;\n    }\n}\n",
                ),
                (
                    "u/Use.java",
                    "package u;\n\npublic class Use {\n    void d() {\n        var y = factory();\n        y.parse(\"z\");\n    }\n}\n",
                ),
            ],
            "Use.d -> m/M.java:other",
            "u/Use.java:6",
        ),
    ];
    for (language, files, query, at) in cases {
        let f = Fixture::new();
        f.files(files);
        f.run("index");
        let (_, path) = f.explore(query, "path");
        // a set gathered by the name alone does not rule out a goal it does not hold
        assert!(path.contains(at), "{language}: {path}");
    }
}

/// What was read from a file that changed is stated by no view: not a path that ends at it with nothing open, `0 names
/// used` or `no drift`, and no line number the graph had.
#[test]
fn explore_states_nothing_it_read_from_a_file_that_changed() {
    let a = "import { mid } from \"./mid\";\nexport function start() {\n  mid();\n}\n";
    let mid = "import { goal } from \"./goal\";\nexport function mid() {\n  goal();\n}\n";
    let files = [
        ("src/a.ts", a),
        ("src/mid.ts", mid),
        ("src/goal.ts", "export function goal() {}\n"),
        ("docs/later.md", "# Later\n"),
        ("src/g.ts", "export function g() {}\n"),
        ("docs/gone.md", "See [g](../src/g.ts).\n"),
    ];
    for changed in ["src/mid.ts", "src/a.ts"] {
        let f = Fixture::new();
        f.files(&files);
        f.run("index");
        let text = if changed == "src/a.ts" { a } else { mid };
        f.files(&[(changed, &format!("// moved down\n{text}"))]);
        let (_, path) = f.explore("start -> goal", "path");
        assert!(
            path.contains(&format!("changed since indexed  {changed}\n")),
            "{path}"
        );
    }
    // the module on the way became a folder module: the link into the file that is gone no longer holds
    let f = Fixture::new();
    f.files(&files);
    f.run("index");
    fs::remove_file(f.0.join("한글/src/mid.ts")).unwrap();
    f.files(&[("src/mid/index.ts", mid)]);
    let (_, path) = f.explore("start -> goal", "path");
    assert!(
        path.contains("changed since indexed  src/mid.ts\n"),
        "{path}"
    );
    let f = Fixture::new();
    f.files(&files);
    f.run("index");
    f.files(&[
        ("src/a.ts", &format!("// moved down\n{a}")),
        ("docs/later.md", "# Later\n\n[none](nowhere.md)\n"),
    ]);
    fs::remove_file(f.0.join("한글/src/g.ts")).unwrap();
    let (_, uses) = f.explore("start", "uses");
    assert!(!uses.contains("0 names used"), "{uses}");
    assert!(!uses.contains("src/a.ts:2"), "{uses}");
    // the file the answer looked at first, then every other one that changed
    assert!(
        uses.contains("changed since indexed: src/a.ts, docs/later.md, src/g.ts\n"),
        "{uses}"
    );
    let (_, outline) = f.explore("src/a.ts", "outline");
    assert!(!outline.contains("start  2  "), "{outline}");
    assert!(!outline.contains("definitions\n"), "{outline}");
    assert!(outline.contains("not answered"), "{outline}");
    for document in ["docs/later.md", "docs/gone.md"] {
        let (_, drift) = f.explore(document, "drift");
        assert!(!drift.contains("no drift"), "{drift}");
        assert!(drift.contains("not answered"), "{drift}");
    }
}

/// `nothing matches` is said only of what neither the graph, the text nor the disk has. A path is answered from the text,
/// a file that is not indexed with its reason, a name without a definition as such, and `uses` of a document lists its
/// links.
#[test]
fn explore_says_nothing_matches_only_where_nothing_has_it() {
    let f = Fixture::new();
    let padding = format!("// {}\n", "x".repeat(1000)).repeat(5200);
    let big = format!("{padding}export function far_away() {{}}\n");
    f.files(&[
        ("docs/lonely.md", "# Lonely\n"),
        ("src/lonely.ts", "export function solo() {}\n"),
        (
            "docs/use.md",
            "See docs/lonely.md for details and src/lonely.ts too.\n",
        ),
        (
            "src/use.ts",
            "// docs/lonely.md\nexport const where = \"src/lonely.ts\" + MAX_RETRIES;\n",
        ),
        (
            "docs/links.md",
            "[one](../src/use.ts)\n\n[two](nowhere.md)\n",
        ),
        ("src/big.ts", &big),
    ]);
    f.run("index");
    for path in ["docs/lonely.md", "src/lonely.ts"] {
        // without a view the path of an indexed file gets its outline
        for view in ["users", "impact"] {
            let (code, answer) = f.explore(path, view);
            assert_eq!(code, 0, "{answer}");
            assert!(answer.contains("docs/use.md\n"), "{answer}");
            assert!(!answer.contains("nothing matches"), "{answer}");
        }
    }
    // a lowercase word the text holds, asked for its users
    let (_, answer) = f.explore("retries", "users");
    assert!(
        answer.ends_with("nothing matches retries; try rg\n"),
        "{answer}"
    );
    let (code, answer) = f.explore("details", "users");
    assert_eq!(code, 0, "{answer}");
    assert!(
        answer.contains("\nno definition of details; lines that contain it:\ndocs/use.md\n"),
        "{answer}"
    );
    for view in ["uses", "path", "outline", "drift"] {
        // a path is asked about two names
        let of = |name: &str| match view {
            "path" => format!("{name} -> {name}"),
            _ => name.to_owned(),
        };
        let (code, answer) = f.explore(&of("MAX_RETRIES"), view);
        assert_eq!(code, 4, "{answer}");
        assert!(
            answer.contains("\nno definition of MAX_RETRIES; try rg\n"),
            "{answer}"
        );
        let (_, answer) = f.explore(&of("MAX_ABSENT"), view);
        assert!(
            answer.ends_with("nothing matches MAX_ABSENT; try rg\n"),
            "{answer}"
        );
    }
    for view in ["outline", "", "uses"] {
        let (_, answer) = f.explore("src/big.ts", view);
        assert!(
            answer.contains("\nnot indexed (too_large): src/big.ts\n"),
            "{view}: {answer}"
        );
    }
    let (_, answer) = f.explore("far_away", "");
    assert!(
        answer.contains("no indexed definition of far_away; "),
        "{answer}"
    );
    assert!(
        answer.contains("  text, not indexed (too_large)  "),
        "{answer}"
    );
    for (query, rows) in [
        (
            "docs/links.md",
            &[
                "  ../src/use.ts  1  exact  ->src/use.ts:1",
                "  nowhere.md  3  text, file not found  ->-",
            ][..],
        ),
        (
            "docs/links.md:3",
            &["  nowhere.md  3  text, file not found  ->-"][..],
        ),
    ] {
        let (code, answer) = f.explore(query, "uses");
        assert_eq!(code, 0, "{answer}");
        for row in rows {
            assert!(
                answer.lines().any(|l| l.starts_with(row)),
                "{row}: {answer}"
            );
        }
        assert!(
            !query.ends_with(":3") || !answer.contains("use.ts"),
            "{answer}"
        );
    }
}

/// A constant taken apart of `require()` is itself an open place, so it accounts for nothing that is linked to it: the
/// lines that use it are open too.
#[test]
fn explore_lists_the_lines_linked_to_a_binding_that_is_itself_open() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/m.js",
            "function parse(s) {\n  return s;\n}\nmodule.exports = { parse };\n",
        ),
        ("src/re.ts", "export const { parse } = require(\"./m\");\n"),
        (
            "src/far.ts",
            "import { parse } from \"./re\";\nexport const n = parse(\"x\");\n",
        ),
    ]);
    f.run("index");
    let (_, users) = f.explore("src/m.js:parse", "users");
    assert!(users.contains("src/far.ts:1"), "{users}");
    assert!(users.contains("src/far.ts:2"), "{users}");
    assert!(!users.contains("complete by name"), "{users}");
    let (_, path) = f.explore("n -> src/m.js:parse", "path");
    assert!(
        path.contains("\n  text, import not proven  src/far.ts:2"),
        "{path}"
    );
}

/// What an answer without a view leaves out is counted in lines, however many a document holds.
#[test]
fn explore_counts_the_lines_of_the_documents_it_drops() {
    let f = Fixture::new();
    let documents: Vec<(String, &str)> = (0..700)
        .map(|i| (format!("docs/d{i:03}.md"), "alpha\n\nalpha\n"))
        .collect();
    let mut files: Vec<(&str, &str)> = documents.iter().map(|d| (d.0.as_str(), d.1)).collect();
    files.push(("src/a.ts", "export function alpha() {}\n"));
    f.files(&files);
    f.run("index");
    let (_, answer) = f.explore("alpha", "");
    let listed = answer
        .lines()
        .filter(|l| l.starts_with("  document  "))
        .count();
    assert!(listed > 0 && listed < 700, "{answer}");
    let omitted = format!("omitted 0 uses, {} other lines\n", 2 * (700 - listed));
    assert!(answer.ends_with(&omitted), "{omitted}: {answer}");
}

/// A word that only the name of a file holds finds what the file defines.
#[test]
fn explore_finds_by_the_name_of_a_file() {
    let f = Fixture::new();
    f.files(&[("src/watcher.ts", "export function run() {}\n")]);
    f.run("index");
    let (code, answer) = f.explore("watcher", "");
    assert_eq!(code, 0, "{answer}");
    assert!(
        answer.contains("run  function  src/watcher.ts:1"),
        "{answer}"
    );
}

/// The files a caller names that no index takes are named back, on one line, with why.
#[test]
fn explore_names_the_fresh_paths_it_skipped() {
    let f = Fixture::new();
    f.files(&[
        ("src/a.ts", "export function target() {}\n"),
        (".gitignore", "out/\n"),
        ("out/x.ts", "target();\n"),
        ("blob.bin", "\0\0\0"),
    ]);
    f.run("index");
    for view in [&["--view", "users"][..], &["--view", "outline"], &[]] {
        let mut command = f.cmd("explore");
        command.arg(if view.contains(&"outline") {
            "src/a.ts"
        } else {
            "target"
        });
        for path in ["../outside.ts", "out/x.ts", "blob.bin"] {
            command.args(["--changed", path]);
        }
        let out = command.args(view).output().unwrap();
        let a = String::from_utf8(out.stdout).unwrap();
        let lines: Vec<_> = a
            .lines()
            .filter(|l| l.starts_with("fresh paths skipped: "))
            .collect();
        assert_eq!(lines.len(), 1, "{a}");
        for named in ["../outside.ts (", "out/x.ts (ignored)", "blob.bin (binary)"] {
            assert!(lines[0].contains(named), "{named}: {a}");
        }
        assert!(a.lines().next().unwrap().ends_with(", current"), "{a}");
    }
}

/// The outline of a document is its headings; of a file no language indexes, that it is not read.
#[test]
fn explore_outlines_headings_and_says_what_it_does_not_read() {
    let f = Fixture::new();
    f.files(&[
        ("docs/guide.md", "# Guide\n\ntext\n\n## Real use\n"),
        ("scripts/run.sh", "build() {\n  true\n}\n"),
    ]);
    f.run("index");
    for view in ["outline", ""] {
        let (_, guide) = f.explore("docs/guide.md", view);
        for row in [
            "  Guide  1  heading  # Guide",
            "  \"Real use\"  5  heading  ## Real use",
            "2 headings",
        ] {
            assert!(guide.lines().any(|l| l == row), "{row}: {guide}");
        }
        let (_, script) = f.explore("scripts/run.sh", view);
        assert!(
            script.contains("\nnot read (language not indexed): scripts/run.sh\n"),
            "{script}"
        );
        assert!(!script.contains("0 definitions"), "{script}");
    }
}

/// `drift` is asked about a document, a folder or everything: the references that no longer hold, by document.
#[test]
fn explore_gives_the_drift_of_a_folder_and_of_everything() {
    let f = Fixture::new();
    f.files(&[
        ("docs/a.md", "[x](nowhere.md)\n"),
        ("docs/sub/b.md", "[y](gone.md)\n"),
        ("docs/sound.md", "[z](a.md)\n"),
        ("sound/c.md", "# Sound\n"),
    ]);
    f.run("index");
    for folder in ["docs", "docs/", "."] {
        let (code, drift) = f.explore(folder, "drift");
        assert_eq!(code, 0, "{drift}");
        for part in [
            "docs/a.md\n  nowhere.md  1  file not found",
            "docs/sub/b.md\n  gone.md  1  file not found",
        ] {
            assert!(drift.contains(part), "{folder}: {part}: {drift}");
        }
        assert!(!drift.contains("sound.md"), "{drift}");
        assert_eq!(drift.contains("absent.md"), folder == ".", "{drift}");
    }
    let (_, drift) = f.explore("sound", "drift");
    assert!(drift.contains("\nno drift in sound/\n"), "{drift}");
    f.files(&[("sound/new.md", "[n](none.md)\n")]);
    let (_, drift) = f.explore("sound", "drift");
    assert!(!drift.contains("no drift"), "{drift}");
    assert!(drift.contains("not answered for sound/new.md"), "{drift}");
}

/// Free text is `rg`'s: an answer by words to three words or more says so first, with a command a shell takes as it is.
#[test]
fn explore_gives_the_command_that_finds_the_exact_text() {
    let f = Fixture::new();
    f.files(&[(
        "src/store.ts",
        "export function openStore() {}\nexport function storeTwice() {}\n",
    )]);
    f.run("index");
    for (query, piece) in [
        ("Cannot open the store twice", "Cannot open the store twice"),
        ("can't open the store", "t open the store"),
        ("can't open $store twice", "t open $store twice"),
        (r#"failed to open "store" file"#, "failed to open"),
        ("/api/store open now", "api/store open now"),
        (r"\-x is no store flag\", "x is no store flag"),
        (r"C:\tmp\store can not open", "store can not open"),
    ] {
        let (_, answer) = f.explore(query, "");
        let after_header = answer.split_once('\n').unwrap().1;
        let line = format!("literal search: rg -n -F -- '{piece}'\n");
        assert!(after_header.starts_with(&line), "{query}: {answer}");
        assert!(!answer.contains("exact text"), "{answer}");
    }
    let (_, answer) = f.explore("open store", "");
    assert!(!answer.contains("literal search"), "{answer}");
}

#[test]
fn explore_reads_a_path_however_it_is_written() {
    let f = Fixture::new();
    f.files(&[
        ("src/a.ts", "export function alpha() {}\n"),
        ("docs/guide.md", "[gone](missing.md)\n[a](../src/a.ts)\n"),
        (".gitignore", "build/\n"),
        ("build/out.js", "x\n"),
    ]);
    f.run("index");
    let root = f.0.join("한글").display().to_string();
    for path in [
        format!("{root}\\src\\a.ts"),
        format!("{root}/src/a.ts").replace('\\', "/"),
        format!(r"\\?\{root}\src\a.ts"),
        "src/a.ts/".to_owned(),
        "src/../src/a.ts".to_owned(),
        r".\SRC\a.ts".to_owned(),
    ] {
        let (code, outline) = f.explore(&path, "outline");
        assert_eq!(code, 0, "{path}: {outline}");
        assert!(
            outline.contains("\nsrc/a.ts\n  alpha  1  "),
            "{path}: {outline}"
        );
        let (_, users) = f.explore(&path, "users");
        assert!(users.contains("docs/guide.md\n"), "{path}: {users}");
    }
    for folder in ["docs", "DOCS", "Docs/", &format!("{root}\\docs\\")] {
        let (_, drift) = f.explore(folder, "drift");
        assert!(
            drift.contains("docs/guide.md\n  missing.md  1  file not found"),
            "{folder}: {drift}"
        );
    }
    let (_, drift) = f.explore("build", "drift");
    assert!(!drift.contains("no drift"), "{drift}");
    assert!(
        drift.contains("\nno indexed file under build/\n"),
        "{drift}"
    );
    let (_, outline) = f.explore("src/", "outline");
    assert!(outline.contains("\nsrc/ is a folder; "), "{outline}");
}

#[test]
fn explore_says_of_a_query_a_view_does_not_take_what_takes_it() {
    let f = Fixture::new();
    f.files(&[
        ("src/a.ts", "export function alpha() {}\n"),
        ("src/b.ts", "export const b = 1;\n"),
        ("src/README.md", "[b](b.ts)\n"),
        ("docs/guide.md", "# Setup\n[a](../src/a.ts)\n"),
        ("src/use.ts", "// see docs/guide.md and src/a.ts\n"),
    ]);
    f.run("index");
    for (query, view, said) in [
        ("src/a.ts", "uses", "src/a.ts is a file; "),
        ("src/a.ts -> alpha", "path", "src/a.ts is a file; "),
        ("alpha -> src/a.ts", "path", "src/a.ts is a file; "),
        ("alpha", "path", "view=path takes A -> B"),
        ("alpha -> ", "path", "view=path takes A -> B"),
        ("alpha", "outline", "alpha is a definition in src/a.ts; "),
        ("alpha", "drift", "alpha is a definition in src/a.ts; "),
        (
            "docs/guide.md#setup",
            "uses",
            "docs/guide.md#setup is a heading; ",
        ),
        (
            "docs/guide.md#setup",
            "outline",
            "docs/guide.md#setup is a heading; ",
        ),
    ] {
        let (_, answer) = f.explore(query, view);
        assert!(answer.contains(said), "{query} {view}: {answer}");
        for absent in ["no line names", "nothing matches", "no definition of"] {
            assert!(!answer.contains(absent), "{query} {view}: {answer}");
        }
    }
    // the one link to src/b.ts is in a file that changed: it is not searched, so nothing is said of it
    f.files(&[("src/README.md", "moved\n[b](b.ts)\n")]);
    let (_, users) = f.explore("src/b.ts", "users");
    assert!(!users.contains("link leads to it"), "{users}");
    assert!(
        users.contains("not answered for src/README.md\n"),
        "{users}"
    );
}

#[test]
fn explore_names_what_it_could_not_read_where_it_says_nothing() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.files(&[
        ("docs/locked.md", "[n](nowhere.md)\n"),
        ("docs/sound.md", "# Sound\n"),
    ]);
    f.run("index");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(f.0.join("한글/docs/locked.md"))
        .unwrap();
    let (_, users) = f.explore("zz_only_locked", "users");
    assert!(users.contains("not read ("), "{users}");
    let (_, drift) = f.explore("docs", "drift");
    assert!(!drift.contains("no drift"), "{drift}");
    assert!(drift.contains("not read ("), "{drift}");
    drop(locked);
    // a link into a file that cannot be read is not known to hold
    f.files(&[
        ("src/a.ts", "export function alpha() {}\n"),
        ("docs/into.md", "`src/a.ts#alpha`\n"),
    ]);
    f.run("index");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(f.0.join("한글/src/a.ts"))
        .unwrap();
    let (_, drift) = f.explore("docs/into.md", "drift");
    assert!(!drift.contains("no drift"), "{drift}");
    assert!(drift.contains("not answered for docs/into.md\n"), "{drift}");
    drop(locked);
}

#[test]
fn explore_calls_a_reference_broken_only_where_the_disk_has_it_so_too() {
    let f = Fixture::new();
    f.files(&[
        (".gitignore", "build/\n"),
        ("build/out.js", "x\n"),
        ("img/logo.png", "\u{89}PNG\0\0"),
        ("src/a.ts", "export function alpha() {}\n"),
        ("docs/my file.md", "# Mine\n"),
        ("docs/other.md", "# Other\n"),
        // a path written from the folder of its document, of which the graph makes no link
        ("docs/src/near.ts", "export const near = 1;\n"),
        (
            "docs/guide.md",
            "[logo](../img/logo.png) [built](../build/out.js) [mine](my%20file.md) [at](../src/a.ts#L1)\n\
             [src](../src) [cased](../IMG/logo.png) [past](../src/a.ts#L9)\n\
             [later](later.md) [part](other.md#new-part) `src/a.ts#beta` `src/near.ts`\n",
        ),
    ]);
    f.run("index");
    let (_, drift) = f.explore("docs/guide.md", "drift");
    for held in [
        "  ../img/logo.png  ",
        "build/out.js  ",
        "my%20file.md",
        "a.ts#L1  ",
        "  ../src  ",
        "  src/near.ts  ",
    ] {
        assert!(!drift.contains(held), "{held}: {drift}");
    }
    for broken in [
        "../IMG/logo.png  2  case differs",
        "../src/a.ts#L9  2  line out of range",
        "later.md  3  file not found",
        "other.md#new-part  3  anchor not found",
        "src/a.ts#beta  3  target not found",
    ] {
        assert!(drift.contains(broken), "{broken}: {drift}");
    }
    let (_, uses) = f.explore("docs/guide.md", "uses");
    assert!(
        uses.contains("../img/logo.png  1  text, not linked  ->-"),
        "{uses}"
    );
    // what was missing is there now, and nothing indexed it yet
    f.files(&[
        ("docs/later.md", "# Later\n"),
        ("docs/other.md", "# Other\n\n## New part\n"),
        (
            "src/a.ts",
            "export function alpha() {}\nexport function beta() {}\n",
        ),
    ]);
    let (_, drift) = f.explore("docs/guide.md", "drift");
    for gone in ["file not found", "anchor not found", "target not found"] {
        assert!(!drift.contains(gone), "{gone}: {drift}");
    }
    assert!(
        drift.contains("not answered for docs/guide.md\n"),
        "{drift}"
    );
}

#[test]
fn explore_says_without_a_view_which_users_it_does_not_list() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/a.ts",
            "export function alpha() {}\nexport function lone() {}\n",
        ),
        (
            "src/b.ts",
            "import { alpha } from \"./a\";\nexport const x = () => alpha();\n",
        ),
    ]);
    f.run("index");
    let more = "\nno user listed; view=users of a name lists the lines that are not linked\n";
    for query in ["lone", "the lone one"] {
        let (_, answer) = f.explore(query, "");
        assert!(answer.contains(more), "{query}: {answer}");
    }
    let (_, answer) = f.explore("alpha", "");
    assert!(!answer.contains("no user listed"), "{answer}");
    f.files(&[(
        "src/b.ts",
        "// moved down\nimport { alpha } from \"./a\";\nexport const x = () => alpha();\n",
    )]);
    for query in ["alpha", "the alpha one"] {
        let (_, answer) = f.explore(query, "");
        assert!(
            answer.contains("not answered for src/b.ts\n"),
            "{query}: {answer}"
        );
    }
}

#[test]
fn explore_shows_the_open_call_that_names_the_goal_first() {
    let f = Fixture::new();
    let mut lone = String::from("export async function lone(x: any) {\n");
    for i in 0..8 {
        lone += &format!("  x.other{i}();\n");
    }
    lone += "  const g = await import(\"./goal\");\n  return g.goal();\n}\n";
    f.files(&[
        ("src/lone.ts", &lone),
        ("src/goal.ts", "export function goal() {}\n"),
    ]);
    f.run("index");
    let (_, path) = f.explore("lone -> goal", "path");
    let first = path.split_once("nearest first:\n").unwrap().1;
    assert!(
        first.lines().next().unwrap().ends_with("return g.goal();"),
        "{path}"
    );
    assert!(path.contains("  text, unknown receiver  "), "{path}");
    // a module is shown by its whole name
    let (_, answer) = f.explore("goal", "");
    assert!(
        answer.contains("\ngoal.ts  module  src/goal.ts:1\n"),
        "{answer}"
    );
}

#[test]
fn explore_drift_takes_for_held_only_what_the_disk_still_has() {
    let f = Fixture::new();
    f.files(&[
        ("README.md", "See the [examples](examples) folder.\n"),
        ("examples/one.ts", "export const one = 1;\n"),
        ("docs/src/near.ts", "export const near = 1;\n"),
        ("src/a.ts", "export function alpha() {}\n"),
        ("docs/guide.md", "`src/near.ts`\n"),
    ]);
    f.run("index");
    fs::remove_dir_all(f.0.join("한글/examples")).unwrap();
    fs::remove_file(f.0.join("한글/docs/src/near.ts")).unwrap();
    for (query, row) in [
        ("README.md", "  examples  1  file not found"),
        ("docs/guide.md", "  src/near.ts  1  file not found"),
        (".", "  examples  1  file not found"),
    ] {
        let (_, drift) = f.explore(query, "drift");
        assert!(drift.contains(row), "{query}: {drift}");
        assert!(drift.lines().next().unwrap().ends_with("stale"), "{drift}");
    }
    let (_, uses) = f.explore("README.md", "uses");
    assert!(uses.contains("examples  1  text, file not found"), "{uses}");
}

#[test]
fn explore_impact_does_not_call_a_member_unused() {
    let f = Fixture::new();
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "fn release() {}\npub struct Guard;\nimpl Drop for Guard {\n    fn drop(&mut self) {\n        release();\n    }\n}\npub fn hold() {\n    let _g = Guard;\n}\n",
        ),
        (
            "web/box.ts",
            "export function setup() {}\nexport class Box {\n  constructor() {\n    setup();\n  }\n}\nexport function make() {\n  return new Box();\n}\n",
        ),
        (
            "web/a.ts",
            "export function goal() {}\nclass A { run() { return goal(); } }\n",
        ),
        ("web/b.ts", "export function run(x: any) { x.run(); }\n"),
    ]);
    f.run("index");
    for (query, member) in [
        ("setup", "Box.constructor"),
        ("release", "Guard::drop"),
        ("goal", "A.run"),
    ] {
        let (_, impact) = f.explore(query, "impact");
        assert!(!impact.contains("no user ("), "{query}: {impact}");
        let end = format!("\nno linked user, a member or named on other lines: 1: {member}\n");
        assert!(impact.contains(&end), "{query}: {impact}");
    }
    let (code, typed) = f.explore("Guard::drop", "users");
    assert_eq!(code, 0, "{typed}");
}

#[test]
fn explore_names_the_holder_no_index_reads_and_ends_absences_with_rg() {
    let f = Fixture::new();
    f.files(&[
        ("scripts/deploy.rb", "def deploy_app_now\nend\n"),
        ("src/lonely.ts", "export const lonely = 1;\n"),
        ("docs/notes.md", "The file src\\lonely.ts is old.\n"),
    ]);
    f.run("index");
    for view in ["", "users"] {
        let (_, answer) = f.explore("deploy_app_now", view);
        assert!(
            answer.contains("not read (language not indexed): scripts/deploy.rb\n"),
            "{answer}"
        );
    }
    let (_, answer) = f.explore("src/lonely.ts", "users");
    assert!(
        answer.contains("\nno line names src/lonely.ts, and no indexed link leads to it; try rg\n"),
        "{answer}"
    );
}

#[test]
fn explore_marks_every_use_of_a_line() {
    let f = Fixture::new();
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "pub mod a { pub fn go() {} }\npub mod b { pub fn go() {} }\npub fn both() { a::go(); b::go(); }\npub fn h() { a::go(); } pub fn k() { a::go(); }\n",
        ),
    ]);
    f.run("index");
    let (_, users) = f.explore("go", "users");
    assert!(users.contains("\n  both  3  exact:1,2  "), "{users}");
    assert!(users.contains("\n  h,k  4  exact:1  "), "{users}");
    assert!(users.contains("\n3 definitions, 2 lines, "), "{users}");
}

#[test]
fn explore_reads_again_a_file_that_held_no_text_when_indexed() {
    let f = Fixture::new();
    f.files(&[
        ("pkg/lib.py", "def target():\n    pass\n"),
        ("pkg/use.py", "\0\0\n"),
    ]);
    f.run("index");
    f.files(&[("pkg/use.py", "from pkg.lib import target\ntarget()\n")]);
    let (_, users) = f.explore("target", "users");
    assert!(!users.contains("\nno users"), "{users}");
    assert!(users.contains("pkg/use.py"), "{users}");
}

// a segment of an MPEG transport stream, which no encoding reads, and text with NUL bytes
const SEGMENT: &[u8] = &[0x47, 0x40, 0x00, 0x10, 0xff, 0xfe, 0x80, 0x81, 0x00, b'\n'];
const WITH_NUL: &[u8] = b"abc\0\0\0 target \0\n";

#[test]
fn explore_passes_over_a_file_that_is_still_binary() {
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        ("src/u.ts", "import { target } from \"./t\";\ntarget();\n"),
        ("media/seg0.ts", ""),
        ("media/zero.ts", ""),
    ]);
    fs::write(f.0.join("한글/media/seg0.ts"), SEGMENT).unwrap();
    fs::write(f.0.join("한글/media/zero.ts"), WITH_NUL).unwrap();
    f.run("index");
    let (_, users) = f.explore("target", "users");
    assert!(users.contains("graph 1, current\n"), "{users}");
    assert!(users.contains("\ncomplete by name"), "{users}");
    assert!(!users.contains("media/"), "{users}");
    let (_, none) = f.explore("nosuchname_xy", "users");
    assert!(none.contains("\nnothing matches"), "{none}");
    assert!(!none.contains("media/"), "{none}");
}

#[test]
fn explore_names_a_file_that_was_text_and_is_binary_now() {
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        ("src/v.ts", "import { target } from \"./t\";\ntarget();\n"),
    ]);
    f.run("index");
    fs::write(f.0.join("한글/src/v.ts"), WITH_NUL).unwrap();
    let (_, users) = f.explore("target", "users");
    assert!(users.contains("graph 1, stale\n"), "{users}");
    assert!(users.contains("changed since indexed: src/v.ts"), "{users}");
    assert!(!users.contains("\ncomplete by name"), "{users}");
}

#[test]
fn explore_says_stale_where_a_file_it_holds_is_no_text_any_more() {
    for why in ["unsupported_encoding", "too_large", "not_a_file"] {
        let f = Fixture::new();
        f.files(&[
            ("src/t.ts", "export function target() {}\n"),
            (
                "src/v.ts",
                "import { target } from \"./t\";\nexport function caller() {\n  target();\n}\n",
            ),
            ("docs/d.md", "[c](../src/v.ts#caller)\n"),
        ]);
        f.run("index");
        let path = f.0.join("한글/src/v.ts");
        match why {
            "too_large" => fs::write(&path, vec![b' '; 5 << 20]).unwrap(),
            "not_a_file" => {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }
            _ => fs::write(&path, SEGMENT).unwrap(),
        }
        for (query, view) in [
            ("target", "users"),
            ("target", ""),
            ("caller", "uses"),
            ("src/v.ts", "outline"),
            ("caller -> target", "path"),
            ("docs", "drift"),
            ("nosuchname_xy", ""),
        ] {
            let (_, said) = f.explore(query, view);
            assert!(said.contains("graph 1, stale\n"), "{said}");
            assert!(
                said.contains(&format!("not read ({why}): src/v.ts")),
                "{said}"
            );
        }
    }
}

#[test]
fn explore_takes_what_it_cannot_read_and_never_could_for_unchanged() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        ("src/latin.ts", ""),
        ("src/locked.ts", "// target\n"),
    ]);
    // no encoding reads it, when it is indexed as later
    fs::write(f.0.join("한글/src/latin.ts"), b"// caf\xe9 target\n").unwrap();
    f.run("index");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(f.0.join("한글/src/locked.ts"))
        .unwrap();
    for (query, view) in [("target", "users"), ("src/latin.ts", "outline")] {
        let (_, said) = f.explore(query, view);
        assert!(said.contains("graph 1, current\n"), "{said}");
        assert!(said.contains("src/latin.ts"), "{said}");
    }
    let (_, users) = f.explore("target", "users");
    assert!(users.contains("src/locked.ts"), "{users}");
    drop(locked);
}

#[test]
fn explore_drift_calls_nothing_changed_that_did_not() {
    let f = Fixture::new();
    f.files(&[
        ("build/out.js", "a\nb\nc\nd\n"),
        ("src/big.ts", ""),
        ("media/seg.ts", ""),
        ("src/t.ts", "export function target() {}\n"),
        (
            "docs/d.md",
            "[a](../build/out.js#L3) [b](../src/big.ts#L1) [c](../media/seg.ts#L1) [d](../src#x) [e](../src/t.ts#L1)\n",
        ),
        ("docs/notes.md", "See `src/a.ts#alpha` for it.\n"),
        ("docs/src/a.ts", "export function alpha() {}\n"),
    ]);
    fs::write(f.0.join("한글/src/big.ts"), vec![b' '; 5 << 20]).unwrap();
    fs::write(f.0.join("한글/media/seg.ts"), SEGMENT).unwrap();
    f.run("index");
    for doc in ["docs/d.md", "docs/notes.md"] {
        let (_, uses) = f.explore(doc, "uses");
        assert!(uses.contains("graph 1, current\n"), "{uses}");
        assert!(!uses.contains("changed since indexed"), "{uses}");
    }
    let (_, uses) = f.explore("docs/d.md", "uses");
    assert_eq!(uses.matches("text, not linked").count(), 5, "{uses}");
    let (_, drift) = f.explore("docs/d.md", "drift");
    assert!(drift.contains("\nno drift in docs/d.md\n"), "{drift}");
    // the name in a file the graph did not link to it was not looked for
    let (_, uses) = f.explore("docs/notes.md", "uses");
    assert!(uses.contains("text, not checked"), "{uses}");
}

#[test]
fn explore_drift_names_the_changed_file_it_cannot_answer_for() {
    let f = Fixture::new();
    f.files(&[
        ("src/v.ts", "export function caller() {}\n"),
        ("src/w.ts", "export function other() {}\n"),
        ("docs/l.md", "[l](../src/v.ts#L99)\n"),
        ("docs/m.md", "See `src/w.ts#later_name` for it.\n"),
        ("docs/n.md", "[n](new.md#part)\n"),
    ]);
    f.run("index");
    f.files(&[
        ("src/v.ts", "export function caller() {}\n// more\n"),
        ("src/w.ts", "export function later_name() {}\n"),
        ("docs/new.md", "# Part\n"),
    ]);
    for (doc, changed) in [
        ("docs/l.md", "src/v.ts"),
        ("docs/m.md", "src/w.ts"),
        ("docs/n.md", "docs/new.md"),
    ] {
        for view in ["drift", "uses"] {
            let (_, said) = f.explore(doc, view);
            assert!(said.contains("graph 1, stale\n"), "{said}");
            assert!(said.contains("changed since indexed: "), "{said}");
            assert!(said.contains(changed), "{said}");
        }
    }
}

#[test]
fn explore_counts_no_changed_data_file_under_current() {
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        ("data/list.csv", "a\n"),
    ]);
    f.run("index");
    f.files(&[("data/list.csv", "target\nquux_word\n")]);
    for (query, view) in [("target", "users"), ("quux_word", "")] {
        let (_, said) = f.explore(query, view);
        assert!(said.contains("data files: 1 line"), "{said}");
        assert!(said.contains("graph 1, stale\n"), "{said}");
        assert!(
            said.contains("changed since indexed: data/list.csv"),
            "{said}"
        );
    }
}

#[test]
fn explore_lists_no_link_into_a_changed_file_under_current() {
    let f = Fixture::new();
    f.files(&[
        ("src/v.ts", "export function caller() {}\n"),
        ("docs/d.md", "[c](../src/v.ts#caller) [f](../src/v.ts)\n"),
    ]);
    f.run("index");
    for (change, says) in [
        (
            Some("export function renamed() {}\n"),
            "changed since indexed: src/v.ts",
        ),
        // a file that is gone since the index is named the same way
        (None, "changed since indexed: src/v.ts"),
    ] {
        match change {
            Some(text) => f.files(&[("src/v.ts", text)]),
            None => fs::remove_file(f.0.join("한글/src/v.ts")).unwrap(),
        }
        let (_, said) = f.explore("src/v.ts", "users");
        assert!(said.contains("links to src/v.ts:"), "{said}");
        assert!(said.contains("graph 1, stale\n"), "{said}");
        assert!(said.contains(says), "{said}");
    }
}

#[test]
fn explore_path_says_no_change_of_a_file_it_could_not_read() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function goal() {}\n"),
        (
            "src/b.ts",
            "import { goal } from \"./t\";\nexport function mid() {\n  goal();\n}\n",
        ),
        (
            "src/a.ts",
            "import { mid } from \"./b\";\nexport function top() {\n  mid();\n}\n",
        ),
    ]);
    f.run("index");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(f.0.join("한글/src/b.ts"))
        .unwrap();
    let (_, said) = f.explore("top -> goal", "path");
    assert!(said.contains("graph 1, current\n"), "{said}");
    assert!(said.contains("text, not checked  src/b.ts"), "{said}");
    assert!(!said.contains("changed since indexed"), "{said}");
    drop(locked);
}

#[test]
fn explore_overview_lists_no_line_of_a_changed_document_under_current() {
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        ("docs/d.md", "target is here.\n"),
    ]);
    f.run("index");
    f.files(&[("docs/d.md", "moved.\ntarget is here.\n")]);
    let (_, said) = f.explore("target", "");
    assert!(said.contains("document  docs/d.md:2"), "{said}");
    assert!(said.contains("graph 1, stale\n"), "{said}");
    assert!(said.contains("changed since indexed: docs/d.md"), "{said}");
}

#[test]
fn explore_keeps_each_impl_block_with_its_own_type() {
    let f = Fixture::new();
    let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    let (a, c) = (manifest("a"), manifest("c"));
    let b = manifest("b") + "edition = \"2021\"\n[dependencies]\na = { path = \"../a\" }\n";
    let block = |of: &str, from: &str| {
        format!(
            "impl Foo {{\n    pub fn {of}(&self) {{\n        {from}();\n    }}\n}}\nfn {from}() {{}}\n"
        )
    };
    f.files(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\n"),
        ("a/Cargo.toml", &a),
        (
            "a/src/lib.rs",
            // (a macro call leaves the graph unable to say that `outside` is external)
            &format!(
                "pub struct Foo;\n{}macro_rules! gen {{ () => {{}} }}\ngen!();\nimpl Default for outside::Foo {{\n    fn default() -> Self {{\n        from_a()\n    }}\n}}\n",
                block("run", "from_a")
            ),
        ),
        ("b/Cargo.toml", &b),
        (
            "b/src/lib.rs",
            &format!(
                "pub struct Foo;\npub mod more;\nmod cross {{\n    use a::Foo;\n    pub trait Tr {{\n        fn t();\n    }}\n    impl Tr for Foo {{\n        fn t() {{}}\n    }}\n}}\n{}",
                block("run", "from_b")
            ),
        ),
        // a block in another file than its type, and one that nothing but its crate places
        (
            "b/src/more.rs",
            &format!("use crate::Foo;\n{}", block("extra", "from_more")),
        ),
        (
            "b/src/loose.rs",
            &format!("mod inner {{\n{}}}\n", block("loose", "from_loose")),
        ),
        ("c/Cargo.toml", &c),
        (
            "c/src/lib.rs",
            "use outside::Foo;\nimpl Default for Foo {\n    fn default() -> Self {\n        from_c()\n    }\n}\nfn from_c() {}\n#[cfg(windows)]\npub struct Twice;\n#[cfg(unix)]\npub struct Twice;\nimpl Twice {}\n",
        ),
    ]);
    f.run("index");
    let (_, uses) = f.explore("Foo", "uses");
    // each row stands under the file that holds its line
    let mut file = "";
    let mut under = std::collections::BTreeMap::new();
    for line in uses.lines() {
        match line.strip_prefix("  ") {
            Some(row) => {
                under.insert(row.split("  ").next().unwrap(), file);
            }
            None => file = line,
        }
    }
    for (name, path) in [
        ("from_a", "a/src/lib.rs"),
        ("from_b", "b/src/lib.rs"),
        ("from_more", "b/src/more.rs"),
        ("from_loose", "b/src/loose.rs"),
        ("from_c", "c/src/lib.rs"),
    ] {
        assert_eq!(under.get(name), Some(&path), "{name}: {uses}");
    }
    // a block whose type is no definition here is one of its own: of an external type (another crate's is one, and
    // the block's crate has a type of the name), or of one the header names by a path
    assert!(uses.contains("\nFoo  impl  b/src/lib.rs:8\n"), "{uses}");
    assert!(uses.contains("\nFoo  impl  c/src/lib.rs:2\n"), "{uses}");
    assert!(uses.contains("\nFoo  impl  a/src/lib.rs:10\n"), "{uses}");
    assert_eq!(uses.matches("\nFoo  impl  ").count(), 3, "{uses}");
    assert_eq!(uses.matches("\nFoo  struct  ").count(), 2, "{uses}");
    // of two types of one name in one file, neither is taken for the block's
    let (code, twice) = f.explore("Twice", "uses");
    assert!(
        twice.contains("\nTwice  impl  c/src/lib.rs:12\n"),
        "{twice}"
    );
    assert_eq!(code, 3, "{twice}");
}

#[test]
fn explore_exits_3_for_a_path_of_a_name_with_several_definitions() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/a.ts",
            "export function goal() {}\nexport function start() {\n  goal();\n}\nexport function lonely() {}\nexport function single() {}\n",
        ),
        ("src/b.ts", "export function start() {}\nexport function lonely() {}\n"),
        ("src/c.ts", "export function opens(x: any) {\n  x.goal();\n}\n"),
        ("src/d.ts", "export function opens() {}\n"),
    ]);
    f.run("index");
    for (query, says) in [
        ("start -> goal", "route 1 of 1"),
        ("opens -> goal", "open end"),
        ("lonely -> goal", "no linked path from"),
        ("single -> lonely", "no linked path from"),
    ] {
        let (code, said) = f.explore(query, "path");
        assert!(said.contains(says), "{said}");
        assert_eq!(code, 3, "{said}");
    }
    let (code, said) = f.explore("single -> goal", "path");
    assert_eq!(code, 0, "{said}");
}

#[test]
fn explore_is_not_complete_while_the_git_index_cannot_be_read() {
    const LINE: &str = "\nnot read (git index): tracked, ignored files may be missing\n";
    for case in [
        "no repository",
        "readable",
        "unreadable at the sweep",
        "unreadable since",
    ] {
        let f = Fixture::new();
        f.files(&[
            (".gitignore", "built/\n"),
            ("built/x.ts", "export const x = 1;\n"),
            (
                "src/t.ts",
                "export function target() {}\nexport function lone() {}\nexport function makeWidgetFrame() {}\n\
                 export function mid() {\n  target();\n}\n",
            ),
            ("src/u.ts", "import { target } from \"./t\";\ntarget();\n"),
        ]);
        let root = f.0.join("한글");
        if case != "no repository" {
            for args in [&["init", "-q"][..], &["add", "src/t.ts"]] {
                let git = Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(
                    git.status.success(),
                    "{}",
                    String::from_utf8_lossy(&git.stderr)
                );
            }
        }
        let damage = || fs::write(root.join(".git/index"), b"not an index").unwrap();
        if case == "unreadable at the sweep" {
            damage();
        }
        f.run("index");
        if case == "unreadable since" {
            damage();
        }
        let unknown = case.starts_with("unreadable");
        for (query, view) in [
            ("target", "users"),
            ("target", "impact"),
            ("lone", "users"),
            ("nosuchname_xy", "users"),
            ("target", ""),
            ("lone", ""),
            ("nosuchname_xy", ""),
            // a name the text does not hold, answered by its words after the look through the root
            ("widgetMake", ""),
        ] {
            let (_, said) = f.explore(query, view);
            if query == "widgetMake" {
                assert!(said.contains("makeWidgetFrame  function"), "{said}");
            }
            assert_eq!(said.contains(LINE), unknown, "{case}: {said}");
            if (query, view) == ("target", "impact") {
                assert_eq!(said.contains("\nno user ("), !unknown, "{case}: {said}");
            }
            if unknown {
                assert!(!said.contains("\ncomplete by name"), "{case}: {said}");
                assert!(!said.contains("\nno users"), "{case}: {said}");
            }
        }
        if !unknown {
            assert!(
                f.explore("target", "users")
                    .1
                    .contains("\ncomplete by name")
            );
            assert!(f.explore("lone", "users").1.contains("\nno users"));
        }
        // after a sweep that met it, every answer says so
        if case == "unreadable at the sweep" {
            for (query, view) in [("target", ""), ("src/t.ts", "outline"), ("target", "uses")] {
                let (_, said) = f.explore(query, view);
                assert!(said.contains(LINE), "{said}");
            }
        }
    }
}

/// A call that is to a link outside is still an open end where its code is in the repository: into another package of
/// the workspace, under whatever name, and what a macro may call. What leaves the repository is none.
#[test]
fn explore_path_keeps_open_a_call_into_the_workspace_or_inside_a_macro() {
    let f = Fixture::new();
    // too many types hold a `name` for the call of one to be linked
    let types: String = (0..12)
        .map(|i| format!("pub struct T{i};\nimpl T{i} {{\n    pub fn name(&self) {{}}\n}}\n"))
        .collect();
    let library = format!(
        "pub fn helper() {{}}\npub fn second() {{}}\npub fn info() {{}}\npub fn exit() {{}}\n\
         pub struct Foo;\nimpl Foo {{\n    pub fn new() -> Self {{\n        Foo\n    }}\n}}\n{types}"
    );
    f.files(&[
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"a\", \"b\"]\n",
        ),
        (
            "a/Cargo.toml",
            "[package]\nname = \"a-lib\"\nedition = \"2021\"\n",
        ),
        (
            "a/src/lib.rs",
            &library,
        ),
        (
            "b/Cargo.toml",
            "[package]\nname = \"b\"\nedition = \"2021\"\n[dependencies]\na-lib = { path = \"../a\" }\n\
             log = \"0.4\"\n[dependencies.other]\npackage = \"a-lib\"\npath = \"../a\"\n",
        ),
        (
            "b/src/lib.rs",
            "use a_lib::Foo;\nuse a_lib as renamed;\npub fn run() { a_lib::helper(); }\n\
             pub fn through() { renamed::helper(); }\npub fn other_name() { other::helper(); }\n\
             pub fn imported() { Foo::new(); }\npub fn block() { use a_lib::second; second(); }\n\
             pub fn leaves() { log::info(); drop(1); std::process::exit(0); }\n\
             pub fn printed() { println!(\"{:?}\", a_lib::helper()); }\n\
             pub fn show<X>(x: X) { println!(\"{}{}\", x.name(), x.name::<u8>()); }\n\
             pub fn wraps() { println!(\"{:?}{}\", Some(1), 2.to_string()); }\n\
             pub mod g {\n    use a_lib::*;\n    pub fn globbed() { drop(1); second(); }\n}\n",
        ),
        (
            "package.json",
            "{\"name\": \"test\", \"private\": true, \"workspaces\": [\"web/*\"]}\n",
        ),
        (
            "web/a/package.json",
            "{\"name\": \"@w/a\", \"main\": \"index.ts\"}\n",
        ),
        ("web/a/index.ts", "export function shout() {}\n"),
        ("web/b/package.json", "{\"name\": \"@w/b\"}\n"),
        (
            "web/b/index.ts",
            "import { shout } from \"@w/a\";\nimport * as all from \"@w/a\";\nimport z from \"zod\";\n\
             export function bare() { shout(); }\nexport function spaced() { all.shout(); }\n\
             export function gone() { z.object(); test(); }\n",
        ),
    ]);
    f.run("index");
    for (query, end) in [
        ("run -> helper", "external  b/src/lib.rs:3  "),
        ("through -> helper", "external  b/src/lib.rs:4  "),
        ("other_name -> helper", "external  b/src/lib.rs:5  "),
        ("imported -> new", "external  b/src/lib.rs:6  "),
        ("block -> second", "external  b/src/lib.rs:7  "),
        (
            "printed -> helper",
            "a macro may define it  b/src/lib.rs:9  ",
        ),
        (
            "show -> T3::name",
            "a macro may define it  b/src/lib.rs:10  ",
        ),
        ("globbed -> second", "external  b/src/lib.rs:14  "),
        ("bare -> shout", "external  web/b/index.ts:4  "),
        ("spaced -> shout", "external  web/b/index.ts:5  "),
    ] {
        let (_, path) = f.explore(query, "path");
        assert!(
            path.contains(&format!("\n  text, {end}")),
            "{query}: {path}"
        );
    }
    for (query, said) in [
        ("leaves -> helper", "no linked path from leaves to helper"),
        ("wraps -> helper", "no linked path from wraps to helper"),
        ("gone -> shout", "no linked path from gone to shout"),
    ] {
        let (_, path) = f.explore(query, "path");
        assert!(path.contains(&format!("\n{said}\n")), "{query}: {path}");
        assert!(!path.contains("open end"), "{query}: {path}");
    }
}

/// `no user` is said of a function only where nothing but its definitions names it: not where the other line is one a
/// manifest or a package seems to make up for, is in a language no extractor reads, or took the place of a definition.
#[test]
fn explore_impact_says_no_user_only_where_no_other_line_names_it() {
    let dependency: &[(&str, &str)] = &[
        (
            "Cargo.toml",
            "[package]\nname = \"p\"\nedition = \"2021\"\n[dependencies]\nlog = \"0.4\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn target() {}\npub fn log() {\n    target();\n}\npub fn top() {\n    assert!(log() == ());\n}\n",
        ),
    ];
    let crate_of_its_name: &[(&str, &str)] = &[
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"render\"]\n",
        ),
        (
            "render/Cargo.toml",
            "[package]\nname = \"render\"\nedition = \"2021\"\n",
        ),
        (
            "render/src/lib.rs",
            "pub fn target() {}\npub fn render() {\n    target();\n}\n",
        ),
        (
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nedition = \"2021\"\n[dependencies]\nrender = { path = \"../render\" }\n",
        ),
        ("app/src/main.rs", "fn main() {\n    render::render();\n}\n"),
    ];
    let other_language: &[(&str, &str)] = &[
        (
            "src/a.ts",
            "export function target() {}\nexport function helper() {\n  target();\n}\n",
        ),
        ("tools/run.sh", "helper\n"),
    ];
    // `b.ts` defines the name when it is indexed and calls it afterwards: as many lines as before
    let replaced: &[(&str, &str)] = &[
        (
            "src/a.ts",
            "export function target() {}\nexport function helper() {\n  target();\n}\n",
        ),
        ("src/b.ts", "export function helper() {}\n"),
    ];
    for (files, name, after) in [
        (dependency, "log", None),
        (crate_of_its_name, "render", None),
        (other_language, "helper", None),
        (replaced, "helper", Some(("src/b.ts", "helper();\n"))),
    ] {
        let f = Fixture::new();
        f.files(files);
        f.run("index");
        if let Some(after) = after {
            f.files(&[after]);
        }
        let (_, impact) = f.explore("target", "impact");
        assert!(!impact.contains("no user ("), "{name}: {impact}");
        let end = format!("\nno linked user, a member or named on other lines: 1: {name}\n");
        assert!(impact.contains(&end), "{name}: {impact}");
    }
}

/// A file that cannot be read may hold the use, so no function is said to have none.
#[test]
fn explore_impact_says_no_user_of_nothing_with_a_file_not_read() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.files(&[
        ("src/t.ts", "export function target() {}\n"),
        (
            "src/mid.ts",
            "import { target } from \"./t\";\nexport function mid() {\n  target();\n}\n",
        ),
    ]);
    f.run("index");
    let (_, impact) = f.explore("target", "impact");
    assert!(impact.contains("\nno user (1):\n  mid  "), "{impact}");
    // a program past the size cap is not linked, and is looked through as text
    for (call, said) in [
        ("other();", "\nno user (1):\n  mid  "),
        (
            "mid();",
            "\nno linked user, a member or named on other lines: 1: mid\n",
        ),
    ] {
        let big = format!(
            "{}void f(void) {{ {call} }}\n",
            "// filler\n".repeat(500_000)
        );
        f.files(&[("gen/big.c", &big)]);
        let (_, impact) = f.explore("target", "impact");
        assert!(impact.contains(said), "{call}: {impact}");
        assert!(
            impact.contains("\nnot read (too_large): gen/big.c\n"),
            "{impact}"
        );
    }
    fs::remove_file(f.0.join("한글").join("gen/big.c")).unwrap();
    f.files(&[("src/late.ts", "import { mid } from \"./mid\";\nmid();\n")]);
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(f.0.join("한글").join("src/late.ts"))
        .unwrap();
    let (_, impact) = f.explore("target", "impact");
    drop(locked);
    assert!(impact.contains("src/late.ts"), "{impact}");
    assert!(!impact.contains("no user ("), "{impact}");
    assert!(
        impact.contains("\nno linked user, and not every file was read: 1: mid\n"),
        "{impact}"
    );
}

/// A text answer is cut as the places of `users` are: lines of documents, comments and strings are no uses and go
/// first, then test lines become counts per file, and other lines counts per directory.
#[test]
fn explore_cuts_a_text_answer_as_the_places_of_users() {
    let f = Fixture::new();
    let documented: String = (0..400).map(|i| format!("- `APP_HOME` {i}\n")).collect();
    let tested = "    g(APP_HOME);\n".repeat(1200);
    let code = "fn f() {\n    g(APP_HOME);\n    // APP_HOME\n    h(\"APP_HOME\");\n}\n";
    f.files(&[("docs/guide.md", &documented), ("src/lib.rs", code)]);
    f.run("index");
    // source lines go from the end, as many as the budget needs, and no line goes while all the numbers fit
    let (_, answer) = f.explore("APP_HOME", "users");
    for expected in [
        "src/lib.rs\n  f  2  text  g(APP_HOME);\n",
        "  text  - `APP_HOME` 0\n",
        ",399,400  text\n",
        "\ncut: dropped source lines;",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    assert!(!answer.contains("\nomitted "), "{answer}");
    // past that, the lines that only name it go from the end, again only as many as needed
    let longer: String = (0..2000).map(|i| format!("- `APP_HOME` {i}\n")).collect();
    f.files(&[("docs/guide.md", &longer)]);
    let (_, answer) = f.explore("APP_HOME", "users");
    for expected in ["\ndocs/guide.md\n  -  1,2,3,", "\nomitted 0 uses, "] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    assert!(answer.len() > 3000 && !answer.contains(",2000"), "{answer}");
    f.files(&[("docs/guide.md", &documented)]);
    f.files(&[("tests/t.rs", &format!("fn t() {{\n{tested}}}\n"))]);
    let (_, answer) = f.explore("APP_HOME", "users");
    for expected in [
        "src/lib.rs\n  -  2  text\n",
        "\ntest lines, text:\n  tests/t.rs  1200 lines\n",
        "other lines",
        "\nomitted 1200 uses, 402 other lines\n",
    ] {
        assert!(answer.contains(expected), "{expected:?}\n{answer}");
    }
    let many = "    g(APP_HOME);\n".repeat(3000);
    f.files(&[("src/many.rs", &format!("fn many() {{\n{many}}}\n"))]);
    let (_, answer) = f.explore("APP_HOME", "users");
    assert!(
        answer.contains("\nunlinked lines, text:\n  src  "),
        "{answer}"
    );
    assert!(
        answer.contains("unlinked lines (counted per directory)")
            && !answer.contains("direct uses"),
        "{answer}"
    );
}

/// An answer without a view that leaves out the source of a further definition says so.
#[test]
fn explore_without_a_view_says_that_it_left_out_the_source_of_a_definition() {
    let f = Fixture::new();
    let big = |tag: &str| {
        let body: String = (0..25)
            .map(|i| format!("  const {tag}{i} = {i};\n"))
            .collect();
        format!("export function big() {{\n{body}}}\n")
    };
    let callers: String = (0..400)
        .map(|i| format!("export function caller{i}() {{\n  big();\n}}\n"))
        .collect();
    f.files(&[
        ("src/a.ts", &big("first")),
        ("src/b.ts", &big("second")),
        (
            "src/c.ts",
            &format!("import {{ big }} from \"./a\";\n{callers}"),
        ),
    ]);
    f.run("index");
    let (_, answer) = f.explore("big", "");
    assert!(answer.contains("const first24 = 24;"), "{answer}");
    assert!(!answer.contains("const second0 = 0;"), "{answer}");
    assert!(
        answer.contains("\ncut: dropped source lines; lines of one file: rg -n -w NAME FILE\n"),
        "{answer}"
    );
}

#[test]
fn explore_says_which_folder_it_could_not_list() {
    use std::os::windows::fs::OpenOptionsExt;
    // what lets a folder be opened at all
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let f = Fixture::new();
    f.files(&[("src/a.ts", "export function alpha() {}\n")]);
    f.run("index");
    f.files(&[("locked/new.ts", "alpha();\n")]);
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(BACKUP_SEMANTICS)
        .open(f.0.join("한글/locked"))
        .unwrap();
    let (_, users) = f.explore("alpha", "users");
    assert!(
        users.contains("not read (unavailable): locked/\n"),
        "{users}"
    );
    assert!(!users.contains("\ncomplete by name"), "{users}");
    assert!(!users.contains("\nno users"), "{users}");
    drop(locked);
}

#[test]
fn explore_says_what_to_do_where_there_is_no_index_yet() {
    let f = Fixture::new();
    let output = f.cmd("explore").arg("hello").output().unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        said.contains("the index is not built yet") && said.contains("provemap index"),
        "{said}"
    );
}

/// A place a document cites as `path:line` is that line, not the first of the file, and every line a `#L` fragment
/// names is looked for in the file, however its lines end.
#[test]
fn explore_gives_the_line_a_document_cites_and_checks_each_line_it_names() {
    let f = Fixture::new();
    let six: String = (1..=6).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
    let out = ["#L1-L999", "#L1-999", "#L1C2-L999C3", "#L999-L1", "#L7"];
    let held = ["#L1-L6", "#L1-6", "#L1C2-L3C1", "#L3-L1", "#L1C2", "#L6"];
    let linked: String = (out.iter().chain(&held))
        .map(|at| format!("[x](../src/a.rs{at})\n"))
        .collect();
    f.files(&[
        ("src/a.rs", &six),
        // a lone CR ends a line too
        ("src/cr.rs", "pub fn a() {}\r\r\rpub fn b() {}\r"),
        (
            "docs/r.md",
            &format!("{linked}[y](../src/cr.rs#L4)\n[z](../src/cr.rs#L5)\n"),
        ),
        ("docs/s.md", "[see](../src/a.rs:5)\nand `src/a.rs:4`\n"),
    ]);
    f.run("index");
    let (_, uses) = f.explore("docs/s.md", "uses");
    for row in ["  1  exact  ->src/a.rs:5  ", "  2  exact  ->src/a.rs:4  "] {
        assert!(uses.contains(row), "{row:?}\n{uses}");
    }
    let (_, drift) = f.explore("docs/r.md", "drift");
    for at in out {
        let row = format!("  ../src/a.rs{at}  ");
        assert!(
            drift
                .lines()
                .any(|l| l.starts_with(&row) && l.contains("  line out of range  ")),
            "{at}\n{drift}"
        );
    }
    for at in held {
        assert!(
            !drift.contains(&format!("(../src/a.rs{at})")),
            "{at}\n{drift}"
        );
    }
    assert!(!drift.contains("(../src/cr.rs#L4)"), "{drift}");
    assert!(drift.contains("  ../src/cr.rs#L5  "), "{drift}");
}

/// A file that was not read is named also where nothing that was read holds what is asked.
#[test]
fn explore_names_a_file_it_could_not_read_where_no_line_holds_the_query() {
    let f = Fixture::new();
    f.files(&[("src/a.rs", "pub fn parse_config() {}\n")]);
    fs::create_dir_all(f.0.join("한글/docs")).unwrap();
    // UTF-16 with half a surrogate pair, which no encoding reads
    fs::write(f.0.join("한글/docs/bad.md"), b"\xff\xfe\x00\xd8\x41\x00").unwrap();
    f.run("index");
    for (query, view) in [
        ("src/a.rs", "users"),
        ("Parse_Cfg", ""),
        ("Nothing_here", ""),
    ] {
        let (_, answer) = f.explore(query, view);
        assert!(
            answer.contains("\nnot read (unsupported_encoding): docs/bad.md\n"),
            "{query}\n{answer}"
        );
    }
}

/// A link that cites a line of a file leads to that file: it is listed with the other links to it, and no answer says
/// that no link leads there.
#[test]
fn explore_counts_a_link_to_a_line_of_a_file_as_a_link_to_the_file() {
    let f = Fixture::new();
    let six: String = (1..=6).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
    f.files(&[
        ("src/a.rs", &six),
        ("src/b.rs", &six),
        ("src/notes.md", "See [five](a.rs:5).\n"),
        (
            "docs/both.md",
            "[see](../src/b.rs:5)\n\nwhole: [w](../src/b.rs)\n",
        ),
        ("docs/title.md", "# Title\n"),
        ("docs/cites.md", "[x](title.md:1)\n"),
    ]);
    f.run("index");
    for view in ["users", "impact"] {
        for (path, rows) in [
            ("src/a.rs", &["  -  1  exact  See [five](a.rs:5)."][..]),
            (
                "src/b.rs",
                &[
                    "  -  1  exact  [see](../src/b.rs:5)",
                    "  -  3  exact  whole: [w](../src/b.rs)",
                ],
            ),
            ("docs/title.md", &["  -  1  exact  [x](title.md:1)"]),
        ] {
            let (code, answer) = f.explore(path, view);
            assert_eq!(code, 0, "{answer}");
            assert!(
                answer.contains(&format!("\nlinks to {path}:\n")),
                "{answer}"
            );
            for row in rows {
                assert!(answer.lines().any(|l| l == *row), "{row:?}\n{answer}");
            }
        }
    }
    // a link in a file that changed is not searched, so nothing is said of the links
    f.files(&[("src/notes.md", "changed\nSee [five](a.rs:5).\n")]);
    let (_, answer) = f.explore("src/a.rs", "users");
    assert!(!answer.contains("no indexed link"), "{answer}");
    assert!(answer.contains("src/notes.md"), "{answer}");
}

/// A data file that cannot be read is named where the answer would otherwise say that nothing has what is asked. A file
/// no language indexes is not named, and an answer that has something to say stays as it was.
#[test]
fn explore_names_a_data_file_it_could_not_read_where_nothing_else_has_the_name() {
    let f = Fixture::new();
    let big = format!(
        "[\n{}{{\"name\": \"zzq_marker_big\"}}\n]\n",
        "{\"name\": \"filler\"},\n".repeat(300_000)
    );
    f.files(&[
        ("src/a.ts", "export function other() { return 1; }\n"),
        ("data/big.json", &big),
        ("data/grown.yaml", "a: 1\n"),
        ("web/app.wasm", &big),
    ]);
    // UTF-16 with half a surrogate pair, which no encoding reads
    fs::write(f.0.join("한글/data/bad.json"), b"\xff\xfe\x00\xd8\x41\x00").unwrap();
    f.run("index");
    f.files(&[("data/grown.yaml", &big)]);
    for (query, view) in [
        ("zzq_marker_big", "users"),
        ("zzq_marker_big", "impact"),
        ("zzq_marker_big", "uses"),
        ("nothing at all here", ""),
        // the words of this one are those of a definition, which the answer then gives
        ("Other_Marker", ""),
        ("src/a.ts", "users"),
    ] {
        let (_, answer) = f.explore(query, view);
        for line in [
            "not read (too_large): data/big.json, data/grown.yaml",
            "not read (unsupported_encoding): data/bad.json",
        ] {
            assert!(answer.lines().any(|l| l == line), "{query}\n{answer}");
        }
        assert!(
            !answer.contains("app.wasm") && !answer.contains("filler"),
            "{query}\n{answer}"
        );
    }
    // no line of the grown file is asked about; it changed since the index all the same
    let (_, users) = f.explore("other", "users");
    behind(&users, "data/grown.yaml");
    assert_eq!(status(&users), BEHIND, "{users}");
    assert!(!users.contains("not read"), "{users}");
}

/// A definition in a part that does not parse can be missing from an outline, so the answer says which lines those are.
#[test]
fn explore_says_where_a_file_it_outlines_does_not_parse() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/m.ts",
            "export function first() {}\nfunction broken( {\nexport function last() {}\n",
        ),
        ("src/all.py", "def (:\n"),
        ("src/ok.ts", "export function fine() {}\n"),
        ("docs/h.md", "# T\n```\nfn x(\n"),
    ]);
    f.run("index");
    for (path, count) in [
        ("src/m.ts", "1 definition"),
        ("src/all.py", "0 definitions"),
    ] {
        let (_, outline) = f.explore(path, "outline");
        assert!(outline.lines().any(|l| l == count), "{outline}");
        let said = format!("not read (unparsed): {path}:");
        assert!(outline.lines().any(|l| l.starts_with(&said)), "{outline}");
    }
    for path in ["src/ok.ts", "docs/h.md"] {
        let (_, outline) = f.explore(path, "outline");
        assert!(!outline.contains("unparsed"), "{outline}");
    }
}

/// A declaration written among the tokens of a macro call is not in the graph, so it can be missing from an outline:
/// the answer says which lines those calls are.
#[test]
fn explore_says_which_macro_calls_of_an_outlined_file_write_declarations() {
    let f = Fixture::new();
    let many: String = (0..10)
        .map(|i| format!("wrap! {{ fn f{i}() {{}} }}\n"))
        .collect();
    let calls: String = (1..10)
        .map(|i| format!("thread_local! {{ static T{i}: u8 = 0; }}\n"))
        .collect();
    let past_the_cap = format!("{calls}pub fn ok() {{}}\nfn broken( {{\n");
    f.files(&[
        // in the body of a function and in an initializer, and in a `mod` and an `impl` inside a body
        (
            "src/body.rs",
            "pub fn f() {\n    thread_local! { static X: u8 = 0; }\n    struct Y;\n}\npub const C: u8 = {\n    wrap! { struct Z; }\n    0\n};\n",
        ),
        (
            "src/fnbody.rs",
            "pub struct S;\npub fn outer() {\n    mod m { wrap! { pub fn hidden() {} } }\n    impl super::S {\n        fn f() {}\n        wrap! { fn held() {} }\n    }\n}\n",
        ),
        // what does not parse keeps its place before the calls
        ("src/err.rs", &past_the_cap),
        // lines named once, where ranges overlap or meet on a line; ranges that only follow each other stay two
        (
            "src/overlap.rs",
            "wrap! {\n    fn a() {}\n} wrap! { fn b() {} }\n",
        ),
        (
            "src/errmulti.rs",
            "wrap! {\n    fn a() {}\n    fn b( ]\n    fn c() {}\n}\n",
        ),
        (
            "src/follow.rs",
            "wrap! {\n    fn a() {}\n}\nwrap! {\n    fn b() {}\n}\n",
        ),
        // what each form takes after the name, and a `const` that no open `<` holds
        (
            "src/local.rs",
            "pub fn outer() {\n    mod m { pub fn visible() {} }\n    struct Local;\n    impl Local { fn method() {} }\n}\n",
        ),
        (
            "src/forms.rs",
            "a! { static ref A: u8 = 0; }\nb! { static mut B: u8 = 0; }\nc! { struct C<T>(T); }\nd! { trait D: Send {} }\ne! { struct E where u8: Copy; }\nf! { mod f; }\ng! { impl X { const fn g<T>(t: T) {} } }\ndefine!(Foo, const BAR: u8 = 1 << 2;);\n",
        ),
        // a word and a name where the call, a group of its tokens or an argument ends
        (
            "src/handle.rs",
            "declare!(struct Handle);\ndeclare2!(struct Handle2, u32);\nnewtype!(pub struct M(f64));\nenum_of!(enum Color, Red, Green);\nfns!(fn alpha, fn beta);\nconst K: usize = sz!(fn y);\nb![type T];\nc! { static U }\npub fn z() {}\n",
        ),
        // a `const` after the parameters of generics in the same call
        (
            "src/after.rs",
            "define!(impl<const N: usize, const M: usize> A for B<N, M> {}, const BAR: u8 = 1);\n",
        ),
        // a `<` that no `>` closes in its group compares or shifts: the `const` after it declares
        (
            "src/stack.rs",
            "c!(X = 1 << 2, const N: u8 = 3);\nd!(a < b, const N: u8 = 3);\n",
        ),
        (
            "src/words.rs",
            "sql!(select type from t);\nquery!(a union b);\nraw!(&raw const x, &raw const a::B);\nsql! { select mod from t }\nbounds!(impl<T: Fn(u8) -> u8, const K: usize> Vec<(u8, u8)>);\nbounds!(<const N: usize, const M: usize>, <T, const K>);\nquery!(a union b, c union d);\nb!(<T> => <U, const N: usize>);\n",
        ),
        (
            "src/example.rs",
            "registry! {\n    /// Names seen so far.\n    static SEEN: Cell<u32> = Cell::new(0);\n    fn reset_seen() {}\n}\nthread_local! { static DEPTH: Cell<u8> = const { Cell::new(0) }; }\npub fn begin() {}\n",
        ),
        (
            "src/kinds.rs",
            "a! { pub struct A; }\nb! { enum B { X } }\nc! { union C { x: u8 } }\nd! { unsafe trait D {} }\ne! { type E = u8; }\nf!(pub(crate) const F: u8 = 1;);\ng! { mod g {} }\n",
        ),
        (
            "src/nested.rs",
            "mod inner {\n    wrap! { struct Held; }\n}\npub struct S;\nimpl S {\n    wrap! {\n        fn held() {}\n    }\n}\npub trait T {\n    wrap! { const HELD: u8; }\n}\n",
        ),
        ("src/many.rs", &many),
        (
            "src/both.rs",
            "wrap! { fn held() {} }\nfn broken( {\n",
        ),
        (
            "src/silent.rs",
            "log_all!(a, b);\npub fn begin() {\n    println!(\"{}\", 1);\n}\nmacro_rules! make {\n    ($name:ident) => {\n        fn $name() {}\n        struct $name;\n    };\n}\nmake!(one);\nsay! {\n    // fn in_comment\n    /* struct InComment; */\n    \"static IN_STRING\"\n    r#\"mod in_raw\"#\n}\ntypes!(&'static str, *const u8, * const T, fn(u8) -> u8, const { 1 }, const _: ());\nbounds!(<const N: usize>, <T, const M: usize>);\n",
        ),
    ]);
    f.run("index");
    for (path, count, lines) in [
        ("src/example.rs", "1 definition", "1-5,6"),
        ("src/kinds.rs", "0 definitions", "1,2,3,4,5,6,7"),
        ("src/nested.rs", "2 definitions", "2,6-8,11"),
        ("src/body.rs", "3 definitions", "2,6"),
        ("src/fnbody.rs", "3 definitions", "3,6"),
        ("src/err.rs", "1 definition", "1,2,3,4,5,6,7,11, 2 more"),
        ("src/overlap.rs", "0 definitions", "1-3"),
        ("src/errmulti.rs", "0 definitions", "1-5"),
        ("src/follow.rs", "0 definitions", "1-3,4-6"),
        ("src/forms.rs", "0 definitions", "1,2,3,4,5,6,7,8"),
        ("src/handle.rs", "2 definitions", "1,2,3,4,5,6,7,8"),
        ("src/after.rs", "0 definitions", "1"),
        ("src/stack.rs", "0 definitions", "1,2"),
        ("src/many.rs", "0 definitions", "1,2,3,4,5,6,7,8, 2 more"),
    ] {
        for view in ["outline", ""] {
            let (_, outline) = f.explore(path, view);
            assert!(outline.lines().any(|l| l == count), "{outline}");
            let said = format!("not read (unparsed): {path}:{lines}");
            assert!(outline.lines().any(|l| l == said), "{said}\n{outline}");
        }
    }
    // beside a part that does not parse, one line names both
    let (_, outline) = f.explore("src/both.rs", "outline");
    let said: Vec<_> = outline
        .lines()
        .filter(|l| l.starts_with("not read"))
        .collect();
    assert_eq!(said.len(), 1, "{outline}");
    assert!(
        said[0].starts_with("not read (unparsed): src/both.rs:1,"),
        "{outline}"
    );
    for path in ["src/silent.rs", "src/words.rs", "src/local.rs"] {
        let (_, outline) = f.explore(path, "outline");
        assert!(!outline.contains("not read"), "{outline}");
    }
    // the lines the graph has are not those of a file that changed
    f.files(&[("src/example.rs", "// moved\nregistry! { fn moved() {} }\n")]);
    let (_, outline) = f.explore("src/example.rs", "outline");
    assert!(
        outline
            .lines()
            .any(|l| l == "changed since indexed: src/example.rs"),
        "{outline}"
    );
    assert!(!outline.contains("unparsed"), "{outline}");
}

/// A name that only a macro call declares is not in the graph: what answers it does not say that the source has no
/// definition of it, and says which line may define it.
#[test]
fn explore_says_which_macro_call_may_define_a_name() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/lib.rs",
            "thread_local! {\n    static SEEN: u8 = 0;\n}\npub fn begin() { SEEN.with(|s| *s); }\n",
        ),
        (
            "src/own.rs",
            "pub struct Owner;\nimpl Owner {\n    wrap! { pub fn held() {} }\n}\npub fn call() { Owner::held(); }\n",
        ),
        // what may stand between the word and the name
        (
            "src/forms.rs",
            "lazy! { static ref LAZY: u8 = 0; }\nwrap! { fn r#match() {} }\n",
        ),
        // the name only stands in a call that declares something else
        ("src/other.rs", "wrap! { struct Holder { f: Only } }\nlog!(Only, fn other);\n"),
    ]);
    f.run("index");
    for (name, at) in [
        ("SEEN", "src/lib.rs:2"),
        ("held", "src/own.rs:3"),
        ("Owner::held", "src/own.rs:3"),
    ] {
        for view in ["", "users", "impact"] {
            let (code, answer) = f.explore(name, view);
            let said = format!(
                "\nno definition of {name} is indexed; a macro may define it: {at}\nlines that contain it:\n"
            );
            assert_eq!(code, 0, "{answer}");
            assert!(answer.contains(&said), "{said}\n{answer}");
        }
        let (code, uses) = f.explore(name, "uses");
        let said =
            format!("\nno definition of {name} is indexed; a macro may define it: {at}; try rg\n");
        assert_eq!(code, 4, "{uses}");
        assert!(uses.ends_with(&said), "{said}\n{uses}");
    }
    for (name, at) in [("LAZY", "src/forms.rs:1"), ("match", "src/forms.rs:2")] {
        let (_, uses) = f.explore(name, "uses");
        let said = format!("a macro may define it: {at}; try rg\n");
        assert!(uses.ends_with(&said), "{said}\n{uses}");
    }
    let (code, path) = f.explore("begin -> SEEN", "path");
    let said = "\nno definition of SEEN is indexed; a macro may define it: src/lib.rs:2; try rg\n";
    assert_eq!(code, 4, "{path}");
    assert!(path.ends_with(said), "{path}");
    // `file:name` is asked of that file only, and no line need hold it as written
    for view in ["users", "uses", "impact"] {
        let (code, answer) = f.explore("src/lib.rs:SEEN", view);
        let said = "\nnothing matches src/lib.rs:SEEN in the index; a macro may define it: src/lib.rs:2; try rg\n";
        assert_eq!(code, 4, "{answer}");
        assert!(answer.ends_with(said), "{answer}");
    }
    // another file, another owner, and a name that a call only holds are as they were
    for (query, said) in [
        (
            "src/own.rs:SEEN",
            "\nnothing matches src/own.rs:SEEN; try rg\n",
        ),
        (
            "Elsewhere::held",
            "\nnothing matches Elsewhere::held; try rg\n",
        ),
        ("Only", "\nno definition of Only; try rg\n"),
    ] {
        let (_, uses) = f.explore(query, "uses");
        assert!(uses.ends_with(said), "{said}\n{uses}");
    }
    let (_, only) = f.explore("Only", "users");
    assert!(
        only.contains("\nno definition of Only; lines that contain it:\n"),
        "{only}"
    );
    // of a file the index does not have, only the index is spoken for
    f.files(&[("src/new.rs", "// new\nwrap! { fn fresh() {} }\n")]);
    let (_, fresh) = f.explore("fresh", "");
    let said = "\nno indexed definition of fresh; a macro may define it: src/new.rs:2\nlines that contain it:\n";
    assert!(fresh.contains(said), "{fresh}");
    let (_, fresh) = f.explore("fresh", "uses");
    let said = "\nno definition of fresh is indexed; a macro may define it: src/new.rs:2; try rg\n\
                NOT complete, the index is behind the files\n";
    assert!(fresh.contains(said), "{fresh}");
}

/// Where an answer lists the lines, the heading names one place and counts the rest, so that it takes no row from an
/// answer near its budget; an answer without rows names eight.
#[test]
fn explore_names_one_macro_place_above_the_lines_it_lists() {
    let dir = format!("src/{}/{}", "a".repeat(40), "b".repeat(40));
    let uses: String = (0..6)
        .map(|i| format!("pub fn u{i}() {{ Big(); }}\n"))
        .collect();
    // `do` declares nothing: the answer of that tree is the one without the heading's places
    let tree = |word: &str| {
        let f = Fixture::new();
        for i in 0..10 {
            let text = format!("// x\nwrap! {{ {word} Big() {{}} }}\n{uses}");
            f.files(&[(&format!("{dir}/m{i}.rs"), &text)]);
        }
        f.run("index");
        f
    };
    let (declared, plain) = (tree("fn"), tree("do"));
    let rows = |answer: &str| {
        // on the heading's line, or under it
        let (_, rows) = answer.split_once("lines that contain it:\n").unwrap();
        rows.to_owned()
    };
    let (_, before) = plain.explore("Big", "users");
    // near the budget, with every line listed
    assert!(before.len() > 3200 && !before.contains("cut: "), "{before}");
    let (_, answer) = declared.explore("Big", "users");
    let said = format!(
        "\nno definition of Big is indexed; a macro may define it: {dir}/m0.rs:2, 9 more\n"
    );
    assert!(answer.contains(&said), "{said}\n{answer}");
    assert_eq!(rows(&answer), rows(&before).replace("do Big", "fn Big"));
    let (_, uses) = declared.explore("Big", "uses");
    let places: Vec<String> = (0..8).map(|i| format!("{dir}/m{i}.rs:2")).collect();
    let said = format!(
        "a macro may define it: {}, 2 more; try rg\n",
        places.join(", ")
    );
    assert!(uses.ends_with(&said), "{said}\n{uses}");
}

#[test]
fn explore_keeps_every_answer_within_its_budget() {
    let f = Fixture::new();
    f.files(&[("src/goal.ts", "export function goal() {}\n")]);
    for i in 0..300 {
        f.files(&[
            (&format!("src/run{i:03}.ts"), "export function run() {}\n"),
            (
                &format!("src/hit{i:03}.ts"),
                "import { goal } from \"./goal\";\nexport function hit() { goal(); }\n",
            ),
            (
                &format!("src/dyn{i:03}.ts"),
                "export function dyn(x: any) { x.lone(); }\n",
            ),
            // a link that does not spell the path, so that no line names it once the document changed
            (&format!("src/notes/d{i:03}.md"), "[t](../note.txt.ts)\n"),
        ]);
    }
    f.files(&[("src/note.txt.ts", "const k = 1;\n")]);
    f.run("index");
    let within = |answer: &str, budget: usize| {
        let length = answer.chars().count();
        assert!(length <= budget, "{length}: {answer}");
    };
    let counted = |answer: &str| answer.lines().filter(|l| *l == "295 more").count();

    // no route: the verdict and the count of the definitions left out, for both ends
    let (_, none) = f.explore("run -> run", "path");
    within(&none, 4000);
    assert!(
        none.contains("\nno linked path from run to run\n"),
        "{none}"
    );
    assert_eq!(counted(&none), 2, "{none}");
    let (_, wide) = f.explore("run -> run", "");
    within(&wide, 12_000);
    assert!(
        wide.contains("\nno linked path from run to run\n"),
        "{wide}"
    );
    let (_, open) = f.explore("dyn -> run", "path");
    within(&open, 4000);
    assert!(open.contains(" open ends, nearest first:\n"), "{open}");
    assert_eq!(counted(&open), 2, "{open}");
    // a route is not given up for the lines of what is asked from
    let (_, route) = f.explore("hit -> goal", "path");
    within(&route, 4000);
    assert!(route.contains("\nroute 1 of "), "{route}");

    // documents that changed since they were indexed: the list of what is not answered for counts them
    for i in 0..300 {
        f.files(&[(
            &format!("src/notes/d{i:03}.md"),
            "changed\n[t](../note.txt.ts)\n",
        )]);
    }
    let (_, users) = f.explore("src/note.txt.ts", "users");
    within(&users, 4000);
    assert!(
        users.contains("\nnot answered for src/notes/d000.md, "),
        "{users}"
    );
    assert!(users.contains(", 292 more\n"), "{users}");
}

/// Names of files long enough that eight of them pass the budget: what is left out is still said.
#[test]
fn explore_keeps_its_budget_however_long_the_paths_are() {
    let f = Fixture::new();
    let long = ["d".repeat(200), "e".repeat(200), "f".repeat(150)].join("/");
    f.files(&[("src/note.txt.ts", "const k = 1;\n")]);
    let documents: Vec<String> = (0..10).map(|i| format!("src/{long}/{i}.md")).collect();
    for path in &documents {
        f.files(&[(path, "[t](../../../note.txt.ts)\n")]);
    }
    f.run("index");
    for path in &documents {
        f.files(&[(path, "changed\n[t](../../../note.txt.ts)\n")]);
    }
    let (_, users) = f.explore("src/note.txt.ts", "users");
    assert!(users.chars().count() <= 4000, "{users}");
    assert!(
        users.contains("\ncut: dropped everything below; "),
        "{users}"
    );

    // a route through a name longer than the budget: nothing fits, and the two ends are still named
    let name = "n".repeat(5000);
    let code = format!(
        "export function a() {{ {name}(); }}\nfunction {name}() {{ b(); }}\nexport function b() {{}}\n"
    );
    f.files(&[("src/long.ts", code.as_str())]);
    f.run("index");
    let (_, path) = f.explore("a -> b", "path");
    assert!(path.chars().count() <= 4000, "{path}");
    assert!(path.contains("\na  function  src/long.ts:1\n"), "{path}");
}

/// A call that is written is a way, however it is written: to the function itself, or from a field whose decorator says
/// "static". What a `static` field or a package from a registry holds is none.
#[test]
fn explore_says_no_path_only_where_none_is_written() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/rec.ts",
            "export function rec(n: number) { if (n) { rec(n - 1); } }\nexport function solo() {}\n",
        ),
        ("src/goal.ts", "export function goal() {}\n"),
        (
            "src/deco.ts",
            "import { goal } from \"./goal\";\nfunction tag(s: string): any {}\nclass K { @tag(\"static\") x = goal(); }\nexport function makes() { new K(); }\nclass S { static y = goal(); }\nexport function other() { new S(); }\n",
        ),
        (
            "pkgs/one/package.json",
            "{\"name\":\"one\",\"dependencies\":{\"far\":\"^1.0.0\"}}\n",
        ),
        (
            "pkgs/one/index.ts",
            "import { three } from \"far\";\nexport function away() { three(); }\n",
        ),
        ("pkgs/two/package.json", "{\"name\":\"two\"}\n"),
        ("pkgs/two/index.ts", "export function two() {}\n"),
    ]);
    f.run("index");
    let (_, rec) = f.explore("rec -> rec", "path");
    assert!(rec.contains("\nroute 1 of 1, 1 hop:\n"), "{rec}");
    let (_, solo) = f.explore("solo -> solo", "path");
    assert!(
        solo.contains("\nno linked path from solo to solo\n"),
        "{solo}"
    );
    assert!(!solo.contains("open end"), "{solo}");
    let (_, makes) = f.explore("makes -> goal", "path");
    assert!(makes.contains("\nroute 1 of 1, "), "{makes}");
    // a `static` field is set when the class is defined
    let (_, other) = f.explore("other -> goal", "path");
    assert!(
        other.contains("\nno linked path from other to goal\n"),
        "{other}"
    );
    assert!(!other.contains("open end"), "{other}");
    // a package from a registry is outside
    let (_, away) = f.explore("away -> two", "path");
    assert!(
        away.contains("\nno linked path from away to two\n"),
        "{away}"
    );
    assert!(!away.contains("open end"), "{away}");
}

/// A base class is reached through the heritage clause, a hop with its own line and level: no chain reads stronger than
/// that step.
#[test]
fn explore_path_takes_a_base_class_as_a_hop_of_its_own() {
    let f = Fixture::new();
    f.files(&[
        ("src/goal.ts", "export function goal() {}\n"),
        (
            "src/b1.ts",
            "import { goal } from \"./goal\";\nexport class Base { constructor() { goal(); } }\n",
        ),
        ("src/b2.ts", "export class Base { constructor() {} }\n"),
        (
            "src/barrel.ts",
            "export * from \"./b1\";\nexport * from \"./b2\";\n",
        ),
        (
            "src/child.ts",
            "import { Base } from \"./barrel\";\nexport class Child extends Base {}\n\
             export function mk() { return new Child(); }\n",
        ),
        (
            "src/other.ts",
            "import { Gone } from \"./goal\";\nexport class Lost extends Gone {}\n\
             export function lose() { new Lost(); }\n\
             function mix() { return class {}; }\nexport const Made = mix();\n\
             export class Held extends Made {}\nexport function hold() { new Held(); }\n\
             export function name(c: unknown) { return c instanceof Child; }\n\
             import { Child } from \"./child\";\n",
        ),
    ]);
    f.run("index");
    // the base is one of two: the hop to it says so, between hops that are proven
    let (_, made) = f.explore("mk -> goal", "path");
    assert!(
        made.contains(
            "\nroute 1 of 1, 3 hops:\nsrc/child.ts\n  Child  3  exact  ->src/child.ts:2  "
        ),
        "{made}"
    );
    assert!(
        made.contains("\n  Base  2  possible  ->src/b1.ts:2  "),
        "{made}"
    );
    assert!(
        made.contains("\nsrc/b1.ts\n  goal  2  exact  ->src/goal.ts:1  "),
        "{made}"
    );
    let (_, asked) = f.explore("Child -> goal", "path");
    assert!(
        asked.contains("\nroute 1 of 1, 2 hops:\nsrc/child.ts\n  Base  2  possible  "),
        "{asked}"
    );
    // a base that is not linked, and one that a value holds, are open ends and no way on
    for (query, open) in [
        (
            "lose -> goal",
            "\n  text, target not found  src/other.ts:2  ",
        ),
        ("hold -> goal", "\n  text, callback  src/other.ts:6  "),
    ] {
        let (_, path) = f.explore(query, "path");
        assert!(path.contains("\nno linked path from "), "{query}: {path}");
        assert!(path.contains(open), "{query}: {path}");
    }
    // naming a class makes nothing, so it leads into no base
    let (_, named) = f.explore("name -> goal", "path");
    assert!(named.contains("\nno linked path from "), "{named}");
}

/// What a class of TypeScript or JavaScript runs when it is defined is no part of making one, which runs its
/// constructor, the values of its fields and what it extends. A chain that starts at the class holds every line of it.
#[test]
fn explore_path_runs_nothing_of_a_definition_by_making_one() {
    let f = Fixture::new();
    let once = [
        "block", "held", "key", "onfield", "onmethod", "mixed", "plain",
    ];
    let made = [
        "named",
        "computed",
        "quoted",
        "numbered",
        "parameter",
        "value",
    ];
    let lib: String = (once.iter().chain(&made))
        .map(|name| format!("export function {name}() {{}}\n"))
        .collect();
    f.files(&[
        ("src/lib.ts", lib.as_str()),
        (
            "src/a.ts",
            "import { block, held, key, onfield, onmethod, mixed, plain, named, computed, quoted, numbered, parameter, \
             value } from \"./lib\";\n\
             function dec(_: unknown) { return (a: unknown, b?: unknown) => {}; }\n\
             function mix(c: new () => object) { mixed(); return c; }\n\
             export class Plain { constructor() { plain(); } }\n\
             export class A {\n  static \"s\" = held();\n  static { block(); }\n  x = named();\n  [key()] = computed();\n  \
             \"a-b\" = quoted();\n  0 = numbered();\n  constructor(private p = parameter()) {}\n  \
             @dec(() => onfield()) y = value();\n  @dec(onmethod()) m() {}\n}\n\
             export function mk() { return new A(); }\n\
             export class M extends /* note */ mix(Plain) {}\nexport function mkM() { return new M(); }\n",
        ),
    ]);
    f.run("index");
    for name in made {
        let (_, path) = f.explore(&format!("mk -> {name}"), "path");
        assert!(path.contains("\nroute 1 of 1, "), "{name}: {path}");
    }
    for name in once {
        let asked = if name == "mixed" || name == "plain" {
            "M"
        } else {
            "A"
        };
        let of = if asked == "M" { "mkM" } else { "mk" };
        let (_, path) = f.explore(&format!("{of} -> {name}"), "path");
        assert!(
            path.contains("\nno linked path from "),
            "{of} {name}: {path}"
        );
        // the class holds the line, so a chain that starts at it has it; what only the base's constructor runs aside
        if name != "plain" {
            let (_, path) = f.explore(&format!("{asked} -> {name}"), "path");
            assert!(path.contains("\nroute 1 of "), "{asked} {name}: {path}");
        }
    }
    // the base a call gives is not linked, and the walk says so where it ends there
    let (_, path) = f.explore("mkM -> mixed", "path");
    assert!(path.contains("\n  text, callback  src/a.ts:17  "), "{path}");
}

/// JavaScript gives a constructor no symbol, nor a field or a method with a computed or string name: their lines are
/// the class's own. A chain that comes to the class runs all of them but what is known not to run by making one.
#[test]
fn explore_path_runs_the_lines_a_javascript_class_holds_for_what_it_makes() {
    let f = Fixture::new();
    let made = ["built", "given", "field", "value", "keyed", "iife"];
    let not = [
        "held",
        "iterated",
        "defined",
        "stored",
        "nested",
        "computed",
        "handed",
        "set",
        "kept",
        "yielded",
        "awaited",
        "generated",
    ];
    let lib: String = (made.iter().chain(&not).chain(&["quoted", "within"]))
        .map(|name| format!("export function {name}() {{}}\n"))
        .collect();
    f.files(&[
        ("src/lib.js", lib.as_str()),
        (
            "src/box.js",
            "import { built, given, field, value, keyed, iife, quoted, within, held, iterated, defined, stored, \
             nested, computed, handed, set, kept, yielded, awaited, generated } from \"./lib\";\n\
             export class Box {\n  constructor(a = given()) { built(); }\n  x = field();\n  [computed()] = value();\n  \
             o = { [keyed()]: 1 };\n  i = (() => iife())();\n  h = () => held();\n  \
             [Symbol.iterator]() { iterated(); }\n  static { defined(); class In { constructor() { nested(); } } new In(); }\n  \
             static \"s\" = stored();\n  [\"m\"](a = handed()) {}\n  set [\"p\"](v = set()) {}\n  \
             static \"t\"(a = kept()) {}\n  *[\"g\"](a = yielded()) {}\n  async \"a\"(a = awaited()) {}\n  \
             w = function* (a = generated()) {};\n}\n\
             export class Q { \"constructor\"(a = quoted()) { within(); } }\n\
             export function make() { new Q(); return new Box(); }\n",
        ),
        // no `extends` of or into a JavaScript class is linked; of a TypeScript one the base's own lines are walked too
        (
            "src/sub.ts",
            "export function handed() {}\nexport class Kept { [key()] = handed(); }\n\
             export class Sub extends Kept {}\nexport function makeSub() { return new Sub(); }\n\
             export function param() {}\nclass Held { [\"m\"](x = param()) {} }\nexport function mkHeld() { new Held(); }\n",
        ),
    ]);
    f.run("index");
    let (_, inherited) = f.explore("makeSub -> handed", "path");
    assert!(
        inherited.contains("\nroute 1 of 1, 3 hops:\n"),
        "{inherited}"
    );
    for query in ["make", "Box"] {
        for name in made {
            let (_, path) = f.explore(&format!("{query} -> {name}"), "path");
            assert!(path.contains("\nroute 1 of "), "{query} {name}: {path}");
        }
    }
    let (_, path) = f.explore("mkHeld -> param", "path");
    assert!(path.contains("\nno linked path from "), "{path}");
    // a constructor keeps all of itself, under a quoted name too
    for name in ["quoted", "within"] {
        let (_, path) = f.explore(&format!("make -> {name}"), "path");
        assert!(path.contains("\nroute 1 of "), "{name}: {path}");
    }
    for name in not {
        let (_, path) = f.explore(&format!("make -> {name}"), "path");
        assert!(path.contains("\nno linked path from "), "{name}: {path}");
    }
    // a class that a `static` block declares and makes keeps its own lines: what stands around it spares none of them
    let (_, path) = f.explore("Box -> nested", "path");
    assert!(path.contains("\nroute 1 of "), "{path}");
}

/// Making a class runs no function that a field holds as a part of its value: a member of an object or an element of an
/// array, one value of `?:`, `??`, `||` or `&&`, the last of a sequence, or what a class expression waits to run. All
/// else of the value runs, and a chain that starts at the class or names the field has every line.
#[test]
fn explore_path_runs_no_function_that_a_field_holds_inside_its_value() {
    let f = Fixture::new();
    // the class, its field, what making one runs and what it only holds
    let classes: [(&str, &str, &[&str], &[&str]); 7] = [
        (
            "Obj",
            "p = { a: kept(), go: () => arrow(), m() { method(); }, get x() { return getter(); }, \
             set x(v) { setter(); }, [key()]: () => keyed(), ...spread(), deep: { deep: [() => nested()] } };",
            &["kept", "key", "spread"],
            &["arrow", "method", "getter", "setter", "keyed", "nested"],
        ),
        (
            "List",
            "q = [() => element(), beside(), function () { second(); }];",
            &["beside"],
            &["element", "second"],
        ),
        (
            "Choice",
            "t = cond() ? () => then() : function* () { otherwise(); };",
            &["cond"],
            &["then", "otherwise"],
        ),
        (
            "Logic",
            "n = given ?? (() => nullish()); o = given || (() => or()); a = given && (() => and()); \
             s = (first(), () => last());",
            &["first"],
            &["nullish", "or", "and", "last"],
        ),
        (
            "Expr",
            "e = class { constructor() { made(); } x = field(); m() { inner(); } };",
            &[],
            &["made", "field", "inner"],
        ),
        (
            "Named",
            "c = { constructor() { named(); } };",
            &[],
            &["named"],
        ),
        // a function that is an argument of a call, or is called on the spot, is left as it was
        (
            "Given",
            "u = use(() => argument()); i = (() => spot())();",
            &["use", "argument", "spot"],
            &[],
        ),
    ];
    let mut text = "const given = undefined;\n".to_owned();
    for (class, field, runs, holds) in classes {
        for name in runs.iter().chain(holds) {
            let body = if *name == "use" { "f" } else { "" };
            text += &format!("export function {name}({body}) {{}}\n");
        }
        text += &format!(
            "export class {class} {{\n  {field}\n}}\nexport function mk{class}() {{ new {class}(); }}\n"
        );
    }
    f.files(&[("a.ts", &text), ("b.js", &text)]);
    f.files(&[(
        "c.ts",
        "import { Obj } from \"./a\";\nexport function call(o: Obj) {\n  o.p.go();\n}\n\
         export function both() {\n  const made = new Obj();\n  made.p;\n}\n",
    )]);
    f.run("index");
    let routed = |query: &str, expected: bool| {
        let (_, path) = f.explore(query, "path");
        let said = if expected {
            "\nroute 1 of "
        } else {
            "\nno linked path from "
        };
        assert!(path.contains(said), "{query}: {path}");
    };
    for file in ["a.ts", "b.js"] {
        for (class, _, runs, holds) in classes {
            for name in runs {
                routed(&format!("{file}:mk{class} -> {file}:{name}"), true);
            }
            for name in holds {
                routed(&format!("{file}:mk{class} -> {file}:{name}"), false);
            }
        }
        // what is asked from the class has every line it holds
        routed(&format!("{file}:Obj -> {file}:kept"), true);
    }
    routed("a.ts:Obj -> a.ts:arrow", true);
    routed("c.ts:call -> a.ts:arrow", true);
    // where one definition makes the class and names the field, the route lists the lines that arrive
    for (goal, made) in [("kept", true), ("arrow", false)] {
        let (_, path) = f.explore(&format!("c.ts:both -> a.ts:{goal}"), "path");
        assert!(path.contains("\nroute 1 of 1, "), "{goal}: {path}");
        assert!(path.contains("made.p;"), "{goal}: {path}");
        assert_eq!(path.contains("new Obj()"), made, "{goal}: {path}");
    }
}

/// A name that spells `constructor` with escapes is the constructor in JavaScript and TypeScript; `["constructor"]`, a
/// `static` one and `#constructor` are not.
#[test]
fn explore_path_reads_a_constructor_name_written_with_escapes() {
    let f = Fixture::new();
    let classes = [
        (
            "Unicode",
            r#""\u0063onstructor"() { unicode(); }"#,
            "unicode",
            true,
        ),
        ("Hex", r"'\x63onstructor'() { hex(); }", "hex", true),
        (
            "Braced",
            r#""\u{63}onstructor"() { braced(); }"#,
            "braced",
            true,
        ),
        ("Cut", "\"con\\\nstructor\"() { cut(); }", "cut", true),
        ("Own", r#""c\onstructor"() { own(); }"#, "own", true),
        ("Key", r#"["constructor"]() { key(); }"#, "key", false),
        (
            "Fixed",
            r#"static "\u0063onstructor"() { fixed(); }"#,
            "fixed",
            false,
        ),
        ("Hidden", "#constructor() { hidden(); }", "hidden", false),
        // only the two quotes around a name are not of it
        (
            "Tail",
            r#""\u0063onstructor'"() { tail(); }"#,
            "tail",
            false,
        ),
        (
            "Head",
            r#"'"\u0063onstructor'() { head(); }"#,
            "head",
            false,
        ),
        (
            "Other",
            r#""\u0064onstructor"() { other(); }"#,
            "other",
            false,
        ),
    ];
    let mut text = String::new();
    for (class, member, called, _) in classes {
        text += &format!(
            "export function {called}() {{}}\nexport class {class} {{ {member} }}\n\
             export function mk{class}() {{ new {class}(); }}\n"
        );
    }
    f.files(&[("a.ts", &text), ("b.js", &text)]);
    f.run("index");
    for file in ["a.ts", "b.js"] {
        for (class, _, called, made) in classes {
            let query = format!("{file}:mk{class} -> {file}:{called}");
            let (_, path) = f.explore(&query, "path");
            let said = if made {
                "\nroute 1 of "
            } else {
                "\nno linked path from "
            };
            assert!(path.contains(said), "{query}: {path}");
        }
    }
}

/// Naming a class and making one of it are one way into what is asked about, and only making leads on to what it extends.
#[test]
fn explore_path_gives_a_class_named_and_made_one_route() {
    let f = Fixture::new();
    f.files(&[(
        "a.ts",
        "export function goal() {}\nexport function other() {}\n\
         export class Base { constructor() { other(); } }\n\
         export class C extends Base { static make() {} static { goal(); } }\n\
         export function mk() { C.make(); new C(); }\n",
    )]);
    f.run("index");
    let (_, path) = f.explore("mk -> other", "path");
    assert!(path.contains("\nroute 1 of 1, "), "{path}");
    // neither naming the class nor making one runs its `static` block
    let (_, path) = f.explore("mk -> goal", "path");
    assert!(path.contains("\nno linked path from "), "{path}");
}

/// A function that is the value of a field is held by the object, not run by making it.
#[test]
fn explore_path_runs_no_function_a_field_only_holds() {
    let f = Fixture::new();
    f.files(&[(
        "a.ts",
        "export function held() {}\nexport function run() {}\n\
         export class C {\n  arrow = () => held();\n  other = function () { held(); };\n  x = [1].map(() => run());\n  \
         static made = once();\n  static kept = () => stored();\n  get g() { return got(); }\n  m() { method(); }\n}\n\
         export function once() {}\nexport function stored() {}\nexport function got() {}\nexport function method() {}\n\
         export function mk() { return new C(); }\nexport function use(c: C) { c.arrow(); }\n",
    )]);
    f.run("index");
    for name in ["held", "once", "stored"] {
        let (_, path) = f.explore(&format!("mk -> {name}"), "path");
        assert!(path.contains("\nno linked path from "), "{name}: {path}");
        // a chain that starts at the class has every line its fields hold, the static ones too
        let (_, path) = f.explore(&format!("C -> {name}"), "path");
        assert!(path.contains("\nroute 1 of "), "{name}: {path}");
    }
    // a getter and a method are members of their own, not lines of the class
    for name in ["got", "method"] {
        let (_, path) = f.explore(&format!("C -> {name}"), "path");
        assert!(path.contains("\nno linked path from "), "{name}: {path}");
    }
    // what an initializer runs while the object is made is run
    let (_, path) = f.explore("mk -> run", "path");
    assert!(path.contains("\nroute 1 of 1, 2 hops:\n"), "{path}");
}

/// What stands around a function a field holds runs it no sooner: a type assertion, `satisfies`, `!`, parentheses or a
/// type written on the field, in any nesting. What is called inside them does run, and so does a call of the field.
#[test]
fn explore_path_looks_through_what_stands_around_a_function_a_field_holds() {
    let f = Fixture::new();
    let held = [
        "cast", "angle", "sat", "bang", "paren", "nested", "typed", "keyed",
    ];
    let run = ["called", "iife"];
    let script = ["wrapped", "given", "started"];
    let lib = |names: &[&str]| -> String {
        (names.iter())
            .map(|name| format!("export function {name}() {{}}\n"))
            .collect()
    };
    let typed = lib(&held)
        + &lib(&run)
        + "type Fn = () => void;\n\
         export class C {\n  a = (() => cast()) as Fn;\n  b = <Fn>(() => angle());\n  \
         c = (() => sat()) satisfies Fn;\n  d = (() => bang())!;\n  e = ((/* why */ () => paren()));\n  \
         g = <Fn>(((function () { nested(); }) satisfies Fn)!) as Fn;\n  h: Fn = () => typed();\n  \
         [\"k\"] = (() => keyed()) as Fn;\n  i = (called()) as unknown;\n  j = (() => iife())() as unknown;\n}\n\
         export function mk() { return new C(); }\nexport function use(c: C) { c.a(); c.h(); }\n";
    let plain = lib(&script)
        + "export class D {\n  f = ((() => wrapped()));\n  i = (given());\n  j = ((() => started())());\n}\n\
         export function mkD() { return new D(); }\n";
    f.files(&[("a.ts", &typed), ("b.js", &plain)]);
    f.run("index");
    for (from, name) in (held.iter())
        .map(|name| ("mk", *name))
        .chain([("mkD", "wrapped")])
    {
        let (_, path) = f.explore(&format!("{from} -> {name}"), "path");
        assert!(
            path.contains("\nno linked path from "),
            "{from} {name}: {path}"
        );
    }
    // a chain that starts at the class has every line the class holds, those of its function fields among them
    for (from, name) in (held.iter()).map(|name| ("C", *name)).chain([
        ("D", "wrapped"),
        ("mk", "called"),
        ("mk", "iife"),
        ("mkD", "given"),
        ("mkD", "started"),
        ("use", "cast"),
        ("use", "typed"),
    ]) {
        let (_, path) = f.explore(&format!("{from} -> {name}"), "path");
        assert!(path.contains("\nroute 1 of "), "{from} {name}: {path}");
    }
}

/// Wherever a function stands in the value of a field, building the value does not run it, unless it stands below a
/// call. An accessor of an object literal runs where the literal is spread or read from on the spot.
#[test]
fn explore_path_runs_a_function_in_a_field_value_only_below_a_call() {
    let f = Fixture::new();
    // the class, its field, and whether making one of the class reaches `goal` from it
    let script = [
        ("Assign", "p = (assigned = () => goal());", false),
        ("Spread", "p = { ...{ no: () => goal() }, yes: 1 };", false),
        ("Leading", "p = (() => goal(), 1);", false),
        ("Unary", "p = !(() => goal());", false),
        ("Test", "p = (() => goal()) ? 1 : 2;", false),
        ("Elements", "p = [...[() => goal()], 2];", false),
        ("Held", "p = { get no() { return goal(); } };", false),
        ("HeldSet", "p = [{ set no(v) { goal(); } }];", false),
        ("Called", "p = [goal(), () => 1];", true),
        ("Optional", "p = given?.(() => goal());", true),
        ("Tagged", "p = tag`${() => goal()}`;", true),
    ];
    // of TypeScript only: JavaScript gives a method of such a literal the class for its parent and the field no lines
    let accessors = [
        (
            "Spreads",
            "p = { ...{ get spread() { return goal(); } } };",
            true,
        ),
        ("Read", "p = { get read() { return goal(); } }.read;", true),
        (
            "Indexed",
            "p = ({ get indexed() { return goal(); } })['indexed'];",
            true,
        ),
        // a computed name on either side may be the one
        (
            "Computed",
            "p = ({ get [key]() { return goal(); } }).named;",
            true,
        ),
        (
            "Keyed",
            "p = ({ get keyed() { return goal(); } })[key];",
            true,
        ),
        (
            "Compound",
            "p = (({ get sum() { return goal(); }, set sum(n) {} }).sum += 1);",
            true,
        ),
        (
            "Unread",
            "p = ({ get chosen() { return 1; }, get passed() { return goal(); } }).chosen;",
            false,
        ),
        // by a string: a property reference of the name would be a link of its own to the accessor
        (
            "ReadSet",
            "p = ({ set only(n) { goal(); } })['only'];",
            false,
        ),
        (
            "SpreadSet",
            "p = { ...{ set spreadSet(n) { goal(); } } };",
            false,
        ),
        (
            "Written",
            "p = (({ get sent() { return goal(); }, set sent(n) {} })['sent'] = 1);",
            false,
        ),
        (
            "Listed",
            "p = [...{ get listed() { return goal(); } }];",
            false,
        ),
        // a name that is not written plainly may be any: nothing is spelled alike for it
        (
            "Numbered",
            "p = ({ get 1() { return goal(); } })[1.0];",
            true,
        ),
        (
            "Escaped",
            "p = ({ get 'match\\tkey'() { return goal(); } })['match\\u0009key'];",
            true,
        ),
        // the parentheses around the target of a write read nothing either
        (
            "Wrapped",
            "p = ((({ get held() { return goal(); }, set held(v) {} })['held']) = 1);",
            false,
        ),
        // a quote at one end of a name is part of it
        (
            "Quoted",
            "p = ({ get \"apostrophe'\"() { return goal(); } }).apostrophe;",
            false,
        ),
    ];
    let typed: Vec<_> = script.iter().chain(&accessors).copied().collect();
    let markup = [
        (
            "Handler",
            "node = <button onClick={() => goal()} />;",
            false,
        ),
        ("Child", "node = <div>{() => goal()}</div>;", false),
        ("Attribute", "node = <button value={goal()} />;", true),
    ];
    let text = |classes: &[(&str, &str, bool)]| -> String {
        let mut text =
            "export function goal() {}\nlet assigned;\nfunction tag(s, f) {}\n".to_owned();
        for (class, field, _) in classes {
            text += &format!(
                "export class {class} {{ {field} }}\nexport function mk{class}() {{ new {class}(); }}\n"
            );
        }
        text
    };
    let (code, plain, page) = (text(&typed), text(&script), text(&markup));
    f.files(&[
        ("a.ts", &code),
        ("b.js", &plain),
        ("c.tsx", &page),
        ("d.jsx", &page),
    ]);
    f.run("index");
    let asked = [
        ("a.ts", &typed[..]),
        ("b.js", &script[..]),
        ("c.tsx", &markup[..]),
        ("d.jsx", &markup[..]),
    ];
    for (file, classes) in asked {
        for &(class, _, runs) in classes {
            let query = format!("{file}:mk{class} -> {file}:goal");
            let (_, path) = f.explore(&query, "path");
            let said = if runs {
                "\nroute 1 of "
            } else {
                "\nno linked path from "
            };
            assert!(path.contains(said), "{query}: {path}");
        }
    }
    // what no making runs is a line of the class all the same
    let (_, path) = f.explore("a.ts:Assign -> a.ts:goal", "path");
    assert!(path.contains("\nroute 1 of "), "{path}");
}

/// An indirect user is no surer than the weakest link between it and what is asked about.
#[test]
fn explore_impact_gives_an_indirect_user_the_weakest_level_of_its_chain() {
    let f = Fixture::new();
    f.files(&[(
        "c.ts",
        "export class C {\n  static target() {}\n  static direct() { this.target(); }\n}\n\
         export function mid() { C.direct(); }\nexport function top() { mid(); }\n",
    )]);
    f.run("index");
    let (_, impact) = f.explore("C.target", "impact");
    for row in [
        "\n  C.direct  3  scoped  ",
        "\n  mid  5  scoped  via C.direct\n",
        "\n  top  6  scoped  via mid\n",
    ] {
        assert!(impact.contains(row), "{row}: {impact}");
    }
}

/// What making one of the class a chain starts at runs is reached without a call.
#[test]
fn explore_reaches_what_making_the_class_it_starts_at_runs() {
    let f = Fixture::new();
    f.files(&[(
        "a.ts",
        "export function goal() {}\nexport class Box { constructor() { goal(); } }\nexport class Lid extends Box {}\n",
    ), (
        "c.py",
        "def mark():\n    pass\nclass Fresh:\n    def __new__(cls):\n        mark()\n",
    )]);
    f.run("index");
    let (_, made) = f.explore("Fresh -> mark", "path");
    assert!(made.contains("\nroute 1 of 1, 1 hop:\n"), "{made}");
    let (_, own) = f.explore("Box -> Box.constructor", "path");
    assert!(
        own.contains("\nroute 1 of 1, 0 hops: Box.constructor  a.ts:2\n"),
        "{own}"
    );
    // a base class is one hop away, by the line that extends it
    for query in ["Lid -> Box.constructor", "Lid -> Box"] {
        let (_, path) = f.explore(query, "path");
        let route = "\nroute 1 of 1, 1 hop:\na.ts\n  Box  3  exact  ->a.ts:2  ";
        assert!(path.contains(route), "{query}: {path}");
    }
}

/// Every goal that making the start reaches is a route of its own, which names it.
#[test]
fn explore_counts_and_names_every_goal_that_making_the_start_reaches() {
    let f = Fixture::new();
    f.files(&[(
        "a.ts",
        "export class Base { constructor() {} }\nexport class Box extends Base { constructor() { super(); } }\n",
    )]);
    f.run("index");
    let (_, path) = f.explore("Box -> constructor", "path");
    for route in [
        "\nroute 1 of 2, 0 hops: Box.constructor  a.ts:2\n",
        "\nroute 2 of 2, 1 hop:\na.ts\n  Base  2  exact  ->a.ts:1  ",
    ] {
        assert!(path.contains(route), "{path}");
    }
}

/// Making one of a class runs no getter or setter, no static method, and no method that only another language takes for
/// its constructor.
#[test]
fn explore_runs_only_what_making_one_of_a_class_runs() {
    let f = Fixture::new();
    f.files(&[
        (
            "a.ts",
            "export function f1() {}\nexport class G { get only(): number { f1(); return 1; } set only(n: number) { f1(); } }\n\
             export function mkG() { return new G(); }\n",
        ),
        (
            "b.ts",
            "export function f2() {}\nexport class H { __init__() { f2(); } static constructor() { f2(); } }\n\
             export function mkH() { return new H(); }\n",
        ),
        (
            "c.py",
            "def f3():\n    pass\nclass P:\n    def constructor(self):\n        f3()\ndef mkP():\n    return P()\n",
        ),
        (
            "D.java",
            "class D {\n  static void f4() {}\n  static class E { void constructor() { f4(); } }\n\
             \x20 static void mkE() { new E(); }\n}\n",
        ),
    ]);
    f.run("index");
    for query in [
        "G -> G.only",
        "G -> f1",
        "mkG -> f1",
        "H -> f2",
        "mkH -> f2",
        "mkP -> f3",
        "mkE -> f4",
    ] {
        let (_, path) = f.explore(query, "path");
        assert!(path.contains("\nno linked path from "), "{query}: {path}");
    }
}

/// A definition has the role of the place it stands at: one in an inline test module is a test's, so the product's
/// definition of the name is the one asked about, and it comes first where definitions are ordered.
#[test]
fn explore_takes_a_definition_in_an_inline_test_module_for_a_test() {
    let f = Fixture::new();
    let lib = "pub struct Worker;\nimpl Worker {\n    pub fn run(&self) {}\n}\npub fn prod(w: Worker) { Worker::run(&w); }\n\
               #[cfg(test)]\nmod tests {\n    fn run() {}\n    fn zed_helper() {}\n    #[test]\n    fn t() { run(); zed_helper(); }\n}\n\
               pub fn zed_maker() {}\n";
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"w\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", lib),
    ]);
    f.run("index");
    let (_, users) = f.explore("run", "users");
    assert!(
        users.contains("\nWorker::run  fn  src/lib.rs:3\n"),
        "{users}"
    );
    assert!(
        users.contains("\nalso named run: src/lib.rs:8\n"),
        "{users}"
    );
    for query in ["zed", "zed helper maker"] {
        let (_, text) = f.explore(query, "");
        let at = |line: &str| text.find(line).unwrap_or_else(|| panic!("{line}: {text}"));
        assert!(
            at("\nzed_maker  fn  src/lib.rs:13\n") < at("\nzed_helper  fn  src/lib.rs:9\n"),
            "{text}"
        );
    }
}

/// Where `impact` has to leave indirect users out, those an inline test module holds go before the product's.
#[test]
fn explore_leaves_out_indirect_users_of_an_inline_test_module_first() {
    let f = Fixture::new();
    let mut lib = String::from(
        "pub mod z;\npub fn goal() {}\npub fn mid() { goal(); }\n#[cfg(test)]\nmod tests {\n",
    );
    for i in 0..150 {
        lib.push_str(&format!(
            "    fn a_test_that_reaches_the_goal_{i}() {{ super::mid(); }}\n"
        ));
    }
    lib.push_str("}\n");
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"w\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", &lib),
        (
            "src/z.rs",
            "pub fn the_product_reaches_it() { crate::mid(); }\n",
        ),
    ]);
    f.run("index");
    let (_, impact) = f.explore("goal", "impact");
    assert!(
        impact.contains("more indirect users not listed"),
        "{impact}"
    );
    assert!(
        impact.contains("\n  the_product_reaches_it  1  exact  via mid\n"),
        "{impact}"
    );
}

/// Nothing is read of a class whose file changed, the class asked from and what it extends alike: what the graph has
/// it extend or hold may be gone, so it is an open end.
#[test]
fn explore_runs_nothing_of_a_class_in_a_file_that_changed() {
    let files = [
        (
            "src/grand.ts",
            "export function deep() {}\nexport class Grand { constructor() { deep(); } }\n",
        ),
        (
            "src/base.ts",
            "import { Grand } from \"./grand\";\nexport class Base extends Grand {}\n",
        ),
        (
            "src/child.ts",
            "import { Base } from \"./base\";\nexport class Child extends Base {}\nexport function mk() { return new Child(); }\n",
        ),
    ];
    for (changed, now) in [
        ("src/base.ts", "export class Base {}\n"),
        (
            "src/child.ts",
            "export class Child {}\nexport function mk() { return new Child(); }\n",
        ),
    ] {
        let f = Fixture::new();
        f.files(&files);
        f.run("index");
        f.files(&[(changed, now)]);
        for query in ["Child -> deep", "mk -> deep", "Child -> Grand.constructor"] {
            let (_, path) = f.explore(query, "path");
            assert!(
                path.contains("\nno linked path from "),
                "{changed} {query}: {path}"
            );
            let open = format!("\n  text, changed since indexed  {changed}\n");
            assert!(path.contains(&open), "{changed} {query}: {path}");
        }
    }
}

/// A markdown file is a document wherever it lies: under a folder of fixtures or of generated files too.
#[test]
fn explore_takes_a_markdown_file_for_a_document_wherever_it_lies() {
    let f = Fixture::new();
    f.files(&[
        ("src/a.ts", "export function alpha() {}\n"),
        ("fixtures/guide.md", "[a](../src/a.ts)\n`alpha` alpha\n"),
        ("generated/guide.md", "[a](../src/a.ts)\n`alpha` alpha\n"),
    ]);
    f.run("index");
    for document in ["fixtures/guide.md", "generated/guide.md"] {
        let (code, uses) = f.explore(document, "uses");
        assert_eq!(code, 0, "{uses}");
        assert!(
            uses.contains("\n  ../src/a.ts  1  exact  ->src/a.ts:1"),
            "{uses}"
        );
    }
    // a line of a document names a definition and does not use it
    let (_, users) = f.explore("alpha", "users");
    assert!(
        users.contains("\nno users\n") || users.contains("\ncomplete by name"),
        "{users}"
    );
    let (_, plain) = f.explore("alpha", "");
    for document in ["fixtures/guide.md", "generated/guide.md"] {
        assert!(
            plain.contains(&format!("  document  {document}:")),
            "{plain}"
        );
    }
}

#[test]
fn explore_counts_routes_as_at_least_where_it_stopped_looking() {
    let f = Fixture::new();
    // a hundred functions that call each other and reach the goal only through the hub they are reached from
    let all: Vec<String> = (0..100).map(|i| format!("x{i}")).collect();
    let mut web = String::from("export function goal() {}\nexport function hub() { goal(); ");
    all.iter().for_each(|x| web.push_str(&format!("{x}(); ")));
    web.push_str("}\n");
    for x in &all {
        web.push_str(&format!("function {x}() {{ hub(); "));
        let others = all.iter().filter(|o| *o != x);
        others.for_each(|o| web.push_str(&format!("{o}(); ")));
        web.push_str("}\n");
    }
    f.files(&[("src/web.ts", web.as_str())]);
    for i in 0..21 {
        f.files(&[(
            &format!("src/s{i:02}.ts"),
            "import { hub } from \"./web\";\nexport function start() { hub(); }\n",
        )]);
    }
    f.run("index");
    let (_, path) = f.explore("start -> goal", "path");
    let route = path.lines().find(|l| l.starts_with("route 1 of "));
    assert!(route.is_some_and(|l| l.contains(" or more, ")), "{path}");
}

#[test]
fn explore_states_no_line_or_reason_that_no_longer_holds() {
    let f = Fixture::new();
    f.files(&[
        ("gone.ts", "export function gone() {}\n"),
        ("docs/g.md", "[g](../gone.ts)\n"),
        ("bin.ts", "\u{0}\u{1}\n"),
    ]);
    f.run("index");
    let (_, binary) = f.explore("bin.ts", "outline");
    assert!(
        binary.contains("\nnot indexed (binary): bin.ts\n"),
        "{binary}"
    );
    fs::remove_file(f.0.join("한글/gone.ts")).unwrap();
    f.files(&[("bin.ts", "export function text() {}\n")]);
    // a file that is gone has no first line
    let (_, uses) = f.explore("docs/g.md", "uses");
    assert!(uses.contains("  ->gone.ts  "), "{uses}");
    assert!(!uses.contains("gone.ts:1"), "{uses}");
    // and one that holds text now is not binary
    let (_, text) = f.explore("bin.ts", "outline");
    assert!(
        text.contains("\nnot indexed (changed since indexed): bin.ts\n"),
        "{text}"
    );
}

/// The sites of `mod foo;` are in its file: of the declaration itself no count of what is used is given.
#[test]
fn explore_counts_no_names_of_a_module_declared_without_a_body() {
    let f = Fixture::new();
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"decl\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "mod foo;\npub fn helper() {}\nmod empty {}\n"),
        ("src/foo.rs", "pub fn inner() { crate::helper(); }\n"),
    ]);
    f.run("index");
    let (_, declared) = f.explore("foo", "uses");
    assert!(declared.contains("foo  mod  src/lib.rs:1\n"), "{declared}");
    assert!(!declared.contains("names used"), "{declared}");
    let (_, inline) = f.explore("empty", "uses");
    assert!(inline.contains("\n0 names used\n"), "{inline}");
}

#[test]
fn explore_gives_one_row_for_a_name_that_several_definitions_use() {
    let f = Fixture::new();
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"two\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn helper() {}\npub mod a { pub fn f() { crate::helper(); } }\npub mod b { pub fn f() { crate::helper(); } }\n",
        ),
    ]);
    f.run("index");
    let (_, uses) = f.explore("f", "uses");
    let rows: Vec<&str> = uses.lines().filter(|l| l.starts_with("  ")).collect();
    assert_eq!(rows, ["  helper  2,3  exact  ->src/lib.rs:1"], "{uses}");
}

/// A count of what a name uses would leave out the sites of its `mod foo;`, whatever other definitions it has.
#[test]
fn explore_counts_nothing_of_a_name_one_of_whose_modules_is_declared_without_a_body() {
    let f = Fixture::new();
    let many: String = (0..300)
        .map(|n| format!("pub fn helper_number_{n}() {{}}\n"))
        .collect();
    let calls: String = (0..300)
        .map(|n| format!("        crate::helper_number_{n}();\n"))
        .collect();
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"both\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            &format!("mod small;\nmod large;\npub mod a;\npub fn helper() {{}}\n{many}"),
        ),
        ("src/small.rs", "pub fn t() { crate::helper(); }\n"),
        ("src/large.rs", "pub fn t() { crate::helper(); }\n"),
        (
            "src/a.rs",
            &format!(
                "pub mod small {{\n    pub fn u() {{ crate::helper(); }}\n}}\npub mod large {{\n    pub fn u() {{\n{calls}    }}\n}}\n"
            ),
        ),
    ]);
    f.run("index");
    let (_, small) = f.explore("small", "uses");
    assert!(small.contains("\n  helper  2  exact  "), "{small}");
    assert!(!small.contains("names used"), "{small}");
    let (_, large) = f.explore("large", "uses");
    assert!(!large.contains("names used"), "{large}");
    assert!(large.contains("\nomitted at least "), "{large}");
    // of a name whose modules all have their bodies, the count is what it was
    let (_, inline) = f.explore("src/a.rs:large", "uses");
    assert!(inline.contains("\n300 names used\n"), "{inline}");
    assert!(!inline.contains("at least"), "{inline}");
}

/// An answer that says a file changed, or is new, since indexing is not `current`.
#[test]
fn explore_is_stale_where_it_says_that_a_file_is_not_as_indexed() {
    let f = Fixture::new();
    let filler = "// filler filler filler filler filler\n".repeat(120_000);
    f.files(&[
        ("bin.ts", "\u{0}\u{1}\n"),
        ("still.bin.ts", "\u{0}\u{1}\n"),
        ("big.ts", &format!("export function big() {{}}\n{filler}")),
        (
            "still.big.ts",
            &format!("export function still() {{}}\n{filler}"),
        ),
    ]);
    f.run("index");
    current_everywhere(&f, &[("still.bin.ts", ""), ("still.big.ts", "")]);
    f.files(&[
        ("bin.ts", "export function text() {}\n"),
        ("big.ts", "export function small() {}\n"),
        ("new.ts", "export function fresh() {}\n"),
    ]);
    // what did not change is still skipped for its own reason, beside files that did
    for (path, why, state) in [
        ("bin.ts", "changed since indexed", "stale"),
        ("big.ts", "changed since indexed", "stale"),
        ("new.ts", "new since indexed", "stale"),
        ("still.bin.ts", "binary", "stale"),
        ("still.big.ts", "too_large", "stale"),
    ] {
        for view in ["", "outline", "users", "uses", "drift"] {
            let (_, answer) = f.explore(path, view);
            let head = answer.lines().next().unwrap_or_default();
            assert!(head.ends_with(&format!(", {state}")), "{view}: {answer}");
            let line = format!("\nnot indexed ({why}): {path}\n");
            assert!(answer.contains(&line), "{view}: {answer}");
        }
    }
}

/// The lines of such a file say what it is now, too.
#[test]
fn explore_says_changed_of_the_lines_of_a_file_that_is_past_the_cap_no_longer() {
    let f = Fixture::new();
    // a small cap, so that the file past it is parsed far inside the parse limit on a loaded machine too
    f.settings(r#"{"graph":{"inputs":{"max_file_bytes":1024}}}"#);
    let filler = "// filler filler filler filler filler\n".repeat(100);
    let import = "import { goal } from \"./a\";\n";
    f.files(&[
        ("a.ts", "export function goal() {}\n"),
        ("big.ts", &format!("{import}{filler}")),
    ]);
    f.run("index");
    let (_, past) = f.explore("goal", "users");
    assert!(
        past.contains("\n  import, not indexed (too_large)  big.ts:1  "),
        "{past}"
    );
    f.files(&[(
        "big.ts",
        &format!("{import}export function call() {{ goal(); }}\n"),
    )]);
    let (_, small) = f.explore("goal", "users");
    let head = small.lines().next().unwrap_or_default();
    assert!(head.ends_with(", stale"), "{small}");
    assert!(!small.contains("too_large"), "{small}");
    assert!(
        small.contains("changed since indexed  big.ts:2  "),
        "{small}"
    );
}

/// The answer is stale, names `changed` and claims no completeness.
fn behind(answer: &str, changed: &str) {
    let head = answer.lines().next().unwrap_or_default();
    assert!(head.ends_with(", stale"), "{changed}: {answer}");
    let named = answer
        .lines()
        .find_map(|line| line.strip_prefix("changed since indexed: "))
        .is_some_and(|names| names.split(", ").any(|name| name == changed));
    assert!(named, "{changed}: {answer}");
    assert!(!answer.contains("\ncomplete by name"), "{answer}");
    assert!(!answer.contains("\nno users"), "{answer}");
}

/// The status of a list that only the graph's age keeps from being `complete`.
const BEHIND: &str = "NOT complete, the index is behind the files";

/// The status line of a `users` or `impact` answer: the first line that states one.
fn status(answer: &str) -> &str {
    let states =
        |line: &&str| line.starts_with("NOT complete, ") || line.starts_with("complete by");
    answer
        .lines()
        .find(|line| states(line) || *line == "no users")
        .unwrap_or_else(|| panic!("no status: {answer}"))
}

/// A list says why it is not `complete`: places were left out only where the answer left some out, and otherwise the
/// index is behind the files.
#[test]
fn explore_says_what_keeps_a_list_from_being_complete() {
    let f = Fixture::new();
    let mut files =
        vec![
        ("apart.ts".to_owned(), "export const apart = 1;\n".to_owned()),
        (
            "a.ts".to_owned(),
            "export function few() {}\nexport function many() {}\nexport function unused() {}\n"
                .to_owned(),
        ),
        (
            "one.ts".to_owned(),
            "import { few } from './a';\nexport function once() {\n  few();\n}\n".to_owned(),
        ),
    ];
    for i in 0..150 {
        files.push((
            format!("uses/a_file_with_a_long_enough_name_{i:03}.ts"),
            format!("import {{ many }} from '../a';\nexport function u{i}() {{\n  many();\n}}\n"),
        ));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (&p[..], &t[..])).collect();
    f.files(&files);
    f.run("index");
    let (_, few) = f.explore("few", "users");
    assert_eq!(status(&few), "complete by name", "{few}");
    f.files(&[("apart.ts", "export const apart = 2;\n")]);
    for (query, view) in [
        ("few", "users"),
        ("few", "impact"),
        ("unused", "users"),
        ("unused", "impact"),
    ] {
        let (_, answer) = f.explore(query, view);
        behind(&answer, "apart.ts");
        assert_eq!(status(&answer), BEHIND, "{query} {view}: {answer}");
        assert!(!answer.contains("places left out"), "{answer}");
    }
    // a cut is what the header does not say, so it is the one the status names
    for view in ["users", "impact"] {
        let (_, answer) = f.explore("many", view);
        behind(&answer, "apart.ts");
        assert_eq!(
            status(&answer),
            "NOT complete, places left out",
            "{view}: {answer}"
        );
    }
}

/// A sentence that says there is nothing is followed by what qualifies it.
fn qualified(answer: &str, verdict: &str) {
    let mut lines = answer.lines();
    assert!(
        lines.any(|line| line.starts_with(verdict)),
        "{verdict}: {answer}"
    );
    assert_eq!(
        lines.next(),
        Some("NOT complete, the index is behind the files"),
        "{verdict}: {answer}"
    );
}

/// Every view of an answer, as (query, view).
fn current_everywhere(f: &Fixture, asked: &[(&str, &str)]) {
    for (query, view) in asked {
        let (_, answer) = f.explore(query, view);
        let head = answer.lines().next().unwrap_or_default();
        assert!(head.ends_with(", current"), "{query} {view}: {answer}");
        assert!(
            !answer.contains("changed since indexed"),
            "{query} {view}: {answer}"
        );
        assert!(!answer.contains("the index is behind"), "{answer}");
    }
}

/// A link that was resolved through another file holds only while that file does, whether or not the answer shows it.
#[test]
fn explore_is_stale_when_a_re_export_an_answer_went_through_changed() {
    let f = Fixture::new();
    f.files(&[
        ("src/a.ts", "export function goal() {}\n"),
        ("src/b.ts", "export function goal() {}\n"),
        ("src/re.ts", "export { goal } from \"./a\";\n"),
        (
            "src/main.ts",
            "import { goal } from \"./re\";\nexport function start() {\n  goal();\n}\n",
        ),
    ]);
    f.run("index");
    let (_, linked) = f.explore("start -> src/a.ts:goal", "path");
    assert!(linked.contains("route 1 of 1"), "{linked}");
    f.files(&[("src/re.ts", "export { goal } from \"./b\";\n")]);
    for (query, view) in [
        ("start -> src/a.ts:goal", "path"),
        ("start", "uses"),
        ("src/a.ts:goal", "users"),
        ("src/a.ts:goal", "impact"),
        ("start", ""),
    ] {
        let (_, answer) = f.explore(query, view);
        behind(&answer, "src/re.ts");
    }
    let (_, none) = f.explore("start -> src/b.ts:goal", "path");
    behind(&none, "src/re.ts");
    qualified(&none, "no linked path from ");
}

/// A member a class takes from its base is linked through the base, which the answer need not show; what the base
/// takes it from now may have a user although the graph has none.
#[test]
fn explore_says_nothing_is_used_by_none_beside_a_base_class_that_changed() {
    let f = Fixture::new();
    let base = |of: &str| {
        format!("import {{ {of} }} from \"./g\";\nexport class Base extends {of} {{}}\n")
    };
    f.files(&[
        (
            "src/g.ts",
            "export class Grand {\n  goal() {}\n}\nexport class Grand2 {\n  goal() {}\n}\n",
        ),
        ("src/base.ts", &base("Grand")),
        (
            "src/child.ts",
            "import { Base } from \"./base\";\nexport class Child extends Base {\n  run() {\n    this.goal();\n  }\n}\n",
        ),
    ]);
    f.run("index");
    let (_, linked) = f.explore("Grand.goal", "users");
    assert!(linked.contains("\ncomplete by name"), "{linked}");
    let (_, unused) = f.explore("Grand2.goal", "users");
    assert!(unused.contains("\nno users"), "{unused}");
    // the base loses its `extends`: the link taken as stored no longer holds
    f.files(&[("src/base.ts", "export class Base {}\n")]);
    for view in ["users", "impact", ""] {
        let (_, answer) = f.explore("Grand.goal", view);
        behind(&answer, "src/base.ts");
    }
    // the base takes another one: a user appears where the graph has none
    f.files(&[("src/base.ts", &base("Grand2"))]);
    for view in ["users", "impact"] {
        let (_, answer) = f.explore("Grand2.goal", view);
        behind(&answer, "src/base.ts");
    }
    let (_, none) = f.explore("Child.run -> Grand2.goal", "path");
    behind(&none, "src/base.ts");
    qualified(&none, "no linked path from ");
    let (_, overview) = f.explore("Grand2.goal", "");
    behind(&overview, "src/base.ts");
    qualified(&overview, "no user listed");
}

/// A file that was added may take a module lookup over, and a file that was removed may have held what a link went
/// through.
#[test]
fn explore_is_stale_when_a_file_was_added_or_removed() {
    let f = Fixture::new();
    f.files(&[
        ("src/util/index.ts", "export function goal() {}\n"),
        (
            "src/main.ts",
            "import { goal } from \"./util\";\nexport function start() {\n  goal();\n}\n",
        ),
        ("src/other.ts", "export function apart() {}\n"),
        ("docs/notes.md", "# Notes\n"),
    ]);
    f.run("index");
    // the new file holds no name asked about
    f.files(&[("src/util.ts", "export const unrelated = 1;\n")]);
    for (query, view) in [
        ("goal", "users"),
        ("goal", "impact"),
        ("start -> goal", "path"),
        ("start", "uses"),
        ("goal", ""),
    ] {
        let (_, answer) = f.explore(query, view);
        behind(&answer, "src/util.ts");
    }
    fs::remove_file(f.0.join("한글/src/util.ts")).unwrap();
    current_everywhere(&f, &[("goal", "users")]);
    fs::remove_file(f.0.join("한글/src/other.ts")).unwrap();
    for (query, view) in [
        ("goal", "users"),
        ("start -> goal", "path"),
        ("src/other.ts", "users"),
        ("src/other.ts", "outline"),
        ("apart", "users"),
        ("apart", ""),
        (".", "drift"),
    ] {
        let (_, answer) = f.explore(query, view);
        behind(&answer, "src/other.ts");
        // one form for a file that is gone
        assert!(!answer.contains("not read (missing)"), "{query}: {answer}");
    }
}

/// Any file that changed, although nothing asked about is in it, makes every view stale, and no sentence says there is
/// nothing as a plain fact.
#[test]
fn explore_qualifies_what_it_says_is_not_there_beside_a_file_that_changed() {
    let f = Fixture::new();
    f.files(&CHAIN);
    f.files(&[
        ("apart/note.txt", "kept apart\n"),
        (
            "src/lib.rs",
            "pub mod a;\npub mod b;\npub mod mid;\npub struct Twice;\npub fn target_of_two() {}\n",
        ),
        (
            "src/mid.rs",
            "pub fn lonely_target() {}\npub fn mid() {\n    lonely_target();\n}\n",
        ),
        ("docs/notes.md", "# Notes\n"),
        ("gone/.gitignore", "*\n"),
        ("gone/built.rs", "\n"),
    ]);
    f.run("index");
    let (_, listed) = f.explore("lonely_target", "impact");
    assert!(listed.contains("\nno user ("), "{listed}");
    f.files(&[("apart/note.txt", "kept apart, and changed\n")]);
    for (query, view, verdict) in [
        ("nowhere_at_all", "users", "nothing matches "),
        ("nowhere_at_all", "", "nothing matches "),
        ("absent", "uses", "no definition of "),
        ("docs/notes.md", "users", "no line names "),
        ("docs/notes.md", "drift", "no drift in "),
        ("gone", "drift", "no indexed file under "),
        ("target -> outer", "path", "no linked path from "),
        ("outer", "", "no user listed"),
        ("target_of_two", "uses", "0 names used"),
    ] {
        let (_, answer) = f.explore(query, view);
        behind(&answer, "apart/note.txt");
        qualified(&answer, verdict);
    }
    let (_, users) = f.explore("target_of_two", "users");
    behind(&users, "apart/note.txt");
    assert_eq!(status(&users), BEHIND, "{users}");
    let (_, impact) = f.explore("lonely_target", "impact");
    behind(&impact, "apart/note.txt");
    assert!(!impact.contains("\nno user ("), "{impact}");
    assert!(
        impact.contains("\nno linked user, and the index is behind the files (1):\n  mid  "),
        "{impact}"
    );
    let (_, outline) = f.explore("src/a.rs", "outline");
    behind(&outline, "apart/note.txt");
}

/// A file written again with what it held is not a change.
#[test]
fn explore_takes_a_touched_file_for_unchanged() {
    let f = Fixture::new();
    f.files(&CHAIN);
    f.run("index");
    for path in ["src/a.rs", "src/b.rs", "Cargo.toml"] {
        let file = fs::File::options()
            .write(true)
            .open(f.0.join("한글").join(path))
            .unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
    }
    current_everywhere(
        &f,
        &[("target", "users"), ("target", ""), ("src/a.rs", "outline")],
    );
    let (_, users) = f.explore("target", "users");
    assert!(users.contains("\ncomplete by name"), "{users}");
}

/// What `index` found unchanged under a new time is not read again by every answer after it: here it cannot be read at
/// all, and the answer still knows that it did not change.
#[test]
fn explore_does_not_read_a_touched_file_again_once_it_is_indexed() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.files(&CHAIN);
    f.files(&[("src/apart.rs", "pub fn apart() {}\n")]);
    f.run("index");
    let path = f.0.join("한글/src/apart.rs");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
    f.run("index");
    let _held = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    current_everywhere(&f, &[("target", "users"), ("src/apart.rs", "outline")]);
}

/// A file another program holds open unshared cannot be hashed: one that is as indexed in size and time is unchanged,
/// and one that differs in them cannot be shown to be.
#[test]
fn explore_takes_a_locked_file_that_differs_for_changed() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.files(&CHAIN);
    f.files(&[("src/apart.rs", "pub fn apart() {}\n")]);
    f.run("index");
    let lock = || {
        fs::File::options()
            .read(true)
            .share_mode(0)
            .open(f.0.join("한글/src/apart.rs"))
            .unwrap()
    };
    let held = lock();
    current_everywhere(&f, &[("target", "users")]);
    drop(held);
    f.files(&[("src/apart.rs", "pub fn apart_from_it() {}\n")]);
    let held = lock();
    let (_, users) = f.explore("target", "users");
    behind(&users, "src/apart.rs");
    drop(held);
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// After an index of an unchanged tree nothing reads as changed: what the index skips, what it holds without text,
/// what is ignored and what is tracked although a rule ignores it.
#[test]
fn explore_reads_no_change_into_what_an_index_leaves_out() {
    let f = Fixture::new();
    let root = f.0.join("한글");
    f.files(&CHAIN);
    f.files(&[
        (".gitignore", "out/\n*.log\n"),
        ("out/built.rs", "pub fn built() {}\n"),
        ("out/kept.rs", "pub fn kept() {}\n"),
        ("run.log", "ran\n"),
        ("docs/notes.md", "See [a](../src/a.rs).\n"),
        ("data/sample.json", "{\"a\": 1}\n"),
        ("elsewhere/inner.ts", "export function inner() {}\n"),
    ]);
    fs::write(root.join("big.ts"), "// filler\n".repeat(600_000)).unwrap();
    fs::write(root.join("blob.ts"), b"\0\x01binary").unwrap();
    fs::write(root.join("image.png"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
    fs::write(root.join("latin.ts"), b"// caf\xe9\nexport const x = 1;\n").unwrap();
    fs::hard_link(root.join("data/sample.json"), root.join("data/again.json")).unwrap();
    let junction = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(root.join("link"))
        .arg(root.join("elsewhere"))
        .output()
        .unwrap();
    assert!(junction.status.success());
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-f", "out/kept.rs", ".gitignore"]);
    f.run("index");
    current_everywhere(
        &f,
        &[
            ("target", "users"),
            ("target", "impact"),
            ("target", ""),
            ("outer", "uses"),
            ("outer -> target", "path"),
            ("src/a.rs", "outline"),
            (".", "drift"),
            ("nowhere_at_all", "users"),
            ("kept", "users"),
        ],
    );
    // a new file the index would not take is none either
    fs::write(root.join("late.png"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
    fs::write(root.join("late.ts"), "// filler\n".repeat(600_000)).unwrap();
    fs::write(root.join("new.ts"), b"\0target\n").unwrap();
    f.files(&[("late.log", "ran\n"), ("out/late.rs", "\n")]);
    current_everywhere(&f, &[("target", "users"), ("target", "")]);
    // what holds no text holds no use; a file named by its path says why the graph has none of it, as after an index
    let (_, users) = f.explore("target", "users");
    assert!(!users.contains("new.ts"), "{users}");
    for (path, why) in [("new.ts", "binary"), ("late.ts", "too_large")] {
        let (_, answer) = f.explore(path, "outline");
        assert!(
            answer.contains(&format!("\nnot indexed ({why}): {path}\n")),
            "{answer}"
        );
        current_everywhere(&f, &[(path, "outline")]);
    }
    fs::remove_dir(root.join("link")).unwrap();
}

/// A linked worktree, whose `.git` is a file, reads as unchanged after its index.
#[test]
fn explore_reads_no_change_into_a_linked_worktree() {
    let f = Fixture::new();
    let root = f.0.join("한글");
    let main = f.0.join("main");
    fs::create_dir(&main).unwrap();
    fs::write(main.join(".gitignore"), "out/\n").unwrap();
    fs::write(main.join("a.rs"), "pub fn target() {}\n").unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "one"]);
    fs::remove_dir_all(&root).unwrap();
    git(&main, &["worktree", "add", "-q", root.to_str().unwrap()]);
    f.run("index");
    current_everywhere(
        &f,
        &[("target", "users"), ("target", ""), ("a.rs", "outline")],
    );
}

/// After a branch change hundreds of files differ: the answer names the ones it shows first, counts the rest and keeps
/// its budget.
#[test]
fn explore_names_a_few_of_hundreds_of_changed_files() {
    let f = Fixture::new();
    f.files(&CHAIN);
    let apart: Vec<(String, String)> = (0..300)
        .map(|i| (format!("apart/f{i:03}.rs"), format!("pub fn f{i}() {{}}\n")))
        .collect();
    let apart: Vec<(&str, &str)> = apart.iter().map(|(p, t)| (&**p, &**t)).collect();
    f.files(&apart);
    f.run("index");
    for (path, _) in &apart {
        f.files(&[(path, "pub fn moved() {}\n")]);
    }
    f.files(&[("src/b.rs", &format!("// moved down\n{}", CHAIN[3].1))]);
    for view in ["users", "impact", ""] {
        let (_, answer) = f.explore("target", view);
        behind(&answer, "src/b.rs");
        let line = answer
            .lines()
            .find(|line| line.starts_with("changed since indexed: "))
            .unwrap();
        assert!(line.ends_with(" more"), "{answer}");
        assert!(
            answer.chars().count() <= if view.is_empty() { 12_000 } else { 4_000 },
            "{answer}"
        );
    }
}

/// Past five routes, the answer names what the other counted routes pass that no printed one does.
#[test]
fn explore_path_names_what_the_routes_past_five_also_pass() {
    let f = Fixture::new();
    let each = |n: usize, line: &dyn Fn(usize) -> String| (1..=n).map(line).collect::<String>();
    // m: a route through each of seven, and of twelve
    let mut a = String::from("export function goal() {}\n");
    a += &each(12, &|i| format!("export function m{i}() {{ goal(); }}\n"));
    for (name, n) in [("seven", 7), ("twelve", 12)] {
        let calls = each(n, &|i| format!("m{i}(); "));
        a += &format!("export function {name}() {{ {calls}}}\n");
    }
    // n: six routes through three and then two, so that the sixth passes nothing new
    let mut b = String::from("export function end() {}\n");
    b += &each(2, &|i| format!("export function low{i}() {{ end(); }}\n"));
    b += &each(3, &|i| {
        format!("export function mid{i}() {{ low1(); low2(); }}\n")
    });
    b += &format!(
        "export function six() {{ {}}}\n",
        each(3, &|i| format!("mid{i}(); "))
    );
    // k: 1,100 routes, more than are counted
    let mut c = String::from("export function last() {}\n");
    c += &each(10, &|i| format!("export function z{i}() {{ last(); }}\n"));
    c += &each(10, &|i| {
        format!(
            "export function y{i}() {{ {}}}\n",
            each(10, &|j| format!("z{j}(); "))
        )
    });
    c += &each(11, &|i| {
        format!(
            "export function x{i}() {{ {}}}\n",
            each(10, &|j| format!("y{j}(); "))
        )
    });
    c += &format!(
        "export function many() {{ {}}}\n",
        each(11, &|i| format!("x{i}(); "))
    );
    f.files(&[("a.ts", &a), ("b.ts", &b), ("c.ts", &c)]);
    f.run("index");

    let (_, path) = f.explore("seven -> goal", "path");
    let block = "\nroutes 6-7 also pass:\n  m6  a.ts:7  1 route\n  m7  a.ts:8  1 route\n";
    assert!(
        path.contains("\nroute 5 of 7, ") && path.contains(block),
        "{path}"
    );
    let (_, path) = f.explore("twelve -> goal", "path");
    let block = "\nroutes 6-12 also pass:\n  m6  a.ts:7  1 route\n  m7  a.ts:8  1 route\n  \
                 m8  a.ts:9  1 route\n  m9  a.ts:10  1 route\n  m10  a.ts:11  1 route\n2 more definitions\n";
    assert!(path.contains(block), "{path}");
    let (_, path) = f.explore("six -> end", "path");
    assert!(
        path.contains("\nroute 6 passes only definitions of the routes above\n"),
        "{path}"
    );
    let (_, path) = f.explore("many -> last", "path");
    assert!(
        path.contains("\nroute 5 of 1000 or more, ")
            && path.contains("\nroutes 6-1000 of the 1000 counted also pass:\n  "),
        "{path}"
    );
    // two routes and no more: nothing is added
    let (_, path) = f.explore("mid1 -> end", "path");
    assert!(
        path.contains("\nroute 2 of 2, ") && !path.contains("pass"),
        "{path}"
    );
}

/// An open end that more may run from says where its link leads, and calls of one line that would print the same row
/// print it once. Reading or writing a field of an interface is open too: a getter or a setter may stand there.
#[test]
fn explore_path_says_where_an_open_end_leads_when_more_may_run_there() {
    let f = Fixture::new();
    f.files(&[
        (
            "a.ts",
            "export function goal() {}\nexport interface I {\n  n: number;\n  go(): void;\n}\n\
             export function byTwice(x: any) { x.a.stop(); x.b.stop(); }\n\
             export function byInterface(x: I) { x.n = 1; const v = x.n; x.go(); }\n\
             declare function helper(): void;\nexport function byDeclared() { helper(); }\n",
        ),
        (
            "Cargo.toml",
            "[package]\nname = \"open\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn validate(x: i32) -> bool { x > 0 }\n\
             macro_rules! check { ($e:expr) => { validate($e) }; }\n\
             pub fn goal() {}\npub fn by_macro(x: i32) -> bool { check!(x) }\n",
        ),
    ]);
    f.run("index");

    let (_, path) = f.explore("byTwice -> a.ts:goal", "path");
    let rows = "\n2 open ends, nearest first:\n  text, unknown receiver  a.ts:6  \
                export function byTwice(x: any) { x.a.stop(); x.b.stop(); }\n";
    assert!(path.ends_with(rows), "{path}");
    let (_, path) = f.explore("byInterface -> a.ts:goal", "path");
    let line = "export function byInterface(x: I) { x.n = 1; const v = x.n; x.go(); }";
    let rows = format!(
        "\n3 open ends, nearest first:\n  text, dispatch  a.ts:7  ->a.ts:3  {line}\n  \
         text, dispatch  a.ts:7  ->a.ts:4  {line}\n"
    );
    assert!(path.ends_with(&rows), "{path}");
    let (_, path) = f.explore("byDeclared -> a.ts:goal", "path");
    assert!(
        path.contains("\n  text, no body  a.ts:9  ->a.ts:8  export function byDeclared()"),
        "{path}"
    );
    let (_, path) = f.explore("by_macro -> src/lib.rs:goal", "path");
    assert!(
        path.contains("\n  text, macro  src/lib.rs:4  ->src/lib.rs:2  pub fn by_macro("),
        "{path}"
    );
}

/// A definition that is too long is cut to its first lines, and the answer says which lines hold the rest.
#[test]
fn explore_cuts_a_long_definition_and_says_where_the_rest_is() {
    let f = Fixture::new();
    let lines: String = (1..=60).map(|i| format!("  step{i}();\n")).collect();
    f.files(&[(
        "a.ts",
        &format!("export function long(a: number) {{\n{lines}}}\n"),
    )]);
    f.run("index");
    let (_, answer) = f.explore("long", "");
    assert!(
        answer.contains("\n    1  export function long(a: number) {\n")
            && answer.contains("\n    30    step29();\nthe rest of long: a.ts:31-62\n")
            && !answer.contains("step30();"),
        "{answer}"
    );
}

/// Without a route, the open ends are counted and five are shown, those in the files nearest the goal first.
#[test]
fn explore_path_shows_the_five_open_ends_nearest_the_goal_by_file() {
    let f = Fixture::new();
    let calls: String = (1..=5).map(|i| format!("far{i}(a); ")).collect();
    let imports: String = (1..=5)
        .map(|i| format!("import {{ far{i} }} from \"./far{i}\";\n"))
        .collect();
    f.files(&[(
        "src/start.ts",
        &format!(
            "{imports}import {{ near1 }} from \"./deep/near1\";\nimport {{ near2 }} from \"./deep/near2\";\n\
             export function start(a: any) {{ {calls}near1(a); near2(a); }}\n"
        ),
    )]);
    for i in 1..=5 {
        let text = format!("export function far{i}(a: any) {{ a.stop(); }}\n");
        f.files(&[(&format!("src/far{i}.ts"), &text)]);
    }
    for i in 1..=2 {
        let text = format!("export function near{i}(a: any) {{ a.stop(); }}\n");
        f.files(&[(&format!("src/deep/near{i}.ts"), &text)]);
    }
    f.files(&[("src/deep/goal.ts", "export function goal() {}\n")]);
    f.run("index");
    let (_, path) = f.explore("start -> goal", "path");
    let rows: Vec<&str> = (path.split_once("\n7 open ends, nearest first:\n"))
        .map_or(vec![], |(_, rows)| rows.lines().collect());
    let files = ["deep/near1", "deep/near2", "far1", "far2", "far3"];
    assert_eq!(rows.len(), 5, "{path}");
    for (row, file) in rows.iter().zip(files) {
        let start = format!("  text, unknown receiver  src/{file}.ts:1  export function ");
        assert!(row.starts_with(&start), "{path}");
    }
}

/// Without a view an answer may be three times as long as with one.
#[test]
fn explore_without_a_view_takes_up_to_12000_characters() {
    let f = Fixture::new();
    f.files(&[("a.ts", "export function shared() {}\n")]);
    let users: String = (0..200)
        .map(|i| {
            format!("export function a_user_with_a_rather_long_name_{i:03}() {{ shared(); }}\n")
        })
        .collect();
    f.files(&[(
        "b.ts",
        &format!("import {{ shared }} from \"./a\";\n{users}"),
    )]);
    f.run("index");
    let (_, answer) = f.explore("shared", "");
    let length = answer.chars().count();
    assert!((8000..=12_000).contains(&length), "{length}: {answer}");
    let (_, answer) = f.explore("shared", "users");
    assert!(answer.chars().count() <= 4000, "{answer}");
}

/// Past the budget, `uses` drops source lines and then places from the end, and says how many; a place it shows keeps
/// the name of what is used.
#[test]
fn explore_uses_past_its_budget_drops_source_lines_then_places_and_counts_them() {
    let f = Fixture::new();
    let used: String = (0..300)
        .map(|i| format!("export function used{i:03}() {{}}\n"))
        .collect();
    let calls: String = (0..300).map(|i| format!("  used{i:03}();\n")).collect();
    f.files(&[(
        "a.ts",
        &format!("{used}export function all() {{\n{calls}}}\n"),
    )]);
    f.run("index");
    let (_, answer) = f.explore("all", "uses");
    assert!(answer.chars().count() <= 4000, "{answer}");
    assert!(
        answer.contains("\ncut: dropped source lines, further rows; "),
        "{answer}"
    );
    let rows: Vec<&str> = answer.lines().filter(|l| l.starts_with("  used")).collect();
    for (i, row) in rows.iter().enumerate() {
        let start = format!("  used{i:03}  {}  exact  ->a.ts:{}", 302 + i, i + 1);
        assert_eq!(*row, start, "{answer}");
    }
    let omitted = format!("\nomitted {} uses, 0 other lines\n", 300 - rows.len());
    assert!(!rows.is_empty() && answer.contains(&omitted), "{answer}");
}

/// Words are matched against the parts of names: code before tests, a rare word over a common one, and of two that
/// match the same the one that other files link to.
#[test]
fn explore_orders_word_matches_by_role_rarity_and_links() {
    let f = Fixture::new();
    f.files(&[
        (
            "src/a.ts",
            "export function parseAlpha() {}\nexport function parseBeta() {}\nexport function parseGamma() {}\n\
             export function drawWidget() {}\n",
        ),
        (
            "src/b.ts",
            "import { parseBeta } from \"./a\";\nexport function start() { parseBeta(); }\n",
        ),
        ("tests/c.ts", "export function parseWidget() {}\n"),
    ]);
    f.run("index");
    let (_, answer) = f.explore("parse widget", "");
    let at = |name: &str| answer.find(&format!("\n{name}  function  "));
    let order = [
        "drawWidget",
        "parseBeta",
        "parseAlpha",
        "parseGamma",
        "parseWidget",
    ];
    let places: Vec<Option<usize>> = order.iter().map(|name| at(name)).collect();
    assert!(
        places.iter().all(Option::is_some) && places.is_sorted(),
        "{places:?}\n{answer}"
    );
}

/// A name in another case than its definition reaches no definition: it is answered from the text.
#[test]
fn explore_answers_a_name_in_another_case_from_the_text() {
    let f = Fixture::new();
    f.files(&[(
        "a.ts",
        "export function apiKey() {}\nexport const k = process.env.APIKEY;\n",
    )]);
    f.run("index");
    for view in ["", "users"] {
        let (code, answer) = f.explore("APIKEY", view);
        assert_eq!(code, 0, "{answer}");
        assert!(
            answer.contains("\nno definition of APIKEY") && answer.contains("process.env.APIKEY;"),
            "{view}: {answer}"
        );
        assert!(!answer.contains("apiKey  function"), "{view}: {answer}");
    }
}

/// `name()` asks for what `name` asks for.
#[test]
fn explore_takes_a_name_with_parentheses() {
    let f = Fixture::new();
    f.files(&[(
        "a.ts",
        "export function target() {}\nexport class S { run() { target(); } }\n\
         export function start() { target(); }\n",
    )]);
    f.run("index");
    let body = |text: &str| text.split_once('\n').map(|(_, body)| body.to_owned());
    for (bare, called, view) in [
        ("target", "target()", ""),
        ("target", "target()", "users"),
        ("target", "target()", "impact"),
        ("start", "start()", "uses"),
        ("start -> target", "start() -> target()", "path"),
        ("S::run", "S::run()", ""),
        ("S.run", "S.run()", "uses"),
        ("a.ts:target", "a.ts:target()", "users"),
    ] {
        let (code, answer) = f.explore(bare, view);
        let (with, said) = f.explore(called, view);
        assert_eq!(
            (code, body(&answer)),
            (with, body(&said)),
            "{called} {view}: {said}"
        );
    }
}

/// Where the graph is behind the files every statement that there is none takes a line more: the budget holds those
/// lines, so that none of them costs the end of the answer and its warnings.
#[test]
fn explore_behind_the_files_keeps_the_end_of_a_full_answer() {
    let f = Fixture::new();
    f.files(&[
        ("a.ts", "export function shared() {}\n"),
        ("c.ts", "export function shared() {}\n"),
    ]);
    // users in files that change after the index: their links are not read, and a line of the answer names them
    let late: Vec<String> = (0..4)
        .map(|i| format!("late_{i}_{}.ts", "l".repeat(40)))
        .collect();
    for name in &late {
        f.files(&[(
            name.as_str(),
            "import { shared } from \"./a\";\nshared();\n",
        )]);
    }
    let users: String = (0..400)
        .map(|i| format!("export function u{i:03}() {{ shared(); }}\n"))
        .collect();
    f.files(&[(
        "b.ts",
        &format!("import {{ shared }} from \"./a\";\n{users}"),
    )]);
    f.run("index");
    for name in &late {
        f.files(&[(
            name.as_str(),
            "import { shared } from \"./a\";\nshared(); shared();\n",
        )]);
    }
    let (_, answer) = f.explore("shared", "");
    assert!(answer.chars().count() <= 12_000, "{answer}");
    for kept in [
        "\nno link among them\nNOT complete, the index is behind the files\n",
        "\nreached through them: 0 definitions by proven links\nNOT complete, the index is behind the files\n",
        "\nnot answered for late_0_",
        "\nchanged since indexed: late_0_",
    ] {
        assert!(answer.contains(kept), "{kept}: {answer}");
    }
    assert!(!answer.contains("everything below"), "{answer}");
}

/// The heads of the sections of an answer by words are part of its budget: whatever is left of it, a full answer drops
/// parts it can spare and is not cut from its end.
#[test]
fn explore_by_words_is_not_cut_from_its_end_by_its_heads() {
    let f = Fixture::new();
    let long = "a".repeat(825);
    let mut code: String = (0..10)
        .map(|i| {
            format!(
                "export function parse_widget_{i}() {{ parse_widget_{}(); }}\n",
                (i + 1) % 10
            )
        })
        .collect();
    for i in 0..10 {
        for j in 0..12 {
            code += &format!("export function c{i}_{j}_{long}() {{ parse_widget_{i}(); }}\n");
        }
    }
    f.files(&[("a.ts", &code)]);
    f.run("index");
    // the query is written twice above the list, so each letter more leaves two fewer of the budget to the rest
    for n in 1..=120 {
        let query = format!("parse widget {}", "q".repeat(n));
        let (_, answer) = f.explore(&query, "");
        assert!(
            answer.contains("\nlinks among them:\n") && !answer.contains("everything below"),
            "{n}: {} {answer}",
            answer.chars().count()
        );
        if n == 1 {
            eprintln!("LENGTH {} {answer}", answer.chars().count());
        }
    }
}

/// An open end whose link may lead to several definitions says how many.
#[test]
fn explore_path_counts_the_definitions_an_open_end_may_lead_to() {
    let f = Fixture::new();
    f.files(&[
        (
            "a.ts",
            "export function goal() {}\ndeclare function h(a: number): void;\ndeclare function h(a: string): void;\n\
             export function byOverload() { h(1); }\n",
        ),
        (
            "Cargo.toml",
            "[package]\nname = \"open\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn goal() {}\npub trait A { fn go(&self); }\npub trait B { fn go(&self); }\n\
             pub fn by_bounds<T: A + B>(x: &T) { x.go() }\n",
        ),
    ]);
    f.run("index");

    for (query, row) in [
        (
            "byOverload -> a.ts:goal",
            "text, no body  a.ts:4  ->?2  export function byOverload()",
        ),
        (
            "by_bounds -> src/lib.rs:goal",
            "text, dispatch  src/lib.rs:4  ->?2  pub fn by_bounds",
        ),
    ] {
        let (_, path) = f.explore(query, "path");
        assert!(
            path.contains(&format!("\n1 open end, nearest first:\n  {row}")),
            "{path}"
        );
    }
}

/// A cut from the end of a full answer never reaches its header, what it could not read, its status or what it says of
/// the cut, whatever the view.
#[test]
fn explore_keeps_its_warnings_whatever_is_cut_in_every_view() {
    let f = Fixture::new();
    let long = "a_directory_with_a_long_name_for_the_package_it_holds";
    for i in 0..220 {
        let text = "import { goal } from \"../../src/goal\";\nexport function main() { goal(); }\n";
        f.files(&[(&format!("pkg{i:03}/{long}/main.ts"), text)]);
    }
    let big: String = (0..300)
        .map(|i| format!("export function a_function_with_a_rather_long_name_{i:03}() {{}}\n"))
        .collect();
    let links: String = (0..300)
        .map(|i| format!("- [gone](a_file_that_is_not_there_at_all_{i:03}.md)\n"))
        .collect();
    f.files(&[
        ("src/goal.ts", "export function goal() {}\n"),
        ("src/big.ts", &big),
        ("notes.md", &links),
    ]);
    // ten routes of two hops whose lines alone are longer than an answer with a view
    let leaf = "a".repeat(70);
    let bridge = |i: usize| format!("bridge_{i}_{}", "q".repeat(150));
    let mut start = String::new();
    let mut calls = String::new();
    for i in 0..10 {
        let text = format!(
            "import {{ goal }} from \"../../../src/goal\";\nexport function {}() {{ goal(); }}\n",
            bridge(i)
        );
        f.files(&[(&format!("group_{i}_{leaf}/one/{leaf}/long.ts"), &text)]);
        start += &format!(
            "import {{ {} }} from \"./group_{i}_{leaf}/one/{leaf}/long\";\n",
            bridge(i)
        );
        calls += &format!("{}(); ", bridge(i));
    }
    f.files(&[(
        "start.ts",
        &format!("{start}export function start() {{ {calls}}}\n"),
    )]);
    let late: Vec<String> = (0..6).map(|i| format!("late/late_{i}.ts")).collect();
    for name in &late {
        f.files(&[(name.as_str(), "export const late = 1;\n")]);
    }
    f.run("index");
    for name in &late {
        f.files(&[(name.as_str(), "export const late = 22;\n")]);
    }

    for (query, view, budget) in [
        ("main", "", 12_000),
        ("main", "users", 4_000),
        ("main", "impact", 4_000),
        ("main", "uses", 4_000),
        ("main -> goal", "path", 4_000),
        ("start -> goal", "path", 4_000),
        ("src/big.ts", "outline", 4_000),
        ("notes.md", "drift", 4_000),
    ] {
        let (_, answer) = f.explore(query, view);
        let length = answer.chars().count();
        assert!(length <= budget, "{view}: {length}");
        let header = answer.lines().next().unwrap_or_default();
        assert!(
            header.starts_with("explore ") && header.ends_with(", stale"),
            "{view}: {answer}"
        );
        assert!(
            answer.contains("\nchanged since indexed: late/late_"),
            "{view}: {answer}"
        );
        // the routes from `main` fit, with those past five counted where they stand
        if query != "main -> goal" {
            assert!(answer.contains("\ncut: dropped "), "{view}: {answer}");
        }
        if matches!(view, "users" | "impact") {
            assert!(answer.contains("\nNOT complete"), "{view}: {answer}");
        }
    }
}

/// A field of an interface may be a getter in what implements it, which nothing in the graph rules out: reading it stays
/// an open end.
#[test]
fn explore_path_keeps_open_a_read_of_an_interface_field() {
    let f = Fixture::new();
    f.files(&[
        (
            "contract.ts",
            "export interface Shape { readonly size: number; }\nexport function read(x: Shape) { return x.size; }\n",
        ),
        (
            "app.ts",
            "import { Shape, read } from \"./contract\";\nexport function goal() { return 42; }\n\
             const shape: Shape = { get size() { return goal(); } };\nexport function start() { return read(shape); }\n",
        ),
    ]);
    f.run("index");
    let (_, path) = f.explore("read -> goal", "path");
    assert!(
        path.contains(
            "\n1 open end, nearest first:\n  text, dispatch  contract.ts:2  ->contract.ts:1  "
        ),
        "{path}"
    );
}

/// The files of the definitions that reach what is asked are listed tests first, by the role of the definitions in them:
/// a test module inside a file of code makes it one of those.
#[test]
fn explore_lists_the_files_with_tests_first_among_those_that_reach() {
    let f = Fixture::new();
    f.files(&[
        (
            "Cargo.toml",
            "[package]\nname = \"order\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "mod a;\nmod b;\nmod c;\nmod d;\nmod e;\nmod z_checks;\npub fn target() {}\npub fn direct() { target(); }\n",
        ),
        (
            "src/z_checks.rs",
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn covers_target() { crate::direct(); }\n}\n",
        ),
    ]);
    for name in ["a", "b", "c", "d", "e"] {
        let text = format!("pub fn {name}_client() {{ crate::direct(); }}\n");
        f.files(&[(&format!("src/{name}.rs"), &text)]);
    }
    f.run("index");
    let (_, answer) = f.explore("target", "");
    assert!(
        answer.contains(
            "\nreached through them: 6 definitions, 1 of them in tests\n  src/z_checks.rs  1 definition\n"
        ),
        "{answer}"
    );
}

/// A section, a body or a row of the reach that the budget leaves out is named by the `cut:` line, with the view that
/// gives it.
#[test]
fn explore_names_the_sections_and_rows_its_budget_leaves_out() {
    let f = Fixture::new();
    let long = "a".repeat(760);
    for i in 0..30 {
        let users: String = (0..5)
            .map(|j| format!("export function c{j}_{long}() {{ parse_widget_{i:02}(); }}\n"))
            .collect();
        let text = format!("export function parse_widget_{i:02}() {{}}\n{users}");
        f.files(&[(&format!("module{i:02}.ts"), &text)]);
    }
    f.run("index");
    let (_, answer) = f.explore("parse widget", "");
    assert!(answer.matches("\nusers of ").count() < 3, "{answer}");
    let cut = answer.lines().find(|l| l.starts_with("cut: dropped "));
    assert!(
        cut.is_some_and(|c| c.contains("users sections (view=users)") && !c.contains("everything")),
        "{cut:?}"
    );

    let f = Fixture::new();
    let deep = "a_long_directory_name_".repeat(5);
    for i in 0..80 {
        let text = "export function target() {}\n";
        f.files(&[(&format!("t{i:02}/{deep}/lib.ts"), text)]);
    }
    let direct = format!(
        "import {{ target }} from \"./t00/{deep}/lib\";\nexport function direct() {{ target(); }}\n"
    );
    f.files(&[("direct.ts", &direct)]);
    for i in 0..5 {
        let text =
            "import { direct } from \"../../direct\";\nexport function client() { direct(); }\n";
        f.files(&[(&format!("c{i}/{deep}/client.ts"), text)]);
    }
    f.run("index");
    let (_, answer) = f.explore("target", "");
    let shown = answer.matches("  1 definition\n").count();
    let cut = answer.lines().find(|l| l.starts_with("cut: dropped "));
    assert!(shown < 5, "{shown}: {answer}");
    assert!(
        cut.is_some_and(|c| c.contains("reach (view=impact)") && !c.contains("everything")),
        "{shown} {cut:?}: {answer}"
    );
}
