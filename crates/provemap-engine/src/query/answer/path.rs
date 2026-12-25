//! `view=path`: how `A -> B`. Every shortest chain of links from A to B and those up to two hops longer; or, when no
//! chain reaches B, the calls on the way that could not be linked. "No path" only when none was left open.

use super::lex::inside as within_one;
use super::listing::Row;
use super::places::{level_of, offset, why};
use super::source::{Files, Warnings};
use super::subject::Subject;
use super::text::{left_open, taken_apart};
use super::*;
use std::fmt::Write as _;

/// Routes printed, and routes counted before the search stops.
pub(super) const SHOWN: usize = 5;
const COUNTED: usize = 1000;
/// Steps the search for longer routes may take.
const STEPS: usize = 200_000;
/// Hops a route may be longer than the shortest one.
const LONGER: usize = 2;
pub(super) const ENDS_SHOWN: usize = 5;

/// One call or reference, from the definition that holds it.
struct Link {
    path: String,
    start: i64,
    name: String,
    proven: bool,
    decider: String,
    to: Key,
}

struct Open {
    path: String,
    /// The offset of the call; none where the file changed, and what it calls now is not known.
    start: Option<i64>,
    reason: &'static str,
    /// Links from A to the definition that holds the call.
    hops: usize,
    /// The call is written with the name of what is looked for.
    names_goal: bool,
}

#[derive(Default)]
struct Node {
    links: Vec<Link>,
}

pub(super) enum Found {
    /// The first routes as rows, and how many there are.
    Routes {
        shown: Vec<(usize, Vec<Row>)>,
        count: usize,
        more: bool,
    },
    /// Calls that could not be linked, nearest to B first, and how many there are.
    Open {
        rows: Vec<String>,
        count: usize,
    },
    None,
}

pub(super) fn find(
    files: &mut Files,
    from: &Subject,
    to: &Subject,
    warnings: &mut Warnings,
) -> Result<Found> {
    let goals: HashSet<Key> = to.targets().into_iter().map(|t| t.0.clone()).collect();
    let starts: Vec<Key> = from.targets().into_iter().map(|t| t.0.clone()).collect();
    let mut nodes: HashMap<Key, Node> = HashMap::new();
    let mut open = vec![];
    let sought: HashSet<&str> = to.defs.iter().map(|d| d.name.as_str()).collect();
    let inside = inside(files, warnings)?;
    let mut owners = Owners::default();
    let mut starts = starts;
    for start in starts.clone() {
        // what is asked from may itself run what is not in its text
        if let Some(reason) = beyond(files, &start, false)? {
            open.push(Open {
                path: start.path.clone(),
                start: None,
                reason,
                hops: 0,
                names_goal: false,
            });
        }
        if start.kind == "class" {
            let (more, unknown) = constructed(files, &mut owners, &start, &inside)?;
            starts.extend(more);
            if unknown && let Some((_, _, _, name, _)) = item(files.c, &start)? {
                open.push(Open {
                    path: start.path.clone(),
                    start: Some(name),
                    reason: "not proven",
                    hops: 0,
                    names_goal: false,
                });
            }
        }
    }
    let mut frontier = starts.clone();
    let mut seen: HashSet<Key> = starts.iter().cloned().collect();
    let mut walked = vec![];
    let mut shortest = None;
    let mut hops = 0;
    // Layer by layer: up to the longest route that is wanted, and to the end when B is not reached.
    while !frontier.is_empty() && shortest.is_none_or(|s| hops < s + LONGER) {
        let mut next = vec![];
        for key in frontier {
            let (links, ends) = out_of(files, &mut owners, &key, hops, &sought, &inside, warnings)?;
            open.extend(ends);
            for link in &links {
                if goals.contains(&link.to) {
                    shortest.get_or_insert(hops + 1);
                }
                if seen.insert(link.to.clone()) {
                    next.push(link.to.clone());
                }
            }
            walked.push((key.clone(), hops));
            nodes.insert(key, Node { links });
        }
        hops += 1;
        frontier = next;
    }
    let Some(shortest) = shortest else {
        let Some(goal) = to.defs.first() else {
            return Ok(Found::None);
        };
        // only an answer without a route gives open ends, and what no site says is found by parsing each file walked
        for (key, hops) in walked {
            if !HOLDERS.contains(&key.kind.as_str()) {
                open.extend(unwritten(files, &key, hops)?);
            }
        }
        return ends(files, open, &goal.key.path, warnings);
    };
    let (mut routes, stopped) = routes(&nodes, &starts, &goals, shortest + LONGER);
    // where the walk stopped, at enough routes or at its bound, there may be others
    let more = stopped || routes.len() >= COUNTED;
    // proven routes first, then short ones, then by where they start
    routes.sort_by_cached_key(|r| {
        let unproven = r
            .iter()
            .filter(|(_, links)| links.iter().all(|l| !l.proven))
            .count();
        let at: Vec<(&str, i64)> = r
            .iter()
            .map(|(_, links)| (links[0].path.as_str(), links[0].start))
            .collect();
        (unproven, r.len(), at)
    });
    let count = routes.len();
    let mut shown = vec![];
    for route in routes.into_iter().take(SHOWN) {
        let mut rows = vec![];
        for (target, links) in &route {
            rows.extend(hop(files, target, links, warnings)?);
        }
        shown.push((route.len(), rows));
    }
    Ok(Found::Routes { shown, count, more })
}

/// Kinds whose sites are those of the definitions inside them: what a call of one runs is only what it owns.
const HOLDERS: [&str; 9] = [
    "class",
    "struct",
    "interface",
    "enum",
    "trait",
    "impl",
    "module",
    "mod",
    "namespace",
];

/// The links and open calls of one definition; of a function, those of the functions written inside it included.
fn out_of(
    files: &mut Files,
    owners: &mut Owners,
    key: &Key,
    hops: usize,
    sought: &HashSet<&str>,
    inside: &HashSet<String>,
    warnings: &mut Warnings,
) -> Result<(Vec<Link>, Vec<Open>)> {
    let c = files.c;
    let (mut links, mut open) = (vec![], vec![]);
    let language = match files.load(&key.path)? {
        Ok(doc) if !doc.changed => doc.info.language.clone(),
        // Of a file that changed, is gone or cannot be read, nothing stored holds, nor does a link that led into it: it
        // is open. What a file that is gone held may be elsewhere now.
        _ => {
            files.check(&key.path, warnings)?;
            let reason = if files.unproven(&key.path)? {
                "not checked"
            } else {
                "changed since indexed"
            };
            open.push(Open {
                path: key.path.clone(),
                start: None,
                reason,
                hops,
                names_goal: false,
            });
            return Ok((links, open));
        }
    };
    let edges = if HOLDERS.contains(&key.kind.as_str()) {
        owned(c, owners, key)?
    } else {
        super::uses::within(c, key)?
    };
    for edge in edges {
        // Java writes what it makes as a type: `new A()`
        let made = edge.kind == "type_ref" && written_after_new(files, &edge.path, edge.start)?;
        if !made
            && !matches!(
                edge.kind.as_str(),
                "calls"
                    | "references"
                    | "proc_call"
                    | "function_call"
                    | "view_use"
                    | "table_read"
                    | "table_write"
            )
        {
            continue;
        }
        let call = made || matches!(edge.kind.as_str(), "calls" | "proc_call" | "function_call");
        let targets = edge_targets(c, &edge)?;
        let (name, qualifier) = site(c, &edge)?;
        let names_goal = sought.contains(name.as_str());
        if targets.is_empty() {
            // a macro of the repository that no rule reaches, written `name!`
            let invoked = !call
                && written_after(files, &edge.path, edge.end, &["!"])?
                && has(c, &name, "kind = 'macro' OR attributes LIKE '%proc_macro%'")?;
            let open_end = invoked
                || match edge.reason.as_deref() {
                    // what leaves the repository does not lead to B
                    Some("outside_root") => false,
                    // another package of the repository is outside to a link: what is called in it, or named as a
                    // function of it, is not
                    Some("external") => {
                        let path = qualifier.unwrap_or_default();
                        (call || has(c, &name, "kind IN ('fn', 'function', 'method')")?)
                            && stays(c, &edge.path, &path, &name, inside)?
                    }
                    // among the tokens of a macro a name is stored as a reference, whatever it does there
                    Some("macro_unexpanded") if !call => {
                        written_after(files, &edge.path, edge.end, &["(", "::<"])?
                            && defined(c, &name)?
                    }
                    _ => call,
                };
            if open_end {
                open.push(Open {
                    path: edge.path,
                    start: Some(edge.start),
                    reason: if invoked {
                        "macro"
                    } else {
                        why(edge.reason.as_deref())
                    },
                    hops,
                    names_goal,
                });
            }
            continue;
        }
        let mut local = true;
        for to in &targets {
            local &= is_local(c, to)?;
        }
        // a parameter or a variable that is called holds what the caller put in it
        if local && matches!(edge.kind.as_str(), "calls" | "function_call") {
            open.push(Open {
                path: edge.path,
                start: Some(edge.start),
                reason: "callback",
                hops,
                names_goal,
            });
            continue;
        }
        // A link that may miss what it does not name is followed and is an open end too. An import, or a constant taken
        // apart of one, is walked no further, so what it stands for is open as well.
        let mut unsure = if edge.status != "resolved" {
            left_open(&language, edge.reason.as_deref(), &targets)
        } else {
            None
        };
        for to in &targets {
            if unsure.is_none() && (is_binding(&to.kind) || taken_apart(files, to)?) {
                unsure = Some("import not proven");
            }
            if unsure.is_none() {
                unsure = beyond(files, to, call)?;
            }
        }
        // making one of a class runs more than the class holds itself
        let mut targets = targets;
        if call {
            for i in 0..targets.len() {
                if targets[i].kind == "class" {
                    let class = targets[i].clone();
                    let (more, unknown) = constructed(files, owners, &class, inside)?;
                    targets.extend(more);
                    if unknown {
                        unsure = unsure.or(Some("not proven"));
                    }
                }
            }
        }
        if let Some(reason) = unsure {
            open.push(Open {
                path: edge.path.clone(),
                start: Some(edge.start),
                reason,
                hops,
                names_goal,
            });
        }
        for to in targets {
            // a definition that calls itself is a way to itself
            if !is_local(c, &to)? {
                links.push(Link {
                    path: edge.path.clone(),
                    start: edge.start,
                    name: name.clone(),
                    proven: edge.status == "resolved",
                    decider: edge.decider.clone(),
                    to,
                });
            }
        }
    }
    Ok((links, open))
}

/// The first segments of a path that does not leave the repository: the names of its packages, what a dependency with a
/// `path` is called, which may be another name than its package has, and `crate`, `self` and `super`.
fn inside(files: &mut Files, warnings: &mut Warnings) -> Result<HashSet<String>> {
    type Declared = (String, String, String, i64, Option<String>);
    let declared: Vec<Declared> = files
        .c
        .prepare_cached(
            "SELECT kind, path, name, name_start, signature FROM symbols
             WHERE kind IN ('package', 'dependency', 'config')",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut names: HashSet<String> = ["crate", "self", "super"].map(str::to_owned).into();
    for (kind, path, name, start, signature) in declared {
        // what an unread one takes by folder is not known, so it is named
        if kind == "config" && path.rsplit('/').next() == Some("package.json") {
            match files.load(&path)? {
                Ok(doc) => match local_dependencies(doc.text()) {
                    Some(found) => names.extend(found),
                    None => warnings.unread(&path, "unparsed"),
                },
                Err(why) => {
                    warnings.stale |= files.changed_since(&path, why)?;
                    warnings.unread(&path, why);
                }
            }
        }
        names.extend(match kind.as_str() {
            "package" => Some(name),
            "dependency" => (files.load(&path)?)
                .is_ok_and(|doc| has_path(doc.text(), offset(start), &name))
                .then_some(name),
            _ => signature
                .filter(|_| path.rsplit('/').next() == Some("package.json"))
                .and_then(|s| {
                    let config: serde_json::Value = serde_json::from_str(&s).ok()?;
                    config["name"].as_str().map(str::to_owned)
                }),
        });
    }
    Ok(names)
}

/// The names a `package.json` gives the packages it takes by their folder, which may be other names than theirs. The
/// index stores no dependencies, so the file is read.
fn local_dependencies(text: &str) -> Option<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let manifest = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let local = |from: &serde_json::Value| {
        let from = from.as_str().unwrap_or_default();
        // npm reads what starts with `.` as a folder
        [".", "file:", "link:", "workspace:", "portal:"]
            .iter()
            .any(|start| from.starts_with(start))
    };
    let fields = [
        "/dependencies",
        "/devDependencies",
        "/peerDependencies",
        "/optionalDependencies",
        "/overrides",
        "/resolutions",
        "/pnpm/overrides",
    ];
    Some(
        (fields.iter())
            .filter_map(|field| manifest.pointer(field)?.as_object())
            .flatten()
            .filter(|(_, from)| local(from))
            .map(|(name, _)| name.clone())
            .collect(),
    )
}

/// Whether the dependency `name` a `Cargo.toml` declares at `at` has a `path`: on its line, in the table it heads, or
/// as a dotted key of its own.
fn has_path(text: &str, at: usize, name: &str) -> bool {
    let Some((before, rest)) = text.split_at_checked(at) else {
        return false;
    };
    let line = before.rsplit('\n').next().unwrap_or_default();
    let declared = if line.trim_start().starts_with('[') {
        rest.split("\n[").next()
    } else {
        rest.lines().next()
    };
    let mut after = declared.unwrap_or_default().split("path").skip(1);
    let dotted = format!("{name}.path");
    after.any(|s| s.trim_start().starts_with('='))
        || text.lines().any(|l| l.trim_start().starts_with(&dotted))
}

/// Whether a call the resolver gave up as `external` stays in the repository: another package of the workspace is
/// outside to a link, and its code is not. It does where the first segment of its path, followed through the import
/// that names it, is one of `inside`; a bare name that no import names may come from a `use a::*`.
fn stays(
    c: &Connection,
    path: &str,
    qualifier: &str,
    name: &str,
    inside: &HashSet<String>,
) -> Result<bool> {
    let mut head = qualifier.trim_start_matches([':', '~']).split(['.', ':']);
    let head = head.next().unwrap_or_default();
    let within = |source: &str| {
        let source = source.trim_start_matches(':');
        inside.iter().any(|first| {
            (source.strip_prefix(first.as_str()))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
        })
    };
    let signatures = |of: &str, named: &str| -> Result<Vec<String>> {
        let sql = format!(
            "SELECT signature FROM symbols WHERE path = ?1 AND {of} AND signature IS NOT NULL"
        );
        let mut statement = c.prepare_cached(&sql)?;
        let found = statement.query_map(params![path, named], |r| r.get(0))?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    };
    let named = if head.is_empty() { name } else { head };
    let imports = signatures("name = ?2 AND kind IN ('use', 'import')", named)?;
    if !imports.is_empty() {
        // of TypeScript the name and the specifier
        return Ok(imports
            .iter()
            .any(|s| within(s.rsplit('\t').next().unwrap_or_default())));
    }
    if !head.is_empty() {
        return Ok(within(head));
    }
    let globs = signatures("name = ?2 AND kind = 'use_glob'", "*")?;
    Ok(globs.iter().any(|s| within(s)) && defined(c, name)?)
}

/// Whether the repository defines what a call of `name` in Rust would run or make.
fn defined(c: &Connection, name: &str) -> Result<bool> {
    has(c, name, "kind IN ('fn', 'struct', 'variant')")
}

/// Whether a symbol of that name is one `which` says.
fn has(c: &Connection, name: &str, which: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM symbols WHERE name = ?1 AND ({which}))");
    Ok(c.prepare_cached(&sql)?.query_row([name], |r| r.get(0))?)
}

/// Whether what ends at `end` is followed by one of `marks`: `(` for a call, `!` for a macro.
fn written_after(files: &mut Files, path: &str, end: i64, marks: &[&str]) -> Result<bool> {
    Ok(files.load(path)?.is_ok_and(|doc| {
        let rest = doc
            .text()
            .get(offset(end)..)
            .unwrap_or_default()
            .trim_start();
        !doc.changed && !rest.starts_with("!=") && marks.iter().any(|m| rest.starts_with(m))
    }))
}

/// Whether `new` stands before what starts at `start`, with nothing but the rest of a name between.
fn written_after_new(files: &mut Files, path: &str, start: i64) -> Result<bool> {
    Ok(files.load(path)?.is_ok_and(|doc| {
        let before = doc.text().get(..offset(start)).unwrap_or_default();
        let before = before.trim_end_matches(|c: char| c.is_alphanumeric() || c == '.' || c == '_');
        !doc.changed && before.trim_end().ends_with("new")
    }))
}

/// The symbol of `key`: its parent's kind, its attributes and where it starts, is named and ends.
type Item = (Option<String>, String, i64, i64, i64);

pub(super) fn item(c: &Connection, key: &Key) -> Result<Option<Item>> {
    Ok(c.prepare_cached(
        "SELECT parent_kind, attributes, item_start, name_start, item_end FROM symbols
         WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3 AND ordinal = ?4",
    )?
    .query_row(
        params![key.path, key.kind, key.qualified_name, key.ordinal],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .optional()?)
}

/// Why what a use of `to` runs is not all in the text of `to`, where a walk would end in silence.
fn beyond(files: &mut Files, to: &Key, call: bool) -> Result<Option<&'static str>> {
    let function = matches!(to.kind.as_str(), "fn" | "function" | "method");
    let value = matches!(
        to.kind.as_str(),
        "variable" | "const" | "static" | "field" | "property"
    );
    if to.kind == "macro" {
        // no site is read from the body of `macro_rules!`
        return Ok(Some("macro"));
    }
    if !function && !value {
        return Ok(None);
    }
    let Some((parent, attributes, start, _, end)) = item(files.c, to)? else {
        return Ok(None);
    };
    Ok(
        if matches!(parent.as_deref(), Some("trait" | "interface")) {
            // what implements it may run
            Some("dispatch")
        } else if value {
            // a value holds what was put in it, unless it is written as a function itself
            (call && !attributes.contains("\"plain_fn\"")).then_some("callback")
        } else {
            // a declaration runs what is written elsewhere. A file that changed or cannot be read is open where it is
            // walked
            let declared = files.load(&to.path)?.is_ok_and(|doc| {
                let text = doc
                    .text()
                    .get(offset(start)..offset(end))
                    .unwrap_or_default();
                let body =
                    doc.info.language == "python" || text.contains('{') || text.contains("=>");
                !doc.changed
                    && (!body
                        || attributes.contains("\"overload\"")
                        || text
                            .split('(')
                            .next()
                            .is_some_and(|head| head.contains("abstract ")))
            });
            declared.then_some("no body")
        },
    )
}

/// The calls written in `key` that the graph has no site for, of what an expression gives, as `f()()` or `t[0]()`, and
/// what stands where the parser could make no sense of the text.
fn unwritten(files: &mut Files, key: &Key, hops: usize) -> Result<Vec<Open>> {
    let Some((_, _, start, name, end)) = item(files.c, key)? else {
        return Ok(vec![]);
    };
    let Ok(doc) = files.load(&key.path)? else {
        return Ok(vec![]);
    };
    if key.kind == "macro" || doc.changed {
        return Ok(vec![]);
    }
    let (start, end) = (offset(start), offset(end));
    let lex = files.lex(&doc);
    let unparsed = lex.errors.iter().find(|e| e.0 < end && start < e.1);
    let mut found: Vec<(usize, &str)> = unparsed
        .map(|e| (e.0.max(start), "unparsed"))
        .into_iter()
        .collect();
    let text = doc.text().get(start..end).unwrap_or_default();
    // `func f[T any](` closes its own parameters, and calls nothing
    let declared = generics_end(doc.text().get(offset(name)..end).unwrap_or_default())
        .map(|at| offset(name) + at);
    // Java calls nothing but what it names, and casts as `(int)(x)`
    let marks: &[&str] = if doc.info.language == "java" {
        &[]
    } else {
        &[")(", "](", ")?(", "]?(", ")!(", "]!(", ")?.(", "]?.("]
    };
    for &given in marks {
        found.extend(
            text.match_indices(given)
                .map(|(at, _)| start + at)
                .filter(|&at| {
                    Some(at) != declared
                        && !within_one(&lex.comments, at)
                        && !within_one(&lex.strings, at)
                })
                .map(|at| (at, "callback")),
        );
    }
    Ok(found
        .into_iter()
        .map(|(at, reason)| Open {
            path: key.path.clone(),
            start: i64::try_from(at).ok(),
            reason,
            hops,
            names_goal: false,
        })
        .collect())
}

/// Where the `[...]` that stands right after the name a definition starts with closes, if one does.
fn generics_end(named: &str) -> Option<usize> {
    let after = named.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
    let from = named.len() - after.len();
    let mut depth = 0;
    for (at, c) in after.starts_with('[').then_some(after)?.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(from + at);
        }
    }
    None
}

/// The sites a definition holds itself, without those of the definitions inside it.
fn owned(c: &Connection, owners: &mut Owners, key: &Key) -> Result<Vec<EdgeRow>> {
    let every = EdgeFilter {
        locals: true,
        ..EdgeFilter::default()
    };
    owned_edges(c, owners, key, &every, usize::MAX)
}

/// What runs when one of `class` is made, besides what it holds itself: its constructor and the initializers of its
/// fields, and the same of what it extends. `true` where what it extends is not all linked and may be of the repository.
fn constructed(
    files: &mut Files,
    owners: &mut Owners,
    class: &Key,
    inside: &HashSet<String>,
) -> Result<(Vec<Key>, bool)> {
    let c = files.c;
    let mut classes = vec![class.clone()];
    let (mut members, mut unknown) = (vec![], false);
    let mut next = 0;
    while let Some(class) = classes.get(next).cloned() {
        next += 1;
        type Member = (String, String, i64, i64, i64);
        let held: Vec<Member> = c
            .prepare_cached(
                "SELECT kind, qualified_name, ordinal, item_start, name_start FROM symbols
                 WHERE path = ?1 AND parent_kind = 'class' AND parent_qualified_name = ?2
                     AND (kind = 'property' OR name IN ('constructor', '__init__', '__new__'))
                 ORDER BY item_start",
            )?
            .query_map(params![class.path, class.qualified_name], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (kind, qualified_name, ordinal, start, name) in held {
            // a `static` field is set when the class is defined, not when one is made
            let once = kind == "property"
                && files.load(&class.path)?.is_ok_and(|doc| {
                    let lex = files.lex(&doc);
                    let (from, to) = (offset(start), offset(name));
                    let before = doc.text().get(from..to).unwrap_or_default();
                    // the modifier itself, not the word in what a decorator or a comment says
                    before.match_indices("static").any(|(at, _)| {
                        !before[..at].ends_with(|c: char| c.is_alphanumeric() || "_.@".contains(c))
                            && before[at + "static".len()..]
                                .starts_with(|c: char| c.is_whitespace() || c == '/')
                            && !within_one(&lex.comments, from + at)
                            && !within_one(&lex.strings, from + at)
                    })
                });
            if !once {
                members.push(Key {
                    path: class.path.clone(),
                    kind,
                    qualified_name,
                    ordinal,
                });
            }
        }
        let mut linked = false;
        for edge in owned(c, owners, &class)? {
            if edge.kind != "extends" {
                continue;
            }
            linked = true;
            let targets = edge_targets(c, &edge)?;
            if targets.is_empty() {
                unknown |= match edge.reason.as_deref() {
                    Some("outside_root") => false,
                    Some("external") => {
                        let (name, qualifier): (String, Option<String>) = site(c, &edge)?;
                        let path = qualifier.unwrap_or_default();
                        stays(c, &edge.path, &path, &name, inside)?
                    }
                    _ => true,
                };
            }
            for to in targets {
                // a constant or a function that is extended stands for a class no link leads to
                unknown |= to.kind != "class";
                if to.kind == "class" && !classes.contains(&to) {
                    classes.push(to);
                }
            }
        }
        // a base no edge stands for: an expression in TypeScript (`super:*`), any base in JavaScript and Python
        if let Some((_, attributes, _, name, _)) = item(c, &class)? {
            unknown |= attributes.contains("\"super:*\"")
                || !linked
                    && files.load(&class.path)?.is_ok_and(|doc| {
                        // only these are parsed for it
                        matches!(doc.info.language.as_str(), "javascript" | "python")
                            && !doc.changed
                            && files.lex(&doc).based.contains(&offset(name))
                    });
        }
    }
    members.extend(classes.split_off(1));
    Ok((members, unknown))
}

/// The name of the site of an edge, and the path written before it.
fn site(c: &Connection, edge: &EdgeRow) -> Result<(String, Option<String>)> {
    Ok(c.prepare_cached(
        "SELECT name, qualifier FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4",
    )?
    .query_row(
        params![edge.path, edge.start, edge.end, edge.site_kind],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// A route: each hop's target and the sites that link to it from the definition before.
type Route<'a> = Vec<(&'a Key, Vec<&'a Link>)>;

/// The simple routes from a start to a goal of at most `longest` hops, and whether the walk stopped at its step limit.
fn routes<'a>(
    nodes: &'a HashMap<Key, Node>,
    starts: &'a [Key],
    goals: &HashSet<Key>,
    longest: usize,
) -> (Vec<Route<'a>>, bool) {
    // links still needed from each definition to a goal, so that no walk runs where none arrives
    let mut left: HashMap<&Key, usize> = HashMap::new();
    let mut order: Vec<(&Key, &Node)> = nodes.iter().collect();
    order.sort_by(|a, b| a.0.cmp(b.0));
    for distance in 1..=longest {
        let found: Vec<&Key> = order
            .iter()
            .filter(|(key, node)| {
                !left.contains_key(*key)
                    && node.links.iter().any(|l| {
                        if distance == 1 {
                            goals.contains(&l.to)
                        } else {
                            left.get(&l.to).is_some_and(|&d| d == distance - 1)
                        }
                    })
            })
            .map(|(key, _)| *key)
            .collect();
        left.extend(found.into_iter().map(|key| (key, distance)));
    }
    let mut walk = Walk {
        nodes,
        goals,
        left,
        on: HashSet::new(),
        route: vec![],
        found: vec![],
        steps: 0,
    };
    for start in starts {
        walk.on.insert(start);
        walk.from(start, longest);
        walk.on.remove(start);
    }
    (walk.found, walk.steps > STEPS)
}

struct Walk<'a, 'g> {
    nodes: &'a HashMap<Key, Node>,
    goals: &'g HashSet<Key>,
    left: HashMap<&'a Key, usize>,
    on: HashSet<&'a Key>,
    route: Route<'a>,
    found: Vec<Route<'a>>,
    steps: usize,
}

impl<'a> Walk<'a, '_> {
    fn from(&mut self, key: &Key, hops: usize) {
        let Some(node) = self.nodes.get(key) else {
            return;
        };
        let mut next: BTreeMap<&'a Key, Vec<&'a Link>> = BTreeMap::new();
        for link in &node.links {
            next.entry(&link.to).or_default().push(link);
        }
        for (to, links) in next {
            self.steps += 1;
            if self.found.len() >= COUNTED || self.steps > STEPS {
                return;
            }
            // a route passes nothing twice, but it may end where it started
            if self.on.contains(to) && !self.goals.contains(to) {
                continue;
            }
            if self.goals.contains(to) {
                self.route.push((to, links));
                self.found.push(self.route.clone());
                self.route.pop();
            } else if hops > 1 && self.left.get(to).is_some_and(|&d| d < hops) {
                self.on.insert(to);
                self.route.push((to, links));
                self.from(to, hops - 1);
                self.route.pop();
                self.on.remove(to);
            }
        }
    }
}

/// The rows of one hop: a row for each file, name and level.
fn hop(files: &mut Files, to: &Key, links: &[&Link], warnings: &mut Warnings) -> Result<Vec<Row>> {
    let target = format!("->{}", super::uses::place(files, to, warnings)?);
    let mut by: BTreeMap<(&str, &str, &str), BTreeSet<usize>> = BTreeMap::new();
    for link in links {
        let level = if link.proven {
            level_of(&link.decider)
        } else {
            "possible"
        };
        let line = files.stored_line(&link.path, link.start)?;
        by.entry((&link.path, &link.name, level))
            .or_default()
            .insert(line);
    }
    let mut rows = vec![];
    for ((path, name, level), lines) in by {
        let doc = files.check(path, warnings)?;
        let lines: Vec<usize> = lines.into_iter().collect();
        let source = match (&doc, lines.as_slice()) {
            (Some(doc), [line]) => render::source(doc, *line),
            _ => String::new(),
        };
        rows.push(Row {
            file: render::path_token(path),
            name: render::name_token(name),
            lines,
            level: level.to_owned(),
            target: target.clone(),
            source,
        });
    }
    Ok(rows)
}

/// The open calls: those written with the goal's name first, then those nearest to `goal` by file.
fn ends(
    files: &mut Files,
    mut open: Vec<Open>,
    goal: &str,
    warnings: &mut Warnings,
) -> Result<Found> {
    if open.is_empty() {
        return Ok(Found::None);
    }
    let shared = |path: &str| {
        let same = path
            .split('/')
            .zip(goal.split('/'))
            .take_while(|(a, b)| a == b)
            .count();
        (path == goal, same)
    };
    open.sort_by(|a, b| {
        (b.names_goal, shared(&b.path))
            .cmp(&(a.names_goal, shared(&a.path)))
            .then_with(|| (a.hops, &a.path, a.start).cmp(&(b.hops, &b.path, b.start)))
    });
    // a call inside a nested function is seen from it and from the function around it
    let mut once = HashSet::new();
    open.retain(|end| once.insert((end.path.clone(), end.start)));
    let count = open.len();
    let mut rows = vec![];
    for end in open.into_iter().take(ENDS_SHOWN) {
        let mut row = format!("  text, {}  {}", end.reason, render::path_token(&end.path));
        if let Some(start) = end.start
            && let Some(doc) = files.check(&end.path, warnings)?
        {
            let line = files.stored_line(&end.path, start)?;
            let _ = write!(row, ":{line}  {}", render::source(&doc, line));
        }
        rows.push(row);
    }
    Ok(Found::Open { rows, count })
}
