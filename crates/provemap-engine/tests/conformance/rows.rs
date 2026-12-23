//! Rows 1 to 3 and 6 of the conformance table (design 2.4), written against the adapter trait and the index only.

use super::adapter::{Adapter, Cases, Expected, Outcome, ResolveCase, cases, fixtures};
use super::ops::{files as tree_files, full_dump, indexer, install};
use crate::common::{put, tmp};
use provemap_engine::confine::MAX_FILE;
use provemap_engine::confine::Root;
use provemap_engine::index::{Decoded, decode};
use provemap_engine::query::{line_span, page};
use provemap_engine::store::{self, Reader};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type Facts = BTreeMap<String, Expected>;

fn read<T: Send>(data: &Path, f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> T {
    Reader::open(data)
        .unwrap()
        .read(|c| Ok(f(c)?))
        .unwrap()
        .value
}

/// Symbols and sites per file, in the notation of cases.json: 'kind|qualified name|name|parent kind:parent name' and
/// 'kind|name|qualifier'. Only files that have any.
fn facts(data: &Path) -> Facts {
    let mut out: Facts = BTreeMap::new();
    let symbols = read(data, |c| {
        let mut s = c.prepare(
            "SELECT path, kind, qualified_name, name, parent_kind, parent_qualified_name, ordinal FROM symbols
             ORDER BY path, kind, qualified_name, ordinal",
        )?;
        s.query_map([], |r| {
            let g = |i| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
            let ordinal: i64 = r.get(6)?;
            let tag = if ordinal == 0 {
                String::new()
            } else {
                format!("#{ordinal}")
            };
            Ok((
                g(0)?,
                format!("{}|{}|{}|{}:{}{tag}", g(1)?, g(2)?, g(3)?, g(4)?, g(5)?),
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    });
    let sites = read(data, |c| {
        let mut s =
            c.prepare("SELECT path, kind, name, qualifier FROM sites ORDER BY path, start, kind")?;
        s.query_map([], |r| {
            let g = |i| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
            Ok((g(0)?, format!("{}|{}|{}", g(1)?, g(2)?, g(3)?)))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    });
    let empty = || Expected {
        symbols: vec![],
        sites: vec![],
    };
    for (p, s) in symbols {
        out.entry(p).or_insert_with(empty).symbols.push(s);
    }
    for (p, s) in sites {
        out.entry(p).or_insert_with(empty).sites.push(s);
    }
    for e in out.values_mut() {
        e.symbols.sort();
        e.sites.sort();
    }
    out
}

fn file_rows(data: &Path) -> Vec<(String, Option<String>, String, String)> {
    read(data, |c| {
        let mut s =
            c.prepare("SELECT path, language, parse_status, encoding FROM files ORDER BY path")?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
    })
}

/// Every edge of the files in \`owned\` (all files when \`None\`), as one comparable line.
fn edge_lines(data: &Path, owned: Option<&BTreeSet<String>>) -> Vec<String> {
    let lines = read(data, |c| {
        let mut s = c.prepare(
            "SELECT e.site_path, e.site_start, e.site_end, e.site_kind, e.status, e.reason, e.decider, e.count,
             (SELECT group_concat(t.path || ':' || t.qualified_name, ' | ') FROM edge_targets t
              WHERE t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end
              AND t.site_kind = e.site_kind)
             FROM edges e ORDER BY e.site_path, e.site_start, e.site_end, e.site_kind",
        )?;
        s.query_map([], |r| {
            let t: Option<String> = r.get(8)?;
            let mut targets: Vec<&str> = t
                .as_deref()
                .map(|t| t.split(" | ").collect())
                .unwrap_or_default();
            targets.sort();
            Ok((
                r.get::<_, String>(0)?,
                format!(
                    "{}|{}|{}|{}|{}|{:?}|{}|{:?}|{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    targets.join(" | ")
                ),
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    });
    lines
        .into_iter()
        .filter(|(p, _)| owned.is_none_or(|o| o.contains(p)))
        .map(|(_, l)| l)
        .collect()
}

fn dir_of(a: &dyn Adapter) -> Vec<&dyn Adapter> {
    vec![a]
}

fn diff(expected: &Facts, actual: &Facts) -> Option<String> {
    for p in expected
        .keys()
        .chain(actual.keys())
        .collect::<BTreeSet<_>>()
    {
        let (e, a) = (expected.get(p), actual.get(p));
        let same = match (e, a) {
            (Some(e), Some(a)) => e.symbols == a.symbols && e.sites == a.sites,
            _ => false,
        };
        if !same {
            let only = |x: &[String], y: &[String]| {
                x.iter()
                    .filter(|s| !y.contains(s))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let none = Expected {
                symbols: vec![],
                sites: vec![],
            };
            let (e, a) = (e.unwrap_or(&none), a.unwrap_or(&none));
            return Some(format!(
                "{p}: symbols only expected {:?}, only got {:?}; sites only expected {:?}, only got {:?}",
                only(&e.symbols, &a.symbols),
                only(&a.symbols, &e.symbols),
                only(&e.sites, &a.sites),
                only(&a.sites, &e.sites)
            ));
        }
    }
    None
}

/// The UTF-8, CRLF, BOM and UTF-16 spellings of one text, with the label the decoder must report.
fn spellings(raw: &[u8]) -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let text = std::str::from_utf8(raw).expect("fixture parse files are UTF-8");
    let mut out = vec![("utf-8", "utf-8", raw.to_vec())];
    if !text.contains('\r') {
        out.push(("crlf", "utf-8", text.replace('\n', "\r\n").into_bytes()));
    }
    out.push(("bom", "utf-8-bom", [&[0xef, 0xbb, 0xbf][..], raw].concat()));
    let units: Vec<u16> = text.encode_utf16().collect();
    out.push((
        "utf-16le",
        "utf-16le",
        [
            &[0xff, 0xfe][..],
            &units
                .iter()
                .flat_map(|u| u.to_le_bytes())
                .collect::<Vec<_>>(),
        ]
        .concat(),
    ));
    out.push((
        "utf-16be",
        "utf-16be",
        [
            &[0xfe, 0xff][..],
            &units
                .iter()
                .flat_map(|u| u.to_be_bytes())
                .collect::<Vec<_>>(),
        ]
        .concat(),
    ));
    out
}

/// Every stored position as one comparable tuple: (path, 'symbol' or 'site', kind, name, four positions; a site's last two are 0).
type SpanRow = (String, &'static str, String, String, [i64; 4]);

fn span_rows(data: &Path) -> Vec<SpanRow> {
    let mut out = read(data, |c| {
        let mut s = c.prepare(
            "SELECT path, kind, name, name_start, name_end, item_start, item_end FROM symbols
             ORDER BY path, item_start, name_start, kind, qualified_name, ordinal",
        )?;
        s.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                "symbol",
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?],
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    });
    out.extend(read(data, |c| {
        let mut s = c.prepare(
            "SELECT path, kind, name, start, end FROM sites ORDER BY path, start, end, kind",
        )?;
        s.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                "site",
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                [r.get(3)?, r.get(4)?, 0, 0],
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    }));
    out
}

/// Checks every stored position against the decoded text it points into (BOM-less UTF-8, byte offsets), which the test reads
/// itself: a symbol's name span is its name, its item span encloses it and lies inside the text; a site's span lies inside the text and covers its name. An empty name span is a crate root's, at the start of its file.
fn check_spans(rows: &[SpanRow], texts: &BTreeMap<String, String>) -> Option<String> {
    for (path, what, kind, name, p) in rows {
        let Some(text) = texts.get(path) else {
            return Some(format!("{path}: a {what} of a file the test did not read"));
        };
        let (b, len) = (text.as_bytes(), text.len() as i64);
        let here = format!("{path}: {what} {kind} {name}: {p:?}");
        if *what == "symbol" {
            let [ns, ne, is, ie] = *p;
            if !(0 <= is && is <= ns && ns <= ne && ne <= ie && ie <= len) {
                return Some(format!(
                    "{here}: the item span does not enclose the name span inside the {len} bytes of the text"
                ));
            }
            if ns == ne {
                if ns != 0 {
                    return Some(format!(
                        "{here}: an empty name span that is not at the start of the file"
                    ));
                }
            } else {
                let got = &b[ns as usize..ne as usize];
                if got != name.as_bytes() {
                    return Some(format!(
                        "{here}: the name span holds {:?}",
                        String::from_utf8_lossy(got)
                    ));
                }
            }
        } else {
            let [start, end, ..] = *p;
            if !(0 <= start && start < end && end <= len) {
                return Some(format!(
                    "{here}: the span is empty or outside the {len} bytes of the text"
                ));
            }
            let got = &b[start as usize..end as usize];
            if !name.is_empty() && !got.windows(name.len()).any(|w| w == name.as_bytes()) {
                return Some(format!(
                    "{here}: the span holds {:?}, not the name",
                    String::from_utf8_lossy(got)
                ));
            }
        }
    }
    None
}

fn range(s: &str) -> Option<[i64; 2]> {
    let (a, b) = s.split_once("..")?;
    Some([a.parse().ok()?, b.parse().ok()?])
}

/// The position rows a parse case expects (`ParseCase::spans`), after checking that the data describes the file: each name
/// range holds its name and each item range its item text (`<whole file>` for a module), so a typo in the data cannot pass.
fn expected_spans(
    path: &str,
    spans: &[String],
    count: usize,
    text: &str,
) -> Result<Vec<SpanRow>, String> {
    let b = text.as_bytes();
    let slice = |r: [i64; 2]| {
        b.get(r[0] as usize..r[1] as usize)
            .map(|s| String::from_utf8_lossy(s).into_owned())
    };
    let mut out = vec![];
    for e in spans {
        let f: Vec<&str> = e.splitn(6, '|').collect();
        let bad = || format!("{path}: the expected span {e:?} does not describe the file");
        match f.as_slice() {
            ["symbol", kind, name, n, i, item] => {
                let (n, i) = (range(n).ok_or_else(bad)?, range(i).ok_or_else(bad)?);
                let want_item = if *item == "<whole file>" {
                    text.to_string()
                } else {
                    item.to_string()
                };
                let want_name = if n[0] == n[1] { "" } else { name };
                if slice(n).as_deref() != Some(want_name)
                    || slice(i).as_deref() != Some(want_item.as_str())
                {
                    return Err(bad());
                }
                out.push((
                    path.to_string(),
                    "symbol",
                    kind.to_string(),
                    name.to_string(),
                    [n[0], n[1], i[0], i[1]],
                ));
            }
            ["site", kind, name, r, raw @ ..] if raw.len() <= 1 => {
                let r = range(r).ok_or_else(bad)?;
                // The spelling of a delimited use includes more than its lookup name.
                if slice(r).as_deref() != Some(raw.first().copied().unwrap_or(name)) {
                    return Err(bad());
                }
                out.push((
                    path.to_string(),
                    "site",
                    kind.to_string(),
                    name.to_string(),
                    [r[0], r[1], 0, 0],
                ));
            }
            _ => return Err(bad()),
        }
    }
    if out.len() != count {
        return Err(format!(
            "{path}: {} expected spans for {count} symbols and sites",
            out.len()
        ));
    }
    out.sort();
    Ok(out)
}

/// Row 2's positions: every stored position of the tree equals the one written in `extract_spans` (which each need a file with
/// facts and as many entries as it has), and each also passes the checks against the text.
fn check_extract_spans(
    want: &Facts,
    spans: &BTreeMap<String, Vec<String>>,
    root: &Path,
    data: &Path,
) -> Option<String> {
    let texts: BTreeMap<String, String> = tree_files(root)
        .into_iter()
        .filter_map(|p| match decode(&std::fs::read(root.join(&p)).unwrap()) {
            Decoded::Text { text, .. } => Some((p, text)),
            _ => None,
        })
        .collect();
    if let Some(p) = spans.keys().find(|p| !want.contains_key(*p)) {
        return Some(format!("{p}: expected spans for a file with no facts"));
    }
    let mut expected = vec![];
    for (path, e) in want {
        let Some(text) = texts.get(path) else {
            return Some(format!("{path}: facts of a file the test did not read"));
        };
        let own = spans.get(path).map_or(&[][..], Vec::as_slice);
        match expected_spans(path, own, e.symbols.len() + e.sites.len(), text) {
            Ok(rows) => expected.extend(rows),
            Err(e) => return Some(e),
        }
    }
    expected.sort();
    let mut rows = span_rows(data);
    rows.sort();
    if rows != expected {
        return Some(format!(
            "the stored positions differ from the expected ones: stored {:?}, expected {:?}",
            rows.iter().find(|r| !expected.contains(r)),
            expected.iter().find(|r| !rows.contains(r))
        ));
    }
    check_spans(&rows, &texts)
}

/// The position rows of a text that has the same content with CRLF line ends, from the LF spelling's: each offset moves by the
/// number of line feeds before it.
fn with_crlf(rows: &[SpanRow], plain: &BTreeMap<String, String>) -> Vec<SpanRow> {
    let shift = |path: &str, o: i64| {
        o + plain[path].as_bytes()[..o as usize]
            .iter()
            .filter(|b| **b == b'\n')
            .count() as i64
    };
    rows.iter()
        .map(|(path, what, kind, name, p)| {
            let q = if *what == "symbol" {
                [
                    shift(path, p[0]),
                    shift(path, p[1]),
                    shift(path, p[2]),
                    shift(path, p[3]),
                ]
            } else {
                [shift(path, p[0]), shift(path, p[1]), 0, 0]
            };
            (path.clone(), *what, kind.clone(), name.clone(), q)
        })
        .collect()
}

fn fail(why: String) -> Outcome {
    Outcome::Fail(why)
}

/// Row 1: each parse case in every encoding gives the facts of its file with parse status 'ok' and the decoder's label (an
/// error-recovered file keeps what the grammar recovers), and a file past the size limit is skipped as 'too_large'.
pub fn parse(adapter: &dyn Adapter) -> Outcome {
    let Cases { parse, .. } = cases(adapter.fixture());
    if parse.is_empty() {
        return fail("no parse cases".into());
    }
    for case in &parse {
        let raw = std::fs::read(fixtures().join(adapter.fixture()).join(&case.path)).unwrap();
        // the expected positions, written in the data for the plain spelling; the other spellings' are derived from them
        let plain_text = String::from_utf8(raw.clone()).expect("fixture parse files are UTF-8");
        let expected = match expected_spans(
            &case.path,
            &case.spans,
            case.symbols.len() + case.sites.len(),
            &plain_text,
        ) {
            Ok(e) => e,
            Err(e) => return fail(e),
        };
        let plain_texts: BTreeMap<String, String> = [(case.path.clone(), plain_text)].into();
        for (variant, label, bytes) in spellings(&raw) {
            let decoded = match decode(&bytes) {
                Decoded::Text { text, encoding }
                    if encoding == label
                        && text.replace("\r\n", "\n")
                            == String::from_utf8_lossy(&raw).replace("\r\n", "\n") =>
                {
                    text
                }
                _ => {
                    return fail(format!(
                        "{} ({variant}): the decoder does not give label {label} and the same text",
                        case.name
                    ));
                }
            };
            let base = tmp(&format!(
                "conformance/parse_{}_{}_{variant}",
                adapter.name(),
                case.name
            ));
            let (root, data) = (base.join("root"), base.join("data"));
            put(&root, &case.path, &bytes);
            let mut ix = indexer(&dir_of(adapter), &root, &data);
            if let Err(e) = ix.sweep() {
                return fail(format!("{} ({variant}): {e}", case.name));
            }
            drop(ix);
            let rows = file_rows(&data);
            let Some((_, _, status, encoding)) = rows.iter().find(|r| r.0 == case.path) else {
                return fail(format!(
                    "{} ({variant}): the file was not indexed: {rows:?}",
                    case.name
                ));
            };
            if status != "ok" || encoding != label {
                return fail(format!(
                    "{} ({variant}): parse status {status}, encoding {encoding}",
                    case.name
                ));
            }
            let got = facts(&data);
            let want: Facts = [(
                case.path.clone(),
                Expected {
                    symbols: case.symbols.clone(),
                    sites: case.sites.clone(),
                },
            )]
            .into();
            let got: Facts = got.into_iter().filter(|(p, _)| *p == case.path).collect();
            let want = if case.symbols.is_empty() && case.sites.is_empty() {
                BTreeMap::new()
            } else {
                want
            };
            if let Some(d) = diff(&want, &got) {
                return fail(format!("{} ({variant}): {d}", case.name));
            }
            // the positions: against the text itself, and against the plain spelling's
            let rows = span_rows(&data);
            let texts: BTreeMap<String, String> = [(case.path.clone(), decoded)].into();
            if let Some(d) = check_spans(&rows, &texts) {
                return fail(format!("{} ({variant}): {d}", case.name));
            }
            let mut rows = rows;
            rows.sort();
            let want = if variant == "crlf" {
                with_crlf(&expected, &plain_texts)
            } else {
                expected.clone()
            };
            if rows != want {
                return fail(format!(
                    "{} ({variant}): the stored positions differ from the expected ones: stored {:?}, expected {:?}",
                    case.name,
                    rows.iter().find(|r| !want.contains(r)),
                    want.iter().find(|r| !rows.contains(r))
                ));
            }
        }
    }
    let over = adapter.over_limit();
    let base = tmp(&format!("conformance/over_{}", adapter.name()));
    let (root, data) = (base.join("root"), base.join("data"));
    let text = over
        .filler
        .repeat(MAX_FILE as usize / over.filler.len() + 2);
    put(&root, over.path, &text);
    let mut ix = indexer(&dir_of(adapter), &root, &data);
    let report = ix.sweep().unwrap();
    drop(ix);
    if !report
        .skipped
        .iter()
        .any(|(p, why)| p == over.path && why == "too_large")
        || file_rows(&data).iter().any(|r| r.0 == over.path)
    {
        return fail(format!(
            "the file past the size limit was not skipped as too_large: {:?}",
            report.skipped
        ));
    }
    if let Some(slow) = over.parse_timeout {
        let base = tmp(&format!("conformance/slow_{}", adapter.name()));
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, "slow/input", slow);
        let mut ix = indexer(&dir_of(adapter), &root, &data);
        ix.sweep().unwrap();
        drop(ix);
        if !file_rows(&data)
            .iter()
            .any(|r| r.0 == "slow/input" && r.2 == "parse_timeout")
        {
            return fail("the timeout input did not time out".into());
        }
    }
    Outcome::Pass
}

/// Row 2: the facts of every file of the fixture.
pub fn extract(adapter: &dyn Adapter) -> Outcome {
    let base = tmp(&format!("conformance/extract_{}", adapter.name()));
    let (root, data) = (base.join("root"), base.join("data"));
    install(adapter.fixture(), &root);
    let mut ix = indexer(&dir_of(adapter), &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let cases = cases(adapter.fixture());
    let want: Facts = cases.extract.into_iter().collect();
    if let Some(d) = diff(&want, &facts(&data)) {
        return fail(d);
    }
    match check_extract_spans(&want, &cases.extract_spans, &root, &data) {
        Some(d) => fail(d),
        None => Outcome::Pass,
    }
}

/// The offset a needle names: the text before '^' plus the rest must occur exactly once in the file.
fn locate(text: &str, needle: &str) -> Result<usize, String> {
    let (before, after) = needle.split_once('^').ok_or("no ^ in the needle")?;
    let plain = format!("{before}{after}");
    let hits: Vec<usize> = text.match_indices(&plain).map(|(i, _)| i).collect();
    match hits.as_slice() {
        [i] => Ok(i + before.len()),
        other => Err(format!("{} occurrences", other.len())),
    }
}

fn check_resolve(cases: &[ResolveCase], root: &Path, data: &Path) -> Result<(), String> {
    let edges = read(data, |c| {
        let mut s = c.prepare(
            "SELECT e.site_path, e.site_start, e.status, e.reason, e.decider,
             (SELECT group_concat(t.path || ':' || t.qualified_name, ' | ') FROM edge_targets t
              WHERE t.site_path = e.site_path AND t.site_start = e.site_start AND t.site_end = e.site_end
              AND t.site_kind = e.site_kind)
             FROM edges e",
        )?;
        s.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    });
    for case in cases {
        let who = format!(
            "{} {} {} {:?}",
            case.rule, case.polarity, case.path, case.needle
        );
        let text =
            std::fs::read_to_string(root.join(&case.path)).map_err(|e| format!("{who}: {e}"))?;
        let start = locate(&text, &case.needle).map_err(|e| format!("{who}: {e}"))? as i64;
        let found: Vec<_> = edges
            .iter()
            .filter(|e| e.0 == case.path && e.1 == start)
            .collect();
        let [(_, _, status, reason, decider, targets)] = found.as_slice() else {
            return Err(format!("{who}: {} edges at the site", found.len()));
        };
        let mut targets: Vec<&str> = targets
            .as_deref()
            .map(|t| t.split(" | ").collect())
            .unwrap_or_default();
        targets.sort();
        if *status != case.status
            || *reason != case.reason
            || *decider != case.decider
            || targets != case.targets
        {
            return Err(format!(
                "{who}: expected {} {:?} by {} to {:?}, got {status} {reason:?} by {decider} to {targets:?}",
                case.status, case.reason, case.decider, case.targets
            ));
        }
    }
    Ok(())
}

/// Row 3: every rule of the adapter has a positive and a negative case, and each case resolves as recorded.
pub fn resolve(adapter: &dyn Adapter) -> Outcome {
    let cases = cases(adapter.fixture()).resolve;
    let mut polarities: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for c in &cases {
        polarities.entry(&c.rule).or_default().insert(&c.polarity);
    }
    for (rule, p) in &polarities {
        if !(p.contains("positive") && p.contains("negative")) {
            return fail(format!(
                "rule {rule} has polarities {p:?}, not both positive and negative"
            ));
        }
    }
    let base = tmp(&format!("conformance/resolve_{}", adapter.name()));
    let (root, data) = (base.join("root"), base.join("data"));
    install(adapter.fixture(), &root);
    let mut ix = indexer(&dir_of(adapter), &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    match check_resolve(&cases, &root, &data) {
        Ok(()) => Outcome::Pass,
        Err(e) => fail(e),
    }
}

/// The files of the mixed fixture, as a tree has them, equal the list in COMPOSITION.md, and each adapter's inputs are among them.
pub fn composition(adapters: &[&dyn Adapter]) -> Outcome {
    let base = tmp("conformance/composition");
    let root = base.join("root");
    install("mixed", &root);
    let tree: BTreeSet<String> = tree_files(&root).into_iter().collect();
    let text = std::fs::read_to_string(fixtures().join("mixed/COMPOSITION.md")).unwrap();
    let listed: Vec<String> = text
        .lines()
        .filter_map(|l| l.strip_prefix("- `"))
        .filter_map(|l| l.split_once('`').map(|(p, _)| p.to_string()))
        .collect();
    let listed_set: BTreeSet<String> = listed.iter().cloned().collect();
    if listed.len() != listed_set.len() {
        return fail("COMPOSITION.md lists a file twice".into());
    }
    if tree != listed_set {
        return fail(format!(
            "the tree and COMPOSITION.md differ: only in the tree {:?}, only in the list {:?}",
            tree.difference(&listed_set).collect::<Vec<_>>(),
            listed_set.difference(&tree).collect::<Vec<_>>()
        ));
    }
    for a in adapters {
        for i in a.inputs() {
            let p = format!("{}{i}", a.mixed_prefix());
            if !tree.contains(&p) {
                return fail(format!("{} input {p} is not in the mixed tree", a.name()));
            }
        }
    }
    Outcome::Pass
}

/// Row 2 on the mixed tree: both partitions in one graph give the recorded facts, and every file with facts has an owner.
pub fn mixed_extract(adapters: &[&dyn Adapter]) -> Outcome {
    let base = tmp("conformance/mixed_extract");
    let (root, data) = (base.join("root"), base.join("data"));
    install("mixed", &root);
    let mut ix = indexer(adapters, &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let got = facts(&data);
    let owners: BTreeMap<String, Option<String>> =
        file_rows(&data).into_iter().map(|r| (r.0, r.1)).collect();
    for p in got.keys() {
        if owners.get(p).is_none_or(Option::is_none) {
            return fail(format!("{p} has facts and no owner"));
        }
    }
    let cases = cases("mixed");
    let want: Facts = cases.extract.into_iter().collect();
    if let Some(d) = diff(&want, &got) {
        return fail(d);
    }
    match check_extract_spans(&want, &cases.extract_spans, &root, &data) {
        Some(d) => fail(d),
        None => Outcome::Pass,
    }
}

/// Row 3 on the mixed tree: the cross-language guards (N3 to N10, stems, aliases) resolve as recorded.
pub fn mixed_resolve(adapters: &[&dyn Adapter]) -> Outcome {
    let base = tmp("conformance/mixed_resolve");
    let (root, data) = (base.join("root"), base.join("data"));
    install("mixed", &root);
    let mut ix = indexer(adapters, &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    match check_resolve(&cases("mixed").resolve, &root, &data) {
        Ok(()) => Outcome::Pass,
        Err(e) => fail(e),
    }
}

/// Each partition's files carry the same symbols, sites and edges in the mixed graph as when that adapter indexes the same tree
/// alone: the other language adds nothing to them and takes nothing away.
pub fn partitions_alone(adapters: &[&dyn Adapter]) -> Outcome {
    let base = tmp("conformance/partitions_alone");
    let (root, data) = (base.join("root"), base.join("data"));
    install("mixed", &root);
    let mut ix = indexer(adapters, &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let mixed_facts = facts(&data);
    for a in adapters {
        let owned: BTreeSet<String> = file_rows(&data)
            .into_iter()
            .filter(|r| r.1.as_deref() == Some(a.name()))
            .map(|r| r.0)
            .collect();
        if owned.is_empty() {
            return fail(format!("{} owns no file of the mixed tree", a.name()));
        }
        let alone = base.join(format!("alone_{}", a.name()));
        let mut ix = indexer(&dir_of(*a), &root, &alone);
        ix.sweep().unwrap();
        drop(ix);
        let only = |f: &Facts| -> Facts {
            f.iter()
                .filter(|(p, _)| owned.contains(*p))
                .map(|(p, e)| {
                    (
                        p.clone(),
                        Expected {
                            symbols: e.symbols.clone(),
                            sites: e.sites.clone(),
                        },
                    )
                })
                .collect()
        };
        if let Some(d) = diff(&only(&mixed_facts), &only(&facts(&alone))) {
            return fail(format!(
                "{}: facts differ between the mixed graph and the partition alone: {d}",
                a.name()
            ));
        }
        let (mut m, mut s) = (
            edge_lines(&data, Some(&owned)),
            edge_lines(&alone, Some(&owned)),
        );
        // Edges that differ by design (owner item 6, architecture §3 "Proof view"): the adapter names them; each pair must be present
        // on both sides, and nothing else may differ.
        for (mixed_line, alone_line) in a.foreign_probes() {
            if !m.contains(&mixed_line.to_string()) || !s.contains(&alone_line.to_string()) {
                return fail(format!(
                    "{}: the declared foreign-path probe is missing: {mixed_line} against {alone_line}",
                    a.name()
                ));
            }
            m.retain(|l| l != mixed_line);
            s.retain(|l| l != alone_line);
        }
        if m != s {
            let first = m.iter().zip(&s).find(|(x, y)| x != y);
            return fail(format!(
                "{}: edges differ between the mixed graph and the partition alone: {first:?} ({} against {} edges)",
                a.name(),
                m.len(),
                s.len()
            ));
        }
    }
    let _ = full_dump;
    Outcome::Pass
}

// ---------------------------------------------------------------------------------------------------------------------
// Row 6: query (architecture §8, B6), through provemap_engine::query::page on the same snapshot the other rows read.

fn ask(
    data: &Path,
    tool: &str,
    args: &Value,
    offset: usize,
    limit: usize,
) -> Result<Value, String> {
    Reader::open(data)
        .map_err(|e| e.to_string())?
        .read(|c| page(c, tool, args, offset, limit))
        .map(|a| a.value)
        .map_err(|e| format!("{tool} {args} offset {offset} limit {limit}: {e}"))
}

/// Every row of a tool in page order, in pages of `size`; `_more` must be true exactly when a row follows the page.
fn all_pages(
    data: &Path,
    tool: &str,
    args: &Value,
    field: &str,
    size: usize,
) -> Result<Vec<Value>, String> {
    let (mut out, mut offset) = (vec![], 0);
    loop {
        let v = ask(data, tool, args, offset, size)?;
        let rows = v[field]
            .as_array()
            .ok_or_else(|| format!("{tool} {args}: no {field}"))?
            .clone();
        let more = v["_more"]
            .as_bool()
            .ok_or_else(|| format!("{tool} {args}: _more is not a boolean"))?;
        if rows.len() > size || (more && rows.len() != size) {
            return Err(format!(
                "{tool} {args}: {} rows in a page of {size}, _more {more}",
                rows.len()
            ));
        }
        offset += rows.len();
        out.extend(rows);
        if !more {
            return Ok(out);
        }
    }
}

fn paths_in(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                match x {
                    Value::String(s) if k == "path" => {
                        out.insert(s.clone());
                    }
                    _ if k == "_hashes" || k == "_sizes" => {}
                    _ => paths_in(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| paths_in(x, out)),
        _ => {}
    }
}

/// `_hashes` and `_sizes` hold exactly the files the result points into, with the indexed hash and size.
fn check_provenance(data: &Path, v: &Value) -> Result<(), String> {
    let mut paths = BTreeSet::new();
    paths_in(v, &mut paths);
    let db: BTreeMap<String, (String, i64)> = read(data, |c| {
        let mut s = c.prepare("SELECT path, hash, size FROM files")?;
        s.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()
    });
    let (hashes, sizes) = (
        v["_hashes"].as_object().ok_or("no _hashes")?,
        v["_sizes"].as_object().ok_or("no _sizes")?,
    );
    if hashes.keys().collect::<BTreeSet<_>>() != paths.iter().collect()
        || sizes.keys().collect::<BTreeSet<_>>() != paths.iter().collect()
    {
        return Err(format!(
            "_hashes {:?} and _sizes {:?} are not the paths {paths:?}",
            hashes.keys(),
            sizes.keys()
        ));
    }
    for p in &paths {
        let (hash, size) = db.get(p).ok_or_else(|| format!("{p} is no indexed file"))?;
        if hashes[p] != json!(hash) || sizes[p] != json!(size) {
            return Err(format!(
                "{p}: _hashes {} _sizes {} against indexed {hash} {size}",
                hashes[p], sizes[p]
            ));
        }
    }
    Ok(())
}

fn tally(edges: &[Value]) -> [i64; 3] {
    let mut t = [0; 3];
    for e in edges {
        match e["status"].as_str() {
            Some("resolved") => t[0] += 1,
            Some("candidate") => t[1] += 1,
            _ => t[2] += 1,
        }
    }
    t
}

fn target_strings(edge: &Value) -> Vec<String> {
    let one = |t: &Value| {
        format!(
            "{}:{}",
            t["key"]["path"].as_str().unwrap_or(""),
            t["key"]["qualified_name"].as_str().unwrap_or("")
        )
    };
    let mut out: Vec<String> = match edge["status"].as_str() {
        Some("resolved") => vec![one(&edge["to"])],
        Some("candidate") => edge["candidates"]
            .as_array()
            .map(|a| a.iter().map(one).collect())
            .unwrap_or_default(),
        _ => vec![],
    };
    out.sort();
    out
}

/// Whether `item` matches the whole of `query`: its path, its heading, or its qualified name, name or
/// `Type::method` / `Type.method` ending.
fn full_name(item: &Value, query: &str) -> bool {
    let text = |field: &str| item[field].as_str().unwrap_or_default();
    match text("kind") {
        "file" => text("qualified_name").eq_ignore_ascii_case(query),
        "anchor" => text("name") == query,
        _ => {
            let dotted = |s: &str| s.replace("::", ".");
            let (spoken, qn) = (dotted(query), dotted(text("qualified_name")));
            text("qualified_name") == query
                || text("name") == query
                || spoken.rsplit('.').next() == Some(text("name"))
                    && (qn == spoken || qn.ends_with(&format!(".{spoken}")))
        }
    }
}

/// Where an item stands among the full-name matches: a binding after the definitions, then its role (a definition in a test
/// range of its file is a test), then whether only its name matches, then its path and position.
fn place_of(data: &Path, item: &Value, query: &str) -> (bool, u8, bool, String, i64) {
    let text = |field: &str| item[field].as_str().unwrap_or_default();
    let path = text("path").to_string();
    let start = item["span"]["start_byte"].as_i64().unwrap();
    let (role, tests): (String, String) = read(data, |c| {
        c.query_row(
            "SELECT role, test_spans FROM files WHERE path = ?1",
            [&path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    });
    let mut role = match role.as_str() {
        "code" => 0,
        "document" => 1,
        "test" => 2,
        "fixture" | "generated" => 3,
        _ => 4,
    };
    let tests: Vec<(i64, i64)> = serde_json::from_str(&tests).unwrap();
    let symbol = !matches!(text("kind"), "file" | "anchor");
    if symbol && tests.iter().any(|&(s, e)| s <= start && start < e) {
        role = role.max(2);
    }
    let binding = matches!(
        text("kind"),
        "use" | "use_glob" | "import" | "import_alias" | "export" | "export_star"
    );
    (binding, role, text("qualified_name") != query, path, start)
}

fn check_order(data: &Path, query: &str, items: &[Value]) -> Result<(), String> {
    let first_other = items
        .iter()
        .position(|i| !full_name(i, query))
        .unwrap_or(items.len());
    if items.iter().skip(first_other).any(|i| full_name(i, query)) {
        return Err(format!(
            "explore {query:?}: a match of the full name ranks after another match"
        ));
    }
    let places: Vec<_> = items[..first_other]
        .iter()
        .map(|i| place_of(data, i, query))
        .collect();
    if !places.is_sorted() {
        return Err(format!(
            "explore {query:?}: the matches of the full name are out of order: {places:?}"
        ));
    }
    Ok(())
}

/// `explore` finds `key` by its own name form, ranks the matches of the full name before every other match and orders them
/// (definitions before bindings, then role, then an exact qualified name before the others, then path and position), and its
/// counts agree with the edges `relations` lists.
fn check_explore(data: &Path, key: &Value) -> Result<(), String> {
    let (path, kind, qn) = (
        key["path"].as_str().unwrap(),
        key["kind"].as_str().unwrap(),
        key["qualified_name"].as_str().unwrap(),
    );
    let query = match kind {
        "@line" => return Ok(()),
        "@anchor" => format!("{path}#{qn}"),
        _ => qn.to_string(),
    };
    let items = all_pages(data, "explore", &json!({"query": query}), "items", 7)?;
    // a local is no search result (spec 0003, facts and linking 6)
    let local: bool = read(data, |c| {
        c.query_row(
            "SELECT count(*) FROM symbols WHERE path = ?1 AND kind = ?2 AND qualified_name = ?3
             AND (kind IN ('local', 'generic', 'type_parameter')
                  OR kind = 'parameter' AND attributes NOT LIKE '%\"property\"%'
                  OR kind = 'variable' AND attributes LIKE '%\"local\"%')",
            [path, kind, qn],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
    });
    if local {
        return match items.iter().any(|i| i["key"] == *key) {
            true => Err(format!("explore {query:?} returns the local {key}")),
            false => Ok(()),
        };
    }
    let at = items
        .iter()
        .position(|i| i["key"] == *key)
        .ok_or_else(|| format!("explore {query:?} does not return {key}"))?;
    if kind.starts_with('@') {
        if at != 0 {
            return Err(format!(
                "explore {query:?} returns {key} at {at}, not first"
            ));
        }
    } else {
        check_order(data, &query, &items)?;
    }
    let item = &items[at];
    let out = all_pages(
        data,
        "relations",
        &json!({"target": key, "direction": "out"}),
        "edges",
        50,
    )?;
    let inn = all_pages(
        data,
        "relations",
        &json!({"target": key, "direction": "in"}),
        "edges",
        50,
    )?;
    let want_out = if kind == "@anchor" || kind == "@line" {
        [0; 3]
    } else {
        tally(&out)
    };
    let got_out = ["resolved", "candidate", "unresolved"]
        .map(|s| item["edge_counts"][s].as_i64().unwrap_or(-1));
    let t = tally(&inn);
    let got_in = ["resolved", "candidate"].map(|s| item["in_counts"][s].as_i64().unwrap_or(-1));
    if got_out != want_out || got_in != [t[0], t[1]] {
        return Err(format!(
            "{key}: counts out {got_out:?} in {got_in:?} against edges out {want_out:?} in {:?}",
            [t[0], t[1]]
        ));
    }
    Ok(())
}

/// The cases of `cases` through the query tools, and the graph-wide properties of the tools on this snapshot.
fn check_query(root: &Path, data: &Path, cases: &[ResolveCase]) -> Result<(), String> {
    let mut by_file: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut keys: BTreeMap<String, Value> = BTreeMap::new();
    for case in cases {
        let who = format!(
            "{} {} {} {:?}",
            case.rule, case.polarity, case.path, case.needle
        );
        let text =
            std::fs::read_to_string(root.join(&case.path)).map_err(|e| format!("{who}: {e}"))?;
        let start = locate(&text, &case.needle).map_err(|e| format!("{who}: {e}"))? as i64;
        if !by_file.contains_key(&case.path) {
            let edges = all_pages(
                data,
                "relations",
                &json!({"target": case.path, "direction": "out"}),
                "edges",
                50,
            )?;
            by_file.insert(case.path.clone(), edges);
        }
        let found: Vec<&Value> = by_file[&case.path]
            .iter()
            .filter(|e| e["from"]["span"]["start_byte"] == json!(start))
            .collect();
        let [edge] = found.as_slice() else {
            return Err(format!(
                "{who}: relations lists {} edges at the site",
                found.len()
            ));
        };
        if edge["status"] != json!(case.status)
            || edge["reason"] != json!(case.reason)
            || edge["decider"] != json!(case.decider)
            || target_strings(edge) != case.targets
        {
            return Err(format!(
                "{who}: relations gives {} {} by {} to {:?}",
                edge["status"],
                edge["reason"],
                edge["decider"],
                target_strings(edge)
            ));
        }
        let target_keys: Vec<Value> = match case.status.as_str() {
            "resolved" => vec![edge["to"]["key"].clone()],
            "candidate" => edge["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["key"].clone())
                .collect(),
            _ => vec![],
        };
        for key in target_keys {
            // the same edge is listed from the other end, through the key as the tool printed it
            let inn = all_pages(
                data,
                "relations",
                &json!({"target": key, "direction": "in"}),
                "edges",
                50,
            )?;
            if !inn.iter().any(|e| {
                e["from"]["path"] == json!(case.path)
                    && e["from"]["span"]["start_byte"] == json!(start)
            }) {
                return Err(format!(
                    "{who}: relations in of {key} does not list the site"
                ));
            }
            keys.insert(key.to_string(), key);
        }
    }
    for key in keys.values() {
        check_explore(data, key)?;
    }
    // a file's edges: pages of one row equal one large page; the same call twice is byte-identical; provenance of every kind of result
    for (path, edges) in &by_file {
        let args = json!({"target": path, "direction": "out"});
        if all_pages(data, "relations", &args, "edges", 1)? != *edges {
            return Err(format!(
                "relations of {path}: pages of 1 differ from pages of 50"
            ));
        }
        let a = ask(data, "relations", &args, 0, 50)?;
        let b = ask(data, "relations", &args, 0, 50)?;
        if serde_json::to_vec(&a).unwrap() != serde_json::to_vec(&b).unwrap() {
            return Err(format!("relations of {path}: two identical calls differ"));
        }
        check_provenance(data, &a)?;
    }
    for key in keys.values() {
        check_provenance(
            data,
            &ask(data, "relations", &json!({"target": key}), 0, 50)?,
        )?;
    }
    check_graph_wide(data)
}

fn check_graph_wide(data: &Path) -> Result<(), String> {
    // targets that do not resolve to one node
    let missing = ask(
        data,
        "relations",
        &json!({"target": "no/such/file.zz"}),
        0,
        10,
    )?;
    if missing["target_resolution"]["status"] != json!("not_found")
        || missing["edges"] != json!([])
        || missing["_more"] != json!(false)
    {
        return Err(format!(
            "an unknown target gives {}",
            missing["target_resolution"]
        ));
    }
    let files: Vec<(String, i64)> = read(data, |c| {
        let mut s = c.prepare("SELECT path, line_count FROM files ORDER BY path")?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()
    });
    for (path, lines) in files.iter().take(3) {
        let past = ask(
            data,
            "relations",
            &json!({"target": format!("{path}:{}", lines + 1)}),
            0,
            10,
        )?;
        if past["target_resolution"]["reason"] != json!("line_out_of_range") {
            return Err(format!(
                "{path}:{} gives {}",
                lines + 1,
                past["target_resolution"]
            ));
        }
        if *lines >= 1 {
            let line = ask(
                data,
                "relations",
                &json!({"target": format!("{path}:1")}),
                0,
                10,
            )?;
            if line["target_resolution"]["key"]["kind"] != json!("@line") {
                return Err(format!("{path}:1 gives {}", line["target_resolution"]));
            }
        }
        let upper = path.to_uppercase();
        if upper != *path {
            let folded = ask(data, "relations", &json!({"target": upper}), 0, 10)?;
            if folded["target_resolution"]["key"]["qualified_name"] != json!(path)
                || folded["target_resolution"]["case_insensitive"] != json!(true)
            {
                return Err(format!("{upper} gives {}", folded["target_resolution"]));
            }
        }
    }
    // a qualified name shared by several definitions is ambiguous, lists them, and has no edges; an import, use or export
    // binding is no definition, as it stands for the one it proves
    let shared: Option<String> = read(data, |c| {
        c.query_row(
            "SELECT qualified_name FROM symbols
             WHERE kind NOT IN ('use', 'use_glob', 'import', 'import_alias', 'export', 'export_star', 'local', 'generic',
                 'type_parameter') AND NOT (kind = 'parameter' AND attributes NOT LIKE '%\"property\"%'
                 OR kind = 'variable' AND attributes LIKE '%\"local\"%')
                 -- a path is matched before a name
                 AND qualified_name NOT IN (SELECT path FROM files)
             GROUP BY qualified_name HAVING count(*) > 1 ORDER BY qualified_name LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
    });
    if let Some(name) = shared {
        let v = ask(data, "relations", &json!({"target": name}), 0, 10)?;
        let r = &v["target_resolution"];
        if r["status"] != json!("ambiguous")
            || r["key"] != Value::Null
            || r["candidates"].as_array().is_none_or(|a| a.len() < 2)
            || v["edges"] != json!([])
        {
            return Err(format!("the shared name {name:?} gives {r}"));
        }
        check_provenance(data, &v)?;
    }
    // explore: quotes and short queries are plain text; a language filter that matches nothing returns nothing
    for q in ["x\"y", "ab", "a b c", "한글"] {
        all_pages(data, "explore", &json!({"query": q}), "items", 20)?;
    }
    let language: Option<String> = read(data, |c| {
        c.query_row(
            "SELECT language FROM symbols ORDER BY path, name_start LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
    });
    if let Some(language) = language {
        let name: String = read(data, |c| {
            c.query_row(
                "SELECT name FROM symbols WHERE language = ?1 ORDER BY path, name_start LIMIT 1",
                [&language],
                |r| r.get(0),
            )
        });
        let all = all_pages(data, "explore", &json!({"query": name}), "items", 20)?;
        let only = all_pages(
            data,
            "explore",
            &json!({"query": name, "languages": [language]}),
            "items",
            20,
        )?;
        let none = all_pages(
            data,
            "explore",
            &json!({"query": name, "languages": ["no-such-language"]}),
            "items",
            20,
        )?;
        if only.is_empty()
            || !none.is_empty()
            || only.iter().any(|i| i["language"] != json!(language))
            || only.len() > all.len()
        {
            return Err(format!(
                "the language filter on {name:?}: {} of {} items for {language}, {} for no-such-language",
                only.len(),
                all.len(),
                none.len()
            ));
        }
        if all_pages(data, "explore", &json!({"query": name}), "items", 1)? != all {
            return Err(format!(
                "explore {name:?}: pages of 1 differ from pages of 20"
            ));
        }
        check_provenance(data, &ask(data, "explore", &json!({"query": name}), 0, 20)?)?;
    }
    // status agrees with the tables it summarises
    let s = ask(data, "status", &json!({}), 0, 1)?;
    let (languages, edges, nfiles) = read(data, |c| {
        Ok((
            store::language_status(c)
                .map_err(|e| rusqlite::Error::InvalidParameterName(e.to_string()))?,
            c.query_row("SELECT count(*) FROM edges", [], |r| r.get::<_, i64>(0))?,
            c.query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))?,
        ))
    });
    let listed: Vec<(String, u64)> = s["languages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["language"].as_str().unwrap().to_string(),
                l["files"].as_u64().unwrap(),
            )
        })
        .collect();
    let want: Vec<(String, u64)> = languages
        .languages
        .iter()
        .map(|l| (l.language.clone(), l.files))
        .collect();
    let counts = &s["edge_counts"];
    let sum: i64 = ["resolved", "candidate", "unresolved"]
        .iter()
        .map(|k| counts[k].as_i64().unwrap_or(-1))
        .sum();
    if listed != want
        || sum != edges
        || s["files"] != json!(nfiles)
        || s["index_state"] != json!(languages.index_state)
        || s["_hashes"] != json!({})
        || s["_more"] != json!(false)
    {
        return Err(format!(
            "status {s} against {languages:?}, {edges} edges, {nfiles} files"
        ));
    }
    Ok(())
}

/// `drift` is `markdown::drift` paged and filtered; the document cases that cannot be reached are exactly its rows.
fn check_drift(data: &Path, cases: &[ResolveCase], root: &Path) -> Result<(), String> {
    let all = all_pages(data, "drift", &json!({}), "items", 1000)?;
    let line = |i: &Value| {
        format!(
            "{}|{}|{}|{}",
            i["path"], i["span"]["start_byte"], i["span"]["end_byte"], i["reason"]
        )
    };
    let want: Vec<String> = read(data, |c| {
        provemap_engine::markdown::drift(c)
            .map(|v| {
                v.into_iter()
                    .map(|(k, r)| {
                        format!(
                            "{:?}|{}|{}|{:?}",
                            k.path,
                            k.span.start,
                            k.span.end,
                            r.as_str()
                        )
                    })
                    .collect()
            })
            .map_err(|e| rusqlite::Error::InvalidParameterName(e.to_string()))
    });
    if all.iter().map(line).collect::<Vec<_>>() != want {
        return Err(format!(
            "drift lists {:?} where markdown::drift gives {want:?}",
            all.iter().map(line).collect::<Vec<_>>()
        ));
    }
    if all_pages(data, "drift", &json!({}), "items", 1)? != all {
        return Err("drift: pages of 1 differ from one page".into());
    }
    check_provenance(data, &ask(data, "drift", &json!({}), 0, 1000)?)?;
    let reasons = [
        "missing_file",
        "missing_anchor",
        "case_mismatch",
        "line_out_of_range",
        "no_such_target",
    ];
    for case in cases {
        let text = std::fs::read_to_string(root.join(&case.path)).map_err(|e| e.to_string())?;
        let start = locate(&text, &case.needle)? as i64;
        let listed = all
            .iter()
            .any(|i| i["path"] == json!(case.path) && i["span"]["start_byte"] == json!(start));
        let expected = case.status == "unresolved"
            && case.decider.starts_with("md.")
            && case.reason.as_deref().is_some_and(|r| reasons.contains(&r));
        if listed != expected {
            return Err(format!(
                "{} {:?}: drift lists it {listed}, expected {expected}",
                case.path, case.needle
            ));
        }
    }
    for item in all.iter().take(1) {
        let (path, reason) = (
            item["path"].as_str().unwrap(),
            item["reason"].as_str().unwrap(),
        );
        let mut scopes = vec![json!([path]), json!([path.to_uppercase()])];
        if let Some((folder, _)) = path.rsplit_once('/') {
            scopes.push(json!([format!("{folder}/")]));
        }
        for paths in scopes {
            let some = all_pages(
                data,
                "drift",
                &json!({"paths": paths, "reasons": [reason]}),
                "items",
                5,
            )?;
            if !some.contains(item) || some.iter().any(|i| i["reason"] != json!(reason)) {
                return Err(format!(
                    "drift with paths {paths} and reason {reason} does not list {item}"
                ));
            }
        }
        let other = ["a-folder-that-does-not-exist"];
        if !all_pages(data, "drift", &json!({"paths": other}), "items", 5)?.is_empty() {
            return Err("drift of an unknown folder is not empty".into());
        }
    }
    Ok(())
}

fn query_row(
    base: &Path,
    adapters: &[&dyn Adapter],
    fixture: &str,
    cases: Vec<ResolveCase>,
) -> Outcome {
    let (root, data) = (base.join("root"), base.join("data"));
    install(fixture, &root);
    let mut ix = indexer(adapters, &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    match check_query(&root, &data, &cases)
        .and_then(|()| check_drift(&data, &cases, &root))
        .and_then(|()| check_line_span(&root, &data, &cases))
    {
        Ok(()) => Outcome::Pass,
        Err(e) => fail(e),
    }
}

/// Row 6: the query tools answer the adapter's recorded resolve cases from the graph its fixture builds, and agree with themselves.
pub fn query(adapter: &dyn Adapter) -> Outcome {
    let base = tmp(&format!("conformance/query_{}", adapter.name()));
    query_row(
        &base,
        &dir_of(adapter),
        adapter.fixture(),
        cases(adapter.fixture()).resolve,
    )
}

/// Row 6 on the mixed tree.
pub fn mixed_query(adapters: &[&dyn Adapter]) -> Outcome {
    let base = tmp("conformance/mixed_query");
    match query_row(&base, adapters, "mixed", cases("mixed").resolve) {
        Outcome::Pass => {}
        other => return other,
    }
    match check_duplicate_anchor(adapters).and_then(|()| check_short_names_and_traversal(adapters))
    {
        Ok(()) => Outcome::Pass,
        Err(e) => fail(e),
    }
}

/// `line_span` reads a file only within its budget and only while it is what the index holds, and the span it gives is the line
/// `relations` then uses for the line's outgoing edges.
fn check_line_span(root: &Path, data: &Path, cases: &[ResolveCase]) -> Result<(), String> {
    let confined = Root::new(root).map_err(|e| e.to_string())?;
    let span_of = |target: &str, max: u64| -> Result<Option<(String, String, Value)>, String> {
        Reader::open(data)
            .map_err(|e| e.to_string())?
            .read(|c| line_span(c, &confined, &json!({"target": target}), max))
            .map(|a| a.value)
            .map_err(|e| format!("line_span {target}: {e}"))
    };
    let mut first: Option<(String, i64)> = None;
    for case in cases {
        let who = format!("{} {:?}", case.path, case.needle);
        let bytes = std::fs::read(root.join(&case.path)).map_err(|e| format!("{who}: {e}"))?;
        let Decoded::Text { text, .. } = decode(&bytes) else {
            continue;
        };
        let start = locate(&text, &case.needle).map_err(|e| format!("{who}: {e}"))? as i64;
        let line = text[..start as usize].matches('\n').count() + 1;
        let target = format!("{}:{line}", case.path);
        let Some((path, got, span)) = span_of(&target, u64::MAX)? else {
            return Err(format!("{who}: line_span gives nothing for {target}"));
        };
        let (s, e) = (
            span["start_byte"].as_i64().unwrap(),
            span["end_byte"].as_i64().unwrap(),
        );
        if path != case.path
            || got != text
            || Some(&text[s as usize..e as usize]) != text.lines().nth(line - 1)
        {
            return Err(format!("{who}: line_span of {target} gives {path} {span}"));
        }
        // relations with the span lists the line's own edges, and without it nothing leaves the line
        let args = json!({"target": target, "direction": "out"});
        let without = all_pages(data, "relations", &args, "edges", 50)?;
        let args = json!({"target": target, "direction": "out", "line_span": span});
        let with = all_pages(data, "relations", &args, "edges", 50)?;
        let at = |edges: &[Value]| {
            edges
                .iter()
                .any(|x| x["from"]["span"]["start_byte"] == json!(start))
        };
        if !at(&with)
            || with.iter().any(|x| {
                x["from"]["path"] != json!(case.path)
                    || x["from"]["span"]["start_byte"].as_i64().unwrap() >= e.max(s + 1)
                    || x["from"]["span"]["end_byte"].as_i64().unwrap() <= s
            })
        {
            return Err(format!(
                "{who}: relations out of {target} within {span} lists {} edges, the case's site among them: {}",
                with.len(),
                at(&with)
            ));
        }
        if at(&without) {
            return Err(format!(
                "{who}: relations out of {target} without a line span lists the line's edges"
            ));
        }
        let size: i64 = read(data, |c| {
            c.query_row(
                "SELECT size FROM files WHERE path = ?1",
                [&case.path],
                |r| r.get(0),
            )
        });
        if span_of(&target, size as u64 - 1)?.is_some() || span_of(&target, size as u64)?.is_none()
        {
            return Err(format!(
                "{who}: line_span does not stop at its byte budget of {size}"
            ));
        }
        first.get_or_insert((case.path.clone(), line as i64));
    }
    // a path that is no line, and a line past the end, give nothing
    if span_of("no/such/file.zz:1", u64::MAX)?.is_some()
        || span_of(&cases[0].path, u64::MAX)?.is_some()
    {
        return Err("line_span gives a span for a target that is no line".into());
    }
    // a file that changed since it was indexed is not read as the index has it (same size, so only the hash can tell)
    if let Some((path, line)) = first {
        let abs = root.join(&path);
        let mut bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
        let at = bytes
            .iter()
            .position(|b| b.is_ascii_alphabetic())
            .ok_or("no letter to change")?;
        bytes[at] = if bytes[at] == b'z' { b'y' } else { b'z' };
        std::fs::write(&abs, bytes).map_err(|e| e.to_string())?;
        if span_of(&format!("{path}:{line}"), u64::MAX)?.is_some() {
            return Err(format!(
                "line_span reads {path} although its hash is no longer the indexed one"
            ));
        }
    }
    Ok(())
}

/// A heading id that occurs twice in one document names no single anchor: neither the text form nor the key form of the target may
/// resolve, and no edge may be listed for it (the resolver itself gives such a link `ambiguous_name`).
fn check_duplicate_anchor(adapters: &[&dyn Adapter]) -> Result<(), String> {
    let base = tmp("conformance/duplicate_anchor");
    let (root, data) = (base.join("root"), base.join("data"));
    put(
        &root,
        "dup.md",
        "# Title\n\n<a id=\"dup\"></a> first\n\n<a id=\"dup\"></a> second\n\n<a id=\"only\"></a> third\n",
    );
    put(
        &root,
        "ref.md",
        "[twice](dup.md#dup)\n\n[once](dup.md#only)\n",
    );
    let mut ix = indexer(adapters, &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let key = |anchor: &str| json!({"path": "dup.md", "kind": "@anchor", "qualified_name": anchor, "ordinal": 0});
    let mut errors = vec![];
    for (form, target) in [("text", json!("dup.md#dup")), ("key", key("dup"))] {
        let v = ask(&data, "relations", &json!({"target": target}), 0, 10)?;
        let r = &v["target_resolution"];
        if r["status"] != json!("ambiguous")
            || r["key"] != Value::Null
            || r["candidate_count"] != json!(2)
            || v["edges"] != json!([])
        {
            errors.push(format!(
                "the {form} target of a twice-defined anchor gives {r} and {} edges",
                v["edges"]
            ));
        }
        check_provenance(&data, &v)?;
    }
    let v = ask(&data, "relations", &json!({"target": "dup.md#only"}), 0, 10)?;
    if v["target_resolution"]["status"] != json!("resolved")
        || v["edges"].as_array().is_none_or(|e| e.len() != 1)
    {
        errors.push(format!(
            "the once-defined anchor gives {}",
            v["target_resolution"]
        ));
    }
    let out = all_pages(
        &data,
        "relations",
        &json!({"target": "ref.md", "direction": "out"}),
        "edges",
        10,
    )?;
    for e in &out {
        let twice = e["from"]["name"] == json!("dup.md#dup");
        if twice && e["status"] == json!("resolved") {
            errors.push(format!(
                "a link to the twice-defined anchor is listed as resolved: {e}"
            ));
        }
        if !twice && e["to"]["span"].is_null() {
            errors.push(format!(
                "the target of a once-defined anchor has no span: {e}"
            ));
        }
    }

    // a key that is no key the graph can hold names nothing, whatever rows its path and name would match
    let keyed = |path: &str, kind: &str, name: &str, ordinal: i64| json!({"path": path, "kind": kind, "qualified_name": name, "ordinal": ordinal});
    let bad = [
        (
            "anchor with ordinal 1",
            keyed("dup.md", "@anchor", "only", 1),
        ),
        (
            "anchor with ordinal -1",
            keyed("dup.md", "@anchor", "only", -1),
        ),
        (
            "file named by another path",
            keyed("dup.md", "@file", "ref.md", 0),
        ),
        ("file with ordinal 1", keyed("dup.md", "@file", "dup.md", 1)),
        (
            "line named by another path",
            keyed("dup.md", "@line", "ref.md", 1),
        ),
        ("line 0", keyed("dup.md", "@line", "dup.md", 0)),
        ("line past the end", keyed("dup.md", "@line", "dup.md", 99)),
        (
            "symbol key of no symbol",
            keyed("dup.md", "fn", "dup.md", 0),
        ),
    ];
    for (what, key) in bad {
        for (form, target) in [
            ("object", key.clone()),
            ("json text", json!(key.to_string())),
        ] {
            let v = ask(&data, "relations", &json!({"target": target}), 0, 10)?;
            if v["target_resolution"]["status"] != json!("not_found")
                || v["target_resolution"]["key"] != Value::Null
                || v["edges"] != json!([])
            {
                errors.push(format!("{what} ({form}) gives {}", v["target_resolution"]));
            }
        }
    }
    for (what, key) in [
        ("file", keyed("dup.md", "@file", "dup.md", 0)),
        ("line", keyed("dup.md", "@line", "dup.md", 1)),
        ("anchor", keyed("dup.md", "@anchor", "only", 0)),
    ] {
        let v = ask(&data, "relations", &json!({"target": key}), 0, 10)?;
        if v["target_resolution"]["status"] != json!("resolved")
            || v["target_resolution"]["key"] != key
        {
            errors.push(format!(
                "the well-formed {what} key gives {}",
                v["target_resolution"]
            ));
        }
    }
    if ask(
        &data,
        "relations",
        &json!({"target": {"path": "dup.md", "kind": "@file"}}),
        0,
        10,
    )
    .is_ok()
    {
        errors.push("a key without qualified_name and ordinal is not refused".into());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// A heading name shorter than three characters is found by exact and prefix lookup (trigram search needs three), and a site that
/// a traversal reaches from both ends is listed once while the traversal still goes on from every endpoint it has.
fn check_short_names_and_traversal(adapters: &[&dyn Adapter]) -> Result<(), String> {
    let base = tmp("conformance/short_and_traversal");
    let (root, data) = (base.join("root"), base.join("data"));
    put(&root, "short.md", "# Hi\n\n# Hippo\n\n# Zoo\n");
    put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    put(&root, "src/lib.rs", "pub mod a;\npub mod b;\n");
    put(&root, "src/a.rs", "pub fn foo() {}\n");
    put(&root, "src/b.rs", "pub fn foo() {}\n");
    put(&root, "doc.md", "`foo()`\n");
    put(&root, "c.md", "`src/b.rs#foo`\n");
    let mut ix = indexer(adapters, &root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let mut errors = vec![];
    for (query, want) in [
        ("Hi", vec!["Hi", "Hippo"]),
        ("H", vec!["Hi", "Hippo"]),
        ("Z", vec!["Zoo"]),
        ("Hip", vec!["Hippo"]),
    ] {
        let items = all_pages(&data, "explore", &json!({"query": query}), "items", 20)?;
        let names: Vec<&str> = items
            .iter()
            .filter(|i| i["kind"] == json!("anchor") && i["path"] == json!("short.md"))
            .filter_map(|i| i["name"].as_str())
            .collect();
        if names != want {
            errors.push(format!(
                "explore {query:?} finds the headings {names:?}, not {want:?}"
            ));
        }
        if all_pages(&data, "explore", &json!({"query": query}), "items", 1)? != items {
            errors.push(format!(
                "explore {query:?}: pages of 1 differ from pages of 20"
            ));
        }
    }
    let items = all_pages(&data, "explore", &json!({"query": "foo"}), "items", 20)?;
    let Some(root_fn) = items
        .iter()
        .find(|i| i["kind"] == json!("fn") && i["path"] == json!("src/a.rs"))
    else {
        return Err(format!("explore \"foo\" does not find src/a.rs: {items:?}"));
    };
    let args = json!({"target": root_fn["key"], "direction": "both", "depth": 3});
    let all = all_pages(&data, "relations", &args, "edges", 50)?;
    let site = |e: &Value| {
        format!(
            "{}|{}|{}|{}",
            e["from"]["path"],
            e["from"]["span"]["start_byte"],
            e["from"]["span"]["end_byte"],
            e["from"]["site_kind"]
        )
    };
    let sites: BTreeSet<String> = all.iter().map(site).collect();
    if sites.len() != all.len() {
        errors.push(format!(
            "relations lists a site twice: {} edges, {} sites",
            all.len(),
            sites.len()
        ));
    }
    // doc.md reaches both `foo`s as one candidate edge; c.md reaches only the second, two steps from the target
    if !all
        .iter()
        .any(|e| e["from"]["path"] == json!("doc.md") && e["status"] == json!("candidate"))
    {
        errors.push(format!(
            "the candidate mention in doc.md is not listed: {all:?}"
        ));
    }
    if !all.iter().any(|e| e["from"]["path"] == json!("c.md")) {
        errors.push("the link from c.md to the other candidate is not reached at depth 3".into());
    }
    for size in [1, 2, 3] {
        if all_pages(&data, "relations", &args, "edges", size)? != all {
            errors.push(format!(
                "relations: pages of {size} differ from pages of 50"
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}
