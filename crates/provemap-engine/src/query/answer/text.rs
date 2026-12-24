//! The text cross-check of `users` and `impact` (spec 0003, "Text cross-check"): every line of a file of code or
//! documents that holds a name of what is asked about is accounted for by the graph, only mentions it, or is open.
//! Lines come from disk, so a file that changed or that the graph does not hold yet is searched too.

use super::lex::inside;
use super::places::{Open, Places, rank, why};
use super::source::{Doc, Files, Info};
use super::*;
use crate::detect::{Kind, detect, kind_of};
use crate::discover::{Admission, Rules};
use crate::index::Extractor;
use crate::role;
use rayon::prelude::*;
use std::sync::Arc;

/// A character that continues a name: a match beside one is another name.
fn continues(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The byte offsets at which `name` stands as a whole name.
pub(super) fn occurrences<'t>(text: &'t str, name: &'t str) -> impl Iterator<Item = usize> + 't {
    text.match_indices(name).map(|m| m.0).filter(|&at| {
        !text[..at].chars().next_back().is_some_and(continues)
            && !text[at + name.len()..]
                .chars()
                .next()
                .is_some_and(continues)
    })
}

/// Whether a file that no extractor reads may still use a name: a program or markup, not data.
fn is_source(path: &str) -> bool {
    let language = detect(path, "");
    matches!(kind_of(language), Some(Kind::Programming | Kind::Markup)) || language == "sql"
}

/// The files admitted to the graph that it does not hold: new ones. Directories only are listed; the ignore rules
/// are asked about a directory and about a file the graph does not know.
fn new_files(root: &Root, known: &HashSet<&str>, rules: &mut Rules<'_>) -> Vec<String> {
    let mut found = vec![];
    let mut directories = vec![String::new()];
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(root.path().join(&directory)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = if directory.is_empty() {
                name
            } else {
                format!("{directory}/{name}")
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if rules.admit_dir(&path) == Admission::Admitted {
                    directories.push(path);
                }
            } else if !known.contains(path.as_str()) && rules.admit(&path) == Admission::Admitted {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Loads every file a name could be used in, and warns of those that cannot be.
fn load(files: &mut Files, found: &mut Places) -> Result<Vec<Arc<Doc>>> {
    let stored = files.stored()?;
    let skipped: Vec<(String, String)> =
        serde_json::from_str(store::meta(files.c, "skipped")?.as_deref().unwrap_or("[]"))
            .map_err(|e| StoreError::Corrupt(e.to_string()))?;
    let root = files.root;
    let known: HashSet<&str> = stored
        .keys()
        .map(String::as_str)
        .chain(skipped.iter().map(|s| s.0.as_str()))
        .collect();
    let mut rules = Rules::new(root);
    let new = new_files(root, &known, &mut rules);
    let mut wanted: Vec<(String, Option<Info>, bool)> =
        new.into_iter().map(|p| (p, None, false)).collect();
    let owners = crate::markdown::mixed();
    for (path, reason) in &skipped {
        let quoted = role::quotable(owners.language(path));
        match reason.as_str() {
            // Code and documents past the indexing cap are still text.
            "too_large" if quoted => wanted.push((path.clone(), None, true)),
            // What holds no text holds no use.
            "binary" | "missing" => {}
            _ if quoted || is_source(path) => found.warnings.unread(path, reason),
            _ => {}
        }
    }
    wanted.extend(
        stored
            .iter()
            .map(|(path, info)| (path.clone(), Some(info.clone()), false)),
    );
    wanted.sort_by(|a, b| a.0.cmp(&b.0));
    files.retain(&wanted.iter().map(|w| w.0.as_str()).collect());
    let paths: Vec<String> = wanted.iter().map(|w| w.0.clone()).collect();
    files.load_all(wanted);
    let mut docs = vec![];
    for path in paths {
        match files.load(&path)? {
            Ok(doc) => docs.push(doc),
            // A file that is gone holds no use; a link it had is named by the pass over the links.
            Err("missing") => {}
            Err(why) => {
                if stored.get(&path).is_none_or(|i| i.role != role::DATA) || is_source(&path) {
                    found.warnings.unread(&path, why);
                }
            }
        }
    }
    Ok(docs)
}

/// The offsets of the names asked about in one file.
type Hits<'n> = (Arc<Doc>, Vec<(usize, &'n String)>);

/// What the graph says about one site.
struct Site {
    status: String,
    reason: Option<String>,
    targets: Vec<Key>,
    import: bool,
}

/// What the graph says about the sites and definitions of one name.
#[derive(Default)]
struct Name {
    /// The sites of the name, by path and offset.
    sites: HashMap<(String, usize), Site>,
    /// The definitions of the name, by path and offset.
    defs: HashMap<(String, usize), Key>,
}

/// A symbol an edge leads to: where its name is, and whether it is a local or a parameter.
#[derive(Clone, Copy)]
struct Target {
    at: usize,
    local: bool,
}

fn offset(n: i64) -> usize {
    usize::try_from(n).unwrap_or_default()
}

fn facts(c: &Connection, name: &str, targets: &mut HashMap<Key, Target>) -> Result<Name> {
    let mut facts = Name::default();
    let mut statement = c.prepare_cached(
        "SELECT s.path, s.start, e.status, e.reason, t.path, t.kind, t.qualified_name, t.ordinal, s.kind
         FROM sites AS s
         LEFT JOIN edges AS e ON e.site_path = s.path AND e.site_start = s.start AND e.site_end = s.end
             AND e.site_kind = s.kind
         LEFT JOIN edge_targets AS t ON t.site_path = s.path AND t.site_start = s.start AND t.site_end = s.end
             AND t.site_kind = s.kind
         WHERE s.name = ?1",
    )?;
    let mut rows = statement.query([name])?;
    while let Some(r) = rows.next()? {
        let kind: String = r.get(8)?;
        let site = facts
            .sites
            .entry((r.get(0)?, offset(r.get(1)?)))
            .or_insert(Site {
                status: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                reason: r.get(3)?,
                targets: vec![],
                import: kind.starts_with("imports."),
            });
        if let Some(path) = r.get::<_, Option<String>>(4)? {
            site.targets.push(Key {
                path,
                kind: r.get(5)?,
                qualified_name: r.get(6)?,
                ordinal: r.get(7)?,
            });
        }
    }
    let mut statement = c.prepare_cached(&format!(
        "SELECT path, kind, qualified_name, ordinal, name_start, {} FROM symbols AS s WHERE name = ?1",
        local_sql("s")
    ))?;
    let mut rows = statement.query([name])?;
    while let Some(r) = rows.next()? {
        let key = Key {
            path: r.get(0)?,
            kind: r.get(1)?,
            qualified_name: r.get(2)?,
            ordinal: r.get(3)?,
        };
        let target = Target {
            at: offset(r.get(4)?),
            local: r.get(5)?,
        };
        facts
            .defs
            .insert((key.path.clone(), target.at), key.clone());
        targets.insert(key, target);
    }
    Ok(facts)
}

/// What one occurrence of a name in code is.
enum Verdict {
    /// A use the links list, or the definition itself.
    Listed,
    /// Accounted for: something else of the name.
    Explained,
    /// A local or parameter of the file, at this offset.
    Local(usize),
    Open(&'static str, &'static str),
    /// Nothing stored says what it is.
    Unknown,
}

struct Judge<'a> {
    /// The definitions asked about and the proven bindings that stand for them.
    known: &'a HashSet<Key>,
    targets: HashMap<Key, Target>,
    candidates: usize,
}

impl Judge<'_> {
    fn target(&self, name: &Name, key: &Key, path: &str) -> Verdict {
        if self.known.contains(key) {
            Verdict::Listed
        } else if is_binding(&key.kind) {
            // The binding stands for something else only when its own site is proven to lead there.
            let proven = self.targets.get(key).is_some_and(|binding| {
                name.sites
                    .get(&(key.path.clone(), binding.at))
                    .is_some_and(|site| site.status == "resolved")
            });
            if proven {
                Verdict::Explained
            } else {
                Verdict::Open("text", "import not proven")
            }
        } else {
            match self.targets.get(key) {
                // a name of the file taken apart of something is a member of it, at module level too
                Some(t) if t.local || key.path == path => Verdict::Local(t.at),
                _ => Verdict::Explained,
            }
        }
    }

    fn judge(&self, name: &Name, doc: &Doc, at: usize) -> Verdict {
        let path = doc.path.as_str();
        let place = (path.to_owned(), at);
        if let Some(site) = name.sites.get(&place) {
            let targets = &site.targets;
            let known = targets.iter().any(|t| self.known.contains(t));
            return match site.status.as_str() {
                "resolved" => targets
                    .first()
                    .map_or(Verdict::Explained, |t| self.target(name, t, path)),
                "candidate" if known => Verdict::Listed,
                // A list cut at its limit may have left out what is asked about.
                "candidate" if targets.len() >= self.candidates => {
                    Verdict::Open("text", "several targets")
                }
                "candidate" if targets.iter().any(|t| is_binding(&t.kind)) => {
                    Verdict::Open("text", "import not proven")
                }
                "candidate" if by_name_alone(&doc.info.language, site.reason.as_deref()) => {
                    Verdict::Open("text", why(site.reason.as_deref()))
                }
                "candidate" => Verdict::Explained,
                _ if site.import => Verdict::Open("import", "not proven"),
                _ => Verdict::Open("text", why(site.reason.as_deref())),
            };
        }
        match name.defs.get(&place) {
            Some(key) if self.known.contains(key) => Verdict::Listed,
            Some(key) if is_binding(&key.kind) => Verdict::Open("import", "not proven"),
            Some(key) => self.target(name, key, path),
            None => Verdict::Unknown,
        }
    }
}

/// Whether a candidate set was gathered by the name alone, so that what it does not hold is not ruled out: every set
/// of a tier-1 adapter, and a member of an unknown receiver in TypeScript. Rust's sets follow its syntax and paths.
fn by_name_alone(language: &str, reason: Option<&str>) -> bool {
    match language {
        "go" | "java" | "javascript" | "python" => true,
        "typescript" | "tsx" => reason == Some("receiver_unknown"),
        _ => false,
    }
}

/// What a name in code is that nothing stored explains: a mention, or an open use.
fn classify(
    files: &Files,
    doc: &Doc,
    at: usize,
) -> std::result::Result<&'static str, (&'static str, &'static str)> {
    let lex = files.lex(doc);
    let in_macro = inside(&lex.macros, at);
    if inside(&lex.comments, at) {
        Ok("comment")
    } else if inside(&lex.strings, at) {
        // Rust formats a constant or a variable named in braces inside the string of a macro.
        if in_macro && doc.text()[..at].ends_with('{') {
            Err(("text only", "inside a macro"))
        } else {
            Ok("string")
        }
    } else if inside(&lex.imports, at) {
        Err(("import", "not proven"))
    } else if in_macro {
        Err(("text only", "inside a macro"))
    } else if inside(&lex.errors, at) {
        Err(("text", "unparsed"))
    } else {
        Err(("text", "no reference recorded"))
    }
}

/// What is asked about, beyond the names: those that are only members with the types they belong to, and each name as
/// its subject line writes it.
pub(super) struct Members {
    pub names: BTreeSet<String>,
    pub containers: BTreeSet<String>,
    pub shown: BTreeMap<String, String>,
}

/// The other name an import gives `name` at `at`: `name as other` in an import statement, or `name: other` in what is
/// taken apart of `import()` or `require()`.
fn aliased(files: &Files, doc: &Doc, at: usize, name: &str) -> Option<String> {
    let lex = files.lex(doc);
    let rest = doc.text()[at + name.len()..].trim_start();
    let rest = if inside(&lex.imports, at) {
        rest.strip_prefix("as")?.strip_prefix(char::is_whitespace)?
    } else if taken_from_import(doc.text(), &lex.patterns, at) {
        rest.strip_prefix(':')?
    } else {
        return None;
    };
    let other: String = rest
        .trim_start()
        .chars()
        .take_while(|&c| continues(c) || c == '$')
        .collect();
    (!other.is_empty() && other != name).then_some(other)
}

/// Whether `at` is in a pattern that takes apart what `import()` or `require()` gives.
fn taken_from_import(text: &str, patterns: &[(usize, usize)], at: usize) -> bool {
    patterns.iter().filter(|r| r.0 <= at && at < r.1).any(|r| {
        text[r.1..].trim_start().strip_prefix('=').is_some_and(|v| {
            let v = v.trim_start();
            let v = v.strip_prefix("await ").unwrap_or(v).trim_start();
            v.starts_with("import(") || v.starts_with("require(")
        })
    })
}

/// The names a Python file gives, with `import`, to modules that are no part of the repository, and never uses bare.
fn outside_modules(files: &Files, doc: &Doc, inner: &HashSet<&str>) -> Vec<String> {
    if doc.info.language != "python" {
        return vec![];
    }
    let lex = files.lex(doc);
    let text = doc.text();
    lex.imports
        .iter()
        .filter_map(|&(start, end)| text[start..end].strip_prefix("import "))
        .flat_map(|list| list.split(','))
        .filter_map(|part| {
            let mut words = part.split_whitespace();
            let root = words.next()?.split('.').next()?;
            let bound = match (words.next(), words.next()) {
                (Some("as"), Some(other)) => other,
                _ => root,
            };
            (!inner.contains(root)).then(|| bound.to_owned())
        })
        .filter(|bound| {
            occurrences(text, bound).all(|at| {
                inside(&lex.imports, at)
                    || inside(&lex.comments, at)
                    || inside(&lex.strings, at)
                    || text[at + bound.len()..].trim_start().starts_with('.')
            })
        })
        .collect()
}

/// Whether what stands at `at` follows `module.`, at the start of a chain.
fn follows(text: &str, at: usize, module: &str) -> bool {
    text[..at]
        .strip_suffix('.')
        .and_then(|t| t.strip_suffix(module))
        .is_some_and(|t| {
            !t.chars()
                .next_back()
                .is_some_and(|c| continues(c) || c == '.')
        })
}

fn open_row(found: &mut Places, doc: &Doc, at: usize, open: (&'static str, &'static str)) {
    let line = doc.line(at);
    let place = (rank(&doc.info.role), doc.path.clone(), line);
    let entry = found.open.entry(place).or_insert_with(|| Open {
        level: open.0,
        reason: Some(open.1),
        test: doc.in_test(at),
        source: render::source(doc, line),
    });
    // what else the line of an import holds is not lost under it
    if entry.level == "import" && open.0 != "import" {
        (entry.level, entry.reason) = (open.0, Some(open.1));
    }
}

/// Adds the lines of one file that use the name its import gives what is asked about.
fn alias_uses(
    files: &Files,
    doc: &Doc,
    alias: &str,
    known: &HashSet<Key>,
    found: &mut Places,
) -> Result<()> {
    let mut targets = HashMap::new();
    let facts = facts(files.c, alias, &mut targets)?;
    let judge = Judge {
        known,
        targets,
        candidates: crate::settings::get().graph.rust.max_candidates,
    };
    for at in occurrences(doc.text(), alias) {
        let lex = files.lex(doc);
        // the import itself is listed under the name it takes
        if inside(&lex.imports, at)
            || taken_from_import(doc.text(), &lex.patterns, at)
            || facts.defs.contains_key(&(doc.path.clone(), at))
        {
            continue;
        }
        let verdict = if doc.changed {
            Verdict::Unknown
        } else {
            judge.judge(&facts, doc, at)
        };
        let level = match verdict {
            Verdict::Listed | Verdict::Explained => continue,
            // a local of the file is this name only when the import itself binds it
            Verdict::Local(declared) if !inside(&lex.patterns, declared) => continue,
            Verdict::Local(_) => "text",
            Verdict::Open(level, _) => level,
            Verdict::Unknown => match classify(files, doc, at) {
                Ok(kind) => {
                    let place = (rank(&doc.info.role), doc.path.clone(), doc.line(at));
                    found.mentions.insert(place, kind);
                    continue;
                }
                Err((level, _)) => level,
            },
        };
        open_row(found, doc, at, (level, "not proven"));
    }
    Ok(())
}

/// Adds to `found` every line that names one of `names`, or another name an unproven import gives one of them, and
/// that the links did not list.
pub(super) fn search(
    files: &mut Files,
    names: &BTreeSet<String>,
    members: &Members,
    known: &HashSet<Key>,
    found: &mut Places,
) -> Result<()> {
    let docs = load(files, found)?;
    // The modules an `import` can find in the repository: its directories and the names of its Python files.
    let inner: HashSet<&str> = docs
        .iter()
        .flat_map(|doc| {
            let mut parts: Vec<&str> = doc.path.split('/').collect();
            let file = parts.pop().and_then(|f| f.split_once('.'));
            parts.extend(file.filter(|f| f.1.starts_with("py")).map(|f| f.0));
            parts
        })
        .collect();
    let mut aliases = BTreeMap::new();
    let mut elsewhere: BTreeSet<(u8, String, usize)> = BTreeSet::new();
    let hits: Vec<Hits> = docs
        .par_iter()
        .filter_map(|doc| {
            let mut at: Vec<(usize, &String)> = names
                .iter()
                .flat_map(|name| occurrences(doc.text(), name).map(move |at| (at, name)))
                .collect();
            at.sort_unstable();
            (!at.is_empty()).then(|| (doc.clone(), at))
        })
        .collect();
    let mut targets = HashMap::new();
    let mut by_name: HashMap<&String, Name> = HashMap::new();
    for name in names {
        let facts = facts(files.c, name, &mut targets)?;
        by_name.insert(name, facts);
    }
    let judge = Judge {
        known,
        targets,
        candidates: crate::settings::get().graph.rust.max_candidates,
    };
    // Files of code with an occurrence nothing stored explains are parsed, side by side.
    let unexplained: Vec<&Arc<Doc>> = hits
        .iter()
        .filter(|(doc, at)| {
            !doc.changed
                && doc.info.role != role::DATA
                && doc.info.role != role::DOCUMENT
                && at.iter().any(|(at, name)| {
                    let facts = &by_name[name];
                    let place = (doc.path.clone(), *at);
                    !facts.sites.contains_key(&place) && !facts.defs.contains_key(&place)
                })
        })
        .map(|h| &h.0)
        .collect();
    {
        let files = &*files;
        unexplained.iter().for_each(|doc| {
            files.lex(doc);
        });
    }
    let mut data = (0, 0);
    for (doc, at) in &hits {
        let path = &doc.path;
        if doc.info.role == role::DATA {
            if is_source(path) {
                found.warnings.unread(path, "language not indexed");
            } else {
                let lines: BTreeSet<usize> = at.iter().map(|(at, _)| doc.line(*at)).collect();
                data = (data.0 + lines.len(), data.1 + 1);
            }
            continue;
        }
        if doc.changed {
            found.warnings.changed(path);
        }
        if members
            .containers
            .iter()
            .any(|c| occurrences(doc.text(), c).next().is_some())
        {
            found.near.insert(path.clone());
        }
        let modules = if at.iter().any(|(_, name)| members.names.contains(*name)) {
            outside_modules(files, doc, &inner)
        } else {
            vec![]
        };
        for &(at, name) in at {
            let line = doc.line(at);
            let place = (rank(&doc.info.role), path.clone(), line);
            if doc.info.role == role::DOCUMENT {
                found.mentions.insert(place, "document");
                continue;
            }
            let verdict = if doc.changed {
                Verdict::Open("text", "changed since indexed")
            } else {
                judge.judge(&by_name[name], doc, at)
            };
            let open = match verdict {
                Verdict::Listed | Verdict::Explained => continue,
                // A name bound by taking something apart is a member of it, so it may be what is asked about.
                Verdict::Local(declared) => {
                    if !inside(&files.lex(doc).patterns, declared) {
                        continue;
                    }
                    let text = doc.line_text(doc.line(declared));
                    if !(text.contains("import(") || text.contains("require(")) {
                        ("text", "not proven")
                    } else if at == declared {
                        // the binding itself is an import line, not a use
                        ("import", "not proven")
                    } else {
                        ("text", "bound by import()")
                    }
                }
                Verdict::Open(level, reason) => (level, reason),
                Verdict::Unknown => match classify(files, doc, at) {
                    Ok(kind) => {
                        found.mentions.insert(place, kind);
                        continue;
                    }
                    Err(open) => open,
                },
            };
            if members.names.contains(name) && modules.iter().any(|m| follows(doc.text(), at, m)) {
                elsewhere.insert(place);
                continue;
            }
            if let Some(other) = aliased(files, doc, at, name) {
                aliases
                    .entry((path.clone(), other))
                    .or_insert((doc.clone(), name.clone(), line));
            }
            open_row(found, doc, at, open);
        }
    }
    found.data = data;
    for ((path, alias), (doc, name, line)) in aliases {
        let note = format!(
            "{} is an alias of {} ({}:{line})",
            render::name_token(&alias),
            render::name_token(members.shown.get(&name).unwrap_or(&name)),
            render::path_token(&path)
        );
        found.aliases.push((path, note));
        alias_uses(files, &doc, &alias, known, found)?;
    }
    // a line that holds more than another item stays
    found.elsewhere = elsewhere
        .iter()
        .filter(|at| !found.uses.contains_key(*at) && !found.open.contains_key(*at))
        .count();
    // A line that is listed as a use, an import or an open place is not listed again for a mention on it.
    let Places {
        mentions,
        uses,
        open,
        imports,
        ..
    } = found;
    mentions.retain(|at, _| {
        !uses.contains_key(at)
            && !open.contains_key(at)
            && !imports
                .get(&(at.0, at.1.clone()))
                .is_some_and(|lines| lines.contains(&at.2))
    });
    Ok(())
}

/// Splits the functions on the way of an impact walk that have no linked user: `no user` when the only lines that
/// name them define something, else an open end of the walk.
pub(super) fn ends(files: &Files, lone: Vec<Key>, found: &mut Places) -> Result<()> {
    let mut ends = vec![];
    for key in lone {
        if let Some(def) = super::subject::def_of(files.c, &key)? {
            ends.push(def);
        }
    }
    let names: BTreeSet<&str> = ends.iter().map(|d| d.name.as_str()).collect();
    let docs: Vec<&Arc<Doc>> = files
        .docs()
        .filter(|d| d.info.role != role::DATA && d.info.role != role::DOCUMENT)
        .collect();
    let lines: BTreeMap<&str, usize> = names
        .par_iter()
        .map(|&name| {
            let lines = docs
                .iter()
                .map(|doc| {
                    let lines: BTreeSet<usize> = occurrences(doc.text(), name)
                        .map(|at| doc.line(at))
                        .collect();
                    lines.len()
                })
                .sum();
            (name, lines)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .collect();
    let mut defined = files.c.prepare_cached(
        "SELECT count(*) FROM (SELECT DISTINCT path, name_start FROM symbols WHERE name = ?1)",
    )?;
    for def in &ends {
        let definitions: i64 = defined.query_row([&def.name], |r| r.get(0))?;
        let shown = super::subject::display(&def.key);
        if lines[def.name.as_str()] <= offset(definitions) {
            let line = files.stored_line(&def.key.path, def.name_start)?;
            found.no_user.push(format!(
                "{}  {}:{line}",
                render::name_token(&shown),
                render::path_token(&def.key.path)
            ));
        } else {
            found.open_ends.insert(render::name_token(&shown));
        }
    }
    Ok(())
}
