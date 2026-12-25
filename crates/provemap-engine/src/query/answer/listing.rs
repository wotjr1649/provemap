//! The rows of the views that list other things than users: under their file, one to a line, made to fit the budget.

use super::render::{numbers, plural, truncate};
use std::fmt::Write as _;

/// One row: `  name  lines  level  [->target]  [source]`.
pub(super) struct Row {
    /// The path token of the file the row is under.
    pub file: String,
    pub name: String,
    pub lines: Vec<usize>,
    pub level: String,
    /// `->path:line`, `->?N` or `->-`; empty where the view has no targets.
    pub target: String,
    pub source: String,
}

/// Rows with what stands above and below them. Past the budget, from the last row: the source lines go; then, where the
/// names must stay, the line numbers become counts; then whole rows go.
pub(super) struct Listing<'a> {
    pub head: &'a str,
    pub rows: &'a [Row],
    pub tail: &'a str,
    /// The tail of an answer that has to be cut: its warnings name fewer files.
    pub cut_tail: &'a str,
    /// Whether the lines of a row are uses, whose names are kept before their numbers are.
    pub uses: bool,
    /// The rows leave out sites written elsewhere: what is omitted is counted as a lower bound.
    pub partial: bool,
}

impl Listing<'_> {
    /// The answer with the last `k` steps of the cut taken.
    fn render(&self, k: usize) -> String {
        let n = self.rows.len();
        let plain = k.min(n);
        let counted = if self.uses {
            k.saturating_sub(n).min(n)
        } else {
            0
        };
        let dropped = k.saturating_sub(n + if self.uses { n } else { 0 }).min(n);
        let mut out = self.head.to_owned();
        let mut file = "";
        let (mut bare, mut numberless) = (false, false);
        let (mut uses, mut others) = (0, 0);
        for (i, row) in self.rows.iter().enumerate() {
            let left = n - i;
            let lost = left <= dropped;
            let mut lines = numbers(&row.lines);
            let mut unlisted = lost;
            if !lost && left <= counted {
                let count = plural(row.lines.len(), "line");
                if count.len() < lines.len() {
                    lines = count;
                    unlisted = true;
                    numberless = true;
                }
            }
            if unlisted {
                if self.uses && !row.level.starts_with("import") {
                    uses += row.lines.len();
                } else {
                    others += row.lines.len();
                }
            }
            if lost {
                continue;
            }
            if file != row.file {
                file = &row.file;
                let _ = writeln!(out, "{file}");
            }
            let _ = write!(out, "  {}  {lines}  {}", row.name, row.level);
            if !row.target.is_empty() {
                let _ = write!(out, "  {}", row.target);
            }
            if !row.source.is_empty() {
                if left <= plain {
                    bare = true;
                } else {
                    let _ = write!(out, "  {}", row.source);
                }
            }
            out.push('\n');
        }
        out += if dropped == 0 {
            self.tail
        } else {
            self.cut_tail
        };
        let mut stages = vec![];
        if bare {
            stages.push("source lines");
        }
        if numberless {
            stages.push("line numbers");
        }
        if dropped > 0 {
            stages.push("further rows");
        }
        if !stages.is_empty() {
            let _ = writeln!(
                out,
                "cut: dropped {}; lines of one file: rg -n -w NAME FILE",
                stages.join(", ")
            );
        }
        if uses + others > 0 {
            let _ = writeln!(
                out,
                "omitted {}{}, {}",
                if self.partial { "at least " } else { "" },
                plural(uses, "use"),
                plural(others, "other line")
            );
        }
        out
    }

    /// The answer within `budget` characters.
    pub fn fit(&self, budget: usize) -> String {
        let most = self.rows.len() * if self.uses { 3 } else { 2 };
        let fits = |k| {
            let text = self.render(k);
            (text.chars().count() <= budget).then_some(text)
        };
        if let Some(text) = fits(0) {
            return text;
        }
        if fits(most).is_none() {
            return truncate(&self.render(most), budget);
        }
        let (mut low, mut high) = (0, most);
        while low < high {
            let middle = usize::midpoint(low, high);
            if fits(middle).is_some() {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        self.render(low)
    }
}
