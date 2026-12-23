# Question suite (change 0003, G1)

One file per tree: `<tree>.toml`. `baseline.toml` and `cost.toml` are records, not question files. A fact was read from
the source at the pinned commit, never taken from a provemap answer; a second person checks it.

## Run

```text
provemap-eval questions --bin <provemap> --repo provemap=. --repo codegraph=<clone> --repo graphify=<clone> \
    --repo spannercg=<clone> [--step 1|2] [--baseline eval/questions/baseline.toml] [--questions <file>]
provemap-eval questions --answers <directory of ans_<name>.json>
```

Each `--repo` is a local git repository that holds the pinned commit. The tree is cloned into a temporary directory,
indexed and asked; nothing of it is built or run. Without `--step` the run prints a table and `BASELINE (not a pass)`.
With `--step N` it fails unless every `recorded` question of steps 1 to N is correct, no answer is wrong, and 60% (N = 1)
or 85% (N = 2) of the `added` and of the `owner` questions are correct.

## Scoring

Only what ends inside the answer budget counts: 4,000 characters with a view, 12,000 without.

- **correct**: every fact is there, those with `need = "link"` as a link, and nothing is wrong.
- **partial**: something is missing or only listed, and the answer says so: it lists the place as not linked, its list
  is cut, or a warning names the missing file.
- **wrong**: a fact is missing with no sign of it (an empty answer included), a place under `wrong` is shown as a link,
  the total is wrong, or the answer says complete and is not.
- **none**: a refusal or `not_found` that says so, or a view today's tools do not have (path, outline).

A cut name search (`explore`) is not by itself a sign that what was asked for is among the cut rows.

## Writing a question

```toml
tree = "example"            # the --repo name
repository = "https://github.com/owner/name"
commit = "0000000000000000000000000000000000000000"
licence = "MIT"
group = "owner"             # recorded (default), added or owner

[[question]]
id = "O1"                   # unique across all files
type = "Q2"                 # Q1 to Q8 of the spec
text = "Who calls `parse`?"
query = "parse"             # the names in the question, or its words
view = "users"              # users, uses, impact, path, outline or drift; left out when there is none
fact = [
  { at = ["src/a.rs:12"], symbol = "parse", need = "link" },   # the name on that line
  { at = ["docs/a.md"], symbol = "parse" },                    # anywhere in that file
]
```

- `at` lists `path:line` places of which any one will do; `symbol` is the name written there.
- `need`: `link` only where a rule of the question's step can prove it; `listed` (default) otherwise.
- `first = true`: a named definition that stands before imports, locals and tests.
- `route = "a"`: one of several right answers, such as two shortest paths; every fact without a route and every fact of one route is enough.
- `step` (1 or 2), `total`, `file = [{ path, uses }]` (test files of a question with more than 30 uses) and `wrong` are
  optional. `today` names the call today's tools get; without it the view decides.
- A plain-text question (question, tree, where the answer is) is turned into this form by someone other than the
  implementer, kept outside the repository and passed with `--questions`.
