//! The files an answer shows, read from disk once each: what they hold, whether they still match the graph, and their
//! lines as the store counts them.

use super::*;
use crate::index::{Decoded, decode, hash};
use crate::role;
use std::rc::Rc;

/// What the graph says about a file.
#[derive(Clone, Debug, Default)]
pub(super) struct Info {
    pub hash: Option<String>,
    pub role: String,
    /// The byte ranges of test code inside the file.
    tests: Vec<(usize, usize)>,
}

#[derive(Debug)]
pub(super) struct Doc {
    pub info: Info,
    pub text: String,
    starts: Vec<usize>,
    /// The file is not the one the graph was built from: none of its stored links and offsets holds.
    pub changed: bool,
}

impl Doc {
    /// The one-based line of a byte offset.
    pub fn line(&self, offset: usize) -> usize {
        self.starts.partition_point(|&start| start <= offset)
    }

    pub fn line_text(&self, line: usize) -> &str {
        let start = self.starts.get(line.wrapping_sub(1)).copied();
        let end = self.starts.get(line).copied().unwrap_or(self.text.len());
        start.map_or("", |start| self.text[start..end].trim())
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

/// The starts of the lines: CRLF, LF and a lone CR each end one (architecture §5).
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' || b == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
            starts.push(i + 1);
        }
    }
    starts
}

pub(super) struct Files<'a> {
    c: &'a Connection,
    root: &'a Root,
    read: HashMap<String, std::result::Result<Rc<Doc>, &'static str>>,
}

impl<'a> Files<'a> {
    pub fn new(c: &'a Connection, root: &'a Root) -> Self {
        Files {
            c,
            root,
            read: HashMap::new(),
        }
    }

    pub fn info(&self, path: &str) -> Result<Info> {
        Ok(self
            .c
            .prepare_cached("SELECT hash, role, test_spans FROM files WHERE path = ?1")?
            .query_row([path], |r| {
                let spans: String = r.get(2)?;
                Ok(Info {
                    hash: Some(r.get(0)?),
                    role: r.get(1)?,
                    tests: serde_json::from_str::<Vec<(usize, usize)>>(&spans).unwrap_or_default(),
                })
            })
            .optional()?
            .unwrap_or_default())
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
    pub fn check(
        &mut self,
        path: &str,
        warnings: &mut BTreeSet<String>,
    ) -> Result<Option<Rc<Doc>>> {
        Ok(match self.load(path)? {
            Ok(doc) if !doc.changed => Some(doc),
            Ok(_) => {
                warnings.insert(format!(
                    "changed since indexed: {}",
                    render::path_token(path)
                ));
                None
            }
            Err(why) => {
                warnings.insert(format!("not read: {} ({why})", render::path_token(path)));
                None
            }
        })
    }

    /// The file as it is now, or why it cannot be read.
    pub fn load(&mut self, path: &str) -> Result<std::result::Result<Rc<Doc>, &'static str>> {
        if let Some(read) = self.read.get(path) {
            return Ok(read.clone());
        }
        let info = self.info(path)?;
        let max = crate::settings::get().graph.inputs.max_file_bytes;
        let read = match self.root.read_up_to(path, max) {
            Err(crate::confine::ReadError::Refused(refusal)) => Err(refusal.as_str()),
            Err(crate::confine::ReadError::Io(_)) => Err("unreadable"),
            Ok(file) => match decode(&file.bytes) {
                Decoded::Unsupported => Err("unsupported_encoding"),
                Decoded::Text { text, .. } => Ok(Rc::new(Doc {
                    changed: info.hash.as_deref() != Some(hash(&file.bytes).as_str()),
                    starts: line_starts(&text),
                    info,
                    text,
                })),
            },
        };
        self.read.insert(path.to_owned(), read.clone());
        Ok(read)
    }
}
