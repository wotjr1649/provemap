//! The toy language of plan step P2: `.toy` files where a line `def NAME` defines NAME and a line `use NAME`
//! references it. It drives indexing and the differential harness before the real extractors exist.

use crate::index::{Extraction, Extractor, SiteRow};
use crate::model::{Edge, EdgeKind, Reason, Site, Span, Status, Symbol, SymbolKey};
use crate::store;
use rusqlite::Connection;

pub struct Toy;

fn ident(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

impl Extractor for Toy {
    fn name(&self) -> &'static str {
        "toy"
    }

    fn language(&self, path: &str) -> Option<&'static str> {
        path.ends_with(".toy").then_some("toy")
    }

    fn extract(&self, _language: &str, _path: &str, text: &str) -> Extraction {
        let (mut symbols, mut sites) = (Vec::new(), Vec::new());
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let body = line.trim_end_matches(['\n', '\r']);
            let trimmed = body.trim_start();
            let at = offset + body.len() - trimmed.len() + 4;
            if let Some(rest) = trimmed.strip_prefix("def ") {
                let name = ident(rest);
                if !name.is_empty() {
                    symbols.push(Symbol {
                        kind: "toy_def".into(),
                        name: name.into(),
                        qualified_name: name.into(),
                        name_span: Span {
                            start: at as u32,
                            end: (at + name.len()) as u32,
                        },
                        item_span: Span {
                            start: offset as u32,
                            end: (offset + body.len()) as u32,
                        },
                        signature: None,
                        visibility: None,
                        attributes: vec![],
                        parent: None,
                    });
                }
            } else if let Some(rest) = trimmed.strip_prefix("use ") {
                let name = ident(rest);
                if !name.is_empty() {
                    sites.push(Site {
                        span: Span {
                            start: at as u32,
                            end: (at + name.len()) as u32,
                        },
                        kind: "toy_use".into(),
                        name: name.into(),
                        qualifier: None,
                    });
                }
            }
            offset += line.len();
        }
        Ok((symbols, sites))
    }

    /// By name across the root: one definition is `resolved`, 2–10 are `candidate`, more is `unresolved` with
    /// `ambiguous_name` and the count, none is `unresolved` with `no_such_target`.
    fn resolve(&self, conn: &Connection, site: &SiteRow) -> store::Result<Edge> {
        let mut stmt = conn.prepare(
            "SELECT path, kind, qualified_name, ordinal FROM symbols WHERE language = 'toy' AND kind = 'toy_def' AND name = ?1
             ORDER BY path, item_start, ordinal",
        )?;
        let targets: Vec<SymbolKey> = stmt
            .query_map([&site.name], |r| {
                Ok(SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let (status, reason, count, targets) = match targets.len() {
            0 => (Status::Unresolved, Some(Reason::NoSuchTarget), None, vec![]),
            1 => (Status::Resolved, None, None, targets),
            2..=10 => (Status::Candidate, None, None, targets),
            n => (
                Status::Unresolved,
                Some(Reason::AmbiguousName),
                Some(n as u32),
                vec![],
            ),
        };
        Ok(Edge {
            site: site.key.clone(),
            kind: EdgeKind::References,
            status,
            reason,
            decider: "toy.name".into(),
            count,
            targets,
        })
    }
}
