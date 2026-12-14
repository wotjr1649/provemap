# P7 document-reference fixtures

These are development expectations prepared before the Markdown extractor. A8 in
[the original spec](../../../../docs/changes/0001-poc/spec.md) defines the acceptance
criteria. A fixture count alone establishes no product metric.

All tables are UTF-8 JSON Lines. Byte ranges include delimiters and use a zero-based
start and exclusive end in BOM-less UTF-8. Keep original line endings. Lines are
one-based. Count repeated uses at different positions separately.

## Synthetic inputs

Read each row of `synthetic/files.jsonl` into a virtual map keyed by `path`. Encode
`text` as UTF-8 without a BOM and verify `sha256`. There are 773 files. Paths are
relative to the fixture tree collection. Never execute the contents.

- `synthetic/classify.jsonl` uses the `cls` tree. Check `doc`, the byte slice against
  `text`, and both line numbers before matching edges. There are 214 resolved,
  59 candidate and 53 unresolved expectations. Compare exact target identities or
  candidate sets and reasons. A unique short name alone cannot prove resolution.
  The 45 no-edge controls must produce no edge. The 18 rows marked `hold` preserve
  undecided questions with their reasons and earn no credit.
- `synthetic/drift.jsonl` uses five pairs of trees. Replace the final `before`
  component of `tree` with `after` for the second snapshot. Verify the source slice
  in both. The 100 breaks comprise 20 each for file rename, heading removal,
  heading rename, definition deletion and line overflow. There are 120 healthy
  controls. Deletion retains the containing context in 10 Rust and 10 TypeScript
  cases. SQL remains separate. Loss of the entire name or schema can suppress a
  mention. Do not count such silence as successful detection.
- The dated heading and explicit-anchor reference remains in the parent directory.
  The synthetic generator's expectations cannot replace that reference.

## Real inputs

Use only reviewed local development snapshots identified by `real/pins.jsonl`.
Projects 1, 2 and 3 correspond to `markdown-provemap`, `markdown-api-guidelines`
and `markdown-nomicon` in [the registry](../../../corpora.toml). Check the full
commit and stripped tree digest against the registry. Verify the complete file
listing using the registered digest algorithm before lookup. On missing input,
identity mismatch or unknown admission, stop the affected lookup without inferring
absence. No fetch is part of fixture replay.

Within each pin, sort the complete stripped file listing by unsigned UTF-8 bytes
of slash-separated relative paths. Number files from 1 before filtering by
language. Both `source` and `target` are file numbers in that pin. The two ends of
a pair may have different ordinals for the same path. Resolve ordinals only in
the corresponding verified inventory.

- `real/labels.jsonl` contains 99 corroborated file references. The original
  80 regions and a disjoint 160-region extension supply 28. The other 71 come
  from unchanged controls in registered history. For the first two cohorts,
  `owner_or_pair` is a selection number. For history it identifies the pair
  whose before side supplies the site. Use the site pin and byte span for replay.
  Deduplication across snapshots uses project, source path and destination path.
  The sample is concentrated (61 of 99 from one source). Four other candidate
  relations lacked independent agreement and received no label.
- `real/pairs.jsonl` preserves all 37 directed pairs in registry order, with
  1,532 agreed unchanged-document controls. Check the same source bytes and
  the same direct link and destination path on both sides. Each control expects
  no alert at the specified use. The 40 additional occurrences counted under
  `unconfirmed` have no expected outcome. These controls cover specific uses.
  Do not infer the absence of other broken references or measure drift recall
  from this control set alone.

For scoring, retain extra predictions, duplicate outputs, missed uses and
unsupported cases. Collect every page at the same graph version. A label must
never influence discovery, extraction or resolution.
