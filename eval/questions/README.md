# Question suite (change 0003, G1)

One file per tree: `<tree>.toml`. `baseline.toml` and `cost.toml` are records, not question files. A fact was read from
the source at the pinned commit, never taken from a provemap answer; a second person checks it.

## Run

```text
provemap-eval questions --bin <provemap> --repo provemap=. --repo codegraph=<clone> --repo graphify=<clone> \
    --repo spannercg=<clone> [--step 1|2] [--baseline eval/questions/baseline.toml] [--questions <file>]
```

Each `--repo` is a local git repository that holds the pinned commit. The tree is cloned into a temporary directory,
indexed and asked; nothing of it is built or run, and a tree that `eval/corpora.toml` holds out is refused. Without
`--step` the run prints a table and `BASELINE (not a pass)`.

With `--step N` it judges only the whole suite (31 recorded questions of which 25 are due at step 1 and 30 at step 2, at
least 12 added, at least 10 of the owner's, a `--repo` for every tree) and otherwise fails, naming what is absent. It then
fails unless every `recorded` question of steps 1 to N is correct, no answer is wrong, and 60% (N = 1) or 85% (N = 2) of
the `added` and of the `owner` questions are correct. Each question is asked once; an `ambiguous` answer is not followed up.

## Cost figures

`cost.toml` holds reference figures of one busy machine. "Not worse than today" (G5) is judged by running the binary of
`main` from before step 1 and the new one alternately in the same session, never against the stored figures (the second
`--bin` for that comes with step 1d).

## Scoring

Only what ends inside the answer budget counts, rows and statements alike: 4,000 characters with a view, 12,000 without.

- **correct**: every fact is there, those with `need = "link"` as a link to their `to`, and nothing is wrong.
- **partial**: something is missing or only listed, and the answer says where: it lists the place without a link, a
  warning names the missing file, or it says how many places it left out, at least as many as are missing (`omitted`, or
  a right `total` beside `truncated`). A bare `truncated` excuses nothing.
- **wrong**: a fact is missing with no such sign (an empty answer included), a place under `wrong` is shown as a link, a
  link from a fact's line leads to another target, the total is wrong, or the answer says `complete` although a fact is
  missing, a `link` fact is only listed, a place was left out or only counted, a place is shown without its line, or
  (views users, uses, impact, path) any fact is named without a link. `complete` means what spec.md says: every place is
  shown with its line.
- **none**: a refusal or `not_found` that says so, or a view today's tools do not have (path, outline).

The scorer reads today's JSON answers. The reader for the plain-text form of step 1 comes with that form, in step 1c, and
is reviewed as a gate; the `file` counts are then read from the stated count, and an answer that only counts a place
cannot say `complete`.

## Writing a question

```toml
tree = "example"            # the --repo name
repository = "https://github.com/owner/name"
commit = "0000000000000000000000000000000000000000"
licence = "MIT"
group = "owner"             # recorded (default), added or owner; --questions takes owner files only

[[question]]
id = "O1"                   # unique across all files
type = "Q2"                 # Q1 to Q8 of the spec
step = 1                    # the step whose rules must answer it
text = "Who calls `parse`?"
query = "parse"             # the names in the question, or its words
view = "users"              # users, uses, impact, path, outline or drift; left out when there is none
fact = [
  { at = ["src/a.rs:12"], symbol = "parse", need = "link" },   # the name on that line
  { at = ["docs/a.md"], symbol = "parse" },                    # a row of that file that shows the name
]
```

- `at` lists `path:line` places of which any one will do; `symbol` is the name written there.
- `need`: `link` only where a rule of the question's step can prove it; `listed` (default) otherwise.
- `to = "path:line"`: the definition a link from `at` must reach; needed for the links of a Q3 question and of each hop of a path.
- `first = true`: a named definition that stands before imports, locals and tests.
- `route = "a"`: one of several right answers, such as two shortest paths; every fact without a route and every fact of
  one route is enough. Each route is judged by itself and the best verdict counts. A question names two routes or none.
- `step` is needed for a `recorded` question; `step = 0` (no step answers it) needs a `note` that says why.
- `total`, `file = [{ path, uses }]` (test files of a question with more than 30 uses) and `wrong` are optional. `today`
  names the call today's tools get; without it the view decides.
- A plain-text question (question, tree, where the answer is) is turned into this form by someone other than the
  implementer, kept outside the repository and passed with `--questions`.
