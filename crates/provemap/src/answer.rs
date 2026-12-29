use crate::{Project, mcp};
use anyhow::{Result, ensure};
use provemap_engine::{
    data_dir, display_text,
    fresh::{MAX_FRESH_PATHS, MAX_WAIT_MS, read_fresh, read_fresh_with},
    query, settings, store,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::atomic::Ordering,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Characters a query may have.
pub const MAX_QUERY: usize = 256;

/// The answer of `explore`. `changed` names files just edited, which the answer waits for up to `wait_ms`, or as long
/// as a wait may be.
pub fn explore(
    project: &Project,
    text: &str,
    view: impl Into<Option<query::answer::View>>,
    changed: &[String],
    wait_ms: u64,
) -> Result<query::answer::Reply> {
    #[cfg(feature = "index-diagnostics")]
    let mut trace = provemap_engine::diagnostics::Activity::start("mcp_query");
    // a space or a line end around a query is no part of the name
    let text = text.trim();
    ensure!(
        !text.is_empty() && text.chars().count() <= MAX_QUERY,
        "query length"
    );
    ensure!(changed.len() <= MAX_FRESH_PATHS, "invalid limit");
    let mut reader = project.reader().map_err(no_graph)?;
    let (answer, _freshness) = read_fresh_with(
        &mut reader,
        &project.root,
        changed,
        None,
        Duration::from_millis(wait_ms.min(MAX_WAIT_MS)),
        |c, seen| query::answer::answer(c, &project.root, &project.cache, text, view, seen),
    )
    .map_err(no_graph)?;
    #[cfg(feature = "index-diagnostics")]
    if let Some(trace) = &mut trace {
        trace.finish(json!({
            "outcome": "ok",
            "db_epoch": provemap_engine::diagnostics::graph_epoch(&answer.db_epoch),
            "graph_version": answer.graph_version,
            "reached": answer.reached,
            "unconfirmed_paths": _freshness.pending.len(),
        }));
    }
    Ok(answer.value)
}

/// A missing graph in words a caller can act on, where a store error would only say that something failed.
fn no_graph(error: store::StoreError) -> anyhow::Error {
    let none = match &error {
        store::StoreError::Placement(e) => matches!(e.reason(), Some(data_dir::Reason::NotCreated)),
        store::StoreError::Invalid(said) => said == query::answer::NOT_BUILT,
        _ => false,
    };
    if none {
        anyhow::anyhow!(query::answer::NOT_BUILT)
    } else {
        error.into()
    }
}

/// An `explore` call of the server.
pub fn explore_tool(project: &Project, args: mcp::Explore) -> Result<String> {
    let changed = args.fresh_paths.unwrap_or_default();
    let view = args.view.map(query::answer::View::from);
    Ok(explore(
        project,
        &args.query,
        view,
        &changed,
        args.wait_ms.unwrap_or(0),
    )?
    .text)
}

impl From<mcp::View> for query::answer::View {
    fn from(view: mcp::View) -> Self {
        match view {
            mcp::View::Users => Self::Users,
            mcp::View::Impact => Self::Impact,
            mcp::View::Uses => Self::Uses,
            mcp::View::Path => Self::Path,
            mcp::View::Outline => Self::Outline,
            mcp::View::Drift => Self::Drift,
        }
    }
}

/// Every string of `status` is shown the way a path in an answer is: nothing in it can pass for other output.
fn escape(v: &mut Value) {
    match v {
        Value::String(s) => *s = display_text(s),
        Value::Array(a) => a.iter_mut().for_each(escape),
        Value::Object(m) => m.values_mut().for_each(escape),
        _ => (),
    }
}

fn count<T: serde::Serialize>(files: &[T]) -> Value {
    json!({"count":files.len(),"files":files})
}

/// The graph version, what the languages hold and the health of indexing, for the command line.
pub fn status(project: &Project) -> Result<Value> {
    let mut reader = project.reader()?;
    let (result, mut health) =
        read_fresh(&mut reader, &project.root, &[], None, Duration::ZERO, |c| {
            let version = store::read_version(c)?.1;
            let startup = store::meta(c, "startup")?.as_deref() == Some("1") || version == 0;
            let page = query::page(c, "status", &json!({}), 0, 1)?;
            let last = store::meta(c, "last_sweep")?.and_then(|x| x.parse::<u64>().ok());
            let skips = store::meta(c, "skipped")?;
            Ok((page, last, skips, startup))
        })?;
    let (mut body, last, skips, startup) = result.value;
    let m = body.as_object_mut().unwrap();
    for internal in ["_more", "_hashes", "_sizes"] {
        m.remove(internal);
    }
    let pending: BTreeSet<_> = health
        .pending
        .drain(..)
        .chain(health.completion.queued_files().cloned())
        .chain(health.completion.failed_inputs.keys().cloned())
        .collect();
    let mut skipped: BTreeSet<(String, String)> =
        serde_json::from_str(skips.as_deref().unwrap_or("[]"))?;
    skipped.extend(health.skipped);
    let skipped = skipped
        .into_iter()
        .map(|(path, reason)| json!({"path":path,"reason":reason}))
        .collect::<Vec<_>>();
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
    body["pending"] = count(&pending.into_iter().collect::<Vec<_>>());
    body["skipped"] = count(&skipped);
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    body["last_sweep_age_ms"] = json!(last.map(|t| now.saturating_sub(t)));
    body["writer"] = json!(if project.writer.load(Ordering::Acquire) {
        "local"
    } else {
        "reader"
    });
    body["assumptions"] = json!(
        "Resolved targets are unique under the indexed language rules. No compiler, build script or macro expansion runs."
    );
    // The `answers` settings are read and checked, and nothing uses them until step 3 removes them.
    let ignored = (json!(settings::get().answers) != json!(settings::Answers::default()))
        .then_some("answers");
    body["ignored_settings"] = json!(ignored.into_iter().collect::<Vec<_>>());
    escape(&mut body);
    Ok(body)
}
