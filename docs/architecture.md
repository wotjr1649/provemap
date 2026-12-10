# Architecture

This document owns provemap's components and contracts. The approved proof-of-concept records in
[docs/changes/0001-poc](changes/0001-poc/) cite it; a behaviour change updates it in the same pull request.

## 1. Overview

```text
file save ─► watcher (hint) ─► stat sweep + BLAKE3 ─► parse (bounded) ─► extract facts ─► resolve ─► commit
                                                                                              │
                                     one SQLite write transaction: facts + edges + graph_version+1
                                                                                              │
MCP tool call ─► read transaction: read (db_epoch, graph_version) ─► query ─► answer {version, pending, ...}
```

## 2. Process model

- One executable, `provemap.exe`, with subcommands:
  - `serve [--root <dir>]`: MCP server on stdio.
  - `index [--root <dir>] [--full]`: build or update the graph and exit.
  - `status [--root <dir>]`: print the status object as JSON.
  - `hook <event> [--root <dir>]`: host hook entry points (§9).
  - `host-config codex`: print the Codex configuration snippet (never writes host files).
- A development-only binary, `provemap-eval`, runs oracle comparisons, the differential test and latency
  measurements. It is not shipped and is not a product crate.
- **Root resolution:** `--root` if given (it need not contain `.git`); otherwise the nearest ancestor of the working
  directory that contains `.git` (a directory, or a file for worktrees), and without one provemap refuses to start.
  Hooks without `--root` use the `cwd` field of their stdin JSON the same way. Claude Code passes
  `--root ${CLAUDE_PROJECT_DIR}` to both `serve` and `hook`. A root that is a drive root or the user's profile
  directory is always refused.
- **Data directory:** `%LOCALAPPDATA%\provemap\repos\<repo-id>\<engine-id>\` holds `graph.db` (with its WAL files)
  and `writer.lock`. `<repo-id>` is the first 16 hex digits of BLAKE3 over the canonical root path (case-folded on
  Windows); `<engine-id>` is the first 16 hex digits of BLAKE3 over the schema version and every extractor and resolver
  version. Processes of the same build share one graph per root; different builds never rebuild each other's graph.
  Separate worktrees are separate roots.
- **db_epoch:** a random 64-bit identifier created with each database. Versions, cursors and `min_version` are
  meaningful only within one `db_epoch`.
- **Writer lease:** the first `serve` or `index` process that takes an exclusive lock (fs4) on `writer.lock` becomes
  the writer and runs the watcher and indexer. Other processes open the database read-only and retry the lease every
  2 s. The OS releases the lock when the writer exits; there are no stale lock files and no named pipes.
- **Watcher threads:** on Windows with the native producer (§4), the writer's watcher owns one completion-port worker
  thread; it is joined before the watcher's teardown returns, also when the watch loop unwinds.
- **`index` with a live writer:** `index` waits up to 10 s for the lease, then exits with code 3 and prints the
  writer's status.
- **First run:** with no graph yet, the writer starts a full build; until the first commit, tools answer with
  `graph_version: 0` and `index_state: "building"`.

## 3. Pipeline

1. **Discover:** walk the root honouring the root's `.gitignore` files and `.git/info/exclude` (crate `ignore` with
   parent-directory and global ignore files off) and the built-in ignore list (`.git`, `target`, `node_modules`,
   `bin`, `obj`, `dist`, `build`). Skip nested git repositories and worktrees inside the root, files above the size
   cap, binary files (a NUL byte in the first 8 KiB), and cloud placeholders (decided from the enumeration attributes
   `RECALL_ON_OPEN`, `RECALL_ON_DATA_ACCESS` and `OFFLINE` before any open, so nothing is downloaded). An edit to a
   `.gitignore` triggers a full sweep.
   - Languages by extension: `.rs` Rust; `.ts`, `.mts`, `.cts` TypeScript; `.tsx` TSX; `.sql` T-SQL; `.md`,
     `.markdown` Markdown. Resolution inputs: `Cargo.toml`, `tsconfig*.json`, `jsconfig*.json` and the files their
     `extends` reach inside the root (any `.json` that is a JSON object of at most 64 KiB; a config that extends a file not
     held so makes its files' specifiers `parse_error`), `package.json`, and `.gitignore` (its text when at most
     64 KiB), which tells whether a config or module the index lacks may exist; for the same purpose each version
     records in `meta` the paths the walk skipped that resolution may probe (resolution inputs, TypeScript/JavaScript
     sources, and the linked, placeholder and nested-repository directories it did not enter), the ambient module names
     declared in what the walk did not read (each `node_modules` directory in the root or above it, other ignored
     TypeScript files and directories, nested repositories, links; §7), and the text of `.git/info/exclude` (when at most 64 KiB; a sweep re-reads it). Other files are indexed as paths only (targets for links and imports, no symbols).
   - Encoding: UTF-8 (a BOM is removed and recorded); UTF-16 with BOM is transcoded to UTF-8 first; anything else is
     skipped as `unsupported_encoding`. Spans are byte offsets in the BOM-less UTF-8 text; `files` records the source encoding.
2. **Read once:** each file is read once into a buffer; its BLAKE3, parse and stored facts all come from that buffer.
   Files named by watcher events are always hashed; periodic sweeps use a `(size, mtime)` prefilter (against the file's `files` row or, for a file the writer last read as binary or found unchanged under another size or mtime, against that read, which the writer keeps in memory only, so a new writer reads such files once), then BLAKE3; the sweep after a `HEAD` change hashes every file. The
   content hash is the truth. When a file with several hard links is read under one name, its other names inside the
   root are read too; a change made only through a name that no event or walk reaches (outside the root, or ignored:
   §4 drops events for ignored paths) is found when an admitted name's size or mtime changes, or by a sweep that hashes every file.
3. **Parse** with the limits in §10: tree-sitter for Rust, TypeScript/TSX and T-SQL; comrak for Markdown.
4. **Extract facts per file:** definitions, reference sites, imports, document links and heading anchors. Extraction is
   a pure function of the file bytes, the file path and the extractor version. Files that fail to parse keep the facts
   found outside error ranges, identically in full and incremental builds.
5. **Resolve** with the rules in §7, deterministically: candidates are ordered by `(path, start byte)` and nothing
   depends on insertion order or timing.
6. **Commit** in one write transaction (§5).

### Confined filesystem access

Every filesystem access — discovery, reads, hashing, `.git/HEAD` and `gitdir:`, ignore files, answer-time re-hashing —
goes through one confined module that applies §10. Resolution never touches the disk: TypeScript module resolution
runs `oxc_resolver` over a custom `FileSystem` backed by the `files` table (paths inside the root only; packages under
`node_modules` resolve to `external`; the resolver sees the indexed paths under a virtual root and the stored text of
`package.json`, `tsconfig*.json` and `jsconfig*.json`, and every other path form, `.` and `..` components and links
included, is not found; on Windows a path that differs only in the case of ASCII letters from one indexed path
names it, and from several names none), and Markdown path rules are lookups in `files`. Absolute, UNC and device
specifiers in imports and `tsconfig` `paths`/`extends`/`baseUrl` are rejected as `outside_root`. The one exception
is git metadata: a worktree's `gitdir:` target and its `commondir` may lie outside the root, so after resolving a relative
value against the directory of the `.git` file and checking that they are local absolute paths (not UNC or device paths, not reparse points) provemap reads only their `HEAD` and
`commondir` files. The other exception is read-only and serves §7's ambient modules (owner's decision, 2026-12-06):
for each ancestor directory of the root, provemap looks at the directory entry of `<ancestor>/node_modules`; when it
is a directory and not a reparse point or placeholder, that directory is opened as a confined root of its own (local
absolute paths only, the §10 checks applied inside it) and scanned exactly like a `node_modules` inside the root
(same lexer, same bounds; a link inside it is read where it points only when that lies inside the same
`node_modules`); a link or placeholder, or one that cannot be read, makes its names unknown. The ancestor directories
and their `node_modules` are also watched (§4). Nothing is written, and nothing else outside the root is read. A link
inside the root is read where it points, from its own reparse data and without following it, only to decide whether
that target lies inside the root.

Control reads and verified reads (revision 15). A control read (`.git/HEAD`, `.git/info/exclude`, a `.gitignore`, a
nested `.git` file or marker directory) is never subject to ignore admission and is bound to its logical path: after
the syntax checks the leaf is opened as a metadata handle whose final path must equal that path component for
component (case-only spellings equal); a component reached through an 8.3 alias of a differently named entry is the
confined refusal `short_name`. The bytes are read through `ReOpenFile` on that handle, never by a new name lookup,
and the same object's final path and attributes are checked again after the read. The verified read has two forms:
Control, which is the control read above, with no admission and no witness; and Native, which proves on the metadata
handle that the object is the one a native record reported (final path in the root, attributes, type, volume, file
ID, one live link, the parent when given) and that its actual path is admitted by the current rules, reads through
`ReOpenFile`, checks the same object again, and returns the file ID it read as the witness. Any mismatch is the
refusal `unverified` (or the attribute refusal) with no bytes.

### Identity

- A **symbol key** is `(path, kind, qualified name, ordinal)`, where ordinal numbers definitions that share path, kind
  and qualified name in source order. Spans, signatures, visibility and attributes are not identity. A key is valid
  for the `(db_epoch, graph_version)` that returned it; reordering same-named definitions changes ordinals.
- Each symbol stores its **name span** (the identifier token) and its **item span**. Oracle comparisons use name spans.
  A Rust file module's name span is the name in its `mod x;` declaration; a crate root has no name token, so its name
  span is the empty span at the start of its root file (owner decision 2026-12-04). Likewise a TypeScript module target (of a namespace
  import, `import x = require(…)`, `export * as ns` or a JSON module) is the empty span at the start of its file.
- A **reference site** is `(path, start byte, end byte, site kind)`. Edges join a site to symbol keys, so replacing one
  file's facts never orphans edges from other files.

### Invalidation

On a commit the set of reference sites to re-resolve is the union of:

1. all sites in changed, added or deleted files;
2. sites anywhere whose looked-up name, or any segment of its qualified form, equals the last name segment of a symbol
   key that was added or removed, or whose visibility, kind, attributes, signature, `cfg` conditions or parent changed
   (the kind, qualified name and ordinal of its containing item: an impl item's key is named by its self type, so moving
   it to another impl block of that type, inherent or of another trait, changes only its parent; a Rust use binding's
   signature is its target path, so a re-pointed `use` or re-export counts; a Rust `macro_rules!` definition's signature
   lists the `mod x;` declarations before it in its file, by qualified name, so moving it past one, or reordering them
   around it, changes it);
3. sites in modules that import a module whose **export bindings** (exported name → target key) changed, followed
   transitively through re-exports (TypeScript `export *` and `export { … } from`, Rust `pub use`). For Rust, a changed glob import,
   item-level macro marker (except the per-name markers of code past the depth bound, which rule 2 reaches by name; one
   with a glob reaches every site), or `use` whose target is or may be a module, crate, package or enum (its last segment is
   `self`, `super` or `crate`, names nothing in the graph, or names such a symbol or another binding) reaches every
   site (shortcut: a precise spread missed module aliases, package-name roots and `super::super` globs); any other
   change reaches sites by the names that renaming imports, type aliases, generic bounds, impls and field types give
   the changed names;
4. every site of a language when one of its resolution inputs changes (`Cargo.toml`; `tsconfig*.json` and the files
   their `extends` reach; `package.json`);
5. sites whose looked-up path refers to a file that was added, removed or renamed (TypeScript relative imports, Rust
   `mod x;`, Markdown links and paths; compared case-insensitively), sites whose `#anchor` points into a document whose
   anchor set changed, and `path:line` sites into a file whose line count changed. For Rust, any `.rs` file added or
   removed (renames included) or any changed `mod` declaration reaches every site (shortcut). For TypeScript, any
   added, removed or changed TypeScript or JSON symbol, and any file added or removed, reaches every site (shortcut:
   rules 3 and 5 at their widest);
6. sites whose edge or candidate set targets a symbol key defined in a changed file (for Rust also a `macro_rules!`
   definition's order among same-name definitions between two `mod x;` declarations, which no row holds: it decides
   only which definition is picked and whether others are shadowed, never whether one is picked, so the edge always
   stores the pick, in the changed file; an edge stored with a count and no targets never depends on this rule).

The differential test (§11) is the proof that this set is sufficient; a mutation test shows each rule is needed. If the
test fails, the rule is widened, never the test.

## 4. Change detection

- `notify` (ReadDirectoryChangesW on Windows) with provemap's own debounce. Events are hints only, and events for
  ignored paths are dropped before they arm the timer, except under `node_modules` (outside its dot-entries such as
  `.cache`; `.pnpm` counts) and for an ignored TypeScript file or an ignored directory created, deleted or renamed:
  such an event, an overflow, or an update that names a link that matters, an entry the last sweep recorded or a
  TypeScript or JavaScript file it skips (too large, say), makes the next commit a sweep that reads the packages and other unread entries again (§7).
- Ancestors (§3): each ancestor directory of the root is watched non-recursively, so a `node_modules` appearing or
  going there sweeps, and each existing ancestor `node_modules` is watched recursively; the set is re-synced before
  every sweep. Every sweep also looks for ancestor `node_modules`, so one whose appearance was missed is read within
  the 10 s sweep period; while a recursive watch on one cannot be set, every sweep reads them again, so a change inside
  one is stale for at most 10 s.
- Watch reconciliation checks the backend's live registration and the underlying directory identity, so a
  terminated watch or a same-path directory replacement is registered again. Checked directory components are
  pinned while configuring watches; an unpinnable or refused component stops descendant registration and defers
  discovery until a later safe attempt. Lost root coverage retains a full-hash obligation through BUSY; missing
  ancestor notification coverage retains the package-rescan fallback above.
- **Windows producer (revision 15).** At start, the root's own handle is probed: `ReadDirectoryChangesExW` present,
  file system exactly `NTFS`, a `\\?\Volume{GUID}\` volume path, drive type fixed or removable, and `FILE_ID_INFO`
  readable. Only that positive answer, with native admission not poisoned (§14), starts the native adapter; any other
  answer (missing API, another file system, network or unknown drive type, a failed probe) starts the name-only
  `notify` producer as before, and the root stays name-only for the session. Every registration probes its own
  handle again. Each of these raises the ingress loss, then a fatal status: a registration's probe or read reporting an
  unsupported answer, a read failure, a failed re-arm, a generation overflow, a completion-port failure, a retirement
  whose read is not proven drained by its 2 s deadline, and a worker panic. (An `ERROR_ACCESS_DENIED` read whose
  directory still exists re-arms without a loss, as notify does, so changes in that gap wait for the periodic sweep;
  only a failed re-arm there is fatal.) The loop marks the loss (attempted at once,
  also during a BUSY back-off), then shuts the adapter down and starts the name-only producer on the same ingress with
  no registrations, which the next reconciliation installs. A successful handoff then clears the ingress loss latch,
  which can hold only the joined adapter's own earlier losses, already covered by the marker and the immediate
  covering recovery. If the adapter cannot prove its reads drained, or the replacement cannot be built, no
  producer runs and `watch` returns `WatchBackend` with the cause, the loop error and the marker error kept apart.
  One producer runs at a time.
- **Endpoint classification (revision 15).** Every path of a batch has an endpoint role: content (the bytes now at the
  name), file target or directory target (the new name of a rename), old (a name that may no longer exist) or unknown.
  Lexical drops come first, then control priority: a literal `.git` first component keeps its signals (an old
  `.git/HEAD` takes the HEAD branch only when its reported parent is the checked `.git` directory, otherwise it is stat
  work). For a name-only producer, a spelling with any 8.3-shaped component may name another entry, so its content or
  target duty is full recovery, an old path under it is stat work, and an old control path behind an ambiguous `.git`
  spelling is full recovery whose HEAD check waits for the failed-HEAD (periodic) deadline; a verified modification of
  an existing directory reads no children. For a native producer whose batch carries the registration of this session,
  and only after the startup loss mark has committed: a content record first looks up the reported file ID in the
  committed `native_ids` map (the reserving lookup of §10); a sole mapped path is the duty, read through the verified
  handle, and the raw name's own package or ambient signal stays separate; an object the map does not know is admitted
  only while `native_map_valid` holds and only after its reported name, opened without following reparse points, proves
  to be the reported object (file ID, parent, volume, a file with one link); the spelling found on disk is then
  classified and also owes stat work, otherwise full recovery; a content record for an unknown object, or a file-target
  record, whose reported name is already gone registers a duty at that name only when amendment A1's routing rule admits
  it, otherwise full recovery. A file target is the separate target branch: its name must first prove to be the reported
  object in the same way, the verified spelling is the duty and the old name's membership stat work. Directory targets,
  unknown kinds and records whose guard fails are full recovery; a content or file-target duty that A1 makes eligible
  (complete map, no committed row for its object, live registration, no 8.3 component) and whose name is gone is covered
  by A1's typed absence observation, or else is full recovery; a directory modification whose identity (directory, file
  ID, parent, volume) verifies reads no children. An old record is stat work and registers no native tuple; the current
  occupant of the resolved name is an ordinary read, never under the old identity. An old `HEAD` record under an
  8.3-shaped first component takes the HEAD branch when that alias resolves to the checked `.git` on the reported volume
  and the reported parent is that `.git`; an alias proved to name a different directory is ordinary old work, and an
  unresolvable alias, another volume or an unproved identity is full recovery. Each duty is registered as native debt
  (§5) with its WATCH path in one metadata-only commit; a contradiction with a persisted tuple collapses to full
  recovery. Gap G-1 (a content record whose object is already absent at routing, or vanishes after its registration,
  such as the temporary file of an atomic save) is closed by amendment A1 only for A1-eligible duties; every other such
  record stays full recovery.
- **Stat health.** Old paths whose membership only a stat reconciliation proves set `watch_stat_pending` in the
  metadata commit that registers the batch, before anything is published; the stat reconciliation that proves them
  clears it in its own COMMIT. Startup and every recovery reconcile stat health too, and the startup forced full hash
  also clears it. Owed stat work is retried on the periodic deadline, never by a forced hash.
- Debounce (D-031): commit 50 ms after the last event while at most 8 paths are pending and no sweep or `HEAD` change
  is; otherwise 300 ms after it; and at most 1,000 ms after the first pending event.
- A full stat sweep runs at startup, every 10 s, on watcher overflow (`ERROR_NOTIFY_ENUM_DIR`) and when git `HEAD`
  changes. The periodic sweep bounds staleness when the watcher misses an event.
- `HEAD` is read from `.git/HEAD` (following a `gitdir:` file for worktrees under the git-metadata exception of §3)
  and stored with each version.

## 5. Storage and versions

SQLite (rusqlite, bundled) in WAL mode. Logical tables:

| Table | Holds |
|---|---|
| `meta` | `db_epoch`, `graph_version`, commit time, schema, extractor and resolver versions, git `HEAD`, the walk's own resolution inputs (`walk_inputs`: skipped paths and directories resolution may probe, nested repositories, the ambient module names of each unread entry, by root-relative path, an ancestor's `node_modules` as `../node_modules`, `../../node_modules` and so on, `.git/info/exclude` text); the unversioned watch markers `watch_recovery_pending` and `watch_stat_pending` (pending health) and `native_map_valid` (native map validity), each counting only when its value is exactly `"true"`: writers write `"true"` or delete the row, an absent row or any other text means not pending / not valid, and a NULL or non-text value is a read error |
| `queue` | the writer's pending paths (unversioned; updated without bumping the version) |
| `files` | path, language, encoding, size, mtime, BLAKE3, parse status, error ranges |
| `symbols` | symbol key, name span, item span, signature, visibility, attributes |
| `sites` | reference sites with looked-up name, qualifier and site kind |
| `edges` | site → symbol key(s) with kind, status, reason, decider |
| `anchors` | Markdown heading anchors and explicit ids |
| `names_fts` | FTS5 trigram index over symbol names, qualified names, heading text and file paths |
| `native_ids` | private provenance (§14, revision 15): one row per `files.path` with the volume serial and file ID of the bytes behind its committed facts, indexed on (volume, file ID); `path` references `files(path)` with `ON DELETE CASCADE`, enforced on the writer connection; excluded from the canonical dump |
| `native_debt` | private and unversioned (§14, revision 15): at most one expected native tuple and its uncovered-role bits per watch-tagged `queue` row (a path-only watch row has none), removed with that row or its watch origin; excluded from the canonical dump |

- **Write protocol:** `BEGIN IMMEDIATE` → replace facts of changed files → re-resolve the invalidated sites →
  `graph_version = graph_version + 1` → `COMMIT`. A failed transaction leaves the previous version intact.
- **Metadata-only commits:** a write that changes only native identity, native debt or the stat-health marker
  commits without bumping `graph_version`, and a transaction that also replaced or removed a file or set an edge is
  refused and rolled back (`HEAD` and other `meta` keys are not checked); it reports the current version for the
  same 64 MiB checkpoint and reader-deferral protocol as a versioned commit. Such a commit also refuses, and rolls
  back, a write of a key versioned with the graph (`HEAD`, `walk_inputs`, `failed_inputs`, `full_sweep_seen`,
  `rehash_owed`). An attempt that publishes no new version commits through this path, and the watch loop's own
  metadata commits (registration, stat transfer) use one indexer helper; each hands `Report.version`, else
  `Report.committed` (the current version after a successful commit that published none), else an owed checkpoint
  to the writer's checkpoint. `Report.stat_pending` is `watch_stat_pending` as the attempt committed it (or, with
  nothing committed, as read).
- **Native provenance (revision 15).** On Windows every content read records the file ID it read (its witness), and a
  commit stores the witness of each file it replaced in `native_ids`; equal bytes under a new identity commit only the
  identity, in a metadata-only commit. `native_map_valid` is set only by an attested native full read (a native
  session's full, hash-every attempt with no failed input that witnessed every `files` row in the same COMMIT) and is
  deleted by any unwitnessed replacement and with any forgotten identity. Each attempt loads the `native_debt` of its
  WATCH rows; a content or target duty is read through the verified handle under the recorded tuple, except that an
  A1-eligible duty whose name is gone takes A1's typed absence observation instead (no bytes, no open by ID; a
  handle-bound descent to an identity-checked parent, handle-relative leaf lookups without reparse following, a complete
  fold scan and a re-check, within the B_scan bound). A debt binds the path identity of its obligation: a name whose
  spelling on disk now has another path identity (a redirected 8.3 or case spelling) is refused, and the read admits
  only a file whose path has the obligation's identity. A verified read covers the content and target roles of its
  tuple; a committed A1 absence covers the content and target roles of that duty only and retires its name; an old role
  is covered by the row's completion (no current code registers one; an old record's stat obligation is carried by
  `watch_stat_pending`); and a full recovery covers all. Coverage clears in the same COMMIT. Any other refused verified
  read, a sweep that no longer finds an ineligible duty, and an absence observation that proves no absence are full
  recovery; an I/O failure is the ordinary failed input, and the identity rows of the path and of every committed
  spelling of the same path identity (case-only variants) are deleted with its failed read, so a later read must witness
  it again (an interpretation disclosed for review). Persisted native tuples are invalidated by the startup loss
  collapse (deleted in the transaction that persists full-recovery health, before any registration; BUSY holds
  registration), and subsumed by the startup forced full hash.
- **Read protocol:** readers open the database read-only (`mode=ro`, `query_only`). Every MCP call runs `BEGIN` →
  read `db_epoch` and `graph_version` → queries → `COMMIT`, so one answer never mixes versions. Read transactions stay
  short; the writer checkpoints (`wal_checkpoint(RESTART)`) when the WAL exceeds 64 MiB. A RESTART waits for readers
  through the writer's 5 s busy timeout and is deferred while one still holds an older snapshot. While a reader holds
  one, every commit above 64 MiB pays that wait (about 5.5 s per checkpoint in stage 4's W1 run), so commit throughput
  falls until the reader ends. After a reset the WAL file is truncated to 64 MiB (`journal_size_limit`).
  A query error or ordinary unwind ends the read transaction. If rollback cannot be confirmed, the reader drops
  the connection before it can be reused; an unwind still propagates to the caller. A later read reconnects.
- **Read your writes:** a call may pass `fresh_paths` (paths the caller just changed) and/or `min_version`, with
  `wait_ms`. The reader hashes the `fresh_paths` (ignored or skipped files are reported in `skipped` and never waited
  for) and, while any differs from the index or the version is below
  `min_version`, polls with new read transactions until `wait_ms` runs out; it then answers with `reached:
  true|false`.
- **Freshness:** the reader also re-hashes the files that contribute to the answer (limits in §10). `pending` lists
  those whose content differs from the index plus the writer's `queue`; `unchecked` lists contributing files skipped
  by the limits. A file the watcher has not reported is caught by the next periodic sweep.
- **Derived cache:** the database is rebuildable from the files. A different engine id uses a different directory
  (§2), so no migration exists; a corrupt database is deleted and rebuilt with a new `db_epoch`.

## 6. Edge model

- **Status:** `resolved` (the decider's rule chain proves a unique target), `candidate` (a target set of 1–10 that is
  not proven), `unresolved` (no target, with a reason). More than 10 possible targets is `unresolved` with
  `ambiguous_name` and the count; for TypeScript members matched by name only (`receiver_unknown`) the bound is 6.
- **Decider:** the rule set that decided, for example `rust.path`, `ts.import`, `tsql.name`, `md.link`. Precision is
  reported per decider.
- **Reason codes** (fixed list, extended only with an architecture change): `parse_error`, `receiver_unknown`,
  `ambiguous_name`, `ambiguous_schema`, `no_such_target`, `external`, `dynamic_arg`, `dynamic_sql_literal`,
  `dynamic_sql_variable`, `macro_unexpanded`, `cfg_unknown`, `short_name`, `missing_file`, `missing_anchor`,
  `case_mismatch`, `outside_root`, `line_out_of_range`, `unsupported_encoding`.
- **Kinds:** `imports`, `calls`, `references`, `type_ref`, `implements`, `extends`; T-SQL `proc_call`, `table_read`,
  `table_write` (compared with the catalog together as `table_use`), `view_use`, `function_call`; documents
  `doc_link`, `doc_file`, `doc_symbol`. Containment is a symbol attribute (parent key), not an edge.

## 7. Language rules

- **Rust** (tree-sitter-rust): modules, `use` trees including `as` aliases, `pub use` re-exports, path-qualified calls
  and type paths resolve. Method calls are never `resolved` (owner decision 2026-12-04): their candidates are the
  methods of that name (impl or trait items taking `self`), `candidate` with `receiver_unknown`, or `unresolved` with
  `ambiguous_name` and the count above 10. A field access resolves only when the receiver's type is written in the
  source (an annotated binding or parameter, a struct literal, `self` in an impl) and the field is visible from the
  site; otherwise it is `candidate` (`receiver_unknown`). `T::f` resolves to a visible inherent item of an impl whose
  self-type arguments are its own distinct parameters covering all of the type's parameters; an item of an inherent
  impl for some instantiations (`impl Foo<i32>`, or `impl Foo` when `Foo` has a defaulted parameter) is `candidate`
  with the trait items, a trait's value item reached through a type path is `candidate` (`ambiguous_name`), and an
  associated type is the trait's declaration. An inherent impl covers every instantiation only when its self type's
  arguments are distinct own parameters matching the type's parameter count, its own type parameters have no bounds
  other than `?Sized` and lifetimes, and it has no `where` clause; when the type relaxes a parameter with `?Sized`
  (`<n?>`), the impl must relax all of its own (`<k?>`). Struct, union and enum signatures end with `<n>`, the number
  of type and const parameters (omitted for none), and with `?` when one may be unsized. `pub(in path)` is visible inside that path only; a visibility path that
  does not resolve to an ancestor module leaves the site unproven.
  - Sites inside macro invocations or under proc-macro attributes get `macro_unexpanded`. A bare `m!` resolves to the
    `macro_rules` textually in scope, only when no other definition or `use` of the name may apply; a lookup that
    passes a block with a statement macro (other than a standard expression macro) or a module with an item-level macro
    or proc-macro attribute is not `resolved`. A `macro_rules!` symbol's signature is the number of `mod x;`
    declarations before it in its file, so moving it across one (or one across it) re-resolves the sites of that name.
  - `cfg` is evaluated only for `test` and `debug_assertions` (true) with `not`, `all` and `any`. Items, statements,
    match arms, enum variants and fields under other conditions get `cfg_unknown`, and a `use` or glob import under one
    is followed but proves nothing. `std`, `core`, `alloc`, the prelude and dependencies are `unresolved` with
    `external`.
  - `Cargo.toml` is indexed as language `cargo` and yields `package` (crate name with `-` as `_`, edition),
    `dependency` and `workspace` (`[workspace.package]` edition) symbols; a file's crate name and edition come from the
    nearest one, an inherited edition from the nearest workspace. Without a readable edition, use paths and
    leading-`::` paths are resolved under both the 2015 and 2018 rules and are `resolved` only when the two agree. Crate
    roots are `src/lib.rs`, `src/main.rs`, `src/bin/*` and the files of `tests`, `examples` and `benches`; module
    paths follow the file layout and `mod` declarations, and a file module's `mod` symbol records the files it may
    load. A file that no crate root reaches yields no `resolved` edge.
  - Use declarations are `use` symbols (name: the bound name; signature: the target path as written) and `use_glob`
    symbols (`*`; signature: the module path); resolution follows them inside the transaction, with cycle and work
    bounds. `use a::b::{self}` and `extern crate x` bind the type namespace only, and so does `use ::x` from edition
    2018 (in 2015 it is `crate::x` in every namespace). A path written in a block (a use path or a generic bound) whose
    first segment the block binds, or may get from a block glob, records that binding as a first signature segment
    (`@<name start>`, then `+<glob>` per block glob); a block's items, imports and globs are in view of all its use
    paths.
  - Function-local bindings are `local` symbols and generic parameters `generic` symbols (signature: the bounds); a
    site bound lexically records its binding's name start, so resolution needs no scope tree. The signature of a struct
    or variant is its form (`named`, `tuple`, `unit`); only tuple and unit forms are values. A single-identifier
    pattern is a path when a constant, static, unit struct or unit variant of that name is in scope there, as rustc
    decides by name: a local or function found first in the enclosing blocks makes it a binding, a block constant or
    struct makes it a path, and otherwise the name is looked up in the module, and a use of the binding is `resolved`
    only when that lookup finds no such item and has no doubt. `mut`, `ref` and `x @` patterns are always bindings. An item, import or binding under an unknown `cfg` (or in a
    `cfg`'d module file) does not decide the reading; the pattern stays undecided.
  - A site's `name` is the looked-up last segment and its `qualifier` the preceding segments joined by `::` (a leading
    `::` is written as `::`), followed by `.tag:value` context: inline-module scope, receiver type, field chain, impl
    self type and trait, macro and `cfg` flags, the statement macros of the blocks the first segment's lookup passes
    and those between a local binding and the site whose tokens name it, and the pattern reading.
  - Extraction walks at most 128 nested levels (deeper code yields no sites and no symbols, but the identifiers of every
    kind written there, shorthand field patterns and metavariables included, mark the enclosing scope with a pseudo statement macro and the module with one `macro_items` symbol per name,
    signature `deep`, so lookups of those names through them are not `resolved`; a glob import there may bind any name,
    so it marks the scope and the module for every name), paths longer than 32
    segments get no sites, and resolution nests at most 64 lookups (beyond that a site is not proven).
- **TypeScript/TSX** (tree-sitter-typescript: its TypeScript grammar for `.ts`, `.mts`, `.cts` and `.d.ts`, its TSX
  grammar for `.tsx`; `oxc_resolver` over the index). `package.json`, `tsconfig*.json` and `jsconfig*.json` are
  stored as resolution inputs. A file with a top-level `import` or `export` is a module; otherwise its top level, like
  `declare global`, is the global scope. Module resolution follows TypeScript 7, the oracle's version, under the
  governing config's options (read through its `extends` chain; option names match exactly, as tsc ignores
  `Module`; a chain of more than 64 configs is `parse_error`): `paths` relative to their config (of the patterns
  with the longest prefix, the first; a substitution with an extension is tried as written before tsc's extension
  rules, in every mode), `baseUrl` not read; a specifier is relative only when it is `.` or `..`, alone or before
  a slash (tsc's `PathIsRelative`), so `.lib/a` is a package name or a `paths` key; `module` (unset: ESM, except beside a `target` of ES3/ES5) and `moduleResolution` (`node`, `node10`,
  `classic` and `bundler` resolve alike in tsc 7.0.2) choose the conditions: `types`, then `require` for
  `import x = require(…)`, a `.cts` file, or another non-`.mts` file under `module: commonjs` or, under
  `node16`/`node18`/`node20`/`nodenext`, without `"type": "module"` in its nearest `package.json`, else `import`,
  then `node` under those node modes, `default` and `customConditions`. An ESM file under the node modes needs the
  extension a relative specifier or a `paths` substitution names (tsc maps `.js` to `.ts` and so on, and tries
  `.ts` as written; no index file is added), which provemap decides itself; a `paths` key that maps a specifier to no
  file there is `cfg_unknown` (tsc goes on to packages). The options are an allowlist of those tsc 7.0.2 reads to
  resolve a module (marked `AffectsModuleResolution` or read by its resolver): modelled are `module`,
  `moduleResolution`, `target` (as `module`'s default), `paths`, `baseUrl`, `customConditions` (strings),
  `resolveJsonModule` (default true under `bundler`, `node20` and `nodenext`; a `.json` answer where it is false
  is `cfg_unknown`), `moduleSuffixes` `[""]`, `rootDirs` `[]`, `resolvePackageJsonExports`,
  `resolvePackageJsonImports` true and `noResolve` false; every other value of these, a pair tsc rejects, or a
  `target` below ES2015 without `module` makes every specifier of the file `cfg_unknown`, as does a `#/` specifier
  under `node16`/`node18`/`node20` resolution, which lacks those imports. `allowJs`, `checkJs`, `outDir`,
  `declarationDir`, `rootDir` and `jsx` change only answers through a package's `exports` or `imports`: such an
  answer (a bare specifier no `paths` substitution gives) is `cfg_unknown` when it is a JavaScript file, lies under
  the governing config's `outDir` or `declarationDir` (tsc maps it back to its source), or the package's
  `exports`/`imports` holds a `types@<range>` condition. `typeRoots`, `types`, `jsxImportSource`,
  `preserveSymlinks` (links are not indexed), `maxNodeModuleJsDepth`, `moduleDetection`,
  `forceConsistentCasingInFileNames`, `traceResolution` and every option tsc does not read for resolution are
  ignored. `allowArbitraryExtensions` is modelled: an answer that is a declaration file with an arbitrary extension
  (`styles.d.css.ts`, `data.d.json.ts`), imported from a file that is not a declaration file, is `cfg_unknown` unless
  the governing config sets it to `true` (tsc binds nothing otherwise). A bare specifier that an indexed script file
  declares as an ambient module (`declare module 'x'`, or `module 'x'` without `declare`, exactly that name) is `cfg_unknown` when it resolves inside
  the root: tsc binds the ambient module first (a `declare module` in a module file augments instead; a pattern name
  with `*` never wins over a resolved file). Files the walk does not read may declare one too, and each sweep scans
  them for the exact names their files declare at top level, with a lexer that skips comments, strings and templates,
  recording them in `meta` `walk_inputs`: every `node_modules` directory inside the root, and in each ancestor of the
  root (§3's read-only exception), where every script TypeScript file counts (declaration files and `.ts`, `.tsx`,
  `.mts`, `.cts`, which module resolution or a reference may load, that are no module by tsc's
  `isAnExternalModuleIndicatorNode`: a top-level `export` other than
  `export as namespace`, or an import other than `import(…)`, `import.meta` and an alias `import a = N.b`, makes
  one, in the extractor too); and every other entry the walk ignores (a gitignored or
  built-in ignored directory or TypeScript file, a nested repository), where tsc's default `include` (`**/*`) takes
  every TypeScript file (`.ts`, `.tsx`, `.mts`, `.cts`; tsc 7.0.2 binds `x` to a `declare module 'x'` in a
  gitignored `gen/types.d.ts` or `types.ts`, and in a package that a file of a gitignored directory imports from that
  directory's own `node_modules`), a `node_modules` inside it counting as above. Outside a declaration file a `/`
  that starts no comment, or a `<` in a `.tsx` file, leaves the file unknown (a regular expression or JSX text may
  hold a quote); so does, in any file, a `\` outside a string, template or comment (an escaped keyword) or a byte
  there that is neither printable ASCII nor a space, tab, CR or LF (tsc also reads NBSP, a form feed and other
  whitespace, which the lexer does not model), a comment between `export` or `import` and the tokens that tell
  whether it makes a module, and such a word that would make one anywhere but a clear statement start (the file's
  start, after `;` or `}`, or on a new line after a name, literal, `)`, `]`, `>` or `!`; after `.` or `?.` it is
  a property name). An indexed TypeScript file whose text may declare an ambient module (a `\u`, or a `module` that
  comes, past what tsc skips between tokens, before a quote or a backslash) is run through
  the same lexer too, since tree-sitter misses an escaped keyword (`declare mod\u0075le 'x'`, which tsc 7.0.2 binds
  while reporting TS1260), drops a declaration in error recovery, or reads a comment as a token: when both read a
  script, the names either finds count; when they disagree on script against module, or the lexer cannot tell, the
  file declares an ambient module of any name. Entries whose name starts with `.` directly inside a `node_modules` (`.bin`, `.cache`) are skipped,
  since no specifier reaches them, except `.pnpm`, where pnpm's links point. A link or placeholder (tsc 7.0.2 follows
  a junction in its `include`) is read where it points when it names no TypeScript file and is not a directory, or
  when its target, read from its own reparse data, lies inside the same root and is read there by rules that read at
  least as much (outside a `node_modules` unless the link is inside one, the same kind of file name, not under
  `.git` or a skipped dot-entry): pnpm's links into `.pnpm` and workspace links. Such a name, in any of these
  places (ambient modules are global to a program, whose files may load packages from several), makes a bare
  specifier answered inside the root `cfg_unknown`, as does every bare specifier so answered when what one of them
  holds is unknown: any other link or placeholder, a file or name the scan cannot read or lex, or a bound of §10
  passed. A TypeScript file the walk skips is scanned as an ignored one (tsc 7.0.2 binds `x` to a `declare module
  'x'` in a 5 MiB `types.d.ts`): one over 4 MiB, or one skipped when read (`binary`), within the scan's bounds; one
  whose name the walk refuses, and a directory it skips for its name, are unknown; one indexed without its text
  (`unsupported_encoding` or another parse status) leaves every bare specifier answered in the root `cfg_unknown`. A
  link target with a `~` in any component (an 8.3 alias may hide a `node_modules`) counts as outside the root.
  Files tsc takes into a program that no scan reads leave every bare specifier answered in the root `cfg_unknown`: a
  config's `files`, `include`, `compilerOptions.typeRoots`, `paths`, `baseUrl` or `rootDirs` entry, a
  `package.json` `types`, `typings`, `main`, `exports`, `imports` or `typesVersions` path, a config's `references`
  path, a `/// <reference path>` target, or a name tsc resolves (a config's `extends`, `compilerOptions.types` or
  `jsxImportSource`, a `/// <reference types>`, a `@jsxImportSource` pragma in any case, or a module specifier: the
  string after `from`, `module`, `import`, `import(` or `require(`, wherever it stands; ones in a JavaScript file count under
  `allowJs`) in an indexed or scanned file or config, that leaves the root (`package.json` `files` are npm's). A
  name leaves when it is absolute, a drive path or a `file:` URL, relative and above the root, or bare with a `..`
  segment, which tsc joins to a `node_modules` (or `node_modules/@types`) and normalises. A relative `types` name (in a
  config or a reference) and a `jsxImportSource` option are checked from the root directory, since tsc resolves them
  from the config a program opens with, each `typeRoots` entry or each JSX file, all at or below the root. Between a keyword and its
  specifier the search skips what tsc 7.0.2 skips: comments (a line comment ends at LF, CR, U+2028 or U+2029) and
  every whitespace `IsWhiteSpaceSingleLine` or `IsLineBreak` names (VT, form feed, NBSP, U+FEFF and others), and the
  first `*` after a line break (tsc skips it at the start of a line in a JSDoc type; skipped anywhere, a superset). tsc
  7.0.2 also reads a specifier in `import<…>(…)`, `import.defer(…)` and `require?.(…)`: these, any `import.` but
  `import.meta`, and a backslash after a keyword or in a specifier (an escape) make the text unknown when it may hold
  a specifier that leaves (it holds `..`, a backslash, or a quote
  before `/`, a drive letter or `file:`); no specifier only after the tokens tsc was shown to read none after (`import` before an identifier, `{`, `*`,
  `,`, `;`, `-`, `=`, `!`, `?`, `:`, `)`, `|`, `/`, `.meta` or `.` and no name; `require` before an identifier, `.`
  and a name, `<`, `!`, `)`, `-`, `:`, `=`, `,` or `/`; a character tsc rejects; the end): any other token after
  either is unknown too. The scan of a `node_modules` reads the same fields of each
  `package.json` and of each other `.json` file whose text names a config key or holds a backslash (one a config may
  extend by package name); one that leaves the scanned root, one that does not parse, or one in UTF-16 makes the scan
  unknown. References are read as tsc 7.0.2 reads them: `///`, blanks, `<reference`, then attributes named in any
  case with blanks around `=`; `types` wins over `lib`, which wins over `path`, and `no-default-lib="true"` voids
  the directive. The searches find line and comment ends once per text and look them up by binary search, so they are
  linear however their inputs alternate. JavaScript files (`.js`, `.jsx`, `.mjs`, `.cjs`) count only when some config
  may set `allowJs` (a `jsconfig*.json`, a config whose text names `allowJs` or `checkJs`, which implies it in tsc
  7's `GetAllowJS`, or one that extends a config outside the root or in a package): tsc 7.0.2 then binds a `declare module` in one (reporting TS8017), and without `allowJs`
  the file is not in the program. An indexed JavaScript file that may declare one in the same sense (`module.exports` does not) is lexed when
  indexed, its names stored as global ambient-module symbols; an ignored or skipped one is scanned like an ignored
  TypeScript file, its names kept apart; one that cannot be lexed is unknown only under `allowJs`. §4 says which
  changes make the next sweep scan again; otherwise a sweep reuses the last scan while the set of unread entries is the same. A directory answer whose `package.json` sets `typesVersions`, or a `typings`,
  `types` or `main` entry that does not name the answer as a TypeScript file, is `cfg_unknown`, as is any import
  or export with import attributes (`resolution-mode` changes the conditions). Every specifier of a file is
  `cfg_unknown` when its package scope's `package.json` is unreadable or may exist unindexed. A module path the
  index lacks that may exist (the rules for configs below, outside `node_modules`) is a file and a directory to
  `oxc_resolver` and to provemap's ESM scan: an answer it is, or that it comes before, is `cfg_unknown`. The governing config is the one
  tsc's language service picks: the nearest `tsconfig.json` (else `jsconfig.json`) above the file when its
  `files`, `include` and `exclude` hold the file (tsc's wildcard rules, matched in time polynomial in the pattern
  and path lengths; inherited through `extends` relative to the config that sets them; `include` `**/*` by default,
  `exclude` `outDir` and `declarationDir` by default), except that the one config its project references reach
  (directly or not) that holds the file governs it instead; none when no config is above the file and the index
  holds no `tsconfig.json` or `jsconfig.json` (a project an earlier opened file loaded may hold such a file, so with
  any config indexed its bare specifiers are `cfg_unknown`). A config file tsc would read (a `tsconfig.json` or
  `jsconfig.json` in a directory from the file's up to the root, before the nearest indexed one; a reference target)
  that the index lacks may still exist when a component of its path is a built-in ignored name, its directory has
  nothing indexed, the walk skipped it (size, binary content, cloud state, links) or did not enter it as a directory
  (a link, a cloud placeholder or a nested repository; such a path is a file and a directory to `oxc_resolver`), or
  the walk's ignore rules hide it: the deepest indexed `.gitignore` rule that matches it as a file or a directory ignores it (one whose text is not
  held matches everything), else `.git/info/exclude` does (one not read or past 64 KiB matches everything); rules
  match in any case on Windows, where a path tsc spells in one case may be on disk in another; then every specifier of the file is
  `cfg_unknown`. A file whose governing config tsc's choice leaves open
  keeps the answer of a relative specifier only when no such config may exist above it, every indexed config reads
  and has a modeled mode, and the node-mode ESM answer, if any config uses one, is the same. An `extends` entry no
  indexed file has is not followed: tsc skips it when no file has the path, but the walk may only ignore the file
  (`.gitignore`, built-in names) and tsc then reads it, so the specifiers under it are `parse_error` (a recall cost
  where tsc skips). Deciders: `ts.local`, `ts.import`,
  `ts.member`, `ts.this`, `ts.global`, `ts.name`, `ts.jsx`.
  - `resolved`: a name whose lexical lookup (block scopes, shadowing, `var` and function hoisting, parameter
    initializers that see the body's function declarations but not its other declarations, except that beside
    parameters with `?.`, `??` or object rest, which keep the body's declarations in scope when the compile target
    is below ES2020 (ES2017 for object rest; `target` is not read), a lookup that passes a body declaration of the
    name is not proven; the value, type and namespace meanings, the first name of a qualified type
    name being a namespace and its last a type; in a namespace body the exports of the other bodies of that namespace
    in the same scope, in an enum body the members of the other bodies of that enum) finds the declarations of one
    symbol (merged declarations count as one), keeping those with the meaning the site looks for; an import binding
    followed through module resolution to what the module exports: exported declarations, `export { … }` with or
    without `from` (every declaration of the name), `export default`, `export =` (for `import x = require(…)`) and
    `export *` barrels for a name the module does not export itself; an import whose target has none of the meanings
    the site looks for does not bind it (tsc looks further out, so the site is a global); a member of a namespace
    import, a namespace, an enum or a class's static members, except through an import binding of any form
    (`import * as`, named, default, `import X = …`) that its file references anywhere but as the object of a member
    access, a callee or the value of `import X = …`, or calls a member of (`x.m(…)`) that may return `this is` or
    `asserts this` (one not found or outside the graph, a function or method with such a return type, or a variable
    or property that is not a function literal without one): a narrowing may change such a binding's type (tsc
    narrows an alias like a variable, and narrows neither a class, namespace or enum declared in the file nor a
    member chain such as `ns.N`), so the member is a `candidate` with `ambiguous_name`; `this.x` in the bodies and initializers of a class's members (its heritage clauses,
    decorators, those of its members and of their parameters, and computed member names see the enclosing `this`; in a function that declares a `this` parameter,
    `this` is that parameter, a typed receiver), through `extends` chains in the graph, when no class or interface of the graph that extends or implements the class
    (directly or not, or through what is not followed: an expression, a value) redeclares the member (tsc keeps the
    class's own member when `this` is narrowed to any type that does not extend the class); a call whose overloads
    leave one signature for its argument count, where a trailing parameter whose type may accept `void` (none,
    `void`, `undefined`, `unknown`, `any`, or a named type, which a type parameter or alias may make `void`) is not
    counted, as tsc does not count it. A member through a variable, parameter or property is never
    `resolved` (flow-sensitive narrowing is not modelled).
  - `candidate` with `ambiguous_name`: overloads the argument count leaves several of, and several overloads named by a
    decorator or a JSX tag name, which tsc chooses by arguments provemap does not count; a name two `export *` barrels
    export differently; globals (a script's top level, `declare global`), which TypeScript's own library may also
    declare; a local declaration beside an import of its name; a shorthand property `{ x }`, where tsc may report the
    property instead; a call through a variable without initializer, one typed `new () => T`, or a parameter
    defaulting to a function, where tsc names the signature declared elsewhere; a member of a union type alias's
    branches; a member declared both by a class and by an interface merged with it; a member through a variable,
    parameter or property whose declared type is a class, interface or type alias written by name, or whose
    initializer is `new C(…)`, an object literal or `Object.assign(f, { … })`, when that declaration (for a class: it,
    an interface merged with it beside it, or one it extends) declares the member: the candidates are that member and
    its redeclarations in the classes and interfaces of the graph that extend or implement the type (and the
    interfaces merged with a class), directly or not, or that extend what is not followed, since a narrowing may
    give the receiver any of these types (or another type assignable to it, whose member is not in the set; shortcut:
    structural subtypes are not searched, a set of every assignable type would need type checking), and likewise
    `this.x` when such a class redeclares the member; a lookup past the depth bound, or
    one that leaves a `namespace A.B` body, a `declare module` body, or a namespace or enum body in the global scope
    or inside such a body, whose merged declarations may be elsewhere; in a file a `declare module` of the graph
    resolves to (a module augmentation, which may add exports to it and to its namespaces and enums), or one such a
    file re-exports from (`export *` or `export { … } from`, followed transitively), a lookup that
    finds a global, and any lookup when the file declares a namespace or an enum. With `receiver_unknown`: a member of any other receiver, a JSX
    attribute of a component and a destructuring key: the class, interface, type-literal and object-literal members of
    that name, arguments counted for a call, at most 6 (more is `unresolved` with `ambiguous_name` and the count).
    Other receivers include a declared type whose member is not found, a class merged with an interface beside it
    that does not declare the member, a class or interface that another interface (or, for a static member,
    namespace) of its name may merge with: one elsewhere in its file (another body of its namespace), or one in
    another file when either file declares something global or the other declares an ambient module (a module
    augmentation); a class whose `extends` chain leaves the graph; and a member whose declarations of that name
    need more than 4,096 supertypes visited to decide which are subtypes. The index of subtypes, with the members of
    each class and interface that has heritage by name, is built once per graph state, and the redeclarations per
    (types, name) are cached with it.
  - `unresolved`: `external` for a package (a bare specifier no `paths` entry maps, or a file under
    `node_modules`), a global no file declares, and the tags and attributes of intrinsic JSX elements; `outside_root`
    for absolute, UNC, device, drive-letter and `file:` specifiers, and for every specifier under a config
    whose `extends`, `baseUrl` or `paths` value is absolute or leaves the root, or that extends a package's config
    (in `node_modules`, never indexed); `parse_error` for every
    specifier under a config that is not a JSON object provemap reads (tsc reads past syntax errors), extends a
    file it does not read (not indexed, not a JSON object, or past 64 KiB) or has an `extends` cycle (tsc 7.0.2 answers nothing); `cfg_unknown` for every bare
    specifier in a file the nearest config does not hold by its patterns (tsc may still hold it through an import or
    pick a config further up), or where a pattern, reference or lower-priority-extension sibling (`a.d.ts` beside
    `a.ts`) leaves tsc's choice open, for one whose path or a compared `files`, `include` or `exclude` entry is not
    ASCII (tsc folds case its own way), and for every specifier in the cases above (an unmodeled option, a config
    that may exist unindexed); `missing_file` for a relative
    specifier that names no indexed file; `case_mismatch` for one that does only in another case of its ASCII
    letters (on Windows: of several paths); `no_such_target` for a name a module does not export (`export default function f` exports only
    `default`) and for declarations without the meaning the site looks for; an explicit re-export that finds nothing
    keeps its own reason; `receiver_unknown` for `x.constructor` and a member no declaration of that name has;
    `ambiguous_name` with count 0 (not counted) for a lookup cut by a bound: past 64 nested or 4,096 per site lookups
    (an answer kept for other sites counts the lookups it took), or a name with more than 64 declarations in a scope.
  - **Proof boundary** (owner decision 2026-12-06, D-026): `resolved` holds under the assumptions below, which
    `status` lists (§8). A review finding that holds only when one of them is broken is added here as a limit, not
    handled in code; a finding inside the boundary that tsc 7.0.2 confirms is fixed.
    1. Text that is not syntactically valid TypeScript or JavaScript as tsc 7.0.2's syntactic diagnostics judge it,
       JSDoc included as under `checkJs` (a clause without `from`, TS1005; a merge-conflict marker, TS1185), names no
       module the specifier search above does not find.
- **T-SQL** (tree-sitter-mssql, `tree-check`): definitions of procedures, functions, triggers, tables, views and types;
  sites from `EXEC`, `FROM`/`JOIN`, DML targets and function invocations. CTE names, temporary tables and table
  variables are not catalog objects. Unqualified names resolve under `dbo` and are `candidate` (`ambiguous_schema`)
  when several schemas define them; names qualified with another database or server are `unresolved` (`external`).
  Literal dynamic SQL (`EXEC('…')`, `sp_executesql N'…'`) is parsed through `tree-check::dynamic_sql` with its offset
  map and yields `candidate` edges (`dynamic_sql_literal`); SQL that concatenates any non-literal piece is `unresolved`
  (`dynamic_sql_variable`).
- **TypeScript → T-SQL** (decider `ts.sql`, kinds `proc_call`, `table_read`, `table_write`): a receiver is *proven*
  when the call's receiver chain starts at an identifier bound in the same file to an `import` or `require` of the
  `mssql` or `tedious` package (a bare specifier that matches no file in the root and no tsconfig `paths` entry), or to a `const` initialised by `new` or by a call on a proven receiver (for example
  `const pool = new sql.ConnectionPool(cfg)`, `const req = pool.request()`), and every method in the chain is a known builder method
  (`request`, `input`, `output`, `execute`, `query`, `batch`, `bulk`; tedious `Request` with `callProcedure` or
  `execSql`). `resolved` needs a proven receiver, a literal procedure name or SQL text that parses without errors, and
  a target defined in the indexed T-SQL. Receivers imported from another module are `candidate` (`receiver_unknown`).
  Prisma raw queries, `knex.raw` and `sequelize.query` yield at most `candidate` (`receiver_unknown`) in the proof of
  concept. Template
  interpolations in identifier positions give `unresolved` (`dynamic_arg`).
- **Markdown** (comrak, byte source positions): (1) document links with an optional `#anchor`, resolved against the
  linking document's directory and the target's heading anchors and explicit ids; (2) repository paths and
  `path:line` in links, or in inline code that contains `/` and starts with an existing top-level entry of the root
  (a bare file name in inline code counts only when that file exists next to the document or at the root);
  (3) inline-code symbol mentions. A *mention* is an inline-code span of one of these shapes whose condition holds when
  it is resolved:
  - a Rust path containing `::` whose first segment is `crate`, `self`, `super` or a crate or module defined in the
    root;
  - `<source path>#<Name>` where the path has an indexed source extension;
  - a T-SQL `schema.object` whose schema is `dbo` or is created in the indexed T-SQL;
  - `name()` when at least one indexed symbol has that name.

  A mention whose target is one symbol is `resolved` only for a Rust path whose first segment names a crate defined
  in the root (a first segment that is only a module name gives at most `candidate` with `short_name`), `<source path>#<Name>`, or `schema.object`; Rust paths starting with `crate`, `self` or `super` (no
  document-to-crate context is defined) and `name()` are at most `candidate` (`short_name`), because a unique name is
  not a proof. Several targets give `candidate` (`ambiguous_name`); more than
  10 targets is `unresolved` with `ambiguous_name` (§6), and `drift` does not list it. A mention of the first three
  shapes with no target is `unresolved`: `missing_file` when the source path does not exist, otherwise
  `no_such_target`. Conditions are checked at resolve time: extraction records every inline-code span of these shapes,
  and every span containing `/` or a file extension, as a site, so later file, module, schema or symbol changes
  re-resolve it (rules 2 and 5). A span whose condition fails produces no edge and is never reported by `drift`; so
  when the whole module, schema or every symbol of a name disappears, mentions of it go silent — a documented limit.
  A span of a mention shape is decided only as a mention; rule (2) covers the remaining path-like spans. Other inline
  code (commands, external paths such as `std::fs`, bare words), plain prose, code blocks, HTML and external URLs are
  never interpreted. Heading anchors come from an in-house GitHub-compatible slugger pinned by a golden corpus of
  synthetic headings rendered by GitHub, including Korean. Code comments citing documents, decision-record
  `Supersedes:` lines and fenced examples are deferred (feature ledger).

## 8. MCP surface

- rmcp, stdio, protocol revisions 2025-11-25 and 2026-07-28. Four tools, all read-only: each carries
  `readOnlyHint: true`, readers cannot write (§5), and the server has no write path.
- **Envelope** (every result, as a JSON object in `structuredContent` and mirrored as text in `content`): `db_epoch`,
  `graph_version`, `index_state` (`ready` or `building`), `reached` (when `fresh_paths` or `min_version` was given),
  `pending` (`{count, files[]}`), `unchecked` (`{count, files[]}`), `skipped` (`{count, files[]}` with reasons:
  size, binary, placeholder, `reparse_point`, `short_name` (a confined refusal of an aliased control path, distinct from
  the edge reason `short_name` of §6), encoding, `parse_timeout`, ignored), `last_sweep_age_ms`, `truncated`, `cursor` (opaque, bound to
  `db_epoch` and `graph_version`; a cursor from another version is rejected with an error).
- Common optional inputs: `fresh_paths` (at most 16 paths), `min_version` (with `db_epoch`), `wait_ms` (0–2,000,
  default 0), `cursor`.
- **`explore`** (`anthropic/alwaysLoad`; `explore` and `relations` set `anthropic/maxResultSizeChars` to 70,000): input `query` (1–256 characters: a name, qualified name, path, `path#anchor`
  or words), optional `languages`, `budget_tokens` (default 4,000, max 16,000). Matches symbol names, qualified names,
  heading text and paths only — not file bodies. Ranking, then `(path, start byte)`: exact qualified name, exact name,
  prefix, trigram. Output `items[]`: `{kind, key, name, qualified_name, language, path, span{start_byte, end_byte,
  start_line, end_line}, snippet, edge_counts{resolved, candidate, unresolved}}`, at most 20 per page. A snippet is cut
  from the file only when its hash matches the index; otherwise it is omitted and the file is listed in `pending`.
- **`relations`**: input `target` (symbol key, qualified name, path, `path#anchor` or `path:line`), `direction`
  (`in`/`out`/`both`, default `both`), optional `kinds`, `status` (default all three), `depth` (1–3, default 1),
  `limit` (1–200, default 50), `budget_tokens` (default 4,000, max 16,000). Output `target_resolution` (how `target` itself was matched, with candidates if
  ambiguous) and `edges[]`: `{kind, status, reason, decider, from{path, span}, to{key, path, span}|candidates[]}`.
- **`drift`**: input optional `paths` (document paths or folders), `reasons`; output unresolved document references
  (`missing_file`, `missing_anchor`, `case_mismatch`, `line_out_of_range`, `no_such_target`), paged with `limit`.
- **`status`**: version, `index_state`, git `HEAD`, file and edge counts by language and status, pending files,
  skipped files by reason, parse errors, last sweep age, writer state, component versions, and the assumptions
  `resolved` rests on (§7).
- Server instructions stay under 4,096 characters and state facts only.

## 9. Hooks

- Claude Code: the plugin's `hooks/hooks.json` runs `${CLAUDE_PLUGIN_ROOT}/bin/provemap.exe hook <event> --root
  ${CLAUDE_PROJECT_DIR}` in exec form. Codex: `hooks.json` entries printed by `provemap host-config codex`, trusted
  by the user through `/hooks`.
- `SessionStart` and `UserPromptSubmit` print one line from a fixed template filled only with integers and fixed words
  — graph version, index state, writer-pending count and which tool answers structural questions. No
  repository-derived text appears in hook output. The hook reads only `meta` and `queue` counts, within §10 limits.
- A `PostToolUse` edit hook is deferred: the watcher, the periodic sweep and `fresh_paths` cover read-your-writes.

## 10. Safety and limits

- **Path confinement** (the confined module of §3): reject UNC, device and reserved forms by syntax before any open;
  open with `FILE_FLAG_OPEN_REPARSE_POINT`, check the attributes and reparse tag, then check that the final path from
  the handle (`GetFinalPathNameByHandleW`) is inside the root; refuse symbolic-link and mount-point reparse points, UNC and
  device paths (`\\?\` forms of local paths are normalised first), alternate data streams, path components ending in
  a dot or space, and reserved device names (stem before the first dot, case-insensitive: `CON`, `PRN`, `AUX`, `NUL`,
  `COM0`–`COM9`, `LPT0`–`LPT9`, `COM¹`–`COM³`, `LPT¹`–`LPT³`, `CONIN$`, `CONOUT$`); compare component-wise and
  case-insensitively after resolving 8.3 names. During the proof of concept every reparse point is refused (owner
  decision, 2026-12-04, recorded in `docs/changes/0001-poc/status.md`): files and directories of cloud-synced folders
  such as OneDrive keep a cloud tag after download and are skipped as `reparse_point`, and placeholders not yet
  downloaded as `placeholder`. Cloud-synced folders are not supported (owner decision, 2026-12-06, same record): a
  repository inside one, such as a Desktop or Documents folder that OneDrive backs up, yields an almost empty graph,
  its entries listed as skipped with those reasons.
- **Untrusted text:** every repository-derived string in results — paths, names, snippets, branch and `HEAD` text,
  error messages — escapes characters of general categories Cc, Cf, Co, Cn, Zl, Zp and non-ASCII Zs, plus U+3164,
  U+FFA0, U+2800 and variation selectors (U+FE00–FE0F, U+E0100–E01EF), as `\u{…}`. Escaping cannot neutralise
  instructions written in plain language; results frame repository text as data with its path and span, and server
  instructions say so.
- **Native lookups:** a native content record's lookup of its mapped paths is reserved against the consumer's batch
  budget (the encoded length, case folds and probe buffers) before the first owned copy is allocated; a lookup that
  would not fit is full recovery.
- **Native watcher FFI** (`src/watch/native.rs`, Windows only): all `unsafe` code of the adapter is there, each block
  with its `SAFETY` reason. Each registration owns one boxed request (an `OVERLAPPED` with a null event and a 64 KiB
  DWORD-aligned buffer) and its own overlapped directory handle; the request is reached only through raw pointers
  and is freed or re-armed only after its own completion packet. Teardown stops re-arming, cancels each pending read
  and waits for its packet until one 2 s monotonic deadline. Retiring one registration cancels and waits for that read
  alone, until its own 2 s deadline. A read with no packet by its deadline, or any request a panicked worker left, is
  kept for the rest of the process (a deliberate leak). Per such read that is its request (the `OVERLAPPED` and the
  64 KiB buffer), its directory handle and its path. The adapter's completion port is also kept, once per affected
  adapter. Native admission is poisoned (§14): by the retirement itself before it returns, and for a panicked worker
  or a teardown deadline by the shutdown that finds the unproven requests. A retirement that leaked stays failed.
- **No network:** the product crates (`provemap-engine`, `provemap`) use no networking APIs — clippy
  `disallowed-types`/`disallowed-methods` forbid `std::net` and `tokio::net`, `deny.toml` bans network client crates
  for them (`reqwest`, `hyper`, `h2`, `ureq`, `attohttpc`, `minreq`, `isahc`, `curl`, `native-tls`, `rustls`,
  `tungstenite`, `quinn`), and a runtime test checks that a `serve` process running the whole tool suite owns no TCP
  or UDP endpoint.

| Limit | Value |
|---|---|
| File size | 4 MiB; larger files are listed as skipped |
| Parsing | size cap above; parse on worker threads with 16 MiB stacks; tree walks are iterative. A 10 s wall-clock safety timeout marks a file `parse_timeout` and is reported; corpora used in tests must contain none |
| Worker threads | min(logical cores − 1, 8), at least 1 |
| Writer page cache | 32 MiB (SQLite `cache_size`) on the writer's connection, so a full build's pages mostly stay in memory until its commit; readers keep SQLite's default |
| Read batch | a sweep or update extracts what it has read once that holds 64 MiB of file bytes, so it holds at most that plus one file's bytes; the extracted facts are kept until the commit |
| Answer-time re-hash | at most 64 files and 32 MiB per answer; the rest go to `unchecked` |
| Token estimate | characters ÷ 4, rounded up, over the text mirror |
| `explore` and `relations` budget | default 4,000, maximum 16,000 estimated tokens; `truncated` is set when cut |
| Page sizes | `explore` 20 items; `relations` and `drift` default 50, maximum 200 |
| `relations` depth | at most 3 |
| `wait_ms` / `fresh_paths` | at most 2,000 ms / 16 paths |
| Hook | at most 1,000 characters and 100 ms p95 |
| `tsconfig` `extends` chain | at most 64 configs; a longer one is `parse_error` |
| Ambient-module scan of each unread entry (a `node_modules` in the root or in an ancestor of the root, another ignored directory or file, a nested repository) | at most 1,000,000 entries, 200,000 files read, 1 GiB in total, 32 MiB per file and 30 s (checked after each file too); past any, its ambient module names are unknown |
| Names shorter than 3 characters | exact and prefix match on a B-tree index over names (trigram search needs 3) |

## 11. Verification

- **Canonical dump:** a sorted text rendering of `files` (hash, encoding, parse status, error ranges), `symbols`,
  `sites`, `edges` (with status, reason, decider and candidate sets) and `anchors`. Two graphs are equal when their
  dumps are byte-identical.
- **Differential test:** seeded edit scripts of 1–20 operations; after every operation the incremental graph's dump
  must equal a fresh full build's dump. Operations: add, remove, rename or reorder definitions (including same-named
  ones); change an import, a `use … as` alias or a re-export target; add or remove `cfg` and attributes; edit
  `macro_rules!`; move, delete or case-only rename a file; add or break a document link, heading or `path:line`; edit
  a resolution input or a file its `extends` reaches; edit a `.gitignore`; switch the working tree to the corpus's second pinned commit (`alt_commit` in `eval/corpora.toml`); and raw byte edits that may break parsing.
- **Invalidator mutation test:** with any one invalidation rule disabled, at least one seed of the differential test
  must fail; otherwise the operations do not exercise that rule.
- **Oracle comparison** and **latency:** contracts in [docs/changes/0001-poc/spec.md](changes/0001-poc/spec.md).
  Development A1 commands return nonzero when any applicable quality gate fails, after printing the report and
  writing requested mismatch output. Duplicate corpus IDs are rejected before evaluation. The separately reported
  uncovered-site diagnostic is outside all A1 metrics, including the whole-language aggregate.

## 12. Not in the proof of concept

Type-aware method resolution, synthesized callback or event edges, framework routes, cross-module receiver flow for
TypeScript → T-SQL, Markdown rules for code-to-doc citations, decision-record links and fenced examples, embeddings,
LLM passes, visualisation, cross-repository graphs, cleanup of old engine-id directories, cloud-synced folders (§10),
Linux and macOS as supported platforms (they must still compile), and any network service.

## 13. O-5 failure-isolation amendment (approved revision 12)

The owner approved this exact amendment in proposal commit `3d197c1` with 0001-poc intent/spec/plan revision 12
and [o5-design.md](changes/0001-poc/o5-design.md), recorded in status.md on 2026-12-09. Implementation follows the
required post-approval independent review. These rules qualify the named sections below; existing thresholds,
limits and trust boundaries remain.

### Snapshot and state model (sections 2, 3, 4 and 5)

- The path-only `queue` remains **unversioned scheduled work**, not proof that a read actually failed. Register work
  before an attempt, retaining failed work already owed. Do not infer availability transitions from queue membership.
- `meta.failed_inputs` is **graph-versioned**: a deterministic sorted list of unavailable input identities and failure
  kinds (`io_error`, `parse_timeout`, `parse_error`, `parse_panic`, `scan_io_error`). Root files use canonical confined
  relative names; existing hidden/ancestor package scans use their existing confined scan identities. An ancestor
  scan key is not a root-relative queue path and must never be passed to the root path API. Store no absolute host
  paths and add no new scan roots. This set, facts and relations commit atomically.
- `meta.full_sweep_seen` records a completed enumeration with all admitted paths given an explicit outcome. An empty
  clean first sweep still publishes that state and becomes ready. `meta.discovery_pending` is unversioned health,
  like scheduled work: an admission/discovery failure requires a new complete sweep before further graph publication.
  Read all health fields and graph data in the same SQLite read transaction. Health may change without a graph
  version; the version names facts/proofs, not a unique identity for live scheduled work. Only the writer persists
  discovery_pending. It clears the flag in the successful known-admission recovery sweep's graph transaction;
  rollback or failed recovery commit leaves the flag set.
- `index_state` remains `building|ready`. Building means no complete sweep yet, nonempty queue/failed_inputs, or
  discovery_pending or rehash_owed. Report discovery_pending explicitly through Report/Freshness and the future MCP envelope;
  do not invent an empty-path queue entry or claim an unknown scope has zero pending work.
- A file-read I/O failure retains its previous hash/facts, or has no file row if new. Queue it and record io_error in
  failed_inputs. A completed read whose extraction times out, fails or ordinarily unwinds writes its current hash,
  the corresponding retryable file parse_status and **empty** symbols/sites/anchors; no partial extraction survives.
  A successful empty parse is `ok`. Valid parser recovery trees retain today's extraction behavior and empty
  error_ranges; implementing source error ranges is outside O-5. Language/grammar setup failure is fatal.
- Confirmed absent, ignored and refused inputs keep the existing safe removal/skip behavior. Refusals must not retain
  unsafe facts or become retries. Unsupported encoding is a permanent skip for those bytes, not a retryable failure.
- A successful attempt, including same-hash success or a confirmed missing/refused path, clears the corresponding
  failure and scheduled work atomically, even if no file replacement is needed. A metadata-only graph transaction
  publishes failed-set/proof transitions. Never clear unrelated failed work. Repeated identical failures need not
  create another graph version. Reload both scheduled and committed failed state at startup.
- Before-commit failures retain old graph state and work owed. Confirm rollback and Connection::is_autocommit before
  retry; failure to confirm is fatal. Reset TypeScript World explicitly on rollback because total_changes does not
  roll back, and discard attempted read-stat/package/HEAD state. Only publish attempt-local caches after success.
- SQL COMMIT is the **publication** boundary, consistent with section 5's synchronous=NORMAL power-loss behavior;
  do not call it a stronger durability guarantee. Post-commit checkpoint failure cannot roll it back. Preserve the
  committed version and advance indexer state before handling maintenance. Read the checkpoint result row's busy
  flag as well as SQL errors: defer busy maintenance without reapplying facts; surface fatal maintenance with the
  already-published version. Startup corruption rebuild stays as specified in section 5; runtime corruption stops
  the writer and is not silently rebuilt inside the running attempt.
- Bump the existing compatibility/schema component for the new stored status/reason/meta semantics. No table-layout
  or storage-engine redesign is proposed. O-8 still adds extractor/resolver version components later.

### Admission, proof scope and resolution (sections 3, 6 and 7)

- Use typed outcomes for existence/rule/HEAD probes: known, confirmed missing/unsupported, permanent refusal, and
  transient I/O are distinct. Never turn a locked ignore file, .git/info/exclude, nested .git marker or HEAD into
  absence. Propagate admission uncertainty through discovery, incremental look/update, watcher classification and
  fresh_paths. Preserve current confinement; classification must not probe an unapproved outside root.
- On admission/discovery uncertainty, publish no new facts/proofs or deletions under unknown rules. Set
  discovery_pending, retain the last graph, and hold **all** later update publication until a complete sweep with
  known admission succeeds. Retained resolved edges are proofs only for the prior snapshot, not current discovery.
  While that flag is set, fresh_paths reports reached=false and discovery_pending from its final graph/health read;
  current structural MCP tools return input_pending and health rather than advertise retained relations as fresh.
  Generic library snapshot reads may inspect retained historical data but do not promise current-file freshness.
  A read-only fresh_paths call that directly observes unknown admission latches discovery_pending/reached=false for
  its response even if the writer flag is not yet set. It writes no database state; combine that observation with
  persisted health from the final graph snapshot. Test this interval and a failed recovery commit.
- For known admission with transient unavailable inputs, use a deliberately coarse proof gate: **any currently
  observed transient root-file or existing scan failure for an Indexer blocks that extractor's resolution proofs**.
  All its sites become unresolved/input_pending with no targets. This includes path-only files: TypeScript's virtual
  filesystem can consult their presence. Include Rust source/Cargo metadata; TypeScript/TSX; JavaScript with known
  or unknown allowJs; all JSON objects that may be extended; and every already-supported hidden/ancestor scan.
  This narrows completeness during faults, never the meaning of resolved. Healthy file facts may still commit.
- The coarse input_pending reason takes precedence while the transient gate or rehash_owed is active. When inactive, existing
  cfg_unknown, parse_error and other resolver reasons remain unchanged. In particular TypeScript's permanent edge
  reason `parse_error` is distinct from a retryable **files.parse_status** of that spelling. It is not a corpus
  failure by itself. Invalidate/re-resolve extractor-wide on entry to or recovery from the committed failed set,
  even if symbols and paths otherwise did not change. Resetting a cache alone does not update stored edges.
- Hidden/ancestor ambient/package scans must distinguish transient I/O from permanent unknowns (refusals, links,
  unsupported input and scan limits). Persist the transient scan identity and retry after lock release even if
  bytes, directory names and watcher events are unchanged. Reuse packages_changed to rescan existing roots at the
  periodic retry if necessary; per-root dirty-cache optimization is not required. Permanent unknown behavior and
  existing root/file/depth/size limits stay unchanged.

### Retry, HEAD and per-request freshness (sections 4, 5, 8 and 10)

- Schedule the periodic sweep deadline independently of debounce: continuous unrelated events cannot starve retry.
  Retain failed work for its next periodic attempt (default 10 s), rather than feeding immediately-due work back to
  the debounce queue. A genuine new event may request an ordinary debounced attempt; no tight retry or new tuning.
- A failed/unavailable HEAD probe never becomes None or erases recorded HEAD. Persist graph-versioned
  `meta.rehash_owed` (known target or unavailable probe) until a complete attempt hashes all required admitted bytes
  under known rules with no retryable failures; permanent skips stay explicit. It keeps building/proof-pending state
  active even after the individual locked file recovers. Its transition participates in proof invalidation and
  canonical semantics along with failed_inputs; do not restore proofs merely because that set became empty.
- A first newly observed HEAD target requests a rehash. If it fails, retain that target/debt and the next periodic
  retry deadline. An ordinary unrelated event with the same owed target must not force another full rehash merely
  because recorded HEAD is older: process its healthy incremental work when admission is known. Retry the rehash
  at the periodic deadline, a relevant failed-path event, or a new HEAD event/value. Probe errors preserve debt and
  defer that retry, while new facts can only publish under the conservative proof gate. Startup retries once through
  its initial sweep. Record only the starting HEAD after a complete successful rehash and atomically clear its debt;
  preserve the existing changed-during-attempt comparison. Test consecutive unrelated edits after failed rehash.

- Retry pre-publication SQLite BUSY only after confirmed transaction cleanup and cache reset. SQLITE_LOCKED, IOERR,
  CORRUPT, NOTADB, disk-full, ownership/invariant errors are not blanket retries. Separate typed file-read recovery
  from generic StoreError::Io. Runtime fatal errors stop visibly; other development or measurements do not justify
  suppressing them. Parse cancellation uses the pinned parser's cooperative 10 s progress callback; no detached
  timeout worker or hard native-code kill. Catch ordinary Rust extraction unwinds per file, discarding partial facts;
  native crashes, aborts, FFI-boundary panics and secondary panic during payload disposal remain fatal.
- Each fresh_paths call makes one bounded filesystem observation per requested path before waiting. If a read is
  unavailable, latch that path pending for this call and return a final snapshot with reached=false without waiting
  for same-call recovery; the next request re-probes it. Mixed requests still return the available snapshot and each
  requested outcome. Never conflate this state with confirmed missing (whose expected row is absent).
- Decode observations to classify unsupported encoding as a permanent skip, retaining all current refusal/skip
  semantics and limits. For readable requested paths compare expected hash, retryable parse status and requested
  queue/failed state in the final **same** graph/health transaction. Use the writer's Windows canonical/folded path
  identity, including case variants which cannot currently be opened. An unrelated failed path does not extend this
  request's wait or by itself falsify reached; global discovery_pending does. Reached concerns requested contents
  and min_version, not successful parsing of skipped inputs or overall graph completeness. Return global health
  separately from reached. Propagate store-read errors rather than guess success.

### Evaluation and exact caller assertions (section 11)

- A1/A2/equality and other normal corpus acceptance runs must fail on any unexpected queued/failed input,
  discovery_pending/rehash_owed, incomplete first sweep or retryable file parse status. Preserve those inputs; do not exclude
  them, compare two empty failed parses as a pass, or retry to obtain a preferred verdict. Existing numeric gates,
  corpus eligibility, held-out policy and refusal/unsupported boundaries remain unchanged.
- Add one shared persisted-completion assessment in the engine, read with the graph. Every consumer of a provemap
  graph, including A1 index/edges and differential full/incremental dumps, asserts it before treating results as
  complete. Independent rust-analyzer/tsc oracle generation gains no engine-completion dependency; retain its
  existing input/output validation. A golden builder uses this check only if it consumes a provemap graph.
  Do not rely on sweep returning Ok or one attempt's Report, and do not mistake a legitimate edge reason
  parse_error for a retryable file status. Include versioned failed_inputs/full_sweep_seen/rehash_owed in canonical semantics;
  scheduled queue/discovery health remain separately observed. Normal complete dumps must remain deterministic.
- Fault-state comparisons assert pending/health/proof-withdrawal separately: retained unreadable facts can differ
  from a fresh incomplete build that never read them, and neither is a successful full build. After removing the
  injected fault, require ready state and byte equality with an independent full rebuild of the same readable bytes.
  Fault tests also cover empty clean first sweep, same-hash and missing recovery, restart around queue registration,
  rollback and post-publication maintenance, continuous-event retry, locked rules/HEAD, scan lock release without
  events, Windows case variants and a mixed healthy/new-unreadable/permanent-skip request.

## 14. Watcher queue stability amendment (approved revision 13, admission revision 14, identity revision 15)

The owner approved proposal `53b76480acd72297fd12eb536143e101ddde95bb` on 2026-12-09 (0001-poc status.md),
including the intent/spec/plan amendments and the complete
[watcher queue contract](changes/0001-poc/watch-queue-contract.md). Its ownership/budgets, work origins/store
interfaces, recovery/read visibility, store-admission matrix and required-proof sections are normative amendments
to §§4/5/8/10/13. This is the approved target; code follows independent post-approval review.

- Retained ingress, combined consumer payload/copies and durable watch-tagged debt have their separate approved
  entry/byte limits. Origin changes, temporary copies, producer/handoff reservations and promoted sweeps cannot
  bypass them. Collapse only watcher debt and preserve overlapping other work and committed failures.
- Distinct unversioned watch recovery is read with graph facts. Its effective discovery health gates current
  structural tools with `input_pending`, minimum-only reached and freshness. Generic historical snapshot reads
  keep their existing meaning. Normal summaries/membership are bounded; complete diagnostics remain explicit.
- File hashing is independent of HEAD success. Recovery, supported polling, settled absence/permanent refusal,
  transient retry deadlines, startup readiness and ordinary/recovery commit cuts follow the approved contract.
  Accepted FIFO events retain ordinary debounce. The declared pre-persistence/final-cut snapshot visibility window
  is not a cross-process instantaneous freshness guarantee. Canonical graph dumps exclude this unversioned health.
- Schema component 3 and the immutable bounded `store-format` label isolate incompatible stores, including explicit
  raw-directory callers. Every store-admission matrix row applies before init/reset/readiness: old/unverifiable
  artifacts are preserved, matching-labelled startup corruption retains O-5 rebuild/new epoch, and BUSY/I/O are
  not corruption. Reader opens do not write the label. Existing schema-2 data is not migrated or deleted.

No runtime settings loader, new dependency, host change, oracle or held-out execution is included. Existing
precision/latency/WAL thresholds, seeds, corpus pins and confinement remain unchanged; these payload limits do not
claim a whole-process memory cap. O-8/O-10's remaining version components/settings identity remain separate work.

The owner approved admission revision-14 proposal `3a0384ce048f61a8452690b8ebd8b1f05e264aae` on 2026-12-09
(0001-poc status.md). Its complete [admission boundary and proof](changes/0001-poc/watch-store-admission-revision14.md)
and the revised queue admission table supersede only this section's admission preservation/guard/proof wording.
Independently review all applied records before S1 code. The pre-SQLite guard includes `graph.db-journal` as the
fifth artifact. Missing/invalid provenance, forbidden zero/absent-main WAL/journal layouts and inaccessible probing
cannot authorize SQLite creation/reset. The explicitly admitted matching-label missing-main O-5 reset continuation
remains separate. A matching-labelled existing regular main may undergo coherent read-only metadata admission
with checked no-checkpoint-on-close; protect existing main/WAL contents, label and reset marker while allowing
only ordinary SQLite coordination sidecar creation/SHM management. Readable component conflicts/ambiguity refuse
before init/reset. Check probe close before RW/reset, prioritize cleanup failures, and never CREATE a vanished
admitted existing main. Restore normal Reader close behavior only after successful admission. Other queue,
O-5 recovery, schema-2 isolation and formal acceptance rules remain unchanged.

The owner approved path identity revision-15 proposal `3b06cc3d34d9d444ba102e5b02307a097422cc19` on 2026-12-10 (0001-poc status.md).
Its complete [watcher identity and reconciliation amendment](changes/0001-poc/watch-path-identity-revision15.md)
is normative for §§4/5/8/10/13 and this section. Independently review all applied records before its code.
Amendment A1 ([watch-path-identity-revision15-a1.md](changes/0001-poc/watch-path-identity-revision15-a1.md)) is normative for the
clauses its section 9 lists.

- A private Windows adapter over pinned windows-sys reports file ID, parent ID and endpoint role bound to the
  checked registration's volume, root and generation. Without the extended API the existing name-only live
  producer stays installed; its possibly aliased content uses conservative full recovery and no native claim.
  Owned native IO is cancelled, drained and joined before teardown reports success.
- Roles stay distinct (content, file target, directory target, old endpoint). Control paths keep explicit
  priority with exact canonical identity for every component. A committed `native_ids` map (provenance of the last
  committed logical path, not a historical global ID) is checked before a possibly rebound raw name is classified;
  bytes are read only through the verified handle. `native_map_valid` is restored only by a covering native read.
- Native WATCH debt and a separate `watch_stat_pending` marker persist across BUSY, partial scans, unrelated
  commits and restart; coverage clears in the same COMMIT, including no-version commits, whose WAL growth enters the
  existing checkpoint/deferred protocol. Effective health (admission OR stat OR full) is read in the same snapshot.
  Amendment A1 lets an eligible duty be covered only by the typed absence of its own name, never by another path's read;
  its scans are bounded by B_scan.
- A1 as implemented (stage 4): the observation is active (`VERIFIED_ABSENCE_ACTIVE`). Details the applied A1 text
  leaves open:
  - The root handle H_0 is opened by the root's pathname, as the adapter's install opens it. O1's properties are
    checked on that handle: a directory, not a reparse point or placeholder, the volume and root ID of L_A, and a final
    path equal to the root's. The descent and O2 are single-component handle-relative opens; no lookup builds a
    pathname.
  - L_A is the live registration of a non-stale, non-retiring slot whose path equals the root's exactly, at its
    greatest generation. A spelling mismatch yields no L_A, so E3 leaves A1 inert (fail closed); the greatest
    generation can only make older tuples ineligible.
  - E2's reserving identity lookup follows the existing whole-batch pressure rule. When the probe reservation for a
    committed name fails, the debt load fails with `StoreError::WatchPayload`, which fails the attempt; the watch
    loop turns it into a loss and full recovery. The reservation fails for more than 2,040 path components, or for
    bytes beyond the probe bound, which a Windows path cannot reach.
  - The debt load runs in every attempt, so the public `Indexer::sweep` and `Indexer::rehash` return `WatchPayload`
    as an error in that condition. That is reachable only when native debt survives into a non-watch attempt; the
    provemap binary calls neither.
- The retained ingress holds at most 256 batches, each at most 16 paths and 16 KiB of path bytes, and the native
  adapter sends one batch per record. When more than 256 batches wait for the consumer, a new one is refused at
  reservation and raises the sticky loss, so full recovery follows. This is the contract's pressure behaviour, not a
  silent drop. Stage 4's W1 workload met it: 64 renames held behind a paused consumer offered about 450 batches.
- The native adapter (stage 3): admitted only by the positive local-NTFS predicate of §4; one I/O completion-port
  worker per watcher, one outstanding `ReadDirectoryChangesExW` extended-information read per registration (64 KiB,
  notify's filter set), records decoded with bounds checks (a malformed completion is a loss) and sent with the
  name-only path batch notify would build plus fixed identity metadata bound to the registration's volume serial,
  root ID and generation. Generations advance with checked arithmetic per session (overflow is a fatal status) and
  restart with each session, so a repeated generation never proves persisted debt current. A zero-byte completion or
  `ERROR_NOTIFY_ENUM_DIR` raises the sticky loss and re-arms; a removed watched directory is reported as notify does.
  Teardown drains within 2 s and joins the worker before reporting success; an unproven drain (including a panicked
  worker) is `WatchBackend { DrainTimeout }` and poisons native admission for the rest of the process (later watchers
  start name-only; running ones are untouched; it is never cleared). A retirement whose read is not proven drained
  returns failure, so reconciliation keeps that path retiring and installs nothing over it; it poisons admission at
  once, and the session then ends with `WatchBackend { DrainTimeout }` (its leak makes the handoff's shutdown fail). A
  completion-port failure moves every registered path to the failed-retirement set and poisons admission, so no later
  retirement reports success without a completion witness; after any fatal status or worker panic a further
  retirement of a pending read fails at once instead of waiting its 2 s deadline. The consumer classifies native
  batches as §4 describes; a failed verification (`StoreError::WatchUnverified`) is handled like a payload overflow:
  the loss is marked and full recovery follows. `AttemptOptions.native_session` tells the indexer that its reads may
  restore `native_map_valid`.
- Schema component 4 and a separate cache label replace component 3; explicit schema-2/3 directories are refused
  before SQLite. Path budgets are unchanged; fixed native metadata adds at most 272 KiB at the ingress limits.
