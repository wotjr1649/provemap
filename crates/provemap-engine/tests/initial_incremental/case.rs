//! The graphs of one case, its engine calls and the comparisons.

use crate::common::put;
use provemap_engine::confine::Root;
use provemap_engine::index::{Dispatch, Indexer, Report};
use provemap_engine::markdown::mixed;
use provemap_engine::store::{self, Reader, Writer};
use rusqlite::{Connection, ErrorCode, types::Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{ErrorKind, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

/// Why a case ended early. A `Fail` is a difference or a defect; `Invalid` is a run that proves nothing.
pub enum Stop {
    Fail(String),
    Invalid(String),
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Stop::Fail(why) => write!(f, "fail: {why}"),
            Stop::Invalid(why) => write!(f, "invalid: {why}"),
        }
    }
}

pub type Ix = Indexer<Dispatch>;

#[derive(Clone, Copy, Debug)]
pub enum Call<'a> {
    Update(&'a [&'a str]),
    Sweep,
    Rehash,
}

/// Opens a writer that creates `data`, so that the first index takes the initial-selection path; `ordinary` opens it twice.
pub fn open(tree: &Path, data: &Path, ordinary: bool) -> Ix {
    let mut writer = Writer::open(data).unwrap().expect("lease");
    if ordinary {
        drop(writer);
        writer = Writer::open(data).unwrap().expect("lease");
    }
    Indexer::new(Root::new(tree).unwrap(), writer, mixed())
}

/// Appends one line to a file, which it creates if need be.
pub fn append(file: &Path, line: &str) {
    let open_line = match std::fs::read(file) {
        Ok(text) => !text.is_empty() && !text.ends_with(b"\n"),
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => panic!("invalid: reading a file to append {line:?}: {error}"),
    };
    let separator = if open_line { "\n" } else { "" };
    std::fs::File::options()
        .create(true)
        .append(true)
        .open(file)
        .unwrap()
        .write_all(format!("{separator}{line}\n").as_bytes())
        .unwrap();
}

/// No graph may be where one is to be made: the open would update it, and equality with it would mean nothing.
pub fn absent(data: &Path) -> Result<(), Stop> {
    let graph = data.file_name().unwrap_or_default().to_string_lossy();
    match data.join("graph.db").try_exists() {
        Ok(false) => Ok(()),
        Ok(true) => Err(Stop::Invalid(format!("{graph} holds a graph already"))),
        Err(error) => Err(Stop::Invalid(format!(
            "looking for {graph}/graph.db: {error}"
        ))),
    }
}

/// Removes the last fresh build.
fn cleared(data: &Path) -> Result<(), Stop> {
    match std::fs::remove_dir_all(data) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            let graph = data.file_name().unwrap_or_default().to_string_lossy();
            Err(Stop::Invalid(format!(
                "removing the last {graph} build: {error}"
            )))
        }
        _ => absent(data),
    }
}

/// Copies a directory; a name ending `suffix` loses it.
pub fn copy_tree(from: &Path, to: &Path, suffix: &str) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &to.join(name), suffix);
        } else {
            let name = name.strip_suffix(suffix).unwrap_or(&name);
            std::fs::copy(entry.path(), to.join(name)).unwrap();
        }
    }
}

/// One engine call, between the progress lines that a timeout or a crash leaves behind. `expect` names the row of the path
/// proof the call must match.
pub fn engine(
    case: &str,
    dir: &Path,
    step: &str,
    graph: &str,
    ix: &mut Ix,
    call: Call,
    expect: Option<&str>,
) -> Result<Report, Stop> {
    let what = format!("{case} {step} {graph} {call:?}");
    let progress = dir.join("progress.txt");
    append(&progress, &format!("begin {what}"));
    let result = catch_unwind(AssertUnwindSafe(|| match call {
        Call::Update(paths) => ix.update(&paths.iter().map(|p| p.to_string()).collect::<Vec<_>>()),
        Call::Sweep => ix.sweep(),
        Call::Rehash => ix.rehash(),
    }));
    append(&progress, &format!("end {what}"));
    let report = match result {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => return Err(Stop::Fail(format!("{what}: {error}"))),
        Err(_) => return Err(Stop::Fail(format!("{what}: panic (see the output)"))),
    };
    if let Some(expect) = expect {
        let epoch = ix.writer().db_epoch().unwrap();
        let version = report.version.unwrap_or(0);
        let line = format!("{step}\t{graph}\t{epoch}\t{version}\t{expect}");
        append(&dir.join("calls.tsv"), &line);
    }
    Ok(report)
}

type Sections = BTreeMap<String, Vec<String>>;

/// What is compared of one graph: every table (between the twins) and everything a fresh build must share.
pub struct Snapshot {
    tables: Sections,
    fresh: Sections,
}

fn rows(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = conn.prepare(sql)?;
    let columns = statement.column_count();
    statement
        .query_map([], |row| {
            let values: rusqlite::Result<Vec<String>> = (0..columns)
                .map(|i| row.get::<_, Value>(i).map(|v| format!("{v:?}")))
                .collect();
            Ok(values?.join("\t"))
        })?
        .collect()
}

pub fn snapshot(data: &Path) -> Result<Snapshot, Stop> {
    const TABLES: [&str; 9] = [
        "anchors",
        "edge_targets",
        "edges",
        "files",
        "meta",
        "names",
        "queue",
        "sites",
        "symbols",
    ];
    let read = |conn: &Connection| {
        let mut tables = Sections::new();
        let list = "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name";
        let mut statement = conn.prepare(list)?;
        let names: Vec<String> = statement
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for table in &names {
            // the full-text index follows history; `names` and the integrity check cover it
            if table == "names_fts" || table.starts_with("names_fts_") {
                continue;
            }
            let mut columns = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
            let columns: Vec<String> = columns
                .query_map([table], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?;
            let columns: Vec<String> = columns
                .iter()
                .filter(|c| !(table == "names" && *c == "id"))
                .map(|c| format!("\"{c}\""))
                .collect();
            let columns = columns.join(", ");
            let sql = format!("SELECT {columns} FROM \"{table}\" ORDER BY {columns}");
            tables.insert(table.clone(), rows(conn, &sql)?);
        }
        let mut fresh = Sections::new();
        let dump = store::dump(conn)?;
        fresh.insert("dump".into(), dump.lines().map(str::to_owned).collect());
        for (section, sql) in [
            (
                "meta",
                "SELECT key, value FROM meta WHERE key IN
                 ('components', 'partitions', 'walk_inputs', 'head', 'discovery_pending') ORDER BY key",
            ),
            ("queue", "SELECT path FROM queue ORDER BY path"),
            (
                "files",
                "SELECT path, size, mtime_ns, folded_path FROM files ORDER BY path",
            ),
            ("names", "SELECT path, text FROM names ORDER BY path, text"),
            (
                "edge_targets without an edge",
                "SELECT * FROM edge_targets t WHERE NOT EXISTS (SELECT 1 FROM edges e WHERE e.site_path = t.site_path
                 AND e.site_start = t.site_start AND e.site_end = t.site_end AND e.site_kind = t.site_kind)
                 ORDER BY 1, 2, 3, 4, 5, 6, 7, 8",
            ),
        ] {
            fresh.insert(section.into(), rows(conn, sql)?);
        }
        let completion = format!("{:?}", store::completion(conn)?);
        fresh.insert("completion".into(), vec![completion]);
        let languages = format!("{:?}", store::language_status(conn)?);
        fresh.insert("language_status".into(), vec![languages]);
        // history, not facts of the graph
        if let Some(meta) = tables.get_mut("meta") {
            meta.retain(|row| {
                !row.starts_with("Text(\"db_epoch\")\t")
                    && !row.starts_with("Text(\"commit_time_ms\")\t")
            });
        }
        Ok(Snapshot { tables, fresh })
    };
    let snapshot = Reader::open(data)
        .and_then(|mut reader| reader.read(read))
        .map_err(|error| Stop::Fail(format!("reading a graph: {error}")))?
        .value;
    if !snapshot.tables.keys().eq(TABLES.iter()) {
        let found: Vec<&String> = snapshot.tables.keys().collect();
        return Err(Stop::Invalid(format!("unexpected tables: {found:?}")));
    }
    Ok(snapshot)
}

/// The sections that differ, each with the rows that only one side has.
fn diff(label: &str, a: &Sections, b: &Sections) -> Vec<(String, String)> {
    let only = |from: &[String], other: &[String]| {
        let mut rest = other.to_vec();
        let mut out = vec![];
        for line in from {
            match rest.iter().position(|o| o == line) {
                Some(i) => drop(rest.swap_remove(i)),
                None => out.push(line.clone()),
            }
        }
        out
    };
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .filter(|key| a.get(*key) != b.get(*key))
        .map(|key| {
            let x = a.get(key).map_or(&[][..], Vec::as_slice);
            let y = b.get(key).map_or(&[][..], Vec::as_slice);
            let mut text = format!("{label}, {key} (< first only, > second only):");
            for (mark, lines) in [('<', only(x, y)), ('>', only(y, x))] {
                for line in lines {
                    text.push_str(&format!("\n{mark} {line}"));
                }
            }
            (key.clone(), text)
        })
        .collect()
}

/// The differences between a graph and a fresh build, by section.
pub fn against_fresh(graph: &Path, fresh: &Path) -> Result<Vec<(String, String)>, Stop> {
    let (graph, fresh) = (snapshot(graph)?, snapshot(fresh)?);
    Ok(diff("against a fresh build", &graph.fresh, &fresh.fresh))
}

fn full_text_check(data: &Path) -> rusqlite::Result<usize> {
    Connection::open(data.join("graph.db"))?.execute(
        "INSERT INTO names_fts(names_fts, rank) VALUES('integrity-check', 1)",
        [],
    )
}

/// The graphs N (first index on the initial-selection path) and O (ordinary twin) of one tree.
pub struct Case<'a> {
    name: &'a str,
    dir: &'a Path,
    pub tree: PathBuf,
    graphs: Option<(Ix, Ix)>,
    dump: Vec<String>,
}

impl<'a> Case<'a> {
    /// Makes the first index of N and O and compares it as every step is compared.
    pub fn start(name: &'a str, dir: &'a Path) -> Result<Self, Stop> {
        for graph in ["n", "o"] {
            absent(&dir.join(graph))?;
        }
        let tree = dir.join("tree");
        let graphs = (
            open(&tree, &dir.join("n"), false),
            open(&tree, &dir.join("o"), true),
        );
        let mut case = Case {
            name,
            dir,
            tree,
            graphs: Some(graphs),
            dump: vec![],
        };
        case.run("first", Call::Rehash, ["new", "ordinary"])?;
        Ok(case)
    }

    pub fn reopen(&mut self) {
        // the old writers give up their leases first
        self.graphs = None;
        self.graphs = Some((
            open(&self.tree, &self.dir.join("n"), false),
            open(&self.tree, &self.dir.join("o"), false),
        ));
    }

    pub fn step(&mut self, id: &str, call: Call) -> Result<(), Stop> {
        self.run(id, call, ["step", "step"])
    }

    fn run(&mut self, id: &str, call: Call, expect: [&str; 2]) -> Result<(), Stop> {
        let dir = self.dir;
        append(&dir.join("steps.txt"), &format!("{id} {call:?}"));
        let (n, o) = self.graphs.as_mut().expect("open graphs");
        let a = engine(self.name, dir, id, "n", n, call, Some(expect[0]))?;
        let b = engine(self.name, dir, id, "o", o, call, Some(expect[1]))?;
        for (graph, ordinary, expect) in [("fnew", false, "new"), ("ford", true, "ordinary")] {
            let data = dir.join(graph);
            cleared(&data)?;
            let mut ix = open(&self.tree, &data, ordinary);
            engine(
                self.name,
                dir,
                id,
                graph,
                &mut ix,
                Call::Rehash,
                Some(expect),
            )?;
        }
        let n = snapshot(&dir.join("n"))?;
        let o = snapshot(&dir.join("o"))?;
        let fnew = snapshot(&dir.join("fnew"))?;
        let ford = snapshot(&dir.join("ford"))?;
        let mut found = diff("N against O", &n.tables, &o.tables);
        if a != b {
            let text = format!("reports of N and O:\n  {a:?}\n  {b:?}");
            found.push(("report".into(), text));
        }
        for (label, left, right) in [
            ("N against F-new", &n, &fnew),
            ("N against F-ord", &n, &ford),
            ("O against F-new", &o, &fnew),
            ("O against F-ord", &o, &ford),
        ] {
            found.extend(diff(label, &left.fresh, &right.fresh));
        }
        let name = self.name;
        if !found.is_empty() {
            let text: Vec<String> = found.into_iter().map(|(_, text)| text).collect();
            let text = text.join("\n");
            put(dir, "difference.txt", &text);
            println!("verdict {name} {id}: DIFFERENT");
            let head: String = text.chars().take(3000).collect();
            return Err(Stop::Fail(format!("{name} {id} differs:\n{head}")));
        }
        let unchanged = n.fresh["dump"] == self.dump;
        let Some(version) = a.version.filter(|_| !unchanged) else {
            let message = format!("{name} {id} publishes nothing or leaves the dump unchanged");
            return Err(Stop::Invalid(message));
        };
        self.dump = n.fresh["dump"].clone();
        println!(
            "verdict {name} {id}: equal (graph {version}, {} sites resolved)",
            a.resolved
        );
        Ok(())
    }

    /// The full-text indexes of N and O, which the rows alone do not show.
    pub fn finish(mut self) -> Result<(), Stop> {
        self.graphs = None;
        for graph in ["n", "o"] {
            full_text_check(&self.dir.join(graph)).map_err(|e| {
                Stop::Fail(format!("{} full-text check of {graph}: {e}", self.name))
            })?;
        }
        println!("verdict {} full-text check of N and O: ok", self.name);
        Ok(())
    }
}

/// Whether the full-text check finds a planted copy damaged; any other error proves nothing.
fn damaged(data: &Path) -> Result<bool, Stop> {
    match full_text_check(data) {
        Ok(_) => Ok(false),
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseCorrupt) => Ok(true),
        Err(error) => Err(Stop::Invalid(format!(
            "control N2: the full-text check: {error}"
        ))),
    }
}

/// Control N2: one planted change in a copy of the finished N must be reported with its table.
pub fn plants(dir: &Path) -> Result<(), Stop> {
    let finished = snapshot(&dir.join("n"))?;
    for (table, section, sql) in [
        (
            "names",
            "names",
            "UPDATE names SET text = text || 'planted' WHERE id = (SELECT min(id) FROM names)",
        ),
        (
            "meta",
            "meta",
            "UPDATE meta SET value = value || 'planted' WHERE key = 'walk_inputs'",
        ),
        (
            "files",
            "files",
            "UPDATE files SET mtime_ns = mtime_ns + 1 WHERE path = (SELECT min(path) FROM files)",
        ),
        (
            "edges",
            "dump",
            "UPDATE edges SET decider = 'planted' WHERE (site_path, site_start, site_end, site_kind) =
             (SELECT site_path, site_start, site_end, site_kind FROM edges LIMIT 1)",
        ),
    ] {
        let data = dir.join(format!("plant-{table}"));
        copy_tree(&dir.join("n"), &data, "");
        let conn = Connection::open(data.join("graph.db")).unwrap();
        assert_eq!(conn.execute(sql, []).unwrap(), 1, "{table}");
        drop(conn);
        let planted = snapshot(&data)?;
        let twin = diff("N2", &finished.tables, &planted.tables);
        let fresh = diff("N2", &finished.fresh, &planted.fresh);
        let mut missed =
            !twin.iter().any(|(s, _)| s == table) || !fresh.iter().any(|(s, _)| s == section);
        if table == "names" {
            missed |= !damaged(&data)?;
        }
        if missed {
            return Err(Stop::Invalid(format!("control N2 not detected: {table}")));
        }
        println!("control N2 {table}: detected");
    }
    Ok(())
}
