//! The grouped history form, Markdown corpora and the scoped cross-entry rules (design 224 revision 4, S6A.1).
//! Written through `parse`, `listed`, `held_out` and `Corpus::pins/pairs`; the three older tests in the parent
//! module are untouched.

use super::*;

fn h(c: char, n: usize) -> String {
    c.to_string().repeat(n)
}

/// A commit or digest made of one repeated character.
fn sha(c: char) -> String {
    h(c, 40)
}

/// One corpus entry as TOML text; every field can be changed before `text()`.
#[derive(Clone)]
struct E {
    id: String,
    language: String,
    repo: String,
    commit: char,
    digest: char,
    /// raw lines placed right after `tree_digest`
    extra: String,
    licence: String,
    reviewer: String,
    reviewed: String,
    held_out: bool,
    batch: u32,
    history: String,
}

fn rust(id: &str, n: char) -> E {
    E {
        id: id.into(),
        language: "rust".into(),
        repo: format!("https://github.com/o/{id}"),
        commit: n,
        digest: n,
        extra: String::new(),
        licence: "MIT".into(),
        reviewer: "r".into(),
        reviewed: "2026-12-14".into(),
        held_out: false,
        batch: 2,
        history: String::new(),
    }
}

/// A Markdown entry whose id follows the header convention for repository `name`.
fn markdown(name: &str, n: char) -> E {
    E {
        id: format!("markdown-{name}"),
        language: "markdown".into(),
        repo: format!("https://github.com/o/{name}"),
        ..rust("x", n)
    }
}

impl E {
    fn alt(mut self, c: char) -> Self {
        self.extra = format!(
            "alt_commit = \"{}\"\nalt_tree_digest = \"{}\"\n",
            sha(c),
            h(c, 64)
        );
        self
    }
    fn history(mut self, text: &str) -> Self {
        self.history = text.into();
        self
    }
    fn held(mut self) -> Self {
        self.held_out = true;
        self
    }
    fn text(&self) -> String {
        format!(
            "[[corpus]]\nid = \"{}\"\nlanguage = \"{}\"\nrepository = \"{}\"\ncommit = \"{}\"\ntree_digest = \"{}\"\n{}\
             licence = \"{}\"\nheld_out = {}\nbatch = {}\nexecutes = []\nstripped = []\nreviewer = \"{}\"\nreviewed = {}\n{}",
            self.id,
            self.language,
            self.repo,
            sha(self.commit),
            h(self.digest, 64),
            self.extra,
            self.licence,
            self.held_out,
            self.batch,
            self.reviewer,
            self.reviewed,
            self.history
        )
    }
}

fn list(entries: &[E]) -> String {
    entries.iter().map(E::text).collect()
}

fn endpoint(c: char) -> String {
    format!(
        "[[corpus.history.endpoint]]\ncommit = \"{}\"\ntree_digest = \"{}\"\nlicence = \"MIT\"\nexecutes = []\nstripped = [\"AGENTS.md\"]\n\
         reviewer = \"e\"\nreviewed = 2026-12-15\n",
        sha(c),
        h(c, 64)
    )
}

fn pair(before: &str, after: &str) -> String {
    format!("[[corpus.history.pair]]\nbefore = \"{before}\"\nafter = \"{after}\"\n")
}

/// A valid project with two endpoints (2, 3) and the pairs 1-2 and 2-3.
fn with_history(id: &str) -> E {
    rust(id, '1').history(&format!(
        "{}{}{}{}",
        endpoint('2'),
        endpoint('3'),
        pair(&sha('1'), &sha('2')),
        pair(&sha('2'), &sha('3'))
    ))
}

fn ok(entries: &[E]) -> Vec<Corpus> {
    parse(&list(entries)).unwrap_or_else(|e| panic!("{e:#}\n{}", list(entries)))
}

#[track_caller]
fn refused(text: &str, phrase: &str) {
    let err = parse(text).expect_err(text).to_string();
    assert!(
        err.contains(phrase),
        "expected {phrase:?} in {err:?}\n{text}"
    );
}

#[track_caller]
fn bad(entries: &[E], phrase: &str) {
    refused(&list(entries), phrase);
}

/// Collects every failing row, so one run shows which rows fail and not only the first.
#[derive(Default)]
struct Rows(Vec<String>);

impl Rows {
    fn refused(&mut self, label: &str, text: &str, phrase: &str) {
        match parse(text) {
            Err(e) if e.to_string().contains(phrase) => {}
            Err(e) => self
                .0
                .push(format!("{label}: expected {phrase:?}, got {e}")),
            Ok(_) => self.0.push(format!(
                "{label}: expected {phrase:?}, but the list was accepted"
            )),
        }
    }
    fn refused_any(&mut self, label: &str, text: &str) {
        if parse(text).is_ok() {
            self.0.push(format!("{label}: the list was accepted"));
        }
    }
    fn bad(&mut self, entries: &[E], phrase: &str) {
        let label = entries
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>()
            .join("+");
        self.refused(&label, &list(entries), phrase);
    }
    /// A refusal that must hold in both list orders.
    fn both_ways(&mut self, a: &E, b: &E, phrase: &str) {
        self.bad(&[a.clone(), b.clone()], phrase);
        self.bad(&[b.clone(), a.clone()], phrase);
    }
    fn done(self) {
        assert!(
            self.0.is_empty(),
            "{} rows failed:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

#[test]
fn legacy_only_lists_are_unchanged() {
    // arbitrary ids, one dummy commit and digest everywhere, the same repository twice, a blank licence and a
    // time-only review date: all valid today and still valid
    let mut a = rust("Weird_Id", 'a');
    a.licence = " ".into();
    a.reviewed = "07:32:00".into();
    let mut b = rust("sample", 'a');
    b.repo = a.repo.clone();
    assert_eq!(ok(&[a, b, rust("a", 'a')]).len(), 3);
    // the list the a1_exit tests generate
    for language in ["rust", "typescript"] {
        let text = format!(
            "[[corpus]]\nid = 'sample'\nlanguage = '{language}'\nrepository = 'https://github.com/wotjr1649/provemap'\ncommit = '{}'\n\
             tree_digest = '{}'\nlicence = 'MIT'\nheld_out = false\nbatch = 2\nexecutes = []\nstripped = []\nreviewer = 'generated test fixture'\n\
             reviewed = 2026-12-09\n",
            h('0', 40),
            h('1', 64)
        );
        assert_eq!(parse(&text).unwrap().len(), 1);
    }
    // every old failure keeps its message (lists without new syntax)
    let mut unknown = rust("a", '1');
    unknown.language = "foo".into();
    let mut blank = rust("a", '1');
    blank.licence = String::new();
    let mut batch0 = rust("a", '1');
    batch0.batch = 0;
    let mut malformed = rust("a", '1');
    malformed.digest = 'Z';
    let mut half_alt = rust("a", '1');
    half_alt.extra = format!("alt_commit = \"{}\"\n", sha('2'));
    let cases: Vec<(String, &str)> = vec![
        (list(&[rust("a", '1'), rust("a", '2')]), "a is listed twice"),
        (list(&[unknown]), "a: unknown language foo"),
        (list(&[blank]), "a: licence and reviewer are required"),
        (list(&[batch0]), "a: batches start at 1"),
        (list(&[malformed]), "a: commit or tree_digest is malformed"),
        (
            list(&[half_alt]),
            "a: alt_commit and alt_tree_digest go together",
        ),
        (
            list(&[rust("a", '1')]).replace("executes = []", "executes = [\"zzz\"]"),
            "a: unknown executes flag zzz",
        ),
        (
            ["a", "b", "c", "d"]
                .iter()
                .map(|id| {
                    let mut e = rust(id, '1');
                    e.batch = 1;
                    e.text()
                })
                .collect(),
            "by the corpus-id hash rule",
        ),
    ];
    for (text, phrase) in cases {
        refused(&text, phrase);
    }
}

#[test]
fn new_syntax_alone_is_accepted() {
    // new syntax is accepted on purpose and then judged by the new rules; an unrelated legacy fault still fails
    assert_eq!(ok(&[markdown("docs", '1')]).len(), 1);
    assert_eq!(ok(&[with_history("p")]).len(), 1);
    let mut legacy_fault = with_history("p");
    legacy_fault.licence = String::new();
    bad(&[legacy_fault], "p: licence and reviewer are required");
    // a legacy entry keeps its own legacy-valid fields when it carries history; its endpoints are held to the new rule
    let mut lenient = with_history("p");
    lenient.licence = " ".into();
    lenient.reviewed = "07:32:00".into();
    assert_eq!(ok(&[lenient.clone()]).len(), 1);
    lenient.history = lenient
        .history
        .replacen("licence = \"MIT\"", "licence = \" \"", 1);
    bad(&[lenient], "must not be blank");
}

#[test]
fn markdown_is_a_language() {
    assert_eq!(ok(&[markdown("docs", '1')])[0].language, "markdown");
    for language in ["Markdown", "md", ""] {
        let mut e = markdown("docs", '1');
        e.language = language.into();
        bad(&[e], "unknown language");
    }
    // provenance of a Markdown entry's own fields (P1)
    let mut blank_licence = markdown("docs", '1');
    blank_licence.licence = " \t".into();
    bad(
        &[blank_licence],
        "markdown-docs: licence and reviewer must not be blank",
    );
    let mut blank_reviewer = markdown("docs", '1');
    blank_reviewer.reviewer = " ".into();
    bad(
        &[blank_reviewer],
        "markdown-docs: licence and reviewer must not be blank",
    );
    for date in ["07:32:00", "2026-12-14T07:32:00"] {
        let mut e = markdown("docs", '1');
        e.reviewed = date.into();
        if date.contains('T') {
            ok(&[e]); // a date with a time is a calendar date
        } else {
            bad(&[e], "markdown-docs: reviewed needs a calendar date");
        }
    }
    for date in ["2026-02-30", "2026-13-01"] {
        let mut e = markdown("docs", '1');
        e.reviewed = date.into();
        parse(&list(&[e])).expect_err(date);
    }
}

#[test]
fn the_hash_rule_is_unchanged() {
    let names = ["a", "b", "c", "d"];
    let first = |flags: &dyn Fn(&str) -> bool, language: &str| -> String {
        names
            .iter()
            .zip(['1', '2', '3', '4'])
            .map(|(n, c)| {
                let mut e = if language == "markdown" {
                    markdown(n, c)
                } else {
                    rust(n, c)
                };
                e.batch = 1;
                e.held_out = flags(&e.id);
                e.text()
            })
            .collect()
    };
    let probe = toml::from_str::<List>(&first(&|_| false, "markdown"))
        .unwrap()
        .corpus;
    let held = held_out(&probe, "markdown");
    assert_eq!(held.len(), 2);
    assert_eq!(
        parse(&first(&|id| held.contains(id), "markdown"))
            .unwrap()
            .len(),
        4
    );
    refused(
        &first(&|id| !held.contains(id), "markdown"),
        "by the corpus-id hash rule",
    );
    // batch 2 flags are the owner's
    let mut later = markdown("e", '2');
    later.held_out = true;
    ok(&[later]);
    // history and Markdown entries never move any language's held-out set
    let plain = ["r1", "r2", "r3"].map(|n| {
        let mut e = rust(n, '1');
        e.batch = 1;
        e
    });
    let probe = toml::from_str::<List>(&list(&plain)).unwrap().corpus;
    let before: std::collections::BTreeSet<String> = held_out(&probe, "rust")
        .into_iter()
        .map(String::from)
        .collect();
    let mut grown = vec![markdown("m", '9')];
    for (i, mut e) in plain.into_iter().enumerate() {
        e.held_out = before.contains(&e.id);
        e.commit = ['1', '2', '3'][i];
        e.digest = e.commit;
        if !e.held_out {
            let end = ['6', '7', '8'][i];
            e.history = endpoint(end) + &pair(&sha(e.commit), &sha(end));
        }
        grown.push(e);
    }
    let after: std::collections::BTreeSet<String> = held_out(&ok(&grown), "rust")
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(before, after);
}

#[test]
fn history_round_trips() {
    let mut docs = markdown("Example_Docs", '1').alt('4').history(&format!(
        "{}{}{}{}{}",
        endpoint('2'),
        endpoint('3'),
        pair(&sha('1'), &sha('2')),
        pair(&sha('2'), &sha('3')),
        pair(&sha('4'), &sha('3'))
    ));
    docs.id = "markdown-example-docs".into(); // the header convention lower-cases the name and maps _ to -
    let corpora = ok(&[docs]);
    let c = &corpora[0];
    let digests: Vec<_> = c
        .pins()
        .iter()
        .map(|p| (p.commit.to_owned(), p.digest.to_owned()))
        .collect();
    let want: Vec<_> = ['1', '4', '2', '3']
        .iter()
        .map(|n| (sha(*n), h(*n, 64)))
        .collect();
    assert_eq!(digests, want);
    let pairs = c.pairs();
    assert_eq!(pairs.len(), 3);
    let resolved: Vec<_> = pairs
        .iter()
        .map(|(b, a)| (b.unwrap().commit.to_owned(), a.unwrap().commit.to_owned()))
        .collect();
    assert_eq!(
        resolved,
        vec![
            (sha('1'), sha('2')),
            (sha('2'), sha('3')),
            (sha('4'), sha('3'))
        ]
    );
    // found by an endpoint commit under an unrelated URL, and by the repository in any spelling
    for url in [
        "https://github.com/fork/other",
        "https://github.com/o/Example_Docs",
    ] {
        assert_eq!(
            listed(&corpora, url, &sha('3')).map(|c| c.id.as_str()),
            Some("markdown-example-docs")
        );
    }
    for url in [
        "https://github.com/O/EXAMPLE_DOCS",
        "https://github.com/o/example_docs.git",
    ] {
        assert!(listed(&corpora, url, &sha('9')).is_some(), "{url}");
    }
    assert!(listed(&corpora, "https://github.com/o/other", &sha('9')).is_none());
}

/// The valid base project and the entry text of a row, edited by one replacement.
fn base() -> String {
    list(&[with_history("p")])
}

fn without_line(text: &str, field: &str) -> String {
    text.lines()
        .filter(|l| !l.starts_with(field))
        .map(|l| format!("{l}\n"))
        .collect()
}

#[test]
fn history_is_rejected_when() {
    let b = base();
    let first = |text: &str, from: &str, to: &str| text.replacen(from, to, 1);
    let two = sha('2');
    // layer, phrase, text: parser rows name the key and carry no entry id; validator rows start with the entry id
    let mut rows: Vec<(String, String)> = vec![
        // parser layer (toml and serde)
        (
            "bogus".into(),
            first(
                &b,
                "reviewed = 2026-12-15\n[[corpus.history.endpoint]]",
                "reviewed = 2026-12-14\nbogus = 1\n[[corpus.history.endpoint]]",
            ),
        ),
        (
            "bogus".into(),
            first(
                &b,
                &format!("after = \"{two}\"\n"),
                &format!("after = \"{two}\"\nbogus = 1\n"),
            ),
        ),
        (
            "bogus".into(),
            list(&[rust("p", '1').history("[corpus.history]\nbogus = 1\n")]),
        ),
        (
            "histroy".into(),
            list(&[rust("p", '1').history(&pair(&sha('1'), &two).replace("history", "histroy"))]),
        ),
        (
            "invalid type".into(),
            first(&b, &format!("commit = \"{two}\""), "commit = 5"),
        ),
        (
            "invalid type".into(),
            first(
                &b,
                "executes = []\nstripped = [\"AGENTS.md\"]",
                "executes = \"none\"\nstripped = [\"AGENTS.md\"]",
            ),
        ),
        (
            "invalid type".into(),
            first(&b, &format!("before = \"{}\"", sha('1')), "before = 5"),
        ),
        // validator layer
        (
            "p: history endpoint commit or tree_digest is malformed".into(),
            first(&b, &two, &"Z".repeat(40)),
        ),
        (
            "p: history endpoint commit or tree_digest is malformed".into(),
            first(&b, &two, &"A".repeat(40)),
        ),
        (
            "p: history endpoint commit or tree_digest is malformed".into(),
            first(&b, &two, &h('2', 39)),
        ),
        (
            "p: history endpoint commit or tree_digest is malformed".into(),
            first(&b, &two, &h('2', 41)),
        ),
        (
            "p: history endpoint commit or tree_digest is malformed".into(),
            first(&b, &h('2', 64), &h('2', 63)),
        ),
        (
            "p: history endpoint commit or tree_digest is malformed".into(),
            first(&b, &h('2', 64), &h('B', 64)),
        ),
        (
            "p: history pair commit is malformed".into(),
            list(&[rust("p", '1').history(&(endpoint('2') + &pair(&"A".repeat(40), &two)))]),
        ),
        (
            "p: history endpoint: unknown executes flag zzz".into(),
            first(
                &b,
                "executes = []\nstripped = [\"AGENTS.md\"]",
                "executes = [\"zzz\"]\nstripped = [\"AGENTS.md\"]",
            ),
        ),
        (
            "p: history endpoint licence and reviewer must not be blank".into(),
            first(
                &b,
                "licence = \"MIT\"\nexecutes",
                "licence = \"\"\nexecutes",
            ),
        ),
        (
            "p: history endpoint licence and reviewer must not be blank".into(),
            first(
                &b,
                "licence = \"MIT\"\nexecutes",
                "licence = \" \"\nexecutes",
            ),
        ),
        (
            "p: history endpoint licence and reviewer must not be blank".into(),
            first(
                &b,
                "reviewer = \"e\"\nreviewed = 2026-12-15\n[[corpus.history.endpoint]]",
                "reviewer = \"\"\nreviewed = 2026-12-15\n[[corpus.history.endpoint]]",
            ),
        ),
        (
            "p: history endpoint licence and reviewer must not be blank".into(),
            first(
                &b,
                "reviewer = \"e\"\nreviewed = 2026-12-15\n[[corpus.history.endpoint]]",
                "reviewer = \"  \"\nreviewed = 2026-12-15\n[[corpus.history.endpoint]]",
            ),
        ),
        (
            "p: history endpoint reviewed needs a calendar date".into(),
            first(
                &b,
                "reviewed = 2026-12-15\n[[corpus.history.endpoint]]",
                "reviewed = 07:32:00\n[[corpus.history.endpoint]]",
            ),
        ),
        (
            "pinned twice".into(),
            list(&[
                rust("p", '1').history(&(endpoint('1') + &endpoint('2') + &pair(&sha('1'), &two)))
            ]),
        ),
        ("pinned twice".into(), list(&[with_history("p").alt('2')])),
        (
            "pinned twice".into(),
            list(&[
                rust("p", '1').history(&(endpoint('2') + &endpoint('2') + &pair(&sha('1'), &two)))
            ]),
        ),
        (
            "pinned twice".into(),
            list(&[rust("p", '1')
                .alt('1')
                .history(&(endpoint('2') + &pair(&sha('1'), &two)))]),
        ),
        (
            "not pinned by this corpus".into(),
            list(&[rust("p", '1').history(&(endpoint('2') + &pair(&sha('1'), &sha('9'))))]),
        ),
        (
            "not pinned by this corpus".into(),
            list(&[
                rust("q", '5'),
                rust("p", '1').history(&(endpoint('2') + &pair(&sha('1'), &sha('5')))),
            ]),
        ),
        (
            "same commit on both sides".into(),
            list(&[rust("p", '1').history(&pair(&sha('1'), &sha('1')))]),
        ),
        (
            "duplicates another history pair".into(),
            first(
                &b,
                "[[corpus.history.pair]]",
                &format!("{}[[corpus.history.pair]]", pair(&sha('1'), &two)),
            ),
        ),
        (
            "is the reverse of another history pair".into(),
            list(&[with_history("p").history(&format!(
                "{}{}{}{}{}",
                endpoint('2'),
                endpoint('3'),
                pair(&sha('1'), &two),
                pair(&two, &sha('3')),
                pair(&two, &sha('1'))
            ))]),
        ),
        (
            "p: history is refused on a held-out corpus".into(),
            list(&[with_history("p").held()]),
        ),
    ];
    // a missing field of an endpoint is a parser-layer refusal
    for field in [
        "commit",
        "tree_digest",
        "licence",
        "executes",
        "stripped",
        "reviewer",
        "reviewed",
    ] {
        let broken = without_line(&endpoint('2'), field);
        rows.push((
            "missing field".into(),
            list(&[rust("p", '1').history(&(broken + &pair(&sha('1'), &two)))]),
        ));
    }
    let mut r = Rows::default();
    for (n, (phrase, text)) in rows.iter().enumerate() {
        r.refused(&format!("row {n}"), text, phrase);
    }
    // impossible dates and a local time are refused at load; which layer does it is recorded by the first run
    for date in ["2026-02-30", "2026-13-01"] {
        r.refused_any(
            date,
            &first(
                &b,
                "reviewed = 2026-12-15\n[[corpus.history.endpoint]]",
                &format!("reviewed = {date}\n[[corpus.history.endpoint]]"),
            ),
        );
    }
    // a history entry held out by the hash rule
    let trio = ["r1", "r2", "r3"].map(|n| {
        let mut e = rust(n, '1');
        e.batch = 1;
        e
    });
    let probe = toml::from_str::<List>(&list(&trio)).unwrap().corpus;
    let held = held_out(&probe, "rust");
    let mut hashed = Vec::new();
    for (i, mut e) in trio.into_iter().enumerate() {
        e.held_out = held.contains(e.id.as_str());
        e.commit = ['1', '2', '3'][i];
        if e.held_out {
            let before = sha(e.commit);
            e = e.history(&(endpoint('9') + &pair(&before, &sha('9'))));
        }
        hashed.push(e);
    }
    r.bad(&hashed, "history is refused on a held-out corpus");
    r.done();
}

#[test]
fn history_is_accepted_when() {
    let b = base();
    // a history table with nothing in it, an endpoint no pair uses, equal digests on different commits, a pair of
    // equal trees, a single pair, history on a T-SQL entry and a date with a time
    assert_eq!(ok(&[rust("p", '1').history("[corpus.history]\n")]).len(), 1);
    ok(&[rust("p", '1').history(&endpoint('2'))]);
    let same_digest = endpoint('3').replace(&h('3', 64), &h('2', 64));
    ok(&[rust("p", '1').history(&(endpoint('2') + &same_digest + &pair(&sha('2'), &sha('3'))))]);
    let equal_trees = endpoint('2').replace(&h('2', 64), &h('1', 64));
    ok(&[rust("p", '1').history(&(equal_trees + &pair(&sha('1'), &sha('2'))))]);
    ok(&[rust("p", '1').history(&(endpoint('2') + &pair(&sha('1'), &sha('2'))))]);
    let mut sql = with_history("p");
    sql.language = "tsql".into();
    ok(&[sql]);
    ok(&[with_history("p")]);
    accepted(&b.replacen(
        "reviewed = 2026-12-15\n[[corpus.history.endpoint]]",
        "reviewed = 2026-12-14T07:32:00\n[[corpus.history.endpoint]]",
        1,
    ));
}

#[track_caller]
fn accepted(text: &str) {
    parse(text).unwrap_or_else(|e| panic!("{e:#}\n{text}"));
}

#[test]
fn markdown_and_history_entries_cannot_collide_with_others() {
    let mut r = Rows::default();
    // G2: the same repository in any spelling, in both list orders, with and without a role clash
    let docs = markdown("docs", '1');
    for url in [
        "https://github.com/o/docs",
        "https://github.com/O/DOCS",
        "https://github.com/o/docs.git",
    ] {
        let mut other = rust("other", '2');
        other.repo = url.into();
        r.both_ways(&docs, &other, "both list the repository");
        r.both_ways(
            &other.clone().held(),
            &docs,
            "one project cannot be both development and held out",
        );
    }
    let mut owner = with_history("p");
    owner.repo = "https://github.com/o/shared".into();
    let mut legacy = rust("q", '5');
    legacy.repo = "https://github.com/o/Shared".into();
    r.both_ways(&owner, &legacy, "both list the repository");
    // G3: a commit pinned by a Markdown or history entry is pinned by no other entry
    r.both_ways(&markdown("docs", '5'), &rust("q", '5'), "both pin commit");
    r.both_ways(
        &markdown("docs", '4'),
        &rust("q", '5').alt('4'),
        "both pin commit",
    );
    r.both_ways(
        &with_history("p"),
        &rust("q", '8').alt('2'),
        "both pin commit",
    );
    let other_history = rust("q", '4').history(&(endpoint('3') + &pair(&sha('4'), &sha('3'))));
    r.both_ways(&with_history("p"), &other_history, "both pin commit");
    let legacy_pin = rust("q", '1');
    r.both_ways(&with_history("p"), &legacy_pin, "both pin commit");
    // G1: a Markdown id follows the header convention; a case-only clash with any id is refused
    for id in [
        "markdown-x",
        "docs",
        "Markdown-docs",
        "markdown-docs ",
        "markdown-docs-",
    ] {
        let mut e = markdown("docs", '1');
        e.id = id.into();
        r.bad(&[e], "a markdown id must be markdown-<repository name>");
    }
    let mut underscore = markdown("Foo_Bar", '1');
    bad(
        &[underscore.clone()],
        "a markdown id must be markdown-<repository name>",
    );
    let clash = rust("Markdown-Docs", '2');
    r.both_ways(&markdown("docs", '1'), &clash, "differ only in letter case");
    r.done();
    underscore.id = "markdown-foo-bar".into();
    ok(&[underscore]);
    // collisions between two legacy entries stay unchecked, as today, with a Markdown entry valid beside them
    let mut twin = rust("A", 'a');
    twin.repo = "https://github.com/o/a".into();
    assert_eq!(ok(&[rust("a", 'a'), twin, markdown("docs", '1')]).len(), 3);
}

/// G1 reads the repository name as G2 and `listed` compare it (one `.git` removed, ASCII lower-case), so a Markdown id
/// does not depend on the spelling of the URL (orchestrator follow-up on 236efe2).
#[test]
fn a_markdown_id_does_not_depend_on_the_url_spelling() {
    let mut r = Rows::default();
    for (url, id, accepted) in [
        (
            "https://github.com/O/Example_Docs.GIT",
            "markdown-example-docs",
            true,
        ),
        (
            "https://github.com/O/Example_Docs.GIT",
            "markdown-example-docs.git",
            false,
        ),
        (
            "https://github.com/o/Example_Docs.git",
            "markdown-example-docs",
            true,
        ),
        (
            "https://github.com/o/Example_Docs",
            "markdown-example-docs",
            true,
        ),
        (
            "https://github.com/o/Example_Docs",
            "markdown-example-docs.git",
            false,
        ),
        // only one suffix is removed, as by norm_repository
        (
            "https://github.com/o/docs.git.git",
            "markdown-docs.git",
            true,
        ),
        ("https://github.com/o/docs.git.git", "markdown-docs", false),
    ] {
        let mut e = markdown("docs", '1');
        e.repo = url.into();
        e.id = id.into();
        let text = list(&[e]);
        if accepted {
            if let Err(err) = parse(&text) {
                r.0.push(format!("{url} as {id}: refused: {err}"));
            }
        } else {
            r.refused(
                &format!("{url} as {id}"),
                &text,
                "a markdown id must be markdown-<repository name>",
            );
        }
    }
    r.done();
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![vec![]];
    }
    let mut all = Vec::new();
    for rest in permutations(n - 1) {
        for at in 0..=rest.len() {
            let mut p = rest.clone();
            p.insert(at, n - 1);
            all.push(p);
        }
    }
    all
}

#[test]
fn the_verdict_does_not_depend_on_order() {
    let valid = [
        markdown("docs", '4'),
        with_history("p"),
        rust("legacy", '7'),
    ];
    let mut clash = rust("clash", '8');
    clash.repo = "https://github.com/o/docs".into();
    let conflicting = [valid[0].clone(), valid[1].clone(), valid[2].clone(), clash];
    for p in permutations(valid.len()) {
        let entries: Vec<E> = p.iter().map(|&i| valid[i].clone()).collect();
        let parsed = ok(&entries);
        // a probe that matches one entry gives that entry whatever the order
        assert_eq!(
            listed(&parsed, "https://github.com/o/legacy", &sha('9'))
                .unwrap()
                .id,
            "legacy"
        );
        assert_eq!(
            listed(&parsed, "https://github.com/x/y", &sha('3'))
                .unwrap()
                .id,
            "p"
        );
        // the old mixed probe, the URL of one entry with the commit of another, is the first entry in list order
        let first = parsed
            .iter()
            .find(|c| c.id == "p" || c.id == "markdown-docs")
            .unwrap()
            .id
            .clone();
        let mixed = listed(&parsed, "https://github.com/o/p", &sha('4')).unwrap();
        assert_eq!(mixed.id, first, "{p:?}");
    }
    for p in permutations(conflicting.len()) {
        let entries: Vec<E> = p.iter().map(|&i| conflicting[i].clone()).collect();
        bad(&entries, "both list the repository");
    }
}

#[test]
fn text_forms() {
    let docs = markdown("docs", '4').history(&(endpoint('5') + &pair(&sha('4'), &sha('5'))));
    let text = list(&[docs.clone(), with_history("p")]);
    assert_eq!(parse(&text).unwrap().len(), 2);
    assert_eq!(parse(&text.replace('\n', "\r\n")).unwrap().len(), 2, "CRLF");
    let mut korean = docs.clone();
    korean.licence = "라이선스".into();
    korean.reviewer = "검토자".into();
    korean.history = korean.history.replace("AGENTS.md", "문서.md");
    ok(&[korean]);
    for repo in ["https://github.com/o/문서", "https://github.com/o/a b"] {
        let mut e = docs.clone();
        e.repo = repo.into();
        bad(&[e], "unexpected repository URL");
    }
    // a BOM gets the verdict the parser gives without history, with and without history
    let plain = list(&[markdown("docs", '4')]);
    let with = list(&[docs]);
    assert_eq!(
        parse(&format!("\u{feff}{plain}")).is_ok(),
        parse(&format!("\u{feff}{with}")).is_ok()
    );
}
