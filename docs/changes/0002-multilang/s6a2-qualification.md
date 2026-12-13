# S6A.2 qualified development history pairs

2026-12-13 KST. This report records how the 40 frozen development selections of [s6a2-selection.md](s6a2-selection.md) were qualified and which 37 directed pairs the candidate list registers. The per-file evidence is [s6a2-qualification.tsv](s6a2-qualification.tsv). The record is static. No replay, label, score, product run or extraction took part in it, and nothing here counts toward A8.

## Result

| Project | Selections | Qualified directed pairs | Inverse collapsed | Excluded | Changed regular files | Equal regular files |
|---|---:|---:|---:|---:|---:|---:|
| markdown-api-guidelines | 20 | 17 | 17 | 3 | 22 | 434 |
| markdown-nomicon | 20 | 20 | 19 | 0 | 35 | 1,405 |
| Total | 40 | 37 | 36 | 3 | 57 | 1,839 |

- All 40 selections were checked, 20 per project. The 55 distinct endpoints were audited, 24 for api-guidelines and 31 for nomicon.
- The 40 selections hold 1,896 regular file comparisons. Of these, 57 changed and 1,839 are equal. The 57 changes have 114 byte intervals, one on each side. No file was added, removed or renamed.
- All 37 qualified pairs are eligible on their own. Counting the one inverse group once leaves 36. Either count meets the minimum of 20 distinct qualified pairs overall.
- The 37 pairs use 51 of the 55 endpoints. The four other endpoints belong to the excluded selections api-guidelines 1 to 3. They stay pinned, and the 55 pins were not changed.
- No identical ordered transition of stripped tree digests appears twice, so none is credited twice. Nomicon selections 17 and 18 are inverse transitions under two distinct commit pairs. Both stay registered and the two do not count as independent failures.
- API guidelines selections 1 to 3 change only `.github/workflows/deploy.yml`. All 17 admitted Markdown documents are identical on both sides of each. No document names that path or its directory. The workflow file is neither a document policy input nor a language or resolution input of the product. No witness for either route was found for these three rows. They are excluded, kept in the table with the disposition `excluded-workflow` and credited with nothing.

## Identities

| Item | Value |
|---|---|
| Input commit | [`8e2e9ed1652606e1c5457549032ae1e8a904e183`](https://github.com/wotjr1649/provemap/commit/8e2e9ed1652606e1c5457549032ae1e8a904e183), the merge of [PR #53](https://github.com/wotjr1649/provemap/pull/53) |
| Base list `eval/corpora.toml` at that commit | `AE4F1476DD7F765D6827EB4DA876D0C1B0839FB4CF7305C38DA13F3AA1EDA992` |
| Selection projection (40 lines in the selection record) | `5F3747B8FFD6689DE19F7FFB39DC0B937BB44D1B217EDEAE3620671A69E6545D` |
| Selection record file | `A2770F3D9E2BB05A522C3AC4D4BE6CBA2BBA31D0FB9DF2002F14197614358CC2` |
| Evidence table `s6a2-qualification.tsv` | `1B69A2D1E9C95D9F0F0FCC93A6B5DF1C5FCDFBAD97DED66C42283B6E7D56DF73` |
| 37 registered lines `project before after` | `290A36F651FB5AB61288ABA270EF74EC35AD0C365F215056514D778CED7A1AB0` |
| Independent reviewer | Codex, independent review 241, 2026-12-13 |
| Platform and tools | Windows 10.0.26300, PowerShell 7.6.10, GitHub CLI 2.96.0, Rust 1.100.1 |

The registered lines hash covers the 37 lines in registered order, each the project id, the before commit and the after commit separated by single spaces, encoded as UTF-8 with an LF after every line including the last. The registered order is the frozen traversal order, api-guidelines selections 4 to 20 and then nomicon selections 1 to 20.

## Reproduction

1. **Selection and direction.** The selection record lists the 40 rows as project, selection number, visit number, before commit and after commit. The direction is parent to child. For each row the child commit has exactly one parent, and that parent is the before commit. Visits, skipped merges and the walk rule are in the selection record. The api-guidelines walk took 63 visits with 43 merges skipped, and the nomicon walk took 92 visits with 72 merges skipped.
2. **Public commit provenance.** Every commit is a public commit of rust-lang/api-guidelines or rust-lang/nomicon. The selection used the repository commit records and an independent reconstruction from GraphQL commit metadata. The two agreed on all 157 observations, including the final parent records.
3. **Pins.** Each endpoint is a pin of `eval/corpora.toml`. The 55 endpoints are the 2 alternates and 53 additional history endpoints. Neither development primary is an endpoint of this selection. The `tree_digest` of a pin is the stripped BLAKE3 tree digest, and it is the value used for `before_tree` and `after_tree` in the table.
4. **Files.** A reader who fetches the pins with the evaluation tool can list the regular files of both trees. They compare every path and the SHA-256 of every file, with paths spelled case-exactly and written with `/`. The comparison finds the 1,896 positions, the 1,839 equal ones and the 57 changed ones. The table lists each changed one.
5. **Intervals.** For a changed file the interval is the outer changed envelope. It runs from the end of the longest common prefix to the start of the longest common suffix. The suffix may not overlap the prefix, and both ends are widened to UTF-8 character boundaries. It can contain equal text between two edits and it is not a minimal edit script.
6. **Pair lines.** A reader can rebuild the 37 lines from the selection record by dropping selections 1 to 3 of api-guidelines, and can check the hash above.

## Path and interval conventions

- Offsets are 0-based UTF-8 byte offsets without a byte order mark. Intervals are half-open `[start,end)`.
- Lines are 1-based and count LF or CRLF line ends. A non-empty interval reports the line of its first byte and the line of its last included byte, both inclusive.
- An empty interval `[p,p)` is an insertion or removal point. It reports one line, which is 1 plus the number of LF bytes strictly before `p`. There are 20 empty intervals among the 114.
- The first comparison showed seven disagreements on the lines of empty intervals. The earlier reviewer record had reported both lines around a line boundary. The single point above was adopted for the 20 empty intervals, and the lines of non-empty intervals and all byte offsets had matched from the start. After the correction all 114 intervals agree, and the table holds the adopted values.
- The table is UTF-8 without a byte order mark, with literal tabs, one header, 57 data rows, a final LF and no CR. Rows are sorted by project in frozen order, then by selection number, then by ordinal comparison of the path bytes. Every path is ASCII. The disposition is `document-edit` for 54 rows and `excluded-workflow` for 3 rows. Hashes are upper-case SHA-256 values of whole files and the tree digests and commits are lower-case.

## Qualification rules applied

A selection can qualify by one of two routes. Route (a) is an actual edit of an admitted Markdown document of the pinned tree. Route (b) is an actual document occurrence whose target or proof changes even though no document is edited, for example a file that a reference names appears, disappears or moves. A changed tree digest alone never qualified a row. All 37 qualified pairs qualify by route (a), through real document edits. Every included row independently meets route (a), so none needed route (b) alone. The sample has no added, removed or renamed file, and this record does not claim that no line, fragment or symbol proof changed inside an edited file. The three workflow-only rows were checked separately and no route (b) witness was found for them. The independent review applied the rules of the product to all 2,778 regular files of the 55 endpoints.

- **Policy, discovery and strict text.** Every file decoded as UTF-8 without a byte order mark. No file had a NUL byte in its first 8 KiB, a lone CR, or a size over the 4 MiB limit. The largest file has 37,893 bytes. No nested repository, reparse point or ignored input was seen.
- **Ignore rules.** Each tree has only its root `.gitignore`, with three distinct versions across the trees. Each pattern was checked against the paths of its tree, and none can match a changed document.
- **Name and shebang.** Every changed document has an exact `.md` path with its case preserved. Among the 2,423 Markdown file appearances no earlier filename rule overrides test 155 and none has a shebang that takes precedence. The trees do hold 18 shell files with shebangs, and they are not documents.
- **Language detection.** The `.md` extension has two candidates in the committed table, index 236 (GCC Machine Description) and index 436 (Markdown). The rules are test 155 for Markdown, test 156 for GCC Machine Description, and Markdown by default. All 2,423 Markdown-named file appearances matched test 155 within their first 4,096 BOM-less UTF-8 bytes. None reached test 156. An earlier draft named index 236 wrongly. This record uses the corrected name, and no classification or count depended on the wrong one.
- **Relevance without an event.** A document edit that changes only prose or a fenced example qualifies, and no new broken reference is claimed for it. Seven pairs (api-guidelines selections 5, 6, 8 and 9, and nomicon selections 8, 10 and 16) changed prose only, and no new event is inferred for them. The record gives no count of events for any pair.

## Availability witnesses

The sample must contain a real broken reference and an unaffected valid control. Two independently checked examples of a newly added local reference to an absent literal `.html` file exist, and two controls. Each is a finite input check and an existence witness. None is an event count.

| Case | Source and coordinates | Target | Reason |
|---|---|---|---|
| N5, nomicon selection 5 | `src/beneath-std.md`, line 32, bytes [1171,1215) after the change | absent `src/panic-handler.html` | The inline link occurrence is new. The target file is missing on both sides, and the repository contract has no generated-site fallback. |
| A13, api-guidelines selection 13 | `src/checklist.md`, usage at line 39, bytes [2468,2481), and its definition at line 106, bytes [6000,6045), both new | absent `src/documentation.html` | The shortcut reference is new and names a missing local file under the same rule. |
| A4 control, api-guidelines selection 4 | `src/SUMMARY.md`, line 3, bytes [11,28) | present `src/about.md` | Source and target bytes are identical on both sides. |
| A13 control, same edge as A13 | `src/SUMMARY.md`, line 3, bytes [11,28) | present `src/about.md` | Source and target bytes are identical on both sides. |

- The two controls have identical source files and different versions of `src/about.md`. Their target hashes differ, so they are not mixed.
- N5 was found by the reviewer in the blind pass. A13 was proposed afterwards and checked separately by the reviewer and the operator. A13 is not credited as an independent discovery.
- Both positives are added references to targets absent in both snapshots of each pair. The record makes no claim about a deleted formerly valid target or about a published website.

## Admission and what comes later

- **Admission.** This candidate registers the 37 pairs as list entries of the two development projects. They use existing pins only. The pairs are an input to later offline replay. Registration does not run it.
- **Prospective measurements.** Replay, equality of incremental and full builds, labels, drift sets, the heading golden, scoring and the extractor are later work. They need the separate decisions of the plan, and P7 remains.
- **A8.** The 37 pairs are candidates for the qualifying set of A8. No pair has been replayed, and no case counts yet.
- **Website.** No published or rendered site was consulted.

## Cross-checks

The independent static review 241 gave PASS for the 37 directed pairs with no open substantive finding. The operator compared 1,896 paths, both file hashes and the intervals across independent records. A later metadata reconciliation by the same reviewer agreed with 37 qualified directions, the 57 changed paths and the 114 intervals, with no unresolved difference. The reconciliation gives no weight to the stopped synthetic experiments of task 240.

## Limits

- The cache observations assume cooperative local custody and give no guarantee against privileged writers or races after the observation.
- The exhaustive population of newly broken references is not known, and no precision, recall or false alarm figure is claimed.
- Byte envelopes are not minimal edit scripts and can hold equal text.
- The table hash is that of the committed LF bytes. A Windows checkout with line end conversion enabled can show CRLF in the working copy of the table, and then the hash applies after LF is restored.
- Approval of this listing needs an independent review of the exact head, passing CI, the owner's approval naming the pull request and head, a merge and verification on main. Nothing in this report is such an approval.
