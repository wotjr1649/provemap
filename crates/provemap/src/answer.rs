use crate::{Project, mcp};
use anyhow::{Result, ensure};
use provemap_engine::{
    display_text,
    fresh::read_fresh,
    index::{Decoded, Extractor, decode, hash},
    markdown, query, role, settings, source_text,
    store::{self, MinVersion},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::Ordering,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn escape(v: &mut Value) {
    match v {
        Value::String(s) => *s = display_text(s),
        Value::Array(a) => a.iter_mut().for_each(escape),
        Value::Object(m) => {
            // Symbol keys are also request inputs. Quote the escape introducer itself.
            if m.contains_key("ordinal") && m.contains_key("qualified_name") {
                for field in m.values_mut() {
                    if let Value::String(s) = field {
                        *s = s.replace('\\', r"\u{5C}");
                    }
                }
            }
            for (field, value) in m.iter_mut() {
                match value {
                    Value::String(s) if field == "snippet" => *s = source_text(s),
                    _ => escape(value),
                }
            }
        }
        _ => (),
    }
}

fn decode_key(s: &str) -> Result<String> {
    let mut parts = s.split(r"\u{");
    let mut raw = parts.next().unwrap().to_owned();
    for part in parts {
        let (code, tail) = part
            .split_once('}')
            .ok_or(anyhow::anyhow!("key encoding"))?;
        let ch = char::from_u32(u32::from_str_radix(code, 16)?)
            .ok_or(anyhow::anyhow!("key encoding"))?;
        ensure!(
            ch == '\\' || display_text(&ch.to_string()) != ch.to_string(),
            "key encoding"
        );
        raw.push(ch);
        raw.push_str(tail);
    }
    Ok(raw)
}

/// Adds the source of each item in a file an extractor reads as code or a document. Any other file (data, configuration,
/// `.env`, a key) may hold credentials and is answered by name and path: a client's own read rules do not bind this server.
fn snippets(items: &mut Value, files: &BTreeMap<String, String>) {
    let owners = markdown::mixed();
    let quoted = |path: &str| role::quotable(owners.language(path));
    if let Some(list) = items.as_array_mut() {
        for item in list {
            let span = &item["item_span"];
            if let Some(text) = item["path"]
                .as_str()
                .filter(|p| quoted(p))
                .and_then(|p| files.get(p))
                && let (Some(a), Some(b)) = (span["start_byte"].as_u64(), span["end_byte"].as_u64())
                && let Some(part) =
                    text.get(a as usize..if b == 0 { text.len() } else { b as usize })
            {
                item["snippet"] = json!(part.chars().take(1024).collect::<String>());
            }
        }
    }
}

fn cursor(ctx: &str, epoch: &str, version: u64, position: usize) -> String {
    format!(
        "{position:x}.{}",
        hash(format!("{ctx}/{epoch}/{version}/{position}").as_bytes())
    )
}
fn count<T: serde::Serialize>(files: &[T]) -> Value {
    json!({"count":files.len(),"files":files})
}

/// The plain-text answer of `explore`. `changed` names files just edited, which the answer waits for up to
/// `wait_ms`.
pub fn explore(
    project: &Project,
    text: &str,
    view: impl Into<Option<query::answer::View>>,
    changed: &[String],
    wait_ms: u64,
) -> Result<query::answer::Reply> {
    let cfg = &settings::get().answers;
    ensure!(
        !text.trim().is_empty() && text.chars().count() <= 256,
        "query length"
    );
    ensure!(
        changed.len() <= cfg.max_fresh_paths && wait_ms <= cfg.max_wait_ms,
        "invalid limit"
    );
    let mut reader = project.reader()?;
    let (answer, _) = read_fresh(
        &mut reader,
        &project.root,
        changed,
        None,
        Duration::from_millis(wait_ms),
        |c| query::answer::answer(c, &project.root, &project.cache, text, view),
    )?;
    Ok(answer.value)
}

/// An `explore` call that names a view, which the plain-text form answers.
pub fn explore_view(project: &Project, args: &Value) -> Result<String> {
    mcp::validate("explore", args)?;
    let view = match args["view"].as_str() {
        Some("users") => query::answer::View::Users,
        Some("impact") => query::answer::View::Impact,
        Some("uses") => query::answer::View::Uses,
        Some("path") => query::answer::View::Path,
        Some("outline") => query::answer::View::Outline,
        Some("drift") => query::answer::View::Drift,
        _ => anyhow::bail!("unknown view"),
    };
    let changed: Vec<String> = args
        .get("fresh_paths")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let text = args["query"].as_str().unwrap_or_default();
    let wait = args["wait_ms"].as_u64().unwrap_or(0);
    Ok(explore(project, text, view, &changed, wait)?.text)
}

pub fn run(project: &Project, tool: &str, mut args: Value) -> Result<Value> {
    mcp::validate(tool, &args)?;
    let cfg = &settings::get().answers;
    let get = |k: &str, d: usize| args[k].as_u64().map_or(d, |i| i as usize);
    let depth = get("depth", 1);
    let wait = get("wait_ms", 0);
    let tokens = get("budget_tokens", cfg.default_tokens);
    let limit = if tool == "explore" {
        cfg.explore_items
    } else {
        get("limit", cfg.default_limit)
    };
    ensure!(
        (1..=cfg.max_depth).contains(&depth)
            && wait <= cfg.max_wait_ms as usize
            && (1..=cfg.max_tokens).contains(&tokens)
            && (tool == "explore" || (1..=cfg.max_limit).contains(&limit)),
        "invalid limit"
    );
    if tool == "explore" {
        ensure!(
            args["query"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 256),
            "query length"
        );
    }
    if let Some(t) = args["target"].as_str() {
        ensure!(!t.trim().is_empty(), "missing target");
    }
    if let Some(d) = args["direction"].as_str() {
        ensure!(matches!(d, "in" | "out" | "both"), "direction");
    }
    let paths: Vec<String> = args
        .get("fresh_paths")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    ensure!(paths.len() <= cfg.max_fresh_paths, "too many fresh paths");
    let min = args.get("min_version").map(|m| MinVersion {
        db_epoch: m["db_epoch"].as_str().unwrap().to_owned(),
        graph_version: m["graph_version"].as_u64().unwrap(),
    });
    let want = args.get("fresh_paths").is_some() || min.is_some();
    let supplied = args.as_object_mut().unwrap().remove("cursor");
    let offset = if let Some(v) = &supplied {
        let s = v.as_str().unwrap();
        ensure!(s.len() <= 81 && tool != "status", "invalid cursor");
        let n = usize::from_str_radix(s.split_once('.').ok_or(anyhow::anyhow!("cursor"))?.0, 16)?;
        ensure!(n > 0 && n <= u32::MAX as usize, "cursor");
        n
    } else {
        0
    };
    let ctx = hash(
        json!([project.root.path(), project.id, tool, args, cfg])
            .to_string()
            .as_bytes(),
    );
    if let Some(s) = args["target"].as_str()
        && s.trim_start().starts_with('{')
        && let Ok(Value::Object(key)) = serde_json::from_str::<Value>(s)
    {
        args["target"] = Value::Object(key);
        mcp::validate(tool, &args)?;
    }
    if let Some(key) = args.get_mut("target").and_then(Value::as_object_mut) {
        for field in key.values_mut() {
            if let Value::String(s) = field {
                *s = decode_key(s)?;
            }
        }
    }
    let mut reader = project.reader()?;
    let (result, mut health) = read_fresh(
        &mut reader,
        &project.root,
        &paths,
        min.as_ref(),
        Duration::from_millis(wait as u64),
        |c| {
            let (epoch, version) = store::read_version(c)?;
            if supplied
                .as_ref()
                .is_some_and(|s| s != &cursor(&ctx, &epoch, version, offset))
            {
                return Err(store::StoreError::Invalid("cursor mismatch".into()));
            }
            let startup = store::meta(c, "startup")?.as_deref() == Some("1") || version == 0;
            let completion = store::completion(c)?;
            let blocked = startup || completion.discovery_pending;
            let mut page = if blocked && tool != "status" {
                json!({"error":"input_pending"})
            } else {
                query::page(c, tool, &args, offset, limit)?
            };
            let key = &page["target_resolution"]["key"];
            if tool == "relations" && key["kind"] == "@line" && args["direction"] != "in" {
                args["line_span"] = store::line_span(
                    c,
                    key["path"].as_str().unwrap(),
                    key["ordinal"].as_u64().unwrap() as usize,
                )?;
                page = query::page(c, tool, &args, offset, limit)?;
            }
            store::add_coordinates(c, &mut page)?;
            let last = store::meta(c, "last_sweep")?.and_then(|x| x.parse::<u64>().ok());
            let skips = store::meta(c, "skipped")?;
            Ok((page, last, skips, startup))
        },
    )?;
    let (mut body, last, skips, startup) = result.value;
    if health.discovery_pending && tool != "status" {
        body = json!({"error":"input_pending"});
    }
    let m = body.as_object_mut().unwrap();
    let more = m.remove("_more") == Some(json!(true));
    let hashes = m.remove("_hashes").unwrap_or(json!({}));
    let sizes = m.remove("_sizes").unwrap_or(json!({}));
    let mut pending: BTreeSet<_> = health
        .pending
        .drain(..)
        .chain(health.completion.queued_files().cloned())
        .chain(health.completion.failed_inputs.keys().cloned())
        .collect();
    let mut unchecked = vec![];
    let mut files = BTreeMap::new();
    let mut left = cfg.rehash_bytes;
    let mut reads = 0;
    for (p, h) in hashes.as_object().unwrap() {
        if files.contains_key(p) || pending.contains(p) || unchecked.contains(p) {
            continue;
        }
        let size = sizes[p].as_u64().unwrap_or(u64::MAX);
        if reads >= cfg.rehash_files || size > left {
            unchecked.push(p.clone());
            continue;
        }
        reads += 1;
        left -= size;
        if let Ok(f) = project.root.read_up_to(p, size)
            && h == &hash(&f.bytes)
            && let Decoded::Text { text, .. } = decode(&f.bytes)
        {
            files.insert(p.clone(), text);
        } else {
            pending.insert(p.clone());
        }
    }
    let mut skipped: BTreeSet<(String, String)> =
        serde_json::from_str(skips.as_deref().unwrap_or("[]"))?;
    skipped.extend(health.skipped);
    let skipped = skipped
        .into_iter()
        .map(|(path, reason)| json!({"path":path,"reason":reason}))
        .collect::<Vec<_>>();
    let rows = if tool == "relations" {
        "edges"
    } else {
        "items"
    };
    if tool == "explore"
        && let Some(items) = body.get_mut(rows)
    {
        snippets(items, &files);
    }
    body["db_epoch"] = json!(result.db_epoch);
    body["graph_version"] = json!(result.graph_version);
    body["index_state"] = json!(if startup || health.discovery_pending {
        "building"
    } else {
        health.completion.index_state()
    });
    body["discovery_pending"] = json!(health.discovery_pending);
    body["rehash_owed"] = json!(health.completion.rehash_owed);
    body["failed_inputs"] = json!(health.completion.failed_inputs.iter().collect::<Vec<_>>());
    if want {
        body["reached"] = json!(!startup && result.reached == Some(true));
    }
    body["pending"] = count(&pending.into_iter().collect::<Vec<_>>());
    body["unchecked"] = count(&unchecked);
    body["skipped"] = count(&skipped);
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    body["last_sweep_age_ms"] = json!(last.map(|t| now.saturating_sub(t)));
    if tool == "status" {
        body["writer"] = json!(if project.writer.load(Ordering::Acquire) {
            "local"
        } else {
            "reader"
        });
        body["assumptions"] = json!(
            "Resolved targets are unique under the indexed language rules. No compiler, build script or macro expansion runs."
        );
    }
    escape(&mut body);
    let mut cut = more;
    let bound = matches!(tool, "explore" | "relations");
    loop {
        let len = body[rows].as_array().map_or(0, Vec::len);
        body["truncated"] = json!(cut);
        body["cursor"] =
            json!(cut.then(|| cursor(&ctx, &result.db_epoch, result.graph_version, offset + len)));
        if !bound || body.to_string().chars().count() <= tokens * 4 {
            return Ok(body);
        }
        let items = body[rows].as_array_mut().ok_or(anyhow::anyhow!("budget"))?;
        if let Some(item) = items.iter_mut().rev().find(|i| i.get("snippet").is_some()) {
            item.as_object_mut().unwrap().remove("snippet");
            continue;
        }
        ensure!(len > 1, "budget too small");
        items.pop();
        cut = true;
    }
}
