//! Markdown documents. Only graph facts, never paths opened from document text, are resolution inputs.
mod extract;
mod resolve;

use crate::index::{
    Dispatch, Extracted, Extraction, ExtractionError, Extractor, Foreign, Pass, SiteRow,
};
use crate::model::{Edge, Reason, SiteKey, Span};
use crate::store::{self, StoreError};
use rusqlite::Connection;

pub const EXTRACTOR_VERSION: u32 = 2;
pub const RESOLVER_VERSION: u32 = 2;
pub struct Markdown;

pub fn mixed() -> Dispatch {
    Dispatch::new(vec![
        Box::new(crate::rust::Rust),
        Box::new(crate::tier1::go::extractor()),
        Box::new(crate::tier1::java::extractor()),
        Box::new(crate::tier1::javascript::extractor()),
        Box::new(crate::tier1::python::extractor()),
        Box::new(crate::typescript::TypeScript::default()),
        Box::new(Markdown),
    ])
}

impl Extractor for Markdown {
    fn name(&self) -> &'static str {
        "markdown"
    }
    fn language(&self, path: &str) -> Option<&'static str> {
        (path.to_ascii_lowercase().ends_with(".scd")
            || crate::detect::detect(path, "") == "markdown")
            .then_some("markdown")
    }
    fn extract(&self, language: &str, path: &str, text: &str) -> Extraction {
        self.extract_all(language, path, text)
            .map(|f| (f.symbols, f.sites))
    }
    fn extract_all(
        &self,
        _language: &str,
        path: &str,
        text: &str,
    ) -> Result<Extracted, ExtractionError> {
        if crate::detect::detect(path, text) != "markdown" {
            return Ok(Extracted::default());
        }
        let (sites, anchors) = extract::extract(text)?;
        Ok(Extracted {
            sites,
            anchors,
            ..Extracted::default()
        })
    }
    fn resolve(&self, c: &Connection, s: &SiteRow) -> store::Result<Edge> {
        resolve::resolve(c, s)?.ok_or_else(|| StoreError::Invalid("inactive Markdown site".into()))
    }
    fn resolve_site(
        &self,
        c: &Connection,
        s: &SiteRow,
        _: Option<&Foreign>,
        _: &mut Pass,
    ) -> store::Result<Option<Edge>> {
        resolve::resolve(c, s)
    }
}

/// Broken references in the caller's read transaction, ordered by document and source position.
pub fn drift(c: &Connection) -> store::Result<Vec<(SiteKey, Reason)>> {
    let mut stmt=c.prepare_cached("SELECT site_path,site_start,site_end,site_kind,reason FROM edges
  WHERE kind IN ('doc_link','doc_file','doc_symbol') AND status='unresolved'
  AND reason IN ('missing_file','missing_anchor','case_mismatch','line_out_of_range','no_such_target')
  ORDER BY site_path,site_start,site_end,site_kind")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            SiteKey {
                path: r.get(0)?,
                span: Span {
                    start: r.get(1)?,
                    end: r.get(2)?,
                },
                kind: r.get(3)?,
            },
            r.get::<_, String>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (k, r) = row?;
        Ok((
            k,
            Reason::parse(&r).ok_or_else(|| StoreError::Corrupt("invalid drift reason".into()))?,
        ))
    })
    .collect()
}

pub(crate) use resolve::affected;
