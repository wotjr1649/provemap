//! The files an answer reads, each once per answer: what they hold, whether they still match the graph, and their lines
//! as the store counts them.

use super::cache::{Cache, Entry};
use super::lex::{Lex, lex};
use super::*;
use crate::index::Extractor;
use crate::role;
use rayon::prelude::*;
use std::sync::Arc;

/// What the graph says about a file, or what its path and text say when the graph does not hold it.
#[derive(Clone, Debug, Default)]
pub(super) struct Info {
    pub hash: Option<String>,
    pub role: String,
    pub language: String,
    /// The byte ranges of test code inside the file.
    tests: Vec<(usize, usize)>,
}

#[derive(Debug)]
pub(super) struct Doc {
    pub path: String,
    pub info: Info,
    pub entry: Arc<Entry>,
    /// The file is not the one the graph was built from: none of its stored links and offsets holds.
    pub changed: bool,
    /// The file is past the indexing size cap: the graph holds nothing of it, so it is read as text only.
    pub unindexed: bool,
}

impl Doc {
    pub fn text(&self) -> &str {
        &self.entry.text
    }

    /// The one-based line of a byte offset.
    pub fn line(&self, offset: usize) -> usize {
        self.entry.starts.partition_point(|&start| start <= offset)
    }

    pub fn line_text(&self, line: usize) -> &str {
        let start = self.entry.starts.get(line.wrapping_sub(1)).copied();
        let end = self.entry.starts.get(line).copied();
        let end = end.unwrap_or(self.entry.text.len());
        start.map_or("", |start| self.entry.text[start..end].trim())
    }

    /// Whether the byte offset is in test code: a test file, or a test module of a file of code.
    pub fn in_test(&self, offset: usize) -> bool {
        self.info.role == role::TEST
            || !self.changed
                && self
                    .info
                    .tests
                    .iter()
                    .any(|&(start, end)| start <= offset && offset < end)
    }
}

pub(super) type Read = std::result::Result<Arc<Doc>, &'static str>;

/// The lines that name what an answer could not take from the graph or the disk. Any of them forbids `complete`.
#[derive(Debug, Default)]
pub(super) struct Warnings {
    pub lines: BTreeSet<String>,
    /// The files not read, as path tokens, by why.
    pub unread: BTreeMap<String, BTreeSet<String>>,
    /// A file the answer shows, or would, no longer matches the graph.
    pub stale: bool,
    /// The files the indexer has yet to do.
    pub queued: BTreeSet<String>,
}

impl Warnings {
    pub fn changed_line(path: &str) -> String {
        format!("changed since indexed: {}", render::path_token(path))
    }

    pub fn changed(&mut self, path: &str) {
        self.lines.insert(Self::changed_line(path));
        self.stale = true;
    }

    pub fn unread(&mut self, path: &str, why: &str) {
        self.unread
            .entry(why.to_owned())
            .or_default()
            .insert(render::path_token(path));
        self.stale |= why == "missing";
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.unread.is_empty() && self.queued.is_empty()
    }
}

pub(super) struct Files<'a> {
    pub c: &'a Connection,
    pub root: &'a Root,
    cache: &'a Cache,
    read: HashMap<String, Read>,
}

impl<'a> Files<'a> {
    pub fn new(c: &'a Connection, root: &'a Root, cache: &'a Cache) -> Self {
        Files {
            c,
            root,
            cache,
            read: HashMap::new(),
        }
    }

    /// Every file the graph holds.
    pub fn stored(&self) -> Result<BTreeMap<String, Info>> {
        let mut statement = self
            .c
            .prepare_cached("SELECT path, hash, role, language, test_spans FROM files")?;
        let rows = statement
            .query_map([], |r| {
                let spans: String = r.get(4)?;
                let info = Info {
                    hash: Some(r.get(1)?),
                    role: r.get(2)?,
                    language: r.get(3)?,
                    tests: serde_json::from_str(&spans).unwrap_or_default(),
                };
                Ok((r.get(0)?, info))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Reads the files not read yet, side by side. A path the graph does not hold has no `Info`; `large` reads past
    /// the indexing size cap.
    pub fn load_all(&mut self, paths: Vec<(String, Option<Info>, bool)>) {
        let (root, cache) = (self.root, self.cache);
        let wanted: Vec<_> = paths
            .into_iter()
            .filter(|(path, ..)| !self.read.contains_key(path))
            .collect();
        let read: Vec<(String, Read)> = wanted
            .into_par_iter()
            .map(|(path, info, large)| {
                let read = cache.load(root, &path, large).map(|entry| {
                    let info = info.unwrap_or_else(|| unstored(&path, &entry.text));
                    Arc::new(Doc {
                        path: path.clone(),
                        changed: !large && info.hash.as_deref() != Some(entry.hash.as_str()),
                        unindexed: large,
                        info,
                        entry,
                    })
                });
                (path, read)
            })
            .collect();
        self.read.extend(read);
    }

    /// The file as it is now, or why it cannot be read.
    pub fn load(&mut self, path: &str) -> Result<Read> {
        if !self.read.contains_key(path) {
            let info = self
                .c
                .prepare_cached(
                    "SELECT hash, role, language, test_spans FROM files WHERE path = ?1",
                )?
                .query_row([path], |r| {
                    let spans: String = r.get(3)?;
                    Ok(Info {
                        hash: Some(r.get(0)?),
                        role: r.get(1)?,
                        language: r.get(2)?,
                        tests: serde_json::from_str(&spans).unwrap_or_default(),
                    })
                })
                .optional()?;
            self.load_all(vec![(path.to_owned(), info, false)]);
        }
        Ok(self.read[path].clone())
    }

    /// The parts of a file that are not plain code.
    pub fn lex<'d>(&self, doc: &'d Doc) -> &'d Lex {
        doc.entry.lex.get_or_init(|| {
            let lex = lex(&doc.info.language, doc.text());
            self.cache.grew(lex.size());
            lex
        })
    }

    /// The line the graph has a byte offset of the file at.
    pub fn stored_line(&self, path: &str, offset: i64) -> Result<usize> {
        let ends: Vec<u8> = self
            .c
            .prepare_cached("SELECT line_ends FROM files WHERE path = ?1")?
            .query_row([path], |r| r.get(0))?;
        let (table, _) = ends.as_chunks::<4>();
        let offset = u64::try_from(offset).unwrap_or_default();
        Ok(1 + table.partition_point(|end| u64::from(u32::from_le_bytes(*end) >> 2) <= offset))
    }

    /// The file when its stored facts still hold; a warning names it when they do not.
    pub fn check(&mut self, path: &str, warnings: &mut Warnings) -> Result<Option<Arc<Doc>>> {
        Ok(match self.load(path)? {
            Ok(doc) if !doc.changed => Some(doc),
            Ok(_) => {
                warnings.changed(path);
                None
            }
            // A link from a file that is gone says nothing now.
            Err(why) => {
                warnings.unread(path, why);
                None
            }
        })
    }

    /// The files read.
    pub fn docs(&self) -> impl Iterator<Item = &Arc<Doc>> {
        self.read.values().filter_map(|read| read.as_ref().ok())
    }

    /// Forgets the kept text of files that are gone.
    pub fn retain(&self, paths: &HashSet<&str>) {
        self.cache.retain(paths);
    }
}

/// What the graph would say of a file it does not hold.
fn unstored(path: &str, text: &str) -> Info {
    let language = crate::markdown::mixed().language(path);
    Info {
        hash: None,
        role: role::role(path, language, text).to_owned(),
        language: language
            .map_or_else(|| crate::detect::detect(path, text), |l| l)
            .to_owned(),
        tests: vec![],
    }
}
