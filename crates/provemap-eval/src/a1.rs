//! A1 resolution quality against oracle goldens (spec A1, "Oracle contract"), for the development part.
//!
//! Reading (owner decision 2026-12-04, archive/pre-0003:docs/changes/0001-poc/status.md Log): an oracle answer of
//! `external` is not an oracle edge with a target, so it is left out of the recall and coverage denominators; a `resolved` edge at such a site, or at a
//! covered site without any oracle answer, is wrong. Agreement with `external` answers is reported only.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::Result;
use serde::Deserialize;

#[derive(Deserialize, Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Target {
    pub path: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Deserialize, Debug)]
pub struct OracleEdge {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub kind: String,
    pub method_call: bool,
    /// Empty for an `external` answer.
    pub targets: Vec<Target>,
}

/// A provemap edge with its targets' name spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub status: String,
    pub reason: Option<String>,
    pub targets: Vec<Target>,
}

/// The oracle edges of a golden file, in either format ([`crate::golden::read`]).
pub fn golden(text: &str) -> Result<Vec<OracleEdge>> {
    let target = |t: crate::golden::Span| Target {
        path: t.path,
        start: t.start,
        end: t.end,
    };
    Ok(crate::golden::read(text)?
        .into_iter()
        .map(|e| OracleEdge {
            path: e.site.path,
            start: e.site.start,
            end: e.site.end,
            kind: e.kind,
            method_call: e.method_call,
            targets: e.targets.into_iter().map(target).collect(),
        })
        .collect())
}

/// Counts of one group (a kind, method calls, or a whole language).
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Counts {
    /// `resolved` edges at covered sites, and those whose target the oracle gives.
    pub resolved: u64,
    pub correct: u64,
    /// Oracle edges with a target (recall and coverage denominator), those provemap resolved to an oracle target, and
    /// those whose oracle target is the resolved target or in the candidate set.
    pub oracle: u64,
    pub recalled: u64,
    pub covered: u64,
    /// `candidate` edges at covered sites and the sum of their target counts.
    pub candidates: u64,
    pub candidate_targets: u64,
    /// Oracle `external` answers, and those where provemap says `unresolved` with `external` (reported only).
    pub external: u64,
    pub external_agreed: u64,
}

impl Counts {
    pub fn add(&mut self, o: &Counts) {
        self.resolved += o.resolved;
        self.correct += o.correct;
        self.oracle += o.oracle;
        self.recalled += o.recalled;
        self.covered += o.covered;
        self.candidates += o.candidates;
        self.candidate_targets += o.candidate_targets;
        self.external += o.external;
        self.external_agreed += o.external_agreed;
    }
}

/// The group of a site: its kind, with Rust method calls apart.
fn group(kind: &str, method_call: bool) -> String {
    if method_call {
        "calls (method)".into()
    } else {
        kind.to_owned()
    }
}

/// A mismatch for diagnosis: what provemap said and what the oracle said at one site.
pub struct Miss<'a> {
    pub group: String,
    pub what: &'static str,
    pub provemap: Option<&'a Edge>,
    pub oracle: Option<&'a OracleEdge>,
}

/// Compares provemap's edges of one corpus with its oracle edges. `classify` gives the kind of a covered provemap site
/// that has no oracle edge (`None` when the site is not covered).
/// The kind of a covered site and whether it is a method call; `None` when not covered.
pub type Classify<'c> = dyn FnMut(&str, usize, usize) -> Option<(String, bool)> + 'c;

pub fn compare<'a>(
    oracle: &'a [OracleEdge],
    provemap: &'a [Edge],
    classify: &mut Classify<'_>,
) -> (BTreeMap<String, Counts>, Vec<Miss<'a>>) {
    let at: BTreeMap<(&str, usize, usize), &OracleEdge> = oracle
        .iter()
        .map(|o| ((o.path.as_str(), o.start, o.end), o))
        .collect();
    let mine: BTreeMap<(&str, usize, usize), &Edge> = provemap
        .iter()
        .map(|e| ((e.path.as_str(), e.start, e.end), e))
        .collect();
    let mut groups: BTreeMap<String, Counts> = BTreeMap::new();
    let mut misses = vec![];
    for e in provemap {
        let o = at.get(&(e.path.as_str(), e.start, e.end)).copied();
        let g = match o {
            Some(o) => group(&o.kind, o.method_call),
            None => match classify(&e.path, e.start, e.end) {
                Some((k, m)) => group(&k, m),
                None => {
                    // not a covered site: outside A1, but counted so that a drift in site spans cannot hide edges
                    if e.status == "resolved" {
                        groups.entry(UNCOVERED.into()).or_default().resolved += 1;
                    }
                    continue;
                }
            },
        };
        let c = groups.entry(g.clone()).or_default();
        match e.status.as_str() {
            "resolved" => {
                c.resolved += 1;
                if o.is_some_and(|o| o.targets.contains(&e.targets[0])) {
                    c.correct += 1;
                } else {
                    misses.push(Miss {
                        group: g,
                        what: "wrong resolved",
                        provemap: Some(e),
                        oracle: o,
                    });
                }
            }
            "candidate" => {
                c.candidates += 1;
                c.candidate_targets += e.targets.len() as u64;
                if o.is_none_or(|o| o.targets.is_empty()) {
                    misses.push(Miss {
                        group: g,
                        what: "candidate without oracle target",
                        provemap: Some(e),
                        oracle: o,
                    });
                }
            }
            _ => {}
        }
    }
    for o in oracle {
        let g = group(&o.kind, o.method_call);
        let c = groups.entry(g.clone()).or_default();
        let e = mine.get(&(o.path.as_str(), o.start, o.end)).copied();
        if o.targets.is_empty() {
            c.external += 1;
            if e.is_some_and(|e| {
                e.status == "unresolved" && e.reason.as_deref() == Some("external")
            }) {
                c.external_agreed += 1;
            }
            continue;
        }
        c.oracle += 1;
        let hit = |e: &Edge| e.targets.iter().any(|t| o.targets.contains(t));
        match e {
            Some(e) if e.status == "resolved" && hit(e) => {
                c.recalled += 1;
                c.covered += 1;
            }
            Some(e) if e.status == "candidate" && hit(e) => {
                c.covered += 1;
                misses.push(Miss {
                    group: g,
                    what: "candidate",
                    provemap: Some(e),
                    oracle: Some(o),
                });
            }
            Some(e) => misses.push(Miss {
                group: g,
                what: "missed",
                provemap: Some(e),
                oracle: Some(o),
            }),
            None => misses.push(Miss {
                group: g,
                what: "no site",
                provemap: None,
                oracle: Some(o),
            }),
        }
    }
    (groups, misses)
}

/// The lower bound of the Wilson score interval at 95%.
pub fn wilson_lower(successes: u64, n: u64) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let (z, n, p) = (
        1.959_963_984_540_054_f64,
        n as f64,
        successes as f64 / n as f64,
    );
    let z2 = z * z;
    (p + z2 / (2.0 * n) - z * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt()) / (1.0 + z2 / n)
}

/// The group that counts `resolved` edges at sites the kind table does not cover; not part of any metric.
pub const UNCOVERED: &str = "(uncovered)";

/// Rust's gated kinds (spec A1); method calls are reported apart. Every TypeScript kind is gated.
pub const RUST_GATED: &[&str] = &["imports", "type_ref", "implements", "calls"];

fn ratio(a: u64, b: u64) -> String {
    if b == 0 {
        "-".into()
    } else {
        format!("{:.4}", a as f64 / b as f64)
    }
}

/// The A1 table: each group, then the language as a whole (labelled `whole`; Rust method calls count in precision
/// only), with the gates that apply and whether they hold. A kind is gated when `gated` lists it (every kind when
/// `gated` is `None`) and it has at least 1,000 `resolved` edges.
pub struct Report {
    pub text: String,
    pub passed: bool,
}

pub fn report(
    groups: &BTreeMap<String, Counts>,
    recall_floor: f64,
    whole_name: &str,
    gated: Option<&[&str]>,
) -> Report {
    let is_gated = |name: &str| name != UNCOVERED && gated.is_none_or(|g| g.contains(&name));
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<16} {:>8} {:>9} {:>7} {:>8} {:>8} {:>8} {:>9} {:>10}",
        "group",
        "resolved",
        "precision",
        "wilson",
        "oracle",
        "recall",
        "coverage",
        "mean cand",
        "ext agree"
    );
    let mut whole = Counts::default();
    let mut rows: Vec<(String, Counts)> =
        groups.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (name, c) in &rows {
        if name != UNCOVERED {
            whole.add(c);
        }
    }
    // method calls stay out of the whole language's recall and coverage
    if let Some(m) = groups.get("calls (method)") {
        whole.oracle -= m.oracle;
        whole.recalled -= m.recalled;
        whole.covered -= m.covered;
    }
    rows.push((whole_name.into(), whole));
    let mut verdicts = vec![];
    let mut passed = true;
    for (name, c) in &rows {
        let _ = writeln!(
            out,
            "{:<16} {:>8} {:>9} {:>7.4} {:>8} {:>8} {:>8} {:>9} {:>10}",
            name,
            c.resolved,
            ratio(c.correct, c.resolved),
            wilson_lower(c.correct, c.resolved),
            c.oracle,
            ratio(c.recalled, c.oracle),
            ratio(c.covered, c.oracle),
            ratio(c.candidate_targets, c.candidates),
            ratio(c.external_agreed, c.external),
        );
        let gate = name == whole_name || (is_gated(name) && c.resolved >= 1000);
        if gate {
            let p = c.correct as f64 / c.resolved.max(1) as f64;
            let checks = [
                ("precision >= 0.99", c.resolved > 0 && p >= 0.99),
                (
                    "wilson >= 0.98",
                    wilson_lower(c.correct, c.resolved) >= 0.98,
                ),
                (
                    "recall >= floor",
                    c.oracle > 0 && c.recalled as f64 / c.oracle as f64 >= recall_floor,
                ),
                (
                    "coverage >= 0.85",
                    c.oracle > 0 && c.covered as f64 / c.oracle as f64 >= 0.85,
                ),
                (
                    "mean candidates <= 3",
                    c.candidates == 0 || c.candidate_targets as f64 / c.candidates as f64 <= 3.0,
                ),
            ];
            for (gate, ok) in checks {
                passed &= ok;
                verdicts.push(format!(
                    "{name}: {gate}: {}",
                    if ok { "holds" } else { "FAILS" }
                ));
            }
        } else if is_gated(name) && name != whole_name {
            verdicts.push(format!(
                "{name}: reported only ({} resolved edges, fewer than 1,000)",
                c.resolved
            ));
        }
    }
    let uncovered = groups.get(UNCOVERED).map_or(0, |c| c.resolved);
    let _ = writeln!(
        out,
        "\nresolved edges at uncovered sites (outside A1): {uncovered}"
    );
    for v in verdicts {
        let _ = writeln!(out, "{v}");
    }
    Report { text: out, passed }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(path: &str, start: usize) -> Target {
        Target {
            path: path.into(),
            start,
            end: start + 1,
        }
    }

    fn o(start: usize, kind: &str, targets: Vec<Target>) -> OracleEdge {
        OracleEdge {
            path: "a.rs".into(),
            start,
            end: start + 1,
            kind: kind.into(),
            method_call: false,
            targets,
        }
    }

    fn e(start: usize, status: &str, reason: Option<&str>, targets: Vec<Target>) -> Edge {
        Edge {
            path: "a.rs".into(),
            start,
            end: start + 1,
            status: status.into(),
            reason: reason.map(Into::into),
            targets,
        }
    }

    #[test]
    fn edges_are_scored_as_the_reading_says() {
        let oracle = vec![
            o(0, "calls", vec![t("b.rs", 5)]),               // resolved right
            o(2, "calls", vec![t("b.rs", 5)]),               // resolved wrong
            o(4, "calls", vec![t("b.rs", 5), t("c.rs", 1)]), // candidate covering it
            o(6, "calls", vec![]),                           // external, provemap agrees
            o(8, "calls", vec![]),                           // external, provemap resolved: wrong
            o(10, "calls", vec![t("b.rs", 5)]),              // provemap has no site
        ];
        let provemap = vec![
            e(0, "resolved", None, vec![t("b.rs", 5)]),
            e(2, "resolved", None, vec![t("b.rs", 9)]),
            e(
                4,
                "candidate",
                None,
                vec![t("c.rs", 1), t("d.rs", 1), t("e.rs", 1)],
            ),
            e(6, "unresolved", Some("external"), vec![]),
            e(8, "resolved", None, vec![t("b.rs", 5)]),
            e(12, "resolved", None, vec![t("b.rs", 5)]), // no oracle answer at a covered site: wrong
            e(14, "resolved", None, vec![t("b.rs", 5)]), // not a covered site: ignored
        ];
        let mut classify =
            |_: &str, s: usize, _: usize| (s == 12).then(|| ("calls".to_owned(), false));
        let (groups, misses) = compare(&oracle, &provemap, &mut classify);
        let c = &groups["calls"];
        assert_eq!((c.resolved, c.correct), (4, 1));
        assert_eq!((c.oracle, c.recalled, c.covered), (4, 1, 2));
        assert_eq!((c.candidates, c.candidate_targets), (1, 3));
        assert_eq!((c.external, c.external_agreed), (2, 1));
        assert_eq!(
            misses.iter().filter(|m| m.what == "wrong resolved").count(),
            3
        );
        assert_eq!(misses.iter().filter(|m| m.what == "no site").count(), 1);
        assert_eq!(groups[UNCOVERED].resolved, 1);
        assert!(
            report(&groups, 0.5, "rust (whole)", Some(RUST_GATED))
                .text
                .contains("uncovered sites (outside A1): 1")
        );
    }

    #[test]
    fn the_wilson_bound_matches_known_values() {
        // 190 of 190 is just below 0.98, as spec A1 notes; 1000 of 1000 is above
        assert!(wilson_lower(190, 190) < 0.981 && wilson_lower(190, 190) > 0.979);
        assert!(wilson_lower(1000, 1000) > 0.996);
        assert!((wilson_lower(50, 100) - 0.4038).abs() < 1e-3);
    }

    #[test]
    fn uncovered_diagnostics_do_not_change_whole_language_metrics() {
        let mut groups = BTreeMap::from([(
            "calls".into(),
            Counts {
                resolved: 1000,
                correct: 1000,
                oracle: 1000,
                recalled: 1000,
                covered: 1000,
                ..Default::default()
            },
        )]);
        let before = report(&groups, 0.5, "rust (whole)", Some(RUST_GATED));
        groups.insert(
            UNCOVERED.into(),
            Counts {
                resolved: 11,
                ..Default::default()
            },
        );
        let after = report(&groups, 0.5, "rust (whole)", Some(RUST_GATED));
        assert_eq!(
            before.text.lines().find(|l| l.starts_with("rust (whole)")),
            after.text.lines().find(|l| l.starts_with("rust (whole)")),
            "sites outside A1 changed its metrics"
        );
        assert!(after.text.contains("uncovered sites (outside A1): 11"));
        assert!(!after.text.contains("FAILS"));
        assert!(before.passed && after.passed);
    }

    #[test]
    fn method_calls_count_only_in_the_whole_languages_precision() {
        let mut groups = BTreeMap::new();
        groups.insert(
            "calls (method)".into(),
            Counts {
                resolved: 1,
                correct: 1,
                oracle: 10,
                ..Default::default()
            },
        );
        groups.insert(
            "imports".into(),
            Counts {
                resolved: 2,
                correct: 2,
                oracle: 4,
                recalled: 2,
                covered: 2,
                ..Default::default()
            },
        );
        let r = report(&groups, 0.5, "rust (whole)", Some(RUST_GATED));
        let whole = r
            .text
            .lines()
            .find(|l| l.starts_with("rust (whole)"))
            .unwrap();
        let cols: Vec<&str> = whole.split_whitespace().collect();
        // group name is two words: resolved, precision, wilson, oracle, recall
        assert_eq!((cols[2], cols[5], cols[6]), ("3", "4", "0.5000"));
    }

    fn perfect(n: u64) -> Counts {
        Counts {
            resolved: n,
            correct: n,
            oracle: n,
            recalled: n,
            covered: n,
            ..Default::default()
        }
    }

    #[test]
    fn each_applicable_gate_contributes_to_the_verdict() {
        let mut precision = perfect(1000);
        precision.correct = 989;
        let mut recall = perfect(1000);
        recall.oracle = 2001;
        recall.covered = 2001;
        recall.candidates = 1001;
        recall.candidate_targets = 1001;
        let mut coverage = perfect(1000);
        coverage.oracle = 2000;
        coverage.covered = 1699;
        coverage.candidates = 699;
        coverage.candidate_targets = 699;
        let mut candidates = perfect(1000);
        candidates.candidates = 1;
        candidates.candidate_targets = 4;
        for (counts, failed) in [
            (precision, "precision >= 0.99"),
            (perfect(100), "wilson >= 0.98"),
            (recall, "recall >= floor"),
            (coverage, "coverage >= 0.85"),
            (candidates, "mean candidates <= 3"),
        ] {
            let r = report(
                &BTreeMap::from([("references".into(), counts)]),
                0.5,
                "rust (whole)",
                Some(RUST_GATED),
            );
            assert!(!r.passed, "failed gate was ignored: {failed}");
            assert_eq!(
                r.text
                    .lines()
                    .filter(|l| l.ends_with("FAILS"))
                    .collect::<Vec<_>>(),
                [format!("rust (whole): {failed}: FAILS")]
            );
        }
    }

    #[test]
    fn a_failed_kind_cannot_hide_in_a_passing_whole_language() {
        let mut calls = perfect(1000);
        calls.correct = 989;
        let r = report(
            &BTreeMap::from([("calls".into(), calls), ("imports".into(), perfect(1000))]),
            0.5,
            "rust (whole)",
            Some(RUST_GATED),
        );
        assert!(r.text.contains("calls: precision >= 0.99: FAILS"));
        assert!(
            !r.text
                .lines()
                .any(|l| l.starts_with("rust (whole):") && l.ends_with("FAILS"))
        );
        assert!(!r.passed);
    }

    #[test]
    fn a_failed_whole_language_cannot_hide_behind_passing_kinds() {
        let mut references = perfect(1000);
        references.correct = 0;
        let r = report(
            &BTreeMap::from([
                ("calls".into(), perfect(1000)),
                ("references".into(), references),
            ]),
            0.5,
            "rust (whole)",
            Some(RUST_GATED),
        );
        assert!(
            !r.text
                .lines()
                .any(|l| l.starts_with("calls:") && l.ends_with("FAILS"))
        );
        assert!(r.text.contains("rust (whole): precision >= 0.99: FAILS"));
        assert!(!r.passed);
    }

    #[test]
    fn below_threshold_kinds_remain_report_only() {
        let mut imports = perfect(1);
        imports.correct = 0;
        let r = report(
            &BTreeMap::from([("calls".into(), perfect(1000)), ("imports".into(), imports)]),
            0.5,
            "rust (whole)",
            Some(RUST_GATED),
        );
        assert!(
            r.text
                .contains("imports: reported only (1 resolved edges, fewer than 1,000)")
        );
        assert!(r.passed);
    }

    #[test]
    fn empty_or_only_uncovered_results_cannot_pass() {
        for groups in [
            BTreeMap::new(),
            BTreeMap::from([(
                UNCOVERED.into(),
                Counts {
                    resolved: 1000,
                    ..Default::default()
                },
            )]),
        ] {
            for (floor, whole, gated) in [
                (0.5, "rust (whole)", Some(RUST_GATED)),
                (0.6, "typescript (whole)", None),
            ] {
                assert!(!report(&groups, floor, whole, gated).passed);
            }
        }
    }

    #[test]
    fn inclusive_gate_boundaries_are_preserved() {
        for (floor, whole, gated, oracle, covered, candidates) in [
            (0.5, "rust (whole)", Some(RUST_GATED), 19800, 16830, 6930),
            (0.6, "typescript (whole)", None, 16500, 14025, 4125),
        ] {
            let counts = Counts {
                resolved: 10000,
                correct: 9900,
                oracle,
                recalled: 9900,
                covered,
                candidates,
                candidate_targets: candidates * 3,
                ..Default::default()
            };
            assert!(
                report(
                    &BTreeMap::from([("calls".into(), counts)]),
                    floor,
                    whole,
                    gated
                )
                .passed
            );
        }
    }
}
