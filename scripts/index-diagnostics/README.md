# Index diagnostics

Measure when a Windows watcher makes an invented edit visible in exact definitions and relations, and compare the
watched graph with fresh indexes of the same bytes.

## Why

A definition can appear before all the links and warnings agree with the new files. This scenario records those
observations separately and checks candidate incremental, candidate full and base full against fixed expectations.

## Before running

Use the reviewed Windows driver, PowerShell 7.4 or later, the matching release builds and the resource guard. Product
executables are started only on a new Rust fixture under the Windows temporary directory. Every lane has new profile,
settings and cache directories. Those directories and all command, reply, exit and guard logs are retained.
The driver requires fixed local volumes for the executable, provenance, evidence and temporary paths, and checks each
path component for reparse points before opening its descendants. It hashes each executable through a read handle that
denies concurrent writes and replacement. It parses the plan and fixture from the same open handles it hashes. These
handles stay open for the guarded run.

The reviewed build record supplies `base`, `candidate` and `snapshot` objects, each with `commit`, `exe`, `sha256` and
`command`. Executable paths are absolute. `tools` supplies the exact `cargo`, `rustc`, `git` and `pwsh` versions. The
snapshot is the development Cargo example `index_diagnostics_snapshot`, built for the candidate. It uses the same
engine identity to open each store, including base. A base store opened under a different identity cannot provide a
comparison. The example reads only the UUID-scoped tree and its corresponding cache, with a matching environment
marker, and keeps graph, answers and reader health inside one read transaction.

## First use

Use a fresh evidence directory for each attempt. Prepare the frozen plan with the approved build record.

```powershell
tether --timeout 60 -- pwsh -NoProfile -File scripts/index-diagnostics/run-scenario.ps1 -Freeze -BuildProvenance <build.json> -ReviewedSha <reviewed-candidate-commit> -EvidenceRoot <absolute-new-directory>
```

The plan records the six operations, expected evidence, source bytes and their SHA-256 digests, binary and adapter
digests, tool and platform versions, and the default settings used in the isolated homes. Freeze checks the reviewed
commit against the clean checkout and candidate build record. Use the printed run ID and plan SHA-256 to start the
resource guard and driver in the reviewed slot.

```powershell
tether --timeout 3000 -- pwsh -NoProfile -File scripts/index-diagnostics/run-scenario.ps1 -Guarded -EvidenceRoot <same-directory> -RunId <run-id> -PlanSha256 <plan-sha256>
```

The offline self-test uses canned strings and a temporary dummy file to verify sharing restrictions. It starts no
product or snapshot executable.

```powershell
tether --timeout 60 -- pwsh -NoProfile -File scripts/index-diagnostics/run-scenario.ps1 -SelfTest
```

## How it works

The crate starts with a declared but missing `changing` module. Its caller has qualified uses of three alternative
definitions in that module, one to be appended to `stable.rs`, and an unchanged control in `stable.rs`. The file is
invented to exercise resolver states, so the unresolved names are intentional. The scenario never compiles the fixture.

| Order | Save | Expected change |
| --- | --- | --- |
| 1 | Create the missing module file | `added_target` appears and its call resolves |
| 2 | Truncate and write the same file | `edited_target` takes its place and the old call loses its target |
| 3 | Replace the file with a staged file on the same volume | `replaced_target` takes its place and the old call loses its target |
| 4 | Delete the module file | `replaced_target` and its link disappear |
| 5 | Append to the existing `stable.rs` | `appended_target` appears and its call resolves |
| 6 | Write the exact original bytes of `stable.rs` | `appended_target` and its link disappear |

The positive links must be unique, with the exact site, definition name span and file. A missing target must have
`unresolved` status, `no_such_target` reason and an empty target set. The unchanged control must remain resolved,
including when its file is appended to and reverted. A definition name that remains only in caller text can have a text
answer, so its absence requires an explicit no-definition statement and no matching definition row. The oracle checks
the rendered caller rows as well as the canonical graph, answer completeness, warnings and pending state.

The driver waits for native watch registration and a ready initial graph, then makes one write at a time. `t0` is the
driver's first timestamp after the save closes, replaces or deletes the file. `t1` uses the first accepted native
notification for the selected path in the batch that led to the witnessed commit. It stays empty if the trace cannot
attribute a callback to the edit. The driver records the reason, including a fallback sweep, invalid selector, missing
path evidence or incomplete diagnostic delivery. `t2` is unavailable
without an independent publication timestamp. `t3` is the first complete set of exact MCP definition observations for
the edit. Create and append require the new definition. Edit and replace require the new definition and absence of the
old one on the same epoch and version. Delete and revert require the removed definition's absence. Each qualifying
reply confirms the changed path. `t4` is the completion of the
first read-only snapshot that establishes all definition, relation and health conditions together. Both use a 120-second
deadline from `t0`. Monotonic ticks and frequency govern that deadline. UTC trace timestamps are for correlation.

After each edit the driver leaves the tree unchanged while independent candidate and base `index --full` commands run in
fresh homes. It compares canonical bytes, pinned answer bodies and health, preserving raw graph identities in the logs.
The base executable also answers every query on its idle full store. The driver compares those answers with the reader's
pinned baseline answers before accepting the cross-build comparison.
The comparison ignores the numeric version printed in answer headers because independent stores have their own history.
`result.json` gives the combined guard and observation verdict. A missing or failed guard result, out-of-limit load,
or a failed outer `tether` run cannot certify the observations. Keep the raw diagnostic logs in each case.
An `observed` result exits with code 0 and requires a terminal trace marker with zero dropped records from each traced
process. A `partial` result exits with code 2 when the definition, relation and equality observations pass but precise
cost attribution is incomplete. A witnessed `t3` retains its completion timestamp, with earliest completion marked
unverified when trace records could be missing. The original observation status and the reason for incomplete
attribution remain in the result. Other unsuccessful outcomes exit with code 1.

## Limits

- This scenario covers six edits after stable registration on a small synthetic Rust tree. It gives diagnostic times only.
- It does not show freshness for a silent same-stat change, undetected notification loss, a second loss during a rescan,
  or a restart. A pending snapshot, warning, mixed identity or absent witness cannot confirm freshness.
- The scenario has no Markdown, TypeScript or private corpus coverage.

## Documentation

- [Architecture](../../docs/architecture.md) describes graph versions, freshness and the answer text format.
