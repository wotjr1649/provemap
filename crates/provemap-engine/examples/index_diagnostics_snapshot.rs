//! Reads one pinned snapshot of the Stage 1 synthetic tree. This is a Cargo example, separate from the product.

use std::{env, fs, path::Path, time::Duration};

use provemap_engine::{
    confine::Root,
    data_dir::{self, Placement},
    fresh::read_fresh_with,
    query::{
        self,
        answer::{Cache, View},
    },
    settings,
    store::{self, Reader},
};
use serde_json::{Value, json};

const MARKER: &str = "provemap-stage1-synthetic-v1";
const NAMES: [&str; 5] = [
    "added_target",
    "edited_target",
    "replaced_target",
    "appended_target",
    "control_target",
];

fn plain_dir(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || is_link(&meta) {
        return Err(std::io::Error::other(
            "expected a plain synthetic directory",
        ));
    }
    Ok(())
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [id, state, changed] = args.as_slice() else {
        return Err("expected a synthetic run id, state and changed path".into());
    };
    let hex_id = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    let valid_state = state == "candidate-incremental"
        || (0..=6).any(|i| {
            state == &format!("candidate-full-{i:02}") || state == &format!("base-full-{i:02}")
        });
    if !hex_id
        || !valid_state
        || !matches!(changed.as_str(), "-" | "src/changing.rs" | "src/stable.rs")
        || env::var("PROVEMAP_STAGE1_SYNTHETIC").as_deref() != Ok(id.as_str())
    {
        return Err("refused synthetic snapshot request".into());
    }

    let run = env::temp_dir().join(format!("provemap-index-diagnostics-{id}"));
    let root_path = run.join("tree");
    let state_path = run.join(state);
    let base = state_path.join("local");
    for dir in [&run, &root_path, &state_path, &base] {
        plain_dir(dir)?;
    }
    let marker = run.join("created");
    let marker_meta = fs::symlink_metadata(&marker)?;
    if !marker_meta.is_file()
        || is_link(&marker_meta)
        || marker_meta.len() != MARKER.len() as u64
        || fs::read_to_string(marker)? != MARKER
    {
        return Err("synthetic run marker is absent or invalid".into());
    }

    let root = Root::new(&root_path)?;
    let engine = data_dir::engine_id(settings::components());
    let mut reader = Reader::open_placed(&root, &Placement::External { base }, &engine)?;
    let paths = if changed == "-" {
        vec![]
    } else {
        vec![changed.clone()]
    };
    let cache = Cache::default();
    let (read, fresh) = read_fresh_with(
        &mut reader,
        &root,
        &paths,
        None,
        Duration::ZERO,
        |conn, fresh| {
            let dump = store::dump(conn)?;
            if dump.len() > 64 * 1024 {
                return Err(store::StoreError::Invalid(
                    "synthetic dump exceeded 64 KiB".into(),
                ));
            }
            let mut answers = serde_json::Map::new();
            for name in NAMES {
                let reply = query::answer::answer(conn, &root, &cache, name, View::Users, fresh)?;
                answers.insert(
                    name.into(),
                    json!({"text": reply.text, "outcome": format!("{:?}", reply.outcome)}),
                );
            }
            let caller =
                query::answer::answer(conn, &root, &cache, "sample_caller", View::Uses, fresh)?;
            answers.insert(
                "sample_caller".into(),
                json!({"text": caller.text, "outcome": format!("{:?}", caller.outcome)}),
            );
            let skips = store::meta(conn, "skipped")?;
            let skips: Value = serde_json::from_str(skips.as_deref().unwrap_or("[]"))
                .map_err(|e| store::StoreError::Invalid(e.to_string()))?;
            let mut status = query::page(conn, "status", &json!({}), 0, 1)?;
            for field in ["_more", "_hashes", "_sizes"] {
                status.as_object_mut().expect("status object").remove(field);
            }
            Ok(json!({
                "dump": dump, "answers": answers, "status": status, "skipped": skips,
                "startup": store::meta(conn, "startup")?.as_deref() == Some("1"),
                "tracked_unknown": store::tracked_unknown(conn)?.is_some(),
            }))
        },
    )?;
    let completion = fresh.completion;
    let result = json!({
        "schema": 1, "engine_id": engine, "db_epoch": read.db_epoch, "graph_version": read.graph_version,
        "pending": fresh.pending, "fresh_skipped": fresh.skipped, "discovery_pending": fresh.discovery_pending,
        "completion": {
            "index_state": completion.index_state(), "queued": completion.queued,
            "failed_inputs": completion.failed_inputs, "full_sweep_seen": completion.full_sweep_seen,
            "discovery_pending": completion.discovery_pending, "rehash_owed": completion.rehash_owed,
            "retryable_parses": completion.retryable_parses,
        },
        "snapshot": read.value,
    });
    println!("{result}");
    Ok(())
}
