use crate::confine::{check_component, fold_case};
use crate::index::SiteRow;
use crate::model::{Edge, EdgeKind, Reason, SiteKey, Span, Status, SymbolKey};
use crate::store;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeSet, HashSet};

fn unresolved(s: &SiteRow, kind: EdgeKind, reason: Reason) -> Edge {
    Edge {
        site: s.key.clone(),
        kind,
        status: Status::Unresolved,
        reason: Some(reason),
        decider: match kind {
            EdgeKind::DocLink => "md.link",
            EdgeKind::DocFile => "md.path",
            _ => "md.mention",
        }
        .into(),
        count: None,
        targets: vec![],
    }
}

fn decide(mut e: Edge, targets: Vec<SymbolKey>, weak: bool) -> Edge {
    match targets.len() {
        0 => return e,
        1 if !weak => {
            e.status = Status::Resolved;
            e.reason = None;
        }
        1 => {
            e.status = Status::Candidate;
            e.reason = Some(Reason::ShortName);
        }
        n if n <= crate::settings::get().graph.markdown.max_candidates => {
            e.status = Status::Candidate;
            e.reason = Some(Reason::AmbiguousName);
        }
        n => {
            e.reason = Some(Reason::AmbiguousName);
            e.count = Some(n as u32);
            return e;
        }
    }
    e.targets = targets;
    e
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}
fn path_from(base: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains('\\') || path.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for p in path.split('/') {
        match p {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => {
                check_component(p).ok()?;
                parts.push(p);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn line(v: &str) -> (&str, Option<u32>) {
    match v.rsplit_once(':') {
        Some((p, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            (p, Some(n.parse().unwrap_or(0)))
        }
        _ => (v, None),
    }
}

fn file(c: &Connection, p: &str) -> store::Result<Result<u32, Reason>> {
    let row: Option<(String, u32)> = c
        .prepare_cached("SELECT parse_status,line_count FROM files WHERE path=?1")?
        .query_row([p], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(match row {
        Some((status, n)) if status == "ok" => Ok(n),
        Some((status, _)) if status == "unsupported_encoding" => Err(Reason::UnsupportedEncoding),
        Some(_) => Err(Reason::InputPending),
        None => {
            let other: bool = c
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE folded_path=?1)")?
                .query_row([fold_case(p)], |r| r.get(0))?;
            Err(if other {
                Reason::CaseMismatch
            } else {
                Reason::MissingFile
            })
        }
    })
}

fn path_edge(c: &Connection, s: &SiteRow, as_link: bool) -> store::Result<Option<Edge>> {
    let (base, fragment) = if as_link {
        s.name
            .split_once('#')
            .map_or((s.name.as_str(), None), |(a, b)| (a, Some(b)))
    } else {
        (s.name.as_str(), None)
    };
    let (p, number) = line(base);
    let kind = if as_link && number.is_none() {
        EdgeKind::DocLink
    } else {
        EdgeKind::DocFile
    };
    let fail = |why| Some(unresolved(s, kind, why));
    let target = if as_link {
        if p.is_empty() {
            Some(s.key.path.clone())
        } else {
            path_from(dir(&s.key.path), p)
        }
    } else if let Some((first, _)) = p.split_once('/') {
        let prefix = format!("{}/", fold_case(first));
        if first.is_empty()
            || !c
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM files WHERE substr(folded_path,1,length(?1))=?1)",
                )?
                .query_row([prefix], |r| r.get::<_, bool>(0))?
        {
            return Ok(None);
        }
        path_from("", p)
    } else {
        let Some(local) = path_from(dir(&s.key.path), p) else {
            return Ok(None);
        };
        let here = file(c, &local)?;
        let root = file(c, p)?;
        if !matches!(here, Err(Reason::MissingFile | Reason::CaseMismatch)) {
            if local != p && !matches!(root, Err(Reason::MissingFile | Reason::CaseMismatch)) {
                let mut e = unresolved(s, kind, Reason::AmbiguousName);
                e.count = Some(2);
                return Ok(Some(e));
            }
            Some(local)
        } else if !matches!(root, Err(Reason::MissingFile)) {
            Some(p.to_owned())
        } else if here == Err(Reason::CaseMismatch) {
            Some(local)
        } else {
            return Ok(None);
        }
    };
    let Some(path) = target else {
        return Ok(fail(Reason::OutsideRoot));
    };
    let lines = match file(c, &path)? {
        Ok(n) => n,
        Err(r) => return Ok(fail(r)),
    };
    let (tag, name, ordinal) = if let Some(anchor) = fragment {
        if number.is_some() || anchor.is_empty() {
            return Ok(fail(Reason::NoSuchTarget));
        }
        let n: u32 = c
            .prepare_cached("SELECT count(*) FROM anchors WHERE path=?1 AND anchor=?2")?
            .query_row(params![path, anchor], |r| r.get(0))?;
        if n == 0 {
            return Ok(fail(Reason::MissingAnchor));
        }
        if n > 1 {
            let mut e = unresolved(s, kind, Reason::AmbiguousName);
            e.count = Some(n);
            return Ok(Some(e));
        }
        ("@anchor", anchor.to_owned(), 0)
    } else if let Some(n) = number {
        if n == 0 || n > lines {
            return Ok(fail(Reason::LineOutOfRange));
        }
        ("@line", path.clone(), n)
    } else {
        ("@file", path.clone(), 0)
    };
    let key = SymbolKey {
        path,
        kind: tag.into(),
        qualified_name: name,
        ordinal,
    };
    Ok(Some(decide(
        unresolved(s, kind, Reason::MissingFile),
        vec![key],
        false,
    )))
}

fn file_is_tier1(c: &Connection, path: &str) -> store::Result<bool> {
    let language: Option<String> = c
        .prepare_cached("SELECT language FROM files WHERE path=?1")?
        .query_row([path], |r| r.get(0))
        .optional()?;
    Ok(language.is_some_and(|l| crate::tier1::IDS.contains(&l.as_str())))
}

fn ident(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && cs.all(|c| c.is_alphanumeric() || c == '_')
}

/// The languages whose symbols a mention may name: the two with a resolver, and every Tier 1 language (whose symbols are never
/// proof, so a mention that names one is at most a candidate).
static MENTIONED: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    std::iter::once("'typescript','rust'".to_string())
        .chain(crate::tier1::IDS.iter().map(|id| format!("'{id}'")))
        .collect::<Vec<_>>()
        .join(",")
});

/// The symbols a name may mean, and whether one of them belongs to a Tier 1 language.
fn symbols(
    c: &Connection,
    name: &str,
    path: Option<&str>,
) -> store::Result<(Vec<SymbolKey>, bool)> {
    let mut stmt = c.prepare_cached(&format!(
        "SELECT path,kind,qualified_name,ordinal,language FROM symbols WHERE name=?1 AND (?2 IS NULL OR path=?2)
         AND language IN ({})
         AND kind NOT IN ('package','dependency','workspace','config','use','use_glob','macro_items','crate')
         ORDER BY path,name_start,kind,qualified_name,ordinal",
        *MENTIONED
    ))?;
    let mut tier1 = false;
    let keys = stmt
        .query_map(params![name, path], |r| {
            Ok((
                SymbolKey {
                    path: r.get(0)?,
                    kind: r.get(1)?,
                    qualified_name: r.get(2)?,
                    ordinal: r.get(3)?,
                },
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|(k, language)| {
            tier1 |= crate::tier1::IDS.contains(&language.as_str());
            k
        })
        .collect();
    Ok((keys, tier1))
}

fn rust_path(c: &Connection, s: &SiteRow, parts: &[&str]) -> store::Result<Option<Edge>> {
    let first = parts[0];
    let last = parts[parts.len() - 1];
    let mut e = unresolved(s, EdgeKind::DocSymbol, Reason::NoSuchTarget);
    let mut stmt = c.prepare_cached(
        "SELECT path FROM symbols WHERE language='rust' AND kind='package' AND name=?1 ORDER BY path",
    )?;
    let packages: Vec<String> = stmt
        .query_map([first], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if packages.is_empty() || matches!(first, "crate" | "self" | "super") {
        let relative = matches!(first, "crate" | "self" | "super");
        if !relative && !c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM symbols WHERE language='rust' AND kind='mod' AND name=?1)"
        )?.query_row([first], |r|r.get::<_,bool>(0))? {
            return Ok(None);
        }
        let suffix = parts[usize::from(relative)..].join("::");
        let mut defs = symbols(c, last, None)?.0;
        defs.retain(|k| {
            k.path.ends_with(".rs")
                && (k.qualified_name == suffix
                    || k.qualified_name.ends_with(&format!("::{suffix}")))
        });
        return Ok(Some(decide(e, defs, true)));
    }
    let single = packages.len() == 1;
    let mut keys = vec![];
    for manifest in packages {
        let Some(root) = path_from(dir(&manifest), "src/lib.rs") else {
            continue;
        };
        if file(c, &root)?.is_err() {
            continue;
        }
        let mut prefix = vec!["crate"];
        prefix.extend_from_slice(&parts[1..parts.len() - 1]);
        let lookup = SiteRow {
            key: SiteKey {
                path: root,
                kind: "references.any".into(),
                span: Span { start: 0, end: 0 },
            },
            name: last.into(),
            qualifier: Some(prefix.join("::")),
        };
        let edge = crate::rust::resolve::resolve(c, &lookup)?;
        // A proven crate context inherits all Rust proof qualifications, including cfg and macros.
        if single {
            return Ok(Some(Edge {
                site: e.site,
                kind: e.kind,
                decider: e.decider,
                ..edge
            }));
        }
        if edge.count.is_some() {
            return Ok(Some(Edge {
                count: edge.count,
                reason: Some(Reason::AmbiguousName),
                ..e
            }));
        }
        // With no candidates, a blocked lookup is not proof of a missing symbol.
        if e.reason == Some(Reason::NoSuchTarget)
            && edge.status == Status::Unresolved
            && edge.reason != Some(Reason::NoSuchTarget)
        {
            e.reason = edge.reason;
        }
        keys.extend(edge.targets);
    }
    let mut seen = HashSet::new();
    keys.retain(|key| seen.insert(key.clone()));
    let mut result = decide(e, keys, true);
    if result.status == Status::Candidate {
        result.reason = Some(Reason::AmbiguousName);
    }
    Ok(Some(result))
}

pub(super) fn resolve(c: &Connection, s: &SiteRow) -> store::Result<Option<Edge>> {
    if s.key.kind == "link" {
        return path_edge(c, s, true);
    }
    let v = s.name.as_str();
    let e = unresolved(s, EdgeKind::DocSymbol, Reason::NoSuchTarget);
    if v.contains("::") {
        let parts: Vec<_> = v.split("::").collect();
        if parts.iter().all(|x| ident(x)) {
            return rust_path(c, s, &parts);
        }
        return Ok(None);
    }
    if let Some((p, name)) = v.split_once('#') {
        if ident(name)
            && [".rs", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx"]
                .iter()
                .chain(crate::tier1::SPECS.iter().flat_map(|s| s.extensions))
                .any(|ext| p.ends_with(ext))
        {
            let Some(path) = path_from("", p) else {
                return Ok(Some(unresolved(
                    s,
                    EdgeKind::DocSymbol,
                    Reason::OutsideRoot,
                )));
            };
            if let Err(r) = file(c, &path)? {
                return Ok(Some(unresolved(s, EdgeKind::DocSymbol, r)));
            }
            let (targets, tier1) = symbols(c, name, Some(&path))?;
            // a Tier 1 file whose extractor lacks the name says nothing about the code: not drift (D-043)
            if targets.is_empty() && file_is_tier1(c, &path)? {
                return Ok(Some(unresolved(
                    s,
                    EdgeKind::DocSymbol,
                    Reason::NotExtracted,
                )));
            }
            // an edge into a Tier 1 definition is at most a candidate, whatever the path says
            return Ok(Some(decide(e, targets, tier1)));
        }
        return Ok(None);
    }
    if let Some(name) = v.strip_suffix("()").filter(|name| ident(name)) {
        let targets = symbols(c, name, None)?.0;
        return Ok((!targets.is_empty()).then(|| decide(e, targets, true)));
    }
    // dbo is the only known SQL schema until the T-SQL partition is present.
    if let Some(("dbo", obj)) = v.split_once('.')
        && ident(obj)
    {
        return Ok(Some(e));
    }
    if v.contains(char::is_whitespace) || v.contains('\\') || (!v.contains('/') && !v.contains('.'))
    {
        return Ok(None);
    }
    path_edge(c, s, false)
}

pub(crate) fn affected(
    s: &SiteRow,
    paths: &HashSet<String>,
    names: &BTreeSet<&str>,
    rust_context: bool,
) -> bool {
    let value = s.name.as_str();
    if s.key.kind == "code" {
        if value.contains("::") {
            return rust_context || value.split("::").any(|v| names.contains(v));
        }
        if let Some(n) = value.strip_suffix("()") {
            return names.contains(n);
        }
        if let Some((_, n)) = value.split_once('#')
            && names.contains(n)
        {
            return true;
        }
    }
    let (file, _) = line(value.split('#').next().unwrap_or(""));
    let hit = |base: &str| path_from(base, file).is_some_and(|p| paths.contains(&fold_case(&p)));
    if s.key.kind == "link" {
        return hit(dir(&s.key.path));
    }
    hit("")
        || hit(dir(&s.key.path))
        || file
            .split_once('/')
            .is_some_and(|(root, _)| paths.contains(&format!("{}/", fold_case(root))))
}
