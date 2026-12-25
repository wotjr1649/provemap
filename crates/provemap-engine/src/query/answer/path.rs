//! `view=path`: how `A -> B`. Every shortest chain of links from A to B and those up to two hops longer; or, when no
//! chain reaches B, the calls on the way that could not be linked. "No path" only when none was left open.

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
    let inside = inside(files)?;
    let mut frontier = starts.clone();
    let mut seen: HashSet<Key> = starts.iter().cloned().collect();
    let mut owners = Owners::default();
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
            nodes.insert(key, Node { links });
        }
        hops += 1;
        frontier = next;
    }
    let Some(shortest) = shortest else {
        let Some(goal) = to.defs.first() else {
            return Ok(Found::None);
        };
        return ends(files, open, &goal.key.path, warnings);
    };
    let mut routes = routes(&nodes, &starts, &goals, shortest + LONGER);
    let more = routes.len() >= COUNTED;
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
        let every = EdgeFilter {
            locals: true,
            ..EdgeFilter::default()
        };
        owned_edges(c, owners, key, &every, usize::MAX)?
    } else {
        super::uses::within(c, key)?
    };
    for edge in edges {
        if !matches!(
            edge.kind.as_str(),
            "calls"
                | "references"
                | "proc_call"
                | "function_call"
                | "view_use"
                | "table_read"
                | "table_write"
        ) {
            continue;
        }
        let targets = edge_targets(c, &edge)?;
        let (name, qualifier): (String, Option<String>) = c
            .prepare_cached(
                "SELECT name, qualifier FROM sites WHERE path = ?1 AND start = ?2 AND end = ?3 AND kind = ?4",
            )?
            .query_row(
                params![edge.path, edge.start, edge.end, edge.site_kind],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
        let names_goal = sought.contains(name.as_str());
        if targets.is_empty() {
            let call = matches!(edge.kind.as_str(), "calls" | "proc_call" | "function_call");
            let open_end = match edge.reason.as_deref() {
                // what leaves the repository does not lead to B
                Some("outside_root") => false,
                Some("external") => {
                    let path = qualifier.unwrap_or_default();
                    call && stays(c, &edge.path, &path, &name, inside)?
                }
                // among the tokens of a macro a name is stored as a reference, whatever it does there
                Some("macro_unexpanded") if !call => {
                    called(files, &edge.path, edge.end)? && defined(c, &name)?
                }
                _ => call,
            };
            if open_end {
                open.push(Open {
                    path: edge.path,
                    start: Some(edge.start),
                    reason: why(edge.reason.as_deref()),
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
            if &to != key && !is_local(c, &to)? {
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
                .is_ok_and(|doc| has_path(doc.text(), offset(start)))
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

/// Whether the dependency a `Cargo.toml` declares at `at` has a `path`: on its line, or in the table it heads.
fn has_path(text: &str, at: usize) -> bool {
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
    after.any(|s| s.trim_start().starts_with('='))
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
    Ok(c.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM symbols WHERE name = ?1 AND kind IN ('fn', 'struct', 'variant'))",
    )?
    .query_row([name], |r| r.get(0))?)
}

/// Whether what ends at `end` is written as a call.
fn called(files: &mut Files, path: &str, end: i64) -> Result<bool> {
    Ok(files.load(path)?.is_ok_and(|doc| {
        let rest = doc
            .text()
            .get(offset(end)..)
            .unwrap_or_default()
            .trim_start();
        !doc.changed && (rest.starts_with('(') || rest.starts_with("::<"))
    }))
}

/// A route: each hop's target and the sites that link to it from the definition before.
type Route<'a> = Vec<(&'a Key, Vec<&'a Link>)>;

/// The simple routes from a start to a goal of at most `longest` hops.
fn routes<'a>(
    nodes: &'a HashMap<Key, Node>,
    starts: &'a [Key],
    goals: &HashSet<Key>,
    longest: usize,
) -> Vec<Route<'a>> {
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
    walk.found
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
            if self.on.contains(to) {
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
