//! The text cross-check of `users` and `impact` (spec 0003, "Text cross-check"): every line of a file of code or
//! documents that holds a name of what is asked about is accounted for by the graph, only mentions it, or is open.
//! Lines come from disk, so a file that changed or that the graph does not hold yet is searched too.

use super::lex::{holding, inside};
use super::places::{Open, Places, rank, why};
use super::source::{Doc, Files, Info, Warnings};
use super::*;
use crate::detect::{Kind, UNKNOWN, detect, kind_of};
use crate::discover::{Admission, Rules, refusal_of};
use crate::index::{Decoded, Extractor, decode};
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
pub(super) fn is_source(path: &str) -> bool {
    let language = detect(path, "");
    matches!(kind_of(language), Some(Kind::Programming | Kind::Markup)) || language == "sql"
}

/// Whether the indexer's own test says that the file is binary, as it is now.
pub(super) fn holds_no_text(root: &Root, path: &str) -> bool {
    let max = crate::settings::get().graph.inputs.max_file_bytes;
    root.read_up_to(path, max)
        .is_ok_and(|file| crate::index::is_binary(&file.bytes))
}

/// Whether the file can be read within the size cap, as it is now.
pub(super) fn within_cap(root: &Root, path: &str) -> bool {
    let max = crate::settings::get().graph.inputs.max_file_bytes;
    root.read_up_to(path, max).is_ok()
}

/// The files admitted to the graph that it does not hold: new ones. Directories only are listed; the ignore rules
/// are asked about a directory and about a file the graph does not know. What cannot be looked at or listed is warned
/// of.
fn new_files(
    root: &Root,
    known: &HashSet<&str>,
    rules: &mut Rules<'_>,
    warnings: &mut Warnings,
) -> Vec<String> {
    let mut found = vec![];
    // With each directory, whether a rule ignores it. An entry is decided from that, as discovery decides it: asking
    // about its path would decide every directory above it again, which was most of the time of an answer.
    let mut directories = vec![(String::new(), false)];
    while let Some((directory, ignored)) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(root.path().join(&directory)) else {
            warnings.unread(&format!("{directory}/"), "unavailable");
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = if directory.is_empty() {
                name.clone()
            } else {
                format!("{directory}/{name}")
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let is_dir = kind.is_dir();
            if !is_dir && known.contains(path.as_str()) {
                continue;
            }
            let (admission, _, ignored) = rules.entry(&path, &name, is_dir, ignored);
            if admission != Admission::Admitted {
                if admission == Admission::Unavailable {
                    let path = if is_dir { format!("{path}/") } else { path };
                    warnings.unread(&path, "unavailable");
                }
                continue;
            }
            if !is_dir {
                found.push(path);
            // a linked or placeholder directory is not entered; its listing already says which it is
            } else if entry.metadata().ok().and_then(|m| refusal_of(&m)).is_none() {
                directories.push((path, ignored));
            }
        }
    }
    found.sort();
    found
}

/// Loads every file a name could be used in, and warns of those that cannot be.
pub(super) fn load(files: &mut Files, found: &mut Places) -> Result<Vec<Arc<Doc>>> {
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
    let new = new_files(root, &known, &mut rules, &mut found.warnings);
    found.warnings.index_unknown |= rules.tracked_unknown().is_some();
    let mut wanted: Vec<(String, Option<Info>, bool)> =
        new.into_iter().map(|p| (p, None, false)).collect();
    let owners = crate::markdown::mixed();
    for (path, reason) in &skipped {
        let quoted = role::quotable(owners.language(path));
        match reason.as_str() {
            // Code and documents past the indexing cap are still text; one that is small now has changed.
            "too_large" if quoted => wanted.push((path.clone(), None, !within_cap(root, path))),
            // skipped then for holding no text, or for not being there: read again, but not while the indexer's own
            // test still says binary
            "binary" | "missing" if quoted || is_source(path) => {
                if !holds_no_text(root, path) {
                    wanted.push((path.clone(), None, false));
                }
            }
            // What holds no text holds no use.
            "binary" | "missing" => {}
            _ if quoted || is_source(path) => {
                if reason == "too_large" {
                    found.large.push(path.clone());
                }
                found.warnings.unread(path, reason);
            }
            // a data file; of one no language indexes (`.wasm`) nothing is said
            _ if detect(path, "") != UNKNOWN => {
                found.unread_data.push((path.clone(), reason.clone()));
            }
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
                    found.warnings.stale |= files.changed_since(&path, why)?;
                    found.warnings.unread(&path, why);
                    if why == "too_large" {
                        found.large.push(path);
                    }
                } else if detect(&path, "") != UNKNOWN {
                    found.unread_data.push((path, why.to_owned()));
                }
            }
        }
    }
    Ok(docs)
}

/// Warns of the data files a look could not read, for an answer that would otherwise say that nothing has what is
/// asked. No other answer names them: a line of a data file is no use of anything.
pub(super) fn warn_of_data(
    files: &Files,
    data: &[(String, String)],
    warnings: &mut Warnings,
) -> Result<()> {
    for (path, why) in data {
        warnings.stale |= files.changed_since(path, why)?;
        warnings.unread(path, why);
    }
    Ok(())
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
    /// The constants taken apart of `import()` or `require()`: open places themselves, so a link to one says nothing
    /// of what it stands for.
    taken: HashSet<Key>,
}

impl Judge<'_> {
    fn target(&self, name: &Name, key: &Key, path: &str) -> Verdict {
        if self.known.contains(key) {
            Verdict::Listed
        } else if key.path != path && self.taken.contains(key) {
            Verdict::Open("text", "import not proven")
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
                "candidate" => left_open(&doc.info.language, site.reason.as_deref(), targets)
                    .map_or(Verdict::Explained, |why| Verdict::Open("text", why)),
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

/// Why a set of candidates does not rule out what it does not name, or `None` where it is all the site can mean. `users`
/// and `path` both go by it: a line it leaves open is an open end of a path.
pub(super) fn left_open(
    language: &str,
    reason: Option<&str>,
    targets: &[Key],
) -> Option<&'static str> {
    // a list cut at its limit may have left out what is asked about
    if targets.len() >= crate::settings::get().graph.rust.max_candidates {
        Some("several targets")
    } else if targets.iter().any(|t| is_binding(&t.kind)) {
        Some("import not proven")
    } else if by_name_alone(language, reason) {
        Some(why(reason))
    } else {
        None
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
pub(super) fn classify(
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
    holding(patterns, at).is_some_and(|r| {
        text[r.1..].trim_start().strip_prefix('=').is_some_and(|v| {
            let v = v.trim_start();
            let v = v.strip_prefix("await ").unwrap_or(v).trim_start();
            v.starts_with("import(") || v.starts_with("require(")
        })
    })
}

/// Whether the name at `at` is taken apart of `import()` or `require()`. A text without either is not lexed for it.
fn taken_at(files: &Files, doc: &Doc, at: usize) -> bool {
    let text = doc.text();
    (text.contains("import(") || text.contains("require("))
        && taken_from_import(text, &files.lex(doc).patterns, at)
}

/// Whether the definition is a constant taken apart of `import()` or `require()`.
pub(super) fn taken_apart(files: &mut Files, key: &Key) -> Result<bool> {
    let Some(def) = super::subject::def_of(files.c, key)? else {
        return Ok(false);
    };
    Ok(match files.load(&key.path)? {
        Ok(doc) if !doc.changed => taken_at(files, &doc, offset(def.name_start)),
        _ => false,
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

/// Where the occurrence of a name at `at` is open: `None` when the links list it, when it is another item, or when
/// it only mentions the name, which is then noted.
fn open_at(
    files: &Files,
    judge: &Judge,
    name: &Name,
    doc: &Doc,
    at: usize,
    found: &mut Places,
) -> Option<(&'static str, &'static str)> {
    let verdict = if doc.unindexed {
        Verdict::Unknown
    } else if doc.changed {
        Verdict::Open("text", "changed since indexed")
    } else {
        judge.judge(name, doc, at)
    };
    match verdict {
        Verdict::Listed | Verdict::Explained => None,
        // A name bound by taking something apart is a member of it, so it may be what is asked about.
        Verdict::Local(declared) => {
            if !inside(&files.lex(doc).patterns, declared) {
                return None;
            }
            let text = doc.line_text(doc.line(declared));
            Some(
                if !(text.contains("import(") || text.contains("require(")) {
                    ("text", "not proven")
                } else if at == declared {
                    // the binding itself is an import line, not a use
                    ("import", "not proven")
                } else {
                    ("text", "bound by import()")
                },
            )
        }
        Verdict::Open(level, reason) => Some((level, reason)),
        Verdict::Unknown => match classify(files, doc, at) {
            Ok(kind) => {
                let place = (rank(&doc.info.role), doc.path.clone(), doc.line(at));
                found.mentions.insert(place, kind);
                None
            }
            Err((level, _)) if doc.unindexed => Some((level, "not indexed (too_large)")),
            Err(open) => Some(open),
        },
    }
}

/// Adds to `found` every line that names one of `names`, or in its file one of the other names `own` gives them, and
/// that the links did not list. A file where an import that is not proven gives one of them another name is searched
/// for that name too.
pub(super) fn search(
    files: &mut Files,
    names: &BTreeSet<String>,
    own: &BTreeMap<String, BTreeSet<String>>,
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
    let mut elsewhere: BTreeSet<((u8, String, usize), String)> = BTreeSet::new();
    let hits: Vec<Hits> = docs
        .par_iter()
        .filter_map(|doc| {
            let mut at: Vec<(usize, &String)> = names
                .iter()
                .chain(own.get(&doc.path).into_iter().flatten())
                .flat_map(|name| occurrences(doc.text(), name).map(move |at| (at, name)))
                .collect();
            at.sort_unstable();
            (!at.is_empty()).then(|| (doc.clone(), at))
        })
        .collect();
    let mut judge = Judge {
        known,
        targets: HashMap::new(),
        taken: HashSet::new(),
    };
    let mut by_name: HashMap<&String, Name> = HashMap::new();
    for name in names.iter().chain(own.values().flatten()) {
        if !by_name.contains_key(name) {
            by_name.insert(name, facts(files.c, name, &mut judge.targets)?);
        }
    }
    let read: HashMap<&str, &Arc<Doc>> = docs.iter().map(|d| (d.path.as_str(), d)).collect();
    for ((path, at), key) in by_name.values().flat_map(|name| &name.defs) {
        if let Some(doc) = read.get(path.as_str()).filter(|d| !d.changed)
            && taken_at(files, doc, *at)
        {
            judge.taken.insert(key.clone());
        }
    }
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
    // a name can be a member of hundreds of types: they are all looked for in one pass over a text
    let containers: BTreeSet<&str> = members.containers.iter().map(String::as_str).collect();
    let mut data = (0, 0);
    for (doc, at) in &hits {
        let path = &doc.path;
        if doc.changed {
            found.warnings.changed(path);
        }
        if doc.info.role == role::DATA {
            if is_source(path) {
                found.warnings.unread(path, "language not indexed");
            } else {
                let lines: BTreeSet<usize> = at.iter().map(|(at, _)| doc.line(*at)).collect();
                data = (data.0 + lines.len(), data.1 + 1);
            }
            continue;
        }
        if named(doc.text(), &containers).next().is_some() {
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
            let Some(open) = open_at(files, &judge, &by_name[name], doc, at, found) else {
                continue;
            };
            if members.names.contains(name)
                && let Some(module) = modules.iter().find(|m| follows(doc.text(), at, m))
            {
                elsewhere.insert((place, format!("{module}.{name}")));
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
        let facts = facts(files.c, &alias, &mut judge.targets)?;
        for at in occurrences(doc.text(), &alias) {
            let lex = files.lex(&doc);
            // the import itself is listed under the name it takes
            if inside(&lex.imports, at)
                || taken_from_import(doc.text(), &lex.patterns, at)
                || facts.defs.contains_key(&(doc.path.clone(), at))
            {
                continue;
            }
            if let Some((level, _)) = open_at(files, &judge, &facts, &doc, at, found) {
                open_row(found, &doc, at, (level, "not proven"));
            }
        }
    }
    // a line that holds more than another item stays
    elsewhere.retain(|(at, _)| !found.uses.contains_key(at) && !found.open.contains_key(at));
    for (_, what) in &elsewhere {
        *found.another.entry(what.clone()).or_default() += 1;
    }
    found.elsewhere = elsewhere
        .iter()
        .map(|e| &e.0)
        .collect::<BTreeSet<_>>()
        .len();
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

/// The places where one of `names` stands as a whole name, in one pass over `text` however many names there are. A
/// name with another character than those a name is continued by (`$emit`) is looked for by itself.
fn named<'t, 'n: 't>(
    text: &'t str,
    names: &'t BTreeSet<&'n str>,
) -> impl Iterator<Item = (usize, &'n str)> + 't {
    let words = text.split(|c| !continues(c)).filter_map(|word| {
        Some((
            word.as_ptr().addr() - text.as_ptr().addr(),
            *names.get(word)?,
        ))
    });
    let others = names
        .iter()
        .filter(|name| !name.chars().all(continues))
        .flat_map(|&name| occurrences(text, name).map(move |at| (at, name)));
    words.chain(others)
}

/// The most of a program past the size cap that a name is looked for in.
const SEARCHED: u64 = 128 << 20;

/// Splits the functions on the way of an impact walk that have no linked user: `no user` when the only lines that
/// name them define something, else an open end of the walk.
pub(super) fn ends(files: &mut Files, lone: Vec<Key>, found: &mut Places) -> Result<()> {
    let mut ends = vec![];
    for key in lone {
        if let Some(def) = super::subject::def_of(files.c, &key)? {
            ends.push(def);
        }
    }
    let names: BTreeSet<&str> = ends.iter().map(|d| d.name.as_str()).collect();
    // every file that may use a name, a program no extractor reads among them; a document only names it
    let docs: Vec<&Arc<Doc>> = files
        .docs()
        .filter(|d| {
            d.info.role != role::DOCUMENT && (d.info.role != role::DATA || is_source(&d.path))
        })
        .collect();
    let found_in: Vec<Vec<(&str, &Doc, usize)>> = docs
        .par_iter()
        .map(|&doc| {
            named(doc.text(), &names)
                .map(|(at, name)| (name, &**doc, at))
                .collect()
        })
        .collect();
    let mut named_at: HashMap<&str, Vec<(&Doc, usize)>> = HashMap::new();
    for &(name, doc, at) in found_in.iter().flatten() {
        named_at.entry(name).or_default().push((doc, at));
    }
    // `no user` only where each place that names it is the name of a definition the graph has there, which of a file
    // that changed is none, and where nothing that may hold another place is left unread
    let mut blind = found.warnings.index_unknown
        || (found.warnings.unread.keys()).any(|why| {
            !matches!(
                why.as_str(),
                "missing" | "language not indexed" | "too_large"
            )
        });
    // a program past the size cap is not linked, and is looked through as text for the names
    let mut past_cap = HashSet::new();
    if !ends.is_empty() {
        let root = files.root;
        let mut left = SEARCHED;
        let fits: Vec<(&String, u64)> = (found.large.iter())
            .filter_map(|path| {
                let size = std::fs::symlink_metadata(root.path().join(path))
                    .ok()?
                    .len();
                left = left.checked_sub(size)?;
                Some((path, size))
            })
            .collect();
        blind |= fits.len() < found.large.len();
        let hits: Vec<Option<Vec<&str>>> = (fits.par_iter())
            .map(
                |&(path, size)| match decode(&root.read_up_to(path, size).ok()?.bytes) {
                    Decoded::Text { text, .. } => {
                        Some(named(&text, &names).map(|(_, name)| name).collect())
                    }
                    _ => None,
                },
            )
            .collect();
        blind |= hits.iter().any(Option::is_none);
        past_cap.extend(hits.into_iter().flatten().flatten());
    }
    found.blind = blind;
    let mut defined = files
        .c
        .prepare_cached("SELECT path, name_start FROM symbols WHERE name = ?1")?;
    let mut lone = vec![];
    for def in &ends {
        let definitions: HashSet<(String, usize)> = defined
            .query_map([&def.name], |r| Ok((r.get(0)?, offset(r.get(1)?))))?
            .collect::<rusqlite::Result<_>>()?;
        lone.push(
            !blind
                && !past_cap.contains(def.name.as_str())
                && (named_at.get(def.name.as_str()).into_iter().flatten()).all(|&(doc, at)| {
                    !doc.changed && definitions.contains(&(doc.path.clone(), at))
                }),
        );
    }
    for (def, lone) in ends.iter().zip(lone) {
        let shown = super::subject::display(&def.key);
        // a member can be called without its name being written, as a constructor is
        if lone && super::subject::container(&def.key).is_none() {
            let at = files.place(&def.key.path, def.name_start, &mut found.warnings)?;
            found
                .no_user
                .push(format!("{}  {at}", render::name_token(&shown)));
        } else {
            found.open_ends.insert(render::name_token(&shown));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_are_those_the_ignore_rules_admit_at_any_depth() {
        let dir = std::env::temp_dir().join(format!("provemap new files {}", std::process::id()));
        for (path, text) in [
            (".gitignore", "out/\n*.log\n!keep.log\n"),
            ("known.rs", ""),
            ("keep.log", ""),
            ("drop.log", ""),
            ("out/built.rs", ""),
            ("sub/.gitignore", "private.rs\n"),
            ("sub/deep/new.rs", ""),
            ("sub/deep/private.rs", ""),
            ("node_modules/package.js", ""),
            ("nested/.git/HEAD", ""),
            ("nested/other.rs", ""),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let root = Root::new(&dir).unwrap();
        let found = new_files(
            &root,
            &HashSet::from(["known.rs"]),
            &mut Rules::new(&root),
            &mut Warnings::default(),
        );
        assert_eq!(
            found,
            [
                ".gitignore",
                "keep.log",
                "sub/.gitignore",
                "sub/deep/new.rs"
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn many_names_are_found_in_one_pass_as_each_alone_is_found() {
        let text = "axe(x) + x_x(x1) + a.x + $x + x$ + 한x x한 x";
        let names = BTreeSet::from(["x", "$x", "x_x"]);
        let mut one_pass: Vec<_> = named(text, &names).collect();
        one_pass.sort_unstable();
        let mut alone: Vec<_> = names
            .iter()
            .flat_map(|&name| occurrences(text, name).map(move |at| (at, name)))
            .collect();
        alone.sort_unstable();
        assert_eq!(one_pass, alone);
    }
}
