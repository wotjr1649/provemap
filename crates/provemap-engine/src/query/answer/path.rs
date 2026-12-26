//! `view=path`: how `A -> B`. Every shortest chain of links from A to B and those up to two hops longer; or, when no
//! chain reaches B, the calls on the way that could not be linked. It knows links, not everything that runs: it says
//! that there is no linked path, never that there is none.

use super::lex::inside as within_one;
use super::listing::Row;
use super::places::{level_of, offset, why};
use super::source::{Files, Warnings};
use super::subject::Subject;
use super::text::{left_open, taken_apart};
use super::*;
use std::collections::hash_map::Entry;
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
    to: At,
}

/// A definition of the walk, and which of it runs.
type At = (Key, Part);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Part {
    Whole,
    /// What a class extends, which only making one of it runs.
    Heritage,
    /// A field of a class that is made: its value is built, and no function the value holds runs.
    Made,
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
    /// What the link leads to, where more may run from it than it says: `dispatch`, `no body` and `macro`.
    to: Vec<Key>,
}

#[derive(Default)]
struct Node {
    links: Vec<Link>,
}

/// What a walk asks of the graph once for a whole answer.
#[derive(Default)]
struct Known {
    owners: Owners,
    /// Of a definition a call leads to: whether it is a local, and why what a use of it runs is not all in its text.
    local: HashMap<Key, bool>,
    short: HashMap<(Key, bool), Option<&'static str>>,
    /// Whether a symbol of a name is one of a kind: the same few names are asked about at thousands of sites.
    has: HashMap<(String, &'static str), bool>,
    /// Whether open ends are still wanted: none is once a chain has reached B, and finding them reads much.
    listing: bool,
}

impl Known {
    fn is_local(&mut self, c: &Connection, key: &Key) -> Result<bool> {
        if let Some(&local) = self.local.get(key) {
            return Ok(local);
        }
        let local = is_local(c, key)?;
        self.local.insert(key.clone(), local);
        Ok(local)
    }

    fn short(&mut self, files: &mut Files, to: &Key, call: bool) -> Result<Option<&'static str>> {
        let asked = (to.clone(), call);
        if let Some(&short) = self.short.get(&asked) {
            return Ok(short);
        }
        // an import, or a constant taken apart of one, is walked no further, so what it stands for is open
        let short = if is_binding(&to.kind) || taken_apart(files, to)? {
            Some("import not proven")
        } else {
            beyond(files.c, to, call)?
        };
        self.short.insert(asked, short);
        Ok(short)
    }

    fn has(&mut self, c: &Connection, name: &str, which: &'static str) -> Result<bool> {
        let asked = (name.to_owned(), which);
        if let Some(&has) = self.has.get(&asked) {
            return Ok(has);
        }
        let has = has(c, name, which)?;
        self.has.insert(asked, has);
        Ok(has)
    }
}

pub(super) enum Found {
    /// The first routes, and how many there are: of each its hops, the goal it names where it has none, and its rows.
    Routes {
        shown: Vec<(usize, String, Vec<Row>)>,
        count: usize,
        more: bool,
        /// What is said of the other routes where the first, the first two and so on of `shown` are printed.
        rest: Vec<Vec<String>>,
    },
    /// No chain of links reaches B: the calls that could not be linked, nearest to B first, and how many there are.
    Unlinked { rows: Vec<String>, count: usize },
}

pub(super) fn find(
    files: &mut Files,
    from: &Subject,
    to: &Subject,
    warnings: &mut Warnings,
) -> Result<Found> {
    let goals: HashSet<Key> = to.targets().into_iter().map(|t| t.0.clone()).collect();
    let mut starts: Vec<At> = (from.targets().into_iter())
        .map(|t| (t.0.clone(), Part::Whole))
        .collect();
    let mut nodes: HashMap<At, Node> = HashMap::new();
    let mut open = vec![];
    let sought: HashSet<&str> = to.defs.iter().map(|d| d.name.as_str()).collect();
    let inside = inside(files)?;
    let mut known = Known::default();
    let asked = starts.len();
    for (start, _) in starts.clone() {
        // what is asked from may itself run what is not in its text
        if let Some(reason) = beyond(files.c, &start, false)? {
            open.push(Open {
                path: start.path.clone(),
                start: None,
                reason,
                hops: 0,
                names_goal: false,
                to: vec![],
            });
        }
        // a class that is asked from is asked what making one of it runs, and has every line it holds
        if start.kind == "class" {
            starts.extend(
                (constructed(files, &start, true)?.into_iter()).map(|(k, _)| (k, Part::Whole)),
            );
            starts.push((start, Part::Heritage));
        }
    }
    // what a class that is asked from runs of its own is reached without a call: a route of no hop to each
    let held: BTreeSet<Key> = (starts[asked..].iter())
        .filter(|(key, part)| *part != Part::Heritage && goals.contains(key))
        .map(|(key, _)| key.clone())
        .collect();
    let mut frontier = starts.clone();
    let mut seen: HashSet<At> = starts.iter().cloned().collect();
    let mut shortest = (!held.is_empty()).then_some(0);
    let mut hops = 0;
    // Layer by layer: up to the longest route that is wanted, and to the end when B is not reached.
    while !frontier.is_empty() && shortest.is_none_or(|s| hops < s + LONGER) {
        let mut next = vec![];
        for at in frontier {
            known.listing = shortest.is_none();
            let (links, ends) = out_of(files, &mut known, &at, hops, &sought, &inside, warnings)?;
            open.extend(ends);
            for link in &links {
                if goals.contains(&link.to.0) {
                    shortest.get_or_insert(hops + 1);
                }
                if seen.insert(link.to.clone()) {
                    next.push(link.to.clone());
                }
            }
            nodes.insert(at, Node { links });
        }
        hops += 1;
        frontier = next;
    }
    let Some(shortest) = shortest else {
        let goal = to.defs.first().map_or("", |d| d.key.path.as_str());
        return ends(files, open, goal, warnings);
    };
    // where the walk stopped, at enough routes or at its bound, there may be others
    let (mut routes, more) = routes(&nodes, &starts, &goals, shortest + LONGER);
    // proven routes first, then short ones, then by where they start
    routes.sort_by_cached_key(|(_, r)| {
        let unproven = r
            .iter()
            .filter(|(_, links, _)| links.iter().all(|l| !l.proven))
            .count();
        let at: Vec<(&str, i64)> = r
            .iter()
            .map(|(_, links, _)| (links[0].path.as_str(), links[0].start))
            .collect();
        (unproven, r.len(), at)
    });
    let count = held.len() + routes.len();
    // the definitions on each counted route, in the order the routes are printed
    let passed: Vec<Vec<&Key>> = (held.iter().map(|goal| vec![goal]))
        .chain(routes.iter().map(|(start, route)| {
            std::iter::once(*start)
                .chain(route.iter().map(|step| step.0))
                .collect()
        }))
        .collect();
    let rest = (1..=count.min(SHOWN))
        .map(|printed| others(files, &passed, printed, more, warnings))
        .collect::<Result<_>>()?;
    let mut shown = vec![];
    for goal in held.iter().take(SHOWN) {
        let name = render::name_token(&super::subject::display(goal));
        let at = super::uses::place(files, goal, warnings)?;
        shown.push((0, format!(" {name}  {at}"), vec![]));
    }
    for (_, route) in routes.into_iter().take(SHOWN - shown.len()) {
        let mut rows = vec![];
        for (target, links, _) in &route {
            rows.extend(hop(files, target, links, warnings)?);
        }
        shown.push((route.len(), String::new(), rows));
    }
    Ok(Found::Routes {
        shown,
        count,
        more,
        rest,
    })
}

/// Of the routes after the first `printed`, the definitions that no printed one passes, those on most of them first.
fn others(
    files: &mut Files,
    passed: &[Vec<&Key>],
    printed: usize,
    more: bool,
    warnings: &mut Warnings,
) -> Result<Vec<String>> {
    let (first, rest) = passed.split_at(printed);
    if rest.is_empty() {
        return Ok(vec![]);
    }
    let above: HashSet<&Key> = first.iter().flatten().copied().collect();
    let mut at: HashMap<&Key, usize> = HashMap::new();
    let mut by: Vec<(&Key, usize)> = vec![];
    for route in rest {
        // a definition counts once for a route, also where the route ends at its start
        let mut own = HashSet::new();
        for &key in route.iter().filter(|key| !above.contains(*key)) {
            if own.insert(key) {
                let i = *at.entry(key).or_insert_with(|| {
                    by.push((key, 0));
                    by.len() - 1
                });
                by[i].1 += 1;
            }
        }
    }
    by.sort_by_key(|&(_, routes)| std::cmp::Reverse(routes));
    let total = passed.len();
    let (which, pass) = if total == printed + 1 {
        (format!("route {total}"), "passes")
    } else {
        (format!("routes {}-{total}", printed + 1), "pass")
    };
    let counted = if more {
        format!(" of the {total} counted")
    } else {
        String::new()
    };
    if by.is_empty() {
        return Ok(vec![format!(
            "{which}{counted} {pass} only definitions of the routes above"
        )]);
    }
    let also = if pass == "passes" {
        "also passes"
    } else {
        "also pass"
    };
    let mut lines = vec![format!("{which}{counted} {also}:")];
    for &(key, routes) in by.iter().take(SHOWN) {
        let name = render::name_token(&super::subject::display(key));
        let place = super::uses::place(files, key, warnings)?;
        lines.push(format!(
            "  {name}  {place}  {}",
            render::plural(routes, "route")
        ));
    }
    if let Some(left) = by.len().checked_sub(SHOWN).filter(|&left| left > 0) {
        let s = if left == 1 { "" } else { "s" };
        lines.push(format!("{left} more definition{s}"));
    }
    Ok(lines)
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
    known: &mut Known,
    (key, part): &At,
    hops: usize,
    sought: &HashSet<&str>,
    inside: &HashSet<String>,
    warnings: &mut Warnings,
) -> Result<(Vec<Link>, Vec<Open>)> {
    let c = files.c;
    let heritage = *part == Part::Heritage;
    let (mut links, mut open) = (vec![], vec![]);
    let doc = match files.load(&key.path)? {
        Ok(doc) if !doc.changed => doc,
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
                to: vec![],
            });
            return Ok((links, open));
        }
    };
    let edges = if HOLDERS.contains(&key.kind.as_str()) {
        owned(c, &mut known.owners, key)?
    } else {
        super::uses::within(c, key)?
    };
    let (mut targets_at, mut names_at) = read_sites(c, &edges)?;
    let language = &doc.info.language;
    let script = matches!(language.as_str(), "typescript" | "javascript");
    // what defining a class or a field of TypeScript or JavaScript ran, a chain that comes to it does not run; one that
    // starts there has every line
    let (mut apart, mut base) = (vec![], vec![]);
    let unbased = !edges.iter().any(|e| e.kind == "extends");
    if script
        && matches!(key.kind.as_str(), "class" | "property")
        && let Some((.., start, _, end)) = item(c, key)?
    {
        // its own parts only: what stands around it does not spare what it holds
        let own = |r: &&(usize, usize)| offset(start) <= r.0 && r.1 <= offset(end);
        let lex = files.lex(&doc);
        if hops > 0 {
            let (unrun, held): (_, &[_]) = match (key.kind.as_str(), part) {
                ("class", _) => (&lex.apart, &[]),
                (_, Part::Made) => (&lex.decorators, &lex.held),
                _ => (&lex.decorators, &[]),
            };
            apart = unrun.iter().chain(held).filter(own).collect();
        }
        if heritage && unbased {
            base = lex.bases.iter().filter(own).collect();
        }
    }
    let within = |parts: &[&(usize, usize)], at| parts.iter().any(|r| r.0 <= at && at < r.1);
    for edge in edges {
        // making one of a class makes what it extends, by the line that says so
        let extends = edge.kind == "extends";
        if extends != heritage {
            // a base that a call or a value gives is linked to nothing: what making one runs of it is not known
            if matches!(edge.kind.as_str(), "calls" | "references")
                && within(&base, offset(edge.start))
            {
                base.clear();
                open.push(Open {
                    path: edge.path,
                    start: Some(edge.start),
                    reason: "callback",
                    hops,
                    names_goal: false,
                    to: vec![],
                });
            }
            continue;
        }
        if !extends && within(&apart, offset(edge.start)) {
            continue;
        }
        // Java writes what it makes as a type: `new A()`
        let written = edge.kind == "type_ref" && written_after_new(files, &edge.path, edge.start)?;
        if !extends
            && !written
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
        let call = extends
            || written
            || matches!(edge.kind.as_str(), "calls" | "proc_call" | "function_call");
        let at = (edge.start, edge.end, edge.site_kind.clone());
        let targets = targets_at.remove(&at).unwrap_or_default();
        // what is linked to nothing is an open end or nothing
        if targets.is_empty() && !known.listing {
            continue;
        }
        let (name, qualifier) = names_at
            .remove(&at)
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let names_goal = sought.contains(name.as_str());
        if targets.is_empty() {
            // a macro of the repository that no rule reaches, written `name!`
            let invoked = !call
                && written_after(files, &edge.path, edge.end, &["!"])?
                && known.has(c, &name, "kind = 'macro' OR attributes LIKE '%proc_macro%'")?;
            let open_end = invoked
                || match edge.reason.as_deref() {
                    // what leaves the repository does not lead to B
                    Some("outside_root") => false,
                    // another package of the repository is outside to a link: what is called in it, or named as a
                    // function of it, is not
                    Some("external") => {
                        let path = qualifier.unwrap_or_default();
                        (call || known.has(c, &name, "kind IN ('fn', 'function', 'method')")?)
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
                    to: vec![],
                });
            }
            continue;
        }
        let mut local = true;
        for to in &targets {
            local &= known.is_local(c, to)?;
        }
        // a parameter or a variable that is called, or extended, holds what was put in it
        if local && (extends || matches!(edge.kind.as_str(), "calls" | "function_call")) {
            open.push(Open {
                path: edge.path,
                start: Some(edge.start),
                reason: "callback",
                hops,
                names_goal,
                to: vec![],
            });
            continue;
        }
        // A link that may miss what it does not name is followed and is an open end too, as is one to what does not hold
        // all it runs.
        let mut unsure = if edge.status != "resolved" && known.listing {
            left_open(language, edge.reason.as_deref(), &targets)
        } else {
            None
        };
        if known.listing {
            for to in &targets {
                if unsure.is_none() {
                    unsure = known.short(files, to, call)?;
                }
            }
        }
        let mut targets = targets;
        if extends {
            // what another value holds is not known, and the statement that sets it is not what making runs
            let every = targets.len();
            targets.retain(|to| matches!(to.kind.as_str(), "class" | "function"));
            if targets.len() < every {
                unsure.get_or_insert("callback");
            }
        }
        let named = if unsure.is_some() && known.listing {
            targets.clone()
        } else {
            vec![]
        };
        // making one of a class runs more than the class holds itself
        let mut reached: Vec<At> = vec![];
        for to in targets {
            if call && to.kind == "class" {
                reached.extend(constructed(files, &to, false)?);
            }
            reached.push((to, Part::Whole));
        }
        if let Some(reason) = unsure
            && known.listing
        {
            let to = match reason {
                "dispatch" | "no body" | "macro" => named,
                _ => vec![],
            };
            open.push(Open {
                path: edge.path.clone(),
                start: Some(edge.start),
                reason,
                hops,
                names_goal,
                to,
            });
        }
        for (to, part) in reached {
            // a definition that calls itself is a way to itself
            if !known.is_local(c, &to)? {
                // what a class extends is a way on of its own, which only the lines that make one lead to
                let made = call && to.kind == "class";
                for part in [part].into_iter().chain(made.then_some(Part::Heritage)) {
                    links.push(Link {
                        path: edge.path.clone(),
                        start: edge.start,
                        name: name.clone(),
                        proven: edge.status == "resolved",
                        decider: edge.decider.clone(),
                        to: (to.clone(), part),
                    });
                }
            }
        }
    }
    Ok((links, open))
}

/// The first segments of a path that does not leave the repository: the names of its packages, what a Cargo dependency
/// with a `path` is called, which may be another name than its package has, and `crate`, `self` and `super`.
fn inside(files: &mut Files) -> Result<HashSet<String>> {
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
fn beyond(c: &Connection, to: &Key, call: bool) -> Result<Option<&'static str>> {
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
    let Some((parent, attributes, ..)) = item(c, to)? else {
        return Ok(None);
    };
    Ok(
        if matches!(parent.as_deref(), Some("trait" | "interface")) {
            // what implements it may run; a field that is only read or written runs nothing, `get x()` does
            (call || !value || attributes.contains("\"arity:")).then_some("dispatch")
        } else if value {
            // a value holds what was put in it, unless it is written as a function itself
            (call && !attributes.contains("\"plain_fn\"")).then_some("callback")
        } else {
            // a signature that an implementation elsewhere follows
            attributes.contains("\"overload\"").then_some("no body")
        },
    )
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
/// fields, those whose value holds functions as `Made`. What it extends is a step of the walk, not part of this.
fn constructed(files: &mut Files, class: &Key, asked: bool) -> Result<Vec<At>> {
    // Of a file that is not as it was indexed nothing is read: what the graph has the class hold may be gone. The walk
    // comes to the class itself, and says that it is open.
    if !files.load(&class.path)?.is_ok_and(|doc| !doc.changed) {
        return Ok(vec![]);
    }
    type Member = (String, String, i64, i64, i64, i64);
    // a `property` with an arity is a getter or a setter, a member of its own as a method is, and a `plain_fn` one a
    // function the object only holds: making one runs neither
    let held: Vec<Member> = files
        .c
        .prepare_cached(
            "SELECT kind, qualified_name, ordinal, item_start, name_start, item_end FROM symbols
             WHERE path = ?1 AND parent_kind = 'class' AND parent_qualified_name = ?2
                 AND (kind = 'property' AND attributes NOT LIKE '%\"arity:%'
                         AND (?3 OR attributes NOT LIKE '%\"plain_fn\"%')
                     OR name = 'constructor' AND language NOT IN ('java', 'python')
                     OR name IN ('__init__', '__new__') AND language = 'python')
             ORDER BY item_start",
        )?
        .query_map(params![class.path, class.qualified_name, asked], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut members = vec![];
    for (kind, qualified_name, ordinal, start, name, end) in held {
        let mut part = Part::Whole;
        if let Ok(doc) = files.load(&class.path)?
            && matches!(doc.info.language.as_str(), "typescript" | "javascript")
        {
            let lex = files.lex(&doc);
            // a function that is wrapped, or stands under a written type, is held all the same, and is no `plain_fn`;
            // JavaScript gives a method of an object in a field the class for its parent. A chain asked from the class
            // has these lines all the same: only making one runs nothing of them.
            if !asked && lex.holders.contains(&offset(name)) {
                continue;
            }
            let within = |r: &(usize, usize)| offset(start) <= r.0 && r.1 <= offset(end);
            if kind == "property" && lex.held.iter().any(within) {
                part = Part::Made;
            }
        }
        // a `static` field is set when the class is defined, not when one is made, and a `static` method is no
        // constructor
        let once = files.load(&class.path)?.is_ok_and(|doc| {
            let (from, to) = (offset(start), offset(name));
            let before = doc.text().get(from..to).unwrap_or_default();
            // the modifier itself, not the word in what a decorator or a comment says; only then is the file parsed
            before.contains("static") && {
                let lex = files.lex(&doc);
                before.match_indices("static").any(|(at, _)| {
                    !before[..at].ends_with(|c: char| c.is_alphanumeric() || "_.@".contains(c))
                        && before[at + "static".len()..]
                            .starts_with(|c: char| c.is_whitespace() || c == '/')
                        && !within_one(&lex.comments, from + at)
                        && !within_one(&lex.strings, from + at)
                })
            }
        });
        // a chain asked from the class has the lines of every field, a `static` one too
        if !once || asked && kind == "property" {
            let key = Key {
                path: class.path.clone(),
                kind,
                qualified_name,
                ordinal,
            };
            members.push((key, part));
        }
    }
    Ok(members)
}

/// Where a site is in its file.
type Site = (i64, i64, String);
type Targets = HashMap<Site, Vec<Key>>;
/// The name of a site, and the path written before it.
type Names = HashMap<Site, (String, Option<String>)>;

/// The targets and the names of the sites of `edges`, which are of one file and in site order: two reads for them all,
/// not two for each.
fn read_sites(c: &Connection, edges: &[EdgeRow]) -> Result<(Targets, Names)> {
    let (mut targets, mut names) = (Targets::new(), Names::new());
    let Some((first, last)) = edges.first().zip(edges.last()) else {
        return Ok((targets, names));
    };
    let mut statement = c.prepare_cached(
        "SELECT site_start, site_end, site_kind, path, kind, qualified_name, ordinal FROM edge_targets
         WHERE site_path = ?1 AND site_start >= ?2 AND site_start <= ?3
         ORDER BY site_start, site_end, site_kind, path, kind, qualified_name, ordinal",
    )?;
    let mut rows = statement.query(params![first.path, first.start, last.start])?;
    while let Some(r) = rows.next()? {
        let to = Key {
            path: r.get(3)?,
            kind: r.get(4)?,
            qualified_name: r.get(5)?,
            ordinal: r.get(6)?,
        };
        targets
            .entry((r.get(0)?, r.get(1)?, r.get(2)?))
            .or_default()
            .push(to);
    }
    let mut statement = c.prepare_cached(
        "SELECT start, end, kind, name, qualifier FROM sites WHERE path = ?1 AND start >= ?2 AND start <= ?3",
    )?;
    let mut rows = statement.query(params![first.path, first.start, last.start])?;
    while let Some(r) = rows.next()? {
        names.insert((r.get(0)?, r.get(1)?, r.get(2)?), (r.get(3)?, r.get(4)?));
    }
    Ok((targets, names))
}

/// A route: each hop's target, the sites that link to it from the definition before, and which of the target runs.
type Route<'a> = Vec<(&'a Key, Vec<&'a Link>, &'a Part)>;

/// The simple routes from a start to a goal of at most `longest` hops, each with its start, and whether the walk
/// stopped before all of them.
fn routes<'a>(
    nodes: &'a HashMap<At, Node>,
    starts: &'a [At],
    goals: &HashSet<Key>,
    longest: usize,
) -> (Vec<(&'a Key, Route<'a>)>, bool) {
    // links still needed from each definition to a goal, so that no walk runs where none arrives
    let mut left: HashMap<&At, usize> = HashMap::new();
    let mut order: Vec<(&At, &Node)> = nodes.iter().collect();
    order.sort_by(|a, b| a.0.cmp(b.0));
    for distance in 1..=longest {
        let found: Vec<&At> = order
            .iter()
            .filter(|(at, node)| {
                !left.contains_key(*at)
                    && node.links.iter().any(|l| {
                        if distance == 1 {
                            goals.contains(&l.to.0)
                        } else {
                            left.get(&l.to).is_some_and(|&d| d == distance - 1)
                        }
                    })
            })
            .map(|(at, _)| *at)
            .collect();
        left.extend(found.into_iter().map(|at| (at, distance)));
    }
    let mut walk = Walk {
        nodes,
        goals,
        left,
        on: HashSet::new(),
        start: &starts[0],
        route: vec![],
        found: vec![],
        steps: 0,
    };
    for start in starts {
        walk.start = start;
        walk.on.insert(&start.0);
        walk.from(start, longest);
        walk.on.remove(&start.0);
    }
    // the walk stopped at enough routes, or at its bound of steps
    let stopped = walk.found.len() >= COUNTED || walk.steps > STEPS;
    // A definition reached both as it is and as made is one step: a route found both ways is one route, with the lines
    // of each way that does arrive.
    let mut merged: Vec<(&Key, Route)> = vec![];
    let mut seen: HashMap<Vec<(&Key, bool)>, usize> = HashMap::new();
    for (start, route) in walk.found {
        let steps = std::iter::once(&start.0)
            .chain(route.iter().map(|step| step.0))
            .zip(std::iter::once(&start.1).chain(route.iter().map(|step| step.2)))
            .map(|(key, part)| (key, *part == Part::Heritage))
            .collect();
        match seen.entry(steps) {
            Entry::Occupied(at) => {
                for (into, step) in merged[*at.get()].1.iter_mut().zip(route) {
                    into.1.extend(step.1);
                }
            }
            Entry::Vacant(free) => {
                free.insert(merged.len());
                merged.push((&start.0, route));
            }
        }
    }
    (merged, stopped)
}

struct Walk<'a, 'g> {
    nodes: &'a HashMap<At, Node>,
    goals: &'g HashSet<Key>,
    left: HashMap<&'a At, usize>,
    on: HashSet<&'a Key>,
    start: &'a At,
    route: Route<'a>,
    found: Vec<(&'a At, Route<'a>)>,
    steps: usize,
}

impl<'a> Walk<'a, '_> {
    fn from(&mut self, at: &At, hops: usize) {
        let Some(node) = self.nodes.get(at) else {
            return;
        };
        let mut next: BTreeMap<&'a At, Vec<&'a Link>> = BTreeMap::new();
        for link in &node.links {
            next.entry(&link.to).or_default().push(link);
        }
        for (at, links) in next {
            let (to, part) = at;
            // a goal is reached once, not again for what it extends
            if *part == Part::Heritage && self.goals.contains(to) {
                continue;
            }
            self.steps += 1;
            if self.found.len() >= COUNTED || self.steps > STEPS {
                return;
            }
            // a route passes nothing twice, but it may end where it started
            if self.on.contains(to) && !self.goals.contains(to) {
                continue;
            }
            if self.goals.contains(to) {
                self.route.push((to, links, part));
                self.found.push((self.start, self.route.clone()));
                self.route.pop();
            } else if hops > 1 && self.left.get(at).is_some_and(|&d| d < hops) {
                self.on.insert(to);
                self.route.push((to, links, part));
                self.from(at, hops - 1);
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
    let mut rows: Vec<String> = vec![];
    // calls of one line that would print the same row print it once, and each of them counts
    for end in open {
        if rows.len() == ENDS_SHOWN {
            break;
        }
        let mut row = format!("  text, {}  {}", end.reason, render::path_token(&end.path));
        if let Some(start) = end.start
            && let Some(doc) = files.check(&end.path, warnings)?
        {
            let line = files.stored_line(&end.path, start)?;
            let _ = write!(row, ":{line}");
            match end.to.as_slice() {
                [] => {}
                [to] => {
                    let _ = write!(row, "  ->{}", super::uses::place(files, to, warnings)?);
                }
                several => {
                    let _ = write!(row, "  ->?{}", several.len());
                }
            }
            let _ = write!(row, "  {}", render::source(&doc, line));
        }
        if !rows.contains(&row) {
            rows.push(row);
        }
    }
    Ok(Found::Unlinked { rows, count })
}
