# Architecture

This document owns provemap's components and contracts; a behaviour change updates it in the same pull request. The
change in force is [0003](changes/0003-redesign/status.md). T-SQL text below that is marked *not built* is design; no
product code has it.

## 1. Overview

```text
file save ─► watcher (hint) ─► stat sweep + BLAKE3 ─► parse (bounded) ─► extract facts ─► resolve ─► commit
                                                                                              │
                                     one SQLite write transaction: facts + edges + graph_version+1
                                                                                              │
MCP tool call ─► read transaction: read (db_epoch, graph_version) ─► query ─► a text answer (§14)
```

## 2. Process model

- One executable, `provemap.exe`, with subcommands:
  - `serve [--root <dir>]`: MCP server on stdio.
  - `index [--root <dir>] [--full]`: build or update the graph and exit.
  - `status [--root <dir>]`: print the status object as JSON.
  - `explore <query> [--view <view>] [--changed <paths>...] [--root <dir>]`: answer from the graph in plain text (§8, §14).
  - `hook <event> [--root <dir>]`: host hook entry points (§9).
  - `host-config codex`: print the Codex configuration snippet (never writes host files).
  - `settings-schema`: print the editor schema of the settings file without opening a repository (§8).
- A development-only binary, `provemap-eval`, runs oracle comparisons, the differential test and latency
  measurements. It is not shipped and is not a product crate.
- For local indexing investigation, build `provemap` with `--features index-diagnostics` and run `index` or `serve`
  with `PROVEMAP_INDEX_DIAGNOSTICS=1`. A bounded queue feeds schema-1 JSON records prefixed with
  `provemap-index-diagnostic ` to a separate stderr writer. A complete capture ends with `trace_end` and zero
  `dropped_records`. A stalled or closed sink can leave an incomplete capture. A CLI failure uses the same writer for
  fixed or sanitized human-readable messages, outside the structured records. Times use monotonic nanoseconds within a
  process, with Unix nanoseconds for joining external observations. A native `watch_ready` records successful recursive
  root registration and a completed watcher pass. A batch's first and last accepted callbacks describe its admitted
  work collectively. A diagnostic
  driver may supply up to eight unique root-relative paths in a JSON array through `PROVEMAP_INDEX_DIAGNOSTICS_PATHS`.
  The watcher compares these with admitted single-path notifications and records only array positions and callback
  times. A report omits matching callback times when that batch observed a watcher loss. A commit record
  names the graph version only when the SQLite commit advanced it. A checkpoint runs separately, and an MCP query
  records the version and epoch of its own read snapshot. Its parent handler record carries a numeric JSON-RPC
  request ID when it fits in an unsigned 32-bit integer.
- Phase times can nest. Extraction dispatch ends when the pool starts the submitted closure. The batch spans pool
  dispatch and extraction, and the worker time sums per-file work across threads. Checkout and corpus paths, source,
  names, and query text are excluded from the records.
  Transaction row changes are SQLite connection `total_changes` deltas. Database pages are logical inventory at
  sampling time, while checkpoint frames are the existing restart operation's reported WAL totals. Result comparison
  covers retained sites and reports sites whose source facts were replaced separately. The comparison queries, page
  samples, clock reads and trace output add overhead. Use a separate run with tracing disabled to measure total cost.
- **Root resolution:** `--root` if given (it need not contain `.git`); otherwise the nearest ancestor of the working
  directory that contains `.git` (a directory, or a file for worktrees), and without one provemap refuses to start.
  Hooks without `--root` use the `cwd` field of their stdin JSON the same way. Claude Code passes
  `--root ${CLAUDE_PROJECT_DIR}` to both `serve` and `hook`. A root that is a drive root or the user's profile
  directory is always refused.
- **Data directory:** `%LOCALAPPDATA%\provemap\repos\<repo-id>\<engine-id>\` holds `graph.db` (with its WAL files),
  `writer.lock`, the owner record `owner.record` and, while a damaged database is replaced, `graph.db.reset`.
  `<repo-id>` is the first 16 hex digits of BLAKE3 over the canonical root path (case-folded on
  Windows); `<engine-id>` is the first 16 hex digits of BLAKE3 over the schema version, the language detector's version
  (`detector`), the extractor and resolver version of every language extractor the build contains
  (`extractor.<name>`, `resolver.<name>`) and the effective value of every graph-content limit (the detector's
  `graph.detect.head_bytes` among them) (`COMPONENTS` in `data_dir.rs`, one `name=value` line each), whether or not a run
  uses them; a version is raised by hand whenever the output for the same bytes changes, and a test fails when it
  is not (§11). Processes of the same build share one graph per root; different builds never rebuild each other's graph.
  Separate worktrees are separate roots. Graph data is never tracked by git (spec B10), so the product opens it only
  through the placed constructors (`Writer::open_placed`, `Reader::open_placed`); the low-level `Writer::open`,
  `Reader::open` and `Lease::try_acquire` use the path they are given and enforce nothing.
  - **Refusals (default mode):** a data location that equals, contains or lies inside the analysed root
    (`inside_root`); that holds or lies below a `.git` entry (`in_git_worktree`) or is itself a repository directory
    (`HEAD`, `objects` and `refs`; `repository_dir`); or that cannot be decided (`undecidable`: a relative, UNC or
    device path, a reparse point or cloud placeholder on the path, an unreadable ancestor, a path that changed, a file
    system that gives no full file id). A probe error is never read as "absent". Nothing is created before every
    check has passed, and a refusal leaves the file system as it was.
  - **Pin:** the deepest existing directory of the data path is opened as a handle without delete sharing and
    verified (a directory, no reparse point, final path equal to the requested one); while it lives, that directory and
    every ancestor cannot be renamed or deleted. The missing directories are created one by one with a call relative to
    the parent's pin, so a directory provemap makes is never found again by path before it is held. The writer and
    the reader keep the pin of the engine directory until they are dropped (after the SQLite connection).
  - **Initialization:** `<base>\provemap` (first file `.gitignore`, `*`) and the engine directory (first file
    `owner.record`) are created held exclusively; the first file is written complete, the exclusive handle is closed
    and the directory is reopened shared and must have the same full file identity (volume serial number and 128-bit
    file id), else it is not adopted. Anyone who meets a directory held by a creator, at its first pin or at any later
    step, waits up to one deadline per attempt (`INIT_WINDOW`, 2 s) and then refuses with `init_incomplete`. There is no
    age or clock rule and no lock file. An existing external base, `repos` or `<repo-id>` is used as found.
  - **Owner record and admission:** `owner.record` is exactly `provemap-data-owner\nversion=1\nrepo-id=<16 hex>\nengine-id=<16 hex>\n`
    for this root and engine. An engine directory is admitted only when that file is present and byte-identical and
    every entry is a regular file named (ASCII-case-insensitively) `owner.record`, `writer.lock`, `graph.db`,
    `graph.db-wal`, `graph.db-shm`, `graph.db-journal` or `graph.db.reset`; anything else (`not_owned`,
    `foreign_entry`) is refused and left untouched. A corrupt database in an admitted directory is reset as §5 says.
  - **Reader:** a placed reader creates no directory, record, lock or database; it answers `not_created` where a writer
    would have created one. SQLite itself may add `graph.db-shm` and `graph.db-wal` while it reads.
  - **Limits:** the pin does not stop another process from adding or removing files inside the engine directory
    (foreign files added later are never touched), from creating `.git` around the location later, or a hostile process of
    the same user from replacing `graph.db` after admission.
  - **In-repository mode** (`Placement::InRepository`; spec B10(b)): `<root>\.provemap\<engine-id>`, used only when the
    launcher enables it for a root with `--in-repository`. While `GIT_DIR`, `GIT_WORK_TREE` or `GIT_INDEX_FILE` is set, even empty, every writer and every
    placed reader refuses (`env_git`). The root is checked and pinned like a default-mode data path (form, top-down probe
    of every existing component, pin, probe again). An existing `.provemap` that is a reparse point, a placeholder or not a
    directory is refused (`foreign_entry`); otherwise it is admitted as found, **without reading the git index again**
    (a `git add -f` made later is not noticed: a documented limit). A missing `.provemap` is created only by a writer,
    and only after the git index has been read and proven well formed: through the confined reader as `.git/index`, or,
    when `.git` is a file `gitdir: <path>` (a linked worktree, a submodule; read as git reads it: the exact prefix, only the line ending removed, every other byte part of the path), as the file `index` of that git directory
    after the same checks as a data path (local absolute path, or relative to the root with only leading `..`
    components; top-down refusal of every reparse point and placeholder; pin; probe again; §3's exception). An index that
    is absent, locked, over 64 MiB, of another format or not provably well formed makes the answer unknown
    (`index_unknown`); an index that tracks a path whose first component is `.provemap` under Windows rules (any ASCII
    case, trailing dots and spaces, an alternate data stream `.provemap:x`, the 8.3 alias `PROVEM~<digits>`, `/` or `\`
    as separator) refuses (`index_tracked`). Only then is `.provemap` created, exclusively, with `.gitignore` (`*`) as
    its first file (the hand-over of a new directory is as in default mode), and the engine directory inside it.
    `.provemap` holds only that `.gitignore` (bytes exactly `*\n`) and engine directories, a name being the sixteen
    lowercase hex digits of an engine id. Every engine directory there, ours or another build's, must pass the admission
    above with the current repo-id and **its own name** as engine id, before our directory is created; a sibling that is
    empty, unlabelled, labelled for another root or engine, holds a foreign entry (a nested repository included) or is
    not a plain hex-named directory refuses the whole open (`not_owned`, `foreign_entry`). A sibling is only looked at:
    never opened, reset, repaired or deleted. A reader never creates `.provemap` and answers `not_created`.
    Git index reader (`git_index`): version 2, 3 or 4, SHA-1 names, at most 64 MiB and 4,000,000 entries, a trailing
    SHA-1 checksum (checked first), every entry's mode, flags, extended flags, name length, padding, path legality
    (no empty component, `.`, `..`, `.git` or `git~<digits>` under Windows rules) and strictly increasing order
    (name bytes, then stage) checked, optional extensions (signature starting with `A`–`Z`) skipped, any other
    extension (split index `link`, sparse index `sdir`) unknown. Its work is linear in the file: a name is rebuilt in one
    buffer and facts about its components sit on stacks that a cut truncates. The SHA-1 is written in safe Rust, with no
    dependency, and only checks git's own checksum. Discovery (§3) also takes an all-zero trailer, which git writes
    under `index.skipHash` and `feature.manyFiles`, as git does; creating `.provemap` refuses it.
- **db_epoch:** a random 64-bit identifier created with each database. Versions and `min_version` are
  meaningful only within one `db_epoch`.
- **Writer lease:** the first `serve` or `index` process that takes an exclusive lock (fs4) on `writer.lock` becomes
  the writer and runs the watcher and indexer. Other processes open the database read-only and retry the lease every
  2 s. The OS releases the lock when the writer exits; there are no stale lock files and no named pipes.
- **`index` with a live writer:** `index` waits up to 10 s for the lease, then exits with code 3 and prints the
  writer's status.
- **First run:** with no graph yet, the writer starts a full build; until the first commit, tools answer with
  `graph_version: 0` and `index_state: "building"`.

## 3. Pipeline

1. **Discover:** walk the root honouring the root's `.gitignore` files and `.git/info/exclude` (crate `ignore` with
   parent-directory and global ignore files off) and the built-in ignore list (`.git`, `.provemap`, `node_modules`).
   No other name is skipped inside a git work tree, so `src/bin` is indexed. A root is inside a work tree when it holds
   `.git` itself (a directory, or the file of a linked worktree or submodule, whose `info/exclude` is not read); a
   root below a work tree's top counts as outside. Outside a work tree a build directory is also skipped, on evidence
   only: `target` beside a `Cargo.toml`, `obj` and `bin` beside a `.csproj`, `.fsproj` or `.vbproj` (files: a directory
   of such a name is no evidence). The walk and the
   check of a single path apply the same rule, and the evidence is an input: a file that is evidence appearing, going
   or being renamed triggers a full sweep. `.provemap` is the in-repository data directory (spec B10): it and every
   spelling Windows resolves to it (an alternate data stream such as `.provemap:x`, trailing dots and spaces, any ASCII case,
   the 8.3 alias `PROVEM~<digits>`) are skipped silently at every depth, before any link or placeholder rule, and are
   never scanned for ambient modules, so nothing inside it is indexed or read, whatever it holds. Skip nested git repositories and worktrees inside the root, files above the size
   cap, binary files (a NUL byte in the first 8 KiB), and cloud placeholders (decided from the enumeration attributes
   `RECALL_ON_OPEN`, `RECALL_ON_DATA_ACCESS` and `OFFLINE` before any open, so nothing is downloaded). An edit to a
   `.gitignore` triggers a full sweep.
   - Tracked files: git ignores nothing it tracks, so in a work tree a file that the index holds (any stage; a symbolic link's entry too,
     which may be checked out as a plain file; not a submodule's) is admitted although an ignore rule matches it. An
     ignored directory is entered only when the index holds a file below it, and there only tracked files and the
     directories that hold them are admitted; the built-in names, nested repositories and the refusals of §10 stay out
     whatever the index says. A path of the index is only compared with a path the walk or a caller already has (in any
     case on Windows); none of them is ever opened because the index names it. The index is read through the confined
     reader (`.git/index`, or for a `.git` file the file `index` of its git directory, below), at most once per walk and
     only when a rule ignores something, with `git_index`'s checks and limits (§2); all tracked names together are at most
     64 MiB. A missing index tracks nothing. One that cannot be read or parsed (split or sparse index, SHA-256
     repository, over 64 MiB, a link or placeholder on its path, a transient read error; on other
     systems than Windows, the index behind a `.git` file) tracks nothing either: the rules alone admit, nothing fails,
     and the sweep records why (`walk_inputs` `tracked_unknown`, `store::tracked_unknown`), which `status` reports as
     `tracked_files`; no answer may then call itself complete. The index is an input without events of its own
     (`git add -f`, `git rm --cached`, a checkout): the periodic sweep reads it, so the graph follows within one sweep
     period (10 s, §4), and an update by path already applies it to the paths it names. An index that changes without
     changing which ignored files are tracked changes nothing in the graph. While the index of a linked worktree is
     read, its git directory is held without delete sharing, so `git worktree remove` can fail for that moment.
   - Languages: a file's language is the partition that owns it (`.rs` and `Cargo.toml` `rust`; `.ts`, `.mts`, `.cts`, `.tsx`, the
     JSON files of the TypeScript rules and `.gitignore` `typescript`; `.js`, `.jsx`, `.mjs`, `.cjs` `javascript`, Tier 1 (§7)); every other file gets the language the detector
     (`src/detect.rs`) decides from its path and the first 4 KiB of its decoded text: an exact file name, then a shebang, then the
     longest extension with the heuristics of GitHub Linguist's data (pinned in `data/linguist/PIN.toml`), `unknown` when they leave
     more than one language (`X.RS` and `A.TS` are `unknown`, never `rust` or `typescript`). `.sql` is `sql` unless the head says
     T-SQL or PL/SQL (Linguist's group for `.sql` ends in SQL); who owns `.sql` is decided when a T-SQL member exists. Resolution inputs: `Cargo.toml`, `tsconfig*.json`, `jsconfig*.json` and the files their
     `extends` reach inside the root (any `.json` that is a JSON object of at most 64 KiB; a config that extends a file not
     held so makes its files' specifiers `parse_error`), `package.json` (of each JSON file, only the fields resolution
     reads are stored, never its text: §10, "Not quoted"), and `.gitignore` (its text when at most
     64 KiB), which tells whether a config or module the index lacks may exist; for the same purpose each version
     records in `meta` the paths the walk skipped that resolution may probe (resolution inputs, TypeScript/JavaScript
     sources, and the linked, placeholder and nested-repository directories it did not enter), the ambient module names
     declared in what the walk did not read (each `node_modules` directory in the root or above it, other ignored
     TypeScript files and directories, nested repositories, links; §7), and the text of `.git/info/exclude` (when at most 64 KiB; a sweep re-reads it). Markdown uses the same detector on the same decoded buffer.
     Fixed Rust and TypeScript owners take precedence. A potential Markdown path (including ambiguous `.md`
     and `.scd`) reserves routing only. Only a `markdown` detection produces Markdown facts. Reclassification
     replaces the facts in one transaction. Other files are indexed as paths with the detector label.
   - Encoding: UTF-8 (a BOM is removed and recorded); UTF-16 with BOM is transcoded to UTF-8 first; anything else is
     skipped as `unsupported_encoding`. Spans are byte offsets in the BOM-less UTF-8 text; `files` records the source encoding.
   - Roles: every file has one of `code`, `document`, `test`, `fixture`, `generated` or `data`, from one table
     (`src/role.rs`). A file no extractor reads as code or a document (configuration, a key, an unread language) is
     `data` wherever it is. For the others, in this order: a fixture directory, then a generated directory, file-name
     pattern or header in the leading comments, then `document`, then a test directory or file-name pattern, else
     `code`. The spans of Rust `#[cfg(test)]` items (a module, or a whole file by inner attribute) are stored with the
     file, and a definition inside one has the role `test`; an out-of-line `#[cfg(test)] mod x;` marks only the
     declaration. A `cfg(test)` listed in a `cfg_attr` marks nothing: the item is there in a build without tests
     whenever that condition fails. The role is stored, not computed at answer time: a header needs the content and `cfg(test)` is kept
     nowhere else.
2. **Read once:** each file is read once into a buffer; its BLAKE3, parse and stored facts all come from that buffer.
   Files named by watcher events are always hashed; periodic sweeps use a `(size, mtime)` prefilter against the file's `files` row (a file the writer last read as binary has no row: it is compared with that read, which the writer keeps in memory only, so a new writer reads it once), then BLAKE3; the sweep after a `HEAD` change hashes every file. A file read and found unchanged under another size or mtime has its row given those of that read, from the handle whose bytes were hashed; no fact changes, so this moves no `graph_version`, and a row with a failed input keeps its own. The
   content hash is the truth. When a file with several hard links is read under one name, its other names inside the
   root are read too; a change made only through a name that no event or walk reaches (outside the root, or ignored:
   §4 drops events for ignored paths) is found when an admitted name's size or mtime changes, or by a sweep that hashes every file.
3. **Parse** with the limits in §10: tree-sitter for Rust, TypeScript/TSX and the Tier 1 languages Go, Java, JavaScript and Python (§7); comrak for Markdown. T-SQL is not parsed (not built).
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
`commondir` files, and, in in-repository mode when the data directory is created (§2), the file `index` of that
git directory (size-capped at 64 MiB, parsed by `git_index`, and only through a `.git` file in the root). Discovery
reads that same file, by the same code, to learn what a linked worktree or submodule tracks (step 1; owner's decision,
2026-12-24). The other exception is read-only and serves §7's ambient modules (owner's decision, 2026-12-06):
for each ancestor directory of the root, provemap looks at the directory entry of `<ancestor>/node_modules`; when it
is a directory and not a reparse point or placeholder, that directory is opened as a confined root of its own (local
absolute paths only, the §10 checks applied inside it) and scanned exactly like a `node_modules` inside the root
(same lexer, same bounds; a link inside it is read where it points only when that lies inside the same
`node_modules`); a link or placeholder, or one that cannot be read, makes its names unknown. The ancestor directories
and their `node_modules` are also watched (§4). Nothing is written, and nothing else outside the root is read. A link
inside the root is read where it points, from its own reparse data and without following it, only to decide whether
that target lies inside the root.

### Identity

- A **symbol key** is `(path, kind, qualified name, ordinal)`, where ordinal numbers definitions that share path, kind
  and qualified name in source order. Spans, signatures, visibility and attributes are not identity. A key is valid
  for the `(db_epoch, graph_version)` that returned it; reordering same-named definitions changes ordinals.
- Each symbol stores its **name span** (the identifier token) and its **item span**. Oracle comparisons use name spans.
  A Rust file module's name span is the name in its `mod x;` declaration; a crate root has no name token, so its name
  span is the empty span at the start of its root file (owner decision 2026-12-04). Likewise a TypeScript module target (of a namespace
  import, `import x = require(…)`, `export * as ns` or a JSON module) is the empty span at the start of its file.
- A **reference site** is `(path, start byte, end byte, site kind)`. Document sites cover the complete
  delimited use. A document file target uses the symbol-key carrier with kind `@file` and qualified name
  equal to its path, an anchor uses `@anchor` and its exact public fragment, and a physical line uses `@line`,
  its path and a positive one-based line in the ordinal. File and anchor ordinals are zero. These keys do not
  manufacture code definitions. The store checks targets on write and again when their files change.

### Invalidation

On a commit the set of reference sites to re-resolve is the union of:

1. all sites in changed, added or deleted files;
2. sites anywhere whose looked-up name, or any segment of its qualified form, equals the last name segment of a symbol
   key that was added or removed, or whose visibility, kind, attributes, signature, `cfg` conditions or parent changed
   (the kind, qualified name and ordinal of its containing item: an impl item's key is named by its self type, so moving
   it to another impl block of that type, inherent or of another trait, changes only its parent; a Rust use binding's
   signature is its target path, so a re-pointed `use` or re-export counts; a Rust `macro_rules!` definition's signature
   lists the `mod x;` declarations before it in its file, by qualified name, so moving it past one, or reordering them
   around it, changes it). A TypeScript signature or `super:` attribute that holds a byte offset into its file is compared by
   the declaration the offset names (kind, qualified name, ordinal, and how many declarations of that name the file has),
   not by the offset: an edit that only moves definitions changes none of them, and a name that comes to bind another
   declaration does. A change that no other file and no other declaration can see is left out of this rule and of rule 3,
   and reaches its own file by rule 1: in TypeScript, a local, a parameter, a type parameter or a function inside a
   function that is neither exported, global nor a member and that no signature or `super:` attribute of its file names,
   and an import whose only change is what a narrowing beside it may call;
3. sites in modules that import a module whose **export bindings** (exported name → target key) changed, followed
   transitively through re-exports (TypeScript `export *` and `export { … } from`, Rust `pub use`). For Rust, a changed glob import,
   item-level macro marker (except the per-name markers of code past the depth bound, which rule 2 reaches by name; one
   with a glob reaches every site), or `use` whose target is or may be a module, crate, package or enum (its last segment is
   `self`, `super` or `crate`, names nothing in the graph, or names such a symbol or another binding) reaches every
   site (shortcut: a precise spread missed module aliases, package-name roots and `super::super` globs); any other
   change reaches sites by the names that renaming imports, type aliases, generic bounds, impls and field types give
   the changed names. TypeScript reaches every site when a file is added or removed, or becomes readable or unreadable;
   when a changed symbol is global, an ambient module, a reference or a config, or a file that changes or that the rule
   reaches declares something global or an ambient module; when an interface or a namespace comes or goes whose name a
   class or interface has in a file with a global declaration; and when a re-export, a namespace or an enum changes in a
   graph with a `declare module`. Otherwise it reaches every site of the files that take a changed name through an import
   or a re-export, as module resolution finds them (relative specifiers, `paths`, `baseUrl`, package self-names,
   `imports`): a file whose declarations were only added or removed changes their top-level names, and any other change
   may change every name; `export *` passes names on (never `default`), `export … from` passes the names it lists, and an
   import passes every name on when a symbol of its file that another file can read looks its binding up. A narrowed
   receiver's member is read from every type that extends the receiver's, whoever imports it, so the member names of the
   classes and interfaces with heritage in a file that may have changed in any name, or whose heritage changed, are
   rule-2 names too; a file with an `import X = a.b` into such a member is reached as well;
4. every site of a language when one of its resolution inputs changes (`Cargo.toml`; `tsconfig*.json` and the files
   their `extends` reach; `package.json`): an input is added or removed, or one of its symbols changes. Those symbols hold
   all that resolution reads of it (an input that cannot be read or is too large to hold has none), so an edit that
   leaves them as they were, such as a `package.json` description or a `Cargo.toml` comment, reaches nothing by this rule;
5. sites whose looked-up path refers to a file that was added, removed or renamed (TypeScript relative imports,
   Rust `mod x;`, Markdown links and paths), sites whose `#anchor` points into a document whose anchor set changed, and
   `path:line` sites into a file whose line count changed. For Rust, any `.rs` file added or removed (renames included),
   any file addition or removal that exactly matches a stored module path, any changed `mod` declaration or any changed
   module file `#![cfg]` reaches every Rust site (shortcut). The module-path check uses the spelling the Rust resolver reads.
   Its file events also reach Rust path mentions in Markdown. For TypeScript, any file added or removed reaches every site
   (shortcut: rule 5 at its widest);
6. sites whose edge or candidate set targets a symbol key defined in a changed file (for Rust also a `macro_rules!`
   definition's order among same-name definitions between two `mod x;` declarations, which no row holds: it decides
   only which definition is picked and whether others are shadowed, never whether one is picked, so the edge always
   stores the pick, in the changed file; an edge stored with a count and no targets never depends on this rule).

The differential test (§11) is the proof that this set is sufficient; a mutation test shows each rule is needed. If the
test fails, the rule is widened, never the test.

- **Per partition (mixed indexing).** When the indexer has several extractors (`index::Dispatch`: one per partition, the
  language id of §5), each rule is evaluated for each partition on its own inputs. Fixed owners are ordered by name, followed by Markdown. Within code partitions, a changed symbol or file feeds its owner's rules 3 and 5, with the exceptions below. A resolution input (rule 4)
  reaches the sites of its owner, and the sites rules 1 to 6 load are read with the partition's `language` predicate
  (rule 2 matches names among its own sites only). The owner of a deleted or renamed path is the one that owned it
  before. A file added or removed by discovery (an ignore edit that admits or drops a `.rs` file) reaches the owner of
  that file by rule 5 as an add or a remove does; ignore files themselves are TypeScript inputs, so an edit that changes
  no file's admission reaches only TypeScript. A file that no partition owns is a file event for every partition (a path-only file may be what a module specifier names); a file another partition owns is ordinarily sent only to its owner. **Proof view.** A resolver whose proofs read which paths exist (TypeScript's `IndexFs`: exact paths for `extends` and extension probing, file versus directory, the directories above files, spelling and case) treats every path that another partition owns as unknown: it may exist, and is never read as present or absent. `owner(path)` is a pure function of the path, so the rule holds for a path the index lacks as well as for one it holds; such files are left out of the view's file and directory sets, a directory known only through them is not known, and on Windows a spelling that differs only in case is unknown too. Every consumer of the view reads unknown as no proof (`cfg_unknown`, an unread config), so the rule cannot create a `resolved` relation. A file of another language therefore cannot change a TypeScript answer by being added, removed, renamed or edited, and its events reach only its owner, with one exception: a path another member owns that a member's proofs read as an ordinary file, and whose changes reach it, is *shared* (`Extractor::shares(path)`, default false; true for TypeScript on every path the detector gives JavaScript, which the `javascript` member owns: the four extensions `.js`, `.jsx`, `.mjs`, `.cjs` in any case, and `.es6`, `.jsm` and the like, so that an import of one stays as it was before the transition). `shares(p)` implies that another member owns `p` (a test). A shared path is not foreign to the member (the `Foreign` predicate of its proof view), and `partition_scope` keeps for a member the changed symbols and files of the paths it owns or shares, so `Dispatch::importers`, `Dispatch::path_dependents`, the update loop and the rule-2 name set reach TypeScript from a changed JavaScript file as they did when TypeScript owned it (the invalidator mutation test switches this off and must fail a seed). In a graph of TypeScript alone every file no TypeScript rule owns is path-only and stays visible, so its answers do not change. The Rust resolver checks the presence of paths named by Rust `mod` declarations. A `#[path]` can name a file of any owner or extension, so rule 5 checks these file events even for paths that partition scoping would otherwise omit. Rust still reads only Rust symbol facts. A change of `.git/info/exclude` text reaches every partition. Rule 6 also reaches document sites from their stored targets. What the O-5 gate (§13) withdraws stays engine-wide: a failed
  input of any partition makes every edge of every partition `input_pending`. A report counts the re-resolved sites
  by partition (`resolved_by_partition`; the counts sum to `resolved`), including attempts that produce no edge.
  Document rules also reach sites by changed names and paths across partitions. They check both relative and
  root spellings, top-level directory appearance, anchor and line changes, and Rust crate/module context including
  symbol-free file additions and removals. Code partitions still treat potential foreign paths conservatively. The set of partitions, each with its tier, is recorded in `meta.partitions`, in the transaction that publishes the first version; an indexer with another set or another tier
  refuses the graph (`Invalid`), and so does one that finds the graph published (version above 0) without the record (`Corrupt`: a lost
  record is not an initial state, so nothing is stamped on it, for the same writer as for another; `apply` reads the record inside the
  publishing transaction, so a loss during an attempt is refused there and rolled back). On its first attempt an indexer also checks the stored rows against the stored set (§5) and refuses a graph they contradict. A refusal
  preserves the graph facts, `graph_version`, `db_epoch` and every `meta` row (apart from a record the fault itself removed); the unversioned
  scheduled work in `queue` is not covered by that: an earlier attempt's registration remains, and so does this attempt's when the refusal
  comes inside its publishing transaction, because the registration precedes extraction (`index.rs`, `attempt`).

**Initial full scan.** The fixed built-in dispatch can select every site in a single read after writing the new facts
into the transaction. This requires a normal full scan with default invalidation, enumeration and extraction controls,
no pending or failed work, and a healthy database the current writer opened by creating its schema under the lease.
The publishing transaction must still find version zero, no partition record and no graph rows before writing facts.
Every resulting site then belongs to a file this attempt changed. Rule 1 selects all of them, and the other rules only
select subsets of that same set. The common site-key map, resolver, edge validation and publication apply in both paths.
A retry, a recovered database, a custom dispatch or a scan that lacks the initial conditions uses ordinary invalidation.

**Development knobs (tests only).** `Indexer.enumeration` (`Sorted`, the default, or `Reversed`) sets the order in which a sweep takes the discovered entries, and `Indexer.workers` (`None`, the default pool, `Some(1)`, the calling thread, or `Some(n)`, a temporary pool of n threads) the number of extraction threads. They are not product settings and no command or protocol reaches them. The graph must not depend on either: the conformance test B5 rebuilds one tree under all four settings and requires identical dumps (spec B5).

## 4. Change detection

- `notify` (ReadDirectoryChangesW on Windows) with provemap's own debounce. Events are hints only. An event that
  reports a read is dropped (inotify reports every open, the indexer's own included, and a sweep opens the root, so
  acting on one would sweep without end); a close after writing is kept. An event for the
  data directory `.provemap` (any spelling, any depth, §3) is dropped first, so the engine's own writes into it never start
  an update (the recursive watch still receives them; dropping them is the whole cost), and events for
  ignored paths are dropped before they arm the timer, except under `node_modules` (outside its dot-entries such as
  `.cache`; `.pnpm` counts), for a name that is build evidence outside a work tree (§3: an update then sweeps), and for
  an ignored TypeScript file or an ignored directory created, deleted or renamed:
  such an event, an overflow, or an update that names a link that matters, an entry the last sweep recorded or a
  TypeScript or JavaScript file it skips (too large, say), makes the next commit a sweep that reads the packages and other unread entries again (§7).
  An event for a path below the root that §10 refuses (a reserved name, a trailing dot, a name that is not UTF-8) makes
  such a sweep too: no update can name the path, but a full build lists it as skipped. Not under `.git` or a
  `node_modules` package cache, and inside an ignored directory only for a TypeScript file name; for these exclusions
  and the data directory's, a `\` that Linux takes as part of a name separates, as it does on Windows.
- On a removal hint for an ordinary indexed file or a directory with indexed descendants, the watcher asks for a
  package refresh and stat sweep after debounce. It checks the stored path before any probe of the disappearing
  entry. A busy lookup schedules the same conservative sweep. Only successful discovery can establish absence.
  Other hints, excluded paths, aliases and rule paths retain their classification.
- A save through a rename reports its target as removed, so the hint for an indexed **file** is decided when the
  pending work is taken, not when it arrives. If an ordinary file is then there under exactly that name, read through
  the root like any path, it is a path update under the same rules as any other. Anything else (not there, a
  directory, a link, a refused or unreadable entry, another spelling of the name) keeps the sweep and package refresh:
  one not back at the 50 ms wait holds the pending work until the 300 ms wait, unless a later event brings a new
  decision. More than 8 removed files (the few paths of the quick wait) keep the sweep and package refresh as well:
  one sweep reads a tree faster than it updates that many paths. The hint itself never removes a file from the graph.
- Ancestors (§3): each ancestor directory of the root is watched non-recursively, so a `node_modules` appearing or
  going there sweeps, and each existing ancestor `node_modules` is watched recursively; the set is re-synced before
  every sweep. A change below one sweeps (outside its package cache and any `.provemap`), also when the root itself
  lies inside it; that one holds the root's own files, so every sweep reads it again. The root or a directory above it renamed or deleted sweeps too. A
  modification of one of them otherwise asks for nothing: it only says that an entry inside changed (Windows may report
  one, depending on the volume, when an entry is created beside the repository), and an entry that matters has an event
  of its own.
  Every sweep also looks for ancestor `node_modules`, so one whose appearance was missed is read within
  the 10 s sweep period; while a recursive watch on one cannot be set, every sweep reads them again, so a change inside
  one is stale for at most 10 s.
- Watch reconciliation checks the backend's live registration and the underlying directory identity, so a
  terminated watch or a same-path directory replacement is registered again. Checked directory components are
  pinned while configuring watches; an unpinnable or refused component stops descendant registration and defers
  discovery until a later safe attempt. Lost root coverage retains a full-hash obligation through BUSY; missing
  ancestor notification coverage retains the package-rescan fallback above.
- Debounce (D-031): commit 50 ms after the last event while at most 8 paths are pending and no sweep or `HEAD` change
  is (nor a removed file found to be gone); otherwise 300 ms after it; and at most 1,000 ms after the first pending
  event.
- A full stat sweep runs at startup, every 10 s, on watcher overflow (`ERROR_NOTIFY_ENUM_DIR`) and when git `HEAD`
  changes. The periodic sweep bounds staleness when the watcher misses an event. A write of the git index is not an
  event of its own (a linked worktree's index is outside the root), so what git tracks (§3) follows at the next sweep.
- `HEAD` is read from the root's `.git/HEAD` and stored with each version. A linked worktree or a submodule, whose
  `.git` is a file, has none: its `gitdir:` file is not followed for `HEAD`.

## 5. Storage and versions

SQLite (rusqlite, bundled) in WAL mode. Logical tables:

| Table | Holds |
|---|---|
| `meta` | `db_epoch`, `graph_version`, commit time, `components` (the identity text of §2: schema, extractor and resolver versions and the effective graph limits), git `HEAD`, the partitions that built the graph (`partitions`: a JSON object from the member names of the indexer's dispatch, or the one extractor's, to their tiers, sorted by name, for example `{"rust":2,"typescript":2}`), the walk's own resolution inputs (`walk_inputs`, per partition: skipped paths and directories resolution may probe, nested repositories, the ambient module names of each unread entry, by root-relative path, an ancestor's `node_modules` as `../node_modules`, `../../node_modules` and so on; one `.git/info/exclude` text, shared; why the git index could not be read, if it could not) |
| `queue` | the writer's pending paths (unversioned; updated without bumping the version). Every attempt also queues `.git/HEAD`, so that one that never finishes leaves it there and the next hashes every file |
| `files` | path, language (never null: the partition that owns the file, else the language the detector decides, else `unknown`), encoding, size, mtime, BLAKE3, parse status, error ranges, folded path, physical line count and packed line ends, role, `cfg(test)` spans |
| `symbols` | symbol key, name span, item span, signature, visibility, attributes, language |
| `sites` | reference sites with looked-up name, qualifier, site kind, language and conditional silence flag |
| `edges` | site → symbol or document key(s) with kind, status, reason, decider |
| `anchors` | Markdown heading anchors and explicit ids |
| `names_fts` | FTS5 trigram index over symbol names, qualified names, heading text and file paths |

- **Schema 8:** `files` holds `role` and `test_spans` (§3).
- **Schema 6:** CRLF, LF and lone CR each end one physical line. A trailing ending adds no extra line.
  Empty text has zero lines. Failed and undecodable inputs cannot prove a line or anchor. A suppressed
  Markdown code site is marked silent and has no edge or targets. A later eligible resolution clears that flag.
  Active sites still require edges. A schema change selects a new engine directory.
- **Language columns:** `files.language` is the file's assigned language and is never null: the id of the partition (one
  extractor's language: `rust`, `typescript`, ...) that owns the file, not the dialect the extractor parsed it as (a
  `Cargo.toml` is `rust`, a `.tsx` file `typescript`), else the detector's label (§3), else `unknown`; a file the
  encoding gate cannot decode is labelled by its path alone. `symbols.language` and `sites.language` hold the partition
  of an owned file only. The store derives the language of a file's symbols and sites from the file's record in the same
  write, and refuses a symbol, site or anchor of a file no partition owns; ownership is fixed by the extractor and never
  configurable. Only Markdown uses detection to confirm ownership. Resolvers never infer a target from a detector label. Edges and their targets stay
  keyed by site.
- **Language status:** `store::language_status(conn)` reads the languages of one snapshot; it is called as
  `reader.read(store::language_status)`, so the answer carries the `db_epoch` and `graph_version` of that read transaction. It
  returns `index_state` (that of `completion`), `partitions` (`meta.partitions`, name to tier) and one row for each language that
  has at least one `files` row, ordered by language id bytes (`unknown` sorts as an id): `{language, kind, tier, files}`, from
  `SELECT language, count(*) FROM files GROUP BY language` in the same transaction. `kind` is Linguist's `type` of the id
  (`programming`, `data`, `markup`, `prose`) from the committed table, `None` for `unknown` and for a member name that is no
  Linguist id. The tier of a row is `meta.partitions[language]` when the language is a member, else 0 when it is an id of
  `detect::LANGUAGES` or `unknown`; any other stored language is `Corrupt`. A missing `meta.partitions` gives no partitions and no rows (no tier is invented)
  **only before the first committed sweep (graph version 0)**; on a published graph (version above 0) a missing record is `Corrupt`,
  never an empty or ready status. Text that is not a JSON object of names to 0, 1 or 2, or that repeats a name (whatever the tiers: the
  text is read key by key), is `Corrupt`. The rows must agree with the set, in the same snapshot: a file whose language is no member has
  no symbols, sites or anchors, and a file whose language is below tier 2 (a non-member is tier 0) has no `resolved` edge, and no `resolved` edge targets a symbol (not a `@file`, `@line` or `@anchor` pseudo target) of a member file below tier 2 (target guard); a contradiction
  (the rows an earlier build left when it stamped a new set on a graph whose record was lost) is `Corrupt` naming the language and the
  rule. The check is one statement driven by `files`, reaching `symbols`, `sites`, `anchors` and `edges` by their primary keys' first column, so no fact
  table is scanned and no index or schema change is needed (a test pins the plan); tier-2 files are not probed. A graph whose members repeat a
  name is refused by the indexer before anything is collected. A graph that is refused is not repaired: recovery is the explicit
  `Writer::rebuild` (new `db_epoch`) followed by a full sweep, by a caller that decides; there is no automatic reset. These refusals are
  semantic and are not the physical corruption of the startup path above: `Writer::open` still runs `quick_check` and the identity check and
  resets only a database SQLite cannot read, and it never evaluates the partition record or the rows. The refusals come from an indexer's
  attempt and from `language_status`; they share the `Corrupt` variant (so `is_corrupt` holds and a `Reader` drops its connection and
  reconnects on its next read) but nothing in the engine resets, rebuilds or deletes a database because of them. Counts describe the persisted snapshot, whatever the disk holds now (§13 O-5: a previously indexed
  file whose read fails keeps its row and label; a new unreadable file has no row); a `building` graph is reported as such with
  the rows committed so far. Files skipped by discovery have no row. The function writes nothing and changes no stored byte or
  engine identity component.
- **`walk_inputs` layout:** `{"skipped": {partition: [paths]}, "packages": {directory: {partition: names|null}}, "exclude": text, "tracked_unknown": text}` (`tracked_unknown` only while the last sweep could not read the git index, §3; no language reads it and it re-resolves nothing). A partition's `skipped` holds the paths its own `walk_input` says it may probe, plus the linked, placeholder and nested-repository entries (every partition probes those). A partition reads its own part through one projection, `store::walk_inputs_for(conn, partition)`, which returns the single-extractor shape (`skipped` as an array, `packages` by directory with that partition's value, `exclude`), so a language's resolution does not depend on whether it runs alone or beside another. A change in one partition's part, or of `exclude`, is a new-inputs event for that partition (§3: `exclude` for every partition).
- **Write protocol:** `BEGIN IMMEDIATE` → replace facts of changed files → re-resolve the invalidated sites →
  `graph_version = graph_version + 1` → `COMMIT`. A failed transaction leaves the previous version intact.
- **Read protocol:** readers open the database read-only (`mode=ro`, `query_only`). Every MCP call runs `BEGIN` →
  read `db_epoch` and `graph_version` → queries → `COMMIT`, so one answer never mixes versions. Read transactions stay
  short; the writer checkpoints (`wal_checkpoint(RESTART)`) when the WAL exceeds 64 MiB.
  A query error or ordinary unwind ends the read transaction. If rollback cannot be confirmed, the reader drops
  the connection before it can be reused; an unwind still propagates to the caller. A later read reconnects.
- **Read your writes:** a call may pass `fresh_paths` (paths the caller just changed) with `wait_ms`; the engine also
  takes a `min_version`, which no command or tool passes. The reader hashes the `fresh_paths` (ignored or skipped files are reported in `skipped` and never waited
  for) and, while any differs from the index or the version is below
  `min_version`, polls with new read transactions until `wait_ms` runs out; it then answers, naming the paths it is still behind
  (§8).
- **Freshness:** an answer compares the files it shows with the disk (§8). `pending` of `status` lists the writer's
  `queue` and the failed inputs, without the `.git/HEAD` entry of the attempt itself: it names no changed file, and while
  it is queued the state is `building`, so a running or unfinished check is never answered as current. A file the watcher has not reported is caught by the next periodic sweep.
- **Identity check:** opening a database, the writer (under its lease, first of all) and a reader compare
  `meta.components` with the build's identity text over a read-only connection, before any write: before a pending reset
  marker is completed, before a read/write connection exists (its close would checkpoint the file's WAL into `graph.db`),
  and before any schema creation or `journal_mode`, `cache_size` or `synchronous` setting. A mismatch of a readable
  database refuses the open with `Invalid` and leaves `graph.db`, its sidecars and the reset marker as found; SQLite may
  still add its own `-wal` and `-shm` files. A database that cannot be read (damaged) or is absent takes the recovery or
  creation path as before. This meets only a database at a path the engine id
  did not choose (a hand-copied or low-level one), since a changed identity names another directory.
- **Derived cache:** the database is rebuildable from the files. A different engine id uses a different directory
  (§2), so no migration exists. Rust resolver version 2 selects a fresh cache because earlier incremental builds could
  retain stale Rust and Markdown edges after an explicit module file appeared or disappeared.
  A corrupt database is deleted and rebuilt with a new `db_epoch`. This reset applies
  only to an engine directory §2 admitted: it holds nothing but `owner.record`, `writer.lock`, `graph.db` with
  its `-wal`, `-shm` and `-journal` files, and the reset marker `graph.db.reset`.

## 6. Edge model

- **Status:** `resolved` (the decider's rule chain proves a unique target), `candidate` (a target set of 1–10 that is
  not proven), `unresolved` (no target, with a reason). More than 10 possible targets is `unresolved` with
  `ambiguous_name` and the count; for TypeScript members matched by name only (`receiver_unknown`) the bound is 6.
- **Decider:** the rule set that decided, for example `rust.path`, `ts.import`, `py.name`, `go.name`, `java.name`, `js.name`, `md.link` (`tsql.name`: not built). Precision is
  reported per decider.
- **Reason codes** (fixed list, extended only with an architecture change): `parse_error`, `receiver_unknown`,
  `ambiguous_name`, `ambiguous_schema`, `no_such_target`, `external`, `dynamic_arg`, `dynamic_sql_literal`,
  `dynamic_sql_variable`, `macro_unexpanded`, `cfg_unknown`, `short_name`, `missing_file`, `missing_anchor`,
  `case_mismatch`, `outside_root`, `line_out_of_range`, `unsupported_encoding`, `not_extracted` (a Markdown `path#Name` into a
  file of a Tier 1 language that has no symbol of that name: the extractor may not have produced it, D-043).
- **Kinds:** `imports`, `calls`, `references`, `type_ref`, `implements`, `extends`; T-SQL (not built: no product code writes them) `proc_call`,
  `table_read`, `table_write` (compared with the catalog together as `table_use`), `view_use`, `function_call`; documents
  `doc_link`, `doc_file`, `doc_symbol`. Containment is a symbol attribute (parent key), not an edge.

## 7. Language rules

- **Code resolvers read only their own partition.** Every code resolver or invalidator statement that reads `symbols`
  names that language (`language = 'rust'`, `language = 'typescript'`); a symbol of another partition is never a target, a
  candidate, a module, a rename step or a reason for a site to re-resolve. The one exception: the TypeScript resolver reads the two
  side inputs the `javascript` partition stores for it, `ambient_module` and `reference` symbols (`jspath`, `jstypes`, `jsspec`), through
  `language IN ('typescript', 'javascript')` in three statements (`ambient()`, the foreign references, `may_augment`), for those two kinds only, to withhold proofs; the
  scan test lists the exception, and no TypeScript edge targets a JavaScript symbol. Its global-name lookup reads `typescript` only, so a
  `.js` `declare module "x"` is not a candidate for a global `x` (owner decision 2026-12-18). Path existence in `files` is
  language-neutral. TypeScript treats a foreign path as unknown (§3, "Proof view"), while a TypeScript-only graph treats a
  `.rs` file as an ordinary path-only file. Rust tests exact path presence for `mod` declarations, including an explicit
  `#[path]` that names a file another partition owns. That file contributes only its presence to Rust resolution.
  Markdown has explicit read access to Rust, TypeScript and Tier 1 (Go, Java, JavaScript, Python) definitions for document
  mentions. A test scans the resolver modules and fails on a statement that names `symbols` or `sites` without the predicate.
  Behavioural tests compare the edges of mixed and single-language graphs, including the TypeScript rules for foreign paths.
- **Mixed indexing dispatches by owner.** `Dispatch` sends extraction and resolution of a path to the member that owns it, a
  resolution input to its owner, `walk_input` to any member, and resets every member's cache. It scans the ancestors of the
  root for `node_modules` when any member asks to (`ancestor_packages`), and each member reads its own part of what the
  scan found (§5). A language with no extractor in the set has no partition: its files are path-only and carry the detector's label.
- **Tiers belong to members.** An extractor reports a tier (`Extractor::tier`, 2 unless it says otherwise); a language's tier in a
  graph is its member's, and 0 when no member has it. A tier-1 member (extracted, never proven) never stores a `resolved`
  edge: before an edge is written the indexer looks up the tier of the owner of the edge's site, and a `resolved` edge from a
  language below tier 2 fails the update (`StoreError::Invalid` naming the path and the tier; the transaction rolls back, nothing is
  downgraded). The same guard rejects a `resolved` edge whose symbol target (not a pseudo target) is owned by a member below tier 2, whatever
  the site's language: a Tier 1 symbol is never proven. The tier is part of `meta.partitions`, so a graph is read only by an indexer with the same members and tiers (§3, §5: a published graph without the record, or with rows that contradict it, is refused, not adopted).
- **Tier 1 languages: Python, Go, Java and JavaScript** (`tier1/`, contract `docs/changes/0002-multilang/tier1-adapter.md`). One adapter runs the grammar's
  pinned `tags.scm` through a tree-sitter query; per language only a `Spec` (grammar commit, query, capture rows, versions) and
  `Rules` (scope names, symbol kinds, qualifiers) differ, and the spec digest is pinned by a test. Facts come from matches with
  `@name` and exactly one `@definition.*` or `@reference.*`; a fact under an ERROR node or with a damaged name is dropped.
  An ERROR or missing node marks its innermost class, function or file scope, and a site in a marked scope has the kind
  suffix `.err` (`calls.call.err`); with no target it is `unresolved parse_error`, not `no_such_target`. Resolution reads only
  its own partition by name and kind: a qualified site with 1 to 10 targets is `candidate` `receiver_unknown`, an unqualified one
  `short_name` (1) or `ambiguous_name` (2 to 10), more than 10 is `unresolved ambiguous_name` with the count, none is
  `no_such_target`; decider `py.name` (`go.name`, `java.name`, `js.name`); never `resolved`. A `constant` or `variable` of the adapter's
  own patterns is a symbol at file level only, and a declaration that already is a function or another constant gives that
  one symbol; what a pinned pattern captures is a symbol wherever it matches. Python files are `.py`,
  `.pyi` and `.pyw`; each name a module-level assignment binds is a `constant`, in an `if`, `try`, `with`, `match` or loop block too and in a
  tuple, list or chained target; a function's locals, a class body's attributes, and the names of a `for`, `with ... as` or augmented
  assignment are none.
  Known to be left out of the definitions, so that a name answer falls back to the lines that hold the name and an outline says
  nothing of them: Go type aliases (`type A = B`); Java annotation types (`@interface`) and the `module` of `module-info.java`;
  Python `type X = …`, a name bound by `:=` and a name a function binds through `global`; JavaScript an anonymous
  `export default` function or class, what is assigned to `module.exports.x`, `exports.x` or `window.x` unless it is a bare
  function or arrow, an assignment that declares nothing and `export * as ns`. The binding of a JavaScript class expression
  is listed as a value, not a class (`constant` for `const`, `variable` for `let` and `var`), which no construction
  targets, and a generator expression or a function in parentheses is a `function` only as the value of a file-level
  declaration: bound by an assignment or an object pair, or inside a function or a block with `const` or `let`, it gives no
  symbol.
  **Go** (tree-sitter-go 0.25.0): functions, methods and types (kind `struct` or `interface` from the type field, else `type`); a method is
  qualified `Recv.M` from its receiver type and has no parent; call sites (identifier or selector field, also in parentheses; qualifier
  from the operand chain) target functions and methods, every `type_identifier` outside a type's own name is a `type_ref.type` site
  (qualifier: the package of a `pkg.T`) targeting types; each name of a package-level `const` (kind `constant`) or `var` (`variable`),
  the blank name apart, is a symbol from the adapter's own patterns; `import` and `package` produce nothing. Files are `.go`.
  **Java** (the owner fork of tree-sitter-java 3.1.0): classes, interfaces and methods, and enums and records from the adapter's own
  patterns, qualified from the package and every enclosing declaration (a method or constructor names what lies inside it too;
  constructors, fields, enum constants and annotation types have no symbol). A type declared in a body (of a method, constructor,
  initializer or lambda) is a definition as well, with its members. A candidate is found by name and kind, not by scope, so a
  local type is one for a site of its name in any body. Calls (`calls.call`, receiver from the invocation's object) target methods, so overloads are one candidate set, `implements`
  sites (`type_list`) target interfaces, a construction is `type_ref.class`, targeting classes and records, and a superclass
  `extends.class`, targeting classes.
  Files are `.java`, `.jav` and `.jsh`. Both sites' spans are the name node.
  **JavaScript** (the owner fork of tree-sitter-javascript v6.1.0, one grammar for `.js`, `.jsx`, `.mjs`, `.cjs`; the detector decides ownership, so
  other extensions it gives JavaScript without content, such as `.es6`, belong to it too, and one it cannot decide without content stays unowned and is counted by its label):
  methods, classes, functions and constants from the pinned patterns (a function or arrow bound by a declarator, an assignment or an object pair is a
  function, and so is the one name of a file-level declaration whose value is a function in any other form, a generator expression or a function
  in parentheses; `constructor` is no symbol, an `export` of an assignment of a literal or call is a constant); a class, function, method, constructor
  and such a binding of a bare function or arrow name what lies inside them; a generator expression or a function in
  parentheses bound by a declarator names nothing, so what lies in it keeps the name it has without the binding.
  The adapter's own patterns add each name a file-level binding of another value declares
  (also inside an object or array pattern): `const` and `using` are `constant`, `let` and `var` `variable`. File level is what the
  TypeScript partition does not mark local: a `const`, `let` or `using` of the file itself (exported too), and a `var` that no function
  or class static block holds, the initializer of a `for` apart. A loop's variable and a catch parameter are no symbol, and no
  `constant` or `variable` is a call or construction target. `calls.call` sites (identifier, or the property of a member call with the receiver chain of identifiers,
  properties, `this` or `super` as qualifier; `require` is no site) target functions and methods; a construction is `type_ref.class`,
  naming the last identifier of its constructor (`new a.B()` names `B` with qualifier `a`; a span of the whole constructor expression) and targeting classes and
  functions. `export default` and `module.exports` give no symbol by themselves. The partition also stores the two side inputs the
  TypeScript resolver reads (`ambient_module` symbols, and `reference` symbols), made by the TypeScript module's functions, for files of the four extensions
  only (as before the transition: a `.es6` file has none); they have no parent. A file whose parse fails stores no facts, so none of them; the failed input
  withdraws every proof of the graph (`input_pending`) until it parses.
  Some invalid declarations produce no parser error. For example, a file-level `const name;` without an initializer can be
  listed as a `constant` without a `not read (unparsed)` warning.
- **Two limits of links to a function, in every form it is written in** (TypeScript, JavaScript and, for the second,
  Python): a construction (`new f()`) takes a function of that name as its target whether or not that function can be
  constructed (an arrow, a generator or an `async` function cannot); and `path` follows a call of a generator into its
  body, although the body runs only when the result is iterated.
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
  - `cfg` is evaluated only for `test` and `debug_assertions` (true) with `not`, `all` and `any`, nested at most 128
    levels (a deeper predicate counts as an unknown condition). A raw identifier in an attribute, or in the name a
    `use` binds over a prelude macro, is its name without `r#`. Items, statements, match arms, enum variants and fields
    under other conditions get `cfg_unknown`, and a `use` or glob import under one is followed but proves nothing. The
    attributes `cfg_attr` lists are not read under a false condition and otherwise as if written alone, except that under
    an unknown one a `path` also leaves the item `cfg_unknown`; its levels count toward the 128, and past them the item
    is unknown and may expand to items. An attribute is no proc macro when it is a tool attribute, a name of the
    compiler's table of built-in attributes (at the pinned toolchain), starts with `rustc`, or is one of the prelude
    macros `bench`, `derive`, `global_allocator` and `test` and no `use` of the file brings that name in (shortcut: a
    `#[macro_use] extern crate` that does is not seen; a glob import that does is an ambiguity error in rustc). Inner
    attributes of a body (a `match`'s too) or a file are read as the outer ones of its item; a module file's `#![cfg]`
    is an `inner_cfg` symbol (a crate root's is on its `crate` symbol), so a link to that module is `cfg_unknown` too.
    `std`, `core`, `alloc`, the prelude and dependencies are `unresolved` with `external`.
  - `Cargo.toml` is indexed as language `cargo` and yields `package` (crate name with `-` as `_`, edition),
    `dependency` and `workspace` (`[workspace.package]` edition) symbols; a file's crate name and edition come from the
    nearest one, an inherited edition from the nearest workspace. A dependency is named by the segment after its table
    (`dependencies`, `dev-dependencies`, `build-dependencies`, at the top, under `workspace` or `target.<platform>`),
    whether a header or a dotted or quoted key writes it: `x.workspace = true` and `x.path = "…"` are dependency `x`.
    Without a readable edition, use paths and
    leading-`::` paths are resolved under both the 2015 and 2018 rules and are `resolved` only when the two agree. Crate
    roots are `src/lib.rs`, `src/main.rs`, `src/bin/*` and the files of `tests`, `examples` and `benches`; module
    paths follow the file layout and `mod` declarations, and a file module's `mod` symbol records the files it may
    load. A file that no crate root reaches yields no `resolved` edge. For the Rust sites that go through the
    pass of the indexer's resolve loop (`index::Pass`), a file's context (its crate root, edition and whether a `mod`
    line above it is under a `cfg`) is computed once in that loop, which writes nothing it is read from, and is dropped
    with it; Markdown's lookups of Rust paths compute it per lookup.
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
  held matches everything), else `.git/info/exclude` does (one not read or past 64 KiB matches everything), or it lies
  below a directory those rules ignore (walked for its tracked files only, §3); rules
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
    decorator or a JSX tag name, which tsc chooses by arguments provemap does not count; a name that finds more than one
    namespace or enum declaration beside another declaration of the name (an enum declared twice, a class with a
    namespace; not for a call, which names what can be called, so `new C()` is the class), or a namespace declaration of its own body that the other bodies of its merge group (the
    bodies of an enclosing namespace of that name, or the `declare global` bodies of the file) declare too (a namespace
    declared in several bodies, whose every body tsc answers: the targets are the declarations of all of them, not the
    first); a name two `export *` barrels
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
    `this.x` when such a class redeclares the member; a lookup past the depth bound, one that passes a scope with an
    `ERROR` or missing node (owner decisions 2026-12-17, F1: error recovery may have dropped or reshaped a declaration
    there, as when an `ERROR` ends in `let`, or swallowed the next statement of the list it is in, as an `ERROR` in an
    arrow function's body does; the marked scopes are the innermost one the node is in, the nearest statement-list scope
    above it (a block, function body or the file) and the function or module scope a `var` of either would hoist to, so
    a sibling scope's error does not reach a lookup that stays out of them, and sites inside the `ERROR` itself are still
    left out; the rule holds for every lookup: lexical sites, the names an `export { x }`, `export = x`, heritage
    clause or `import X = A.B` looks up, and any export of a module whose file scope is marked, which no import,
    `export *` or namespace member proves; every `deep` mark withholds those proofs too, not only the lexical ones: an
    `ERROR`, the depth bound, a parameter shadowing a body's declaration, an opaque merge and a global body; a lookup
    that reads the merged declarations of a namespace, enum or `declare global` group in which any body is marked is
    itself marked; the `declare global` bodies of one file are one scope, so a lookup in one reads every declaration of
    the others, exported or not, before the module's own, as tsc does, and a body in another file is not read; a
    declaration found in a `declare global` body, in the lookup's own body or another, is marked too, as the TypeScript
    library may declare the name as well), or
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
    file it does not read (not indexed, not a JSON object, or past 64 KiB) or has an `extends` cycle (tsc 7.0.2 answers nothing), and for every specifier below a `package.json` in which a field
    that resolution reads itself holds a lone surrogate or nests past 128 levels, and for every specifier that resolves through that
    `package.json`, such as a directory import of its folder (tsc may resolve both); `cfg_unknown` for every bare
    specifier in a file the nearest config does not hold by its patterns (tsc may still hold it through an import or
    pick a config further up), or where a pattern, reference or lower-priority-extension sibling (`a.d.ts` beside
    `a.ts`) leaves tsc's choice open, for one whose path or a compared `files`, `include` or `exclude` entry is not
    ASCII (tsc folds case its own way), and for every specifier in the cases above (an unmodeled option, a config
    that may exist unindexed); `missing_file` for a relative
    specifier that names no indexed file; `case_mismatch` for one that does only in another case of its ASCII
    letters (on Windows: of several paths); `no_such_target` for a name a module does not export (`export default function f` exports only
    `default`) and for declarations without the meaning the site looks for; an explicit re-export that finds nothing
    keeps its own reason; `receiver_unknown` for `x.constructor` and a member no declaration of that name has;
    `ambiguous_name` with count 0 (not counted) for a lookup cut by a bound: past 64 nested (each step of an alias or `export =` chain, a cycle included, counts as one) or 4,096 per site lookups
    (an answer kept for other sites counts the lookups it took), or a name with more than 64 declarations in a scope.
  - **Proof boundary** (owner decision 2026-12-06, D-026): `resolved` holds under the assumptions below, which
    `status` lists (§8). A review finding that holds only when one of them is broken is added here as a limit, not
    handled in code; a finding inside the boundary that tsc 7.0.2 confirms is fixed.
    1. Text that is not syntactically valid TypeScript or JavaScript as tsc 7.0.2's syntactic diagnostics judge it,
       JSDoc included as under `checkJs` (a clause without `from`, TS1005; a merge-conflict marker, TS1185), names no
       module the specifier search above does not find.
- **T-SQL** (**not built**; design for step 5 of change 0003; tree-sitter-mssql, `tree-check`): definitions of procedures, functions, triggers, tables, views and types;
  sites from `EXEC`, `FROM`/`JOIN`, DML targets and function invocations. CTE names, temporary tables and table
  variables are not catalog objects. Unqualified names resolve under `dbo` and are `candidate` (`ambiguous_schema`)
  when several schemas define them; names qualified with another database or server are `unresolved` (`external`).
  Literal dynamic SQL (`EXEC('…')`, `sp_executesql N'…'`) is parsed through `tree-check::dynamic_sql` with its offset
  map and yields `candidate` edges (`dynamic_sql_literal`); SQL that concatenates any non-literal piece is `unresolved`
  (`dynamic_sql_variable`).
- **TypeScript → T-SQL** (**not built**; design; decider `ts.sql`, kinds `proc_call`, `table_read`, `table_write`): a receiver is *proven*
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
  - `<source path>#<Name>` where the path has an indexed source extension (including those of Tier 1 languages; a Tier 1 target
    is at most `candidate`, and a name missing from an indexed Tier 1 file is `unresolved` `not_extracted`, which `drift` does not list);
  - a T-SQL `schema.object` whose schema is `dbo` (no SQL definitions are indexed, so it is `unresolved`
    `no_such_target`; schemas created in indexed T-SQL: not built);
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
  `Supersedes:` lines and fenced examples are deferred.
  The mixed dispatcher (`markdown::mixed`) holds seven partitions: Rust, Go, Java, JavaScript, Python, TypeScript and
  Markdown. The Rust binder resolves crate-qualified document paths from the recognized library root, preserving its
  proof limitations. No SQL definitions are inferred (T-SQL is not built). `markdown::drift` reads the current transaction in document and byte order and returns only the five
  reasons listed in §8. Inactive sites, ambiguity and temporary proof withdrawal do not raise alarms.

## 8. MCP surface

### Product startup and settings (S7)

The binary reads at most 64 KiB of strict UTF-8 JSON from `%USERPROFILE%\.provemap\settings.json`.
`PROVEMAP_HOME` replaces the directory. Only a missing file uses defaults. Select a local absolute directory
outside worktrees and the analysed root. The opener checks the path components, refuses aliases, linked files and
reparse traversal and pins the directories. An optional string `$schema` is editor metadata only. A duplicate,
unknown key, wrong type or invalid limit stops startup before placement. Library and evaluation callers use
defaults. No settings reload occurs during the process.

Run `provemap settings-schema` for the nested editor schema and per-field ranges. Defaults are the maxima.
Numeric minima are 1 except for a 16 MiB worker stack, a 100 ms sweep interval, 4 KiB batch and WAL limits and
160 hook characters. The loader also requires quick ≤ quiet ≤ maximum delay, ambient file count ≤ entry count,
ambient file bytes ≤ total bytes and answer defaults ≤ their maxima (the `answers` group is checked and, until step 3 removes it, used by nothing). Storage reset and placement initialization
share a wait, separate from the answer wait. Zero remains a valid per-request wait.
`graph` controls admission, detection, parsing and language proof limits. All active graph components feed
directory selection and database identity checks. Schema 7 includes the Markdown candidate limit and stores each decoded line end and newline width as one little-endian word. `watch`, `workers`, `storage` and `answers`
reuse the same graph. A returning lease holder marks startup in the store and hashes the tree even for a
previously used configuration. Until a full sweep finishes, readers report building and structural tools
answer `building`. A sweep also records its time and skipped inputs for `status`.
`index --full` rebuilds only the selected graph. An incomplete index returns nonzero with its status.

### Query contract

- rmcp, stdio, protocol revisions 2025-11-25 and 2026-07-28. One tool, `explore`, read-only: it carries
  `readOnlyHint: true` and `anthropic/alwaysLoad`, readers cannot write (§5), and the server has no write path. Its
  description is two facts, and no order: `users` and `impact` already include the text search for the name, and an
  answer says when it is complete.
- **Input:** `query` (1–256 characters), optional `view` (`users`, `impact`, `uses`, `path`, `outline`, `drift`),
  `fresh_paths` (at most 16 paths the caller just changed) and `wait_ms` (0–2,000, default 0: how long to wait for them).
  Any other field is refused.
- **Output:** plain text, one content block, in the form of §14. A tool error is a refusal or a fault: `invalid request`
  or `graph unavailable`. A name that matches nothing, or several definitions, is an answer.
- **CLI:** `provemap explore <query> [--view <view>] [--changed <paths>...]` prints the same text and exits with 0, with 3
  when the name matches several definitions of one group (where the others are of a lower one, a test's or a fixture's,
  or a member beside a free item, they are only noted, `also named`, and the code is 0) and with 4 when nothing matches.
  `provemap status` prints JSON and is no
  tool: `db_epoch`, `graph_version`, `index_state`, `discovery_pending`, `rehash_owed`, `failed_inputs`, git `HEAD`, the
  languages with kind, tier (0 detected only, 1 extracted and never proven, 2 proven) and file count (from
  `store::language_status`, §5, counted by owner partition: JSON and `.gitignore` files count under `typescript`,
  JavaScript files (`.js`, `.jsx`, `.mjs`, `.cjs`) under `javascript` (tier 1), `Cargo.toml` under `rust`), `files`,
  `roles` (file counts by language and role), `tracked_files` when the git index could not be read (§3), edge counts by
  status, parse errors, `pending` and `skipped` (`{count, files[]}`, the latter with reasons: size, binary, placeholder,
  `reparse_point`, encoding, `parse_timeout`, ignored), `last_sweep_age_ms`, `writer`, component versions, the assumptions
  `resolved` rests on (§7), and `ignored_settings`: `answers` when the settings file changes a value of that group,
  which is read and checked and used by nothing until step 3 removes it.
- Server instructions stay under 4,096 characters and state facts only.

**Target forms.** A name is matched against qualified names. A bare name (no `.`, `::` or `:`) is every definition of
that name, exact qualified names first, then by role. A longer name is also matched as a `Type::method` /
`Type.method` ending when nothing declares it as a qualified name. When nothing matches, it is read as `file:name`,
where `file` is a path or its last parts. `()` after a name is taken off. Several matches are listed, definitions
first, and none is chosen; the definitions of the product's code come before those of tests and fixtures, and free
items before members. `path#anchor`, and the path of a file that no definition is named by, are targets of the links of
documents.

An import, use or export binding stands for its definition: the proven target of the reference at the binding's own
name (for `use a::b as c` the path's last segment, for `export default x` the one reference of the statement), and for
`export default` of a declaration the declared item. Never another reference inside the statement. A binding with such
a target stands for it whatever its qualified name. A binding without one stays a binding, listed after the
definitions. It is left out only when the target is a declared qualified name that it does not repeat and it leads
nowhere in the repository: the reference at its own name has no `resolved` or `candidate` edge. A renamed
`use a::{self as b}` has no such reference and never stands for the module; it leads into the repository when the
segment before `self` has such an edge, or is `self`, `super` or `crate`, which carry no reference. Only a recorded
reference with a `resolved` or `candidate` edge counts, so a binding into the repository can still be left out: an alias
into another crate of the same workspace, which the Rust resolver leaves `external`, and `export * as b from` inside
`declare module`, which records no reference. `extern crate self as b` and `export as namespace b` make no binding at
all.

**Locals.** `local`, `generic` and type parameter symbols, parameters that are not constructor parameter properties,
and variables declared in a function or block are stored for the resolvers: they are no search results or target
matches, and an edge that leads only to locals is left out.

**Freshness of an answer.** A link depends on files an answer does not show, so before each answer every file the graph
holds is compared with the one on disk. One walk lists the files the ignore rules admit, and each held file is looked up
by its path, side by side: the listing of a directory can give an old size and write time for a file a writer holds open
or for one with a second hard link. A file whose size and write time are as indexed is taken for unchanged; one that
differs is read and hashed, so a file written again with what it held is no change. The indexer gives the row of such a
file the new size and write time once it has read it (§3): with a server when the watcher reports it, without one at the
next `provemap index`. Until then every answer reads and hashes it again: on the CodeGraph tree with all 2,018 files
written again and not yet indexed, that added 0.25 to 0.29 s to a CLI answer, and after the indexer had seen them the
times were those of a fresh index (measured at `be7a7cf`, Windows 11 Pro 10.0.26300, warm file cache). A file that is gone or holds
something else, and one that an index would take and the graph does not hold (not a link, a placeholder, a binary file
or a file past the size cap), makes the answer `stale`, is named in `changed since indexed` and forbids `complete`; in
`serve` too, where this does not wait for the watcher. Nothing is written. Limits: what is not indexed is not compared
(`node_modules`, ignored files, packages above the root); an edit that keeps size and write time is seen only in a file
the answer itself reads; and a held file is not asked about again by the ignore rules, so one that only a new entry of
`.git/info/exclude` or a change of git's own index hides leaves the answer `current` until the next index (a changed
`.gitignore` is itself a changed file). A file an answer quotes or takes a link from is also compared by its content,
and one that changed gives no stored link. A path of
`fresh_paths` that the graph does not hold as it is when the wait ends is named the same way, and the answer is
`stale`, although no queue names it. The text search
reads every code and document file, from a cache of at most 128 MiB of decoded text in `serve`. Names, paths and source
lines are escaped as in §10, and source follows a line number, so repository text cannot pass for a line of the answer.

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
  decision, 2026-12-04, recorded in `archive/pre-0003:docs/changes/0001-poc/status.md`): files and directories of cloud-synced folders
  such as OneDrive keep a cloud tag after download and are skipped as `reparse_point`, and placeholders not yet
  downloaded as `placeholder`. Cloud-synced folders are not supported (owner decision, 2026-12-06, same record): a
  repository inside one, such as a Desktop or Documents folder that OneDrive backs up, yields an almost empty graph,
  its entries listed as skipped with those reasons.
- **Not quoted:** an answer quotes a file only when an extractor reads it as code or a document (the role table of
  §3: every other file is `data`). Any other file (data,
  configuration, `.env`, a key) may hold credentials and is answered by name and path only: a client's own read rules do
  not bind an MCP server. A `config` symbol's stored data is never answered. A credential written in source code is
  source code and is quoted.
- **Untrusted text:** every repository-derived string in results — paths, names, snippets, branch and `HEAD` text,
  error messages — escapes characters of general categories Cc, Cf, Co, Cn, Zl, Zp and non-ASCII Zs, plus U+3164,
  U+FFA0, U+2800 and variation selectors (U+FE00–FE0F, U+E0100–E01EF), as `\u{…}`. Escaping cannot neutralise
  instructions written in plain language; results frame repository text as data with its path and span, and server
  instructions say so.
- **No network:** the product crates (`provemap-engine`, `provemap`) use no networking APIs — clippy
  `disallowed-types`/`disallowed-methods` forbid `std::net` and `tokio::net`, `deny.toml` bans network client crates
  for them (`reqwest`, `hyper`, `h2`, `ureq`, `attohttpc`, `minreq`, `isahc`, `curl`, `native-tls`, `rustls`,
  `tungstenite`, `quinn`), and a runtime test checks that a `serve` process running the whole tool suite owns no TCP
  or UDP endpoint.

| Limit | Value |
|---|---|
| File size | 4 MiB; larger files are listed as skipped |
| Parsing | size cap above; parse on worker threads with 16 MiB stacks; the Rust and TypeScript extractor walks recurse to a depth bound of 128 (deeper code has no sites and defines nothing). A 10 s wall-clock safety timeout marks a file `parse_timeout` and is reported; corpora used in tests must contain none |
| Worker threads | min(logical cores − 1, 8), at least 1 |
| Writer page cache | 32 MiB (SQLite `cache_size`) on the writer's connection, so a full build's pages mostly stay in memory until its commit; readers keep SQLite's default |
| Read batch | a sweep or update extracts what it has read once that holds 64 MiB of file bytes, so it holds at most that plus one file's bytes; the extracted facts are kept until the commit |
| Answer | 4,000 characters with a view, 12,000 without (a token counted as four); what is cut is said (§14) |
| Indirect users | walked to a depth of 3 |
| Text an answer process keeps | 128 MiB of decoded text; past it a file is read for each answer |
| `wait_ms` / `fresh_paths` | at most 2,000 ms / 16 paths |
| Hook | at most 1,000 characters and 100 ms p95 |
| `tsconfig` `extends` chain | at most 64 configs; a longer one is `parse_error` |
| Ambient-module scan of each unread entry (a `node_modules` in the root or in an ancestor of the root, another ignored directory or file, a nested repository) | at most 1,000,000 entries, 200,000 files read, 1 GiB in total, 32 MiB per file and 30 s (checked after each file too); past any, its ambient module names are unknown |
| Git index read (creating `.provemap`, §2) | at most 64 MiB and 4,000,000 entries; version 2–4; larger, malformed or unknown ⇒ `index_unknown` |
| Names shorter than 3 characters | exact and prefix match on a B-tree index over names (trigram search needs 3) |

## 11. Verification

- **Canonical dump:** a sorted text rendering of `files` (hash, encoding, parse status, error ranges, physical lines, language, never null), `symbols`
  and `sites` (including language and a trailing `silent` marker for inactive sites), `edges` (with status, reason, decider and candidate sets) and
  `anchors`. `error_ranges` is always empty; `parse_status` is `ok`, `unsupported_encoding` or an input failure
  (`parse_timeout`, `parse_error`, `parse_panic`). Two graphs are equal when their
  dumps are byte-identical.
- **Differential test:** seeded edit scripts of 1–20 operations; after every operation the incremental graph's dump
  must equal a fresh full build's dump. Operations: add, remove, rename or reorder definitions (including same-named
  ones); change an import, a `use … as` alias or a re-export target; add or remove `cfg` and attributes; edit
  `macro_rules!`; move, delete or case-only rename a file; add or break a document link, heading or `path:line`; edit
  a resolution input or a file its `extends` reaches; edit a `.gitignore`; switch the working tree to the corpus's second pinned commit (`alt_commit` in `eval/corpora.toml`); and raw byte edits that may break parsing.
- **Invalidator mutation test:** with any one invalidation rule disabled, at least one seed of the differential test
  must fail when the rule is independent in that language's rules; otherwise the operations do not exercise that rule. A
  rule another rule makes redundant is asserted silent, and a rule with no effect in that language is listed. The
  matrix is data in the conformance tests (owner decision Q6). On the hand-written Rust and mixed fixtures rules 1 to 5 must
  fail some seed; rule 6 (targets) has no witness there and is recorded as covered by the corpus mutation lane (owner
  decision, item 10), where all six rules must fail some seed on the Rust corpus. On the TypeScript corpus
  (`provemap-eval differential-typescript --mutation`) the matrix is the TypeScript column: rules 1 to 5 must fail
  some seed (rule 2: a member whose receiver no rule follows is bound by its name alone, so only rule 2 reaches it; owner
  decision of 2026-12-23. Rule 5: an added or removed path that no extractor owns can shadow a configuration file, such as the
  `extends` target `base.txt.json` by a new `base.txt`, and only rule 5 reaches the sites that file decided; owner decision,
  item 12 of the S4 decisions), and rule 6 is asserted silent (another rule covers it). The conformance fixture lane carries
  the same rule 5 witness (the `shadow-extends-target` mutation of the TypeScript fixture); on that fixture rule 2 is
  asserted silent.
- **Oracle comparison:** contract in [docs/changes/0001-poc/spec.md](changes/0001-poc/spec.md), "Oracle contract".
  **Latency** and other cost limits: [change 0003's spec](changes/0003-redesign/spec.md), G5 (D-050).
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
and [o5-design.md](changes/0001-poc/o5-design.md), recorded in `archive/pre-0003:docs/changes/0001-poc/status.md` on 2026-12-09. Implementation follows the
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
  the writer and is not silently rebuilt inside the running attempt (this includes a published graph that lost `meta.partitions`, §5: refused
  with the graph facts, version, epoch and metadata unchanged, the unversioned `queue` aside, which keeps what earlier attempts registered; the
  recovery is the explicit `Writer::rebuild`).
- Bump the existing compatibility/schema component for the new stored status/reason/meta semantics. No table-layout
  or storage-engine redesign is proposed. O-8's extractor and resolver version components, and the effective graph limits, are part of the engine id since the mixed-indexing change 0002 S4 (§2).

### Admission, proof scope and resolution (sections 3, 6 and 7)

- Use typed outcomes for existence/rule/HEAD probes: known, confirmed missing/unsupported, permanent refusal, and
  transient I/O are distinct. Never turn a locked ignore file, .git/info/exclude, nested .git marker or HEAD into
  absence. Propagate admission uncertainty through discovery, incremental look/update, watcher classification and
  fresh_paths. Preserve current confinement; classification must not probe an unapproved outside root.
- On admission/discovery uncertainty, publish no new facts/proofs or deletions under unknown rules. Set
  discovery_pending, retain the last graph, and hold **all** later update publication until a complete sweep with
  known admission succeeds. Retained resolved edges are proofs only for the prior snapshot, not current discovery.
  While that flag is set, fresh_paths reports reached=false and discovery_pending from its final graph/health read;
  `explore` answers `building` or `stale` and never `complete` rather than advertise retained relations as fresh.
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
- **Mixed indexing (0002 S4).** The proof gate and the committed failed set stay engine-wide: "an Indexer" above is the
  whole dispatch, so a transient failure of an input of any partition (a locked `.ts` file, a locked `Cargo.toml`)
  makes every site of every partition `input_pending` and completion not ready, and recovery re-resolves every
  partition. Per-partition scope is a later, separate decision; the reach of ordinary edits is per partition (§3).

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

## 14. The text form of an answer

`explore` answers in this form (change 0003, step 1c), and G1's scorer (`provemap-eval questions`) reads it. One line
states one thing. A line at the left edge is the
header, a statement, the head of a section, the path of a file or a definition; a row is indented by exactly 2 spaces,
a line of a definition's body by exactly 4. Every line ends with a newline. A line at the left edge is told apart by
its first token: nothing follows it in a path line, two or more spaces follow it in a definition line, one space follows
it in a statement or the head of a section. So no name or path can make a definition or a path read as a statement.

```text
header   = "explore " query [" view=" view] SEP "graph " N ", " ("current" | "stale" | "building")
subject  = name SEP kind SEP path [":" N] [SEP level]               (level only in a list of users without a view)
note     = "also named " name ": " path ":" N {", " name ": " path ":" N} [", " N " more"]
         | name " is an alias of " name " (" path ":" N ")"
file     = path                                                       (the rows below it are in this file)
row      = 2SP name SEP lines SEP level [":" I {"," I}] [", " reason] [SEP "->" target] [SEP source]
lines    = N {"," N} | N " lines"
target   = path [":" N] | "?" N | "-"                                (in every row of `uses` and `path`, nowhere else)
summary  = N (" definitions" | " functions") ", " M " lines, " K " of them in tests" | N " names used" | N " definitions"
         | N " headings"                                              (`outline` of a document)
status   = "complete by name" [", direct users"] | "NOT complete, " N " lines open:"
         | "NOT complete, places left out" | behind | "no users"
open     = 2SP level [", " reason] SEP path [":" N {"," N}] [SEP "->" target] [SEP source]
counted  = ("test lines, " | "unlinked lines, ") level ":"  then rows  2SP path SEP N " lines"
listed   = "test lines, text:"  then rows  2SP path SEP N {"," N}      (places without a link, see "Shorter forms")
indirect = "indirect users:"  then files and rows without source (last column "via " name)
           [N " more indirect users not listed"]
no user  = ("no user (" | "no linked user, and the index is behind the files (") N "):"
           then rows  2SP name SEP path ":" N  [2SP N " more"]
ends     = ("no linked user, a member or named on other lines: " | "no linked user, and not every file was read: ")
           N [": " name {", " name} [", " N " more"]]
mentions = ("comments, strings and documents:" | "documents:")  then rows  2SP kind SEP path ":" N {"," N} [SEP source]
warning  = ("changed since indexed: " | "not read (" why "): ") path {", " path} [", " N " more"]
                                            (for `not read (unparsed)` a path is
                                             `path ":" lines {"," lines} [", " N " more"]`, a `package.json` that is not JSON its path alone)
         | "not read (git index): tracked, ignored files may be missing"
         | "fresh paths skipped: " path " (" why ")" {", " path " (" why ")"} [", " N " more"]
data     = "data files: " N " lines in " M " files, not quoted"
cut      = "cut: dropped " stage {", " stage} "; lines of one file: rg -n -w NAME FILE"
omitted  = "omitted " ["at least "] U " uses, " O " other lines"
another  = "another item: " N " lines of " name                        (name is module.member; one line per module)
block    = 4SP N SEP source                                         (the body of the definition above it)
           ["the rest of " name ": " path ":" N "-" N]
literal  = "literal search: rg -n -F -- '" piece "'"             (above `lists`, for three words or more; the longest
                                                                      piece of the query that every shell takes as written)
lists    = N (" definitions match " | " definition matches ") words "; the first " N ":"
         | "users: " N " definition" ["s"] | "users of " name ":"  [N " more user" ["s"]]
         | "no definition of " name "; definitions that start with it:"
         | "also starting with it:"                                   (definitions follow as subject lines)
         | "no definition of " name "; lines that contain it:" | "lines that contain it:"      (files and rows follow)
         | ("no definition of " name " is indexed" | "no indexed definition of " name)
           "; a macro may define it: " places                         (the head of the section is on the next line)
         | "lines that name " path ":"                                  (files and rows follow)
         | "no indexed definition of " name "; " ...                  (a line is in a file that is not indexed)
         | "links to " target ":"                                       (files and rows follow)
         | "no user listed; view=users of a name lists the lines that are not linked"     (without a view)
empty    = "no linked path from " name " to " name | "no drift in " path
         | "not answered for " path {", " path} [", " N " more"]       (alone or under the rows)
         | "no definition of " name "; try rg"
         | ("no definition of " name " is indexed" | "nothing matches " query " in the index")
           "; a macro may define it: " places "; try rg"
         | "no line names " path [", and no indexed link leads to it"] "; try rg"
                                                                      (without the middle, `not answered for` follows)
         | "not indexed (" why "): " path                               (also above the lines that name the path)
         | "no indexed file under " path
         | path " is a " ("file" | "folder" | "heading") "; " what takes it
         | name " is a definition in " path "; view=" view " takes a file"
         | "view=path takes A -> B, two definitions"
places   = path ":" N {"," N} {", " path ":" N {"," N}} [", " N " more"]   (one where the lines are listed below, else 8 at most)
routes   = "route " I " of " N ", " H " hop" ["s"] ":" [" " name "  " path [":" N]]  then files and rows
                                                     (the goal is written where H is 0, and no rows follow it)
         | N " open end" ["s"] ", nearest first:"  then open rows
others   = ("route " N | "routes " N "-" N) [" of the " N " counted"]            (after the last route printed)
           (" also pass:" | " also passes:" then rows  2SP name SEP path ":" N SEP N " route" ["s"],
              [N " more definition" ["s"]]
            | " pass" ["es"] " only definitions of the routes above")
links    = "links among them:" then rows  2SP name " -> " name SEP path ":" N {"," N} SEP level [SEP "->" path ":" N],
           [N " more link" ["s"]]  |  "no link among them"                                          (without a view)
reach    = "reached through them: " N " definition" ["s"] ", " N " of them in tests"                 (without a view)
           [then rows  2SP path SEP N " definition" ["s"], [N " more files"]]   (an answer by words gives the count alone)
           |  "reached through them: 0 definitions by proven links"
behind   = "NOT complete, the index is behind the files"     (a status, or under a line that says there is nothing; see "State")
refusal  = "nothing matches " query "; try rg" | "several definitions; ask with one of them"
SEP      = two or more spaces
```

- **Counts** are written in the singular for one: `1 line`, `1 use`, `1 more indirect user not listed`, `1 open end`.
- **Level** says how a place is known: `exact`, `scoped` (proven links, with or without a reason after them), `import`
  (a proven import or re-export, which binds and is not a use), `possible`, `text`, `text only`, and for a place no link accounts for a reason: `unknown receiver`,
  `import not proven`, `target not found`, `external`, `several targets`, `a macro may define it`, `dynamic`,
  `callback` (a call of a parameter or a variable, in an open end of `path`), `macro`, `dispatch`, `no body`,
  `not proven`, `inside a macro`, `unparsed`, `bound by import()`, `no reference recorded`, `changed since indexed`,
  `not checked` (there, and not looked into: nothing says that it changed).
  A row of `outline` has the definition's kind and one of `drift` the reason in the place of the level: `file not found`,
  `anchor not found`, `case differs`, `line out of range` or `target not found`.
- **Name** of a row: in `users`, `impact` and text answers the definition around the place, or `-`; in `uses` and
  `path` the name used; in `outline` the definition; in `drift` the reference, under the path of the document.
- **The view decides the columns:** a row has a target only in `uses` and `path`. `:I` after a level numbers the
  subject the row uses, when an answer is about several definitions. A line that uses more than one has `:1,2`, the
  weaker of its levels, and as its name the definitions around those uses, joined by `,`. A row stands for the aliases whose note gives its
  file; a numbered row only for those whose note also names that definition as its subject line writes it, and two
  definitions written the same share them.
- **One token** is a name or a path: bare, or a JSON string when it holds a space, a quote or a control character (a
  path also when it holds `:`). A query that holds `"`, `=` or two spaces in a row is a JSON string. Every string passes
  the display escape (controls, format characters, line and paragraph separators, direction marks).
- **Repository text cannot pass for an answer line:** source follows a line number (in a row, a level) on one
  physical line, cut after 200 characters with `...`; a data file is never quoted.
- **Open places:** in `users`, `impact` and open ends, the flat form below the status line. In `uses` and `path` the
  name used is what a place is about, so a place no link accounts for is a row under its file, with that name, its level
  and `->-` or `->?N`. An unproven import is an open row (`import, not proven`), so the count of the status line and the
  rows below it agree. A proven import is one row per file with its line numbers. The lines of a name without a
  definition are not open places: they are rows under their files, level `text`, as in a view. Such an answer claims
  nothing and is cut as one of `users` is: a line that holds the name only in a comment, string, document or import
  is counted under O; at the stage `other lines` such lines go from the end, only as many as the answer needs, test
  lines are listed by number and then counted per file, and the rest are counted per directory. Where an import that is
  not proven gives the name another one (`import a as b`, `from m import a as b`, `use a as b`, `{a: b}` taken from
  `import()` or `require()`), that file is searched for the other name too: its lines are open rows, level as the
  links and the text say with `not proven`, and the alias note names it when such a file's lines are listed. The other
  name a proven import gives is also searched in that file only; the other name an export gives (`export { a as b }`),
  which any file can use, is searched everywhere, as the name of a definition is.
- **Past the size cap:** the graph holds nothing of such a file of code or documents, so it is read as text: comment,
  string and document lines are mentions, the others open places with the reason `not indexed (too_large)`. It is not
  a changed file, and alone it makes no answer `stale`. One that is small enough now is one the index has not taken in.
  One answer reads 128 MiB of such files, in path order; what does not fit is named as `not read (too_large)`.
- **A new file an index would not take** is judged as the index judges it (§8), at one place: one that holds no text is
  not searched, one past the size cap is searched and counted as one the index recorded `too_large`, and a query that
  names such a file by its path says why the graph has none of it (`binary`, `too_large`), not `new since indexed`.
- **A lone CR** ends a line, but the parser ends no comment at it: in a file with such line ends, code after a line
  comment is listed as a comment line. Not fixed: the indexer parses the file the same way.
- **Accounted for:** a site the graph gives to another definition leaves its line out only where a rule proves it is
  that other: a `resolved` link, or a candidate set of Rust, which follows its syntax and paths. A set gathered by the
  name alone (every set of a Tier 1 adapter, and a member of an unknown receiver in TypeScript) does not rule out what
  it does not hold, so the line is open. A name a file takes apart of something (`const { a } = ...`) is a member of
  it, at module level too.
- **An `impl` block** belongs to the type that the reference in its header proves. Where none is proven (and the
  header neither names the type by a path nor one outside the repository), it belongs to the type of its name that its
  crate has, of several the one of its module. Where that does not decide, and where the type is of another crate, which
  the graph does not prove, the block is a definition of its own (`Foo  impl  PATH:N`), one of the several the name has.
- **Views of one thing:** `uses` lists the sites inside the definition, those of the functions written inside it
  included, under the file they are written in (that of an `impl` block can be another than its type's), one row for each
  file, name and target: proven links, then `possible` ones, then unlinked names, external ones
  last. `path` gives the shortest chains of calls and references and those up to two hops longer, proven ones first,
  five at most (`route I of N` counts them all, up to 1,000, and says `N or more` where it stops counting, at 1,000 or
  after 200,000 steps); a chain runs through `possible` links, which its rows say. A function that calls itself is a way
  to itself. Where routes are not printed, past five or for room, a block after the last one says which definitions
  they pass that no printed route does: those on most of them first, five at most, then how many more. Where the count
  stopped, it says `of the N counted`.
  Where either end names several definitions the exit code is 3, whether routes or `no linked path` follow.
  When no chain reaches the goal it says `no linked path from A to B`, never that there is none: it knows links, not
  everything that runs. Under it come the open ends on the way, where there are any, counted, and the first five rows:
  those written with the goal's name first and then the nearest to the goal by file. Calls of one line that would
  print the same row print it once, and each is counted. A `dispatch`, `no body` or `macro` row also says where its
  link leads (`->path:line`, `->?N` for several). An open end is a call that could not be linked,
  those that leave the repository apart
  (a call into another package of the repository does not leave it, although the resolver calls it `external`: its
  path, followed through the import that names it, begins with such a package, a Cargo dependency with a `path` or
  `crate`; a function of another package that is only named counts too, and so do a name among the tokens of a macro
  written as a call of something the repository defines and `name!` of a macro of the repository); a link to what does
  not hold all that runs, which is a `macro_rules!` macro (`macro`), a member of a trait or an interface (`dispatch`;
  a field too, since a getter or a setter may stand where it is declared),
  a TypeScript signature that the graph holds as having its implementation elsewhere (`no body`: an overload signature,
  `declare function`) or a value that is called (`callback`); a link that does not rule out what it does not name, by
  the rule that leaves a line of `users` open, or that ends at an import or export, which a chain still runs through;
  and a definition whose file changed or is gone (`text, changed since indexed  PATH`, no line; `text, not checked`
  where the file cannot be read and nothing says it changed). Making one of a class runs its constructor (`__new__` too
  in Python) and the initializers of its fields, which are reached as the class is; a getter, a setter, a `static` member
  and a function that is the value of a field are none of these, and neither is any function, arrow or generator written
  in the value of an instance field, whatever form it stands in there (under a wrapper or a written type, in an object,
  an array, JSX, an assignment, a sequence or a template). What stands below a call, `new`, an optional call or a tagged
  template is taken to run, since the callee may call what it is given. A getter of an object literal runs where the
  literal is spread into another or a property of the getter's name is read from it there (a name that is neither a plain
  identifier nor a string without an escape may be any).
  Not followed: a setter; a getter that only a destructuring takes (`({ port } = { get port() {..} })`); and a method
  that a conversion or a spread calls on its own (`toString`, `valueOf`, `[Symbol.iterator]`). In JavaScript what such a
  literal's method or accessor holds is not reached by making one. A property read or written by its name is a link of
  its own, at the level that link has, and a chain goes on into the accessor it reaches, whether the access calls that
  one or not. Of a class expression that no `new` makes there,
  the constructor, the methods and the instance fields wait for one of it. All else of the value runs. A class in a file
  that changed is read for none of this, so that it is such an open end. What the class extends is a hop of its own, by
  the line of the heritage clause at the level of that link, followed only where one of the class is made or the chain
  starts at it, not where the class is
  only named; it leads to what making the base runs, never to its other methods. A base that is not linked is an open end
  as a call is, and one that a value or a call gives (`extends mix(Base)`) is a `callback` one. No heritage of Python or
  JavaScript is linked, so no chain runs into a base there. Where the goal is the constructor or a field of the class the
  chain starts at, the route has no hop: a `0 hops` route for each such goal, which names it.
  Of the lines a TypeScript or JavaScript class holds itself (in JavaScript those of its constructor and fields are
  among them), a chain that comes to the class, by naming it or by making one, runs all but what is known not to run so:
  a `static` block, the value of a `static` field, a decorator, the computed key of a member and the heritage clause,
  which run when the class is defined, and all of a method that is not the constructor and of a function that a field
  only holds, parameters and their defaults included, which run when called. A chain that comes to a field runs none of
  its decorators, and one that comes to it by making its class none of the functions its value holds. A chain that
  starts at the class or at the field has every line it holds, those of the functions its fields hold and of its
  `static` fields among them; a method, a getter and a setter are members of their own.
  Much else that runs is not followed, among it what a language calls on its own, what an attribute or a decorator adds,
  a call that the graph holds no link and no site for, and the functions of a module or an `impl` block a chain starts
  at. In Python the body of a class counts as run by making one, although a plain `x = f()` there runs when the class is
  defined. `outline` lists the definitions that the extractor of the file's language recognizes, without locals,
  imports, fields and variants, and the headings of a document (section 7 names what the Tier 1 languages are known to
  leave out); of a file no
  language indexes it says `not read (language not indexed)`. `outline` lists what the index parsed: a definition inside
  a part that does not parse can be missing, and a `not read (unparsed)` line gives the lines of such parts (a part
  where only a token is missing is not among them). The same line names, wherever they stand, the macro calls of a Rust
  file whose tokens write a declaration, since what they declare is not in the graph. The test is by words, comments and
  strings apart: it does not expand the macro, errs towards naming, and does not see the items a macro makes without
  such a word, nor a word and name followed by what no declaration takes (`struct A => B`), nor a bare `union U`, nor a
  `const` that two comparisons or shifts of one group and statement enclose, which reads as a parameter of generics
  (`a < b, const N: u8 = c > d`). Lines that overlap or meet on a line are one range. The line names eight ranges at
  most and counts the rest; where there are more, parts that do not parse are named before calls, and the named ones are
  in the order of the file. An indirect user of `impact` has the level of the weakest link between it and what is asked
  about, `scoped` where one of those is.
  In the walk of `impact` a function with no linked user
  is under `no user` only when nothing but the name of a definition names it, in code or in a file of a language nothing
  indexes, and it is no member: a constructor, a `drop` or a method can run without its name on a line. A document
  does not count; a file that changed since it was indexed holds no definition the graph can vouch for; and while a
  file that could hold a use is not read, or the tracked files are unknown, no function is under `no user` and the
  others' line says `not every file was read`. Programs past the size cap are looked through as text for the names
  first, within the same 128 MiB for one answer, and count as read for this; what does not fit does not. `drift` lists
  the unresolved references of a document,
  or of every document under a folder (`docs`, `docs/`, `.` for all), grouped by document. A reference the graph could
  not follow is listed only where the files as they are bear it out: one to a file the graph does not hold (ignored,
  binary), to a folder, with `%20`, with a `#L12` line anchor in range, or a path in a code span that answers from the
  document's folder, is no drift; one that a changed or new file
  may satisfy is `not answered`, and so is, of an unchanged document too, a code span `path#name` whose file is beside
  the document alone; one written in another case than the disk has says `case differs`. A file or folder that the
  graph holds and the disk no longer has is `file not found`. Each line a `#L` fragment
  names is looked for (`#L1-L9`, `#L1-9`, `#L1C2-L9C3`), whichever end comes first; columns are not. `path:A-B` and
  `path:line:column` are not read as line references: the index takes them for paths that leave the repository, so
  `drift` says nothing of them and `uses` lists them as `external`. Images,
  HTML links, links that end with `/` or carry `?query`, and root-relative ones (`/docs/x.md`) are no references of
  `drift`, so `no drift` says nothing of them. `uses` of a document, or of `PATH:N`, lists the links written there,
  one to something the graph does not hold as `not linked` and a `path#name` or `path:N` beside it as `not checked`.
- **A document** is a Markdown file wherever it lies: one under a folder of fixtures or of generated files is one
  too.
- **A path** is read however it is written: in the root or with it, with either separator, `.`, `..` and a trailing
  slash, in another case. A view asked about what it does not take says what the query names and what takes it.
- **`uses` of a module declared without a body** (`mod foo;`) gives no count: its sites are in its own file. Where
  any definition of the name is one, there is no `names used` line and what is omitted is counted `at least`.
- **A file that changed** since it was indexed gives nothing it was read for as a fact: no line number (`PATH` alone)
  and no stored link. A link that another file holds and that was resolved through it (by a re-export, an inherited
  member) is still listed, under a `stale` answer that names the file: the graph does not record what a link went
  through, so it cannot say which links the change moves. `uses` and `outline` say
  `not answered for PATH`, and so does `drift` of it, or of a document with a link to something in such a file, or to
  a file that is gone.
- **Without a view** (white space at the ends of a query is no part of it) the query says what is meant: `A -> B` is a
  path; a query that names definitions gets their lines, the bodies of the first three (30 lines each, 4,000 characters
  together, never of a data file), the definitions whose names start with it, the lines of documents that mention it,
  and the definitions that use it through a link, proven ones first, each with its level. Where several definitions are
  listed, `links among them:` says which uses which (a row for a caller, a callee and a level, proven ones first, ten
  at most, then how many more; `->path:line` where two listed definitions bear the callee's name), or
  `no link among them`. Where a definition has users, `reached through them:` counts the definitions that reach the
  listed ones through them by proven links, as `view=impact` walks, with a row for each file, those with a definition
  of a test first, five at most; an answer by words gives that count under each `users of` section. Of the budget the
  links and the reach come after the first body and before the documents. It claims nothing complete:
  `users` and `impact` list every line. The path of a file gets its outline, also where a definition bears its name, as
  the module of a TypeScript file does. `path#anchor`, and under `users` and `impact` the path of a file no definition
  is named by, list the lines of documents that link there, to the file, a heading of it or a line of it, as rows under
  their files with the level of the link; where none does, the path is answered from the lines that hold it, as is the
  path of a file that is not indexed, which is named with why. Lines are searched for the path as the graph writes it:
  `src\a.ts` or another case on a line is not found. An answer without a view that names definitions and lists no user
  says that `view=users` lists the lines that are not linked, and `not answered for PATH` where the links of a changed
  file were not read. A name no definition has (one token that is no path and holds a letter, a digit, `_`, `-` or `.`)
  is answered from the lines that contain it, after the definitions that start with it, and `users` and `impact` answer it
  the same way. Where the tokens of a Rust macro call write a declaration of that name (of a longer name the last part,
  in a file that names the part before it), by the test of `outline`, an answer does not say that there is no
  definition: it names those lines, one where it lists the lines below and eight at most elsewhere, which prove none.
  The owner is matched as a word anywhere in the file, comments and strings included, so the line may be another owner's.
  An enum variant written in such a call, a call in a part that does not parse, and a name that a comment parts from its
  declaring word still get the old text. Without a view, a token with no capital letter,
  digit, `_`, `-` or `.` is first matched by words, as below, and gets this answer where no name, heading or file name holds its words. Such a word that a folder bears gets
  it only where a line holds the word itself; a name that merely starts with it leaves the answer that it is a folder.
  `nothing matches` is said only where neither the graph, the text nor the disk has what is asked. A data file that
  could not be read (past the size cap, unreadable, a link, a cloud placeholder, or in an encoding that cannot be read)
  is named where an answer would say that
  nothing has what is asked, one no language is known for aside; other answers do not name it, a line of it being no
  use. Any other query is matched word by word against the names of definitions, headings and, at half weight, file
  names; a heading is listed with the kind `heading`, and what only a file name finds comes after what a name finds.
  An answer by words to one token also lists, under `documents:`, the lines of documents that hold the token itself,
  after the users and in what the rest leaves of the budget: the answer by words loses nothing to them. A row that does
  not fit is counted and later ones that fit are listed. Only documents are read for these rows, so they give a
  `not read` line for a document and none for code; where such a line does not fit whole, it names fewer files and keeps
  its reason and total, naming the shortest path where one fits and none is named yet. Near the limit the answer can
  still lose lines from its end, as where not even the shortest of these lines fit (such a line itself, reason
  and total included, can then be lost, as it still names a path and a path can be thousands of characters long), and it
  says so (`everything below`): nothing in it is wrong or left out without being said.
  Such an answer may take 12,000 characters, one with a view 4,000.
- **State:** `building` until the first full pass and discovery are done, and while a pass runs: `.git/HEAD` is then
  in the queue as its stand-in, which is no changed file and is never named. `stale` when files are queued or failed,
  or a file on disk is not as the graph has it (§8), whether or not the answer shows it: a file of no interest to the
  query makes it `stale` too, and without a server the CLI says so until the next index. A `stale` or `building` answer
  does not say `complete`, and nothing in it says plainly that there is none: `no users` is not said, and where nothing
  else keeps it from being `complete` the status of `users` and `impact` is `NOT complete, the index is behind the
  files`. A status names one reason: the open lines; else `places left out`, where the cut left some out or a file could
  not be read, which the header does not say; else that the index is behind. The functions of
  `no user` are listed as `no linked user, and the index is behind the files`, and a line that says `nothing matches`,
  `no line names`, `no definition of`, `no linked path`, `no drift`, `no indexed file under`, `no user listed`,
  `no link among them`, `reached through them: 0 definitions`,
  `0 names used`, `0 definitions` or `0 headings` is followed by `NOT complete, the index is behind the files`.
  A file that is gone since the index is named in `changed since indexed` with the others, not as
  `not read (missing)`.
  `changed since indexed` also names a file the index has not taken in yet: one it could not open, when it indexed or
  for a call that names it in `fresh_paths`, or one that waits for another parse. An answer that says it, or `new since
  indexed`, is `stale`. A file
  or folder that cannot be looked at is `not read (unavailable)`. While the git index cannot be read an answer says
  `not read (git index)` and none says `complete`: every answer when the last sweep met it, and one that looks through
  the root (`users`, `impact`, an answer from the text) when it meets it itself. A file skipped as binary or missing when indexed is
  read again, and one that was too large is when it is no longer. Where there is no graph yet, `explore` fails and
  says that the index is not built.
- **Limits**, known and not handled:
  - A link (reparse point) in the root is not searched, and what is behind a link to a folder is not named either.
  - Git Bash rewrites `name=/path` in the `literal search` line before `rg` gets it.
  - A Rust format width or precision named by a constant (`{v:>WIDTH$}`) is read as part of the string.
  - A rename that changes only the case lists the file twice until it is indexed.
  - On Linux, a folder asked about in another case may be answered for another spelling the graph holds.
- **What a cut says:** a place left out or only counted forbids `complete`: test lines counted instead of listed,
  other lines left out (`omitted` counts both), names kept without lines (`N lines`), indirect users not listed, the `omitted` line, and
  a `cut` line that names any stage but `source lines` and `definition names`, which leave every place with its line
  number. The other stages are `line numbers` and `further rows` (in `uses` and `outline`, whose rows are counted
  by line and then left out from the last) and `further routes` (in `path`), `indirect users`, `functions without users`,
  `other lines` (those that `omitted` counts as O), `test lines (counted per file)`, `possible uses`, `test files`,
  `unlinked lines (counted per directory)`, `direct uses` and, where the headings alone pass the budget, `everything below`
  (the `omitted` line stays); an answer without a view has `further links`,
  `further documents`, whose lines it counts as O,
  `reach (view=impact)` where a row of that count or its head did not fit, `users sections (view=users)` in an answer by
  words, and `source lines` where it leaves out the source of a definition. Where `everything below` is dropped, the
  header, the lines that say what was not read (`changed since indexed`, `not read`, `fresh paths skipped`,
  `not answered for`), a status and the `cut` line have their room before any other line.
  `complete by name, direct users` means the direct users are complete and the indirect users are listed but not proven
  complete; it is not said when any of them is left out.
- **Shorter forms,** which leave no place out. Files not read for the same reason share one line, which names eight and
  counts the rest; the reader also takes `not read: path (why)`, one file to a line. The files that changed or wait to
  be indexed share one line in the same way. Where an answer has to drop place lines these lines name three, so that no
  list of files takes the place of a use; the files the answer lists are named first, then the other files it looked at,
  then the rest that changed. A line number under
  `test lines, text:` is a listed place without a link, exactly as in an open row of level `text`, without its reason.
- **Test lines get shorter** one step at a time, only as far as the answer needs: `exact` and `scoped` become counts, the
  `text` lines are listed by number, and then `possible`, `text` and `text only` become counts, so an unproven line
  keeps its number while it fits. The unproven import lines of test files are left out at the stage
  `other lines`.
- **A member of a type:** the open rows of the files that name the type come before the others, so they are cut last,
  within the order above. A line where the member follows the name that `import` gives a module from outside the
  repository (`pytest.mark`), in a file that never uses that name bare, is another item: it is not listed and counts
  among the other lines, and the answer says for each such module how many there are
  (`another item: 1157 lines of pytest.mark`), so that it can be checked. That line excuses nothing.
- **What `omitted` counts:** `omitted U uses, O other lines` counts the lines left out or only counted. U: those that are
  or may be uses: the levels `exact`, `scoped` and `possible` and the `text` lines in code. O: the rest: comment,
  string, document and import lines, and matches the answer shows to be another definition. In a question of the view
  `users`, `uses`, `impact` or `path`, with or without `total`, only U excuses a missing use; in the other views U and O
  count together. Indirect users left out have their own line, and the lines of `data` files are only counted in theirs.
  In a count per test file only `exact` and `scoped` stand for lines of the file; a file has one row for a level.
- **Budget:** 4,000 characters with a view, 12,000 without, and no answer is longer. The writer cuts whole lines; a
  reader takes only the lines that end inside the budget with their newline. Where `path` would pass it with a line for
  every definition of its ends, it lists fewer of each, one at least, and counts the others (`N more`), so that the
  routes, or what says none was found, stay. What is still too long, as very long names and paths make it, is cut from
  its end (`everything below`), and a `no linked path`, `nothing matches`, `no line names` or `no definition of` that is left
  then has `NOT complete, places left out` under it; so does any other status, the line that says the index is behind
  included: the answer is cut now.
