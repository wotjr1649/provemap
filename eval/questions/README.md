# Question suite (change 0003, G1)

One file per tree: `<tree>.toml`. `baseline.toml`, `cost.toml` and `floor.toml` are records, not question files. A fact
was read from the source at the pinned commit, never taken from a provemap answer; a second person checks it.

## Run

```text
provemap-eval questions --bin <provemap> --repo provemap=. --repo codegraph=<clone> --repo graphify=<clone> \
    --repo spannercg=<clone> [--step 1|2 | --not-worse-than <record>] [--record <file>] [--questions <file>]
```

Each `--repo` is a local git repository that holds the pinned commit. The tree is cloned into a temporary directory,
indexed and asked; nothing of it is built or run, and a tree that `eval/corpora.toml` holds out is refused. Without
`--step` the run prints a table and `BASELINE (not a pass)`. `--record <file>` writes the verdicts with the commits, the
binary's hash, the tool versions and the digest of each question file.

With `--step N` it judges only the whole suite (31 recorded questions of which 22 are due at step 1 and 30 at step 2, at
least 12 added, at least 10 unseen, a `--repo` for every tree) and otherwise fails, naming what is absent. It then fails
unless every `recorded` question of steps 1 to N is correct, no answer is wrong, and 60% (N = 1) or 85% (N = 2) of the
`added` and of the `unseen` questions are correct. The run prints the provenance and the question digests with
`step N met` or `step N not met`. Each question is asked once; an `ambiguous` answer is not followed up.

## The floor

`floor.toml` is what `--record` wrote for the product and scorer of one commit (named in its header). The job `questions`
of `ci` runs `--not-worse-than eval/questions/floor.toml`: the recorded and added questions are compared by id, and the
run fails where one scores lower than the record (correct, partial, none, wrong, from best to worst) or is in only one of
the two. It also fails, before a tree is asked, unless the questions are the 31 recorded and at least 12 added of spec G1,
since a question gone from the files and from the record alike would not be missed by comparing them. The unseen
questions are not compared, and the question digests are not checked.

A rise passes and says to renew. To renew:

1. Build `provemap` and `provemap-eval` in release from a clean commit.
2. Run the command above with `--not-worse-than eval/questions/floor.toml --record <candidate>`, the candidate outside
   `eval/questions` (any other `.toml` file there is read as a question file). A comparison that fails writes no
   record.
3. Check that `product_sources_changed` and `eval_sources_changed` in its header are `false`, read its difference from
   `floor.toml`, and replace `floor.toml` with it.

A mark is lowered in it only with the owner's approval. `--record` without `--not-worse-than` compares with nothing.

## Cost figures

`cost.toml` holds reference figures of one busy machine. "Not worse than today" (G5) is judged by running the binary of
`main` from before step 1 and the new one alternately in the same session, never against the stored figures (the second
`--bin` for that comes with step 1d).

## Scoring

Only what ends inside the answer budget counts, rows and statements alike: 4,000 characters with a view, 12,000 without.

A **use** is a line of code that uses the item or items the question asks about, by the name or through an import alias
(the alias stands for its definition): not an import (a binding from a dynamic `import()` is one), definition, comment,
string, document or `data` line, and a line with two uses is one. A line that takes the value is a use; a use of a
variable or parameter that holds it is not. `total` and the `lines` under `file` count uses; a stated total counts
linked uses. What `omitted` and a count per test file stand for is said below.

- **correct**: every fact is there, those with `need = "link"` as a link to their `to`, and nothing is wrong.
- **partial**: something is missing or only listed, and the answer says where: it lists the place without a link, a
  warning names the missing file, or it says in `omitted` how many places it left out, at least as many as are missing.
  A bare `truncated` excuses nothing, with or without a `total`.
  `omitted U uses, O other lines` counts the lines left out or only counted. U: those that are or may be uses: the
  levels `exact`, `scoped` and `possible` and the `text` lines in code. O: the rest: comment, string, document and
  import lines, and matches the answer shows to be another definition. In a question of the view `users`, `uses`,
  `impact` or `path`, with or without `total`, only U excuses a missing use; in the other views U and O count together.
  Indirect users left out have their own line, and the lines of `data` files are only counted in theirs. The count counts
  only when it can be true: the places the answer shows of the question and under `wrong` (in any status, at any depth)
  plus it do not exceed the question's `total` plus its `wrong` places.
- **wrong**: a fact is missing with no such sign (an empty answer included), a place under `wrong` is shown as a link, a
  link from a fact's line leads to another target, the stated total is wrong, or the answer says `complete` although a
  fact is missing, a `link` fact is only listed, a place was left out or only counted, a place is shown without its
  line, or (views users, uses, impact, path) any fact or listed line is named without a link. `complete` means what
  spec.md says: every place is shown with its line.
- **none**: a refusal or `not_found` that says so.

A stated total counts linked uses, so it is wrong when it is above the question's `total`, or below the number of
places of the question (listed test lines included) that the answer itself shows as links inside the budget. Links to
other places, such as indirect users, are not counted.

### The two forms of an answer

An answer whose first line starts with `explore ` is read by the text form of step 1c (docs/architecture.md, "The text
form of an answer"), and only the lines that end inside the budget with their newline count. Any other answer is read
as today's compact JSON. The rules above are the same for both. In the text form:

- A link is a row under a file path whose level is `exact`, `scoped` or `import`, with or without a reason after it;
  `import, not proven` is none. A row of the open list, of the comments, strings and documents, or of a list of
  definitions, `also named` among them, is a listed place.
- In a question of the view `users`, `uses`, `impact` or `path`, a row of the comments, strings and documents meets no
  fact and no line of a test file: the answer says it is no use.
- A fact's `symbol` is the name the place uses: the definition asked about or an alias a note names, the name used in a
  `uses` or `path` row, the definition in an `outline` row, the reference in a `drift` row, the name after `via` in an
  indirect row. A row that numbers a subject (`exact:2`) takes only the aliases whose note names that subject as its
  line writes it, and two subjects written the same share them; a row without a number takes every alias its file binds.
- A count per test file (`N lines` under `test lines, exact:` or `scoped:`) stands for that many of the file's listed
  lines, so it can complete the file's entry. Counts under other levels stand for no line of the file. Line numbers in place
  of the count under `test lines, text:` are listed places without a link. A file has one count for a level; a
  repeat says nothing. The counts of a file stand only when they can be true: with the lines of the file the answer
  shows, they are no more than the lines of the file the question knows (listed, facts and `wrong`).
- `complete` is wrong, beside the rules above, when the answer itself says that something is open: a warning, an open
  row, a row of a view of uses that is no link, or `NOT complete`. In the JSON form, a warning list that is not empty or
  counts above 0 does, also beyond the budget; an entry of it excuses a missing fact only when it names the gap and ends
  inside the budget. It is wrong when a place was left out or only counted. A `cut` line that names only `source lines`
  and `definition names` leaves nothing out; any other stage, a word the scorer does not know included, does.
- The stated total is the `M lines` of the summary, and a warning is `changed since indexed:`, `not read (why):` with a
  list of files, or `not read:` with one. A file the list only counts (`N more`) is not named.
  A `not read (unparsed):` entry with lines (`path:N-M,N`) excuses only a missing fact that has one place in `at`, on
  one of those lines (lines only counted and a list that does not read cover nothing), so no fact with several places or
  a bare path and no line under `file`.
- A last line without its newline is torn and does not count.

## Writing a question

```toml
tree = "example"            # the --repo name
repository = "https://github.com/owner/name"
commit = "0000000000000000000000000000000000000000"
licence = "MIT"
group = "unseen"            # recorded (default), added or unseen; --questions takes unseen files only

[[question]]
id = "U1"                   # unique across all files
type = "Q2"                 # Q1 to Q8 of the spec
step = 1                    # the step whose rules must answer it
text = "Who calls `parse`?"
query = "parse"             # the names in the question, or its words
view = "users"              # users, uses, impact, path, outline or drift; left out when there is none
total = 2                   # the number of uses; needed for Q2 and Q4
fact = [
  { at = ["src/a.rs:12"], symbol = "parse", need = "link" },   # the name on that line
  { at = ["src/b.rs:7"], symbol = "parse" },                   # listed: no rule can prove it
]
```

- `at` lists `path:line` places of which any one will do; `symbol` is the name written there. A bare path instead, such
  as `docs/a.md`, is met by a row of that file that shows the name.
- `need`: `link` only where a rule of the question's step can prove it; `listed` (default) otherwise.
- `to = "path:line"`: the definition a link from `at` must reach; needed for the links of a Q3 question and of each hop of
  a path. On a `link` fact it stands only in the view `uses` or `path` or with no view: the rows of the other views show
  no target, so no answer meets it, and the file is refused, also where another route of the question could be met.
  The loader looks at neither the query nor the tree: a file it takes can still hold a fact no answer meets.
- `first = true`: a named definition that stands before imports, locals and tests.
- `route = "a"`: one of several right answers, such as two shortest paths; every fact without a route and every fact of
  one route is enough. Each route is judged by itself and the best verdict counts. A question names no route or two, with
  as many facts each.
- `step` is needed for a `recorded` question; `step = 0` (no step answers it) needs a `note` that says why.
- `total` (the number of uses) is needed for a Q2 or Q4 question; without it a stated `omitted` cannot be checked.
- `file = [{ path, lines = [12, 30] }]` (test files of a question with more than 30 uses) lists the lines of a file
  that are uses, and only a row at a listed line counts for the file. A use there through an import alias is written as
  a fact.
- `file` and `wrong` are optional. A question with `total` lists under `wrong` the lines where another item of the same
  name is used as the asked item is (for a method, a call of that name), so that a link from them could be taken for
  it. `today` records the call the tools before step 1c got; it is not asked, but marks a question whose call `cost` repeats.
- A use is written once: no path stands twice under `file` and no line twice in `lines`, no fact or `wrong` place is a
  listed line (both may lie elsewhere in such a file), and no two facts or `wrong` places give one name on one line (a
  bare path is every line of its file), except facts of two routes or with two different `to` targets.
- With `total`, there is no `route`, every fact and `wrong` place is a `path:line`, a fact has one place in `at`, and no
  line stands twice among them, whatever the names and the `to`. Neither they nor `file` name what provemap reads as a
  Markdown document (such as `.md`, `.markdown` or `.scd`). `total` is the number of facts plus listed lines.

## Unseen questions

They are drawn from what agents really searched for and read (spec.md, "The unseen questions"), in sessions started for
this purpose only under the conditions of spec.md, "Commissioned sessions". The file is written by someone other than
the implementer, stays outside the repository with its drawer, holds no text of a session or an issue and is passed with
`--questions`; the implementer does not see it. The owner may add questions of their own.

The facts of unseen questions are made and checked as follows:

1. A new draw needs the owner's approval. Before the first question is drawn, its rules, the reasons for leaving a
   candidate out, the pool of candidates and its one random order are fixed.
2. Before the first fact, the drawn questions (wording, call, step, commit) are fixed, and for each kind of question
   what the sections above leave open (whether, in `uses`, a function declared inside the body or a call through an
   interface of the repository counts).
3. Two authors, neither the drawer nor the implementer, each make the facts without seeing the other's facts, tools or
   classifications. Before the seal, no one uses provemap, its index or its extractors for these questions, or sees what
   it answers on them. What a script says about a line is a proposal, not a finding.
4. The facts come from following the source, and each author keeps a ledger keyed by `path:line`. For a question that
   asks for a definition, every declaration of the name is read. For `users` and `impact`, a search for the name and its
   aliases then checks the ledger for gaps: every line it finds in the question's scope is entered, and a line left out
   has its reason, with the opening and closing lines of a comment or string. For the other views the body, the file or
   the functions on the way are read whole, not every line of the tree.
5. The drawer settles each difference from the source, not by majority. Also where there is none, the drawer checks in
   the surrounding source the lines left out or taken for definitions, checks for each `link` that a rule of the
   question's step proves it and that its target in the source is right, and looks from another starting point for what
   both authors missed (for `impact` from the tests in scope, for `path` from the other end).
6. The files are sealed by digest. The scored run needs an approval of its own from the owner, and the digests are
   compared again when it starts. Only the drawer puts the sealed questions to provemap, and only in that one scored run.
   An error found before the run in a fixed input or a sealed fact stops it and goes to the owner; one in a fact found
   after the run is reported and does not change the verdict.

A run prints and records of the group `unseen` only the digest of each file and the number of answers per verdict.
`--detail <file>` keeps for the one who drew them, in a new file (refused when it exists, lies in the git work tree of
`--suite` or is the `--record` file), a JSON record a line as the run goes: the two executables and each private file,
each unseen question's call before it is asked, its reply whole with the budget and how it was scored, why a file does
not load or a question could not be asked, and `complete`, without which the run broke off. It is not taken with
`--not-worse-than`: such a command is refused before anything is read or written, so the comparison and the detail file
are asked for in runs of their own.
