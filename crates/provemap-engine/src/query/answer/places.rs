//! The places of an answer about definitions: the lines that use them, by the stored links, and the users of those
//! users. A file that changed since it was indexed gives no stored link.

use super::source::{Doc, Files, Warnings};
use super::subject;
use super::*;
use crate::role;

/// A line with a proven use.
pub(super) struct Use {
    /// The definitions around the uses on the line, `-` for one outside any.
    pub owners: BTreeSet<String>,
    /// The weakest of the levels of the uses on the line.
    pub level: &'static str,
    /// The index of each definition used, for an answer about several.
    pub which: BTreeSet<usize>,
    pub test: bool,
    pub source: String,
    /// A line of a text answer that only names or imports what is asked about: `omitted` counts it among the other
    /// lines, and it goes with the mentions.
    pub other: bool,
}

/// A line that no proven link accounts for.
pub(super) struct Open {
    /// The level, without the reason.
    pub level: &'static str,
    pub reason: Option<&'static str>,
    pub test: bool,
    pub source: String,
}

/// A definition that uses a user.
pub(super) struct Indirect {
    /// The order of its file, and where a cut puts it: by the role of the place it stands at.
    pub rank: u8,
    pub cut: u8,
    pub path: String,
    pub line: usize,
    pub owner: String,
    pub level: &'static str,
    /// The definition it comes through.
    pub via: String,
    /// The number of links between it and the definition asked about.
    pub hop: usize,
}

/// A file of a place, in the order of the answer: by role, then path.
pub(super) type FileAt = (u8, String);
/// A line of a place in that order.
pub(super) type LineAt = (u8, String, usize);

#[derive(Default)]
pub(super) struct Places {
    pub uses: BTreeMap<LineAt, Use>,
    /// The lines of proven imports, which are no uses.
    pub imports: BTreeMap<FileAt, BTreeSet<usize>>,
    pub open: BTreeMap<LineAt, Open>,
    /// Lines that only name what is asked about: what they are, by line.
    pub mentions: BTreeMap<LineAt, &'static str>,
    pub indirect: Vec<Indirect>,
    /// Functions on the way of the walk with no linked user, and no line that names them but definitions.
    pub no_user: Vec<String>,
    /// Functions on the way with no linked user that other lines name.
    pub open_ends: BTreeSet<String>,
    /// Programs past the size cap, which no link and no text answer is read from.
    pub large: Vec<String>,
    /// The bytes of files past the size cap that were read as text: what is left of the bound for them is less by this.
    pub read_past_cap: u64,
    /// Something that may hold a use of one of those functions was not looked into.
    pub blind: bool,
    /// Matches in data files, which are counted and never quoted: lines and files.
    pub data: (usize, usize),
    /// Data files that could not be read, each with why: named where an answer would say that nothing has a name.
    pub unread_data: Vec<(String, String)>,
    /// Lines where a member follows the name of a module from outside the repository: another item.
    pub elsewhere: usize,
    /// Those lines by what the member follows, as `module.member`.
    pub another: BTreeMap<String, usize>,
    /// The files that name the type of a member asked about: their lines come first and are dropped last.
    pub near: BTreeSet<String>,
    /// The notes of the other names that unproven imports give, each with the file it counts in.
    pub aliases: Vec<(String, String)>,
    pub warnings: Warnings,
    /// The answer cannot know that nothing is left out.
    pub unsure: bool,
    /// The answer is about several definitions, so a row says which one it uses.
    pub several: bool,
}

/// Indirect users are walked as far as today's tools walk (`relations` takes a depth of 3 at most).
const DEPTH: usize = 3;

/// The order of the roles in an answer.
pub(super) fn rank(role: &str) -> u8 {
    match role {
        role::CODE => 0,
        role::DOCUMENT => 1,
        role::TEST => 2,
        role::FIXTURE | role::GENERATED => 3,
        _ => 4,
    }
}

/// The role of what stands at `at` of a file of `role`: what a test range of the file holds (`files.test_spans`) is a
/// test's, as `ROLE_ORDER` has it.
pub(super) fn role_at<'r>(role: &'r str, tests: &[(usize, usize)], at: usize) -> &'r str {
    if rank(role) < rank(role::TEST) && tests.iter().any(|&(from, to)| from <= at && at < to) {
        role::TEST
    } else {
        role
    }
}

/// `scoped` is a link that knows the receiver or owner and finds the member on it.
pub(super) fn level_of(decider: &str) -> &'static str {
    match decider {
        "rust.field" | "ts.this" | "ts.member" => "scoped",
        _ => "exact",
    }
}

/// Why a line has no link, in the words of the answer.
pub(super) fn why(reason: Option<&str>) -> &'static str {
    match reason {
        Some("receiver_unknown") => "unknown receiver",
        Some("external" | "outside_root") => "external",
        Some("no_such_target" | "missing_file") => "target not found",
        Some("macro_unexpanded") => "a macro may define it",
        Some("dynamic_arg" | "dynamic_sql_literal" | "dynamic_sql_variable") => "dynamic",
        Some("parse_error") => "unparsed",
        Some("ambiguous_name" | "ambiguous_schema") => "several targets",
        _ => "not proven",
    }
}

/// An edge to one of the keys asked about.
pub(super) struct Edge {
    /// The index of that key.
    pub to: usize,
    pub path: String,
    pub start: i64,
    pub end: i64,
    pub kind: String,
    pub status: String,
    pub reason: Option<String>,
    pub decider: String,
}

/// The edges whose targets include one of `keys`, with one statement for all of them.
pub(super) fn edges_to(c: &Connection, keys: &[&Key]) -> Result<Vec<Edge>> {
    let mut statement = c.prepare_cached(
        // an export specifier binds a name and uses nothing, so it is taken as an import is
        "SELECT j.key, e.site_path, e.site_start, e.site_end,
             iif(e.site_kind = 'references.export', 'imports', e.kind), e.status, e.reason, e.decider
         FROM json_each(?1) AS j
         CROSS JOIN edge_targets AS t ON t.path = j.value ->> 0 AND t.kind = j.value ->> 1
             AND t.qualified_name = j.value ->> 2 AND t.ordinal = j.value ->> 3
         JOIN edges AS e ON e.site_path = t.site_path AND e.site_start = t.site_start AND e.site_end = t.site_end
             AND e.site_kind = t.site_kind
         ORDER BY e.site_path, e.site_start, j.key",
    )?;
    let rows = statement
        .query_map([keys_json(keys.iter().copied())], |r| {
            Ok(Edge {
                // `json_each` numbers the array from 0.
                to: usize::try_from(r.get::<_, i64>(0)?).unwrap_or_default(),
                path: r.get(1)?,
                start: r.get(2)?,
                end: r.get(3)?,
                kind: r.get(4)?,
                status: r.get(5)?,
                reason: r.get(6)?,
                decider: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The definition around a site, when it is one that can itself be used: not a module, a crate or an `impl`.
pub(super) fn owner(
    c: &Connection,
    owners: &mut Owners,
    path: &str,
    start: i64,
    end: i64,
) -> Result<Option<Key>> {
    Ok(owners.owner(c, path, start, end)?.filter(|k| {
        !matches!(
            k.kind.as_str(),
            "module" | "crate" | "mod" | "config" | "impl" | "namespace"
        )
    }))
}

pub(super) fn offset(n: i64) -> usize {
    usize::try_from(n).unwrap_or_default()
}

/// The lines that use the definitions asked about, by the graph's links. `targets` are the keys whose edges are uses
/// of them, each with the index of its definition.
pub(super) fn linked(
    c: &Connection,
    files: &mut Files,
    targets: &[(Key, usize)],
    found: &mut Places,
) -> Result<()> {
    let keys: Vec<&Key> = targets.iter().map(|t| &t.0).collect();
    let of: Vec<usize> = targets.iter().map(|t| t.1).collect();
    let mut owners = Owners::default();
    for mut edge in edges_to(c, &keys)? {
        let Some(doc) = files.check(&edge.path, &mut found.warnings)? else {
            continue;
        };
        edge.to = of[edge.to];
        add(c, &mut owners, &doc, &edge, found)?;
    }
    Ok(())
}

fn add(
    c: &Connection,
    owners: &mut Owners,
    doc: &Doc,
    edge: &Edge,
    found: &mut Places,
) -> Result<()> {
    let line = doc.line(offset(edge.start));
    let at = (rank(&doc.info.role), edge.path.clone(), line);
    // A document names a definition and does not use it.
    if doc.is_document() {
        found.mentions.insert(at, "document");
        return Ok(());
    }
    if doc.info.role == role::DATA {
        return Ok(());
    }
    let import = edge.kind == "imports";
    let test = doc.in_test(offset(edge.start));
    match edge.status.as_str() {
        "resolved" if import => {
            found.imports.entry((at.0, at.1)).or_default().insert(line);
        }
        "resolved" => {
            let owner = match owner(c, owners, &edge.path, edge.start, edge.end)? {
                Some(key) => subject::display(&key),
                None => "-".into(),
            };
            let level = level_of(&edge.decider);
            let used = found.uses.entry(at).or_insert_with(|| Use {
                owners: BTreeSet::new(),
                level,
                which: BTreeSet::new(),
                test,
                source: render::source(doc, line),
                other: false,
            });
            if level == "scoped" {
                used.level = level;
            }
            used.owners.insert(owner);
            used.which.insert(edge.to);
        }
        _ => {
            let (level, reason) = if import {
                ("import", Some("not proven"))
            } else {
                ("possible", Some(why(edge.reason.as_deref())))
            };
            found.open.entry(at).or_insert_with(|| Open {
                level,
                reason,
                test,
                source: render::source(doc, line),
            });
        }
    }
    Ok(())
}

/// The definitions that use a user of what is asked about, by proven links. Gives the functions on the way whose
/// users were looked for and not found, tests aside.
pub(super) fn indirect(
    c: &Connection,
    files: &mut Files,
    targets: &[(Key, usize)],
    found: &mut Places,
) -> Result<Vec<Key>> {
    let asked: Vec<&Key> = targets.iter().map(|t| &t.0).collect();
    let mut seen: HashSet<Key> = asked.iter().map(|&key| key.clone()).collect();
    let mut owners = Owners::default();
    let mut frontier = vec![];
    // how sure the chain from each user to what is asked about is: that of its weakest link
    let mut chain: HashMap<Key, &'static str> = HashMap::new();
    for edge in edges_to(c, &asked)? {
        if edge.status == "resolved"
            && edge.kind != "imports"
            && let Some(doc) = files.check(&edge.path, &mut found.warnings)?
            && let Some(key) = owner(c, &mut owners, &edge.path, edge.start, edge.end)?
        {
            // of a direct user's links any one will do
            let best = chain.entry(key.clone()).or_insert("scoped");
            if level_of(&edge.decider) == "exact" {
                *best = "exact";
            }
            if seen.insert(key.clone()) && !doc.in_test(offset(edge.start)) {
                frontier.push(key);
            }
        }
    }
    let mut lone = vec![];
    for hop in 2..=DEPTH {
        let mut next = vec![];
        let mut used = vec![false; frontier.len()];
        for edge in edges_to(c, &frontier.iter().collect::<Vec<_>>())? {
            if edge.status != "resolved" || edge.kind == "imports" {
                continue;
            }
            used[edge.to] = true;
            let Some(doc) = files.check(&edge.path, &mut found.warnings)? else {
                continue;
            };
            let Some(key) = owner(c, &mut owners, &edge.path, edge.start, edge.end)? else {
                continue;
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            let Some(def) = subject::def_of(c, &key)? else {
                continue;
            };
            let at = offset(def.name_start);
            let level = match chain.get(&frontier[edge.to]) {
                Some(&"scoped") => "scoped",
                _ => level_of(&edge.decider),
            };
            chain.insert(key.clone(), level);
            found.indirect.push(Indirect {
                rank: rank(&doc.info.role),
                cut: rank(role_at(&doc.info.role, &doc.info.tests, at)),
                path: key.path.clone(),
                line: files.stored_line(&key.path, def.name_start)?,
                owner: subject::display(&key),
                level,
                via: subject::display(&frontier[edge.to]),
                hop,
            });
            // What a test reaches is not looked further.
            if !doc.in_test(offset(edge.start)) {
                next.push(key);
            }
        }
        lone.extend(
            frontier
                .into_iter()
                .zip(used)
                .filter(|(_, used)| !used)
                .map(|(key, _)| key),
        );
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }
    Ok(lone)
}
