//! `--not-worse-than`: the marks of a run against a record that `--record` wrote (owner, 2026-12-26).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use super::score::Verdict;

/// The groups whose marks are held: an unseen question is in no record.
const GROUPS: [&str; 2] = ["recorded", "added"];

#[derive(Deserialize)]
struct Record {
    #[serde(default)]
    result: Vec<Mark>,
}

#[derive(Deserialize)]
struct Mark {
    id: String,
    group: String,
    verdict: String,
}

/// The mark of each question of a record, by its id.
pub struct Floor(BTreeMap<String, Verdict>);

/// A refusal that says so is better than a wrong answer and worse than a partial one.
fn rank(verdict: Verdict) -> u8 {
    match verdict {
        Verdict::Correct => 3,
        Verdict::Partial => 2,
        Verdict::None => 1,
        Verdict::Wrong => 0,
    }
}

pub fn load(path: &Path) -> Result<Floor> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text).with_context(|| path.display().to_string())
}

fn parse(text: &str) -> Result<Floor> {
    let record: Record = toml::from_str(text)?;
    let mut marks = BTreeMap::new();
    let verdicts = [
        Verdict::Correct,
        Verdict::Partial,
        Verdict::Wrong,
        Verdict::None,
    ];
    for m in record.result {
        if !GROUPS.contains(&m.group.as_str()) {
            continue;
        }
        let verdict = verdicts
            .into_iter()
            .find(|v| v.name() == m.verdict)
            .with_context(|| format!("{}: no verdict is called {}", m.id, m.verdict))?;
        ensure!(
            marks.insert(m.id.clone(), verdict).is_none(),
            "{} is recorded twice",
            m.id
        );
    }
    ensure!(!marks.is_empty(), "the record holds no result");
    Ok(Floor(marks))
}

impl Floor {
    /// What fell, rose or is missing on one side, a line each, and whether the run passes: nothing fell and nothing is
    /// missing. `run` gives the id, group and verdict of each question asked.
    pub fn compare<'a>(
        mut self,
        run: impl Iterator<Item = (&'a str, &'a str, Verdict)>,
    ) -> (String, bool) {
        let mut report = String::new();
        let (mut passed, mut rose) = (true, false);
        for (id, group, now) in run {
            if !GROUPS.contains(&group) {
                continue;
            }
            let Some(was) = self.0.remove(id) else {
                passed = false;
                let _ = writeln!(report, "not in the record: {id} is {}", now.name());
                continue;
            };
            let way = if rank(now) < rank(was) {
                passed = false;
                "fell"
            } else if rank(now) > rank(was) {
                rose = true;
                "rose"
            } else {
                continue;
            };
            let _ = writeln!(report, "{way}: {id} {} -> {}", was.name(), now.name());
        }
        for (id, was) in self.0 {
            passed = false;
            let _ = writeln!(
                report,
                "not in the run: {id} is {} in the record",
                was.name()
            );
        }
        if passed && rose {
            report += "the record is to be renewed (docs/development.md, \"CI\")\n";
        }
        (report, passed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor(marks: &[(&str, &str, &str)]) -> Floor {
        let text: String = marks
            .iter()
            .map(|(id, group, verdict)| {
                format!("[[result]]\nid = \"{id}\"\ngroup = \"{group}\"\nverdict = \"{verdict}\"\n")
            })
            .collect();
        parse(&format!("status = \"BASELINE (not a pass)\"\n{text}")).unwrap()
    }

    #[test]
    fn a_mark_below_the_record_or_missing_on_one_side_fails_and_a_better_one_does_not() {
        use Verdict::{Correct, None, Partial, Wrong};
        let record = [("a", "recorded", "correct"), ("b", "added", "partial")];
        let compare = |run: &[(&str, &str, Verdict)]| floor(&record).compare(run.iter().copied());

        // an unseen question is compared with nothing
        let same = [
            ("a", "recorded", Correct),
            ("b", "added", Partial),
            ("u", "unseen", Wrong),
        ];
        assert_eq!(compare(&same), (String::new(), true));

        let (report, passed) = compare(&[("a", "recorded", Correct), ("b", "added", Correct)]);
        assert!(passed, "{report}");
        assert!(
            report.starts_with("rose: b partial -> correct\nthe record is to be renewed"),
            "{report}"
        );

        for (now, name) in [(Partial, "partial"), (Wrong, "wrong"), (None, "none")] {
            let run = [("a", "recorded", now), ("b", "added", Correct)];
            let (report, passed) = compare(&run);
            let fell = format!("fell: a correct -> {name}\nrose: b partial -> correct\n");
            assert_eq!((report, passed), (fell, false));
        }
        // a refusal that says so is above a wrong answer
        let low = |now| {
            let run = [("a", "recorded", now)].into_iter();
            floor(&[("a", "recorded", "none")]).compare(run).1
        };
        assert!(!low(Wrong) && low(None) && low(Partial));

        let (report, passed) = compare(&[("a", "recorded", Correct), ("c", "added", Correct)]);
        assert_eq!(
            report,
            "not in the record: c is correct\nnot in the run: b is partial in the record\n"
        );
        assert!(!passed);
    }

    #[test]
    fn a_record_that_cannot_hold_a_floor_is_refused() {
        let twice = "[[result]]\nid = \"a\"\ngroup = \"added\"\nverdict = \"correct\"\n".repeat(2);
        let unnamed = "[[result]]\nid = \"a\"\ngroup = \"added\"\nverdict = \"good\"\n";
        for text in ["status = \"x\"\n", &twice, unnamed] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
