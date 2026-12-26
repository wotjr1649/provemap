# Guidance for agents: when `explore` helps

Text an owner can give an agent that has provemap's MCP server. It describes and gives no order. Nothing installs it.

---

`explore` (provemap) answers from an index of this repository's links, not only from text.

It is the better tool for relations: who uses X (`view=users`), what X uses (`view=uses`), what a change to X affects and
which tests reach it (`view=impact`), how A reaches B (`A -> B`), and what a file holds (`view=outline`). One answer gives
files and line numbers, with source lines as far as they fit. The answers of `users` and `impact` say whether the list is
complete; in `impact` that is said of the direct users, and the indirect ones are listed without that claim.

A name you would otherwise look for with `grep`, `rg`, `findstr` or `Select-String` to see who uses it is what
`view=users` answers: it includes that text search over the files provemap reads. Of a data file the matching lines are
only counted, and an untracked file that git ignores is not searched.

`rg` is better for exact text: error messages, configuration values, log strings, and files of languages provemap does not
index.

A name is written as in code: `name`, `Type::method`, `file:name`. Files just edited go in `fresh_paths`. With
`wait_ms` the answer waits up to that long for the index to hold them; without it, it does not wait.
