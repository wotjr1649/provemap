use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

mod detail;

use super::score::{Answer, PLAIN_CHARS, VIEW_CHARS, Verdict, read, score};
use super::suite::Call;
use super::suite::{Fact, FileUses, Need, Question, Suite, load, parse};
use super::{
    Options, Row, budget, evidence::Evidence, floor, head, incomplete, judge, keep,
    refuse_held_out, results, run, scored, table, unmet,
};

fn question() -> Question {
    let text = r#"
tree = "t"
repository = "r"
commit = "0123456789012345678901234567890123456789"
licence = "MIT"
[[question]]
id = "X1"
type = "Q2"
step = 1
text = "Who calls `f`?"
query = "f"
view = "users"
total = 2
fact = [
  { at = ["a.rs:3"], symbol = "f", need = "link" },
  { at = ["b.rs:7"], symbol = "f" },
]
wrong = [ { at = ["c.rs:9"], symbol = "f", need = "link", why = "another f" } ]
"#;
    parse(text).unwrap().question.remove(0)
}

fn edge(path: &str, line: u64, status: &str) -> Value {
    json!({"direction":"in","status":status,
           "from":{"path":path,"span":{"start_line":line},"name":"f"}})
}

/// An answer of today's `relations` with these edges, plus what `more` adds to it.
fn answer(edges: Vec<Value>, more: Value) -> Answer {
    let mut body =
        json!({"target_resolution":{"status":"resolved"},"edges":edges,"truncated":false});
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    read("relations", &body.to_string(), false, VIEW_CHARS)
}

fn right() -> Vec<Value> {
    vec![edge("a.rs", 3, "resolved"), edge("b.rs", 7, "candidate")]
}

#[test]
fn every_fact_named_is_correct() {
    let s = score(&question(), &answer(right(), json!({})));
    assert_eq!(
        (s.verdict, s.found, s.wanted),
        (Verdict::Correct, 2, 2),
        "{}",
        s.note
    );
}

#[test]
fn a_link_only_listed_is_partial() {
    let edges = vec![edge("a.rs", 3, "candidate"), edge("b.rs", 7, "candidate")];
    assert_eq!(
        score(&question(), &answer(edges, json!({}))).verdict,
        Verdict::Partial
    );
}

#[test]
fn a_cut_excuses_only_a_stated_number_of_places_inside_the_budget() {
    let q = question();
    let shown = || vec![edge("a.rs", 3, "resolved")];
    let verdict = |edges, more| score(&q, &answer(edges, more)).verdict;
    assert_eq!(verdict(shown(), json!({"truncated":true})), Verdict::Wrong);
    // A right total beside the flag says how many links there are, not how many places are missing.
    let counted = json!({"total":2,"truncated":true});
    assert_eq!(verdict(shown(), counted), Verdict::Wrong);
    assert_eq!(verdict(shown(), json!({"omitted":1})), Verdict::Partial);
    // Two facts missing, one place said to be left out.
    let elsewhere = vec![edge("c.rs", 1, "resolved")];
    assert_eq!(verdict(elsewhere, json!({"omitted":1})), Verdict::Wrong);
    // The count ends beyond the budget.
    let mut beyond = shown();
    beyond.push(edge(&"z".repeat(VIEW_CHARS), 1, "resolved"));
    assert_eq!(verdict(beyond, json!({"omitted":1})), Verdict::Wrong);
}

#[test]
fn a_silent_miss_an_empty_success_and_a_wrong_link_are_wrong() {
    let q = question();
    let one = answer(vec![edge("a.rs", 3, "resolved")], json!({}));
    assert_eq!(score(&q, &one).verdict, Verdict::Wrong);
    assert_eq!(
        score(&q, &answer(vec![], json!({}))).verdict,
        Verdict::Wrong
    );
    let mut edges = right();
    edges.push(edge("c.rs", 9, "resolved"));
    assert_eq!(score(&q, &answer(edges, json!({}))).verdict, Verdict::Wrong);
    let totalled = answer(right(), json!({"total":3}));
    assert_eq!(score(&q, &totalled).verdict, Verdict::Wrong);
}

#[test]
fn a_false_complete_is_wrong_even_when_cut() {
    let a = answer(
        vec![edge("a.rs", 3, "resolved")],
        json!({"complete":true,"truncated":true}),
    );
    assert_eq!(score(&question(), &a).verdict, Verdict::Wrong);
}

#[test]
fn only_a_warning_that_names_the_gap_excuses() {
    let q = question();
    let edges = || vec![edge("a.rs", 3, "resolved")];
    let named = answer(
        edges(),
        json!({"skipped":{"count":1,"files":[{"path":"b.rs","reason":"x"}]}}),
    );
    assert_eq!(score(&q, &named).verdict, Verdict::Partial);
    let other = answer(
        edges(),
        json!({"skipped":{"count":1,"files":[{"path":"d.rs","reason":"x"}]}}),
    );
    assert_eq!(score(&q, &other).verdict, Verdict::Wrong);
}

#[test]
fn what_ends_beyond_the_budget_does_not_count() {
    let filler = edge(&"z".repeat(VIEW_CHARS), 1, "resolved");
    let mut edges = vec![edge("a.rs", 3, "resolved"), filler];
    edges.push(edge("b.rs", 7, "candidate"));
    let a = answer(edges, json!({}));
    assert_eq!(a.claims.len(), 1);
    assert_eq!(score(&question(), &a).verdict, Verdict::Wrong);
}

#[test]
fn a_refusal_is_none() {
    let q = question();
    let refused = json!({"target_resolution":{"status":"not_found"},"edges":[]});
    let a = read("relations", &refused.to_string(), false, VIEW_CHARS);
    assert_eq!(score(&q, &a).verdict, Verdict::None);
    assert_eq!(
        score(&q, &read("relations", "no", true, VIEW_CHARS)).verdict,
        Verdict::None
    );
}

#[test]
fn every_fact_of_one_route_is_enough_and_halves_of_two_are_not() {
    let mut q = question();
    q.wrong.clear();
    q.total = None;
    let fact = |at: &str, route: &str| Fact {
        at: vec![at.into()],
        symbol: "f".into(),
        need: Need::Listed,
        first: false,
        to: None,
        route: Some(route.into()),
        found: String::new(),
    };
    q.fact = vec![
        fact("a.rs:1", "a"),
        fact("a.rs:2", "a"),
        fact("b.rs:1", "b"),
        fact("b.rs:2", "b"),
    ];
    let linked = |places: &[(&str, u64)]| {
        let edges = places
            .iter()
            .map(|(p, n)| edge(p, *n, "resolved"))
            .collect();
        score(&q, &answer(edges, json!({})))
    };
    let whole = linked(&[("b.rs", 1), ("b.rs", 2)]);
    assert_eq!(
        (whole.verdict, whole.found, whole.wanted),
        (Verdict::Correct, 2, 2),
        "{}",
        whole.note
    );
    assert_eq!(linked(&[("a.rs", 1), ("b.rs", 2)]).verdict, Verdict::Wrong);

    // The best verdict of a route counts, not the route with the most facts met: a whole short route beats a longer
    // one met in part, and a route that is all there but only listed beats a half-linked one.
    q.fact.extend([fact("b.rs:3", "b"), fact("b.rs:4", "b")]);
    let short = [
        ("a.rs", 1),
        ("a.rs", 2),
        ("b.rs", 1),
        ("b.rs", 2),
        ("b.rs", 3),
    ];
    let edges = short.iter().map(|(p, n)| edge(p, *n, "resolved")).collect();
    let s = score(&q, &answer(edges, json!({})));
    assert_eq!((s.verdict, s.found, s.wanted), (Verdict::Correct, 2, 2));
    q.fact.truncate(4);
    q.fact.iter_mut().for_each(|f| f.need = Need::Link);
    let edges = vec![
        edge("a.rs", 1, "candidate"),
        edge("a.rs", 2, "candidate"),
        edge("b.rs", 1, "resolved"),
    ];
    assert_eq!(
        score(&q, &answer(edges, json!({}))).verdict,
        Verdict::Partial
    );
}

#[test]
fn a_named_definition_stands_before_imports() {
    let mut q = question();
    q.fact.truncate(1);
    q.fact[0].need = Default::default();
    q.fact[0].first = true;
    let item = |kind: &str, line: u64| json!({"kind":kind,"name":"f","path":"a.rs","span":{"start_line":line}});
    let explore = |items: Vec<Value>| {
        let body = json!({"items":items,"truncated":true}).to_string();
        read("explore", &body, false, VIEW_CHARS)
    };
    assert_eq!(
        score(&q, &explore(vec![item("fn", 3), item("use", 1)])).verdict,
        Verdict::Correct
    );
    assert_eq!(
        score(&q, &explore(vec![item("use", 1), item("fn", 3)])).verdict,
        Verdict::Partial
    );
    // A cut name search does not say that the definition is among the cut rows.
    assert_eq!(
        score(&q, &explore(vec![item("use", 1)])).verdict,
        Verdict::Wrong
    );
}

#[test]
fn a_step_needs_its_recorded_questions_and_no_wrong_answer() {
    let q = question();
    let row = |edges| Row {
        tree: "t",
        q: &q,
        score: score(&q, &answer(edges, json!({}))),
    };
    assert!(unmet(&[row(right())], 1).is_empty());
    assert_eq!(unmet(&[row(vec![])], 1), ["X1 is wrong"]);
}

#[test]
fn the_committed_questions_name_the_reviewed_trees() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let suites = super::suite::load(&root.join("eval/questions"), &[]).unwrap();
    let corpora = crate::corpora::load(&root.join("eval/corpora.toml")).unwrap();
    for s in suites.iter().filter(|s| s.tree != "provemap") {
        let c = corpora.iter().find(|c| c.id == s.tree);
        let c = c.unwrap_or_else(|| panic!("{} is not in eval/corpora.toml", s.tree));
        assert_eq!(
            (&c.repository, &c.commit, &c.licence),
            (&s.repository, &s.commit, &s.licence),
            "{}",
            s.tree
        );
        assert!(!c.held_out, "{}", s.tree);
    }
    let of = |group: &str| {
        suites
            .iter()
            .flat_map(|s| &s.question)
            .filter(|q| q.group == group)
            .collect::<Vec<_>>()
    };
    // Spec G1: 31 recorded questions, 22 from step 1 and 30 from step 2, and at least 12 added for Q4, Q5 and Q8.
    let recorded = of("recorded");
    let from = |step| {
        recorded
            .iter()
            .filter(|q| (1..=step).contains(&q.step.unwrap_or(0)))
            .count()
    };
    assert_eq!((recorded.len(), from(1), from(2)), (31, 22, 30));
    let added = of("added");
    assert!(added.len() >= 12);
    assert!(
        added
            .iter()
            .all(|q| ["Q4", "Q5", "Q8"].contains(&q.kind.as_str()))
    );
}

#[test]
fn complete_is_wrong_when_a_fact_is_only_listed_or_a_place_was_cut() {
    let q = question();
    let listed = answer(right(), json!({"complete":true}));
    assert_eq!(score(&q, &listed).verdict, Verdict::Wrong);
    let linked = vec![edge("a.rs", 3, "resolved"), edge("b.rs", 7, "resolved")];
    let cut = answer(linked.clone(), json!({"complete":true,"truncated":true}));
    assert_eq!(score(&q, &cut).verdict, Verdict::Wrong);
    // Every place is shown with its line.
    let mut bare = linked.clone();
    bare.push(json!({"direction":"in","status":"resolved","from":{"path":"d.rs","name":"f"}}));
    let bare = answer(bare, json!({"complete":true}));
    assert_eq!(score(&q, &bare).verdict, Verdict::Wrong);
    let whole = answer(linked, json!({"complete":true}));
    assert_eq!(score(&q, &whole).verdict, Verdict::Correct);
    // Without a view, a `link` fact that is only listed is just as open.
    let mut plain = question();
    plain.view = None;
    let open = vec![edge("a.rs", 3, "candidate"), edge("b.rs", 7, "candidate")];
    let open = answer(open, json!({"complete":true}));
    assert_eq!(score(&plain, &open).verdict, Verdict::Wrong);
}

#[test]
fn a_complete_beside_a_warning_of_the_json_form_is_wrong() {
    use Verdict::{Correct as C, Wrong as W};
    let q = question();
    let linked = || vec![edge("a.rs", 3, "resolved"), edge("b.rs", 7, "resolved")];
    let mut far = linked();
    far.push(edge(&"z".repeat(VIEW_CHARS), 1, "resolved"));
    let mut differ = Vec::new();
    let mut check = |rows: Vec<Value>, key: &str, list: Value, complete: bool, due| {
        let mut more = json!({ "complete": complete });
        more[key] = list.clone();
        let got = score(&q, &answer(rows, more)).verdict;
        if got != due {
            differ.push(format!("{key}: {list}, complete {complete}: {got:?}"));
        }
    };
    for (key, list) in [
        (
            "skipped",
            json!({"count":1,"files":[{"path":"d.rs","reason":"x"}]}),
        ),
        ("pending", json!({"count":1,"files":["d.rs"]})),
        ("unchecked", json!({"count":1,"files":["d.rs"]})),
        ("failed_inputs", json!([["d.rs", "io_error"]])),
        // A list that only counts, and one that only names.
        ("skipped", json!({"count":2,"files":[]})),
        ("unchecked", json!({"files":["d.rs"]})),
    ] {
        check(linked(), key, list.clone(), true, W);
        check(linked(), key, list, false, C);
    }
    for key in ["skipped", "pending", "unchecked"] {
        check(linked(), key, json!({"count":0,"files":[]}), true, C);
    }
    check(linked(), "failed_inputs", json!([]), true, C);
    // The warning stands after a row that ends beyond the budget.
    check(
        far.clone(),
        "pending",
        json!({"count":0,"files":[]}),
        true,
        C,
    );
    check(far, "pending", json!({"count":1,"files":["d.rs"]}), true, W);
    assert_eq!(differ, Vec::<String>::new());
}

#[test]
fn a_warning_whose_own_entry_is_beyond_the_budget_does_not_count() {
    // `b.rs` stands inside the budget in a row of another line; the warning naming it does not.
    let edges = vec![
        edge("a.rs", 3, "resolved"),
        edge("b.rs", 8, "resolved"),
        edge(&"z".repeat(VIEW_CHARS), 1, "resolved"),
    ];
    let pending = json!({"pending":{"count":1,"files":["b.rs"]}});
    assert_eq!(
        score(&question(), &answer(edges, pending)).verdict,
        Verdict::Wrong
    );
}

/// What does `g` call? `f`, defined at b.rs:1, at a.rs:5.
fn uses_question() -> Question {
    let text = r#"
tree = "t"
repository = "r"
commit = "0123456789012345678901234567890123456789"
licence = "MIT"
[[question]]
id = "X2"
type = "Q3"
step = 1
text = "What does `g` call?"
query = "g"
view = "uses"
fact = [ { at = ["a.rs:5"], symbol = "f", need = "link", to = "b.rs:1" } ]
"#;
    parse(text).unwrap().question.remove(0)
}

fn call_to(path: &str, line: u64, status: &str) -> Value {
    json!({"direction":"out","status":status,
           "from":{"path":"a.rs","span":{"start_line":5},"name":"f"},
           "to":{"path":path,"span":{"start_line":line},"name":"f"}})
}

#[test]
fn a_link_from_the_right_line_to_another_target_is_wrong() {
    let q = uses_question();
    let verdict = |e| score(&q, &answer(vec![e], json!({}))).verdict;
    assert_eq!(verdict(call_to("b.rs", 1, "resolved")), Verdict::Correct);
    assert_eq!(verdict(call_to("c.rs", 9, "resolved")), Verdict::Wrong);
    assert_eq!(verdict(call_to("c.rs", 9, "candidate")), Verdict::Partial);
}

#[test]
fn a_bare_path_fact_needs_its_symbol_in_the_row() {
    let mut q = question();
    q.view = None;
    q.total = None;
    q.wrong.clear();
    q.fact.truncate(1);
    q.fact[0].at = vec!["docs/a.md".into()];
    q.fact[0].need = Need::Listed;
    q.fact[0].symbol = "parse".into();
    let row = |name: &str, snippet: &str| {
        let item = json!({"kind":"section","name":name,"path":"docs/a.md","snippet":snippet});
        let body = json!({"items":[item],"truncated":false}).to_string();
        score(&q, &read("explore", &body, false, PLAIN_CHARS)).verdict
    };
    assert_eq!(row("Install", "run the parser"), Verdict::Wrong);
    assert_eq!(row("Install", "call parse here"), Verdict::Correct);
    assert_eq!(row("parse", ""), Verdict::Correct);
}

/// A suite of `n` questions of one group, numbered from `from`.
fn suite_of(group: &str, from: usize, n: usize, step: u8) -> Suite {
    let mut text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\ngroup = \"{group}\"\n",
        "0".repeat(40)
    );
    for i in from..from + n {
        text += &format!(
            "[[question]]\nid = \"N{i}\"\ntype = \"Q1\"\nstep = {step}\nnote = \"n\"\ntext = \"t\"\nquery = \"q\"\nfact = [ {{ at = [\"a.rs:1\"], symbol = \"f\" }} ]\n"
        );
    }
    parse(&text).unwrap()
}

#[test]
fn a_step_is_judged_only_on_the_whole_suite() {
    let whole = |recorded_step_1, unseen| {
        vec![
            suite_of("recorded", 0, recorded_step_1, 1),
            suite_of("recorded", 100, 8, 2),
            suite_of("recorded", 200, 1, 0),
            suite_of("added", 300, 12, 1),
            suite_of("unseen", 400, unseen, 1),
        ]
    };
    let repos = HashMap::from([("t".to_owned(), PathBuf::from("."))]);
    for step in [1, 2] {
        assert!(
            incomplete(&whole(22, 10), &repos, step).is_empty(),
            "{step}"
        );
    }
    let no_unseen = incomplete(&whole(22, 9), &repos, 1);
    assert_eq!(no_unseen, ["unseen: 9 of at least 10"]);
    let short = incomplete(&whole(21, 10), &repos, 1);
    assert_eq!(short, ["recorded: 30 of 31", "due at step 1: 21 of 22"]);
    let no_tree = incomplete(&whole(22, 10), &HashMap::new(), 1);
    assert_eq!(no_tree, ["--repo t=<path>"]);
}

/// Review 43, R43.1: a failed comparison must not leave a lower record behind.
#[test]
fn a_run_below_the_floor_writes_no_record() {
    let path = std::env::temp_dir().join(format!(
        "provemap-eval-test-floor-{}.toml",
        std::process::id()
    ));
    let q = question();
    let held = format!(
        "[[result]]\nid = \"X1\"\ngroup = \"{}\"\nverdict = \"correct\"\n",
        q.group
    );
    // the record held to is also the one to write
    let run_of = |verdict| {
        std::fs::write(&path, &held).unwrap();
        let score = super::score::Score {
            verdict,
            found: 0,
            wanted: 2,
            note: String::new(),
        };
        let rows = [Row {
            tree: "t",
            q: &q,
            score,
        }];
        let floor = floor::load(&path).unwrap();
        keep(Some(floor), &rows, Some((&path, "new".to_owned())))
    };
    let below = run_of(Verdict::Partial);
    let kept = std::fs::read_to_string(&path).unwrap();
    let level = run_of(Verdict::Correct);
    let written = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(below.is_err());
    assert_eq!(kept, held);
    assert!(level.is_ok());
    assert_eq!(written, "new");
}

/// Review 43, R43.2: a question gone from the files and from the record alike is missed by comparing the two.
#[test]
fn the_floor_is_held_only_on_the_whole_fixed_suite() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("provemap-eval-test-whole-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |group: &str, from: usize, n: usize| {
        let mut text = format!(
            "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\ngroup = \"{group}\"\n",
            "0".repeat(40)
        );
        for i in from..from + n {
            text += &format!(
                "[[question]]\nid = \"N{i}\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"q\"\nfact = [ {{ at = [\"a.rs:1\"], symbol = \"f\" }} ]\n"
            );
        }
        std::fs::write(dir.join(format!("{group}.toml")), text).unwrap();
    };
    std::fs::write(
        dir.join("floor.toml"),
        "[[result]]\nid = \"N0\"\ngroup = \"recorded\"\nverdict = \"correct\"\n",
    )
    .unwrap();
    let refusal = |added| {
        file("recorded", 0, 31);
        file("added", 100, added);
        // no repository is given: a whole suite gets as far as asking for one
        let options = Options {
            suite: dir.clone(),
            questions: Vec::new(),
            repos: Vec::new(),
            bin: "provemap".into(),
            corpora: root.join("eval/corpora.toml"),
            step: None,
            not_worse_than: Some(dir.join("floor.toml")),
            record: None,
            detail: None,
        };
        run(&options).unwrap_err().to_string()
    };
    let (short, whole) = (refusal(11), refusal(12));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        short,
        "the fixed questions are not whole: added: 11 of at least 12"
    );
    assert_eq!(whole, "--repo t=<path> is needed");
}

#[test]
fn a_question_that_counts_uses_needs_a_total() {
    let base = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X\"\ntext = \"t\"\nquery = \"q\"\nfact = [ {{ at = [\"a.rs:1\"], symbol = \"f\" }} ]\nstep = 1\n",
        "0".repeat(40)
    );
    for group in ["recorded", "added", "unseen"] {
        let parsed = |more: &str| parse(&format!("{base}group = \"{group}\"\n{more}"));
        for kind in ["Q2", "Q4"] {
            let question = format!("type = \"{kind}\"\n");
            assert!(parsed(&question).is_err(), "{kind} {group}");
            assert!(parsed(&format!("{question}total = 1\n")).is_ok());
        }
        assert!(parsed("type = \"Q1\"\n").is_ok());
    }
}

/// The scorer would count such a line twice (review 21, R21-1).
#[test]
fn a_use_written_twice_is_refused() {
    let base = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"q\"\n",
        "0".repeat(40)
    );
    let fact = |at: &str, more: &str| format!("{{ at = [\"{at}\"], symbol = \"f\"{more} }}, ");
    let wrong =
        |at: &str| format!("{{ at = [\"{at}\"], symbol = \"f\", need = \"link\", why = \"w\" }}, ");
    let asked = |facts: &[String], wrongs: &[String], files: &[&str]| {
        let files: String = files
            .iter()
            .map(|path| format!("{{ path = \"{path}\", lines = [1] }}, "))
            .collect();
        parse(&format!(
            "{base}fact = [ {} ]\nwrong = [ {} ]\nfile = [ {files}]\n",
            facts.concat(),
            wrongs.concat()
        ))
        .is_ok()
    };
    let (one, two) = (fact("a.rs:1", ""), fact("a.rs:2", ""));
    let other = fact("a.rs:1", "").replace("\"f\"", "\"g\"");

    assert!(asked(
        &[one.clone(), two],
        &[wrong("a.rs:9")],
        &["t.rs", "u.rs"]
    ));
    // A fact and a `wrong` place may lie elsewhere in a file whose lines are listed.
    assert!(asked(&[fact("t.rs:2", "")], &[wrong("t.rs:3")], &["t.rs"]));
    // Two names on a line, two targets, two routes through one line.
    assert!(asked(&[one.clone(), other.clone()], &[], &[]));
    let to = |target: &str| fact("a.rs:1", &format!(", to = \"{target}\""));
    assert!(asked(&[to("b.rs:1"), to("c.rs:1")], &[], &[]));
    let via = |route: &str| fact("a.rs:1", &format!(", route = \"{route}\""));
    assert!(asked(&[via("a"), via("b")], &[], &[]));
    assert!(asked(&[other], &[wrong("a.rs:1")], &[]));

    let accepted: Vec<&str> = [
        (
            "a fact on a listed line",
            asked(&[fact("t.rs:1", "")], &[], &["t.rs"]),
        ),
        (
            "a bare fact in a counted file",
            asked(&[fact("t.rs", "")], &[], &["t.rs"]),
        ),
        (
            "a wrong place on a listed line",
            asked(std::slice::from_ref(&one), &[wrong("t.rs:1")], &["t.rs"]),
        ),
        (
            "a file counted twice",
            asked(std::slice::from_ref(&one), &[], &["t.rs", "t.rs"]),
        ),
        ("a fact twice", asked(&[one.clone(), one.clone()], &[], &[])),
        (
            "a fact with a target and one without",
            asked(&[to("b.rs:1"), one.clone()], &[], &[]),
        ),
        (
            "a fact twice in one route",
            asked(
                &[one.clone(), via("a"), fact("a.rs:5", ", route = \"b\"")],
                &[],
                &[],
            ),
        ),
        (
            "a fact and its file",
            asked(&[one.clone(), fact("a.rs", "")], &[], &[]),
        ),
        (
            "a fact under wrong",
            asked(std::slice::from_ref(&one), &[wrong("a.rs:1")], &[]),
        ),
        (
            "a fact in a wrong file",
            asked(std::slice::from_ref(&one), &[wrong("a.rs")], &[]),
        ),
        (
            "a wrong place twice",
            asked(&[one], &[wrong("a.rs:9"), wrong("a.rs:9")], &[]),
        ),
    ]
    .into_iter()
    .filter_map(|(what, ok)| ok.then_some(what))
    .collect();
    assert_eq!(accepted, Vec::<&str>::new());
}

/// Where `total` is given it counts lines: a fact is one line, and a line stands once (fix9).
#[test]
fn with_a_total_every_place_is_a_line_that_stands_once() {
    let base = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"q\"\n",
        "0".repeat(40)
    );
    let fact = |at: &str, name: &str, more: &str| {
        format!("{{ at = [{at}], symbol = \"{name}\"{more} }}, ")
    };
    let wrong = |at: &str, name: &str| {
        format!("{{ at = [{at}], symbol = \"{name}\", need = \"link\", why = \"w\" }}, ")
    };
    let asked = |total: Option<usize>, facts: &[String], wrongs: &[String]| {
        let total = total.map_or(String::new(), |n| format!("total = {n}\n"));
        let (facts, wrongs) = (facts.concat(), wrongs.concat());
        parse(&format!(
            "{base}{total}fact = [ {facts} ]\nwrong = [ {wrongs} ]\n"
        ))
        .is_ok()
    };
    let one = fact("\"a.rs:1\"", "f", "");
    let to = |target: &str| fact("\"a.rs:1\"", "f", &format!(", to = \"{target}\""));

    // A wrong entry may name several lines.
    assert!(asked(
        Some(1),
        std::slice::from_ref(&one),
        &[wrong("\"a.rs:8\", \"a.rs:9\"", "f")]
    ));
    let forms = [
        ("a bare fact", vec![fact("\"a.rs\"", "f", "")], vec![]),
        (
            "a bare wrong place",
            vec![one.clone()],
            vec![wrong("\"b.rs\"", "f")],
        ),
        (
            "a fact with two places",
            vec![fact("\"a.rs:1\", \"a.rs:2\"", "f", "")],
            vec![],
        ),
        (
            "two names on a line",
            vec![one.clone(), fact("\"a.rs:1\"", "g", "")],
            vec![],
        ),
        (
            "two targets from a line",
            vec![to("b.rs:1"), to("c.rs:1")],
            vec![],
        ),
        (
            "a fact and another name wrong",
            vec![one.clone()],
            vec![wrong("\"a.rs:1\"", "g")],
        ),
        (
            "two names wrong on a line",
            vec![one],
            vec![wrong("\"a.rs:9\"", "f"), wrong("\"a.rs:9\"", "g")],
        ),
    ];
    let mut accepted = Vec::new();
    for (what, facts, wrongs) in &forms {
        // Without a total each of them stays a question.
        assert!(asked(None, facts, wrongs), "{what}");
        if asked(Some(facts.len()), facts, wrongs) {
            accepted.push(*what);
        }
    }
    assert_eq!(accepted, Vec::<&str>::new());
}

/// Where `total` is given it is the number of the question's lines, none of them in a document (fix9, the addition).
#[test]
fn a_total_is_the_number_of_lines_outside_documents() {
    let base = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"q\"\n",
        "0".repeat(40)
    );
    let fact = |at: &str, more: &str| format!("{{ at = [\"{at}\"], symbol = \"f\"{more} }}, ");
    let wrong =
        |at: &str| format!("{{ at = [\"{at}\"], symbol = \"f\", need = \"link\", why = \"w\" }}, ");
    let asked = |total: &str, facts: &[String], wrongs: &[String], files: &str| {
        let (facts, wrongs) = (facts.concat(), wrongs.concat());
        parse(&format!(
            "{base}{total}fact = [ {facts} ]\nwrong = [ {wrongs} ]\nfile = [ {files} ]\n"
        ))
        .is_ok()
    };
    let (one, two) = (fact("a.rs:1", ""), fact("a.rs:2", ""));
    let counted = "{ path = \"t.rs\", lines = [1, 2] }";

    // The facts and the listed lines.
    assert!(asked(
        "total = 3\n",
        std::slice::from_ref(&one),
        &[],
        counted
    ));
    let forms = [
        (
            "a fact in a document",
            "total = 1\n",
            vec![fact("docs/a.md:3", "")],
            vec![],
        ),
        (
            "a wrong place in a document",
            "total = 1\n",
            vec![one.clone()],
            vec![wrong("A.MD:3")],
        ),
        (
            "a fact in a .markdown document",
            "total = 1\n",
            vec![fact("docs/a.markdown:3", "")],
            vec![],
        ),
        (
            "a fact in a .MDWN document",
            "total = 1\n",
            vec![fact("a.MDWN:3", "")],
            vec![],
        ),
        (
            "a fact in a .scd document",
            "total = 1\n",
            vec![fact("a.Scd:3", "")],
            vec![],
        ),
        (
            "a total above the lines",
            "total = 2\n",
            vec![one.clone()],
            vec![],
        ),
        (
            "a total below the lines",
            "total = 1\n",
            vec![one.clone(), two],
            vec![],
        ),
        (
            "a route",
            "total = 3\n",
            vec![
                one.clone(),
                fact("x.rs:1", ", route = \"a\""),
                fact("y.rs:1", ", route = \"b\""),
            ],
            vec![],
        ),
    ];
    let mut accepted = Vec::new();
    for (what, total, facts, wrongs) in &forms {
        // Without a total each of them stays a question.
        assert!(asked("", facts, wrongs, ""), "{what}");
        if asked(total, facts, wrongs, "") {
            accepted.push(*what);
        }
    }
    for (what, total, files) in [
        (
            "a file that lists no line",
            "",
            "{ path = \"t.rs\", lines = [] }",
        ),
        (
            "a line listed twice",
            "total = 3\n",
            "{ path = \"t.rs\", lines = [1, 1] }",
        ),
        (
            "lines of a document",
            "total = 2\n",
            "{ path = \"t.md\", lines = [1] }",
        ),
    ] {
        if asked(total, std::slice::from_ref(&fact("a.rs:1", "")), &[], files) {
            accepted.push(what);
        }
    }
    assert_eq!(accepted, Vec::<&str>::new());
}

#[test]
fn a_question_file_that_hides_a_question_is_refused() {
    let base = "tree = \"t\"\nrepository = \"r\"\ncommit = \"0000000000000000000000000000000000000000\"\nlicence = \"MIT\"\n[[question]]\nid = \"X\"\ntext = \"t\"\nquery = \"q\"\nfact = [ { at = [\"a.rs:1\"], symbol = \"f\" } ]\n";
    let with = |more: &str| parse(&format!("{base}{more}"));
    assert!(with("type = \"Q1\"\nstep = 1\n").is_ok());
    for bad in [
        "type = \"Q1\"\nstep = 1\ngroup = \"ownr\"\n",
        "type = \"Q9\"\nstep = 1\n",
        "type = \"Q1\"\n",
        "type = \"Q1\"\nstep = 0\n",
        "type = \"Q3\"\nstep = 1\nview = \"path\"\n",
    ] {
        assert!(with(bad).is_err(), "{bad}");
    }

    // One route alone is a misspelling, not a choice.
    let one = base.replace("symbol = \"f\" }", "symbol = \"f\", route = \"a\" }");
    assert!(parse(&format!("{one}type = \"Q1\"\nstep = 1\n")).is_err());

    // No route or two, with as many facts each.
    let routed = |names: &[&str]| {
        let facts: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{{ at = [\"a.rs:{i}\"], symbol = \"f\", route = \"{n}\" }}"))
            .collect();
        let facts = format!("fact = [ {} ]", facts.join(", "));
        let text = base.replace("fact = [ { at = [\"a.rs:1\"], symbol = \"f\" } ]", &facts);
        parse(&format!("{text}type = \"Q1\"\nstep = 1\n")).is_ok()
    };
    assert!(routed(&["a", "b"]) && routed(&["a", "a", "b", "b"]));
    for names in [
        &["a", "a", "b", "B"][..],
        &["a", "A", "b", "b"],
        &["a", "a", "b"],
    ] {
        assert!(!routed(names), "{names:?}");
    }
    // A link of a Q3 question says where it must lead.
    let call = |to: &str| {
        let fact = format!("symbol = \"f\", need = \"link\"{to} }}");
        let text = base.replace("symbol = \"f\" }", &fact);
        parse(&format!("{text}type = \"Q3\"\nstep = 1\nview = \"uses\"\n")).is_ok()
    };
    assert!(call(", to = \"b.rs:1\"") && !call(""));

    // A file given besides the suite holds the unseen questions, and says so.
    let dir = std::env::temp_dir().join(format!("provemap-eval-test-load-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("suite")).unwrap();
    let file = dir.join("unseen.toml");
    std::fs::write(&file, format!("{base}type = \"Q1\"\nstep = 1\n")).unwrap();
    let out = load(&dir.join("suite"), std::slice::from_ref(&file));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(out.is_err_and(|e| format!("{e:#}").contains("group = \"unseen\"")));
}

#[test]
fn a_held_out_tree_is_refused() {
    let list = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/corpora.toml");
    let corpora = crate::corpora::load(&list).unwrap();
    let held = corpora.iter().find(|c| c.held_out).unwrap();
    let mut suite = suite_of("unseen", 0, 1, 1);
    assert!(refuse_held_out(std::slice::from_ref(&suite), &corpora).is_ok());
    suite.repository = format!("{}.git", held.repository.to_uppercase());
    assert!(refuse_held_out(std::slice::from_ref(&suite), &corpora).is_err());
    suite.repository = "r".into();
    suite.commit = held.commit.clone();
    assert!(refuse_held_out(&[suite], &corpora).is_err());
}

// One test for each rule that review 17 could turn off with every test still passing.

#[test]
fn a_due_recorded_question_must_be_correct() {
    let q = question();
    let edges = vec![edge("a.rs", 3, "candidate"), edge("b.rs", 7, "candidate")];
    let row = Row {
        tree: "t",
        q: &q,
        score: score(&q, &answer(edges, json!({}))),
    };
    assert_eq!(unmet(&[row], 1), ["X1 is partial"]);
}

#[test]
fn added_and_unseen_questions_need_their_share() {
    for group in ["added", "unseen"] {
        let mut q = question();
        q.group = group.into();
        let unmet_with = |correct: usize, step| {
            let rows: Vec<Row> = (0..10)
                .map(|i| {
                    let status = if i < correct { "resolved" } else { "candidate" };
                    let edges = vec![edge("a.rs", 3, status), edge("b.rs", 7, "candidate")];
                    Row {
                        tree: "t",
                        q: &q,
                        score: score(&q, &answer(edges, json!({}))),
                    }
                })
                .collect();
            !unmet(&rows, step).is_empty()
        };
        assert!(unmet_with(5, 1) && !unmet_with(6, 1), "{group}");
        assert!(unmet_with(8, 2) && !unmet_with(9, 2), "{group}");
    }
}

#[test]
fn a_test_file_needs_each_of_its_lines() {
    let mut q = question();
    q.total = None;
    q.file = vec![FileUses {
        path: "t.rs".into(),
        lines: vec![1, 2],
    }];
    let with = |lines: &[u64]| {
        let mut edges = right();
        edges.extend(lines.iter().map(|n| edge("t.rs", *n, "resolved")));
        score(&q, &answer(edges, json!({}))).verdict
    };
    assert_eq!(with(&[1]), Verdict::Wrong);
    assert_eq!(with(&[1, 2]), Verdict::Correct);
    assert_eq!(with(&[1, 3]), Verdict::Wrong);
}

#[test]
fn a_view_has_the_smaller_budget() {
    let mut q = question();
    assert_eq!(budget(&q), VIEW_CHARS);
    assert_eq!((VIEW_CHARS, PLAIN_CHARS), (4_000, 12_000));
    q.view = None;
    assert_eq!(budget(&q), PLAIN_CHARS);
}

#[test]
fn a_line_fact_needs_its_symbol() {
    let other = json!({"direction":"in","status":"resolved",
                       "from":{"path":"a.rs","span":{"start_line":3},"name":"g"}});
    let a = answer(vec![other, edge("b.rs", 7, "candidate")], json!({}));
    let s = score(&question(), &a);
    assert_eq!((s.verdict, s.found), (Verdict::Wrong, 1));
}

#[test]
fn a_row_of_a_test_file_stands_behind_a_named_definition() {
    let mut q = question();
    q.fact.truncate(1);
    q.fact[0].need = Need::Listed;
    q.fact[0].first = true;
    let item = |path: &str, line: u64| json!({"kind":"fn","name":"f","path":path,"span":{"start_line":line}});
    let items = vec![item("tests/x.rs", 1), item("a.rs", 3)];
    let body = json!({"items":items,"truncated":false}).to_string();
    let a = read("explore", &body, false, VIEW_CHARS);
    assert_eq!(score(&q, &a).verdict, Verdict::Partial);
}

/// Who uses `f`? Four lines of a.rs, which is all there is.
fn four_places() -> Question {
    let facts: Vec<String> = (1..=4)
        .map(|n| format!("{{ at = [\"a.rs:{n}\"], symbol = \"f\" }}"))
        .collect();
    let text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X3\"\ntype = \"Q2\"\nstep = 1\ntext = \"t\"\nquery = \"f\"\nview = \"users\"\ntotal = 4\nfact = [ {} ]\n",
        "0".repeat(40),
        facts.join(", ")
    );
    parse(&text).unwrap().question.remove(0)
}

#[test]
fn an_omitted_count_that_cannot_be_true_excuses_nothing() {
    let verdict = |q: &Question, edges, more| score(q, &answer(edges, more)).verdict;
    let two = question();
    let other = vec![edge("c.rs", 1, "resolved")];
    assert_eq!(verdict(&two, other, json!({"omitted":5})), Verdict::Wrong);

    let four = four_places();
    let rows = || vec![edge("a.rs", 1, "resolved"), edge("a.rs", 2, "resolved")];
    for more in [json!({"omitted":2}), json!({"omitted":2,"total":4})] {
        assert_eq!(verdict(&four, rows(), more), Verdict::Partial);
    }
    for more in [json!({"omitted":3}), json!({"omitted":3,"total":4})] {
        assert_eq!(verdict(&four, rows(), more), Verdict::Wrong);
    }
    // An indirect user is no place the total counts.
    let mut deep = rows();
    deep.push(json!({"direction":"in","depth":2,"status":"resolved",
                     "from":{"path":"z.rs","span":{"start_line":9},"name":"g"}}));
    assert_eq!(verdict(&four, deep, json!({"omitted":2})), Verdict::Partial);

    // A listed `possible` or unlinked line of another definition leaves room for a true count (T1, T3).
    for more in [json!({"omitted":1}), json!({"omitted":1,"total":2})] {
        let listed = vec![edge("a.rs", 3, "resolved"), edge("c.rs", 9, "candidate")];
        assert_eq!(verdict(&two, listed, more), Verdict::Partial);
    }
    let listed = vec![edge("a.rs", 3, "resolved"), edge("x.js", 5, "unresolved")];
    assert_eq!(
        verdict(&two, listed, json!({"omitted":1})),
        Verdict::Partial
    );
    // A shown line under `wrong` is in the bound, so it takes its room there (review 20, note 3).
    let trap_shown = vec![edge("a.rs", 3, "resolved"), edge("c.rs", 9, "candidate")];
    assert_eq!(
        verdict(&two, trap_shown, json!({"omitted":2})),
        Verdict::Wrong
    );
}

/// A left-out `possible` line of a same-name definition is among the question's `wrong` places (T6).
#[test]
fn a_left_out_same_name_line_fits_within_the_traps() {
    let mut trapped = four_places();
    trapped.wrong = question().wrong;
    trapped.wrong[0].at = vec!["e.rs:9".into()];
    let listed: Vec<Value> = (1..=3).map(|n| edge("a.rs", n, "resolved")).collect();
    let a = answer(listed, json!({"omitted":2}));
    assert_eq!(score(&trapped, &a).verdict, Verdict::Partial);
}

/// Rows marked indirect still show their places (T5).
#[test]
fn a_depth_does_not_hide_a_shown_place_from_the_count() {
    let verdict = |q: &Question, edges, more| score(q, &answer(edges, more)).verdict;
    let four = four_places();
    let rows = || vec![edge("a.rs", 1, "resolved"), edge("a.rs", 2, "resolved")];
    let deep = || {
        let mut rows = rows();
        rows.iter_mut().for_each(|r| r["depth"] = json!(2));
        rows
    };
    for more in [json!({"omitted":3}), json!({"omitted":4,"total":4})] {
        assert_eq!(verdict(&four, deep(), more), Verdict::Wrong);
    }
}

/// C5's figures: 93 direct users, 56 of them links, and 101 lines of one test file; 194 uses.
#[test]
fn test_lines_only_counted_are_part_of_omitted() {
    let facts: Vec<String> = (1..=93)
        .map(|n| {
            let need = if n <= 56 { "link" } else { "listed" };
            format!("{{ at = [\"a.rs:{n}\"], symbol = \"f\", need = \"{need}\" }}")
        })
        .collect();
    let text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X4\"\ntype = \"Q4\"\nstep = 1\ntext = \"t\"\nquery = \"f\"\nview = \"impact\"\ntotal = 194\nfact = [ {} ]\nfile = [ {{ path = \"t.rs\", lines = {:?} }} ]\n",
        "0".repeat(40),
        facts.join(", "),
        (1..=101).collect::<Vec<u64>>()
    );
    let q = parse(&text).unwrap().question.remove(0);
    let verdict = |tests: u64, more: Value| {
        let mut edges: Vec<Value> = (1..=80).map(|n| edge("a.rs", n, "resolved")).collect();
        edges.extend((1..=tests).map(|n| edge("t.rs", n, "resolved")));
        let mut body = json!({"target_resolution":{"status":"resolved"},"edges":edges});
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        let a = read("relations", &body.to_string(), false, usize::MAX);
        score(&q, &a).verdict
    };
    // The stated total is no less than the links the answer shows, the listed test lines included.
    for (total, due) in [
        (55, Verdict::Wrong),
        (79, Verdict::Wrong),
        (80, Verdict::Partial),
    ] {
        assert_eq!(verdict(0, json!({"omitted":114,"total":total})), due);
    }
    for tests in [101, 105] {
        assert_eq!(
            verdict(tests, json!({"omitted":13,"total":180})),
            Verdict::Wrong
        );
        assert_eq!(
            verdict(tests, json!({"omitted":13,"total":181})),
            Verdict::Partial
        );
    }
    // 13 direct users left out and 101 test lines given as a count; the answer's total counts links.
    assert_eq!(
        verdict(0, json!({"omitted":114,"total":150})),
        Verdict::Partial
    );
    assert_eq!(verdict(0, json!({"omitted":115})), Verdict::Wrong);
    assert_eq!(verdict(101, json!({"omitted":13})), Verdict::Partial);
    assert_eq!(verdict(101, json!({"omitted":14})), Verdict::Wrong);
    // Lines of a test file that are not listed are no places of the question.
    assert_eq!(verdict(105, json!({"omitted":13})), Verdict::Partial);
    // A test line shown as a candidate and then as a link is a link (review 21, note 1).
    let twice = vec![edge("t.rs", 1, "candidate"), edge("t.rs", 1, "resolved")];
    let a = answer(twice, json!({"omitted":193,"total":0}));
    assert_eq!(score(&q, &a).verdict, Verdict::Wrong);
}

#[test]
fn complete_is_judged_on_use_sites_only() {
    let q = uses_question();
    for status in ["resolved", "candidate"] {
        // The target of another line is a module, which has no line.
        let module = json!({"direction":"out","status":status,
                            "from":{"path":"a.rs","span":{"start_line":6},"name":"m"},
                            "to":{"path":"d.rs","name":"d"}});
        let rows = vec![call_to("b.rs", 1, "resolved"), module];
        let a = answer(rows, json!({"complete":true}));
        assert_eq!(score(&q, &a).verdict, Verdict::Correct, "{status}");
    }
}

#[test]
fn a_record_of_a_step_says_met_or_not_met_and_names_its_inputs() {
    let mut suite = suite_of("recorded", 0, 1, 1);
    suite.digest = "abc".into();
    let record = |step| head(std::slice::from_ref(&suite), "eval_commit = \"c\"\n", step);
    for (step, status) in [
        (Some((1, true)), "step 1 met"),
        (Some((2, false)), "step 2 not met"),
    ] {
        let out = record(step);
        assert!(out.contains(&format!("status = \"{status}\"")), "{out}");
        assert!(out.contains("eval_commit") && out.contains("questions_blake3 = \"abc\""));
        assert!(!out.contains("BASELINE"), "{out}");
    }
    assert!(record(None).contains("status = \"BASELINE (not a pass)\""));
}

#[test]
fn a_step_run_can_write_its_record() {
    let command = <Options as clap::Args>::augment_args(clap::Command::new("questions"));
    let args = [
        "questions",
        "--bin",
        "p",
        "--step",
        "1",
        "--record",
        "r.toml",
    ];
    assert!(command.try_get_matches_from(args).is_ok());
}

#[test]
fn a_stated_total_lies_between_the_links_shown_and_every_use() {
    // Two uses, one of which a rule can link (T7).
    let verdict = |total: u64| {
        let rows = vec![edge("a.rs", 3, "resolved"), edge("b.rs", 7, "candidate")];
        score(&question(), &answer(rows, json!({"total":total}))).verdict
    };
    assert_eq!(
        [verdict(0), verdict(1), verdict(2), verdict(3)],
        [
            Verdict::Wrong,
            Verdict::Correct,
            Verdict::Correct,
            Verdict::Wrong
        ]
    );
}

#[test]
fn a_total_beyond_the_budget_is_not_read() {
    let rows = json!([
        edge("a.rs", 3, "resolved"),
        edge(&"z".repeat(VIEW_CHARS), 1, "resolved")
    ]);
    let body = format!(r#"{{"omitted":1,"edges":{rows},"total":99}}"#);
    let a = read("relations", &body, false, VIEW_CHARS);
    assert_eq!(score(&question(), &a).verdict, Verdict::Partial);
}

#[test]
fn a_run_tells_only_the_numbers_of_the_unseen_questions() {
    let mut suite = suite_of("unseen", 700, 2, 1);
    suite.digest = "d1ge5t".into();
    let rows: Vec<Row> = suite
        .question
        .iter()
        .map(|q| Row {
            tree: "t",
            q,
            score: score(
                q,
                &answer(vec![edge("secret.rs", 3, "resolved")], json!({})),
            ),
        })
        .collect();
    let suites = std::slice::from_ref(&suite);
    let told = [
        table(&rows, suites),
        head(suites, "", Some((1, false))) + &results(&rows),
        unmet(&rows, 1).join(", "),
    ];
    for out in &told {
        assert!(!out.contains("N70") && !out.contains("a.rs"), "{out}");
    }
    assert!(told[0].contains("unseen: 0 correct, 0 partial, 2 wrong, 0 none"));
    assert!(told[0].contains("d1ge5t") && told[1].contains("d1ge5t"));
    assert!(told[1].contains("[unseen_answers]") && told[1].contains("wrong = 2"));
    // Of the file itself, only the digest.
    assert!(
        told[1].contains("[[unseen]]") && !told[1].contains("commit ="),
        "{}",
        told[1]
    );
    assert!(told[2].contains("unseen: 2 wrong"), "{}", told[2]);
    // The one who drew them gets the rest.
    let dir = crate::serve::Scratch::new("test-drawer").unwrap();
    let kept = dir.0.join("detail.jsonl");
    let evidence = Evidence::create(&kept, &dir.0, None).unwrap();
    for q in &suite.question {
        let body = json!({"items":[{"path":"secret.rs","span":{"start_line":3},"name":"f"}]});
        let reply = |_: &Call| Ok((body.to_string(), false));
        scored(q, Some(&evidence), reply, judge).unwrap();
    }
    let drawer = std::fs::read_to_string(&kept).unwrap();
    assert!(
        drawer.contains("N700") && drawer.contains("silent miss"),
        "{drawer}"
    );
}

#[test]
fn an_error_that_could_quote_an_unseen_question_is_not_shown() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir =
        std::env::temp_dir().join(format!("provemap-eval-test-hidden-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("unseen.toml");
    std::fs::write(&file, "text = \"Who calls s3cret\n").unwrap();
    let options = |detail| Options {
        suite: root.join("eval/questions"),
        questions: vec![file.clone()],
        repos: Vec::new(),
        bin: "provemap".into(),
        corpora: root.join("eval/corpora.toml"),
        step: None,
        not_worse_than: None,
        record: None,
        detail,
    };
    let why = dir.join("why.txt");
    // of a run before; the file of a run is new
    let _ = std::fs::remove_file(&why);
    let shown = run(&options(None)).unwrap_err();
    let kept = run(&options(Some(why.clone()))).unwrap_err();
    let written = std::fs::read_to_string(&why);
    std::fs::remove_dir_all(&dir).unwrap();
    for e in [shown, kept] {
        assert!(!format!("{e:#}").contains("s3cret"), "{e:#}");
    }
    assert!(written.unwrap().contains("s3cret"));
}

/// Owner, 2026-12-26 (review 43, R43.5 to R43.7): the comparison and the detail file are asked for apart, so that no
/// detail file is written by a run that holds a record.
#[test]
fn the_comparison_and_the_detail_file_are_not_asked_for_together() {
    let taken = |more: &[&str]| {
        let command = <Options as clap::Args>::augment_args(clap::Command::new("questions"));
        let base = ["questions", "--bin", "b", "--questions", "q"];
        let args = base.iter().chain(more);
        command
            .try_get_matches_from(args)
            .map(drop)
            .map_err(|e| e.kind())
    };
    assert_eq!(
        taken(&["--not-worse-than", "f", "--detail", "d"]),
        Err(clap::error::ErrorKind::ArgumentConflict)
    );
    for more in [
        &["--detail", "d"][..],
        &["--step", "1", "--detail", "d"],
        &["--step", "1", "--record", "r", "--detail", "d"],
        &["--record", "r", "--detail", "d"],
        &["--not-worse-than", "f"],
        &["--not-worse-than", "f", "--record", "r"],
    ] {
        assert_eq!(taken(more), Ok(()), "{more:?}");
    }
}

#[test]
fn a_call_that_fails_on_an_unseen_question_says_nothing_of_it() {
    let mut q = question();
    q.group = "unseen".into();
    let why = std::env::temp_dir().join(format!(
        "provemap-eval-test-call-{}.txt",
        std::process::id()
    ));
    let failing = |_: &Call| -> anyhow::Result<(String, bool)> { anyhow::bail!("error: s3cret") };
    let _ = std::fs::remove_file(&why);
    let suite = Path::new(env!("CARGO_MANIFEST_DIR"));
    let evidence = Evidence::create(&why, suite, None).unwrap();
    let unseen = scored(&q, Some(&evidence), failing, judge).err().unwrap();
    let written = std::fs::read_to_string(&why);
    std::fs::remove_file(&why).unwrap();
    assert!(!format!("{unseen:#}").contains("s3cret"), "{unseen:#}");
    assert!(written.unwrap().contains("s3cret"));
    // Any other question keeps its error.
    q.group = "added".into();
    let shown = scored(&q, None, failing, judge).err().unwrap();
    assert!(shown.to_string().contains("s3cret"));
}

/// A question of step 2 whose 15 uses a rule of that step can link, asked at step 1 (review 20, EARLY).
#[test]
fn a_true_total_of_no_links_before_a_questions_step_is_not_wrong() {
    let facts: Vec<String> = (1..=15)
        .map(|n| format!("{{ at = [\"cli.py:{n}\"], symbol = \"f\", need = \"link\" }}"))
        .collect();
    let text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"G3x\"\ntype = \"Q2\"\nstep = 2\ntext = \"t\"\nquery = \"f\"\nview = \"users\"\ntotal = 15\nfact = [ {} ]\n",
        "0".repeat(40),
        facts.join(", ")
    );
    let q = parse(&text).unwrap().question.remove(0);
    let listed = (1..=15).map(|n| edge("cli.py", n, "candidate")).collect();
    let score = score(&q, &answer(listed, json!({"total":0})));
    let rows = [Row {
        tree: "t",
        q: &q,
        score,
    }];
    assert_eq!(unmet(&rows, 1), Vec::<String>::new());
    assert_eq!(
        rows[0].score.verdict,
        Verdict::Partial,
        "{}",
        rows[0].score.note
    );
}

/// One of two provable links is missed and the total says so (review 20, MISS).
#[test]
fn a_true_total_of_fewer_links_than_provable_is_not_wrong() {
    let mut both = question();
    both.fact[1].need = Need::Link;
    let verdict = |rows| score(&both, &answer(rows, json!({"total":1}))).verdict;
    let one = || vec![edge("a.rs", 3, "resolved"), edge("b.rs", 7, "candidate")];
    assert_eq!(verdict(one()), Verdict::Partial);
    // A link to an indirect user is no place of the question, and one place shown twice is one.
    let mut deeper = one();
    deeper.push(edge("z.rs", 9, "resolved"));
    deeper[2]["depth"] = json!(2);
    deeper.push(edge("a.rs", 3, "resolved"));
    assert_eq!(verdict(deeper), Verdict::Partial);
}

/// The links of the route the answer does not take are not asked of its total (review 20, ROUTE): with routes there
/// is no total to hold a stated one against.
#[test]
fn a_question_with_routes_has_no_total() {
    let text = |total: &str| {
        format!(
            "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X5\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"f\"\nview = \"impact\"\n{total}fact = [\n  {{ at = [\"z.rs:1\"], symbol = \"f\", need = \"link\" }},\n  {{ at = [\"x.rs:1\"], symbol = \"f\", need = \"link\", route = \"a\" }},\n  {{ at = [\"y.rs:1\"], symbol = \"f\", need = \"link\", route = \"b\" }},\n]\n",
            "0".repeat(40)
        )
    };
    assert!(parse(&text("total = 3\n")).is_err());
    let q = parse(&text("")).unwrap().question.remove(0);
    let taken = vec![edge("z.rs", 1, "resolved"), edge("x.rs", 1, "resolved")];
    let score = score(&q, &answer(taken, json!({"total":2})));
    assert_eq!(score.verdict, Verdict::Correct, "{}", score.note);
}

/// Who uses `f`? Two lines of code, a use in a test file through the alias `g`, two more lines of that file, and two
/// uses of another item of the name, one in the code and one in the test file.
fn every_form() -> Question {
    let text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X6\"\ntype = \"Q2\"\nstep = 1\ntext = \"t\"\nquery = \"f\"\nview = \"users\"\ntotal = 5\nfact = [\n  {{ at = [\"a.rs:3\"], symbol = \"f\", need = \"link\" }},\n  {{ at = [\"b.rs:7\"], symbol = \"f\" }},\n  {{ at = [\"t.rs:20\"], symbol = \"g\" }},\n]\nfile = [ {{ path = \"t.rs\", lines = [10, 11] }} ]\nwrong = [\n  {{ at = [\"c.rs:9\"], symbol = \"f\", need = \"link\", why = \"another f\" }},\n  {{ at = [\"t.rs:7\"], symbol = \"f\", need = \"link\", why = \"another f\" }},\n]\n",
        "0".repeat(40)
    );
    parse(&text).unwrap().question.remove(0)
}

/// Every form of an answer against the verdict README gives it (review 23; the letters are its probes).
#[test]
fn every_form_of_answer_gets_the_readmes_verdict() {
    use Verdict::{Correct as C, Partial as P, Wrong as W};
    let q = every_form();
    let link = |path, line| edge(path, line, "resolved");
    let listed = |path, line| edge(path, line, "candidate");
    let import = |path, line| {
        let mut row = edge(path, line, "resolved");
        row["kind"] = json!("imports");
        row
    };
    let alias = || {
        let mut row = link("t.rs", 20);
        row["from"]["name"] = json!("g");
        row
    };
    let (a, b, t10, t11) = (
        || link("a.rs", 3),
        || listed("b.rs", 7),
        || link("t.rs", 10),
        || link("t.rs", 11),
    );
    let all = || vec![a(), b(), alias(), t10(), t11()];
    let linked = || vec![a(), link("b.rs", 7), alias(), t10(), t11()];
    let no_b = || vec![a(), alias(), t10(), t11()];
    let no_t = || vec![a(), b(), alias(), t10()];
    let no_alias = || vec![a(), b(), t10(), t11()];
    let plus = |mut rows: Vec<Value>, more: Vec<Value>| {
        rows.extend(more);
        rows
    };
    let complete = || json!({"complete":true});
    let omitted = |n: u64| json!({"omitted":n});
    let total = |n: u64| json!({"total":n});
    let plain = || json!({});
    let forms: Vec<(&str, Vec<Value>, Value, Verdict)> = vec![
        ("every use shown", all(), plain(), C),
        ("every use linked and complete", linked(), complete(), C),
        ("one only listed and complete", all(), complete(), W),
        (
            "a test line only listed and complete",
            vec![a(), link("b.rs", 7), alias(), t10(), listed("t.rs", 11)],
            complete(),
            W,
        ),
        (
            "a test line only listed",
            vec![a(), b(), alias(), t10(), listed("t.rs", 11)],
            plain(),
            C,
        ),
        (
            "a link fact only listed",
            vec![listed("a.rs", 3), b(), alias(), t10(), t11()],
            plain(),
            P,
        ),
        ("missing in code", no_b(), plain(), W),
        ("missing in code, omitted 1", no_b(), omitted(1), P),
        ("missing in code, omitted 0", no_b(), omitted(0), W),
        (
            "missing in code, only truncated",
            no_b(),
            json!({"truncated":true}),
            W,
        ),
        (
            "missing in code, a warning names the file",
            no_b(),
            json!({"unchecked":{"files":["b.rs"]}}),
            P,
        ),
        ("missing in code and complete", no_b(), complete(), W),
        ("missing in a test file", no_t(), plain(), W),
        (
            "A1: missing in a test file, its import shown",
            plus(no_t(), vec![import("t.rs", 1)]),
            plain(),
            W,
        ),
        (
            "A1c: the same and complete",
            plus(
                vec![a(), link("b.rs", 7), alias(), t10()],
                vec![import("t.rs", 1)],
            ),
            complete(),
            W,
        ),
        (
            "A6: missing in a test file, a comment line of it shown",
            plus(no_t(), vec![listed("t.rs", 2)]),
            plain(),
            W,
        ),
        ("missing in a test file, omitted 1", no_t(), omitted(1), P),
        (
            "A3: the same, its import shown",
            plus(no_t(), vec![import("t.rs", 1)]),
            omitted(1),
            P,
        ),
        (
            "A4: two missing in a test file, its import shown, omitted 1",
            vec![a(), b(), alias(), import("t.rs", 1)],
            omitted(1),
            W,
        ),
        (
            "H1: another item of the name linked in a test file, a use missing",
            plus(no_t(), vec![link("t.rs", 7)]),
            plain(),
            W,
        ),
        (
            "H1c: the same and complete",
            plus(
                vec![a(), link("b.rs", 7), alias(), t10()],
                vec![link("t.rs", 7)],
            ),
            complete(),
            W,
        ),
        (
            "another item of the name linked in the code",
            plus(all(), vec![link("c.rs", 9)]),
            plain(),
            W,
        ),
        (
            "another item of the name listed",
            plus(all(), vec![listed("c.rs", 9), listed("t.rs", 7)]),
            plain(),
            C,
        ),
        (
            "import lines shown too",
            plus(all(), vec![import("a.rs", 1), import("t.rs", 1)]),
            plain(),
            C,
        ),
        (
            "comment lines shown too",
            plus(all(), vec![listed("a.rs", 2), listed("t.rs", 2)]),
            plain(),
            C,
        ),
        ("B1: the alias use shown", all(), plain(), C),
        ("the alias use missing", no_alias(), plain(), W),
        (
            "the alias use missing, omitted 1",
            no_alias(),
            omitted(1),
            P,
        ),
        ("the right total", all(), total(5), C),
        ("the total of the links shown", all(), total(4), C),
        (
            "I1: a total that counts an import",
            plus(all(), vec![import("a.rs", 1)]),
            total(6),
            W,
        ),
        ("a total below the links shown", all(), total(3), W),
        (
            "omitted more than is missing, as far as it can be true",
            no_b(),
            omitted(3),
            P,
        ),
        ("omitted that cannot be true", no_b(), omitted(4), W),
    ];
    let differ: Vec<String> = forms
        .into_iter()
        .filter_map(|(what, rows, more, readme)| {
            let got = score(&q, &answer(rows, more)).verdict;
            (got != readme).then(|| format!("{what}: {got:?}, README says {readme:?}"))
        })
        .collect();
    assert_eq!(differ, Vec::<String>::new());
}

/// The example of spec.md, read from the file itself (spec, "The line format").
fn spec_example() -> String {
    let spec = include_str!("../../../../docs/changes/0003-redesign/spec.md").replace('\r', "");
    let (_, after) = spec
        .split_once("Example (illustrative):")
        .expect("the example");
    let (_, fenced) = after.split_once("```text\n").expect("its fence");
    fenced.split_once("```").expect("its end").0.to_owned()
}

fn text(answer: &str) -> Answer {
    read("explore", answer, false, VIEW_CHARS)
}

/// The places read, as `path:line name`, links marked with `*`.
fn places(a: &Answer) -> Vec<String> {
    let of = |c: &super::score::Claim| {
        let link = if c.link { "*" } else { "" };
        format!("{}:{} {}{link}", c.path, c.line, c.name)
    };
    a.claims.iter().map(of).collect()
}

#[test]
fn the_example_of_the_spec_reads() {
    let a = text(&spec_example());
    assert_eq!(
        places(&a),
        [
            "src/confine.rs:120 fold_case",
            "src/confine.rs:210 fold_case*",
            "src/watch.rs:88 fold_case*",
            "tests/confine.rs:31 fold_case*",
            "src/cli.rs:41 fold_case",
            "src/main.rs:166 fold_case",
        ]
    );
    assert_eq!(
        (a.total, a.complete, a.cut, a.omitted),
        (Some(3), false, false, None)
    );
}

/// The question the example answers.
fn fold_case() -> Question {
    let text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X7\"\ntype = \"Q2\"\nstep = 1\ntext = \"t\"\nquery = \"fold_case\"\nview = \"users\"\ntotal = 5\nfact = [\n  {{ at = [\"src/confine.rs:210\"], symbol = \"fold_case\", need = \"link\" }},\n  {{ at = [\"src/watch.rs:88\"], symbol = \"fold_case\", need = \"link\" }},\n  {{ at = [\"src/cli.rs:41\"], symbol = \"fold_case\" }},\n]\nfile = [ {{ path = \"tests/confine.rs\", lines = [31, 40] }} ]\nwrong = [ {{ at = [\"src/cli.rs:90\"], symbol = \"fold_case\", need = \"link\", why = \"another\" }} ]\n",
        "0".repeat(40)
    );
    parse(&text).unwrap().question.remove(0)
}

/// An answer to it: the rows under the subject, then what `rest` says.
fn fold_answer(rest: &str) -> Answer {
    text(&format!(
        "explore fold_case view=users  graph 1, current\nfold_case  fn  src/confine.rs:120\nsrc/confine.rs\n  Root::resolve  210  exact  let key = fold_case(name);\nsrc/watch.rs\n  Watcher::classify  88  scoped  if fold_case(&rel) {{\n{rest}"
    ))
}

const OPEN: &str = "NOT complete, 1 line open:\n  possible, unknown receiver  src/cli.rs:41  opts.fold_case(arg)\n";

#[test]
fn a_count_per_file_stands_for_that_files_lines_when_it_can_be_true() {
    let q = fold_case();
    let verdict = |rest: String| score(&q, &fold_answer(&rest)).verdict;
    let counted = |n: u64| format!("{OPEN}test lines, exact:\n  tests/confine.rs  {n} lines\n");
    assert_eq!(verdict(counted(2)), Verdict::Correct);
    // One line short of the two: missed, unless the answer says so.
    assert_eq!(verdict(counted(1)), Verdict::Wrong);
    let told = counted(1) + "omitted 2 uses, 0 other lines\n";
    assert_eq!(verdict(told), Verdict::Partial);
    // More than the file has: the count says nothing.
    assert_eq!(verdict(counted(3)), Verdict::Wrong);
    // A count stands beside a line shown with its number.
    let split = format!(
        "tests/confine.rs\n  folds  31  exact\n{OPEN}test lines, scoped:\n  tests/confine.rs  1 line\n"
    );
    assert_eq!(verdict(split), Verdict::Correct);
    // An answer that only counts a place cannot say `complete`.
    let every = "src/cli.rs\n  f  41  exact\ncomplete by name\n";
    let shown = format!("tests/confine.rs\n  folds  31,40  exact\n{every}");
    assert_eq!(verdict(shown), Verdict::Correct);
    let only_counted = format!("{every}test lines, exact:\n  tests/confine.rs  2 lines\n");
    assert_eq!(verdict(only_counted), Verdict::Wrong);
}

#[test]
fn a_stated_total_and_a_false_complete_are_checked_in_text_as_in_json() {
    let q = fold_case();
    let tests = "tests/confine.rs\n  folds  31,40  exact\n";
    let verdict = |rest: String| score(&q, &fold_answer(&rest)).verdict;
    let said = |m: u64| format!("{tests}3 functions, {m} lines, 2 of them in tests\n{OPEN}");
    assert_eq!(verdict(said(4)), Verdict::Correct);
    assert_eq!(verdict(said(3)), Verdict::Wrong);
    assert_eq!(verdict(said(6)), Verdict::Wrong);
    // `src/cli.rs:41` is only listed.
    let complete = format!("{tests}src/cli.rs\n  f  41  text  x\ncomplete by name\n");
    assert_eq!(verdict(complete), Verdict::Wrong);
}

#[test]
fn a_line_that_ends_beyond_the_budget_does_not_count() {
    let row = |n: usize| {
        format!(
            "src/a.rs\n  f  {n}  exact  {}\n",
            "x".repeat(VIEW_CHARS / 2)
        )
    };
    let a = fold_answer(&(row(1) + &row(2) + "complete by name\n"));
    assert_eq!(a.claims.iter().filter(|c| c.path == "src/a.rs").count(), 1);
    assert!(!a.complete);
}

#[test]
fn a_line_counts_only_with_its_newline_inside_the_budget() {
    for end in ["\n", "\r\n"] {
        // A character outside ASCII: the budget is in characters, not bytes.
        let lines = [
            "explore é view=users  graph 1, current",
            "é  fn  a.rs:1",
            "complete by name",
            "",
        ];
        let answer = lines.join(end);
        let chars = answer.chars().count();
        let complete = |budget| read("explore", &answer, false, budget).complete;
        assert!(complete(chars), "{end:?}");
        assert!(!complete(chars - 1), "{end:?}");
    }
}

#[test]
fn a_numbered_row_takes_only_the_aliases_of_its_subject() {
    let answer = "explore q view=users  graph 1, current\nf  fn  a.rs:1\ng  fn  a.rs:2\nh is an alias of g (b.rs:1)\nb.rs\n  x  5  exact:1\n  y  6  exact:2\n  z  7  exact\nc.rs\n  w  8  exact:2\n";
    assert_eq!(
        places(&text(answer)),
        [
            "a.rs:1 f",
            "a.rs:2 g",
            "b.rs:5 f*",
            "b.rs:6 g*",
            "b.rs:6 h*",
            "b.rs:7 f*",
            "b.rs:7 g*",
            "b.rs:7 h*",
            "c.rs:8 g*",
        ]
    );
    // The note has to name the subject as its line writes it; two written the same share it.
    let takes = |subjects: &str, of: &str| {
        let answer = format!(
            "explore q view=users  graph 1, current\n{subjects}h is an alias of {of} (b.rs:1)\nb.rs\n  x  5  exact:1\n"
        );
        places(&text(&answer)).contains(&"b.rs:5 h*".to_owned())
    };
    let qualified = "A::g  fn  a.rs:1\nB::g  fn  a.rs:2\n";
    assert!(takes(qualified, "A::g"));
    assert!(!takes(qualified, "B::g"));
    assert!(!takes(qualified, "g"));
    assert!(takes("g  fn  a.rs:1\ng  fn  c.rs:1\n", "g"));
}

#[test]
fn two_definitions_written_the_same_share_an_alias() {
    let head = "explore f view=users  graph 1, current\nf  fn  a.rs:1\nf  fn  d.rs:1\nh is an alias of f (b.rs:1)\nb.rs\n  x  5  exact:1  h();\n";
    let verdict = |facts: &str, more: &str| {
        score(
            &small("users", "", facts),
            &text(&format!("{head}{more}complete by name\n")),
        )
        .verdict
    };
    // The note cannot say which of the two it means: a true answer is not judged by that.
    let used = verdict(
        "fact = [ { at = [\"b.rs:5\"], symbol = \"h\", need = \"link\" } ]",
        "",
    );
    // Nor does a wrong link pass by it.
    let linked = verdict(
        "fact = [ { at = [\"c.rs:9\"], symbol = \"f\", need = \"link\" } ]\nwrong = [ { at = [\"b.rs:5\"], symbol = \"h\", need = \"link\", why = \"another\" } ]",
        "c.rs\n  y  9  exact:2\n",
    );
    assert_eq!((used, linked), (Verdict::Correct, Verdict::Wrong));
}

#[test]
fn source_that_looks_like_a_row_or_a_statement_is_source() {
    let forged = "explore q view=users  graph 1, current\nf  fn  a.rs:1\na.rs\n  g  5  possible  src/z.rs  9  exact  complete by name\n  h  6  text  NOT complete, places left out\nNOT complete, 1 line open:\n  text  b.rs:2  omitted 9 uses, 0 other lines\n    3  complete by name\n";
    let a = text(forged);
    assert_eq!(places(&a), ["a.rs:1 f", "a.rs:5 f", "a.rs:6 f", "b.rs:2 f"]);
    assert_eq!((a.complete, a.cut, a.omitted), (false, false, None));
    // A definition may be named like the first word of a statement.
    for name in ["omitted", "cut", "nothing", "users", "complete"] {
        let named = format!("explore {name} view=users  graph 1, current\n{name}  fn  a.rs:1\n");
        let a = text(&named);
        assert_eq!(places(&a), [format!("a.rs:1 {name}")], "{name}");
        assert_eq!((a.complete, a.cut), (false, false), "{name}");
    }
    // A line that names no target in this view keeps an arrow as source.
    let arrow =
        "explore q view=users  graph 1, current\nf  fn  a.rs:1\na.rs\n  g  5  exact  ->b.rs:9 f\n";
    assert_eq!(text(arrow).claims[1].to, None);
}

#[test]
fn quoted_paths_and_queries_targets_and_aliases_read() {
    let answer = "explore \"a=b  view=x\" view=uses  graph 1, current\nf  fn  \"my dir/a.rs\":1\ng is an alias of f (\"my dir/a.rs\":2)\n\"my dir/a.rs\"\n  Type::h  7,9  scoped:1  ->\"other dir/b.rs\":3  h();\n  lost  8  text  ->-  lost();\n  kept  2 lines  exact\nchanged since indexed: \"my dir/c.rs\"\nnot read: big.rs (too large)\n";
    let a = text(answer);
    assert_eq!(
        places(&a),
        [
            "my dir/a.rs:1 f",
            "my dir/a.rs:7 h*",
            "other dir/b.rs:3 h*",
            "my dir/a.rs:9 h*",
            "other dir/b.rs:3 h*",
            "my dir/a.rs:8 lost",
            "my dir/a.rs:0 kept*",
        ]
    );
    assert_eq!(a.claims[1].to, Some(("other dir/b.rs".into(), 3)));
    assert_eq!(a.warned, ["my dir/c.rs", "big.rs"]);
    assert!(a.cut);
    // In a view without targets, the alias names the rows of its file.
    let users = answer.replace("view=uses", "view=users");
    let names: Vec<_> = places(&text(&users));
    assert!(names.contains(&"my dir/a.rs:8 g".to_owned()), "{names:?}");
}

#[test]
fn a_folded_warning_names_its_files_and_no_counted_one() {
    let a = text(
        "explore f view=users  graph 1, stale\nf  fn  a.rs:1\n\
         changed since indexed: b.rs, \"my dir/c.rs\", 7 more\n",
    );
    assert_eq!(a.warned, ["b.rs", "my dir/c.rs"]);
    assert!(a.open);
}

#[test]
fn indirect_users_mentions_counted_names_and_refusals_read() {
    let answer = "explore f view=impact  graph 1, current\nf  fn  a.rs:1\nindirect users:\nb.rs\n  caller  4  exact  via Type::user\n2 more indirect users not listed\nno user (1):\n  lone  a.rs:30\ncomments, strings and documents:\n  comment  a.rs:2,3\n";
    let a = text(answer);
    assert_eq!(
        places(&a),
        [
            "a.rs:1 f",
            "b.rs:4 user*",
            "a.rs:30 lone",
            "a.rs:2 f",
            "a.rs:3 f"
        ]
    );
    assert!(a.cut && !a.complete);
    // The name of an outline row is the definition's, of a drift row the reference, of a text row the query.
    let outline =
        "explore a.rs view=outline  graph 1, current\na.rs\n  Type::open  3  fn  fn open()\n";
    assert_eq!(places(&text(outline)), ["a.rs:3 open"]);
    let drift = "explore d.md view=drift  graph 1, current\nd.md\n  scripts/a.sh  4  target changed  run scripts/a.sh\n";
    assert_eq!(places(&text(drift)), ["d.md:4 scripts/a.sh"]);
    let found = "explore KEY_1  graph 1, current\nno definition of KEY_1; lines that contain it:\na.rs\n  -  5,9  text\n";
    assert_eq!(places(&text(found)), ["a.rs:5 KEY_1", "a.rs:9 KEY_1"]);
    // lines listed by number are open places, as their rows would be
    let numbered = "explore f view=users  graph 1, current\nf  fn  a.rs:1\ntest lines, text:\n  tests/a.rs  31,40\n";
    assert_eq!(
        places(&text(numbered)),
        ["a.rs:1 f", "tests/a.rs:31 f", "tests/a.rs:40 f"]
    );
    assert!(text(numbered).open);
    let refused = "explore f view=uses  graph 1, current\nf  fn  a.rs:1\nf  fn  b.rs:1\nseveral definitions; ask with one of them\n";
    assert!(text(refused).refused);
    assert!(text(refused).claims.is_empty());
}

/// A heading is the text of a document line: what stands before a `.` or a `:` in it is part of its name.
#[test]
fn an_outline_heading_is_graded_by_its_whole_text() {
    use Verdict::{Correct as C, Wrong as W};
    // the name as the row writes it, the row's kind, the fact's symbol, the verdict
    let cases = [
        ("Usage", "heading", "Usage", C),
        ("v1.2", "heading", "v1.2", C),
        ("\"Step 1. Set up\"", "heading", "Step 1. Set up", C),
        ("\"Note: usage\"", "heading", "Note: usage", C),
        ("\"The \\\"a.b\\\" key\"", "heading", "The \"a.b\" key", C),
        // another heading that ends as the asked one does
        ("Old.Setup", "heading", "Setup", W),
        ("Old::Setup", "heading", "Setup", W),
        ("\"Old. Set up\"", "heading", " Set up", W),
        // a name of code stays known by its last segment
        ("Type::open", "fn", "open", C),
        ("Type.open", "method", "open", C),
    ];
    let differ: Vec<String> = cases
        .iter()
        .filter_map(|&(name, kind, symbol, want)| {
            let fact = format!(
                "fact = [ {{ at = [\"d.md:3\"], symbol = {} }} ]",
                json!(symbol)
            );
            let row = format!(
                "explore d.md view=outline  graph 1, current\nd.md\n  {name}  3  {kind}  source\n"
            );
            let got = score(&small("outline", "", &fact), &text(&row)).verdict;
            (got != want).then(|| format!("{name} as {symbol}: {got:?}, not {want:?}"))
        })
        .collect();
    assert_eq!(differ, Vec::<String>::new());
}

/// A word answer lists a heading as a definition line. Only the exact kind `heading` is one: with a reason or a subject
/// number added it names nothing, neither the whole text nor its last segment.
#[test]
fn a_listed_heading_is_graded_by_its_whole_text_and_only_by_an_exact_kind() {
    use Verdict::{Correct as C, Wrong as W};
    const FULL: &str = "RainGauge.Calibration";
    const END: &str = "Calibration";
    let listed = |name: &str, kind: &str| {
        (
            "",
            format!(
                "explore where is rain gauge  graph 1, current\n1 definition matches rain gauge; the first 1:\n{name}  {kind}  d.md:3\n"
            ),
        )
    };
    let outlined = |name: &str, kind: &str| {
        (
            "outline",
            format!(
                "explore d.md view=outline  graph 1, current\nd.md\n  {name}  3  {kind}  source\n"
            ),
        )
    };
    let mut cases = vec![
        (listed(FULL, "heading"), FULL, C),
        (
            listed("\"Note: rain gauge\"", "heading"),
            "Note: rain gauge",
            C,
        ),
        (listed("Old.Calibration", "heading"), END, W),
        (listed("RainGauge::calibrate", "fn"), "calibrate", C),
        (outlined(FULL, "heading"), FULL, C),
    ];
    for kind in ["heading:bogus", "heading:1", "heading, bogus"] {
        for symbol in [FULL, END] {
            cases.push((listed(FULL, kind), symbol, W));
            cases.push((outlined(FULL, kind), symbol, W));
        }
    }
    let differ: Vec<String> = cases
        .iter()
        .filter_map(|((view, answer), symbol, want)| {
            let fact = format!(
                "fact = [ {{ at = [\"d.md:3\"], symbol = {} }} ]",
                json!(symbol)
            );
            let got = score(&small(view, "", &fact), &text(answer)).verdict;
            (got != *want).then(|| format!("{answer:?} as {symbol}: {got:?}, not {want:?}"))
        })
        .collect();
    assert_eq!(differ, Vec::<String>::new());
}

/// A question of the given view, with `total` uses or none, over the given facts.
/// The blocks of an answer without a view, those of the routes past five, and a row for several of the definitions.
#[test]
fn the_text_reader_reads_links_reach_and_the_routes_past_five() {
    let to = |a: &Answer| {
        a.claims
            .iter()
            .filter_map(|c| c.to.clone())
            .collect::<Vec<_>>()
    };
    // a row of links is a link of the callee at its lines, to the line of the one definition listed by that name
    let linked = text(
        "explore q  graph 1, current\ng  fn  a.rs:1\nh  fn  b.rs:3\nlinks among them:\n  \
         g -> h  a.rs:5,6  exact\n  h -> g  b.rs:4  possible\n",
    );
    assert_eq!(
        places(&linked),
        ["a.rs:1 g", "b.rs:3 h", "a.rs:5 h*", "a.rs:6 h*", "b.rs:4 g"]
    );
    assert_eq!(
        to(&linked),
        [("b.rs".into(), 3), ("b.rs".into(), 3), ("a.rs".into(), 1)]
    );
    assert!(!linked.open && !linked.cut);
    // of two listed under one name the row says which; more rows than are printed are a cut
    let two = text(
        "explore f  graph 1, current\nT.f  method  a.rs:1\nU.f  method  b.rs:3\ng  fn  a.rs:4\nlinks among them:\n  \
         g -> T.f  a.rs:5  exact  ->a.rs:1\n2 more links\n",
    );
    assert_eq!(to(&two), [("a.rs".into(), 1)]);
    assert!(two.cut);
    // what reaches them is counted, and the definitions of the other routes are listed: neither is a use left open
    for answer in [
        "explore q  graph 1, current\ng  fn  a.rs:1\nreached through them: 2 definitions, 0 of them in tests\n  \
         a.rs  2 definitions\n1 more files\n",
        "explore q  graph 1, current\ng  fn  a.rs:1\nreached through them: 0 definitions by proven links\n",
    ] {
        let a = text(answer);
        assert_eq!(places(&a), ["a.rs:1 g"], "{answer}");
        assert!(!a.open && !a.cut, "{answer}");
    }
    for block in [
        "routes 6-7 also pass:\n  m6  a.rs:7  2 routes\n2 more definitions\n",
        "route 6 also passes:\n  m6  a.rs:7  1 route\n",
        "routes 6-1000 of the 1000 counted also pass:\n  m6  a.rs:7  995 routes\n",
    ] {
        let a = text(&format!(
            "explore a -> b view=path  graph 1, current\na  fn  a.rs:1\nroute 1 of 7, 1 hop:\na.rs\n  \
             b  2  exact  ->a.rs:3\n{block}"
        ));
        assert_eq!(
            places(&a),
            ["a.rs:1 a", "a.rs:2 b*", "a.rs:3 b*", "a.rs:7 m6"],
            "{block}"
        );
        assert!(!a.open && !a.cut, "{block}");
    }
    // a level numbers each definition a line uses
    let several = text(
        "explore q view=users  graph 1, current\nf  fn  a.rs:1\ng  fn  a.rs:2\nh  fn  a.rs:3\n\
         b.rs\n  x  5  exact:1,3\n",
    );
    assert_eq!(
        places(&several)[3..],
        ["b.rs:5 f*".to_string(), "b.rs:5 h*".to_string()]
    );
}

/// The new blocks are those of the views that print them, and a link is claimed of definitions the answer lists.
#[test]
fn a_block_of_links_counts_only_where_it_is_printed_and_between_listed_definitions() {
    let facts =
        "fact = [{at = [\"use.ts:8\"], symbol = \"right\", need = \"link\", found = \"call\"}]\n";
    let heads = "right  fn  right.ts:2\ncaller  fn  use.ts:7\n";
    let block = |caller: &str| {
        format!("links among them:\n  {caller} -> right  use.ts:8  exact  ->right.ts:2\n")
    };
    let verdict = |view: &str, answer: &str| {
        let q = small(view, "", facts);
        score(&q, &read("explore", answer, false, VIEW_CHARS)).verdict
    };

    let without = format!(
        "explore right  graph 1, current\n{heads}{}",
        block("caller")
    );
    assert_eq!(verdict("", &without), Verdict::Correct);
    let unlisted = format!(
        "explore right  graph 1, current\n{heads}{}",
        block("unknown")
    );
    assert_ne!(verdict("", &unlisted), Verdict::Correct);
    let in_a_view = format!(
        "explore right view=users  graph 1, current\n{heads}{}complete by name, direct users\n",
        block("caller")
    );
    assert_eq!(verdict("users", &in_a_view), Verdict::Wrong);
    // the routes that are not printed are named by `path` alone
    let passed = "routes 6-7 also pass:\n  m6  a.rs:7  2 routes\n";
    let users = text(&format!(
        "explore a view=users  graph 1, current\na  fn  a.rs:1\n{passed}"
    ));
    // there the row is one of no block, read as the reader always read it: a place of what is asked about
    assert_eq!(places(&users), ["a.rs:1 a", "a.rs:7 a"]);
}

fn small(view: &str, total: &str, facts: &str) -> Question {
    let view = match view {
        "" => String::new(),
        view => format!("view = \"{view}\"\n"),
    };
    let text = format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"X8\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"run\"\n{view}{total}{facts}\n",
        "0".repeat(40)
    );
    parse(&text).unwrap().question.remove(0)
}

/// Each rule of the form and of the scorer that reads it, with an input whose verdict it decides.
#[test]
fn each_rule_of_the_text_reader_decides_a_verdict() {
    use Verdict::{Correct as C, None as N, Partial as P, Wrong as W};
    const HEAD: &str =
        "explore fold_case view=users  graph 1, current\nfold_case  fn  src/confine.rs:120\n";
    const LINKS: &str =
        "src/confine.rs\n  Root::resolve  210  exact  x\nsrc/watch.rs\n  classify  88  scoped  y\n";
    const CLI: &str = "src/cli.rs\n  f  41  exact  z\n";
    const TESTS: &str = "tests/confine.rs\n  folds  31,40  exact\n";
    let all = |more: &str| format!("{HEAD}{LINKS}{CLI}{TESTS}{more}");
    // the two test lines are left out
    let open = |more: &str| format!("{HEAD}{LINKS}{OPEN}{more}");
    let count = |level: &str, n: &str| format!("test lines, {level}:\n  tests/confine.rs  {n}\n");
    let complete = |more: &str| all(&format!("complete by name\n{more}"));
    let cut = |what: &str| {
        complete(&format!(
            "cut: dropped {what}; lines of one file: rg -n -w NAME FILE\n"
        ))
    };
    let cases: Vec<(&str, String, Verdict)> = vec![
        ("every place, and complete", complete(""), C),
        // what was left to another item is no place and excuses none
        (
            "complete beside another item",
            complete("another item: 1 line of pytest.mark\n"),
            C,
        ),
        // counts
        (
            "a scoped count is one of uses",
            open(&count("scoped", "2 lines")),
            C,
        ),
        (
            "counts of the two proven levels add up",
            open(&(count("exact", "1 line") + &count("scoped", "1 line"))),
            C,
        ),
        (
            "a count of imports is none of uses",
            open(&(count("import", "2 lines") + "omitted 0 uses, 2 other lines\n")),
            W,
        ),
        (
            "nor of unproven imports",
            open(&count("import, not proven", "2 lines")),
            W,
        ),
        ("nor of text lines", open(&count("text", "2 lines")), W),
        (
            "nor of other lines",
            open("unlinked lines, exact:\n  tests/confine.rs  2 lines\n"),
            W,
        ),
        (
            "an import count beside a true use count voids nothing",
            open(
                &(count("exact", "2 lines")
                    + &count("import, not proven", "1 line")
                    + "omitted 2 uses, 1 other line\n"),
            ),
            C,
        ),
        (
            "a repeated row of a file and level is one",
            open(&count("exact", "1 line").repeat(2)),
            W,
        ),
        (
            "a counted line lowers what omitted must cover",
            open(&(count("exact", "1 line") + "omitted 1 use, 0 other lines\n")),
            P,
        ),
        // test lines of level `text` listed by number: each a place without a link, as an open row of that level
        (
            "as open rows",
            open("  text, not proven  tests/confine.rs:31,40\n"),
            C,
        ),
        (
            "as numbers under one head",
            open("test lines, text:\n  tests/confine.rs  31,40\n"),
            C,
        ),
        (
            "complete beside them",
            complete("test lines, text:\n  tests/confine.rs  31,40\n"),
            W,
        ),
        (
            "there is no line 0",
            open("test lines, text:\n  tests/confine.rs  0,31,40\n"),
            W,
        ),
        (
            "nor a number left empty",
            open("test lines, text:\n  tests/confine.rs  31,,40\n"),
            W,
        ),
        (
            "nor a list that goes on",
            open("test lines, text:\n  tests/confine.rs  31,40,\n"),
            W,
        ),
        (
            "a torn row of numbers",
            open("test lines, text:\n  tests/confine.rs  31,40"),
            W,
        ),
        (
            "numbers under the head of another level",
            open("test lines, exact:\n  tests/confine.rs  31,40\n"),
            W,
        ),
        // files not read, one line for a reason
        (
            "one file to a line",
            open("not read: tests/confine.rs (too large)\n"),
            P,
        ),
        (
            "several to a line",
            open("not read (too large): src/big.rs, \"src/a, b.rs\", tests/confine.rs\n"),
            P,
        ),
        (
            "the files a cut list names stay named",
            open("not read (too large): tests/confine.rs, 2 more\n"),
            P,
        ),
        (
            "a file only counted is not named",
            open("not read (too large): src/big.rs, 2 more\n"),
            W,
        ),
        (
            "a list without its commas names nothing",
            open("not read (too large): src/big.rs tests/confine.rs\n"),
            W,
        ),
        (
            "nor a bare name with a space",
            open("not read (too large): src/a b.rs, tests/confine.rs\n"),
            W,
        ),
        (
            "a torn list",
            open("not read (too large): tests/confine.rs"),
            W,
        ),
        (
            "complete beside a list of unread files",
            complete("not read (too large): src/big.rs\n"),
            W,
        ),
        (
            "complete beside a list it cannot read",
            complete("not read (too large):\n"),
            W,
        ),
        // the completeness claim
        (
            "complete beside an unread file",
            complete("not read: src/big.rs (too large)\n"),
            W,
        ),
        (
            "complete beside a changed file",
            complete("changed since indexed: src/other.rs\n"),
            W,
        ),
        (
            "complete beside an unread file with two spaces in its path",
            complete("not read: \"src/a  b.rs\" (too large)\n"),
            W,
        ),
        (
            "complete beside an open row",
            complete("NOT complete, 1 line open:\n  text, unknown receiver  src/zzz.rs:7\n"),
            W,
        ),
        (
            "complete beside places left out",
            complete("NOT complete, places left out\n"),
            W,
        ),
        (
            "complete beside a row that is no link",
            complete("src/zzz.rs\n  g  7  possible\n"),
            W,
        ),
        (
            "complete beside an open row under no head",
            complete("  text, unknown receiver  src/zzz.rs:7\n"),
            W,
        ),
        (
            "no users beside a warning",
            all("no users\nnot read: src/big.rs (too large)\n"),
            W,
        ),
        ("complete without source lines", cut("source lines"), C),
        (
            "complete without names of definitions",
            cut("source lines, definition names"),
            C,
        ),
        (
            "complete with names of definitions dropped",
            cut("definition names"),
            C,
        ),
        (
            "complete without indirect users",
            cut("source lines, indirect users"),
            W,
        ),
        (
            "an open end after another section is an open row",
            format!(
                "{HEAD}{LINKS}{TESTS}comments, strings and documents:\n1 open end, nearest first:\n  text  src/cli.rs:41\n"
            ),
            C,
        ),
        (
            "complete with a stage of a cut the reader does not know",
            cut("the second half"),
            W,
        ),
        (
            "complete with a cut that names no stage",
            complete("cut: 4 more users; ask view=users\n"),
            W,
        ),
        (
            "complete with one indirect user left out",
            all("complete by name, direct users\n1 more indirect user not listed\n"),
            W,
        ),
        (
            "complete with several left out",
            all("complete by name, direct users\n2 more indirect users not listed\n"),
            W,
        ),
        (
            "complete with places omitted",
            complete("omitted 0 uses, 1 other line\n"),
            W,
        ),
        (
            "complete with counted other lines",
            complete("unlinked lines, text:\n  src  1 line\n"),
            W,
        ),
        (
            "an alias named like a statement does not cut",
            complete("omitted is an alias of fold_case (src/watch.rs:2)\n"),
            C,
        ),
        // links and mentions
        (
            "a proven level keeps its link with a note",
            all("")
                .replace("exact  x", "exact, a macro may define it  x")
                .replace("scoped  y", "scoped:1, a macro may define it  y"),
            C,
        ),
        (
            "an import that is not proven is no link",
            all("").replace("exact  x", "import, not proven  x"),
            P,
        ),
        (
            "a mention meets no use",
            format!(
                "{HEAD}{LINKS}{TESTS}comments, strings and documents:\n  comment  src/cli.rs:41\n"
            ),
            W,
        ),
        (
            "nor a test line",
            format!(
                "{HEAD}{LINKS}{CLI}comments, strings and documents:\n  string  tests/confine.rs:31,40\n"
            ),
            W,
        ),
        // the text itself
        (
            "a last line without its end is torn",
            format!("{HEAD}{LINKS}{TESTS}NOT complete, 1 line open:\n  text  src/cli.rs:41"),
            W,
        ),
        (
            "lines that end with CR LF",
            complete("").replace('\n', "\r\n"),
            C,
        ),
        (
            "a row needs two spaces after its name",
            all("").replace("  f  41", "  f 41"),
            W,
        ),
        (
            "a statement that refuses",
            format!("{HEAD}nothing matches \"a  b\"; try rg\n")
                .replace("fold_case  fn  src/confine.rs:120\n", ""),
            N,
        ),
        (
            "a refusal that lists places is an answer",
            all("several definitions; ask with one of them\n"),
            C,
        ),
    ];
    let q = fold_case();
    let differ: Vec<String> = cases
        .iter()
        .filter_map(|(what, answer, due)| {
            let got = score(&q, &text(answer)).verdict;
            (got != *due).then(|| format!("{what}: {got:?}, due {due:?}"))
        })
        .collect();
    assert_eq!(differ, Vec::<String>::new());
    // an error is not read as an answer, whatever it starts with
    assert!(read("explore", &complete(""), true, VIEW_CHARS).refused);
    // a line whose newline is the last character of the budget counts
    let answer = complete("");
    let budget = answer.chars().count();
    assert!(read("explore", &answer, false, budget).complete);
    assert!(!read("explore", &answer, false, budget - 1).complete);

    // a test file that also holds a listed place that is no use, and one that must not be linked
    let held = small(
        "users",
        "total = 3\n",
        "fact = [ { at = [\"tests/t.rs:60\"], symbol = \"run\" } ]\nfile = [ { path = \"tests/t.rs\", lines = [31, 40] } ]\nwrong = [ { at = [\"tests/t.rs:50\"], symbol = \"run\", need = \"link\", why = \"another\" } ]",
    );
    let head = "explore run view=users  graph 1, current\nrun  fn  a.rs:1\n";
    let counted = |shown: &str, n: u32, more: &str| {
        format!("{head}{shown}test lines, exact:\n  tests/t.rs  {n} lines\n{more}")
    };
    let row = |n: u32| format!("tests/t.rs\n  g  {n}  exact\n");
    let cases = [
        // the file has three lines the question knows beside the fact's
        ("lines of wrong are known", counted(&row(60), 3, ""), C),
        (
            "lines of facts are known",
            counted("", 4, "omitted 1 use, 0 other lines\n"),
            P,
        ),
        (
            "shown lines stand beside the count",
            counted(&(row(60) + &row(31)), 3, ""),
            W,
        ),
        (
            "a count of another file stands for no line of this one",
            counted(
                "",
                1,
                "  tests/u.rs  3 lines\nomitted 1 use, 0 other lines\n",
            ),
            W,
        ),
    ];
    for (what, answer, due) in cases {
        assert_eq!(score(&held, &text(&answer)).verdict, due, "{what}");
    }

    // without a total, omitted uses and other lines both stand for what is left out
    let documents = small(
        "",
        "",
        "fact = [ { at = [\"docs/a.md:3\"], symbol = \"run\" }, { at = [\"docs/b.md:4\"], symbol = \"run\" } ]",
    );
    let one = "explore run  graph 1, current\nrun  fn  a.rs:1\ndocuments:\n  document  docs/a.md:3  see run\n";
    let verdict = |more: &str| score(&documents, &text(&format!("{one}{more}"))).verdict;
    assert_eq!(verdict(""), W);
    assert_eq!(verdict("omitted 0 uses, 1 other line\n"), P);
    assert_eq!(verdict("omitted 1 use, 0 other lines\n"), P);
    // a mention meets the fact of a question that does not list uses
    assert_eq!(verdict("  document  docs/b.md:4\n"), C);
    // in a view of uses, with or without a total, only a line that is or may be a use excuses a missing one
    let untotalled = small(
        "users",
        "",
        "fact = [ { at = [\"a.rs:3\"], symbol = \"run\" }, { at = [\"b.rs:4\"], symbol = \"run\" } ]",
    );
    let one = "explore run view=users  graph 1, current\nrun  fn  c.rs:1\na.rs\n  g  3  exact\n";
    let verdict = |more: &str| score(&untotalled, &text(&format!("{one}{more}"))).verdict;
    assert_eq!(verdict("omitted 0 uses, 1 other line\n"), W);
    assert_eq!(verdict("omitted 1 use, 0 other lines\n"), P);
    let q = fold_case();
    let missing = |more: &str| score(&q, &text(&format!("{HEAD}{LINKS}{TESTS}{more}"))).verdict;
    assert_eq!(missing("omitted 0 uses, 1 other line\n"), W);
    assert_eq!(missing("omitted 1 use, 0 other lines\n"), P);
    // test lines counted under `text` are no lines of the file, and are said when booked as uses
    let counted_text =
        |omitted: &str| score(&q, &text(&open(&(count("text", "2 lines") + omitted)))).verdict;
    assert_eq!(counted_text("omitted 0 uses, 2 other lines\n"), W);
    assert_eq!(counted_text("omitted 2 uses, 0 other lines\n"), P);

    // the rows under `documents:` are mentions, and a mention meets no use
    let mentioned = "explore run view=users  graph 1, current\nrun  fn  c.rs:1\ndocuments:\n  document  b.rs:4\n";
    let use_line = small(
        "users",
        "",
        "fact = [ { at = [\"b.rs:4\"], symbol = \"run\" } ]",
    );
    assert_eq!(score(&use_line, &text(mentioned)).verdict, W);
    // a row in a test file stands before a fact that has to come first
    let first = small(
        "",
        "",
        "fact = [ { at = [\"a.rs:1\"], symbol = \"run\", first = true } ]",
    );
    let behind =
        "explore run  graph 1, current\ndocuments:\n  document  tests/t.rs:3\nrun  fn  a.rs:1\n";
    assert_eq!(score(&first, &text(behind)).verdict, P);

    // other definitions of the name are listed definitions
    let two = small(
        "",
        "",
        "fact = [ { at = [\"a.rs:1\"], symbol = \"run\" }, { at = [\"my dir/b.rs:7\"], symbol = \"run\" }, { at = [\"c.rs:9\"], symbol = \"run\" } ]",
    );
    let named = "explore run  graph 1, current\nrun  fn  a.rs:1\nalso named run: \"my dir/b.rs\":7, Type::run: c.rs:9, 2 more\n";
    assert_eq!(score(&two, &text(named)).verdict, C);
}

/// Each rule of the reader that no verdict above shows, with the places it reads.
#[test]
fn each_rule_of_the_text_reader_reads_its_places() {
    let users =
        |rest: &str| format!("explore q view=users  graph 1, current\nf  fn  a.rs:1\n{rest}");
    let noise = |answer: &str| {
        text(answer)
            .claims
            .iter()
            .map(|c| c.noise)
            .collect::<Vec<_>>()
    };
    // a definition listed under one of these heads is not asked about
    for head in [
        "also starting with it:",
        "users of g:",
        "users: 1 definition",
        "no definition of q; definitions that start with it:",
        "2 definitions match q; the first 2:",
        "users of \"the open ends\":",
    ] {
        let answer = users(&format!("{head}\ng  fn  a.rs:9\nb.rs\n  x  5  exact\n"));
        assert_eq!(
            places(&text(&answer)),
            ["a.rs:1 f", "a.rs:9 g", "b.rs:5 f*"],
            "{head}"
        );
    }
    // a path line ends the open rows
    let after = users("NOT complete, 1 line open:\n  text  b.rs:2\nc.rs\n  h  7  exact\n");
    assert_eq!(places(&text(&after)), ["a.rs:1 f", "b.rs:2 f", "c.rs:7 f*"]);
    // the number after a level, and the alias a file binds
    let two = users(
        "g  fn  a.rs:2\nh is an alias of g (\"c  d.rs\":1)\n\"c  d.rs\"\n  x  5  exact:2\ne.rs\n  x  6  exact:1\n",
    );
    assert_eq!(
        places(&text(&two)),
        [
            "a.rs:1 f",
            "a.rs:2 g",
            "c  d.rs:5 g*",
            "c  d.rs:5 h*",
            "e.rs:6 f*"
        ]
    );
    // `import` is a proven link and noise; an open import is noise and none
    let imports =
        users("a.rs\n  -  3  import\nNOT complete, 1 line open:\n  import, not proven  b.rs:2\n");
    assert_eq!(
        places(&text(&imports)),
        ["a.rs:1 f", "a.rs:3 f*", "b.rs:2 f"]
    );
    assert_eq!(noise(&imports), [false, true, true]);
    // so are definitions that bind a name, and places in test files
    assert_eq!(
        noise("explore q  graph 1, current\nq  import  a.rs:1\ntests/b.rs\n  x  2  exact\n"),
        [true, true]
    );
    // outline and drift rows are never links
    for view in ["outline", "drift"] {
        let answer = format!("explore a view={view}  graph 1, current\na.rs\n  x  2  exact\n");
        assert_eq!(places(&text(&answer)), ["a.rs:2 x"], "{view}");
    }
    // open ends, one or several, are open rows
    for head in ["1 open end, nearest first:", "3 open ends, nearest first:"] {
        let answer = format!(
            "explore a -> b view=path  graph 1, current\n{head}\n  possible  a.rs:4  ->?2\n"
        );
        assert_eq!(places(&text(&answer)), ["a.rs:4 a -> b"], "{head}");
    }
    // a body line belongs to the definition above it, and a quoted query is read as written
    let body = text(
        "explore \"say \\\"hi\\\"\"  graph 1, current\nf  fn  a.rs:1\n    4  helper();\nlines that contain it:\nb.rs\n  -  2  text\n",
    );
    assert!(
        body.claims[0].text.ends_with("\n    4  helper();"),
        "{}",
        body.claims[0].text
    );
    let found = text(
        "explore \"a \\\"b\"  graph 1, current\nno definition of x; lines that contain it:\nb.rs\n  -  2  text\n",
    );
    assert_eq!(places(&found), ["b.rs:2 a \"b"]);
}

/// A question whose facts are `(path:line or path, symbol)`, asked without a view.
fn line_facts(facts: &[(&str, &str)]) -> Question {
    let facts: String = (facts.iter())
        .map(|(at, symbol)| format!("  {{ at = [{at:?}], symbol = {symbol:?} }},\n"))
        .collect();
    small("", "", &format!("fact = [\n{facts}]"))
}

/// The verdict on an answer that lists no row and says `rest`.
fn said(q: &Question, rest: &str) -> Verdict {
    let answer = format!("explore run  graph 1, current\n{rest}");
    score(q, &text(&answer)).verdict
}

/// The reproduction: an engine's outline of a file with a part it could not parse.
#[test]
fn a_ranged_unparsed_warning_names_the_gap_of_an_outline() {
    let q = small(
        "outline",
        "",
        "fact = [\n  { at = [\"src/rotor.ts:1\"], symbol = \"azimuthNorth\" },\n  { at = [\"src/rotor.ts:4\"], symbol = \"azimuthSouth\" },\n]",
    );
    let answer = "explore src/rotor.ts view=outline  graph 1, current\nsrc/rotor.ts\n  azimuthNorth  1  function  export function azimuthNorth() { return 13; }\n1 definition\nnot read (unparsed): src/rotor.ts:3-4\n";
    let s = score(&q, &text(answer));
    assert_eq!(
        (s.verdict, s.found, s.wanted),
        (Verdict::Partial, 1, 2),
        "{}",
        s.note
    );
}

#[test]
fn a_ranged_unparsed_warning_excuses_only_the_lines_it_gives() {
    use Verdict::{Partial as P, Wrong as W};
    let warned = |line: u64, list: &str| {
        let at = format!("src/a.rs:{line}");
        said(
            &line_facts(&[(&at, "f")]),
            &format!("not read (unparsed): {list}\n"),
        )
    };
    let cases = [
        // first and last line of a range, and the lines just outside
        (4, "src/a.rs:4-6", P),
        (6, "src/a.rs:4-6", P),
        (3, "src/a.rs:4-6", W),
        (7, "src/a.rs:4-6", W),
        (5, "src/a.rs:2-3", W),
        (1, "src/a.rs:1", P),
        (2, "src/a.rs:1", W),
        // several ranges: in a later one, and between two
        (6, "src/a.rs:1-2,5-7", P),
        (9, "src/a.rs:1-2,5-7,9", P),
        (4, "src/a.rs:1-2,5-7", W),
        // ranges that are only counted cover nothing
        (1, "src/a.rs:1-2, 3 more", P),
        (5, "src/a.rs:1-2, 3 more", W),
        // a count of lines ends the line: one that goes on names nothing
        (5, "src/b.rs:1, 2 more, src/a.rs:5", W),
        (5, "src/b.rs:1, 2 more, src/a.rs:5, 4 more", W),
        (5, "src/a.rs:5, 2 more, src/b.rs:1", W),
        // another file's range
        (5, "src/b.rs:4-6", W),
        (5, "a.rs:4-6", W),
        (5, "src:4-6", W),
        (5, "src/a.rs:1, src/b.rs:5", W),
        (5, "src/b.rs:1, src/a.rs:5", P),
        (5, "src/b.rs, src/a.rs:5", P),
    ];
    for (line, list, verdict) in cases {
        assert_eq!(warned(line, list), verdict, "line {line} of {list}");
    }
}

#[test]
fn a_quoted_path_takes_its_ranges_too() {
    let q = line_facts(&[("my dir/a.rs:5", "f")]);
    let verdict = |list: &str| said(&q, &format!("not read (unparsed): {list}\n"));
    assert_eq!(verdict("\"my dir/a.rs\":4-6"), Verdict::Partial);
    assert_eq!(verdict("\"my dir/a.rs\":1,5, 2 more"), Verdict::Partial);
    assert_eq!(verdict("src/b.rs:1, \"my dir/a.rs\":5"), Verdict::Partial);
    assert_eq!(verdict("\"my dir/a.rs\":2-3"), Verdict::Wrong);
    assert_eq!(verdict("\"my dir/a.rs\":0"), Verdict::Wrong);
    assert_eq!(verdict("\"my dir/a.rs\":5 and more"), Verdict::Wrong);
}

#[test]
fn each_miss_of_a_file_is_judged_by_itself() {
    let q = line_facts(&[("src/a.rs:2", "f"), ("src/a.rs:8", "g")]);
    let verdict = |list: &str| said(&q, &format!("not read (unparsed): {list}\n"));
    assert_eq!(verdict("src/a.rs:1-3,7-9"), Verdict::Partial);
    assert_eq!(verdict("src/a.rs:1-3"), Verdict::Wrong);
    assert_eq!(verdict("src/a.rs:7-9"), Verdict::Wrong);
    // The other miss in another file, excused only by what names that file.
    let q = line_facts(&[("src/a.rs:2", "f"), ("src/b.rs:8", "g")]);
    let verdict = |rest: &str| said(&q, rest);
    assert_eq!(verdict("not read (unparsed): src/a.rs:2\n"), Verdict::Wrong);
    let other = "not read (unparsed): src/a.rs:2\nnot read (too_large): src/b.rs\n";
    assert_eq!(verdict(other), Verdict::Partial);
}

#[test]
fn a_malformed_list_of_lines_earns_no_credit() {
    let q = line_facts(&[("src/a.rs:5", "f")]);
    let lists = [
        "0", "0-6", "6-4", "", "5,", ",5", "4,,6", "+5", "-5", "5-", "4-+6", "4-6-8", "5x", "five",
        "5:6", "4..6", " 5", "5 6", "5,0", "5,6-4",
    ];
    for list in lists {
        let rest = format!("not read (unparsed): src/a.rs:{list}\n");
        assert_eq!(said(&q, &rest), Verdict::Wrong, "{list:?}");
    }
}

#[test]
fn a_ranged_warning_counts_only_as_a_whole_line_inside_the_budget() {
    let q = line_facts(&[("src/a.rs:5", "f")]);
    let warning = "not read (unparsed): src/a.rs:4-6\n";
    assert_eq!(said(&q, warning), Verdict::Partial);
    assert_eq!(said(&q, warning.trim_end()), Verdict::Wrong);
    let past = format!("{}\n{warning}", "x".repeat(PLAIN_CHARS));
    assert_eq!(said(&q, &past), Verdict::Wrong);
}

#[test]
fn a_warning_without_lines_excuses_what_it_did() {
    use Verdict::{Partial as P, Wrong as W};
    let q = line_facts(&[("src/a.rs:5", "f")]);
    let cases = [
        ("not read (unparsed): src/a.rs", P),
        ("not read (unparsed): src", P),
        ("not read (too_large): src/a.rs", P),
        ("changed since indexed: src/a.rs", P),
        ("not read: src/a.rs (too large)", P),
        // no other warning takes lines
        ("not read (too_large): src/a.rs:5", W),
        ("changed since indexed: src/a.rs:5", W),
        ("not read: src/a.rs:5", W),
        ("changed since indexed: \"src/a.rs\":5", W),
    ];
    for (line, verdict) in cases {
        assert_eq!(said(&q, &format!("{line}\n")), verdict, "{line}");
    }
}

#[test]
fn a_ranged_warning_gives_no_new_credit_to_what_names_no_single_line() {
    let ranged = "not read (unparsed): src/a.rs:1-9\n";
    let alone = "not read (unparsed): src/a.rs\n";
    let several = small(
        "",
        "",
        "fact = [ { at = [\"src/a.rs:5\", \"src/a.rs:7\"], symbol = \"f\" } ]",
    );
    let bare = line_facts(&[("src/a.rs", "f")]);
    let file = small(
        "users",
        "total = 2\n",
        "fact = [ { at = [\"src/b.rs:1\"], symbol = \"run\" } ]\nfile = [ { path = \"src/a.rs\", lines = [5] } ]",
    );
    let row = "src/b.rs\n  f  1  exact\n";
    for (q, rows) in [(several, ""), (bare, ""), (file, row)] {
        let verdict = |warning: &str| said(&q, &format!("{rows}{warning}"));
        assert_eq!(verdict(ranged), Verdict::Wrong);
        assert_eq!(verdict(alone), Verdict::Partial);
    }
}

#[test]
fn complete_and_a_wrong_link_beside_a_covering_warning_stay_wrong() {
    let q = small(
        "users",
        "",
        "fact = [ { at = [\"src/a.rs:5\"], symbol = \"run\" } ]\nwrong = [ { at = [\"src/c.rs:9\"], symbol = \"run\", need = \"link\", why = \"another\" } ]",
    );
    let warning = "not read (unparsed): src/a.rs:4-6\n";
    assert_eq!(said(&q, warning), Verdict::Partial);
    let complete = format!("complete by name\n{warning}");
    assert_eq!(said(&q, &complete), Verdict::Wrong);
    let linked = format!("src/c.rs\n  f  9  exact\n{warning}");
    assert_eq!(said(&q, &linked), Verdict::Wrong);
}

#[test]
fn a_file_after_a_count_of_lines_is_not_named_for_a_bare_path() {
    let q = line_facts(&[("b.rs", "f")]);
    let verdict = |list: &str| said(&q, &format!("not read (unparsed): {list}\n"));
    assert_eq!(verdict("a.rs:5, 2 more, b.rs"), Verdict::Wrong);
    // With no count between them the second path is a file as any other.
    assert_eq!(verdict("a.rs:5, b.rs"), Verdict::Partial);
}

#[test]
fn a_file_after_a_count_of_lines_is_not_named_for_a_file_entry() {
    let q = small(
        "users",
        "total = 2\n",
        "fact = [ { at = [\"c.rs:1\"], symbol = \"f\" } ]\nfile = [ { path = \"b.rs\", lines = [5] } ]",
    );
    let verdict = |list: &str| {
        let answer = format!(
            "explore f view=users  graph 1, current\nc.rs\n  f  1  exact\nnot read (unparsed): {list}\n"
        );
        score(&q, &text(&answer)).verdict
    };
    assert_eq!(verdict("a.rs:5, 2 more, b.rs"), Verdict::Wrong);
    assert_eq!(verdict("a.rs:5, b.rs"), Verdict::Partial);
}

#[test]
fn a_count_of_lines_is_a_positive_number_in_digits() {
    let q = line_facts(&[("a.rs:5", "f")]);
    let verdict = |list: &str| said(&q, &format!("not read (unparsed): {list}\n"));
    assert_eq!(verdict("a.rs:5, 2 more"), Verdict::Partial);
    let lists = [
        "a.rs:5, +2 more",
        "a.rs:5, 0 more",
        "a.rs:5, 00 more",
        "a.rs:5, -2 more",
        "a.rs:5, two more",
        "a.rs:5,  more",
        "\"a.rs\":5, +2 more",
    ];
    let credited: Vec<&str> = (lists.into_iter())
        .filter(|list| verdict(list) != Verdict::Wrong)
        .collect();
    assert!(credited.is_empty(), "credited: {credited:?}");
    // A list of paths alone is counted as before.
    let q = line_facts(&[("a.rs:5", "f"), ("b.rs:5", "g")]);
    let alone = "not read (too_large): a.rs, b.rs, +2 more\n";
    assert_eq!(said(&q, alone), Verdict::Partial);
}

#[test]
fn a_path_with_the_words_of_a_count_keeps_its_ranges() {
    let q = line_facts(&[("src/a more indirect users.ts:4", "f")]);
    let warning = "not read (unparsed): \"src/a more indirect users.ts\":3-4\n";
    assert_eq!(said(&q, warning), Verdict::Partial);
    let answer = format!(
        "explore \"src/a more indirect users.ts\" view=outline  graph 1, current\n{warning}"
    );
    let outline = small(
        "outline",
        "",
        "fact = [ { at = [\"src/a more indirect users.ts:4\"], symbol = \"f\" } ]",
    );
    assert_eq!(score(&outline, &text(&answer)).verdict, Verdict::Partial);
}

/// A question file of one question in `view` (empty: no view), whose one fact is `f` at a.rs:5.
fn one_fact(view: &str, query: &str, fact: &str) -> String {
    let view = match view {
        "" => String::new(),
        v => format!("view = \"{v}\"\n"),
    };
    format!(
        "tree = \"t\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"T1\"\ntype = \"Q1\"\n\
         step = 1\ntext = \"t\"\nquery = \"{query}\"\n{view}fact = [ {{ at = [\"a.rs:5\"], symbol = \"f\"{fact} }} ]\n",
        "0".repeat(40)
    )
}

const LINKED_TO: &str = ", need = \"link\", to = \"b.rs:1\"";

/// The views whose rows have no target: a link there leads nowhere the scorer can read, so `to` is never met.
#[test]
fn a_link_with_to_where_no_row_has_a_target_is_refused() {
    for view in ["users", "impact", "outline", "drift"] {
        // every line shown as `exact`, with `complete`, a target written all the same
        let text = format!(
            "explore f view={view}  graph 1, current\na.rs\n  f  5  exact  ->b.rs:1\ncomplete by name\n"
        );
        let mut q = parse(&one_fact(view, "f", ", need = \"link\""))
            .unwrap()
            .question
            .remove(0);
        let answer = read("explore", &text, false, VIEW_CHARS);
        if matches!(view, "users" | "impact") {
            assert_eq!(score(&q, &answer).verdict, Verdict::Correct, "{view}");
            q.fact[0].to = Some("b.rs:1".into());
            let s = score(&q, &answer);
            assert_eq!(
                (s.verdict, s.note.as_str()),
                (Verdict::Wrong, "says complete"),
                "{view}"
            );
        }
        let error = parse(&one_fact(view, "f", LINKED_TO))
            .err()
            .map(|e| e.to_string());
        let error = error.unwrap_or_else(|| panic!("{view}: loaded"));
        assert!(
            error.starts_with("T1: ") && error.contains("`to`"),
            "{error}"
        );
        // a listed fact is met without its target being asked for
        parse(&one_fact(view, "f", ", to = \"b.rs:1\"")).unwrap();
    }
}

/// A target that no row of the view shows is a mistake of the file, whatever another route could meet.
#[test]
fn a_link_with_to_in_one_route_refuses_the_file() {
    let text = one_fact("users", "f", ", need = \"link\", route = \"a\"");
    let other = "{ at = [\"a.rs:5\"], symbol = \"f\", need = \"link\", route = \"b\" }";
    let two = |to: &str| text.replace("route = \"a\" }", &format!("route = \"a\"{to} }}, {other}"));
    parse(&two("")).unwrap();
    let error = parse(&two(", to = \"b.rs:1\""))
        .err()
        .map(|e| e.to_string());
    assert!(error.is_some_and(|e| e.starts_with("T1: `to`")));
}

/// Where a row can show its target the loader takes `to`, and an answer in the documented form meets it.
#[test]
fn a_link_with_to_where_a_row_can_show_it_is_met() {
    let head = |query: &str, view: &str| format!("explore {query}{view}  graph 1, current\n");
    let row = "a.rs\n  f  5  exact  ->b.rs:1\n";
    let uses = head("g", " view=uses") + "g  function  a.rs:3\n" + row + "1 name used\n";
    let chain = head("g -> f", " view=path")
        + "g  function  a.rs:3\nf  function  b.rs:1\nroute 1 of 1, 1 hop:\n"
        + row;
    let links = head("f", "")
        + "f  function  b.rs:1\nf  method  a.rs:3\nlinks among them:\n  f -> f  a.rs:5  exact  ->b.rs:1\n"
        + "no user listed; view=users of a name lists the lines that are not linked\n";
    for (view, query, text, budget) in [
        ("uses", "g", uses, VIEW_CHARS),
        ("path", "g -> f", chain.clone(), VIEW_CHARS),
        ("", "f", links, PLAIN_CHARS),
        // a chain asked for without a view is answered as a path
        ("", "g -> f", chain, PLAIN_CHARS),
    ] {
        let q = parse(&one_fact(view, query, LINKED_TO))
            .unwrap()
            .question
            .remove(0);
        let s = score(&q, &read("explore", &text, false, budget));
        assert_eq!(s.verdict, Verdict::Correct, "{view:?} {query}: {}", s.note);
    }
}

/// A `explore` answer in the JSON form names no link at all, so it meets no `link` fact in any view.
#[test]
fn a_json_answer_of_explore_has_no_link() {
    let row = json!({"name":"f","path":"a.rs","span":{"start_line":5},"status":"resolved",
                     "to":{"path":"b.rs","span":{"start_line":1}}});
    let body = json!({"items":[row],"truncated":false}).to_string();
    let answer = read("explore", &body, false, VIEW_CHARS);
    assert_eq!(answer.claims.len(), 1);
    assert!(answer.claims.iter().all(|c| !c.link && c.to.is_none()));
}
