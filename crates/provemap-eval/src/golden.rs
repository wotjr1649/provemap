//! Rust goldens (spec, "Oracle contract"): `rust-analyzer scip` on a copy of a fetched corpus, converted to one JSON
//! line per oracle edge at a covered site, with UTF-8 byte offsets in the BOM-less file text.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::corpora::Corpus;
use crate::kinds::Lang;
use crate::scip::{self, DEFINITION};

#[derive(Serialize)]
pub struct Header<'a> {
    pub corpus: &'a str,
    pub repository: &'a str,
    pub commit: &'a str,
    pub tree_digest: &'a str,
    pub oracle: String,
    pub platform: String,
    pub generated: &'a str,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Clone, Debug)]
pub struct Span {
    pub path: String,
    pub start: usize,
    pub end: usize,
}

/// One oracle edge: the site, its kind, and the definitions of the symbols there. `external` is set when a symbol at
/// the site has no definition in the corpus (the standard library). A site with several symbols (a shorthand field)
/// is one edge with all their targets. A TypeScript edge has only its in-corpus targets: one without targets is always
/// `external` (owner decision 2026-12-05).
#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Edge {
    #[serde(flatten)]
    pub site: Span,
    pub kind: String,
    pub method_call: bool,
    pub targets: Vec<Span>,
    pub external: bool,
}

/// A source file: its BOM-less text and the byte offset of each line start.
struct Source {
    text: String,
    lines: Vec<usize>,
}

impl Source {
    fn new(bytes: &[u8]) -> Result<Self> {
        let text = String::from_utf8(
            bytes
                .strip_prefix(b"\xEF\xBB\xBF")
                .unwrap_or(bytes)
                .to_vec(),
        )?;
        let lines = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Ok(Self { text, lines })
    }

    /// The byte offset of a SCIP position in UTF-8 code units.
    fn offset(&self, line: u32, col: u32) -> Result<usize> {
        let start = *self
            .lines
            .get(line as usize)
            .with_context(|| format!("line {line} is past the end"))?;
        let at = start + col as usize;
        if at > self.text.len() || !self.text.is_char_boundary(at) {
            bail!("{line}:{col} is not a character boundary");
        }
        Ok(at)
    }

    fn span(&self, path: &str, range: &[u32]) -> Result<Span> {
        let (sl, sc, el, ec) = match *range {
            [l, s, e] => (l, s, l, e),
            [sl, sc, el, ec] => (sl, sc, el, ec),
            _ => bail!("a range has {} numbers", range.len()),
        };
        Ok(Span {
            path: path.to_owned(),
            start: self.offset(sl, sc)?,
            end: self.offset(el, ec)?,
        })
    }
}

/// Converts a SCIP index of the tree at `root` into edges at covered sites, sorted by site.
///
/// rust-analyzer gives a file module (`mod x;` with `x.rs` or `x/mod.rs`) a definition spanning that file; its name
/// span (docs/architecture.md: the identifier token) is the name in `mod x;`, so that name becomes the module's
/// target and is not a site itself. A crate root (`src/lib.rs` named by a test or an example) has no name token; its
/// name span is the empty span at the start of its file (owner decision 2026-12-04, docs/architecture.md §3).
pub fn convert(index: &[u8], root: &Path, kinds: &Lang) -> Result<Vec<Edge>> {
    let docs = scip::decode(index)?;
    let mut sources = BTreeMap::new();
    let mut defs: BTreeMap<String, Vec<Span>> = BTreeMap::new();
    let mut files = BTreeMap::new();
    for d in &docs {
        if d.encoding != 1 {
            bail!("{}: position encoding {} is not UTF-8", d.path, d.encoding);
        }
        let path = d.path.replace('\\', "/");
        let src =
            Source::new(&fs::read(root.join(&path)).with_context(|| format!("reading {path}"))?)?;
        for o in d.occurrences.iter().filter(|o| o.roles & DEFINITION != 0) {
            // `local N` symbols are unique only within their document
            defs.entry(scoped(&o.symbol, &path))
                .or_default()
                .push(src.span(&path, &o.range)?);
        }
        files.insert(path.clone(), src.text.len());
        sources.insert(path, (src, d));
    }
    let whole_file = |s: &Span| s.start == 0 && files.get(&s.path) == Some(&s.end);
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut sites = vec![];
    let mut declared: BTreeMap<String, Vec<Span>> = BTreeMap::new();
    for (path, (src, d)) in &sources {
        let tree = parser.parse(&src.text, None).context("parsing")?;
        let mut here: BTreeMap<Span, Vec<String>> = BTreeMap::new();
        for o in d.occurrences.iter().filter(|o| o.roles & DEFINITION == 0) {
            here.entry(src.span(path, &o.range)?)
                .or_default()
                .push(scoped(&o.symbol, path));
        }
        for (site, symbols) in here {
            let file_module = symbols
                .iter()
                .any(|s| defs.get(s).is_some_and(|t| t.iter().any(whole_file)));
            if file_module && is_mod_name(&tree, &site) {
                for s in symbols {
                    declared.entry(s).or_default().push(site.clone());
                }
                continue;
            }
            if let Some(kind) = kinds.classify(&tree, site.start, site.end) {
                sites.push((site, kind, symbols));
            }
        }
    }
    let mut edges = vec![];
    for (site, kind, symbols) in sites {
        let mut targets = vec![];
        let mut external = false;
        for s in &symbols {
            let Some(t) = defs.get(s) else {
                external = true;
                continue;
            };
            for span in t {
                match declared.get(s) {
                    Some(names) if whole_file(span) => targets.extend(names.iter().cloned()),
                    // a crate root has no name token: its name span is the empty span at the start of its file
                    None if whole_file(span) => targets.push(Span {
                        path: span.path.clone(),
                        start: 0,
                        end: 0,
                    }),
                    _ => targets.push(span.clone()),
                }
            }
        }
        targets.sort();
        targets.dedup();
        edges.push(Edge {
            site,
            kind: kind.kind.to_owned(),
            method_call: kind.method_call,
            targets,
            external,
        });
    }
    Ok(edges)
}

/// Whether `site` is the name of a `mod x;` item.
fn is_mod_name(tree: &tree_sitter::Tree, site: &Span) -> bool {
    tree.root_node()
        .named_descendant_for_byte_range(site.start, site.end)
        .filter(|n| n.start_byte() == site.start && n.end_byte() == site.end)
        .and_then(|n| Some((n, n.parent()?)))
        .is_some_and(|(n, p)| {
            p.kind() == "mod_item"
                && p.child_by_field_name("name")
                    .is_some_and(|c| c.id() == n.id())
        })
}

fn scoped(symbol: &str, path: &str) -> String {
    if symbol.starts_with("local ") {
        format!("{path}#{symbol}")
    } else {
        symbol.to_owned()
    }
}

/// Runs `rust-analyzer scip` offline on a copy of `tree` (so that cargo cannot write into the fetched corpus) and
/// returns the index and the oracle's version line.
pub fn index(
    rust_analyzer: &Path,
    tree: &Path,
    scratch: &Path,
    toolchain: &str,
) -> Result<(Vec<u8>, String)> {
    if scratch.exists() {
        bail!("{} exists", scratch.display());
    }
    let copy = scratch.join("tree");
    let cargo_home = scratch.join("cargo-home");
    copy_tree(tree, &copy)?;
    fs::create_dir_all(&cargo_home)?;
    let config = scratch.join("config.json");
    fs::write(
        &config,
        r#"{"cargo":{"buildScripts":{"enable":false}},"procMacro":{"enable":false}}"#,
    )?;
    let out = scratch.join("index.scip");
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new(rust_analyzer)
            .args(args)
            .current_dir(scratch)
            .env("CARGO_HOME", &cargo_home)
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTUP_TOOLCHAIN", toolchain)
            .output()
            .context("running rust-analyzer")
    };
    let version = run(&["--version".as_ref()])?;
    let status = run(&[
        "scip".as_ref(),
        copy.as_os_str(),
        "--output".as_ref(),
        out.as_os_str(),
        "--config-path".as_ref(),
        config.as_os_str(),
    ])?;
    if !status.status.success() {
        bail!(
            "rust-analyzer scip failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }
    Ok((
        fs::read(&out)?,
        String::from_utf8(version.stdout)?.trim().to_owned(),
    ))
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type()?.is_dir() {
            copy_tree(&src, &dst)?
        } else {
            fs::copy(&src, &dst).map(drop)?
        }
    }
    Ok(())
}

/// The tag of the compact golden format.
pub const COMPACT: &str = "compact-1";

/// The compact golden text (TypeScript goldens): the header line is the JSON header plus `"format": "compact-1"`,
/// `"kinds"` and `"paths"` (each sorted, every kind and every site or target path the edges use); then one edge per
/// line, in site order, as a JSON array of integers `[path, start, end, kind, (path, start, end)*]`: indices into
/// `paths` and `kinds`, UTF-8 byte offsets, then each in-corpus target. There is no "external" or "none" (owner
/// decision 2026-12-05): an edge without targets has no definition in the corpus, and reads back with `external` set,
/// as A1 counts it; an edge with targets is not `external`. There is no `method_call`: it is false for every
/// TypeScript edge.
pub fn render_compact(header: &Header, edges: &[Edge]) -> Result<String> {
    let mut paths = std::collections::BTreeSet::new();
    let mut kinds = std::collections::BTreeSet::new();
    for e in edges {
        if e.method_call {
            bail!("the compact format has no method calls");
        }
        if e.external != e.targets.is_empty() {
            bail!(
                "the compact format has no external edge with targets, nor one without targets that is not \
                 external: {}:{}",
                e.site.path,
                e.site.start
            );
        }
        kinds.insert(e.kind.as_str());
        paths.insert(e.site.path.as_str());
        paths.extend(e.targets.iter().map(|t| t.path.as_str()));
    }
    let index = |set: &std::collections::BTreeSet<&str>| -> BTreeMap<String, usize> {
        set.iter()
            .enumerate()
            .map(|(i, s)| (s.to_string(), i))
            .collect()
    };
    let (path_ix, kind_ix) = (index(&paths), index(&kinds));
    let mut head = serde_json::to_value(header)?;
    head["format"] = COMPACT.into();
    head["kinds"] = serde_json::to_value(&kinds)?;
    head["paths"] = serde_json::to_value(&paths)?;
    let mut s = serde_json::to_string(&head)? + "\n";
    let mut previous: Option<&Span> = None;
    for e in edges {
        if previous.is_some_and(|p| p >= &e.site) {
            bail!(
                "edges are not in site order at {}:{}",
                e.site.path,
                e.site.start
            );
        }
        previous = Some(&e.site);
        let mut row = vec![
            path_ix[&e.site.path],
            e.site.start,
            e.site.end,
            kind_ix[&e.kind],
        ];
        for t in &e.targets {
            row.extend([path_ix[&t.path], t.start, t.end]);
        }
        s += &serde_json::to_string(&row)?;
        s.push('\n');
    }
    Ok(s)
}

/// The edges of a golden in either format: JSON lines (Rust) or [`COMPACT`] (TypeScript).
pub fn read(text: &str) -> Result<Vec<Edge>> {
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l));
    let (_, first) = lines.next().context("an empty golden")?;
    let head: Value = serde_json::from_str(first).context("the header line")?;
    match head.get("format") {
        None => lines
            .map(|(n, l)| serde_json::from_str(l).with_context(|| format!("golden line {n}")))
            .collect(),
        Some(f) if f == COMPACT => {
            let table = |key: &str| -> Result<Vec<String>> {
                serde_json::from_value(head.get(key).cloned().unwrap_or_default())
                    .with_context(|| format!("the header's {key}"))
            };
            let (paths, kinds) = (table("paths")?, table("kinds")?);
            let at = |list: &[String], i: usize, what: &str| {
                list.get(i)
                    .cloned()
                    .with_context(|| format!("{what} index {i} is out of range"))
            };
            lines
                .map(|(n, l)| -> Result<Edge> {
                    let row: Vec<usize> =
                        serde_json::from_str(l).with_context(|| format!("golden line {n}"))?;
                    if row.len() < 4 || !(row.len() - 4).is_multiple_of(3) {
                        bail!("golden line {n} has {} numbers", row.len());
                    }
                    let targets: Vec<Span> = row[4..]
                        .chunks(3)
                        .map(|t| {
                            Ok(Span {
                                path: at(&paths, t[0], "path")?,
                                start: t[1],
                                end: t[2],
                            })
                        })
                        .collect::<Result<_>>()
                        .with_context(|| format!("golden line {n}"))?;
                    Ok(Edge {
                        site: Span {
                            path: at(&paths, row[0], "path")
                                .with_context(|| format!("golden line {n}"))?,
                            start: row[1],
                            end: row[2],
                        },
                        kind: at(&kinds, row[3], "kind")
                            .with_context(|| format!("golden line {n}"))?,
                        method_call: false,
                        external: targets.is_empty(),
                        targets,
                    })
                })
                .collect()
        }
        Some(f) => bail!("unknown golden format {f}"),
    }
}

/// The golden file text: the header line, then one line per edge.
pub fn render(header: &Header, edges: &[Edge]) -> Result<String> {
    let mut s = serde_json::to_string(header)? + "\n";
    for e in edges {
        s += &serde_json::to_string(e)?;
        s.push('\n');
    }
    Ok(s)
}

/// `SHA256SUMS` for every `*.jsonl` under `goldens`, in `sha256sum` format with paths relative to `goldens`.
pub fn sums(goldens: &Path) -> Result<String> {
    let mut files = BTreeMap::new();
    for lang in fs::read_dir(goldens)? {
        let lang = lang?;
        if !lang.file_type()?.is_dir() {
            continue;
        }
        for f in fs::read_dir(lang.path())? {
            let f = f?;
            let name = f
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("a golden name is not UTF-8"))?;
            if name.ends_with(".jsonl") {
                let rel = format!("{}/{name}", lang.file_name().to_string_lossy());
                files.insert(rel, Sha256::digest(fs::read(f.path())?));
            }
        }
    }
    let mut out = String::new();
    for (rel, sum) in files {
        let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
        writeln!(out, "{hex}  {rel}")?;
    }
    Ok(out)
}

/// Writes the golden text of `corpus` and refreshes `SHA256SUMS`; returns the golden path.
pub fn write(goldens: &Path, corpus: &Corpus, text: &str) -> Result<PathBuf> {
    let dir = goldens.join(&corpus.language);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.jsonl", corpus.id));
    fs::write(&path, text)?;
    fs::write(goldens.join("SHA256SUMS"), sums(goldens)?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scip::tests::encode;

    fn header() -> Header<'static> {
        Header {
            corpus: "c",
            repository: "r",
            commit: "0",
            tree_digest: "d",
            oracle: "o".into(),
            platform: "p".into(),
            generated: "g",
        }
    }

    fn edges() -> Vec<Edge> {
        let sp = |path: &str, start, end| Span {
            path: path.into(),
            start,
            end,
        };
        let e = |site, kind: &str, targets, external| Edge {
            site,
            kind: kind.into(),
            method_call: false,
            targets,
            external,
        };
        vec![
            e(
                sp("a.ts", 1, 2),
                "calls",
                vec![sp("b.ts", 0, 0), sp("z/c.ts", 5, 9)],
                false,
            ),
            e(sp("a.ts", 4, 6), "references", vec![], true),
            e(sp("a.ts", 4, 7), "references", vec![], true),
            e(sp("b.ts", 0, 3), "imports", vec![sp("a.ts", 1, 2)], false),
        ]
    }

    #[test]
    fn both_formats_read_back_to_the_same_edges() {
        let compact = render_compact(&header(), &edges()).unwrap();
        assert_eq!(
            compact.lines().nth(1),
            Some("[0,1,2,0,1,0,0,2,5,9]"),
            "paths a.ts, b.ts, z/c.ts and kinds calls, imports, references are indexed in sorted order"
        );
        assert_eq!(compact.lines().nth(3), Some("[0,4,7,2]"));
        assert_eq!(read(&compact).unwrap(), edges());
        assert_eq!(
            read(&render(&header(), &edges()).unwrap()).unwrap(),
            edges()
        );
        // edges out of site order are refused
        let mut swapped = edges();
        swapped.swap(1, 2);
        assert!(render_compact(&header(), &swapped).is_err());
        // an edge without targets is external, one with targets is not: there is nothing else to write
        for (i, external) in [(1, false), (3, true)] {
            let mut e = edges();
            e[i].external = external;
            assert!(render_compact(&header(), &e).is_err());
        }
    }

    #[test]
    fn malformed_compact_lines_are_refused() {
        let compact = render_compact(&header(), &edges()).unwrap();
        let head = compact.lines().next().unwrap();
        let with = |line: &str| read(&format!("{head}\n{line}\n"));
        assert!(with("[0,1,2,0]").is_ok());
        assert!(with("[3,1,2,0]").is_err()); // path index out of range
        assert!(with("[0,1,2,0,3,0,1]").is_err()); // target path index out of range
        assert!(with("[0,1,2,3]").is_err()); // kind index out of range
        assert!(with("[0,1,2,0,1,0").is_err()); // a truncated line
        assert!(with("[0,1,2,0,1,0]").is_err()); // a target cut short
        assert!(with("[0,1,2]").is_err());
        assert!(read(&head.replace(COMPACT, "compact-0")).is_err());
    }

    #[test]
    fn the_committed_goldens_match_their_sums() {
        let goldens = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/goldens");
        assert_eq!(
            sums(&goldens).unwrap(),
            fs::read_to_string(goldens.join("SHA256SUMS")).unwrap()
        );
    }

    #[test]
    fn scip_occurrences_become_edges_at_covered_sites() {
        let root =
            std::env::temp_dir().join(format!("provemap-eval-golden-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let _cleanup = crate::fetch::tests::Tmp(root.clone());
        fs::create_dir_all(root.join("src")).unwrap();
        // BOM, CRLF and a non-ASCII comment before the site: offsets are bytes in the BOM-less text
        let lib = "\u{feff}// é\r\nmod m;\r\nfn f() { m::g(); let x = 1; x; }\r\n";
        let m = "pub fn g() {}\nstruct S { n: u8 }\nfn h(n: u8) -> S { S { n } }\n";
        fs::write(root.join("src/lib.rs"), lib).unwrap();
        fs::write(root.join("src/m.rs"), m).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(root.join("tests/t.rs"), "use k::m;\n").unwrap();
        let index = encode(&[
            (
                "src\\lib.rs",
                vec![
                    (vec![1, 4, 5], "c m/", 0),       // `m` in `mod m;`
                    (vec![2, 9, 10], "c m/", 0),      // `m` of `m::g`
                    (vec![2, 12, 13], "c m/g().", 0), // `g`
                    (vec![2, 3, 4], "c f().", DEFINITION),
                    (vec![2, 21, 22], "local 0", DEFINITION), // `x`
                    (vec![2, 28, 29], "local 0", 0),
                    (vec![2, 25, 26], "std i32#", 0), // an integer literal: not a covered node
                    (vec![0, 0, 3, 0], "c crate/", DEFINITION), // the crate root: its whole file, no `mod`
                ],
            ),
            (
                "src\\m.rs",
                vec![
                    (vec![0, 0, 3, 0], "c m/", DEFINITION), // a module's definition spans its file
                    (vec![0, 7, 8], "c m/g().", DEFINITION),
                    (vec![1, 7, 8], "c m/S#", DEFINITION),
                    (vec![1, 11, 12], "c m/S#n.", DEFINITION),
                    (vec![2, 5, 6], "local 0", DEFINITION), // same name as lib.rs's local, another symbol
                    (vec![2, 8, 10], "std u8#", 0),         // a primitive type: not covered
                    (vec![2, 15, 16], "c m/S#", 0),
                    (vec![2, 19, 20], "c m/S#", 0),
                    (vec![2, 23, 24], "c m/S#n.", 0), // a shorthand field: the field and the local
                    (vec![2, 23, 24], "local 0", 0),
                    (vec![1, 14, 16], "std u8#", 0), // `u8` again, then a std type at a covered site:
                    (vec![2, 3, 4], "std h().", 0), // the name `h` (not a definition here) has no target
                ],
            ),
            (
                "tests\\t.rs",
                vec![(vec![0, 4, 5], "c crate/", 0), (vec![0, 7, 8], "c m/", 0)],
            ),
        ]);
        let table = crate::kinds::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/kinds.toml"),
        )
        .unwrap();
        let edges = convert(&index, &root, &table.rust).unwrap();
        let sp = |path: &str, start, end| Span {
            path: path.into(),
            start,
            end,
        };
        let got: Vec<_> = edges
            .iter()
            .map(|e| {
                (
                    e.site.clone(),
                    e.kind.as_str(),
                    e.targets.clone(),
                    e.external,
                )
            })
            .collect();
        let module = sp("src/lib.rs", 11, 12); // the name in `mod m;`
        // lib.rs lines start at 0, 7 ("// é" is 5 bytes, then CRLF) and 15; m.rs lines at 0, 14 and 33
        assert_eq!(
            got,
            [
                (
                    sp("src/lib.rs", 24, 25),
                    "references",
                    vec![module.clone()],
                    false
                ),
                (
                    sp("src/lib.rs", 27, 28),
                    "calls",
                    vec![sp("src/m.rs", 7, 8)],
                    false
                ),
                (
                    sp("src/lib.rs", 43, 44),
                    "references",
                    vec![sp("src/lib.rs", 36, 37)],
                    false
                ),
                (sp("src/m.rs", 36, 37), "references", vec![], true),
                (
                    sp("src/m.rs", 48, 49),
                    "type_ref",
                    vec![sp("src/m.rs", 21, 22)],
                    false
                ),
                (
                    sp("src/m.rs", 52, 53),
                    "type_ref",
                    vec![sp("src/m.rs", 21, 22)],
                    false
                ),
                (
                    sp("src/m.rs", 56, 57),
                    "references",
                    vec![sp("src/m.rs", 25, 26), sp("src/m.rs", 38, 39)],
                    false
                ),
                (
                    sp("tests/t.rs", 4, 5),
                    "imports",
                    vec![sp("src/lib.rs", 0, 0)],
                    false
                ),
                (
                    sp("tests/t.rs", 7, 8),
                    "imports",
                    vec![module.clone()],
                    false
                ),
            ]
        );
        // a position inside a multi-byte character is refused
        let bad = encode(&[("src\\lib.rs", vec![(vec![0, 4, 5], "c x/", 0)])]);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), lib).unwrap();
        assert!(convert(&bad, &root, &table.rust).is_err());
    }
}
