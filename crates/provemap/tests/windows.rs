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
        let mut child = f
            .cmd("serve")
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
    fn call(&mut self, name: &str, args: Value) -> Value {
        let r = self.rpc("tools/call", json!({"name":name,"arguments":args}));
        assert_ne!(r["isError"], true, "{r}");
        let a = &r["structuredContent"];
        assert_eq!(
            serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap(),
            *a
        );
        assert!(a["db_epoch"].is_string() && a["graph_version"].is_number());
        a.clone()
    }
    fn ready(&mut self) -> Value {
        for _ in 0..120 {
            let a = self.call("status", json!({}));
            if a["index_state"] == "ready" {
                return a;
            }
            thread::sleep(Duration::from_millis(100));
        }
        panic!("not ready")
    }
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
        assert_eq!(tools.len(), 4);
        assert!(
            tools
                .iter()
                .all(|t| t["annotations"]["readOnlyHint"] == true)
        );
        let status = s.ready();
        assert_eq!(status["languages"].as_array().unwrap().len(), 3);
        let a = s.call("explore", json!({"query":"target.md#start"}));
        assert_eq!(a["items"][0]["kind"], "anchor", "{a}");
        let r = s.call(
            "relations",
            json!({"target":"target.md#start","direction":"in"}),
        );
        assert_eq!(r["edges"][0]["status"], "resolved", "{r}");
        let d = s.call("drift", json!({}));
        assert_eq!(d["items"][0]["reason"], "missing_file", "{d}");
        let h = s.call(
            "explore",
            json!({"query":"hello","fresh_paths":["main.rs"],"wait_ms":500}),
        );
        assert_eq!(h["reached"], true);
        assert_eq!(h["items"][0]["name"], "hello");
        assert!(h["items"][0]["snippet"].is_string());
        let err = s.rpc(
            "tools/call",
            json!({"name":"relations","arguments":{"target":"main.rs","depth":4}}),
        );
        assert_eq!(err["isError"], true);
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
        ("Cargo.toml", "# PLACEHOLDER\n[package]\nname = \"x\"\n"),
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
    let mut s = Server::launch(&f, false);
    s.ready();
    for (path, _) in files {
        let a = s.call("explore", json!({"query": path}));
        assert!(
            a["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["path"] == path),
            "{path}: {a}"
        );
        assert!(!a.to_string().contains("PLACEHOLDER"), "{path}: {a}");
    }
    for path in ["main.rs", "src.ts", "guide.md"] {
        let a = s.call("explore", json!({"query": path}));
        assert!(a["items"][0]["snippet"].is_string(), "{path}: {a}");
    }
}

#[test]
fn source_text_keeps_its_lines_and_tabs() {
    let f = Fixture::new();
    f.put(
        "main.rs",
        "pub fn hello() {\r\n\tlet _ = \"\u{202e}\";\r}\r\n",
    );
    let mut s = Server::launch(&f, false);
    s.ready();
    let a = s.call("explore", json!({"query": "hello"}));
    let item = a["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["path"] == "main.rs")
        .unwrap();
    assert_eq!(
        item["snippet"], "pub fn hello() {\n\tlet _ = \"\\u{202E}\";\n}",
        "{a}"
    );
}

#[test]
fn writer_handover() {
    let f = Fixture::new();
    let mut w = Server::launch(&f, false);
    let a = w.ready();
    assert_eq!(a["writer"], "local");
    let mut follower = Server::launch(&f, false);
    assert_eq!(follower.ready()["writer"], "reader");
    let start = std::time::Instant::now();
    drop(w);
    f.put("saved.ts", "export function newlySaved() {}");
    loop {
        let next = follower.call("status", json!({}));
        assert_eq!(next["db_epoch"], a["db_epoch"]);
        assert!(
            start.elapsed() <= Duration::from_secs(3),
            "lease takeover exceeded 3 seconds"
        );
        if next["writer"] == "local" {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    let result = follower.call(
        "explore",
        json!({"query":"newlySaved","fresh_paths":["saved.ts"],"wait_ms":2000}),
    );
    assert_eq!(result["reached"], true, "{result}");
    assert!(result["graph_version"].as_u64() > a["graph_version"].as_u64());
    assert_eq!(result["items"][0]["name"], "newlySaved");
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
fn pagination_and_freshness() {
    let f = Fixture::new();
    f.settings(r#"{"answers":{"explore_items":1,"rehash_files":1}}"#);
    let mut s = Server::launch(&f, false);
    let v = s.ready();
    let first = s.call("explore", json!({"query":"hello"}));
    assert!(first["truncated"].as_bool().unwrap());
    let cursor = &first["cursor"];
    let second = s.call("explore", json!({"query":"hello","cursor":cursor}));
    assert_ne!(second["items"][0]["key"], first["items"][0]["key"]);
    let line = s.call(
        "relations",
        json!({"target":"guide.md:2","direction":"out"}),
    );
    assert_eq!(line["edges"].as_array().unwrap().len(), 1, "{line}");
    assert_eq!(line["edges"][0]["from"]["span"]["start_line"], 2);
    assert_eq!(line["unchecked"]["count"], 1);
    for args in [
        json!({"query":"other","cursor":cursor}),
        json!({"query":"hello","budget_tokens":1}),
        json!({"query":"abc","wait_ms":2001}),
        json!({"query":"abc","fresh_paths":vec!["x";17]}),
        json!({"query":"q".repeat(257)}),
        json!({"query":"q","budget_tokens":16001}),
    ] {
        let r = s.rpc("tools/call", json!({"name":"explore","arguments":args}));
        assert_eq!(r["isError"], true, "{r}");
    }
    f.put("main.rs", "pub fn hello() { /* \u{202e} */ }");
    let after=s.call("explore",json!({"query":"hello","fresh_paths":["main.rs"],"wait_ms":2000,"min_version":{"db_epoch":v["db_epoch"],"graph_version":v["graph_version"].as_u64().unwrap()+1}}));
    assert_eq!(after["reached"], true, "{after}");
    let snippet = after["items"][0]["snippet"].as_str().unwrap();
    assert!(
        snippet.contains("\\u{202E}") && !snippet.contains('\u{202e}'),
        "{after}"
    );
    let expired = s.rpc(
        "tools/call",
        json!({"name":"explore","arguments":{"query":"hello","cursor":cursor}}),
    );
    assert_eq!(expired["isError"], true);
}

#[test]
fn escaped_keys_round_trip() {
    let f = Fixture::new();
    f.put(
        "a\u{200b}b.md",
        "# Name\n[missing](missing.md)\n\n<a id=\"literal\\u{200B}\"></a>\n",
    );
    f.put("ref.md", "[other](a\u{200b}b.md#name)\n");
    let mut s = Server::launch(&f, false);
    s.ready();
    let item = s.call("explore", json!({"query":"a\u{200b}b.md"}))["items"][0].clone();
    assert_eq!(item["key"]["path"], "a\\u{200B}b.md");
    let r = s.call("relations", json!({"target":item["key"],"direction":"out"}));
    assert_eq!(r["target_resolution"]["status"], "resolved", "{r}");
    assert_eq!(r["edges"][0]["reason"], "missing_file");
    let link = s.call("relations", json!({"target":"ref.md","direction":"out"}));
    let key = &link["edges"][0]["to"]["key"];
    assert_eq!(key["path"], "a\\u{200B}b.md", "{link}");
    let back = s.call("relations", json!({"target":key,"direction":"in"}));
    assert_eq!(back["edges"][0]["from"]["path"], "ref.md");
    let anchor = s.call("explore", json!({"query":"a\u{200b}b.md#literal\\u{200B}"}));
    let literal = &anchor["items"][0]["key"];
    assert_eq!(
        literal["qualified_name"], "literal\\u{5C}u{200B}",
        "{anchor}"
    );
    let back = s.call("relations", json!({"target":literal}));
    assert_eq!(back["target_resolution"]["status"], "resolved");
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
    let mut writer = Server::launch(&f, false);
    let active = writer.ready();
    let busy = f.cmd("index").output().unwrap();
    assert_eq!(busy.status.code(), Some(3));
    let status: Value = serde_json::from_slice(&busy.stdout).unwrap();
    assert_eq!(status["db_epoch"], active["db_epoch"]);
}

#[test]
fn unchecked_spans_and_settings_diagnostics() {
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
        let err = f.cmd("index").output().unwrap();
        assert!(!err.status.success());
        let text = String::from_utf8(err.stderr).unwrap();
        assert!(
            text.contains(expected) && !text.contains("PRIVATE-FIELD"),
            "{text}"
        );
    }
    f.settings(r#"{"answers":{"rehash_bytes":1}}"#);
    f.put("main.rs", "\r\n\rpub fn sample() {}\n");
    let mut s = Server::launch(&f, false);
    s.ready();
    let page = s.call("explore", json!({"query":"sample"}));
    assert_eq!(page["unchecked"]["count"], 1);
    assert_eq!(page["items"][0]["span"]["start_line"], 3);
    assert_eq!(page["items"][0]["span"]["end_line"], 3);
    assert!(page["items"][0].get("snippet").is_none());
    let page = s.call(
        "relations",
        json!({"target":"guide.md:2","direction":"out"}),
    );
    assert_eq!(page["edges"][0]["from"]["span"]["start_line"], 2);
}

/// Tier 1 (docs/changes/0002-multilang/tier1-adapter.md §2): Python through the product binary, with the answers' `db_epoch` and
/// `graph_version` (`Server::call` checks both on every answer).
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
    let v0 = s.ready();
    let area = s.call("explore", json!({"query":"area","languages":["python"]}));
    let methods: Vec<&Value> = area["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "method")
        .collect();
    let mut names: Vec<&str> = methods
        .iter()
        .map(|i| i["qualified_name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["Circle.area", "Shape.area"], "{area}");
    for m in &methods {
        assert_eq!(
            (&m["in_counts"]["candidate"], &m["in_counts"]["resolved"]),
            (&json!(2), &json!(0)),
            "{m}"
        );
    }
    let key = json!({"path":"app/shapes.py","kind":"class","qualified_name":"Circle","ordinal":0});
    let r = s.call("relations", json!({"target":key,"direction":"in"}));
    let edges = r["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 1, "{r}");
    assert_eq!(edges[0]["from"]["path"], "app/main.py");
    assert_eq!(
        (
            &edges[0]["status"],
            &edges[0]["reason"],
            &edges[0]["decider"]
        ),
        (&json!("candidate"), &json!("short_name"), &json!("py.name")),
        "{r}"
    );
    let st = s.call("status", json!({}));
    let py = st["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "python")
        .unwrap();
    assert_eq!(
        (&py["kind"], &py["tier"], &py["files"]),
        (&json!("programming"), &json!(1), &json!(5)),
        "{st}"
    );
    let describe = json!({"path":"app/shapes.py","kind":"method","qualified_name":"Shape.describe","ordinal":0});
    let twin = |s: &mut Server| {
        let r = s.call("relations", json!({"target":describe,"direction":"out"}));
        r["edges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["reason"] == "ambiguous_name" || e["reason"] == "short_name")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let before = twin(&mut s);
    assert_eq!(before["reason"], "ambiguous_name", "{before}");
    // the deletion of the twin changes the answer at the next graph_version
    fs::remove_file(f.0.join("한글/app/legacy.py")).unwrap();
    let next = json!({"db_epoch":v0["db_epoch"],"graph_version":v0["graph_version"].as_u64().unwrap() + 1});
    let after = s.call("relations", json!({"target":describe,"direction":"out","fresh_paths":["app/legacy.py"],"wait_ms":2000,"min_version":next}));
    assert_eq!(after["reached"], true, "{after}");
    assert!(after["graph_version"].as_u64().unwrap() > v0["graph_version"].as_u64().unwrap());
    let e = after["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["reason"] == "short_name")
        .unwrap();
    assert_eq!(
        (&e["status"], &e["decider"]),
        (&json!("candidate"), &json!("py.name")),
        "{after}"
    );
    let st = s.call("status", json!({}));
    let py = st["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == "python")
        .unwrap();
    assert_eq!(py["files"], 4, "{st}");
    // the rename of §2, from the base tree (legacy.py restored): the helper site targets legacy only, the inner site keeps its short name
    f.put("app/legacy.py", python[1].1);
    let shapes = python[0].1.replacen("def helper(x):", "def helper2(x):", 1);
    f.put("app/shapes.py", &shapes);
    let v1 = st["graph_version"].as_u64().unwrap();
    let next = json!({"db_epoch":st["db_epoch"],"graph_version":v1 + 1});
    let renamed = s.call("relations", json!({"target":describe,"direction":"out","fresh_paths":["app/legacy.py","app/shapes.py"],"wait_ms":2000,"min_version":next}));
    assert_eq!(renamed["reached"], true, "{renamed}");
    let helper: Vec<&Value> = renamed["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["from"]["name"] == "helper")
        .collect();
    assert_eq!(helper.len(), 1, "{renamed}");
    assert_eq!(
        (
            &helper[0]["status"],
            &helper[0]["reason"],
            &helper[0]["decider"]
        ),
        (&json!("candidate"), &json!("short_name"), &json!("py.name")),
        "{renamed}"
    );
    let targets: Vec<&Value> = helper[0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["key"]["path"])
        .collect();
    assert_eq!(targets, [&json!("app/legacy.py")], "{renamed}");
    let inner = s.call("relations", json!({"target":{"path":"app/shapes.py","kind":"function","qualified_name":"helper2","ordinal":0},"direction":"out"}));
    assert!(
        inner["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["status"] == "candidate"
                && e["reason"] == "short_name"
                && e["candidates"][0]["key"]["qualified_name"] == "helper2.inner"),
        "{inner}"
    );
    // no Python edge is resolved: out of each Python file and into every name this fixture shows
    for path in [
        "app/shapes.py",
        "app/main.py",
        "app/legacy.py",
        "app/그래프.py",
        "app/broken.py",
    ] {
        let r = s.call("relations", json!({"target":path,"direction":"out"}));
        for e in r["edges"].as_array().unwrap() {
            assert_ne!(e["status"], "resolved", "{path}: {e}");
        }
    }
    for q in ["area", "helper", "Circle", "run", "inner"] {
        let r = s.call("explore", json!({"query":q,"languages":["python"]}));
        for i in r["items"].as_array().unwrap() {
            assert_eq!(i["in_counts"]["resolved"], json!(0), "{q}: {i}");
        }
    }
}

/// Tier 1 (docs/changes/0002-multilang/tier1-adapter.md §3): Go and Java through the product binary, with the answers' `db_epoch` and
/// `graph_version` (`Server::call` checks both on every answer). Each fixture is installed whole, then queried and edited.
fn tier1_files_through_the_product_binary(
    language: &str,
    decider: &str,
    files: &[(&str, &str)],
    method: &str,
    methods: [&str; 2],
    class: (&str, &str, &str, usize),
    twin: (&str, &str, &str, &str),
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
    let v0 = s.ready();
    let found = s.call("explore", json!({"query":method,"languages":[language]}));
    let methods_found: Vec<&Value> = found["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "method")
        .collect();
    let mut names: Vec<&str> = methods_found
        .iter()
        .map(|i| i["qualified_name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, methods, "{found}");
    for m in &methods_found {
        assert_eq!(
            (&m["in_counts"]["candidate"], &m["in_counts"]["resolved"]),
            (&json!(2), &json!(0)),
            "{m}"
        );
    }
    let key = json!({"path":class.0,"kind":class.1,"qualified_name":class.2,"ordinal":0});
    let r = s.call("relations", json!({"target":key,"direction":"in"}));
    let edges = r["edges"].as_array().unwrap();
    assert_eq!(edges.len(), class.3, "{r}");
    for e in edges {
        assert_eq!(
            (&e["status"], &e["reason"], &e["decider"]),
            (&json!("candidate"), &json!("short_name"), &json!(decider)),
            "{r}"
        );
    }
    let st = s.call("status", json!({}));
    let row = st["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == language)
        .unwrap();
    assert_eq!(
        (&row["kind"], &row["tier"], &row["files"]),
        (&json!("programming"), &json!(1), &json!(files.len())),
        "{st}"
    );
    // the deletion of the twin changes the answer at the next graph_version
    let (twin_path, caller_path, caller_kind, caller_qn) = twin;
    let caller =
        json!({"path":caller_path,"kind":caller_kind,"qualified_name":caller_qn,"ordinal":0});
    let helper_edge = |s: &mut Server, extra: Value| {
        let mut args = json!({"target":caller,"direction":"out"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let r = s.call("relations", args);
        let e = r["edges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["from"]["name"] == "helper")
            .cloned()
            .unwrap_or(Value::Null);
        (r, e)
    };
    let (_, before) = helper_edge(&mut s, json!({}));
    assert_eq!(before["status"], "candidate", "{before}");
    let n_before = before["candidates"].as_array().unwrap().len();
    assert!(n_before >= 2, "{before}");
    fs::remove_file(f.0.join("한글").join(twin_path)).unwrap();
    let next = json!({"db_epoch":v0["db_epoch"],"graph_version":v0["graph_version"].as_u64().unwrap() + 1});
    let (after, e) = helper_edge(
        &mut s,
        json!({"fresh_paths":[twin_path],"wait_ms":2000,"min_version":next}),
    );
    assert_eq!(after["reached"], true, "{after}");
    assert!(after["graph_version"].as_u64().unwrap() > v0["graph_version"].as_u64().unwrap());
    assert_eq!(
        (&e["status"], &e["decider"]),
        (&json!("candidate"), &json!(decider)),
        "{after}"
    );
    assert!(
        e["candidates"].as_array().unwrap().len() < n_before,
        "{after}"
    );
    let st = s.call("status", json!({}));
    let row = st["languages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["language"] == language)
        .unwrap();
    assert_eq!(row["files"], files.len() - 1, "{st}");
    // no edge of the language is resolved: out of each of its files and into every name the fixture shows
    for (p, _) in files {
        if *p == twin_path {
            continue;
        }
        let r = s.call("relations", json!({"target":p,"direction":"out"}));
        for e in r["edges"].as_array().unwrap() {
            assert_ne!(e["status"], "resolved", "{p}: {e}");
        }
    }
    for q in ["area", "helper", "Circle", "run"] {
        let r = s.call("explore", json!({"query":q,"languages":[language]}));
        for i in r["items"].as_array().unwrap() {
            assert_eq!(i["in_counts"]["resolved"], json!(0), "{q}: {i}");
        }
    }
}

#[test]
fn go_tier1_through_the_product_binary() {
    tier1_files_through_the_product_binary(
        "go",
        "go.name",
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
        ["Circle.Area", "Square.Area"],
        ("app/shapes.go", "struct", "Circle", 2),
        (
            "app/legacy.go",
            "app/shapes.go",
            "method",
            "Circle.Describe",
        ),
    );
}

#[test]
fn java_tier1_through_the_product_binary() {
    tier1_files_through_the_product_binary(
        "java",
        "java.name",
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
        ["app.Circle.area", "app.Shape.area"],
        ("app/Circle.java", "class", "app.Circle", 2),
        (
            "other/Legacy.java",
            "app/Circle.java",
            "method",
            "app.Circle.describe",
        ),
    );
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
    let (code, nothing) = f.explore("absent", "users");
    assert_eq!(code, 4, "{nothing}");
    assert!(
        nothing.ends_with("nothing matches absent; try rg\n"),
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
    server.ready();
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
    assert!(open.contains("src/a.rs:17  hook();\n"), "{open}");
    assert!(!open.contains("no path"), "{open}");
    let (_, none) = f.explore("alone -> shared", "path");
    assert!(none.contains("\nno path from alone to shared\n"), "{none}");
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
    for view in ["", "users"] {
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
    let (code, answer) = f.explore("where are schemas generated", "");
    assert_eq!(code, 0, "{answer}");
    for expected in [
        "1 definition matches schemas generated; the first 1:\ngenerateSchema  function  src/schema.ts:1\n    1  export",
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
