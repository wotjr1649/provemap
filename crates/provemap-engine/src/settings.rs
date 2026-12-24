//! Effective startup limits. Library callers and evaluation use compiled defaults.
use crate::data_dir::COMPONENTS;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::OnceLock;

macro_rules! group {
 ($name:ident { $($key:ident : $t:ty = $default:expr),* $(,)? }) => {
 #[derive(Clone,Debug,Deserialize,Serialize,schemars::JsonSchema)]
 #[serde(default,deny_unknown_fields)]
 pub struct $name { $(pub $key:$t,)* }
 impl Default for $name { fn default()->Self {Self{$($key:$default,)*}} }
 };
}
group!(Inputs {
    max_file_bytes: u64 = crate::confine::MAX_FILE,
    binary_probe_bytes: usize = crate::index::BINARY_PROBE_BYTES,
    exclude_text_bytes: u64 = crate::discover::EXCLUDE_TEXT_BYTES
});
group!(Detect {
    head_bytes: usize = crate::detect::HEAD_BYTES
});
group!(Rust {
    extract_depth: u32 = crate::rust::extract::MAX_DEPTH,
    extract_max_links: u32 = crate::rust::extract::MAX_LINKS,
    resolve_max_work: u32 = crate::rust::resolve::MAX_WORK,
    resolve_max_nesting: u32 = crate::rust::resolve::MAX_NESTING,
    max_candidates: usize = crate::rust::resolve::MAX_CANDIDATES,
    crate_context_steps: usize = crate::rust::resolve::CRATE_CONTEXT_STEPS,
    module_visibility_steps: usize = crate::rust::resolve::MODULE_VISIBILITY_STEPS,
    macro_scope_steps: usize = crate::rust::resolve::MACRO_SCOPE_STEPS
});
group!(Typescript {
    ignore_text_bytes: usize = crate::typescript::IGNORE_TEXT_BYTES,
    extendable_json_bytes: usize = crate::typescript::EXTENDABLE_JSON_BYTES,
    extract_depth: u32 = crate::typescript::extract::MAX_DEPTH,
    receiver_chain_segments: usize = crate::typescript::extract::MAX_CHAIN,
    max_declarations: usize = crate::typescript::extract::MAX_DECLS,
    resolve_max_work: u32 = crate::typescript::resolve::MAX_WORK,
    resolve_max_nesting: u32 = crate::typescript::resolve::MAX_NESTING,
    max_candidates: usize = crate::typescript::resolve::MAX_CANDIDATES,
    receiver_unknown_max_candidates: usize = crate::typescript::resolve::MAX_NAME_CANDIDATES,
    extends_max_depth: usize = crate::typescript::modules::MAX_EXTENDS,
    project_reference_max_configs: usize = crate::typescript::modules::MAX_PROJECT_REFERENCES,
    ambient_max_entries: usize = crate::typescript::packages::MAX_ENTRIES,
    ambient_max_files: usize = crate::typescript::packages::MAX_FILES,
    ambient_max_bytes: u64 = crate::typescript::packages::MAX_BYTES,
    ambient_max_file_bytes: u64 = crate::typescript::packages::MAX_FILE_BYTES,
    ambient_timeout_ms: u32 = crate::typescript::packages::MAX_TIME.as_millis() as u32
});
group!(Graph {
    inputs: Inputs = Inputs::default(),
    detect: Detect = Detect::default(),
    rust: Rust = Rust::default(),
    typescript: Typescript = Typescript::default(),
    parse_timeout_ms: u32 = crate::index::PARSE_LIMIT.as_millis() as u32,
    markdown: Markdown = Markdown::default()
});
group!(Markdown {
    max_candidates: usize = 10
});
group!(Watch {
    quick_ms: u64 = 50,
    quick_path_count: usize = 8,
    quiet_ms: u64 = 300,
    max_delay_ms: u64 = 1000,
    sweep_interval_ms: u64 = 10000,
    stop_poll_ms: u64 = 100
});
group!(Workers {
    max_threads: usize = 8,
    stack_bytes: usize = 16 << 20,
    read_batch_bytes: usize = 64 << 20
});
group!(Storage {
    writer_cache_kib: i32 = 32768,
    writer_statement_cache_entries: usize = 32,
    busy_timeout_ms: u64 = 5000,
    wal_maintenance_bytes: u64 = crate::store::WAL_CHECKPOINT_BYTES,
    reset_wait_ms: u64 = 2000,
    poll_interval_ms: u64 = 10
});
// Read and checked so that an older file still loads; nothing uses a value until step 3 removes the group.
group!(Answers {
    max_wait_ms: u64 = crate::fresh::MAX_WAIT_MS,
    max_fresh_paths: usize = crate::fresh::MAX_FRESH_PATHS,
    rehash_files: usize = 64,
    rehash_bytes: u64 = 32 << 20,
    default_tokens: usize = 4000,
    max_tokens: usize = 16000,
    explore_items: usize = 20,
    default_limit: usize = 50,
    max_limit: usize = 200,
    max_depth: usize = 3,
    hook_chars: usize = 1000
});
#[derive(Clone, Default, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    #[serde(rename = "$schema")]
    pub schema: String,
    pub graph: Graph,
    pub watch: Watch,
    pub workers: Workers,
    pub storage: Storage,
    pub answers: Answers,
}

fn bounds(name: &str, default: &Value) -> (u64, u64) {
    let max = default.as_u64().unwrap();
    let min = match name {
        "stack_bytes" => max,
        "hook_chars" => 160,
        "sweep_interval_ms" => 100,
        "read_batch_bytes" | "wal_maintenance_bytes" => 4096,
        _ => 1,
    };
    (min, max)
}
pub fn schema() -> Value {
    fn annotate(node: &mut Value, default: &Value) {
        if let Some(obj) = default.as_object() {
            for (k, v) in obj {
                let field = &mut node["properties"][k];
                if v.is_number() {
                    let (min, max) = bounds(k, v);
                    field["minimum"] = json!(min);
                    field["maximum"] = json!(max);
                    field["default"] = json!(max);
                } else if v.is_object() {
                    annotate(field, v);
                }
            }
        }
    }
    let mut generator = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    let mut schema = json!(generator.root_schema_for::<Settings>());
    annotate(&mut schema, &json!(Settings::default()));
    schema
}

fn ranges(key: &str, v: &Value, d: &Value) -> Result<(), String> {
    if let Some(obj) = v.as_object() {
        for (k, x) in obj {
            ranges(k, x, &d[k])?;
        }
    } else if key != "$schema" {
        let (min, max) = bounds(key, d);
        if !v.as_u64().is_some_and(|x| (min..=max).contains(&x)) {
            return Err(format!("{key} requires {min}..={max}"));
        }
    }
    Ok(())
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        ranges("", &json!(self), &json!(Self::default()))?;
        let w = &self.watch;
        if w.quick_ms > w.quiet_ms || w.quiet_ms > w.max_delay_ms {
            return Err("watch requires quick_ms <= quiet_ms <= max_delay_ms".into());
        }
        let t = &self.graph.typescript;
        if t.ambient_max_files > t.ambient_max_entries
            || t.ambient_max_file_bytes > t.ambient_max_bytes
        {
            return Err("ambient files or bytes exceed total".into());
        }
        if self.answers.default_limit > self.answers.max_limit
            || self.answers.default_tokens > self.answers.max_tokens
        {
            return Err("answer default exceeds maximum".into());
        }
        Ok(())
    }
    fn effective(&self) -> Vec<(&'static str, u32)> {
        let v = json!(self);
        let mut c = COMPONENTS.to_vec();
        for (k, x) in &mut c {
            if k.starts_with("graph.") {
                *x = k.split('.').fold(&v, |a, b| &a[b]).as_u64().unwrap() as u32;
            }
        }
        c
    }
}
struct Active {
    values: Settings,
    components: Vec<(&'static str, u32)>,
}
impl Active {
    fn new(values: Settings) -> Self {
        Self {
            components: values.effective(),
            values,
        }
    }
}
static ACTIVE: OnceLock<Active> = OnceLock::new();
pub fn install(s: Settings) -> Result<(), String> {
    s.validate()?;
    ACTIVE
        .set(Active::new(s))
        .map_err(|_| "settings already active".into())
}
fn active() -> &'static Active {
    ACTIVE.get_or_init(|| Active::new(Settings::default()))
}
pub fn get() -> &'static Settings {
    &active().values
}
pub fn components() -> &'static [(&'static str, u32)] {
    &active().components
}
pub(crate) fn parse_timeout() -> std::time::Duration {
    std::time::Duration::from_millis(get().graph.parse_timeout_ms.into())
}
pub(crate) fn poll() -> std::time::Duration {
    std::time::Duration::from_millis(get().storage.poll_interval_ms)
}
pub(crate) fn reset_wait() -> std::time::Duration {
    std::time::Duration::from_millis(get().storage.reset_wait_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_and_identity() {
        let original = Settings::default();
        let defaults = json!(original);
        let mut leaves = Vec::new();
        fn visit(v: &Value, path: &str, leaves: &mut Vec<String>) {
            if let Some(m) = v.as_object() {
                for (k, val) in m {
                    visit(val, &format!("{path}/{k}"), leaves);
                }
            } else if v.is_number() {
                leaves.push(path.to_string());
            }
        }
        visit(&defaults, "", &mut leaves);
        assert_eq!(original.effective(), COMPONENTS);
        let schema = schema();
        let mut count = 0;
        for path in leaves {
            let node = path
                .split('/')
                .skip(1)
                .fold(&schema, |v, k| &v["properties"][k]);
            let limit = defaults.pointer(&path).unwrap().as_u64().unwrap();
            assert_eq!(node["maximum"], limit);
            assert_eq!(node["default"], limit);
            let mut value = defaults.clone();
            for n in [0, limit + 1] {
                *value.pointer_mut(&path).unwrap() = json!(n);
                assert!(
                    serde_json::from_value::<Settings>(value.clone())
                        .unwrap()
                        .validate()
                        .is_err(),
                    "{path}"
                );
            }
            if limit > node["minimum"].as_u64().unwrap() {
                *value.pointer_mut(&path).unwrap() = json!(limit - 1);
                let s = serde_json::from_value::<Settings>(value).unwrap();
                s.validate().unwrap_or_else(|e| panic!("{path} {e}"));
                let graph = path.starts_with("/graph/");
                assert_eq!(s.effective() != COMPONENTS, graph, "{path}");
                count += usize::from(graph);
            }
        }
        assert_eq!(
            count,
            COMPONENTS
                .iter()
                .filter(|(k, _)| k.starts_with("graph."))
                .count()
        );
    }
    #[test]
    fn escapes_all_invisible_classes() {
        for ch in [
            '\u{7f}',
            '\u{202e}',
            '\u{e000}',
            '\u{0378}',
            '\u{2028}',
            '\u{2029}',
            '\u{a0}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{2800}',
            '\u{fe0f}',
            '\u{e01ef}',
        ] {
            assert_eq!(
                crate::display_text(&format!("가 {ch}")),
                format!("가 \\u{{{:X}}}", ch as u32)
            );
        }
    }
}
