//! Rows 1 to 3 and 6 of the conformance table (design 2.4), written against the adapter trait and the index only.

use super::adapter::{Adapter, Cases, Expected, Outcome, ResolveCase, cases, fixtures};
use super::ops::{files as tree_files, full_dump, indexer, install};
use crate::common::{put, tmp};
use provemap_engine::confine::MAX_FILE;
use provemap_engine::index::{Decoded, decode};
use provemap_engine::store::Reader;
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

/// Row 6: the query tools are built in S7.
pub fn query() -> Outcome {
    Outcome::Pending("S7")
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
