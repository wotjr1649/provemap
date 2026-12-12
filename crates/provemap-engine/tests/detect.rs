//! 0002 S5, the Linguist data, its converter and the committed table (design S5-9 to S5-13, tests D1 to D9). This is the one
//! test binary of the step; the detector and the graph tests of the next steps are added to it.

#[path = "detect/convert.rs"]
mod convert;

use convert::{
    CTest, HTest, Sources, convert, read_generic, read_heuristics, read_languages, translate, union,
};
use provemap_engine::detect::{self, DETECTOR_VERSION, Kind, Test, build_regex, table};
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
