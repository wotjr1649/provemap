//! 0002 S5, the Linguist data, its converter and the committed table (design S5-9 to S5-13, tests D1 to D9). This is the one
//! test binary of the step; the detector and the graph tests of the next steps are added to it.

mod common;
#[path = "detect/convert.rs"]
mod convert;

use convert::{
    CTest, HTest, Sources, convert, read_generic, read_heuristics, read_languages, translate, union,
};
use provemap_engine::confine::Root;
use provemap_engine::data_dir::{COMPONENTS, Placement, Reason, components_text_of, engine_id};
use provemap_engine::detect::{self, DETECTOR_VERSION, Kind, Switch, Test, build_regex, table};
use provemap_engine::index::{Decoded, Dispatch, Enumeration, Extractor, Indexer, decode};
use provemap_engine::rust::Rust;
use provemap_engine::store::{self, Reader, StoreError, Writer};
use provemap_engine::typescript::TypeScript;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

// ---------------------------------------------------------------- the pin (copied by hand from design S5-9)

const TAG: &str = "v9.8.1";
const COMMIT: &str = "c09135bc6c34671e03daa576b228b2f8863ab44d";
/// (file in data/linguist, upstream path, git blob, bytes, SHA-256)
const PINNED: [(&str, &str, &str, usize, &str); 4] = [
    (
        "languages.yml",
        "lib/linguist/languages.yml",
        "61664453ad1c0282b5ba7850b485f698a83e4c32",
        171_846,
        "bd94f41e98cbba24ccd0aa4349fa785a908e0a00dafdca878b14ba3d14f2b0ef",
    ),
    (
        "heuristics.yml",
        "lib/linguist/heuristics.yml",
        "6963e62522c56c5025e3395732097ad687316915",
        46_842,
        "c86dd93b15b7ce8bbe29a820711a21cbe9db2353742a495e751cc3a5c466f062",
    ),
    (
        "generic.yml",
        "lib/linguist/generic.yml",
        "51e6389843deff0a74e86762ab274038e9ae5284",
        537,
        "836f6ba2ae2e3b875dab8b00f6466e2886e176fd73eb7f19807c058fe5ecd50e",
    ),
    (
        "LICENSE",
        "LICENSE",
        "acc8e6f251b65ba4ec1fbe79d5334cb06fc3334c",
        1_056,
        "7717070c5a8c85440ff2312930bb30dd19002ab5bc235c9800042767f6f5242f",
    ),
];

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn data(name: &str) -> PathBuf {
    crate_dir().join("data/linguist").join(name)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn sources() -> Sources {
    Sources {
        tag: TAG.into(),
        commit: COMMIT.into(),
        languages: read(&data("languages.yml")),
        heuristics: read(&data("heuristics.yml")),
        generic: read(&data("generic.yml")),
        ids: fs::read_to_string(data("ids.json")).unwrap_or_default(),
    }
}

/// SHA-256 (FIPS 180-4); the constants are derived from the primes, and the known answers below pin it.
fn sha256(data: &[u8]) -> String {
    let primes: Vec<u32> = (2u32..)
        .filter(|n| (2..*n).take_while(|d| d * d <= *n).all(|d| n % d != 0))
        .take(64)
        .collect();
    let frac = |x: f64| (x.fract() * 4_294_967_296.0) as u32;
    let k: Vec<u32> = primes.iter().map(|&p| frac(f64::from(p).cbrt())).collect();
    let mut h: Vec<u32> = primes[..8]
        .iter()
        .map(|&p| frac(f64::from(p).sqrt()))
        .collect();
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend(((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, c) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]];
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for (a, b) in h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[test]
fn sha256_known_answers() {
    assert_eq!(
        sha256(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let two_blocks = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(
        sha256(two_blocks),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

/// The value of 'key = "..."' or 'key = n' in a PIN.toml block.
fn pin_value(block: &str, key: &str) -> String {
    block
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(" = "))
        .unwrap_or_else(|| panic!("PIN.toml has no {key}"))
        .trim_matches('"')
        .to_string()
}

// ---------------------------------------------------------------- D1

#[test]
fn vendored_files_match_the_pin() {
    let pin = read(&data("PIN.toml"));
    let (head, files) = pin
        .split_once("[[file]]")
        .expect("PIN.toml has no [[file]]");
    assert_eq!(pin_value(head, "tag"), TAG);
    assert_eq!(pin_value(head, "commit"), COMMIT);
    let blocks: Vec<&str> = files.split("[[file]]").collect();
    assert_eq!(blocks.len(), PINNED.len());
    for (&(name, upstream, blob, bytes, digest), block) in PINNED.iter().zip(blocks) {
        let content = fs::read(data(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(content.len(), bytes, "{name}: bytes");
        assert_eq!(sha256(&content), digest, "{name}: SHA-256");
        assert!(
            content.is_ascii() && !content.contains(&b'\r') && content.ends_with(b"\n"),
            "{name}: LF, ASCII, final newline"
        );
        assert_eq!(pin_value(block, "vendored"), name);
        assert_eq!(pin_value(block, "path"), upstream);
        assert_eq!(pin_value(block, "blob"), blob);
        assert_eq!(pin_value(block, "bytes"), bytes.to_string());
        assert_eq!(pin_value(block, "sha256"), digest);
    }
}

// ---------------------------------------------------------------- D2

const MINI: &str = "---\nAlpha:\n  type: programming\n  extensions:\n  - \".a\"\n  language_id: 1\nBeta:\n  type: data\n  language_id: 2\nC#:\n  type: markup\n  language_id: 3\n";

fn mini() -> Vec<convert::LangRow> {
    read_languages("languages.yml", MINI).expect("mini languages")
}

fn heur(body: &str) -> convert::R<convert::Heuristics> {
    read_heuristics(
        "heuristics.yml",
        &format!("---\ndisambiguations:\n{body}"),
        &mini(),
    )
}

#[test]
fn reader_shapes() {
    // rules and list items at the key's column (two spaces), then two columns further
    let a = heur("- extensions: ['.A', '.b']\n  rules:\n  - language: Alpha\n    pattern:\n    - 'x'\n    - 'y'\n  - language: Beta\n").unwrap();
    assert_eq!(a.groups[0].exts, [".a", ".b"], "extensions are lowercased");
    assert_eq!(
        a.groups[0].rules[0].test,
        HTest::Pat(vec!["x".into(), "y".into()])
    );
    assert_eq!(a.groups[0].rules[1].test, HTest::Always);
    let b = heur("- extensions: ['.a']\n  rules:\n    - language: Alpha\n      pattern:\n        - 'x'\n    - language: Beta\n      and:\n        - pattern: 'p'\n        - negative_pattern: 'n'\n").unwrap();
    assert_eq!(b.groups[0].rules[0].test, HTest::Pat(vec!["x".into()]));
    assert_eq!(
        b.groups[0].rules[1].test,
        HTest::And(vec![
            HTest::Pat(vec!["p".into()]),
            HTest::Neg(vec!["n".into()])
        ])
    );
    // '#' in plain names and in quoted patterns, '' inside single quotes, a quoted language, a flow list of names, comments in lists
    let c = heur("- extensions: ['.a']\n  rules:\n  - language: C#\n    pattern: 'a#b ''q'' \\d'\n  - language: \"Alpha\"\n    pattern:\n    # a comment between the key and its items\n    - 'z'\n  - language: [Alpha, Beta]\n").unwrap();
    assert_eq!(c.groups[0].rules[0].langs, [2]);
    assert_eq!(
        c.groups[0].rules[0].test,
        HTest::Pat(vec!["a#b 'q' \\d".into()])
    );
    assert_eq!(c.groups[0].rules[2].langs, [0, 1]);
    // the two-key rule of the data (MiniYAML's): the pattern alone decides, the sibling is reported
    let d = heur("- extensions: ['.a']\n  rules:\n  - language: Alpha\n    pattern: 'p'\n    negative_pattern: 'n'\n").unwrap();
    assert_eq!(d.groups[0].rules[0].test, HTest::Pat(vec!["p".into()]));
    assert_eq!(d.ignored.len(), 1);
    assert_eq!(
        (d.ignored[0].key.as_str(), d.ignored[0].decided_by.as_str()),
        ("negative_pattern", "pattern")
    );
    // 'and' beats 'pattern'; the same precedence inside an 'and' item
    let e = heur("- extensions: ['.a']\n  rules:\n  - language: Alpha\n    pattern: 'p'\n    and:\n    - negative_pattern: 'n'\n      pattern: 'q'\n").unwrap();
    assert_eq!(
        e.groups[0].rules[0].test,
        HTest::And(vec![HTest::Pat(vec!["q".into()])])
    );
    let keys: Vec<(&str, &str)> = e
        .ignored
        .iter()
        .map(|i| (i.key.as_str(), i.decided_by.as_str()))
        .collect();
    assert_eq!(
        keys,
        [("and[0].negative_pattern", "pattern"), ("pattern", "and")]
    );
    // named patterns: a scalar and a list, inlined where used
    let f = read_heuristics(
        "heuristics.yml",
        "---\ndisambiguations:\n- extensions: ['.a']\n  rules:\n  - language: Alpha\n    named_pattern: one\n  - language: Beta\n    named_pattern: many\nnamed_patterns:\n  one: 'o'\n  many:\n  - 'm1'\n  - m2\n",
        &mini(),
    )
    .unwrap();
    assert_eq!(f.groups[0].rules[0].test, HTest::Pat(vec!["o".into()]));
    assert_eq!(
        f.groups[0].rules[1].test,
        HTest::Pat(vec!["m1".into(), "m2".into()])
    );
    assert_eq!((f.pattern_strings, f.named_strings), (3, 3));
    assert_eq!(
        read_generic("generic.yml", "---\nextensions:\n- \".1\"\n- \".sol\"\n").unwrap(),
        [".1", ".sol"]
    );
}

#[test]
fn reader_rejects_malformed_input_naming_file_line_and_text() {
    let lang = |body: &str| read_languages("languages.yml", &format!("---\n{body}")).unwrap_err();
    let rule = |body: &str| heur(body).unwrap_err();
    let cases: Vec<(convert::ReadError, usize, &str, &str)> = vec![
        (
            lang("Alpha:\n  type: programming\n  language_id: 1\n  colour: \"x\"\n"),
            5,
            "  colour: \"x\"",
            "unknown key",
        ),
        (
            lang("Alpha:\n\ttype: programming\n"),
            3,
            "\ttype: programming",
            "tab",
        ),
        (
            lang("Alpha:\n  type: programming\n  language_id: 1\n  extensions: ['.a']\n"),
            5,
            "  extensions: ['.a']",
            "block list",
        ),
        (
            lang("Alpha:\n  type: programming\n  language_id: 1\n  color: \"a\\x\"\n"),
            5,
            "  color: \"a\\x\"",
            "backslash",
        ),
        (
            lang("Alpha:\n  type: programming\n  language_id: 1\n  color: \"abc\n"),
            5,
            "  color: \"abc",
            "unclosed double quote",
        ),
        (
            lang("Alpha:\n  type: programming\n  language_id: 1\n  aliases:\n  - 'x'\n"),
            6,
            "  - 'x'",
            "plain or double-quoted",
        ),
        (
            lang("Alpha:\n  type: programming\n  language_id: 1\n  extensions:\n  - \"a\"\n"),
            6,
            "  - \"a\"",
            "start with '.'",
        ),
        (
            lang(
                "Alpha:\n  type: programming\n  language_id: 1\nAlpha:\n  type: data\n  language_id: 2\n",
            ),
            5,
            "Alpha:",
            "duplicate key",
        ),
        (
            lang(
                "Alpha:\n  type: programming\n  language_id: 1\nBeta:\n  type: data\n  language_id: 1\n",
            ),
            7,
            "  language_id: 1",
            "duplicate language_id",
        ),
        (
            lang("Alpha:\n  type: weird\n  language_id: 1\n"),
            3,
            "  type: weird",
            "unknown type",
        ),
        (
            rule("- extensions: ['.a']\n  pattern: 'x'\n  rules:\n  - language: Alpha\n"),
            4,
            "  pattern: 'x'",
            "unknown key",
        ),
        (
            rule("- extensions: ['.a']\n  rules:\n  - language: Alpha\n    pattern: 'x\n"),
            6,
            "    pattern: 'x",
            "unclosed single quote",
        ),
        (
            rule("- extensions: ['.a']\n  rules:\n  - language: Alpha\n    named_pattern: nope\n"),
            6,
            "    named_pattern: nope",
            "not defined",
        ),
        (
            rule("- extensions: ['.a']\n  rules:\n  - language: Nowhere\n"),
            5,
            "  - language: Nowhere",
            "not in languages.yml",
        ),
        (
            rule("- extensions: ['a']\n  rules:\n  - language: Alpha\n"),
            3,
            "- extensions: ['a']",
            "start with '.'",
        ),
        (
            rule("- extensions: ['.a']\n  rules:\n  - language: Alpha\n    colour: 'x'\n"),
            6,
            "    colour: 'x'",
            "unknown key",
        ),
        (
            rule(
                "- extensions: ['.a']\n  rules:\n  - language: Alpha\n    and:\n    - and:\n      - pattern: 'x'\n",
            ),
            7,
            "    - and:",
            "unknown key",
        ),
        (
            rule("- extensions: ['.a']\n  rules:\n  - language: ['Alpha']\n"),
            5,
            "  - language: ['Alpha']",
            "plain",
        ),
    ];
    for (err, line, text, why) in cases {
        let ctx = format!("{err}");
        assert_eq!(err.line, line, "{ctx}");
        assert_eq!(err.text, text, "{ctx}");
        assert!(err.why.contains(why), "{ctx}: wanted {why:?}");
        assert!(
            err.file == "languages.yml" || err.file == "heuristics.yml",
            "{ctx}"
        );
    }
}

// ---------------------------------------------------------------- the independent scan (D3, D9): no code shared with convert.rs

mod crude {
    use std::collections::BTreeMap;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Et {
        Always,
        Pat(String),
        Neg(String),
        And(Vec<Et>),
    }

    /// The languages and the test of one rule.
    pub type Rule = (Vec<String>, Et);

    #[derive(Clone, Debug, PartialEq, Eq, Default)]
    pub struct Snap {
        pub langs: Vec<String>,
        pub ext: BTreeMap<String, Vec<String>>,
        pub files: BTreeMap<String, Vec<String>>,
        pub interps: BTreeMap<String, Vec<String>>,
        pub generic: Vec<String>,
        pub groups: Vec<(Vec<String>, Vec<Rule>)>,
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    pub struct Counts {
        pub languages: usize,
        pub ext_entries: usize,
        pub ext_distinct: usize,
        pub file_entries: usize,
        pub file_distinct: usize,
        pub interp_entries: usize,
        pub interp_distinct: usize,
        pub generic: usize,
        pub groups: usize,
        pub group_exts: usize,
        pub rules: usize,
        pub always: usize,
        pub pattern_strings: usize,
        pub named_strings: usize,
        pub named: usize,
        pub multi_ext: usize,
        pub multi_interp: usize,
        pub multi_file: usize,
    }

    pub fn unq(s: &str) -> String {
        let s = s.trim();
        if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
            s[1..s.len() - 1].replace("''", "'")
        } else if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
            s[1..s.len() - 1].to_string()
        } else {
            s.to_string()
        }
    }

    /// Ruby -> Rust pattern as the design states it: prefix (?m), flag m -> s inside inline flag groups (no escape tracking).
    pub fn xlate(raw: &str) -> String {
        let (mut out, mut i) = (String::from("(?m)"), 0);
        while i < raw.len() {
            if raw[i..].starts_with("(?") {
                let flags: String = raw[i + 2..]
                    .chars()
                    .take_while(|c| "imx-".contains(*c))
                    .collect();
                let after = raw[i + 2 + flags.len()..].chars().next();
                if !flags.is_empty() && matches!(after, Some(')' | ':')) {
                    out += &format!("(?{}", flags.replace('m', "s"));
                    i += 2 + flags.len();
                    continue;
                }
            }
            let c = raw[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
        out
    }

    pub fn union(raws: &[String]) -> String {
        if raws.len() == 1 {
            xlate(&raws[0])
        } else {
            raws.iter()
                .map(|r| format!("(?:{})", xlate(r)))
                .collect::<Vec<_>>()
                .join("|")
        }
    }

    fn push(m: &mut BTreeMap<String, Vec<String>>, key: String, lang: &str) {
        let v = m.entry(key).or_default();
        if !v.iter().any(|l| l == lang) {
            v.push(lang.to_string());
        }
    }

    struct CRule {
        langs: Vec<String>,
        keys: Vec<(String, Vec<String>)>,
        and_items: Vec<(String, Vec<String>)>,
    }

    fn et_of(r: &CRule, named: &BTreeMap<String, Vec<String>>) -> Et {
        let one = |k: &str, v: &[String]| match k {
            "pattern" => Et::Pat(union(v)),
            "negative_pattern" => Et::Neg(union(v)),
            _ => Et::Pat(union(&named[&v[0]])),
        };
        let first = |items: &[(String, Vec<String>)]| {
            ["pattern", "negative_pattern", "named_pattern"]
                .iter()
                .find_map(|k| items.iter().find(|(n, _)| n == k))
                .map(|(n, v)| one(n, v))
        };
        if r.keys.iter().any(|(k, _)| k == "and") {
            // each item of an 'and' is a map; the items of the data hold one key (or a pattern with a negative pattern as separate items)
            return Et::And(r.and_items.iter().map(|(k, v)| one(k, v)).collect());
        }
        first(&r.keys).unwrap_or(Et::Always)
    }

    pub fn scan(languages: &str, heuristics: &str, generic: &str) -> (Snap, Counts) {
        let mut s = Snap::default();
        let mut c = Counts::default();
        let mut key: Option<usize> = None;
        for line in languages.lines() {
            let t = line.trim_start();
            if t.is_empty() || t.starts_with('#') || line == "---" {
                continue;
            }
            if !line.starts_with(' ') {
                s.langs.push(line.strip_suffix(':').unwrap().to_string());
                key = None;
            } else if let Some(item) = line.strip_prefix("  - ") {
                let (item, lang) = (unq(item), s.langs.last().unwrap().clone());
                match key {
                    Some(0) => {
                        c.ext_entries += 1;
                        push(&mut s.ext, item.to_ascii_lowercase(), &lang);
                    }
                    Some(1) => {
                        c.file_entries += 1;
                        push(&mut s.files, item, &lang);
                    }
                    Some(2) => {
                        c.interp_entries += 1;
                        push(&mut s.interps, item, &lang);
                    }
                    _ => {}
                }
            } else {
                key = match t {
                    "extensions:" => Some(0),
                    "filenames:" => Some(1),
                    "interpreters:" => Some(2),
                    _ => None,
                };
            }
        }
        s.generic = generic
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(unq)
            .collect();
        s.generic.sort();

        let mut named: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut rules: Vec<(usize, CRule)> = Vec::new(); // (group, rule)
        let (mut in_named, mut cur_named, mut rule_col, mut cur_key, mut in_and) =
            (false, String::new(), 0, false, false);
        for line in heuristics.lines() {
            let t = line.trim_start();
            if t.is_empty() || t.starts_with('#') || line == "---" {
                continue;
            }
            let indent = line.len() - t.len();
            if line == "named_patterns:" {
                in_named = true;
            } else if in_named {
                if let Some(item) = t.strip_prefix("- ") {
                    named.get_mut(&cur_named).unwrap().push(unq(item));
                } else {
                    let (name, val) = t.split_once(':').unwrap();
                    cur_named = name.to_string();
                    named.insert(
                        cur_named.clone(),
                        if val.trim().is_empty() {
                            vec![]
                        } else {
                            vec![unq(val)]
                        },
                    );
                }
            } else if indent == 0 && t.starts_with("- extensions:") {
                let exts: Vec<String> = t
                    .split('\'')
                    .skip(1)
                    .step_by(2)
                    .map(str::to_ascii_lowercase)
                    .collect();
                s.groups.push((exts, vec![]));
                (cur_key, in_and) = (false, false);
            } else if t == "rules:" || t == "disambiguations:" {
            } else if let Some(v) = t.strip_prefix("- language:") {
                let v = v.trim();
                let langs = match v.strip_prefix('[') {
                    Some(inner) => inner
                        .trim_end_matches(']')
                        .split(", ")
                        .map(str::to_string)
                        .collect(),
                    None => vec![unq(v)],
                };
                rule_col = indent + 2;
                rules.push((
                    s.groups.len() - 1,
                    CRule {
                        langs,
                        keys: vec![],
                        and_items: vec![],
                    },
                ));
                (cur_key, in_and) = (false, false);
            } else if indent == rule_col && !t.starts_with("- ") {
                let (k, v) = t.split_once(':').unwrap();
                in_and = k == "and";
                cur_key = true;
                rules.last_mut().unwrap().1.keys.push((
                    k.to_string(),
                    if v.trim().is_empty() {
                        vec![]
                    } else {
                        vec![unq(v)]
                    },
                ));
            } else if let Some(item) = t.strip_prefix("- ") {
                let r = &mut rules.last_mut().unwrap().1;
                if in_and {
                    let (k, v) = item.split_once(':').unwrap();
                    r.and_items.push((k.to_string(), vec![unq(v)]));
                } else if cur_key {
                    r.keys.last_mut().unwrap().1.push(unq(item));
                }
            }
        }
        for (g, r) in &rules {
            c.rules += 1;
            c.always += usize::from(r.keys.is_empty());
            let strings = |items: &[(String, Vec<String>)]| {
                items
                    .iter()
                    .filter(|(k, _)| k.ends_with("pattern") && k != "named_pattern")
                    .map(|(_, v)| v.len())
                    .sum::<usize>()
            };
            c.pattern_strings += strings(&r.keys) + strings(&r.and_items);
            let et = et_of(r, &named);
            s.groups[*g].1.push((r.langs.clone(), et));
        }
        c.named = named.len();
        c.named_strings = named.values().map(Vec::len).sum();
        c.pattern_strings += c.named_strings;
        c.languages = s.langs.len();
        c.ext_distinct = s.ext.len();
        c.file_distinct = s.files.len();
        c.interp_distinct = s.interps.len();
        c.generic = s.generic.len();
        c.groups = s.groups.len();
        c.group_exts = s.groups.iter().map(|g| g.0.len()).sum();
        c.multi_ext = s.ext.values().filter(|v| v.len() > 1).count();
        c.multi_interp = s.interps.values().filter(|v| v.len() > 1).count();
        c.multi_file = s.files.values().filter(|v| v.len() > 1).count();
        (s, c)
    }
}

// ---------------------------------------------------------------- D3

fn expected_counts() -> crude::Counts {
    crude::Counts {
        languages: 869,
        ext_entries: 1791,
        ext_distinct: 1520,
        file_entries: 443,
        file_distinct: 439,
        interp_entries: 177,
        interp_distinct: 169,
        generic: 25,
        groups: 152,
        group_exts: 178,
        rules: 356,
        always: 44,
        pattern_strings: 456,
        named_strings: 79,
        named: 25,
        multi_ext: 181,
        multi_interp: 8,
        multi_file: 4,
    }
}

#[test]
fn counts_equal_an_independent_scan() {
    let src = sources();
    let (_, crude) = crude::scan(&src.languages, &src.heuristics, &src.generic);
    assert_eq!(
        crude,
        expected_counts(),
        "the crude scan against the constants written from the design"
    );
    let c = convert(&src).unwrap_or_else(|e| panic!("{e}"));
    let s = &c.stats;
    let reader = crude::Counts {
        languages: s.languages,
        ext_entries: s.extension_entries,
        ext_distinct: s.extensions,
        file_entries: s.filename_entries,
        file_distinct: s.filenames,
        interp_entries: s.interpreter_entries,
        interp_distinct: s.interpreters,
        generic: s.generic,
        groups: s.groups,
        group_exts: s.group_extensions,
        rules: s.rules,
        always: s.always_rules,
        pattern_strings: s.pattern_strings,
        named_strings: s.named_strings,
        named: s.named_patterns,
        multi_ext: s.multi_extensions,
        multi_interp: s.multi_interpreters,
        multi_file: s.multi_filenames,
    };
    assert_eq!(
        reader,
        expected_counts(),
        "the reader against the constants"
    );
}

// ---------------------------------------------------------------- D4

fn bless() -> bool {
    let on = std::env::var_os("PROVEMAP_BLESS_DETECT").is_some_and(|v| v == "1");
    assert!(
        !(on && std::env::var_os("CI").is_some()),
        "PROVEMAP_BLESS_DETECT=1 is refused when CI is set"
    );
    on
}

#[test]
fn table_equals_conversion() {
    let src = sources();
    let c = convert(&src).unwrap_or_else(|e| panic!("{e}"));
    let table_path = crate_dir().join("src/detect/table.rs");
    let outputs = [
        (table_path, &c.table_rs),
        (data("ambiguity.md"), &c.ambiguity_md),
        (data("ids.json"), &c.ids_json),
    ];
    if bless() {
        for (path, text) in outputs {
            fs::write(path, text).unwrap();
        }
        return;
    }
    for (path, text) in &outputs {
        let have = read(path);
        assert!(
            have == **text,
            "{} differs from the conversion; run with PROVEMAP_BLESS_DETECT=1 and review the diff",
            path.display()
        );
    }
    // not vacuous: with one extension moved to another language the output differs
    let (from, to) = ("  - \".rs.in\"\n", "  - \".zig\"\n");
    assert_eq!(src.languages.matches(from).count(), 1);
    assert_eq!(src.languages.matches(to).count(), 1);
    let moved = Sources {
        languages: src
            .languages
            .replacen(from, "", 1)
            .replacen(to, &format!("{to}{from}"), 1),
        ..sources()
    };
    let m = convert(&moved).unwrap_or_else(|e| panic!("{e}"));
    assert_ne!(m.table_rs, c.table_rs);
    assert_ne!(m.table_rs, read(&crate_dir().join("src/detect/table.rs")));
}

// ---------------------------------------------------------------- D5

#[test]
fn every_pattern_compiles_and_uncompiled_is_the_expected_list() {
    let t = Instant::now();
    assert_eq!(table::PATTERNS.len(), 298, "pooled patterns");
    for (i, p) in table::PATTERNS.iter().enumerate() {
        build_regex(p).unwrap_or_else(|e| panic!("PATTERNS[{i}] {p:?}: {e}"));
    }
    // every raw pattern string of the source, ignored siblings and named definitions included, compiles (S5-10)
    let real = convert(&sources()).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(real.raw_checked, real.stats.pattern_strings);
    assert_eq!(real.raw_checked, 456);
    assert_eq!(real.raw_uncompiled, []);
    let expected: &[(&str, usize, &str)] = &[];
    let have: Vec<(&str, usize, &str)> = table::UNCOMPILED
        .iter()
        .map(|u| (u.pattern, usize::from(u.rule), u.error))
        .collect();
    assert_eq!(have, expected);
    // a deliberately broken pattern is listed with its error, its rule never matches, the conversion still succeeds
    let mut src = sources();
    let good = "pattern:  '^xof 030(2|3)(?:txt|bin|tzip|bzip)\\b'";
    assert_eq!(src.heuristics.matches(good).count(), 1);
    src.heuristics = src.heuristics.replace(good, "pattern:  '(abc'");
    let c = convert(&src).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.uncompiled.len(), 1);
    assert_eq!(c.uncompiled[0].pattern, "(?m)(abc");
    assert!(!c.uncompiled[0].error.is_empty());
    let g = c
        .groups
        .iter()
        .find(|g| g.exts == c.uncompiled[0].exts)
        .unwrap();
    assert_eq!(g.rules[c.uncompiled[0].rule].test, CTest::Never);
    assert!(c.table_rs.contains("Test::Never"));
    // a broken pattern that Linguist's precedence ignores (the negative_pattern beside the deciding pattern of '.b' rule 0) does
    // not reach the table and does not change its rule, but it is reported
    let mut src = sources();
    let sibling = "    negative_pattern: '^\\s*(?:implement|include|load|ref)\\b'\n";
    assert_eq!(src.heuristics.matches(sibling).count(), 1);
    src.heuristics = src
        .heuristics
        .replace(sibling, "    negative_pattern: '(abc'\n");
    let c = convert(&src).unwrap_or_else(|e| panic!("{e}"));
    assert!(c.uncompiled.is_empty());
    assert_eq!(c.raw_checked, 456);
    assert_eq!(c.raw_uncompiled.len(), 1);
    assert_eq!(c.raw_uncompiled[0].0, "(?m)(abc");
    assert!(!c.raw_uncompiled[0].1.is_empty());
    let b = c.groups.iter().find(|g| g.exts == [".b"]).unwrap();
    assert!(matches!(b.rules[0].test, CTest::Pattern(_)));
    println!(
        "D5 took {:?} (debug build: the whole test, extra conversions included)",
        t.elapsed()
    );
}

// ---------------------------------------------------------------- D6

/// The id rules on a table (S5-11): rows are (language_id, id, name), reg the registry the table was made with, previous the
/// registry before this conversion. A language the previous registry held keeps its id, whatever its name is now; a new one gets
/// its lowercased name, or a distinct id written by hand when that name's id is already taken.
fn registry_rules(
    rows: &[(u32, String, String)],
    reg: &BTreeMap<String, String>,
    previous: &BTreeMap<String, String>,
) {
    let ids: std::collections::BTreeSet<&String> = rows.iter().map(|r| &r.1).collect();
    assert_eq!(ids.len(), rows.len(), "ids are unique");
    for (lid, id, name) in rows {
        let key = lid.to_string();
        assert_eq!(reg.get(&key), Some(id), "{name}");
        match previous.get(&key) {
            Some(old) => assert_eq!(id, old, "{name}: a registered id is frozen"),
            None => {
                let lower = name.to_ascii_lowercase();
                assert!(
                    *id == lower || previous.values().any(|v| *v == lower),
                    "{name}: a new id is the lowercased name unless that is taken"
                );
            }
        }
    }
}

fn parse_registry(text: &str) -> BTreeMap<String, String> {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("ids.json: {e}"))
}

#[test]
fn ids_survive_rename_removal_and_collision() {
    let src = sources();
    let rows = |c: &convert::Converted| -> Vec<(u32, String, String)> {
        c.langs
            .iter()
            .zip(&c.ids)
            .map(|(l, id)| (l.language_id, id.clone(), l.name.clone()))
            .collect()
    };
    // a rename keeps the old id (S5-11)
    let mut s = sources();
    assert_eq!(s.languages.matches("\nABAP:\n").count(), 1);
    s.languages = s.languages.replace("\nABAP:\n", "\nABAP Renamed:\n");
    let c = convert(&s).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.ids_json, src.ids, "a rename changes no registry entry");
    assert!(
        c.langs
            .iter()
            .zip(&c.ids)
            .any(|(l, id)| l.name == "ABAP Renamed" && id == "abap")
    );
    registry_rules(
        &rows(&c),
        &parse_registry(&c.ids_json),
        &parse_registry(&src.ids),
    );
    // a removal keeps its registry entry, so its id is never reused (guard: the converter already does this)
    let mut s = sources();
    let from = s.languages.find("\nABAP:\n").unwrap() + 1;
    let len = s.languages[from..]
        .match_indices('\n')
        .find(|(i, _)| {
            s.languages[from + i + 1..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace())
        })
        .map(|(i, _)| i + 1)
        .unwrap();
    s.languages.replace_range(from..from + len, "");
    let c = convert(&s).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.langs.len(), 868);
    assert_eq!(c.ids_json, src.ids, "a removal drops no registry entry");
    // a new language whose lowercased name collides is refused until a distinct id is written by hand
    let mut s = sources();
    s.languages
        .push_str("Abap:\n  type: programming\n  language_id: 999999999\n");
    let e = convert(&s)
        .err()
        .expect("the collision is refused")
        .to_string();
    assert!(e.contains("collides"), "{e}");
    let mut reg = parse_registry(&src.ids);
    reg.insert("999999999".into(), "abap-2".into());
    s.ids = serde_json::to_string(&reg).unwrap();
    let c = convert(&s).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        c.langs
            .iter()
            .zip(&c.ids)
            .any(|(l, id)| l.name == "Abap" && id == "abap-2")
    );
    assert_eq!(parse_registry(&c.ids_json), reg);
    registry_rules(&rows(&c), &reg, &parse_registry(&src.ids));
}

#[test]
fn ids_are_frozen_unique_and_owner_ids_exist() {
    let text = read(&data("ids.json"));
    let reg: BTreeMap<String, String> = serde_json::from_str(&text).unwrap();
    let keys: Vec<u32> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"')?.split('"').next()?.parse().ok())
        .collect();
    assert_eq!(keys.len(), reg.len());
    assert!(
        keys.windows(2).all(|w| w[0] < w[1]),
        "ids.json is sorted by language_id"
    );
    let ids: std::collections::BTreeSet<&String> = reg.values().collect();
    assert_eq!(ids.len(), reg.len(), "ids are unique");
    assert!(!ids.iter().any(|i| *i == detect::UNKNOWN));
    let rows: Vec<(u32, String, String)> = table::LANGS
        .iter()
        .map(|l| (l.language_id, l.id.to_string(), l.name.to_string()))
        .collect();
    registry_rules(&rows, &reg, &reg);
    // the committed table was generated from the committed registry: a language with an id other than its lowercased name is
    // allowed only by an entry of the registry, which the check above ties to the table
    assert_eq!(table::LANGS.len(), 869);
    for (lid, id) in [
        (327, "rust"),
        (378, "typescript"),
        (222, "markdown"),
        (918_334_941, "tsql"),
        (174, "json"),
        (183, "javascript"),
        (365, "toml"),
        (94_901_924, "tsx"),
        (303, "python"),
        (41, "c"),
        (333, "sql"),
        (407, "yaml"),
    ] {
        assert_eq!(
            reg.get(&lid.to_string()).map(String::as_str),
            Some(id),
            "language_id {lid} is frozen as {id}"
        );
    }
    for id in ["rust", "typescript"] {
        let l = table::LANGS
            .iter()
            .find(|l| l.id == id)
            .unwrap_or_else(|| panic!("{id} is not in LANGS"));
        assert_eq!(l.kind, Kind::Programming);
    }
}

// ---------------------------------------------------------------- D7

#[test]
fn data_bump_requires_a_version() {
    let hist = read(&crate_dir().join("tests/fixtures/detect/versions.txt"));
    let rows: Vec<Vec<&str>> = hist.lines().map(|l| l.split(' ').collect()).collect();
    let mut last = 0u32;
    for r in &rows {
        assert_eq!(
            r.len(),
            5,
            "<version> <languages.yml> <heuristics.yml> <generic.yml> <ids.json>"
        );
        let v: u32 = r[0].parse().unwrap();
        assert!(v > last, "versions strictly increase");
        last = v;
    }
    assert_eq!(
        last, DETECTOR_VERSION,
        "the last line is the current DETECTOR_VERSION"
    );
    let now: Vec<String> = ["languages.yml", "heuristics.yml", "generic.yml", "ids.json"]
        .iter()
        .map(|f| sha256(&fs::read(data(f)).unwrap()))
        .collect();
    assert_eq!(
        rows.last().unwrap()[1..],
        now[..],
        "a change of the data needs a new line and a new DETECTOR_VERSION"
    );
}

// ---------------------------------------------------------------- D8

fn matches(raws: &[&str], text: &[u8]) -> bool {
    let raws: Vec<String> = raws.iter().map(|s| s.to_string()).collect();
    build_regex(&union(&raws)).unwrap().is_match(text)
}

#[test]
fn translation_semantics() {
    let t = |p: &str, text: &str, want: bool| {
        assert_eq!(matches(&[p], text.as_bytes()), want, "{p:?} on {text:?}")
    };
    t("^b", "a\nb", true);
    t("a$", "a\nb", true);
    t("^a$", "xa\nb", false);
    t("\\Aa", "a\nb", true);
    t("\\Aa", "b\na", false);
    t("a\\z", "ba", true);
    t("a\\z", "a\nb", false);
    t("\\w", "\u{e9}", false);
    t("\\w", "a", true);
    t("\\bfoo\\b", "a foo b", true);
    t("\\bfoo\\b", "afoo", false);
    t("(?i)abc", "xABC", true);
    t("(?m:a.b)", "a\nb", true);
    t("a.b", "a\nb", false);
    t("(?im)a.b", "A\nB", true);
    t("(?-mix:a.b)", "a\nb", false);
    t("[(?m)]x", "(x", true);
    assert_eq!(translate("(?m:a)"), "(?m)(?s:a)");
    assert_eq!(translate("\\(?m)"), "(?m)\\(?m)");
    // a list is the union of its elements, each with its own flags
    assert_eq!(union(&["x".into(), "y".into()]), "(?:(?m)x)|(?:(?m)y)");
    assert!(matches(&["x", "y"], b"..y"));
    assert!(!matches(&["x", "y"], b"..z"));
    assert!(
        matches(&["(?i)x", "y"], b"X") && !matches(&["(?i)x", "y"], b"Y"),
        "a flag stays inside its element"
    );
    // a named pattern used twice is inlined twice (and shares one pool entry)
    let src = Sources {
        tag: TAG.into(),
        commit: COMMIT.into(),
        languages: MINI.into(),
        heuristics: "---\ndisambiguations:\n- extensions: ['.a']\n  rules:\n  - language: Alpha\n    named_pattern: n\n  - language: Beta\n    named_pattern: n\n  - language: C#\n    negative_pattern: z\nnamed_patterns:\n  n: '^q'\n".into(),
        generic: "---\nextensions:\n- \".1\"\n".into(),
        ids: String::new(),
    };
    let c = convert(&src).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.patterns, ["(?m)^q", "(?m)z"]);
    let tests: Vec<&CTest> = c.groups[0].rules.iter().map(|r| &r.test).collect();
    assert_eq!(
        tests,
        [
            &CTest::Pattern(0),
            &CTest::Pattern(0),
            &CTest::NotPattern(1)
        ]
    );
    assert!(c.table_rs.contains("Test::NotPattern(1)"));
}

// ---------------------------------------------------------------- D9

fn names(v: &[u16]) -> Vec<String> {
    v.iter()
        .map(|&i| table::LANGS[usize::from(i)].name.to_string())
        .collect()
}

fn et(t: &Test) -> crude::Et {
    match t {
        Test::Never => panic!("Test::Never in the committed table"),
        Test::Always => crude::Et::Always,
        Test::Pattern(i) => crude::Et::Pat(table::PATTERNS[usize::from(*i)].to_string()),
        Test::NotPattern(i) => crude::Et::Neg(table::PATTERNS[usize::from(*i)].to_string()),
        Test::And(p) => crude::Et::And(p.iter().map(et).collect()),
    }
}

fn table_snap() -> crude::Snap {
    let map = |t: &[(&str, &[u16])]| {
        t.iter()
            .map(|(k, v)| (k.to_string(), names(v)))
            .collect::<BTreeMap<_, _>>()
    };
    crude::Snap {
        langs: table::LANGS.iter().map(|l| l.name.to_string()).collect(),
        ext: map(table::EXTENSIONS),
        files: map(table::FILENAMES),
        interps: map(table::INTERPRETERS),
        generic: table::GENERIC.iter().map(|s| s.to_string()).collect(),
        groups: table::GROUPS
            .iter()
            .map(|g| {
                (
                    g.exts.iter().map(|s| s.to_string()).collect(),
                    g.rules
                        .iter()
                        .map(|r| (names(r.langs), et(&r.test)))
                        .collect(),
                )
            })
            .collect(),
    }
}

/// The first difference between the committed table and the scan, in both directions (whole-map equality), or None.
fn first_difference(table: &crude::Snap, scan: &crude::Snap) -> Option<String> {
    fn maps(
        what: &str,
        a: &BTreeMap<String, Vec<String>>,
        b: &BTreeMap<String, Vec<String>>,
    ) -> Option<String> {
        a.iter()
            .find_map(|(k, v)| {
                (b.get(k) != Some(v))
                    .then(|| format!("{what} {k:?}: table {v:?}, data {:?}", b.get(k)))
            })
            .or_else(|| {
                b.keys()
                    .find(|k| !a.contains_key(*k))
                    .map(|k| format!("{what} {k:?} is in the data and not in the table"))
            })
    }
    (table.langs != scan.langs)
        .then(|| "languages".to_string())
        .or_else(|| maps("extension", &table.ext, &scan.ext))
        .or_else(|| maps("file name", &table.files, &scan.files))
        .or_else(|| maps("interpreter", &table.interps, &scan.interps))
        .or_else(|| (table.generic != scan.generic).then(|| "generic list".to_string()))
        .or_else(|| {
            (table.groups.len() != scan.groups.len()).then(|| "number of groups".to_string())
        })
        .or_else(|| {
            table
                .groups
                .iter()
                .zip(&scan.groups)
                .enumerate()
                .find_map(|(i, (a, b))| {
                    (a.0 != b.0)
                        .then(|| format!("group {i}: extensions {:?} against {:?}", a.0, b.0))
                        .or_else(|| {
                            (a.1.len() != b.1.len())
                                .then(|| format!("group {i}: rule count"))
                                .or_else(|| {
                                    a.1.iter().zip(&b.1).enumerate().find_map(|(j, (x, y))| {
                                        (x != y).then(|| {
                                            format!("group {i} rule {j}: {x:?} against {y:?}")
                                        })
                                    })
                                })
                        })
                })
        })
}

#[test]
fn table_rows_equal_the_independent_scan() {
    let src = sources();
    let (scan, _) = crude::scan(&src.languages, &src.heuristics, &src.generic);
    let table = table_snap();
    assert_eq!(first_difference(&table, &scan), None);
    assert_eq!(table.ext.len(), 1520);
    assert_eq!(table.files.len(), 439);
    assert_eq!(table.interps.len(), 169);
    assert_eq!(table.generic.len(), 25);
    assert_eq!(table.groups.len(), 152);
    assert_eq!(table.groups.iter().map(|g| g.1.len()).sum::<usize>(), 356);

    // each mutation of a copy of the table must be caught by the comparison itself
    let caught = |what: &str, m: crude::Snap| {
        assert!(
            first_difference(&m, &scan).is_some(),
            "mutation not caught: {what}"
        )
    };
    let mut m = table.clone();
    let (g, r) = m
        .groups
        .iter()
        .enumerate()
        .find_map(|(g, grp)| {
            (1..grp.1.len())
                .find(|&r| grp.1[r].0 != grp.1[0].0)
                .map(|r| (g, r))
        })
        .expect("a group with two different candidates");
    m.groups[g].1[r].0 = m.groups[g].1[0].0.clone();
    caught("a rule retargeted to another language of the same group", m);
    let mut m = table.clone();
    m.groups
        .iter_mut()
        .find(|g| g.1.len() > 1)
        .unwrap()
        .1
        .remove(0);
    caught("an omitted rule", m);
    let mut m = table.clone();
    m.ext.values_mut().find(|v| v.len() > 1).unwrap().swap(0, 1);
    caught("two swapped candidates of one extension", m);
    let mut m = table.clone();
    m.groups[0].0.pop();
    caught("a dropped extension of a group", m);
    let mut m = table.clone();
    m.files
        .insert("Added-file-name".into(), vec!["Rust".into()]);
    caught("an added file-name row", m);
}

// ================================================================ PR 2: the detector (design S5-2, tests T1 to T7b)
//
// The expectations are in tests/fixtures/detect/manifest.json and ambiguous.json, written by hand from Linguist's data and
// the design; nothing in them is generated from the table or the detector. The bytes of every entry are built in memory
// (a Windows tree cannot hold a name such as `x.`), the detector being a pure function of path and text.

/// The closed list of rule tags (T2): what an entry or case exercises.
const TAGS: [&str; 38] = [
    "absent",
    "ext-ambiguous",
    "ext-dotfile",
    "ext-generic",
    "ext-lower-fold",
    "ext-multi-dot",
    "ext-none",
    "ext-single",
    "ext-unknown",
    "filename",
    "filename-ambiguous",
    "filename-case",
    "gate-path",
    "gate-result",
    "head-bound",
    "heur-and",
    "heur-default",
    "heur-list",
    "heur-named",
    "heur-negative",
    "heur-nomatch",
    "heur-pattern",
    "heur-sibling-ignored",
    "heur-two-language",
    "shebang-ambiguous",
    "shebang-beats-ext",
    "shebang-env",
    "shebang-env-S",
    "shebang-env-assign",
    "shebang-env-i",
    "shebang-ext-fallback",
    "shebang-ext-narrow",
    "shebang-line-2",
    "shebang-none",
    "shebang-osascript-l",
    "shebang-plain",
    "shebang-unsupported-option",
    "shebang-version-strip",
];

struct Case {
    id: String,
    path: String,
    bytes: Vec<u8>,
    expect: String,
    rule: String,
    forms: BTreeMap<String, String>,
    absent: Option<String>,
    language: Option<String>,
    tier: Option<u64>,
}

fn fixture(name: &str) -> serde_json::Value {
    let text = read(&crate_dir().join("tests/fixtures/detect").join(name));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn lf_to_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + bytes.len() / 16);
    for &b in bytes {
        if b == b'\n' && out.last() != Some(&b'\r') {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

fn utf16(bytes: &[u8], le: bool) -> Vec<u8> {
    let text = std::str::from_utf8(bytes).expect("a UTF-16 form needs UTF-8 text");
    let mut out = if le {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for u in text.encode_utf16() {
        out.extend(if le { u.to_le_bytes() } else { u.to_be_bytes() });
    }
    out
}

/// The byte spec of format 2: text, hex, repeat, crlf (every LF so far becomes CRLF), utf16 (the UTF-8 so far, with a BOM).
fn build(parts: &serde_json::Value, at: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for part in parts
        .as_array()
        .unwrap_or_else(|| panic!("{at}: bytes is not a list"))
    {
        if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
            out.extend(t.as_bytes());
        } else if let Some(h) = part.get("hex").and_then(|v| v.as_str()) {
            assert!(h.len() % 2 == 0, "{at}: odd hex");
            for i in (0..h.len()).step_by(2) {
                out.push(
                    u8::from_str_radix(&h[i..i + 2], 16)
                        .unwrap_or_else(|_| panic!("{at}: bad hex {h}")),
                );
            }
        } else if let Some(r) = part.get("repeat") {
            let t = r["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{at}: repeat without text"));
            let n = r["count"]
                .as_u64()
                .unwrap_or_else(|| panic!("{at}: repeat without count"))
                as usize;
            out.extend(t.repeat(n).as_bytes());
        } else if part.get("crlf").and_then(|v| v.as_bool()) == Some(true) {
            out = lf_to_crlf(&out);
        } else if let Some(e) = part.get("utf16").and_then(|v| v.as_str()) {
            out = utf16(&out, e == "le");
        } else {
            panic!("{at}: unknown byte part {part}");
        }
    }
    out
}

fn case_of(v: &serde_json::Value, at: &str, expect_key: &str) -> Case {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let need = |k: &str| s(k).unwrap_or_else(|| panic!("{at}: no {k}"));
    Case {
        id: format!("{at} {}", need("path")),
        path: need("path"),
        bytes: build(&v["bytes"], at),
        expect: need(expect_key),
        rule: need("rule"),
        forms: v
            .get("forms")
            .and_then(|f| f.as_object())
            .map(|o| {
                o.iter()
                    .map(|(k, x)| (k.clone(), x.as_str().expect("a form value").to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        absent: s("absent"),
        language: s("language"),
        tier: v.get("tier").and_then(|x| x.as_u64()),
    }
}

fn check_header(v: &serde_json::Value, name: &str) {
    assert_eq!(v["format"], 2, "{name}: format");
    assert_eq!(v["linguist"], TAG, "{name}: linguist tag");
    assert_eq!(v["head_bytes"], detect::HEAD_BYTES, "{name}: head_bytes");
}

fn manifest() -> Vec<Case> {
    let v = fixture("manifest.json");
    check_header(&v, "manifest.json");
    v["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .enumerate()
        .map(|(i, e)| case_of(e, &format!("manifest[{i}]"), "detected"))
        .collect()
}

fn ambiguous() -> Vec<Case> {
    let v = fixture("ambiguous.json");
    check_header(&v, "ambiguous.json");
    let mut out = Vec::new();
    for g in v["groups"].as_array().expect("groups") {
        for (i, c) in g["cases"].as_array().expect("cases").iter().enumerate() {
            out.push(case_of(
                c,
                &format!("ambiguous {}[{i}]", g["group"].as_str().expect("group")),
                "expect",
            ));
        }
    }
    out
}

fn text_of(bytes: &[u8]) -> String {
    match decode(bytes) {
        Decoded::Text { text, .. } => text,
        Decoded::Unsupported => panic!("the bytes are not a supported text"),
    }
}

fn full_dispatch() -> Dispatch {
    Dispatch::new(vec![Box::new(Rust), Box::new(TypeScript::default())])
}

/// The members the manifest's tiers are read against: the two tier-2 languages and the Tier 1 ones (Go, Java, Python; Tier 1 contract, B1):
/// a Python path is owned by it, and a Python label without an owner (a shebang without an extension) shows its tier by label only.
fn manifest_dispatch() -> Dispatch {
    Dispatch::new(vec![
        Box::new(Rust),
        Box::new(TypeScript::default()),
        Box::new(provemap_engine::tier1::go::extractor()),
        Box::new(provemap_engine::tier1::java::extractor()),
        Box::new(provemap_engine::tier1::javascript::extractor()),
        Box::new(provemap_engine::tier1::python::extractor()),
    ])
}

/// The tier of a language id in a dispatch: its member's, or 0.
fn tier_in(d: &Dispatch, language: &str) -> u8 {
    d.members()
        .iter()
        .find(|m| m.name() == language)
        .map_or(0, |m| m.tier())
}

fn lang_ids() -> Vec<&'static str> {
    table::LANGS.iter().map(|l| l.id).collect()
}

/// T1: the detector's answer for every hand-written entry and ambiguous case, and the assigned language and tier under the
/// full Rust + TypeScript dispatch.
#[test]
fn manifest_detected_languages() {
    let d = manifest_dispatch();
    let mut bad = Vec::new();
    let mut n = 0;
    for c in manifest()
        .iter()
        .chain(ambiguous().iter())
        .filter(|c| c.absent.is_none())
    {
        n += 1;
        let got = detect::detect(&c.path, &text_of(&c.bytes));
        if got != c.expect {
            bad.push(format!(
                "{}: detect says {got}, expected {}",
                c.id, c.expect
            ));
        }
        if let (Some(language), Some(tier)) = (&c.language, c.tier) {
            let want = d.owner(&c.path).unwrap_or(c.expect.as_str());
            let want_tier = u64::from(tier_in(&d, want));
            if (language.as_str(), tier) != (want, want_tier) {
                bad.push(format!(
                    "{}: manifest says {language}/{tier}, the dispatch gives {want}/{want_tier}",
                    c.id
                ));
            }
        }
    }
    assert!(n > 150, "only {n} cases");
    assert!(
        bad.is_empty(),
        "{} of {n} cases differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// T2: the manifest is well formed and covers the rules. (guard: it never calls the detector, so the stub passes it)
#[test]
fn manifest_is_well_formed_and_covers_the_rules() {
    let ids = lang_ids();
    let entries = manifest();
    let v = fixture("manifest.json");
    for (i, c) in entries.iter().enumerate() {
        assert!(
            ids.contains(&c.expect.as_str()) || c.expect == detect::UNKNOWN,
            "{}: unknown language id {}",
            c.id,
            c.expect
        );
        let language = c.language.as_deref().expect("every entry has a language");
        assert!(
            ids.contains(&language) || language == detect::UNKNOWN,
            "{}: language {language}",
            c.id
        );
        assert!(matches!(c.tier, Some(0..=2)), "{}: tier", c.id);
        assert!(
            TAGS.contains(&c.rule.as_str()),
            "{}: rule tag {} is not in the closed list",
            c.id,
            c.rule
        );
        assert!(
            !v["entries"][i]["why"].as_str().unwrap_or("").is_empty(),
            "{}: no why",
            c.id
        );
        assert_eq!(
            c.absent.is_some(),
            c.rule == "absent",
            "{}: absent needs the rule tag absent and a reason",
            c.id
        );
        if let Some(reason) = &c.absent {
            assert!(!reason.is_empty(), "{}: empty absent reason", c.id);
        }
    }
    for w in entries.windows(2) {
        assert!(
            w[0].path < w[1].path,
            "not sorted: {} then {}",
            w[0].path,
            w[1].path
        );
    }
    let mut folded: Vec<String> = entries
        .iter()
        .map(|c| c.path.to_ascii_lowercase())
        .collect();
    folded.sort();
    folded.dedup();
    assert_eq!(
        folded.len(),
        entries.len(),
        "two paths equal under ASCII case folding"
    );
    // every strategy and mechanism has an entry
    let has = |tag: &str| entries.iter().any(|c| c.rule == tag);
    for tag in [
        "filename",
        "filename-case",
        "shebang-plain",
        "shebang-env",
        "shebang-env-S",
        "shebang-env-i",
        "shebang-env-assign",
        "shebang-unsupported-option",
        "shebang-version-strip",
        "shebang-osascript-l",
        "shebang-none",
        "shebang-line-2",
        "shebang-ext-fallback",
        "shebang-ext-narrow",
        "shebang-beats-ext",
        "shebang-ambiguous",
        "ext-lower-fold",
        "ext-multi-dot",
        "ext-dotfile",
        "ext-generic",
        "ext-single",
        "ext-unknown",
        "ext-none",
        "heur-pattern",
        "heur-and",
        "heur-default",
        "heur-nomatch",
        "heur-sibling-ignored",
        "gate-path",
        "gate-result",
        "head-bound",
        "absent",
    ] {
        assert!(has(tag), "no manifest entry with the rule tag {tag}");
    }
    let amb = ambiguous();
    for c in &amb {
        assert!(
            ids.contains(&c.expect.as_str()) || c.expect == detect::UNKNOWN,
            "{}: id {}",
            c.id,
            c.expect
        );
        assert!(
            TAGS.contains(&c.rule.as_str()),
            "{}: rule tag {}",
            c.id,
            c.rule
        );
    }
    for tag in [
        "heur-named",
        "heur-list",
        "heur-negative",
        "heur-two-language",
        "heur-nomatch",
        "heur-and",
        "heur-default",
    ] {
        assert!(
            amb.iter().any(|c| c.rule == tag),
            "no ambiguous case with the rule tag {tag}"
        );
    }
    for g in fixture("ambiguous.json")["groups"]
        .as_array()
        .expect("groups")
    {
        let ext = g["group"].as_str().expect("group");
        assert!(
            table::GROUPS.iter().any(|t| t.exts.contains(&ext)),
            "{ext} is no group extension of the data"
        );
    }
    // the four kinds, and three languages by their characteristic content
    for kind in [Kind::Programming, Kind::Data, Kind::Markup, Kind::Prose] {
        assert!(
            entries.iter().any(|c| table::LANGS
                .iter()
                .any(|l| l.id == c.expect && l.kind == kind)),
            "no entry of kind {kind:?}"
        );
    }
    for (path, want) in [("a.py", "python"), ("a.go", "go"), ("Program.cs", "c#")] {
        assert!(
            entries.iter().any(|c| c.path == path && c.expect == want),
            "no entry {path} -> {want}"
        );
    }
    // every owner extension, at the root and nested
    for name in [
        "a.rs",
        "a.ts",
        "a.mts",
        "a.cts",
        "a.tsx",
        "a.js",
        "a.jsx",
        "a.mjs",
        "a.cjs",
        "a.json",
        "package.json",
        "Cargo.toml",
        ".gitignore",
    ] {
        assert!(
            entries.iter().any(|c| c.path == name),
            "no root entry {name}"
        );
        assert!(
            entries.iter().any(|c| c.path == format!("sub/dir/{name}")),
            "no nested entry {name}"
        );
    }
    assert!(
        entries.iter().any(|c| !c.path.is_ascii()),
        "no non-ASCII path"
    );
}

/// What a detection of one row of the vendored data may answer (T2b), derived without the committed table from the crude scan.
enum Expect {
    Exact(String),
    Unknown,
    OneOf(Vec<String>),
}

fn expected(snap: &crude::Snap, langs: &[String], path: &str, by_name: bool) -> Expect {
    let lname = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let group = snap
        .groups
        .iter()
        .find(|(exts, _)| exts.iter().any(|e| lname.ends_with(e.as_str())))
        .map(|(_, r)| r);
    let generic = snap.generic.iter().any(|g| lname.ends_with(g.as_str()));
    match (by_name, langs.len(), group) {
        (true, 1, _) => Expect::Exact(langs[0].clone()),
        (false, 1, None) if !generic => Expect::Exact(langs[0].clone()),
        (false, _, None) => Expect::Unknown,
        (true, _, None) => Expect::OneOf(langs.to_vec()),
        (_, _, group) => {
            let mut set: Vec<String> = if generic && !by_name {
                Vec::new()
            } else {
                langs.to_vec()
            };
            for (names, _) in group.into_iter().flatten() {
                set.extend(names.iter().cloned());
            }
            Expect::OneOf(set)
        }
    }
}

/// T2b: a bounded smoke test over every extension, file name and interpreter of the vendored data, with an empty head and a
/// permissive outcome. It fails a detector that ignores a table section; it is not evidence of fidelity (D9 is).
#[test]
fn table_smoke_over_every_row() {
    let (snap, _) = crude::scan(
        &read(&data("languages.yml")),
        &read(&data("heuristics.yml")),
        &read(&data("generic.yml")),
    );
    let id_of = |name: &str| {
        table::LANGS
            .iter()
            .find(|l| l.name == name)
            .unwrap_or_else(|| panic!("no language {name}"))
            .id
    };
    // the result gate: rust and typescript only for the spelling their owner claims
    let gated = |id: &'static str, path: &str| match id {
        "rust" if !path.ends_with(".rs") => detect::UNKNOWN,
        "typescript" if ![".ts", ".mts", ".cts"].iter().any(|e| path.ends_with(e)) => {
            detect::UNKNOWN
        }
        _ => id,
    };
    let mut rows: Vec<(String, String, &Vec<String>, bool, &str)> = Vec::new();
    for (ext, langs) in &snap.ext {
        rows.push((format!("x{ext}"), String::new(), langs, false, "extension"));
    }
    for (name, langs) in &snap.files {
        rows.push((name.clone(), String::new(), langs, true, "file name"));
    }
    for (name, langs) in &snap.interps {
        rows.push((
            "x".to_string(),
            format!("#!/usr/bin/env {name}\n"),
            langs,
            false,
            "interpreter",
        ));
    }
    let mut bad = Vec::new();
    for (path, text, langs, by_name, what) in &rows {
        let got = detect::detect(path, text);
        let ok = match expected(&snap, langs, path, *by_name) {
            Expect::Exact(n) => got == gated(id_of(&n), path),
            Expect::Unknown => got == detect::UNKNOWN,
            Expect::OneOf(set) => got == detect::UNKNOWN || set.iter().any(|n| id_of(n) == got),
        };
        if !ok {
            bad.push(format!(
                "{what} {path:?} {text:?}: detect says {got}, row {langs:?}"
            ));
        }
    }
    assert!(rows.len() >= 2000, "only {} detections", rows.len());
    assert!(
        bad.is_empty(),
        "{} of {} detections differ:\n{}",
        bad.len(),
        rows.len(),
        bad.join("\n")
    );
}

/// T3: only the first HEAD_BYTES bytes are read, cut at a char boundary.
#[test]
fn head_is_bounded() {
    let marker = |pad: usize| format!("{}class A\n", "\n".repeat(pad)); // "class A" ends at byte pad + 7
    assert_eq!(
        detect::detect("x.h", &marker(4088)),
        "c++",
        "marker ends at byte 4095"
    );
    assert_eq!(
        detect::detect("x.h", &marker(4089)),
        "c++",
        "marker ends at byte 4096"
    );
    assert_eq!(
        detect::detect("x.h", &marker(4090)),
        "c",
        "marker ends at byte 4097"
    );
    // a 3-byte char straddles byte 4096: the head is the 4094 bytes before it
    let t = format!("class A\n{}€€€", "x".repeat(4094 - 8));
    assert!(!t.is_char_boundary(4096) && t.is_char_boundary(4094));
    assert_eq!(detect::detect("x.h", &t), "c++");
    assert_eq!(detect::detect("x.h", &t), detect::detect("x.h", &t[..4094]));
    // 10 MiB: the answer is that of the first 4096 bytes, however late the marker lies
    let big = format!("{}std::string s;\n", "x".repeat(10 << 20));
    assert_eq!(detect::detect("x.h", &big), "c");
    assert_eq!(
        detect::detect("x.h", &big),
        detect::detect("x.h", &big[..4096])
    );
    assert_eq!(
        detect::detect_with("x.h", &big, Some(Switch::HeadBound)),
        "c++",
        "the switch reads the whole text"
    );
}

/// T4: spelling and case.
#[test]
fn spelling_and_case() {
    let tsx = "export const a = <div/>;\n";
    let qt = "<TS version=\"2.1\">\n";
    let xml = "<?xml version=\"1.0\"?>\n";
    let cases: [(&str, &str, &str); 34] = [
        ("Mixed.Py", "print(1)\n", "python"),
        ("UPPER.PY", "print(1)\n", "python"),
        ("Makefile", "all:\n", "makefile"),
        ("MAKEFILE", "all:\n", "unknown"),
        ("Dockerfile", "FROM x\n", "dockerfile"),
        ("dockerfile", "FROM x\n", "unknown"),
        ("CASE.RS", "fn main() {}\n", "unknown"),
        ("A.TS", "export const a = 1;\n", "unknown"),
        ("x.rs.in", "fn main() {}\n", "unknown"),
        ("a.d.ts", "declare const a: number;\n", "typescript"),
        ("a.test.py", "print(1)\n", "python"),
        ("noext", "x\n", "unknown"),
        (".hidden", "x\n", "unknown"),
        (".gitignore", "target\n", "ignore list"),
        ("x.ſh", "echo\n", "unknown"),
        ("x.ｐｙ", "print(1)\n", "unknown"),
        ("x.", "x\n", "unknown"),
        ("Cargo.toml", "[package]\n", "toml"),
        ("sub/Cargo.toml", "[package]\n", "toml"),
        ("A.TSX", tsx, "unknown"),
        ("A.TS", qt, "unknown"),
        ("X.RS", xml, "unknown"),
        ("A.RS", "#!/bin/sh\n", "unknown"),
        ("a.Mts", "export {};\n", "unknown"),
        ("b.CTS", "export {};\n", "unknown"),
        ("x.tsx", tsx, "tsx"),
        ("x.ts", qt, "xml"),
        ("x.rs", xml, "xml"),
        ("x.mts", "export {};\n", "typescript"),
        ("x.cts", "export {};\n", "typescript"),
        ("README.MD", "# Title\n", "markdown"),
        ("d/A.RS", "fn main() {}\n", "unknown"),
        ("x.Tsx", tsx, "unknown"),
        ("x.rS", "fn main() {}\n", "unknown"),
    ];
    let bad: Vec<String> = cases
        .iter()
        .filter_map(|(p, t, want)| {
            let got = detect::detect(p, t);
            (got != *want).then(|| format!("{p:?}: detect says {got}, expected {want}"))
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

const HEADS: [&str; 9] = [
    "",
    "fn main() {}\n",
    "export const a = 1;\n",
    "export const a = <div/>;\n",
    "<?xml version=\"1.0\"?>\n",
    "<TS version=\"2.1\">\n",
    "#!/bin/sh\n",
    "#!/usr/bin/env node\n",
    "#!/usr/bin/env rust-script\n",
];

/// Every case variant of ".rs", ".ts", ".mts", ".cts" and ".tsx" except the exact lowercase one.
fn tier2_case_variants() -> Vec<String> {
    let mut out = Vec::new();
    for ext in [".rs", ".ts", ".mts", ".cts", ".tsx"] {
        let letters = &ext[1..];
        for mask in 1..(1u32 << letters.len()) {
            let v: String = letters
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    if mask >> i & 1 == 1 {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect();
            out.push(format!(".{v}"));
        }
    }
    out
}

/// T5: the detector never claims a partition the full dispatch does not own, and the five spellings in another case are
/// unknown whatever the head says. (guard: the stub answers unknown everywhere and passes it)
#[test]
fn detector_agrees_with_owners() {
    let d = full_dispatch();
    let variants = tier2_case_variants();
    assert_eq!(variants.len(), 3 + 3 + 7 + 7 + 7);
    let mut paths: Vec<String> = manifest().into_iter().map(|c| c.path).collect();
    for v in &variants {
        paths.push(format!("a{v}"));
        paths.push(format!("d/a{v}"));
    }
    let mut bad = Vec::new();
    for p in &paths {
        for h in HEADS {
            let got = detect::detect(p, h);
            if (got == "rust" || got == "typescript") && d.owner(p) != Some(got) {
                bad.push(format!(
                    "{p:?} with {h:?}: detect says {got}, the dispatch owner is {:?}",
                    d.owner(p)
                ));
            }
        }
    }
    for v in &variants {
        for p in [format!("a{v}"), format!("d/a{v}")] {
            for h in HEADS {
                let got = detect::detect(&p, h);
                if got != detect::UNKNOWN {
                    bad.push(format!(
                        "{p:?} with {h:?}: detect says {got}, expected unknown"
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// T6: each rule switch makes at least one manifest entry fail, and the named witnesses fail.
#[test]
fn rule_switches_each_fail_a_manifest_entry() {
    let entries: Vec<Case> = manifest()
        .into_iter()
        .filter(|c| c.absent.is_none())
        .collect();
    let texts: Vec<String> = entries.iter().map(|c| text_of(&c.bytes)).collect();
    let failing = |off: Option<Switch>| -> Vec<&str> {
        entries
            .iter()
            .zip(&texts)
            .filter(|(c, t)| detect::detect_with(&c.path, t, off) != c.expect)
            .map(|(c, _)| c.path.as_str())
            .collect()
    };
    assert_eq!(
        failing(None),
        Vec::<&str>::new(),
        "with no rule off every entry holds"
    );
    let witnesses: [(Switch, &[&str]); 8] = [
        (Switch::Filename, &["d1/Makefile"]),
        (Switch::Shebang, &["run-env", "run-env-s", "run-plain"]),
        (Switch::Extension, &["a.py", "a.go"]),
        (Switch::Generic, &["b.target"]),
        (Switch::Heuristics, &["bound/ends-4095.h"]),
        (
            Switch::HeadBound,
            &["bound/ends-4097.h", "bound/shebang-4097"],
        ),
        (Switch::PathGate, &["Big.TSX", "Decl.RS"]),
        (Switch::ResultGate, &["x.rs.in"]),
    ];
    for (sw, names) in witnesses {
        let f = failing(Some(sw));
        assert!(!f.is_empty(), "{sw:?} off changes no entry");
        for w in names {
            assert!(
                f.contains(w),
                "{sw:?} off does not fail its witness {w}: {f:?}"
            );
        }
    }
}

/// T7: the text forms: CRLF, UTF-8 BOM, UTF-16 LE and BE with BOM, through index::decode, and unsupported input.
#[test]
fn text_forms() {
    let mut bad = Vec::new();
    let mut n = 0;
    for c in manifest()
        .iter()
        .chain(ambiguous().iter())
        .filter(|c| c.absent.is_none())
    {
        let content =
            c.rule.starts_with("heur-") || c.rule.starts_with("shebang-") || c.rule == "head-bound";
        if !content {
            continue;
        }
        let plain = std::str::from_utf8(&c.bytes)
            .expect("UTF-8 entry")
            .replace("\r\n", "\n");
        let forms: [(&str, Vec<u8>); 4] = [
            ("crlf", lf_to_crlf(plain.as_bytes())),
            ("bom", [&[0xEF, 0xBB, 0xBF][..], plain.as_bytes()].concat()),
            ("utf16le", utf16(plain.as_bytes(), true)),
            ("utf16be", utf16(plain.as_bytes(), false)),
        ];
        for (name, bytes) in forms {
            n += 1;
            let want = c.forms.get(name).map_or(c.expect.as_str(), |s| s.as_str());
            let got = detect::detect(&c.path, &text_of(&bytes));
            if got != want {
                bad.push(format!(
                    "{} as {name}: detect says {got}, expected {want}",
                    c.id
                ));
            }
        }
    }
    assert!(n > 200, "only {n} forms");
    assert!(
        bad.is_empty(),
        "{} forms differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
    // an unsupported encoding has an empty head: the path alone decides
    for bytes in [
        &[0xC3u8, 0x28][..],
        &[0xFF, 0xFE, 0x41][..],
        &[0xFE, 0xFF, 0xD8, 0x00][..],
    ] {
        assert!(
            matches!(decode(bytes), Decoded::Unsupported),
            "{bytes:?} should be unsupported"
        );
    }
    assert_eq!(detect::detect("a.h", ""), "c");
    assert_eq!(detect::detect("a.md", ""), "markdown");
    assert_eq!(detect::detect("a.cs", ""), "unknown");
}

/// T7b: the lexical contract of the shebang line (design S5-2 rule 2), by hand.
#[test]
fn shebang_lexical_contract() {
    let cases: [(&str, &str, &str); 31] = [
        ("a", "#!/usr/bin/env python3.11\nx = 1\n", "python"),
        ("a", "#! /usr/bin/env  bash\n", "shell"),
        ("a", "#!/usr/bin/env\tbash\n", "shell"),
        ("a", "#!/usr/bin/env -S python3 -u\n", "python"),
        ("a", "#!/usr/bin/env -i FOO=1 bash\n", "shell"),
        ("a", "#!/usr/bin/env -u NAME python\n", "unknown"),
        ("a", "#!/usr/bin/env -S\"python3 -u\"\n", "unknown"),
        ("a", "#!/usr/bin/env --chdir=d python\n", "unknown"),
        ("a", "#!/usr/bin/env FOO=1\n", "unknown"),
        ("a", "#!/usr/bin/env\n", "unknown"),
        ("a", "#!\n", "unknown"),
        ("a", "#!C:\\Python\\python.exe\n", "unknown"),
        ("a", "#!/bin/nodejs\n", "javascript"),
        ("a", "#!/usr/bin/env node\n", "unknown"),
        ("run.pl", "#!/usr/bin/perl\nprint 1;\n", "perl"),
        ("a", "#!/usr/bin/env rust-script\n", "unknown"),
        ("a", "echo\n#!/bin/sh\n", "unknown"),
        ("a", " #!/bin/sh\n", "unknown"),
        ("a", "#!/bin/sh\r\necho\r\n", "shell"),
        ("run.txt", "#!/bin/sh\n", "shell"),
        ("스크립트", "#!/usr/bin/env python3\n", "python"),
        ("a", "#!/usr/bin/osascript -l JavaScript\n", "unknown"),
        ("a", "#!/usr/bin/osascript\n", "applescript"),
        // review 210 F1: the one trailing version is removed before the osascript language-option exception
        ("run", "#!/usr/bin/osascript.1 -l JavaScript\n", "unknown"),
        (
            "run",
            "#!/usr/bin/env -S osascript.1 -lJavaScript\r\n",
            "unknown",
        ),
        ("run.py", "#!/usr/bin/osascript.1 -l JavaScript\n", "python"),
        ("a", "#!/usr/bin/osascript.1\n", "applescript"),
        ("a", "#!/usr/bin/python3.\n", "unknown"),
        ("a", "#!/usr/bin/PYTHON3\n", "unknown"),
        ("a.py", "#!/bin/true\nprint(1)\n", "python"),
        // the shebang precedes the extension and the result gate only constrains rust and typescript
        ("x.rs", "#!/bin/sh\n", "shell"),
    ];
    let bad: Vec<String> = cases
        .iter()
        .filter_map(|(p, t, want)| {
            let got = detect::detect(p, t);
            (got != *want).then(|| format!("{p:?} with {t:?}: detect says {got}, expected {want}"))
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ================================================================ PR 3: the assigned language in the graph (design S5-1 to S5-5, tests T8 to T16, T20a, T22)
//
// The manifest tree is indexed under the full Rust + TypeScript Dispatch. Every expectation of a label is written by hand
// (the manifest's `language` values, and the operation tables below); none is derived from the stored graph.

/// An extractor with a chosen tier, delegating everything else to the one it wraps (a test-local tier-1 member).
struct Tiered<E>(E, u8);

impl<E: Extractor> Extractor for Tiered<E> {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn tier(&self) -> u8 {
        self.1
    }
    fn owner(&self, path: &str) -> Option<&'static str> {
        self.0.owner(path)
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        self.0.language(path)
    }
    fn extract(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> provemap_engine::index::Extraction {
        self.0.extract(language, path, text)
    }
    fn reset_resolution_cache(&self) {
        self.0.reset_resolution_cache()
    }
    fn resolve(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        self.0.resolve(conn, site)
    }
    fn resolve_in(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
        foreign: &provemap_engine::index::Foreign,
    ) -> store::Result<provemap_engine::model::Edge> {
        self.0.resolve_in(conn, site, foreign)
    }
    fn importers(
        &self,
        conn: &rusqlite::Connection,
        changed: &[provemap_engine::index::SymbolChange],
        files: &[String],
    ) -> store::Result<provemap_engine::index::Reach> {
        self.0.importers(conn, changed, files)
    }
    fn resolution_input(&self, path: &str) -> bool {
        self.0.resolution_input(path)
    }
    fn walk_input(&self, path: &str) -> bool {
        self.0.walk_input(path)
    }
    fn packages(
        &self,
        root: &provemap_engine::confine::Root,
        rel: &str,
        hidden: provemap_engine::discover::Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        self.0.packages(root, rel, hidden)
    }
    fn ancestor_packages(&self) -> bool {
        self.0.ancestor_packages()
    }
    fn path_dependents(
        &self,
        conn: &rusqlite::Connection,
        changed: &[provemap_engine::index::SymbolChange],
        files: &[String],
    ) -> store::Result<provemap_engine::index::Reach> {
        self.0.path_dependents(conn, changed, files)
    }
}

/// Windows cannot hold a name whose component ends in a dot or a space ("x." becomes "x"): such an entry is covered by T1 and T4.
fn writable(c: &Case) -> bool {
    !c.path
        .split('/')
        .any(|p| p.ends_with('.') || p.ends_with(' '))
}

/// The manifest tree on disk. A nested repository is a directory with its own .git.
fn write_manifest_tree(root: &Path, entries: &[Case]) {
    for c in entries.iter().filter(|c| writable(c)) {
        common::put(root, &c.path, &c.bytes);
    }
    common::put(
        root,
        "nested-repository/.git/HEAD",
        "ref: refs/heads/main\n",
    );
}

/// What the stored map of the manifest tree must be: the manifest's assigned language of every admitted, writable entry.
fn expected_labels(entries: &[Case]) -> BTreeMap<String, String> {
    entries
        .iter()
        .filter(|c| c.absent.is_none() && writable(c))
        .map(|c| (c.path.clone(), c.language.clone().expect("a language")))
        .collect()
}

fn stored_labels(data: &Path) -> BTreeMap<String, String> {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            let mut stmt = c.prepare("SELECT path, language FROM files ORDER BY path")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            let mut out = BTreeMap::new();
            for row in rows {
                let (path, language) = row?;
                out.insert(path, language.unwrap_or_else(|| "NULL".into()));
            }
            Ok(out)
        })
        .unwrap()
        .value
}

fn label_counts(data: &Path) -> BTreeMap<String, i64> {
    let mut counts = BTreeMap::new();
    for l in stored_labels(data).values() {
        *counts.entry(l.clone()).or_insert(0) += 1;
    }
    counts
}

/// The per-file label assertion: the stored (path, language) map equals the expected one; the message names each path and both labels.
fn check_labels(data: &Path, expected: &BTreeMap<String, String>) -> Result<(), String> {
    let stored = stored_labels(data);
    let mut bad = Vec::new();
    for (p, want) in expected {
        match stored.get(p) {
            Some(have) if have == want => {}
            Some(have) => bad.push(format!("{p}: stored {have}, expected {want}")),
            None => bad.push(format!("{p}: no row, expected {want}")),
        }
    }
    for (p, have) in &stored {
        if !expected.contains_key(p) {
            bad.push(format!("{p}: stored {have}, expected no row"));
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!("{} labels differ:\n{}", bad.len(), bad.join("\n")))
    }
}

fn pair_indexer(root: &Path, data: &Path) -> Indexer<Dispatch> {
    common::indexer_with(root, data, full_dispatch())
}

fn partitions_text(data: &Path) -> Option<String> {
    Reader::open(data)
        .unwrap()
        .read(|c| {
            Ok(
                c.query_row("SELECT value FROM meta WHERE key = 'partitions'", [], |r| {
                    r.get::<_, String>(0)
                })
                .ok(),
            )
        })
        .unwrap()
        .value
}

/// T8: the stored (path, language) map of the manifest tree equals the manifest's, tiers equal the partition set's.
#[test]
fn every_file_has_the_expected_language() {
    let entries = manifest();
    let base = common::tmp("s5_t8");
    let (root, data) = (base.join("root"), base.join("data"));
    write_manifest_tree(&root, &entries);
    let mut ix = common::indexer_with(&root, &data, manifest_dispatch());
    ix.sweep().unwrap();
    drop(ix);
    if let Err(e) = check_labels(&data, &expected_labels(&entries)) {
        panic!("{e}");
    }
    let schema: String = Reader::open(&data)
        .unwrap()
        .read(|c| {
            Ok(c.query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'files'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value;
    assert!(schema.contains("language TEXT NOT NULL"), "{schema}");
    // the tier of every entry's language is the partition set's, or 0
    let partitions: serde_json::Value =
        serde_json::from_str(&partitions_text(&data).expect("meta.partitions"))
            .expect("a JSON object");
    for c in entries.iter().filter(|c| c.absent.is_none() && writable(c)) {
        let language = c.language.as_deref().unwrap();
        let tier = partitions
            .get(language)
            .and_then(|t| t.as_u64())
            .unwrap_or(0);
        assert_eq!(Some(tier), c.tier, "{}: tier of {language}", c.path);
    }
}

/// T9: a tier-0 file has a label and no facts: no symbol, site, anchor or edge. The controls are three languages the frozen detector
/// maps to one programming language by extension and that no member and no planned list names (Ada, Fortran Free Form, Prolog), and
/// they run through the product's dispatch (`markdown::mixed()`, where Python is tier 1 and so is no control).
#[test]
fn tier0_files_have_no_facts() {
    let base = common::tmp("s5_t9");
    let (root, data) = (base.join("root"), base.join("data"));
    let files = [
        (
            "x.adb",
            "procedure Main is\nbegin\n   Run;\nend Main;\n",
            "ada",
        ),
        (
            "x.f90",
            "program main\n  call run()\ncontains\n  subroutine run()\n  end subroutine\nend program\n",
            "fortran free form",
        ),
        ("x.prolog", "run :- helper(1).\nhelper(_).\n", "prolog"),
    ];
    for (p, text, label) in files {
        assert_eq!(
            detect::detect(p, ""),
            label,
            "{p}: the control is one language by its extension"
        );
        assert!(
            provemap_engine::markdown::mixed().owner(p).is_none(),
            "{p}: a member owns the control"
        );
        common::put(&root, p, text);
    }
    let mut ix = common::indexer_with(&root, &data, provemap_engine::markdown::mixed());
    ix.sweep().unwrap();
    drop(ix);
    let labels = stored_labels(&data);
    for (p, _, want) in files {
        assert_eq!(labels.get(p).map(String::as_str), Some(want), "{p}");
    }
    let rows = |data: &Path| -> i64 {
        Reader::open(data)
            .unwrap()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT count(*) FROM symbols) + (SELECT count(*) FROM sites) + (SELECT count(*) FROM anchors)
                          + (SELECT count(*) FROM edges) + (SELECT count(*) FROM edge_targets)",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
            .value
    };
    assert_eq!(rows(&data), 0);
    // a .rs file in a graph that has no Rust member is detected and carries no facts either
    let (root2, data2) = (base.join("root2"), base.join("data2"));
    common::put(&root2, "lib.rs", "fn f() {}\nfn main() { f(); }\n");
    let mut ix = common::ts_indexer(&root2, &data2);
    ix.sweep().unwrap();
    drop(ix);
    assert_eq!(
        stored_labels(&data2).get("lib.rs").map(String::as_str),
        Some("rust")
    );
    assert_eq!(rows(&data2), 0);
}

/// T10: the owner wins over the detector, and the label is the owner's partition id; what the owner does not claim is detected.
#[test]
fn owner_wins_over_detector() {
    let base = common::tmp("s5_t10");
    let paths = [
        ("package.json", "{\"name\": \"a\"}\n"),
        ("x.js", "console.log(1);\n"),
        (".gitignore", "target\n"),
        (
            "Cargo.toml",
            "[package]\nname = \"a\"\nedition = \"2021\"\n",
        ),
        (
            "a/Cargo.toml",
            "[package]\nname = \"b\"\nedition = \"2021\"\n",
        ),
    ];
    let settings: [(&str, [&str; 5]); 3] = [
        (
            "full",
            ["typescript", "javascript", "typescript", "rust", "rust"],
        ),
        (
            "typescript alone",
            ["typescript", "javascript", "typescript", "toml", "toml"],
        ),
        (
            "rust alone",
            ["json", "javascript", "ignore list", "rust", "rust"],
        ),
    ];
    for (i, (name, want)) in settings.iter().enumerate() {
        let (root, data) = (base.join(format!("root{i}")), base.join(format!("data{i}")));
        for (p, t) in paths {
            common::put(&root, p, t);
        }
        let labels = match i {
            0 => {
                let mut ix = pair_indexer(&root, &data);
                ix.sweep().unwrap();
                drop(ix);
                stored_labels(&data)
            }
            1 => {
                let mut ix = common::ts_indexer(&root, &data);
                ix.sweep().unwrap();
                drop(ix);
                stored_labels(&data)
            }
            _ => {
                let mut ix = common::rust_indexer(&root, &data);
                ix.sweep().unwrap();
                drop(ix);
                stored_labels(&data)
            }
        };
        let expected: BTreeMap<String, String> = paths
            .iter()
            .zip(want)
            .map(|((p, _), l)| (p.to_string(), l.to_string()))
            .collect();
        assert_eq!(labels, expected, "{name}");
    }
}

/// T12: `meta.partitions` records the tier of each member, and a changed set or tier is refused with the graph untouched.
#[test]
fn partitions_record_tiers_and_a_partition_or_tier_change_is_refused() {
    let base = common::tmp("s5_t12");
    let (root, data) = (base.join("root"), base.join("data"));
    common::put(&root, "a.toy2", "use x\n");
    common::put(&root, "b.toy", "def y\n");
    common::put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"a\"\nedition = \"2021\"\n",
    );
    let mut ix = pair_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    assert_eq!(
        partitions_text(&data).as_deref(),
        Some("{\"rust\":2,\"typescript\":2}")
    );
    // the toy pair, then the same names with another tier
    let (root, data) = (base.join("root2"), base.join("data2"));
    common::put(&root, "a.toy2", "use x\n");
    common::put(&root, "b.toy", "def y\n");
    let mut ix = common::pair_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let stored = "{\"toy\":2,\"toy2\":2}";
    assert_eq!(partitions_text(&data).as_deref(), Some(stored));
    let before = common::raw_dump(&data);
    let version = Reader::open(&data)
        .unwrap()
        .read(|_| Ok(()))
        .unwrap()
        .graph_version;
    let tiered = Dispatch::new(vec![
        Box::new(provemap_engine::toy::Toy),
        Box::new(Tiered(common::Toy2, 1)),
    ]);
    let mut other = Indexer::new(
        Root::new(&root).unwrap(),
        Writer::open(&data).unwrap().unwrap(),
        tiered,
    );
    let e = other.sweep().unwrap_err();
    assert!(
        matches!(e, StoreError::Invalid(_)) && e.to_string().contains(stored),
        "{e}"
    );
    drop(other);
    assert_eq!(common::raw_dump(&data), before);
    assert_eq!(
        Reader::open(&data)
            .unwrap()
            .read(|_| Ok(()))
            .unwrap()
            .graph_version,
        version
    );
}

/// A step of T14: file operations, the paths to hand to update, and the hand-written effect on the labels and counts.
struct Step {
    name: &'static str,
    ops: Vec<Op>,
    touched: Vec<&'static str>,
    labels: Vec<(&'static str, Option<&'static str>)>,
    counts: Vec<(&'static str, i64)>,
}

enum Op {
    Write(&'static str, Vec<u8>),
    Remove(&'static str),
    Rename(&'static str, &'static str),
}

fn step(
    name: &'static str,
    ops: Vec<Op>,
    touched: &[&'static str],
    labels: &[(&'static str, Option<&'static str>)],
    counts: &[(&'static str, i64)],
) -> Step {
    Step {
        name,
        ops,
        touched: touched.to_vec(),
        labels: labels.to_vec(),
        counts: counts.to_vec(),
    }
}

fn apply_ops(root: &Path, ops: &[Op]) {
    for op in ops {
        match op {
            Op::Write(p, bytes) => common::put(root, p, bytes),
            Op::Remove(p) => std::fs::remove_file(root.join(p)).unwrap(),
            Op::Rename(a, b) => {
                std::fs::create_dir_all(root.join(b).parent().unwrap()).unwrap();
                std::fs::rename(root.join(a), root.join(b)).unwrap();
            }
        }
    }
}

fn nl(n: usize, tail: &str) -> Vec<u8> {
    format!("{}{tail}", "\n".repeat(n)).into_bytes()
}

fn t14_steps() -> Vec<Step> {
    let class_a = "class A\n";
    vec![
        step(
            "add n.py",
            vec![Op::Write("n.py", b"print(1)\n".to_vec())],
            &["n.py"],
            &[("n.py", Some("python"))],
            &[("python", 1)],
        ),
        step(
            "remove n.py",
            vec![Op::Remove("n.py")],
            &["n.py"],
            &[("n.py", None)],
            &[("python", -1)],
        ),
        step(
            "rename a.py to renamed.go",
            vec![Op::Rename("a.py", "renamed.go")],
            &["a.py", "renamed.go"],
            &[("a.py", None), ("renamed.go", Some("go"))],
            &[("python", -1), ("go", 1)],
        ),
        step(
            "case-only rename a.rs to A.RS",
            vec![Op::Rename("a.rs", "A.RS")],
            &["a.rs", "A.RS"],
            &[("a.rs", None), ("A.RS", Some("unknown"))],
            &[("rust", -1), ("unknown", 1)],
        ),
        step(
            "case-only rename A.RS back to a.rs",
            vec![Op::Rename("A.RS", "a.rs")],
            &["A.RS", "a.rs"],
            &[("A.RS", None), ("a.rs", Some("rust"))],
            &[("rust", 1), ("unknown", -1)],
        ),
        step(
            "head edit: the C++ marker moves inside the head",
            vec![Op::Write("bound/ends-4097.h", nl(4089, class_a))],
            &["bound/ends-4097.h"],
            &[("bound/ends-4097.h", Some("c++"))],
            &[("c", -1), ("c++", 1)],
        ),
        step(
            "head edit back",
            vec![Op::Write("bound/ends-4097.h", nl(4090, class_a))],
            &["bound/ends-4097.h"],
            &[("bound/ends-4097.h", Some("c"))],
            &[("c", 1), ("c++", -1)],
        ),
        step(
            "shebang edit to sh",
            vec![Op::Write("run-plain", b"#!/bin/sh\necho\n".to_vec())],
            &["run-plain"],
            &[("run-plain", Some("shell"))],
            &[("python", -1), ("shell", 1)],
        ),
        step(
            "shebang edit back",
            vec![Op::Write(
                "run-plain",
                b"#!/usr/bin/python\nprint(1)\n".to_vec(),
            )],
            &["run-plain"],
            &[("run-plain", Some("python"))],
            &[("python", 1), ("shell", -1)],
        ),
        step(
            "script becomes binary",
            vec![Op::Write(
                "run-env",
                b"#!/usr/bin/env python3\n\0\0\0".to_vec(),
            )],
            &["run-env"],
            &[("run-env", None)],
            &[("python", -1)],
        ),
        step(
            "binary becomes the script again",
            vec![Op::Write("run-env", b"#!/usr/bin/env python3\n".to_vec())],
            &["run-env"],
            &[("run-env", Some("python"))],
            &[("python", 1)],
        ),
        step(
            "a .h re-encoded as UTF-16: the label stays",
            vec![Op::Write(
                "bound/ends-4095.h",
                utf16(&nl(4088, class_a), true),
            )],
            &["bound/ends-4095.h"],
            &[("bound/ends-4095.h", Some("c++"))],
            &[],
        ),
        step(
            "the .h as UTF-8 again",
            vec![Op::Write("bound/ends-4095.h", nl(4088, class_a))],
            &["bound/ends-4095.h"],
            &[("bound/ends-4095.h", Some("c++"))],
            &[],
        ),
        step(
            "a.go moves into node_modules",
            vec![Op::Rename("a.go", "node_modules/a.go")],
            &["a.go", "node_modules/a.go"],
            &[("a.go", None)],
            &[("go", -1)],
        ),
        step(
            "a.go moves back",
            vec![Op::Rename("node_modules/a.go", "a.go")],
            &["node_modules/a.go", "a.go"],
            &[("a.go", Some("go"))],
            &[("go", 1)],
        ),
    ]
}

fn counts_of(labels: &BTreeMap<String, String>) -> BTreeMap<String, i64> {
    let mut counts = BTreeMap::new();
    for l in labels.values() {
        *counts.entry(l.clone()).or_insert(0) += 1;
    }
    counts
}

/// T14: incremental equals full for labels. Each operation carries its hand-written effect; after it (1) the stored map and the
/// counts equal the expectation, (2) so do those of a fresh full build, (3) the dumps of the two are equal.
#[test]
fn incremental_equals_full_for_labels() {
    let entries = manifest();
    let base = common::tmp("s5_t14");
    let (root, data, full) = (base.join("root"), base.join("data"), base.join("full"));
    write_manifest_tree(&root, &entries);
    let mut ix = pair_indexer(&root, &data);
    ix.sweep().unwrap();
    let mut expected = expected_labels(&entries);
    let mut counts = counts_of(&expected);
    for s in t14_steps() {
        apply_ops(&root, &s.ops);
        let touched: Vec<String> = s.touched.iter().map(|p| p.to_string()).collect();
        ix.update(&touched).unwrap();
        for (p, l) in &s.labels {
            match l {
                Some(l) => expected.insert(p.to_string(), l.to_string()),
                None => expected.remove(*p),
            };
        }
        for (l, d) in &s.counts {
            *counts.entry(l.to_string()).or_insert(0) += d;
        }
        counts.retain(|_, n| *n != 0);
        // (1) the incremental graph
        if let Err(e) = check_labels(&data, &expected) {
            panic!("{}: incremental graph: {e}", s.name);
        }
        assert_eq!(
            label_counts(&data),
            counts,
            "{}: incremental counts",
            s.name
        );
        // (2) a fresh full build
        let mut fresh = pair_indexer(&root, &full);
        fresh.sweep().unwrap();
        drop(fresh);
        if let Err(e) = check_labels(&full, &expected) {
            panic!("{}: full build: {e}", s.name);
        }
        assert_eq!(label_counts(&full), counts, "{}: full counts", s.name);
        // (3) the two are equal
        assert!(
            common::raw_dump(&data) == common::raw_dump(&full),
            "{}: the dumps differ",
            s.name
        );
    }
}

/// T14, mutations: a store that keeps the previous label of a changed row (M1), and one that swaps two labels in both graphs (M2),
/// are caught by the per-file label assertion, not by the hash or by the dump equality.
#[test]
fn a_wrong_label_is_caught_by_the_label_assertion() {
    let entries = manifest();
    let base = common::tmp("s5_t14_mutations");
    let (root, data, full) = (base.join("root"), base.join("data"), base.join("full"));
    write_manifest_tree(&root, &entries);
    let mut ix = pair_indexer(&root, &data);
    ix.sweep().unwrap();
    std::fs::rename(root.join("a.py"), root.join("renamed.go")).unwrap();
    ix.update(&["a.py".into(), "renamed.go".into()]).unwrap();
    drop(ix);
    let mut fresh = pair_indexer(&root, &full);
    fresh.sweep().unwrap();
    drop(fresh);
    let mut expected = expected_labels(&entries);
    expected.remove("a.py");
    expected.insert("renamed.go".into(), "go".into());
    check_labels(&data, &expected).unwrap();
    check_labels(&full, &expected).unwrap();
    let sql = |data: &Path, statement: &str| {
        rusqlite::Connection::open(data.join("graph.db"))
            .unwrap()
            .execute(statement, [])
            .unwrap();
    };
    let hash = |data: &Path| -> String {
        Reader::open(data)
            .unwrap()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT hash FROM files WHERE path = 'renamed.go'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
            .value
    };
    // M1: the row keeps its previous label while everything else of it is current
    sql(
        &data,
        "UPDATE files SET language = 'python' WHERE path = 'renamed.go'",
    );
    let e = check_labels(&data, &expected).expect_err("a kept label must be caught");
    assert!(e.contains("renamed.go: stored python, expected go"), "{e}");
    assert_eq!(
        hash(&data),
        hash(&full),
        "the hash is current: the label assertion is what fails"
    );
    sql(
        &data,
        "UPDATE files SET language = 'go' WHERE path = 'renamed.go'",
    );
    // M2: python and go swapped in both graphs: the two dumps are still equal, the labels are wrong
    let swap = "UPDATE files SET language = CASE language WHEN 'python' THEN 'go' WHEN 'go' THEN 'python' ELSE language END";
    sql(&data, swap);
    sql(&full, swap);
    assert!(
        common::raw_dump(&data) == common::raw_dump(&full),
        "the equality alone cannot see the swap"
    );
    assert!(check_labels(&data, &expected).is_err());
    assert!(check_labels(&full, &expected).is_err());
}

/// T15: the labels do not depend on the enumeration order or the number of workers.
#[test]
fn labels_do_not_depend_on_order_or_threads() {
    let entries = manifest();
    let base = common::tmp("s5_t15");
    let root = base.join("root");
    write_manifest_tree(&root, &entries);
    let expected = expected_labels(&entries);
    let mut baseline: Option<String> = None;
    for (name, enumeration, workers) in [
        ("sorted-1", Enumeration::Sorted, Some(1)),
        ("sorted-n", Enumeration::Sorted, None),
        ("reversed-1", Enumeration::Reversed, Some(1)),
        ("reversed-n", Enumeration::Reversed, None),
    ] {
        let data = base.join(name);
        let mut ix = pair_indexer(&root, &data);
        ix.enumeration = enumeration;
        ix.workers = workers;
        ix.sweep().unwrap();
        drop(ix);
        if let Err(e) = check_labels(&data, &expected) {
            panic!("{name}: {e}");
        }
        let dump = common::raw_dump(&data);
        assert!(
            baseline.get_or_insert_with(|| dump.clone()) == &dump,
            "{name}: the dump differs from the first setting's"
        );
    }
}

/// T16: a label is never an input of resolution. (a) the same operations on x.py, x.go and x.txt give the same re-resolution
/// counts in every partition, and a pure content edit re-resolves nothing; (b) no resolver or reach code reads files.language.
/// (guard: it passes on main, with NULL labels; it keeps S5 from ever making a label a proof input)
#[test]
fn labels_never_reach_resolution() {
    let base = common::tmp("s5_t16");
    let mut seen: Vec<(String, Vec<BTreeMap<String, usize>>)> = Vec::new();
    for name in ["x.py", "x.go", "x.txt"] {
        let (root, data) = (
            base.join(format!("root-{name}")),
            base.join(format!("data-{name}")),
        );
        common::put(
            &root,
            "Cargo.toml",
            "[package]\nname = \"example\"\nedition = \"2021\"\n",
        );
        common::put(
            &root,
            "src/lib.rs",
            "mod helpers;\npub fn main() { helpers::f(); }\n",
        );
        common::put(&root, "src/helpers.rs", "pub fn f() {}\n");
        common::put(&root, "ts/a.ts", "export function f() {}\n");
        common::put(&root, "ts/main.ts", "import { f } from './a';\nf();\n");
        let mut ix = pair_indexer(&root, &data);
        ix.sweep().unwrap();
        let renamed = format!("y{}", &name[1..]);
        let mut runs = Vec::new();
        let mut record = |what: &str, report: provemap_engine::index::Report| {
            if what == "edit" {
                assert_eq!(
                    report.resolved, 0,
                    "{name}: a content edit re-resolved sites: {report:?}"
                );
            }
            runs.push(report.resolved_by_partition);
        };
        common::put(&root, name, "one\n");
        record("add", ix.update(&[name.into()]).unwrap());
        common::put(&root, name, "two two\n");
        record("edit", ix.update(&[name.into()]).unwrap());
        std::fs::rename(root.join(name), root.join(&renamed)).unwrap();
        record(
            "rename",
            ix.update(&[name.into(), renamed.clone()]).unwrap(),
        );
        std::fs::remove_file(root.join(&renamed)).unwrap();
        record("remove", ix.update(std::slice::from_ref(&renamed)).unwrap());
        seen.push((name.to_string(), runs));
    }
    for w in seen.windows(2) {
        assert_eq!(
            w[0].1, w[1].1,
            "{} and {} re-resolve differently",
            w[0].0, w[1].0
        );
    }
    // (b) the source scan: nothing that resolves, reaches or decides ownership reads a stored label
    let src = crate_dir().join("src");
    let reads = regex::Regex::new(r"(?is)files\.language|\bselect\b[^;]{0,300}\blanguage\b[^;]{0,300}\bfrom\s+files\b|\bfrom\s+files\b[^;]{0,200}\blanguage\b").unwrap();
    let mut scanned = 0;
    for dir in ["rust", "typescript"] {
        for entry in fs::read_dir(src.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                scanned += 1;
                assert!(
                    !reads.is_match(&read(&path)),
                    "{} reads files.language",
                    path.display()
                );
            }
        }
    }
    assert!(
        !reads.is_match(&read(&src.join("index.rs"))),
        "index.rs reads files.language"
    );
    assert!(scanned > 5);
}

/// T20a: no tier-1 language ever stores a resolved edge (S5-4); the guard looks at the owner of the site.
#[test]
fn tier1_never_resolved() {
    for tier in [1u8, 2] {
        let base = common::tmp(&format!("s5_t20a_tier{tier}"));
        let (root, data) = (base.join("root"), base.join("data"));
        common::put(&root, "a.toy2", "use x\n");
        common::put(&root, "e.toy2", "def y\n");
        common::put(&root, "f.toy2", "def y\n");
        common::put(&root, "g.toy2", "use y\n");
        let mut ix = common::indexer_with(&root, &data, Tiered(common::Toy2, tier));
        ix.sweep().unwrap();
        let statuses = |data: &Path| -> BTreeMap<String, i64> {
            Reader::open(data)
                .unwrap()
                .read(|c| {
                    let mut stmt =
                        c.prepare("SELECT status, count(*) FROM edges GROUP BY status")?;
                    let rows =
                        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
                    Ok(rows.collect::<Result<_, _>>()?)
                })
                .unwrap()
                .value
        };
        // unresolved and candidate answers are accepted and stored
        assert_eq!(
            statuses(&data),
            BTreeMap::from([("candidate".to_string(), 1), ("unresolved".to_string(), 1)]),
            "tier {tier}"
        );
        let before = common::raw_dump(&data);
        let version = Reader::open(&data)
            .unwrap()
            .read(|_| Ok(()))
            .unwrap()
            .graph_version;
        common::put(&root, "d.toy2", "def x\n");
        let result = ix.update(&["d.toy2".into()]);
        if tier == 1 {
            let e = result.expect_err("a tier-1 resolved edge is refused");
            let text = e.to_string();
            assert!(
                matches!(e, StoreError::Invalid(_))
                    && text.contains("a.toy2")
                    && text.contains("tier 1"),
                "{text}"
            );
            assert_eq!(
                common::raw_dump(&data),
                before,
                "the refused update left the graph as it was"
            );
            assert_eq!(
                Reader::open(&data)
                    .unwrap()
                    .read(|_| Ok(()))
                    .unwrap()
                    .graph_version,
                version
            );
            assert!(!statuses(&data).contains_key("resolved"));
        } else {
            result.unwrap();
            assert_eq!(
                statuses(&data).get("resolved"),
                Some(&1),
                "the control: tier 2 stores it"
            );
        }
    }
}

/// T20a, mixed: a Rust member (tier 2) and a tier-1 member in one Dispatch: the Rust site's resolved edge is stored, the
/// tier-1 site's is refused, so the guard looks up the owner of the site and not an aggregate tier.
#[test]
fn mixed_tiers() {
    let base = common::tmp("s5_t20a_mixed");
    let (root, data) = (base.join("root"), base.join("data"));
    common::put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"example\"\nedition = \"2021\"\n",
    );
    common::put(
        &root,
        "src/lib.rs",
        "mod helpers;\npub fn main() { helpers::f(); }\n",
    );
    common::put(&root, "src/helpers.rs", "pub fn f() {}\n");
    common::put(&root, "a.toy2", "use x\n");
    let members = || Dispatch::new(vec![Box::new(Rust), Box::new(Tiered(common::Toy2, 1))]);
    let mut ix = common::indexer_with(&root, &data, members());
    ix.sweep().unwrap();
    let resolved = |data: &Path| -> Vec<String> {
        Reader::open(data)
            .unwrap()
            .read(|c| {
                let mut stmt = c.prepare(
                    "SELECT DISTINCT site_path FROM edges WHERE status = 'resolved' ORDER BY site_path",
                )?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .unwrap()
            .value
    };
    assert_eq!(
        resolved(&data),
        ["src/lib.rs"],
        "the Rust site resolved and was stored beside a tier-1 member"
    );
    let before = common::raw_dump(&data);
    let version = Reader::open(&data)
        .unwrap()
        .read(|_| Ok(()))
        .unwrap()
        .graph_version;
    common::put(&root, "b.toy2", "def x\n");
    let e = ix
        .update(&["b.toy2".into()])
        .expect_err("the tier-1 site's resolved edge is refused");
    assert!(
        matches!(e, StoreError::Invalid(_)) && e.to_string().contains("a.toy2"),
        "{e}"
    );
    assert_eq!(common::raw_dump(&data), before);
    assert_eq!(
        Reader::open(&data)
            .unwrap()
            .read(|_| Ok(()))
            .unwrap()
            .graph_version,
        version
    );
    assert_eq!(resolved(&data), ["src/lib.rs"]);
}

#[cfg(windows)]
fn lock(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

/// The O-5 withdrawal check of tests/failure.rs, unchanged: every site is withheld as input_pending and no edge has a target.
#[cfg(windows)]
fn assert_withdrawn(data: &Path) {
    Reader::open(data)
        .unwrap()
        .read(|conn| {
            let (sites, withheld, targets): (i64, i64, i64) = conn.query_row(
                "SELECT (SELECT count(*) FROM sites),
                        (SELECT count(*) FROM edges WHERE status = 'unresolved' AND reason = 'input_pending'),
                        (SELECT count(*) FROM edge_targets)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            assert!(sites > 0);
            assert_eq!(withheld, sites);
            assert_eq!(targets, 0);
            Ok(())
        })
        .unwrap();
}

fn counts_map(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> {
    pairs.iter().map(|(l, n)| (l.to_string(), *n)).collect()
}

/// T22's status check: the counts and tier of every row (rust and typescript are members, tier 2; all else tier 0) and the state.
#[cfg(windows)]
fn assert_status(data: &Path, counts: &BTreeMap<String, i64>, state: &str, what: &str) {
    let s = status_of(data).value;
    assert_eq!(&status_counts(data), counts, "{what}: status counts");
    assert_eq!(s.index_state, state, "{what}: index_state");
    assert_eq!(s.partitions, both_partitions(), "{what}: partitions");
    for r in &s.languages {
        let tier = if r.language == "rust" || r.language == "typescript" {
            2
        } else {
            0
        };
        assert_eq!(r.tier, tier, "{what}: {}", r.language);
    }
}

/// T22 (design 2.5, O-5): a locked file keeps the row, hash and label it had; a new unreadable file has no row; the withdrawal is
/// engine-wide, although the locked files are detector files; after the lock the new labels and counts appear and the graph equals
/// a full rebuild. The counts are read from the stored rows (the persisted snapshot).
#[cfg(windows)]
#[test]
fn a_locked_file_keeps_its_label_and_withdraws_every_proof() {
    let base = common::tmp("s5_t22");
    let (root, data) = (base.join("root"), base.join("data"));
    for (p, t) in [
        ("Cargo.toml", "[package]\nname = 'example'\n"),
        (
            "src/lib.rs",
            "mod helpers;\npub fn main() { helpers::f(); }\n",
        ),
        ("src/helpers.rs", "pub fn f() {}\n"),
        ("ts/a.ts", "export function f() {}\n"),
        ("ts/main.ts", "import { f } from './a';\nf();\n"),
        ("a.py", "print(1)\n"),
        ("inc/y.h", "int x;\n"),
        ("inc/z.h", "class A {};\n"),
        ("b.txt", "hello\n"),
    ] {
        common::put(&root, p, t);
    }
    let mut ix = pair_indexer(&root, &data);
    ix.sweep().unwrap();
    let completion = |data: &Path| {
        Reader::open(data)
            .unwrap()
            .read(store::completion)
            .unwrap()
            .value
    };
    let resolved_from = |data: &Path, path: &str| -> i64 {
        Reader::open(data)
            .unwrap()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM edges WHERE status = 'resolved' AND site_path = ?1",
                    [path],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
            .value
    };
    assert_eq!(completion(&data).index_state(), "ready");
    assert!(
        resolved_from(&data, "src/lib.rs") >= 1 && resolved_from(&data, "ts/main.ts") >= 1,
        "the withdrawal controls exist"
    );
    let step1 = counts_map(&[
        ("rust", 3),
        ("typescript", 2),
        ("c", 1),
        ("c++", 1),
        ("python", 1),
        ("text", 1),
    ]);
    assert_eq!(label_counts(&data), step1);
    assert_status(&data, &step1, "ready", "step 1");
    let old_hash = ix.writer().files().unwrap()["inc/y.h"].hash.clone();
    // step 2: y.h would become C++ and is locked; n.py is new and locked; healthy.go is new and readable
    common::put(&root, "inc/y.h", "namespace n {}\n");
    let held_y = lock(&root.join("inc/y.h"));
    common::put(&root, "n.py", "print(2)\n");
    let held_n = lock(&root.join("n.py"));
    common::put(&root, "healthy.go", "package main\n");
    ix.update(&["inc/y.h".into(), "n.py".into(), "healthy.go".into()])
        .unwrap();
    let c = completion(&data);
    assert_eq!(c.index_state(), "building");
    assert!(
        c.failed_inputs.contains_key("inc/y.h") && c.failed_inputs.contains_key("n.py"),
        "{:?}",
        c.failed_inputs
    );
    assert_withdrawn(&data);
    assert_eq!(
        ix.writer().files().unwrap()["inc/y.h"].hash,
        old_hash,
        "the locked file keeps its hash"
    );
    let step2 = counts_map(&[
        ("rust", 3),
        ("typescript", 2),
        ("c", 1),
        ("c++", 1),
        ("python", 1),
        ("text", 1),
        ("go", 1),
    ]);
    assert_eq!(
        label_counts(&data),
        step2,
        "y.h keeps its label, n.py has no row, healthy.go is counted"
    );
    assert_status(&data, &step2, "building", "step 2, the persisted snapshot");
    let rows2 = status_of(&data).value;
    assert!(
        rows2
            .languages
            .iter()
            .any(|r| r.language == "c" && r.files == 1)
            && rows2
                .languages
                .iter()
                .any(|r| r.language == "c++" && r.files == 1)
            && rows2
                .languages
                .iter()
                .all(|r| r.language != "python" || r.files == 1),
        "y.h is still c, z.h c++, n.py has no row: {rows2:?}"
    );
    assert_eq!(
        stored_labels(&data).get("inc/y.h").map(String::as_str),
        Some("c")
    );
    assert!(!stored_labels(&data).contains_key("n.py"));
    // step 3: the locks go
    drop((held_y, held_n));
    ix.sweep().unwrap();
    assert_eq!(completion(&data).index_state(), "ready");
    assert!(
        resolved_from(&data, "src/lib.rs") >= 1 && resolved_from(&data, "ts/main.ts") >= 1,
        "both resolved controls are back"
    );
    let step3 = counts_map(&[
        ("rust", 3),
        ("typescript", 2),
        ("c++", 2),
        ("python", 2),
        ("text", 1),
        ("go", 1),
    ]);
    assert_eq!(label_counts(&data), step3);
    assert_status(&data, &step3, "ready", "step 3");
    drop(ix);
    let full = base.join("full");
    let mut fresh = pair_indexer(&root, &full);
    fresh.sweep().unwrap();
    drop(fresh);
    assert!(
        common::dump(&data) == common::dump(&full),
        "the recovered graph equals a full rebuild"
    );
    // a lock before the very first sweep: no row, building; after it, the row
    let (root2, data2) = (base.join("root2"), base.join("data2"));
    common::put(&root2, "a.py", "print(1)\n");
    common::put(&root2, "b.txt", "hello\n");
    let held = lock(&root2.join("a.py"));
    let mut ix = pair_indexer(&root2, &data2);
    ix.sweep().unwrap();
    assert_eq!(
        stored_labels(&data2),
        BTreeMap::from([("b.txt".to_string(), "text".to_string())])
    );
    assert_eq!(completion(&data2).index_state(), "building");
    assert_status(
        &data2,
        &counts_map(&[("text", 1)]),
        "building",
        "lock before the first sweep",
    );
    drop(held);
    ix.sweep().unwrap();
    assert_eq!(completion(&data2).index_state(), "ready");
    assert_eq!(
        label_counts(&data2),
        counts_map(&[("python", 1), ("text", 1)])
    );
    assert_status(
        &data2,
        &counts_map(&[("python", 1), ("text", 1)]),
        "ready",
        "after the first lock",
    );
}

// ================================================================ PR 4: the language status and the B1 closure (design 2.4, S5-6; tests T17 to T26)
//
// Every expectation is written by hand or computed from the manifest, never from the status being tested.

fn status_of(data: &Path) -> store::Answer<store::LanguageStatus> {
    Reader::open(data)
        .unwrap()
        .read(store::language_status)
        .unwrap()
}

/// (language, files, tier) of every row of a status.
fn rows(s: &store::LanguageStatus) -> Vec<(String, u64, u8)> {
    s.languages
        .iter()
        .map(|r| (r.language.clone(), r.files, r.tier))
        .collect()
}

/// Linguist's type of some languages of the manifest, written down by hand.
const KINDS: [(&str, &str); 9] = [
    ("rust", "programming"),
    ("typescript", "programming"),
    ("python", "programming"),
    ("c++", "programming"),
    ("json with comments", "data"),
    ("yaml", "data"),
    ("html", "markup"),
    ("markdown", "prose"),
    ("text", "prose"),
];

fn both_partitions() -> BTreeMap<String, u8> {
    BTreeMap::from([("rust".to_string(), 2), ("typescript".to_string(), 2)])
}

/// T17's assertion on one graph of the manifest tree: the status rows equal what the manifest implies (one count per language
/// over the admitted entries, the tier written in the manifest), with kinds, order, the partition set, and the version of the answer.
fn check_status(
    data: &Path,
    entries: &[Case],
) -> Result<store::Answer<store::LanguageStatus>, String> {
    let answer = status_of(data);
    let s = &answer.value;
    let mut want: BTreeMap<String, (u64, u8)> = BTreeMap::new();
    for c in entries.iter().filter(|c| c.absent.is_none() && writable(c)) {
        let (language, tier) = (c.language.clone().unwrap(), c.tier.unwrap() as u8);
        let e = want.entry(language.clone()).or_insert((0, tier));
        if e.1 != tier {
            return Err(format!("the manifest gives {language} two tiers"));
        }
        e.0 += 1;
    }
    let want: Vec<(String, u64, u8)> = want.into_iter().map(|(l, (n, t))| (l, n, t)).collect();
    if rows(s) != want {
        return Err(format!(
            "status rows differ:\nstatus   {:?}\nmanifest {want:?}",
            rows(s)
        ));
    }
    for r in &s.languages {
        let table_kind = if r.language == "unknown" {
            None
        } else {
            Some(detect::kind_of(&r.language).expect("a live id").as_str())
        };
        if r.kind != table_kind {
            return Err(format!(
                "{}: kind {:?}, table {table_kind:?}",
                r.language, r.kind
            ));
        }
        if let Some((_, k)) = KINDS.iter().find(|(l, _)| *l == r.language)
            && r.kind != Some(*k)
        {
            return Err(format!("{}: kind {:?}, expected {k}", r.language, r.kind));
        }
    }
    if s.languages.iter().all(|r| r.language != "unknown") {
        return Err("the manifest has unknown files but the status has no unknown row".into());
    }
    if s.index_state != "ready" {
        return Err(format!("index_state {}", s.index_state));
    }
    let mut partitions = both_partitions();
    partitions.insert("go".to_string(), 1);
    partitions.insert("java".to_string(), 1);
    partitions.insert("javascript".to_string(), 1);
    partitions.insert("python".to_string(), 1);
    if s.partitions != partitions {
        return Err(format!("partitions {:?}", s.partitions));
    }
    if answer.db_epoch.is_empty() || answer.graph_version == 0 {
        return Err("the answer carries no version".into());
    }
    // the per-file map and the status rows agree: the rows are the grouped map
    let grouped: Vec<(String, u64)> = label_counts(data)
        .into_iter()
        .map(|(l, n)| (l, n as u64))
        .collect();
    let have: Vec<(String, u64)> = s
        .languages
        .iter()
        .map(|r| (r.language.clone(), r.files))
        .collect();
    if grouped != have {
        return Err(format!(
            "grouped files {grouped:?} differ from the status {have:?}"
        ));
    }
    Ok(answer)
}

/// The live ids list: 869 ids of the table, sorted bytewise, strictly increasing, never "unknown", the owners' ids among them.
#[test]
fn languages_are_the_sorted_live_ids() {
    let ids: Vec<&str> = detect::LANGUAGES.iter().copied().collect();
    assert_eq!(ids.len(), 869, "the live languages of Linguist v9.8.1");
    let mut table_ids = lang_ids();
    table_ids.sort_unstable();
    assert_eq!(ids, table_ids);
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
    assert!(!ids.contains(&detect::UNKNOWN));
    for id in ["rust", "typescript", "markdown", "tsql", "python", "text"] {
        assert!(ids.contains(&id), "{id}");
        assert!(detect::kind_of(id).is_some(), "{id}");
    }
    assert!(detect::kind_of("unknown").is_none());
}

/// T17: the full dispatch over the manifest tree; the status lists every language with kind, tier and count.
#[test]
fn status_lists_every_language_with_tier_and_count() {
    let entries = manifest();
    let base = common::tmp("s5_t17");
    let (root, data) = (base.join("root"), base.join("data"));
    write_manifest_tree(&root, &entries);
    let mut ix = common::indexer_with(&root, &data, manifest_dispatch());
    ix.sweep().unwrap();
    let version = ix.writer().graph_version().unwrap();
    drop(ix);
    if let Err(e) = check_labels(&data, &expected_labels(&entries)) {
        panic!("{e}");
    }
    let answer = check_status(&data, &entries).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(answer.graph_version, version);
    let ids: Vec<&str> = answer
        .value
        .languages
        .iter()
        .map(|r| r.language.as_str())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "ordered by language id bytes");
    // a second read of the same snapshot is the same answer
    assert_eq!(status_of(&data), answer);
}

/// S5-5 and the brief: the status changes no stored byte and no engine identity. S6 added schema and Markdown identities.
#[test]
fn identity_is_unchanged_by_the_status() {
    let hash = blake3::hash(components_text_of(COMPONENTS).as_bytes())
        .to_hex()
        .to_string();
    let history = include_str!("identity_history.txt");
    let s5 = "11802cefd421c069c530dd161f404bf8e83e1b1265d3f2229d5054e320bec730";
    assert!(history.lines().nth(2).unwrap().starts_with(s5));
    assert!(
        history
            .lines()
            .nth(4)
            .unwrap()
            .starts_with("e2c7ed28c5d20bc4d8d0bd4d3dbbc6877a458f31d35219448bb3afc3c0757b12")
    );
    assert_eq!(
        hash,
        "1951d0b255d4c3ebe2b80559bf2f12d653ba9f97557b0566c219d753a42ac36a"
    );
    assert_eq!(
        history.lines().count(),
        18,
        "Tier 1 appends the identity with the Python, Go and Java extractors and resolvers; the JavaScript transition, the end of stored configuration text, the recursion bounds, the reading of `cfg_attr`, file roles and marked locals, test ranges that ignore `cfg_attr`, dotted dependency keys, the TypeScript reading below an ignored directory, and the file-level declarations of the Tier 1 languages append one more each"
    );
    assert!(history.lines().last().unwrap().starts_with(&hash));
    assert_eq!(engine_id(COMPONENTS).len(), 16);
}

fn status_counts(data: &Path) -> BTreeMap<String, i64> {
    status_of(data)
        .value
        .languages
        .iter()
        .map(|r| (r.language.clone(), r.files as i64))
        .collect()
}

/// T18: the counts move by exactly each operation, at the next graph_version; a locked new file moves nothing.
#[test]
fn counts_follow_versions() {
    let base = common::tmp("s5_t18");
    let (root, data) = (base.join("root"), base.join("data"));
    common::put(&root, "Cargo.toml", "[package]\nname = 'example'\n");
    common::put(&root, "src/lib.rs", "pub fn f() {}\n");
    common::put(&root, "notes.txt", "hello\n");
    let mut ix = pair_indexer(&root, &data);
    ix.sweep().unwrap();
    let expect = |data: &Path, pairs: &[(&str, i64)], what: &str| {
        assert_eq!(status_counts(data), counts_map(pairs), "{what}");
    };
    expect(&data, &[("rust", 2), ("text", 1)], "start");
    let mut version = status_of(&data).graph_version;
    let mut next = |data: &Path, what: &str| {
        let v = status_of(data).graph_version;
        assert!(v > version, "{what}: the version moves ({version} to {v})");
        version = v;
    };
    common::put(&root, "n.py", "print(1)\n");
    ix.update(&["n.py".into()]).unwrap();
    next(&data, "add n.py");
    expect(
        &data,
        &[("python", 1), ("rust", 2), ("text", 1)],
        "add n.py",
    );
    common::put(&root, "m.py", "print(2)\n");
    ix.update(&["m.py".into()]).unwrap();
    next(&data, "add m.py");
    expect(
        &data,
        &[("python", 2), ("rust", 2), ("text", 1)],
        "add m.py",
    );
    std::fs::remove_file(root.join("n.py")).unwrap();
    std::fs::remove_file(root.join("m.py")).unwrap();
    ix.update(&["n.py".into(), "m.py".into()]).unwrap();
    next(&data, "remove both");
    expect(
        &data,
        &[("rust", 2), ("text", 1)],
        "the python row disappears",
    );
    assert!(
        status_of(&data)
            .value
            .languages
            .iter()
            .all(|r| r.language != "python")
    );
    common::put(&root, "src/more.rs", "pub fn g() {}\n");
    ix.update(&["src/more.rs".into()]).unwrap();
    next(&data, "add a .rs file");
    expect(&data, &[("rust", 3), ("text", 1)], "add src/more.rs");
    // a new file that cannot be read has no row and no count; the graph is building until it is read
    #[cfg(windows)]
    {
        common::put(&root, "l.py", "print(3)\n");
        let held = lock(&root.join("l.py"));
        ix.update(&["l.py".into()]).unwrap();
        expect(&data, &[("rust", 3), ("text", 1)], "a locked new file");
        assert_eq!(status_of(&data).value.index_state, "building");
        drop(held);
        ix.sweep().unwrap();
        expect(
            &data,
            &[("python", 1), ("rust", 3), ("text", 1)],
            "after the lock",
        );
        assert_eq!(status_of(&data).value.index_state, "ready");
    }
}

/// T18, refused update: a tier-1 member's resolved edge is refused (S5-4); the status, the partitions and the version are
/// those before it. A member's own name is a language with its tier from the partition set (here 1).
#[test]
fn a_refused_update_moves_no_count() {
    let base = common::tmp("s5_t18_refused");
    let (root, data) = (base.join("root"), base.join("data"));
    common::put(
        &root,
        "Cargo.toml",
        "[package]\nname = \"example\"\nedition = \"2021\"\n",
    );
    common::put(
        &root,
        "src/lib.rs",
        "mod helpers;\npub fn main() { helpers::f(); }\n",
    );
    common::put(&root, "src/helpers.rs", "pub fn f() {}\n");
    common::put(&root, "a.toy2", "use x\n");
    let members = Dispatch::new(vec![Box::new(Rust), Box::new(Tiered(common::Toy2, 1))]);
    let mut ix = common::indexer_with(&root, &data, members);
    ix.sweep().unwrap();
    let before = status_of(&data);
    assert_eq!(
        rows(&before.value),
        [("rust".to_string(), 3, 2), ("toy2".to_string(), 1, 1)]
    );
    assert_eq!(
        before.value.partitions,
        BTreeMap::from([("rust".to_string(), 2), ("toy2".to_string(), 1)])
    );
    common::put(&root, "b.toy2", "def x\n");
    ix.update(&["b.toy2".into()])
        .expect_err("the tier-1 site's resolved edge is refused");
    // the refused path is still owed (the queue), so the graph is building; no row, count, tier or version moved
    let after = status_of(&data);
    assert_eq!(
        after.value.languages, before.value.languages,
        "nothing moved"
    );
    assert_eq!(after.value.partitions, before.value.partitions);
    assert_eq!(after.graph_version, before.graph_version);
    assert_eq!(before.value.index_state, "ready");
    assert_eq!(after.value.index_state, "building");
    let queued = Reader::open(&data)
        .unwrap()
        .read(store::completion)
        .unwrap()
        .value
        .queued;
    assert!(queued.contains(&"b.toy2".to_string()), "{queued:?}");
}

/// T19: the tier of a language follows the partition set of the graph, never a table.
#[test]
fn tier_follows_the_partition_set() {
    let base = common::tmp("s5_t19");
    let root = base.join("root");
    common::put(&root, "Cargo.toml", "[package]\nname = 'example'\n");
    common::put(&root, "src/lib.rs", "pub fn f() {}\n");
    common::put(&root, "a.ts", "export function g() {}\n");
    common::put(&root, "x.py", "print(1)\n");
    let want = |s: &[(&str, u64, u8)]| -> Vec<(String, u64, u8)> {
        s.iter().map(|(l, n, t)| (l.to_string(), *n, *t)).collect()
    };
    let part = |p: &[(&str, u8)]| -> BTreeMap<String, u8> {
        p.iter().map(|(n, t)| (n.to_string(), *t)).collect()
    };
    let mut ts = common::ts_indexer(&root, &base.join("ts"));
    ts.sweep().unwrap();
    drop(ts);
    let s = status_of(&base.join("ts")).value;
    assert_eq!(
        rows(&s),
        want(&[
            ("python", 1, 0),
            ("rust", 1, 0),
            ("toml", 1, 0),
            ("typescript", 1, 2)
        ]),
        "TypeScript alone: rust is detected only"
    );
    assert_eq!(s.partitions, part(&[("typescript", 2)]));
    let mut rs = common::rust_indexer(&root, &base.join("rs"));
    rs.sweep().unwrap();
    drop(rs);
    let s = status_of(&base.join("rs")).value;
    assert_eq!(
        rows(&s),
        want(&[("python", 1, 0), ("rust", 2, 2), ("typescript", 1, 0)]),
        "Rust alone: typescript is detected only"
    );
    assert_eq!(s.partitions, part(&[("rust", 2)]));
    let mut full = pair_indexer(&root, &base.join("full"));
    full.sweep().unwrap();
    drop(full);
    let s = status_of(&base.join("full")).value;
    assert_eq!(
        rows(&s),
        want(&[("python", 1, 0), ("rust", 2, 2), ("typescript", 1, 2)])
    );
    assert_eq!(s.partitions, both_partitions());
}

/// T20b: tier 0 never yields a site or an edge: one file for every extension of the table that no member owns, with realistic
/// text of several languages; and the tier-2 control (a Rust site that resolves, in the same graph).
#[test]
fn tier0_never_resolves_and_tier2_is_the_control() {
    let base = common::tmp("s5_t20b");
    let (root, data) = (base.join("root"), base.join("data"));
    let text = "def f():\n    pass\n\nf()\nint main() { f(); }\nimport f from './a';\nuse a::f;\nfn f() { f() }\nfunction f() { f(); }\n";
    common::put(&root, "Cargo.toml", "[package]\nname = 'example'\n");
    common::put(
        &root,
        "src/lib.rs",
        "mod helpers;\npub fn main() { helpers::f(); }\n",
    );
    common::put(&root, "src/helpers.rs", "pub fn f() {}\n");
    let owners = provemap_engine::markdown::mixed();
    let mut written = 0usize;
    let mut skipped = Vec::new();
    for (i, (ext, _)) in table::EXTENSIONS.iter().enumerate() {
        let path = format!("t{i}{ext}");
        let bad = ext.chars().any(|c| "<>:\"/\\|?*".contains(c)) || ext.ends_with(' ');
        if bad || owners.owner(&path).is_some() {
            skipped.push(path);
            continue;
        }
        common::put(&root, &path, text);
        written += 1;
    }
    assert!(
        written > 1_400,
        "{written} files written, skipped {skipped:?}"
    );
    let mut ix = common::indexer_with(&root, &data, provemap_engine::markdown::mixed());
    ix.sweep().unwrap();
    drop(ix);
    let answer = status_of(&data);
    let s = &answer.value;
    assert_eq!(s.index_state, "ready");
    let unowned: u64 = s
        .languages
        .iter()
        .filter(|r| r.language != "rust")
        .map(|r| r.files)
        .sum();
    assert_eq!(
        unowned as usize, written,
        "every file is admitted and counted, skipped {skipped:?}"
    );
    assert!(s.languages.len() > 300, "{} languages", s.languages.len());
    // a file of a language a member owns but this path does not (Python text under an extension that only content decides)
    // shows that member's tier by label; every other language is tier 0
    for r in &s.languages {
        let want = if r.language == "rust" {
            2
        } else {
            tier_in(&owners, &r.language)
        };
        assert_eq!(r.tier, want, "{}", r.language);
    }
    let (sites, edges, symbols, anchors): (i64, i64, i64, i64) = Reader::open(&data)
        .unwrap()
        .read(|c| {
            let q = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
            Ok((
                q("SELECT count(*) FROM sites WHERE path LIKE 't%'")?,
                q("SELECT count(*) FROM edges WHERE site_path LIKE 't%'")?,
                q("SELECT count(*) FROM symbols WHERE path LIKE 't%'")?,
                q("SELECT count(*) FROM anchors WHERE path LIKE 't%'")?,
            ))
        })
        .unwrap()
        .value;
    assert_eq!((sites, edges, symbols, anchors), (0, 0, 0, 0));
    let resolved: i64 = Reader::open(&data)
        .unwrap()
        .read(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM edges WHERE status = 'resolved' AND site_path = 'src/lib.rs'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap()
        .value;
    assert!(resolved >= 1, "the tier-2 control resolves");
}

/// A small tree for the placement tests: what discovery admits and what it must not (ignored, vendored by name, the data directory).
#[cfg(windows)]
fn placement_tree(root: &Path) {
    common::put(root, "a.py", "print(1)\n");
    common::put(root, "vendor/x.go", "package main\n");
    common::put(root, "README.txt", "hello\n");
    common::put(root, ".gitignore", "ignored.py\nnode_modules/\n");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .expect("git is installed");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "commit",
        "-q",
        "-m",
        "one",
    ]);
    common::put(root, "ignored.py", "print(2)\n");
    common::put(root, "node_modules/n.py", "print(3)\n");
}

/// T21 and T25 (Windows): the status ignores what discovery ignores, in both placements; the data directory is never counted;
/// a placed reader finds no store before a writer created one.
#[cfg(windows)]
#[test]
fn status_ignores_ignored_and_the_data_directory_and_not_created_is_unchanged() {
    let top = std::env::temp_dir()
        .join(format!("provemap-s5-{}", std::process::id()))
        .join("t21");
    let _ = std::fs::remove_dir_all(&top);
    let (inrepo, external, base) = (top.join("in"), top.join("ext"), top.join("base"));
    for d in [&inrepo, &external, &base] {
        std::fs::create_dir_all(d).unwrap();
    }
    placement_tree(&inrepo);
    placement_tree(&external);
    // data-named directories of the default placement's root hold detectable files: never walked, whatever their extension
    common::put(&external, ".provemap/x.py", "print(4)\n");
    common::put(&external, "deep/er/.PROVEMAP/y.py", "print(5)\n");
    let engine = engine_id(COMPONENTS);
    let external_placement = Placement::External { base: base.clone() };
    let not_created =
        |root: &Root, placement: &Placement| match Reader::open_placed(root, placement, &engine) {
            Err(StoreError::Placement(p)) => assert_eq!(p.reason(), Some(Reason::NotCreated)),
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("a reader opened before any writer created a store"),
        };
    let (r_in, r_ext) = (Root::new(&inrepo).unwrap(), Root::new(&external).unwrap());
    // T25: nothing exists yet, in either placement
    not_created(&r_in, &Placement::InRepository);
    not_created(&r_ext, &external_placement);
    assert!(
        !inrepo.join(".provemap").exists(),
        "a reader creates nothing"
    );
    for (root, placement) in [
        (&r_in, Placement::InRepository),
        (&r_ext, external_placement.clone()),
    ] {
        let writer = Writer::open_placed(root, &placement, &engine)
            .unwrap()
            .expect("a writer");
        let mut ix = Indexer::new(Root::new(root.path()).unwrap(), writer, full_dispatch());
        ix.sweep().unwrap();
        drop(ix);
    }
    let read = |root: &Root, placement: &Placement| {
        Reader::open_placed(root, placement, &engine)
            .unwrap()
            .read(store::language_status)
            .unwrap()
            .value
    };
    let (a, b) = (
        read(&r_in, &Placement::InRepository),
        read(&r_ext, &external_placement),
    );
    let want: Vec<(String, u64, u8)> = [
        ("go", 1, 0),
        ("python", 1, 0),
        ("text", 1, 0),
        ("typescript", 1, 2),
    ]
    .iter()
    .map(|(l, n, t)| (l.to_string(), *n, *t))
    .collect();
    assert_eq!(
        rows(&a),
        want,
        "in-repository: the engine directory (owner.record, graph.db), ignored.py and node_modules are not counted; vendor/x.go is"
    );
    assert_eq!(
        rows(&b),
        want,
        "default placement: .provemap/x.py and .PROVEMAP/y.py are not counted"
    );
    assert_eq!(a, b);
    let _ = std::fs::remove_dir_all(&top);
}

/// T23 (Windows): the manifest tree and extra spellings under a \\?\ root and a non-ASCII top directory give the status of the
/// plain root; a refusal of the form would be a finding, never a skip.
#[cfg(windows)]
#[test]
fn windows_spellings_and_roots() {
    let entries = manifest();
    let base = common::tmp("s5_t23");
    let root = base.join("root");
    write_manifest_tree(&root, &entries);
    let extras: [(&str, Vec<u8>, &str); 4] = [
        ("crlf/문서.h", b"class A {};\r\n".to_vec(), "c++"),
        ("bom.py", b"\xEF\xBB\xBFprint(1)\n".to_vec(), "python"),
        ("utf16.h", utf16(b"class A {};\n", true), "c++"),
        (
            "한글/스크립트",
            b"#!/usr/bin/env python3\r\nprint(1)\r\n".to_vec(),
            "python",
        ),
    ];
    let mut labels = expected_labels(&entries);
    for (p, bytes, language) in &extras {
        common::put(&root, p, bytes);
        labels.insert(p.to_string(), language.to_string());
    }
    // a valid extended-length path of the existing root: canonicalize gives it whatever separators the ordinary path was
    // spelled with (a forward-slash target directory included); pasting a prefix before the ordinary path would not
    let verbatim = std::fs::canonicalize(&root).unwrap();
    assert!(
        !root.to_string_lossy().starts_with(r"\\?\"),
        "the first root is an ordinary path: {root:?}"
    );
    assert!(
        verbatim.to_string_lossy().starts_with(r"\\?\"),
        "the second root has the extended-length prefix: {verbatim:?}"
    );
    let mut statuses = Vec::new();
    for (name, r) in [("plain", root.clone()), ("verbatim", verbatim)] {
        let data = base.join(name);
        let mut ix = pair_indexer(&r, &data);
        ix.sweep().unwrap();
        drop(ix);
        if let Err(e) = check_labels(&data, &labels) {
            panic!("{name}: {e}");
        }
        assert_eq!(status_counts(&data), counts_of(&labels), "{name}");
        statuses.push(status_of(&data).value);
    }
    assert_eq!(
        statuses[0], statuses[1],
        "the \\\\?\\ root gives the status of the plain root"
    );
}

/// T24: T17's tree under the four settings of S4-7 (enumeration order, one worker or many): each passes the per-file label
/// assertion and the status assertion, then one status and one dump are equal across them (the equality alone is a guard).
#[test]
fn b1_end_to_end_four_settings() {
    let entries = manifest();
    let base = common::tmp("s5_t24");
    let root = base.join("root");
    write_manifest_tree(&root, &entries);
    let expected = expected_labels(&entries);
    let mut first: Option<(store::LanguageStatus, String)> = None;
    for (name, enumeration, workers) in [
        ("sorted-1", Enumeration::Sorted, Some(1)),
        ("sorted-n", Enumeration::Sorted, None),
        ("reversed-1", Enumeration::Reversed, Some(1)),
        ("reversed-n", Enumeration::Reversed, None),
    ] {
        let data = base.join(name);
        let mut ix = common::indexer_with(&root, &data, manifest_dispatch());
        ix.enumeration = enumeration;
        ix.workers = workers;
        ix.sweep().unwrap();
        drop(ix);
        if let Err(e) = check_labels(&data, &expected) {
            panic!("{name}: {e}");
        }
        let answer = check_status(&data, &entries).unwrap_or_else(|e| panic!("{name}: {e}"));
        let now = (answer.value, common::raw_dump(&data));
        let baseline = first.get_or_insert_with(|| now.clone());
        assert!(
            baseline.0 == now.0,
            "{name}: the status differs from the first setting's"
        );
        assert!(
            baseline.1 == now.1,
            "{name}: the dump differs from the first setting's"
        );
    }
}

/// T26: the edges of the status: no partitions yet; an empty ready graph; malformed or out-of-range metadata; a stored language
/// that no id, partition or "unknown" explains.
#[test]
fn status_edges() {
    let base = common::tmp("s5_t26");
    // (a) a database made by the writer before its first committed sweep: no meta.partitions
    let a = base.join("a");
    drop(Writer::open(&a).unwrap().expect("a writer"));
    let s = status_of(&a).value;
    assert!(s.partitions.is_empty() && s.languages.is_empty(), "{s:?}");
    assert_eq!(s.index_state, "building");
    // rows without a recorded partition set are never given a tier
    let raw = |dir: &Path| rusqlite::Connection::open(dir.join("graph.db")).unwrap();
    let add_file = |dir: &Path, path: &str, language: &str| {
        raw(dir)
            .execute(
                "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges)
                 VALUES (?1, ?2, 'utf-8', 1, 0, 'h', 'ok', '[]')",
                [path, language],
            )
            .unwrap();
    };
    add_file(&a, "x.py", "python");
    let s = status_of(&a).value;
    assert!(s.partitions.is_empty() && s.languages.is_empty(), "{s:?}");
    // (b) an empty root after a complete sweep
    let (root_b, data_b) = (base.join("root_b"), base.join("b"));
    std::fs::create_dir_all(&root_b).unwrap();
    let mut ix = pair_indexer(&root_b, &data_b);
    ix.sweep().unwrap();
    drop(ix);
    let s = status_of(&data_b).value;
    assert!(s.languages.is_empty(), "{s:?}");
    assert_eq!(s.index_state, "ready");
    assert_eq!(s.partitions, both_partitions());
    // (c) malformed metadata and a stored language nothing explains
    let c = base.join("c");
    drop(Writer::open(&c).unwrap().expect("a writer"));
    let set = |dir: &Path, text: &str| {
        raw(dir)
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('partitions', ?1)",
                [text],
            )
            .unwrap();
    };
    let corrupt =
        |dir: &Path, what: &str| match Reader::open(dir).unwrap().read(store::language_status) {
            Err(StoreError::Corrupt(m)) => m,
            other => panic!("{what}: expected Corrupt, got {other:?}"),
        };
    for text in [
        "[\"rust\"]",
        "{\"rust\":9}",
        "{\"rust\":-1}",
        "{\"rust\":\"2\"}",
        "{\"rust\":2.5}",
        "not json",
        "null",
    ] {
        set(&c, text);
        let m = corrupt(&c, text);
        assert!(m.contains("meta.partitions"), "{text}: {m}");
    }
    set(&c, "{\"rust\":2}");
    add_file(&c, "a.rs", "rust");
    add_file(&c, "b.go", "go");
    add_file(&c, "c.zz", "unknown");
    let s = status_of(&c).value;
    assert_eq!(
        rows(&s),
        [
            ("go".to_string(), 1, 0),
            ("rust".to_string(), 1, 2),
            ("unknown".to_string(), 1, 0)
        ]
    );
    assert_eq!(s.languages[2].kind, None);
    add_file(&c, "d.zz", "no such language");
    let m = corrupt(&c, "a stored language outside the ids");
    assert!(m.contains("no such language"), "{m}");
}

// ================================================================ S5 follow-up 218: partition record and row integrity
//
// Design revision 3 (.scratch/s5-notes/integrity-design.md), tests I1 to I6 (I7, the query-plan guard, is a unit test in
// store.rs). Every fixture is a fresh disposable store; the faults are made with raw SQL on it and nothing else is touched.
// A case that fails is collected, so one red run shows every case.

use provemap_engine::toy::Toy;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The retained-proof fixture of the analysis probes: a Cargo manifest, a Rust module and its caller, a TypeScript file.
const RETAINED: [(&str, &str); 4] = [
    ("Cargo.toml", "[package]\nname = 'example'\n"),
    (
        "src/lib.rs",
        "mod helpers;\npub fn main() { helpers::f(); }\n",
    ),
    ("src/helpers.rs", "pub fn f() {}\n"),
    ("a.ts", "export function b() {}\n"),
];

fn put_files(root: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(root).unwrap();
    for (path, text) in files {
        common::put(root, path, text);
    }
}

/// A writer and Indexer on an existing store.
fn writer_on<E: Extractor>(root: &Path, data: &Path, extractor: E) -> Indexer<E> {
    Indexer::new(
        Root::new(root).unwrap(),
        Writer::open(data).unwrap().expect("a writer"),
        extractor,
    )
}

/// An intact Rust graph of the retained fixture (two resolved Rust edges), in new directories under base.
fn retained_graph(base: &Path) -> (PathBuf, PathBuf) {
    let (root, data) = (base.join("root"), base.join("data"));
    put_files(&root, &RETAINED);
    let mut ix = common::rust_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    (root, data)
}

fn raw_db(data: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(data.join("graph.db")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c
}

/// Deletes meta.partitions of a disposable store, as the probes did.
fn lose_record(data: &Path) {
    let n = raw_db(data)
        .execute("DELETE FROM meta WHERE key = 'partitions'", [])
        .unwrap();
    assert_eq!(n, 1, "the record was there");
}

fn restamp(data: &Path, text: &str) {
    let n = raw_db(data)
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = 'partitions'",
            [text],
        )
        .unwrap();
    assert_eq!(n, 1, "the record was there");
}

/// What a refusal must leave as found: epoch, version, every meta row, the canonical dump and the row counts.
#[derive(Debug, PartialEq, Eq)]
struct Snap {
    epoch: String,
    version: u64,
    meta: Vec<(String, String)>,
    dump: String,
    counts: Vec<(String, i64)>,
}

fn snap(data: &Path) -> Snap {
    let a = Reader::open(data)
        .unwrap()
        .read(|c| {
            let mut meta = Vec::new();
            {
                let mut s = c.prepare("SELECT key, quote(value) FROM meta ORDER BY key")?;
                let rows =
                    s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                for row in rows {
                    meta.push(row?);
                }
            }
            let mut counts = Vec::new();
            for (name, sql) in [
                ("files", "SELECT count(*) FROM files"),
                ("symbols", "SELECT count(*) FROM symbols"),
                ("sites", "SELECT count(*) FROM sites"),
                ("anchors", "SELECT count(*) FROM anchors"),
                ("edges", "SELECT count(*) FROM edges"),
                ("edge_targets", "SELECT count(*) FROM edge_targets"),
                (
                    "resolved",
                    "SELECT count(*) FROM edges WHERE status = 'resolved'",
                ),
                (
                    "rust_symbols",
                    "SELECT count(*) FROM symbols WHERE language = 'rust'",
                ),
            ] {
                counts.push((
                    name.to_string(),
                    c.query_row(sql, [], |r| r.get::<_, i64>(0))?,
                ));
            }
            Ok((meta, counts))
        })
        .unwrap();
    Snap {
        epoch: a.db_epoch,
        version: a.graph_version,
        meta: a.value.0,
        counts: a.value.1,
        dump: common::raw_dump(data),
    }
}

fn count_of(s: &Snap, name: &str) -> i64 {
    s.counts.iter().find(|c| c.0 == name).unwrap().1
}

/// Records, instead of panicking, that a refusal changed something it must leave as found.
fn unchanged(data: &Path, before: &Snap, what: &str, bad: &mut Vec<String>) {
    let now = snap(data);
    if &now != before {
        bad.push(format!(
            "{what}: the graph changed: epoch {} -> {}, version {} -> {}, meta equal {}, dump equal {}, counts {:?} -> {:?}",
            before.epoch,
            now.epoch,
            before.version,
            now.version,
            now.meta == before.meta,
            now.dump == before.dump,
            before.counts,
            now.counts
        ));
    }
}

fn status_result(data: &Path) -> store::Result<store::LanguageStatus> {
    Reader::open(data)
        .unwrap()
        .read(store::language_status)
        .map(|a| a.value)
}

/// The refusal must be a Corrupt naming the rule, not any error.
fn expect_corrupt<T: std::fmt::Debug>(
    result: store::Result<T>,
    what: &str,
    needle: &str,
    bad: &mut Vec<String>,
) {
    match result {
        Err(StoreError::Corrupt(m)) if m.contains(needle) => {}
        other => bad.push(format!(
            "{what}: expected Corrupt containing {needle:?}, got {other:?}"
        )),
    }
}

fn expect_invalid<T: std::fmt::Debug>(
    result: store::Result<T>,
    what: &str,
    needle: &str,
    bad: &mut Vec<String>,
) {
    match result {
        Err(StoreError::Invalid(m)) if m.contains(needle) => {}
        other => bad.push(format!(
            "{what}: expected Invalid containing {needle:?}, got {other:?}"
        )),
    }
}

fn rust_only() -> BTreeMap<String, u8> {
    BTreeMap::from([("rust".to_string(), 2)])
}

/// I1: a published graph whose partition record is gone is Corrupt in the status, never empty or ready.
#[test]
fn lost_record_on_a_published_graph_is_corrupt_in_status() {
    let base = common::tmp("s5_i1");
    let mut bad = Vec::new();
    // three published states: ready with files, building (queued work), empty and ready
    let ready = retained_graph(&base.join("ready")).1;
    let building = {
        let (root, data) = retained_graph(&base.join("building"));
        let mut ix = writer_on(&root, &data, Rust);
        ix.writer().set_queue(&["src/lib.rs".to_string()]).unwrap();
        drop(ix);
        data
    };
    let empty = {
        let (root, data) = (
            base.join("empty").join("root"),
            base.join("empty").join("data"),
        );
        fs::create_dir_all(&root).unwrap();
        let mut ix = common::rust_indexer(&root, &data);
        ix.sweep().unwrap();
        drop(ix);
        data
    };
    // controls: the same three states with the record intact
    for (name, data, state, files) in [
        ("ready", &ready, "ready", true),
        ("building", &building, "building", true),
        ("empty", &empty, "ready", false),
    ] {
        let a = status_of(data);
        let s = &a.value;
        if a.graph_version == 0
            || s.index_state != state
            || s.partitions != rust_only()
            || s.languages.is_empty() == files
        {
            bad.push(format!("control {name}: {a:?}"));
        }
    }
    for (name, data) in [
        ("ready", &ready),
        ("building", &building),
        ("empty", &empty),
    ] {
        lose_record(data);
        expect_corrupt(status_result(data), name, "meta.partitions", &mut bad);
    }
    // controls: before the first publication the status is empty, with or without rows, and a record that was never there
    // is no record that was lost
    let v0 = base.join("v0");
    drop(Writer::open(&v0).unwrap().expect("a writer"));
    let empty_building = |what: &str, bad: &mut Vec<String>| match status_result(&v0) {
        Ok(s)
            if s.partitions.is_empty() && s.languages.is_empty() && s.index_state == "building" => {
        }
        other => bad.push(format!("control {what}: {other:?}")),
    };
    empty_building("version 0", &mut bad);
    raw_db(&v0)
        .execute(
            "INSERT INTO files (path, language, encoding, size, mtime_ns, hash, parse_status, error_ranges)
             VALUES ('x.py', 'python', 'utf-8', 1, 0, 'h', 'ok', '[]')",
            [],
        )
        .unwrap();
    empty_building("version 0 with a raw row", &mut bad);
    raw_db(&v0)
        .execute(
            "INSERT INTO meta (key, value) VALUES ('partitions', '{}')",
            [],
        )
        .unwrap();
    lose_record(&v0);
    empty_building("version 0 whose record was deleted", &mut bad);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A retained-proof graph whose record is lost, with its snapshot.
fn lost_graph(base: &Path, name: &str) -> (PathBuf, PathBuf, Snap) {
    let (root, data) = retained_graph(&base.join(name));
    lose_record(&data);
    let before = snap(&data);
    (root, data, before)
}

/// I2: with the record lost, every writer is refused with Corrupt and the graph, its version and epoch are left as found.
#[test]
fn lost_record_refuses_every_writer_and_changes_nothing() {
    let base = common::tmp("s5_i2");
    let mut bad = Vec::new();
    let (_, _, pre) = lost_graph(&base, "pre");
    assert_eq!(
        count_of(&pre, "resolved"),
        2,
        "the fixture has two resolved edges"
    );
    assert!(count_of(&pre, "rust_symbols") > 0);
    type Attempt = Box<dyn Fn(&Path, &Path) -> store::Result<Option<u64>>>;
    let cases: Vec<(&str, Attempt)> = vec![
        // the graph is unchanged: only the attempt-start check can refuse these (apply returns before its transaction)
        (
            "same writer, sweep of an unchanged graph",
            Box::new(|r, d| writer_on(r, d, Rust).sweep().map(|x| x.version)),
        ),
        (
            "same writer, rehash of an unchanged graph",
            Box::new(|r, d| writer_on(r, d, Rust).rehash().map(|x| x.version)),
        ),
        (
            "same writer, update of an unchanged file",
            Box::new(|r, d| {
                writer_on(r, d, Rust)
                    .update(&["src/lib.rs".to_string()])
                    .map(|x| x.version)
            }),
        ),
        // another set: the attempt would publish
        (
            "TypeScript writer",
            Box::new(|r, d| {
                writer_on(r, d, TypeScript::default())
                    .sweep()
                    .map(|x| x.version)
            }),
        ),
        (
            "Rust and TypeScript dispatch",
            Box::new(|r, d| writer_on(r, d, full_dispatch()).sweep().map(|x| x.version)),
        ),
    ];
    for (i, (what, attempt)) in cases.iter().enumerate() {
        let (root, data, before) = lost_graph(&base, &format!("case{i}"));
        expect_corrupt(attempt(&root, &data), what, "meta.partitions", &mut bad);
        if partitions_text(&data).is_some() {
            bad.push(format!("{what}: a partition record was stamped"));
        }
        unchanged(&data, &before, what, &mut bad);
    }
    // controls: an intact graph is written as before, and refused as before when the set differs
    let (root, data) = retained_graph(&base.join("intact"));
    match writer_on(&root, &data, Rust).sweep() {
        Ok(r) if r.version.is_none() => {}
        other => bad.push(format!(
            "control: an intact unchanged sweep: {:?}",
            other.map(|r| r.version)
        )),
    }
    common::put(&root, "src/helpers.rs", "pub fn f() {}\npub fn g() {}\n");
    match writer_on(&root, &data, Rust).sweep() {
        Ok(r) if r.version == Some(2) => {}
        other => bad.push(format!(
            "control: an intact edit publishes version 2: {:?}",
            other.map(|r| r.version)
        )),
    }
    let before = snap(&data);
    expect_invalid(
        writer_on(&root, &data, TypeScript::default())
            .sweep()
            .map(|r| r.version),
        "control: an intact graph and the TypeScript writer",
        "the graph was built by the partitions",
        &mut bad,
    );
    unchanged(
        &data,
        &before,
        "control: an intact graph and the TypeScript writer",
        &mut bad,
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// An extractor that deletes meta.partitions once, during extraction (outside any transaction), after the attempt-start check.
struct LoseRecord<E>(E, PathBuf, Arc<AtomicUsize>);

impl<E: Extractor> Extractor for LoseRecord<E> {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn tier(&self) -> u8 {
        self.0.tier()
    }
    fn owner(&self, path: &str) -> Option<&'static str> {
        self.0.owner(path)
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        self.0.language(path)
    }
    fn extract(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> provemap_engine::index::Extraction {
        if self.2.load(Ordering::SeqCst) == 0 {
            // a failed delete is not counted; the test asserts the count
            if let Ok(n) = raw_db(&self.1).execute("DELETE FROM meta WHERE key = 'partitions'", [])
            {
                self.2.fetch_add(n, Ordering::SeqCst);
            }
        }
        self.0.extract(language, path, text)
    }
    fn reset_resolution_cache(&self) {
        self.0.reset_resolution_cache()
    }
    fn resolve(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        self.0.resolve(conn, site)
    }
    fn resolve_in(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
        foreign: &provemap_engine::index::Foreign,
    ) -> store::Result<provemap_engine::model::Edge> {
        self.0.resolve_in(conn, site, foreign)
    }
    fn importers(
        &self,
        conn: &rusqlite::Connection,
        changed: &[provemap_engine::index::SymbolChange],
        files: &[String],
    ) -> store::Result<provemap_engine::index::Reach> {
        self.0.importers(conn, changed, files)
    }
    fn resolution_input(&self, path: &str) -> bool {
        self.0.resolution_input(path)
    }
    fn walk_input(&self, path: &str) -> bool {
        self.0.walk_input(path)
    }
    fn packages(
        &self,
        root: &provemap_engine::confine::Root,
        rel: &str,
        hidden: provemap_engine::discover::Hidden,
    ) -> std::io::Result<Option<serde_json::Value>> {
        self.0.packages(root, rel, hidden)
    }
    fn ancestor_packages(&self) -> bool {
        self.0.ancestor_packages()
    }
    fn path_dependents(
        &self,
        conn: &rusqlite::Connection,
        changed: &[provemap_engine::index::SymbolChange],
        files: &[String],
    ) -> store::Result<provemap_engine::index::Reach> {
        self.0.path_dependents(conn, changed, files)
    }
}

/// I2b: a record lost after the attempt-start check passed (during extraction) is refused when the attempt would publish.
#[test]
fn loss_during_an_attempt_is_refused_at_commit() {
    let base = common::tmp("s5_i2b");
    let mut bad = Vec::new();
    let (root, data) = retained_graph(&base);
    let intact = snap(&data);
    common::put(&root, "src/helpers.rs", "pub fn f() {}\npub fn g() {}\n");
    let fired = Arc::new(AtomicUsize::new(0));
    let mut ix = writer_on(&root, &data, LoseRecord(Rust, data.clone(), fired.clone()));
    let result = ix.sweep().map(|r| r.version);
    drop(ix);
    assert_eq!(
        fired.load(Ordering::SeqCst),
        1,
        "the hook deleted the record once"
    );
    expect_corrupt(
        result,
        "a record lost during extraction",
        "meta.partitions",
        &mut bad,
    );
    if partitions_text(&data).is_some() {
        bad.push("a partition record was stamped".to_string());
    }
    // the graph is as the intact one, but for the lost record
    let now = snap(&data);
    let mut meta = intact.meta.clone();
    meta.retain(|m| m.0 != "partitions");
    if now.epoch != intact.epoch
        || now.version != intact.version
        || now.meta != meta
        || now.dump != intact.dump
        || now.counts != intact.counts
    {
        bad.push(format!(
            "the graph changed: version {} -> {}, counts {:?} -> {:?}",
            intact.version, now.version, intact.counts, now.counts
        ));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// I3: after the refusal, the explicit rebuild and a full sweep equal a fresh build of the same files, under a new epoch.
#[test]
fn recovery_after_the_refusal_equals_a_fresh_build() {
    let base = common::tmp("s5_i3");
    let (root, data, before) = lost_graph(&base, "lost");
    let mut bad = Vec::new();
    expect_corrupt(
        writer_on(&root, &data, TypeScript::default())
            .sweep()
            .map(|r| r.version),
        "the refusal",
        "meta.partitions",
        &mut bad,
    );
    unchanged(&data, &before, "the refusal", &mut bad);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let mut writer = Writer::open(&data).unwrap().expect("a writer");
    writer.rebuild().unwrap();
    let mut ix = Indexer::new(Root::new(&root).unwrap(), writer, TypeScript::default());
    ix.sweep().unwrap();
    drop(ix);
    let want = common::ts_full_dump(&root, &base.join("fresh"));
    assert_eq!(
        common::dump(&data),
        want,
        "the recovered graph equals a fresh build"
    );
    let after = snap(&data);
    assert_ne!(after.epoch, before.epoch, "a new epoch");
    assert_eq!(count_of(&after, "resolved"), 0, "no retained Rust proof");
    let s = status_of(&data).value;
    assert_eq!(
        s.partitions,
        BTreeMap::from([("typescript".to_string(), 2)])
    );
    assert!(
        s.languages
            .iter()
            .any(|l| l.language == "rust" && l.tier == 0),
        "{s:?}"
    );
}

/// The reader is asked first (no writer is opened after the restamp until it has answered), then the writer of that set; both
/// must refuse with the rule's wording and leave the graph as found.
fn refused(
    what: &str,
    data: &Path,
    needle: &str,
    bad: &mut Vec<String>,
    writer: &dyn Fn() -> store::Result<Option<u64>>,
) {
    let before = snap(data);
    expect_corrupt(status_result(data), &format!("{what}: status"), needle, bad);
    expect_corrupt(writer(), &format!("{what}: writer"), needle, bad);
    unchanged(data, &before, what, bad);
}

/// I4: a graph whose rows contradict its partition set is refused by the reader first, then by the writer of that set.
#[test]
fn restamped_graph_is_refused_by_reader_and_writer() {
    let base = common::tmp("s5_i4");
    let mut bad = Vec::new();
    let v1 = "no partition owns that language";
    let v2 = "tier of that language is below 2";
    // (a) the probe's signature: two resolved Rust edges under a set without Rust
    let (root, data) = retained_graph(&base.join("a"));
    restamp(&data, r#"{"typescript":2}"#);
    refused("(a) two resolved edges", &data, v1, &mut bad, &|| {
        writer_on(&root, &data, TypeScript::default())
            .sweep()
            .map(|r| r.version)
    });
    // (b) V1 alone: a Rust symbol, no site and no resolved edge, under a set without Rust
    let (root, data) = (base.join("b").join("root"), base.join("b").join("data"));
    put_files(
        &root,
        &[
            ("lib.rs", "pub fn a() {}\n"),
            ("main.ts", "export function b() {}\n"),
        ],
    );
    let mut ix = common::rust_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    let pre = snap(&data);
    if count_of(&pre, "rust_symbols") != 1
        || count_of(&pre, "resolved") != 0
        || count_of(&pre, "sites") != 0
    {
        bad.push(format!("fixture (b): {:?}", pre.counts));
    }
    restamp(&data, r#"{"typescript":2}"#);
    refused("(b) a symbol only", &data, v1, &mut bad, &|| {
        writer_on(&root, &data, TypeScript::default())
            .sweep()
            .map(|r| r.version)
    });
    // a Rust writer is a different set: valid but different, Invalid, not the witness of V1
    let before = snap(&data);
    expect_invalid(
        writer_on(&root, &data, Rust).sweep().map(|r| r.version),
        "(b) the Rust writer",
        "the graph was built by the partitions",
        &mut bad,
    );
    unchanged(&data, &before, "(b) the Rust writer", &mut bad);
    // (c) V2: resolved Rust edges under a set that gives Rust tier 1
    let (root, data) = retained_graph(&base.join("c"));
    restamp(&data, r#"{"rust":1}"#);
    refused(
        "(c) tier 1 with resolved edges",
        &data,
        v2,
        &mut bad,
        &|| {
            writer_on(&root, &data, Tiered(Rust, 1))
                .sweep()
                .map(|r| r.version)
        },
    );
    // controls: graphs that are what they say read and publish
    let (root, data) = (base.join("ts").join("root"), base.join("ts").join("data"));
    put_files(&root, &RETAINED);
    let mut ix = common::ts_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    match status_result(&data) {
        Ok(s)
            if s.partitions == BTreeMap::from([("typescript".to_string(), 2)])
                && s.languages
                    .iter()
                    .any(|l| l.language == "rust" && l.tier == 0 && l.files > 0) => {}
        other => bad.push(format!(
            "control TypeScript alone with .rs files: {other:?}"
        )),
    }
    common::put(
        &root,
        "a.ts",
        "export function b() {}\nexport function c() {}\n",
    );
    match writer_on(&root, &data, TypeScript::default()).sweep() {
        Ok(r) if r.version.is_some() => {}
        other => bad.push(format!(
            "control TypeScript alone publishes: {:?}",
            other.map(|r| r.version)
        )),
    }
    let (root, data) = (
        base.join("mixed").join("root"),
        base.join("mixed").join("data"),
    );
    put_files(&root, &RETAINED);
    let mut ix = pair_indexer(&root, &data);
    ix.sweep().unwrap();
    drop(ix);
    match status_result(&data) {
        Ok(s) if s.partitions == both_partitions() => {}
        other => bad.push(format!("control Rust and TypeScript: {other:?}")),
    }
    common::put(
        &root,
        "a.ts",
        "export function b() {}\nexport function c() {}\n",
    );
    match writer_on(&root, &data, full_dispatch()).sweep() {
        Ok(r) if r.version.is_some() => {}
        other => bad.push(format!(
            "control Rust and TypeScript publishes: {:?}",
            other.map(|r| r.version)
        )),
    }
    let (root, data) = (
        base.join("tier1").join("root"),
        base.join("tier1").join("data"),
    );
    put_files(
        &root,
        &[
            ("a.toy2", "use x\n"),
            ("e.toy2", "def y\n"),
            ("f.toy2", "def y\n"),
            ("g.toy2", "use y\n"),
        ],
    );
    let mut ix = common::indexer_with(&root, &data, Tiered(common::Toy2, 1));
    ix.sweep().unwrap();
    drop(ix);
    match status_result(&data) {
        Ok(s)
            if s.partitions == BTreeMap::from([("toy2".to_string(), 1)])
                && s.languages
                    .iter()
                    .any(|l| l.language == "toy2" && l.tier == 1 && l.files == 4) => {}
        other => bad.push(format!(
            "control tier-1 member with unresolved and candidate edges: {other:?}"
        )),
    }
    match writer_on(&root, &data, Tiered(common::Toy2, 1)).sweep() {
        Ok(_) => {}
        other => bad.push(format!(
            "control tier-1 member sweeps: {:?}",
            other.map(|r| r.version)
        )),
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// I5: a partition name repeated in the record is Corrupt, whatever its tiers, and no contradictory status is answered.
#[test]
fn duplicate_partition_names_are_corrupt() {
    let base = common::tmp("s5_i5");
    let mut bad = Vec::new();
    let (root, data) = retained_graph(&base);
    for text in [
        r#"{"rust":2,"rust":0}"#,
        r#"{"rust":2,"rust":2}"#,
        r#"{"rust":9,"rust":2}"#,
        r#"{"rust":2,"r\u0075st":0}"#,
    ] {
        restamp(&data, text);
        expect_corrupt(status_result(&data), text, "meta.partitions", &mut bad);
    }
    // controls: another set with no repeated name, in either key order, reads the same
    let mut seen = Vec::new();
    for text in [
        r#"{"rust":2,"typescript":2}"#,
        r#"{"typescript":2,"rust":2}"#,
    ] {
        restamp(&data, text);
        match status_result(&data) {
            Ok(s) if s.partitions == both_partitions() => seen.push(s),
            other => bad.push(format!("control {text}: {other:?}")),
        }
    }
    if seen.len() == 2 && seen[0] != seen[1] {
        bad.push("control: the key order changed the status".to_string());
    }
    // the writer: a repeated name is not the canonical text, so it is refused as a different set, and nothing is changed
    restamp(&data, r#"{"rust":2,"rust":0}"#);
    let before = snap(&data);
    expect_invalid(
        writer_on(&root, &data, Rust).sweep().map(|r| r.version),
        "the writer over a repeated name",
        "the graph was built by the partitions",
        &mut bad,
    );
    unchanged(&data, &before, "the writer over a repeated name", &mut bad);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Two members of one name: a programming error of a composite, not of Dispatch (which asserts).
struct Twins(Toy, Toy);

impl Extractor for Twins {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        self.0.language(path)
    }
    fn extract(
        &self,
        language: &str,
        path: &str,
        text: &str,
    ) -> provemap_engine::index::Extraction {
        self.0.extract(language, path, text)
    }
    fn resolve(
        &self,
        conn: &rusqlite::Connection,
        site: &provemap_engine::index::SiteRow,
    ) -> store::Result<provemap_engine::model::Edge> {
        self.0.resolve(conn, site)
    }
    fn members(&self) -> Vec<&dyn Extractor> {
        vec![&self.0, &self.1]
    }
}

/// I6: members of one name are refused before anything is stamped.
#[test]
fn members_of_one_name_are_refused_before_stamping() {
    let base = common::tmp("s5_i6");
    let (root, data) = (base.join("root"), base.join("data"));
    common::put(&root, "a.toy", "def x\n");
    let mut ix = common::indexer_with(&root, &data, Twins(Toy, Toy));
    let result = ix.sweep().map(|r| r.version);
    drop(ix);
    let mut bad = Vec::new();
    expect_invalid(
        result,
        "a composite with two members of one name",
        "two members",
        &mut bad,
    );
    if partitions_text(&data).is_some() {
        bad.push("a partition record was stamped".to_string());
    }
    let s = snap(&data);
    if s.version != 0 || count_of(&s, "files") != 0 {
        bad.push(format!(
            "the graph changed: version {}, counts {:?}",
            s.version, s.counts
        ));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
