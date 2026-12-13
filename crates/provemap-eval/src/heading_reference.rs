//! Offline integrity check of the frozen GitHub heading reference (0002 S6; 0001 plan P7 and A8).
//!
//! `eval/fixtures/markdown/heading-reference.jsonl` records one observation of how GitHub renders the synthetic
//! `headings.md`. Nothing here renders, fetches or parses Markdown, and nothing computes a slug: the module pins the
//! exact bytes of the three fixture files and checks that the reference is a complete, well-shaped record of the
//! inventory's blocks. It checks input integrity, not extractor behaviour. Strings are compared exactly (no
//! normalization, case folding or whitespace collapse); positions are byte offsets.
//!
//! Two layers, so that a stale digest can never stand in for a semantic rejection:
//! - `verify` pins the three files first and then runs `verify_content`;
//! - `verify_content` takes the same bytes without the pins. The tests hand it altered references.
//!
//! A [`Fault`] names the failed property and the place, never fixture content. The properties, in the order the
//! content layer reports them:
//! `shape` (bytes, strict typed decoding, duplicate keys, anchor states), `header`, `rows` (count, ordinals,
//! response lines, order), `boundary`, `span` (coordinates and gaps against the inventory), `level`, `control`,
//! `anchor`, `inline`, `collision`, `witness`. `pin` belongs to the outer layer only.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Reviewed digests of the fixture bytes (the source and inventory merged in #55; the reference of review 248).
const SOURCE_SHA256: &str = "A4522DD09B935B015540C5E7543D8261A5B6E816F8813F7DAF61354D3EB9D52E";
const INVENTORY_SHA256: &str = "2918BC2BA4AE5A2979C7B1CC63A0A48B33E713131BA3F01616EB3EFCB6230071";
const REFERENCE_SHA256: &str = "C58C5B21063168FFA692B5FF39B06FF1FF4D23639BAA8BF62429A7C8FBFD5E9B";

const COMMIT: &str = "7fe25882525de65a1c73496750270e136686e063";
const BLOB: &str = "dd258707537ce1fb20e7f47981e486972e9d1865";
const RESPONSE_SHA256: &str = "D1A63842690F16D3E15AB2853291CC1869C7ECDE685977B51E156098C7DB766E";
const RESPONSE_BYTES: u64 = 97348;

/// Occurrence-specific witnesses of the observation: heading ordinal, exact text, exact href and id.
const WITNESSES: [(u32, &str, &str, &str); 12] = [
    (34, "!!!", "#", ""),
    (35, "!!!", "#-1", "user-content--1"),
    (36, "???", "#-2", "user-content--2"),
    (49, "Echo", "#echo", "user-content-echo"),
    (50, "Echo", "#echo-1", "user-content-echo-1"),
    (
        82,
        "user-content-ring",
        "#user-content-ring",
        "user-content-user-content-ring",
    ),
    (
        83,
        "user-content-ring",
        "#user-content-ring-1",
        "user-content-user-content-ring-1",
    ),
    (
        84,
        "user-content-ring-1",
        "#user-content-ring-1-1",
        "user-content-user-content-ring-1-1",
    ),
    (89, "Read here", "#read-here", "user-content-read-here"),
    (
        98,
        "Wide   space",
        "#wide---space",
        "user-content-wide---space",
    ),
    (99, "One\tgap", "#onegap", "user-content-onegap"),
    (
        106,
        "한글\u{3000}사이",
        "#한글사이",
        "user-content-한글사이",
    ),
];

/// The only heading with an inline link, and that link.
const INLINE_LINK: (u32, &str) = (89, "#manual-only");

/// The returned spellings shared by more than one occurrence, with exactly their members (sorted labels:
/// C for an explicit control, H for the automatic id of a heading). A shared spelling implies nothing about
/// which element a browser would choose.
const SHARED: [(&str, &[&str]); 3] = [
    ("user-content-manual-only", &["C1", "C8"]),
    ("user-content-echo", &["C2", "C4", "C5", "H49"]),
    ("user-content-echo-1", &["C3", "H50"]),
];

/// A failed property and where it failed.
#[derive(Debug)]
struct Fault {
    property: &'static str,
    at: String,
}

fn fault(property: &'static str, at: impl std::fmt::Display) -> Fault {
    Fault {
        property,
        at: at.to_string(),
    }
}

/// The first line of the reference. Unknown, duplicate and missing keys are refused.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    kind: String,
    format: String,
    repository: String,
    commit: String,
    source: String,
    blob: String,
    source_sha256: String,
    inventory: String,
    inventory_sha256: String,
    oracle: String,
    method: String,
    api_version: String,
    media_type: String,
    response_date: String,
    date_utc: String,
    client: String,
    platform: String,
    response_sha256: String,
    response_bytes: u64,
}

/// One occurrence per line, in source order.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Row {
    Heading {
        ordinal: u32,
        first_line: u32,
        last_line: u32,
        start: usize,
        end: usize,
        response_line: u32,
        level: u8,
        text: String,
        anchor: Anchor,
        inline_hrefs: Vec<String>,
    },
    Custom {
        ordinal: u32,
        first_line: u32,
        last_line: u32,
        start: usize,
        end: usize,
        response_line: u32,
        attribute: String,
        authored: String,
        returned: String,
    },
}

/// An absent anchor carries no destination fields; a present one carries all three, even when empty.
#[derive(Debug, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase", deny_unknown_fields)]
enum Anchor {
    Absent {},
    Present {
        href: String,
        fragment: String,
        id: String,
    },
}

struct Reference {
    header: Header,
    rows: Vec<Row>,
}

/// The inventory merged with the source in #55; only the fields the checks join on.
#[derive(Debug, Deserialize)]
struct Inventory {
    headings: Vec<Block>,
    controls: Vec<Block>,
}

#[derive(Debug, Deserialize)]
struct Block {
    first_line: u32,
    last_line: u32,
    start: usize,
    end: usize,
    source: String,
    ordinal: u32,
    level: Option<u8>,
    stratum: Option<String>,
    attribute: Option<String>,
    value: Option<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn pinned(name: &str, bytes: &[u8], sha256: &str) -> Result<(), Fault> {
    if sha256_hex(bytes) == sha256 {
        Ok(())
    } else {
        Err(fault(
            "pin",
            format!(
                "{name}: {} bytes differ from the reviewed digest",
                bytes.len()
            ),
        ))
    }
}

/// Strict typed decoding of the reference text: LF only, no BOM, a final LF, no blank line, one header line
/// and then one row per line.
fn decode(reference: &str) -> Result<Reference, Fault> {
    if reference.starts_with('\u{feff}') {
        return Err(fault("shape", "byte order mark"));
    }
    if reference.contains('\r') {
        return Err(fault("shape", "carriage return"));
    }
    let Some(body) = reference.strip_suffix('\n') else {
        return Err(fault("shape", "no final LF"));
    };
    let mut lines = body.split('\n').enumerate();
    let (_, first) = lines.next().expect("split yields at least one item");
    let header: Header = serde_json::from_str(first).map_err(|e| json_fault("line 1", &e))?;
    if header.kind != "header" {
        return Err(fault("shape", "line 1: not a header"));
    }
    let mut rows = Vec::new();
    for (i, line) in lines {
        let parsed: Row =
            serde_json::from_str(line).map_err(|e| json_fault(format!("line {}", i + 1), &e))?;
        rows.push(parsed);
    }
    Ok(Reference { header, rows })
}

/// Where a row sits in the source and the reference; the two row kinds share these fields.
struct Place {
    heading: bool,
    ordinal: u32,
    first_line: u32,
    last_line: u32,
    start: usize,
    end: usize,
    response_line: u32,
}

impl Row {
    fn place(&self) -> Place {
        match *self {
            Row::Heading {
                ordinal,
                first_line,
                last_line,
                start,
                end,
                response_line,
                ..
            }
            | Row::Custom {
                ordinal,
                first_line,
                last_line,
                start,
                end,
                response_line,
                ..
            } => Place {
                heading: matches!(self, Row::Heading { .. }),
                ordinal,
                first_line,
                last_line,
                start,
                end,
                response_line,
            },
        }
    }
}

/// "H49" or "C2": an occurrence by kind and ordinal, never by content.
fn label(row: &Row) -> String {
    let place = row.place();
    format!("{}{}", if place.heading { 'H' } else { 'C' }, place.ordinal)
}

/// Each reference row with the inventory block at the same position in source order.
type Joined<'a> = Vec<(&'a Row, &'a Block)>;

fn json_fault(at: impl std::fmt::Display, e: &serde_json::Error) -> Fault {
    fault(
        "shape",
        format!("{at}: {:?} error at column {}", e.classify(), e.column()),
    )
}

fn check_header(header: &Header) -> Result<(), Fault> {
    let text = [
        ("format", &header.format, "p7-heading-reference-1"),
        (
            "repository",
            &header.repository,
            "https://github.com/wotjr1649/provemap",
        ),
        ("commit", &header.commit, COMMIT),
        (
            "source",
            &header.source,
            "eval/fixtures/markdown/headings.md",
        ),
        ("blob", &header.blob, BLOB),
        ("source_sha256", &header.source_sha256, SOURCE_SHA256),
        (
            "inventory",
            &header.inventory,
            "eval/fixtures/markdown/inputs.json",
        ),
        (
            "inventory_sha256",
            &header.inventory_sha256,
            INVENTORY_SHA256,
        ),
        ("oracle", &header.oracle, "GitHub REST Contents"),
        ("method", &header.method, "GET"),
        ("api_version", &header.api_version, "2026-03-10"),
        (
            "media_type",
            &header.media_type,
            "application/vnd.github.html+json",
        ),
        (
            "response_date",
            &header.response_date,
            "Sun, 13 Dec 2026 08:07:06 GMT",
        ),
        ("date_utc", &header.date_utc, "2026-12-13"),
        ("client", &header.client, "gh 2.96.0"),
        ("platform", &header.platform, "Windows x64 build 26300"),
        ("response_sha256", &header.response_sha256, RESPONSE_SHA256),
    ];
    for (name, actual, expected) in text {
        if actual.as_str() != expected {
            return Err(fault("header", name));
        }
    }
    if header.response_bytes != RESPONSE_BYTES {
        return Err(fault("header", "response_bytes"));
    }
    Ok(())
}

/// One row per inventory block, in source order, with the block's kind and ordinal, counted per kind from 1,
/// and its position in the saved response as the one-based response line.
fn join<'a>(inventory: &'a Inventory, rows: &'a [Row]) -> Result<Joined<'a>, Fault> {
    let mut blocks: Vec<(bool, &Block)> = inventory
        .headings
        .iter()
        .map(|b| (true, b))
        .chain(inventory.controls.iter().map(|b| (false, b)))
        .collect();
    blocks.sort_by_key(|(_, block)| block.start);
    if rows.len() != blocks.len() {
        return Err(fault(
            "rows",
            format!("{} rows for {} blocks", rows.len(), blocks.len()),
        ));
    }
    let mut next = [1_u32; 2];
    let mut joined = Vec::with_capacity(rows.len());
    for (i, (row, (heading, block))) in rows.iter().zip(blocks).enumerate() {
        let place = row.place();
        let expected = &mut next[usize::from(heading)];
        let fits = place.heading == heading
            && place.ordinal == block.ordinal
            && block.ordinal == *expected
            && u32::try_from(i + 1) == Ok(place.response_line);
        if !fits {
            return Err(fault("rows", format!("line {}", i + 2)));
        }
        *expected += 1;
        joined.push((row, block));
    }
    Ok(joined)
}

/// Every offset lies on a character boundary of the source.
fn check_boundaries(source: &str, joined: &Joined) -> Result<(), Fault> {
    for (row, _) in joined {
        let place = row.place();
        if !source.is_char_boundary(place.start) || !source.is_char_boundary(place.end) {
            return Err(fault("boundary", label(row)));
        }
    }
    Ok(())
}

/// Lines and byte range equal the inventory's, cover the source exactly: first block at 0, one blank line
/// between blocks, one final LF.
fn check_spans(source: &str, joined: &Joined) -> Result<(), Fault> {
    let mut previous_end = None;
    for (row, block) in joined {
        let place = row.place();
        let same = (place.first_line, place.last_line, place.start, place.end)
            == (block.first_line, block.last_line, block.start, block.end);
        let after_gap = match previous_end {
            None => place.start == 0,
            Some(end) => source.get(end..place.start) == Some("\n\n"),
        };
        if !same || !after_gap || source.get(place.start..place.end) != Some(block.source.as_str())
        {
            return Err(fault("span", label(row)));
        }
        previous_end = Some(place.end);
    }
    match previous_end {
        Some(end) if source.get(end..) == Some("\n") => Ok(()),
        _ => Err(fault("span", "end of source")),
    }
}

fn check_levels(joined: &Joined) -> Result<(), Fault> {
    for (row, block) in joined {
        if let Row::Heading { level, .. } = row
            && block.level != Some(*level)
        {
            return Err(fault("level", label(row)));
        }
    }
    Ok(())
}

fn check_controls(joined: &Joined) -> Result<(), Fault> {
    for (row, block) in joined {
        if let Row::Custom {
            attribute,
            authored,
            ..
        } = row
            && (block.attribute.as_deref() != Some(attribute.as_str())
                || block.value.as_deref() != Some(authored.as_str()))
        {
            return Err(fault("control", label(row)));
        }
    }
    Ok(())
}

/// An empty heading (inventory stratum) has an absent anchor and every other heading a present one whose
/// fragment is the part of its own href after the number sign. Automatic hrefs are unique, and so are
/// automatic ids except for the spellings that `SHARED` lists, whose membership `check_collisions` fixes.
fn check_anchors(joined: &Joined) -> Result<(), Fault> {
    let (mut hrefs, mut ids) = (HashSet::new(), HashSet::new());
    for (row, block) in joined {
        let Row::Heading { anchor, .. } = row else {
            continue;
        };
        let empty = block.stratum.as_deref() == Some("empty");
        let sound = match anchor {
            Anchor::Absent {} => empty,
            Anchor::Present { href, fragment, .. } => {
                !empty && href.strip_prefix('#') == Some(fragment.as_str())
            }
        };
        let unique = match anchor {
            Anchor::Absent {} => true,
            Anchor::Present { href, id, .. } => {
                let shared = SHARED.iter().any(|(spelling, _)| *spelling == id.as_str());
                hrefs.insert(href.as_str()) & (ids.insert(id.as_str()) | shared)
            }
        };
        if !sound || !unique {
            return Err(fault("anchor", label(row)));
        }
    }
    Ok(())
}

/// A heading-internal link is separate from the heading's own anchor and belongs to one heading only.
fn check_inline(joined: &Joined) -> Result<(), Fault> {
    for (row, _) in joined {
        let Row::Heading {
            ordinal,
            inline_hrefs,
            ..
        } = row
        else {
            continue;
        };
        let expected: &[&str] = if *ordinal == INLINE_LINK.0 {
            &[INLINE_LINK.1]
        } else {
            &[]
        };
        if !inline_hrefs
            .iter()
            .map(String::as_str)
            .eq(expected.iter().copied())
        {
            return Err(fault("inline", label(row)));
        }
    }
    Ok(())
}

/// Occurrences with one returned spelling (explicit controls and automatic ids) are exactly `SHARED`.
fn check_collisions(joined: &Joined) -> Result<(), Fault> {
    let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (row, _) in joined {
        let spelling = match row {
            Row::Custom { returned, .. } => returned,
            Row::Heading {
                anchor: Anchor::Present { id, .. },
                ..
            } => id,
            Row::Heading { .. } => continue,
        };
        groups
            .entry(spelling.as_str())
            .or_default()
            .push(label(row));
    }
    groups.retain(|_, members| members.len() > 1);
    for members in groups.values_mut() {
        members.sort();
    }
    let listed = |spelling: &str, members: &[String]| {
        SHARED.iter().any(|(s, m)| {
            *s == spelling && members.iter().map(String::as_str).eq(m.iter().copied())
        })
    };
    if let Some((_, members)) = groups.iter().find(|(s, m)| !listed(s, m)) {
        return Err(fault("collision", members.join("+")));
    }
    if groups.len() != SHARED.len() {
        return Err(fault("collision", "a shared spelling is missing"));
    }
    Ok(())
}

/// Exact critical values: the listed headings, empty headings without text, and distinct texts inside the
/// whitespace and combining strata, where texts differ only in whitespace or in composition.
fn check_witnesses(joined: &Joined) -> Result<(), Fault> {
    let mut seen = HashSet::new();
    for (row, block) in joined {
        let Row::Heading {
            ordinal,
            text,
            anchor,
            ..
        } = row
        else {
            continue;
        };
        let stratum = block.stratum.as_deref();
        let listed = WITNESSES.iter().find(|w| w.0 == *ordinal);
        let exact = listed.is_none_or(|(_, t, h, i)| {
            text.as_str() == *t
                && matches!(anchor, Anchor::Present { href, id, .. } if href.as_str() == *h && id.as_str() == *i)
        });
        let differs = !matches!(stratum, Some("whitespace" | "combining"))
            || seen.insert((stratum, text.as_str()));
        if !exact || !differs || (stratum == Some("empty") && !text.is_empty()) {
            return Err(fault("witness", label(row)));
        }
    }
    Ok(())
}

/// The pins first, so that a changed fixture is never judged by its own content; then everything else.
fn verify(source: &[u8], inventory: &[u8], reference: &[u8]) -> Result<(), Fault> {
    pinned("source", source, SOURCE_SHA256)?;
    pinned("inventory", inventory, INVENTORY_SHA256)?;
    pinned("reference", reference, REFERENCE_SHA256)?;
    verify_content(source, inventory, reference)
}

/// Every check except the pins, in the order of the properties listed in the module documentation.
fn verify_content(source: &[u8], inventory: &[u8], reference: &[u8]) -> Result<(), Fault> {
    let source = std::str::from_utf8(source).map_err(|_| fault("shape", "source: not UTF-8"))?;
    let inventory: Inventory =
        serde_json::from_slice(inventory).map_err(|e| json_fault("inventory", &e))?;
    let reference =
        std::str::from_utf8(reference).map_err(|_| fault("shape", "reference: not UTF-8"))?;
    let reference = decode(reference)?;
    check_header(&reference.header)?;
    let joined = join(&inventory, &reference.rows)?;
    check_boundaries(source, &joined)?;
    check_spans(source, &joined)?;
    check_levels(&joined)?;
    check_controls(&joined)?;
    check_anchors(&joined)?;
    check_inline(&joined)?;
    check_collisions(&joined)?;
    check_witnesses(&joined)
}

// ---------------------------------------------------------------------------------------------------------
// Tests. A case is a name and a whole altered reference text built from the committed one by changing the
// intended fields of known-good lines; `assert_rejected` requires each to be well-shaped (except the shape
// family), to fail the stale pin, and to fail the content layer on the named property.

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/fixtures/markdown")
}

struct Committed {
    source: Vec<u8>,
    inventory: Vec<u8>,
    reference: String,
}

fn committed() -> Committed {
    let read =
        |name: &str| fs::read(fixtures().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    Committed {
        source: read("headings.md"),
        inventory: read("inputs.json"),
        reference: String::from_utf8(read("heading-reference.jsonl"))
            .expect("the committed reference is UTF-8"),
    }
}

fn with_lines(reference: &str, edit: impl FnOnce(&mut Vec<String>)) -> String {
    let mut lines: Vec<String> = reference.lines().map(str::to_owned).collect();
    edit(&mut lines);
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn case(
    name: impl Into<String>,
    reference: &str,
    edit: impl FnOnce(&mut Vec<String>),
) -> (String, String) {
    (name.into(), with_lines(reference, edit))
}

/// The line of the row with this kind and ordinal.
fn row(lines: &[String], kind: &str, ordinal: u64) -> usize {
    lines
        .iter()
        .position(|l| {
            let v: Value = serde_json::from_str(l).expect("a committed line is JSON");
            v["kind"] == kind && v["ordinal"] == ordinal
        })
        .unwrap_or_else(|| panic!("no {kind} row {ordinal}"))
}

fn get(lines: &[String], kind: &str, ordinal: u64) -> Value {
    serde_json::from_str(&lines[row(lines, kind, ordinal)]).expect("a committed line is JSON")
}

fn alter(lines: &mut [String], index: usize, edit: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(&lines[index]).expect("a committed line is JSON");
    edit(&mut v);
    lines[index] = v.to_string();
}

fn alter_row(lines: &mut [String], kind: &str, ordinal: u64, edit: impl FnOnce(&mut Value)) {
    let i = row(lines, kind, ordinal);
    alter(lines, i, edit);
}

/// Edits the text of a line without parsing it, so that duplicate keys survive.
fn rewrite(lines: &mut [String], kind: &str, ordinal: u64, edit: impl FnOnce(&str) -> String) {
    let i = row(lines, kind, ordinal);
    lines[i] = edit(&lines[i]);
}

fn shift(v: &mut Value, key: &str, by: i64) {
    let n = v[key].as_i64().expect("a number");
    v[key] = json!(n + by);
}

fn remove(v: &mut Value, key: &str) {
    v.as_object_mut().expect("an object").remove(key);
}

fn assert_rejected(property: &str, cases: Vec<(String, String)>) {
    let c = committed();
    let mut wrong = Vec::new();
    for (name, altered) in &cases {
        if *altered == c.reference {
            wrong.push(format!("{name}: the edit changed nothing"));
            continue;
        }
        if property != "shape" {
            if let Err(f) = decode(altered) {
                wrong.push(format!(
                    "{name}: not well-shaped ({}: {})",
                    f.property, f.at
                ));
                continue;
            }
        }
        match verify(&c.source, &c.inventory, altered.as_bytes()) {
            Err(f) if f.property == "pin" => {}
            other => {
                wrong.push(format!(
                    "{name}: the stale pin did not refuse it first: {other:?}"
                ));
                continue;
            }
        }
        match verify_content(&c.source, &c.inventory, altered.as_bytes()) {
            Err(f) if f.property == property => {}
            Err(f) => wrong.push(format!(
                "{name}: refused as {} ({}) instead of {property}",
                f.property, f.at
            )),
            Ok(()) => wrong.push(format!("{name}: accepted")),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases are not refused as {property}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_committed_reference_is_accepted() {
    let c = committed();
    verify(&c.source, &c.inventory, c.reference.as_bytes()).unwrap();
    verify_content(&c.source, &c.inventory, c.reference.as_bytes()).unwrap();
}

#[test]
fn the_committed_reference_has_the_reviewed_shape() {
    let reference = decode(&committed().reference).unwrap();
    assert_eq!(reference.header.kind, "header");
    assert_eq!(reference.rows.len(), 128);
    let count = |keep: fn(&Row) -> bool| reference.rows.iter().filter(|r| keep(r)).count();
    assert_eq!(count(|r| matches!(r, Row::Heading { .. })), 120);
    assert_eq!(count(|r| matches!(r, Row::Custom { .. })), 8);
    assert_eq!(
        count(|r| matches!(
            r,
            Row::Heading {
                anchor: Anchor::Present { .. },
                ..
            }
        )),
        108
    );
    assert_eq!(
        count(|r| matches!(
            r,
            Row::Heading {
                anchor: Anchor::Absent {},
                ..
            }
        )),
        12
    );
    assert_eq!(
        count(|r| matches!(r, Row::Custom { attribute, .. } if attribute == "name")),
        6
    );
    assert_eq!(
        count(|r| matches!(r, Row::Custom { attribute, .. } if attribute == "id")),
        2
    );
}

#[test]
fn a_changed_byte_in_a_pinned_file_is_refused_by_its_pin() {
    let c = committed();
    let flip = |bytes: &[u8]| {
        let mut b = bytes.to_vec();
        let middle = b.len() / 2;
        b[middle] ^= 1;
        b
    };
    let extend = |bytes: &[u8]| [bytes, &b"\n"[..]].concat();
    let cut = |bytes: &[u8]| bytes[..bytes.len() - 1].to_vec();
    let reference = c.reference.as_bytes();
    for (change, apply) in [
        ("a flipped byte", &flip as &dyn Fn(&[u8]) -> Vec<u8>),
        ("an appended LF", &extend),
        ("a missing last byte", &cut),
    ] {
        for (name, s, i, r) in [
            (
                "source",
                apply(&c.source),
                c.inventory.clone(),
                reference.to_vec(),
            ),
            (
                "inventory",
                c.source.clone(),
                apply(&c.inventory),
                reference.to_vec(),
            ),
            (
                "reference",
                c.source.clone(),
                c.inventory.clone(),
                apply(reference),
            ),
        ] {
            let f = verify(&s, &i, &r).expect_err(&format!("{name} with {change} was accepted"));
            assert_eq!(f.property, "pin", "{name} with {change}: {}", f.at);
            assert!(f.at.starts_with(name), "{name} with {change}: {}", f.at);
        }
    }
}

#[test]
fn malformed_references_are_refused_as_shape() {
    let c = committed();
    let r = c.reference.as_str();
    let mut cases = vec![
        ("empty text".to_owned(), String::new()),
        ("byte order mark".to_owned(), format!("\u{feff}{r}")),
        ("CRLF line endings".to_owned(), r.replace('\n', "\r\n")),
        (
            "no final LF".to_owned(),
            r.trim_end_matches('\n').to_owned(),
        ),
        (
            "blank line after the header".to_owned(),
            r.replacen('\n', "\n\n", 1),
        ),
        ("blank line at the end".to_owned(), format!("{r}\n")),
    ];
    // A key repeated with another or the same value must be refused before any value map can keep one of them.
    cases.extend([
        case("header key repeated", r, |l| {
            l[0] = l[0].replacen('{', "{\"format\":\"x\",", 1);
        }),
        case("row key repeated with another value", r, |l| {
            rewrite(l, "heading", 34, |s| s.replacen('{', "{\"level\":9,", 1));
        }),
        case("row key repeated with the same value", r, |l| {
            rewrite(l, "heading", 34, |s| s.replacen('{', "{\"level\":4,", 1));
        }),
        case("custom key repeated", r, |l| {
            rewrite(l, "custom", 4, |s| {
                s.replacen('{', "{\"authored\":\"x\",", 1)
            });
        }),
        case("anchor key repeated", r, |l| {
            rewrite(l, "heading", 34, |s| {
                s.replacen(
                    "\"state\":\"present\",",
                    "\"state\":\"present\",\"id\":\"x\",",
                    1,
                )
            });
        }),
        case("anchor state repeated", r, |l| {
            rewrite(l, "heading", 34, |s| {
                s.replacen(
                    "\"state\":\"present\",",
                    "\"state\":\"absent\",\"state\":\"present\",",
                    1,
                )
            });
        }),
        case("kind repeated", r, |l| {
            rewrite(l, "heading", 34, |s| {
                s.replacen('{', "{\"kind\":\"heading\",", 1)
            });
        }),
    ]);
    // Unknown, missing or mistyped fields and variants.
    cases.extend([
        case("header field missing", r, |l| {
            alter(l, 0, |v| remove(v, "response_sha256"))
        }),
        case("header field unknown", r, |l| {
            alter(l, 0, |v| v["note"] = json!("x"))
        }),
        case("header response size as text", r, |l| {
            alter(l, 0, |v| v["response_bytes"] = json!("97348"));
        }),
        case("unknown row kind", r, |l| {
            alter_row(l, "heading", 34, |v| v["kind"] = json!("note"))
        }),
        case("header kind on a row", r, |l| {
            alter_row(l, "heading", 34, |v| v["kind"] = json!("header"))
        }),
        case("heading field unknown", r, |l| {
            alter_row(l, "heading", 34, |v| v["slug"] = json!(""))
        }),
        case("heading level missing", r, |l| {
            alter_row(l, "heading", 34, |v| remove(v, "level"))
        }),
        case("heading text missing", r, |l| {
            alter_row(l, "heading", 34, |v| remove(v, "text"))
        }),
        case("heading inline list missing", r, |l| {
            alter_row(l, "heading", 34, |v| remove(v, "inline_hrefs"));
        }),
        case("heading start as text", r, |l| {
            alter_row(l, "heading", 34, |v| v["start"] = json!("790"))
        }),
        case("heading start negative", r, |l| {
            alter_row(l, "heading", 34, |v| v["start"] = json!(-1))
        }),
        case("custom field missing", r, |l| {
            alter_row(l, "custom", 4, |v| remove(v, "authored"))
        }),
        case("custom field unknown", r, |l| {
            alter_row(l, "custom", 4, |v| v["href"] = json!("#x"))
        }),
        case("custom row with a heading field", r, |l| {
            alter_row(l, "custom", 4, |v| v["text"] = json!("x"))
        }),
        case("anchor missing", r, |l| {
            alter_row(l, "heading", 34, |v| remove(v, "anchor"))
        }),
        case("present anchor without href", r, |l| {
            alter_row(l, "heading", 34, |v| remove(&mut v["anchor"], "href"));
        }),
        case("present anchor without fragment", r, |l| {
            alter_row(l, "heading", 34, |v| remove(&mut v["anchor"], "fragment"));
        }),
        case("present anchor without id", r, |l| {
            alter_row(l, "heading", 34, |v| remove(&mut v["anchor"], "id"));
        }),
        case("present anchor with a null id", r, |l| {
            alter_row(l, "heading", 34, |v| v["anchor"]["id"] = Value::Null);
        }),
        case("present anchor with an unknown field", r, |l| {
            alter_row(l, "heading", 34, |v| v["anchor"]["slug"] = json!(""));
        }),
        case("absent anchor with an href", r, |l| {
            alter_row(l, "heading", 61, |v| v["anchor"]["href"] = json!("#"));
        }),
        case("absent anchor with an empty id", r, |l| {
            alter_row(l, "heading", 61, |v| v["anchor"]["id"] = json!(""));
        }),
        case("absent anchor with all destination fields", r, |l| {
            alter_row(l, "heading", 61, |v| {
                v["anchor"] = json!({"state": "absent", "href": "#", "fragment": "", "id": ""});
            });
        }),
        case("anchor state unknown", r, |l| {
            alter_row(l, "heading", 34, |v| v["anchor"]["state"] = json!("empty"));
        }),
        case("anchor state missing", r, |l| {
            alter_row(l, "heading", 34, |v| remove(&mut v["anchor"], "state"));
        }),
    ]);
    assert_rejected("shape", cases);
    // Invalid UTF-8 cannot be a string case.
    let mut bytes = c.reference.clone().into_bytes();
    bytes[0] = 0xff;
    let f = verify_content(&c.source, &c.inventory, &bytes).unwrap_err();
    assert_eq!(f.property, "shape", "{}", f.at);
}

#[test]
fn header_identity_changes_are_refused() {
    let r = committed().reference;
    let keys = [
        "format",
        "repository",
        "commit",
        "source",
        "blob",
        "source_sha256",
        "inventory",
        "inventory_sha256",
        "oracle",
        "method",
        "api_version",
        "media_type",
        "response_date",
        "date_utc",
        "client",
        "platform",
        "response_sha256",
        "response_bytes",
    ];
    let cases = keys
        .into_iter()
        .map(|key| {
            case(format!("header {key}"), &r, |l| {
                alter(l, 0, |v| match v[key].as_u64() {
                    Some(n) => v[key] = json!(n + 1),
                    None => {
                        let text = v[key].as_str().expect("a string").to_owned();
                        v[key] = json!(format!("{text}x"));
                    }
                });
            })
        })
        .collect();
    assert_rejected("header", cases);
}

#[test]
fn missing_extra_duplicated_or_reordered_rows_are_refused() {
    let r = committed().reference;
    let cases = vec![
        case("heading 50 dropped", &r, |l| {
            let i = row(l, "heading", 50);
            l.remove(i);
        }),
        case("heading 1 dropped", &r, |l| {
            let i = row(l, "heading", 1);
            l.remove(i);
        }),
        case("control 5 dropped", &r, |l| {
            let i = row(l, "custom", 5);
            l.remove(i);
        }),
        case("last row dropped", &r, |l| {
            l.pop();
        }),
        case("all rows dropped", &r, |l| l.truncate(1)),
        case("last row repeated at the end", &r, |l| {
            let last = l[l.len() - 1].clone();
            l.push(last);
        }),
        case("heading 49 repeated after itself", &r, |l| {
            let i = row(l, "heading", 49);
            let copy = l[i].clone();
            l.insert(i + 1, copy);
        }),
        case("control 8 repeated after itself", &r, |l| {
            let i = row(l, "custom", 8);
            let copy = l[i].clone();
            l.insert(i + 1, copy);
        }),
        case("heading 49 and 50 swapped as lines", &r, |l| {
            let i = row(l, "heading", 49);
            l.swap(i, i + 1);
        }),
        case("heading 10 and 90 swapped as lines", &r, |l| {
            let (a, b) = (row(l, "heading", 10), row(l, "heading", 90));
            l.swap(a, b);
        }),
        case("controls 1 and 8 swapped as lines", &r, |l| {
            let (a, b) = (row(l, "custom", 1), row(l, "custom", 8));
            l.swap(a, b);
        }),
        case("heading 50 replaced by a copy of heading 49", &r, |l| {
            let (a, b) = (row(l, "heading", 49), row(l, "heading", 50));
            l[b] = l[a].clone();
        }),
        case("control 8 replaced by a copy of control 1", &r, |l| {
            let (a, b) = (row(l, "custom", 1), row(l, "custom", 8));
            l[b] = l[a].clone();
        }),
        case("heading 3 renumbered", &r, |l| {
            alter_row(l, "heading", 3, |v| v["ordinal"] = json!(4));
        }),
        case("control 2 renumbered", &r, |l| {
            alter_row(l, "custom", 2, |v| v["ordinal"] = json!(9));
        }),
        case("heading 3 response line moved", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "response_line", 1));
        }),
        case("control 8 response line moved", &r, |l| {
            alter_row(l, "custom", 8, |v| shift(v, "response_line", -1));
        }),
    ];
    assert_rejected("rows", cases);
}

#[test]
fn coordinates_inside_a_multibyte_character_are_refused() {
    let r = committed().reference;
    let cases = vec![
        // Heading 1 starts and heading 3 ends with a three-byte Hangul syllable.
        case("heading 1 starts on a continuation byte", &r, |l| {
            alter_row(l, "heading", 1, |v| shift(v, "start", 1));
        }),
        case(
            "heading 1 starts on the second continuation byte",
            &r,
            |l| {
                alter_row(l, "heading", 1, |v| shift(v, "start", 2));
            },
        ),
        case("heading 3 ends on a continuation byte", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "end", -1));
        }),
        case("heading 3 ends on the first continuation byte", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "end", -2));
        }),
        // Heading 120 ends the source with a two-byte U+0323 (bytes 2330 and 2331,
        // end 2332 before the final LF). End 2331 lies between those two bytes.
        case(
            "heading 120 ends on the last U+0323 continuation byte",
            &r,
            |l| {
                alter_row(l, "heading", 120, |v| shift(v, "end", -1));
            },
        ),
    ];
    assert_rejected("boundary", cases);
}

#[test]
fn well_formed_but_wrong_coordinates_are_refused() {
    let r = committed().reference;
    let cases = vec![
        // Each of these lands on a character boundary of the source.
        case("heading 3 ends one character early", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "end", -3));
        }),
        case("heading 3 ends one byte late", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "end", 1));
        }),
        case("heading 1 starts in the gap before it", &r, |l| {
            alter_row(l, "heading", 1, |v| shift(v, "start", -1));
        }),
        case("heading 34 starts one byte late", &r, |l| {
            alter_row(l, "heading", 34, |v| shift(v, "start", 1));
        }),
        case("control 1 ends one byte early", &r, |l| {
            alter_row(l, "custom", 1, |v| shift(v, "end", -1));
        }),
        case("control 8 starts one byte early", &r, |l| {
            alter_row(l, "custom", 8, |v| shift(v, "start", -1));
        }),
        // End 2330 is the first byte of the final U+0323, so it is a boundary but
        // leaves that scalar outside the span (the committed end is 2332).
        case("heading 120 ends before its final U+0323 scalar", &r, |l| {
            alter_row(l, "heading", 120, |v| shift(v, "end", -2));
        }),
        case("heading 3 last line moved", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "last_line", 1));
        }),
        case("heading 1 first line moved", &r, |l| {
            alter_row(l, "heading", 1, |v| shift(v, "first_line", 1));
        }),
        case("control 4 first line moved", &r, |l| {
            alter_row(l, "custom", 4, |v| shift(v, "first_line", -1));
        }),
        case("heading 61 coordinates taken from heading 62", &r, |l| {
            let other = get(l, "heading", 62);
            alter_row(l, "heading", 61, |v| {
                for key in ["first_line", "last_line", "start", "end"] {
                    v[key] = other[key].clone();
                }
            });
        }),
    ];
    assert_rejected("span", cases);
}

#[test]
fn heading_levels_follow_the_inventory() {
    let r = committed().reference;
    let cases = vec![
        case("heading 3 level raised", &r, |l| {
            alter_row(l, "heading", 3, |v| shift(v, "level", 1));
        }),
        case("heading 1 level raised", &r, |l| {
            alter_row(l, "heading", 1, |v| shift(v, "level", 1));
        }),
        case("heading 120 level lowered", &r, |l| {
            alter_row(l, "heading", 120, |v| shift(v, "level", -1));
        }),
        case("heading 61 level taken from heading 62", &r, |l| {
            let other = get(l, "heading", 62)["level"].clone();
            alter_row(l, "heading", 61, |v| v["level"] = other);
        }),
    ];
    assert_rejected("level", cases);
}

#[test]
fn control_attributes_follow_the_inventory() {
    let r = committed().reference;
    let cases = vec![
        case("control 2 name becomes id", &r, |l| {
            alter_row(l, "custom", 2, |v| v["attribute"] = json!("id"));
        }),
        case("control 5 id becomes name", &r, |l| {
            alter_row(l, "custom", 5, |v| v["attribute"] = json!("name"));
        }),
        case("control 4 authored case lost", &r, |l| {
            alter_row(l, "custom", 4, |v| v["authored"] = json!("echo"));
        }),
        case("control 7 authored value changed", &r, |l| {
            alter_row(l, "custom", 7, |v| v["authored"] = json!("manual-id"));
        }),
        case("control 6 authored value taken from control 5", &r, |l| {
            let other = get(l, "custom", 5)["authored"].clone();
            alter_row(l, "custom", 6, |v| v["authored"] = other);
        }),
    ];
    assert_rejected("control", cases);
}

#[test]
fn anchor_states_and_destinations_are_checked() {
    let r = committed().reference;
    let present = |href: &str, fragment: &str, id: &str| json!({"state": "present", "href": href, "fragment": fragment, "id": id});
    let cases = vec![
        // Empty is not absent: heading 34 has an anchor whose href is "#", and heading 61 has none.
        case("heading 34 becomes absent", &r, |l| {
            alter_row(l, "heading", 34, |v| {
                v["anchor"] = json!({"state": "absent"})
            });
        }),
        case("heading 61 becomes present with empty fields", &r, |l| {
            let empty = present("#", "", "");
            alter_row(l, "heading", 61, |v| v["anchor"] = empty);
        }),
        case("heading 72 becomes present with a destination", &r, |l| {
            let anchor = present("#x72", "x72", "user-content-x72");
            alter_row(l, "heading", 72, |v| v["anchor"] = anchor);
        }),
        case("heading 10 becomes absent", &r, |l| {
            alter_row(l, "heading", 10, |v| {
                v["anchor"] = json!({"state": "absent"})
            });
        }),
        case("heading 120 becomes absent", &r, |l| {
            alter_row(l, "heading", 120, |v| {
                v["anchor"] = json!({"state": "absent"})
            });
        }),
        case("heading 34 href loses its number sign", &r, |l| {
            alter_row(l, "heading", 34, |v| v["anchor"]["href"] = json!(""));
        }),
        case(
            "heading 35 fragment is not the suffix of its href",
            &r,
            |l| {
                alter_row(l, "heading", 35, |v| v["anchor"]["fragment"] = json!("1"));
            },
        ),
        case("heading 36 href changed and its fragment kept", &r, |l| {
            alter_row(l, "heading", 36, |v| v["anchor"]["href"] = json!("#-2x"));
        }),
        case("heading 49 fragment rebuilt from its id", &r, |l| {
            alter_row(l, "heading", 49, |v| {
                v["anchor"]["fragment"] = json!("user-content-echo")
            });
        }),
        // The composed and decomposed forms of one text must stay two destinations.
        case("heading 110 destination equals heading 109", &r, |l| {
            let anchor = get(l, "heading", 109)["anchor"].clone();
            alter_row(l, "heading", 110, |v| v["anchor"] = anchor);
        }),
        case("heading 116 destination equals heading 115", &r, |l| {
            let anchor = get(l, "heading", 115)["anchor"].clone();
            alter_row(l, "heading", 116, |v| v["anchor"] = anchor);
        }),
        case("heading 36 id repeats heading 35", &r, |l| {
            let id = get(l, "heading", 35)["anchor"]["id"].clone();
            alter_row(l, "heading", 36, |v| v["anchor"]["id"] = id);
        }),
        case("heading 36 href repeats heading 35", &r, |l| {
            let href = get(l, "heading", 35)["anchor"]["href"].clone();
            let fragment = get(l, "heading", 35)["anchor"]["fragment"].clone();
            alter_row(l, "heading", 36, |v| {
                v["anchor"]["href"] = href;
                v["anchor"]["fragment"] = fragment;
            });
        }),
    ];
    assert_rejected("anchor", cases);
}

#[test]
fn the_inline_link_stays_separate_from_the_heading_anchor() {
    let r = committed().reference;
    let cases = vec![
        case("heading 89 loses its inline link", &r, |l| {
            alter_row(l, "heading", 89, |v| v["inline_hrefs"] = json!([]));
        }),
        case("heading 89 inline link repeated", &r, |l| {
            alter_row(l, "heading", 89, |v| {
                v["inline_hrefs"] = json!(["#manual-only", "#manual-only"]);
            });
        }),
        case(
            "heading 89 inline link replaced by its own anchor",
            &r,
            |l| {
                alter_row(l, "heading", 89, |v| {
                    v["inline_hrefs"] = json!(["#read-here"])
                });
            },
        ),
        case("heading 89 inline link in another case", &r, |l| {
            alter_row(l, "heading", 89, |v| {
                v["inline_hrefs"] = json!(["#Manual-only"])
            });
        }),
        case("heading 88 gains the inline link", &r, |l| {
            alter_row(l, "heading", 88, |v| {
                v["inline_hrefs"] = json!(["#manual-only"])
            });
        }),
        case("heading 90 gains an inline link", &r, |l| {
            alter_row(l, "heading", 90, |v| {
                v["inline_hrefs"] = json!(["#read-here"])
            });
        }),
    ];
    assert_rejected("inline", cases);
}

#[test]
fn collision_membership_is_exact() {
    let r = committed().reference;
    let cases = vec![
        // The complete destination tuples of the two "Echo" headings exchanged: every field stays consistent.
        case("heading 49 and 50 exchange their anchors", &r, |l| {
            let (a, b) = (
                get(l, "heading", 49)["anchor"].clone(),
                get(l, "heading", 50)["anchor"].clone(),
            );
            alter_row(l, "heading", 49, |v| v["anchor"] = b);
            alter_row(l, "heading", 50, |v| v["anchor"] = a);
        }),
        case("heading 49 takes the id of heading 50", &r, |l| {
            let id = get(l, "heading", 50)["anchor"]["id"].clone();
            alter_row(l, "heading", 49, |v| v["anchor"]["id"] = id);
        }),
        case("heading 89 joins the manual-only group", &r, |l| {
            alter_row(l, "heading", 89, |v| {
                v["anchor"]["id"] = json!("user-content-manual-only")
            });
        }),
        case("control 4 returned case differs", &r, |l| {
            alter_row(l, "custom", 4, |v| {
                v["returned"] = json!("user-content-Echo")
            });
        }),
        case("control 1 returned value is alone", &r, |l| {
            alter_row(l, "custom", 1, |v| {
                v["returned"] = json!("user-content-manual-only-1")
            });
        }),
        case("control 8 returned value is alone", &r, |l| {
            alter_row(l, "custom", 8, |v| {
                v["returned"] = json!("user-content-manual-only-2")
            });
        }),
        case("control 5 leaves the echo group", &r, |l| {
            alter_row(l, "custom", 5, |v| {
                v["returned"] = json!("user-content-echo-2")
            });
        }),
        case("control 3 returned like control 2", &r, |l| {
            alter_row(l, "custom", 3, |v| {
                v["returned"] = json!("user-content-echo")
            });
        }),
        case("control 6 joins the manual-only group", &r, |l| {
            alter_row(l, "custom", 6, |v| {
                v["returned"] = json!("user-content-manual-only")
            });
        }),
        case("control 7 pairs with control 6", &r, |l| {
            alter_row(l, "custom", 7, |v| {
                v["returned"] = json!("user-content-manual-id")
            });
        }),
    ];
    assert_rejected("collision", cases);
}

#[test]
fn critical_witnesses_are_exact() {
    let r = committed().reference;
    let cases = vec![
        case("heading 34 gets an ordinary destination", &r, |l| {
            alter_row(l, "heading", 34, |v| {
                v["anchor"] = json!({"state": "present", "href": "#p7-witness", "fragment": "p7-witness", "id": "user-content-p7-witness"});
            });
        }),
        case("heading 35 suffix changed", &r, |l| {
            alter_row(l, "heading", 35, |v| {
                v["anchor"] = json!({"state": "present", "href": "#-9", "fragment": "-9", "id": "user-content--9"});
            });
        }),
        case("heading 82 loses the literal prefix", &r, |l| {
            alter_row(l, "heading", 82, |v| {
                v["anchor"] = json!({"state": "present", "href": "#p7-prefix-dropped", "fragment": "p7-prefix-dropped", "id": "user-content-p7-prefix-dropped"});
            });
        }),
        case("heading 89 anchor replaced by its inline href", &r, |l| {
            alter_row(l, "heading", 89, |v| {
                v["anchor"]["href"] = json!("#manual-only");
                v["anchor"]["fragment"] = json!("manual-only");
            });
        }),
        case("heading 49 and 50 exchange href and fragment", &r, |l| {
            let (a, b) = (
                get(l, "heading", 49)["anchor"].clone(),
                get(l, "heading", 50)["anchor"].clone(),
            );
            alter_row(l, "heading", 49, |v| {
                v["anchor"]["href"] = b["href"].clone();
                v["anchor"]["fragment"] = b["fragment"].clone();
            });
            alter_row(l, "heading", 50, |v| {
                v["anchor"]["href"] = a["href"].clone();
                v["anchor"]["fragment"] = a["fragment"].clone();
            });
        }),
        case("heading 99 tab becomes a space", &r, |l| {
            alter_row(l, "heading", 99, |v| {
                let text = v["text"].as_str().expect("text").replace('\t', " ");
                v["text"] = json!(text);
            });
        }),
        case("heading 98 takes the text of heading 97", &r, |l| {
            let text = get(l, "heading", 97)["text"].clone();
            alter_row(l, "heading", 98, |v| v["text"] = text);
        }),
        case("heading 110 takes the text of heading 109", &r, |l| {
            let text = get(l, "heading", 109)["text"].clone();
            alter_row(l, "heading", 110, |v| v["text"] = text);
        }),
        case("heading 120 takes the text of heading 119", &r, |l| {
            let text = get(l, "heading", 119)["text"].clone();
            alter_row(l, "heading", 120, |v| v["text"] = text);
        }),
        case("heading 106 loses its ideographic space", &r, |l| {
            alter_row(l, "heading", 106, |v| {
                let text = v["text"].as_str().expect("text").replace('\u{3000}', " ");
                v["text"] = json!(text);
            });
        }),
        case("heading 61 text becomes a space", &r, |l| {
            alter_row(l, "heading", 61, |v| v["text"] = json!(" "));
        }),
        case("heading 34 text changed", &r, |l| {
            alter_row(l, "heading", 34, |v| v["text"] = json!("!!"));
        }),
    ];
    assert_rejected("witness", cases);
}
