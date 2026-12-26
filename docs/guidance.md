# Guidance for agents: when `explore` helps

Text an owner can give an agent that has provemap's MCP server. It describes and gives no order. Nothing installs it.

---

`explore` (provemap) answers from an index of this repository's links, not only from text.

It is the better tool for relations: who uses X (`view=users`), what X uses (`view=uses`), what a change to X affects and
which tests reach it (`view=impact`), how A reaches B (`A -> B`), and what a file holds (`view=outline`). One answer gives
files, lines and source lines, and the answers of `users` and `impact` say whether the list is complete.

A name you would otherwise look for with `grep`, `rg`, `findstr` or `Select-String` to see who uses it is what
`view=users` answers: it includes that text search.

`rg` is better for exact text: error messages, configuration values, log strings, and files of languages provemap does not
index.

A name is written as in code: `name`, `Type::method`, `file:name`. Files just edited go in `fresh_paths`, so that the answer
waits for them.
