use std::path::Path;

use serde_json::{Value, json};

use super::score::{Answer, VIEW_CHARS, Verdict, read, score};
use super::suite::{Fact, Need, Question, parse};
use super::{Row, unmet};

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
fn a_cut_list_is_partial() {
    let a = answer(vec![edge("a.rs", 3, "resolved")], json!({"truncated":true}));
    assert_eq!(score(&question(), &a).verdict, Verdict::Partial);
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
    // Spec G1: 31 recorded questions, 25 from step 1 and 30 from step 2, and at least 12 added for Q4, Q5 and Q8.
    let recorded = of("recorded");
    let from = |step| {
        recorded
            .iter()
            .filter(|q| (1..=step).contains(&q.step))
            .count()
    };
    assert_eq!((recorded.len(), from(1), from(2)), (31, 25, 30));
    let added = of("added");
    assert!(added.len() >= 12);
    assert!(
        added
            .iter()
            .all(|q| ["Q4", "Q5", "Q8"].contains(&q.kind.as_str()))
    );
}
