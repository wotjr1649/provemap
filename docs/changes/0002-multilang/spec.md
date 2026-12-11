# 0002-multilang — Spec

Status: **draft** (revision 1, 2026-12-11; not approved — see status.md)

Venues, the oracle contract, contracts and preservation rules of [0001-poc/spec.md](../0001-poc/spec.md) apply unless
a criterion below says otherwise. 0001's A1, A4, A6, A7, A8, A10 and A11 carry over as written; A2 and A3 are
extended by B4 and B9; A5 stays as a Rust scenario; A9 is met through B6. Criteria are numbered B to keep them apart
from 0001's A criteria.

## Terms

- **Language partition:** every file row and every site row carries the language that owns it. Rules of one language
  read and write only their own partition; a cross-language rule names both languages and is listed in
  architecture §7.
- **Canonical semantic dump:** the dump of architecture §11 (files, definitions, sites, relations with status, reason
  and target, document anchors), sorted, without `db_epoch`, `graph_version`, row ids or timestamps.
- **Comparable cell:** one (language, corpus, operation) for which a compared tool's local mode does the same work,
  settled by a qualification probe before timing (B7).

## Acceptance criteria

| ID | Criterion | Venue | Requirement |
|---|---|---|---|
| B1 | **Detection and tiers:** on the mixed fixture and on every development corpus, every admitted file has exactly one language or `unknown` by a deterministic rule (extension, then a bounded content check for ambiguous extensions); generated and vendored paths follow discovery's existing ignore rules; `status` lists each language with its tier and file count; a tier-0 or tier-1 language never yields a `resolved` relation (a test asserts it per tier). | CI | R10, R1 |
| B2 | **Mixed repository:** a pinned mixed fixture (Rust, TypeScript/TSX, Markdown, later T-SQL; composition recorded) indexes into one graph. (a) Same-named definitions in different languages never bind across languages except through a listed cross-language rule (a negative case per pair of tier-2 languages, including a Rust `type` beside a TypeScript type of the same name). (b) Editing a file of one language re-resolves no site of another language unless a cross-language rule reaches it; an engine counter shows it. (c) Mixed incremental equals full under B4's seeded edits. | CI | R11, R4 |
| B3 | **Conformance runner:** one runner drives every tier-2 language through the same rows — parse (valid, error-recovered, over-limit, CRLF/BOM/non-ASCII positions), extract, resolve (positive and negative fixtures per rule), incremental equals full, rebuild identity and query — using per-language fixtures and an adapter, with no language-specific test logic in the runner. A new tier-2 language is accepted only when it passes every row. | CI | R1, R4, R9, R10 |
| B4 | **Incremental equals full, every tier-2 language:** 0001's A2 applies to each tier-2 language and to the mixed fixture, not to Rust alone: 50 seeds per language on small corpora per pull request; 1,000 seeds per language on the full corpora before acceptance; each language's invalidator mutation test passes. | CI + dev | R4 |
| B5 | **Rebuild identity:** for the mixed fixture and one development corpus per tier-2 language: after an incremental run, stop the writer, delete the root's whole data directory, rebuild from the same bytes, and compare canonical dumps — equal to the incremental graph and to a fresh full build. Repeat with reversed enumeration order and with 1 and N worker threads. A mismatch is kept with its inputs. | CI (fixture) + dev (corpora) | R12 |
| B6 | **Query:** the product binary serves architecture §8's tools over MCP and an equivalent `query` CLI; each answer carries `db_epoch` and `graph_version`; exact name, path and anchor lookups, incoming and outgoing relations, candidates with reasons and `drift` work on the mixed fixture; answers to the same query at the same version are byte-identical. 0001's A9 is the host acceptance of this criterion. | CI + dev | R3, R5 |
| B7 | **Speed:** a registered matrix — tier-2 languages and the mixed fixture × the development corpora (sizes recorded) × operations: full index from an empty data directory (warm and cold file cache reported separately), save-to-reflect for in-place save, atomic rename-save, add, delete and five-file edit, and query latency — against CodeGraph and graphify at the versions D-035 names. A cell is comparable only after a probe shows the tool's local mode does that work for that input; non-comparable cells are published with their reason and never counted as wins. On every comparable cell, against each tool separately, over at least 5 runs (full index) or 200 edits (save-to-reflect): provemap's median at most one half and its p95 at most 1/1.5 of the tool's, with B4's and 0001's A1 correctness holding on the same build. Each tool's default settings decide; smallest-wait settings are reported. D-029's 1.10 floor and 0001's A3 limits stay as floors. | dev | R13, R2 |
| B8 | **Memory and storage:** for every B7 cell, peak working set of the whole process tree, idle resident memory of a watching writer after 10 minutes, and data size (database plus WAL) are measured for provemap and each tool. Before acceptance the owner records caps from that evidence: provemap at most each compared tool's peak on every comparable cell, plus absolute caps per corpus size. Until the caps are recorded, B8 is not passed. | dev | R13 |
| B9 | **Save-to-reflect:** 0001's A3 limits apply per tier-2 language and to the mixed fixture (in-place p95 ≤ 1,000 ms; five-file and rename-save p95 ≤ 1,500 ms; periodic sweep within 11 s with events suppressed), with B6's query as the observer. | dev | R2 |
| B10 | **Data location:** (a) Default mode: before any file is created (lock, format label, database or sidecar), the writer resolves the data directory and refuses when it equals, contains or lies inside the analysed root, lies inside a git worktree, or cannot be decided (reparse point, UNC/device path, unreadable parent); refusal leaves no file behind. (b) In-repository mode, enabled explicitly per root: the only write location in the root is `<root>/.provemap/`; it is created exclusively with `.gitignore` containing `*` as its first file; a pre-existing directory with foreign content is refused; the subtree is excluded from discovery, the watcher, resolver package scans and queries, and writes into it never trigger an update. No automatic switch between modes; provemap never edits a repository's `.gitignore` or git configuration. A deliberate `git add -f` is a documented limit. Table-driven tests per case, on Windows. | CI | R14, R8 |
| B11 | **Test tiers:** the required `ci` job finishes within 10 minutes (median of the last 5 runs on the pull request's head lineage); every test that leaves it is assigned to a named tier (nightly or acceptance) with the command that runs it, and the acceptance tier runs at the exact head before any acceptance claim. No 0001 obligation leaves the pull-request tier without the owner's approval recorded in status.md. | CI | R15 |
| B12 | **T-SQL and TypeScript → T-SQL:** 0001's A6 and A7 on the mixed fixture and their corpora, through B3's runner. | CI | R10, R7 |

## Contracts

- **One store, one version:** all partitions commit in one transaction and one `graph_version`; there is no
  per-language database (D-032).
- **Tier rules:** tier-1 extraction uses static queries compiled into the binary; it never loads code or grammars from
  the analysed tree or the network.
- **Data location:** B10's checks run before `Lease::try_acquire`; low-level library constructors used by tests keep
  explicit paths and are documented as not enforcing product placement.

## Preservation

- 0001's approved records, decisions and evidence stay as they are; a criterion of 0001 is changed only by a revision
  the owner approves.
- The frozen revision-15/A1 branch and its evidence are kept; B7–B9 may measure it against main only under a
  registered plan.

## Non-goals

Cross-repository graphs, type checking, framework routes, LLM features, visualisation, languages without a pinned
grammar, and Linux or macOS support.
