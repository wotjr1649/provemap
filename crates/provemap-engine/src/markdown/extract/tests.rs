//! Tests: the local GitHub golden corpus (headings and explicit anchors), the synthetic P7 inputs, and hand-written
//! cases for line endings, containers and shapes. Fixture files are embedded at compile time; nothing is read or
//! fetched at run time.

use super::slug::{Slugger, base};
use super::{code_site, extract, is_external, line_starts};
use crate::model::{Anchor, Site, Span};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

const HEADINGS: &str = include_str!("../../../../../eval/fixtures/markdown/headings.md");
const REFERENCE: &str =
    include_str!("../../../../../eval/fixtures/markdown/heading-reference.jsonl");
const INVENTORY: &str = include_str!("../../../../../eval/fixtures/markdown/inputs.json");
const FILES: &str = include_str!("../../../../../eval/fixtures/markdown/p7/synthetic/files.jsonl");
const CLASSIFY: &str =
    include_str!("../../../../../eval/fixtures/markdown/p7/synthetic/classify.jsonl");
const DRIFT: &str = include_str!("../../../../../eval/fixtures/markdown/p7/synthetic/drift.jsonl");

fn rows(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("fixture row is JSON"))
        .collect()
}

fn num(row: &Value, key: &str) -> u32 {
    u32::try_from(
        row[key]
            .as_u64()
            .unwrap_or_else(|| panic!("{key} missing in {row}")),
    )
    .unwrap()
}

fn string<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} missing in {row}"))
}

fn span_of(row: &Value) -> Span {
    Span {
        start: num(row, "start"),
        end: num(row, "end"),
    }
}

#[test]
fn empty_boolean_attribute_wins_over_a_duplicate() {
    assert!(explicit_only(r#"<div><a id id="fake" name name="fake"></a></div>"#).is_empty());
}

fn cut(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

fn facts(text: &str) -> (Vec<Site>, Vec<Anchor>) {
    extract(text).expect("extraction succeeds")
}

fn site_list(text: &str) -> Vec<(String, String, String)> {
    facts(text)
        .0
        .into_iter()
        .map(|s| (s.kind, s.name, cut(text, s.span).to_owned()))
        .collect()
}

fn anchor_list(text: &str) -> Vec<(String, bool, String)> {
    facts(text)
        .1
        .into_iter()
        .map(|a| (a.anchor, a.explicit, cut(text, a.span).to_owned()))
        .collect()
}

fn t(kind: &str, name: &str, raw: &str) -> (String, String, String) {
    (kind.to_owned(), name.to_owned(), raw.to_owned())
}

// ---- the GitHub golden corpus -------------------------------------------------------------------------------------

#[test]
fn golden_headings_and_explicit_anchors() {
    // the corpus is positioned in LF text; a checkout that rewrote line endings must fail here, not drift
    assert_eq!(HEADINGS.len(), 2333);
    assert!(!HEADINGS.contains('\r'));
    let inventory: Value = serde_json::from_str(INVENTORY).unwrap();
    assert_eq!(inventory["bytes"], 2333);

    let (sites, anchors) = facts(HEADINGS);
    let reference = rows(REFERENCE);
    assert_eq!(reference[0]["kind"], "header");
    let mut failures = Vec::new();
    let (mut headings, mut present, mut customs) = (0, 0, 0);
    let mut matched: BTreeSet<Span> = BTreeSet::new();
    for row in &reference[1..] {
        let span = span_of(row);
        let found: Vec<&Anchor> = anchors.iter().filter(|a| a.span == span).collect();
        match string(row, "kind") {
            "heading" => {
                headings += 1;
                let anchor = &row["anchor"];
                if anchor["state"] == "absent" {
                    if !found.is_empty() {
                        failures.push(format!(
                            "heading {} has no id on GitHub but got {found:?}",
                            row["ordinal"]
                        ));
                    }
                    continue;
                }
                present += 1;
                match found.as_slice() {
                    [a] => {
                        matched.insert(span);
                        if a.explicit || a.anchor != string(anchor, "fragment") {
                            failures.push(format!(
                                "heading {}: want {:?}, got {:?} (explicit {})",
                                row["ordinal"], anchor["fragment"], a.anchor, a.explicit
                            ));
                        }
                        if a.text.as_deref() != Some(string(row, "text")) {
                            failures.push(format!(
                                "heading {} text: want {:?}, got {:?}",
                                row["ordinal"], row["text"], a.text
                            ));
                        }
                    }
                    other => failures.push(format!(
                        "heading {}: {} anchors at {span:?}",
                        row["ordinal"],
                        other.len()
                    )),
                }
            }
            "custom" => {
                customs += 1;
                let returned = string(row, "returned")
                    .strip_prefix("user-content-")
                    .unwrap();
                match found.as_slice() {
                    [a] => {
                        matched.insert(span);
                        if !a.explicit || a.anchor != returned || a.text.is_some() {
                            failures.push(format!(
                                "custom {}: want {returned:?}, got {a:?}",
                                row["ordinal"]
                            ));
                        }
                        let raw = cut(HEADINGS, span);
                        if !raw.starts_with("<a ") || !raw.ends_with("</a>") {
                            failures.push(format!("custom {} span {raw:?}", row["ordinal"]));
                        }
                    }
                    other => failures.push(format!(
                        "custom {}: {} anchors at {span:?}",
                        row["ordinal"],
                        other.len()
                    )),
                }
            }
            other => failures.push(format!("unknown row kind {other}")),
        }
    }
    assert_eq!((headings, present, customs), (120, 108, 8));
    if anchors.len() != matched.len() {
        failures.push(format!(
            "{} anchors, {} matched: {anchors:?}",
            anchors.len(),
            matched.len()
        ));
    }
    assert!(failures.is_empty(), "{failures:#?}");

    // the one link and the one code shape in the headings
    let listed: Vec<(&str, &str)> = sites
        .iter()
        .map(|s| (s.kind.as_str(), s.name.as_str()))
        .collect();
    assert_eq!(listed, [("code", "x.y"), ("link", "#manual-only")]);
    let inline: Vec<&str> = reference[1..]
        .iter()
        .flat_map(|r| {
            r["inline_hrefs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .collect();
    assert_eq!(inline, ["#manual-only"]);
}

#[test]
fn slugger_rules() {
    let mut s = Slugger::default();
    assert_eq!(s.slug("!!!"), "");
    assert_eq!(s.slug("???"), "-1");
    assert_eq!(s.slug("Orbit"), "orbit");
    assert_eq!(s.slug("Orbit-1"), "orbit-1");
    assert_eq!(s.slug("Orbit"), "orbit-2");
    assert_eq!(s.slug("Orbit-2"), "orbit-2-1");
    assert_eq!(base("👩\u{200D}💻 notes"), "\u{200D}-notes");
    assert_eq!(base("Tab \t combo"), "tab--combo");
    assert_eq!(base("a_b or a-b"), "a_b-or-a-b");
    assert_eq!(base("İstanbul"), "i\u{307}stanbul");
}

#[test]
fn slug_character_set_matches_the_reference_for_every_scalar() {
    // One byte per Unicode scalar, ascending, from the original Unicode 16 L/M/Pc ranges,
    // Rust numeric predicate and the four explicit characters used for the heading reference.
    let mask: Vec<u8> = (0..=0x10ffff)
        .filter_map(char::from_u32)
        .map(|c| u8::from(super::slug::kept(c)))
        .collect();
    assert_eq!(
        blake3::hash(&mask).to_hex().as_str(),
        "f4c00fab5f44324f933e59d7e61d71b39765073e4250674c7e38e7e57ce14630"
    );
}

// ---- the synthetic P7 inputs --------------------------------------------------------------------------------------

fn files() -> HashMap<String, String> {
    rows(FILES)
        .into_iter()
        .map(|r| (string(&r, "path").to_owned(), string(&r, "text").to_owned()))
        .collect()
}

fn line_of(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&s| s <= offset)
}

/// The destination the author wrote in "[text](dest "title")", or None for a reference link.
fn written_destination(raw: &str) -> Option<String> {
    let rest = &raw[raw.find("](")? + 2..raw.len() - 1];
    if let Some(angle) = rest.strip_prefix('<') {
        return angle.split_once('>').map(|(d, _)| d.to_owned());
    }
    Some(rest.split_whitespace().next().unwrap_or("").to_owned())
}

/// What one label row requires of extraction in one snapshot of a document; failures are collected with their inputs.
struct Check<'a> {
    path: String,
    id: &'a str,
    raw: &'a str,
    span: Span,
    /// None: the row earns no credit (hold) and only its span is allowed to carry a site.
    expect: Option<bool>,
}

fn run_checks(
    label: &str,
    files: &HashMap<String, String>,
    checks: &[Check<'_>],
    failures: &mut Vec<String>,
) -> usize {
    let mut by_doc: HashMap<&str, Vec<&Check<'_>>> = HashMap::new();
    for c in checks {
        by_doc.entry(c.path.as_str()).or_default().push(c);
    }
    let mut counted = 0;
    let mut docs: Vec<_> = by_doc.into_iter().collect();
    docs.sort_by_key(|(p, _)| *p);
    for (path, doc_checks) in docs {
        let Some(text) = files.get(path) else {
            failures.push(format!("{label}: no file {path}"));
            continue;
        };
        let (sites, _) = match extract(text) {
            Ok(f) => f,
            Err(e) => {
                failures.push(format!("{label}: {path}: {e:?}"));
                continue;
            }
        };
        let known: BTreeSet<Span> = doc_checks.iter().map(|c| c.span).collect();
        for c in &doc_checks {
            if cut(text, c.span) != c.raw {
                failures.push(format!(
                    "{label} {}: slice {:?} != {:?} in {path}",
                    c.id,
                    cut(text, c.span),
                    c.raw
                ));
                continue;
            }
            let overlapping: Vec<&Site> = sites
                .iter()
                .filter(|s| s.span.start < c.span.end && c.span.start < s.span.end)
                .collect();
            match c.expect {
                None => {}
                Some(false) => {
                    counted += 1;
                    if !overlapping.is_empty() {
                        failures.push(format!(
                            "{label} {}: no site wanted at {:?}, got {overlapping:?}",
                            c.id, c.raw
                        ));
                    }
                }
                Some(true) => {
                    counted += 1;
                    let (kind, name) = if c.raw.starts_with('[') {
                        ("link", written_destination(c.raw))
                    } else {
                        ("code", Some(c.raw.trim_matches('`').to_owned()))
                    };
                    match overlapping.as_slice() {
                        [s] if s.span == c.span && s.kind == kind && s.qualifier.is_none() => {
                            if let Some(name) = name
                                && s.name != name
                            {
                                failures.push(format!(
                                    "{label} {}: name {:?}, want {name:?} for {:?}",
                                    c.id, s.name, c.raw
                                ));
                            }
                        }
                        other => failures.push(format!(
                            "{label} {}: want one {kind} site at {:?}, got {other:?}",
                            c.id, c.raw
                        )),
                    }
                }
            }
        }
        for s in &sites {
            if !known.contains(&s.span) {
                failures.push(format!(
                    "{label}: unlabelled site {s:?} ({:?}) in {path}",
                    cut(text, s.span)
                ));
            }
        }
    }
    counted
}

#[test]
fn synthetic_classification_rows() {
    let files = files();
    let all = rows(CLASSIFY);
    assert_eq!(all.len(), 389);
    let mut checks = Vec::new();
    let mut failures = Vec::new();
    let starts_cache: HashMap<&str, Vec<usize>> = files
        .iter()
        .map(|(p, t)| (p.as_str(), line_starts(t)))
        .collect();
    for row in &all {
        let path = format!("{}/{}", string(row, "tree"), string(row, "doc"));
        let id = string(row, "id");
        // the line numbers of the label, checked against the document before it is used
        if let (Some(text), Some(starts)) = (files.get(&path), starts_cache.get(path.as_str())) {
            let span = span_of(row);
            let (ls, le) = (
                line_of(starts, span.start as usize),
                line_of(starts, span.end as usize - 1),
            );
            if ls != num(row, "line_start") as usize || le != num(row, "line_end") as usize {
                failures.push(format!(
                    "{id}: lines {ls}-{le}, label {}-{}",
                    row["line_start"], row["line_end"]
                ));
            }
            assert_eq!(cut(text, span), string(row, "text"), "{id}");
        }
        let cls = string(row, "cls");
        let site_field = row["site"].as_str();
        let expect = match (cls, site_field) {
            ("hold", _) => None,
            (_, Some("no")) => Some(false),
            ("no_edge", None) => Some(false),
            _ => Some(true),
        };
        let raw = string(row, "text");
        // prose that merely looks like a path has no delimiters and no site
        let expect = if raw.starts_with('[') || raw.starts_with('`') {
            expect
        } else {
            expect.map(|_| false)
        };
        checks.push(Check {
            path,
            id,
            raw,
            span: span_of(row),
            expect,
        });
    }
    let counted = run_checks("classify", &files, &checks, &mut failures);
    assert!(
        failures.is_empty(),
        "{} failures: {failures:#?}",
        failures.len()
    );
    // 214 + 59 + 53 labelled uses, the 12 silent mentions among the controls, and 33 expectations of no site
    assert_eq!(counted, 371);
}

#[test]
fn synthetic_drift_rows_in_both_snapshots() {
    let files = files();
    let all = rows(DRIFT);
    assert_eq!(all.len(), 220);
    let mut checks = Vec::new();
    for row in &all {
        let tree = string(row, "tree");
        let after = format!(
            "{}/after",
            tree.strip_suffix("/before").expect("before tree")
        );
        for tree in [tree.to_owned(), after] {
            checks.push(Check {
                path: format!("{tree}/{}", string(row, "doc")),
                id: string(row, "id"),
                raw: string(row, "text"),
                span: span_of(row),
                expect: Some(true),
            });
        }
    }
    let mut failures = Vec::new();
    let counted = run_checks("drift", &files, &checks, &mut failures);
    assert!(
        failures.is_empty(),
        "{} failures: {failures:#?}",
        failures.len()
    );
    assert_eq!(counted, 440);
}

// ---- hand-written cases --------------------------------------------------------------------------------------------

#[test]
fn code_shapes() {
    for yes in [
        "crate::a::b",
        "ghost1::thing",
        "Type::method()",
        "a.rs#Foo",
        "dbo.users",
        "foo()",
        "src/x.rs:12",
        "Cargo.toml",
        "a/b",
        "vendor/x-1.md",
        "x.y",
        "문서/가.md",
        "docs/",
    ] {
        assert!(code_site(yes), "{yes}");
    }
    for no in [
        "std::fs",
        "core::mem",
        "alloc::vec::Vec",
        "cargo test --locked",
        "git status",
        "quill",
        "src",
        "orchard_core",
        "https://e.com/a",
        "",
        "a::",
        "::a",
        "x\u{60}y",
        "-1",
        "foo(x)",
        "a#b",
    ] {
        assert!(!code_site(no), "{no}");
    }
}

#[test]
fn destinations_that_leave_the_repository() {
    for external in [
        "https://e.com",
        "mailto:a@b.c",
        "javascript:x",
        "//host/x.md",
        "data:text/plain,a",
    ] {
        assert!(is_external(external), "{external}");
    }
    for local in [
        "a.md",
        "#frag",
        "../a.md#f",
        "C:/a.md",
        "/abs.md",
        "docs/a:b.md",
        "문서/가.md",
    ] {
        assert!(!is_external(local), "{local}");
    }
}

#[test]
fn spans_cover_whole_delimiters_under_every_line_ending() {
    for eol in ["\n", "\r\n", "\r"] {
        let text = format!("# T{eol}{eol}See [a](b.md#x) and `src/lib.rs`.{eol}");
        assert_eq!(
            site_list(&text),
            [
                t("link", "b.md#x", "[a](b.md#x)"),
                t("code", "src/lib.rs", "\u{60}src/lib.rs\u{60}")
            ],
            "{eol:?}"
        );
        assert_eq!(
            anchor_list(&text),
            [("t".into(), false, "# T".into())],
            "{eol:?}"
        );
    }
}

#[test]
fn external_prose_fence_html_and_images_are_ignored() {
    let text = "[x](https://e.com) [m](mailto:a@b.c) <https://e.com> https://e.com/a.md www.e.com/x.md [i](//h/x.md)\n\
\n\
```\n[f](a.md) `src/x.rs`\n```\n\n    [indented](a.md)\n\n\
<a href=\"a.md\">x</a>\n\
\n\
docs/a.md and `cargo test` and `word`\n\
\n\
![img](a.png) ![alt [l](b.md)](c.png)\n";
    assert_eq!(site_list(text), []);
}

#[test]
fn link_forms() {
    let text = "[a](<my doc.md> \"t\") [b][r] [c][] [![i](p.png)](t.md) [e](a&amp;b.md) [m](a%20b.md) [s](#same) [d](C:/a.md)\n\
\n\
[r]: x.md\n[c]: y.md#h\n\n문서 [링크](문서/가.md)\n";
    let got = site_list(text);
    let want = [
        t("link", "my doc.md", "[a](<my doc.md> \"t\")"),
        t("link", "x.md", "[b][r]"),
        t("link", "y.md#h", "[c][]"),
        t("link", "t.md", "[![i](p.png)](t.md)"),
        t("link", "a&b.md", "[e](a&amp;b.md)"),
        t("link", "a%20b.md", "[m](a%20b.md)"),
        t("link", "#same", "[s](#same)"),
        t("link", "C:/a.md", "[d](C:/a.md)"),
        t("link", "문서/가.md", "[링크](문서/가.md)"),
    ];
    assert_eq!(got, want);
}

#[test]
fn containers_tables_and_footnotes() {
    let text = "> - [a](x.md)\n> - `y/z.md`\n\n| h |\n|---|\n| [t](t.md) `u/v.rs` |\n\nText[^1].\n\n[^1]: See [f](f.md).\n\n\
1. one\n   - [n](n.md)\n\n- [ ] task [k](k.md)\n";
    assert_eq!(
        site_list(text),
        [
            t("link", "x.md", "[a](x.md)"),
            t("code", "y/z.md", "\u{60}y/z.md\u{60}"),
            t("link", "t.md", "[t](t.md)"),
            t("code", "u/v.rs", "\u{60}u/v.rs\u{60}"),
            t("link", "f.md", "[f](f.md)"),
            t("link", "n.md", "[n](n.md)"),
            t("link", "k.md", "[k](k.md)"),
        ]
    );
}

#[test]
fn inline_code_with_longer_delimiters() {
    let text = "`` a/b.md `` and ```x::y``` and `c/d`\n";
    assert_eq!(
        site_list(text),
        [
            t("code", "a/b.md", "\u{60}\u{60} a/b.md \u{60}\u{60}"),
            t("code", "x::y", "\u{60}\u{60}\u{60}x::y\u{60}\u{60}\u{60}"),
            t("code", "c/d", "\u{60}c/d\u{60}"),
        ]
    );
}

#[test]
fn explicit_anchors() {
    let text = "<a name=\"Foo\"></a>\n\n<a id='x1'></a> text <A NAME=Up>t</A>\n\n<a name=\"solo\">\n\n\
<div id=\"d\"></div>\n\n<!-- <a name=\"c\"></a> -->\n\n<abbr id=\"x\">y</abbr> <a href=\"h\">l</a> <a name=\"\">e</a>\n\n\
<div>\n<a id=\"in-block\"></a>\n</div>\n";
    let got = anchor_list(text);
    let want = [
        ("foo", "<a name=\"Foo\"></a>"),
        ("x1", "<a id='x1'></a>"),
        ("up", "<A NAME=Up>t</A>"),
        ("solo", "<a name=\"solo\">"),
        ("in-block", "<a id=\"in-block\"></a>"),
    ]
    .map(|(a, raw)| (a.to_owned(), true, raw.to_owned()));
    assert_eq!(got, want);
}

#[test]
fn explicit_anchor_inside_a_heading() {
    let text = "# T <a name=\"in\"></a>\n";
    let got = anchor_list(text);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.contains(&("in".to_owned(), true, "<a name=\"in\"></a>".to_owned())));
    assert!(
        got.iter()
            .any(|(_, explicit, raw)| !explicit && raw == "# T <a name=\"in\"></a>")
    );
}

#[test]
fn headings_take_their_text_and_span_from_the_source() {
    let text = "Line one\nline two\n===\n\n> ## Q *e* \u{60}c\u{60} [l](u.md) ![i](p.png)\n\n## T ##\n\n[x]: y.md\n";
    let (_, anchors) = facts(text);
    let got: Vec<(&str, Option<&str>, &str)> = anchors
        .iter()
        .map(|a| (a.anchor.as_str(), a.text.as_deref(), cut(text, a.span)))
        .collect();
    assert_eq!(
        got[0],
        (
            "line-oneline-two",
            Some("Line one line two"),
            "Line one\nline two\n==="
        )
    );
    assert_eq!(got[1].0, "q-e-c-l-");
    assert_eq!(got[1].1, Some("Q e c l "));
    assert!(got[1].2.starts_with("## Q"));
    assert_eq!((got[2].0, got[2].1), ("t", Some("T")));
    assert!(got[2].2.starts_with("## T"));
}

#[test]
fn front_matter_is_no_heading() {
    let text = "---\ntitle: x\n---\n# H\n[a](b.md)\n";
    assert_eq!(
        anchor_list(text),
        [("h".to_owned(), false, "# H".to_owned())]
    );
    assert_eq!(site_list(text), [t("link", "b.md", "[a](b.md)")]);
}

/// NUL, a BOM, tabs, wide characters and absurd nesting: spans hold exactly the bytes they name, or there is no site.
#[test]
fn awkward_text_keeps_exact_spans() {
    let code = |raw: &str| t("code", raw.trim_matches('\u{60}'), raw);
    assert_eq!(
        site_list("a\0b [x](y.md) \u{60}p/q.rs\u{60}\n"),
        [t("link", "y.md", "[x](y.md)"), code("\u{60}p/q.rs\u{60}")]
    );
    assert_eq!(
        site_list("\0[x](y.md)\n\0\0 \u{60}p/q.rs\u{60}\n"),
        [t("link", "y.md", "[x](y.md)"), code("\u{60}p/q.rs\u{60}")]
    );
    let bom = "\u{FEFF}# H\n[a](b.md)\n";
    assert_eq!(site_list(bom), [t("link", "b.md", "[a](b.md)")]);
    assert_eq!(
        anchor_list(bom),
        [("h".to_owned(), false, "# H".to_owned())]
    );
    // indented by a tab: an indented code block, not a link
    assert_eq!(
        site_list("\t[a](b.md)\n\t\t\u{60}c/d.md\u{60} [e](f.md)\n"),
        []
    );
    let wide = "문서 한글 \u{1F680} [a](b.md) \u{60}e/f.rs\u{60}\r\n\r\n# 끝\r\n";
    assert_eq!(
        site_list(wide),
        [t("link", "b.md", "[a](b.md)"), code("\u{60}e/f.rs\u{60}")]
    );
    assert_eq!(
        anchor_list(wide),
        [("끝".to_owned(), false, "# 끝".to_owned())]
    );
    // nesting past comrak's bound or very deep emphasis neither fails nor loses the link
    let nested = format!("{}[a](b.md)\n", "> ".repeat(500));
    assert_eq!(facts(&nested).0.len(), 1);
    let deep = format!("{}x{}\n[a](b.md)\n", "*a ".repeat(2000), "*".repeat(2000));
    assert_eq!(facts(&deep).0.len(), 1);
    assert_eq!(facts(""), (vec![], vec![]));
    assert_eq!(facts("\n\n\n"), (vec![], vec![]));
}

#[test]
fn extraction_is_a_pure_function_of_the_text() {
    let text = files()
        .into_values()
        .find(|t| t.contains("]("))
        .expect("a document with a link");
    assert_eq!(extract(&text).unwrap(), extract(&text).unwrap());
}

// ---- HTML blocks: only real anchor tags count -------------------------------------------------------------------

fn explicit_only(text: &str) -> Vec<(String, String)> {
    anchor_list(text)
        .into_iter()
        .filter(|(_, explicit, _)| *explicit)
        .map(|(a, _, raw)| (a, raw))
        .collect()
}

fn pair(a: &str, raw: &str) -> (String, String) {
    (a.to_owned(), raw.to_owned())
}

#[test]
fn html_block_comment_hides_anchor() {
    let text = "<div>\n<!-- <a name=\"hidden\"></a> -->\n<a name=\"shown\"></a>\n</div>\n";
    assert_eq!(
        explicit_only(text),
        [pair("shown", "<a name=\"shown\"></a>")]
    );
}

#[test]
fn html_block_unterminated_comment_hides_the_rest() {
    let text = "<div>\n<!-- <a name=\"x\"></a>\n<a name=\"y\"></a>\n</div>\n";
    assert_eq!(explicit_only(text), []);
}

#[test]
fn html_block_script_and_style_hide_anchor() {
    let text = "<div>\n<script>var s = '<a name=\"in-script\"></a>';</script>\n<style>/* <a name=\"in-style\"></a> */</style>\n\
<a id=\"after\"></a>\n</div>\n";
    assert_eq!(explicit_only(text), [pair("after", "<a id=\"after\"></a>")]);
}

#[test]
fn html_block_quoted_attribute_hides_anchor() {
    let text = "<div title=\"<a name='in-title'></a>\">\n<img alt=\"<a id='in-alt'>\" src=\"a.png\">\n<a name=\"real\"></a>\n\
<a title=\"x>y\" name=\"quoted\"></a>\n</div>\n";
    assert_eq!(
        explicit_only(text),
        [
            pair("real", "<a name=\"real\"></a>"),
            pair("quoted", "<a title=\"x>y\" name=\"quoted\"></a>")
        ]
    );
}

#[test]
fn html_block_valid_adjacent_and_nested_anchors() {
    let text = "<div>\n<a name=\"p\"></a><a id=\"q\"></a>\n<abbr id=\"no\">x</abbr> <article id=\"no2\"></article>\n\
<A NAME=\"Up\">t</A> </a><a name=\"z\"></a>\n<a name=\"open-only\">\n</div>\n";
    assert_eq!(
        explicit_only(text),
        [
            pair("p", "<a name=\"p\"></a>"),
            pair("q", "<a id=\"q\"></a>"),
            pair("up", "<A NAME=\"Up\">t</A>"),
            pair("z", "<a name=\"z\"></a>"),
            pair("open-only", "<a name=\"open-only\">"),
        ]
    );
}

#[test]
fn html_block_tag_split_over_lines() {
    let text = "<div>\n<a\n  name=\"multi\"\n  href=\"#\"></a>\n</div>\n";
    assert_eq!(
        explicit_only(text),
        [pair("multi", "<a\n  name=\"multi\"\n  href=\"#\"></a>")]
    );
}

#[test]
fn html_inline_comment_hides_anchor() {
    let text = "text <!-- <a name=\"c\"></a> --> <a name=\"d\"></a>\n";
    assert_eq!(explicit_only(text), [pair("d", "<a name=\"d\"></a>")]);
}

// ---- explicit ids: case, empty, duplicate -----------------------------------------------------------------------

#[test]
fn explicit_name_is_lowercased_and_id_is_kept_as_written() {
    // GitHub's own rendering lowercases an authored name (golden corpus, "Echo"); no rendering of an authored
    // id with capitals is on record, so it is stored as written and a link must match it exactly
    let text =
        "<a name=\"MixedName\"></a>\n\n<a id=\"MixedId\"></a>\n\n<a name=\"X\" id=\"X\"></a>\n";
    let got: Vec<String> = explicit_only(text).into_iter().map(|(a, _)| a).collect();
    assert_eq!(got, ["mixedname", "MixedId", "x", "X"]);
}

#[test]
fn explicit_ids_empty_blank_or_with_whitespace_are_dropped_and_duplicates_kept() {
    let text = "<a name=\"\"></a> <a id=\" \"></a> <a id=\"two words\"></a> <a name=\"d\"></a>\n\n<a name=\"d\"></a>\n";
    assert_eq!(
        explicit_only(text),
        [
            pair("d", "<a name=\"d\"></a>"),
            pair("d", "<a name=\"d\"></a>")
        ]
    );
}

// ---- malformed links --------------------------------------------------------------------------------------------

#[test]
fn malformed_links_make_no_site() {
    for text in [
        "[a](b.md\n",
        "[a] (b.md)\n",
        "[a](b c.md)\n",
        "[a](<b.md)\n",
        "[a](b.md \"unterminated)\n",
        "[a](b.md\\)\n",
        "\\[a](b.md)\n",
        "[a][nodef]\n",
        "[a]()\n",
        "[a](javascript:alert(1))\n",
        "[a](https://e.com/x.md)\n",
        "[a]: b.md\n",
    ] {
        assert_eq!(site_list(text), [], "{text:?}");
    }
}

#[test]
fn unusual_but_valid_links_keep_the_decoded_destination() {
    let text = "[a]( b.md ) [](x.md) [b(1)](c(1).md) [\u{60}t\u{60}](d.md) [e](f.md#a-b \"T\") [g](<h(.md>)\n";
    assert_eq!(
        site_list(text),
        [
            t("link", "b.md", "[a]( b.md )"),
            t("link", "x.md", "[](x.md)"),
            t("link", "c(1).md", "[b(1)](c(1).md)"),
            t("link", "d.md", "[\u{60}t\u{60}](d.md)"),
            t("link", "f.md#a-b", "[e](f.md#a-b \"T\")"),
            t("link", "h(.md", "[g](<h(.md>)"),
        ]
    );
}

// ---- local names with a line suffix are not URL schemes ---------------------------------------------------------

#[test]
fn file_name_with_decimal_suffix_is_local_but_real_urls_stay_external() {
    for local in [
        "raw.txt:2",
        "a.md:007",
        "Makefile:12",
        "notes.v2.md:3",
        "C:/a.md",
        "docs/raw.txt:2",
    ] {
        assert!(!is_external(local), "{local}");
    }
    for external in [
        "tel:5551234",
        "sms:123",
        "http://x:80/",
        "https://e.com:8080/a.md",
        "mailto:a@b.c",
        "a.md:x",
        "a.md:",
        "raw.txt:2#f",
        "javascript:1",
        "http:80",
        "ab:c.md",
        "view-source:1x",
        "a.md:2x",
    ] {
        assert!(is_external(external), "{external}");
    }
}

#[test]
fn link_to_a_file_with_a_line_suffix_is_a_site() {
    let text = "[l](raw.txt:2) [m](mailto:a@b.c) [t](tel:5551234) [u](https://e.com:80/x)\n";
    assert_eq!(site_list(text), [t("link", "raw.txt:2", "[l](raw.txt:2)")]);
}

// ---- raw-text elements end only at an end tag whose name is the whole name ---------------------------------------

#[test]
fn html_block_raw_text_end_tag_is_not_matched_by_prefix() {
    // "</textareax" and "</scriptx" are text inside the element; the anchors after them are text too
    let text = "<div>\n<textarea></textareax><a id=\"phantom\"></a></textarea>\n<a id=\"after\"></a>\n\
<script>var s = '</scriptx><a id=\"phantom2\"></a>';</script>\n<a id=\"after2\"></a>\n</div>\n";
    assert_eq!(
        explicit_only(text),
        [
            pair("after", "<a id=\"after\"></a>"),
            pair("after2", "<a id=\"after2\"></a>")
        ]
    );
}

#[test]
fn html_block_raw_text_without_a_real_end_tag_swallows_the_rest() {
    for text in [
        "<div>\n<textarea></textareax><a id=\"swallowed\"></a>\n</div>\n",
        "<div>\n<script></scripts><a id=\"swallowed\"></a>\n</div>\n",
        "<div>\n<style></style2><a id=\"swallowed\"></a></styl\n</div>\n",
    ] {
        assert_eq!(explicit_only(text), [], "{text:?}");
    }
}

#[test]
fn html_block_raw_text_closes_at_valid_end_tags() {
    // an end tag may be upper case, carry whitespace or a slash before ">"
    let text = "<div>\n<textarea>x</TEXTAREA ><a id=\"c1\"></a>\n<script>y</script\t><a id=\"c2\"></a>\n\
<style>z</style/><a id=\"c3\"></a>\n<script>w</script\n><a id=\"c4\"></a>\n</div>\n";
    let ids: Vec<String> = explicit_only(text).into_iter().map(|(a, _)| a).collect();
    assert_eq!(ids, ["c1", "c2", "c3", "c4"]);
}

#[test]
fn raw_block_closers_do_not_expose_text_as_anchors() {
    for body in [
        r#"<textarea></textarea title="> <a id='fake'></a>">"#,
        r#"<div></div title="> <a id='fake'></a>">"#,
        r#"<plaintext></plaintext><a id='fake'></a>"#,
    ] {
        assert_eq!(
            explicit_only(&format!("<div>\n{body}\n</div>\n")),
            [],
            "{body}"
        );
    }
}
