# O-8/O-10 source-backed settings inventory

Status: **proposed key names and classifications, not approved settings**, 2026-12-09. Companion to
the queue/O-8/O-10 proposal (`archive/pre-0003:docs/changes/0001-poc/queue-o8-o10-proposal.md`). Baseline is production source `fae3334`; the later
`740abf7` change affects only a test fixture. Allowed ranges and the exact approved-record revision were open then.
Settings are implemented since (#61; `docs/STATUS.md`, O-10): `crates/provemap-engine/src/settings.rs` and architecture
§8 hold what is in force.

Source paths below are relative to `crates/provemap-engine/src/`. Graph keys participate in proposed identity;
tuning and answer keys do not. A shared current constant is not silently treated as independent knobs: splitting
its behavior needs the reviewed contract and tests. Exact comparisons, sentinel entries and units are preserved.

| Proposed key | Current default | Class | Source / coupling |
|---|---|---|---|
| `graph.inputs.max_file_bytes` | 4,194,304 bytes | Graph | `confine.rs:10`, `discover.rs:337`, `index.rs:363`; shared confined admission/read cap, including rules and freshness |
| `graph.inputs.binary_probe_bytes` | 8,192 bytes | Graph | `index.rs:353`; NUL probe with existing UTF-16 BOM exception |
| `graph.inputs.exclude_text_bytes` | 65,536 original bytes | Graph | `discover.rs:69`; persisted exclude signature, not the admission rule reader's full cap |
| `graph.typescript.ignore_text_bytes` | 65,536 decoded UTF-8 bytes | Graph | `typescript/mod.rs:427`; retained ignore text for resolution; admission has its own read |
| `graph.typescript.extendable_json_bytes` | 65,536 decoded UTF-8 bytes | Graph | `typescript/mod.rs:337,447`; recognized package/tsconfig/jsconfig inputs bypass this retention threshold |
| `graph.parse_timeout_ms` | 10,000 ms | Graph | `index.rs:60`; cooperative deadline, persisted parse outcome |
| `graph.rust.extract_depth` | 128 levels | Graph | `rust/extract.rs:77,569`; retain conservative deeper-code markers |
| `graph.rust.extract_max_links` | 32 links/segments | Graph | `rust/extract.rs:85`; path-site emission including use/macro paths and receiver/type traversal; lexical scope search has no such cap |
| `graph.rust.resolve_max_work` | 4,096 work units | Graph | `rust/resolve.rs:316,413`; may withdraw proofs |
| `graph.rust.resolve_max_nesting` | 64 nested lookups | Graph | `rust/resolve.rs:319,903` |
| `graph.rust.max_candidates` | 10 targets | Graph | `rust/resolve.rs:544`; unique proof rule precedes the cap |
| `graph.rust.crate_context_steps` | 64 iterations | Graph | `rust/resolve.rs:642`; declaring-file walk |
| `graph.rust.module_visibility_steps` | 64 iterations | Graph | `rust/resolve.rs:724`; module ancestry |
| `graph.rust.macro_scope_steps` | 64 iterations | Graph | `rust/resolve.rs:1635`; macro textual scope |
| `graph.typescript.extract_depth` | 128 levels | Graph | `typescript/extract.rs:20`; preserve each traversal's boundary comparison |
| `graph.typescript.receiver_chain_segments` | 16 segments | Graph | `typescript/extract.rs:22,2123`; intermediate receiver properties |
| `graph.typescript.max_declarations` | 64 starts | Graph | `typescript/extract.rs:25,1753`; extraction retains a 65th start as overflow sentinel |
| `graph.typescript.resolve_max_work` | 4,096 work units | Graph | `typescript/resolve.rs:20`; includes cache-cost replay and supertype lookup |
| `graph.typescript.resolve_max_nesting` | 64 nested lookups | Graph | `typescript/resolve.rs:22`; includes cache-hit depth accounting |
| `graph.typescript.max_candidates` | 10 targets | Graph | `typescript/resolve.rs:24,1696` |
| `graph.typescript.receiver_unknown_max_candidates` | 6 targets | Graph | `typescript/resolve.rs:27,1693`; separate from normal candidates |
| `graph.typescript.extends_max_depth` | 64 active loads | Graph | `typescript/modules.rs:460,992`; loader overflow is `parse_error`, which project-reference handling can map to `cfg_unknown` |
| `graph.typescript.project_reference_max_configs` | 64 distinct configs, including origin | Graph | `typescript/modules.rs:898`; overflow is `cfg_unknown`, distinct from extends |
| `graph.typescript.ambient_max_entries` | 1,000,000 entries/scan | Graph | `typescript/packages.rs:13,186`; counts entries later skipped |
| `graph.typescript.ambient_max_files` | 200,000 eligible files/scan | Graph | `typescript/packages.rs:14,90`; includes any package-tree JSON and source reads |
| `graph.typescript.ambient_max_bytes` | 1,073,741,824 bytes/scan | Graph | `typescript/packages.rs:15,91`; metadata-sized aggregate before reads |
| `graph.typescript.ambient_max_file_bytes` | 33,554,432 bytes | Graph | `typescript/packages.rs:16`; independent confined scan cap |
| `graph.typescript.ambient_timeout_ms` | 30,000 ms/scan | Graph | `typescript/packages.rs:17,160,187`; cooperative checks; package JSON returns before the source post-read check |
| `watch.quick_ms` | 50 ms | Tuning | `watch.rs:38`; quick quiet interval |
| `watch.quick_path_count` | 8 paths | Tuning | `watch.rs:39`; no sweep/package/HEAD work on quick path |
| `watch.quiet_ms` | 300 ms | Tuning | `watch.rs:40` |
| `watch.max_delay_ms` | 1,000 ms | Tuning | `watch.rs:41`; from first pending event |
| `watch.sweep_interval_ms` | 10,000 ms | Tuning | `watch.rs:42`; periodic sweep and retry cadence |
| `watch.stop_poll_ms` | 100 ms | Tuning | `watch.rs:18`; while waiting |
| `workers.max_threads` | 8 | Tuning | `index.rs:479`; actual cores minus one, clamped 1..8; failed pool setup falls back to caller |
| `workers.stack_bytes` | 16,777,216 bytes/thread | Tuning | `index.rs:485`; review ranges with recursion/caller fallback |
| `workers.read_batch_bytes` | 67,108,864 bytes | Tuning | `index.rs:496,1157`; flush after adding a file, so at most one extra admitted file |
| `storage.writer_cache_kib` | 32,768 KiB | Tuning | `store.rs:402`; negative SQLite cache_size; readers keep SQLite default |
| `storage.writer_statement_cache_entries` | 32 | Tuning | `store.rs:404` |
| `storage.busy_timeout_ms` | 5,000 ms | Tuning | `store.rs:20`; writer, reader and recovery opens |
| `storage.wal_maintenance_bytes` | 67,108,864 bytes | Tuning | `store.rs:16,395,505`; checkpoint trigger and retained journal target, not a physical peak cap |
| `storage.reset_wait_ms` | 2,000 ms | Tuning | `store.rs:18,263`; currently shares MAX_WAIT with answer APIs |
| `storage.poll_interval_ms` | 10 ms | Tuning | `store.rs:19,268,1185`, `fresh.rs:141`; currently shared reset/min/fresh polling |
| `answers.max_wait_ms` | 2,000 ms | Answer | `store.rs:18,1176`, `fresh.rs:83`; nominal wait clamp, not end-to-end latency; FS, SQLite BUSY, an unclamped min-version poll and final query can add time |
| `answers.max_fresh_paths` | 16 paths | Answer | `fresh.rs:11,84`; per-file confined cap still applies |

No setting is proposed for schema/format versions, the 16-hex identity encoding, language facts, name spellings,
Win32 attribute bits, growing OS path buffers, or syntax lookahead mechanics. The fixed hard-link enumeration
capacity must be classified in the compatibility contract rather than silently becoming a path-length knob. The
toy extractor's 10-target cap is a development fixture contract, not a product-language setting.

The product entry point remains a stub. Architecture defaults for lease/answer rehash, tokens, pagination, graph
depth and hook output belong to future consumers; schema approval must explicitly decide their introduction.
Acceptance metrics (including hook p95 and A1/A3/A4 thresholds) are never settings. Queue capacities are new proposed
values in the companion document, not existing defaults.

## Remaining contract decisions and verification

- Freeze allowed ranges for every key, checked allocations/conversions and cross-field constraints. Do not infer
  from this inventory that values may exceed approved safety ceilings. Decide whether reserved CPU cores are a
  separate knob and whether reset/answer polling and wait limits can vary independently.
- Preserve units and exact boundaries: original versus decoded bytes, 64 declarations plus sentinel, 6 versus 10
  candidates, project references versus extends, and post-addition batch flushing. Reuse existing boundary tests
  and add exact/first-over checks for every configurable field without loosening acceptance gates.
- Finalize owner-file trust, canonical identity, A→B→A cached-store reconciliation, defaults/schema agreement,
  non-default incremental/full equality and the exact approved-record revision before implementation.
- This inventory follows runtime constants and their relevant inline guards/callers. It is not a proof that no
  operational literal remains; the implementation review must reconcile the completed schema against all callers.
